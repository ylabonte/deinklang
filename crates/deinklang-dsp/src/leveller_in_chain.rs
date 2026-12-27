//! The leveller where it counts: at the output of the whole chain, with
//! the settings as they come, for a voice that moves away from the
//! microphone and back.
//!
//! These tests print what they measure: `cargo test -p deinklang-dsp
//! --lib leveller_in_chain -- --nocapture --test-threads 1`. The README's
//! numbers for the whole chain are theirs, but for those it names as a
//! review's, as a trial's or as one of the long sweeps made once while
//! the rule was written, of which these tests hear a part.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use crate::biquad::test_util::{noise, peak, rms, sine};
use crate::chain::{Meters, SAMPLE_RATES, VoiceChain, supports};
use crate::leveller::LevellerSettings;
use crate::leveller::test_util::{Sound, Talk, lively, mixed, room, talk};
use crate::settings::{Calibration, Macros, NOMINAL_SPEECH_DB, Settings};
use crate::util::{db_to_lin, lin_to_db, power_to_db};

const FS: f32 = 48_000.0;
/// The blocks the chain is given: 10 ms at 48 kHz.
const BLOCK: usize = 480;

/// Talking at the level calibration aims for: the plain kind, whose
/// syllables are much alike, and the livelier one (see
/// [`crate::leveller::test_util::lively`]).
static TALK: LazyLock<Talk> = LazyLock::new(|| talk(FS, 34.0, 7));
static LIVELY: LazyLock<Talk> = LazyLock::new(|| lively(FS, 34.0, 7));

/// The settings as they come, for a room as quiet as calibration assumes
/// before it has measured one.
fn defaults() -> Settings {
    Macros::default().to_settings(&Calibration::default())
}

fn with_leveller(mut settings: Settings) -> Settings {
    settings.leveller.enabled = true;
    settings
}

/// What the chain made of a signal, what it reported block by block, and
/// the gain the leveller had settled on at the end of each block.
struct Heard {
    output: Vec<f32>,
    meters: Vec<Meters>,
    held: Vec<f32>,
}

fn hear(rate: f32, settings: &Settings, input: &[f32]) -> Heard {
    let mut chain = VoiceChain::new(rate, settings);
    hear_on(&mut chain, input, rate as usize / 100)
}

fn hear_on(chain: &mut VoiceChain, input: &[f32], block: usize) -> Heard {
    let mut output = vec![0.0; input.len()];
    let mut held = Vec::new();
    let meters = input
        .chunks(block)
        .zip(output.chunks_mut(block))
        .map(|(i, o)| {
            let meters = chain.process(i, o);
            held.push(chain.leveller().gain_db());
            meters
        })
        .collect();
    Heard {
        output,
        meters,
        held,
    }
}

/// The largest gain the leveller reported.
fn most_gain(heard: &Heard) -> f32 {
    heard
        .meters
        .iter()
        .fold(0.0, |most, meters| most.max(meters.leveller_db))
}

/// A voice that is close for six seconds, moves away over four until it
/// is `drop_db` quieter, stays there, and is back at once after
/// twenty-four seconds, in a pause. In a room whose noise does not move
/// with it.
struct Walk {
    input: Vec<f32>,
    /// The same talking from where it started, for comparison.
    close: Vec<f32>,
    /// The sample at which the speaker is back.
    back: usize,
}

const MOVES_S: usize = 6;
const FAR_S: usize = 10;
const BACK_S: usize = 24;
const END_S: usize = 32;

fn walk(talk: &Talk, rate: f32, drop_db: f32, room_db: f32) -> Walk {
    let second = rate as usize;
    let spoken = talk.spoken();
    // The first moment after twenty-four seconds with nothing said for a
    // fifth of a second around it.
    let back = (BACK_S * second..END_S * second)
        .find(|&n| !spoken[n - second / 10..n + second / 10].contains(&true))
        .unwrap();
    walk_back_at(talk, rate, drop_db, room_db, back)
}

/// The same with the moment of coming back given.
fn walk_back_at(talk: &Talk, rate: f32, drop_db: f32, room_db: f32, back: usize) -> Walk {
    let second = rate as usize;
    let len = END_S * second;
    let noise = room(rate, len, room_db, 5);
    let far = db_to_lin(-drop_db);
    let moved: Vec<f32> = (0..len)
        .map(|n| {
            let seconds = n as f32 / rate;
            let away = ((seconds - MOVES_S as f32) / (FAR_S - MOVES_S) as f32).clamp(0.0, 1.0);
            let distance = if n < back {
                db_to_lin(-drop_db * away)
            } else {
                1.0
            };
            talk.samples[n] * distance.max(far)
        })
        .collect();
    Walk {
        input: mixed(&moved, &noise),
        close: mixed(&talk.samples[..len], &noise),
        back,
    }
}

/// Loudness of what was spoken between two seconds, in dB: the mean
/// square over the syllables, which the chain put out `delay` later.
fn spoken_level(talk: &Talk, output: &[f32], delay: usize, from: usize, to: usize) -> f32 {
    let (mut sum, mut count) = (0.0_f64, 0_usize);
    for &(start, end) in &talk.syllables {
        if start >= from && end <= to && end + delay <= output.len() {
            for y in &output[start + delay..end + delay] {
                sum += f64::from(*y) * f64::from(*y);
            }
            count += end - start;
        }
    }
    power_to_db((sum / count as f64) as f32)
}

/// One row of the table of a walk: how much louder or quieter than at
/// the calibrated distance the voice left the chain within two seconds,
/// without the leveller and with it.
struct Row {
    from_s: usize,
    without: f32,
    with: f32,
}

struct Walked {
    rows: Vec<Row>,
    walk: Walk,
    reference: Heard,
    without: Heard,
    with: Heard,
}

fn walked(talk: &Talk, rate: f32, settings: &Settings, drop_db: f32, room_db: f32) -> Walked {
    let walk = walk(talk, rate, drop_db, room_db);
    walked_on(talk, rate, settings, walk)
}

fn walked_on(talk: &Talk, rate: f32, settings: &Settings, walk: Walk) -> Walked {
    let second = rate as usize;
    let delay = settings.latency_samples(rate);
    let reference = hear(rate, settings, &walk.close);
    let without = hear(rate, settings, &walk.input);
    let with = hear(rate, &with_leveller(*settings), &walk.input);
    let rows = (0..END_S)
        .step_by(2)
        .map(|from_s| {
            let level = |heard: &Heard| {
                let (from, to) = (from_s * second, (from_s + 2) * second);
                spoken_level(talk, &heard.output, delay, from, to)
            };
            Row {
                from_s,
                without: level(&without) - level(&reference),
                with: level(&with) - level(&reference),
            }
        })
        .collect();
    Walked {
        rows,
        walk,
        reference,
        without,
        with,
    }
}

fn print_rows(title: &str, walked: &Walked, rate: f32) {
    println!("{title}");
    println!(
        "  seconds   where     without   with the leveller   (dB against the calibrated distance)"
    );
    let back = walked.walk.back as f32 / rate;
    for row in &walked.rows {
        let place = match row.from_s {
            s if s < MOVES_S => "close",
            s if s < FAR_S => "moving",
            s if (s + 2) as f32 <= back => "far",
            s if (s as f32) < back => "far/back",
            _ => "back",
        };
        println!(
            "  {:>2} to {:>2}  {place:<8}  {:>+6.1}    {:>+6.1}",
            row.from_s,
            row.from_s + 2,
            row.without,
            row.with
        );
    }
}

/// The largest distance from zero among `rows`.
fn worst(rows: &[Row], of: fn(&Row) -> f32, seconds: std::ops::Range<usize>) -> f32 {
    rows.iter()
        .filter(|row| seconds.contains(&row.from_s))
        .map(of)
        .fold(0.0, |worst, value| {
            if value.abs() > worst.abs() {
                value
            } else {
                worst
            }
        })
}

#[test]
fn a_voice_that_moves_from_15_cm_to_a_metre_comes_out_at_even_loudness() {
    // 13 dB are 15 cm to 67 cm in a free field; 16 dB are 15 cm to 95 cm.
    // A room gives some of the level back, so a metre in a room is
    // somewhere between the two.
    for (name, voice, drop_db) in [
        ("plain", &*TALK, 13.0),
        ("plain", &*TALK, 16.0),
        ("lively", &*LIVELY, 13.0),
        ("lively", &*LIVELY, 16.0),
    ] {
        let walked = walked(voice, FS, &defaults(), drop_db, -70.0);
        print_rows(
            &format!(
                "A {name} voice that gets {drop_db} dB quieter, 48 kHz, quiet room (noise at \
                 -70 dBFS):"
            ),
            &walked,
            FS,
        );
        let rows = &walked.rows;
        // Without the stage the compressor makes up for some of it and
        // leaves the rest.
        let lost = worst(rows, |row| row.without, FAR_S + 6..BACK_S);
        assert!(lost < -(drop_db - 5.5), "{name}, {drop_db}: {lost}");
        // With it: nothing happens while the voice is close, ...
        let close = worst(rows, |row| row.with, 0..MOVES_S);
        assert!(close.abs() < 0.3, "{name}, {drop_db}: {close}");
        // ... it is behind while the voice moves away faster than
        // anybody walks, and for a few seconds after, no further than
        // without the stage, ...
        for row in &rows[MOVES_S / 2..FAR_S / 2 + 3] {
            assert!(
                row.with > row.without - 0.5,
                "{name}, {drop_db}, {}",
                row.from_s
            );
        }
        // ... is there six seconds after the voice has arrived, ...
        let far = worst(rows, |row| row.with, FAR_S + 6..BACK_S);
        assert!(far.abs() < 1.5, "{name}, {drop_db}: {far}");
        // ... and gives the gain back at the first word from close by.
        let back = worst(rows, |row| row.with, BACK_S..END_S);
        assert!(back.abs() < 2.0, "{name}, {drop_db}: {back}");
        println!(
            "  loudness from far to close differs by {:.1} dB without and {:.1} dB with\n",
            lost.abs(),
            far.abs()
        );

        // The gain it reports is the distance, up to the limit.
        let gain = most_gain(&walked.with);
        assert!(
            gain > drop_db.min(15.0) - 2.5 && gain <= 15.0,
            "{name}, {drop_db}: {gain}"
        );
        assert_eq!(most_gain(&walked.without), 0.0);
        assert!(most_gain(&walked.reference) < 0.5, "{name}");
    }
}

/// The pauses of a walk: for a stretch of time after the end of each
/// syllable, how loud the chain's output is with the leveller and
/// without, and the most by which any single pause is louder with it.
struct Pauses {
    label: &'static str,
    with_db: f32,
    without_db: f32,
    most_db: f32,
}

