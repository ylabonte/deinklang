//! Which of its messages the window gets on Windows, and when. The toolkit
//! would handle all of them itself; three kinds are not left to it as they
//! come.

/// The numbers Windows has for them (`winuser.h`).
pub const PAINT: u32 = 0x000F;
pub const SETTING_CHANGE: u32 = 0x001A;
pub const MOUSE_MOVE: u32 = 0x0200;
const LEFT_DOWN: u32 = 0x0201;
const LEFT_UP: u32 = 0x0202;
const RIGHT_DOWN: u32 = 0x0204;
const RIGHT_UP: u32 = 0x0205;
const MIDDLE_DOWN: u32 = 0x0207;
const MIDDLE_UP: u32 = 0x0208;
const EXTRA_DOWN: u32 = 0x020B;
const EXTRA_UP: u32 = 0x020C;
pub const MOUSE_LEAVE: u32 = 0x02A3;

/// Who gets a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Toolkit,
    /// The toolkit, but first it is told that the pointer has come to where
    /// the message says it is.
    ToolkitAfterTheMove,
    /// Only Windows, which does with it what it does for any window.
    Windows,
}

/// Who gets `message` while the screen is `locked` or not.
///
/// The news of a changed setting is kept from the toolkit, which would undo
/// the dark title bar.
///
/// Behind a locked screen so is the request to draw. Windows goes on sending
/// it there, and the toolkit draws a whole picture each time, for nobody. It
/// has to go to Windows: a request that nothing answers is sent again without
/// end. The window's own work goes on all the same. eframe asks for a picture
/// whenever a pass is due; if the request has not come back after a quarter of
/// a second, it runs the logic alone (`MISSED_REDRAW_TIMEOUT`), and closes the
/// window if that was asked for. This relies on that. No test can hold it, so
/// after an update of eframe it has to be tried on Windows, as the head of
/// `ci/vm/windows-trial.ps1` says.
///
/// With a button of the mouse comes the place where it was pressed or let go.
/// winit drops that, and egui goes by the last movement it was told of. If
/// Windows has not handed that out yet, a turn begins or ends short of where
/// the hand was. winit passes over a move to where the pointer is already, so
/// this costs nothing where all is in order.
pub fn way(message: u32, locked: bool) -> Way {
    match message {
        SETTING_CHANGE => Way::Windows,
        PAINT if locked => Way::Windows,
        LEFT_DOWN | LEFT_UP | RIGHT_DOWN | RIGHT_UP | MIDDLE_DOWN | MIDDLE_UP | EXTRA_DOWN
        | EXTRA_UP => Way::ToolkitAfterTheMove,
        _ => Way::Toolkit,
    }
}

/// Whether `message` brings the place of the pointer in the window along, and so
/// says that it is there. The wheel counts from the corner of the screen.
pub fn brings_the_pointer(message: u32) -> bool {
    message == MOUSE_MOVE || way(message, false) == Way::ToolkitAfterTheMove
}

/// A place right next to `place`, for the toolkit to hear of first when the
/// pointer is back in the window.
///
/// winit passes over a move to where the pointer was last, also if it has left
/// the window in between, and egui then does not know that it is back: a click
/// there does nothing (issue 67). That is no odd case after Windows has asked
/// for permission: the pointer has pressed a button of this window, the question
/// lies on top of it, and what is pressed next can be at the same place.
///
/// Both halves of the number are signed: the window can be left of the main
/// screen, or the pointer be held and outside.
pub fn beside(place: isize) -> isize {
    let across = place as u16 as i16;
    let next = across.checked_add(1).unwrap_or(across - 1);
    (place & !0xFFFF) | next as u16 as isize
}

