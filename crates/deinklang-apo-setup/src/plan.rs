//! Which effect slot of a microphone the processing object goes into, and
//! what has to be written for it.
//!
//! Windows has four places for an effect on a capture endpoint, and no one
//! of them works on every microphone:
//!
//! * The **endpoint effect** (EFX) is "always applied, even to raw streams"
//!   (Learn, "Audio Processing Object Architecture"), and raw streams are
//!   what Chromium-based programs ask for. It is tried first. But drivers
//!   without effect support have been seen never to start one
//!   (EqualizerAPO-XT's capture measurements, apostrip's design notes).
//! * The **legacy pre-mix effect** (LFX) is what such drivers do run. It is
//!   ignored as soon as any newer effect is registered (Equalizer APO's
//!   developer documentation), so those have to go while it is in use.
//! * The **stream effect** (SFX) is the classic place, one instance per
//!   stream; "stream effects are not used for raw streams" (Learn).
//! * The **mode effect** (MFX) is the last resort.
//!
//! Exactly one slot is ever written: an object in two slots processes the
//! signal twice. Whether a slot works is not decided here but by trying it
//! (see `crate::install`); this module only gives the order and the edits.

use deinklang_windows::identity::{CLSID, guid_string};

use crate::endpoint::{FxState, is_ours};
use crate::names::{self, pid};
use crate::registry::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Endpoint,
    PreMix,
    Stream,
    Mode,
}

impl Slot {
    pub const ALL: [Self; 4] = [Self::Endpoint, Self::PreMix, Self::Stream, Self::Mode];

    /// The name on the command line and in the backup.
    pub fn name(self) -> &'static str {
        match self {
            Self::Endpoint => "efx",
            Self::PreMix => "lfx",
            Self::Stream => "sfx",
            Self::Mode => "mfx",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|slot| slot.name() == name)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Endpoint => "endpoint effect (EFX)",
            Self::PreMix => "legacy pre-mix effect (LFX)",
            Self::Stream => "stream effect (SFX)",
            Self::Mode => "mode effect (MFX)",
        }
    }

    /// What the slot is known not to cover, for the user.
    pub fn limits(self) -> &'static str {
        match self {
            Self::Endpoint => {
                "This slot serves every program that records in shared mode, raw streams \
                 included."
            }
            Self::PreMix => {
                "This is a legacy slot. On Windows 11 26H2 a microphone with an effect in it did \
                 not offer raw streams any more, which Chromium-based programs (Chrome, Edge, \
                 Electron programs) ask for where they are offered; the self-test above says what \
                 happened here. The driver's own newer effects are switched off while Deinklang \
                 is installed."
            }
            Self::Stream => {
                "Windows leaves stream effects out of raw streams, which Chromium-based \
                 programs (Chrome, Edge, Electron programs) ask for when the microphone offers \
                 them: expect those to get the unprocessed signal."
            }
            Self::Mode => {
                "Registered for the default mode only. Raw streams bypass it, and so may \
                 voice chats on a driver that has a communications mode of its own."
            }
        }
    }

    /// Whether Deinklang's effect is in this slot of a microphone.
    pub fn holds_ours(self, state: &FxState) -> bool {
        state
            .get(&names::fx(self.pid()))
            .and_then(Value::as_string)
            .is_some_and(|class| is_ours(&class))
    }

    fn pid(self) -> u32 {
        match self {
            Self::Endpoint => pid::ENDPOINT,
            Self::PreMix => pid::PRE_MIX,
            Self::Stream => pid::STREAM,
            Self::Mode => pid::MODE,
        }
    }

    /// The list that can stand in for the slot's single effect.
    fn composite(self) -> Option<u32> {
        match self {
            Self::Endpoint => Some(pid::COMPOSITE_ENDPOINT),
            Self::PreMix => None,
            Self::Stream => Some(pid::COMPOSITE_STREAM),
            Self::Mode => Some(pid::COMPOSITE_MODE),
        }
    }

    /// The processing modes to register the slot for, where Windows wants
    /// a list.
    ///
    /// * Endpoint effect: the default mode and nothing else, as Learn
    ///   demands ("PKEY_EFX_ProcessingModes_Supported_For_Streaming"); it
    ///   sits before the split into modes and runs for all of them.
    /// * Stream effect: default, communications and speech. With the
    ///   default mode alone, voice chats bypassed the effect on drivers
    ///   that offer a communications mode (EqualizerAPO-XT 2.49.0).
    /// * Mode effect: the default mode. A list with modes the driver does
    ///   not have was reported to break an endpoint (a fork of Equalizer
    ///   APO, on a Realtek output), and one instance per mode is more than
    ///   a last resort needs.
    fn modes(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Endpoint | Self::Mode => Some(&[names::MODE_DEFAULT]),
            Self::PreMix => None,
            Self::Stream => Some(&[
                names::MODE_DEFAULT,
                names::MODE_COMMUNICATIONS,
                names::MODE_SPEECH,
            ]),
        }
    }
}

