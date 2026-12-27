//! What other programs are told to call the virtual microphone.

use deinklang_engine::Names;
use deinklang_engine::identity::NAME;
use deinklang_text::{Message, Preference, Texts};

/// The names of the virtual microphone and of the stream that records for
/// it, in the language of the system, whatever language the window is set
/// to: they stand in the lists of other programs, which speak the system's
/// language. `wanted` are the languages the system says its user wants.
///
/// The microphone's identifier is the same in every language, and what goes
/// by it keeps its choice when the name changes: Chromium does, and
/// programs that ask the sound system for a device by its identifier.
/// Firefox, among others, goes by the name it shows, so there the
/// microphone has to be picked again after a change. That is one more
/// reason for the language of the system: it changes far less often than a
/// setting in the window.
pub fn in_the_language_of_the_system<Tag: AsRef<str>>(wanted: &[Tag]) -> Names {
    let texts = Texts::new(Preference::System.resolve(wanted));
    let microphone = texts.say(Message::VirtualMicrophone { program: NAME });
    let capture = texts.say(Message::CaptureStream {
        microphone: &microphone,
    });
    Names {
        microphone,
        capture,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_follow_the_system_and_fall_back_to_english() {
        let german = in_the_language_of_the_system(&["de_DE", "en"]);
        assert_eq!(german.microphone, "Deinklang Mikrofon");
        assert_eq!(german.capture, "Deinklang Mikrofon (Eingang)");
        for wanted in [&["en-GB"][..], &["fr"], &[]] {
            let english = in_the_language_of_the_system(wanted);
            assert_eq!(english.microphone, "Deinklang Microphone");
            assert_eq!(english.capture, "Deinklang Microphone (input)");
        }
    }
}
