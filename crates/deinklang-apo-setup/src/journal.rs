//! The backup: a record of every registry value the installation changes,
//! written before the value is touched, from which the changes are taken
//! back.
//!
//! It is a TOML file an administrator can read (and, if all else fails,
//! follow by hand in the registry editor). Values are kept raw, as their
//! type number and their bytes in hexadecimal, so that what is restored is
//! exactly what was there:
//!
//! ```toml
//! version = 1
//! closed = true       # the last line says that this is all of it
//! endpoint = "{0.0.1.00000000}.{6b4e9d1c-...}"
//! endpoint_name = "Microphone (Scarlett 2i2 USB)"
//! slot = "efx"        # only while the installation is whole
//! build = "85944171f73967e8"
//! program = "0.1.0"   # the version of the setup
//! block = "shared-3.bin"
//!
//! [reaches]           # what the self-test saw
//! default = "ran"
//! raw = "unknown"     # ... and the other two
//!
//! [[keys]]            # keys that did not exist before
//! key = 'SOFTWARE\Classes\CLSID\{00FC2DDE-...}'
//! ours = true         # ours alone: removed with everything in it
//!
//! [[changes]]         # in the order they were made
//! key = 'SOFTWARE\Microsoft\...\FxProperties'
//! name = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7"
//! [changes.after]     # no "before": the value did not exist
//! kind = 1
//! data = "7b0030003000..."
//!
//! [[unseen]]          # a recording failed, no format was left, or other
//!                     # effects came back; not all kinds of recording were
//!                     # seen to open since
//! endpoint = "{0.0.1.00000000}.{6b4e9d1c-...}"
//! name = "Microphone (Scarlett 2i2 USB)"
//! failed = true       # the first of the three
//!
//! [[formats]]         # what Windows keeps of the microphone's formats
//! endpoint = "{0.0.1.00000000}.{6b4e9d1c-...}"
//! name = "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},3"
//! off = true          # only if read while its effects were switched off
//! [formats.value]
//! kind = 3
//! data = "4100000001000000..."
//! # end of the backup
//! ```
//!
//! After a removal that only kept the file for the formats it says
//! `removed = true` ([`Journal::keep_for_formats`]). Then there is nothing to
//! take back.
//!
//! While one installation takes the place of another, the table
//! `[previous]` tells of the one that was there ([`Previous`]).
//!
//! Three rules make the file tell the truth wherever the program is ended
//! or the power fails:
//!
//! * It lists a change before the registry has it, and until the registry
//!   on the disk has the original back. So it may name too much, which is
//!   harmless, and never too little.
//! * It names a slot only while an installation is whole
//!   ([`Journal::finish`], [`Journal::abandon`]).
//! * Its copy, `backup.toml.old`, is written first and knows the same, so
//!   that nothing is lost if the file itself is damaged. The copy alone
//!   means nothing: whether there is an installation is the file's to say.
//!
//! `uninstall` follows the file with administrator rights, and can get
//! past access lists with them. So a file is only followed if all it names
//! is what an installation changes ([`Backup::in_scope`]): the effect
//! values of the one microphone, the switch for unsigned effects, and the
//! processing object's own two keys. The formats ([`crate::formats`]) name no
//! key, only a microphone and a value of the sets Windows keeps formats in,
//! and what they hold is handed back to Windows as it is. The directory
//! belongs to the administrators and is refused if it does not
//! (`crate::win`), so whoever could write here could write to the registry as
//! well.

use std::fmt;
use std::fs::File;
#[cfg(not(windows))]
use std::fs::rename;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use deinklang_windows::identity::{
    BLOCK_FILE, UNNUMBERED_BLOCK_FILE, is_block_name, is_library_name,
};
use serde::{Deserialize, Serialize};

use crate::endpoint::{BeforeTheMix, FxState, is_guid};
use crate::formats::is_kept;
use crate::names;
use crate::registry::{Registry, Value, same_name};
use crate::retry::{in_use, patiently, pause};
use crate::selftest::Reaches;
use crate::text;
#[cfg(windows)]
use crate::win::rename_through as rename;

/// What the file is called, in the directory below `%ProgramData%`.
pub const BACKUP_FILE: &str = "backup.toml";

/// A file next to it with a beat that goes up once a second while a setup is
/// at work, so that whoever finds an installation that is not whole can tell
/// one that is being changed from one that was left behind
/// ([`crate::progress`]).
pub const PROGRESS_FILE: &str = "progress.toml";

/// Version of the file format.
const VERSION: u32 = 1;

/// No backup is longer than this. The service of any user reads the file too,
/// and before the first installation every account can put one there.
const LIMIT: u64 = 16 << 20;

/// The last line. A file that was cut off can still be good TOML, only with
/// a change missing or, worse, without the value a change replaced.
const END: &str = "# end of the backup";

/// How often and how long to wait for whoever is reading the file while it
/// is to be replaced: one second. In tests nobody will let go of it.
const TRIES: u32 = 20;
const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 50 });

/// A registry value in the file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    kind: u32,
    data: String,
}

impl From<&Value> for Stored {
    fn from(value: &Value) -> Self {
        Self {
            kind: value.kind,
            data: value
                .data
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        }
    }
}

impl Stored {
    pub fn value(&self) -> io::Result<Value> {
        let broken = || io::Error::new(io::ErrorKind::InvalidData, "backup: broken value data");
        if !self.data.is_ascii() || !self.data.len().is_multiple_of(2) {
            return Err(broken());
        }
        let data = (0..self.data.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&self.data[at..at + 2], 16).map_err(|_| broken()))
            .collect::<io::Result<Vec<u8>>>()?;
        Ok(Value {
            kind: self.kind,
            data,
        })
    }
}

/// One value that was changed: what it held before and what was written.
/// A side that is missing means the value did not exist.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<Stored>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<Stored>,
}

/// A value Windows keeps of a microphone's formats ([`crate::formats`]), as
/// it was without Deinklang's effect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Format {
    /// The microphone, as the audio API names it: while an effect moves from
    /// one to another, there are two.
    pub endpoint: String,
    pub name: String,
    /// Whether "audio enhancements" were switched off when it was read: then it
    /// was made for a microphone without effects, and is no good for one on
    /// which they run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    value: Stored,
}

impl Format {
    pub fn new(endpoint: &str, name: &str, value: &Value) -> Self {
        Self {
            endpoint: endpoint.to_owned(),
            name: name.to_owned(),
            off: false,
            value: Stored::from(value),
        }
    }

    pub fn value(&self) -> io::Result<Value> {
        self.value.value()
    }
}

/// A microphone nobody saw work since something may have cost it its formats
/// ([`Journal::doubt`]). The name is for the user: the effect may be on another
/// one by now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Unseen {
    endpoint: String,
    /// Missing if it could not be told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// Whether a recording was seen to fail. Without that nothing speaks of
    /// harm, and the user is not told that there was any.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    failed: bool,
}

/// A key that was created.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedKey {
    pub key: String,
    /// Whether the key is the processing object's alone and goes with
    /// everything in it. Any other key only goes if it is empty again.
    pub ours: bool,
}

/// What there is to know about an installation that is being replaced: for
/// putting it back if the new one does not run, and for carrying over what
/// the user had chosen, also when the replacing was interrupted and is
/// begun again. Its library and its block stay until the new one runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Previous {
    pub endpoint: String,
    pub endpoint_name: String,
    pub slot: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    pub block: String,
    /// The mode it ran in, by name, if its block could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Whether it had set the switch for unsigned effects.
    #[serde(default)]
    pub unsigned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reaches: Option<Reaches>,
}

/// The contents of the backup file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    version: u32,
    /// Whether the file ends with [`END`]. The first ones did not.
    #[serde(default)]
    closed: bool,
    /// The microphone the object is attached to, as the audio API names it.
    pub endpoint: String,
    pub endpoint_name: String,
    /// The slot in use. Missing from before the first change of anything
    /// that is done to the machine until an installation is whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    /// Where the library was copied to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<String>,
    /// Which build of the library that is, as in the file's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// The version of the setup that made the installation. The first ones
    /// did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// The file of the shared block ([`Backup::block_file`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<String>,
    /// Whether the effect is off the microphone and nothing is left to put
    /// back but the formats, for which alone the file is still there. Nothing
    /// else tells that from a removal that was ended after its last change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
    /// The microphones that were not seen to work in every way since
    /// something may have cost them their formats ([`Journal::doubt`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unseen: Vec<Unseen>,
    /// For which kinds of stream the self-test saw the object run. Missing
    /// if it was not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reaches: Option<Reaches>,
    /// What the value that switches the microphone's effects off
    /// ([`names::DISABLE_EFFECTS`]) held when the run began that made this
    /// installation, if it was there. Windows sets that value by itself when an
    /// effect fails to start; with this the same run can take that back when it
    /// takes the installation back. No later run goes by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enhancements: Option<Stored>,
    /// The installation this one takes the place of, until this one is
    /// whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Previous>,
    #[serde(default)]
    pub keys: Vec<CreatedKey>,
    #[serde(default)]
    pub changes: Vec<Change>,
    /// What Windows keeps of the formats. Not changes: the setup never writes
    /// them but to give them back. A setup that does not know them leaves
    /// them out and does what it always did, so they are no reason for
    /// another [`VERSION`], which would keep it from removing the effect.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    formats: Vec<Format>,
}

/// Whether an `install` that found the backup `before` and left `now` ended
/// with the installation that was there gone, and none in its place. Its
/// exit code says what came of the new one only. The file may be there
/// still, without the older one: that is given up before its files go
/// ([`Journal::abandon`]).
pub fn none_left(before: &io::Result<Option<Journal>>, now: &io::Result<Option<Journal>>) -> bool {
    let was_there = matches!(
        before,
        Ok(Some(Journal { backup, .. })) if backup.slot.is_some() || backup.previous.is_some()
    );
    let gone = match now {
        Ok(None) => true,
        Ok(Some(Journal { backup, .. })) => backup.slot.is_none() && backup.previous.is_none(),
        Err(_) => false,
    };
    was_there && gone
}

/// The GUID in the identifier of a microphone (see `Endpoint::guid`).
pub fn guid_of(endpoint: &str) -> &str {
    endpoint.rsplit('.').next().unwrap_or_default()
}

impl Backup {
    /// The microphones it names, some more than once, and what they are called
    /// where it says so: the effect is or was on them. An earlier setup
    /// recorded no formats, and then only a look tells whether one opens.
    pub fn microphones(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        let previous = self.previous.iter();
        let unseen = self.unseen.iter();
        let formats = self.formats.iter();
        std::iter::once((&*self.endpoint, Some(&*self.endpoint_name)))
            .chain(previous.map(|it| (&*it.endpoint, Some(&*it.endpoint_name))))
            .chain(unseen.map(|it| (&*it.endpoint, it.name.as_deref())))
            .chain(formats.map(|it| (&*it.endpoint, None)))
    }

