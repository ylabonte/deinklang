//! `docs/windows-trial.md` is followed by somebody who has nothing else to
//! go by, on a machine nobody has tried. So the commands in it have to be
//! ones the setup understands, and what it says the setup prints has to be
//! what the setup prints.

use deinklang_apo_setup::args::{self, Command};
use deinklang_apo_setup::install::OtherSlots;
use deinklang_apo_setup::plan::Slot;
use deinklang_apo_setup::selftest::{Earlier, ModeResult, StreamMode, Verdict, table};
use deinklang_apo_setup::{names, text};
use deinklang_service::attach::Outcome;
use deinklang_windows::Mode;
use deinklang_windows::identity::{BLOCK_FILE, DIRECTORY, library_name};

const SHEET: &str = include_str!("../../../docs/windows-trial.md");

/// The commands of the sheet: the lines that start the setup.
fn commands() -> Vec<Command> {
    SHEET
        .lines()
        .filter_map(|line| line.strip_prefix(r".\deinklang-apo-setup "))
        .map(|line| {
            args::parse(line.split_whitespace().map(str::to_owned))
                .unwrap_or_else(|reason| panic!("{line}: {reason}"))
                .command
        })
        .collect()
}

/// Text with every line break and run of spaces as one space, since the
/// sheet breaks its lines where it likes.
fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn the_setup_understands_every_command_of_the_sheet() {
    let commands = commands();
    for wanted in [
        Command::List,
        Command::Status,
        Command::SelfTest,
        Command::Uninstall,
        Command::StartAudio,
    ] {
        assert!(commands.contains(&wanted), "{wanted:?}");
    }
    for wanted in [Mode::Probe, Mode::Bypass, Mode::Chain] {
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, Command::Mode { mode, .. } if *mode == wanted)),
            "{}",
            wanted.name()
        );
    }
}

#[test]
fn the_sheet_sets_the_switch_only_after_it_has_said_what_it_costs() {
    let switches: Vec<bool> = commands()
        .iter()
        .filter_map(|command| match command {
            Command::Install { allow_unsigned, .. } => Some(*allow_unsigned),
            _ => None,
        })
        .collect();
    assert_eq!(switches, [false, true, true]);
    let price = SHEET.find("**What it costs:**").unwrap();
    assert!(price < SHEET.find("--allow-unsigned").unwrap());
}

#[test]
fn the_sheet_quotes_the_self_test_as_it_is_printed() {
    let ran = StreamMode::ALL.map(|mode| ModeResult {
        mode,
        verdict: Verdict::Ran,
    });
    let printed = SHEET.replace("\r\n", "\n");
    assert!(printed.contains(&table(&ran).join("\n")));

    let sheet = flat(SHEET);
    for verdict in [
        Verdict::DidNotRun,
        Verdict::NoAudio,
        Verdict::Busy,
        Verdict::NotOffered,
        Verdict::Unavailable(String::new()),
        Verdict::Refused(String::new()),
    ] {
        let lines = table(&[ModeResult {
            mode: StreamMode::Default,
            verdict,
        }]);
        let line = flat(&lines[0]);
        let said = line.strip_prefix("default ").unwrap().trim_end_matches(':');
        assert!(sheet.contains(said), "{said}");
    }
    for slot in Slot::ALL {
        assert!(sheet.contains(slot.title()), "{}", slot.title());
    }
}

