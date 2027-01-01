//! What `list` and `status` print.

use std::io;
use std::time::Duration;

use deinklang_dsp::util::lin_to_db;
use deinklang_service::attach::Outcome;
use deinklang_windows::block::{Counter, Levels, SERVICE_PATIENCE_S};
use deinklang_windows::{Block, Control, Mode, State, Status};

use crate::args::Command;
use crate::endpoint::{Endpoint, FxState, Presence};
use crate::journal::{self, Journal};
use crate::names;
use crate::plan::Slot;
use crate::registry::Registry;
use crate::selftest::{self, Judgement, ModeResult};
use crate::shared_block::Installation;
use crate::text;

/// The microphones, numbered the way `install --endpoint` counts them, and how to
/// say that for the first one it would take.
pub fn list(registry: &dyn Registry, endpoints: &[Endpoint]) -> io::Result<Vec<String>> {
    if endpoints.is_empty() {
        return Ok(vec!["Windows knows no microphone.".to_owned()]);
    }
    let mut lines = Vec::new();
    for (index, endpoint) in endpoints.iter().enumerate() {
        lines.push(format!(
            "{}. {} ({})",
            index + 1,
            endpoint.name,
            endpoint.presence.label()
        ));
        lines.push(format!("   {}", endpoint.guid()));
        for line in FxState::read(registry, endpoint.guid())?.describe() {
            lines.push(format!("   {line}"));
        }
    }
    let usable = |endpoint: &Endpoint| endpoint.presence == Presence::Active;
    if let Some(index) = endpoints.iter().position(usable) {
        lines.push(text::by_number(index + 1, &endpoints[index].name));
    }
    Ok(lines)
}

/// What to tell about a microphone whose effects are switched off, if they
/// are. `runs` is whether Deinklang's was seen to run all the same; if not,
/// this may be why, which neither `status` nor a self-test says by itself.
pub fn enhancements_note(
    registry: &dyn Registry,
    guid: &str,
    runs: bool,
) -> io::Result<Option<&'static str>> {
    Ok(FxState::read(registry, guid)?
        .effects_disabled()
        .then_some(if runs {
            text::ENHANCEMENTS_OFF_BUT_RUNS
        } else {
            text::ENHANCEMENTS_OFF
        }))
}

/// What `selftest` says after its table: what it means that the microphone's
/// effects are switched off, if they are, and what to do if recordings do
/// not open or an ordinary one tells nothing.
pub fn after_self_test(
    registry: &dyn Registry,
    guid: &str,
    results: &[ModeResult],
) -> io::Result<Vec<&'static str>> {
    let note = enhancements_note(registry, guid, selftest::loaded(results))?;
    let refused = selftest::refusal(results).map(|_| text::KEEPS_SHUT);
    let not_known = match selftest::judge(results) {
        Judgement::Unclear => Some(text::MAY_KEEP_SHUT),
        Judgement::Untestable => Some(text::TOO_LITTLE_HEARD),
        Judgement::Loaded | Judgement::LocksOut | Judgement::NotLoaded => None,
    };
    Ok([note, refused, not_known].into_iter().flatten().collect())
}

/// What the terminal a command was given in says once the setup with
/// administrator rights came to `outcome`. `before` and `now` are what
/// loading the backup came to before and after.
pub fn in_the_first_terminal(
    command: &Command,
    outcome: Outcome,
    before: &io::Result<Option<Journal>>,
    now: &io::Result<Option<Journal>>,
) -> Vec<String> {
    let none_left = matches!(command, Command::Install { .. }) && journal::none_left(before, now);
    // Who wants everything gone is not sent to `install`, even if the
    // removal ended before it could note that down.
    let way_on = if *command == Command::Uninstall {
        text::PUT_BACK
    } else {
        text::finish(matches!(now, Ok(Some(journal)) if journal.backup.keeps_older()))
    };
    text::in_the_first_terminal(outcome, Installation::of(now), way_on, none_left).collect()
}

/// The time between the two readings of the block.
const MOMENT: Duration = Duration::from_millis(300);

/// For how many seconds the service's beat is waited for. It takes about one,
/// and a quarter more behind a locked screen; a busy computer can be late.
const BEAT_WAIT_S: u32 = 2;

/// The shared block, read twice a moment apart.
#[derive(Clone, Copy, Debug)]
pub struct BlockReport {
    /// What the tools last asked for; none if the settings are not whole.
    pub control: Option<Control>,
    pub earlier: Status,
    pub now: Status,
    /// Read without starting them afresh: somebody else may be showing
    /// them.
    pub levels: Levels,
    /// Whether the service's beat moved while the block was looked at. Only
    /// where the original is asked for was it looked at for long enough that
    /// a "no" means something ([`BlockReport::read`]).
    pub service: bool,
}