    /// What the backup of an installation says before anything is changed.
    fn begin(endpoint: &str, endpoint_name: &str, enhancements: Option<&Value>) -> Self {
        Self {
            version: VERSION,
            closed: true,
            endpoint: endpoint.to_owned(),
            endpoint_name: endpoint_name.to_owned(),
            program: Some(env!("CARGO_PKG_VERSION").to_owned()),
            block: Some(BLOCK_FILE.to_owned()),
            enhancements: enhancements.map(Stored::from),
            ..Self::default()
        }
    }

    /// Whether something is unfinished and an installation that was to be
    /// replaced is noted: the next `install` can bring that one back.
    pub fn keeps_older(&self) -> bool {
        self.slot.is_none() && self.previous.is_some()
    }

    /// What the microphones are called whose formats it has, none for one
    /// without a name.
    pub fn kept_for(&self) -> Vec<(&str, Option<&str>)> {
        let mut found: Vec<(&str, Option<&str>)> = Vec::new();
        for format in &self.formats {
            let same = |endpoint: &str| same_name(endpoint, &format.endpoint);
            if !found.iter().any(|(endpoint, _)| same(endpoint)) {
                let name = self
                    .microphones()
                    .find_map(|(endpoint, name)| name.filter(|_| same(endpoint)));
                found.push((&format.endpoint, name));
            }
        }
        found
    }

    /// What the effects of the microphone with this GUID are without Deinklang,
    /// if they are `now` what this says: the changes on record are taken back.
    pub fn taken_back(&self, guid: &str, now: &FxState) -> FxState {
        let key = names::fx_key(guid);
        let mut then = now.clone();
        for change in self.changes.iter().rev() {
            if same_name(&change.key, &key) {
                then.values
                    .retain(|(name, _)| !same_name(name, &change.name));
                let before = change.before.as_ref().and_then(|it| it.value().ok());
                then.values
                    .extend(before.map(|value| (change.name.clone(), value)));
            }
        }
        then
    }

    /// The GUID that names the microphone's registry key (see
    /// `Endpoint::guid`).
    pub fn endpoint_guid(&self) -> &str {
        guid_of(&self.endpoint)
    }

    /// The name of the file with the installation's shared block.
    pub fn block_file(&self) -> &str {
        self.block.as_deref().unwrap_or(UNNUMBERED_BLOCK_FILE)
    }

    /// Whether the installation set the switch for unsigned effects.
    pub fn sets_switch(&self) -> bool {
        let set = Some(Stored::from(&Value::dword(1)));
        self.changes
            .iter()
            .any(|change| same_name(&change.name, names::SWITCH) && change.after == set)
    }

    /// Whether every value holds what the installation wrote; otherwise
    /// the first that does not. Left out is the switch for the microphone's
    /// effects: whether they run in spite of it is for a test to say.
    pub fn changed_since(&self, registry: &dyn Registry) -> io::Result<Option<String>> {
        let changes = self.changes.iter();
        for change in changes.filter(|change| !same_name(&change.name, names::DISABLE_EFFECTS)) {
            let now = registry.get(&change.key, &change.name)?;
            if now.as_ref().map(Stored::from) != change.after {
                return Ok(Some(format!(r"{}\{}", change.key, change.name)));
            }
        }
        Ok(None)
    }

    /// This installation, as one that is to be replaced. `mode` is the one
    /// it runs in, if that is known. None if it is not whole.
    pub fn as_previous(&self, mode: Option<&str>) -> Option<Previous> {
        Some(Previous {
            endpoint: self.endpoint.clone(),
            endpoint_name: self.endpoint_name.clone(),
            slot: self.slot.clone()?,
            library: self.library.clone(),
            build: self.build.clone(),
            program: self.program.clone(),
            block: self.block_file().to_owned(),
            mode: mode.map(str::to_owned),
            unsigned: self.sets_switch(),
            reaches: self.reaches,
        })
    }

    /// Checks that the backup names nothing but what an installation
    /// changes. A file that does was not written by this program, and
    /// following it could change any value and delete any key of the
    /// machine.
    pub fn in_scope(&self) -> Result<(), String> {
        let guid = self.endpoint_guid();
        if !is_guid(guid) {
            return Err(format!("\"{}\" does not name a microphone", self.endpoint));
        }
        let effects = names::fx_key(guid);
        let blocks = [
            self.block.as_ref(),
            self.previous.as_ref().map(|it| &it.block),
        ];
        if let Some(file) = blocks
            .into_iter()
            .flatten()
            .find(|file| !is_block_name(file))
        {
            return Err(format!("\"{file}\" is not a shared block"));
        }
        if let Some(previous) = &self.previous {
            if !is_guid(guid_of(&previous.endpoint)) {
                return Err(format!(
                    "\"{}\" does not name a microphone",
                    previous.endpoint
                ));
            }
            // It would be registered again, and loaded by the audio engine.
            // Where it lies is checked where that is known (`crate::win`).
            let library = previous.library.as_deref().unwrap_or_default();
            let file = library.rsplit('\\').next().unwrap_or_default();
            if !library.is_empty() && !is_library_name(file) {
                return Err(format!("\"{library}\" is not a library of Deinklang"));
            }
        }
        for change in &self.changes {
            let ours = same_name(&change.key, &effects)
                || (same_name(&change.key, names::AUDIO) && same_name(&change.name, names::SWITCH));
            if !ours {
                return Err(format!(
                    r"it names the value {}\{}, which no installation changes",
                    change.key, change.name
                ));
            }
        }
        for format in &self.formats {
            let sound = format
                .value()
                .is_ok_and(|value| is_kept(&format.name, &value));
            if !is_guid(guid_of(&format.endpoint)) || !sound {
                return Err(format!(
                    "\"{}\" of \"{}\" is no format Windows keeps of a microphone",
                    format.name, format.endpoint
                ));
            }
        }
        for created in &self.keys {
            let allowed: &[String] = if created.ours {
                &[names::class_key(), names::apo_key()]
            } else {
                &[effects.clone(), names::AUDIO.to_owned()]
            };
            if !allowed.iter().any(|key| same_name(&created.key, key)) {
                return Err(format!(
                    "it names the key {}, which no installation creates",
                    created.key
                ));
            }
        }
        Ok(())
    }
}

/// Which changes to take back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Undo {
    /// All of them, whatever the values hold now: for an installation that
    /// is abandoned moments after it began.
    Everything,
    /// Only values that still hold what was written. One that changed since
    /// (a driver update, another installer) is somebody else's by now.
    Untouched,
}

/// What taking changes back came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Undone {
    /// Things the user should know, such as values that were left alone.
    pub notes: Vec<String>,
    /// What could not be put back.
    pub failures: Vec<String>,
    /// Why the file could not be told. It then lists more than there is
    /// left to put back.
    pub unrecorded: Option<String>,
}

/// The backup file and what it holds.
#[derive(Debug)]
pub struct Journal {
    path: PathBuf,
    pub backup: Backup,
    /// Whether the file is damaged and this is its copy.
    pub recovered: bool,
    /// Whether the last save got through.
    saved: bool,
}

/// Where the copy is.
fn copy(path: &Path) -> PathBuf {
    path.with_extension("toml.old")
}

/// Where the next version is written before it takes a file's place.
fn newer(path: &Path) -> PathBuf {
    path.with_extension("toml.new")
}

/// All files the backup at `path` consists of, now or for a moment.
pub fn files(path: &Path) -> [PathBuf; 3] {
    [path.to_owned(), copy(path), newer(path)]
}

/// Why the copy of a damaged backup could not be read either, in words that name
/// both files. What the system said stays with it ([`is_the_system_s`]).
#[derive(Debug)]
struct CopyUnread {
    words: String,
    cause: io::Error,
}

impl fmt::Display for CopyUnread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.words)
    }
}

impl std::error::Error for CopyUnread {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.cause)
    }
}

/// Whether an error of [`Journal::load`] is the system's own, of the file or of
/// its copy. What looks at whose a file is refuses with the same kind of error,
/// but that one has no number of the system.
pub fn is_the_system_s(error: &io::Error) -> bool {
    let cause = std::error::Error::source(error).and_then(|cause| cause.downcast_ref());
    cause.unwrap_or(error).raw_os_error().is_some()
}

/// Removes what may lie next to the file: its copy, which must not outlive
/// the installation, because a later one would fall back to it, and a
/// version that was never finished.
pub fn remove_spares(path: &Path) -> io::Result<()> {
    // Nothing ever reads this one, so it is no harm if it stays.
    let _ = std::fs::remove_file(newer(path));
    match std::fs::remove_file(copy(path)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Writes a file and waits until it is on the disk: it has to survive the
/// power failing in the very moment the registry is changed.
fn write_through(path: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(text.as_bytes())?;
    if cfg!(test) {
        // The tests of this crate end installations at every single change,
        // which is thousands of files, and none of them pulls the plug.
        // For the same reason they are not renamed through to the disk on
        // Windows (`crate::win::rename_through`). tests/backup.rs does wait,
        // for both.
        return Ok(());
    }
    file.sync_all()
}

/// Puts `text` in the place of a file: written next to it and renamed, so
/// that a crash cannot leave half of it behind. Somebody who has either
/// file open is waited for.
///
/// It returns when the new name is on the disk too: until then a power
/// failure brings back the version before, which knows nothing of the
/// change that comes next. That is a step of its own, because it can be
/// tried again, and the renaming cannot once it is done. So if it fails for
/// good, `text` is in place and an error is returned all the same.
fn replace(
    file: &Path,
    next: &Path,
    text: &str,
    settle: &mut Settle,
    mut wait: impl FnMut(),
) -> io::Result<()> {
    patiently(TRIES, &mut wait, || write_through(next, text))?;
    patiently(TRIES, &mut wait, || rename(next, file))?;
    patiently(TRIES, &mut wait, || settle(file))
}

/// Waits until a file that was renamed is on the disk under its new name:
/// [`settle`], or what a test has in its place.
type Settle<'a> = dyn FnMut(&Path) -> io::Result<()> + 'a;

/// [`settle`], which the tests of this crate leave out as they do the
/// waiting in [`write_through`] and, on Windows, in the renaming.
fn settled(file: &Path) -> io::Result<()> {
    if cfg!(test) { Ok(()) } else { settle(file) }
}

/// Waits until a file that was renamed is on the disk under its new name.
/// Windows can come back from renaming before that, also when it is asked
/// to wait (`crate::win::rename_through`): when the power was cut in that
/// moment, the version before was there again. Flushing the file itself
/// takes its name along.
#[cfg(windows)]
fn settle(file: &Path) -> io::Result<()> {
    // Only who may write to a file can have it flushed.
    File::options().write(true).open(file)?.sync_all()
}

/// The same where the setup is only tested: what a directory holds is
/// written when the directory is.
#[cfg(not(windows))]
fn settle(file: &Path) -> io::Result<()> {
    File::open(file.parent().unwrap_or(file))?.sync_all()
}

fn parse(text: &str) -> io::Result<Backup> {
    /// All that is certain about the format of another version.
    #[derive(Deserialize)]
    struct Head {
        version: u32,
    }

    let damaged = |reason: String| io::Error::new(io::ErrorKind::InvalidData, reason);
    let head: Head = toml::from_str(text).map_err(|error| damaged(error.to_string()))?;
    if head.version > VERSION {
        // Not damaged, so no reason to look at the copy.
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "it was written by a newer version of this program (format version {}, this \
                 one reads {VERSION}); use that one",
                head.version
            ),
        ));
    }
    if head.version < VERSION {
        return Err(damaged(format!(
            "there is no format version {}",
            head.version
        )));
    }
    let backup: Backup = toml::from_str(text).map_err(|error| damaged(error.to_string()))?;
    if backup.closed && !text.trim_end().ends_with(END) {
        return Err(damaged("it was cut off".to_owned()));
    }
    // Better to find a broken value now than half-way through undoing.
    let changed = backup
        .changes
        .iter()
        .flat_map(|change| [&change.before, &change.after]);
    for stored in changed.chain([&backup.enhancements]).flatten() {
        stored.value()?;
    }
    Ok(backup)
}

