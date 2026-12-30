//! Where the window is that has the setup work, and bringing it to the front
//! once Windows' question is gone. When to do which is decided in
//! [`crate::helper`].
//!
//! Windows lets a program take the front only under conditions (Learn,
//! "SetForegroundWindow"): among others if it is in front itself, or if the last
//! input went to it. Right after the question that is the click that began the
//! job, unless the user has gone on somewhere else. Where they have, Windows
//! refuses, and that is right. So nothing here works its way around a refusal,
//! as by pretending that a key was pressed. A program cannot give itself the
//! permission either: `AllowSetForegroundWindow` is for one that has it and
//! hands it to another.
//!
//! The right is the process's, so it does not matter that this is called on the
//! thread that waits for the setup and not on the window's. Nor does that thread
//! wait here for the window to answer.
//!
//! On Windows only a small program has shown so far that this works.

use deinklang_service::attach::Sight;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GetForegroundWindow, IsIconic,
    IsWindow, SetForegroundWindow,
};

use crate::helper::Brought;

/// None if there is no such window, or not any more.
pub fn sight(window: HWND) -> Option<Sight> {
    // SAFETY: these only look, and take any number for a window.
    unsafe {
        if !IsWindow(Some(window)).as_bool() {
            None
        } else if IsIconic(window).as_bool() {
            Some(Sight::Minimised)
        } else if GetForegroundWindow() == window {
            Some(Sight::InFront)
        } else {
            Some(Sight::Behind)
        }
    }
}

/// Asks for the front, and looks whether the window is there. That can take
/// until its thread has seen to the change, which is not waited for here.
pub fn bring(window: HWND) -> Brought {
    // SAFETY: a window that is gone is refused.
    if !unsafe { SetForegroundWindow(window) }.as_bool() {
        Brought::Refused
    } else if sight(window) == Some(Sight::InFront) {
        Brought::InFront
    } else {
        Brought::NotSeenYet
    }
}

/// Has the window's button in the taskbar flash until the window is in front:
/// the same sign as for a job that is over.
pub fn flash(window: HWND) {
    let how = FLASHWINFO {
        cbSize: size_of::<FLASHWINFO>() as u32,
        hwnd: window,
        dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
        ..Default::default()
    };
    // SAFETY: the structure says how long it is and outlives the call. The
    // answer is how the window looked before.
    let _ = unsafe { FlashWindowEx(&how) };
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, ShowWindow,
        WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::w;

    use super::*;

    #[test]
    fn a_window_is_seen_where_it_is_and_brought_from_another_thread_without_waiting() {
        assert_eq!(sight(HWND::default()), None);
        // SAFETY: the texts are constants, and the class is Windows' own.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("a title"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                200,
                100,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        // SAFETY: the window is this thread's own and there.
        let _ = unsafe { ShowWindow(window, SW_SHOWMINNOACTIVE) };
        assert_eq!(sight(window), Some(Sight::Minimised));
        // SAFETY: as above.
        let _ = unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        assert!(matches!(
            sight(window),
            Some(Sight::Behind | Sight::InFront)
        ));

        // This thread hands out no messages meanwhile, as one that is in the
        // middle of a picture. Whether Windows lets the window come to the front
        // depends on what else is on the machine; it has to say which it was.
        let (tell, told) = channel();
        let number = window.0 as isize;
        std::thread::spawn(move || {
            let window = HWND(number as *mut _);
            let brought = bring(window);
            flash(window);
            tell.send((brought, sight(window))).unwrap();
        });
        let (brought, seen) = told.recv_timeout(Duration::from_secs(60)).unwrap();
        if brought == Brought::InFront {
            assert_eq!(seen, Some(Sight::InFront));
        }

        // SAFETY: as above.
        unsafe { DestroyWindow(window) }.unwrap();
        assert_eq!(sight(window), None);
        assert_eq!(bring(window), Brought::Refused);
    }
}
