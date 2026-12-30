//! What one run of the setup saw of the microphones: one list, with an entry
//! for each microphone the effect was on, was tried on or was taken from.
//!
//! A run can deal with several of them, and end in many ways. So what a look
//! finds goes into the entry of that microphone and nowhere else, and only a
//! new look at the same one changes it. That goes for every recording that
//! `install` and `uninstall` make, those of the checks and of the self-test
//! too. The end of the run, whichever it is, says of every entry what is not
//! plainly good ([`Seen::tell`]), and what is said of the whole ("everything is
//! as it was before") goes by the whole list. Some of it is said earlier; what
//! has become good since is then said to be good. That Windows drops what it
//! keeps of the formats and makes it anew is no finding: a microphone in order
//! does that all the time ([`crate::formats`]). That one opens, and the next
//! recording that fails may end that, is one. Handed from step to step as a
//! result, the finding about one microphone took the place of that about
//! another, and nobody heard of it.
//!
//! The recordings of the command `selftest` are not in the list: it runs
//! without the rights to write anything back, and only says what they came to.
//! Should one that fails cost a microphone its formats, `install` or
//! `uninstall` brings them back if the backup has them.

use std::collections::BTreeSet;

use crate::endpoint::{BeforeTheMix, FxState, NO_NAME};
use crate::install::System;
use crate::journal::{Format, Journal, guid_of};
use crate::registry::{Value, same_name};
use crate::selftest::StreamFault;
use crate::text;

/// What Windows held of a microphone's formats before the run changed anything
/// ([`crate::formats::remember`]), and the effects it had worked them out with.
#[derive(Clone, Debug)]
pub struct AtFirst {
    pub values: Vec<Format>,
    pub effects: BeforeTheMix,
}

/// What the run did with "audio enhancements" of a microphone, as far as the
/// user is to hear of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Switch {
    #[default]
    Untouched,
    /// Off when it came to that, and on again, as before the installation.
    PutOn,
    /// The same, but the microphone was not seen to work with them on, so they
    /// are off again.
    OffAgain,
    /// Off, and left alone. The backup is about to forget what Windows had
    /// worked out with them on.
    LeftOff,
}

/// One microphone. With none of the four findings it is plainly good, or
/// the run had nothing to do with it.
#[derive(Clone, Debug, Default)]
pub struct Microphone {
    /// As the audio API names it; only the GUID if just the registry named it.
    pub endpoint: String,
    name: Option<String>,
    /// Whether the backup had what Windows keeps of its formats.
    pub on_record: bool,
    /// Why an ordinary recording did not open or deliver, the last time one
    /// was tried. Stays if nobody could look again.
    pub shut: Option<StreamFault>,
    /// Why nobody looked in the end.
    pub unlooked: Option<&'static str>,
    /// Why the backup has to keep its formats.
    pub kept: Option<String>,
    /// Whether it opens, but a recording that failed was seen to cost it its
    /// formats, and nothing suggests that the next one does not.
    pub fragile: bool,
    /// The names of the values that were written back without a word, because
    /// nothing spoke of harm yet.
    pub unsaid: BTreeSet<String>,
    /// Whether the user was told of some already.
    pub lost_before: bool,
    /// Whether some kind of recording did not open in the last self-test: if
    /// the effect stays, somebody has to look at what that cost.
    pub failed: bool,
    /// Whether that is a sign of harm: an effect may have been to blame, or it
    /// was seen to cost formats. That the microphone is gone, or that another
    /// program uses it alone, is none.
    pub harmed: bool,
    /// Whether the last look saw nothing against it: an ordinary recording
    /// opened, and none failed for an effect or cost formats.
    pub fine: bool,
    /// What the value that switches its effects off held before the run changed
    /// it, if they were off.
    pub found_off: Option<Value>,
    pub switch: Switch,
    /// None before the first stop of the audio services.
    pub at_first: Option<AtFirst>,
    /// Whether Windows offered it right before that. Then it is worth waiting
    /// for: for a while after a start Windows offers none.
    pub was_there: bool,
    /// Whether what came of the last recording was said, and the same of the
    /// backup; both no longer once somebody looked again.
    told: bool,
    told_kept: bool,
    /// Whether the user was told something bad that was not taken back since:
    /// that it does not open, may stop to, or was not looked at, and that its
    /// formats stay in the backup.
    complained: bool,
    complained_of_the_backup: bool,
}