impl BlockReport {
    /// Reads the block, with `wait` to let time pass.
    pub fn read(block: &Block, mut wait: impl FnMut(Duration)) -> Self {
        let beat = block.service_beat();
        let earlier = block.status();
        wait(MOMENT);
        let mut report = Self {
            control: block.read_control().map(|(_, control)| control),
            earlier,
            now: block.status(),
            levels: block.peek_levels(),
            service: block.service_beat() != beat,
        };
        // The wish counts only while the beat moves, and that may take longer
        // than a moment. Nothing else here is worth the wait.
        let mut waited = MOMENT;
        while report.wants_original()
            && !report.service
            && waited < Duration::from_secs(BEAT_WAIT_S.into())
        {
            wait(MOMENT);
            waited += MOMENT;
            report.service = block.service_beat() != beat;
        }
        report
    }

    /// Whether the original is asked for where that means something.
    fn wants_original(&self) -> bool {
        self.control
            .is_some_and(|control| control.mode == Mode::Chain && control.original)
    }
}

impl BlockReport {
    /// How many blocks of audio the effect processed between the two.
    fn calls(&self) -> u32 {
        self.now.calls_since(&self.earlier)
    }
}

/// Everything `status` shows that is not in the registry.
pub struct Snapshot<'a> {
    /// The backup of the installation; an error is the reason it cannot be
    /// read.
    pub backup: Result<Option<&'a Journal>, String>,
    /// The build of the effect this program carries, if it does.
    pub carried: Option<u64>,
    /// Whether the library is where its registration says.
    pub library_present: bool,
    /// The shared block; an error says why it cannot be used and what helps
    /// ([`crate::shared_block::explained`]).
    pub block: Result<BlockReport, String>,
}

pub fn status(registry: &dyn Registry, snapshot: &Snapshot) -> io::Result<Vec<String>> {
    let mut lines = Vec::new();

    match &snapshot.backup {
        Ok(Some(journal)) => {
            let backup = &journal.backup;
            lines.push(match &backup.slot {
                Some(slot) => {
                    // A slot this program does not know is shown as it is.
                    let known = Slot::from_name(slot).map(Slot::title);
                    format!(
                        "Installed on {}: {}.",
                        backup.endpoint_name,
                        known.unwrap_or(slot)
                    )
                }
                None if backup.removed => text::kept_for_the_formats(&backup.kept_for()),
                None => format!(
                    "NOT properly installed on {}. {}",
                    backup.endpoint_name,
                    text::unfinished(backup.keeps_older())
                ),
            });
            if journal.recovered {
                lines.push(format!("  {}", text::BACKUP_RECOVERED));
            }
            // Of one that was removed there is no build any more.
            if let Some(build) = backup.build.as_ref().filter(|_| !backup.removed) {
                let same = snapshot.carried.map(|build| format!("{build:016x}"));
                lines.push(format!(
                    "  Build of the effect: {build}{}",
                    match same {
                        Some(carried) if carried == *build => ", the one inside this program",
                        Some(_) => ", NOT the one inside this program (`install` replaces it)",
                        None => "",
                    }
                ));
            }
            let guid = backup.endpoint_guid();
            for line in FxState::read(registry, guid)?.describe() {
                lines.push(format!("  {line}"));
            }
            let runs = matches!(&snapshot.block, Ok(report) if report.calls() > 0);
            // Where nothing is installed, that is no reason for anything.
            let note = enhancements_note(registry, guid, runs)?.filter(|_| !backup.removed);
            lines.extend(note.map(|note| format!("  {note}")));
        }
        Ok(None) => lines.push("Not installed (there is no backup).".to_owned()),
        Err(reason) => lines.push(format!("The backup cannot be read: {reason}")),
    }

    let library = registry
        .get(&names::server_key(), "")?
        .and_then(|value| value.as_string());
    lines.push(match library {
        Some(path) => format!(
            "COM class: registered, {path} ({})",
            if snapshot.library_present {
                "the file is there"
            } else {
                "THE FILE IS MISSING"
            }
        ),
        None => "COM class: not registered".to_owned(),
    });
    lines.push(format!(
        "Audio processing object: {}",
        if registry.key_exists(&names::apo_key())? {
            "registered"
        } else {
            "not registered"
        }
    ));
    let switch = registry.get(names::AUDIO, names::SWITCH)?;
    lines.push(format!(
        "{}: {}",
        names::SWITCH,
        match switch.as_ref().map(|value| value.as_dword()) {
            None => "not set (Windows may refuse unsigned effects)".to_owned(),
            Some(Some(1)) => "1 (unsigned effects can load)".to_owned(),
            Some(Some(other)) => format!("{other} (Windows may refuse unsigned effects)"),
            Some(None) => "set to something that is not a number".to_owned(),
        }
    ));

    match &snapshot.block {
        Ok(report) => block(report, &mut lines),
        Err(reason) => lines.push(format!("Shared block: {reason}")),
    }
    Ok(lines)
}