fn pauses(talk: &Talk, rate: f32, delay: usize, with: &[f32], without: &[f32]) -> Vec<Pauses> {
    let ms = rate as usize / 1_000;
    [
        ("0 to 20 ms", 0, 20),
        ("20 to 50 ms", 20, 50),
        ("50 to 100 ms", 50, 100),
        ("100 to 200 ms", 100, 200),
        ("200 ms and on", 200, 10_000),
    ]
    .map(|(label, from, to)| {
        let (mut sum_with, mut sum_without, mut count) = (0.0_f64, 0.0_f64, 0_usize);
        let mut most_db = f32::MIN;
        for pair in talk.syllables.windows(2) {
            let (end, next) = (pair[0].1 + delay, pair[1].0 + delay);
            let (from, to) = (end + from * ms, (end + to * ms).min(next));
            // Pauses that are over by then, and the end of the signal.
            if from + 5 * ms > to || to > with.len() {
                continue;
            }
            let power = |signal: &[f32]| -> f64 {
                signal[from..to]
                    .iter()
                    .map(|y| f64::from(*y) * f64::from(*y))
                    .sum()
            };
            let (one, other) = (power(with), power(without));
            most_db = most_db.max(power_to_db((one / other) as f32));
            sum_with += one;
            sum_without += other;
            count += to - from;
        }
        Pauses {
            label,
            with_db: power_to_db((sum_with / count as f64) as f32),
            without_db: power_to_db((sum_without / count as f64) as f32),
            most_db,
        }
    })
    .into()
}

fn print_pauses(title: &str, pauses: &[Pauses]) {
    println!("{title}");
    println!("  after a syllable   without      with         louder with, at most");
    for pause in pauses {
        println!(
            "  {:<16}  {:>6.1} dBFS  {:>6.1} dBFS  {:>+6.2} dB",
            pause.label, pause.without_db, pause.with_db, pause.most_db
        );
    }
    println!();
}

#[test]
fn no_pause_gets_louder_than_without_the_stage() {
    // A quiet room with the settings as they come, and a room with a fan
    // after calibration in it (which puts the gate's threshold 10 dB
    // above the noise).
    let fan = Macros::default().to_settings(&Calibration {
        noise_floor_db: -60.0,
        ..Calibration::default()
    });
    for (name, settings, room_db) in [
        (
            "quiet room (-70 dBFS), settings as they come",
            defaults(),
            -70.0,
        ),
        ("room with a fan (-60 dBFS), calibrated there", fan, -60.0),
    ] {
        let delay = settings.latency_samples(FS);
        let walked = walked(&TALK, FS, &settings, 13.0, room_db);
        let pauses = pauses(
            &TALK,
            FS,
            delay,
            &walked.with.output,
            &walked.without.output,
        );
        print_pauses(&format!("Pauses of a voice 13 dB away, {name}:"), &pauses);

        // The gate sees what it would see without the stage, and does
        // the same: to the bit, block by block.
        for (with, without) in walked.with.meters.iter().zip(&walked.without.meters) {
            assert_eq!(with.gate_db.to_bits(), without.gate_db.to_bits());
        }
        // From a twentieth of a second after the last sound of a
        // syllable, no pause is louder with the stage than without. (It
        // is quieter on average: the compressor, which had more to do
        // during the word, is still coming back.)
        for pause in &pauses[2..] {
            assert!(
                pause.most_db <= 0.01,
                "{name}, {}: {}",
                pause.label,
                pause.most_db
            );
            assert!(pause.with_db <= pause.without_db, "{name}, {}", pause.label);
        }
        // Before that it is not noise that is turned up but the end of
        // the syllable, which the detector holds on to for 15 ms and
        // lets go of within another 20: on average over these moments by
        // less than the 13 dB the voice itself is turned up, and from
        // 20 ms on by next to nothing.
        assert!(pauses[0].most_db < 13.0, "{name}: {}", pauses[0].most_db);
        assert!(pauses[1].most_db < 1.0, "{name}: {}", pauses[1].most_db);
        assert!(pauses[1].with_db < pauses[1].without_db + 0.3, "{name}");
    }
}

/// Where the promise about pauses ends: noise that is louder than the
/// gate's threshold is, to the gate and to the leveller alike, not a
/// pause. Calibrating in that room puts both above it.
#[test]
fn noise_above_the_gate_s_threshold_is_turned_up_until_the_room_is_calibrated() {
    let delay = defaults().latency_samples(FS);
    let loud = walked(&TALK, FS, &defaults(), 13.0, -52.0);
    let uncalibrated = pauses(&TALK, FS, delay, &loud.with.output, &loud.without.output);
    print_pauses(
        "Pauses of a voice 13 dB away, loud fan (-52 dBFS), settings for a quiet room:",
        &uncalibrated,
    );
    // Until the noise suppression has taken the fan out again after a
    // word, it is turned up: most in the first tenth of a second, a
    // little still after a fifth.
    let rise = |pauses: &Pauses| pauses.with_db - pauses.without_db;
    assert!(rise(&uncalibrated[2]) > 1.0, "{}", rise(&uncalibrated[2]));
    assert!(rise(&uncalibrated[4]) < 2.0, "{}", rise(&uncalibrated[4]));

    // With the noise suppression switched off nothing takes the fan out
    // again: it stays turned up for as long as the gain is there.
    let mut unsuppressed = defaults();
    unsuppressed.denoise.enabled = false;
    let heard = walked(&TALK, FS, &unsuppressed, 13.0, -52.0);
    let left_in = pauses(
        &TALK,
        FS,
        unsuppressed.latency_samples(FS),
        &heard.with.output,
        &heard.without.output,
    );
    print_pauses("The same without the noise suppression:", &left_in);
    for pause in &left_in {
        assert!(rise(pause) > 6.0, "{}: {}", pause.label, rise(pause));
    }

    let settings = Macros::default().to_settings(&Calibration {
        noise_floor_db: -52.0,
        ..Calibration::default()
    });
    let calibrated = walked(&TALK, FS, &settings, 13.0, -52.0);
    let pauses = pauses(
        &TALK,
        FS,
        delay,
        &calibrated.with.output,
        &calibrated.without.output,
    );
    print_pauses("The same room after calibration in it:", &pauses);
    for pause in &pauses[2..] {
        assert!(pause.most_db <= 0.01, "{}: {}", pause.label, pause.most_db);
    }
    // The voice is still followed there.
    assert!(most_gain(&calibrated.with) > 10.5);
}

/// The louder the room that was calibrated in, the higher the gate sits,
/// and the leveller's line with it: the quiet parts of a voice from afar
/// are under the line or in the 10 dB above it, where the gain comes in.
/// So less of the distance is made up there than in a quiet room.
#[test]
fn in_a_loud_room_that_was_calibrated_in_less_is_made_up() {
    println!("A voice that gets 13 dB quieter in a room that was calibrated in, 48 kHz:");
    println!("  room         gate at      far, without   far, with   most gain");
    let mut made_up = Vec::new();
    for room_db in [-70.0, -52.0, -46.0] {
        let settings = Macros::default().to_settings(&Calibration {
            noise_floor_db: room_db,
            ..Calibration::default()
        });
        let there = walked(&TALK, FS, &settings, 13.0, room_db);
        let without = worst(&there.rows, |row| row.without, FAR_S + 6..BACK_S);
        let with = worst(&there.rows, |row| row.with, FAR_S + 6..BACK_S);
        println!(
            "  {room_db} dBFS    {} dBFS    {without:>+5.1} dB       {with:>+5.1} dB    {:.1} dB",
            settings.gate.threshold_db,
            most_gain(&there.with)
        );
        // Most of it is made up everywhere, and never too much.
        assert!(with > without + 5.0, "{room_db}: {with}");
        assert!(with < 0.5, "{room_db}: {with}");
        made_up.push(with - without);
    }
    println!();
    assert!(
        made_up[0] > made_up[1] && made_up[1] > made_up[2],
        "{made_up:?}"
    );
}

/// What a room adds to a voice: the sound that is still on its way when
/// the word has ended, dying away by 60 dB in `decay_s` seconds, at
/// `under_db` below the voice. (Four echoes that feed themselves, as in
/// Schroeder's reverberators.)
fn reverberation(rate: f32, dry: &[f32], decay_s: f32, under_db: f32) -> Vec<f32> {
    let mut wet = vec![0.0_f32; dry.len()];
    for delay_s in [0.029_7, 0.037_1, 0.041_1, 0.043_7] {
        let delay = (delay_s * rate) as usize;
        let feedback = 10.0_f32.powf(-3.0 * delay_s / decay_s);
        let mut line = vec![0.0_f32; delay];
        for (n, (&x, y)) in dry.iter().zip(&mut wet).enumerate() {
            let echoed = line[n % delay];
            line[n % delay] = x + feedback * echoed;
            *y += echoed;
        }
    }
    let scale = db_to_lin(-under_db) * rms(dry) / rms(&wet);
    for sample in &mut wet {
        *sample *= scale;
    }
    wet
}

/// Where the promise about pauses ends for good: in a room that answers,
/// what follows a word is not noise but the word, still on its way, and
/// above the gate's threshold. The room's share does not get quieter
/// when the speaker moves away from the microphone, so from there it is
/// a larger share, and it is turned up with the voice.
#[test]
fn in_a_room_that_answers_the_end_of_a_word_comes_up_with_the_voice() {
    let settings = defaults();
    let delay = settings.latency_samples(FS);
    let len = END_S * FS as usize;
    let dry = &TALK.samples[..len];
    let noise = room(FS, len, -70.0, 5);
    println!(
        "Pauses of a voice that stays 13 dB away in a room that answers (0.4 s to die away), \
         48 kHz:"
    );
    for under_db in [20.0, 14.0] {
        let answer = reverberation(FS, dry, 0.4, under_db);
        let far = mixed(&mixed(&TALK.at(13.0)[..len], &answer), &noise);
        let close = mixed(&mixed(dry, &answer), &noise);
        let with = hear(FS, &with_leveller(settings), &far);
        let without = hear(FS, &settings, &far);
        let reference = hear(FS, &settings, &close);
        let pauses = pauses(&TALK, FS, delay, &with.output, &without.output);
        print_pauses(
            &format!("  the room's answer {under_db} dB under the close voice:"),
            &pauses,
        );
        // The voice is evened out as in a room that does not answer ...
        let level = |heard: &Heard| {
            let second = FS as usize;
            spoken_level(&TALK, &heard.output, delay, 16 * second, len)
        };
        let (voice, lost) = (
            level(&with) - level(&reference),
            level(&without) - level(&reference),
        );
        println!("  the voice: {lost:+.1} dB without the leveller, {voice:+.1} dB with it\n");
        assert!(lost < -4.0, "{under_db}: {lost}");
        assert!(voice.abs() < 1.5, "{under_db}: {voice}");
        // ... and what it leaves behind is louder for a tenth of a
        // second and more.
        let rise = |pauses: &Pauses| pauses.with_db - pauses.without_db;
        assert!(rise(&pauses[1]) > 4.0, "{under_db}: {}", rise(&pauses[1]));
        assert!(rise(&pauses[2]) > 2.0, "{under_db}: {}", rise(&pauses[2]));
        assert!(rise(&pauses[4]) < 2.0, "{under_db}: {}", rise(&pauses[4]));
    }
}

