//! Administrator rights and the two privileges the registry work needs.

use std::io;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, ERROR_NOT_ALL_ASSIGNED, GetLastError, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY,
    TokenElevation,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

/// A handle that is closed when dropped.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle is open and not used after this.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn token() -> io::Result<Owned> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle of this process and a place for the token.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES,
            &mut token,
        )?;
    }
    Ok(Owned(token))
}

/// Whether the program runs with administrator rights (elevated, in the
/// words of user account control).
pub fn is_elevated() -> bool {
    let Ok(token) = token() else {
        return false;
    };
    let mut elevation = TOKEN_ELEVATION::default();
    let mut length = 0;
    // SAFETY: the buffer is a `TOKEN_ELEVATION` and its size is passed.
    let asked = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut length,
        )
    };
    asked.is_ok() && elevation.TokenIsElevated != 0
}

/// Switches a privilege on that the program holds but that is off by
/// default, such as `SeRestorePrivilege` for an administrator.
pub fn enable_privilege(name: PCWSTR) -> io::Result<()> {
    let token = token()?;
    let mut privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: LUID::default(),
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: valid pointers for the duration of the calls.
    unsafe {
        LookupPrivilegeValueW(PCWSTR::null(), name, &mut privileges.Privileges[0].Luid)?;
        AdjustTokenPrivileges(token.0, false, Some(&privileges), 0, None, None)?;
        // The call succeeds also if the token does not hold the privilege,
        // and says so here.
        if GetLastError() == ERROR_NOT_ALL_ASSIGNED {
            return Err(io::Error::from_raw_os_error(
                ERROR_NOT_ALL_ASSIGNED.0 as i32,
            ));
        }
    }
    Ok(())
}

/// Starts `program` with administrator rights, which makes Windows ask the
/// user, waits for it and returns its exit code.
pub fn run_elevated(program: &Path, arguments: &str) -> io::Result<u32> {
    let program = HSTRING::from(program);
    let arguments = HSTRING::from(arguments);
    let mut execution = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // Keeps the process handle, to wait for.
        fMask: SEE_MASK_NOCLOSEPROCESS,
        // The verb that asks for elevation (Learn, "Launching
        // applications": ShellExecuteEx).
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the structure and the strings it points to are valid for the
    // duration of the call; the process handle is closed by `Owned`.
    unsafe {
        ShellExecuteExW(&mut execution)?;
        let process = Owned(execution.hProcess);
        WaitForSingleObject(process.0, INFINITE);
        let mut code = 1;
        GetExitCodeProcess(process.0, &mut code)?;
        Ok(code)
    }
}
