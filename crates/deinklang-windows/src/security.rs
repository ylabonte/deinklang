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
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PWSTR};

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

/// The owner of what a handle is open on.
pub(crate) struct OwnerOf {
    /// Where the identifier is.
    _descriptor: Descriptor,
    sid: PSID,
}

impl OwnerOf {
    /// Asks for the owner of what `handle` is open on, which is of the
    /// kind `kind`. The handle has to carry `READ_CONTROL`.
    pub(crate) fn new(handle: HANDLE, kind: SE_OBJECT_TYPE) -> io::Result<Self> {
        let mut sid = PSID::default();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: an open handle and two places for results. The owner
        // points into the descriptor, which is ours to free and is freed
        // when both go.
        done(unsafe {
            GetSecurityInfo(
                handle,
                kind,
                OWNER_SECURITY_INFORMATION,
                Some(&mut sid),
                None,
                None,
                None,
                Some(&mut descriptor),
            )
        })?;
        Ok(Self {
            _descriptor: Descriptor(descriptor),
            sid,
        })
    }

    /// The identifier, which may be null and is valid while `self` lives.
    pub(crate) fn sid(&self) -> PSID {
        self.sid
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

/// The user that owns the pipe, or the other object of the kernel, that
/// `handle` is open on. The handle has to be one that may read.
pub fn owner_sid(handle: BorrowedHandle<'_>) -> io::Result<String> {
    let owner = OwnerOf::new(HANDLE(handle.as_raw_handle()), SE_KERNEL_OBJECT)?;
    // SAFETY: valid for as long as `owner` lives.
    unsafe { text(owner.sid()) }
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsHandle;

    use windows::Win32::System::Threading::CreateEventW;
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
    fn the_owner_is_the_user_that_was_named() {
        let own = own_sid().unwrap();
        assert!(own.starts_with("S-1-5-"), "{own}");
        let made = made_with(&format!("O:{own}D:(A;;GA;;;{own})")).unwrap();
        assert_eq!(owner_sid(made.as_handle()).unwrap(), own);
    }

    #[test]
    fn a_description_that_is_none_is_refused() {
        assert!(Descriptor::new("nobody").is_err());
    }
}
