//! What the pointer did, in portions that egui does not miss anything of.
//!
//! egui looks for what was pressed only where the pointer is at the end of a
//! frame. Where the processor draws the window a frame takes a fifth of a
//! second and more, and in that time a hand turns a control and is elsewhere
//! again: egui then finds nothing pressed, or what the pointer has come to
//! since. So a frame is handed no more than it can tell: it ends before the
//! pointer leaves the place of a press, and the rest comes with the next one.
//!
//! Where frames are quick this never happens. Where they are slow a quick turn
//! costs one more of them, and nothing is dropped or changes its order.

use eframe::egui::{Event, Pos2};

/// Holds back what a frame has no room for.
#[derive(Default)]
pub struct Strokes {
    /// What is for the frames to come.
    later: Vec<Event>,
    /// How many events were handed out since the last frame was drawn. While
    /// the window is not drawn eframe keeps them, and puts them in front of
    /// what is new.
    waiting: usize,
}

impl Strokes {
    /// Leaves in `events`, which are those since the last frame, what the next
    /// one is to be drawn from. `still` is how far the pointer moves at most in
    /// a click, in pixels.
    pub fn portion(&mut self, events: &mut Vec<Event>, still: f32) {
        // What was held back is newer than what waits already, and older than
        // the rest.
        let place = self.waiting.min(events.len());
        events.splice(place..place, self.later.drain(..));
        self.later = events.split_off(end_of_frame(events, still));
        self.waiting = events.len();
    }

    /// Takes note that a frame is drawn. Whether another one is needed at
    /// once, for what it had no room for.
    pub fn drawn(&mut self) -> bool {
        self.waiting = 0;
        !self.later.is_empty()
    }
}

/// How many of the events belong into one frame: all up to where the pointer
/// goes further than `still` from the place of a press among them, or is gone.
///
/// A click, also a double one, stays in one frame however the hand trembles:
/// egui does not take two that are too far apart for a double one.
fn end_of_frame(events: &[Event], still: f32) -> usize {
    let mut pressed_at: Option<Pos2> = None;
    for (number, event) in events.iter().enumerate() {
        let (at, pressed) = match event {
            Event::PointerMoved(at) => (*at, false),
            Event::PointerButton { pos, pressed, .. } => (*pos, *pressed),
            Event::PointerGone if pressed_at.is_some() => return number,
            _ => continue,
        };
        if pressed_at.is_some_and(|place| place.distance(at) > still) {
            return number;
        }
        if pressed {
            pressed_at = Some(at);
        }
    }
    events.len()
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Modifiers, PointerButton, pos2};

    use super::*;

    const STILL: f32 = 6.0;
    const HERE: Pos2 = pos2(50.0, 40.0);
    const NEAR: Pos2 = pos2(50.0, 35.0);
    const AWAY: Pos2 = pos2(50.0, 5.0);

    fn moved(at: Pos2) -> Event {
        Event::PointerMoved(at)
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    /// The frames these events are drawn in if nothing else happens.
    fn frames(events: &[Event]) -> Vec<Vec<Event>> {
        let mut strokes = Strokes::default();
        let mut frames = Vec::new();
        let mut now = events.to_vec();
        loop {
            strokes.portion(&mut now, STILL);
            frames.push(std::mem::take(&mut now));
            if !strokes.drawn() {
                return frames;
            }
        }
    }

    #[test]
    fn a_frame_ends_where_the_pointer_leaves_the_place_of_a_press() {
        let (press, release) = (button(HERE, true), button(AWAY, false));
        let begins = vec![moved(HERE), press.clone(), moved(NEAR)];
        let ends = vec![moved(AWAY), release.clone(), moved(HERE)];
        let turn = [begins.clone(), ends.clone()].concat();
        assert_eq!(frames(&turn), [begins, ends]);
        // Two turns at once, and one the pointer is gone after.
        let twice = [press.clone(), moved(AWAY), release.clone(), press.clone()];
        let gone = [button(HERE, false), Event::PointerGone];
        let all = [&twice[..], &gone[..]].concat();
        assert_eq!(frames(&all), [&all[..1], &all[1..5], &all[5..]]);
        // Let go of elsewhere without a word on how it got there.
        let jumped = [press, release];
        assert_eq!(frames(&jumped), [&jumped[..1], &jumped[1..]]);
    }

    #[test]
    fn whatever_is_no_turn_is_drawn_at_once() {
        let click = [button(HERE, true), moved(NEAR), button(NEAR, false)];
        let double = [&click[..], &click[..]].concat();
        let held_since_before = [moved(HERE), moved(AWAY), button(AWAY, false), moved(HERE)];
        let text = [Event::Text("a".into()), Event::PointerGone, moved(AWAY)];
        for events in [&click[..], &double, &held_since_before, &text, &[]] {
            assert_eq!(frames(events), [events]);
        }
        // A click that the pointer leaves at once is in one frame with its end.
        let left = [&double[..], &[moved(AWAY)]].concat();
        assert_eq!(frames(&left), [&left[..6], &left[6..]]);
    }

    #[test]
    fn nothing_changes_its_order_while_the_window_is_not_drawn() {
        let first = [button(HERE, true), moved(AWAY), button(AWAY, false)];
        let (second, third) = ([moved(NEAR)], [Event::PointerGone]);
        let mut strokes = Strokes::default();
        let mut waiting = first.to_vec();
        strokes.portion(&mut waiting, STILL);
        assert_eq!(waiting, first[..1]);
        // Not drawn: eframe puts what is new behind what it was handed.
        for new in [&second[..], &third] {
            waiting.extend_from_slice(new);
            strokes.portion(&mut waiting, STILL);
            assert_eq!(waiting, first[..1]);
        }
        assert!(strokes.drawn(), "the rest is not to wait for the user");
        let mut rest = Vec::new();
        strokes.portion(&mut rest, STILL);
        assert_eq!(rest, [&first[1..], &second, &third].concat());
        assert!(!strokes.drawn());
    }
}
