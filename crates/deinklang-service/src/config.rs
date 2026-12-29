//! What is remembered between runs, stored as a TOML file in the user's
//! configuration directory.

use std::path::{Path, PathBuf};

use deinklang_dsp::{Calibration, Macros, Settings, Stage, Switches};
use deinklang_text::Preference;
use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Identifier of the selected microphone; none means the system default.
    pub input: Option<String>,
    /// Whether the expert parameters are in charge instead of the simple
    /// controls.
    pub expert: bool,
    /// The language the user is spoken to in: the system's, or one that
    /// was set.
    pub language: Preference,
    /// What becomes of the program when its last window is closed. A file
    /// without it, also one that an older program has written and dropped
    /// it from, stands for [`OnClose::Background`]: with that, closing does
    /// what it did before there was a choice.
    pub on_close: OnClose,
    pub calibration: Calibration,
    pub macros: Macros,
    /// Which stages run in the simple view.
    pub stages: Switches,
    /// The expert parameters. Only used while `expert` is set.
    pub settings: Settings,
}

/// What the user wants to happen when the last window is closed. What does
/// happen depends on more than that: [`crate::hub::goes_on_alone`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnClose {
    /// The program goes on in the background, where an icon in the tray
    /// can stand for it.
    #[default]
    Background,
    /// The program ends.
    Quit,
}

/// What is wrong with a configuration.
///
/// This is a reason, not a sentence: what the user reads is put into words
/// where the user's language is known, which is not here. Only what the
/// operating system or the TOML library said is carried along as text, in
/// their words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The operating system did not read or write the file; what it said.
    System(String),
    /// The text is not a configuration; what the TOML library said.
    Toml(String),
    /// The number under this key is infinite, not a number, or too large
    /// for the precision the chain works with.
    UnusableNumber(String),
    /// The text under this key is longer than anything it could name.
    TooLong(String),
    /// The text under this key holds a control character, which no name
    /// has and which the audio system cannot be handed.
    ControlCharacter(String),
}

/// The longest identifier of a microphone that is taken, in bytes. The
/// ones the audio system hands out are a tenth of that.
pub const MAX_INPUT: usize = 1024;

/// A configuration that could not be read or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// The file or the directory it is about.
    pub path: PathBuf,
    pub fault: Fault,
}

impl Error {
    fn at(path: &Path, fault: Fault) -> Self {
        Self {
            path: path.to_owned(),
            fault,
        }
    }
}

impl Config {
    /// Where the configuration lives, if the platform has a place for it.
    pub fn path() -> Option<PathBuf> {
        paths::config_dir().map(|directory| directory.join("config.toml"))
    }

