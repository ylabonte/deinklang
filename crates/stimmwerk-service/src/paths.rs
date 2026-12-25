//! Where the program keeps its files.

use std::ffi::OsString;
use std::path::PathBuf;

use stimmwerk_engine::identity::ID;

/// A directory named by an environment variable. Relative paths do not
/// count: what they point at depends on where the program was started.
fn absolute(value: Option<OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|path| path.is_absolute())
}

/// The directory for the configuration file, from what the environment
/// says: `named` is the variable that names the place directly, `home` the
/// user's home directory.
fn config_dir_from(named: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    if cfg!(target_os = "windows") {
        // %APPDATA%
        absolute(named).map(|roaming| roaming.join(ID).join("config"))
    } else if cfg!(target_os = "macos") {
        home.map(|home| home.join("Library/Application Support").join(ID))
    } else {
        // $XDG_CONFIG_HOME, with the default the specification gives.
        absolute(named)
            .or_else(|| home.map(|home| home.join(".config")))
            .map(|base| base.join(ID))
    }
}

/// The directory for the configuration file, if the platform has a place
/// for it.
pub fn config_dir() -> Option<PathBuf> {
    let named = if cfg!(target_os = "windows") {
        "APPDATA"
    } else {
        "XDG_CONFIG_HOME"
    };
    config_dir_from(std::env::var_os(named), std::env::home_dir())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_configuration_goes_where_the_desktop_says() {
        let home = || Some(PathBuf::from("/home/someone"));
        assert_eq!(
            config_dir_from(Some("/elsewhere/config".into()), home()),
            Some(PathBuf::from("/elsewhere/config").join(ID))
        );
        // Without the variable, and with one that is not a place, the
        // default applies.
        for named in [None, Some(OsString::from("config")), Some(OsString::new())] {
            assert_eq!(
                config_dir_from(named, home()),
                Some(PathBuf::from("/home/someone/.config").join(ID))
            );
        }
        assert_eq!(config_dir_from(None, None), None);
    }
}
