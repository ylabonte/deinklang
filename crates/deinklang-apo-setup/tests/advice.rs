//! The window and the setup both say what to do about an installation that is
//! not whole. Whoever reads both must not be told two things: `uninstall`
//! costs an earlier installation that `install` would bring back.

use deinklang_apo_setup::text;
use deinklang_text::{Language, Message, Texts};

/// The first command that `text` names, if it is one of these two.
fn advised(text: &str) -> Option<&str> {
    let mut words = text.split(|c: char| !c.is_ascii_alphabetic());
    words.find(|word| ["install", "uninstall"].contains(word))
}

#[test]
fn the_window_and_the_setup_give_the_same_advice() {
    // Interrupted, with an earlier installation that is kept and without.
    for older_kept in [false, true] {
        let way_on = text::finish(older_kept);
        for said in [
            text::unfinished(older_kept),
            text::still_unfinished(older_kept),
            text::undo_incomplete(way_on),
            // Without an earlier one there is nothing for `install` to bring back.
            text::still_held(true),
            text::sound_pauses(true, way_on),
            text::sound_pauses(false, way_on),
        ] {
            assert_eq!(advised(&said), Some("install"), "{said}");
            // And what the other one does.
            assert!(said.contains("`uninstall`"), "{said}");
        }
    }
    let (name, setup) = ("Deinklang", "deinklang-apo-setup");
    for language in Language::ALL {
        for message in [
            Message::ProcessorIncomplete { name, setup },
            Message::ProcessorHalfReplaced { name, setup },
            Message::ProcessorOutdated { name, setup },
            Message::ProcessorNotRunning { name, setup },
            Message::ProcessorSwitchedOff { setup },
        ] {
            let said = Texts::new(language).say(message);
            assert_eq!(advised(&said), Some("install"), "{said}");
            assert!(!said.contains("uninstall"), "{said}");
        }
        // The setup puts nothing in the place of a newer one.
        let newer = Texts::new(language).say(Message::ProcessorNewer { name, setup });
        assert_eq!(advised(&newer), Some("uninstall"), "{newer}");
        let silent = Texts::new(language).say(Message::ProcessorSoundOff { setup });
        assert!(silent.contains("start-audio"), "{silent}");
    }
    assert_eq!(advised(&text::still_held(false)), Some("uninstall"));
    assert!(text::AUDIO_NOT_STARTED.contains("start-audio"));
}
