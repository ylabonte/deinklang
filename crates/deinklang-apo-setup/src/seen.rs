//! What one run of the setup saw of the microphones: one list, with an entry
//! for each microphone the effect was on, was tried on or was taken from.
//!
//! A run can deal with several of them, and end in many ways. So what a look
//! finds goes into the entry of that microphone and nowhere else, and only a
//! new look at the same one changes it. That goes for every recording that
//! `install` and `uninstall` make, those of the checks and of the self-test
//! too. The end of the run, whichever it is, says of every entry what is not
//! plainly good ([`Seen::tell`]), and what is said of the whole ("everything is
//! as it was before") goes by the whole list. That Windows drops what it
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
use crate::registry::same_name;
use crate::selftest::StreamFault;
use crate::text;

/// What Windows held of a microphone's formats before the run changed anything
/// ([`crate::formats::remember`]), and the effects it had worked them out with.
#[derive(Clone, Debug)]
pub struct AtFirst {
    pub values: Vec<Format>,
    pub effects: BeforeTheMix,
}

/// Why the backup has to keep the formats of a microphone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    /// Something may have cost it its formats, and nobody saw it open since.
    NotSeen,
    /// The audio services did not stop, or did not start.
    NotRestarted,
    /// They were written while the services ran.
    DroppedLate,
    /// They could not be written.
    NotWritten(String),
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
    /// Whether an effect of its driver ran then. Windows may have switched them
    /// off since, also for that very recording.
    driver_effect: bool,
    /// Whether its effects were switched off when the run came to it
    /// ([`Seen::note_the_switches`]).
    was_off: Option<bool>,
    /// Why nobody looked in the end.
    pub unlooked: Option<&'static str>,
    pub kept: Option<Kept>,
    /// Whether it opens, but a recording that failed was seen to cost it its
    /// formats, and nothing suggests that the next one does not.
    pub fragile: bool,
    /// The names of the values that were written back without a word, because
    /// nothing spoke of harm yet.
    pub unsaid: BTreeSet<String>,
    /// Whether some kind of recording did not open in the last self-test: if
    /// the effect stays, somebody has to look at what that cost.
    pub failed: bool,
    /// Whether that is a sign of harm: an effect may have been to blame, or it
    /// was seen to cost formats. That the microphone is gone, or that another
    /// program uses it alone, is none.
    pub harmed: bool,
    /// None before the first stop of the audio services.
    pub at_first: Option<AtFirst>,
    /// Whether it is worth waiting for: for a while after a start Windows
    /// offers none ([`crate::formats::expect`]).
    pub expected: bool,
    /// Whether the user hears by other words what came of the recording.
    pub told: bool,
}

impl Microphone {
    /// Notes what came of an ordinary recording, and whether an effect of the
    /// driver ran while it was made.
    pub fn tried(&mut self, opened: Result<(), StreamFault>, driver_effect: bool) {
        self.shut = opened.err();
        self.driver_effect = driver_effect;
        self.unlooked = None;
        if self.shut.is_none() && self.kept == Some(Kept::NotSeen) {
            self.kept = None;
        }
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
    /// back, or came back meanwhile and did not stop again: then Windows has not
    /// read them anew, whatever a look shows.
    pub not_stopped: bool,
    /// Whether that is so although the effect is off every microphone: then
    /// Windows may still hold it, and its registration and its files stay.
    pub held: bool,
    /// Whether a microphone may still name the effect in a value that no backup
    /// lists, because that could not be removed or looked for. Then the
    /// registration and the files stay as well.
    pub named: bool,
    /// Whether this run started the audio services and has written none of the
    /// values since. Until then Windows still goes by what it read before, and
    /// that a microphone opens proves nothing ([`crate::formats::trust`]).
    pub started_since: bool,
    /// Whether an earlier run was ended half-way, and this one goes on from there.
    pub unfinished: bool,
    /// Whether a microphone was to get values back, which the user was told.
    pub gave_back: bool,
    /// Whether the run got past its checks, and changes what is on a microphone.
    pub changing: bool,
    /// Whether the user heard already that of those without a record nobody
    /// knows whether their formats are as they were.
    pub unknown_told: bool,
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

    /// The first one the run had to do with.
    pub fn first(&self) -> Option<&str> {
        self.microphones.first().map(|known| &*known.endpoint)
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

    /// Notes of those that are new in the list whether their effects are
    /// switched off, before a recording can be what makes Windows do that.
    pub fn note_the_switches(&mut self, system: &dyn System) {
        for known in &mut self.microphones {
            let off = || is_switched_off(system, &known.endpoint);
            known.was_off.get_or_insert_with(off);
        }
    }

    /// Whether the effects of any are switched off now, and those that were
    /// when the run came to them only count if `also_before`.
    pub fn any_switched_off(&self, system: &dyn System, also_before: bool) -> bool {
        let mut all = self.microphones.iter();
        all.any(|known| {
            (also_before || known.was_off != Some(true)) && is_switched_off(system, &known.endpoint)
        })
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
    /// empties the list. That is the end of every run, when nothing changes any
    /// more.
    pub fn tell(&mut self, system: &mut dyn System) {
        for known in self.microphones.clone() {
            let name = self.name_of(system, &known.endpoint);
            if let Some(fault) = known.shut.as_ref().filter(|_| !known.told) {
                let effect = known.driver_effect;
                system.say(&text::shut(&name, fault, known.on_record, effect));
            }
            if let Some(why) = known.unlooked {
                system.say(&text::not_looked_at(&name, why, known.on_record));
            }
            if known.fragile && known.opens() {
                system.say(&text::fragile(&name));
            }
            // Written from memory, and no start has shown since whether they
            // last. Of one that does not open more is said than that.
            let unseen = self.not_stopped && !known.unsaid.is_empty() && known.opens();
            if unseen && !known.on_record && !self.unknown_told {
                system.say(&text::notes_not_known(&name));
            }
            if let Some(why) = &known.kept {
                system.say(&text::stays_in_the_backup(&name, why));
            }
            // Or Windows did it because a recording of the checks failed.
            let concerned = self.changing || known.driver_effect;
            if concerned && is_switched_off(system, &known.endpoint) {
                system.say(&text::enhancements_off(&name));
            }
        }
        self.microphones.clear();
    }
}

fn is_switched_off(system: &dyn System, endpoint: &str) -> bool {
    FxState::read(system, guid_of(endpoint)).is_ok_and(|now| now.effects_disabled())
}
