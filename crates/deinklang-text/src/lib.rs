//! Everything Deinklang says to its user, in every language it speaks, and
//! the choice of that language. Nothing here knows about a window: the
//! window, the command line and whatever shows text later all get it from
//! here.
//!
//! * [`Message`] is the table of texts. Every message has its wording in
//!   every language and names what it is filled in with, and the compiler
//!   checks both.
//! * [`Amount`] and its relatives write numbers and units the way a
//!   language writes them.
//! * [`Texts`] is what a program holds on to: it says messages and amounts
//!   in one language.
//! * [`Language::choose`] decides on the language from what the user
//!   wants, and [`locale`] asks the system what that is.

pub mod locale;
mod messages;
mod numbers;
pub mod proof;

use serde::{Deserialize, Serialize};

pub use messages::Message;
pub use numbers::{Amount, Column, OrList, Shown, Unit};

/// Declares the languages. This list is the one place a language is added
/// to: [`Language::ALL`] follows from it, and the compiler asks for the
/// rest (its wording of every message, its setting, its name in the list
/// of the window).
macro_rules! languages {
    ($($name:ident => $tag:literal),+ $(,)?) => {
        /// A language Deinklang speaks.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Language {
            $($name),+
        }

        impl Language {
            /// Every language there is.
            pub const ALL: [Self; [$($tag),+].len()] = [$(Self::$name),+];

            /// The language as a language tag.
            pub const fn tag(self) -> &'static str {
                match self {
                    $(Self::$name => $tag),+
                }
            }
        }
    };
}

languages! {
    En => "en",
    De => "de",
}

impl Language {
    /// What is spoken to a user about whom nothing is known, or who wants
    /// none of the languages there are.
    pub const FALLBACK: Self = Self::En;

    /// The language a tag names: "de", "de-AT" and "DE_de" are all German.
    /// Only the language counts, not the country or the script.
    pub fn of_tag(tag: &str) -> Option<Self> {
        let language = tag.split(['-', '_']).next().unwrap_or_default();
        Self::ALL
            .into_iter()
            .find(|known| language.eq_ignore_ascii_case(known.tag()))
    }

    /// The language for a user who wants the languages `wanted`, the most
    /// wanted first: the first of them there is, else [`Self::FALLBACK`].
    pub fn choose<Tag: AsRef<str>>(wanted: &[Tag]) -> Self {
        wanted
            .iter()
            .find_map(|tag| Self::of_tag(tag.as_ref()))
            .unwrap_or(Self::FALLBACK)
    }
}

/// The language setting, as it is stored with the configuration: "system",
/// "en" or "de".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preference {
    /// Whatever the system says its user wants.
    #[default]
    System,
    En,
    De,
}

impl Preference {
    /// Every setting there is: the system's choice first, then each
    /// language in the order of [`Language::ALL`].
    pub fn all() -> impl Iterator<Item = Self> {
        std::iter::once(Self::System).chain(Language::ALL.map(Self::from))
    }

    /// The language that was set, if one was.
    pub const fn language(self) -> Option<Language> {
        match self {
            Self::System => None,
            Self::En => Some(Language::En),
            Self::De => Some(Language::De),
        }
    }

    /// The language to speak with this setting on a system whose user
    /// wants the languages `wanted`, the most wanted first.
    pub fn resolve<Tag: AsRef<str>>(self, wanted: &[Tag]) -> Language {
        self.language().unwrap_or_else(|| Language::choose(wanted))
    }
}

impl From<Language> for Preference {
    /// The setting that asks for `language`.
    fn from(language: Language) -> Self {
        match language {
            Language::En => Self::En,
            Language::De => Self::De,
        }
    }
}

/// Says things in one language. Small enough to be copied around.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Texts {
    language: Language,
    /// Whether everything that is said gets the marks of [`proof`].
    proof: bool,
}

impl Texts {
    pub const fn new(language: Language) -> Self {
        Self {
            language,
            proof: false,
        }
    }

    /// For tests of an interface: speaks `language` and marks everything
    /// it says, so that text which did not come from here stands out. See
    /// [`proof`].
    pub const fn proof(language: Language) -> Self {
        Self {
            language,
            proof: true,
        }
    }

    pub const fn language(self) -> Language {
        self.language
    }

    /// The same, speaking `language`.
    pub const fn in_language(self, language: Language) -> Self {
        Self { language, ..self }
    }

    /// The message in words.
    pub fn say(self, message: Message<'_>) -> String {
        self.marked(message.text(self.language, self.proof))
    }

    /// A number with its unit.
    pub fn amount(self, amount: Amount) -> String {
        self.marked(amount.shown(self.language))
    }

