//! The end of the session, for a setup that works for the window. It has no
//! window anybody sees and no console handler Windows would tell of it (see
//! `super::services`), so it makes a window that is never shown: Windows asks
//! every such window before the user is logged off or the machine goes down.
//!
//! The answer while the setup works is "not yet", with a reason, which
//! Windows shows with the choice to go all the same. If the user does, the
//! audio services are started in the seconds that are left. A window for
//! messages only would not do: Windows does not ask those.

use std::io;
use std::sync::mpsc::channel;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, RegisterClassW,
    WINDOW_EX_STYLE, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::{HSTRING, w};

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

/// The window, which belongs to this thread and lasts as long as it.
fn make_window() -> windows::core::Result<HWND> {
    let name = w!("DeinklangSetupSession");
    // SAFETY: the names are constants, the function is one for messages, and
    // the module is the program itself.
    unsafe {
        let program = GetModuleHandleW(None)?.into();
        // If this fails, there is no window of the class either.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: program,
            lpszClassName: name,
            ..Default::default()
        });
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            name,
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
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SendMessageW};

    use super::*;

    /// All in one, because what is done is noted for the whole process.
    #[test]
    fn logging_off_is_asked_to_wait_until_the_work_is_done() {
        let window = make_window().unwrap();
        // SAFETY: the window is this thread's own and there until the end.
        unsafe {
            SendMessageW(window, WM_CLOSE, None, None);
            assert!(IsWindow(Some(window)).as_bool(), "the guard stays");
            assert_eq!(SendMessageW(window, WM_QUERYENDSESSION, None, None).0, 0);
            // The user has chosen to stay.
            SendMessageW(window, WM_ENDSESSION, Some(WPARAM(0)), None);
            assert!(!services::closing());
            // And then to go. No service was stopped, so none is started.
            SendMessageW(window, WM_QUERYENDSESSION, None, None);
            SendMessageW(window, WM_ENDSESSION, Some(WPARAM(1)), None);
            assert!(services::closing());
            services::done(0);
            assert_eq!(SendMessageW(window, WM_QUERYENDSESSION, None, None).0, 1);
        }
    }

    #[test]
    fn the_guard_is_up_when_the_work_begins() {
        guard().unwrap();
    }
}
