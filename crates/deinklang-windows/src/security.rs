//! Who owns a thing and who may use it, as Windows keeps it: security
//! descriptors made from their text form, and the identifiers (SIDs) of
//! users. For the files of [`crate::mapping`], and for the pipe between the
//! background service and its windows.
//!
//! An identifier is handed out in its text form (`S-1-5-21-...`): there is
//! one such text for each, so two are the same user exactly if the texts are
//! equal, and it goes into a descriptor and into a name as it is.

use std::io;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT, SE_OBJECT_TYPE,
};
use windows::Win32::Security::{
    ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorDacl,
    GetSecurityDescriptorOwner, GetSecurityDescriptorSacl, GetTokenInformation,
    LABEL_SECURITY_INFORMATION, OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, TOKEN_QUERY,
    TOKEN_USER, TokenUser,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{BOOL, HSTRING, PWSTR};

pub(crate) fn done(code: WIN32_ERROR) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code.0 as i32))
    }
}

/// A security descriptor that Windows allocated, freed when dropped.
pub struct Descriptor(pub(crate) PSECURITY_DESCRIPTOR);

impl Descriptor {
    /// The descriptor a string describes.
    pub fn new(sddl: &str) -> io::Result<Self> {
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

    /// The parts `what` of the descriptor of what `handle` is open on, which
    /// is of the kind `kind`. The handle has to carry `READ_CONTROL`.
    pub(crate) fn of(
        handle: HANDLE,
        kind: SE_OBJECT_TYPE,
        what: OBJECT_SECURITY_INFORMATION,
    ) -> io::Result<Self> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: an open handle and a place for the result, which is ours
        // to free.
        done(unsafe {
            GetSecurityInfo(
                handle,
                kind,
                what,
                None,
                None,
                None,
                None,
                Some(&mut descriptor),
            )
        })?;
        Ok(Self(descriptor))
    }

    /// The identifier of the owner. It may be null, and is of use only for
    /// as long as this lives.
    pub(crate) fn owner(&self) -> io::Result<PSID> {
        let mut owner = PSID::default();
        // SAFETY: the descriptor is valid, and so are the places for results.
        unsafe { GetSecurityDescriptorOwner(self.0, &mut owner, &mut BOOL::default())? };
        Ok(owner)
    }

    /// The access list and the label. Each is null if there is none, and
    /// they are of use only for as long as this lives.
    pub(crate) fn lists(&self) -> io::Result<(*const ACL, *const ACL)> {
        let (mut list, mut label) = (std::ptr::null_mut(), std::ptr::null_mut());
        let (mut listed, mut labelled) = (BOOL::default(), BOOL::default());
        let mut defaulted = BOOL::default();
        // SAFETY: as in `owner`. A place stays null if there is nothing.
        unsafe {
            GetSecurityDescriptorDacl(self.0, &mut listed, &mut list, &mut defaulted)?;
            GetSecurityDescriptorSacl(self.0, &mut labelled, &mut label, &mut defaulted)?;
        }
        Ok((list, label))
    }

    /// Whom it lets do what. Rights are compared as they are written, and
    /// Windows writes its own names for the general ones (`GA`) when it makes
    /// something: a description that is to be found again names those (`FA`).
    pub fn access(&self) -> io::Result<Access> {
        let (list, label) = self.lists()?;
        // SAFETY: owner and lists are valid for as long as `self` lives.
        unsafe {
            Ok(Access {
                owner: text(self.owner()?)?,
                list: entries(list)?,
                label: entries(label)?,
            })
        }
    }