/// The order in which to try the slots on an endpoint in this state.
///
/// | Registered on the endpoint | Order |
/// | --- | --- |
/// | nothing, or legacy effects only | EFX, LFX, SFX, MFX |
/// | stream, mode or endpoint effects | EFX, SFX, MFX, LFX |
///
/// A driver that registers none of the newer effects is the one reported
/// to run legacy slots only, so the legacy slot comes second there. Where
/// the driver has newer effects, the legacy slot would mean taking all of
/// them out, so it comes last.
pub fn order(state: &FxState) -> [Slot; 4] {
    if state.has_modern_effects() {
        [Slot::Endpoint, Slot::Stream, Slot::Mode, Slot::PreMix]
    } else {
        [Slot::Endpoint, Slot::PreMix, Slot::Stream, Slot::Mode]
    }
}

/// One value to write (or, with no value, to remove) in the endpoint's
/// `FxProperties` key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub name: String,
    pub value: Option<Value>,
}

/// What attaching the object to `slot` takes on an endpoint in `state`.
pub fn edits(slot: Slot, state: &FxState) -> Vec<Edit> {
    let remove = |name: String| Edit { name, value: None };
    let mut edits = vec![Edit {
        name: names::fx(slot.pid()),
        value: Some(Value::string(&guid_string(CLSID))),
    }];

    // A list the driver wrote stays: it names the modes the driver has.
    if let Some(modes) = slot.modes()
        && state.get(&names::modes(slot.pid())).is_none()
    {
        edits.push(Edit {
            name: names::modes(slot.pid()),
            value: Some(Value::strings(modes)),
        });
    }

    // With a list next to the single effect it is not documented which of
    // the two Windows takes, so the list goes while the object is
    // installed (Somike does the same when it replaces an effect).
    if let Some(composite) = slot.composite()
        && state.get(&names::fx(composite)).is_some()
    {
        edits.push(remove(names::fx(composite)));
    }

    if slot == Slot::PreMix {
        for newer in [
            pid::STREAM,
            pid::MODE,
            pid::ENDPOINT,
            pid::COMPOSITE_STREAM,
            pid::COMPOSITE_MODE,
            pid::COMPOSITE_ENDPOINT,
        ] {
            if state.get(&names::fx(newer)).is_some() {
                edits.push(remove(names::fx(newer)));
            }
        }
    }

    if state.effects_disabled() {
        edits.push(remove(names::DISABLE_EFFECTS.to_owned()));
    }
    edits
}

