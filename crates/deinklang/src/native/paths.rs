//! How Windows writes the paths it has looked up. Compiled for the tests on
//! every system.

use std::path::PathBuf;

/// `path` without the mark that Windows puts in front of a path it has
/// looked up (`\\?\C:\...`), which no user has ever typed. Where the path
/// is too long to go without, or no drive is named, the mark stays.
pub fn plain(path: PathBuf) -> PathBuf {
    const LONGEST: usize = 259;
    let unmarked = path
        .to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':') && rest.len() <= LONGEST)
        .map(PathBuf::from);
    unmarked.unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_shown_the_way_users_write_it() {
        let shown = |path: &str| plain(path.into()).display().to_string();
        assert_eq!(shown(r"\\?\C:\Users\Anna\a.toml"), r"C:\Users\Anna\a.toml");
        let long = format!(r"\\?\C:\{}", "x".repeat(300));
        for path in [
            r"C:\a.toml",
            r"\\?\UNC\server\share\a.toml",
            r"\\server\share\a.toml",
            "/home/anna/a.toml",
            &long,
        ] {
            assert_eq!(shown(path), path);
        }
    }
}