/// What the listener gets of the first sounds after the voice has come
/// back, against the same sounds spoken with the stage switched off and
/// from where it was calibrated.
struct FirstWord {
    /// The largest gain the stage reported in the pause before the word
    /// and in each 10 ms from its beginning.
    gains: Vec<f32>,
    /// By how much louder the first sound and the first vowel left the
    /// chain, in dB.
    sound_db: f32,
    vowel_db: f32,
    /// The gain left a tenth of a second and a second into that vowel.
    after_tenth: f32,
    after_second: f32,
    /// The highest peak of the first second, with and without having
    /// been away, in dBFS.
    peak_with: f32,
    peak_reference: f32,
    /// For how long, in seconds of the first three, the output was more
    /// than 3 dB louder than it would have been.
    louder_s: f32,
    /// How far the loudest sound of the first second is above the
    /// loudest vowel the voice has when it has not been away, in dB.
    over_loudest: f32,
    /// Whether the beginning of the word lost anything.
    onset_kept: bool,
}

fn first_word(voice: &Talk, walked: &Walked, settings: &Settings) -> (usize, FirstWord) {
    let delay = settings.latency_samples(FS);
    let back = walked.walk.back;
    let first = voice
        .syllables
        .iter()
        .position(|&(start, _)| start >= back)
        .unwrap();
    let vowel = (first..)
        .find(|&index| voice.sounds[index] == Sound::Vowel)
        .unwrap();
    let (start, _) = voice.syllables[first];
    let block = (start + delay) / BLOCK;
    let gains = walked.with.meters[block - 1..block + 20]
        .iter()
        .map(|meters| meters.leveller_db)
        .collect();
    let louder = |index: usize| {
        let (from, to) = voice.syllables[index];
        let level = |heard: &Heard| lin_to_db(rms(&heard.output[from + delay..to + delay]));
        level(&walked.with) - level(&walked.reference)
    };
    let vowel_block = (voice.syllables[vowel].0 + delay) / BLOCK;
    let second = FS as usize;
    let highest =
        |heard: &Heard| lin_to_db(peak(&heard.output[start + delay..start + delay + second]));
    let louder_blocks = (block..block + 300)
        .filter(|&index| {
            let level = |heard: &Heard| power_to_db(heard.meters[index].output_power);
            level(&walked.reference) > -50.0 && level(&walked.with) > level(&walked.reference) + 3.0
        })
        .count();
    let level = |heard: &Heard, index: usize| {
        let (from, to) = voice.syllables[index];
        lin_to_db(rms(&heard.output[from + delay..to + delay]))
    };
    let heard = |index: &usize| voice.syllables[*index].1 + delay < walked.with.output.len();
    let loudest = (0..voice.syllables.len())
        .filter(heard)
        .filter(|&index| voice.sounds[index] == Sound::Vowel)
        .map(|index| level(&walked.reference, index))
        .fold(f32::MIN, f32::max);
    let over_loudest = (first..voice.syllables.len())
        .filter(heard)
        .take_while(|&index| voice.syllables[index].0 < start + second)
        .map(|index| level(&walked.with, index))
        .fold(f32::MIN, f32::max)
        - loudest;
    // Its first hundredth of a second is there in full: nothing is taken
    // from a beginning to make room.
    let onset = |heard: &Heard| rms(&heard.output[start + delay..start + delay + BLOCK]);
    let word = FirstWord {
        gains,
        sound_db: louder(first),
        vowel_db: louder(vowel),
        after_tenth: walked.with.held[vowel_block + 10],
        after_second: walked.with.held[vowel_block + 100],
        peak_with: highest(&walked.with),
        peak_reference: highest(&walked.reference),
        louder_s: louder_blocks as f32 / 100.0,
        over_loudest,
        onset_kept: onset(&walked.with) >= onset(&walked.reference),
    };
    (first, word)
}

