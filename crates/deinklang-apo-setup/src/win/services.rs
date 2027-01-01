//! The Windows service manager behind [`crate::services::Manager`], and
//! how the program hears that its console window is closed. What is done about
//! that, and in which order, is in [`crate::services`] and [`crate::ending`].

use std::io::{self, Write};
use std::time::{Duration, Instant};

use deinklang_service::attach::Outcome;
use windows::Win32::Foundation::{
    ERROR_DEPENDENT_SERVICES_RUNNING, ERROR_INVALID_SERVICE_CONTROL, ERROR_MORE_DATA,
    ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_CANNOT_ACCEPT_CTRL, ERROR_SERVICE_NOT_ACTIVE,
    WIN32_ERROR,
};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, ENUM_SERVICE_STATUSW, EnumDependentServicesW,
    OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE, SC_MANAGER_CONNECT,
    SERVICE_ACTIVE, SERVICE_CONTROL_STOP, SERVICE_ENUMERATE_DEPENDENTS, SERVICE_QUERY_STATUS,
    SERVICE_RUNNING, SERVICE_START, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STOP, SERVICE_STOP_PENDING, SERVICE_STOPPED,
    StartServiceW,
};
use windows::core::{BOOL, HSTRING, PCWSTR};

use crate::exit_code;
use crate::services::{
    AUDIO, Answer, Asked, BUILDER, ConsoleEvent, Manager, NEXT_LOOK, PATIENCE, Sound, State, Work,
    console_event,
};
use crate::text;
use crate::wrap::Wrapped;

/// After how long a program whose last moments have begun ends by itself,
/// counted from where its main thread has come to its next change and the
/// other one is through with the sound ([`crate::ending`]). What the main
/// thread is in the middle of comes first: a service that is starting has up to
/// [`PATIENCE`], a recording goes on to its end, and a service that hangs while
/// it takes up a stop holds the request for it (`request_stop`).
///
/// A closed console window ends the program within five seconds (Learn,
/// "HandlerRoutine callback function"), the end of the session as
/// `super::session` says. But a message that says that the session ends can
/// come from a program that does not go through with it, and then nobody would
/// release the setup's lock.
const LONGER_THAN_THE_LAST_MOMENTS: Duration = Duration::from_secs(10);

/// A handle of the service manager, closed when dropped.
struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is open and not used after this.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

/// Opens a service to stop and to start it.
fn open(manager: &Handle, name: &str) -> io::Result<Handle> {
    let access = SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS | SERVICE_ENUMERATE_DEPENDENTS;
    open_for(manager, name, access)
}

fn open_for(manager: &Handle, name: &str, access: u32) -> io::Result<Handle> {
    // SAFETY: the name is valid for the duration of the call.
    let service = unsafe { OpenServiceW(manager.0, &HSTRING::from(name), access) }
        .map_err(|error| io::Error::other(format!("service {name}: {error}")))?;
    Ok(Handle(service))
}

fn state(service: &Handle) -> io::Result<SERVICE_STATUS_CURRENT_STATE> {
    let mut status = SERVICE_STATUS::default();
    // SAFETY: a place for the status.
    unsafe { QueryServiceStatus(service.0, &mut status) }?;
    Ok(status.dwCurrentState)
}

fn wait_until_running(service: &Handle, name: &str) -> io::Result<()> {
    let start = Instant::now();
    while state(service)? != SERVICE_RUNNING {
        if start.elapsed() > PATIENCE {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("service {name} did not start within {PATIENCE:?}"),
            ));
        }
        std::thread::sleep(NEXT_LOOK);
    }
    Ok(())
}

/// Asks a service to start, without waiting for it. Returns whether it was
/// down: one that is still stopping counts as running for Windows.
fn request_start(service: &Handle, name: &str) -> io::Result<bool> {
    // SAFETY: no arguments for the service.
    match unsafe { StartServiceW(service.0, None) } {
        Ok(()) => Ok(true),
        Err(error) if error.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Ok(false),
        Err(error) => Err(io::Error::other(format!("starting {name}: {error}"))),
    }
}

/// A connection to the service manager of this machine, and since when.
pub struct ServiceManager(Handle, Instant);

impl ServiceManager {
    pub fn connect() -> io::Result<Self> {
        // SAFETY: no pointers but the two that may be null.
        let manager =
            unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }?;
        Ok(Self(Handle(manager), Instant::now()))
    }

    /// Whether the machine has sound. Every user may ask that.
    pub fn sound(&self) -> io::Result<Sound> {
        self.services().map(Sound::of)
    }

    /// The builder and the audio service, each as [`Sound::of`] takes it.
    pub fn services(&self) -> io::Result<[Option<bool>; 2]> {
        let look = |name| -> io::Result<Option<bool>> {
            let service = open_for(&self.0, name, SERVICE_QUERY_STATUS)?;
            Ok(match state(&service)? {
                SERVICE_RUNNING => Some(true),
                SERVICE_STOPPED => Some(false),
                _ => None,
            })
        };
        Ok([look(BUILDER)?, look(AUDIO)?])
    }
}

impl Manager for ServiceManager {
    fn state(&mut self, name: &str) -> io::Result<State> {
        Ok(match state(&open(&self.0, name)?)? {
            SERVICE_STOPPED => State::Stopped,
            SERVICE_START_PENDING => State::Starting,
            SERVICE_RUNNING => State::Running,
            // Or on its way to or from a pause, which neither of the audio
            // services knows. It does not run either.
            _ => State::Stopping,
        })
    }

