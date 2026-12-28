//! Where on the screen the window opens on Windows. The toolkit keeps it
//! no larger than the screen, but part of the screen is the taskbar's. And
//! what is to be done about its size and its place when the scale of the
//! screen changes.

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

/// `window` when the scale goes from `before` to `now` dots an inch: it
/// stays where it is and keeps its size as the user sees it.
fn scaled(window: Edges, before: u32, now: u32) -> Edges {
    let ratio = f64::from(now) / f64::from(before.max(1));
    let grown = |length: i32| (f64::from(length) * ratio).round() as i32;
    Edges {
        right: window.left + grown(window.right - window.left),
        bottom: window.top + grown(window.bottom - window.top),
        ..window
    }
}

/// How a window is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    /// In its own size.
    Open,
    Maximised,
    Minimised,
    /// The user is moving it, perhaps to another screen.
    Moving,
}

/// What is to be done with the window now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Due {
    /// Where it belongs, in its own size, in the terms it was given in
    /// ([`Refit::minimised`]).
    pub place: Option<Edges>,
    /// Whether to put it [`within`] the room there is, after that.
    pub fit: bool,
}

/// Remembers what a change of the scale leaves to be done about the window,
/// until it can be done.
///
/// The window is to be inside the screen again. The taskbar grows with the
/// scale as well, and that can come later, so the change of the room that
/// follows counts too. No other does: a window that the user has pushed over
/// the edge is to stay there when the taskbar changes. One that is maximised
/// or minimised is fitted when it is back in its own size, and one that the
/// user is moving is left alone.
///
/// A minimised window needs its size back, too. The toolkit scales what it
/// finds, and that is nothing: the window would come back as a thin line.
#[derive(Debug)]
pub struct Refit {
    /// The place and the scale the window had when it was minimised, until
    /// it is not any more.
    before: Option<(Edges, u32)>,
    /// Whether the scale has changed and the room not yet.
    room_follows: bool,
    due: Due,
}

impl Refit {
    pub const fn new() -> Self {
        Self {
            before: None,
            room_follows: false,
            due: Due {
                place: None,
                fit: false,
            },
        }
    }

    /// The window was minimised; open it had `place`, at `dpi` dots an inch.
    /// The first word counts: what is said once more, while it still is
    /// minimised, may be what the toolkit has made of it.
    pub fn minimised(&mut self, place: Edges, dpi: u32) {
        self.before.get_or_insert((place, dpi));
    }

    /// The window is not minimised, or not any more. Returns whether
    /// anything is to be done about it, now or later.
    pub fn back(&mut self) -> bool {
        self.before = None;
        self.due != Due::default()
    }

    /// The scale is `dpi` dots an inch from now on. Windows was seen to say
    /// so to a minimised window only when that comes back, so what `shown`
    /// says is not all: one that was minimised a moment ago has no size yet.
    /// Returns whether that is so. It is not to be moved in the middle of
    /// coming back, but once that is over.
    pub fn scale(&mut self, dpi: u32, shown: Shown) -> bool {
        if let Some((place, before)) = self.before {
            // From the first size each time: so nothing is lost by rounding,
            // and going back to the old scale leads to the old size.
            self.due.place = Some(scaled(place, before, dpi));
        }
        self.due.fit = true;
        self.room_follows = shown == Shown::Open;
        self.before.is_some()
    }

    /// The taskbar leaves more or less of the screen than before.
    pub fn room(&mut self) {
        self.due.fit |= std::mem::take(&mut self.room_follows);
    }

