//! The shared block as a file that every side maps into its memory, and
//! the directory it lives in.
//!
//! A file, not a named section: the audio engine runs as LOCAL SERVICE in
//! session 0 and the tools as the user in theirs, and a file with an access
//! list is the one thing both can open without special privileges. The
//! access lists follow Microsoft's security descriptor string format
//! (<https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptor-string-format>
//! and, for the rights, "ACE strings" next to it).
//!
//! What is already there when the setup comes is not taken on trust: see
//! [`crate::trust`].

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::ptr;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    HANDLE, HLOCAL, LocalFree, WIN32_ERROR,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_FILE_OBJECT, SetSecurityInfo,
};
use windows::Win32::Security::{
    ACL, CreateWellKnownSid, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, IsWellKnownSid,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
    TOKEN_OWNER, TokenOwner, WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE, FlushFileBuffers,
    GetFileInformationByHandle, OPEN_ALWAYS, OPEN_EXISTING, READ_CONTROL, WRITE_DAC,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, FlushViewOfFile, MEMORY_MAPPED_VIEW_ADDRESS,
    MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{BOOL, HSTRING, PCWSTR};

use crate::block::{BYTES, Block, Control, Mismatch, Words};
use crate::identity::{BLOCK_FILE, BLOCK_PATH_VARIABLE, DIRECTORY};
use crate::trust::{self, Expected, Found, Owner, Refusal};

/// The directory: it belongs to the administrators (`O:BA`), who with the
/// system may do everything in it (`FA`), while LOCAL SERVICE (`LS`, the
/// audio engine) and whoever is logged on (`IU`) may read (`FRFX`). `P`
/// keeps what `%ProgramData%` would hand down out, so that only
/// administrators can change the backup and the log in there.
const DIRECTORY_ACCESS: &str =
    "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;LS)(A;OICI;FRFX;;;IU)";

/// The shared block: as above, but the audio engine and the user may write
/// as well. Writing a file does not include deleting or replacing it.
const BLOCK_ACCESS: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FRFW;;;LS)(A;;FRFW;;;IU)";

/// A file that is no business of anybody without administrator rights: not
/// even reading, which the directory's list would hand down to every user.
const PRIVATE_ACCESS: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";

/// Other programs may do anything with a file while this one has it open.
const SHARED: FILE_SHARE_MODE =
    FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0);

/// The directory for everything that is not the library itself, as the
/// environment names it: `%ProgramData%\Deinklang`. This is how the
/// processing object finds it, in the audio engine's environment, which
/// the system makes. The setup, whose environment a user can shape, asks
/// Windows instead.
pub fn directory() -> Option<PathBuf> {
    let base = std::env::var_os("ProgramData").map(PathBuf::from)?;
    base.is_absolute().then(|| base.join(DIRECTORY))
}

/// Where the shared block is.
pub fn block_path() -> Option<PathBuf> {
    let named = std::env::var_os(BLOCK_PATH_VARIABLE).filter(|path: &OsString| !path.is_empty());
    match named {
        Some(path) => Some(PathBuf::from(path)),
        None => directory().map(|directory| directory.join(BLOCK_FILE)),
    }
}

fn done(code: WIN32_ERROR) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code.0 as i32))
    }
}

/// A security descriptor that Windows allocated, freed when dropped.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    /// The descriptor a string describes.
    fn new(sddl: &str) -> io::Result<Self> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the string is a valid wide string for the duration of the
        // call, and `descriptor` receives memory we own from here on.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &HSTRING::from(sddl),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )?;
        }
        Ok(Self(descriptor))
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }

    /// Puts the descriptor's access list on what `handle` is open on, in
    /// place of the one it has and of what it would inherit. The handle
    /// has to carry `WRITE_DAC`.
    fn apply(&self, handle: &Owned) -> io::Result<()> {
        let mut present = BOOL::default();
        let mut defaulted = BOOL::default();
        let mut list: *mut ACL = ptr::null_mut();
        // SAFETY: the descriptor is valid and the three places for results
        // are too. The list points into the descriptor, which outlives the
        // second call.
        unsafe {
            GetSecurityDescriptorDacl(self.0, &mut present, &mut list, &mut defaulted)?;
            if !present.as_bool() || list.is_null() {
                return Err(io::Error::other("the access list is missing"));
            }
            done(SetSecurityInfo(
                handle.0,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(list.cast_const()),
                None,
            ))
        }
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by a function that documents `LocalFree` as
        // the way to release it (the conversion from a string, and
        // `GetSecurityInfo`).
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

/// Closes a handle when dropped.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful call and is closed once.
        // There is nothing to do about a failure.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn refused(path: &Path, refusal: Refusal) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{} {refusal}", path.display()),
    )
}