/// What the user should know about the edits before they are made: which
/// effects of the driver stop running while the object is installed.
pub fn consequences(slot: Slot, state: &FxState) -> Vec<String> {
    let mut notes = Vec::new();
    for edit in edits(slot, state) {
        let Some(before) = state.get(&edit.name) else {
            continue;
        };
        if edit.name == names::DISABLE_EFFECTS {
            notes.push(
                "Audio enhancements are switched off for this microphone; switching them on, \
                 since most slots run no effect without them."
                    .to_owned(),
            );
        } else if let Some(class) = before.as_string() {
            if !is_ours(&class) {
                notes.push(format!(
                    "Takes the place of the driver's effect {class}, which does not run while \
                     Deinklang is installed."
                ));
            }
        } else if let Some(classes) = before.as_strings() {
            notes.push(format!(
                "Sets aside the driver's effect list ({}), which does not run while Deinklang \
                 is installed.",
                classes.join(", ")
            ));
        }
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(values: &[(String, Value)]) -> FxState {
        FxState {
            exists: true,
            values: values.to_vec(),
        }
    }

    fn ours() -> Value {
        Value::string("{00FC2DDE-A6EB-4EA6-AD32-98820846177C}")
    }

    fn set(name: String, value: Value) -> Edit {
        Edit {
            name,
            value: Some(value),
        }
    }

    fn remove(name: String) -> Edit {
        Edit { name, value: None }
    }

    #[test]
    fn the_endpoint_effect_is_always_tried_first() {
        let bare = FxState::default();
        let empty = state(&[]);
        let legacy = state(&[(names::fx(pid::PRE_MIX), Value::string("{lfx}"))]);
        for without_newer in [bare, empty, legacy] {
            assert_eq!(
                order(&without_newer),
                [Slot::Endpoint, Slot::PreMix, Slot::Stream, Slot::Mode]
            );
        }

        for newer in [
            pid::STREAM,
            pid::MODE,
            pid::ENDPOINT,
            pid::COMPOSITE_STREAM,
            pid::COMPOSITE_MODE,
            pid::COMPOSITE_ENDPOINT,
        ] {
            let with_newer = state(&[(names::fx(newer), Value::string("{vendor}"))]);
            assert_eq!(
                order(&with_newer),
                [Slot::Endpoint, Slot::Stream, Slot::Mode, Slot::PreMix],
                "{newer}"
            );
        }
    }

    #[test]
    fn every_order_tries_every_slot_once() {
        for state in [FxState::default(), state(&[(names::fx(5), ours())])] {
            let mut tried = order(&state).to_vec();
            tried.sort_by_key(|slot| slot.name());
            tried.dedup();
            assert_eq!(tried.len(), Slot::ALL.len());
        }
    }

    #[test]
    fn a_bare_endpoint_gets_one_effect_and_its_modes() {
        let bare = FxState::default();
        assert_eq!(
            edits(Slot::Endpoint, &bare),
            [
                set(names::fx(7), ours()),
                set(names::modes(7), Value::strings(&[names::MODE_DEFAULT])),
            ]
        );
        assert_eq!(edits(Slot::PreMix, &bare), [set(names::fx(1), ours())]);
        assert_eq!(
            edits(Slot::Stream, &bare),
            [
                set(names::fx(5), ours()),
                set(
                    names::modes(5),
                    Value::strings(&[
                        names::MODE_DEFAULT,
                        names::MODE_COMMUNICATIONS,
                        names::MODE_SPEECH
                    ])
                ),
            ]
        );
        assert_eq!(
            edits(Slot::Mode, &bare),
            [
                set(names::fx(6), ours()),
                set(names::modes(6), Value::strings(&[names::MODE_DEFAULT])),
            ]
        );
    }

    #[test]
    fn no_plan_ever_writes_the_object_into_two_slots() {
        let crowded = state(&[
            (names::fx(1), Value::string("{lfx}")),
            (names::fx(5), Value::string("{sfx}")),
            (names::fx(6), Value::string("{mfx}")),
            (names::fx(7), Value::string("{efx}")),
        ]);
        for state in [FxState::default(), crowded] {
            for slot in Slot::ALL {
                let written: Vec<Edit> = edits(slot, &state)
                    .into_iter()
                    .filter(|edit| edit.value == Some(ours()))
                    .collect();
                assert_eq!(written, [set(names::fx(slot.pid()), ours())], "{slot:?}");
            }
        }
    }

    #[test]
    fn a_mode_list_of_the_driver_is_left_alone() {
        let listed = state(&[
            (names::fx(5), Value::string("{vendor}")),
            // In the upper case of a driver's INF.
            (
                names::modes(5).to_uppercase(),
                Value::strings(&[names::MODE_DEFAULT]),
            ),
        ]);
        assert_eq!(edits(Slot::Stream, &listed), [set(names::fx(5), ours())]);
        // The list belongs to the stream effect only.
        assert_eq!(edits(Slot::Mode, &listed).len(), 2);
    }

    #[test]
    fn a_list_in_the_same_slot_is_set_aside() {
        let with_lists = state(&[
            (names::fx(13), Value::strings(&["{a}"])),
            (names::fx(14), Value::strings(&["{b}"])),
            (names::fx(15), Value::strings(&["{c}", "{d}"])),
        ]);
        for (slot, list) in [(Slot::Stream, 13), (Slot::Mode, 14), (Slot::Endpoint, 15)] {
            let edits = edits(slot, &with_lists);
            assert_eq!(edits.len(), 3, "{slot:?}");
            assert_eq!(edits[2], remove(names::fx(list)));
        }
        assert_eq!(
            consequences(Slot::Endpoint, &with_lists),
            [
                "Sets aside the driver's effect list ({c}, {d}), which does not run while \
              Deinklang is installed."
            ]
        );
    }

    #[test]
    fn the_legacy_slot_takes_the_newer_effects_out() {
        let modern = state(&[
            (names::fx(1), Value::string("{old lfx}")),
            (names::fx(2), Value::string("{old gfx}")),
            (names::fx(5), Value::string("{sfx}")),
            (names::fx(7), Value::string("{efx}")),
            (names::fx(14), Value::strings(&["{mfx}"])),
            (names::modes(5), Value::strings(&[names::MODE_DEFAULT])),
        ]);
        assert_eq!(
            edits(Slot::PreMix, &modern),
            [
                set(names::fx(1), ours()),
                remove(names::fx(5)),
                remove(names::fx(7)),
                remove(names::fx(14)),
            ]
        );
        assert_eq!(consequences(Slot::PreMix, &modern).len(), 4);
    }

    #[test]
    fn enhancements_are_switched_on_with_any_slot() {
        let disabled = state(&[(names::DISABLE_EFFECTS.to_owned(), Value::dword(1))]);
        for slot in Slot::ALL {
            let edits = edits(slot, &disabled);
            assert_eq!(
                edits.last(),
                Some(&remove(names::DISABLE_EFFECTS.to_owned())),
                "{slot:?}"
            );
            assert!(consequences(slot, &disabled)[0].contains("switching them on"));
        }
        // Zero means they are on already.
        let enabled = state(&[(names::DISABLE_EFFECTS.to_owned(), Value::dword(0))]);
        assert_eq!(edits(Slot::PreMix, &enabled).len(), 1);
    }

    #[test]
    fn the_user_learns_which_effect_of_the_driver_stops() {
        let vendor = state(&[(names::fx(7), Value::string("{vendor efx}"))]);
        assert_eq!(
            consequences(Slot::Endpoint, &vendor),
            [
                "Takes the place of the driver's effect {vendor efx}, which does not run while \
              Deinklang is installed."
            ]
        );
        // Nothing to say where nothing is replaced, or only ourselves.
        assert!(consequences(Slot::Stream, &vendor).is_empty());
        assert!(consequences(Slot::Endpoint, &FxState::default()).is_empty());
        let stale = state(&[(names::fx(7), ours())]);
        assert!(consequences(Slot::Endpoint, &stale).is_empty());
        // A value of a type nobody expects is replaced without comment.
        let odd = state(&[(names::fx(7), Value::dword(1))]);
        assert!(consequences(Slot::Endpoint, &odd).is_empty());
    }

    #[test]
    fn slots_have_names_and_say_what_they_miss() {
        for slot in Slot::ALL {
            assert_eq!(Slot::from_name(slot.name()), Some(slot));
            assert!(slot.title().contains(&slot.name().to_uppercase()));
            assert!(!slot.limits().is_empty());
        }
        assert_eq!(Slot::from_name("gfx"), None);
        assert!(Slot::Endpoint.limits().contains("raw streams included"));
        for partial in [Slot::PreMix, Slot::Stream, Slot::Mode] {
            assert!(partial.limits().to_lowercase().contains("raw streams"));
        }
    }
}
