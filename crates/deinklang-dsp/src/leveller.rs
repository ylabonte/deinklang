//! Leveller: makes up for the distance to the microphone.
//!
//! The chain is tuned for the distance the speaker had at calibration.
//! Further away the voice arrives quieter (in a free field by 6 dB for
//! every doubling of the distance) and thinner. This stage turns the voice
//! up again, slowly, and brings back a little of the bass.
//!
//! It keeps two things apart that an ordinary automatic gain mixes up:
//!
//! * **How much to turn up** follows the level of the voice, and only
//!   speech moves it towards more: the level is measured while the noise
//!   suppression's network says somebody speaks and the signal rises and
//!   falls as speech does, and the gain is what brings that level to the
//!   one calibration aimed for ([`NOMINAL_SPEECH_DB`]). In a pause the
//!   level stands still unless something louder than the voice sounds in
//!   it (see below), and what is taken for speech moves it towards
//!   quieter only if it comes and goes as a word does, within two
//!   seconds: a noise that lasts and stays as it is does not talk the
//!   gain up, whatever the network makes of it, and neither does one that
//!   ends at last. (One that keeps growing and is cut off does: the two
//!   seconds count from when the sound was last quiet against what it is
//!   now. See `WORD_S`.) The level is slow, slower than the phrases of a
//!   sentence, and the gain has play around what it asks for: it moves
//!   when the speaker does, not with every word.
//! * **What is turned up** is decided sample by sample, by level: only
//!   what is above the gate's threshold, the line calibration drew between
//!   the room and the voice, and its knee. Below that nothing is added, so
//!   a pause passes as it would without the stage; the gain is back within
//!   a few milliseconds when the next syllable begins. (The gate behind
//!   listens to the signal as it was in front of this stage, see
//!   [`crate::expander::Expander::process_keyed`]: a room that has been
//!   turned up must not open it.)
//!
//! The network is the noise suppression's (see
//! [`crate::denoise::Denoiser::voice_probability`]). The chain keeps it
//! running for this stage when the suppression itself is switched off, and
//! at a sample rate that has no network the stage never turns up.
//!
//! The stage is given the signal twice: as the noise suppression leaves
//! it, which is what it measures and turns up, and as it was in front of
//! the suppression, held back by the same delay (see
//! [`crate::denoise::Denoiser::original`]). The second is where it looks
//! for the beginnings and the ends of words. Behind the suppression a
//! steady noise is not steady: the network changes its mind about it, and
//! a noise that is let through and taken away by turns rises and falls as
//! words do.
//!
//! The stage only ever turns up, between nothing and the limit that is
//! set. A voice louder than the calibrated one is the compressor's
//! business. When the speaker comes close again the gain has to go without
//! waiting for the network: a moment louder than speech at the level
//! assumed so far ever is takes the gain back as far as that moment
//! proves, within hundredths of a second, and the rest follows over the
//! next second of speech. Whose moment it is the stage cannot ask: typing,
//! a cough or a cup put down in a pause, louder than the voice as it
//! arrives, takes gain back in the same way, and the voice has to talk on
//! for seconds to have it again (how much and how long is in the tests of
//! the chain). A word from close by that begins softly (with an "m" or an
//! "s") cannot be told from a loud one from afar; it keeps the gain until
//! its first syllable of ordinary strength.

use serde::{Deserialize, Serialize};

use crate::biquad::{Biquad, Coeffs};
use crate::expander;
use crate::settings::NOMINAL_SPEECH_DB;
use crate::util::{db_to_lin, lin_to_db, power_to_db, smoothing_coeff};

/// The most the stage can be told to turn up, in dB: what a free field
/// takes away between 15 cm and 1.2 m. Further away than that the room's
/// own sound is most of what arrives, and more gain only brings up more of
/// the room.
pub const MAX_GAIN_DB: f32 = 18.0;

/// The most bass the stage can be told to bring back, in dB: what an ideal
/// cardioid microphone loses between 15 cm and a distance where the
/// proximity effect is gone (the numbers are with `BASS_HZ`, the corner
/// of the band).
pub const MAX_BASS_DB: f32 = 6.0;

/// The level detector holds a peak for this long before it lets go: one
/// cycle of the lowest voices (67 Hz). The gain then does not move between
/// two cycles of a voice, which would bend its wave.
const DETECTOR_HOLD_S: f32 = 0.015;
/// How fast the detector falls once nothing has reached its level for
/// that long. Quick, because what follows the end of a word is the room.
const DETECTOR_RELEASE_S: f32 = 0.003;

/// Where the gain begins, in dB over the gate's threshold: at the upper
/// end of the gate's knee, from where on the gate leaves the signal alone.
/// What the gate turns down, even a little, this stage does not turn up.
const FLOOR_OVER_THRESHOLD_DB: f32 = expander::KNEE_DB / 2.0;

/// Width of the transition over which the gain comes in: at its lower end
/// nothing, this far above it all of it.
const KNEE_DB: f32 = 10.0;

/// How fast the gain comes in when the level rises above the threshold,
/// and how fast it goes when the level falls back under it. Coming in has
/// to be quick, or the beginning of a syllable would stay quiet; going
/// too, because it is the room that is turned up meanwhile. Both are slow
/// enough for the change not to be heard as a click.
const OPEN_ATTACK_S: f32 = 0.002;
const OPEN_RELEASE_S: f32 = 0.005;

/// The network's probability from which a frame counts as speech, and for
/// how long it has to say so without a break before the level is believed:
/// three of its frames. The network is sure of a voice (over 0.99 on the
/// vowels of the generated speech in the tests) and unsure of keys that
/// click, a fan or a held chord. It is also sure of some things that are
/// no voice, a steady hiss, a tone or keys that thump among them, which is
/// why its word alone is not enough (see [`WORD_S`]).
const SPEECH_PROBABILITY: f32 = 0.9;
const SPEECH_RUN_S: f32 = 0.03;

/// Window of the short-term level that decides what is averaged: the
/// length of the frames calibration measures in.
const LEVEL_WINDOW_S: f32 = 0.02;

/// Time constant of the level of what is being said right now, counted in
/// time spent speaking: about a syllable. It is measured as calibration
/// measures (a mean square, without what is far below it), so that at the
/// calibrated distance there is nothing to make up.
const SYLLABLE_S: f32 = 0.3;

/// What is 15 dB below the level of what is being said is a breath or the
/// end of a word and does not count, as in calibration. As a ratio of
/// powers.
const PAUSE_TO_POWER: f32 = 0.031_622_78;

/// How far above its level the loudest syllables of a voice are, in dB.
/// The level of the syllables is not taken to be higher than that above
/// the calibrated one: what is louder has nothing to be made up for, and
/// must not stand in the way of what comes after it.
const LOUDEST_SYLLABLE_DB: f32 = 6.0;

/// Time constants with which the level the gain is set by follows the
/// level of the syllables, in decibels and in time spent speaking. One
/// syllable is several decibels louder or quieter than the next, and a
/// phrase than the one before; a level that followed them would move the
/// gain within sentences. Towards quieter it takes its time: somebody who
/// moves away does so within seconds, and until the gain has followed the
/// voice is only a little quiet. Towards louder it is quicker, because
/// until then the voice is too loud.
const QUIETER_S: f32 = 1.0;
const LOUDER_S: f32 = 0.5;

/// How far the loudest moments of speech (over a fiftieth of a second,
/// [`LEVEL_WINDOW_S`]) stand above its level. A moment louder than that
/// says that the voice has become louder, at once and without asking the
/// network: a voice that has come close must not wait for an average. Any
/// other sound that loud says the same, a cough or a key in a pause too:
/// the stage cannot tell them from the speaker back at the microphone. As
/// the ratio of the level to the power of such a moment (6 dB).
const LOUD_TO_LEVEL: f32 = 0.251_188_64;

/// A level this far below the calibrated one is not the speaker at a
/// distance the stage can make up for (in a free field it would be 2.4 m
/// instead of 15 cm) but a voice somewhere in the room, and is not
/// followed.
const REACH_DB: f32 = 24.0;

/// Speech comes in words: it rises, and within a second or two it falls
/// again, between words and phrases and for many of the sounds within
/// them. A hiss, a hum or a tone does not, whatever the network makes of
/// it (and it is sure of some). What is taken for speech is therefore
/// only believed once it has ended as a word does, with the sound falling
/// far below the level it had ([`ENDED_TO_SPOKEN`]), and only if the sound
/// was as far below that level no longer ago than this. The time runs on
/// the clock, from the last moment the sound was that quiet, whether the
/// network takes the sound for speech meanwhile or not: a noise is a
/// noise for all the time it lasts, and the network says "speech" of one
/// only now and then (and the noise suppression takes a noise away after
/// a second, which leaves nothing to say it of). A sound that is still
/// there when its time is up is no word: what was gathered from it is
/// forgotten, and nothing more is gathered until a word begins again.
///
/// Whether one does is asked anew at every moment the sound is taken for
/// speech, and quiet is measured against the sound as it is at that
/// moment: a tenth of the level it has now ([`ENDED_TO_SPOKEN`]), and
/// [`QUIET_TO_BEGUN`] of what it is this instant. A sound that stays as
/// it is, wavers a little or dies away has to have been quiet again before
/// anything more is gathered from it. A sound that keeps growing does
/// not: if it grows by about 6 dB a second or more, it was a tenth of
/// what it is now within the last two seconds at any moment of its
/// growing. A word begins again as soon as the last one's time is up, and
/// when the sound is cut off it ends as a word does, however long it has
/// lasted: it is followed up to the limit. A hiss of which the network is
/// sure all the time, growing for three seconds and cut off, by turns
/// with silence, is turned up to the limit if it grows by 7 dB a second
/// or more and not at all up to 6; one that falls as slowly as it grew is
/// not (see the tests, here and of the chain). That is a motor that spins
/// up and is switched off, a riser, a crescendo that stops. They are few,
/// and telling them apart takes a rule that does not let a later, louder
/// moment move the quiet a word began from: left until the stage has been
/// heard on a real microphone, and said in the README.
///
/// What comes and goes within this time and is taken for speech cannot
/// be told from a word, and is followed like one: another voice, a tone
/// that beeps, notes and chords that are shorter than this, keys that
/// thump.
const WORD_S: f32 = 2.0;

/// How quiet the sound was is remembered for this many stretches of time
/// that add up to [`WORD_S`], the quietest moment of each. A sound's time
/// counts from the beginning of the stretch it was last quiet in, so a
/// word may be cut short by up to one stretch, and never lasts longer.
const WORD_STRETCHES: usize = 8;

/// How far a sound has fallen when it has ended as a word does: to a
/// tenth of the power it had while it was taken for speech (10 dB). That
/// is asked of the sound in front of the noise suppression, where a noise
/// that does not change stays within 2 dB of its level (hiss, pink noise
/// and a fan, see the tests of the chain) and where a word of a voice
/// falls to the noise of the room. So a voice has to stand 10 dB above
/// that noise for its words to be seen ending. Less would follow a voice
/// in a louder room, and leave less between a steady noise and a word.
const ENDED_TO_SPOKEN: f32 = 0.1;

/// A word begins where the sound has come up out of quiet, and quiet is
/// what the sound has to fall to again: a tenth of the level it had while
/// it was taken for speech. At the beginning of a word that is still the
/// level of what was said before. A sound that is quieter than that by
/// nearly as much as a word falls wavers around such a quiet, and its own
/// wavering would pass for the quiet before a word at any time. So the
/// quiet a word begins from also has to be this far below the sound as it
/// is at that moment, as a ratio of powers (4 dB): twice what a steady
/// noise wavers by.
const QUIET_TO_BEGUN: f32 = 0.398_107_17;

/// Play between the gain and what the level asks for: the gain stays
/// where it is until it is off by more than this, and then moves only as
/// far as it has to. The level of speech wanders by a few decibels from
/// phrase to phrase, and a gain that followed it would be heard pumping.
const PLAY_DB: f32 = 2.5;

/// The play leaves the gain at its edge: a voice that has moved away
/// would stay too quiet by the play, and one that has come back too loud.
/// A gain that is further than this, in dB, from where it was a little
/// while ago ([`REST_S`], the time constant of that memory in time spent
/// speaking) belongs to a voice that has moved, and goes on to what the
/// level asks for. The play takes more than a second of speech to move
/// the gain that far when the voice has not.
const MOVED_DB: f32 = 1.5;
const REST_S: f32 = 1.5;

/// How fast the gain rises, in dB per second of speech. Somebody who
/// talks is heard speaking about half of the time, which makes it 3 dB
/// per second on the clock. The level it follows is slower than that
/// nearly always; this is the bound.
const MOVE_DB_PER_S: f32 = 6.0;

/// How fast gain that is too much goes once the voice has moved, in dB
/// per second of speech: the play within less than a tenth of a second,
/// which is soon enough for a voice that has come close and slow enough
/// not to be heard as a step.
const BACK_DB_PER_S: f32 = 30.0;

/// How fast gain that is too much by more than the play is taken back,
/// in dB per second. This is the bound: the level that asks for it rises
/// with the window it is measured in, over hundredths of a second. Faster
/// would bend the wave it happens on.
const FALL_DB_PER_S: f32 = 1_000.0;

/// The loudest the detectors take a sample to be: 60 dB over full scale,
/// as much as the noise suppression takes. What is louder, or not a
/// number, counts as this, so that the detectors find their way back from
/// it. (The chain keeps such samples away; the stage does not rely on it.)
const LOUDEST: f32 = 1.0e3;