impl Microphone {
    /// Notes what came of an ordinary recording.
    pub fn tried(&mut self, opened: Result<(), StreamFault>) {
        self.shut = opened.err();
        self.unlooked = None;
        // That nobody saw it open is no reason any more.
        let not_seen = [Some(text::NOT_SEEN), Some(text::NOT_LOOKED_SINCE)];
        if self.shut.is_none() && not_seen.contains(&self.kept.as_deref()) {
            self.kept = None;
        }
        self.untold();
    }

    /// Notes that none was tried, and why.
    pub fn not_tried(&mut self, why: &'static str) {
        self.unlooked = Some(why);
        self.untold();
    }

    fn untold(&mut self) {
        self.told = false;
        self.told_kept = false;
    }

    /// Notes that the user hears by other words what came of the recording.
    pub fn is_told(&mut self) {
        self.told = true;
        self.complained = !self.opens() || self.fragile;
    }

    pub fn opens(&self) -> bool {
        self.shut.is_none() && self.unlooked.is_none()
    }
}

/// The list.
#[derive(Default)]
pub struct Seen {
    microphones: Vec<Microphone>,
    /// Whether the audio services went on running while the effects were put
    /// back: then Windows has not read them anew, whatever a look shows.
    pub not_stopped: bool,
    /// Whether a microphone was to get values back, which the user was told.
    pub gave_back: bool,
}

impl Seen {
    /// The entry of a microphone, new if there is none yet.
    pub fn of(&mut self, endpoint: &str) -> &mut Microphone {
        let same = |known: &Microphone| same_name(guid_of(&known.endpoint), guid_of(endpoint));
        let at = self.microphones.iter().position(same).unwrap_or_else(|| {
            self.microphones.push(Microphone {
                endpoint: endpoint.to_owned(),
                ..Microphone::default()
            });
            self.microphones.len() - 1
        });
        &mut self.microphones[at]
    }

    /// Takes in a microphone. The first name it is given stays: Windows may
    /// not tell one any more.
    pub fn know(&mut self, endpoint: &str, name: Option<&str>) {
        let known = self.of(endpoint);
        if known.name.is_none() {
            known.name = name.filter(|name| *name != NO_NAME).map(str::to_owned);
        }
    }

    /// Takes in all that a backup names.
    pub fn know_all(&mut self, journal: &Journal) {
        for (endpoint, name) in journal.backup.microphones() {
            self.know(endpoint, name);
            self.of(endpoint).on_record = !journal.formats_of(endpoint).is_empty();
        }
    }

    /// Those whose formats the backup has.
    pub fn on_record(&mut self) -> impl Iterator<Item = &mut Microphone> {
        self.microphones.iter_mut().filter(|known| known.on_record)
    }

    /// The names of the others.
    pub fn unrecorded(&mut self, system: &mut dyn System) -> Vec<String> {
        let mut others = self.microphones.clone();
        others.retain(|known| !known.on_record);
        let names = others.iter().map(|it| self.name_of(system, &it.endpoint));
        names.collect()
    }

