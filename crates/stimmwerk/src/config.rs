//! What is remembered between runs, stored as a TOML file in the user's
//! configuration directory.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use stimmwerk_dsp::{Calibration, Macros, Settings};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Identifier of the selected microphone; none means the system default.
    pub input: Option<String>,
    /// Whether the expert parameters are in charge instead of the simple
    /// controls.
    pub expert: bool,
    pub calibration: Calibration,
    pub macros: Macros,
    /// The expert parameters. Only used while `expert` is set.
    pub settings: Settings,
}

impl Config {
    /// Where the configuration lives, if the platform has a place for it.
    pub fn path() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "stimmwerk")
            .map(|dirs| dirs.config_dir().join("config.toml"))
    }

    /// Loads the configuration; a missing file gives the defaults.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        // Write next to the target and rename, so a crash cannot leave half
        // a file behind.
        let temporary = path.with_extension("toml.tmp");
        std::fs::write(&temporary, text)
            .and_then(|()| std::fs::rename(&temporary, path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The parameters the chain should run with right now.
    pub fn effective_settings(&self) -> Settings {
        if self.expert {
            self.settings
        } else {
            self.macros.to_settings(&self.calibration)
        }
    }

    /// Switches between the simple and the expert view. Entering the expert
    /// view starts from what the simple controls produce, so the sound does
    /// not change at the moment of switching.
    pub fn set_expert(&mut self, expert: bool) {
        if expert && !self.expert {
            self.settings = self.macros.to_settings(&self.calibration);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("stimmwerk-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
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

        std::fs::write(&path, "macros = 3").unwrap();
        assert!(Config::load(&path).is_err());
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
    fn calibration_reaches_both_views() {
        let mut config = Config::default();
        config.set_expert(true);
        config.settings.compressor.ratio = 8.0;
        config.apply_calibration(Calibration {
            input_gain_db: 14.0,
            noise_floor_db: -66.0,
        });
        assert_eq!(config.effective_settings().input_gain_db, 14.0);
        assert_eq!(config.effective_settings().gate.threshold_db, -42.0);
        assert_eq!(config.effective_settings().compressor.ratio, 8.0);
        config.set_expert(false);
        assert_eq!(config.effective_settings().input_gain_db, 14.0);
    }
}