fn print_first_word(title: &str, word: &FirstWord) {
    println!("{title}");
    println!(
        "  largest gain in each 10 ms: before the word {:.1} dB, then {}",
        word.gains[0],
        word.gains[1..]
            .iter()
            .map(|gain| format!("{gain:.1}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!(
        "  first sound {:+.1} dB, first vowel {:+.1} dB against not having been away; gain left \
         0.1 s into that vowel {:.1} dB, 1 s into it {:.1} dB",
        word.sound_db, word.vowel_db, word.after_tenth, word.after_second
    );
    println!(
        "  highest peak {:.1} dBFS ({:.1} without having been away); more than 3 dB louder for \
         {:.2} s; loudest sound of the first second {:+.1} dB against the loudest vowel of the \
         voice\n",
        word.peak_with, word.peak_reference, word.louder_s, word.over_loudest
    );
}

#[test]
fn the_first_word_from_close_by_is_not_shouted() {
    let settings = defaults();
    let walked = walked(&TALK, FS, &settings, 13.0, -70.0);
    let (_, word) = first_word(&TALK, &walked, &settings);
    print_first_word(
        "A plain voice, back at once after 13 dB away, 48 kHz:",
        &word,
    );
    // In the pause before the word nothing is turned up. The word begins
    // with the gain of the distance, which goes as far as the syllable
    // proves as soon as it is louder than the voice could be from there:
    // here from three hundredths of a second on, the time this syllable
    // takes to swell. What is left then goes with the level, over the
    // next second of speech.
    let gains = &word.gains;
    assert_eq!(gains[0], 0.0, "{gains:?}");
    assert!(gains[1] > 10.5, "{gains:?}");
    assert!(gains[6] < 10.0, "{gains:?}");
    assert!(gains[12] < 8.0, "{gains:?}");
    assert!(word.after_second < 2.5, "{}", word.after_second);
    // That syllable is two decibels louder than it would have been, and
    // its highest peak is one for the limiter, which holds it where it
    // holds every peak.
    assert!(
        word.peak_with <= settings.limiter.ceiling_db + 0.01,
        "{}",
        word.peak_with
    );
    assert!((0.0..3.0).contains(&word.vowel_db), "{}", word.vowel_db);
    assert!(word.louder_s < 0.2, "{}", word.louder_s);
    assert!(word.over_loudest < 1.0, "{}", word.over_loudest);
    assert!(word.onset_kept);
}

/// A word that begins softly, with an "m" or an "s", cannot be told from
/// a loud one from afar: its first sound keeps the gain of the distance,
/// and so does a weak syllable behind it. The first syllable of ordinary
/// strength takes it back. Until then what is turned up is quiet, and
/// comes out about as loud as the voice's loud syllables do.
#[test]
fn a_first_word_that_begins_softly_keeps_the_gain_until_its_vowel() {
    let settings = defaults();
    let second = FS as usize;
    for seed in [7, 11, 5] {
        let voice = lively(FS, 34.0, seed);
        // Back in the pause in front of the first word after twenty-four
        // seconds that begins with a nasal or a fricative (and leaves
        // four seconds to see what becomes of it).
        let soft = (1..voice.syllables.len())
            .find(|&index| {
                (BACK_S * second..(END_S - 4) * second).contains(&voice.syllables[index].0)
                    && voice.syllables[index].0 > voice.syllables[index - 1].1 + second / 5
                    && matches!(voice.sounds[index], Sound::Nasal | Sound::Fricative)
            })
            .unwrap();
        let back = voice.syllables[soft].0 - second / 10;
        let walk = walk_back_at(&voice, FS, 13.0, -70.0, back);
        let walked = walked_on(&voice, FS, &settings, walk);
        let (first, word) = first_word(&voice, &walked, &settings);
        assert_eq!(first, soft);
        print_first_word(
            &format!(
                "A lively voice (seed {seed}), back at once after 13 dB away with a word that \
                 begins with a {:?}:",
                voice.sounds[soft]
            ),
            &word,
        );
        // The soft sound is turned up as the far voice was ...
        assert!(word.gains[3] > 9.0, "{seed}: {:?}", word.gains);
        assert!(word.sound_db > 4.0, "{seed}: {}", word.sound_db);
        // ... and a second later the gain has gone, without anything
        // having been louder than the voice is anyway.
        assert!(word.after_second < 2.5, "{seed}: {}", word.after_second);
        assert!(word.over_loudest < 2.5, "{seed}: {}", word.over_loudest);
        assert!(word.louder_s < 0.5, "{seed}: {}", word.louder_s);
        assert!(word.peak_with <= settings.limiter.ceiling_db + 0.01);
        assert!(word.onset_kept);
    }
}

/// The gain the stage settles on, with the network's own ear and the
/// whole chain around it: once it has arrived it stays, for a minute and
/// more of a lively voice that does not move, and at the calibrated
/// distance there is none.
#[test]
fn the_gain_stays_put_while_a_lively_voice_talks_on() {
    println!("A lively voice that does not move, 48 kHz, ninety seconds. The gain:");
    println!(
        "  voice      away    within 2.5 dB after   from 20 s on         moved    most down in 20 ms"
    );
    for seed in [7, 11, 23] {
        let voice = lively(FS, 90.0, seed);
        let noise = room(FS, voice.samples.len(), -70.0, 5);
        for away_db in [0.0, 6.0, 13.0] {
            let heard = hear(
                FS,
                &with_leveller(defaults()),
                &mixed(&voice.at(away_db), &noise),
            );
            let arrived = heard
                .held
                .iter()
                .position(|&gain| gain >= away_db - 2.5)
                .unwrap();
            let settled = &heard.held[2_000..];
            let (low, high) = settled
                .iter()
                .fold((f32::MAX, f32::MIN), |(low, high), &gain| {
                    (low.min(gain), high.max(gain))
                });
            let moved: f32 = settled
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs())
                .sum();
            let fall = settled
                .windows(3)
                .map(|blocks| blocks[0] - blocks[2])
                .fold(0.0, f32::max);
            println!(
                "  seed {seed:>2}   {away_db:>4} dB   {:>5.1} s               {low:>5.2} to {high:>5.2} dB   \
                 {moved:>4.1} dB   {fall:.2} dB",
                arrived as f32 / 100.0
            );
            if away_db == 0.0 {
                assert!(high < 1.0, "{seed}: {high}");
            } else {
                assert!(arrived < 1_000, "{seed}, {away_db}: {arrived}");
                assert!(low > away_db - 3.0, "{seed}, {away_db}: {low}");
                assert!(high < away_db + 2.5, "{seed}, {away_db}: {high}");
            }
            assert!(high - low < 2.5, "{seed}, {away_db}: {low} to {high}");
            assert!(moved < 6.0, "{seed}, {away_db}: {moved}");
            assert!(fall < 1.0, "{seed}, {away_db}: {fall}");
        }
    }
    println!();
}

/// The line under which nothing is turned up is the gate's, and moves
/// with it while the chain runs: a calibration, or a hand on the gate's
/// threshold, reaches the stage like any other setting.
#[test]
fn a_calibration_while_the_chain_runs_moves_the_line_with_the_gate() {
    let fan = Macros::default().to_settings(&Calibration {
        noise_floor_db: -52.0,
        ..Calibration::default()
    });
    assert!(fan.gate.threshold_db > defaults().gate.threshold_db + 10.0);
    let len = 20 * FS as usize;
    let input = mixed(&TALK.at(13.0)[..len], &room(FS, len, -52.0, 5));
    // Built for that room, and built for a quiet one and told later.
    let built = hear(FS, &with_leveller(fan), &input);
    let mut chain = VoiceChain::new(FS, &with_leveller(defaults()));
    chain.set_settings(&with_leveller(fan));
    let told = hear_on(&mut chain, &input, BLOCK);
    // Left with the line of the quiet room, the fan is turned up in
    // every pause.
    let untold = hear(FS, &with_leveller(defaults()), &input);
    let turned_up = |heard: &Heard| {
        heard.meters[1_200..]
            .iter()
            .filter(|meters| meters.leveller_db > 0.0)
            .count()
    };
    println!(
        "Blocks of 800 in which something is turned up: {} built for the room, {} told while \
         running, {} with the line of a quiet room\n",
        turned_up(&built),
        turned_up(&told),
        turned_up(&untold)
    );
    assert_eq!(turned_up(&told), turned_up(&built));
    assert!(turned_up(&untold) > turned_up(&built) + 50);
    // After the first seconds, in which the filters of the two differ,
    // they do the same.
    for (one, other) in told.meters[1_200..].iter().zip(&built.meters[1_200..]) {
        assert!((one.leveller_db - other.leveller_db).abs() < 0.01);
    }
}

/// Switched off and on again within the fiftieth of a second its gain
/// takes to go, the stage is on, and with all of it.
#[test]
fn switched_off_and_on_again_at_once_it_is_all_there() {
    let len = 12 * FS as usize;
    let input = mixed(&TALK.at(13.0)[..len], &room(FS, len, -70.0, 5));
    let on = with_leveller(defaults());
    for blocks_off in [1, 2, 3] {
        let mut chain = VoiceChain::new(FS, &on);
        let before = hear_on(&mut chain, &input, BLOCK);
        let gain = *before.held.last().unwrap();
        assert!(gain > 10.5, "{gain}");
        chain.set_settings(&defaults());
        hear_on(&mut chain, &input[..blocks_off * BLOCK], BLOCK);
        chain.set_settings(&on);
        let after = hear_on(&mut chain, &input, BLOCK);
        let most = most_gain(&after);
        assert!(most > 10.5, "off for {blocks_off} blocks: {most}");
    }
}

#[test]
fn switched_off_it_leaves_no_trace_at_any_rate() {
    for rate in SAMPLE_RATES.map(|rate| rate as f32) {
        let talk = talk(rate, 3.0, 7);
        let input = mixed(&talk.at(13.0), &room(rate, talk.samples.len(), -70.0, 5));
        let plain = defaults();
        // Numbers of its own that are as far out as they get, and the
        // switch off.
        let mut odd = plain;
        odd.leveller = LevellerSettings {
            enabled: false,
            max_gain_db: 18.0,
            bass_db: 6.0,
        };
        let (one, other) = (hear(rate, &plain, &input), hear(rate, &odd, &input));
        assert!(
            one.output
                .iter()
                .zip(&other.output)
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "{rate} Hz"
        );
        assert_eq!(most_gain(&other), 0.0);
        // On or off, the chain is as late as it was.
        let on = with_leveller(plain);
        assert_eq!(on.latency_samples(rate), plain.latency_samples(rate));
        assert_eq!(
            VoiceChain::new(rate, &on).latency_samples(),
            VoiceChain::new(rate, &plain).latency_samples()
        );
    }
}

/// The stage looks no way ahead: what it turns up leaves the chain at the
/// same moment as it does without it.
#[test]
fn it_does_not_delay_the_signal() {
    for rate in [16_000.0, 44_100.0, FS] {
        let talk = talk(rate, 8.0, 7);
        let input = mixed(&talk.at(13.0), &room(rate, talk.samples.len(), -70.0, 5));
        let without = hear(rate, &defaults(), &input);
        let with = hear(rate, &with_leveller(defaults()), &input);
        assert!(most_gain(&with) > 9.0, "{rate} Hz");
        // The lag at which the two are most alike.
        let half = input.len() / 2;
        let alike = |lag: isize| -> f64 {
            (half..input.len() - 100)
                .map(|n| {
                    let shifted = (n as isize + lag) as usize;
                    f64::from(with.output[shifted]) * f64::from(without.output[n])
                })
                .sum()
        };
        let best = (-50..=50)
            .max_by(|&a, &b| alike(a).total_cmp(&alike(b)))
            .unwrap();
        assert_eq!(best, 0, "{rate} Hz");
    }
}

#[test]
fn it_follows_at_other_rates_as_at_48_khz() {
    println!(
        "A voice that gets 13 dB quieter, at other rates (dB against the calibrated distance):"
    );
    println!(
        "  rate        far, without   far, with   most gain   gain at the calibrated distance"
    );
    for rate in [8_000.0, 16_000.0, 44_100.0, 96_000.0] {
        let talk = talk(rate, 34.0, 7);
        let walked = walked(&talk, rate, &defaults(), 13.0, -70.0);
        let without = worst(&walked.rows, |row| row.without, FAR_S + 6..BACK_S);
        let with = worst(&walked.rows, |row| row.with, FAR_S + 6..BACK_S);
        let (gain, stray) = (most_gain(&walked.with), most_gain(&walked.reference));
        println!(
            "  {rate:>6} Hz   {without:>+6.1}         {with:>+6.1}      {gain:>5.1}       {stray:.2}"
        );
        assert!(without < -7.5, "{rate} Hz: {without}");
        assert!(with.abs() < 1.0, "{rate} Hz: {with}");
        assert!((10.5..=14.0).contains(&gain), "{rate} Hz: {gain}");
        assert!(stray < 0.5, "{rate} Hz: {stray}");
        assert!(worst(&walked.rows, |row| row.with, BACK_S..END_S).abs() < 1.5);
    }
    println!();
}

#[test]
fn the_result_does_not_depend_on_the_size_of_the_blocks() {
    let len = 10 * FS as usize;
    let input = mixed(&TALK.at(13.0)[..len], &room(FS, len, -70.0, 5));
    let settings = with_leveller(defaults());
    let reference = hear_on(&mut VoiceChain::new(FS, &settings), &input, BLOCK);
    assert!(most_gain(&reference) > 9.0);
    for block in [1, 64, 441, 1_024] {
        let heard = hear_on(&mut VoiceChain::new(FS, &settings), &input, block);
        assert!(heard.output == reference.output, "blocks of {block}");
    }
}

#[test]
fn without_noise_suppression_the_network_still_listens() {
    let mut settings = with_leveller(defaults());
    settings.denoise.enabled = false;
    let len = 16 * FS as usize;
    let input = mixed(&TALK.at(13.0)[..len], &room(FS, len, -70.0, 5));
    let heard = hear(FS, &settings, &input);
    // The voice is followed as with the suppression ...
    let gain = most_gain(&heard);
    assert!((10.5..=14.0).contains(&gain), "{gain}");
    // ... and the display of speech works.
    let sure = heard
        .meters
        .iter()
        .filter(|meters| meters.voice > 0.9)
        .count();
    assert!(sure > heard.meters.len() / 4, "{sure}");
    // It costs no delay: the signal goes around the network.
    assert_eq!(
        settings.latency_samples(FS),
        crate::limiter::latency_samples(FS)
    );
    let mut chain = VoiceChain::new(FS, &settings);
    assert_eq!(chain.latency_samples(), crate::limiter::latency_samples(FS));

    // Switched on while the chain runs, it is the same.
    settings.leveller.enabled = false;
    chain.set_settings(&settings);
    let before = hear_on(&mut chain, &input[..len / 4], BLOCK);
    assert_eq!(most_gain(&before), 0.0);
    assert!(before.meters.iter().all(|meters| meters.voice == 0.0));
    settings.leveller.enabled = true;
    chain.set_settings(&settings);
    let after = hear_on(&mut chain, &input, BLOCK);
    assert!((10.5..=14.0).contains(&most_gain(&after)));
}

/// While the noise suppression is faded out of the path, the sound in
/// front of it that the leveller is shown goes the same way as the
/// signal: from the one the suppression held back to the one that comes
/// in. A tone that begins as the suppression is switched off is not yet
/// in what was held back; the leveller hears it come in with the fade.
#[test]
fn the_sound_in_front_of_the_suppression_fades_with_the_suppression() {
    let on = with_leveller(defaults());
    let mut off = on;
    off.denoise.enabled = false;
    let delay = crate::denoise::latency_samples(FS);
    let tone = sine(1_000.0, 0.05, FS, BLOCK / 2);
    // Half of the fade, which is shorter than the suppression's delay.
    assert!(tone.len() < delay);
    let mut chain = VoiceChain::new(FS, &on);
    hear_on(&mut chain, &vec![0.0; FS as usize], BLOCK);
    let silent = chain.leveller().sound_db();
    chain.set_settings(&off);
    hear_on(&mut chain, &tone, BLOCK);
    let fading = chain.leveller().sound_db();
    // Left switched on, the stage is still shown what was held back.
    let mut chain = VoiceChain::new(FS, &on);
    hear_on(&mut chain, &vec![0.0; FS as usize], BLOCK);
    hear_on(&mut chain, &tone, BLOCK);
    let held_back = chain.leveller().sound_db();
    println!(
        "The sound the leveller is shown: {silent:.0} dBFS in silence; 5 ms into a tone at \
         -29 dBFS {held_back:.0} dBFS behind the suppression and {fading:.0} dBFS while it is \
         faded out\n"
    );
    assert!(silent < -120.0, "{silent}");
    assert!(held_back < -120.0, "{held_back}");
    assert!((-60.0..-40.0).contains(&fading), "{fading}");
}

/// Without the network there is nobody to say what is speech, and
/// without that the stage does not move.
#[test]
fn at_a_rate_without_noise_suppression_it_holds_still() {
    const RATE: f32 = 50_000.0;
    assert!(!supports(RATE));
    let talk = talk(RATE, 8.0, 7);
    let input = mixed(&talk.at(13.0), &room(RATE, talk.samples.len(), -70.0, 5));
    let with = hear(RATE, &with_leveller(defaults()), &input);
    let without = hear(RATE, &defaults(), &input);
    assert_eq!(most_gain(&with), 0.0);
    assert!(with.output == without.output);
}

/// White noise with the spectrum tilted towards the bass by 3 dB an
/// octave, at `level_db` (RMS): the sum of three smoothed copies of it.
fn pink(level_db: f32, len: usize, seed: u32) -> Vec<f32> {
    let mut bands = [0.0_f32; 3];
    let mut hiss: Vec<f32> = noise(1.0, len, seed)
        .iter()
        .map(|&white| {
            bands[0] = 0.997_65 * bands[0] + white * 0.099_046;
            bands[1] = 0.963 * bands[1] + white * 0.296_516_4;
            bands[2] = 0.57 * bands[2] + white * 1.052_691_3;
            bands.iter().sum::<f32>() + white * 0.184_8
        })
        .collect();
    let scale = db_to_lin(level_db) / rms(&hiss);
    for sample in &mut hiss {
        *sample *= scale;
    }
    hiss
}

/// What is not a voice: a figure for each of what the network makes of
/// it and what the stage does, with the settings as they come and with
/// the noise suppression switched off (where the stage hears the sound
/// as it is). The network is sure of some of them. None is followed:
/// they do not come in words.
#[test]
fn what_is_not_a_voice_is_not_followed() {
    let len = 20 * FS as usize;
    let quiet = db_to_lin(-13.0);
    let chord: Vec<f32> = (0..len)
        .map(|n| {
            [220.0, 277.2, 329.6, 440.0]
                .iter()
                .map(|hz| 0.04 * (std::f32::consts::TAU * hz * n as f32 / FS).sin())
                .sum::<f32>()
                * quiet
        })
        .collect();
    // Keys: a click of 3 ms every 170 ms.
    let keys: Vec<f32> = noise(0.3, len, 3)
        .iter()
        .enumerate()
        .map(|(n, x)| if n % 8_160 < 144 { x * quiet } else { 0.0 })
        .collect();
    let hiss = |level_db: f32| noise(db_to_lin(level_db) * 1.732, len, 9);
    let signals: [(&str, Vec<f32>); 15] = [
        ("silence", vec![0.0; len]),
        ("quiet room, -70 dBFS", room(FS, len, -70.0, 5)),
        ("fan, -55 dBFS", room(FS, len, -55.0, 5)),
        ("fan, -40 dBFS", room(FS, len, -40.0, 5)),
        ("hiss, -50 dBFS", hiss(-50.0)),
        ("hiss, -46 dBFS", hiss(-46.0)),
        ("hiss, -44 dBFS", hiss(-44.0)),
        ("hiss, -40 dBFS", hiss(-40.0)),
        ("hiss, -36 dBFS", hiss(-36.0)),
        ("pink noise, -45 dBFS", pink(-45.0, len, 9)),
        ("pink noise, -35 dBFS", pink(-35.0, len, 9)),
        ("tone of 300 Hz, -40 dBFS", sine(300.0, 0.014, FS, len)),
        ("tone of 440 Hz, -35 dBFS", sine(440.0, 0.025, FS, len)),
        ("held chord, -37 dBFS", chord),
        ("typing", keys),
    ];
    let mut bare = with_leveller(defaults());
    bare.denoise.enabled = false;
    println!("What is not a voice, 48 kHz, twenty seconds each:");
    println!(
        "  signal                      taken for speech   most gain   most gain without the \
         noise suppression"
    );
    let mut sure_of = 0;
    for (name, signal) in &signals {
        let input = mixed(signal, &room(FS, len, -75.0, 6));
        let heard = hear(FS, &with_leveller(defaults()), &input);
        let sure = heard
            .meters
            .iter()
            .filter(|meters| meters.voice >= 0.9)
            .count();
        let share = 100.0 * sure as f32 / heard.meters.len() as f32;
        sure_of += usize::from(share > 50.0);
        let (gain, gain_bare) = (most_gain(&heard), most_gain(&hear(FS, &bare, &input)));
        println!("  {name:<26}  {share:>5.1} % of blocks   {gain:.2} dB     {gain_bare:.2} dB");
        assert_eq!(gain, 0.0, "{name}");
        assert_eq!(gain_bare, 0.0, "{name}");
    }
    // The network alone would not have done: it takes some of these for
    // speech most of the time.
    assert!(sure_of >= 2, "{sure_of}");
    println!();
}

/// Where the network's ear ends, and the stage's with it: what the
/// network takes for a voice and comes in words is followed like one, up
/// to the limit. Another voice does, and so does music whose notes end
/// as words do: of the two tunes here, the same eight plucked notes, the
/// one whose notes ring on is left alone and the one whose notes die
/// away is followed. (The speaker's own voice takes the gain back with
/// its first syllable.)
#[test]
fn what_the_network_takes_for_a_voice_is_followed_like_one() {
    let len = 10 * FS as usize;
    // Plucked notes, a tune of eight: harmonics that die away, by
    // `decay` times 8.7 dB a second.
    let tune = |decay: f32| -> Vec<f32> {
        (0..len)
            .map(|n| {
                let note = n / 14_400;
                let hz = [196.0, 220.0, 247.0, 262.0, 294.0, 262.0, 247.0, 220.0][note % 8];
                let since = (n % 14_400) as f32 / FS;
                (1..=6)
                    .map(|harmonic| {
                        let phase = std::f32::consts::TAU * hz * harmonic as f32 * since;
                        0.03 / harmonic as f32 * phase.sin()
                    })
                    .sum::<f32>()
                    * (-since * decay).exp()
            })
            .collect()
    };
    // Whether each is followed.
    let signals: [(&str, Vec<f32>, bool); 3] = [
        (
            "somebody else, 20 dB under",
            TALK.at(20.0)[..len].to_vec(),
            true,
        ),
        ("tune, notes ring on", tune(6.0), false),
        ("tune, notes die away", tune(12.0), true),
    ];
    println!("What the network can take for a voice, 48 kHz, ten seconds each:");
    println!("  signal                      level        taken for speech   most gain");
    for (name, signal, followed) in &signals {
        let input = mixed(signal, &room(FS, len, -75.0, 6));
        let heard = hear(FS, &with_leveller(defaults()), &input);
        let sure = heard
            .meters
            .iter()
            .filter(|meters| meters.voice >= 0.9)
            .count();
        let share = 100.0 * sure as f32 / heard.meters.len() as f32;
        let gain = most_gain(&heard);
        println!(
            "  {name:<26}  {:>5.1} dBFS   {share:>5.1} % of blocks   {gain:.2} dB",
            lin_to_db(rms(signal))
        );
        assert!(share > 10.0, "{name}: {share} %");
        assert!(gain <= 15.0, "{name}: {gain} dB");
        assert_eq!(gain > 10.0, *followed, "{name}: {gain} dB");
    }
    println!();
}

/// Typing at about -36 dBFS: a key every 0.15 to 0.35 s, each a click of
/// 3 ms and under it a thump (a tone between 110 and 230 Hz, as strong
/// as the click) that takes `thump_s` seconds to die away.
fn typing(rate: f32, len: usize, thump_s: f32) -> Vec<f32> {
    let dice = noise(1.0, len, 3);
    let mut keys = vec![0.0_f32; len];
    let mut at = rate as usize / 4;
    let mut key = 0;
    let ringing = (8.0 * thump_s * rate) as usize;
    while at + ringing < len {
        // Three numbers of its own for each key.
        let roll = |which: usize| 0.5 + 0.5 * dice[3 * key + which];
        let strength = db_to_lin(-6.0 * roll(0));
        let hz = 110.0 + 120.0 * roll(1);
        for (n, sample) in keys[at..at + ringing].iter_mut().enumerate() {
            let seconds = n as f32 / rate;
            let click = if seconds < 0.003 { dice[at + n] } else { 0.0 };
            let thump = (-seconds / thump_s).exp() * (std::f32::consts::TAU * hz * seconds).sin();
            *sample += strength * (click + thump);
        }
        at += ((0.15 + 0.2 * roll(2)) * rate) as usize;
        key += 1;
    }
    let scale = db_to_lin(-36.0) / rms(&keys);
    keys.iter().map(|sample| sample * scale).collect()
}

/// Typing comes in pieces far shorter than a word's time, so the word
/// rule has nothing to say about it: what the network makes of a key
/// decides. Keys whose thump is over within a hundredth of a second it
/// does not take for speech, and four minutes of them at 16 kHz leave
/// the gain alone. A thump that takes longer to die away is a low tone
/// that begins and ends, which is what a syllable is: the network takes
/// it for one, and the stage follows it as far as its level asks for.
#[test]
fn keys_that_click_are_left_alone_and_keys_that_thump_are_taken_for_a_voice() {
    // How long the thump lasts, the rate, for how many seconds, and
    // whether such typing is followed.
    const TYPINGS: [(f32, f32, usize, bool); 4] = [
        (0.012, 16_000.0, 240, false),
        (0.012, FS, 60, false),
        (0.06, 16_000.0, 60, true),
        (0.06, FS, 60, true),
    ];
    let mut ways = Vec::new();
    for typing in TYPINGS {
        for suppressed in [true, false] {
            ways.push((typing, suppressed));
        }
    }
    let heard = on_a_few_cores(&ways, |&((thump_s, rate, seconds, _), suppressed)| {
        let len = seconds * rate as usize;
        let input = mixed(&typing(rate, len, thump_s), &room(rate, len, -75.0, 6));
        let mut settings = with_leveller(defaults());
        settings.denoise.enabled = suppressed;
        let heard = hear(rate, &settings, &input);
        let sure = heard
            .meters
            .iter()
            .filter(|meters| meters.voice >= 0.9)
            .count();
        let first = heard.held.iter().position(|&gain| gain > 0.0);
        (
            100.0 * sure as f32 / heard.meters.len() as f32,
            heard.held.iter().copied().fold(0.0, f32::max),
            first.map_or("never".into(), |block| format!("after {} s", block / 100)),
        )
    });
    println!("Typing alone at -36 dBFS:");
    println!(
        "  thump dies away in   rate       for     noise suppression   taken for speech    most \
         gain   first"
    );
    for (((thump_s, rate, seconds, followed), suppressed), (sure, gain, first)) in
        ways.iter().copied().zip(heard)
    {
        println!(
            "  {:>4.0} ms              {rate:>5} Hz   {seconds:>3} s   {:<17}   {sure:>4.1} % of \
             blocks    {gain:>5.2} dB    {first}",
            thump_s * 1e3,
            if suppressed { "on" } else { "off" }
        );
        let name = format!("{thump_s} s, {rate} Hz, {suppressed}");
        if followed {
            assert!(sure > 10.0, "{name}: {sure} %");
            assert!(gain > 10.0, "{name}: {gain} dB");
        } else {
            assert!(sure < 5.0, "{name}: {sure} %");
            assert_eq!(gain, 0.0, "{name}");
        }
    }
    println!();
}

/// A second of typing whose keys click and do not thump, which the
/// network does not take for speech (see the test above), at `level_db`
/// (RMS over the second).
fn a_second_of_typing(level_db: f32) -> Vec<f32> {
    let second = FS as usize;
    // The first key comes after a quarter of a second.
    let keys = &typing(FS, 5 * second / 4, 0.012)[second / 4..];
    let scale = db_to_lin(level_db) / rms(keys);
    keys.iter().map(|sample| sample * scale).collect()
}

/// What a sound in a pause did to the gain a voice from afar had got.
struct Disturbed {
    /// In how many of a hundred blocks, from the sound to the end of the
    /// pause, the network was sure to hear speech.
    taken_for_speech: f32,
    /// The gain the stage had settled on before the sound, and how much
    /// of it was gone at the end of the pause, in dB.
    before: f32,
    lost: f32,
    /// After how many seconds of the voice talking on the gain was within
    /// 2.5 dB of what it had been (never, if it was not before the voice
    /// ends, some twenty seconds on).
    back_s: f32,
}

/// `voice` from 13 dB away, which pauses after twelve seconds for four
/// seconds longer than it would have, with `sound` a second and a half
/// into the pause, and then talks on to its end.
fn disturbed(voice: &Talk, sound: &[f32], suppressed: bool) -> Disturbed {
    let second = FS as usize;
    let spoken = voice.spoken();
    // The first moment after twelve seconds with nothing said for a
    // fifth of a second around it.
    let at = (12 * second..voice.samples.len())
        .find(|&n| !spoken[n - second / 10..n + second / 10].contains(&true))
        .unwrap();
    let pause = 4 * second;
    let far = voice.at(13.0);
    let mut input = far[..at].to_vec();
    input.resize(at + pause, 0.0);
    input.extend_from_slice(&far[at..]);
    let sound_at = at + 3 * second / 2;
    for (sample, x) in input[sound_at..].iter_mut().zip(sound) {
        *sample += x;
    }
    // Where the voice goes on.
    let next = voice
        .syllables
        .iter()
        .map(|&(start, _)| start)
        .find(|&start| start >= at)
        .unwrap();
    let settings = up_to_the_gate(suppressed);
    let heard = hear(
        FS,
        &settings,
        &mixed(&input, &room(FS, input.len(), -70.0, 5)),
    );
    // The blocks in which the chain puts out the sound and what follows
    // it in the pause, and the one in which the voice is there again.
    let block = |n: usize| (n + settings.latency_samples(FS)) / BLOCK;
    let (from, to) = (block(sound_at), block(next + pause));
    let before = heard.held[from - 1];
    let sure = heard.meters[from..to]
        .iter()
        .filter(|meters| meters.voice >= 0.9)
        .count();
    let back = heard.held[to..]
        .iter()
        .position(|&gain| gain >= before - 2.5);
    Disturbed {
        taken_for_speech: 100.0 * sure as f32 / (to - from) as f32,
        before,
        lost: before - heard.held[to - 1],
        back_s: back.map_or(f32::INFINITY, |blocks| blocks as f32 / 100.0),
    }
}

/// Where "it keeps its gain through pauses" ends. Gain that is too much
/// has to go at once when the speaker comes close again, so the stage
/// gives it back at the first fiftieth of a second that is louder than
/// the voice it has been following ever is, and does not ask the network
/// whose sound that is. Whatever sounds in a pause of the voice from afar
/// and is louder than that voice therefore takes gain away as the voice
/// from close by would: typing, a cough, a cup that is put down. Here it
/// is a second of typing that the network does not take for speech, from
/// 6 dB under the level at which the voice arrives to 10 dB over it. The
/// voice gets the gain again by talking on, as slowly as it got it at
/// first.
#[test]
fn typing_in_a_pause_that_is_louder_than_the_voice_from_afar_takes_gain_back() {
    const OVER_DB: [f32; 5] = [-6.0, 0.0, 3.0, 6.0, 10.0];
    let voices = [("plain", &*TALK), ("lively", &*LIVELY)];
    let mut ways = Vec::new();
    for suppressed in [true, false] {
        for voice in 0..voices.len() {
            ways.push((suppressed, voice));
        }
    }
    let mut pauses = Vec::new();
    for &way in &ways {
        for over_db in OVER_DB {
            pauses.push((way, over_db));
        }
    }
    let made = on_a_few_cores(&pauses, |&((suppressed, voice), over_db)| {
        let typing = a_second_of_typing(NOMINAL_SPEECH_DB - 13.0 + over_db);
        disturbed(voices[voice].1, &typing, suppressed)
    });
    println!("A second of typing in a pause of a voice 13 dB away (-37 dBFS), 48 kHz:");
    println!(
        "  noise suppression   voice    typing against the voice   taken for speech   gain      \
         lost      within 2.5 dB of it again after"
    );
    for (&((suppressed, voice), over_db), made) in pauses.iter().zip(&made) {
        // A gain that has not gone that far has nothing to come back
        // from.
        let back = if made.lost > 2.5 {
            format!("{:.1} s", made.back_s)
        } else {
            String::new()
        };
        println!(
            "  {:<17}   {:<6}   {over_db:>+3} dB                     {:.1} % of blocks    {:>4.1} dB   \
             {:>4.1} dB   {back}",
            if suppressed { "on" } else { "off" },
            voices[voice].0,
            made.taken_for_speech,
            made.before,
            made.lost
        );
    }
    println!();
    for (&(suppressed, voice), made) in ways.iter().zip(made.chunks(OVER_DB.len())) {
        let name = format!("{suppressed}, {}", voices[voice].0);
        // The voice had its gain, and the network took next to none of
        // the typing for speech.
        for made in made {
            assert!(made.before > 10.5, "{name}: {}", made.before);
            let sure = made.taken_for_speech;
            assert!(sure < 2.0, "{name}: {sure} %");
        }
        let lost: Vec<f32> = made.iter().map(|made| made.lost).collect();
        // Typing that is quieter than the voice takes nothing, ...
        assert_eq!(lost[0], 0.0, "{name}");
        // ... typing as loud as the voice only without the noise
        // suppression, which takes some of every click away, ...
        let most = if suppressed { 0.5 } else { 4.5 };
        assert!(lost[1] < most, "{name}: {lost:?}");
        // ... and the louder it is, the more: 6 dB over the voice a
        // quarter of the gain and more, 10 dB over it most of it.
        let more = lost.windows(2).all(|pair| pair[1] >= pair[0]);
        assert!(more, "{name}: {lost:?}");
        assert!((3.0..10.5).contains(&lost[3]), "{name}: {lost:?}");
        assert!(lost[4] > 7.0, "{name}: {lost:?}");
        // Never all of it: what is louder than the calibrated voice
        // counts as that, and around no gain at all there are 2.5 dB of
        // play.
        let left = made[4].before - lost[4];
        assert!(left > 2.4, "{name}: {left} dB");
        // The voice gets back what went, in seconds and not at once.
        for made in made.iter().filter(|made| made.lost > 2.5) {
            let back = made.back_s;
            assert!((3.0..12.0).contains(&back), "{name}: {back} s");
        }
    }
}

/// The price of the word rule: for a word to be seen beginning and
/// ending, the voice has to stand 10 dB above what does neither, the
/// noise of the room, in front of the noise suppression. Its quieter
/// syllables do not, where its level just does: a voice 12 dB above the
/// noise is made up for in full, one 10 dB above it for the most part.
/// Two voices 13 dB away (at -37 dBFS) in front of a fan, with the noise
/// suppression and without: the gain once the stage has heard fourteen
/// seconds of them, and how the voice left the chain against the same
/// voice from close by in the same noise.
#[test]
fn a_voice_is_followed_while_it_stands_10_db_above_the_noise_of_the_room() {
    const FANS_DB: [f32; 6] = [-57.0, -52.0, -49.0, -47.0, -45.0, -42.0];
    let second = FS as usize;
    let len = 34 * second;
    let voices = [("plain", &*TALK), ("lively", &*LIVELY)];
    let mut rooms = Vec::new();
    for suppressed in [true, false] {
        for fan_db in FANS_DB {
            for voice in 0..voices.len() {
                rooms.push((suppressed, fan_db, voice));
            }
        }
    }
    // The lowest and the highest gain from fourteen seconds on, and the
    // level of what was spoken from then on against the close voice.
    let heard = on_a_few_cores(&rooms, |&(suppressed, fan_db, voice)| {
        let talk = voices[voice].1;
        let fan = room(FS, len, fan_db, 5);
        let mut settings = defaults();
        settings.denoise.enabled = suppressed;
        let delay = settings.latency_samples(FS);
        let close = hear(FS, &settings, &mixed(&talk.samples[..len], &fan));
        let far = hear(
            FS,
            &with_leveller(settings),
            &mixed(&talk.at(13.0)[..len], &fan),
        );
        let level = |heard: &Heard| spoken_level(talk, &heard.output, delay, 14 * second, len);
        let (low, high) = far.held[1_400..]
            .iter()
            .fold((f32::MAX, 0.0_f32), |(low, high), &gain| {
                (low.min(gain), high.max(gain))
            });
        (low, high, level(&far) - level(&close))
    });
    println!("A voice 13 dB away (-37 dBFS) in front of a fan, 48 kHz:");
    println!(
        "  noise suppression   fan         under the voice   voice    gain               against \
         the close voice"
    );
    for (&(suppressed, fan_db, voice), &(low, high, level)) in rooms.iter().zip(&heard) {
        let under = NOMINAL_SPEECH_DB - 13.0 - fan_db;
        println!(
            "  {:<17}   {fan_db} dBFS    {under:>2} dB             {:<6}   {low:>4.1} to {high:>4.1} dB   \
             {level:>+5.1} dB",
            if suppressed { "on" } else { "off" },
            voices[voice].0
        );
        let name = format!("{suppressed}, {fan_db} dBFS, {}", voices[voice].0);
        if under >= 12.0 {
            // Followed, as in a quiet room.
            assert!(low > 10.5 && high < 14.0, "{name}: {low} to {high} dB");
            assert!(level.abs() < 1.0, "{name}: {level} dB");
        } else if under >= 10.0 {
            // Followed for the most part.
            assert!(low > 9.5 && high < 14.0, "{name}: {low} to {high} dB");
            assert!(level.abs() < 1.5, "{name}: {level} dB");
        } else if under <= 5.0 {
            // Not followed at all.
            assert_eq!(high, 0.0, "{name}");
        }
    }
    println!();
}

/// Does `job` for every one of `items` on a few cores, and returns what
/// came of each, in their order. Some of these tests listen to hours of
/// sound. No more than four at a time: the tests run side by side as it
/// is, and more would only be in the way of each other and of the test
/// that takes times.
fn on_a_few_cores<T: Sync, R: Send>(items: &[T], job: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get());
    let mut done: Vec<(usize, R)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..cores.min(4).min(items.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            break done;
                        };
                        done.push((index, job(item)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect()
    });
    done.sort_by_key(|&(index, _)| index);
    done.into_iter().map(|(_, result)| result).collect()
}

