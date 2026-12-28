//! Asking the system which languages its user wants.
//!
//! This is the one part of the texts that differs from platform to
//! platform. A platform answers with language tags, the most wanted first;
//! what to make of them is decided elsewhere
//! ([`crate::Language::choose`]), and the same everywhere.

use std::ffi::OsString;

/// A system that can be asked for its user's languages.
pub trait Locale {
    /// The languages the user wants, the most wanted first, as language
    /// tags such as "de-AT" or "en". Empty if the system does not say.
    fn languages(&self) -> Vec<String>;
}

/// Linux and the other Unix systems: the environment variables that
/// gettext goes by, and with it every translated program on such a system.
/// The function looks a variable up.
///
/// The locale for messages is the first of `LC_ALL`, `LC_MESSAGES` and
/// `LANG` that is set to something. `LANGUAGE` holds a list that goes
/// before it, unless that locale is "C" or "POSIX": those ask for programs
/// as they come, untranslated, and `LANGUAGE` does not overrule that. A "C"
/// or "POSIX" in the list ends it: gettext stops looking there, and what
/// stands behind it is not asked for.
pub struct Posix<Lookup>(pub Lookup);

impl<Lookup: Fn(&str) -> Option<OsString>> Locale for Posix<Lookup> {
    fn languages(&self) -> Vec<String> {
        // A variable that is set to nothing counts as not set.
        let value = |name: &str| {
            (self.0)(name)
                .filter(|value| !value.is_empty())
                .map(|value| value.to_string_lossy().into_owned())
        };
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(value);
        // Without a locale the system runs in "C".
        let Some(language) = locale.as_deref().and_then(tag) else {
            return Vec::new();
        };
        match value("LANGUAGE") {
            Some(list) => list
                .split(':')
                .take_while(|entry| !asks_for_no_translation(entry))
                .filter_map(tag)
                .collect(),
            None => vec![language],
        }
    }
}

/// The name of a locale without its character set and its modifier, which
/// say nothing about the language: "de_AT" for "de_AT.UTF-8@euro".
fn name(locale: &str) -> &str {
    locale.split(['.', '@']).next().unwrap_or_default()
}

/// Whether the locale is one of the two that stand for no language at all:
/// "C" and "POSIX", also as "C.UTF-8".
fn asks_for_no_translation(locale: &str) -> bool {
    matches!(name(locale), "C" | "POSIX")
}

/// The language tag for the name of a locale: "de_AT.UTF-8@euro" is
/// "de-AT". Nothing for "C" and "POSIX", and for anything else that does
/// not begin with a language.
fn tag(locale: &str) -> Option<String> {
    if asks_for_no_translation(locale) {
        return None;
    }
    let mut parts = name(locale).split(['_', '-']);
    let language = parts.next().filter(|language| {
        (2..=3).contains(&language.len()) && language.bytes().all(|b| b.is_ascii_alphabetic())
    })?;
    let mut tag = language.to_ascii_lowercase();
    if let Some(territory) = parts.next().filter(|territory| !territory.is_empty()) {
        tag.push('-');
        tag.push_str(&territory.to_ascii_uppercase());
    }
    Some(tag)
}

/// Windows: the languages the user has put in order in the settings, for
/// what the system and its programs show. The function asks for them and
/// answers as Windows does: each tag followed by a zero, and another zero
/// at the end; nothing if Windows does not say.
///
/// Not the environment: `LANG` and its kin are set there only by programs
/// from the world of Unix, and say nothing about Windows.
pub struct Windows<Ask>(pub Ask);

impl<Ask: Fn() -> Option<Vec<u16>>> Locale for Windows<Ask> {
    fn languages(&self) -> Vec<String> {
        let list = (self.0)().unwrap_or_default();
        list.split(|&unit| unit == 0)
            // What follows two zeros is not a part of the answer.
            .take_while(|tag| !tag.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }
}

/// What Windows answers when it is asked for the languages of the user.
#[cfg(windows)]
fn preferred_languages() -> Option<Vec<u16>> {
    use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    use windows::core::PWSTR;

    let mut count = 0;
    let mut length = 0;
    // SAFETY: Without a buffer Windows only says how long one has to be.
    unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut length) }
        .ok()?;
    let mut list = vec![0; length as usize];
    let buffer = Some(PWSTR(list.as_mut_ptr()));
    // SAFETY: The buffer is as long as `length` says. If the list has
    // grown since, Windows refuses and writes nothing.
    unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer, &mut length) }
        .ok()?;
    Some(list)
}

/// There is no Windows to ask here.
#[cfg(not(windows))]
fn preferred_languages() -> Option<Vec<u16>> {
    None
}

/// STAND-IN for macOS, to be replaced when Deinklang gets a window there:
/// nobody is asked, and the answer is "not known", which makes the program
/// speak its fallback language. macOS has the preferred languages of
/// `NSLocale` for the question; the environment says nothing reliable
/// there.
pub struct NotAskedYet;

impl Locale for NotAskedYet {
    fn languages(&self) -> Vec<String> {
        Vec::new()
    }
}

