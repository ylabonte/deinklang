//! Where on the screen the window opens on Windows. The toolkit keeps it
//! no larger than the screen, but part of the screen is the taskbar's. And
//! when it is to be put there again.

use std::sync::atomic::{AtomicBool, Ordering};

/// The edges of a window or of a part of the screen, in pixels. Those of a
/// screen to the left of the main one are negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edges {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// The place for a `window` with its frame, so that it is inside `room`:
/// where it is if it fits there, else moved, and made smaller if there is
/// no other way.
pub fn within(window: Edges, room: Edges) -> Edges {
    let (left, right) = along((window.left, window.right), (room.left, room.right));
    let (top, bottom) = along((window.top, window.bottom), (room.top, room.bottom));
    Edges {
        left,
        top,
        right,
        bottom,
    }
}

/// The same for one of the two directions.
fn along(window: (i32, i32), room: (i32, i32)) -> (i32, i32) {
    let length = (window.1 - window.0).min(room.1 - room.0);
    let start = window.0.min(room.1 - length).max(room.0);
    (start, start + length)
}

/// What Windows tells a window of the screen it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// The scale has changed, and the window has grown or shrunk with it.
    Scale,
    /// The taskbar leaves more or less of the screen than before.
    Room,
}

/// When a window that is open is to be fitted into the screen again: after
/// a change of the scale. The taskbar grows with it as well, and that can
/// come later, so the change of the room that follows counts too. No other
/// does: a window that the user has pushed over the edge is to stay there
/// when the taskbar changes.
pub struct Refit {
    /// Whether the scale has changed and the room not yet.
    scaled: AtomicBool,
}

impl Refit {
    pub const fn new() -> Self {
        Self {
            scaled: AtomicBool::new(false),
        }
    }

    /// Whether to fit the window after `news`. `placed_by_others` says that
    /// it is maximised, or being moved by the user, or the like: then it is
    /// left alone.
    pub fn is_due(&self, news: News, placed_by_others: bool) -> bool {
        let scaled = match news {
            News::Scale => {
                self.scaled.store(!placed_by_others, Ordering::Relaxed);
                true
            }
            News::Room => self.scaled.swap(false, Ordering::Relaxed),
        };
        scaled && !placed_by_others
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn edges(left: i32, top: i32, right: i32, bottom: i32) -> Edges {
        Edges {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn a_window_opens_beside_the_taskbar_and_not_behind_it() {
        // 1920x1080 with the taskbar at the bottom, at 150 %.
        let room = edges(0, 0, 1920, 1008);
        // It fits.
        let small = edges(100, 50, 1100, 900);
        assert_eq!(within(small, room), small);
        // It is too high: it takes all the height there is.
        let high = edges(78, 78, 1780, 1334);
        assert_eq!(within(high, room), edges(78, 0, 1780, 1008));
        // It would fit further up and to the left.
        let low = edges(1000, 300, 2000, 1100);
        assert_eq!(within(low, room), edges(920, 208, 1920, 1008));
    }

    #[test]
    fn a_window_is_fitted_after_a_change_of_the_scale_and_the_taskbars_answer_to_it() {
        let refit = Refit::new();
        // The taskbar was moved: the window stays.
        assert!(!refit.is_due(News::Room, false));
        assert!(refit.is_due(News::Scale, false));
        assert!(refit.is_due(News::Room, false));
        assert!(!refit.is_due(News::Room, false));
    }

    #[test]
    fn a_window_that_is_maximised_or_being_moved_is_left_alone() {
        let refit = Refit::new();
        // Dragged to a screen of another scale: no taskbar grows by that.
        assert!(!refit.is_due(News::Scale, true));
        assert!(!refit.is_due(News::Room, false));
        assert!(refit.is_due(News::Scale, false));
        assert!(!refit.is_due(News::Room, true));
    }

    #[test]
    fn a_taskbar_at_the_top_and_a_screen_to_the_left_are_minded_too() {
        let room = edges(-1920, 72, 0, 1080);
        let window = edges(-2000, 0, -300, 900);
        assert_eq!(within(window, room), edges(-1920, 72, -220, 972));
        let large = edges(-2000, 0, 300, 2000);
        assert_eq!(within(large, room), room);
    }
}