/// A sound that does not change: what a room makes by itself.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Steady {
    Hiss,
    Pink,
    Fan,
    /// A tone of that many Hz.
    Tone(f32),
    /// The hum of the mains: 100 Hz and its next two harmonics.
    Hum,
    /// Four tones held together, as on an organ.
    Chord,
}

impl Steady {
    /// `len` samples of it at `level_db` (RMS). `seed` chooses the noise.
    fn sound(self, rate: f32, level_db: f32, len: usize, seed: u32) -> Vec<f32> {
        let partials = |partials: &[(f32, f32)]| -> Vec<f32> {
            let mut sound: Vec<f32> = (0..len)
                .map(|n| {
                    partials
                        .iter()
                        .map(|(hz, share)| {
                            share * (std::f32::consts::TAU * hz * n as f32 / rate).sin()
                        })
                        .sum()
                })
                .collect();
            let scale = db_to_lin(level_db) / rms(&sound);
            for sample in &mut sound {
                *sample *= scale;
            }
            sound
        };
        match self {
            Self::Hiss => noise(db_to_lin(level_db) * 1.732, len, seed),
            Self::Pink => pink(level_db, len, seed),
            Self::Fan => room(rate, len, level_db, seed),
            Self::Tone(hz) => partials(&[(hz, 1.0)]),
            Self::Hum => partials(&[(100.0, 1.0), (200.0, 0.5), (300.0, 0.25)]),
            Self::Chord => partials(&[(220.0, 1.0), (277.2, 1.0), (329.6, 1.0), (440.0, 1.0)]),
        }
    }
}

