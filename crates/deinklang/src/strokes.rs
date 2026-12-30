//! What the pointer did, in portions that egui does not miss anything of.
//!
//! egui looks for what was pressed only where the pointer is at the end of a
//! frame. Where the processor draws the window a frame takes a fifth of a
//! second and more, and in that time a hand turns a control and is elsewhere
//! again: egui then finds nothing pressed, or what the pointer has come to
//! since. So a frame is handed no more than it can tell: it ends before the
//! pointer leaves the place of a press, and the rest comes with the next one.
//!
//! Nor does egui say which of several releases in a frame was the click. A turn
//! that ends in one frame with a click after it would pass for that click, and
//! its last piece would be lost. So such a click has the next frame to itself.
//!
//! Where frames are quick this never happens. Where they are slow a quick turn
//! costs one more of them, and nothing is dropped or changes its order.

use eframe::egui::{Context, Event, Pos2, RawInput};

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

/// A button that is held since an earlier frame.
#[derive(Clone, Copy)]
struct Held {
    /// Where it was pressed.
    at: Pos2,
    /// Whether it is a click if it is let go now.
    click: bool,
}

impl Strokes {
    /// Leaves in `input`, which has what happened since the last frame, what the
    /// next one of `ctx` is to be drawn from.
    pub fn portion(&mut self, ctx: &Context, input: &mut RawInput) {
        let (still, longest) = ctx.options(|options| {
            let options = &options.input_options;
            (options.max_click_dist, options.max_click_duration)
        });
        let held = ctx.input(|i| {
            let pointer = &i.pointer;
            // egui goes by the time of the frame the release is in.
            let since = pointer.press_start_time()?;
            let click = pointer.could_any_button_be_click()
                && input.time.is_none_or(|now| now - since <= longest);
            let at = pointer.press_origin()?;
            Some(Held { at, click })
        });
        self.hand_out(&mut input.events, still, held);
    }

    /// The same for `events`. `still` is how far the pointer moves at most in a
    /// click, in pixels, and `held` what the last frame has left pressed.
    fn hand_out(&mut self, events: &mut Vec<Event>, still: f32, held: Option<Held>) {
        // What was held back is newer than what waits already, and older than
        // the rest.
        let place = self.waiting.min(events.len());
        events.splice(place..place, self.later.drain(..));
        self.later = events.split_off(end_of_frame(events, still, held));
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
/// goes further than `still` from the place of a press among them, or is gone;
/// and if a turn ends among them, all up to the press of a click after it.
///
/// A click, also a double one, stays in one frame however the hand trembles:
/// egui does not take two that are too far apart for a double one.
fn end_of_frame(events: &[Event], still: f32, mut held: Option<Held>) -> usize {
    // The last press among them, and where that was.
    let mut press: Option<(usize, Pos2)> = None;
    let mut turn_ended = false;
    for (number, event) in events.iter().enumerate() {
        let (at, pressed) = match event {
            Event::PointerMoved(at) => (*at, None),
            Event::PointerButton { pos, pressed, .. } => (*pos, Some(*pressed)),
            Event::PointerGone if press.is_some() => return number,
            _ => continue,
        };
        if press.is_some_and(|(_, place)| place.distance(at) > still) {
            return number;
        }
        match pressed {
            // For egui a click is over once the pointer was too far away, also
            // if it comes back.
            None => {
                if let Some(held) = &mut held {
                    held.click &= held.at.distance(at) <= still;
                }
            }
            Some(true) => {
                press = Some((number, at));
                held = None;
            }
            Some(false) => match (press, held.take()) {
                // Pressed and let go in one place within one frame.
                (Some((click, _)), _) if turn_ended => return click,
                (None, Some(held)) => turn_ended = !held.click,
                _ => {}
            },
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
        frames_after(None, events)
    }

    /// The same if `held` is still pressed from before.
    fn frames_after(mut held: Option<Held>, events: &[Event]) -> Vec<Vec<Event>> {
        let mut strokes = Strokes::default();
        let mut frames = Vec::new();
        let mut now = events.to_vec();
        loop {
            strokes.hand_out(&mut now, STILL, held.take());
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
    fn a_click_after_a_turn_has_a_frame_of_its_own() {
        let held = |click| Some(Held { at: HERE, click });
        let click = [button(HERE, true), moved(NEAR), button(NEAR, false)];
        let ends = [moved(AWAY), button(AWAY, false), moved(HERE)];
        let double = [&click[..], &click[..]].concat();
        for after in [&click[..], &double] {
            let all = [&ends[..], after].concat();
            assert_eq!(frames_after(held(true), &all), [&ends[..], after]);
        }
        // Back where it began, or held for long: neither was a click.
        let back = [moved(AWAY), moved(HERE), button(HERE, false)];
        let all = [&back[..], &click].concat();
        assert_eq!(frames_after(held(true), &all), [&back[..], &click]);
        let all = [&back[2..], &click].concat();
        assert_eq!(frames_after(held(false), &all), [&back[2..], &click]);
        // The second half of a double click stays with the first.
        assert_eq!(frames_after(held(true), &all), [all]);
        // What is only pressed again can still become a turn, and costs none.
        let all = [&ends[..], &click[..2]].concat();
        assert_eq!(frames_after(held(true), &all), [all]);
    }

    #[test]
    fn nothing_changes_its_order_while_the_window_is_not_drawn() {
        let first = [button(HERE, true), moved(AWAY), button(AWAY, false)];
        let (second, third) = ([moved(NEAR)], [Event::PointerGone]);
        let mut strokes = Strokes::default();
        let mut waiting = first.to_vec();
        strokes.hand_out(&mut waiting, STILL, None);
        assert_eq!(waiting, first[..1]);
        // Not drawn: eframe puts what is new behind what it was handed.
        for new in [&second[..], &third] {
            waiting.extend_from_slice(new);
            strokes.hand_out(&mut waiting, STILL, None);
            assert_eq!(waiting, first[..1]);
        }
        assert!(strokes.drawn(), "the rest is not to wait for the user");
        let mut rest = Vec::new();
        let held = Held {
            at: HERE,
            click: true,
        };
        strokes.hand_out(&mut rest, STILL, Some(held));
        assert_eq!(rest, [&first[1..], &second, &third].concat());
        assert!(!strokes.drawn());
    }
}