    /// What to do with the window, which is `shown` in this way now. It
    /// counts as done.
    pub fn take(&mut self, shown: Shown) -> Due {
        let fit = match shown {
            Shown::Open => std::mem::take(&mut self.due.fit),
            Shown::Maximised | Shown::Minimised => false,
            Shown::Moving => {
                self.due.fit = false;
                false
            }
        };
        Due {
            place: self.due.place.take(),
            fit,
        }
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

    const NOTHING: Due = Due {
        place: None,
        fit: false,
    };
    const LATER: bool = true;
    const FIT: Due = Due {
        place: None,
        fit: true,
    };

    #[test]
    fn a_window_is_fitted_after_a_change_of_the_scale_and_the_taskbars_answer_to_it() {
        let mut refit = Refit::new();
        // The taskbar was moved: the window stays.
        refit.room();
        assert_eq!(refit.take(Shown::Open), NOTHING);
        assert_ne!(refit.scale(144, Shown::Open), LATER);
        assert_eq!(refit.take(Shown::Open), FIT);
        refit.room();
        assert_eq!(refit.take(Shown::Open), FIT);
        refit.room();
        assert_eq!(refit.take(Shown::Open), NOTHING);
    }

    #[test]
    fn a_window_that_is_being_moved_is_left_alone() {
        let mut refit = Refit::new();
        // Dragged to a screen of another scale: no taskbar grows by that,
        // and the window stays where the user lets go of it.
        refit.scale(144, Shown::Moving);
        assert_eq!(refit.take(Shown::Moving), NOTHING);
        refit.room();
        assert_eq!(refit.take(Shown::Open), NOTHING);
        refit.scale(96, Shown::Open);
        assert_eq!(refit.take(Shown::Open), FIT);
        refit.room();
        assert_eq!(refit.take(Shown::Moving), NOTHING);
        assert_eq!(refit.take(Shown::Open), NOTHING);
    }

    #[test]
    fn a_maximised_window_is_fitted_once_it_is_not_any_more() {
        let mut refit = Refit::new();
        refit.scale(144, Shown::Maximised);
        assert_eq!(refit.take(Shown::Maximised), NOTHING);
        refit.room();
        assert_eq!(refit.take(Shown::Maximised), NOTHING);
        assert!(refit.back());
        assert_eq!(refit.take(Shown::Open), FIT);
        assert_eq!(refit.take(Shown::Open), NOTHING);
        assert!(!refit.back());
    }

    #[test]
    fn a_minimised_window_comes_back_in_the_size_it_had_for_the_user() {
        let place = edges(100, 50, 900, 650);
        let larger = edges(100, 50, 1300, 950);
        let sized = |place| Due {
            place: Some(place),
            fit: false,
        };

        // Windows tells it of the scale at once.
        let mut refit = Refit::new();
        refit.minimised(place, 96);
        assert_eq!(refit.scale(144, Shown::Minimised), LATER);
        // What the toolkit has made of it.
        refit.minimised(edges(0, 0, 22, 56), 144);
        assert_eq!(refit.take(Shown::Minimised), sized(larger));
        assert_eq!(refit.take(Shown::Minimised), NOTHING);
        // And back again, also over a scale at which nothing comes out even.
        refit.scale(97, Shown::Minimised);
        refit.scale(96, Shown::Minimised);
        assert_eq!(refit.take(Shown::Minimised), sized(place));
        assert!(refit.back());
        assert_eq!(refit.take(Shown::Open), FIT);

        // Or it does so only when it is on its way back, and no longer
        // counts as minimised.
        refit.minimised(place, 96);
        assert_eq!(refit.scale(144, Shown::Open), LATER);
        assert!(refit.back());
        assert_eq!(
            refit.take(Shown::Open),
            Due {
                place: Some(larger),
                fit: true
            }
        );
        assert_eq!(refit.take(Shown::Open), NOTHING);
    }

    #[test]
    fn a_window_that_was_minimised_once_is_scaled_by_the_toolkit_again() {
        let mut refit = Refit::new();
        refit.minimised(edges(100, 50, 900, 650), 96);
        assert!(!refit.back());
        assert_eq!(refit.take(Shown::Open), NOTHING);
        assert_ne!(refit.scale(144, Shown::Open), LATER);
        assert_eq!(refit.take(Shown::Open), FIT);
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