impl Journal {
    /// Starts the backup of a new installation. Fails if there is one
    /// already: two installations would overwrite each other's originals.
    /// `enhancements` is for [`Backup::enhancements`].
    pub fn create(
        path: &Path,
        endpoint: &str,
        endpoint_name: &str,
        enhancements: Option<&Value>,
    ) -> io::Result<Self> {
        Self::create_with(path, endpoint, endpoint_name, enhancements, &mut settled)
    }

    fn create_with(
        path: &Path,
        endpoint: &str,
        endpoint_name: &str,
        enhancements: Option<&Value>,
        settle: &mut Settle,
    ) -> io::Result<Self> {
        if path.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} exists", path.display()),
            ));
        }
        remove_spares(path)?;
        let mut journal = Self {
            path: path.to_owned(),
            recovered: false,
            saved: true,
            backup: Backup::begin(endpoint, endpoint_name, enhancements),
        };
        if let Err(error) = journal.save_with(settle) {
            // Nothing has begun that it could tell of. The file itself can
            // be there: it comes last, but what failed may be waiting for
            // its name to be on the disk.
            let _ = remove_spares(path);
            let removed = patiently(TRIES, pause(PAUSE), || std::fs::remove_file(path));
            return Err(match removed {
                Err(why) if why.kind() != io::ErrorKind::NotFound => io::Error::new(
                    error.kind(),
                    format!("{error}; {}", text::beginning_stays(&why)),
                ),
                _ => error,
            });
        }
        Ok(journal)
    }

    /// Reads the backup of the current installation, if there is one. In
    /// place of a damaged file its copy is read, if that is whole; if the copy
    /// cannot be read, that is the error, because it may soon be over. A file
    /// that names anything an installation does not change is refused
    /// ([`Backup::in_scope`]), and one of a newer version too
    /// ([`io::ErrorKind::Unsupported`]).
    pub fn load(path: &Path) -> io::Result<Option<Self>> {
        match Self::read(path) {
            Ok(None) => Ok(None),
            Ok(Some(journal)) => journal.checked(path).map(Some),
            Err(damage) if damage.kind() == io::ErrorKind::InvalidData => {
                let copy = copy(path);
                let journal = match Self::read(&copy) {
                    Ok(Some(journal)) => journal,
                    Err(error)
                        if !matches!(
                            error.kind(),
                            io::ErrorKind::InvalidData | io::ErrorKind::Unsupported
                        ) =>
                    {
                        // The copy is named next to what was wrong with the
                        // backup, which names its own file except where its
                        // bytes are no text. Otherwise the user looks for the
                        // other program at the wrong one. The error itself
                        // has no number of the system any more, so the kind
                        // has to say that a file is in use.
                        let kind = if in_use(&error) {
                            io::ErrorKind::ResourceBusy
                        } else {
                            error.kind()
                        };
                        let copy = copy.display();
                        let words = format!("{damage}; its copy {copy}: {error}");
                        let cause = error;
                        return Err(io::Error::new(kind, CopyUnread { words, cause }));
                    }
                    _ => return Err(damage),
                };
                let journal = journal.checked(&copy)?;
                Ok(Some(Self {
                    path: path.to_owned(),
                    recovered: true,
                    saved: true,
                    ..journal
                }))
            }
            Err(error) => Err(error),
        }
    }

    /// Refuses a backup, read from `path`, that names what it should not.
    fn checked(self, path: &Path) -> io::Result<Self> {
        self.backup.in_scope().map_err(|reason| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {reason}", path.display()),
            )
        })?;
        Ok(self)
    }

    /// Reads a backup file as far as its format goes.
    fn read(path: &Path) -> io::Result<Option<Self>> {
        let mut text = String::new();
        let read = File::open(path)
            .and_then(|file| file.take(LIMIT + 1).read_to_string(&mut text))
            .and_then(|length| {
                if length as u64 > LIMIT {
                    let reason = format!("{}: it is too long for a backup", path.display());
                    return Err(io::Error::new(io::ErrorKind::InvalidData, reason));
                }
                Ok(())
            });
        match read {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            read => read?,
        }
        let backup = parse(&text).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        Ok(Some(Self {
            path: path.to_owned(),
            backup,
            recovered: false,
            saved: true,
        }))
    }

    pub fn save(&mut self) -> io::Result<()> {
        self.save_with(&mut settled)
    }

    fn save_with(&mut self, settle: &mut Settle) -> io::Result<()> {
        self.saved = false;
        self.backup.closed = true;
        let backup = toml::to_string_pretty(&self.backup).map_err(io::Error::other)?;
        let text = format!("{backup}{END}\n");
        let next = newer(&self.path);
        for file in [&copy(&self.path), &self.path] {
            replace(file, &next, &text, settle, pause(PAUSE))?;
        }
        self.saved = true;
        Ok(())
    }

    /// Notes that the installation is whole, in `slot`, and drops the formats
    /// of the microphones `seen` to work without them. Not before: if this
    /// fails, the effect may go back to one of those.
    pub fn finish(
        &mut self,
        registry: &mut dyn Registry,
        slot: &str,
        seen: &[String],
    ) -> io::Result<()> {
        self.finish_with(registry, slot, seen, &mut settled)
    }

    fn finish_with(
        &mut self,
        registry: &mut dyn Registry,
        slot: &str,
        seen: &[String],
        settle: &mut Settle,
    ) -> io::Result<()> {
        registry.flush()?;
        let before = self.backup.clone();
        self.backup.slot = Some(slot.to_owned());
        self.backup.previous = None;
        for microphone in seen {
            self.forget_formats_of(microphone);
        }
        let saved = self.save_with(settle);
        if saved.is_err() {
            // What follows is taking back, and must not be saved as whole.
            // The files may say so already, for the reason in `replace`. If
            // they cannot be written now either, taking back tries again.
            self.backup = Backup {
                slot: None,
                ..before
            };
            let _ = self.save_with(settle);
        }
        saved
    }

    /// Notes that another installation is about to take the place of this
    /// one, and what this one is ([`Previous`]; `mode` is the one it runs
    /// in). It is not whole from here on. If this fails, nothing may be
    /// changed. One that is not whole already is left as it is: what it
    /// was to replace is still the last that worked.
    pub fn supersede(&mut self, mode: Option<&str>) -> io::Result<()> {
        let Some(previous) = self.backup.as_previous(mode) else {
            return Ok(());
        };
        self.rewrite(Backup {
            previous: Some(previous),
            slot: None,
            ..self.backup.clone()
        })
    }

    /// Puts `next` in the place of what the backup says, or leaves it as it
    /// is if that fails.
    fn rewrite(&mut self, next: Backup) -> io::Result<()> {
        if self.backup == next {
            return Ok(());
        }
        let before = std::mem::replace(&mut self.backup, next);
        let saved = self.save();
        if saved.is_err() {
            // One of the two files may say it already.
            self.backup = before;
            let _ = self.save();
        }
        saved
    }

    /// Begins the record of another installation in the same file, once
    /// everything the one before had changed is put back. The file is there
    /// all the while, so whatever ends the program, the next one knows that
    /// something was under way.
    pub fn renew(
        &mut self,
        endpoint: &str,
        endpoint_name: &str,
        enhancements: Option<&Value>,
    ) -> io::Result<()> {
        if !self.backup.changes.is_empty() || !self.backup.keys.is_empty() {
            return Err(io::Error::other(
                "the backup still lists changes that were not put back",
            ));
        }
        let fresh = Backup {
            previous: self.backup.previous.clone(),
            formats: self.backup.formats.clone(),
            unseen: self.backup.unseen.clone(),
            ..Backup::begin(endpoint, endpoint_name, enhancements)
        };
        if self.backup != fresh {
            self.backup = fresh;
            self.save()?;
        }
        Ok(())
    }

    /// Notes what Windows keeps of a microphone's formats, which has to be
    /// read while Deinklang's effect is not on it. A microphone that is on
    /// record keeps that record as it is: with anything added since, it would
    /// be a mixture. Only one from while the effects were switched off gives way
    /// to one with them that lacks none of it. If something is missing, it may be
    /// the better one: Windows minds the switch when its audio services start, so
    /// after one that was switched since, what is there was made with the
    /// effects. If this fails, nothing may be changed.
    ///
    /// `now` is of one microphone.
    pub fn keep_formats(&mut self, now: &[Format]) -> io::Result<()> {
        let Some(first) = now.first() else {
            return Ok(());
        };
        let mut next = self.backup.clone();
        let is_the_same = |known: &Format| same_name(&known.endpoint, &first.endpoint);
        let gives_way = |known: &Format| {
            let mut better = now.iter().filter(|it| !it.off);
            known.off && better.any(|it| same_name(&it.name, &known.name))
        };
        let mut known = next.formats.iter().filter(|it| is_the_same(it));
        if known.all(gives_way) {
            next.formats.retain(|it| !is_the_same(it));
            next.formats.extend(now.iter().cloned());
        }
        self.rewrite(next)
    }

    /// The effects a microphone's values on record were made for. None if there
    /// are none.
    pub fn formats_were_made_for(
        &self,
        registry: &dyn Registry,
        endpoint: &str,
    ) -> Option<BeforeTheMix> {
        let mut formats = self.backup.formats.iter();
        let one = formats.find(|format| same_name(&format.endpoint, endpoint))?;
        if one.off {
            return Some(BeforeTheMix::switched_off());
        }
        let guid = guid_of(endpoint);
        // What cannot be read fits nothing that could be compared with it.
        let now = FxState::read(registry, guid).unwrap_or_default();
        let mut without = self.backup.taken_back(guid, &now);
        without
            .values
            .retain(|(name, _)| !same_name(name, names::DISABLE_EFFECTS));
        Some(without.before_the_mix())
    }

    /// The microphones there are such values of.
    pub fn microphones_with_formats(&self) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        for format in &self.backup.formats {
            if !found.iter().any(|known| same_name(known, &format.endpoint)) {
                found.push(format.endpoint.clone());
            }
        }
        found
    }

    /// Those of one microphone.
    pub fn formats_of(&self, endpoint: &str) -> Vec<Format> {
        let formats = self.backup.formats.iter();
        formats
            .filter(|format| same_name(&format.endpoint, endpoint))
            .cloned()
            .collect()
    }

    /// Drops those of a microphone; in the file with the next
    /// [`Journal::save`].
    pub fn forget_formats_of(&mut self, endpoint: &str) {
        self.backup
            .formats
            .retain(|format| !same_name(&format.endpoint, endpoint));
        self.backup
            .unseen
            .retain(|known| !same_name(&known.endpoint, endpoint));
    }

    /// Notes that something may have cost a microphone its formats, and whether
    /// that is because a recording was seen to have `failed`. Until all kinds
    /// were seen to open, its values may be nowhere but in here, also for a
    /// later run, which may find nothing missing. If this fails, none may be
    /// written. This run knows it all the same, and so does the file with the
    /// next [`Journal::save`].
    pub fn doubt(&mut self, endpoint: &str, name: Option<String>, failed: bool) -> io::Result<()> {
        let mut unseen = self.backup.unseen.iter_mut();
        match unseen.find(|known| same_name(&known.endpoint, endpoint)) {
            Some(known) if (known.failed || !failed) && self.saved => return Ok(()),
            Some(known) => known.failed |= failed,
            None => self.backup.unseen.push(Unseen {
                endpoint: endpoint.to_owned(),
                name,
                failed,
            }),
        }
        self.save()
    }

    /// Takes that back. In the file with the next [`Journal::save`] or now; one
    /// that says it still is no harm.
    pub fn trust(&mut self, endpoint: &str) {
        if self.is_in_doubt(endpoint) {
            let unseen = &mut self.backup.unseen;
            unseen.retain(|known| !same_name(&known.endpoint, endpoint));
            let _ = self.save();
        }
    }

    /// Whether that is noted of a microphone.
    pub fn is_in_doubt(&self, endpoint: &str) -> bool {
        let mut unseen = self.backup.unseen.iter();
        unseen.any(|known| same_name(&known.endpoint, endpoint))
    }

    /// Whether it is because a recording failed.
    pub fn has_failed(&self, endpoint: &str) -> bool {
        let mut unseen = self.backup.unseen.iter();
        unseen.any(|known| known.failed && same_name(&known.endpoint, endpoint))
    }

    /// Notes that all of Deinklang is about to go: the installation is not
    /// whole from here on, and one that was to be replaced does not come
    /// back. If this fails, nothing may be changed that was not under way
    /// already, and only `uninstall` may remove files then. Of a backup that is
    /// only kept for the formats, nothing changes.
    pub fn abandon(&mut self) -> io::Result<()> {
        self.rewrite(Backup {
            slot: None,
            previous: None,
            ..self.backup.clone()
        })
    }

    /// Notes that all of Deinklang is gone, and the file only stays for the
    /// formats of these microphones, each with its name if that is known. The
    /// others are in order, and theirs go. If that cannot be noted, it counts
    /// as a removal that did not finish, and the next one goes on from there all
    /// the same.
    pub fn keep_for_formats(&mut self, microphones: &[(String, Option<String>)]) {
        let mut next = self.backup.clone();
        next.removed = true;
        next.formats.retain(|format| {
            let mut kept = microphones.iter();
            kept.any(|(endpoint, _)| same_name(endpoint, &format.endpoint))
        });
        let mut before = std::mem::take(&mut next.unseen);
        next.unseen = microphones
            .iter()
            .map(|(endpoint, name)| {
                let known = before
                    .iter_mut()
                    .find(|known| same_name(&known.endpoint, endpoint));
                Unseen {
                    endpoint: endpoint.clone(),
                    failed: known.as_ref().is_some_and(|known| known.failed),
                    name: name.clone().or(known.and_then(|known| known.name.take())),
                }
            })
            .collect();
        let _ = self.rewrite(next);
    }

    /// Notes that something of Deinklang may be there all the same, after a
    /// removal over a file that was only kept for the formats and could not
    /// finish.
    pub fn reopen(&mut self) {
        let _ = self.rewrite(Backup {
            removed: false,
            ..self.backup.clone()
        });
    }

    /// Removes the files: nothing is left to put back. The file itself
    /// goes last, so that its copy is never left alone.
    pub fn discard(self, registry: &mut dyn Registry) -> io::Result<()> {
        registry.flush()?;
        remove_spares(&self.path)?;
        std::fs::remove_file(&self.path)
    }

    /// Writes (or, with no value, removes) a registry value, after noting
    /// down what it held.
    pub fn set(
        &mut self,
        registry: &mut dyn Registry,
        key: &str,
        name: &str,
        after: Option<&Value>,
    ) -> io::Result<()> {
        let before = registry.get(key, name)?;
        if before.as_ref() == after {
            return Ok(());
        }
        let after_stored = after.map(Stored::from);
        match self
            .backup
            .changes
            .iter_mut()
            .find(|change| change.key == key && change.name == name)
        {
            // Changed before: what counts as the original stays.
            Some(change) => change.after = after_stored,
            None => self.backup.changes.push(Change {
                key: key.to_owned(),
                name: name.to_owned(),
                before: before.as_ref().map(Stored::from),
                after: after_stored,
            }),
        }
        self.save()?;
        match after {
            Some(value) => registry.set(key, name, value),
            None => registry.delete_value(key, name),
        }
    }

    /// Makes sure a key exists, noting down if it had to be created.
    pub fn create_key(
        &mut self,
        registry: &mut dyn Registry,
        key: &str,
        ours: bool,
    ) -> io::Result<()> {
        let known = self.backup.keys.iter().any(|created| created.key == key);
        // A key of ours is removed in the end whether or not an earlier
        // attempt left it behind.
        if !known && (ours || !registry.key_exists(key)?) {
            self.backup.keys.push(CreatedKey {
                key: key.to_owned(),
                ours,
            });
            self.save()?;
        }
        registry.create_key(key)
    }

    /// A point to return to with [`Self::undo_to`].
    pub fn mark(&self) -> usize {
        self.backup.changes.len()
    }

    /// Takes back the changes made since `mark`, whatever the values hold
    /// now, and forgets them once the originals are on the disk.
    pub fn undo_to(&mut self, registry: &mut dyn Registry, mark: usize) -> io::Result<()> {
        for change in self.backup.changes[mark..].iter().rev() {
            restore(registry, change)?;
        }
        registry.flush()?;
        self.backup.changes.truncate(mark);
        self.save()
    }

    /// Takes back all changes, latest first. What was put back is forgotten once
    /// it is on the disk ([`Self::undo_keys`]); what failed stays in the file.
    pub fn undo_values(&mut self, registry: &mut dyn Registry, how: Undo) -> Undone {
        let mut undone = Undone::default();
        let mut remaining = Vec::new();
        for change in std::mem::take(&mut self.backup.changes).into_iter().rev() {
            let label = format!(r"{}\{}", change.key, change.name);
            let result = match how {
                Undo::Everything => restore(registry, &change).map(|()| true),
                Undo::Untouched => restore_untouched(registry, &change),
            };
            match result {
                Ok(true) => {}
                Ok(false) => undone.notes.push(format!(
                    "Left {label} as it is: it was changed after the installation."
                )),
                Err(error) => {
                    undone.failures.push(format!("{label}: {error}"));
                    remaining.push(change);
                }
            }
        }
        remaining.reverse();
        self.backup.changes = remaining;
        undone
    }

    /// Takes back the keys after the values, and brings the file up to date.
    /// They only go once every value is back: a value that is left may still name
    /// the processing object, whose registration is two of those keys, and a
    /// microphone that names an effect Windows cannot find loses its effects
    /// altogether. And they only go if they `may`: Windows can hold the effect
    /// that no value names any more.
    pub fn undo_keys(
        &mut self,
        registry: &mut dyn Registry,
        mut undone: Undone,
        may: bool,
    ) -> Undone {
        if may && self.backup.changes.is_empty() {
            let mut kept = Vec::new();
            for created in std::mem::take(&mut self.backup.keys).into_iter().rev() {
                match remove_key(registry, &created) {
                    Ok(true) => {}
                    Ok(false) => undone.notes.push(format!(
                        "Left the key {} in place: it is not empty.",
                        created.key
                    )),
                    Err(error) => {
                        undone.failures.push(format!("{}: {error}", created.key));
                        kept.push(created);
                    }
                }
            }
            kept.reverse();
            self.backup.keys = kept;
        }

        undone.unrecorded = registry
            .flush()
            .and_then(|()| self.save())
            .err()
            .map(|error| error.to_string());
        undone
    }

    /// Both, for tests without audio services.
    #[cfg(test)]
    pub fn undo(&mut self, registry: &mut dyn Registry, how: Undo) -> Undone {
        let undone = self.undo_values(registry, how);
        self.undo_keys(registry, undone, true)
    }
}