/// How a sound comes and goes.
#[derive(Clone, Copy, Debug)]
enum Lasts {
    /// It does not.
    Always,
    /// On for so many seconds and off for so many, by turns, switched
    /// within 5 ms.
    Bursts(f32, f32),
    /// It swells and dies away within so many seconds, as something that
    /// passes by does, every so many seconds.
    Swells(f32, f32),
    /// It grows by so many dB within so many seconds, evenly in dB, and
    /// is cut off within 5 ms; then there is nothing for so many seconds.
    Grows(f32, f32, f32),
    /// The same, but instead of being cut off it falls as slowly as it
    /// grew.
    GrowsAndFalls(f32, f32, f32),
}

impl Lasts {
    /// How much of the sound there is so many seconds after it began, as
    /// a share of its amplitude.
    fn share(self, seconds: f32) -> f32 {
        match self {
            Self::Always => 1.0,
            Self::Bursts(on, off) => {
                let since = seconds % (on + off);
                (since / 0.005).min((on - since) / 0.005).clamp(0.0, 1.0)
            }
            Self::Swells(swell, every) => {
                let since = (seconds % every).min(swell);
                0.5 - 0.5 * (std::f32::consts::TAU * since / swell).cos()
            }
            Self::Grows(db, grows, off) => {
                let since = seconds % (grows + off);
                let to_go = (1.0 - since / grows).max(0.0);
                db_to_lin(-db * to_go) * (to_go * grows / 0.005).min(1.0)
            }
            Self::GrowsAndFalls(db, grows, off) => {
                let since = seconds % (2.0 * grows + off);
                let from_the_top = (1.0 - since / grows).abs();
                if from_the_top < 1.0 {
                    db_to_lin(-db * from_the_top)
                } else {
                    0.0
                }
            }
        }
    }
}