/// Opens what is at `path` itself, be it a file, a directory or a link:
/// a link is opened and not followed.
fn open_itself(path: &Path, access: u32) -> windows::core::Result<Owned> {
    // SAFETY: the path is valid for the duration of the call. Opening a
    // directory takes the backup flag (Learn, "CreateFileW").
    let handle = unsafe {
        CreateFileW(
            &HSTRING::from(path),
            access,
            SHARED,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }?;
    Ok(Owned(handle))
}

fn attributes(handle: &Owned) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: an open handle and a place for the answer.
    unsafe { GetFileInformationByHandle(handle.0, &mut information) }?;
    Ok(information)
}

fn has(information: &BY_HANDLE_FILE_INFORMATION, attribute: u32) -> bool {
    information.dwFileAttributes & attribute != 0
}

/// What `handle` is open on, for [`trust::judge`]. The handle has to carry
/// `READ_CONTROL` and `FILE_READ_ATTRIBUTES`.
fn inspect(handle: &Owned) -> io::Result<Found> {
    let information = attributes(handle)?;
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: an open handle and two places for results. The owner points
    // into the descriptor, which is ours to free and is freed after the
    // owner was looked at.
    let owner = unsafe {
        done(GetSecurityInfo(
            handle.0,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        ))?;
        let _descriptor = Descriptor(descriptor);
        if owner.0.is_null() {
            Owner::Other
        } else if IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool() {
            Owner::Administrators
        } else if IsWellKnownSid(owner, WinLocalSystemSid).as_bool() {
            Owner::System
        } else {
            Owner::Other
        }
    };
    Ok(Found {
        directory: has(&information, FILE_ATTRIBUTE_DIRECTORY.0),
        reparse_point: has(&information, FILE_ATTRIBUTE_REPARSE_POINT.0),
        owner,
    })
}

/// Makes the administrators group the owner of whatever this process
/// creates from here on, for a process that runs with administrator
/// rights. Whether Windows does that by itself depends on how the process
/// got its rights; saying so makes sure of it, because the next run only
/// takes what it finds in the directory if it belongs to the
/// administrators or the system ([`trust::judge`]). An account that is the
/// owner of its own files could not be told from one that got there first
/// without any rights.
///
/// The group can be made the owner because the token of such a process
/// holds it as one that may own (`SE_GROUP_OWNER`; Learn, "TOKEN_OWNER
/// structure" and "SID Attributes in an Access Token").
pub fn own_as_administrators() -> io::Result<()> {
    // Words, because an identifier has to be aligned like the numbers in
    // it; as many as the longest one takes.
    let mut administrators = [0_u32; SECURITY_MAX_SID_SIZE as usize / 4];
    let mut size = SECURITY_MAX_SID_SIZE;
    let sid = PSID(administrators.as_mut_ptr().cast());
    let mut token = HANDLE::default();
    // SAFETY: the buffer is as long as `size` says and outlives the calls;
    // the token is this process's own and is closed by `Owned`.
    unsafe {
        CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(sid), &mut size)?;
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_DEFAULT, &mut token)?;
        let token = Owned(token);
        let owner = TOKEN_OWNER { Owner: sid };
        SetTokenInformation(
            token.0,
            TokenOwner,
            (&raw const owner).cast(),
            size_of::<TOKEN_OWNER>() as u32,
        )?;
    }
    Ok(())
}