#[test]
fn the_sheet_names_what_the_setup_names() {
    let sheet = flat(SHEET);
    // The sheet cannot know the build, which is a number in the name.
    let library = library_name(0).replace(&"0".repeat(16), "…");
    for named in [
        names::SWITCH.to_owned(),
        names::class_key(),
        names::apo_key(),
        format!(r"%ProgramFiles%\{DIRECTORY}\{library}"),
        format!(r"%ProgramData%\{DIRECTORY}\{BLOCK_FILE}"),
    ] {
        assert!(sheet.contains(&named), "{named}");
    }
    for (quoted, said) in [
        (
            "Not enough audio arrived from the microphone",
            text::UNTESTABLE,
        ),
        (
            "An ordinary recording opened before the installation and does not open",
            &text::unclear(false, true, false),
        ),
        (
            "Audio enhancements are switched off for this microphone",
            text::ENHANCEMENTS_OFF,
        ),
        (
            "Audio enhancements are switched off for this microphone",
            text::ENHANCEMENTS_OFF_BUT_RUNS,
        ),
        (
            "With the effect in this slot an ordinary recording does not open",
            &text::refused(""),
        ),
        (
            "The effect runs in this slot, but a recording of the kind",
            &text::locked_out("raw", Earlier::Opened, ""),
        ),
        (
            "Nothing was changed yet, and recordings of the kind",
            &text::shut_from_the_start(&[StreamMode::Raw], false),
        ),
        (
            "Recordings of the kind \"raw\" do not open on this microphone, and did not before \
             this installation either",
            &text::kept_though_shut(&[StreamMode::Raw], OtherSlots::Untried),
        ),
        (
            "Recordings of the kind \"raw\" did not open when this installation was tested",
            &text::was_shut_before(&[StreamMode::Raw]),
        ),
        (
            "Recordings of the kind \"raw\" opened before the first change",
            &text::maybe_locked_out(&[StreamMode::Raw]),
        ),
        (
            "The microphone does not offer recordings of the kind \"raw\" with the effect in this \
             slot",
            &text::not_offered_now(&[StreamMode::Raw]),
        ),
        (
            "The test told nothing certain of recordings of the kind \"raw\"",
            &text::not_told(&[StreamMode::Raw]),
        ),
        (
            "Recordings of the kind \"raw\" and \"communications+raw\" go past the effect",
            &text::goes_past(&[StreamMode::Raw, StreamMode::CommunicationsRaw]),
        ),
        (
            "Another program was recording from the microphone during the test",
            &text::was_busy(&[StreamMode::Raw]),
        ),
        (
            "It was not tried first which kinds of recording open without the new effect",
            text::NOT_MEASURED,
        ),
        (
            "The audio engine ran the effect, but in no slot that leaves every kind of recording \
             working",
            text::ONLY_LOCKS_OUT,
        ),
        (
            "The audio engine did not run the effect in any slot.",
            text::NO_SLOT_RUNS,
        ),
        (
            "The library of another build stays for now",
            &text::other_file_stays("library", &std::io::Error::other("")),
        ),
        (
            "Deinklang is not installed any more, neither the new build nor the one before.",
            text::NONE_LEFT,
        ),
        (
            "It is in place again, but the test did not see it run",
            &text::back_not_run(true),
        ),
        (
            "It is in place again, but an ordinary recording does not open now",
            text::BACK_UNCLEAR,
        ),
        ("Whether it works could not be told", text::BACK_UNTESTED),
        (
            "The mode and the settings that the effect had before could not be put back",
            &text::settings_not_put_back(&std::io::Error::other("")),
        ),
        (
            "The effect that was there before could not be put back",
            text::NOT_PUT_BACK,
        ),
        (
            "Not everything could be put back",
            &text::undo_incomplete(false),
        ),
        (
            "Another setup of Deinklang is at work",
            text::ALREADY_WORKING,
        ),
        (
            "An installation or a removal of Deinklang did not finish",
            &text::unfinished(false),
        ),
        (
            "The installation that was there before is kept",
            text::OLDER_KEPT,
        ),
        (
            "Nothing is known that would have to be put back",
            text::NOTHING_OPEN,
        ),
        (
            "Whether anything has to be put back cannot be told",
            text::OPEN_UNKNOWN,
        ),
        (
            "The setup ended before it was done",
            text::came_to(Outcome::Stopped),
        ),
        (
            "Deinklang is installed already",
            text::came_to(Outcome::AlreadyThere),
        ),
        ("Press Enter to close this window.", text::PRESS_ENTER),
    ] {
        let quoted = format!("`{quoted}`");
        assert!(sheet.contains(&quoted), "{quoted}");
        assert!(said.starts_with(quoted.trim_matches('`')), "{said}");
    }
    let way_out = "net start audiosrv";
    assert!(sheet.contains(way_out) && text::AUDIO_NOT_STARTED.contains(way_out));
    let by_hand = "`install --replace --slot";
    assert!(sheet.contains(by_hand) && text::ANOTHER_SLOT_BY_HAND.contains(by_hand));
}