    /// Loads the configuration; a missing file gives the defaults.
    pub fn load(path: &Path) -> Result<Self, Error> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|fault| Error::at(path, fault)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(Error::at(path, Fault::System(e.to_string()))),
        }
    }

    /// Reads a configuration from its text form.
    pub fn parse(text: &str) -> Result<Self, Fault> {
        let config: Self = toml::from_str(text).map_err(not_toml)?;
        // TOML can spell "infinite" and "not a number", and the chain would
        // carry such a parameter straight into the signal. Looked for in
        // the text, so that it is also found under a key the program does
        // not know.
        let table: toml::Table = toml::from_str(text).map_err(not_toml)?;
        match unusable_number(&toml::Value::Table(table), "") {
            Some(key) => Err(Fault::UnusableNumber(key)),
            None => config.check().map(|()| config),
        }
    }

    /// Whether this configuration can be used: the one rule for whatever
    /// way it came in, as a file or from another program. Nothing is
    /// altered and no range is asked for: a number only has to be one
    /// (the chain brings what it is given into its limits itself, see
    /// [`Self::effective_settings`]), and the microphone's identifier has
    /// to be something that could name a microphone.
    pub fn check(&self) -> Result<(), Fault> {
        let value = toml::Value::try_from(self).map_err(not_toml)?;
        if let Some(key) = unusable_number(&value, "") {
            return Err(Fault::UnusableNumber(key));
        }
        self.input.as_deref().map_or(Ok(()), usable_input)
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let text = toml::to_string_pretty(self)
            .map_err(|e| Error::at(path, Fault::Toml(e.to_string())))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| Error::at(dir, Fault::System(e.to_string())))?;
        }
        // Write next to the target and rename, so a crash cannot leave half
        // a file behind.
        let temporary = path.with_extension("toml.tmp");
        std::fs::write(&temporary, text)
            .and_then(|()| std::fs::rename(&temporary, path))
            .map_err(|e| Error::at(path, Fault::System(e.to_string())))
    }

    /// What the controls and switches of the simple view amount to.
    fn simple_settings(&self) -> Settings {
        let mut settings = self.macros.to_settings(&self.calibration);
        self.stages.apply(&mut settings);
        settings
    }

    /// The parameters the chain should run with right now: what the view
    /// in charge says, with every number inside the limits the chain can
    /// work with. What is stored stays as it was written; only what
    /// reaches the chain, and what is shown of it, is brought back.
    pub fn effective_settings(&self) -> Settings {
        let settings = if self.expert {
            self.settings
        } else {
            self.simple_settings()
        };
        settings.within_limits()
    }

    /// This configuration with what was changed between `before` and
    /// `after` changed in it the same way, and everything else as it is.
    ///
    /// For a window that could not hand over what was set in it, and
    /// finds a service that has a configuration of its own: what the
    /// user set is kept, and nothing else of what the window shows is
    /// passed off as the user's wish. What was changed is found by
    /// comparing the two as they are stored, key by key, so that a key
    /// added to the configuration later needs no line here.
    #[must_use]
    pub fn with_changes(&self, before: &Self, after: &Self) -> Self {
        let stored = |config: &Self| toml::Value::try_from(config).ok();
        let changed = || {
            let mut ours = stored(self)?;
            carry(&mut ours, &stored(before)?, &stored(after)?);
            ours.try_into().ok()
        };
        // Nothing here cannot be stored. If it could not, the side to
        // err on would be to leave this configuration as it is.
        changed().unwrap_or_else(|| self.clone())
    }

    /// Switches one stage of the chain on or off in the current view.
    pub fn toggle_stage(&mut self, stage: Stage) {
        let before = self.effective_settings();
        let on = !before.stage_enabled(stage);
        if self.expert {
            self.settings.set_stage_enabled(stage, on);
            return;
        }
        self.stages.set(stage, on);
        if !on {
            return;
        }
        // A control at zero would keep the stage off all the same.
        let controls = self.macros;
        self.macros.revive(stage);
        if self.macros != controls {
            // The control that came back may govern a second stage, but the
            // click was meant for this one: the other stays as it was.
            let after = self.simple_settings();
            for other in Stage::ALL {
                if other != stage && after.stage_enabled(other) && !before.stage_enabled(other) {
                    self.stages.set(other, false);
                }
            }
        }
    }

    /// Switches between the simple and the expert view. Entering the expert
    /// view starts from what the simple controls produce, so the sound does
    /// not change at the moment of switching.
    pub fn set_expert(&mut self, expert: bool) {
        if expert && !self.expert {
            self.settings = self.simple_settings();
        }
        self.expert = expert;
    }

    /// Takes over the result of a calibration in both views.
    pub fn apply_calibration(&mut self, calibration: Calibration) {
        self.calibration = calibration;
        let derived = self.macros.to_settings(&calibration);
        self.settings.input_gain_db = derived.input_gain_db;
        self.settings.gate.threshold_db = derived.gate.threshold_db;
    }
}

/// Whether `input` could be the identifier of a microphone.
pub fn usable_input(input: &str) -> Result<(), Fault> {
    if input.len() > MAX_INPUT {
        Err(Fault::TooLong("input".into()))
    } else if input.chars().any(char::is_control) {
        Err(Fault::ControlCharacter("input".into()))
    } else {
        Ok(())
    }
}