    /// Said when a run ends before it has changed the installation.
    pub fn nothing_changed(&self) -> &'static str {
        if self.gave_back {
            "Nothing else was changed."
        } else {
            "Nothing was changed."
        }
    }

    pub fn all_open(&self) -> bool {
        self.microphones.iter().all(Microphone::opens)
    }

    /// Whether the effects of any had to be switched off again.
    pub fn any_off_again(&self) -> bool {
        let mut all = self.microphones.iter();
        all.any(|known| known.switch == Switch::OffAgain)
    }

    /// Whether the backup has to stay for any of them.
    pub fn keep_the_backup(&self) -> bool {
        self.microphones.iter().any(|known| known.kept.is_some())
    }

    /// Those it has to stay for, and what they are called.
    pub fn kept(&mut self, system: &mut dyn System) -> Vec<(String, Option<String>)> {
        let mut kept = self.microphones.clone();
        kept.retain(|known| known.kept.is_some());
        let named = |it: Microphone| {
            let name = self.known_name(system, &it.endpoint);
            (it.endpoint, name)
        };
        kept.into_iter().map(named).collect()
    }

    /// Those that can be opened. Of a leftover only the registry's key is
    /// known, and no backup says what belongs there.
    pub fn to_look_at(&self) -> Vec<String> {
        let full = |known: &&Microphone| guid_of(&known.endpoint) != known.endpoint;
        let all = self.microphones.iter().filter(full);
        all.map(|known| known.endpoint.clone()).collect()
    }

    /// What a microphone is called: the user may have several. None if
    /// neither the backup nor Windows says so, as may be while the audio
    /// services are stopped.
    pub fn known_name(&mut self, system: &mut dyn System, endpoint: &str) -> Option<String> {
        if self.of(endpoint).name.is_none() {
            let listed = system.endpoints().unwrap_or_default();
            let name = listed.into_iter().find_map(|it| {
                let same = same_name(it.guid(), guid_of(endpoint)) && it.name != NO_NAME;
                same.then_some(it.name)
            });
            self.of(endpoint).name = name;
        }
        self.of(endpoint).name.clone()
    }

    pub fn name_of(&mut self, system: &mut dyn System, endpoint: &str) -> String {
        let name = self.known_name(system, endpoint);
        name.unwrap_or_else(|| text::unnamed(endpoint))
    }

    /// Says of every microphone, by its name, what is not plainly good, and
    /// what has become good since it was said not to be. That is the end of
    /// every run, and comes before the backup forgets a microphone too: if the
    /// run is ended after that, no other one knows of it.
    pub fn tell(&mut self, system: &mut dyn System) {
        for at in 0..self.microphones.len() {
            let known = &mut self.microphones[at];
            let before = known.clone();
            if !known.told {
                known.is_told();
            }
            known.told_kept = true;
            known.complained_of_the_backup = known.kept.is_some();

            let name = self.name_of(system, &before.endpoint);
            if !before.told {
                if let Some(fault) = &before.shut {
                    // What cannot be read may be there.
                    let effect = FxState::read(system, guid_of(&before.endpoint))
                        .map_or(true, |now| now.others_run());
                    system.say(&text::shut(&name, fault, before.on_record, effect));
                }
                if let Some(why) = before.unlooked {
                    system.say(&text::not_looked_at(&name, why, before.on_record));
                }
                if before.complained && before.opens() && !before.fragile {
                    system.say(&text::opened_since(&name));
                }
                if before.fragile && before.opens() {
                    system.say(&text::fragile(&name));
                }
            }
            if !before.told_kept {
                if let Some(why) = &before.kept {
                    system.say(&text::stays_in_the_backup(&name, why));
                } else if before.complained_of_the_backup {
                    system.say(&text::need_not_stay(&name));
                }
            }
        }
    }

    /// Says what became of the switch of the effects. Only as the last word of a
    /// run: every way back can change it.
    pub fn tell_of_switches(&mut self, system: &mut dyn System) {
        for known in self.microphones.clone() {
            let state = FxState::read(system, guid_of(&known.endpoint));
            let off = state.is_ok_and(|now| now.effects_disabled());
            let words = match known.switch {
                // Or Windows switched them off once more since.
                Switch::PutOn if !off => text::enhancements_restored,
                Switch::OffAgain | Switch::LeftOff => text::enhancements_stay_off,
                _ => continue,
            };
            let name = self.name_of(system, &known.endpoint);
            system.say(&words(&name));
        }
    }
}