/// One sound, steady while it lasts, and how the chain is to hear it.
#[derive(Clone, Copy)]
struct Alone {
    sound: Steady,
    lasts: Lasts,
    rate: f32,
    level_db: f32,
    seed: u32,
    /// Whether the noise suppression is on.
    suppressed: bool,
    seconds: usize,
}

/// What the leveller made of a sound that was alone.
#[derive(Clone, Copy)]
struct Made {
    /// In how many of a hundred blocks the network was sure to hear
    /// speech.
    taken_for_speech: f32,
    /// The largest gain the stage settled on, and the largest it applied,
    /// in dB.
    held: f32,
    applied: f32,
}

/// The settings as they come with the leveller on, up to the gate: what
/// stands behind that the leveller does not hear, and without it the
/// chain takes half the time.
fn up_to_the_gate(suppressed: bool) -> Settings {
    let mut settings = with_leveller(defaults());
    settings.denoise.enabled = suppressed;
    settings.eq.enabled = false;
    settings.compressor.enabled = false;
    settings.deesser.enabled = false;
    settings.limiter.enabled = false;
    settings
}

impl Alone {
    /// What the chain made of it, up to the gate.
    fn listened_to(&self) -> Heard {
        let len = self.seconds * self.rate as usize;
        let mut sound = self.sound.sound(self.rate, self.level_db, len, self.seed);
        for (n, sample) in sound.iter_mut().enumerate() {
            *sample *= self.lasts.share(n as f32 / self.rate);
        }
        let input = mixed(&sound, &room(self.rate, len, -75.0, 6));
        hear(self.rate, &up_to_the_gate(self.suppressed), &input)
    }

    fn heard(&self) -> Made {
        let heard = self.listened_to();
        let sure = heard
            .meters
            .iter()
            .filter(|meters| meters.voice >= 0.9)
            .count();
        Made {
            taken_for_speech: 100.0 * sure as f32 / heard.meters.len() as f32,
            held: heard.held.iter().copied().fold(0.0, f32::max),
            applied: most_gain(&heard),
        }
    }

    fn name(&self) -> String {
        let lasts = match self.lasts {
            Lasts::Always => String::new(),
            lasts => format!(" in {lasts:?}"),
        };
        format!(
            "{:?}{lasts} at {} dBFS, seed {}, {} Hz, noise suppression {}",
            self.sound,
            self.level_db,
            self.seed,
            self.rate,
            if self.suppressed { "on" } else { "off" }
        )
    }
}

/// Those of `sounds` that were turned up, and by how much.
fn turned_up(sounds: &[Alone], made: &[Made]) -> Vec<String> {
    sounds
        .iter()
        .zip(made)
        .map(|(sound, made)| (sound, made.held.max(made.applied)))
        .filter(|(_, gain)| *gain > 0.0)
        .map(|(sound, gain)| format!("{}: {gain:.2} dB", sound.name()))
        .collect()
}

/// What the two tests below say when they fail: which sound was turned
/// up, heard which way, and by how much. A gain that was only applied
/// counts as much as one that was held.
#[test]
fn a_sound_that_was_turned_up_is_named_with_the_way_it_was_heard() {
    let tone = Alone {
        sound: Steady::Tone(440.0),
        lasts: Lasts::Always,
        rate: 16_000.0,
        level_db: -35.0,
        seed: 4,
        suppressed: false,
        seconds: 1,
    };
    let noise = Alone {
        sound: Steady::Pink,
        lasts: Lasts::Bursts(10.0, 5.0),
        rate: FS,
        suppressed: true,
        ..tone
    };
    let left_alone = Made {
        taken_for_speech: 50.0,
        held: 0.0,
        applied: 0.0,
    };
    let held = Made {
        held: 3.25,
        ..left_alone
    };
    let applied = Made {
        applied: 0.5,
        ..left_alone
    };
    assert_eq!(
        turned_up(
            &[tone, noise, tone, noise],
            &[held, left_alone, left_alone, applied]
        ),
        [
            "Tone(440.0) at -35 dBFS, seed 4, 16000 Hz, noise suppression off: 3.25 dB",
            "Pink in Bursts(10.0, 5.0) at -35 dBFS, seed 4, 48000 Hz, noise suppression on: 0.50 dB",
        ]
    );
    assert_eq!(
        turned_up(&[tone, noise], &[left_alone, left_alone]),
        [""; 0]
    );
}

/// The seeds of the noises.
const SEEDS: [u32; 3] = [9, 4, 77];

/// The hours of sound in `sounds`.
fn hours(sounds: &[Alone]) -> f32 {
    sounds.iter().map(|sound| sound.seconds).sum::<usize>() as f32 / 3_600.0
}

/// The claim of the word rule, tried where it failed. While the stage
/// looked for the ends of words behind the noise suppression, it took a
/// noise that the network let through and took away by turns for words,
/// and turned it up. These are the ten pink noises it turned up then,
/// alone for four minutes with the settings as they come, out of three
/// seeds at each level from -40 to -35 dBFS: six at 48 kHz (by 1.0 to
/// 9.1 dB, the first after 10 s and the last after 190 s) and four at
/// 16 kHz (by 0.3 to 2.2 dB). In front of the suppression such a noise is
/// steady, and that is where the stage looks now.
#[test]
fn a_noise_the_suppression_lets_through_by_turns_is_not_turned_up() {
    const TURNED_UP_BEFORE: [(f32, f32, u32); 10] = [
        (FS, -39.0, 4),
        (FS, -38.0, 4),
        (FS, -38.0, 77),
        (FS, -37.0, 9),
        (FS, -37.0, 77),
        (FS, -36.0, 77),
        (16_000.0, -39.0, 77),
        (16_000.0, -38.0, 4),
        (16_000.0, -37.0, 9),
        (16_000.0, -37.0, 4),
    ];
    let noises = TURNED_UP_BEFORE.map(|(rate, level_db, seed)| Alone {
        sound: Steady::Pink,
        lasts: Lasts::Always,
        rate,
        level_db,
        seed,
        suppressed: true,
        seconds: 240,
    });
    let started = Instant::now();
    let made = on_a_few_cores(&noises, Alone::heard);
    println!("Pink noise alone, four minutes each, with the noise suppression:");
    println!("  rate       level       seed   taken for speech    most gain");
    for (noise, made) in noises.iter().zip(&made) {
        println!(
            "  {:>5} Hz   {} dBFS    {:>2}     {:>3.0} % of blocks     {:.2} dB",
            noise.rate, noise.level_db, noise.seed, made.taken_for_speech, made.held
        );
    }
    println!(
        "  ({} noises, {:.1} hours of sound, heard in {:.0} s)\n",
        noises.len(),
        hours(&noises),
        started.elapsed().as_secs_f32()
    );
    assert_eq!(turned_up(&noises, &made), [""; 0]);
}

/// The claim itself: a sound that does not change is not turned up,
/// however long it lasts and whatever the network makes of it. Hiss, pink
/// noise and a fan at every level from -45 to -30 dBFS in steps of 1 dB,
/// each level with one of three seeds in turn; two tones and a hum in
/// turn at the same levels; a minute each.
///
/// There are four ways to hear each: with the noise suppression and
/// without, at 48 and at 16 kHz. All four for every sound at every level
/// for four minutes are more than a test run has time for, the one that
/// measures the coverage least of all (it was done once for the rule as
/// it stands, from -50 to -28 dBFS, in steps of 1 dB at 48 kHz and of
/// 2 dB at 44.1 and 16 kHz, and nothing was turned up). So the
/// ways take turns from level to level: every sound is heard each way at
/// four levels 4 dB apart, and every level each way. Pink noise at 48 kHz
/// with the noise suppression, which is where the stage went wrong, is
/// heard at every level; the ten noises it went wrong with are heard for
/// their four minutes in the test above.
#[test]
fn a_steady_sound_alone_is_never_turned_up() {
    const SOUNDS: [(&str, [Steady; 3]); 4] = [
        ("hiss", [Steady::Hiss; 3]),
        ("pink noise", [Steady::Pink; 3]),
        ("fan", [Steady::Fan; 3]),
        (
            "tones and hum",
            [Steady::Tone(300.0), Steady::Tone(440.0), Steady::Hum],
        ),
    ];
    // The rate, and whether the noise suppression is on.
    const WAYS: [(f32, bool); 4] = [(FS, true), (FS, false), (16_000.0, true), (16_000.0, false)];
    let mut sounds = Vec::new();
    for (kind, (_, kinds)) in SOUNDS.into_iter().enumerate() {
        for (step, level_db) in (-45..=-30).enumerate() {
            let sound = kinds[step % 3];
            let in_turn = (step + kind) % WAYS.len();
            for (way, (rate, suppressed)) in WAYS.into_iter().enumerate() {
                let always = sound == Steady::Pink && suppressed && rate == FS;
                if way == in_turn || always {
                    sounds.push(Alone {
                        sound,
                        lasts: Lasts::Always,
                        rate,
                        level_db: level_db as f32,
                        seed: SEEDS[step % 3],
                        suppressed,
                        seconds: 60,
                    });
                }
            }
        }
    }
    let started = Instant::now();
    let made = on_a_few_cores(&sounds, Alone::heard);
    println!("Steady sounds alone, -45 to -30 dBFS in steps of 1 dB:");
    println!(
        "  sound           rate       noise suppression   levels   taken for speech       most gain"
    );
    for (name, kinds) in SOUNDS {
        for (rate, suppressed) in WAYS {
            let heard: Vec<&Made> = sounds
                .iter()
                .zip(&made)
                .filter(|(sound, _)| {
                    kinds.contains(&sound.sound)
                        && sound.rate == rate
                        && sound.suppressed == suppressed
                })
                .map(|(_, made)| made)
                .collect();
            let least = heard
                .iter()
                .fold(f32::MAX, |least, made| least.min(made.taken_for_speech));
            let most = heard
                .iter()
                .fold(0.0_f32, |most, made| most.max(made.taken_for_speech));
            let gain = heard.iter().fold(0.0_f32, |gain, made| gain.max(made.held));
            println!(
                "  {name:<13}   {rate:>5} Hz   {:<17}   {:>6}   {least:>3.0} to {most:>3.0} % of blocks   \
                 {gain:.2} dB",
                if suppressed { "on" } else { "off" },
                heard.len()
            );
            // Every sound each way at four levels, and the pink noise
            // at 48 kHz with the noise suppression at all sixteen.
            let all = name == "pink noise" && suppressed && rate == FS;
            assert_eq!(heard.len(), if all { 16 } else { 4 }, "{name}");
        }
    }
    println!(
        "  ({} sounds, {:.1} hours of sound, heard in {:.0} s)\n",
        sounds.len(),
        hours(&sounds),
        started.elapsed().as_secs_f32()
    );
    assert_eq!(turned_up(&sounds, &made), [""; 0]);
}

