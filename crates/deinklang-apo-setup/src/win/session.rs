//! The end of the session, for a setup that works for the window. It has no
//! window anybody sees and no console handler Windows would tell of it (see
//! `super::services`), so it makes a window that is never shown: Windows asks
//! every such window before the user is logged off or the machine goes down.
//!
//! The answer while the setup works is "not yet", with a reason, which
//! Windows shows with the choice to go all the same. If the user does, the
//! audio services are started in the moments that are left. A window for
//! messages only would not do: Windows does not ask those.
//!
//! What was seen on Windows 11 (build 26100), logging off, restarting and
//! shutting down:
//!
//! * Windows fills the screen with "Closing 1 app and signing out" (or
//!   "restarting", "shutting down"), names Deinklang and shows the reason
//!   ([`text::SESSION_WAITS`]), with the buttons "Sign out anyway" and
//!   "Cancel". It waited 25 seconds and more without ending anything. Once the
//!   setup is done, it goes on by itself.
//! * After "anyway" there is about **one second** from `WM_ENDSESSION` to the end
//!   of the program (0.95 to 1.02 in five runs).
//! * If the end is forced (`EWX_FORCE`, one run) the answer is not waited for,
//!   and there are about five seconds.
//! * The program is gone within 0.1 seconds once the message is answered.
//! * An audio service that was held up before it took up its stop, and let go
//!   0.5 and 0.8 seconds after "anyway", was asked to start about 25
//!   milliseconds after it had stopped, and there was sound after the next
//!   sign-in. One let go after 2.5 seconds stayed stopped.
//!
//! Which of the two it is could be told from `ENDSESSION_CRITICAL`: with a
//! forced end `WM_QUERYENDSESSION` has it already, otherwise only
//! `WM_ENDSESSION`. Nothing goes by it, because nothing would be done
//! differently: the sound is asked for at once and until it comes
//! (`Work::rescue` in `crate::services`), and there is nothing else worth
//! beginning, not even with five seconds (`crate::ending`). An audio service
//! that takes longer to stop than Windows waits stays stopped, and nobody
//! starts it when the user logs on again.

use std::io;
use std::sync::mpsc::channel;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, RegisterClassW,
    WINDOW_EX_STYLE, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::services;
use crate::text;

/// From here on the end of the session is noticed. Returns once it is.
pub fn guard() -> io::Result<()> {
    let (tell, made) = channel();
    std::thread::Builder::new().spawn(move || {
        let window = make_window();
        let there = window.is_ok();
        let _ = tell.send(window.map(|_| ()));
        if there {
            hand_out_messages();
        }
    })?;
    let made = made.recv().map_err(io::Error::other)?;
    Ok(made?)
}

/// What the window is known by.
const CLASS: PCWSTR = w!("DeinklangSetupSession");

/// The window, which belongs to this thread and lasts as long as it.
fn make_window() -> windows::core::Result<HWND> {
    // SAFETY: the names are constants, the function is one for messages, and
    // the module is the program itself.
    unsafe {
        let program = GetModuleHandleW(None)?.into();
        // If this fails, there is no window of the class either.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: program,
            lpszClassName: CLASS,
            ..Default::default()
        });
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            w!("Deinklang"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(program),
            None,
        )
    }
}

fn hand_out_messages() {
    let mut message = MSG::default();
    // SAFETY: the calls fill a structure of ours and pass it on. The first
    // gives -1 for an error.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_QUERYENDSESSION if services::WORK.may_go() => LRESULT(1),
        WM_QUERYENDSESSION => {
            // SAFETY: the window is this thread's own. Without a reason
            // Windows may not wait for a program that shows no window; then
            // the next message comes at once.
            let _ =
                unsafe { ShutdownBlockReasonCreate(window, &HSTRING::from(text::SESSION_WAITS)) };
            LRESULT(0)
        }
        WM_ENDSESSION => {
            if w.0 != 0 {
                // Windows ends the program once this returns.
                services::session_ends();
            } else {
                // The user has stayed.
                // SAFETY: as above.
                let _ = unsafe { ShutdownBlockReasonDestroy(window) };
            }
            LRESULT(0)
        }
        // From `taskkill`, say. The window would go and with it the guard.
        WM_CLOSE => LRESULT(0),
        // SAFETY: the arguments are passed on as they came.
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsWindow, SMTO_NORMAL, SendMessageTimeoutW,
    };

    use super::*;

    /// What the window answers, asked from another thread as Windows does. A
    /// window that has gone or that nobody tends has no answer.
    fn ask(window: HWND, message: u32, w: usize) -> usize {
        let mut answer = 0;
        // SAFETY: a window that has gone is refused, and the answer has its
        // place until the call returns.
        let answered = unsafe {
            let (w, l) = (WPARAM(w), LPARAM(0));
            SendMessageTimeoutW(
                window,
                message,
                w,
                l,
                SMTO_NORMAL,
                10_000,
                Some(&mut answer),
            )
        };
        assert_ne!(answered.0, 0, "no answer to message {message:#x}");
        answer
    }

    /// All in one, because what is done is noted for the whole process.
    #[test]
    fn logging_off_is_asked_to_wait_until_the_work_is_done() {
        guard().unwrap();
        // SAFETY: the name is a constant.
        let window = unsafe { FindWindowW(CLASS, None) }.unwrap();
        ask(window, WM_CLOSE, 0);
        // SAFETY: takes any handle.
        let there = unsafe { IsWindow(Some(window)) };
        assert!(there.as_bool(), "the guard stays");
        assert_eq!(ask(window, WM_QUERYENDSESSION, 0), 0);
        // The user has chosen to stay.
        ask(window, WM_ENDSESSION, 0);
        assert!(!services::WORK.closing());
        // And then to go. No service was stopped, so none is started.
        assert_eq!(ask(window, WM_QUERYENDSESSION, 0), 0);
        ask(window, WM_ENDSESSION, 1);
        assert!(services::WORK.closing());
        // The program would wait to be ended.
        assert!(!services::WORK.done(0));
        assert_eq!(ask(window, WM_QUERYENDSESSION, 0), 1);
    }
}
