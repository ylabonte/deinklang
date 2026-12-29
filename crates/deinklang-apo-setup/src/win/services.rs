//! The Windows service manager behind [`crate::services::Manager`], and
//! what happens when the console window is closed while the audio services
//! are stopped.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_MORE_DATA, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_NOT_ACTIVE,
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

use crate::services::{AUDIO, Answer, BUILDER, ConsoleEvent, Manager, Sound, Work, console_event};
use crate::text;
use crate::wrap::Wrapped;

/// How long a service gets to stop or start.
const PATIENCE: Duration = Duration::from_secs(30);

/// How long a closing program has to get the audio services going. Windows
/// ends it five seconds after the window was closed (Learn, "HandlerRoutine
/// callback function").
const LAST_MOMENTS: Duration = Duration::from_secs(4);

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

fn wait_for(
    service: &Handle,
    name: &str,
    wanted: SERVICE_STATUS_CURRENT_STATE,
    what: &str,
) -> io::Result<()> {
    let start = Instant::now();
    while state(service)? != wanted {
        if start.elapsed() > PATIENCE {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("service {name} did not {what} within {PATIENCE:?}"),
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Asks a service to start, without waiting for it.
fn request_start(service: &Handle, name: &str) -> io::Result<()> {
    // SAFETY: no arguments for the service.
    match unsafe { StartServiceW(service.0, None) } {
        Ok(()) => Ok(()),
        Err(error) if error.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Ok(()),
        Err(error) => Err(io::Error::other(format!("starting {name}: {error}"))),
    }
}

/// A connection to the service manager of this machine.
pub struct ServiceManager(Handle);

impl ServiceManager {
    pub fn connect() -> io::Result<Self> {
        // SAFETY: no pointers but the two that may be null.
        let manager =
            unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }?;
        Ok(Self(Handle(manager)))
    }

    /// Whether the machine has sound. Every user may ask that.
    pub fn sound(&self) -> io::Result<Sound> {
        let look = |name| -> io::Result<Option<bool>> {
            let service = open_for(&self.0, name, SERVICE_QUERY_STATUS)?;
            Ok(match state(&service)? {
                SERVICE_RUNNING => Some(true),
                SERVICE_STOPPED => Some(false),
                _ => None,
            })
        };
        Ok(Sound::of([look(BUILDER)?, look(AUDIO)?]))
    }
}

impl Manager for ServiceManager {
    fn is_stopped(&mut self, name: &str) -> io::Result<bool> {
        Ok(state(&open(&self.0, name)?)? == SERVICE_STOPPED)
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

    fn stop(&mut self, name: &str) -> io::Result<()> {
        if closing() {
            return Err(io::Error::other("the program is being closed"));
        }
        let service = open(&self.0, name)?;
        STOPPED_SOMETHING.store(true, Ordering::SeqCst);
        // One that is stopping already (stopping what it depends on can
        // do that) takes no second request.
        if state(&service)? != SERVICE_STOP_PENDING {
            let mut status = SERVICE_STATUS::default();
            // SAFETY: a place for the status.
            match unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } {
                Ok(()) => {}
                Err(error) if error.code() == ERROR_SERVICE_NOT_ACTIVE.to_hresult() => {}
                Err(error) => return Err(io::Error::other(format!("stopping {name}: {error}"))),
            }
        }
        wait_for(&service, name, SERVICE_STOPPED, "stop")
    }

    fn start(&mut self, name: &str) -> io::Result<()> {
        let service = open(&self.0, name)?;
        request_start(&service, name)?;
        wait_for(&service, name, SERVICE_RUNNING, "start")
    }
}

/// What the handler goes by.
static WORK: Work = Work::new();

/// Set when the console window is closing or the session ends: nothing may stop the audio
/// services any more.
static CLOSING: AtomicBool = AtomicBool::new(false);

/// Set once this program asked a service to stop. Before that, services
/// that do not run are not this program's doing, and not its business.
static STOPPED_SOMETHING: AtomicBool = AtomicBool::new(false);

/// Whether the console window is closing, or the session ends, and the
/// program is about to be ended.
pub fn closing() -> bool {
    CLOSING.load(Ordering::SeqCst)
}

/// Gets the audio services going again in the moments a closing program
/// has left: asks for the audio service, which makes the service manager
/// start the endpoint builder it depends on first, and asks again while a
/// service is still on its way down.
fn start_audio_at_once() {
    let Ok(manager) = ServiceManager::connect() else {
        return;
    };
    let begun = Instant::now();
    while begun.elapsed() < LAST_MOMENTS {
        let asked = open(&manager.0, AUDIO).and_then(|service| {
            request_start(&service, AUDIO)?;
            state(&service)
        });
        let builder = open(&manager.0, BUILDER).and_then(|service| state(&service));
        let coming = |state: SERVICE_STATUS_CURRENT_STATE| {
            state == SERVICE_RUNNING || state == SERVICE_START_PENDING
        };
        if asked.is_ok_and(coming) && builder.is_ok_and(coming) {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Called by Windows, on a thread of its own, when something happens to
/// the console window. What to do about it is [`Work::answer`]'s to say.
///
/// The work on the main thread goes on meanwhile. It asks [`closing`]
/// before it stops a service; a stop that was asked for a moment before
/// the window closed is waited out by [`start_audio_at_once`].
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
        CLOSING.store(true, Ordering::SeqCst);
        if STOPPED_SOMETHING.load(Ordering::SeqCst) {
            start_audio_at_once();
        }
    })
}

/// Whether the user may log off without waiting for this program.
pub fn may_go() -> bool {
    WORK.may_go()
}

/// The user logs off or the machine goes down, now: the same as a console
/// window that is closed. Windows ends the program when this returns.
pub fn session_ends() {
    if let Answer::End(code) = answer(ConsoleEvent::Closing) {
        std::process::exit(code.into());
    }
}

/// From here on Ctrl-C does not end the program, and closing its window
/// starts the audio services first. Until [`done`] is called: then either
/// ends it at once.
pub fn guard_console() -> io::Result<()> {
    // SAFETY: the handler is a function that lives as long as the program.
    unsafe { SetConsoleCtrlHandler(Some(on_console_event), true) }?;
    Ok(())
}

/// The work is done. However the program ends from here on, it ends with
/// this exit code.
pub fn done(code: u8) {
    WORK.done(code);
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
