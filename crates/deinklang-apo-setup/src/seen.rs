//! What one run of the setup saw of the microphones: one list, with an entry
//! for each microphone the effect was on, was tried on or was taken from.
//!
//! A run can deal with several of them, and end in many ways. So what a look
//! finds goes into the entry of that microphone and nowhere else, and only a
//! new look at the same one changes it. The end of the run, whichever it is,
//! says of every entry what is not plainly good ([`Seen::tell`]), and what is
//! said of the whole ("everything is as it was before") goes by the whole
//! list. Handed from step to step as a result, the finding about one
//! microphone took the place of that about another, and nobody heard of it.

use crate::endpoint::NO_NAME;
use crate::install::System;
use crate::journal::{Backup, guid_of};
use crate::registry::same_name;
use crate::selftest::StreamFault;
use crate::text;

/// One microphone. With none of the three findings it is plainly good, or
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
    /// Whether all this was said, and nobody looked since.
    told: bool,
}

impl Microphone {
    /// Notes what came of an ordinary recording.
    pub fn tried(&mut self, opened: Result<(), StreamFault>) {
        self.shut = opened.err();
        self.unlooked = None;
        self.told = false;
    }

    /// Notes that none was tried, and why.
    pub fn not_tried(&mut self, why: &'static str) {
        self.unlooked = Some(why);
        self.told = false;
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

    /// Takes in a microphone by its full identifier. The first name it is
    /// given stays: Windows may not tell one any more.
    pub fn know(&mut self, endpoint: &str, name: Option<&str>) {
        let known = self.of(endpoint);
        endpoint.clone_into(&mut known.endpoint);
        if known.name.is_none() {
            known.name = name.filter(|name| *name != NO_NAME).map(str::to_owned);
        }
    }

    /// Takes in all that a backup names.
    pub fn know_all(&mut self, backup: &Backup) {
        for (endpoint, name) in backup.microphones() {
            self.know(endpoint, name);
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

    pub fn all_open(&self) -> bool {
        self.microphones.iter().all(Microphone::opens)
    }

    /// Whether the backup has to stay for any of them.
    pub fn keep_the_backup(&self) -> bool {
        self.microphones.iter().any(|known| known.kept.is_some())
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

    /// Says of every microphone, by its name, what is not plainly good. That is
    /// the end of every run, and comes before the backup forgets a microphone
    /// too: if the run is ended after that, no other one knows of it.
    pub fn tell(&mut self, system: &mut dyn System) {
        let untold = self.microphones.iter_mut().filter(|known| !known.told);
        let untold: Vec<_> = untold
            .map(|known| {
                known.told = true;
                known.clone()
            })
            .collect();
        for microphone in untold {
            let name = self.name_of(system, &microphone.endpoint);
            if let Some(fault) = &microphone.shut {
                system.say(&text::shut(&name, fault, microphone.on_record));
            }
            if let Some(why) = microphone.unlooked {
                system.say(&text::not_looked_at(&name, why, microphone.on_record));
            }
            if let Some(why) = &microphone.kept {
                system.say(&text::stays_in_the_backup(&name, why));
            }
        }
    }
}
