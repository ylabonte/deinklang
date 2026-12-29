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

    /// The directory in which the background service keeps what exists
    /// only while it runs, from the content of [`RUNTIME_VARIABLE`]. Only
    /// where the system has a directory that is the user's alone and gone
    /// with the session: nothing is made up in a place that others share.
    fn runtime_dir(self, named: Option<OsString>) -> Option<PathBuf> {
        match self {
            Self::Xdg => absolute(named).map(|runtime| runtime.join(ID)),
            // Their services will not live in a directory.
            Self::Windows | Self::MacOs => None,
        }
    }

    /// The environment variable that names the place for what belongs to
    /// this computer.
    fn state_variable(self) -> Option<&'static str> {
        match self {
            Self::Windows => Some(STATE_VARIABLE),
            Self::MacOs | Self::Xdg => None,
        }
    }

    /// The directory for the logs of the window and the service, from the
    /// content of [`Self::state_variable`]. Only where a program that has
    /// a window has no error output anybody could read: elsewhere it says
    /// there what there is to say.
    fn state_dir(self, named: Option<OsString>) -> Option<PathBuf> {
        match self {
            Self::Windows => absolute(named).map(|local| local.join(ID)),
            Self::MacOs | Self::Xdg => None,
        }
    }
}

/// The environment variable that names the user's runtime directory.
pub const RUNTIME_VARIABLE: &str = "XDG_RUNTIME_DIR";

/// The environment variable that names the place for what belongs to this
/// computer, on Windows.
pub const STATE_VARIABLE: &str = "LOCALAPPDATA";

/// The directory of the background service, if the platform and the
/// environment have a place for it.
pub fn runtime_dir() -> Option<PathBuf> {
    Platform::CURRENT.runtime_dir(std::env::var_os(RUNTIME_VARIABLE))
}

/// The directory for the logs, and on Windows for the lock of the background
/// service, if the platform keeps any.
pub fn state_dir() -> Option<PathBuf> {
    let platform = Platform::CURRENT;
    platform.state_dir(platform.state_variable().and_then(std::env::var_os))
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
    fn only_windows_keeps_logs_and_not_in_the_profile_that_travels() {
        assert_eq!(Platform::Windows.state_variable(), Some("LOCALAPPDATA"));
        assert_eq!(
            Platform::Windows.state_dir(Some("/local".into())),
            Some(PathBuf::from("/local").join(ID))
        );
        for named in [None, Some(OsString::from("local"))] {
            assert_eq!(Platform::Windows.state_dir(named), None);
        }
        for other in [Platform::Xdg, Platform::MacOs] {
            assert_eq!(other.state_variable(), None);
            assert_eq!(other.state_dir(Some("/local".into())), None);
        }
        assert_eq!(state_dir(), None);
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
    fn the_service_lives_in_the_runtime_directory_and_nowhere_else() {
        assert_eq!(
            Platform::Xdg.runtime_dir(Some("/run/user/1000".into())),
            Some(PathBuf::from("/run/user/1000").join(ID))
        );
        // No variable, or one that does not name a place: no directory.
        // There is no second place to try.
        for named in [None, Some(OsString::from("run")), Some(OsString::new())] {
            assert_eq!(Platform::Xdg.runtime_dir(named), None);
        }
        for other in [Platform::Windows, Platform::MacOs] {
            assert_eq!(other.runtime_dir(Some("/run/user/1000".into())), None);
        }
        // Here it is what the environment of the tests says.
        let named = std::env::var_os(RUNTIME_VARIABLE);
        assert_eq!(runtime_dir(), Platform::Xdg.runtime_dir(named));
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