    fn marked(self, text: String) -> String {
        if self.proof {
            format!("{}{text}{}", proof::OPEN, proof::CLOSE)
        } else {
            text
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_language_there_is_wins() {
        assert_eq!(Language::choose(&["de-DE", "en-US"]), Language::De);
        assert_eq!(Language::choose(&["en-GB", "de"]), Language::En);
        // Languages there are none of are passed over ...
        assert_eq!(Language::choose(&["fr-FR", "nds", "de-AT"]), Language::De);
        // ... and if nothing is left, or nothing was known, it is English.
        assert_eq!(Language::choose(&["fr", "it-CH"]), Language::En);
        assert_eq!(Language::choose::<&str>(&[]), Language::En);
        assert_eq!(Language::FALLBACK, Language::En);
    }

    #[test]
    fn a_tag_names_a_language_however_it_is_written() {
        for german in ["de", "DE", "de-DE", "de_AT", "De-Latn-CH", "de-1996"] {
            assert_eq!(Language::of_tag(german), Some(Language::De), "{german}");
        }
        for english in ["en", "en-US", "EN_gb"] {
            assert_eq!(Language::of_tag(english), Some(Language::En), "{english}");
        }
        // Not what merely starts like one, and not what is no tag at all.
        for other in ["den", "deu", "e", "", "-de", "C", "POSIX", "english"] {
            assert_eq!(Language::of_tag(other), None, "{other:?}");
        }
        // Every language is found by its own tag.
        for language in Language::ALL {
            assert_eq!(Language::of_tag(language.tag()), Some(language));
        }
    }

    #[test]
    fn a_language_that_was_set_wins_over_the_system() {
        let german_system = ["de-DE"];
        assert_eq!(Preference::System.resolve(&german_system), Language::De);
        assert_eq!(Preference::En.resolve(&german_system), Language::En);
        assert_eq!(Preference::De.resolve(&["en-US"]), Language::De);
        assert_eq!(Preference::System.resolve::<&str>(&[]), Language::En);

        assert_eq!(Preference::default(), Preference::System);
        assert_eq!(Preference::System.language(), None);
        // There is a setting for every language, in the same order, after
        // the one that leaves it to the system.
        let settings: Vec<Preference> = Preference::all().collect();
        assert_eq!(settings[0], Preference::System);
        let languages: Vec<Option<Language>> = settings[1..]
            .iter()
            .map(|setting| setting.language())
            .collect();
        assert_eq!(languages, Language::ALL.map(Some));
        assert_eq!(
            settings,
            [Preference::System, Preference::En, Preference::De]
        );
    }

    #[test]
    fn the_same_message_comes_out_in_the_language_asked_for() {
        let english = Texts::new(Language::En);
        assert_eq!(english.language(), Language::En);
        assert_eq!(english.say(Message::Cancel), "Cancel");
        let german = english.in_language(Language::De);
        assert_eq!(german.language(), Language::De);
        assert_eq!(german.say(Message::Cancel), "Abbrechen");

        let delay = Amount::delay(22.479);
        assert_eq!(english.amount(delay), "22.5\u{a0}ms");
        assert_eq!(german.amount(delay), "22,5\u{a0}ms");
        assert_eq!(
            english.say(Message::StatusActive { delay }),
            "Active · 22.5\u{a0}ms"
        );
        assert_eq!(
            german.say(Message::StatusActive { delay }),
            "Aktiv · 22,5\u{a0}ms"
        );
    }

    #[test]
    fn a_proof_marks_everything_it_says_and_stays_a_proof() {
        let texts = Texts::proof(Language::De);
        assert_eq!(texts.say(Message::Cancel), "⟦Abbrechen⟧");
        assert_eq!(texts.amount(Amount::delay(20.0)), "⟦20\u{a0}ms⟧");
        let english = texts.in_language(Language::En);
        assert_eq!(english.say(Message::Cancel), "⟦Cancel⟧");
        assert_ne!(english, Texts::new(Language::En));
    }

    #[test]
    fn a_proof_leaves_words_it_is_handed_outside_its_marks() {
        let texts = Texts::proof(Language::En);
        // Words from somewhere else are not said by the tables just
        // because a message carries them ...
        let smuggled = texts.say(Message::NotConnected { id: "Peak hold" });
        assert_eq!(smuggled, "⟦⟧Peak hold⟦ (not connected)⟧");
        assert_eq!(proof::stray(&smuggled), Some("Peak".to_owned()));
        // ... unless the tables said them as well.
        let name = texts.say(Message::Gate);
        let switch = texts.say(Message::StageSwitch { name: &name });
        assert_eq!(switch, "⟦⟧⟦Gate⟧⟦ stage⟧");
        assert_eq!(proof::stray(&switch), None);
        // Numbers are handed over as numbers and written here.
        let delay = Amount::delay(22.479);
        assert_eq!(
            texts.say(Message::StatusActive { delay }),
            "⟦Active · 22.5\u{a0}ms⟧"
        );
        // Without a proof nothing of this shows.
        let plain = Texts::new(Language::En);
        assert_eq!(
            plain.say(Message::NotConnected { id: "Peak hold" }),
            "Peak hold (not connected)"
        );
    }
}
