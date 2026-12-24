//! What is remembered between runs, stored as a TOML file in the user's
//! configuration directory.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use stimmwerk_dsp::{Calibration, Macros, Settings, Stage, Switches};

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
    /// Which stages run in the simple view.
    pub stages: Switches,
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

    /// What the controls and switches of the simple view amount to.
    fn simple_settings(&self) -> Settings {
        let mut settings = self.macros.to_settings(&self.calibration);
        self.stages.apply(&mut settings);
        settings
    }

    /// The parameters the chain should run with right now.
    pub fn effective_settings(&self) -> Settings {
        if self.expert {
            self.settings
        } else {
            self.simple_settings()
        }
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