/// Makes sure the directory is there, is ours and has its access list.
///
/// One that is missing is created. One that is there is used only if
/// [`trust::judge`] accepts it, and gets the access list again, whatever it
/// has: afterwards only administrators can put anything into it. Anything
/// else is an error that says what was found.
pub fn secure_directory(path: &Path) -> io::Result<()> {
    let access = Descriptor::new(DIRECTORY_ACCESS)?;
    // SAFETY: path and attributes are valid for the duration of the call.
    let created = unsafe { CreateDirectoryW(&HSTRING::from(path), Some(&access.attributes())) };
    match created {
        Ok(()) => return Ok(()),
        Err(error) if error.code() != ERROR_ALREADY_EXISTS.to_hresult() => {
            return Err(error.into());
        }
        Err(_) => {}
    }
    let handle = open_itself(path, (READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES).0)?;
    trust::judge(Expected::Directory, &inspect(&handle)?)
        .map_err(|refusal| refused(path, refusal))?;
    access.apply(&handle)
}

/// Checks a file the setup is about to read or write in its directory: if
/// there is something at `path`, [`trust::judge`] has to accept it as a
/// file. Nothing there is fine.
pub fn verify_file(path: &Path) -> io::Result<()> {
    let handle = match open_itself(path, (READ_CONTROL | FILE_READ_ATTRIBUTES).0) {
        Ok(handle) => handle,
        Err(error)
            if error.code() == ERROR_FILE_NOT_FOUND.to_hresult()
                || error.code() == ERROR_PATH_NOT_FOUND.to_hresult() =>
        {
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    trust::judge(Expected::File, &inspect(&handle)?).map_err(|refusal| refused(path, refusal))
}

/// Opens the file at `path`, and creates it if it is missing, so that only
/// administrators and the system can open it as well. For the file whose
/// lock keeps two setups apart: locking a file takes no more than the right
/// to read it (Learn, "LockFileEx"), so whoever may read it could keep the
/// setup from ever working.
///
/// One that is there already has to be what [`trust::judge`] accepts, and
/// gets the access list again.
pub fn open_private(path: &Path) -> io::Result<File> {
    let access = Descriptor::new(PRIVATE_ACCESS)?;
    let wanted = FILE_GENERIC_READ | FILE_GENERIC_WRITE | READ_CONTROL | WRITE_DAC;
    // SAFETY: path and attributes are valid for the duration of the call. A
    // link at the path is opened itself, and refused below.
    let handle = Owned(unsafe {
        CreateFileW(
            &HSTRING::from(path),
            wanted.0,
            SHARED,
            Some(&access.attributes()),
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }?);
    trust::judge(Expected::File, &inspect(&handle)?).map_err(|refusal| refused(path, refusal))?;
    access.apply(&handle)?;
    let raw = handle.0.0;
    // From here on the file closes the handle.
    std::mem::forget(handle);
    // SAFETY: an open handle of a file that nothing else owns.
    Ok(unsafe { File::from_raw_handle(raw) })
}

/// A mapped view of a block file, unmapped when dropped.
struct View(MEMORY_MAPPED_VIEW_ADDRESS);

impl View {
    fn words(&self) -> &Words {
        // SAFETY: the view is `BYTES` long, zero-initialised or holding
        // earlier words, aligned to a page, and mapped for as long as
        // `self` lives. Other processes change it, which is what atomics
        // are for.
        unsafe { &*self.0.Value.cast::<Words>() }
    }

    /// Leaves the view mapped for the rest of the process.
    fn keep(self) -> &'static Words {
        let words = self.0.Value.cast::<Words>();
        std::mem::forget(self);
        // SAFETY: as in `words`; nothing unmaps the view any more.
        unsafe { &*words }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: the address of a view that is mapped and not referred to
        // any longer. There is nothing to do about a failure.
        let _ = unsafe { UnmapViewOfFile(self.0) };
    }
}

/// What [`map`] may do to a file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Taking {
    /// Nothing: the file is taken as it is and has to be long enough for a
    /// block.
    AsItIs,
    /// One that is shorter than a block grows to that size.
    Growing,
    /// That, and a missing one is created, and either way the file ends up
    /// with the block's access list. Takes administrator rights where the
    /// block belongs.
    Creating,
}

/// Maps the file at `path`.
fn map(path: &Path, taking: Taking) -> io::Result<View> {
    let access = Descriptor::new(BLOCK_ACCESS)?;
    let mut wanted = (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0;
    let mut creation = OPEN_EXISTING;
    if taking == Taking::Creating {
        wanted |= WRITE_DAC.0;
        creation = OPEN_ALWAYS;
    }
    // SAFETY: all pointers are valid for the duration of the calls. A link
    // at the path is opened itself, and refused below.
    let view = unsafe {
        let file = Owned(CreateFileW(
            &HSTRING::from(path),
            wanted,
            SHARED,
            Some(&access.attributes()),
            creation,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )?);
        let information = attributes(&file)?;
        if has(&information, FILE_ATTRIBUTE_REPARSE_POINT.0) {
            return Err(refused(path, Refusal::ReparsePoint));
        }
        match taking {
            // The access list passed above only counts for a file that is
            // created here; one that was there gets it now.
            Taking::Creating => access.apply(&file)?,
            Taking::Growing => {}
            Taking::AsItIs => {
                // Mapping a block's length over a shorter file would make
                // the file longer, which is not for a reader to do.
                let size = u64::from(information.nFileSizeHigh) << 32
                    | u64::from(information.nFileSizeLow);
                if size < BYTES as u64 {
                    return Err(unusable(Mismatch::Short(size)));
                }
            }
        }
        let mapping = Owned(CreateFileMappingW(
            file.0,
            None,
            PAGE_READWRITE,
            0,
            BYTES as u32,
            PCWSTR::null(),
        )?);
        // The view stays when file and mapping handle go.
        MapViewOfFile(mapping.0, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, BYTES)
    };
    if view.Value.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(View(view))
}

fn unusable(mismatch: Mismatch) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, mismatch)
}