/// Whether `message` shows that somebody is in front of the window, although it
/// was told at `locked_at` that the screen is locked. No button reaches it from
/// behind the lock, so if Windows has failed to say that the screen is
/// unlocked, the first click finds that out, and the window does not stand
/// still for good. Keys do not count: that of the shortcut that locks the
/// screen comes to the window as well, at about the same time.
///
/// A window that is slow to draw can have a press waiting from before the lock:
/// Windows hands out the news of the lock first. So the press has to be from
/// later. Both times are in milliseconds since the start of Windows, and begin
/// anew after 49 days.
pub fn somebody_is_there(message: u32, at: u32, locked_at: u32) -> bool {
    let later = at.wrapping_sub(locked_at) <= u32::MAX / 2;
    later && matches!(message, LEFT_DOWN | RIGHT_DOWN | MIDDLE_DOWN | EXTRA_DOWN)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something the window is told that is none of the three kinds:
    /// `WM_CLOSE`, `WM_SIZE`, `WM_KEYDOWN`, `WM_MOUSEWHEEL`.
    const OTHERS: [u32; 4] = [0x0010, 0x0005, 0x0100, 0x020A];

    #[test]
    fn behind_a_locked_screen_only_the_request_to_draw_is_kept_from_the_toolkit() {
        assert_eq!(way(PAINT, false), Way::Toolkit);
        assert_eq!(way(PAINT, true), Way::Windows);
        for locked in [false, true] {
            assert_eq!(way(SETTING_CHANGE, locked), Way::Windows);
            assert_eq!(way(MOUSE_MOVE, locked), Way::Toolkit);
            for message in OTHERS {
                assert_eq!(way(message, locked), Way::Toolkit, "{message:#x}");
            }
        }
    }

    #[test]
    fn every_button_brings_its_place_along_and_only_a_press_shows_that_somebody_is_there() {
        let buttons = [
            (LEFT_DOWN, LEFT_UP),
            (RIGHT_DOWN, RIGHT_UP),
            (MIDDLE_DOWN, MIDDLE_UP),
            (EXTRA_DOWN, EXTRA_UP),
        ];
        for (down, up) in buttons {
            assert_eq!(way(down, false), Way::ToolkitAfterTheMove, "{down:#x}");
            assert_eq!(way(up, false), Way::ToolkitAfterTheMove, "{up:#x}");
            assert!(somebody_is_there(down, 2, 1) && !somebody_is_there(up, 2, 1));
        }
        for message in OTHERS
            .into_iter()
            .chain([PAINT, SETTING_CHANGE, MOUSE_MOVE])
        {
            assert!(!somebody_is_there(message, 2, 1), "{message:#x}");
        }
    }

    #[test]
    fn a_pointer_that_is_back_is_told_of_with_a_place_next_to_its_own() {
        let place = |x: i16, y: i16| (x as u16 as isize) | ((y as u16 as isize) << 16);
        for (x, y) in [(30, 40), (0, 0), (-1, -1), (-300, 20), (i16::MAX, 7)] {
            let next = beside(place(x, y));
            let (across, down) = (next as u16 as i16, (next >> 16) as u16 as i16);
            assert_eq!(down, y);
            assert_eq!((i32::from(across) - i32::from(x)).abs(), 1, "{x}");
        }
        assert!(brings_the_pointer(MOUSE_MOVE));
        assert!(brings_the_pointer(LEFT_DOWN) && brings_the_pointer(LEFT_UP));
        for message in OTHERS.into_iter().chain([PAINT, MOUSE_LEAVE]) {
            assert!(!brings_the_pointer(message), "{message:#x}");
        }
    }

    #[test]
    fn a_press_from_before_the_lock_does_not_show_that_somebody_is_there() {
        // Also where the milliseconds begin anew in between.
        for locked_at in [5_000, 3, 0, u32::MAX] {
            let pressed = |after: i32| {
                somebody_is_there(LEFT_DOWN, locked_at.wrapping_add_signed(after), locked_at)
            };
            assert!(!pressed(-1) && !pressed(-400), "{locked_at}");
            assert!(
                pressed(0) && pressed(1) && pressed(3_600_000),
                "{locked_at}"
            );
        }
    }
}