/// A system that wants the given languages: for tests.
pub struct Fixed(pub Vec<String>);

impl Fixed {
    pub fn new<Tag: Into<String>>(languages: impl IntoIterator<Item = Tag>) -> Self {
        Self(languages.into_iter().map(Into::into).collect())
    }
}

impl Locale for Fixed {
    fn languages(&self) -> Vec<String> {
        self.0.clone()
    }
}

/// The kinds of system that differ in how they are asked.
#[derive(Clone, Copy, Debug)]
enum Platform {
    Windows,
    MacOs,
    /// Linux and everything else that has the environment of a Unix.
    Posix,
}

impl Platform {
    const CURRENT: Self = if cfg!(target_os = "windows") {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::MacOs
    } else {
        Self::Posix
    };

    fn locale(self) -> Box<dyn Locale> {
        match self {
            Self::Windows => Box::new(Windows(preferred_languages)),
            Self::MacOs => Box::new(NotAskedYet),
            Self::Posix => Box::new(Posix(|name: &str| std::env::var_os(name))),
        }
    }
}

/// The system the program runs on.
pub fn system() -> Box<dyn Locale> {
    Platform::CURRENT.locale()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Language;

    /// What a system with these variables says.
    fn with(variables: &[(&str, &str)]) -> Vec<String> {
        Posix(|name: &str| {
            variables
                .iter()
                .find(|(variable, _)| *variable == name)
                .map(|(_, value)| OsString::from(value))
        })
        .languages()
    }

    #[test]
    fn a_locale_names_its_language_in_many_forms() {
        for (locale, expected) in [
            ("de_DE.UTF-8", "de-DE"),
            ("de_AT@euro", "de-AT"),
            ("de_CH.ISO-8859-1@euro", "de-CH"),
            ("de", "de"),
            ("en_US.utf8", "en-US"),
            ("sr_RS@latin", "sr-RS"),
            ("nds_DE", "nds-DE"),
            // Not how a locale is spelt, but what is meant is plain.
            ("DE_de", "de-DE"),
            ("de-DE", "de-DE"),
        ] {
            assert_eq!(tag(locale).as_deref(), Some(expected), "{locale}");
            assert_eq!(with(&[("LANG", locale)]), [expected], "{locale}");
        }
    }

    #[test]
    fn the_locales_that_ask_for_no_translation_name_no_language() {
        for locale in ["C", "POSIX", "C.UTF-8", "C.utf8", "POSIX.UTF-8"] {
            assert_eq!(tag(locale), None, "{locale}");
            assert_eq!(with(&[("LANG", locale)]), [""; 0], "{locale}");
            // And not the list either: it does not overrule them.
            let listed = with(&[("LANG", locale), ("LANGUAGE", "de:en")]);
            assert_eq!(listed, [""; 0], "{locale}");
        }
        // What is no locale at all is treated the same.
        for nonsense in ["", "d", "1234", "deutsch", "_DE", ".UTF-8", "d€"] {
            assert_eq!(tag(nonsense), None, "{nonsense:?}");
        }
        assert_eq!(with(&[("LANG", "deutsch"), ("LANGUAGE", "de")]), [""; 0]);
    }

    #[test]
    fn the_variables_are_asked_in_the_order_of_gettext() {
        let all = [
            ("LC_ALL", "de_DE.UTF-8"),
            ("LC_MESSAGES", "fr_FR.UTF-8"),
            ("LANG", "en_US.UTF-8"),
        ];
        assert_eq!(with(&all), ["de-DE"]);
        assert_eq!(with(&all[1..]), ["fr-FR"]);
        assert_eq!(with(&all[2..]), ["en-US"]);
        // Nothing set: the system does not say.
        assert_eq!(with(&[]), [""; 0]);
        // One that is set to nothing is passed over.
        assert_eq!(
            with(&[("LC_ALL", ""), ("LC_MESSAGES", ""), ("LANG", "de_AT")]),
            ["de-AT"]
        );
        // The other categories of a locale are not about messages.
        assert_eq!(
            with(&[("LC_NUMERIC", "de_DE.UTF-8"), ("LC_CTYPE", "de_DE.UTF-8")]),
            [""; 0]
        );
    }

    #[test]
    fn the_list_goes_before_the_locale() {
        let listed = with(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "de_AT:de:en_GB:en")]);
        assert_eq!(listed, ["de-AT", "de", "en-GB", "en"]);
        // Also before the variable that otherwise overrules everything.
        assert_eq!(
            with(&[("LC_ALL", "en_US.UTF-8"), ("LANGUAGE", "de")]),
            ["de"]
        );
        // Empty places in it and entries that name no language drop out.
        assert_eq!(
            with(&[
                ("LANG", "en_US.UTF-8"),
                ("LANGUAGE", ":de::deutsch:fr_FR.UTF-8:")
            ]),
            ["de", "fr-FR"]
        );
        // An empty list is no list.
        assert_eq!(with(&[("LANG", "de_DE"), ("LANGUAGE", "")]), ["de-DE"]);
        // The list alone does not make a locale.
        assert_eq!(with(&[("LANGUAGE", "de")]), [""; 0]);
    }

    #[test]
    fn the_list_ends_where_it_asks_for_no_translation() {
        // As gettext reads it: what stands behind "C" is not looked at.
        let listed = |list: &str| with(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", list)]);
        assert_eq!(listed("C:de"), [""; 0]);
        assert_eq!(listed("C.UTF-8:de"), [""; 0]);
        assert_eq!(listed("POSIX:de"), [""; 0]);
        assert_eq!(listed("fr:C:de"), ["fr"]);
        assert_eq!(listed("de:C:fr"), ["de"]);
        // So a German user who puts "C" first is spoken to in English.
        assert_eq!(Language::choose(&listed("C:de")), Language::En);
        assert_eq!(Language::choose(&listed("xx:C:de")), Language::En);
        assert_eq!(Language::choose(&listed("xx:de:C")), Language::De);
    }

    #[test]
    fn what_the_system_says_decides_the_language() {
        let chosen = |variables: &[(&str, &str)]| Language::choose(&with(variables));
        assert_eq!(chosen(&[("LANG", "de_DE.UTF-8")]), Language::De);
        assert_eq!(chosen(&[("LANG", "de_AT@euro")]), Language::De);
        assert_eq!(chosen(&[("LANG", "en_GB.UTF-8")]), Language::En);
        assert_eq!(chosen(&[("LANG", "C")]), Language::En);
        assert_eq!(chosen(&[("LANG", "POSIX")]), Language::En);
        assert_eq!(chosen(&[]), Language::En);
        // A language there is none of, with German as the second choice.
        assert_eq!(
            chosen(&[("LANG", "fr_FR.UTF-8"), ("LANGUAGE", "fr:de:en")]),
            Language::De
        );
        assert_eq!(chosen(&[("LANG", "fr_FR.UTF-8")]), Language::En);
        // English set for messages on an otherwise German system.
        assert_eq!(
            chosen(&[("LANG", "de_DE.UTF-8"), ("LC_MESSAGES", "en_US.UTF-8")]),
            Language::En
        );
    }

    #[test]
    fn names_that_are_not_text_do_not_stop_the_program() {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let odd = Posix(|_: &str| Some(OsString::from_vec(b"de_DE.\xff".to_vec())));
            assert_eq!(odd.languages(), ["de-DE"]);
        }
    }

    /// What Windows answers with this list.
    fn windows(list: &str) -> Vec<String> {
        Windows(|| Some(list.encode_utf16().collect())).languages()
    }

    #[test]
    fn windows_answers_with_a_list_in_the_order_of_the_user() {
        assert_eq!(windows("de-DE\0en-US\0\0"), ["de-DE", "en-US"]);
        assert_eq!(windows("en-GB\0\0"), ["en-GB"]);
        // Nothing, or what stands behind the end, is no language.
        for list in ["", "\0", "\0\0"] {
            assert_eq!(windows(list), [""; 0], "{list:?}");
        }
        assert_eq!(windows("de-AT\0\0left over\0"), ["de-AT"]);
        // A list without its end is still a list.
        assert_eq!(windows("de-AT\0en"), ["de-AT", "en"]);
        assert_eq!(Windows(|| None).languages(), [""; 0]);

        assert_eq!(Language::choose(&windows("de-CH\0fr-CH\0\0")), Language::De);
        assert_eq!(Language::choose(&windows("fr-CH\0de-CH\0\0")), Language::De);
        assert_eq!(Language::choose(&windows("fr-FR\0\0")), Language::En);
    }

    #[test]
    fn a_windows_that_can_be_asked_names_a_language() {
        let languages = Platform::Windows.locale().languages();
        // Every installation has at least the one it was set up in.
        assert_eq!(languages.is_empty(), cfg!(not(windows)), "{languages:?}");
        let fits = |c: char| c.is_ascii_alphanumeric() || c == '-';
        let well_formed = |tag: &String| tag.len() >= 2 && tag.chars().all(fits);
        let and_known = [languages, windows("de-DE\0\0")].concat();
        assert!(and_known.iter().all(well_formed), "{and_known:?}");
    }

    #[test]
    fn macos_is_not_asked_yet() {
        assert_eq!(NotAskedYet.languages(), [""; 0]);
        assert_eq!(Platform::MacOs.locale().languages(), [""; 0]);
        assert_eq!(Language::choose(&NotAskedYet.languages()), Language::En);
    }

    #[test]
    fn a_fixed_system_says_what_it_was_given() {
        assert_eq!(Fixed::new(["de-DE", "en"]).languages(), ["de-DE", "en"]);
        assert_eq!(Fixed::new([""; 0]).languages(), [""; 0]);
    }

    #[test]
    fn this_system_is_asked_through_its_environment() {
        let environment = Posix(|name: &str| std::env::var_os(name));
        assert_eq!(
            Platform::Posix.locale().languages(),
            environment.languages()
        );
        #[cfg(target_os = "linux")]
        assert_eq!(system().languages(), environment.languages());
    }
}
