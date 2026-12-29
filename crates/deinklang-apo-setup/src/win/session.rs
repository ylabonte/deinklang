//! The end of the session, for a setup that works for the window. It has no
//! window anybody sees and no console handler Windows would tell of it (see
//! `super::services`), so it makes a window that is never shown: Windows asks
//! every such window before the user is logged off or the machine goes down.
//!
//! The answer while the setup works is "not yet", with a reason, which
//! Windows shows with the choice to go all the same. If the user does, the
//! audio services are started in the seconds that are left. A window for
//! messages only would not do: Windows does not ask those.
//!
//! None of this has been seen at a real end of a session on Windows yet: the
//! test below sends the messages itself, so it shows neither that Windows
//! sends them nor how many seconds it leaves.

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
        WM_QUERYENDSESSION if services::may_go() => LRESULT(1),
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
        assert!(!services::closing());
        // And then to go. No service was stopped, so none is started.
        assert_eq!(ask(window, WM_QUERYENDSESSION, 0), 0);
        ask(window, WM_ENDSESSION, 1);
        assert!(services::closing());
        services::done(0);
        assert_eq!(ask(window, WM_QUERYENDSESSION, 0), 1);
    }
}