/// Maps the shared block that is at `path` and leaves the file as it is.
/// Fails if there is none, if it is a link, or if it is not a block of
/// this layout ([`crate::block::Trouble`] tells them apart); nothing stays
/// mapped then.
pub fn open(path: &Path) -> io::Result<Block> {
    let view = map(path, Taking::AsItIs)?;
    Block::check(view.words()).map_err(unusable)?;
    Block::attach(view.keep()).map_err(unusable)
}

/// Maps the shared block at `path` and creates it, holding `control`, if it
/// is missing or not usable. A usable one keeps what it holds: an audio
/// engine that is running may have it mapped. In both cases the file has
/// the block's access list afterwards. It is on the disk only after
/// [`save`].
pub fn open_or_create(path: &Path, control: &Control) -> io::Result<Block> {
    let words = map(path, Taking::Creating)?.keep();
    Ok(Block::attach(words).unwrap_or_else(|_| Block::format(words, control)))
}

/// Makes a damaged block anew where it is, holding `control`. Whoever may
/// change the settings may do this, since it takes no more than writing to
/// the file. One that somebody else made good meanwhile stays, and so does
/// the block of another version: that is an error.
///
/// The effect opens the block again with the next object the audio engine
/// makes.
pub fn mend(path: &Path, control: &Control) -> io::Result<Block> {
    let view = map(path, Taking::Growing)?;
    if let Err(mismatch @ Mismatch::Version(_)) = Block::check(view.words()) {
        return Err(unusable(mismatch));
    }
    let words = view.keep();
    Ok(Block::attach(words).unwrap_or_else(|_| Block::format(words, control)))
}

/// Waits until the block that is mapped from the file at `path` is on the
/// disk. Windows writes a mapped file whenever it sees fit, and one that is
/// new may be lost for minutes: after a power failure the file is there
/// and holds zeros.
///
/// Not for the audio engine's threads: this takes as long as the disk
/// takes.
pub fn save(path: &Path, block: &Block) -> io::Result<()> {
    // SAFETY: a block of this module is a view that stays mapped, and
    // `BYTES` is its length. This hands the memory to the file system.
    unsafe { FlushViewOfFile(block.address(), BYTES) }?;
    let file = open_itself(path, FILE_GENERIC_WRITE.0)?;
    // SAFETY: an open handle that may write. This waits for the disk
    // (Learn, "FlushViewOfFile", remarks).
    unsafe { FlushFileBuffers(file.0) }?;
    Ok(())
}