/// Makes of `target` what the change from `before` to `after` makes of
/// `before`, key by key: what is the same in both is left as `target`
/// has it.
fn carry(target: &mut toml::Value, before: &toml::Value, after: &toml::Value) {
    use toml::Value::Table;
    let (Table(target), Table(before), Table(after)) = (&mut *target, before, after) else {
        // A value, or a list, which is one as a whole.
        *target = after.clone();
        return;
    };
    for (key, new) in after {
        match (target.get_mut(key), before.get(key)) {
            (_, Some(old)) if old == new => {}
            (Some(target), Some(old)) => carry(target, old, new),
            _ => drop(target.insert(key.clone(), new.clone())),
        }
    }
    // What was set and is not any more: a microphone that was given back
    // to the system's choice is stored as no key at all.
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        target.remove(key);
    }
}

/// What the TOML side said about a text or a value that it would not take.
fn not_toml(said: impl std::fmt::Display) -> Fault {
    Fault::Toml(said.to_string())
}

/// The key of the first number in `value` that is infinite, not a number,
/// or too large for the precision the chain works with.
fn unusable_number(value: &toml::Value, key: &str) -> Option<String> {
    match value {
        toml::Value::Float(number) => (!(*number as f32).is_finite()).then(|| key.to_owned()),
        toml::Value::Table(table) => table.iter().find_map(|(name, value)| {
            let key = if key.is_empty() {
                name.clone()
            } else {
                format!("{key}.{name}")
            };
            unusable_number(value, &key)
        }),
        toml::Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(index, value)| unusable_number(value, &format!("{key}[{index}]"))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use deinklang_dsp::leveller::LevellerSettings;

    use super::*;

    fn temporary_file(name: &str) -> PathBuf {
        let id = deinklang_engine::identity::ID;
        std::env::temp_dir().join(format!("{id}-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn numbers_the_chain_cannot_use_are_refused() {
        for (text, key) in [
            ("[settings]\ninput_gain_db = nan", "settings.input_gain_db"),
            (
                "[settings.gate]\nthreshold_db = -inf",
                "settings.gate.threshold_db",
            ),
            ("[macros]\nwarmth = inf", "macros.warmth"),
            (
                "[settings.leveller]\nmax_gain_db = nan",
                "settings.leveller.max_gain_db",
            ),
            (
                "[settings.leveller]\nbass_db = inf",
                "settings.leveller.bass_db",
            ),
            (
                "[calibration]\ninput_gain_db = 1e60",
                "calibration.input_gain_db",
            ),
        ] {
            let fault = Config::parse(text).unwrap_err();
            assert_eq!(fault, Fault::UnusableNumber(key.to_owned()), "{text:?}");
        }
        // Also in keys the program does not know, down to the place in a list.
        let fault = Config::parse("[future]\nbands = [1.0, 2.0, nan]").unwrap_err();
        assert_eq!(fault, Fault::UnusableNumber("future.bands[2]".to_owned()));
        assert!(Config::parse("[future]\nbands = [1.0, 2.0]").is_ok());
        // Ordinary numbers pass, whole ones included.
        let config = Config::parse("[settings]\ninput_gain_db = 6").unwrap();
        assert_eq!(config.settings.input_gain_db, 6.0);
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn a_microphone_no_system_could_name_is_refused() {
        let named = |input: &str| Config {
            input: Some(input.to_owned()),
            ..Config::default()
        };
        assert_eq!(named(&"x".repeat(MAX_INPUT)).check(), Ok(()));
        assert_eq!(
            named(&"x".repeat(MAX_INPUT + 1)).check(),
            Err(Fault::TooLong("input".into()))
        );
        // The audio system takes its texts with a zero at the end: one in
        // the middle has brought its thread down.
        for odd in ["usb\0mic", "usb\nmic", "\u{7f}"] {
            let fault = named(odd).check().unwrap_err();
            assert_eq!(fault, Fault::ControlCharacter("input".into()), "{odd:?}");
        }
        assert_eq!(
            named("alsa_input.usb-Füße_2i2.analog-stereo").check(),
            Ok(())
        );
        assert_eq!(Config::default().check(), Ok(()));

        // The file goes by the same rule.
        let fault = Config::parse("input = \"a\\u0000b\"").unwrap_err();
        assert_eq!(fault, Fault::ControlCharacter("input".into()));
        let text = format!("input = \"{}\"", "x".repeat(MAX_INPUT + 1));
        assert_eq!(
            Config::parse(&text).unwrap_err(),
            Fault::TooLong("input".into())
        );
    }

    #[test]
    fn a_number_that_is_none_is_refused_wherever_the_configuration_comes_from() {
        let mut config = Config::default();
        config.settings.gate.threshold_db = f32::NAN;
        assert_eq!(
            config.check(),
            Err(Fault::UnusableNumber("settings.gate.threshold_db".into()))
        );
        let mut config = Config::default();
        config.macros.warmth = f32::INFINITY;
        assert_eq!(
            config.check(),
            Err(Fault::UnusableNumber("macros.warmth".into()))
        );
    }

    #[test]
    fn numbers_beyond_what_the_chain_can_work_with_are_kept_and_not_passed_on() {
        // Finite, and far outside anything a control offers.
        let text = "expert = true\n[settings]\noutput_gain_db = 10000.0\n";
        let config = Config::parse(text).unwrap();
        // What was written stays as it was written ...
        assert_eq!(config.settings.output_gain_db, 10_000.0);
        // ... and the chain gets the nearest it can work with.
        assert_eq!(config.effective_settings().output_gain_db, 40.0);
        // In the simple view too, where the controls are what is stored.
        let config = Config::parse("[macros]\nwarmth = 1e30\n").unwrap();
        let settings = config.effective_settings();
        assert_eq!(settings, settings.within_limits());
    }

    #[test]
    fn what_was_changed_in_one_configuration_is_carried_over_to_another() {
        // What a window showed when it last agreed with its service.
        let mut before = Config::default();
        before.macros.warmth = 0.2;
        before.input = Some("usb".into());
        before.settings.compressor.ratio = 3.0;
        // What its user has made of it since.
        let mut after = before.clone();
        after.macros.warmth = 0.8;
        after.language = Preference::De;
        // What a service has that the window finds then.
        let mut theirs = Config::default();
        theirs.macros.warmth = 0.5;
        theirs.macros.air = 0.9;
        theirs.settings.compressor.ratio = 6.0;
        theirs.expert = true;

        // What the user set is set; everything else is the service's.
        let mut wanted = theirs.clone();
        wanted.macros.warmth = 0.8;
        wanted.language = after.language;
        assert_eq!(theirs.with_changes(&before, &after), wanted);
        // Nothing changed, nothing carried over.
        assert_eq!(theirs.with_changes(&before, &before), theirs);
        assert_eq!(theirs.with_changes(&after, &after), theirs);

        // A microphone that was chosen, and one that was given back to
        // the system's choice.
        let mut chosen = before.clone();
        chosen.input = Some("headset".into());
        let carried = theirs.with_changes(&before, &chosen);
        assert_eq!(carried.input.as_deref(), Some("headset"));
        chosen.input = None;
        theirs.input = Some("built-in".into());
        assert_eq!(theirs.with_changes(&before, &chosen).input, None);
        // One that was chosen where there was none before.
        let carried = Config::default().with_changes(&chosen, &before);
        assert_eq!(carried.input.as_deref(), Some("usb"));
        // What the other side has set there meanwhile gives way too.
        let carried = theirs.with_changes(&chosen, &before);
        assert_eq!(carried.input.as_deref(), Some("usb"));
    }

    #[test]
    fn round_trips_through_a_file() {
        let path = temporary_file("round-trip.toml");
        let mut config = Config {
            input: Some("alsa_input.test".into()),
            ..Config::default()
        };
        config.macros.presence = 0.5;
        config.calibration.input_gain_db = 9.5;
        config.set_expert(true);
        config.settings.compressor.ratio = 6.0;
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);

        // Without a microphone selected the key is simply absent.
        let default = Config::default();
        default.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), default);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn missing_file_gives_defaults() {
        let path = temporary_file("does-not-exist.toml");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
    }

    #[test]
    fn partial_and_broken_files() {
        let path = temporary_file("partial.toml");
        std::fs::write(&path, "[macros]\nwarmth = 0.4\n").unwrap();
        let config = Config::load(&path).unwrap();
        assert_eq!(config.macros.warmth, 0.4);
        assert_eq!(config.macros.deess, Macros::default().deess);

        // What is wrong is said in the words of the library that read
        // the file, with the file it is about.
        std::fs::write(&path, "macros = 3").unwrap();
        let error = Config::load(&path).unwrap_err();
        assert_eq!(error.path, path);
        let in_its_words =
            matches!(&error.fault, Fault::Toml(words) if words.contains("invalid type"));
        assert!(in_its_words, "{error:?}");
        std::fs::write(&path, "[macros\nwarmth = 0.4").unwrap();
        let fault = Config::load(&path).unwrap_err().fault;
        assert!(matches!(fault, Fault::Toml(_)), "{fault:?}");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn the_language_is_stored_and_optional() {
        let path = temporary_file("language.toml");
        // A file from before there was a choice: the system decides.
        std::fs::write(&path, "expert = true\n[macros]\nwarmth = 0.4\n").unwrap();
        let old = Config::load(&path).unwrap();
        assert_eq!(old.language, Preference::System);
        assert!(old.expert);

        for (language, word) in [
            (Preference::System, "system"),
            (Preference::En, "en"),
            (Preference::De, "de"),
        ] {
            let config = Config {
                language,
                ..Config::default()
            };
            config.save(&path).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            let line = format!("language = \"{word}\"");
            assert!(text.lines().any(|l| l == line), "{text}");
            assert_eq!(Config::load(&path).unwrap(), config);
        }

        // A language there is none of is not quietly taken for another.
        std::fs::write(&path, "language = \"fr\"\n").unwrap();
        let fault = Config::load(&path).unwrap_err().fault;
        for known in ["`system`", "`en`", "`de`"] {
            let names_it = matches!(&fault, Fault::Toml(words) if words.contains(known));
            assert!(names_it, "{fault:?}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn what_closing_does_is_stored_and_optional() {
        let path = temporary_file("on-close.toml");
        // A file from before there was a choice.
        std::fs::write(&path, "expert = true\n[macros]\nwarmth = 0.4\n").unwrap();
        assert_eq!(Config::load(&path).unwrap().on_close, OnClose::Background);
        for (on_close, word) in [(OnClose::Background, "background"), (OnClose::Quit, "quit")] {
            let config = Config {
                on_close,
                ..Config::default()
            };
            config.save(&path).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            let line = format!("on_close = \"{word}\"");
            assert!(text.lines().any(|l| l == line), "{text}");
            assert_eq!(Config::load(&path).unwrap(), config);
        }
        // What nobody knows is not quietly taken for one of the two.
        let fault = Config::parse("on_close = \"ask\"").unwrap_err();
        let names_them = matches!(&fault, Fault::Toml(words)
            if words.contains("`background`") && words.contains("`quit`"));
        assert!(names_them, "{fault:?}");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn expert_view_starts_from_the_simple_controls() {
        let mut config = Config::default();
        config.macros.density = 0.9;
        let simple = config.effective_settings();
        config.set_expert(true);
        assert_eq!(config.effective_settings(), simple);

        // From there on the expert parameters are independent ...
        config.settings.compressor.ratio = 8.0;
        assert_eq!(config.effective_settings().compressor.ratio, 8.0);
        // ... and leaving the expert view does not discard them.
        config.set_expert(false);
        assert_eq!(config.effective_settings(), simple);
        assert_eq!(config.settings.compressor.ratio, 8.0);
    }

    #[test]
    fn stages_switch_in_the_simple_view() {
        let mut config = Config::default();
        let all_on = config.effective_settings();
        assert_eq!(all_on.latency_samples(48_000.0), 960 + 119);

        config.toggle_stage(Stage::Denoise);
        let settings = config.effective_settings();
        assert!(!settings.denoise.enabled);
        assert_eq!(settings.latency_samples(48_000.0), 119);
        // Nothing else changed, the controls included.
        assert!(settings.gate.enabled);
        assert_eq!(settings.gate, all_on.gate);
        assert_eq!(config.macros, Macros::default());

        config.toggle_stage(Stage::Denoise);
        assert_eq!(config.effective_settings(), all_on);
        assert_eq!(config.stages, Switches::default());
    }

    #[test]
    fn switching_on_a_stage_whose_control_is_at_zero() {
        let mut config = Config::default();
        config.macros.denoise = 0.0;
        config.macros.deess = 0.0;
        let before = config.effective_settings();
        assert!(!before.denoise.enabled && !before.gate.enabled && !before.deesser.enabled);

        // The click has to do something: the control returns to its default.
        config.toggle_stage(Stage::Gate);
        let after = config.effective_settings();
        assert!(after.gate.enabled);
        assert_eq!(config.macros.denoise, Macros::default().denoise);
        // The noise suppression hangs on the same control. It was off and
        // was not clicked, so it stays off ...
        assert!(!after.denoise.enabled);
        // ... and so does a stage with a control of its own, without its
        // switch being touched.
        assert!(!after.deesser.enabled);
        assert!(config.stages.deesser);

        config.toggle_stage(Stage::Denoise);
        assert!(config.effective_settings().denoise.enabled);
        assert!(config.effective_settings().gate.enabled);
    }

    #[test]
    fn stages_switch_in_the_expert_view() {
        let mut config = Config::default();
        config.toggle_stage(Stage::Compressor);
        // The expert view starts from the simple one, switches included ...
        config.set_expert(true);
        assert!(!config.settings.compressor.enabled);
        // ... and from there on switches its own parameters.
        config.toggle_stage(Stage::Compressor);
        config.toggle_stage(Stage::Limiter);
        assert!(config.effective_settings().compressor.enabled);
        assert!(!config.effective_settings().limiter.enabled);
        assert!(!config.stages.compressor);
        assert!(config.stages.limiter);

        config.set_expert(false);
        assert!(!config.effective_settings().compressor.enabled);
        assert!(config.effective_settings().limiter.enabled);
    }

    #[test]
    fn switches_are_stored_and_optional() {
        let path = temporary_file("switches.toml");
        let mut config = Config::default();
        config.toggle_stage(Stage::Denoise);
        config.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded, config);
        assert!(!loaded.stages.denoise);

        // A file from before there were switches: everything is on.
        std::fs::write(&path, "[macros]\nwarmth = 0.4\n").unwrap();
        assert_eq!(Config::load(&path).unwrap().stages, Switches::default());
        // Naming one switch leaves the others on.
        std::fs::write(&path, "[stages]\nlimiter = false\n").unwrap();
        let stages = Config::load(&path).unwrap().stages;
        assert!(!stages.limiter && stages.denoise);
        std::fs::remove_file(&path).unwrap();
    }

    /// The leveller is a stage like the others: off while its control is
    /// at zero, which is where the control stands as it comes, and
    /// switched by a click on it.
    #[test]
    fn the_leveller_is_off_until_its_control_is_turned_up_or_its_stage_clicked() {
        let mut config = Config::default();
        assert!(config.stages.leveller);
        assert!(!config.effective_settings().leveller.enabled);

        // Turned up, the control is the limit.
        config.macros.levelling_db = 9.0;
        let leveller = config.effective_settings().leveller;
        assert!(leveller.enabled);
        assert_eq!(leveller.max_gain_db, 9.0);
        // A click switches the stage off and leaves the control alone,
        // and another brings it back as it was.
        config.toggle_stage(Stage::Leveller);
        assert!(!config.stages.leveller);
        assert!(!config.effective_settings().leveller.enabled);
        assert_eq!(config.macros.levelling_db, 9.0);
        config.toggle_stage(Stage::Leveller);
        assert_eq!(config.effective_settings().leveller, leveller);

        // A click while the control is at zero has to do something: the
        // control goes to the limit the stage comes with.
        let mut config = Config::default();
        config.toggle_stage(Stage::Leveller);
        assert_eq!(config.stages, Switches::default());
        assert_eq!(
            config.macros,
            Macros {
                levelling_db: 15.0,
                ..Macros::default()
            }
        );
        let simple = config.effective_settings();
        assert!(simple.leveller.enabled);
        assert_eq!(simple.leveller.max_gain_db, 15.0);
        // Nothing else changed.
        let mut without = simple;
        without.leveller.enabled = false;
        assert_eq!(without, Config::default().effective_settings());

        // The expert view takes it over and has its own switch and limit.
        config.set_expert(true);
        assert!(config.settings.leveller.enabled);
        config.settings.leveller.max_gain_db = 9.0;
        config.toggle_stage(Stage::Leveller);
        assert!(!config.effective_settings().leveller.enabled);
        assert!(config.stages.leveller);
        config.set_expert(false);
        assert!(config.effective_settings().leveller.enabled);
        assert_eq!(config.effective_settings().leveller.max_gain_db, 15.0);
        config.toggle_stage(Stage::Leveller);
        assert!(!config.effective_settings().leveller.enabled);

        // From a simple view with the control at zero, the expert view
        // finds the stage off and a limit to switch it on with.
        let mut config = Config::default();
        config.set_expert(true);
        assert_eq!(config.settings.leveller, LevellerSettings::default());
        config.toggle_stage(Stage::Leveller);
        assert!(config.effective_settings().leveller.enabled);
        assert_eq!(config.effective_settings().leveller.max_gain_db, 15.0);
    }

    #[test]
    fn a_file_from_before_the_leveller_loads_with_it_switched_off() {
        let path = temporary_file("before-the-leveller.toml");
        let mut config = Config::default();
        config.set_expert(true);
        config.toggle_stage(Stage::Limiter);
        config.save(&path).unwrap();

        // The same file as the program wrote it before: without the
        // stage's control, switch and values.
        let text = std::fs::read_to_string(&path).unwrap();
        let mut file: toml::Table = text.parse().unwrap();
        let removed = |file: &mut toml::Table, table: &str, key: &str| {
            let table = file[table].as_table_mut().unwrap();
            table.remove(key).is_some()
        };
        assert!(removed(&mut file, "macros", "levelling_db"));
        assert!(removed(&mut file, "stages", "leveller"));
        assert!(removed(&mut file, "settings", "leveller"));
        let old = file.to_string();
        assert!(!old.contains("levell"), "{old}");
        std::fs::write(&path, &old).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded, config);
        assert_eq!(loaded.macros.levelling_db, 0.0);
        assert_eq!(loaded.settings.leveller, LevellerSettings::default());
        // In the simple view too.
        std::fs::write(&path, "[macros]\nwarmth = 0.4\n").unwrap();
        let loaded = Config::load(&path).unwrap();
        assert!(!loaded.effective_settings().leveller.enabled);

        // Its values are stored like all others, and one alone is enough.
        config.toggle_stage(Stage::Leveller);
        config.settings.leveller.max_gain_db = 9.0;
        config.macros.levelling_db = 12.0;
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);
        std::fs::write(&path, "[settings.leveller]\nenabled = true\n").unwrap();
        let leveller = Config::load(&path).unwrap().settings.leveller;
        assert_eq!(
            leveller,
            LevellerSettings {
                enabled: true,
                ..LevellerSettings::default()
            }
        );
        // In the simple view the control is what switches it on. Its
        // switch alone does not, as no stage's does.
        std::fs::write(&path, "[macros]\nlevelling_db = 12.0\n").unwrap();
        let leveller = Config::load(&path).unwrap().effective_settings().leveller;
        assert!(leveller.enabled);
        assert_eq!(leveller.max_gain_db, 12.0);
        std::fs::write(&path, "[stages]\nleveller = true\n").unwrap();
        let loaded = Config::load(&path).unwrap();
        assert!(loaded.stages.leveller && loaded.stages.limiter);
        assert!(!loaded.effective_settings().leveller.enabled);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn calibration_reaches_both_views() {
        let mut config = Config::default();
        config.macros.levelling_db = 12.0;
        config.set_expert(true);
        config.settings.compressor.ratio = 8.0;
        config.settings.leveller.enabled = true;
        config.settings.leveller.max_gain_db = 9.0;
        config.settings.leveller.bass_db = 1.5;
        let macros = config.macros;
        config.apply_calibration(Calibration {
            input_gain_db: 14.0,
            noise_floor_db: -66.0,
        });
        assert_eq!(config.effective_settings().input_gain_db, 14.0);
        assert_eq!(config.effective_settings().gate.threshold_db, -42.0);
        // What the expert had set otherwise is still there: a calibration
        // must not switch the leveller off or put its limit back.
        assert_eq!(config.effective_settings().compressor.ratio, 8.0);
        let leveller = config.effective_settings().leveller;
        assert!(leveller.enabled);
        assert_eq!((leveller.max_gain_db, leveller.bass_db), (9.0, 1.5));
        // Nor does it move a control of the simple view, the one for
        // levelling included.
        config.set_expert(false);
        assert_eq!(config.macros, macros);
        assert_eq!(config.effective_settings().input_gain_db, 14.0);
        let leveller = config.effective_settings().leveller;
        assert!(leveller.enabled);
        assert_eq!(leveller.max_gain_db, 12.0);
    }

    #[test]
    fn the_file_is_named_in_the_directory_of_the_program() {
        let directory = paths::config_dir();
        assert_eq!(
            Config::path(),
            directory.map(|directory| directory.join("config.toml"))
        );
    }

    #[test]
    fn a_place_that_cannot_hold_the_file_is_an_error_that_names_it() {
        // A directory where the file should be.
        let path = temporary_file("in-the-way").join("config.toml");
        std::fs::create_dir_all(&path).unwrap();
        // Unlike a file that is missing, one that cannot be read must not
        // pass for the defaults: they would be written over it.
        let error = Config::load(&path).unwrap_err();
        assert_eq!(error.path, path);
        assert!(matches!(error.fault, Fault::System(_)), "{error:?}");
        let error = Config::default().save(&path).unwrap_err();
        assert_eq!(error.path, path);
        assert!(matches!(error.fault, Fault::System(_)), "{error:?}");
        assert!(path.is_dir());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();

        // A file where its directory should be: the directory is named.
        let blocker = temporary_file("not-a-directory");
        std::fs::write(&blocker, "").unwrap();
        let error = Config::default()
            .save(&blocker.join("config.toml"))
            .unwrap_err();
        assert_eq!(error.path, blocker);
        assert!(matches!(error.fault, Fault::System(_)), "{error:?}");
        std::fs::remove_file(&blocker).unwrap();

        // No file name at all.
        assert!(Config::default().save(Path::new("")).is_err());
    }
}
