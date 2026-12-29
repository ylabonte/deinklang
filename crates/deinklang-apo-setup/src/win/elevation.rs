//! Administrator rights and the two privileges the registry work needs.

use std::io;
use std::path::Path;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_NOT_ALL_ASSIGNED, GetLastError, HANDLE, HWND, LUID, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY,
    TokenElevation,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessId, OpenProcessToken, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};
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

/// A program that was started.
pub struct Process(Owned);

impl Process {
    /// The number of the process; 0, which no program has, if Windows does
    /// not say.
    pub fn number(&self) -> u32 {
        // SAFETY: the handle is open.
        unsafe { GetProcessId(self.0.0) }
    }

    /// Waits for the program to end, but no longer than `time`, in
    /// milliseconds. Its exit code if it has ended.
    pub fn wait(&self, time: u32) -> io::Result<Option<u32>> {
        let mut code = 1;
        // SAFETY: the handle is open, and there is a place for the code.
        unsafe {
            match WaitForSingleObject(self.0.0, time) {
                WAIT_OBJECT_0 => GetExitCodeProcess(self.0.0, &mut code)?,
                WAIT_TIMEOUT => return Ok(None),
                _ => return Err(io::Error::last_os_error()),
            }
        }
        Ok(Some(code))
    }
}

/// How a program is started with administrator rights.
pub enum Shown {
    /// In a window of its own, from a terminal.
    InItsWindow,
    /// Out of sight, for the window it is handed, in front of which Windows
    /// puts its question. Nor does Windows say anything of its own if that
    /// fails.
    Hidden(HWND),
}

/// Starts `program` with administrator rights, which makes Windows ask the
/// user, and returns once they have answered.
pub fn start_elevated(program: &Path, arguments: &str, shown: &Shown) -> io::Result<Process> {
    let program = HSTRING::from(program);
    let arguments = HSTRING::from(arguments);
    let (owner, show, quietly) = match shown {
        Shown::InItsWindow => (HWND::default(), SW_SHOWNORMAL, 0),
        // The first because the thread that calls this hands out no
        // messages and nothing may be left to do behind its back.
        Shown::Hidden(owner) => (*owner, SW_HIDE, SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI),
    };
    let mut execution = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // Keeps the process handle, to wait for.
        fMask: SEE_MASK_NOCLOSEPROCESS | quietly,
        hwnd: owner,
        // The verb that asks for elevation (Learn, "Launching
        // applications": ShellExecuteEx).
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: show.0,
        ..Default::default()
    };
    // SAFETY: the structure and the strings it points to are valid for the
    // duration of the call; the process handle is closed by `Owned`.
    unsafe { ShellExecuteExW(&mut execution) }?;
    if execution.hProcess.is_invalid() {
        return Err(io::Error::other("Windows names no process"));
    }
    Ok(Process(Owned(execution.hProcess)))
}