/// Puts a value back to what it was before the change.
fn restore(registry: &mut dyn Registry, change: &Change) -> io::Result<()> {
    match &change.before {
        Some(stored) => {
            // The key may have gone with a driver; then there is nothing
            // to put the value into.
            if !registry.key_exists(&change.key)? {
                return Ok(());
            }
            registry.set(&change.key, &change.name, &stored.value()?)
        }
        None => registry.delete_value(&change.key, &change.name),
    }
}

/// The same, unless the value is somebody else's by now; returns whether it
/// is what it was before the change.
fn restore_untouched(registry: &mut dyn Registry, change: &Change) -> io::Result<bool> {
    let now = registry.get(&change.key, &change.name)?;
    let now = now.as_ref().map(Stored::from);
    if now == change.after {
        restore(registry, change)?;
        return Ok(true);
    }
    // Put back already, by a run that was interrupted.
    Ok(now == change.before)
}

/// Removes a key that was created; returns whether it is gone.
fn remove_key(registry: &mut dyn Registry, created: &CreatedKey) -> io::Result<bool> {
    // Creating it may have failed, or it went with a driver.
    if !registry.key_exists(&created.key)? {
        return Ok(true);
    }
    let empty =
        registry.values(&created.key)?.is_empty() && registry.subkeys(&created.key)?.is_empty();
    if created.ours || empty {
        registry.delete_key(&created.key)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::endpoint::tests::GUID;
    use crate::registry::memory::MemoryRegistry;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// The microphone of `GUID` as the audio API names it.
    const ENDPOINT: &str = "{0.0.1.00000000}.{6b4e9d1c-0001-4a5b-8c7d-112233445566}";

    /// A directory of its own for one test, removed when dropped.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "deinklang-setup-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub fn file(&self) -> PathBuf {
            self.0.join(BACKUP_FILE)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const KEY: &str = r"SOFTWARE\Test\FxProperties";

    fn registry() -> MemoryRegistry {
        MemoryRegistry::default().with(
            KEY,
            &[
                ("kept", Value::string("driver")),
                ("replaced", Value::string("vendor effect")),
                ("removed", Value::dword(1)),
            ],
        )
    }

    /// The three kinds of change: replace, add, remove.
    fn change_three(journal: &mut Journal, registry: &mut MemoryRegistry) {
        journal
            .set(registry, KEY, "replaced", Some(&Value::string("ours")))
            .unwrap();
        journal
            .set(registry, KEY, "added", Some(&Value::strings(&["a", "b"])))
            .unwrap();
        journal.set(registry, KEY, "removed", None).unwrap();
    }

    #[test]
    fn undoing_everything_gives_back_the_registry_bit_for_bit() {
        let scratch = Scratch::new();
        let original = registry();
        let mut registry = original.clone();
        let mut journal = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        journal
            .create_key(&mut registry, r"SOFTWARE\Ours\Below", true)
            .unwrap();
        journal
            .create_key(&mut registry, r"SOFTWARE\Test\New", false)
            .unwrap();
        journal
            .set(
                &mut registry,
                r"SOFTWARE\Ours\Below",
                "x",
                Some(&Value::dword(7)),
            )
            .unwrap();
        change_three(&mut journal, &mut registry);
        assert_ne!(registry.contents(), original);
        assert_eq!(
            registry.get(KEY, "replaced").unwrap(),
            Some(Value::string("ours"))
        );
        assert_eq!(registry.get(KEY, "removed").unwrap(), None);

        let undone = journal.undo(&mut registry, Undo::Everything);
        assert_eq!(undone, Undone::default());
        // `SOFTWARE\Ours` was made on the way to the key and is not ours
        // to remove; it stays, empty.
        let expected = original.clone().with(r"SOFTWARE\Ours", &[]);
        assert_eq!(registry.contents(), expected.contents());
        assert!(journal.backup.changes.is_empty());
        assert!(journal.backup.keys.is_empty());
    }

    #[test]
    fn the_file_knows_of_a_change_before_the_registry_does() {
        let scratch = Scratch::new();
        let mut registry = registry();
        registry.refuse.push("fxproperties".to_owned());
        let mut journal = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        let refused = journal.set(&mut registry, KEY, "replaced", Some(&Value::string("ours")));
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::PermissionDenied);

        // The change is on disk although it never reached the registry.
        let reloaded = Journal::read(&scratch.file()).unwrap().unwrap();
        assert_eq!(reloaded.backup.changes.len(), 1);
        assert_eq!(reloaded.backup.changes[0].name, "replaced");
        // And undoing it is harmless.
        registry.refuse.clear();
        let mut journal = reloaded;
        assert_eq!(
            journal.undo(&mut registry, Undo::Everything),
            Undone::default()
        );
        assert_eq!(registry.contents(), self::registry().contents());
    }

    #[test]
    fn a_backup_survives_being_written_and_read() {
        let scratch = Scratch::new();
        let mut registry = registry();
        let mut journal =
            Journal::create(&scratch.file(), "{0.0.1}.{id}", "Mikrofon (Größe)", None).unwrap();
        journal
            .create_key(&mut registry, r"SOFTWARE\Ours", true)
            .unwrap();
        change_three(&mut journal, &mut registry);
        journal.backup.slot = Some("efx".to_owned());
        journal.backup.library = Some(r"C:\Program Files\Deinklang\deinklang_apo.dll".to_owned());
        journal.save().unwrap();

        let reloaded = Journal::read(&scratch.file()).unwrap().unwrap();
        assert_eq!(reloaded.backup, journal.backup);
        assert_eq!(reloaded.backup.endpoint_name, "Mikrofon (Größe)");

        // The file is the documented one.
        let text = std::fs::read_to_string(scratch.file()).unwrap();
        for expected in [
            "version = 1\nclosed = true\n",
            "slot = \"efx\"",
            "[[keys]]",
            "ours = true",
            "[[changes]]",
            "name = \"replaced\"",
            "[changes.before]",
            "kind = 1",
            // "ours" in UTF-16 with its terminator.
            "data = \"6f00750072007300",
        ] {
            assert!(text.contains(expected), "{expected} is missing in:\n{text}");
        }
        assert!(text.ends_with(&format!("{END}\n")));
        assert!(!scratch.0.join("backup.toml.new").exists());
    }

    /// An installation's backup as it is in the end.
    fn finished(scratch: &Scratch) -> Backup {
        let mut registry = MemoryRegistry::default().with(
            &names::fx_key(GUID),
            &[(&names::fx(7), Value::string("{vendor}"))],
        );
        let mut journal = Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        journal
            .set(
                &mut registry,
                &names::fx_key(GUID),
                &names::fx(7),
                Some(&Value::string("{ours}")),
            )
            .unwrap();
        journal.backup.slot = Some("efx".to_owned());
        journal.backup.build = Some("00000000000000ab".to_owned());
        journal.backup.reaches = Some(Reaches::default());
        journal.save().unwrap();
        journal.backup
    }

    #[test]
    fn a_damaged_backup_is_answered_with_its_copy() {
        let scratch = Scratch::new();
        let whole = finished(&scratch);
        assert!(!Journal::load(&scratch.file()).unwrap().unwrap().recovered);
        let text = std::fs::read_to_string(scratch.file()).unwrap();

        // Empty, as zeros after a power failure, and cut off anywhere: also
        // where what is left is good TOML.
        let mut damaged = vec![Vec::new(), vec![0; text.len()]];
        damaged.extend((1..text.trim_end().len()).map(|end| text.as_bytes()[..end].to_vec()));
        for damage in damaged {
            std::fs::write(scratch.file(), &damage).unwrap();
            let shown = String::from_utf8_lossy(&damage);
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            assert!(journal.recovered, "{shown}");
            assert_eq!(journal.backup, whole, "{shown}");
        }

        // What is saved next replaces the damaged file.
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.save().unwrap();
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert!(!journal.recovered);
        journal.discard(&mut MemoryRegistry::default()).unwrap();
        for file in files(&scratch.file()) {
            assert!(!file.exists(), "{}", file.display());
        }
    }

    #[test]
    fn an_empty_new_version_beside_a_whole_backup_confuses_nobody() {
        let scratch = Scratch::new();
        let whole = finished(&scratch);
        let [_, _, next] = files(&scratch.file());
        let leave_empty = || std::fs::write(&next, "").unwrap();
        leave_empty();
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert!(!journal.recovered);
        assert_eq!(journal.backup, whole);
        // It is written over by the next version, and gone with that.
        journal.abandon().unwrap();
        assert!(!next.exists());
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert_eq!(journal.backup.slot, None);
        // And it goes with the backup.
        leave_empty();
        journal.discard(&mut MemoryRegistry::default()).unwrap();
        for file in files(&scratch.file()) {
            assert!(!file.exists(), "{}", file.display());
        }
        // Alone it is no backup, and in nobody's way.
        leave_empty();
        assert!(Journal::load(&scratch.file()).unwrap().is_none());
        Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        assert!(!next.exists());
    }

    #[test]
    fn a_damaged_backup_without_a_good_copy_is_not_followed() {
        let scratch = Scratch::new();
        finished(&scratch);
        std::fs::write(scratch.file(), "").unwrap();
        for other in [
            "",
            // Whole, but not a backup of an installation.
            "version = 1\nendpoint = 'something'\nendpoint_name = 'Mic'\n",
        ] {
            std::fs::write(copy(&scratch.file()), other).unwrap();
            let error = Journal::load(&scratch.file()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{other}");
        }
        std::fs::remove_file(copy(&scratch.file())).unwrap();
        let error = Journal::load(&scratch.file()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        // One that cannot be read may be whole. A directory never can.
        std::fs::create_dir(copy(&scratch.file())).unwrap();
        let error = Journal::load(&scratch.file()).unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::InvalidData);
        assert!(is_the_system_s(&error), "{error:?}");
        for file in [scratch.file(), copy(&scratch.file())] {
            let named = format!("{}: ", file.display());
            assert!(error.to_string().contains(&named), "{error}");
        }
    }

    /// Only Windows keeps others from reading a file one has open.
    #[cfg(windows)]
    #[test]
    fn a_copy_that_somebody_has_open_is_said_to_be_in_use() {
        use std::os::windows::fs::OpenOptionsExt;

        let scratch = Scratch::new();
        finished(&scratch);
        let copy = copy(&scratch.file());
        std::fs::copy(scratch.file(), &copy).unwrap();
        std::fs::write(scratch.file(), "").unwrap();
        let alone = File::options().read(true).share_mode(0).open(&copy);
        let error = Journal::load(&scratch.file()).unwrap_err();
        assert!(in_use(&error), "{error}");
        drop(alone.unwrap());
        assert!(Journal::load(&scratch.file()).unwrap().unwrap().recovered);
    }

    #[test]
    fn a_backup_that_is_far_too_long_is_not_read_to_its_end() {
        let scratch = Scratch::new();
        let file = File::create(scratch.file()).unwrap();
        file.set_len(LIMIT + 1).unwrap();
        let error = Journal::load(&scratch.file()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("too long"), "{error}");
    }

    #[test]
    fn a_backup_of_a_newer_version_is_neither_followed_nor_replaced_by_its_copy() {
        let scratch = Scratch::new();
        finished(&scratch);
        std::fs::write(scratch.file(), "version = 2\nsomething = 'new'\n").unwrap();
        let error = Journal::load(&scratch.file()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains("newer version"), "{error}");
    }

    #[test]
    fn a_backup_without_the_last_line_is_followed_if_it_does_not_promise_one() {
        // What the first setups wrote.
        let scratch = Scratch::new();
        let old = format!("version = 1\nendpoint = '{ENDPOINT}'\nendpoint_name = \"Mic\"\n");
        std::fs::write(scratch.file(), old).unwrap();
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert!(!journal.recovered);
        assert_eq!(journal.backup.reaches, None);
    }

    #[test]
    fn a_copy_does_not_outlive_its_installation() {
        let scratch = Scratch::new();
        let file = scratch.file();
        std::fs::write(copy(&file), "of an earlier installation").unwrap();
        // Without the file itself nothing is installed.
        assert!(Journal::load(&file).unwrap().is_none());
        Journal::create(&file, ENDPOINT, "Mic", None).unwrap();
        let written = std::fs::read(&file).unwrap();
        assert_eq!(std::fs::read(copy(&file)).unwrap(), written);

        // If the copy cannot be removed, the file is not either: the copy
        // alone would be forgotten.
        std::fs::remove_file(copy(&file)).unwrap();
        std::fs::create_dir(copy(&file)).unwrap();
        let journal = Journal::load(&file).unwrap().unwrap();
        assert!(journal.discard(&mut MemoryRegistry::default()).is_err());
        assert!(file.exists());
        // And there is no new one next to it.
        std::fs::remove_file(&file).unwrap();
        assert!(Journal::create(&file, ENDPOINT, "Mic", None).is_err());
        assert!(!file.exists());
    }

    #[test]
    fn the_first_backup_is_written_once_and_whole_or_not_at_all() {
        let scratch = Scratch::new();
        let file = scratch.file();
        let off = Value::dword(1);
        let journal = Journal::create(&file, ENDPOINT, "Mic", Some(&off)).unwrap();
        assert_eq!(journal.backup.enhancements, Some(Stored::from(&off)));
        // Already the copy knows all of it.
        std::fs::write(&file, "").unwrap();
        let copy = Journal::load(&file).unwrap().unwrap();
        assert!(copy.recovered);
        assert_eq!(copy.backup, journal.backup);

        copy.discard(&mut MemoryRegistry::default()).unwrap();
        std::fs::create_dir(newer(&file)).unwrap();
        assert!(Journal::create(&file, ENDPOINT, "Mic", Some(&off)).is_err());
        assert!(Journal::load(&file).unwrap().is_none());
    }

    #[test]
    fn the_record_is_only_shortened_or_removed_once_the_registry_is_on_the_disk() {
        let scratch = Scratch::new();
        let original = registry();
        let changed = |file: &Path| {
            let mut registry = original.clone();
            let mut journal = Journal::create(file, "{id}", "Mic", None).unwrap();
            change_three(&mut journal, &mut registry);
            registry.flush().unwrap();
            (journal, registry)
        };
        let listed = |file: &Path| Journal::read(file).unwrap().unwrap().backup.changes.len();

        // Going back to a mark, and removing the file.
        let (mut journal, mut registry) = changed(&scratch.file());
        journal.undo_to(&mut registry, 0).unwrap();
        registry.lose_power();
        assert_eq!(registry.contents(), original.contents());
        registry.set(KEY, "kept", &Value::string("swept")).unwrap();
        journal.discard(&mut registry).unwrap();
        registry.lose_power();
        let kept = registry.get(KEY, "kept").unwrap();
        assert_eq!(kept, Some(Value::string("swept")));

        // A registry nobody can wait for: the file stays as it is.
        let (mut journal, mut registry) = changed(&scratch.file());
        registry.refuse.push(names::HIVE.to_owned());
        assert!(journal.finish(&mut registry, "efx", &[]).is_err());
        registry.refuse.clear();
        assert_eq!(listed(&scratch.file()), 3);
        for file in files(&scratch.file()) {
            let _ = std::fs::remove_file(file);
        }
        let (journal, mut registry) = changed(&scratch.file());
        registry.refuse.push(names::HIVE.to_owned());
        assert!(journal.discard(&mut registry).is_err());
        assert_eq!(listed(&scratch.file()), 3);
    }

    #[test]
    fn the_copy_is_written_before_the_file() {
        let scratch = Scratch::new();
        let mut journal = Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        std::fs::remove_file(scratch.file()).unwrap();
        // In the way of the file, but not of its copy.
        std::fs::create_dir(scratch.file()).unwrap();
        journal.backup.build = Some("00000000000000ab".to_owned());
        assert!(journal.save().is_err());
        let written = Journal::read(&copy(&scratch.file())).unwrap().unwrap();
        assert_eq!(written.backup, journal.backup);
    }

    #[test]
    fn whoever_has_the_file_open_is_waited_for() {
        let scratch = Scratch::new();
        let (file, next) = (scratch.file(), newer(&scratch.file()));
        // Directories stand in for files that cannot be replaced.
        std::fs::create_dir(&next).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(replace(&file, &next, "text", &mut settled, || {}).is_err());
        // Both let go, one after the other.
        let mut in_the_way = vec![file.clone(), next.clone()];
        let wait = || std::fs::remove_dir(in_the_way.pop().unwrap()).unwrap();
        replace(&file, &next, "text", &mut settled, wait).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "text");
    }

    #[test]
    fn every_file_is_on_the_disk_under_its_name_before_the_next_step() {
        let scratch = Scratch::new();
        let (file, next) = (scratch.file(), newer(&scratch.file()));
        let mut settled = Vec::new();
        let mut settle = |renamed: &Path| {
            // By then it is in place, and the file waits for its copy.
            assert!(renamed.exists() && !next.exists());
            assert_eq!(file.exists(), renamed == file);
            settled.push(renamed.to_owned());
            Ok(())
        };
        Journal::create_with(&file, ENDPOINT, "Mic", None, &mut settle).unwrap();
        assert_eq!(settled, [copy(&file), file]);
    }

    #[test]
    fn a_backup_that_does_not_get_to_the_disk_is_not_left_behind() {
        for late in [copy as fn(&Path) -> PathBuf, |path| path.to_owned()] {
            let scratch = Scratch::new();
            let late = late(&scratch.file());
            let mut tries = 0;
            let mut settle = |renamed: &Path| {
                if renamed != late {
                    return Ok(());
                }
                tries += 1;
                Err(io::Error::other("held by a scanner"))
            };
            let refused = Journal::create_with(&scratch.file(), ENDPOINT, "Mic", None, &mut settle);
            assert_eq!(refused.unwrap_err().to_string(), "held by a scanner");
            assert_eq!(tries, TRIES);
            for file in files(&scratch.file()) {
                assert!(!file.exists(), "{}", file.display());
            }
            // So nothing is in the way of the next installation.
            Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        }
    }

    #[test]
    fn a_backup_that_can_be_neither_begun_nor_removed_says_so() {
        let scratch = Scratch::new();
        let mut settle = |renamed: &Path| {
            if renamed != scratch.file() {
                return Ok(());
            }
            if renamed.is_file() {
                // A directory stands in for a file that cannot be removed.
                std::fs::remove_file(renamed)?;
                std::fs::create_dir(renamed)?;
            }
            Err(io::Error::other("held by a scanner"))
        };
        let refused = Journal::create_with(&scratch.file(), ENDPOINT, "Mic", None, &mut settle);
        let said = refused.unwrap_err().to_string();
        assert!(said.starts_with("held by a scanner; "), "{said}");
        assert!(
            said.contains("unfinished until the next `install`"),
            "{said}"
        );
    }

    #[test]
    fn an_end_that_does_not_get_to_the_disk_is_not_left_as_one() {
        let scratch = Scratch::new();
        let mut registry = MemoryRegistry::default();
        let mut journal = Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        let value = Value {
            kind: crate::registry::REG_BINARY,
            data: vec![1],
        };
        let name = "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},2";
        journal
            .keep_formats(&[Format::new(ENDPOINT, name, &value)])
            .unwrap();
        journal.doubt(ENDPOINT, None, true).unwrap();
        let before = journal.backup.clone();
        // It fails for good, and goes well after that.
        let mut left = TRIES;
        let seen = [ENDPOINT.to_owned()];
        let mut settle = |renamed: &Path| {
            if renamed == scratch.file() && left > 0 {
                left -= 1;
                return Err(io::Error::other("held by a scanner"));
            }
            Ok(())
        };
        let ended = journal.finish_with(&mut registry, "efx", &seen, &mut settle);
        assert!(ended.is_err());
        // The effect may go back to where it was, so the formats stay too.
        assert_eq!(journal.backup, before);
        for file in [scratch.file(), copy(&scratch.file())] {
            let written = Journal::read(&file).unwrap().unwrap();
            assert_eq!(written.backup, before, "{}", file.display());
        }
        journal.finish(&mut registry, "efx", &seen).unwrap();
        assert!(journal.formats_of(ENDPOINT).is_empty() && !journal.is_in_doubt(ENDPOINT));
    }

    #[test]
    fn an_installation_is_whole_only_from_its_end_to_the_first_change_after_it() {
        let scratch = Scratch::new();
        let mut registry = MemoryRegistry::default();
        let mut journal = Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        let slot = || {
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            journal.backup.slot
        };
        assert_eq!(slot(), None);
        std::fs::create_dir(newer(&scratch.file())).unwrap();
        assert!(journal.finish(&mut registry, "efx", &[]).is_err());
        assert_eq!(journal.backup.slot, None);
        std::fs::remove_dir(newer(&scratch.file())).unwrap();
        journal.finish(&mut registry, "efx", &[]).unwrap();
        assert_eq!(slot().as_deref(), Some("efx"));
        journal.abandon().unwrap();
        assert_eq!(slot(), None);
        // Open already: nothing to write, so nothing that could fail.
        std::fs::create_dir(newer(&scratch.file())).unwrap();
        journal.abandon().unwrap();
    }

    #[test]
    fn uninstalling_leaves_alone_what_somebody_else_changed() {
        let scratch = Scratch::new();
        let mut registry = registry();
        let mut journal = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        journal
            .create_key(&mut registry, r"SOFTWARE\Test\New", false)
            .unwrap();
        change_three(&mut journal, &mut registry);

        // A driver update rewrites one value, brings one back, and puts
        // something into the key that was created.
        registry
            .set(KEY, "replaced", &Value::string("new vendor effect"))
            .unwrap();
        registry.set(KEY, "removed", &Value::dword(2)).unwrap();
        registry
            .set(r"SOFTWARE\Test\New", "theirs", &Value::dword(1))
            .unwrap();

        let undone = journal.undo(&mut registry, Undo::Untouched);
        assert!(undone.failures.is_empty());
        assert_eq!(undone.unrecorded, None);
        assert_eq!(
            undone.notes,
            [
                r"Left SOFTWARE\Test\FxProperties\removed as it is: it was changed after the installation.",
                r"Left SOFTWARE\Test\FxProperties\replaced as it is: it was changed after the installation.",
                r"Left the key SOFTWARE\Test\New in place: it is not empty.",
            ]
        );
        assert_eq!(
            registry.get(KEY, "replaced").unwrap(),
            Some(Value::string("new vendor effect"))
        );
        // What was untouched is back to the original: the added value gone.
        assert_eq!(registry.get(KEY, "added").unwrap(), None);
        assert!(registry.key_exists(r"SOFTWARE\Test\New").unwrap());
    }

    #[test]
    fn a_key_that_is_empty_again_goes_and_one_of_ours_goes_anyway() {
        let scratch = Scratch::new();
        let mut registry =
            MemoryRegistry::default().with(r"SOFTWARE\Stale", &[("x", Value::dword(1))]);
        let mut journal = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        // Ours although it was there already, left over from an earlier try.
        journal
            .create_key(&mut registry, r"SOFTWARE\Stale", true)
            .unwrap();
        journal
            .create_key(&mut registry, r"SOFTWARE\Fresh", false)
            .unwrap();
        // Asking twice does not record twice.
        journal
            .create_key(&mut registry, r"SOFTWARE\Fresh", false)
            .unwrap();
        // A key that existed and is not ours is not recorded at all.
        registry.create_key(r"SOFTWARE\Theirs").unwrap();
        journal
            .create_key(&mut registry, r"SOFTWARE\Theirs", false)
            .unwrap();
        assert_eq!(journal.backup.keys.len(), 2);

        journal
            .set(
                &mut registry,
                r"SOFTWARE\Fresh",
                "v",
                Some(&Value::dword(1)),
            )
            .unwrap();
        let undone = journal.undo(&mut registry, Undo::Untouched);
        assert_eq!(undone, Undone::default());
        assert!(!registry.key_exists(r"SOFTWARE\Stale").unwrap());
        assert!(!registry.key_exists(r"SOFTWARE\Fresh").unwrap());
        assert!(registry.key_exists(r"SOFTWARE\Theirs").unwrap());
    }

    #[test]
    fn a_failed_attempt_is_taken_back_to_the_mark() {
        let scratch = Scratch::new();
        let mut registry = registry();
        let mut journal = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        journal
            .set(&mut registry, KEY, "kept", Some(&Value::string("first")))
            .unwrap();
        let after_first = registry.contents();

        let mark = journal.mark();
        change_three(&mut journal, &mut registry);
        // Windows reacts to the attempt by changing one of the values.
        registry.set(KEY, "added", &Value::dword(9)).unwrap();
        journal.undo_to(&mut registry, mark).unwrap();

        assert_eq!(registry.contents(), after_first);
        assert_eq!(journal.backup.changes.len(), 1);
        assert_eq!(
            Journal::read(&scratch.file()).unwrap().unwrap().backup,
            journal.backup
        );
    }

    #[test]
    fn a_value_changed_twice_keeps_its_first_original() {
        let scratch = Scratch::new();
        let mut registry = registry();
        let mut journal = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        journal
            .set(&mut registry, KEY, "replaced", Some(&Value::string("one")))
            .unwrap();
        journal
            .set(&mut registry, KEY, "replaced", Some(&Value::string("two")))
            .unwrap();
        // Writing what is there already is no change.
        journal
            .set(&mut registry, KEY, "replaced", Some(&Value::string("two")))
            .unwrap();
        journal.set(&mut registry, KEY, "missing", None).unwrap();
        assert_eq!(journal.backup.changes.len(), 1);

        journal.undo(&mut registry, Undo::Untouched);
        assert_eq!(
            registry.get(KEY, "replaced").unwrap(),
            Some(Value::string("vendor effect"))
        );
    }

    #[test]
    fn a_value_that_is_back_already_is_not_taken_for_somebody_else_s() {
        let scratch = Scratch::new();
        let original = registry();
        let mut registry = original.clone();
        let mut journal = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        change_three(&mut journal, &mut registry);
        // The run before put this one back and was ended.
        let vendor = Value::string("vendor effect");
        registry.set(KEY, "replaced", &vendor).unwrap();
        let undone = journal.undo(&mut registry, Undo::Untouched);
        assert_eq!(undone, Undone::default());
        assert_eq!(registry.contents(), original.contents());
    }

    #[test]
    fn a_file_that_cannot_be_written_is_no_value_that_could_not_be_put_back() {
        let scratch = Scratch::new();
        let original = registry();
        let mut registry = original.clone();
        let mut journal = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        change_three(&mut journal, &mut registry);
        std::fs::create_dir(newer(&scratch.file())).unwrap();
        let undone = journal.undo(&mut registry, Undo::Everything);
        assert!(undone.failures.is_empty());
        assert!(undone.unrecorded.is_some());
        assert_eq!(registry.contents(), original.contents());
    }

    #[test]
    fn what_cannot_be_put_back_stays_in_the_file() {
        let scratch = Scratch::new();
        let mut registry = registry();
        let mut journal = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        journal
            .create_key(&mut registry, r"SOFTWARE\Ours", true)
            .unwrap();
        journal
            .create_key(&mut registry, r"SOFTWARE\Locked\Key", false)
            .unwrap();
        journal
            .set(
                &mut registry,
                r"SOFTWARE\Locked\Key",
                "v",
                Some(&Value::dword(1)),
            )
            .unwrap();
        change_three(&mut journal, &mut registry);

        registry.refuse.push("locked".to_owned());
        for how in [Undo::Everything, Undo::Untouched] {
            let undone = journal.undo(&mut registry, how);
            assert_eq!(undone.failures.len(), 1, "{undone:?}");
            assert!(undone.failures[0].contains(r"SOFTWARE\Locked\Key\v"));
            assert!(undone.notes.is_empty());
        }
        let reloaded = Journal::read(&scratch.file()).unwrap().unwrap();
        assert_eq!(reloaded.backup.changes.len(), 1);
        // The keys wait for the value that is left, ours included.
        assert_eq!(reloaded.backup.keys.len(), 2);
        assert!(registry.key_exists(r"SOFTWARE\Ours").unwrap());
        // Every other value went back.
        assert_eq!(
            registry.get(KEY, "replaced").unwrap(),
            Some(Value::string("vendor effect"))
        );

        // Once the obstacle is gone, a second run finishes the job.
        registry.refuse.clear();
        assert_eq!(
            journal.undo(&mut registry, Undo::Untouched),
            Undone::default()
        );
        assert!(!registry.key_exists(r"SOFTWARE\Locked\Key").unwrap());
        assert!(!registry.key_exists(r"SOFTWARE\Ours").unwrap());
        journal.discard(&mut registry).unwrap();
        assert!(Journal::read(&scratch.file()).unwrap().is_none());
    }

    #[test]
    fn a_key_that_cannot_be_removed_stays_in_the_file() {
        let scratch = Scratch::new();
        let original = registry();
        let mut registry = original.clone();
        let mut journal = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        journal
            .create_key(&mut registry, r"SOFTWARE\Locked\Ours", true)
            .unwrap();
        journal
            .create_key(&mut registry, r"SOFTWARE\Elsewhere", false)
            .unwrap();
        change_three(&mut journal, &mut registry);

        registry.refuse.push("locked".to_owned());
        let undone = journal.undo(&mut registry, Undo::Everything);
        assert_eq!(undone.failures.len(), 1, "{undone:?}");
        assert!(undone.failures[0].starts_with(r"SOFTWARE\Locked\Ours: "));
        // Every value is back, and the key that could go went.
        assert!(!registry.key_exists(r"SOFTWARE\Elsewhere").unwrap());
        let reloaded = Journal::read(&scratch.file()).unwrap().unwrap();
        assert!(reloaded.backup.changes.is_empty());
        assert_eq!(reloaded.backup.keys.len(), 1);
        assert_eq!(reloaded.backup.keys[0].key, r"SOFTWARE\Locked\Ours");

        registry.refuse.clear();
        assert_eq!(
            journal.undo(&mut registry, Undo::Everything),
            Undone::default()
        );
        assert!(!registry.key_exists(r"SOFTWARE\Locked\Ours").unwrap());
    }

    #[test]
    fn a_value_whose_key_is_gone_is_not_missed() {
        let scratch = Scratch::new();
        let mut registry = registry();
        let mut journal = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        change_three(&mut journal, &mut registry);
        // The driver was removed, and the endpoint with it.
        registry.delete_key(KEY).unwrap();
        let undone = journal.undo(&mut registry, Undo::Everything);
        assert_eq!(undone, Undone::default());
        assert!(!registry.key_exists(KEY).unwrap());
    }

    #[test]
    fn a_second_installation_is_refused() {
        let scratch = Scratch::new();
        let _first = Journal::create(&scratch.file(), "{id}", "Mic", None).unwrap();
        let second = Journal::create(&scratch.file(), "{other}", "Other", None);
        assert_eq!(second.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn a_file_that_is_not_a_backup_is_not_followed() {
        let scratch = Scratch::new();
        assert!(Journal::load(&scratch.file()).unwrap().is_none());

        let good = format!("version = 1\nendpoint = '{ENDPOINT}'\nendpoint_name = \"Mic\"\n");
        let key = names::fx_key(GUID);
        let change =
            format!("[[changes]]\nkey = '{key}'\nname = \"n\"\n[changes.before]\nkind = 1\n");
        for (text, reason) in [
            ("not toml at all [", "backup.toml: "),
            (
                "version = 0\nendpoint = \"\"\nendpoint_name = \"\"\n",
                "format version 0",
            ),
            ("endpoint = \"x\"\n", "version"),
            (
                &format!("{good}{change}data = \"0g\"\n"),
                "broken value data",
            ),
            (
                &format!("{good}{change}data = \"abc\"\n"),
                "broken value data",
            ),
            (
                &format!("{good}{change}data = \"äö\"\n"),
                "broken value data",
            ),
            (
                &format!("{good}[enhancements]\nkind = 4\ndata = \"1\"\n"),
                "broken value data",
            ),
        ] {
            std::fs::write(scratch.file(), text).unwrap();
            let error = Journal::load(&scratch.file()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains(reason), "{error}");
        }

        std::fs::write(scratch.file(), format!("{good}{change}data = \"00ff\"\n")).unwrap();
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert_eq!(
            journal.backup.changes[0]
                .before
                .as_ref()
                .unwrap()
                .value()
                .unwrap()
                .data,
            [0, 255]
        );

        // Something in the way that is not a file.
        std::fs::remove_file(scratch.file()).unwrap();
        std::fs::create_dir(scratch.file()).unwrap();
        assert!(Journal::load(&scratch.file()).is_err());
    }

    #[test]
    fn a_format_that_is_none_of_those_windows_keeps_is_not_followed() {
        let scratch = Scratch::new();
        let good = format!("version = 1\nendpoint = '{ENDPOINT}'\nendpoint_name = \"Mic\"\n");
        let format = |endpoint: &str, name: &str, kind: u32, data: &str| {
            format!(
                "{good}[[formats]]\nendpoint = '{endpoint}'\nname = '{name}'\n\
                 [formats.value]\nkind = {kind}\ndata = '{data}'\n"
            )
        };
        let name = "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},3";
        std::fs::write(scratch.file(), format(ENDPOINT, name, 3, "4100")).unwrap();
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let formats = journal.formats_of(ENDPOINT);
        assert_eq!(formats[0].value().unwrap().data, [0x41, 0]);
        assert_eq!(journal.microphones_with_formats(), [ENDPOINT]);

        let long = "00".repeat(crate::formats::LONGEST + 1);
        for bad in [
            // Another key, in place of a microphone.
            format(r"x.{0}\..\Run", name, 3, "4100"),
            format("", name, 3, "4100"),
            // Any other value of the microphone.
            format(
                ENDPOINT,
                "{a45c254e-df1c-4efd-8020-67d146a850e0},2",
                3,
                "41",
            ),
            // What Windows would not take for a format.
            format(ENDPOINT, name, 1, "4100"),
            format(ENDPOINT, name, 3, &long),
            format(ENDPOINT, name, 3, "0g"),
        ] {
            std::fs::write(scratch.file(), &bad).unwrap();
            let error = Journal::load(&scratch.file()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{bad}");
            assert!(error.to_string().contains("no format Windows"), "{error}");
        }
    }

    #[test]
    fn a_microphone_that_is_on_record_keeps_that_record() {
        let scratch = Scratch::new();
        let name = "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},";
        let format = |endpoint: &str, id: u32, byte: u8| {
            let value = Value {
                kind: crate::registry::REG_BINARY,
                data: vec![byte],
            };
            Format::new(endpoint, &format!("{name}{id}"), &value)
        };
        let first = [format(ENDPOINT, 1, 1), format(ENDPOINT, 2, 1)];
        let other = format("{other}", 1, 2);
        let mut journal = Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        journal.keep_formats(&first).unwrap();
        // Also if there is more by then.
        for ids in [&[1, 3][..], &[1, 2, 3]] {
            let later: Vec<_> = ids.iter().map(|id| format(ENDPOINT, *id, 2)).collect();
            journal.keep_formats(&later).unwrap();
        }
        journal.keep_formats(std::slice::from_ref(&other)).unwrap();
        // Also over the beginning of another installation.
        journal.renew(ENDPOINT, "Mic", None).unwrap();
        journal.save().unwrap();
        let text = std::fs::read_to_string(scratch.file()).unwrap();
        let on_disk = parse(&text).unwrap();
        assert_eq!(on_disk.formats, [&first[..], &[other]].concat());
    }

    #[test]
    fn a_kept_backup_has_the_formats_and_names_of_those_it_is_kept_for() {
        let scratch = Scratch::new();
        let name = "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},3";
        let value = Value {
            kind: crate::registry::REG_BINARY,
            data: vec![1],
        };
        let elsewhere = ENDPOINT.replace("0001", "0002");
        let formats = [ENDPOINT, &elsewhere].map(|it| Format::new(it, name, &value));
        let mut journal = Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        journal.keep_formats(&formats).unwrap();
        journal.doubt(ENDPOINT, None, false).unwrap();
        journal.keep_for_formats(&[(elsewhere.clone(), Some("Headset".to_owned()))]);
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let kept = journal.backup.kept_for();
        assert_eq!(kept, [(&*elsewhere, Some("Headset"))]);
        assert!(!journal.is_in_doubt(ENDPOINT));
    }

    #[test]
    fn a_record_from_while_the_effects_were_off_gives_way_to_one_with_them() {
        let scratch = Scratch::new();
        let name = "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},3";
        let format = |endpoint: &str, byte: u8, off: bool| {
            let value = Value {
                kind: crate::registry::REG_BINARY,
                data: vec![byte],
            };
            let one = Format::new(endpoint, name, &value);
            Format { off, ..one }
        };
        let elsewhere = ENDPOINT.replace("0001", "0002");
        let mut journal = Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        let other = format(&elsewhere, 9, true);
        let off = format(ENDPOINT, 1, true);
        journal.keep_formats(&[off.clone(), other.clone()]).unwrap();
        journal.keep_formats(&[format(ENDPOINT, 2, true)]).unwrap();
        assert_eq!(journal.formats_of(ENDPOINT), [off]);
        // It is told from the others after the next start too.
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let on = format(ENDPOINT, 3, false);
        journal.keep_formats(std::slice::from_ref(&on)).unwrap();
        journal.keep_formats(&[format(ENDPOINT, 4, true)]).unwrap();
        assert_eq!(journal.formats_of(ENDPOINT), [on]);
        assert_eq!(journal.formats_of(&elsewhere), [other]);
    }

    /// The table a replacement keeps, with these three filled in.
    fn previous(endpoint: &str, library: &str, block: &str) -> String {
        format!(
            "[previous]\nendpoint = '{endpoint}'\nendpoint_name = \"Mic\"\nslot = \"efx\"\n\
             library = '{library}'\nblock = '{block}'\n"
        )
    }

    #[test]
    fn only_a_library_and_a_block_of_deinklang_are_ever_put_back() {
        let scratch = Scratch::new();
        let head = format!("version = 1\nendpoint = '{ENDPOINT}'\nendpoint_name = \"Mic\"\n");
        let library = r"C:\Program Files\Deinklang\deinklang_apo.dll";
        let fine = format!("{head}{}", previous(ENDPOINT, library, "shared.bin"));
        std::fs::write(scratch.file(), fine).unwrap();
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let kept = journal.backup.previous.unwrap();
        assert_eq!(kept.library.as_deref(), Some(library));
        assert!(!kept.unsigned);

        for (text, reason) in [
            (
                previous(ENDPOINT, r"C:\Users\x\evil.dll", "shared.bin"),
                "is not a library of Deinklang",
            ),
            (
                previous(ENDPOINT, library, r"..\..\shared.bin"),
                "is not a shared block",
            ),
            (
                previous("{id}", library, "shared.bin"),
                "does not name a microphone",
            ),
            ("block = 'setup.log'\n".to_owned(), "is not a shared block"),
        ] {
            std::fs::write(scratch.file(), format!("{head}{text}")).unwrap();
            let error = Journal::load(&scratch.file()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains(reason), "{error}");
        }
    }

    #[test]
    fn a_backup_that_still_lists_changes_is_not_begun_anew() {
        let scratch = Scratch::new();
        let mut registry = registry();
        let mut journal = Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        change_three(&mut journal, &mut registry);
        let there = std::fs::read(scratch.file()).unwrap();
        assert!(journal.renew(ENDPOINT, "Other", None).is_err());
        assert_eq!(std::fs::read(scratch.file()).unwrap(), there);

        journal.undo(&mut registry, Undo::Everything);
        journal.renew(ENDPOINT, "Other", None).unwrap();
        let loaded = Journal::load(&scratch.file()).unwrap().unwrap();
        assert_eq!(loaded.backup.endpoint_name, "Other");
    }

    #[test]
    fn what_is_replaced_is_remembered_until_the_new_one_is_whole() {
        let scratch = Scratch::new();
        let mut registry = registry();
        let loaded = || Journal::load(&scratch.file()).unwrap().unwrap().backup;
        let mut journal = Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        // Nothing that was never whole is worth going back to.
        journal.supersede(None).unwrap();
        assert_eq!(loaded().previous, None);

        journal.finish(&mut registry, "efx", &[]).unwrap();
        journal.supersede(Some("chain")).unwrap();
        let previous = loaded().previous.unwrap();
        assert_eq!(previous.slot, "efx");
        assert_eq!(previous.mode.as_deref(), Some("chain"));
        assert_eq!(loaded().slot, None);
        // Interrupted and begun again: still the last that worked.
        journal.supersede(None).unwrap();
        journal.renew(ENDPOINT, "Other", None).unwrap();
        assert_eq!(loaded().previous, Some(previous.clone()));

        // Neither lost nor called whole if the end cannot be written.
        let [_, _, next] = files(&scratch.file());
        std::fs::create_dir(&next).unwrap();
        assert!(journal.finish(&mut registry, "sfx", &[]).is_err());
        assert_eq!(journal.backup.previous, Some(previous));
        assert_eq!(loaded().slot, None);
        std::fs::remove_dir(&next).unwrap();
        journal.finish(&mut registry, "sfx", &[]).unwrap();
        assert_eq!(loaded().previous, None);
        assert_eq!(loaded().slot.as_deref(), Some("sfx"));

        // A replacement that cannot be noted does not begin, and the copy,
        // which was written already, does not say that it did.
        let [file, copy, _] = files(&scratch.file());
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(journal.supersede(Some("chain")).is_err());
        let whole = Journal::read(&copy).unwrap().unwrap().backup;
        assert_eq!(whole, journal.backup);
        assert_eq!(whole.slot.as_deref(), Some("sfx"));
        assert_eq!(whole.previous, None);
    }

    #[test]
    fn what_was_to_be_replaced_is_given_up_with_everything_else_or_not_at_all() {
        let scratch = Scratch::new();
        let loaded = || Journal::load(&scratch.file()).unwrap().unwrap().backup;
        let mut journal = Journal::create(&scratch.file(), ENDPOINT, "Mic", None).unwrap();
        journal.finish(&mut registry(), "efx", &[]).unwrap();
        journal.supersede(None).unwrap();
        let noted = journal.backup.clone();
        assert!(noted.keeps_older());

        let [file, copy, _] = files(&scratch.file());
        let text = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(journal.abandon().is_err());
        assert_eq!(journal.backup, noted);
        // The copy, which was written already, does not say otherwise.
        assert_eq!(Journal::read(&copy).unwrap().unwrap().backup, noted);

        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, text).unwrap();
        journal.abandon().unwrap();
        assert!(!loaded().keeps_older());
        assert_eq!((loaded().slot, loaded().previous), (None, None));
    }

    #[test]
    fn a_backup_that_names_anything_but_an_installation_s_changes_is_not_followed() {
        let scratch = Scratch::new();
        let effects = names::fx_key(GUID);
        let head = format!("version = 1\nendpoint = '{ENDPOINT}'\nendpoint_name = \"Mic\"\n");
        let change = |key: &str, name: &str| {
            format!(
                "[[changes]]\nkey = '{key}'\nname = '{name}'\n[changes.after]\nkind = 4\ndata = \"01000000\"\n"
            )
        };
        let created = |key: &str, ours: bool| format!("[[keys]]\nkey = '{key}'\nours = {ours}\n");

        // Everything an installation writes, in whatever case.
        let whole = [
            head.clone(),
            created(&names::class_key().to_lowercase(), true),
            created(&names::apo_key(), true),
            created(&effects, false),
            created(names::AUDIO, false),
            change(&effects.to_uppercase(), &names::fx(7)),
            change(&effects, names::DISABLE_EFFECTS),
            change(names::AUDIO, &names::SWITCH.to_lowercase()),
        ]
        .concat();
        std::fs::write(scratch.file(), whole).unwrap();
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert_eq!(journal.backup.changes.len(), 3);
        assert_eq!(journal.backup.keys.len(), 4);
        assert_eq!(journal.backup.endpoint_guid(), GUID);

        let other_endpoint = names::fx_key("{6b4e9d1c-0002-4a5b-8c7d-112233445566}");
        for (text, reason) in [
            // A value of a service, to be "restored" with administrator
            // rights.
            (
                change(r"SYSTEM\CurrentControlSet\Services\Victim", "ImagePath"),
                r"the value SYSTEM\CurrentControlSet\Services\Victim\ImagePath, which no installation changes",
            ),
            (
                change(names::AUDIO, "SomethingElse"),
                "which no installation changes",
            ),
            (
                change(&other_endpoint, &names::fx(7)),
                "which no installation changes",
            ),
            (
                change(&format!(r"{effects}\Below"), "x"),
                "which no installation changes",
            ),
            // A key to delete with everything below it.
            (
                created(r"SOFTWARE\Policies\Something", true),
                r"the key SOFTWARE\Policies\Something, which no installation creates",
            ),
            (created(&effects, true), "which no installation creates"),
            (created(names::AUDIO, true), "which no installation creates"),
            (
                created(r"SOFTWARE\Classes\CLSID", true),
                "which no installation creates",
            ),
            (
                created(&names::class_key(), false),
                "which no installation creates",
            ),
            (
                created(&other_endpoint, false),
                "which no installation creates",
            ),
        ] {
            std::fs::write(scratch.file(), format!("{head}{text}")).unwrap();
            let error = Journal::load(&scratch.file()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains(reason), "{error}");
            // The format is fine; it is what the file asks for that is not.
            assert!(Journal::read(&scratch.file()).unwrap().is_some());
        }

        // A microphone that is no microphone: the key its changes would
        // have to be in cannot be told.
        for endpoint in ["{id}", "", r"{0.0.1.00000000}.{6b4e9d1c}\..\.."] {
            let text = format!("version = 1\nendpoint = '{endpoint}'\nendpoint_name = \"Mic\"\n");
            std::fs::write(scratch.file(), text).unwrap();
            let error = Journal::load(&scratch.file()).unwrap_err();
            assert!(
                error.to_string().contains("does not name a microphone"),
                "{error}"
            );
        }
    }
}
