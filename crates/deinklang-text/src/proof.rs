//! Telling text that came from the message tables from text that did not.
//!
//! A [`crate::Texts`] made with [`crate::Texts::proof`] puts everything it
//! says between two marks. A test that shows an interface with it and
//! collects what is on display can then look at what is left outside the
//! marks. A word or a number there was written into the interface code
//! itself: it has no translation, or is not written the way the language
//! writes numbers.
//!
//! Words a message is filled in with stand outside the marks as well: a
//! message that carries a text has not said it. If the tables did say it,
//! it brings marks of its own. If it is a name from outside (of a
//! microphone, a file, what the operating system said), the test knows it
//! and takes it out by its value before it looks.

/// Where something said by a proof begins.
pub const OPEN: char = '\u{27E6}';
/// Where it ends.
pub const CLOSE: char = '\u{27E7}';

/// What of `text` is outside the marks.
pub fn outside(text: &str) -> String {
    let mut marked = false;
    let mut left = String::new();
    for character in text.chars() {
        match character {
            OPEN => marked = true,
            CLOSE => marked = false,
            _ if !marked => left.push(character),
            _ => {}
        }
    }
    left
}

/// The first word or number of `text` that is outside the marks, if there
/// is one. Punctuation, spaces and symbols may be anywhere: they are the
/// same in every language.
pub fn stray(text: &str) -> Option<String> {
    stray_besides(text, &[""; 0])
}

/// Like [`stray`], for a text that is known to carry the given names from
/// outside: of a microphone, of a file, what the operating system said.
/// They are the same in every language and are not counted, wherever they
/// stand outside the marks.
pub fn stray_besides<Name: AsRef<str>>(text: &str, names: &[Name]) -> Option<String> {
    let mut outside = outside(text);
    // The longest first: one name may be a part of another.
    let mut names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    for name in names.into_iter().filter(|name| !name.is_empty()) {
        outside = outside.replace(name, "");
    }
    outside
        .split(|character: char| !character.is_alphanumeric())
        .find(|word| !word.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_between_the_marks_is_taken_out() {
        assert_eq!(outside("⟦Levels⟧"), "");
        assert_eq!(outside("⟦Compressor⟧ ⟦Threshold⟧"), " ");
        assert_eq!(
            outside("before ⟦in⟧ between ⟦in⟧ after"),
            "before  between  after"
        );
        assert_eq!(outside("⟦⟧Peak hold⟦ (not connected)⟧"), "Peak hold");
        assert_eq!(outside("nothing marked"), "nothing marked");
        // A mark too many at the end hides nothing that follows it.
        assert_eq!(outside("⟦a⟧⟧ b"), " b");
    }

    #[test]
    fn a_word_or_a_number_outside_the_marks_is_found() {
        assert_eq!(stray("⟦Aktiv⟧ · ⟦22,5\u{a0}ms⟧"), None);
        assert_eq!(stray("› – … ⟦aus⟧"), None);
        assert_eq!(stray(""), None);
        assert_eq!(stray("⟦Aktiv⟧ · 22.5 ms"), Some("22".to_owned()));
        assert_eq!(stray("Levels"), Some("Levels".to_owned()));
        // Letters of any alphabet count.
        assert_eq!(stray("⟦Stufe⟧ – Größe"), Some("Größe".to_owned()));
    }

    #[test]
    fn names_from_outside_are_not_counted() {
        let hint = "⟦Select “⟧Deinklang Mikrofon⟦” as the microphone⟧";
        assert_eq!(stray(hint), Some("Deinklang".to_owned()));
        assert_eq!(stray_besides(hint, &["Deinklang Mikrofon"]), None);
        // A name that is a part of another does not leave the rest of it.
        assert_eq!(
            stray_besides(hint, &["Deinklang", "Deinklang Mikrofon"]),
            None
        );
        assert_eq!(
            stray_besides(hint, &["Deinklang"]),
            Some("Mikrofon".to_owned())
        );
        // Only the name itself is excused, and a name that is empty is none.
        let failed = "⟦No sound: ⟧connection refused";
        assert_eq!(stray_besides(failed, &["connection refused"]), None);
        assert_eq!(
            stray_besides(failed, &["connection", ""]),
            Some("refused".to_owned())
        );
        // What stands between the marks is not touched by a name.
        assert_eq!(
            stray_besides("⟦refused⟧ twice", &["refused"]),
            Some("twice".to_owned())
        );
    }
}
