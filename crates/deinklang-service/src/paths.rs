//! Where the program keeps its files.

use std::ffi::OsString;
use std::path::PathBuf;

use deinklang_engine::identity::ID;

/// A directory named by an environment variable. Relative paths do not
/// count: what they point at depends on where the program was started.
fn absolute(value: Option<OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|path| path.is_absolute())
}

/// The kinds of system that differ in where a program keeps its files.
#[derive(Clone, Copy, Debug)]
enum Platform {
    Windows,
    MacOs,
    /// Linux and everything else that follows the XDG specification.
    Xdg,
}

impl Platform {
    const CURRENT: Self = if cfg!(target_os = "windows") {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::MacOs
    } else {
        Self::Xdg
    };

    /// The environment variable that names the place directly.
    fn variable(self) -> Option<&'static str> {
        match self {
            Self::Windows => Some("APPDATA"),
            Self::MacOs => None,
            Self::Xdg => Some("XDG_CONFIG_HOME"),
        }
    }

    /// The directory for the configuration file, from what the environment
    /// says: `named` is the content of [`Self::variable`], `home` the
    /// user's home directory.
    fn config_dir(self, named: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
        match self {
            Self::Windows => absolute(named).map(|roaming| roaming.join(ID).join("config")),
            Self::MacOs => home.map(|home| home.join("Library/Application Support").join(ID)),
            // With the default the specification gives.
            Self::Xdg => absolute(named)
                .or_else(|| home.map(|home| home.join(".config")))
                .map(|base| base.join(ID)),
        }
    }
}

/// The directory for the configuration file, if the platform has a place
/// for it.
pub fn config_dir() -> Option<PathBuf> {
    config_dir_with(|name| std::env::var_os(name), std::env::home_dir())
}

/// [`config_dir`] with `variable` for looking up environment variables.
fn config_dir_with(
    variable: impl FnOnce(&str) -> Option<OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let platform = Platform::CURRENT;
    platform.config_dir(platform.variable().and_then(variable), home)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_configuration_goes_where_the_desktop_says() {
        let home = || Some(PathBuf::from("/home/someone"));
        assert_eq!(
            Platform::Xdg.config_dir(Some("/elsewhere/config".into()), home()),
            Some(PathBuf::from("/elsewhere/config").join(ID))
        );
        // Without the variable, and with one that is not a place, the
        // default applies.
        for named in [None, Some(OsString::from("config")), Some(OsString::new())] {
            assert_eq!(
                Platform::Xdg.config_dir(named, home()),
                Some(PathBuf::from("/home/someone/.config").join(ID))
            );
        }
        assert_eq!(Platform::Xdg.config_dir(None, None), None);
    }

    #[test]
    fn windows_keeps_it_in_the_roaming_profile() {
        let home = || Some(PathBuf::from("/Users/someone"));
        assert_eq!(Platform::Windows.variable(), Some("APPDATA"));
        assert_eq!(
            Platform::Windows.config_dir(Some("/roaming".into()), home()),
            Some(PathBuf::from("/roaming").join(ID).join("config"))
        );
        // There is no second place to look for it.
        for named in [None, Some(OsString::from("roaming"))] {
            assert_eq!(Platform::Windows.config_dir(named, home()), None);
        }
    }

    #[test]
    fn macos_keeps_it_in_the_library() {
        assert_eq!(Platform::MacOs.variable(), None);
        assert_eq!(
            Platform::MacOs.config_dir(None, Some("/Users/someone".into())),
            Some(PathBuf::from("/Users/someone/Library/Application Support").join(ID))
        );
        assert_eq!(Platform::MacOs.config_dir(None, None), None);
    }

    #[test]
    fn this_system_is_asked_for_its_own_variable() {
        let variable = |name: &str| (name == "XDG_CONFIG_HOME").then(|| "/elsewhere".into());
        assert_eq!(
            config_dir_with(variable, Some("/home/someone".into())),
            Some(PathBuf::from("/elsewhere").join(ID))
        );
    }
}