/// The smallest numbers the detectors and the memory of the gain fall to.
/// Below them they would drift into denormals, during silence or while
/// nothing is turned up, which are slow to compute with.
const LEAST_LEVEL: f32 = 1e-9;
const LEAST_POWER: f32 = 1e-18;
const LEAST_OPEN: f32 = 1e-6;
const LEAST_DB: f32 = 1e-6;

/// Corner of the low band that comes back with the gain, a low-pass of
/// first order.
///
/// A cardioid microphone is half a pressure and half a pressure-gradient
/// receiver. To a source at the distance `r` the gradient half answers
/// with `1 + 1/(jkr)` (`k = 2πf/c`), the whole microphone on its axis
/// with `1 + 1/(2jkr)`: a bass lift of first order that grows as the
/// source comes closer. At 15 cm that is +6.3 dB at 100 Hz, +2.6 dB at
/// 200 Hz and +0.8 dB at 400 Hz; at 50 cm +1.1 dB at 100 Hz, at 1 m
/// +0.3 dB. Adding a low band of this corner at up to [`MAX_BASS_DB`]
/// gives +4.4, +2.5 and +0.9 dB at those three frequencies: about what is
/// lost.
const BASS_HZ: f32 = 120.0;

/// The gain at which all of the bass that is set has come back, in dB.
/// From 15 cm that is 47 cm in a free field, where four fifths of the lift
/// are gone. In between the low band grows with the gain: at 6 dB (30 cm)
/// three fifths of the lift are gone, and three fifths of the band are
/// added.
const BASS_FULL_AT_DB: f32 = 10.0;

/// Time over which the stage's gain is taken away when it is switched off.
const FADE_S: f32 = 0.02;

/// A gain smaller than this, in dB, counts as none: the sample passes
/// untouched.
const NO_GAIN_DB: f32 = 0.001;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LevellerSettings {
    pub enabled: bool,
    /// The most the voice is turned up, in dB (0 to [`MAX_GAIN_DB`]).
    pub max_gain_db: f32,
    /// How much bass comes back when the voice is turned up by 10 dB or
    /// more, in dB (0 to [`MAX_BASS_DB`]; 0 leaves the tone alone).
    pub bass_db: f32,
}

impl Default for LevellerSettings {
    fn default() -> Self {
        Self {
            // Off until it has been listened to on a real microphone.
            enabled: false,
            // What a free field takes away between 15 cm and 85 cm, and
            // an ordinary room between 15 cm and well over a metre.
            max_gain_db: 15.0,
            // Half of what an ideal cardioid loses: real ones differ, many
            // are built to lift less, and the room's bass comes up too.
            bass_db: 3.0,
        }
    }
}

pub struct Leveller {
    settings: LevellerSettings,
    /// The limit as it is used: within its range, whatever is set.
    max_gain_db: f32,
    /// Share of the low band that is added at full gain.
    bass_share: f32,
    /// The level up to which nothing is turned up.
    floor_db: f32,
    /// The lowest short-term power that can be the speaker's voice.
    reach_power: f32,
    /// Power of speech at the level calibration aimed for, and of the
    /// loudest syllables of such speech.
    nominal_power: f32,
    loudest_power: f32,

    detector_hold: u32,
    detector_release: f32,
    open_attack: f32,
    open_release: f32,
    level_window: f32,
    syllable: f32,
    quieter: f32,
    louder: f32,
    /// Samples in one of the stretches of a word's time.
    stretch: u32,
    move_step: f32,
    back_step: f32,
    fall_step: f32,
    fade_step: f32,
    speech_run_needed: u32,
    rest: f32,

    /// Peak level of the signal, and for how many samples it still holds.
    envelope: f32,
    hold_left: u32,
    /// 0 = the signal is below the threshold, 1 = clearly above it.
    open: f32,
    /// Mean square of the last hundredths of a second.
    short_power: f32,
    /// The same of the sound in front of the noise suppression, and its
    /// mean square over what was being said: the level a word has to fall
    /// from.
    sound_short: f32,
    sound_spoken: f32,
    /// Mean square of what is being said, and of that without what is far
    /// below it: the level of the syllables.
    rough_power: f32,
    speech_power: f32,
    /// Samples for which the network has said "speech" without a break.
    speech_run: u32,
    /// The level of the voice that the gain is set by, in dB and as a
    /// power.
    level_db: f32,
    level_power: f32,
    /// What that level becomes if what is being said ends as a word
    /// does, and for how many more samples the sound may last and be one
    /// (0 = no word has begun).
    pending_db: f32,
    word_left: u32,
    /// The quietest moment of `sound_short` in each of the last stretches
    /// of time (the oldest at `quiet_at`) and in the one that is running,
    /// and the samples that one still has to run.
    quiet: [f32; WORD_STRETCHES - 1],
    quiet_at: usize,
    quiet_now: f32,
    quiet_left: u32,
    /// Whether the signal is far below the level of the syllables.
    fallen: bool,
    /// The gain the stage has settled on, in dB.
    gain_db: f32,
    /// Where the gain was a little while ago.
    rested_db: f32,
    /// The gain of the most recent sample, in dB.
    applied_db: f32,
    /// 1 while the stage is on; falls to 0 after it is switched off.
    fade: f32,
    /// The low band that comes back with the gain.
    low_coeffs: Coeffs,
    low: Biquad,
}

/// `value` if it lies between nothing and `most`, and the nearer of the
/// two otherwise. What is not a number is nothing.
fn up_to(value: f32, most: f32) -> f32 {
    if value > 0.0 { value.min(most) } else { 0.0 }
}

/// A low-pass of first order at [`BASS_HZ`]. Nothing of it is left at half
/// the sample rate, so that what is added to the signal is bass and
/// nothing else.
fn low_band(sample_rate: f32) -> Coeffs {
    let k = (std::f64::consts::PI * f64::from(BASS_HZ) / f64::from(sample_rate.max(1.0))).tan();
    Coeffs {
        b0: k / (1.0 + k),
        b1: k / (1.0 + k),
        b2: 0.0,
        a1: (k - 1.0) / (1.0 + k),
        a2: 0.0,
    }
}

impl Leveller {
    /// `gate_threshold_db` is the level below which the signal counts as
    /// the room and is not turned up.
    pub fn new(sample_rate: f32, settings: &LevellerSettings, gate_threshold_db: f32) -> Self {
        let per_second = 1.0 / sample_rate.max(1.0);
        let mut leveller = Self {
            settings: *settings,
            max_gain_db: 0.0,
            bass_share: 0.0,
            floor_db: 0.0,
            reach_power: 0.0,
            nominal_power: db_to_lin(NOMINAL_SPEECH_DB) * db_to_lin(NOMINAL_SPEECH_DB),
            loudest_power: db_to_lin(NOMINAL_SPEECH_DB + LOUDEST_SYLLABLE_DB).powi(2),
            detector_hold: (DETECTOR_HOLD_S * sample_rate) as u32,
            detector_release: smoothing_coeff(DETECTOR_RELEASE_S, sample_rate),
            open_attack: smoothing_coeff(OPEN_ATTACK_S, sample_rate),
            open_release: smoothing_coeff(OPEN_RELEASE_S, sample_rate),
            level_window: smoothing_coeff(LEVEL_WINDOW_S, sample_rate),
            syllable: smoothing_coeff(SYLLABLE_S, sample_rate),
            quieter: smoothing_coeff(QUIETER_S, sample_rate),
            louder: smoothing_coeff(LOUDER_S, sample_rate),
            stretch: ((WORD_S * sample_rate) as u32 / WORD_STRETCHES as u32).max(1),
            move_step: MOVE_DB_PER_S * per_second,
            back_step: BACK_DB_PER_S * per_second,
            fall_step: FALL_DB_PER_S * per_second,
            fade_step: per_second / FADE_S,
            speech_run_needed: (SPEECH_RUN_S * sample_rate) as u32,
            rest: smoothing_coeff(REST_S, sample_rate),
            envelope: 0.0,
            hold_left: 0,
            open: 0.0,
            short_power: 0.0,
            sound_short: 0.0,
            sound_spoken: 0.0,
            rough_power: 0.0,
            speech_power: 0.0,
            speech_run: 0,
            level_db: 0.0,
            level_power: 0.0,
            pending_db: 0.0,
            word_left: 0,
            quiet: [0.0; WORD_STRETCHES - 1],
            quiet_at: 0,
            quiet_now: 0.0,
            quiet_left: 0,
            fallen: true,
            gain_db: 0.0,
            rested_db: 0.0,
            applied_db: 0.0,
            fade: if settings.enabled { 1.0 } else { 0.0 },
            low_coeffs: low_band(sample_rate),
            low: Biquad::default(),
        };
        leveller.reset();
        leveller.set(settings, gate_threshold_db);
        leveller
    }

    pub fn set(&mut self, settings: &LevellerSettings, gate_threshold_db: f32) {
        // Coming back after a pause, the stage knows nothing about where
        // the speaker is now.
        if settings.enabled && !self.settings.enabled && self.fade == 0.0 {
            self.reset();
        }
        self.settings = *settings;
        self.max_gain_db = up_to(settings.max_gain_db, MAX_GAIN_DB);
        self.bass_share = db_to_lin(up_to(settings.bass_db, MAX_BASS_DB)) - 1.0;
        // (`min` also takes what is not a number for the bound.)
        self.floor_db = gate_threshold_db.min(0.0) + FLOOR_OVER_THRESHOLD_DB;
        let reach = db_to_lin(self.floor_db.max(NOMINAL_SPEECH_DB - REACH_DB));
        self.reach_power = reach * reach;
    }

    /// Forgets where the speaker was: the voice is taken to be at the
    /// calibrated level, and nothing is turned up.
    fn reset(&mut self) {
        self.envelope = 0.0;
        self.hold_left = 0;
        self.open = 0.0;
        self.short_power = 0.0;
        self.sound_short = 0.0;
        self.sound_spoken = self.nominal_power;
        self.rough_power = self.nominal_power;
        self.speech_power = self.nominal_power;
        self.speech_run = 0;
        self.level_db = NOMINAL_SPEECH_DB;
        self.level_power = self.nominal_power;
        self.pending_db = NOMINAL_SPEECH_DB;
        self.word_left = 0;
        // As far as the stage knows it was silent before it listened: a
        // sound that is there when it begins to has begun just then.
        self.quiet = [0.0; WORD_STRETCHES - 1];
        self.quiet_at = 0;
        self.quiet_now = 0.0;
        self.quiet_left = self.stretch;
        self.fallen = true;
        self.gain_db = 0.0;
        self.rested_db = 0.0;
        self.applied_db = 0.0;
        self.low = Biquad::new(self.low_coeffs);
    }

    /// How many samples of a word's time are left to a sound that was
    /// last quieter than `quiet` (a power) when the stage remembers it to
    /// have been: none if that is a word's time ago or longer.
    fn time_left(&self, quiet: f32) -> u32 {
        let word = self.stretch * WORD_STRETCHES as u32;
        // At the most this long ago: since the stretch began in which it
        // was that quiet.
        let mut ago = self.stretch - self.quiet_left;
        if self.quiet_now < quiet {
            return word - ago;
        }
        for back in 1..WORD_STRETCHES {
            ago += self.stretch;
            let at = (self.quiet_at + WORD_STRETCHES - 1 - back) % (WORD_STRETCHES - 1);
            if self.quiet[at] < quiet {
                return word - ago;
            }
        }
        0
    }

    /// Whether the stage wants to hear what the noise suppression's
    /// network thinks of the signal. Without that it never turns up.
    pub fn listens(&self) -> bool {
        self.settings.enabled
    }

    /// The gain the stage has settled on for the voice, in dB (0 = none).
    pub fn gain_db(&self) -> f32 {
        self.gain_db * self.fade
    }

    /// The gain of the most recent sample in dB: [`Self::gain_db`] while
    /// the signal is above the gate's threshold, nothing below it.
    pub fn applied_db(&self) -> f32 {
        self.applied_db
    }

    /// The level of the sound in front of the noise suppression as the
    /// stage has it, in dB: for the tests of the chain, which hands it in.
    #[cfg(test)]
    pub(crate) fn sound_db(&self) -> f32 {
        power_to_db(self.sound_short)
    }