    /// What a function that creates something takes. It points to this
    /// descriptor, and so is of use only for as long as this lives. A handle
    /// that is made with it is not handed down to other programs.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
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

/// The text form of an identifier.
///
/// # Safety
///
/// `sid` has to be null or a valid identifier.
unsafe fn text(sid: PSID) -> io::Result<String> {
    if sid.0.is_null() {
        return Err(io::Error::other("there is no owner"));
    }
    let mut text = PWSTR::null();
    // SAFETY: a valid identifier by the contract above. The text is
    // allocated by Windows, copied, and freed the way it asks for.
    unsafe {
        ConvertSidToStringSidW(sid, &mut text)?;
        let copied = text.to_string();
        LocalFree(Some(HLOCAL(text.0.cast())));
        copied.map_err(io::Error::other)
    }
}

/// The user this process runs as. The same with and without administrator
/// rights, unlike the owner Windows gives by itself to what a process makes.
pub fn own_sid() -> io::Result<String> {
    // The structure and behind it the identifier it points to. Of a type
    // that is aligned as the structure has to be.
    const BYTES: usize = size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize;
    let mut answer = [0_usize; BYTES.div_ceil(size_of::<usize>())];
    let mut token = HANDLE::default();
    let mut length = 0;
    // SAFETY: the token is this process's own and is closed by its owner.
    // The buffer is as long as is said and aligned; after a call that worked
    // it begins with the structure, which points into the same buffer.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let _token = OwnedHandle::from_raw_handle(token.0);
        GetTokenInformation(
            token,
            TokenUser,
            Some(answer.as_mut_ptr().cast()),
            size_of_val(&answer) as u32,
            &mut length,
        )?;
        text((*answer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

/// Everything that decides who may use a thing. Two that are equal let in the
/// same programs.
#[derive(Debug, PartialEq, Eq)]
pub struct Access {
    owner: String,
    /// Nothing if there is no list, which lets everybody in, unlike one
    /// without entries.
    list: Option<Entries>,
    /// Nothing if it was not said.
    label: Option<Entries>,
}

/// The entries of a list, in their order, each as Windows keeps it.
type Entries = Vec<Vec<u8>>;

impl Access {
    /// What is in force for the pipe, or the other object of the kernel,
    /// that `handle` is open on. The handle has to be one that may read.
    pub fn to(handle: BorrowedHandle<'_>) -> io::Result<Self> {
        let what =
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION;
        Descriptor::of(HANDLE(handle.as_raw_handle()), SE_KERNEL_OBJECT, what)?.access()
    }
}

/// The entries of the list `list` points to; nothing if that is nowhere.
///
/// # Safety
///
/// `list` has to be null or point to a valid list.
unsafe fn entries(list: *const ACL) -> io::Result<Option<Entries>> {
    if list.is_null() {
        return Ok(None);
    }
    // SAFETY: a valid list by the contract above. Each entry begins with
    // a header that says how long the entry is.
    unsafe {
        let entry = |index| -> io::Result<Vec<u8>> {
            let mut entry = std::ptr::null_mut();
            GetAce(list, index, &mut entry)?;
            // Windows promises an entry after a call that worked. Nothing is
            // read through the pointer on the strength of that promise alone.
            let header = entry.cast_const().cast::<ACE_HEADER>();
            if header.is_null() {
                return Err(io::Error::other("Windows named no entry of the list"));
            }
            let length = (*header).AceSize;
            Ok(std::slice::from_raw_parts(header.cast::<u8>(), length.into()).to_vec())
        };
        let count = u32::from((*list).AceCount);
        (0..count).map(entry).collect::<io::Result<_>>().map(Some)
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsHandle;

    use windows::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};
    use windows::Win32::System::Threading::{CreateEventW, EVENT_ALL_ACCESS};
    use windows::core::PCWSTR;

    use super::*;

    /// Something with the access that `sddl` describes.
    fn made_with(sddl: &str) -> io::Result<OwnedHandle> {
        let access = Descriptor::new(sddl)?;
        // SAFETY: the attributes are valid for the call; the handle is ours.
        unsafe {
            let made = CreateEventW(Some(&access.attributes()), true, false, PCWSTR::null())?;
            Ok(OwnedHandle::from_raw_handle(made.0))
        }
    }

    #[test]
    fn what_is_in_force_is_what_was_described_and_nothing_else() {
        let own = own_sid().unwrap();
        assert!(own.starts_with("S-1-5-"), "{own}");
        let all = EVENT_ALL_ACCESS.0;
        let ours = format!("O:{own}D:P(A;;{all:#x};;;{own})S:(ML;;NW;;;ME)");
        let made = made_with(&ours).unwrap();
        let found = Access::to(made.as_handle()).unwrap();
        assert_eq!(found.owner, own);
        assert_eq!(found, Descriptor::new(&ours).unwrap().access().unwrap());
        for other in [
            // Another owner, one more who is let in, everybody (without a
            // list), nobody (a list without entries), a lower level, none.
            format!("O:SYD:P(A;;{all:#x};;;{own})S:(ML;;NW;;;ME)"),
            format!("O:{own}D:P(A;;{all:#x};;;{own})(A;;{all:#x};;;WD)S:(ML;;NW;;;ME)"),
            format!("O:{own}S:(ML;;NW;;;ME)"),
            format!("O:{own}D:PS:(ML;;NW;;;ME)"),
            format!("O:{own}D:P(A;;{all:#x};;;{own})S:(ML;;NW;;;LW)"),
            format!("O:{own}D:P(A;;{all:#x};;;{own})"),
        ] {
            let other = Descriptor::new(&other).unwrap().access().unwrap();
            assert_ne!(found, other);
        }
    }

    #[test]
    fn what_is_made_with_a_description_is_not_handed_down_to_other_programs() {
        let own = own_sid().unwrap();
        let made = made_with(&format!("D:(A;;GA;;;{own})")).unwrap();
        let mut flags = 0;
        // SAFETY: an open handle and a place for the result.
        unsafe { GetHandleInformation(HANDLE(made.as_raw_handle()), &mut flags) }.unwrap();
        assert_eq!(flags & HANDLE_FLAG_INHERIT.0, 0);
    }

    #[test]
    fn a_description_that_is_none_is_refused() {
        assert!(Descriptor::new("nobody").is_err());
    }
}