    fn active_dependents(&mut self, name: &str) -> io::Result<Vec<String>> {
        let service = open(&self.0, name)?;
        let mut needed = 0_u32;
        let mut count = 0_u32;
        // SAFETY: no buffer; the call says how large one has to be.
        let asked = unsafe {
            EnumDependentServicesW(service.0, SERVICE_ACTIVE, None, 0, &mut needed, &mut count)
        };
        match asked {
            Ok(()) => return Ok(Vec::new()),
            Err(error) if error.code() == ERROR_MORE_DATA.to_hresult() => {}
            Err(error) => return Err(error.into()),
        }
        // Words rather than bytes: the entries hold pointers and have to
        // be aligned like them.
        let mut buffer = vec![0_u64; (needed as usize).div_ceil(8)];
        let entries = buffer.as_mut_ptr().cast::<ENUM_SERVICE_STATUSW>();
        // SAFETY: the buffer is at least `needed` bytes long; the call
        // fills in `count` entries whose names point into it.
        unsafe {
            EnumDependentServicesW(
                service.0,
                SERVICE_ACTIVE,
                Some(entries),
                needed,
                &mut needed,
                &mut count,
            )?;
            std::slice::from_raw_parts(entries, count as usize)
                .iter()
                .map(|entry| entry.lpServiceName.to_string().map_err(io::Error::other))
                .collect()
        }
    }

    fn request_stop(&mut self, name: &str) -> io::Result<Asked> {
        let service = open(&self.0, name)?;
        // One that is stopping already (stopping what it depends on can
        // do that) takes no second request.
        if state(&service)? == SERVICE_STOP_PENDING {
            return Ok(Asked::Taken);
        }
        let mut status = SERVICE_STATUS::default();
        // Returns only once the service has taken the request up. With one that
        // was held in the middle of that, it took the 2 to 20 seconds until the
        // service was let go. The sound does not depend on it: the thread that
        // starts it is another.
        // SAFETY: a place for the status.
        match unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } {
            Ok(()) => Ok(Asked::Taken),
            Err(error) => {
                let is = |code: WIN32_ERROR| error.code() == code.to_hresult();
                let reason = io::Error::other(format!("stopping {name}: {error}"));
                // What was seen of these, and what is only documented, is at
                // `crate::services::stop`.
                if is(ERROR_SERVICE_NOT_ACTIVE)
                    || is(ERROR_SERVICE_CANNOT_ACCEPT_CTRL)
                    || is(ERROR_DEPENDENT_SERVICES_RUNNING)
                {
                    Ok(Asked::NotYet(reason))
                } else if is(ERROR_INVALID_SERVICE_CONTROL) {
                    Ok(Asked::Refused(reason))
                } else {
                    Err(reason)
                }
            }
        }
    }

    fn start(&mut self, name: &str) -> io::Result<()> {
        let service = open(&self.0, name)?;
        request_start(&service, name)?;
        wait_until_running(&service, name)
    }

    fn request_start(&mut self, name: &str) -> io::Result<bool> {
        request_start(&open(&self.0, name)?, name)
    }

    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }

    fn now(&self) -> Duration {
        self.1.elapsed()
    }
}

/// What the handler goes by, and the thread that works.
pub static WORK: Work = Work::new();

/// Called by Windows, on a thread of its own, when something happens to
/// the console window. What to do about it is [`Work::answer`]'s to say.
///
/// The main thread begins nothing more meanwhile ([`crate::ending`]). A stop
/// that it asked for a moment before is waited out by [`Work::rescue`], and by
/// nobody else.
///
/// Logging off and shutting down do not get here in a program that loads
/// `user32.dll`, as this one does through the shell (Learn,
/// "SetConsoleCtrlHandler", remarks). A setup that works for the window
/// learns of them all the same (`super::session`). For any other, a shutdown
/// starts the services with the next boot; after a logoff in the middle of
/// the work it takes a restart or `net start audiosrv`, which is what the
/// setup says before it begins.
unsafe extern "system" fn on_console_event(code: u32) -> BOOL {
    let Some(event) = console_event(code) else {
        return false.into();
    };
    match answer(event) {
        Answer::GoOn => {
            // A console that is gone cannot be told.
            let mut errors = io::stderr();
            let _ = writeln!(
                Wrapped::new(&mut errors, super::console_width()),
                "{}",
                text::NOT_STOPPING
            );
            // Handled: the program goes on.
            true.into()
        }
        // Left to Windows, the exit code would be Windows' own.
        Answer::End(code) => std::process::exit(code.into()),
        // Not handled: Windows ends the program.
        Answer::LetGo => false.into(),
    }
}

fn answer(event: ConsoleEvent) -> Answer {
    WORK.answer(event, || {
        if let Ok(mut manager) = ServiceManager::connect() {
            WORK.rescue(&mut manager);
        }
    })
}

/// For the main thread, once the last moments of the program have begun: waits
/// for Windows, or the other thread, to end it.
pub fn wait_for_the_end() -> ! {
    std::thread::sleep(LONGER_THAN_THE_LAST_MOMENTS);
    let stopped = exit_code::exit_code(Outcome::Stopped);
    std::process::exit(WORK.code().unwrap_or(stopped).into());
}

/// The user logs off or the machine goes down, now: the same as a console
/// window that is closed. Windows ends the program when this returns.
pub fn session_ends() {
    if let Answer::End(code) = answer(ConsoleEvent::Closing) {
        std::process::exit(code.into());
    }
}

/// From here on Ctrl-C does not end the program, and closing its window
/// starts the audio services first. Until [`Work::done`]: then either ends it
/// at once.
pub fn guard_console() -> io::Result<()> {
    // SAFETY: the handler is a function that lives as long as the program.
    unsafe { SetConsoleCtrlHandler(Some(on_console_event), true) }?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_uses_the_machine_may_ask_whether_it_has_sound() {
        // A server may have the services and not run them.
        ServiceManager::connect().unwrap().sound().unwrap();
    }
}