    /// Takes one sample, the same moment of the signal as it was in front
    /// of the noise suppression (`sound`; the sample itself where nothing
    /// is suppressed), and the network's probability (0..1) that the
    /// signal is speech right now.
    #[inline]
    pub fn process(&mut self, x: f32, sound: f32, voice: f32) -> f32 {
        if !self.settings.enabled {
            if self.fade == 0.0 {
                return x;
            }
            self.fade = (self.fade - self.fade_step).max(0.0);
            if self.fade == 0.0 {
                self.applied_db = 0.0;
                return x;
            }
        } else if self.fade < 1.0 {
            // Switched on, or on again before its gain had gone.
            self.fade = (self.fade + self.fade_step).min(1.0);
        }

        // What the detectors and the low band get to hear.
        let heard = if x.abs() <= LOUDEST {
            x
        } else {
            LOUDEST.copysign(x)
        };
        let level = heard.abs();
        if level >= self.envelope {
            self.envelope = level;
            self.hold_left = self.detector_hold;
        } else if self.hold_left > 0 {
            self.hold_left -= 1;
        } else {
            self.envelope =
                (level + (self.envelope - level) * self.detector_release).max(LEAST_LEVEL);
        }
        let power = level * level;
        self.short_power =
            (power + (self.short_power - power) * self.level_window).max(LEAST_POWER);
        // (`min` also takes what is not a number for the bound.)
        let sound = sound.abs().min(LOUDEST);
        let sound_power = sound * sound;
        self.sound_short =
            (sound_power + (self.sound_short - sound_power) * self.level_window).max(LEAST_POWER);

        // Louder is believed at once and from anything: a moment that
        // speech at the level assumed so far does not reach. (No louder
        // than the calibrated level, from where on there is nothing to
        // make up: a bang is not a voice, and the level has to find its
        // way back.)
        let loud = (self.short_power * LOUD_TO_LEVEL).min(self.nominal_power);
        if loud > self.level_power {
            self.level_power = loud;
            self.level_db = power_to_db(loud);
            self.pending_db = self.pending_db.max(self.level_db);
            self.speech_power = self.speech_power.max(loud);
            self.rough_power = self.rough_power.max(loud);
        }

        // Quieter, and louder by less than that, only from speech: what
        // the network takes for it and is loud enough to be the speaker.
        // It is believed when it ends as a word does, with the sound in
        // front of the noise suppression falling far below the level it
        // had.
        let fallen = self.sound_short < self.sound_spoken * ENDED_TO_SPOKEN;
        if fallen && !self.fallen {
            self.level_db = self.pending_db;
            let level = db_to_lin(self.level_db);
            self.level_power = level * level;
            // That was the word. The next begins with what is taken for
            // speech next.
            self.word_left = 0;
        }
        self.fallen = fallen;
        // How quiet the sound has been, stretch by stretch, and the time
        // of the word that has begun: both on the clock, whatever the
        // network makes of the sound meanwhile.
        self.quiet_now = self.quiet_now.min(self.sound_short);
        self.quiet_left -= 1;
        if self.quiet_left == 0 {
            self.quiet[self.quiet_at] = self.quiet_now;
            self.quiet_at = (self.quiet_at + 1) % (WORD_STRETCHES - 1);
            self.quiet_now = self.sound_short;
            self.quiet_left = self.stretch;
        }
        if self.word_left > 0 {
            self.word_left -= 1;
            if self.word_left == 0 {
                // Too long for a word: a sound that lasts. Forgotten.
                self.pending_db = self.level_db;
            }
        }
        self.speech_run = if voice >= SPEECH_PROBABILITY {
            (self.speech_run + 1).min(self.speech_run_needed)
        } else {
            0
        };
        let speaking =
            self.speech_run >= self.speech_run_needed && self.short_power >= self.reach_power;
        if speaking {
            self.rough_power =
                (power + (self.rough_power - power) * self.syllable).min(self.loudest_power);
            if self.short_power > self.rough_power * PAUSE_TO_POWER {
                self.speech_power =
                    (power + (self.speech_power - power) * self.syllable).min(self.loudest_power);
                // What counts as speech has not ended. That far below
                // what was said before, it is another sound and a quieter
                // one, and its own level is the one it has to fall from.
                // (Left at the old level, it would pass for ended again
                // and again while that level comes down to it.)
                if fallen {
                    self.sound_spoken = self.sound_short;
                }
                self.sound_spoken = (sound_power
                    + (self.sound_spoken - sound_power) * self.syllable)
                    .max(LEAST_POWER);
                if self.word_left == 0 {
                    // A word begins here if the sound has come up within
                    // a word's time: if it was, that short a while ago,
                    // as quiet as it has to be again to have ended.
                    // (Against what it is now: a sound that keeps
                    // growing begins a word here again and again, see
                    // `WORD_S`.)
                    let quiet = (self.sound_spoken * ENDED_TO_SPOKEN)
                        .min(self.sound_short * QUIET_TO_BEGUN);
                    self.word_left = self.time_left(quiet);
                }
                if self.word_left > 0 {
                    let syllables_db = power_to_db(self.speech_power).min(NOMINAL_SPEECH_DB);
                    let coeff = if syllables_db > self.pending_db {
                        self.louder
                    } else {
                        self.quieter
                    };
                    self.pending_db = syllables_db + (self.pending_db - syllables_db) * coeff;
                    // Louder does not have to wait for the end of the
                    // word: it asks for less gain, which is never wrong
                    // for long.
                    if self.pending_db > self.level_db {
                        self.level_db = self.pending_db;
                        let level = db_to_lin(self.level_db);
                        self.level_power = level * level;
                    }
                }
            }
        }

        // What would bring the voice to the calibrated level, and the
        // play around it; none of them beyond the limit.
        let needed = (NOMINAL_SPEECH_DB - self.level_db).max(0.0);
        let wanted = needed.min(self.max_gain_db);
        let most = (needed + PLAY_DB).min(self.max_gain_db);
        let least = (needed - PLAY_DB).min(self.max_gain_db);
        if self.gain_db > most {
            // Too much by more than the play goes at once, whoever makes
            // the sound.
            self.gain_db = (self.gain_db - self.fall_step).max(most);
        }
        if speaking {
            if self.gain_db < least {
                self.gain_db = (self.gain_db + self.move_step).min(least);
            }
            // A gain that is not where it was a little while ago belongs
            // to a voice that has moved: it goes all the way.
            if (self.gain_db - self.rested_db).abs() > MOVED_DB {
                self.gain_db = if self.gain_db > wanted {
                    (self.gain_db - self.back_step).max(wanted)
                } else {
                    (self.gain_db + self.move_step).min(wanted)
                };
            }
            let behind = (self.rested_db - self.gain_db) * self.rest;
            self.rested_db = if behind.abs() < LEAST_DB {
                self.gain_db
            } else {
                self.gain_db + behind
            };
        }

        // What is turned up: only what is above the gate's threshold.
        let above = ((lin_to_db(self.envelope) - self.floor_db) / KNEE_DB).clamp(0.0, 1.0);
        let target = above * above * (3.0 - 2.0 * above);
        let coeff = if target > self.open {
            self.open_attack
        } else {
            self.open_release
        };
        self.open = target + (self.open - target) * coeff;
        if self.open < LEAST_OPEN {
            self.open = 0.0;
        }

        // The low band is followed all the time, so that it is there when
        // the gain comes in.
        let low = self.low.process(heard);

        let applied = self.gain_db * self.open * self.fade;
        if applied < NO_GAIN_DB {
            self.applied_db = 0.0;
            return x;
        }
        self.applied_db = applied;
        let bass = self.bass_share * (applied / BASS_FULL_AT_DB).min(1.0);
        db_to_lin(applied) * (x + bass * low)
    }
}

/// Signals for trying the stage out, here and in the tests of the chain.
#[cfg(test)]
pub(crate) mod test_util {
    use std::f32::consts::TAU;

    use crate::calibration::{self, FrameMeter};
    use crate::settings::NOMINAL_SPEECH_DB;
    use crate::util::db_to_lin;

    /// Numbers between 0 and 1 that are the same in every run.
    struct Dice(u32);

    impl Dice {
        fn roll(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0 as f32 / u32::MAX as f32
        }
    }