/// The other half of the claim: a sound that lasts longer than a word
/// and then ends is not turned up either. While a sound's time was
/// counted in time taken for speech, it was: the network is sure of a
/// noise only now and then, and behind the noise suppression there is
/// nothing left to be sure of after a second, so that most noises had
/// been taken for speech for less than a word's time when they ended.
/// These are sounds that the stage turned up then, within the time given
/// here and by the gain given (measured with the rule as it was, on these
/// very signals): bursts of four lengths, swells, noises, tones and a
/// held chord, with the noise suppression and without, at 48 and at
/// 16 kHz, alone with the settings as they come.
#[test]
fn a_sound_that_lasts_longer_than_a_word_and_ends_is_not_turned_up() {
    use Lasts::{Bursts, Swells};
    use Steady::{Chord, Hiss, Hum, Pink, Tone};
    // The sound, how it comes and goes, the rate, the level, the seed,
    // whether the noise suppression is on, for how many seconds, and the
    // gain it got before.
    type Was = (Steady, Lasts, f32, f32, u32, bool, usize, f32);
    const TURNED_UP_BEFORE: [Was; 16] = [
        (Pink, Bursts(3.0, 2.0), FS, -42.0, 9, true, 30, 12.9),
        (Pink, Bursts(2.5, 2.5), FS, -32.0, 77, true, 30, 11.8),
        (Pink, Bursts(6.0, 2.0), FS, -38.0, 77, true, 30, 6.1),
        (Pink, Bursts(10.0, 5.0), FS, -44.0, 77, true, 45, 4.4),
        (Pink, Bursts(30.0, 10.0), FS, -34.0, 4, true, 45, 4.9),
        (Hiss, Bursts(3.0, 2.0), FS, -36.0, 9, true, 30, 9.5),
        (Hiss, Bursts(3.0, 2.0), FS, -36.0, 9, false, 30, 8.7),
        (Hum, Bursts(10.0, 5.0), FS, -36.0, 9, false, 45, 8.4),
        (Tone(300.0), Bursts(3.0, 2.0), FS, -40.0, 9, true, 45, 14.4),
        (Tone(440.0), Bursts(10.0, 5.0), FS, -35.0, 9, false, 30, 6.2),
        (Chord, Bursts(3.0, 2.0), 16_000.0, -42.0, 9, false, 30, 15.0),
        (Chord, Bursts(6.0, 2.0), 16_000.0, -44.0, 9, true, 45, 15.0),
        (Chord, Bursts(6.0, 2.0), 16_000.0, -44.0, 9, false, 45, 15.0),
        (Pink, Swells(6.0, 10.0), FS, -38.0, 77, true, 30, 10.7),
        (Pink, Swells(6.0, 10.0), FS, -38.0, 77, false, 30, 12.4),
        (
            Tone(440.0),
            Swells(6.0, 10.0),
            16_000.0,
            -36.0,
            9,
            true,
            30,
            12.8,
        ),
    ];
    let sounds = TURNED_UP_BEFORE.map(
        |(sound, lasts, rate, level_db, seed, suppressed, seconds, _)| Alone {
            sound,
            lasts,
            rate,
            level_db,
            seed,
            suppressed,
            seconds,
        },
    );
    let started = Instant::now();
    let made = on_a_few_cores(&sounds, Alone::heard);
    println!("Sounds that last longer than a word and end, alone:");
    println!(
        "  sound                                                                    taken for speech    most gain   before"
    );
    for ((sound, made), was) in sounds.iter().zip(&made).zip(TURNED_UP_BEFORE) {
        println!(
            "  {:<72} {:>3.0} % of blocks     {:.2} dB     {:.1} dB",
            sound.name(),
            made.taken_for_speech,
            made.held.max(made.applied),
            was.7
        );
    }
    println!(
        "  ({} sounds, {:.0} minutes of sound, heard in {:.0} s)\n",
        sounds.len(),
        hours(&sounds) * 60.0,
        started.elapsed().as_secs_f32()
    );
    assert_eq!(turned_up(&sounds, &made), [""; 0]);
}

/// Where that claim ends. A word begins where the sound has come up out
/// of quiet, and quiet is measured against the sound as it is at that
/// moment: a tenth of the level it has now. A sound that keeps growing,
/// by 6 dB a second or more, was that quiet a second or two before at
/// any moment of its growing. So a word begins whenever the network
/// takes it for speech, and again as soon as the last one's time is up,
/// however long the sound has lasted; and when it stops dead it ends as
/// a word does. Pink noise that grows by 30 dB in three seconds and is
/// cut off, every six and a half seconds, is turned up like a voice of
/// its level; the same noise falling as slowly as it grew is not. (A
/// motor that spins up and is switched off, a riser, a crescendo that
/// stops: the stage takes them for words, and the README says so. Should
/// the rule be changed to tell them apart, this test and that sentence
/// change with it.)
#[test]
fn a_sound_that_grows_and_is_cut_off_is_followed_and_one_that_falls_as_it_grew_is_not() {
    use Lasts::{Grows, GrowsAndFalls};
    // The level the noise grows to, and whether the noise suppression is
    // on.
    const NOISES: [(f32, bool); 2] = [(-32.0, true), (-35.0, false)];
    let mut sounds = Vec::new();
    for (level_db, suppressed) in NOISES {
        for seed in [9, 4] {
            for lasts in [Grows(30.0, 3.0, 3.5), GrowsAndFalls(30.0, 3.0, 3.5)] {
                sounds.push(Alone {
                    sound: Steady::Pink,
                    lasts,
                    rate: FS,
                    level_db,
                    seed,
                    suppressed,
                    seconds: 60,
                });
            }
        }
    }
    // In how many of a hundred blocks the network was sure, the largest
    // gain the stage settled on, and the block in which it first had any.
    let made = on_a_few_cores(&sounds, |sound| {
        let heard = sound.listened_to();
        let sure = heard
            .meters
            .iter()
            .filter(|meters| meters.voice >= 0.9)
            .count();
        (
            100.0 * sure as f32 / heard.meters.len() as f32,
            heard.held.iter().copied().fold(0.0, f32::max),
            heard.held.iter().position(|&gain| gain > 0.0),
        )
    });
    println!(
        "Pink noise that grows by 30 dB in 3 s, by turns with 3.5 s of nothing, alone for a \
         minute, 48 kHz:"
    );
    println!(
        "  grows to    seed   noise suppression   then                   taken for speech    \
         most gain   first"
    );
    for (sound, &(sure, gain, first)) in sounds.iter().zip(&made) {
        let cut_off = matches!(sound.lasts, Grows(..));
        println!(
            "  {} dBFS   {:>2}     {:<17}   {:<20}   {sure:>3.0} % of blocks     {gain:>5.2} dB    {}",
            sound.level_db,
            sound.seed,
            if sound.suppressed { "on" } else { "off" },
            if cut_off {
                "is cut off"
            } else {
                "falls as it grew"
            },
            first.map_or("never".into(), |block| format!("after {} s", block / 100))
        );
        // The network is sure of both for part of the time.
        assert!(sure > 10.0, "{}: {sure} %", sound.name());
        if cut_off {
            assert!(gain > 10.0, "{}: {gain} dB", sound.name());
        } else {
            assert_eq!(gain, 0.0, "{}", sound.name());
        }
    }
    println!();
}

/// What the stage costs. The times depend on the machine and on what
/// else it does, so nothing is asked of them as such: what is asked is
/// how they compare. The chain as it comes costs about a fifth more with
/// the leveller, and that must not become half as much again.
///
/// Each chain is given the same sound a second at a time, one after the
/// other, and all of it again and again; of every second, the best time
/// counts. Time is only ever lost to what else the machine does, never
/// won, so the best is the one least disturbed; and what disturbs the
/// machine for longer than a second disturbs all four chains alike. It
/// goes on until another round makes next to no difference.
#[test]
fn what_the_stage_costs() {
    let len = 20 * FS as usize;
    let input = mixed(&TALK.at(13.0)[..len], &room(FS, len, -70.0, 5));
    let mut bare = defaults();
    bare.denoise.enabled = false;
    let chains = [
        ("as it comes, leveller off", defaults()),
        ("leveller on", with_leveller(defaults())),
        ("noise suppression off, leveller off", bare),
        ("noise suppression off, leveller on", with_leveller(bare)),
    ];
    let names = chains.map(|(name, _)| name);
    let mut chains = chains.map(|(_, settings)| VoiceChain::new(FS, &settings));
    let second = FS as usize;
    let mut best = vec![[f64::MAX; 4]; len / second];
    let total =
        |best: &[[f64; 4]], chain: usize| -> f64 { best.iter().map(|second| second[chain]).sum() };
    let mut output = vec![0.0; BLOCK];
    for round in 0..40 {
        let before: Vec<f64> = (0..4).map(|chain| total(&best, chain)).collect();
        for (sound, best) in input.chunks(second).zip(&mut best) {
            for (chain, best) in chains.iter_mut().zip(best) {
                let started = Instant::now();
                for block in sound.chunks(BLOCK) {
                    chain.process(block, &mut output);
                }
                *best = best.min(started.elapsed().as_secs_f64());
            }
        }
        // Three rounds at the least, as many as it takes for the times
        // to stand still, and not for ever.
        let settled = (0..4).all(|chain| total(&best, chain) > before[chain] * 0.99);
        if round >= 2 && settled {
            break;
        }
    }
    let micros = |chain: usize| total(&best, chain) * 1e6 / (len / BLOCK) as f64;
    let rows = [0, 1, 2, 3].map(|chain| (names[chain], micros(chain)));
    println!("Time for a block of 10 ms at 48 kHz, whole chain:");
    for (name, micros) in rows {
        println!(
            "  {name:<36} {micros:>7.1} µs  ({:.2} % of the block)",
            micros / 100.0
        );
    }
    println!();
    let (without, with) = (micros(0), micros(1));
    assert!(
        with < without * 1.5,
        "the leveller makes {with:.1} µs of {without:.1} µs"
    );
}