/// Said of a block that is in order but for its settings.
const NOT_WHOLE: &str = "\
THE SETTINGS IN IT ARE NOT WHOLE. A recording that begins now gets the \
microphone unprocessed; one that is running keeps the settings it has. \
`deinklang-apo-setup mode chain` writes new ones: the default settings, or \
those of a file with `--config FILE`.";

fn block(report: &BlockReport, lines: &mut Vec<String>) {
    let BlockReport {
        control,
        earlier,
        now,
        levels,
        service,
    } = report;
    lines.push(match control {
        Some(control) => format!("Shared block: mode {}", control.mode.name()),
        None => format!("Shared block: {NOT_WHOLE}"),
    });
    // The effect says "the voice chain" then too, because that runs on. No
    // stream says whether it follows the wish, so this says what that goes by.
    if report.wants_original() {
        lines.push(if *service {
            "  The original is asked for, and the program that looks after the settings is \
             running: a stream with the voice chain lets the first channel through as it came, \
             on every channel, from about a second after its beginning."
                .to_owned()
        } else {
            format!(
                "  The original is asked for, but the program that looks after the settings gave \
                 no sign of life for {BEAT_WAIT_S} seconds. After {SERVICE_PATIENCE_S} without \
                 one the wish does not count, and a stream with the voice chain is processed."
            )
        });
    }

    if report.calls() == 0 {
        lines.push(
            "  The effect is not processing audio right now: no program is recording from the \
             microphone, or Windows did not load the effect (`selftest` tells which)."
                .to_owned(),
        );
    } else {
        let doing = match now.state {
            State::Idle => "starting".to_owned(),
            State::Bypassed => "bypassed, the signal passes untouched".to_owned(),
            State::Probe => "probe mode, 12 dB quieter".to_owned(),
            State::Chain => "the voice chain".to_owned(),
            State::WrongRate => format!(
                "NOT the voice chain, because the microphone runs at {} Hz, which the chain \
                 does not work at; the signal passes untouched (set the microphone to one of \
                 {} Hz in its Windows properties)",
                now.rate,
                deinklang_dsp::chain::sample_rate_list()
            ),
            State::Faulted => {
                "after a failure in the processing, the signal passes untouched".to_owned()
            }
        };
        lines.push(format!(
            "  The effect is processing audio right now: {doing}"
        ));
        let running: Vec<_> = now.running_since(earlier).collect();
        if running.len() > 1 {
            // The line above is about one of them.
            let failed = |state| running.iter().filter(|entry| entry.state == state).count();
            lines.push(format!(
                "  Streams at this moment: {}, of which {} after a failure and {} at a rate the \
                 chain does not work at",
                running.len(),
                failed(State::Faulted),
                failed(State::WrongRate),
            ));
        }
        lines.push(format!(
            "  Highest levels since the recording began: input peak {:.1} dBFS, output peak {:.1} dBFS; reduction by gate {:.1}, \
             compressor {:.1}, de-esser {:.1}, limiter {:.1} dB; gain by leveller {:.1} dB",
            lin_to_db(levels.input_peak),
            lin_to_db(levels.output_peak),
            levels.gate_db,
            levels.compressor_db,
            levels.deesser_db,
            levels.limiter_db,
            levels.leveller_db,
        ));
        // Not a highest level: the chain only keeps the latest.
        lines.push(format!(
            "  Probability that somebody is speaking at this moment: {:.0} %",
            100.0 * levels.voice
        ));
    }

    if now.counter(Counter::Locked) == 0 {
        lines.push("  No stream has been started since the block was created.".to_owned());
    } else {
        let last = &now.last_stream;
        lines.push(format!(
            "  Last stream: {} Hz, {} channel(s), up to {} frames a block, in process {}",
            last.rate, last.channels, last.max_frames, last.process
        ));
    }
    lines.push(format!(
        "  Counted: {} object(s) created ({} of them as part of the audio engine's own), {} \
         initialised, {} stream(s) started and {} ended, {} blocks and {} frames processed, {} \
         format(s) refused, {} failure(s)",
        now.counter(Counter::Created),
        now.counter(Counter::Aggregated),
        now.counter(Counter::Initialized),
        now.counter(Counter::Locked),
        now.counter(Counter::Unlocked),
        now.counter(Counter::Calls),
        now.counter(Counter::Frames),
        now.counter(Counter::Rejected),
        now.counter(Counter::Faults),
    ));
    if now.error != 0 {
        lines.push(format!("  Last error: 0x{:08X}", now.error));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args;
    use crate::endpoint::select;
    use crate::endpoint::tests::{GUID, endpoint};
    use crate::install::Request;
    use crate::install::tests::{FakeSystem, bare_machine, installed, microphone, request};
    use crate::journal::Format;
    use crate::journal::tests::Scratch;
    use crate::names::pid;
    use crate::registry::Value;
    use crate::registry::memory::MemoryRegistry;
    use crate::selftest::tests::{no_library, results};
    use crate::selftest::{StreamMode, Verdict, not_opened};
    use deinklang_dsp::{Meters, Settings};
    use deinklang_windows::Instance;
    use deinklang_windows::instance::Stream;

    #[test]
    fn after_a_self_test_nothing_contradicts_its_table() {
        let effects = names::fx_key(GUID);
        let on = MemoryRegistry::default().with(&effects, &[]);
        let off =
            MemoryRegistry::default().with(&effects, &[(names::DISABLE_EFFECTS, Value::dword(1))]);
        let with = |mode: usize, verdict: Verdict| {
            let mut results = results(&StreamMode::ALL);
            results[mode].verdict = verdict;
            results
        };
        let unclear = || not_opened(0x8000_4005, "Unspecified error".to_owned());
        let gone = || not_opened(0x8889_0004, "it is gone".to_owned());
        for (results, runs, advice) in [
            (results(&StreamMode::ALL), true, None),
            (results(&[]), false, None),
            (with(1, no_library()), true, Some(text::KEEPS_SHUT)),
            (with(0, no_library()), true, Some(text::KEEPS_SHUT)),
            (with(0, unclear()), true, Some(text::MAY_KEEP_SHUT)),
            (with(1, unclear()), true, None),
            (
                with(0, Verdict::NoAudio),
                true,
                Some(text::TOO_LITTLE_HEARD),
            ),
            (with(0, gone()), true, Some(text::TOO_LITTLE_HEARD)),
            (with(1, Verdict::NoAudio), true, None),
        ] {
            let says = |registry| after_self_test(registry, GUID, &results).unwrap();
            assert_eq!(says(&on), Vec::from_iter(advice), "{results:?}");
            let note = if runs {
                text::ENHANCEMENTS_OFF_BUT_RUNS
            } else {
                text::ENHANCEMENTS_OFF
            };
            let both: Vec<_> = std::iter::once(note).chain(advice).collect();
            assert_eq!(says(&off), both, "{results:?}");
        }
        // One kind is refused, and of the ordinary one nothing is known.
        for (plain, advice) in [
            (unclear(), text::MAY_KEEP_SHUT),
            (gone(), text::TOO_LITTLE_HEARD),
        ] {
            let mut results = with(2, no_library());
            results[0].verdict = plain;
            assert_eq!(
                after_self_test(&on, GUID, &results).unwrap(),
                [text::KEEPS_SHUT, advice]
            );
        }
        // It speaks of the switch, and not of recordings that do not open.
        assert!(!text::ENHANCEMENTS_OFF_BUT_RUNS.contains("There is nothing to repair"));
    }

    #[test]
    fn microphones_are_listed_with_their_effects() {
        let registry = MemoryRegistry::default().with(
            &names::fx_key(GUID),
            &[(&names::fx(pid::STREAM), Value::string("{vendor}"))],
        );
        let endpoints = [
            endpoint(1, "Headset (A50)", Presence::Unplugged),
            endpoint(2, "Microphone (Scarlett 2i2 USB)", Presence::Active),
        ];
        let lines = list(&registry, &endpoints).unwrap();
        assert_eq!(
            lines,
            [
                "1. Headset (A50) (unplugged)",
                "   {6b4e9d1c-0001-4a5b-8c7d-112233445566}",
                "   stream effect (SFX): {vendor}",
                "2. Microphone (Scarlett 2i2 USB) (active)",
                "   {6b4e9d1c-0002-4a5b-8c7d-112233445566}",
                "   no effects (the driver registers none: no FxProperties key)",
                "To name a microphone, use its number: `install --endpoint 2` is for \
                 Microphone (Scarlett 2i2 USB).",
            ]
        );
        // What it shows is understood, and means that microphone.
        let shown = lines.last().unwrap().split('`').nth(1).unwrap();
        let asked = args::parse(shown.split(' ').map(str::to_owned)).unwrap();
        let request = Request::of(&asked.command).unwrap();
        let meant = select(&endpoints, request.microphone.unwrap()).unwrap();
        assert_eq!(meant, &endpoints[1]);
        // None that could be named.
        let lines = list(&registry, &endpoints[..1]).unwrap();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(
            list(&registry, &[]).unwrap(),
            ["Windows knows no microphone."]
        );
    }

    fn idle_block() -> BlockReport {
        let block = Block::in_memory(&Control {
            mode: Mode::Probe,
            original: false,
            settings: Settings::default(),
        });
        BlockReport {
            control: block.read_control().map(|(_, control)| control),
            earlier: block.status(),
            now: block.status(),
            levels: block.peek_levels(),
            service: false,
        }
    }

    /// The effect at work between the two readings.
    fn busy_block() -> BlockReport {
        let block = Block::in_memory(&Control {
            mode: Mode::Probe,
            original: false,
            settings: Settings::default(),
        });
        let earlier = block.status();
        let stream = Stream {
            process: 4242,
            rate: 48_000,
            channels: 2,
            max_frames: 480,
        };
        let mut instance = Instance::join(block, stream);
        instance.begin(480);
        instance.finish(480, State::Probe);
        BlockReport {
            control: block.read_control().map(|(_, control)| control),
            earlier,
            now: block.status(),
            levels: block.peek_levels(),
            service: false,
        }
    }

    #[test]
    fn a_machine_without_deinklang_says_so() {
        let registry = bare_machine();
        let snapshot = Snapshot {
            backup: Ok(None),
            carried: None,
            library_present: false,
            block: Err("there is none".to_owned()),
        };
        assert_eq!(
            status(&registry, &snapshot).unwrap(),
            [
                "Not installed (there is no backup).",
                "COM class: not registered",
                "Audio processing object: not registered",
                "DisableProtectedAudioDG: not set (Windows may refuse unsigned effects)",
                "Shared block: there is none",
            ]
        );
    }

    #[test]
    fn an_installation_is_shown_with_what_it_registered() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, &StreamMode::ALL)]);
        let microphone = microphone();
        let request = Request {
            allow_unsigned: true,
            ..request(&microphone)
        };
        assert!(installed(&mut system, &scratch.file(), &request));
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();

        let mut snapshot = Snapshot {
            backup: Ok(Some(&journal)),
            carried: Some(0xAB),
            library_present: true,
            block: Ok(idle_block()),
        };
        let lines = status(&system, &snapshot).unwrap();
        assert_eq!(
            lines[..8],
            [
                "Installed on Microphone (Scarlett 2i2 USB): endpoint effect (EFX).",
                "  Build of the effect: 00000000000000ab, the one inside this program",
                "  endpoint effect (EFX): {00FC2DDE-A6EB-4EA6-AD32-98820846177C} (Deinklang)",
                "  modes with endpoint effects: Default",
                r"COM class: registered, C:\Program Files\Deinklang\deinklang_apo-00000000000000ab.dll (the file is there)",
                "Audio processing object: registered",
                "DisableProtectedAudioDG: 1 (unsigned effects can load)",
                "Shared block: mode probe",
            ]
        );
        assert!(lines[8].contains("not processing audio right now"));
        assert_eq!(
            lines[9],
            "  No stream has been started since the block was created."
        );
        assert!(lines[10].starts_with("  Counted: 0 object(s) created"));
        assert_eq!(lines.len(), 11);

        snapshot.library_present = false;
        assert!(status(&system, &snapshot).unwrap()[4].contains("THE FILE IS MISSING"));
        // Another build than the one at hand, and none at hand.
        for (carried, says) in [
            (
                Some(1),
                "ab, NOT the one inside this program (`install` replaces it)",
            ),
            (None, "ab"),
        ] {
            snapshot.carried = carried;
            assert!(status(&system, &snapshot).unwrap()[1].ends_with(says));
        }

        // Windows gave up on the microphone's effects: the installation is
        // there and is not seen to run, and the status says why that may be.
        for runs in [false, true] {
            assert_eq!(enhancements_note(&system, GUID, runs).unwrap(), None);
        }
        system
            .registry
            .set(
                &names::fx_key(GUID),
                names::DISABLE_EFFECTS,
                &Value::dword(1),
            )
            .unwrap();
        assert_eq!(
            enhancements_note(&system, GUID, false).unwrap(),
            Some(text::ENHANCEMENTS_OFF)
        );
        let lines = status(&system, &snapshot).unwrap();
        assert_eq!(lines.len(), 13);
        assert_eq!(lines[4], "  audio enhancements are switched off");
        assert_eq!(lines[5], format!("  {}", text::ENHANCEMENTS_OFF));

        // On some versions of Windows the endpoint effect runs all the same.
        // Then nothing says that it does not.
        let idle = std::mem::replace(&mut snapshot.block, Ok(busy_block()));
        let lines = status(&system, &snapshot).unwrap();
        assert_eq!(lines[4], "  audio enhancements are switched off");
        assert_eq!(lines[5], format!("  {}", text::ENHANCEMENTS_OFF_BUT_RUNS));
        assert!(lines[10].contains("The effect is processing audio right now"));
        let all = lines.join("\n");
        assert!(!all.contains(text::ENHANCEMENTS_OFF), "{all}");
        assert!(!all.contains("no effect runs"), "{all}");
        snapshot.block = idle;

        // The copy, in place of a damaged backup.
        std::fs::write(scratch.file(), "").unwrap();
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        snapshot.backup = Ok(Some(&journal));
        let lines = status(&system, &snapshot).unwrap();
        assert_eq!(lines[1], format!("  {}", text::BACKUP_RECOVERED));
    }

    #[test]
    fn a_running_effect_is_shown_with_what_it_does() {
        let registry = bare_machine();
        let block = Block::in_memory(&Control {
            mode: Mode::Chain,
            original: false,
            settings: Settings::default(),
        });
        let earlier = block.status();
        for counter in [Counter::Created, Counter::Aggregated, Counter::Initialized] {
            block.count(counter);
        }
        let stream = Stream {
            process: 4242,
            rate: 48_000,
            channels: 2,
            max_frames: 480,
        };
        let mut instance = Instance::join(block, stream);
        // Windows started a stream, and no audio has come through it.
        let waiting = BlockReport {
            control: None,
            earlier,
            now: block.status(),
            levels: block.peek_levels(),
            service: false,
        };
        let mut lines = Vec::new();
        super::block(&waiting, &mut lines);
        assert!(lines[1].contains("not processing audio right now"));
        assert_eq!(
            lines[2],
            "  Last stream: 48000 Hz, 2 channel(s), up to 480 frames a block, in process 4242"
        );
        instance.begin(480);
        instance.publish(&Meters {
            input_peak: 0.5,
            output_peak: 0.25,
            compressor_db: 3.0,
            leveller_db: 9.5,
            voice: 0.9,
            ..Meters::default()
        });
        instance.finish(480, State::Chain);
        let mut report = BlockReport {
            control: block.read_control().map(|(_, control)| control),
            earlier,
            now: block.status(),
            levels: block.peek_levels(),
            service: false,
        };
        let lines = |report: &BlockReport| {
            let snapshot = Snapshot {
                backup: Ok(None),
                carried: None,
                library_present: false,
                block: Ok(*report),
            };
            status(&registry, &snapshot).unwrap()[4..].to_vec()
        };
        assert_eq!(
            lines(&report),
            [
                "Shared block: mode chain",
                "  The effect is processing audio right now: the voice chain",
                "  Highest levels since the recording began: input peak -6.0 dBFS, output peak -12.0 dBFS; reduction by gate 0.0, \
                 compressor 3.0, de-esser 0.0, limiter 0.0 dB; gain by leveller 9.5 dB",
                "  Probability that somebody is speaking at this moment: 90 %",
                "  Last stream: 48000 Hz, 2 channel(s), up to 480 frames a block, in process 4242",
                "  Counted: 1 object(s) created (1 of them as part of the audio engine's own), 1 \
                 initialised, 1 stream(s) started and 0 ended, 1 blocks and 480 frames processed, \
                 0 format(s) refused, 0 failure(s)",
            ]
        );

        // The wish for the original is said where it means something, and
        // with whether anybody is there who keeps it up.
        let running = Some("and the program that looks after the settings is running");
        let gone = Some("gave no sign of life for 2 seconds. After 5 without one");
        for (mode, original, service, says) in [
            (Mode::Chain, true, true, running),
            (Mode::Chain, true, false, gone),
            (Mode::Chain, false, true, None),
            (Mode::Bypass, true, true, None),
        ] {
            let mut report = report;
            report.service = service;
            report.control = report.control.map(|control| Control {
                mode,
                original,
                ..control
            });
            let lines = lines(&report);
            let wish: Vec<_> = lines
                .iter()
                .filter(|line| line.contains("The original is asked for"))
                .collect();
            assert_eq!(wish.len(), usize::from(says.is_some()), "{mode:?}");
            if let Some(says) = says {
                assert_eq!(wish[0], &lines[1]);
                assert!(wish[0].contains(says), "{}", wish[0]);
            }
        }

        for (state, says) in [
            (State::Idle, "starting"),
            (State::Bypassed, "bypassed"),
            (State::Probe, "12 dB quieter"),
            (State::Faulted, "after a failure"),
        ] {
            instance.finish(480, state);
            report.now = block.status();
            assert!(lines(&report)[1].contains(says), "{state:?}");
        }

        // The stream of another program, of which the lines say nothing else.
        let mut second = Instance::join(block, stream);
        for (state, says) in [
            (
                State::Chain,
                "2, of which 0 after a failure and 0 at a rate",
            ),
            (
                State::Faulted,
                "2, of which 1 after a failure and 0 at a rate",
            ),
            (
                State::WrongRate,
                "2, of which 0 after a failure and 1 at a rate",
            ),
        ] {
            instance.finish(480, State::Chain);
            second.finish(480, state);
            report.now = block.status();
            let lines = lines(&report);
            assert!(lines[1].ends_with("the voice chain"));
            assert!(lines[2].contains(says), "{}", lines[2]);
        }
        drop((instance, second));

        // A microphone at a rate the chain does not work at: the line
        // says which it is and which would do.
        let odd = Stream {
            rate: 50_000,
            max_frames: 500,
            ..stream
        };
        let mut instance = Instance::join(block, odd);
        instance.begin(500);
        instance.finish(500, State::WrongRate);
        report.now = block.status();
        assert_eq!(
            lines(&report)[1],
            "  The effect is processing audio right now: NOT the voice chain, because the \
             microphone runs at 50000 Hz, which the chain does not work at; the signal passes \
             untouched (set the microphone to one of 8000, 11025, 12000, 16000, 22050, 24000, \
             32000, 44100, 48000, 88200, 96000, 176400 or 192000 Hz in its Windows properties)"
        );

        block.set_error(0x887D_0003);
        report.now = block.status();
        report.control = None;
        let lines = lines(&report);
        assert_eq!(lines[0], format!("Shared block: {NOT_WHOLE}"));
        assert_eq!(lines.last().unwrap(), "  Last error: 0x887D0003");
    }

    /// The trial in the virtual machine goes by what `status` prints, and runs
    /// nowhere else.
    #[test]
    fn the_trial_in_the_virtual_machine_looks_for_words_the_status_has() {
        let script = include_str!("../../../ci/vm/windows-trial.ps1");
        let looked_for: std::collections::BTreeSet<_> = script
            .split("Test-Status \"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect();

        let registry = bare_machine();
        let scratch = Scratch::new();
        let mut journal = Journal::create(&scratch.file(), &microphone().id, "Mic", None).unwrap();
        journal.backup.slot = Some("efx".to_owned());
        let said = |backup, block| {
            let snapshot = Snapshot {
                backup: Ok(backup),
                carried: None,
                library_present: true,
                block: Ok(block),
            };
            status(&registry, &snapshot).unwrap().join("\n")
        };
        let (chain, bypass) = (Mode::Chain, Mode::Bypass);
        let quiet = |mode| read_with(mode, false, None).0;
        let mut at_work = busy_block();
        at_work.now.state = State::Chain;
        // What the machine is like where the script looks for the words, and
        // where it must not find them.
        let installed = said(Some(&journal), quiet(chain));
        let removed = said(None, quiet(bypass));
        let original = said(None, read_with(chain, true, Some(1)).0);
        let abandoned = said(None, read_with(chain, true, None).0);
        let processing = said(None, at_work);
        let cases = [
            ("Installed on ", vec![&installed], &removed),
            (
                "Not installed (there is no backup).",
                vec![&removed],
                &installed,
            ),
            ("Shared block: mode chain", vec![&installed], &removed),
            ("Shared block: mode bypass", vec![&removed], &installed),
            (
                "processing audio right now: the voice chain",
                vec![&processing],
                &installed,
            ),
            (
                "The original is asked for",
                vec![&original, &abandoned],
                &installed,
            ),
        ];
        assert_eq!(looked_for, cases.iter().map(|case| case.0).collect());
        for (words, there, not_there) in cases {
            for said in there {
                assert!(said.contains(words), "{words}: {said}");
            }
            assert!(!not_there.contains(words), "{words}: {not_there}");
        }
    }

    /// What `status` reads from a block in which `original` is wanted or not
    /// and the service beats after `beat_after` waits, and how long it took.
    fn read_with(mode: Mode, original: bool, beat_after: Option<u32>) -> (BlockReport, Duration) {
        let block = Block::in_memory(&Control {
            mode,
            original,
            settings: Settings::default(),
        });
        // One from before, which says nothing about now.
        block.beat_as_service();
        let mut waits = 0;
        let mut took = Duration::ZERO;
        let report = BlockReport::read(&block, |time| {
            waits += 1;
            took += time;
            if beat_after == Some(waits) {
                block.beat_as_service();
            }
        });
        (report, took)
    }

    #[test]
    fn the_service_is_waited_for_only_where_the_original_is_asked_for() {
        // Nobody is there: after longer than a beat may take, that is certain.
        let (report, took) = read_with(Mode::Chain, true, None);
        assert!(!report.service);
        let wait = Duration::from_secs(BEAT_WAIT_S.into());
        assert!((wait..wait + MOMENT).contains(&took), "{took:?}");

        // It beats once a second: seen in the fourth moment, and no longer
        // waited for.
        let (report, took) = read_with(Mode::Chain, true, Some(4));
        assert!(report.service);
        assert_eq!(took, 4 * MOMENT);

        for (mode, original) in [(Mode::Chain, false), (Mode::Bypass, true)] {
            let (report, took) = read_with(mode, original, None);
            assert!(!report.service);
            assert_eq!(took, MOMENT, "{mode:?}, {original}");
        }
    }

    #[test]
    fn waiting_for_the_service_does_not_count_as_time_for_the_streams() {
        let block = Block::in_memory(&Control {
            mode: Mode::Chain,
            original: true,
            settings: Settings::default(),
        });
        let stream = Stream {
            process: 4242,
            rate: 48_000,
            channels: 2,
            max_frames: 480,
        };
        let mut instance = Instance::join(block, stream);
        let mut waits = 0;
        // A block of audio in every wait. Counted over all of them, a stream
        // that ended long before the last would still pass for a running one.
        let report = BlockReport::read(&block, |_| {
            waits += 1;
            instance.finish(480, State::Chain);
        });
        assert!(waits > 1);
        assert_eq!(report.now.calls_since(&report.earlier), 1);
        assert_eq!(report.control.map(|control| control.original), Some(true));
    }

    #[test]
    fn oddities_are_shown_as_what_they_are() {
        let registry = bare_machine().with(names::AUDIO, &[(names::SWITCH, Value::dword(0))]);
        let scratch = Scratch::new();
        // An installation that was interrupted before a slot was found.
        let journal = Journal::create(&scratch.file(), &microphone().id, "Mic", None).unwrap();
        let snapshot = Snapshot {
            backup: Ok(Some(&journal)),
            carried: None,
            library_present: false,
            block: Err("cannot be opened".to_owned()),
        };
        let lines = status(&registry, &snapshot).unwrap();
        assert_eq!(
            lines[0],
            format!("NOT properly installed on Mic. {}", text::unfinished(false))
        );
        // The same with one that was to be replaced.
        let mut replaced = Journal::load(&scratch.file()).unwrap().unwrap();
        replaced.backup.slot = Some("efx".to_owned());
        replaced.supersede(None).unwrap();
        let of_replaced = Snapshot {
            backup: Ok(Some(&replaced)),
            block: Err(String::new()),
            ..snapshot
        };
        let first = &status(&registry, &of_replaced).unwrap()[0];
        assert!(first.contains(text::OLDER_KEPT), "{first}");
        assert!(!first.contains(text::PUT_BACK), "{first}");
        // One that is only kept for the formats of two microphones, one of
        // which has no name. A third one is in order.
        let place = Scratch::new();
        let mut kept = Journal::create(&place.file(), &microphone().id, "Mic", None);
        let kept = kept.as_mut().unwrap();
        kept.backup.build = Some("00000000000000ab".to_owned());
        let value = Value {
            kind: crate::registry::REG_BINARY,
            data: vec![1; 48],
        };
        let name = "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},3";
        let another = "{0.0.1.00000000}.{6b4e9d1c-0002-4a5b-8c7d-112233445566}";
        let third = "{0.0.1.00000000}.{6b4e9d1c-0003-4a5b-8c7d-112233445566}";
        for endpoint in [&*microphone().id, another, third] {
            let format = Format::new(endpoint, name, &value);
            kept.keep_formats(&[format]).unwrap();
        }
        kept.keep_for_formats(&[(microphone().id, None), (another.to_owned(), None)]);
        let of_kept = Snapshot {
            backup: Ok(Some(kept)),
            block: Err(String::new()),
            ..snapshot
        };
        // Whether its effects are switched off is the user's business then.
        let off = [(names::DISABLE_EFFECTS, Value::dword(1))];
        let switched_off = registry.clone().with(&names::fx_key(GUID), &off);
        let of_switched_off = status(&switched_off, &of_kept).unwrap();
        let explained = |it: &String| it.contains(text::ENHANCEMENTS_OFF);
        assert!(!of_switched_off.iter().any(explained));
        let lines_of_kept = status(&registry, &of_kept).unwrap();
        let first = &lines_of_kept[0];
        assert!(first.starts_with("Not installed. The backup is only kept"));
        assert!(
            first.contains(&format!("of Mic, {}.", text::unnamed(another))),
            "{first}"
        );
        assert!(first.contains("run `uninstall` again") && !first.contains("`install`"));
        let build = lines_of_kept
            .iter()
            .any(|line| line.contains("Build of the"));
        assert!(!build, "{lines_of_kept:?}");
        // A slot of some later version.
        let mut later = Journal::load(&scratch.file()).unwrap().unwrap();
        later.backup.slot = Some("xfx".to_owned());
        let of_later = Snapshot {
            backup: Ok(Some(&later)),
            block: Err(String::new()),
            ..snapshot
        };
        assert_eq!(
            status(&registry, &of_later).unwrap()[0],
            "Installed on Mic: xfx."
        );
        assert!(lines.contains(
            &"DisableProtectedAudioDG: 0 (Windows may refuse unsigned effects)".to_owned()
        ));

        let registry = bare_machine().with(names::AUDIO, &[(names::SWITCH, Value::string("1"))]);
        let snapshot = Snapshot {
            backup: Err("backup.toml: broken".to_owned()),
            ..snapshot
        };
        let lines = status(&registry, &snapshot).unwrap();
        assert_eq!(lines[0], "The backup cannot be read: backup.toml: broken");
        let sheet = include_str!("../../../docs/windows-trial.md");
        assert!(sheet.contains("`The backup cannot be read`"));
        assert!(lines.contains(
            &"DisableProtectedAudioDG: set to something that is not a number".to_owned()
        ));
    }
}