    /// What a sound of the talking is.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Sound {
        Vowel,
        Nasal,
        Fricative,
        Burst,
    }

    /// Something like a person talking, and where the syllables are.
    pub struct Talk {
        pub samples: Vec<f32>,
        /// First sample of each syllable and the one after its last. (In
        /// the livelier talking: of each sound.)
        pub syllables: Vec<(usize, usize)>,
        /// What each of them is.
        pub sounds: Vec<Sound>,
    }

    impl Talk {
        /// For every sample whether it lies in a syllable: what an ear
        /// that is never wrong would say.
        pub fn spoken(&self) -> Vec<bool> {
            let mut spoken = vec![false; self.samples.len()];
            for &(start, end) in &self.syllables {
                spoken[start..end].fill(true);
            }
            spoken
        }

        /// The same turned down by `db` decibels.
        pub fn at(&self, db: f32) -> Vec<f32> {
            self.samples.iter().map(|x| x * db_to_lin(-db)).collect()
        }
    }

    /// Phrases of three to seven syllables with pauses of up to a second
    /// between them. A syllable is a vowel: harmonics of a pitch that
    /// glides, with two formants that differ from one to the next, coming
    /// in quickly and dying away more slowly, some of them 9 dB quieter
    /// than others. Scaled so that calibration measures the level it aims
    /// for, as it would after the user's own calibration.
    pub fn talk(rate: f32, seconds: f32, seed: u32) -> Talk {
        let len = (seconds * rate) as usize;
        // With room for a last phrase that runs over the end.
        let mut samples = vec![0.0_f32; len + (4.0 * rate) as usize];
        let mut syllables = Vec::new();
        let mut dice = Dice(seed);
        let mut phases = [0.0_f32; 40];
        let mut time = 0.3;
        while time < seconds - 0.5 {
            for _ in 0..3 + (dice.roll() * 5.0) as usize {
                let duration = 0.12 + 0.16 * dice.roll();
                let gap = 0.03 + 0.07 * dice.roll();
                let pitch = 105.0 + 50.0 * dice.roll();
                let glide = pitch * (0.2 * dice.roll() - 0.1);
                let formants = [350.0 + 500.0 * dice.roll(), 900.0 + 1_500.0 * dice.roll()];
                let loudness = db_to_lin(-9.0 * dice.roll() * dice.roll());
                let start = (time * rate) as usize;
                let count = (duration * rate) as usize;
                time += duration + gap;
                syllables.push((start, start + count));
                for (index, sample) in samples[start..start + count].iter_mut().enumerate() {
                    let through = index as f32 / count as f32;
                    let envelope = (through / 0.12).min(1.0).powf(1.5)
                        * ((1.0 - through) / 0.3).min(1.0).powf(1.2);
                    let fundamental = pitch + glide * through;
                    let mut wave = 0.0;
                    // Up to 3.8 kHz, which every rate of the chain holds.
                    let harmonics = (3_800.0 / fundamental) as usize;
                    for (harmonic, phase) in phases[..harmonics].iter_mut().enumerate() {
                        let hz = fundamental * (harmonic + 1) as f32;
                        *phase = (*phase + TAU * hz / rate) % TAU;
                        let near =
                            |formant: f32, width: f32| (-((hz - formant) / width).powi(2)).exp();
                        let level = 0.25 / (harmonic + 1) as f32
                            + 0.8 * near(formants[0], 180.0)
                            + 0.35 * near(formants[1], 300.0);
                        wave += level * phase.sin();
                    }
                    *sample = loudness * envelope * wave;
                }
            }
            time += 0.35 + 0.6 * dice.roll();
        }
        let sounds = vec![Sound::Vowel; syllables.len()];
        finished(rate, len, samples, syllables, sounds)
    }

    /// Cuts the talking to the time asked for and scales it so that
    /// calibration measures the level it aims for.
    fn finished(
        rate: f32,
        len: usize,
        mut samples: Vec<f32>,
        mut syllables: Vec<(usize, usize)>,
        mut sounds: Vec<Sound>,
    ) -> Talk {
        // What does not end within the time asked for was never said.
        let said = syllables.iter().take_while(|&&(_, end)| end < len).count();
        syllables.truncate(said);
        sounds.truncate(said);
        let end = syllables.last().map_or(0, |&(_, end)| end);
        samples[end..].fill(0.0);
        samples.truncate(len);
        let frames: Vec<_> = FrameMeter::new(rate).frames(&samples).collect();
        let level = calibration::speech_level_db(&frames, -70.0).unwrap();
        let scale = db_to_lin(NOMINAL_SPEECH_DB - level);
        for sample in &mut samples {
            *sample *= scale;
        }
        Talk {
            samples,
            syllables,
            sounds,
        }
    }

    /// A resonance of the mouth: two poles at `hz`, `width` Hz wide.
    struct Formant {
        a1: f32,
        a2: f32,
        y1: f32,
        y2: f32,
    }

    impl Formant {
        fn new() -> Self {
            Self {
                a1: 0.0,
                a2: 0.0,
                y1: 0.0,
                y2: 0.0,
            }
        }

        fn tune(&mut self, rate: f32, hz: f32, width: f32) {
            let radius = (-std::f32::consts::PI * width / rate).exp();
            self.a1 = 2.0 * radius * (TAU * hz / rate).cos();
            self.a2 = -radius * radius;
        }

        fn run(&mut self, x: f32) -> f32 {
            let y = x + self.a1 * self.y1 + self.a2 * self.y2;
            self.y2 = self.y1;
            self.y1 = y;
            y
        }
    }

    /// Livelier talking than [`talk`], nearer to what a microphone hears:
    /// the pulses of a voice through three resonances, which makes a wave
    /// with peaks far above its level, and around the vowels the sounds
    /// that are much quieter than they are: nasals, fricatives (noise),
    /// and plosives (a gap and a burst). Words have a stressed syllable
    /// and weaker ones, phrases differ in loudness and fall off towards
    /// their end.
    pub fn lively(rate: f32, seconds: f32, seed: u32) -> Talk {
        let len = (seconds * rate) as usize;
        let mut samples = vec![0.0_f32; len + (6.0 * rate) as usize];
        let mut syllables = Vec::new();
        let mut sounds = Vec::new();
        let mut dice = Dice(seed);
        // The noise has dice of its own: what is said must not depend on
        // how many samples it takes to say it.
        let mut noise = Dice(seed ^ 0x5eed);
        let voice = 95.0 + 50.0 * dice.roll();
        // The source of the voiced sounds: pulses whose spectrum falls off.
        let (mut phase, mut tilt) = (0.0_f32, 0.0_f32);
        let mut sound = Vec::new();
        let tilt_pole = (-TAU * 250.0 / rate).exp();
        let mut time = 0.3;

        // One sound: its kind, its length, where the resonances go, how
        // loud it is and at what pitch.
        struct Piece {
            sound: Sound,
            seconds: f32,
            formants: [f32; 3],
            level: f32,
            pitch: f32,
        }

        while time < seconds - 0.5 {
            let phrase_level = db_to_lin(2.0 - 5.0 * dice.roll());
            let words = 2 + (dice.roll() * 5.0) as usize;
            for word in 0..words {
                let fall = word as f32 / words as f32;
                let count = 1 + (dice.roll() * 3.0) as usize;
                let stressed = (dice.roll() * count as f32) as usize;
                for syllable in 0..count {
                    let stress = if syllable == stressed {
                        1.0
                    } else {
                        db_to_lin(-3.0 - 6.0 * dice.roll())
                    };
                    let level = phrase_level * db_to_lin(-3.0 * fall) * stress;
                    let pitch = voice * (1.15 - 0.25 * fall) * (0.95 + 0.1 * dice.roll());
                    let mut pieces = Vec::new();
                    let onset = dice.roll();
                    if onset < 0.25 {
                        pieces.push(Piece {
                            sound: Sound::Fricative,
                            seconds: 0.06 + 0.07 * dice.roll(),
                            formants: [1_800.0 + 600.0 * dice.roll(), 2_600.0, 3_300.0],
                            level: level * db_to_lin(-14.0 - 6.0 * dice.roll()),
                            pitch,
                        });
                    } else if onset < 0.5 {
                        pieces.push(Piece {
                            sound: Sound::Nasal,
                            seconds: 0.05 + 0.05 * dice.roll(),
                            formants: [260.0, 1_100.0, 2_300.0],
                            level: level * db_to_lin(-7.0 - 4.0 * dice.roll()),
                            pitch,
                        });
                    } else if onset < 0.75 {
                        // The mouth is shut before it bursts open.
                        time += 0.03 + 0.04 * dice.roll();
                        pieces.push(Piece {
                            sound: Sound::Burst,
                            seconds: 0.012,
                            formants: [1_500.0 + 1_500.0 * dice.roll(), 2_500.0, 3_200.0],
                            level: level * db_to_lin(-8.0 - 6.0 * dice.roll()),
                            pitch,
                        });
                    }
                    pieces.push(Piece {
                        sound: Sound::Vowel,
                        seconds: 0.07 + 0.15 * dice.roll(),
                        formants: [
                            300.0 + 500.0 * dice.roll(),
                            900.0 + 1_400.0 * dice.roll(),
                            2_500.0 + 500.0 * dice.roll(),
                        ],
                        level,
                        pitch,
                    });
                    let coda = dice.roll();
                    if coda < 0.2 {
                        pieces.push(Piece {
                            sound: Sound::Nasal,
                            seconds: 0.05 + 0.05 * dice.roll(),
                            formants: [260.0, 1_100.0, 2_300.0],
                            level: level * db_to_lin(-8.0 - 4.0 * dice.roll()),
                            pitch: pitch * 0.95,
                        });
                    } else if coda < 0.35 {
                        pieces.push(Piece {
                            sound: Sound::Fricative,
                            seconds: 0.06 + 0.07 * dice.roll(),
                            formants: [1_800.0 + 600.0 * dice.roll(), 2_600.0, 3_300.0],
                            level: level * db_to_lin(-15.0 - 6.0 * dice.roll()),
                            pitch,
                        });
                    }

                    for (number, piece) in pieces.iter().enumerate() {
                        // Sounds of a syllable run into each other, except
                        // behind the burst of a plosive.
                        if number > 0 && pieces[number - 1].sound != Sound::Burst {
                            time -= 0.02;
                        }
                        let start = (time * rate) as usize;
                        let count = (piece.seconds * rate) as usize;
                        time += piece.seconds;
                        syllables.push((start, start + count));
                        sounds.push(piece.sound);
                        let voiced = matches!(piece.sound, Sound::Vowel | Sound::Nasal);
                        let widths = match piece.sound {
                            Sound::Vowel => [70.0, 100.0, 150.0],
                            Sound::Nasal => [80.0, 350.0, 450.0],
                            Sound::Fricative | Sound::Burst => [500.0, 600.0, 700.0],
                        };
                        let mut formants = [Formant::new(), Formant::new(), Formant::new()];
                        for (formant, (&hz, width)) in
                            formants.iter_mut().zip(piece.formants.iter().zip(widths))
                        {
                            formant.tune(rate, hz, width);
                        }
                        let (rise, decay) = match piece.sound {
                            Sound::Burst => (0.001, 0.008),
                            _ => (0.02, 0.03),
                        };
                        let glide = piece.pitch * (0.1 * dice.roll() - 0.05);
                        sound.clear();
                        for index in 0..count {
                            let since = index as f32 / rate;
                            let left = (count - index) as f32 / rate;
                            let envelope = (since / rise).min(1.0) * (left / decay).min(1.0);
                            let source = if voiced {
                                let through = index as f32 / count as f32;
                                phase += (piece.pitch + glide * through) / rate;
                                let pulse = if phase >= 1.0 {
                                    phase -= 1.0;
                                    1.0
                                } else {
                                    0.0
                                };
                                tilt = pulse + tilt_pole * (tilt - pulse);
                                tilt
                            } else {
                                2.0 * noise.roll() - 1.0
                            };
                            let mut y = source;
                            for formant in &mut formants {
                                y = formant.run(y);
                            }
                            sound.push(envelope * y);
                        }
                        // As loud as it is meant to be, whatever the
                        // resonances made of it.
                        let power = sound.iter().map(|y| y * y).sum::<f32>() / count as f32;
                        let scale = piece.level / power.sqrt();
                        for (sample, y) in samples[start..start + count].iter_mut().zip(&sound) {
                            *sample += scale * y;
                        }
                    }
                }
                // Words run into each other or are a little apart.
                time += 0.08 * dice.roll() * dice.roll();
            }
            time += 0.35 + 0.6 * dice.roll();
        }
        finished(rate, len, samples, syllables, sounds)
    }

    /// The noise of a room at `level_db` (RMS): most of it low, as a fan
    /// makes it, over a little hiss.
    pub fn room(rate: f32, len: usize, level_db: f32, seed: u32) -> Vec<f32> {
        let mut dice = Dice(seed);
        let window = 1.0 - (-TAU * 400.0 / rate).exp();
        let mut low = 0.0;
        let mut noise: Vec<f32> = (0..len)
            .map(|_| {
                let white = 2.0 * dice.roll() - 1.0;
                low += window * (white - low);
                low + 0.05 * white
            })
            .collect();
        let power = noise.iter().map(|x| x * x).sum::<f32>() / len as f32;
        let scale = db_to_lin(level_db) / power.sqrt();
        for sample in &mut noise {
            *sample *= scale;
        }
        noise
    }

    /// Sample by sample the sum of two signals of the same length.
    pub fn mixed(one: &[f32], other: &[f32]) -> Vec<f32> {
        assert_eq!(one.len(), other.len());
        one.iter().zip(other).map(|(a, b)| a + b).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::LazyLock;

    use super::test_util::{Sound, Talk, lively, mixed, room, talk};
    use super::*;
    use crate::biquad::test_util::{noise, peak, rms, sine};
    use crate::calibration::{self, FrameMeter};
    use crate::denoise::{DenoiseSettings, Denoiser};

    const FS: f32 = 48_000.0;
    const SECOND: usize = 48_000;
    /// The gate's threshold as it comes; the stage's own line is 3 dB
    /// above it.
    const THRESHOLD_DB: f32 = -60.0;

    /// Half a minute of talking, made once for all tests, and a minute
    /// and a half of the livelier kind.
    static TALK: LazyLock<Talk> = LazyLock::new(|| talk(FS, 30.0, 7));
    static LIVELY: LazyLock<Talk> = LazyLock::new(|| lively(FS, 90.0, 7));

    fn on() -> LevellerSettings {
        LevellerSettings {
            enabled: true,
            ..LevellerSettings::default()
        }
    }

    /// What the stage did to a signal.
    struct Heard {
        output: Vec<f32>,
        /// The gain the stage had settled on, and the one it applied, at
        /// every sample.
        gain: Vec<f32>,
        applied: Vec<f32>,
    }

    /// Runs `input` through the stage, as with the noise suppression
    /// off: the sound in front of it is the signal itself. `spoken` says,
    /// sample by sample, what the network would: speech or not.
    fn hear(leveller: &mut Leveller, input: &[f32], spoken: impl Fn(usize) -> f32) -> Heard {
        hear_behind(leveller, input, input, spoken)
    }

    /// The same behind a noise suppression that made `input` of `sound`.
    fn hear_behind(
        leveller: &mut Leveller,
        input: &[f32],
        sound: &[f32],
        spoken: impl Fn(usize) -> f32,
    ) -> Heard {
        let mut heard = Heard {
            output: Vec::with_capacity(input.len()),
            gain: Vec::with_capacity(input.len()),
            applied: Vec::with_capacity(input.len()),
        };
        for (n, (&x, &sound)) in input.iter().zip(sound).enumerate() {
            heard.output.push(leveller.process(x, sound, spoken(n)));
            heard.gain.push(leveller.gain_db());
            heard.applied.push(leveller.applied_db());
        }
        heard
    }

    /// A voice `distance_db` quieter than calibrated, in a quiet room,
    /// with an ear that is never wrong.
    fn hear_voice(
        leveller: &mut Leveller,
        voice: &Talk,
        distance_db: f32,
        seconds: usize,
    ) -> Heard {
        let len = seconds * SECOND;
        let input = mixed(&voice.at(distance_db)[..len], &room(FS, len, -90.0, 3));
        let spoken = voice.spoken();
        hear(leveller, &input, |n| if spoken[n] { 1.0 } else { 0.0 })
    }

    /// The same with the plain talking.
    fn hear_talk(leveller: &mut Leveller, distance_db: f32, seconds: usize) -> Heard {
        hear_voice(leveller, &TALK, distance_db, seconds)
    }

    /// A stage that has listened to ten seconds of a voice that far away.
    fn settled(settings: &LevellerSettings, distance_db: f32) -> Leveller {
        let mut leveller = Leveller::new(FS, settings, THRESHOLD_DB);
        hear_talk(&mut leveller, distance_db, 10);
        leveller
    }

    fn range(values: &[f32]) -> (f32, f32) {
        values
            .iter()
            .fold((f32::MAX, f32::MIN), |(low, high), &value| {
                (low.min(value), high.max(value))
            })
    }

    /// How a gain moved: between where and where, the most it fell
    /// within a fiftieth of a second, and all its ups and downs added up,
    /// in dB.
    struct Movement {
        low: f32,
        high: f32,
        fall: f32,
        total: f32,
    }

    fn movement(gain: &[f32]) -> Movement {
        let (low, high) = range(gain);
        let fall = gain
            .iter()
            .zip(&gain[SECOND / 50..])
            .fold(0.0_f32, |most, (now, later)| most.max(now - later));
        let total = gain.windows(2).map(|pair| (pair[1] - pair[0]).abs()).sum();
        Movement {
            low,
            high,
            fall,
            total,
        }
    }

    #[test]
    fn the_ratios_are_the_decibels_they_stand_for() {
        assert!((power_to_db(PAUSE_TO_POWER) + 15.0).abs() < 1e-4);
        assert!((power_to_db(LOUD_TO_LEVEL) + 6.0).abs() < 1e-4);
        assert!((power_to_db(ENDED_TO_SPOKEN) + 10.0).abs() < 1e-4);
        assert!((power_to_db(QUIET_TO_BEGUN) + 4.0).abs() < 1e-4);
        // The line is where the gate's knee ends.
        assert_eq!(FLOOR_OVER_THRESHOLD_DB, 3.0);
        // The limits in distances, in a free field from 15 cm on.
        let distance = |db: f32| 0.15 * db_to_lin(db);
        assert!((distance(MAX_GAIN_DB) - 1.19).abs() < 0.01);
        assert!((distance(LevellerSettings::default().max_gain_db) - 0.84).abs() < 0.01);
        assert!((distance(BASS_FULL_AT_DB) - 0.47).abs() < 0.01);
        assert!((distance(REACH_DB) - 2.38).abs() < 0.01);
    }

    #[test]
    fn it_is_off_until_it_is_asked_for() {
        assert!(!LevellerSettings::default().enabled);
        let mut leveller = Leveller::new(FS, &LevellerSettings::default(), THRESHOLD_DB);
        assert!(!leveller.listens());
        // Whatever comes, and whatever the network says: every sample
        // leaves as it came, to the bit.
        let heard = hear_talk(&mut leveller, 13.0, 5);
        let input = mixed(
            &TALK.at(13.0)[..5 * SECOND],
            &room(FS, 5 * SECOND, -90.0, 3),
        );
        assert!(
            heard
                .output
                .iter()
                .zip(&input)
                .all(|(y, x)| y.to_bits() == x.to_bits())
        );
        assert_eq!(range(&heard.gain), (0.0, 0.0));
        assert_eq!(range(&heard.applied), (0.0, 0.0));
    }

    /// The generated talking is only worth anything if the network takes
    /// it for speech, and the pauses for pauses, at whatever rate. Of the
    /// livelier talking it has to take the vowels; what it makes of the
    /// quiet sounds between them is printed.
    #[test]
    fn the_network_takes_the_generated_talking_for_speech_at_every_rate() {
        for rate in crate::chain::SAMPLE_RATES.map(|rate| rate as f32) {
            for (name, talk, least) in [
                ("plain", talk(rate, 6.0, 7), 0.97),
                ("lively", lively(rate, 12.0, 7), 0.9),
            ] {
                let spoken = talk.spoken();
                let input = mixed(&talk.at(13.0), &room(rate, talk.samples.len(), -70.0, 5));
                let mut denoiser = Denoiser::new(rate, &DenoiseSettings::default()).unwrap();
                let delay = crate::denoise::latency_samples(rate);
                // The network's word on each sample of its output.
                let mut said = vec![0.0; input.len()];
                for (n, &x) in input.iter().enumerate() {
                    denoiser.process(x);
                    if n >= delay {
                        said[n - delay] = denoiser.voice_probability();
                    }
                }
                let sure = |from: usize, to: usize| {
                    said[from..to]
                        .iter()
                        .filter(|&&probability| probability >= SPEECH_PROBABILITY)
                        .count()
                };
                // The middle of every sound, by kind ...
                let mut kinds = [(0, 0); 4];
                for (&(start, end), &sound) in talk.syllables.iter().zip(&talk.sounds) {
                    let quarter = (end - start) / 4;
                    let kind = &mut kinds[sound as usize];
                    kind.0 += end - start - 2 * quarter;
                    kind.1 += sure(start + quarter, end - quarter);
                }
                let share = |(all, sure): (usize, usize)| sure as f32 / all.max(1) as f32;
                // ... and what is at least a tenth of a second away from
                // any.
                let tenth = rate as usize / 10;
                let (mut pauses, mut fooled) = (0, 0);
                for n in (tenth..input.len() - delay - tenth).step_by(tenth / 10) {
                    if !spoken[n - tenth..n + tenth].contains(&true) {
                        pauses += 1;
                        fooled += sure(n, n + 1);
                    }
                }
                let fooled = fooled as f32 / pauses as f32;
                let vowels = share(kinds[Sound::Vowel as usize]);
                println!(
                    "{rate:>6} Hz, {name:<6}: speech in {:.1} % of the vowels, {:.0} % of the \
                     nasals, {:.0} % of the fricatives, {:.0} % of the bursts, {:.1} % of the \
                     pauses",
                    vowels * 100.0,
                    share(kinds[Sound::Nasal as usize]) * 100.0,
                    share(kinds[Sound::Fricative as usize]) * 100.0,
                    share(kinds[Sound::Burst as usize]) * 100.0,
                    fooled * 100.0
                );
                assert!(talk.syllables.len() > 10, "{rate} Hz, {name}");
                assert!(pauses > 50, "{rate} Hz, {name}");
                assert!(vowels > least, "{rate} Hz, {name}: {vowels}");
                assert!(fooled < 0.01, "{rate} Hz, {name}: {fooled}");
            }
        }
    }

    /// What makes the livelier talking harder than the plain one, in
    /// numbers: peaks further above its level, syllables that differ
    /// more, and quiet sounds between the vowels, some of which begin a
    /// word.
    #[test]
    fn the_livelier_talking_has_the_peaks_and_the_variety_of_speech() {
        struct Figures {
            crest: f32,
            spread: f32,
            nasals: f32,
            fricatives: f32,
        }
        let figures = |talk: &Talk| {
            // Calibration measures it at the level it aims for.
            let frames: Vec<_> = FrameMeter::new(FS).frames(&talk.samples).collect();
            let level = calibration::speech_level_db(&frames, -70.0).unwrap();
            assert!((level - NOMINAL_SPEECH_DB).abs() < 0.05, "{level}");
            let levels = |kind: Sound| -> Vec<f32> {
                talk.syllables
                    .iter()
                    .zip(&talk.sounds)
                    .filter(|&(_, &sound)| sound == kind)
                    .map(|(&(start, end), _)| lin_to_db(rms(&talk.samples[start..end])))
                    .collect()
            };
            let mean = |levels: &[f32]| levels.iter().sum::<f32>() / levels.len().max(1) as f32;
            let vowels = levels(Sound::Vowel);
            let middle = mean(&vowels);
            let spread = (vowels.iter().map(|db| (db - middle).powi(2)).sum::<f32>()
                / vowels.len() as f32)
                .sqrt();
            Figures {
                crest: lin_to_db(peak(&talk.samples)) - NOMINAL_SPEECH_DB,
                spread,
                nasals: mean(&levels(Sound::Nasal)) - middle,
                fricatives: mean(&levels(Sound::Fricative)) - middle,
            }
        };
        let plain = figures(&TALK);
        println!(
            "plain:     peaks {:.1} dB over the level, vowels differ by {:.1} dB",
            plain.crest, plain.spread
        );
        assert!(plain.crest < 15.5, "{}", plain.crest);
        assert!(plain.spread < 2.5, "{}", plain.spread);
        for seed in [7, 11, 23] {
            let talk = lively(FS, 30.0, seed);
            let lively = figures(&talk);
            println!(
                "lively {seed:>2}: peaks {:.1} dB over the level, vowels differ by {:.1} dB, \
                 nasals {:.1} dB and fricatives {:.1} dB under the vowels",
                lively.crest, lively.spread, -lively.nasals, -lively.fricatives
            );
            assert!(lively.crest > 16.5, "{seed}: {}", lively.crest);
            assert!(lively.spread > 3.0, "{seed}: {}", lively.spread);
            assert!(lively.nasals < -5.0, "{seed}: {}", lively.nasals);
            assert!(lively.fricatives < -9.0, "{seed}: {}", lively.fricatives);
            // Words that begin softly: a quiet sound after a gap.
            let soft = talk
                .syllables
                .windows(2)
                .zip(&talk.sounds[1..])
                .filter(|&(pair, &sound)| {
                    pair[1].0 > pair[0].1 + SECOND / 50
                        && matches!(sound, Sound::Nasal | Sound::Fricative)
                })
                .count();
            assert!(soft > 10, "{seed}: {soft}");
        }
    }

    #[test]
    fn it_follows_a_voice_that_has_moved_away() {
        for (name, voice, seconds) in [("plain", &*TALK, 30), ("lively", &*LIVELY, 60)] {
            // 30 cm, 65 cm and 85 cm instead of 15 cm, in a free field.
            for distance_db in [6.0, 13.0, 15.0] {
                let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
                let heard = hear_voice(&mut leveller, voice, distance_db, seconds);
                // After fifteen seconds it is there, within the play it
                // leaves itself, and has not been far above on the way.
                let (low, high) = range(&heard.gain[15 * SECOND..]);
                let most = range(&heard.gain).1;
                assert!(
                    low > distance_db - PLAY_DB,
                    "{name}, {distance_db} dB: {low}"
                );
                assert!(
                    high < distance_db + PLAY_DB,
                    "{name}, {distance_db} dB: {high}"
                );
                assert!(most < distance_db + 3.0, "{name}, {distance_db} dB: {most}");
                // The voice comes out about as loud as calibrated.
                let spoken = voice.spoken();
                let voiced = |signal: &[f32]| -> Vec<f32> {
                    (15 * SECOND..seconds * SECOND)
                        .filter(|&n| spoken[n])
                        .map(|n| signal[n])
                        .collect()
                };
                let level = lin_to_db(rms(&voiced(&heard.output)) / rms(&voiced(&voice.samples)));
                println!(
                    "{name}, {distance_db} dB away: gain {low:.1} to {high:.1} dB ({most:.1} dB \
                     at most on the way), level {level:+.1} dB"
                );
                assert!(level.abs() < 2.0, "{name}, {distance_db} dB: {level} dB");
            }
        }
    }

    #[test]
    fn at_the_calibrated_distance_there_is_nothing_to_make_up() {
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let heard = hear_talk(&mut leveller, 0.0, 30);
        assert_eq!(range(&heard.gain), (0.0, 0.0));
        // Nor for a livelier voice, whose quiet phrases are well under
        // its level, in a minute and a half.
        for seed in [7, 11, 23] {
            let voice = lively(FS, 90.0, seed);
            let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
            let heard = hear_voice(&mut leveller, &voice, 0.0, 90);
            let most = range(&heard.gain).1;
            println!("lively {seed}, at the calibrated distance: at most {most:.2} dB");
            assert!(most < 1.0, "{seed}: {most}");
        }
    }

    #[test]
    fn a_louder_voice_is_not_turned_down() {
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let heard = hear_talk(&mut leveller, -10.0, 10);
        assert_eq!(range(&heard.gain), (0.0, 0.0));
        let input = mixed(
            &TALK.at(-10.0)[..10 * SECOND],
            &room(FS, 10 * SECOND, -90.0, 3),
        );
        assert!(heard.output == input);
    }

    #[test]
    fn it_holds_still_in_silence_and_in_noise() {
        let mut leveller = settled(&on(), 13.0);
        let gain = leveller.gain_db();
        assert!(gain > 10.0, "{gain}");

        // Ten seconds of nothing at all.
        let heard = hear(&mut leveller, &vec![0.0; 10 * SECOND], |_| 0.0);
        assert_eq!(range(&heard.gain), (gain, gain));
        assert_eq!(range(&heard.applied[SECOND / 10..]).1, 0.0);

        // The room, from quiet to louder than the gate's threshold. The
        // network does not take it for a voice.
        for level_db in [-80.0, -65.0, -50.0, -40.0] {
            let noise = room(FS, 10 * SECOND, level_db, 9);
            let heard = hear(&mut leveller, &noise, |_| 0.02);
            assert_eq!(range(&heard.gain), (gain, gain), "{level_db} dB");
        }
        // And a voice afterwards is turned up as before.
        let heard = hear_talk(&mut leveller, 13.0, 3);
        assert!(range(&heard.applied).1 > 10.0);
    }

    #[test]
    fn what_the_network_does_not_take_for_a_voice_is_not_followed() {
        let spoken = TALK.spoken();
        let input = mixed(
            &TALK.at(13.0)[..10 * SECOND],
            &room(FS, 10 * SECOND, -90.0, 3),
        );
        // Not sure enough, as with a tone or a chord.
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let heard = hear(
            &mut leveller,
            &input,
            |n| if spoken[n] { 0.85 } else { 0.0 },
        );
        assert_eq!(range(&heard.gain), (0.0, 0.0));
        assert!(heard.output == input);

        // Sure, but only for two frames at a time, as with a click.
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let heard = hear(&mut leveller, &input, |n| {
            if spoken[n] && n % 4_800 < 960 {
                1.0
            } else {
                0.0
            }
        });
        assert_eq!(range(&heard.gain), (0.0, 0.0));

        // A voice 36 dB down is not the speaker at a distance. (A few of
        // its loudest moments are within reach; they do not add up.)
        let far = mixed(
            &TALK.at(36.0)[..10 * SECOND],
            &room(FS, 10 * SECOND, -90.0, 3),
        );
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let heard = hear(&mut leveller, &far, |n| if spoken[n] { 1.0 } else { 0.0 });
        assert_eq!(range(&heard.gain), (0.0, 0.0));
    }

    #[test]
    fn it_respects_the_limit() {
        for limit in [0.0, 3.0, 6.0, 12.0] {
            let settings = LevellerSettings {
                max_gain_db: limit,
                ..on()
            };
            let mut leveller = Leveller::new(FS, &settings, THRESHOLD_DB);
            let heard = hear_talk(&mut leveller, 16.0, 12);
            // Never over it, and at it in the end.
            assert_eq!(range(&heard.gain).1, limit);
            let applied = range(&heard.applied).1;
            assert!(applied <= limit && applied >= limit * 0.999, "{applied}");
            assert_eq!(leveller.gain_db(), limit);
        }
        // A voice that is further away than the limit makes up for.
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let heard = hear_talk(&mut leveller, 21.0, 20);
        assert_eq!(range(&heard.gain).1, 15.0);
    }

    #[test]
    fn a_limit_that_is_lowered_takes_the_gain_with_it() {
        let mut leveller = settled(&on(), 13.0);
        assert!(leveller.gain_db() > 10.0);
        leveller.set(
            &LevellerSettings {
                max_gain_db: 4.0,
                ..on()
            },
            THRESHOLD_DB,
        );
        // Within a hundredth of a second, in small steps.
        let heard = hear(&mut leveller, &vec![0.0; 480], |_| 0.0);
        assert_eq!(leveller.gain_db(), 4.0);
        for pair in heard.gain.windows(2) {
            assert!(pair[0] - pair[1] < 0.07);
        }
    }

    #[test]
    fn numbers_out_of_range_are_brought_back() {
        let set = |max_gain_db: f32, bass_db: f32, threshold_db: f32| {
            let settings = LevellerSettings {
                enabled: true,
                max_gain_db,
                bass_db,
            };
            Leveller::new(FS, &settings, threshold_db)
        };
        let leveller = set(40.0, 20.0, 12.0);
        assert_eq!(leveller.max_gain_db, MAX_GAIN_DB);
        assert!((leveller.bass_share - (db_to_lin(MAX_BASS_DB) - 1.0)).abs() < 1e-6);
        assert_eq!(leveller.floor_db, FLOOR_OVER_THRESHOLD_DB);
        let leveller = set(-5.0, -5.0, -200.0);
        assert_eq!(leveller.max_gain_db, 0.0);
        assert_eq!(leveller.bass_share, 0.0);
        // What is not a number: no gain, no bass, and nothing counts as
        // being above the threshold.
        let mut leveller = set(f32::NAN, f32::NAN, f32::NAN);
        assert_eq!(leveller.max_gain_db, 0.0);
        assert_eq!(leveller.bass_share, 0.0);
        assert_eq!(leveller.floor_db, FLOOR_OVER_THRESHOLD_DB);
        let heard = hear_talk(&mut leveller, 13.0, 3);
        assert!(heard.output.iter().all(|y| y.is_finite()));
        assert_eq!(range(&heard.gain), (0.0, 0.0));
    }

    #[test]
    fn the_gain_is_given_back_when_the_voice_comes_close_again() {
        let mut leveller = settled(&on(), 13.0);
        let before = leveller.gain_db();
        assert!(before > 10.0);
        // The same talking from its start, at the calibrated level.
        let heard = hear_talk(&mut leveller, 0.0, 10);
        let (first, _) = TALK.syllables[0];
        let ms = SECOND / 1_000;
        // Up to the first syllable nothing happens. Then the gain goes as
        // far as the syllable proves, while it is still swelling, and the
        // rest with the level over the next second.
        assert_eq!(heard.gain[first - 1], before);
        let after = |milliseconds: usize| heard.gain[first + milliseconds * ms];
        println!(
            "gain {before:.1} dB; after 10 ms {:.1}, 30 ms {:.1}, 50 ms {:.1}, 100 ms {:.1}, \
             300 ms {:.1}, 1 s {:.1}, 5 s {:.1} dB",
            after(10),
            after(30),
            after(50),
            after(100),
            after(300),
            after(1_000),
            after(5_000)
        );
        assert!(after(50) < 8.0, "{}", after(50));
        assert!(after(100) < 6.0, "{}", after(100));
        assert!(after(1_000) < 2.5, "{}", after(1_000));
        assert!(after(5_000) < 0.5, "{}", after(5_000));
        // It did not come back on the way, and never went faster than a
        // wave can bear.
        let mut lowest = before;
        for &gain in &heard.gain[..first + SECOND] {
            lowest = lowest.min(gain);
            assert!(gain < lowest + 0.5, "{gain} after {lowest}");
        }
        let step = FALL_DB_PER_S / FS + BACK_DB_PER_S / FS;
        assert!(
            heard
                .gain
                .windows(2)
                .all(|pair| pair[0] - pair[1] <= step * 1.01)
        );
        // What leaves the stage of that first syllable is louder than it
        // came, by what was left of the gain while it lasted, and a
        // little louder than the loudest syllables of the calibrated
        // voice. The compressor behind sees to the rest, and the limiter
        // to the first cycles, which rise faster than the gain goes (see
        // the tests of the chain).
        let (start, end) = TALK.syllables[0];
        let level = |signal: &[f32]| lin_to_db(rms(signal));
        let loudest = TALK
            .syllables
            .iter()
            .map(|&(start, end)| level(&TALK.samples[start..end]))
            .fold(f32::MIN, f32::max);
        let own = level(&TALK.samples[start..end]);
        let out = level(&heard.output[start..end]);
        println!(
            "the first syllable: {:+.1} dB against how it came, {:+.1} dB against the loudest \
             syllable of the calibrated voice",
            out - own,
            out - loudest
        );
        assert!(out - own < 8.0, "{} dB", out - own);
        assert!(out - loudest < 6.0, "{} dB", out - loudest);
    }

    #[test]
    fn a_bang_takes_the_gain_back_and_speech_brings_it_again() {
        let mut leveller = settled(&on(), 13.0);
        let before = leveller.gain_db();
        // A door: a twentieth of a second near full scale. Nobody speaks.
        let mut bang = vec![0.0; SECOND];
        bang[1_000..3_400].copy_from_slice(&sine(180.0, 0.8, FS, 2_400));
        let heard = hear(&mut leveller, &bang, |_| 0.0);
        assert!(leveller.gain_db() <= PLAY_DB, "{}", leveller.gain_db());
        // It was turned up for as long as the gain took to go.
        let loudest = peak(&heard.output);
        assert!(loudest < 0.8 * db_to_lin(before), "{loudest}");
        // The voice, still that far away, gets it back.
        let heard = hear_talk(&mut leveller, 13.0, 12);
        assert!(leveller.gain_db() > before - 1.5, "{}", leveller.gain_db());
        let back = heard.gain.iter().position(|&gain| gain > before - 3.0);
        println!(
            "the gain is back within 3 dB after {:.1} s",
            back.unwrap() as f32 / FS
        );
        assert!(back.unwrap() < 8 * SECOND);
    }

    /// What the network takes for a voice and is far louder than one
    /// leaves no more behind than a voice at the calibrated level would:
    /// the levels do not go higher than that, so they do not have to come
    /// down from there.
    #[test]
    fn a_loud_sound_taken_for_speech_does_not_keep_the_gain_away() {
        let back_after = |seconds: usize, amplitude: f32| {
            let mut leveller = settled(&on(), 13.0);
            let before = leveller.gain_db();
            // Three bursts of it, each as long as a word.
            let mut loud = sine(100.0, amplitude, FS, seconds * SECOND);
            for (n, x) in loud.iter_mut().enumerate() {
                if n % (2 * SECOND / 3) > SECOND / 2 {
                    *x = 0.0;
                }
            }
            hear(&mut leveller, &loud, |_| 1.0);
            assert!(leveller.gain_db() < PLAY_DB, "{}", leveller.gain_db());
            let heard = hear_talk(&mut leveller, 13.0, 15);
            let back = heard.gain.iter().position(|&gain| gain > before - 3.0);
            back.unwrap() as f32 / FS
        };
        // A voice at the calibrated level, a tone at full scale, and one
        // at the most the chain lets in.
        let (calm, full, most) = (back_after(2, 0.09), back_after(2, 1.0), back_after(2, 64.0));
        println!("the gain is back within 3 dB after {calm:.1} s, {full:.1} s and {most:.1} s");
        assert!(calm < 8.0, "{calm}");
        assert!(full < calm + 1.0, "{full} / {calm}");
        assert!(most < calm + 1.0, "{most} / {calm}");
    }

    /// The chain keeps such samples away from the stage. If one gets
    /// through, it counts as very loud and is over like anything loud.
    #[test]
    fn a_sample_that_is_no_number_is_over_like_a_bang() {
        for odd in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, f32::MAX] {
            let mut leveller = settled(&on(), 13.0);
            leveller.process(odd, odd, 0.0);
            // (What comes out for a while is the low band dying away.)
            let heard = hear(&mut leveller, &vec![0.0; SECOND], |_| 0.0);
            assert!(heard.output.iter().all(|y| y.is_finite()), "{odd}");
            assert!(
                heard.output[SECOND / 2..].iter().all(|&y| y == 0.0),
                "{odd}"
            );
            assert!(
                leveller.gain_db() <= PLAY_DB,
                "{odd}: {}",
                leveller.gain_db()
            );
            // The room is left alone ...
            let quiet = room(FS, SECOND, -75.0, 5);
            let heard = hear(&mut leveller, &quiet, |_| 0.0);
            assert!(heard.output == quiet, "{odd}");
            // ... and the voice gets its gain back, bass and all.
            let heard = hear_talk(&mut leveller, 13.0, 12);
            assert!(heard.output.iter().all(|y| y.is_finite()), "{odd}");
            assert!(leveller.gain_db() > 10.5, "{odd}: {}", leveller.gain_db());
        }
    }

    /// The sound in front of the noise suppression is bounded like the
    /// signal: what is louder than the loudest, or not a number, counts as
    /// the loudest for the moment it lasts.
    #[test]
    fn a_sound_that_is_no_number_counts_as_the_loudest() {
        let loudest = LOUDEST * LOUDEST * (1.0 - smoothing_coeff(LEVEL_WINDOW_S, FS));
        for odd in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, f32::MAX, 2.0e3] {
            let mut leveller = settled(&on(), 13.0);
            hear(&mut leveller, &vec![0.0; SECOND], |_| 0.0);
            let gain = leveller.gain_db();
            leveller.process(0.0, odd, 0.0);
            let level = leveller.sound_short;
            assert!((level / loudest - 1.0).abs() < 1e-3, "{odd}: {level}");
            // It is over within a second, and has moved nothing.
            hear(&mut leveller, &vec![0.0; SECOND], |_| 0.0);
            assert_eq!(leveller.sound_short, LEAST_POWER, "{odd}");
            assert_eq!(leveller.gain_db(), gain, "{odd}");
        }
    }

    #[test]
    fn it_settles_without_pumping() {
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let heard = hear_talk(&mut leveller, 13.0, 30);
        // On the way up the gain only rises ...
        let arrived = heard.gain.iter().position(|&gain| gain > 10.5).unwrap();
        assert!(arrived < 8 * SECOND, "{arrived}");
        assert!(
            heard.gain[..arrived]
                .windows(2)
                .all(|pair| pair[1] >= pair[0])
        );
        // ... and once it has heard twelve seconds of the voice it moves
        // by less than a decibel in the eighteen that follow.
        let settled = movement(&heard.gain[12 * SECOND..]);
        println!(
            "plain: within 2.5 dB of the distance after {:.1} s; then between {:.2} and {:.2} dB",
            arrived as f32 / FS,
            settled.low,
            settled.high
        );
        assert!(settled.high - settled.low < 1.0);
    }

    /// The plain talking is kind to a gain: its syllables are alike and
    /// its peaks all the same. Speech is not. Three livelier voices at
    /// two distances, a minute and a half each: once the gain has
    /// arrived it stays within the play, what it moves it moves slowly,
    /// and it does not go back and forth.
    #[test]
    fn it_stays_put_while_a_lively_voice_talks_on() {
        for seed in [7, 11, 23] {
            let voice = lively(FS, 90.0, seed);
            for distance_db in [6.0, 13.0] {
                let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
                let heard = hear_voice(&mut leveller, &voice, distance_db, 90);
                let arrived = heard
                    .gain
                    .iter()
                    .position(|&gain| gain > distance_db - 2.5)
                    .unwrap();
                let settled = movement(&heard.gain[20 * SECOND..]);
                println!(
                    "lively {seed:>2}, {distance_db:>2} dB away: within 2.5 dB after {:.1} s; \
                     then between {:.2} and {:.2} dB, {:.1} dB of movement in 70 s, at most \
                     {:.2} dB down within 20 ms",
                    arrived as f32 / FS,
                    settled.low,
                    settled.high,
                    settled.total,
                    settled.fall
                );
                assert!(arrived < 10 * SECOND, "{seed}, {distance_db}: {arrived}");
                assert!(
                    settled.high - settled.low < PLAY_DB,
                    "{seed}, {distance_db}: {} to {}",
                    settled.low,
                    settled.high
                );
                assert!(
                    settled.total < 6.0,
                    "{seed}, {distance_db}: {}",
                    settled.total
                );
                assert!(
                    settled.fall < 1.0,
                    "{seed}, {distance_db}: {}",
                    settled.fall
                );
            }
        }
    }

    /// The network is sure of some sounds that are no voice. What does
    /// not rise and fall as speech does is not followed, whatever the
    /// network says of it: here it says "speech" all the time.
    #[test]
    fn a_steady_sound_is_not_speech_whatever_the_network_says() {
        let len = 20 * SECOND;
        let sounds: [(&str, Vec<f32>); 4] = [
            ("hiss, -44 dBFS", noise(db_to_lin(-44.0) * 1.732, len, 9)),
            ("hiss, -36 dBFS", noise(db_to_lin(-36.0) * 1.732, len, 9)),
            ("tone of 440 Hz, -35 dBFS", sine(440.0, 0.025, FS, len)),
            ("fan, -40 dBFS", room(FS, len, -40.0, 4)),
        ];
        for (name, sound) in &sounds {
            // From the start, and beginning after a silence.
            let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
            let heard = hear(&mut leveller, sound, |_| 1.0);
            let from_the_start = range(&heard.gain).1;
            let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
            hear(&mut leveller, &vec![0.0; 5 * SECOND], |_| 0.0);
            let heard = hear(&mut leveller, sound, |_| 1.0);
            let after_silence = range(&heard.gain).1;
            // With a gain settled on a voice.
            let mut leveller = settled(&on(), 13.0);
            hear(&mut leveller, &vec![0.0; SECOND], |_| 0.0);
            let (gain, level) = (leveller.gain_db(), leveller.level_db);
            let heard = hear(&mut leveller, sound, |_| 1.0);
            let (low, high) = range(&heard.gain);
            println!(
                "{name:<26} gain {from_the_start:.2} dB from the start, {after_silence:.2} dB \
                 after a silence; a gain of {gain:.2} dB stays between {low:.2} and {high:.2} dB"
            );
            assert_eq!(from_the_start, 0.0, "{name}");
            assert_eq!(after_silence, 0.0, "{name}");
            // (The gain may have been on its way to where the voice
            // asked for it. The level it is set by does not go down; up
            // it may, which asks for less.)
            assert!(leveller.level_db >= level, "{name}");
            assert!(
                low > gain - 1.0 && high < gain + 0.5,
                "{name}: {low} to {high}"
            );
        }
    }

    /// A minute of a hiss at -40 dBFS that is on for `on_s` seconds and
    /// off for one, by turns, and the largest gain the stage settled on.
    /// `sure` says, from the seconds a burst has lasted and the seconds
    /// it lasts in all, whether the network takes it for speech then.
    fn most_gain_for_bursts(on_s: f32, sure: impl Fn(f32, f32) -> bool) -> f32 {
        let (sounding, period) = ((on_s * FS) as usize, ((on_s + 1.0) * FS) as usize);
        let mut hiss = noise(db_to_lin(-40.0) * 1.732, 60 * SECOND, 9);
        for (n, x) in hiss.iter_mut().enumerate() {
            if n % period >= sounding {
                *x = 0.0;
            }
        }
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let heard = hear(&mut leveller, &hiss, |n| {
            let since = n % period;
            if since < sounding && sure(since as f32 / FS, on_s) {
                1.0
            } else {
                0.0
            }
        });
        range(&heard.gain).1
    }

    /// The other half of the rule: what lasts longer than a word is
    /// forgotten, and counts for nothing when it ends at last (unless it
    /// has kept growing, see
    /// `a_sound_that_keeps_growing_is_a_word_whenever_it_is_cut_off`). A
    /// hiss that the network is sure of all the time it sounds: in bursts
    /// as long as words it is followed like words, in longer ones it is
    /// not.
    #[test]
    fn a_sound_that_lasts_longer_than_a_word_is_forgotten_when_it_ends() {
        let always = |on_s: f32| most_gain_for_bursts(on_s, |_, _| true);
        let words = [0.5, 1.5].map(always);
        let longer = [2.1, 3.0, 4.0, 10.0, 30.0].map(always);
        println!(
            "a hiss 16 dB under the calibrated level, a minute of it: in bursts of 0.5 and \
             1.5 s a gain of {:.1} and {:.1} dB, in bursts of 2.1, 3, 4, 10 and 30 s {longer:.2?} dB",
            words[0], words[1]
        );
        assert!(words.iter().all(|&gain| gain > 10.0), "{words:?}");
        assert_eq!(longer, [0.0; 5]);
    }

    /// How long a word may be. Its time counts from the beginning of the
    /// stretch in which the sound was last quiet, a quarter of a second:
    /// a sound that begins late in such a stretch has that much less
    /// than the two seconds. A hiss in bursts, one every 2.75 s (eleven
    /// stretches, so that all bursts of a minute begin alike), which
    /// takes a twentieth of a second more to fall. Beginning 0.2 s into
    /// a stretch, a burst of 1.7 s is still a word and one of 1.8 s is
    /// not; beginning with a stretch, one of 1.9 s is.
    #[test]
    fn a_word_s_time_is_cut_short_by_no_more_than_a_stretch() {
        let most_gain = |on_s: f32, into_stretch_s: f32| {
            let (sounding, period) = ((on_s * FS) as usize, 11 * SECOND / 4);
            let begins = (into_stretch_s * FS) as usize;
            let sounds = |n: usize| (n + period - begins) % period < sounding;
            let mut hiss = noise(db_to_lin(-40.0) * 1.732, 60 * SECOND, 9);
            for (n, x) in hiss.iter_mut().enumerate() {
                if !sounds(n) {
                    *x = 0.0;
                }
            }
            let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
            assert_eq!(period as u32 % leveller.stretch, 0);
            let sure = |n: usize| if sounds(n) { 1.0 } else { 0.0 };
            range(&hear(&mut leveller, &hiss, sure).gain).1
        };
        let (late, later, early) = (
            most_gain(1.7, 0.2),
            most_gain(1.8, 0.2),
            most_gain(1.9, 0.0),
        );
        println!(
            "a hiss in bursts that begin 0.2 s into a stretch: {late:.1} dB for 1.7 s, \
             {later:.1} dB for 1.8 s; in bursts of 1.9 s that begin with one: {early:.1} dB"
        );
        assert!(late > 10.0, "{late}");
        assert_eq!(later, 0.0);
        assert!(early > 10.0, "{early}");
    }

    /// The time of a sound runs on the clock. The network is not sure of
    /// a noise all the time it lasts: of some only now and then, of some
    /// only at the beginning (behind the noise suppression there is
    /// nothing left of it after a second), of some only after seconds.
    /// Counted in time taken for speech, such a noise was a word when it
    /// ended, however long it had lasted, and was turned up to the limit.
    #[test]
    fn a_sound_is_no_word_for_having_been_taken_for_speech_only_a_little() {
        type Sure = fn(f32, f32) -> bool;
        let ways: [(&str, Sure); 5] = [
            // A tenth of a second in every half, and a twentieth in
            // every whole one.
            ("a fifth of the time", |since, _| since % 0.5 < 0.1),
            ("a twentieth of the time", |since, _| since % 1.0 < 0.05),
            ("in its first second", |since, _| since < 1.0),
            ("in its last second and a half", |since, on_s| {
                since > on_s - 1.5
            }),
            ("in its last half second", |since, on_s| since > on_s - 0.5),
        ];
        println!("a hiss in bursts of 3, 4, 10 and 30 s that the network is sure of ...");
        for (name, sure) in ways {
            let gains = [3.0, 4.0, 10.0, 30.0].map(|on_s| most_gain_for_bursts(on_s, sure));
            println!("  {name:<30} {gains:.2?} dB");
            assert_eq!(gains, [0.0; 4], "{name}");
        }
        // In bursts as long as words it is followed, whenever in them
        // the network is sure: a word's time is remembered in full.
        let words = [ways[0].1, ways[4].1].map(|sure| most_gain_for_bursts(1.5, sure));
        println!("  ... and in bursts of 1.5 s, the first and the last way: {words:.1?} dB");
        assert!(words.iter().all(|&gain| gain > 10.0), "{words:?}");
    }

    /// A minute of a hiss that grows by `per_s` dB a second for three
    /// seconds, up to -40 dBFS, and is then cut off or `falls` as slowly
    /// as it grew, with three seconds of nothing before the next. The
    /// network is sure of it for all the time it sounds. The largest
    /// gain the stage settled on.
    fn most_gain_for_a_hiss_that_grows(per_s: f32, falls: bool) -> f32 {
        const GROWS_S: f32 = 3.0;
        let sounds_s = if falls { 2.0 * GROWS_S } else { GROWS_S };
        let (sounding, period) = ((sounds_s * FS) as usize, ((sounds_s + 3.0) * FS) as usize);
        let mut hiss = noise(db_to_lin(-40.0) * 1.732, 60 * SECOND, 9);
        for (n, x) in hiss.iter_mut().enumerate() {
            let since = (n % period) as f32 / FS;
            *x *= if n % period < sounding {
                db_to_lin(-per_s * (GROWS_S - since).abs())
            } else {
                0.0
            };
        }
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let sure = |n: usize| if n % period < sounding { 1.0 } else { 0.0 };
        range(&hear(&mut leveller, &hiss, sure).gain).1
    }

    /// Where "what lasts longer than a word is forgotten" ends. Whether
    /// a word begins is asked again when the last one's time is up, and
    /// quiet is measured against the sound as it is then: a sound that
    /// has grown by 10 dB within the last two seconds was quiet within
    /// them, by that measure, and a word begins. For as long as the sound
    /// keeps growing like that it is one word after another, and when it
    /// is cut off the last of them ends as a word does: the sound is
    /// followed, although it lasted longer than a word. One that falls
    /// as slowly as it grew has not fallen far enough when the time of
    /// its last word is up, and is not followed. This is how the rule
    /// stands, not how it is meant: the README and the comment on
    /// `WORD_S` say so, and change with this test if the rule does.
    #[test]
    fn a_sound_that_keeps_growing_is_a_word_whenever_it_is_cut_off() {
        const PER_S: [f32; 6] = [4.0, 5.0, 6.0, 7.0, 8.0, 10.0];
        let cut_off = PER_S.map(|per_s| most_gain_for_a_hiss_that_grows(per_s, false));
        let falling = PER_S.map(|per_s| most_gain_for_a_hiss_that_grows(per_s, true));
        println!(
            "a hiss that grows by 4, 5, 6, 7, 8 and 10 dB a second for three seconds, up to \
             16 dB under the calibrated level, a minute of it: cut off {cut_off:.1?} dB, \
             falling as it grew {falling:.1?} dB"
        );
        // Up to 5 dB a second it is a sound that lasts, from 8 dB a
        // second on a word. (The line is between 6 and 7.)
        assert_eq!(cut_off[..2], [0.0; 2]);
        assert!(cut_off[4..].iter().all(|&gain| gain > 10.0), "{cut_off:?}");
        assert_eq!(falling, [0.0; 6]);
    }

    /// What is gathered is the word, not what it stands in. A hiss that
    /// does not change and that the network is sure of, and a louder
    /// sound on top of it for a fifth of every second: the hiss was there
    /// two seconds ago, and is not gathered between two of them. (While
    /// every end of a word gave what followed it a word's time, it was,
    /// and the level went 6 dB down, as far as the knocks let it. The
    /// level of the syllables is still measured over all that is taken
    /// for speech, the hiss between the knocks too, which leaves it
    /// 3.5 dB under the knocks. That is a decibel more than the play of
    /// the gain: there is 1.0 dB of gain where there is nothing to make
    /// up. A steady sound under a voice that the network takes for
    /// speech does the same to the voice's level, a held tone or a drone
    /// more than a hiss; the README has it under "What it cannot do".)
    #[test]
    fn a_steady_sound_under_sounds_that_come_in_words_is_not_gathered() {
        let len = 60 * SECOND;
        let hiss = noise(db_to_lin(-40.0) * 1.732, len, 9);
        // At the calibrated level, where there is nothing to make up.
        let knocks: Vec<f32> = sine(180.0, db_to_lin(NOMINAL_SPEECH_DB) * 1.414, FS, len)
            .iter()
            .enumerate()
            .map(|(n, &x)| if n % SECOND < SECOND / 5 { x } else { 0.0 })
            .collect();
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let heard = hear(&mut leveller, &mixed(&hiss, &knocks), |_| 1.0);
        let level = leveller.level_db;
        println!(
            "a hiss at -40 dBFS under a knock at the calibrated level every second: level \
             {level:.1} dBFS, gain {:.2} dB",
            range(&heard.gain).1
        );
        assert!(level > NOMINAL_SPEECH_DB - 4.0, "{level}");
        assert!(range(&heard.gain).1 < PLAY_DB / 2.0);
    }

    /// At the beginning of a word the level to fall from is still that of
    /// what was said before: here the calibrated one, which the stage
    /// starts from. A noise 9 dB under it wavers around what would be
    /// quiet for that level, and its own wavering looked like the quiet
    /// before a word: the noise passed for one that had just begun
    /// whenever the network made up its mind about it. A fan in bursts
    /// of two and a half seconds, of which the network is sure from the
    /// middle of each on, at levels from 8.5 to 9.5 dB under. (With a
    /// word's time counted in time taken for speech all of them were
    /// turned up within half a minute, by 8.3 to 9.3 dB; with the time
    /// on the clock and quiet asked of the remembered level alone, those
    /// from 8.8 to 9.2 dB under still were, by 4.4 dB.)
    #[test]
    fn a_sound_does_not_begin_where_it_wavers() {
        let (sounding, period) = (5 * SECOND / 2, 7 * SECOND / 2);
        let gains: Vec<f32> = (85..=95)
            .map(|tenths| {
                let level_db = NOMINAL_SPEECH_DB - tenths as f32 / 10.0;
                let mut fan = room(FS, 30 * SECOND, level_db, 4);
                for (n, x) in fan.iter_mut().enumerate() {
                    if n % period >= sounding {
                        *x = 0.0;
                    }
                }
                let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
                let heard = hear(&mut leveller, &fan, |n| {
                    if (sounding / 2..sounding).contains(&(n % period)) {
                        1.0
                    } else {
                        0.0
                    }
                });
                range(&heard.gain).1
            })
            .collect();
        assert!(gains.iter().all(|&gain| gain == 0.0), "{gains:?}");
    }

    /// The size of that bound. A tone 9 to 10 dB under the level the
    /// stage starts from, whose level goes up and down once a second, in
    /// bursts of three and a half seconds; the network is sure of each
    /// for its last second, from a crest on. Going up and down by 3 dB,
    /// its troughs are quiet for the level remembered but not 4 dB under
    /// its crests, and no word begins. (With 2 dB asked they began, and
    /// the tone got 0.9 to 1.2 dB within a minute.) Going up and down by
    /// 4.5 dB it does begin words, and is turned up: that is where the
    /// bound ends.
    #[test]
    fn a_sound_that_wavers_by_less_than_4_db_does_not_begin_at_its_crests() {
        const UNDER_DB: [f32; 3] = [9.0, 9.5, 10.0];
        let (sounding, period) = (7 * SECOND / 2, 9 * SECOND / 2);
        let crest = 5 * SECOND / 2;
        let most_gain = |wavers_db: f32, under_db: f32| {
            let level = db_to_lin(NOMINAL_SPEECH_DB - under_db) * 1.414;
            let mut tone = sine(440.0, level, FS, 60 * SECOND);
            for (n, x) in tone.iter_mut().enumerate() {
                let since = (n % period) as f32 - crest as f32;
                let wave = (std::f32::consts::TAU * since / FS).cos();
                *x *= if n % period < sounding {
                    db_to_lin(wavers_db / 2.0 * wave)
                } else {
                    0.0
                };
            }
            let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
            let heard = hear(&mut leveller, &tone, |n| {
                if (crest..sounding).contains(&(n % period)) {
                    1.0
                } else {
                    0.0
                }
            });
            range(&heard.gain).1
        };
        let by_less = UNDER_DB.map(|under_db| most_gain(3.0, under_db));
        let by_more = UNDER_DB.map(|under_db| most_gain(4.5, under_db));
        println!(
            "a tone 9, 9.5 and 10 dB under the calibrated level that wavers by 3 dB: \
             {by_less:.2?} dB; by 4.5 dB: {by_more:.2?} dB"
        );
        assert_eq!(by_less, [0.0; 3]);
        assert!(by_more.iter().all(|&gain| gain > 0.5), "{by_more:?}");
    }

    /// A word ends where the sound does: in front of the noise
    /// suppression. A hiss that does not change, of which the network
    /// changes its mind twice a second, leaves the suppression let
    /// through for half a second and turned down by 18 dB for the other
    /// half. That is not the hiss ending.
    #[test]
    fn a_noise_that_the_suppression_takes_away_by_turns_has_not_ended() {
        let len = 60 * SECOND;
        let hiss = noise(db_to_lin(-37.0) * 1.732, len, 9);
        let let_through = |n: usize| n % SECOND < SECOND / 2;
        let cleaned: Vec<f32> = hiss
            .iter()
            .enumerate()
            .map(|(n, &x)| {
                if let_through(n) {
                    x
                } else {
                    x * db_to_lin(-18.0)
                }
            })
            .collect();
        let said = |n: usize| if let_through(n) { 1.0 } else { 0.0 };
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let heard = hear_behind(&mut leveller, &cleaned, &hiss, said);
        assert_eq!(range(&heard.gain), (0.0, 0.0));
        assert!(heard.output == cleaned);

        // A sound that itself rises and falls like that comes in words,
        // and is followed.
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        let heard = hear_behind(&mut leveller, &cleaned, &cleaned, said);
        let followed = range(&heard.gain).1;
        println!(
            "a hiss at -37 dBFS that is let through by turns: 0.00 dB; one that sounds by \
             turns: {followed:.1} dB"
        );
        assert!(followed > 10.0, "{followed}");
    }

    /// A sound has to fall from the level it had itself. After a voice
    /// at the calibrated level, a fan 16 dB under it that the network
    /// takes for speech is far below what was said last, and stays so
    /// for as long as the stage remembers the voice: taken for fallen
    /// against that memory, it would have ended every time it wavered
    /// while the memory came down to it.
    #[test]
    fn a_quiet_sound_after_a_loud_one_falls_from_its_own_level() {
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        hear_talk(&mut leveller, 0.0, 10);
        hear(&mut leveller, &vec![0.0; SECOND], |_| 0.0);
        let (remembered, level) = (power_to_db(leveller.sound_spoken), leveller.level_db);
        assert!((remembered - NOMINAL_SPEECH_DB).abs() < 4.0, "{remembered}");

        let fan = room(FS, 30 * SECOND, -40.0, 4);
        // A tenth of a second into it the level to fall from is its own.
        hear(&mut leveller, &fan[..SECOND / 10], |_| 1.0);
        let own = power_to_db(leveller.sound_spoken);
        assert!((own + 40.0).abs() < 4.0, "{own}");
        // It never ends, and is not followed.
        let heard = hear(&mut leveller, &fan[SECOND / 10..], |_| 1.0);
        assert_eq!(range(&heard.gain), (0.0, 0.0));
        assert_eq!(leveller.level_db, level);
    }

    /// The bass that comes with the gain: a low band below 120 Hz, in
    /// proportion to the gain up to 10 dB and all of it from there on.
    /// Measured on tones that the stage turns up while it holds a gain,
    /// against what a low-pass of first order added to the signal makes.
    #[test]
    fn the_bass_comes_back_in_proportion_to_the_gain() {
        // By how much more than its gain the stage turns a tone up, in dB.
        let lift = |gain_db: f32, bass_db: f32, hz: f32| {
            // A voice further away than the limit makes up for: the gain
            // is the limit.
            let settings = LevellerSettings {
                enabled: true,
                max_gain_db: gain_db,
                bass_db,
            };
            let mut leveller = Leveller::new(FS, &settings, THRESHOLD_DB);
            hear_talk(&mut leveller, 16.0, 12);
            assert_eq!(leveller.gain_db(), gain_db);
            // A tone well above the stage's line and under the voice.
            let tone = sine(hz, 0.01, FS, SECOND);
            let heard = hear(&mut leveller, &tone, |_| 0.0);
            // (All of the gain is applied, but for the last of the fade
            // in which it came.)
            let steady = SECOND / 2..SECOND;
            let least = range(&heard.applied[steady.clone()]).0;
            assert!(gain_db - least < 0.001, "{gain_db} dB, {hz} Hz: {least}");
            lin_to_db(rms(&heard.output[steady.clone()]) / rms(&tone[steady])) - gain_db
        };
        // What theory says: the signal plus `share` of the low band.
        let expected = |gain_db: f32, bass_db: f32, hz: f32| {
            let share = (db_to_lin(bass_db) - 1.0) * (gain_db / BASS_FULL_AT_DB).min(1.0);
            let ratio = (std::f32::consts::PI * hz / FS).tan()
                / (std::f32::consts::PI * BASS_HZ / FS).tan();
            // 1 + share / (1 + j ratio)
            let (re, im) = (
                1.0 + share / (1.0 + ratio * ratio),
                -share * ratio / (1.0 + ratio * ratio),
            );
            lin_to_db((re * re + im * im).sqrt())
        };
        let bass_db = LevellerSettings::default().bass_db;
        assert_eq!(bass_db, 3.0);
        for gain_db in [6.0, 10.0, 12.0] {
            let measured = [60.0, 100.0, 200.0, 1_000.0].map(|hz| lift(gain_db, bass_db, hz));
            println!(
                "bass of {bass_db} dB at a gain of {gain_db:>2} dB: {:+.2} dB at 60 Hz, {:+.2} dB at \
                 100 Hz, {:+.2} dB at 200 Hz, {:+.2} dB at 1 kHz",
                measured[0], measured[1], measured[2], measured[3]
            );
            for (measured, hz) in measured.into_iter().zip([60.0, 100.0, 200.0, 1_000.0]) {
                let expected = expected(gain_db, bass_db, hz);
                assert!(
                    (measured - expected).abs() < 0.03,
                    "{gain_db} dB, {hz} Hz: {measured} / {expected}"
                );
            }
        }
        // The figures themselves: all of the band from 10 dB on, three
        // fifths of it at 6 dB, and next to nothing where a voice is
        // understood.
        let figures = |gain_db: f32| [60.0, 100.0, 200.0].map(|hz| expected(gain_db, bass_db, hz));
        let close_to = |figures: [f32; 3], wanted: [f32; 3]| {
            figures
                .iter()
                .zip(wanted)
                .all(|(figure, wanted)| (figure - wanted).abs() < 0.05)
        };
        assert!(close_to(figures(12.0), [2.5, 2.0, 1.0]));
        assert!(close_to(figures(10.0), [2.5, 2.0, 1.0]));
        assert!(close_to(figures(6.0), [1.6, 1.25, 0.6]));
        assert!(expected(12.0, bass_db, 1_000.0) < 0.1);
        // Set to nothing, the tone is left alone; set to all there is, it
        // is 6 dB at the very bottom.
        for hz in [60.0, 100.0, 1_000.0] {
            assert!(lift(12.0, 0.0, hz).abs() < 0.001);
        }
        let most = lift(12.0, MAX_BASS_DB, 20.0);
        println!("bass of {MAX_BASS_DB} dB at a gain of 12 dB: {most:+.2} dB at 20 Hz");
        assert!((most - expected(12.0, MAX_BASS_DB, 20.0)).abs() < 0.03);
        assert!(most > 5.8, "{most}");
    }

    /// Where the rule about words ends: a voice has to stand 10 dB above
    /// a steady noise for its words to be seen ending.
    #[test]
    fn a_voice_is_followed_in_front_of_a_noise_that_is_well_under_it() {
        let len = 20 * SECOND;
        let spoken = TALK.spoken();
        let gain = |hiss_db: f32| {
            let hiss = noise(db_to_lin(hiss_db) * 1.732, len, 9);
            let voice = mixed(&TALK.at(13.0)[..len], &hiss);
            let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
            hear(&mut leveller, &voice, |n| if spoken[n] { 1.0 } else { 0.0 });
            leveller.gain_db()
        };
        // The voice is at -37 dBFS.
        let (well_under, close_under) = (gain(-57.0), gain(-44.0));
        println!(
            "a voice 13 dB away: {well_under:.1} dB with a hiss 20 dB under it, \
             {close_under:.1} dB with one 7 dB under it"
        );
        assert!((10.5..13.5).contains(&well_under), "{well_under}");
        assert_eq!(close_under, 0.0);
    }

    #[test]
    fn switched_on_again_it_starts_from_nothing() {
        let mut leveller = settled(&on(), 13.0);
        // Switched off in the middle of a word.
        let word = sine(200.0, 0.05, FS, SECOND / 2);
        hear(&mut leveller, &word, |_| 1.0);
        assert!(leveller.word_left > 0);
        leveller.set(&LevellerSettings::default(), THRESHOLD_DB);
        hear(&mut leveller, &vec![0.0; SECOND], |_| 0.0);
        leveller.set(&on(), THRESHOLD_DB);
        assert_eq!(leveller.gain_db(), 0.0);
        // No word is running, and nothing is remembered of the sound.
        assert_eq!(leveller.word_left, 0);
        assert_eq!(leveller.quiet, [0.0; WORD_STRETCHES - 1]);
        assert_eq!((leveller.quiet_at, leveller.quiet_now), (0, 0.0));
        assert_eq!(leveller.quiet_left, leveller.stretch);
        // It has to hear the voice anew, and does.
        let heard = hear_talk(&mut leveller, 13.0, 12);
        assert_eq!(heard.gain[TALK.syllables[0].0], 0.0);
        assert!(leveller.gain_db() > 10.0);
    }

    /// Switched on again while its gain is still going (the fade takes
    /// 960 samples), it carries on where it was, and with all of it.
    #[test]
    fn switched_on_again_while_its_gain_is_going_it_comes_back_in_full() {
        for off in [1, 240, 480, 720, 959, 960, 961, 2_000] {
            let mut leveller = settled(&on(), 13.0);
            let gain = leveller.gain_db();
            leveller.set(&LevellerSettings::default(), THRESHOLD_DB);
            hear(&mut leveller, &vec![0.0; off], |_| 0.0);
            let left = leveller.gain_db();
            leveller.set(&on(), THRESHOLD_DB);
            let heard = hear_talk(&mut leveller, 13.0, 12);
            if left > 0.0 {
                // The gain comes back as evenly as it went, before the
                // first word, ...
                assert!(off <= 960, "{off}");
                assert!(
                    (heard.gain[0] - left).abs() < 0.02,
                    "{off}: {}",
                    heard.gain[0]
                );
                for pair in heard.gain[..SECOND / 10].windows(2) {
                    assert!((0.0..0.02).contains(&(pair[1] - pair[0])), "{off}");
                }
                assert_eq!(heard.gain[SECOND / 10], gain, "{off}");
            } else {
                // ... or it had gone, and the stage begins anew.
                assert!(off > 960, "{off}");
                assert_eq!(heard.gain[TALK.syllables[0].0], 0.0, "{off}");
            }
            // Either way the voice has all of its gain afterwards, in what
            // the stage reports and in what it does.
            assert!(leveller.gain_db() > 10.5, "{off}: {}", leveller.gain_db());
            let most = range(&heard.applied[11 * SECOND..]).1;
            assert!((most - leveller.gain_db()).abs() < 0.3, "{off}: {most}");
            let spoken = TALK.spoken();
            let voiced = |signal: &[f32]| -> Vec<f32> {
                (10 * SECOND..12 * SECOND)
                    .filter(|&n| spoken[n])
                    .map(|n| signal[n])
                    .collect()
            };
            let level = lin_to_db(rms(&voiced(&heard.output)) / rms(&voiced(&TALK.at(13.0))));
            assert!(level > 10.5, "{off}: {level}");
        }
    }

    #[test]
    fn silence_does_not_leave_denormals() {
        let mut leveller = settled(&on(), 13.0);
        hear(&mut leveller, &vec![0.0; 20 * SECOND], |_| 0.0);
        assert_eq!(leveller.envelope, LEAST_LEVEL);
        assert_eq!(leveller.short_power, LEAST_POWER);
        assert_eq!(leveller.sound_short, LEAST_POWER);
        assert_eq!(leveller.open, 0.0);
        // Nor does a voice behind a sound that is silent, which the chain
        // never hands in.
        let voice = &TALK.at(13.0)[..10 * SECOND];
        let spoken = TALK.spoken();
        hear_behind(&mut leveller, voice, &vec![0.0; 10 * SECOND], |n| {
            if spoken[n] { 1.0 } else { 0.0 }
        });
        assert_eq!(leveller.sound_spoken, LEAST_POWER);
    }

    /// The memory of where the gain was follows it for as long as somebody
    /// talks. With the speaker back at the microphone the gain is none,
    /// and the memory must arrive there instead of nearing it for ever.
    #[test]
    fn a_gain_that_has_long_gone_does_not_leave_denormals() {
        let mut leveller = Leveller::new(FS, &on(), THRESHOLD_DB);
        // As it is two minutes after the gain has gone.
        leveller.rested_db = 1e-30;
        hear_talk(&mut leveller, 0.0, 5);
        assert_eq!(leveller.gain_db(), 0.0);
        assert_eq!(leveller.rested_db, 0.0);
    }

    #[test]
    fn it_follows_at_every_rate() {
        for rate in crate::chain::SAMPLE_RATES.map(|rate| rate as f32) {
            let talk = talk(rate, 15.0, 7);
            let spoken = talk.spoken();
            let input = mixed(&talk.at(13.0), &room(rate, talk.samples.len(), -90.0, 3));
            let mut leveller = Leveller::new(rate, &on(), THRESHOLD_DB);
            let heard = hear(&mut leveller, &input, |n| if spoken[n] { 1.0 } else { 0.0 });
            let arrived = heard.gain.iter().position(|&gain| gain > 10.5).unwrap();
            let seconds = arrived as f32 / rate;
            let gain = leveller.gain_db();
            println!("{rate:>6} Hz: {gain:.1} dB, within 2.5 dB after {seconds:.1} s");
            assert!((6.0..7.5).contains(&seconds), "{rate} Hz: {seconds} s");
            assert!((11.5..13.5).contains(&gain), "{rate} Hz: {gain} dB");
        }
    }
}
