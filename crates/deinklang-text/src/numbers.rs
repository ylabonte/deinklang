//! Numbers and units the way a language writes them. This is the one
//! place that knows about decimal commas and about the space in "50 %".

use crate::{Language, proof};

/// A proper minus sign instead of a hyphen.
const MINUS: char = '\u{2212}';

/// Something a message can be filled in with.
pub trait Shown {
    /// What stands in the message, for a reader of `language`.
    fn shown(&self, language: Language) -> String;

    /// What stands in a message that is said by a proof (see [`proof`]),
    /// which has opened its marks before it and closes them after it.
    fn proven(&self, language: Language) -> String {
        self.shown(language)
    }
}

/// Names and other words that are the same in every language: the name of
/// a file, of a microphone, what the operating system said. Or what
/// another message said.
impl Shown for &str {
    fn shown(&self, _language: Language) -> String {
        (*self).to_owned()
    }

    /// Words that are handed in were not said by the message that carries
    /// them, so they step outside its marks.
    fn proven(&self, _language: Language) -> String {
        format!("{}{self}{}", proof::CLOSE, proof::OPEN)
    }
}

/// A count, or a number that is somebody's name for something (a sample
/// rate): digits and nothing else.
impl Shown for u32 {
    fn shown(&self, _language: Language) -> String {
        self.to_string()
    }
}

/// The sign that separates whole numbers from decimals.
const fn decimal_mark(language: Language) -> char {
    match language {
        Language::En => '.',
        Language::De => ',',
    }
}

/// What a number is a number of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// A bare number.
    None,
    Decibels,
    /// Decibels relative to full scale.
    FullScale,
    Hertz,
    Kilohertz,
    Milliseconds,
    Percent,
    /// A ratio to one, as of a compressor.
    ToOne,
}

impl Unit {
    /// What follows the number, with the space between the two where the
    /// language has one. It is a no-break space: where a text is wrapped,
    /// a number and its unit stay on one line.
    const fn suffix(self, language: Language) -> &'static str {
        match (self, language) {
            (Self::None, _) => "",
            (Self::Decibels, _) => "\u{a0}dB",
            (Self::FullScale, _) => "\u{a0}dBFS",
            (Self::Hertz, _) => "\u{a0}Hz",
            (Self::Kilohertz, _) => "\u{a0}kHz",
            (Self::Milliseconds, _) => "\u{a0}ms",
            (Self::Percent, Language::En) => "%",
            (Self::Percent, Language::De) => "\u{a0}%",
            (Self::ToOne, Language::En) => ":1",
            (Self::ToOne, Language::De) => "\u{a0}:\u{a0}1",
        }
    }
}

/// A number with its unit, for reading: with the language's decimal mark
/// and a typographic minus, and never a "minus zero".
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Amount {
    value: f32,
    decimals: usize,
    unit: Unit,
    /// Whether a number above zero gets a plus.
    plus: bool,
    /// Whether decimals that are zero are left out.
    short: bool,
}

impl Amount {
    /// `value` rounded to `decimals` places.
    pub const fn new(value: f32, decimals: usize, unit: Unit) -> Self {
        Self {
            value,
            decimals,
            unit,
            plus: false,
            short: false,
        }
    }

    /// With a plus in front of what is above zero: for values that go
    /// both ways.
    pub const fn signed(mut self) -> Self {
        self.plus = true;
        self
    }

    /// Without the decimals where they are all zero.
    pub const fn short(mut self) -> Self {
        self.short = true;
        self
    }

    /// A level or a gain in decibels.
    pub const fn decibels(value: f32, decimals: usize) -> Self {
        Self::new(value, decimals, Unit::Decibels)
    }

    /// A share, given as a fraction of one, in whole percent.
    pub const fn percent(fraction: f32) -> Self {
        Self::new(fraction * 100.0, 0, Unit::Percent)
    }

    /// A delay in milliseconds, to a tenth, which is left out when it is
    /// zero. That way the delays of the stages add up to the total shown.
    pub const fn delay(milliseconds: f32) -> Self {
        Self::new(milliseconds.max(0.0), 1, Unit::Milliseconds).short()
    }

    /// A frequency the way an axis names it: "100 Hz", "1 kHz", "2.5 kHz".
    pub fn frequency(hertz: f32) -> Self {
        // Decided by what will be written: 999.6 is a kilohertz, not
        // "1000 Hz".
        if hertz.round() < 1_000.0 {
            Self::new(hertz, 0, Unit::Hertz)
        } else {
            Self::new(hertz / 1_000.0, 1, Unit::Kilohertz).short()
        }
    }
}

impl Shown for Amount {
    fn shown(&self, language: Language) -> String {
        let mut digits = format!("{:.*}", self.decimals, self.value.abs());
        let is_zero = digits.chars().all(|c| c == '0' || c == '.');
        if self.short && self.decimals > 0 {
            digits.truncate(digits.trim_end_matches('0').trim_end_matches('.').len());
        }
        let sign = if is_zero {
            None
        } else if self.value < 0.0 {
            Some(MINUS)
        } else {
            self.plus.then_some('+')
        };
        let mut text = String::new();
        text.extend(sign);
        text.extend(digits.chars().map(|c| match c {
            '.' => decimal_mark(language),
            digit => digit,
        }));
        text.push_str(self.unit.suffix(language));
        text
    }
}

/// A number for a column of a terminal: right-aligned in `width`
/// characters, with the language's decimal mark, and with the minus every
/// terminal and every program reading along knows. Like an [`Amount`] it
/// is never a "minus zero", nor a "plus zero".
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Column {
    pub value: f32,
    pub width: usize,
    pub decimals: usize,
    /// Whether a number above zero gets a plus: for a column that adds
    /// among columns that take away.
    pub plus: bool,
}

impl Shown for Column {
    fn shown(&self, language: Language) -> String {
        let digits = format!("{:.*}", self.decimals, self.value.abs());
        let is_zero = digits.chars().all(|c| c == '0' || c == '.');
        let sign = if is_zero {
            ""
        } else if self.value < 0.0 {
            "-"
        } else if self.plus {
            "+"
        } else {
            ""
        };
        format!("{:>1$}", format!("{sign}{digits}"), self.width)
            .replace('.', decimal_mark(language).encode_utf8(&mut [0; 4]))
    }
}

/// Numbers of which one applies: "8000, 16000 or 48000".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrList<'a>(pub &'a [u32]);

impl Shown for OrList<'_> {
    fn shown(&self, language: Language) -> String {
        let or = match language {
            Language::En => "or",
            Language::De => "oder",
        };
        let numbers: Vec<String> = self.0.iter().map(u32::to_string).collect();
        match numbers.as_slice() {
            [others @ .., last] if !others.is_empty() => {
                format!("{} {or} {last}", others.join(", "))
            }
            few => few.concat(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Language::{De, En};

    fn plain(value: f32, decimals: usize) -> Amount {
        Amount::new(value, decimals, Unit::None)
    }

    #[test]
    fn numbers_are_written_the_way_the_language_writes_them() {
        assert_eq!(plain(3.0, 1).signed().shown(De), "+3,0");
        assert_eq!(plain(3.0, 1).signed().shown(En), "+3.0");
        assert_eq!(plain(-3.26, 1).signed().shown(De), "\u{2212}3,3");
        assert_eq!(plain(-3.26, 1).shown(En), "\u{2212}3.3");
        assert_eq!(plain(-12.5, 1).shown(De), "\u{2212}12,5");
        // Only numbers that go both ways get a plus.
        assert_eq!(plain(12.0, 0).shown(De), "12");
        assert_eq!(plain(12.0, 0).signed().shown(En), "+12");
        // Four digits stay together in both.
        assert_eq!(plain(14_000.0, 0).shown(En), "14000");
        assert_eq!(plain(14_000.0, 0).shown(De), "14000");
    }

    #[test]
    fn nothing_is_ever_minus_zero_or_plus_zero() {
        for language in Language::ALL {
            assert_eq!(plain(0.0, 0).signed().shown(language), "0");
            assert_eq!(plain(-0.4, 0).shown(language), "0");
            assert_eq!(plain(0.4, 0).signed().shown(language), "0");
        }
        assert_eq!(plain(0.0, 1).signed().shown(De), "0,0");
        assert_eq!(plain(-0.04, 1).signed().shown(De), "0,0");
        assert_eq!(plain(-0.04, 1).shown(En), "0.0");
    }

    #[test]
    fn units_follow_the_number_the_way_the_language_sets_them() {
        // The spaces are written as "_" here and are no-break spaces.
        let units = [
            (Unit::None, "4.5", "4,5"),
            (Unit::Decibels, "4.5_dB", "4,5_dB"),
            (Unit::FullScale, "4.5_dBFS", "4,5_dBFS"),
            (Unit::Hertz, "4.5_Hz", "4,5_Hz"),
            (Unit::Kilohertz, "4.5_kHz", "4,5_kHz"),
            (Unit::Milliseconds, "4.5_ms", "4,5_ms"),
            (Unit::Percent, "4.5%", "4,5_%"),
            (Unit::ToOne, "4.5:1", "4,5_:_1"),
        ];
        for (unit, english, german) in units {
            let amount = Amount::new(4.5, 1, unit);
            assert_eq!(amount.shown(En), english.replace('_', "\u{a0}"));
            assert_eq!(amount.shown(De), german.replace('_', "\u{a0}"));
        }
        assert_eq!(
            Amount::decibels(-6.0, 0).signed().shown(En),
            "\u{2212}6\u{a0}dB"
        );
        assert_eq!(Amount::decibels(1.75, 1).signed().shown(De), "+1,8\u{a0}dB");
        assert_eq!(Amount::percent(0.5).shown(En), "50%");
        assert_eq!(Amount::percent(0.5).shown(De), "50\u{a0}%");
    }

    #[test]
    fn a_number_and_its_unit_cannot_be_torn_apart() {
        // No space a line may be broken at, in any unit of any language.
        for language in Language::ALL {
            for unit in [
                Unit::None,
                Unit::Decibels,
                Unit::FullScale,
                Unit::Hertz,
                Unit::Kilohertz,
                Unit::Milliseconds,
                Unit::Percent,
                Unit::ToOne,
            ] {
                let text = Amount::new(-4.5, 1, unit).signed().shown(language);
                assert!(!text.contains(' '), "{text:?}");
            }
        }
    }

    #[test]
    fn delays_leave_out_a_tenth_that_is_zero() {
        for (milliseconds, english, german) in [
            (0.0, "0", "0"),
            (2.479, "2.5", "2,5"),
            (20.0, "20", "20"),
            (22.479, "22.5", "22,5"),
            (0.04, "0", "0"),
            // There is no delay below zero.
            (-3.0, "0", "0"),
        ] {
            let delay = Amount::delay(milliseconds);
            assert_eq!(delay.shown(En), format!("{english}\u{a0}ms"));
            assert_eq!(delay.shown(De), format!("{german}\u{a0}ms"));
        }
        // Only decimals are left out, not the zeros of a whole number.
        assert_eq!(plain(100.0, 0).short().shown(En), "100");
        assert_eq!(plain(2.5, 2).short().shown(De), "2,5");
    }

    #[test]
    fn frequencies_change_to_kilohertz_at_a_thousand() {
        for (hertz, english, german) in [
            (100.0, "100_Hz", "100_Hz"),
            (999.0, "999_Hz", "999_Hz"),
            (999.4, "999_Hz", "999_Hz"),
            (999.6, "1_kHz", "1_kHz"),
            (1_000.0, "1_kHz", "1_kHz"),
            (2_500.0, "2.5_kHz", "2,5_kHz"),
            (10_000.0, "10_kHz", "10_kHz"),
        ] {
            let frequency = Amount::frequency(hertz);
            assert_eq!(frequency.shown(En), english.replace('_', "\u{a0}"));
            assert_eq!(frequency.shown(De), german.replace('_', "\u{a0}"));
        }
    }

    #[test]
    fn columns_line_up_and_keep_the_plain_minus() {
        let column = |value| Column {
            value,
            width: 6,
            decimals: 1,
            plus: false,
        };
        assert_eq!(column(-20.0).shown(En), " -20.0");
        assert_eq!(column(-20.0).shown(De), " -20,0");
        assert_eq!(column(3.26).shown(De), "   3,3");
        let whole = Column {
            value: 96.4,
            width: 3,
            decimals: 0,
            plus: false,
        };
        assert_eq!(whole.shown(En), " 96");
        assert_eq!(whole.shown(De), " 96");
        // A column that is too narrow for its number grows.
        assert_eq!(column(-1234.56).shown(De), "-1234,6");
    }

    #[test]
    fn a_column_is_never_minus_zero() {
        let column = |value| Column {
            value,
            width: 6,
            decimals: 1,
            plus: false,
        };
        // A level just below full scale, as the meters report it.
        assert_eq!(column(-0.04).shown(De), "   0,0");
        assert_eq!(column(-0.04).shown(En), "   0.0");
        assert_eq!(column(-0.0).shown(En), "   0.0");
        assert_eq!(column(0.0).shown(En), "   0.0");
        // What rounds to something keeps its sign.
        assert_eq!(column(-0.06).shown(De), "  -0,1");
        let whole = Column {
            value: -0.4,
            width: 3,
            decimals: 0,
            plus: false,
        };
        assert_eq!(whole.shown(En), "  0");
    }

    #[test]
    fn a_column_that_adds_says_so_with_a_plus() {
        let gain = |value| Column {
            value,
            width: 5,
            decimals: 1,
            plus: true,
        };
        assert_eq!(gain(4.56).shown(En), " +4.6");
        assert_eq!(gain(4.56).shown(De), " +4,6");
        assert_eq!(gain(14.8).shown(En), "+14.8");
        // Nothing is not a gain, and neither is what rounds to nothing.
        assert_eq!(gain(0.0).shown(En), "  0.0");
        assert_eq!(gain(0.04).shown(De), "  0,0");
        // Below zero it reads as every other column does.
        assert_eq!(gain(-1.0).shown(En), " -1.0");
    }

    #[test]
    fn a_list_ends_with_the_language_s_or() {
        assert_eq!(
            OrList(&[8_000, 16_000, 48_000]).shown(En),
            "8000, 16000 or 48000"
        );
        assert_eq!(
            OrList(&[8_000, 16_000, 48_000]).shown(De),
            "8000, 16000 oder 48000"
        );
        assert_eq!(OrList(&[8_000, 48_000]).shown(De), "8000 oder 48000");
        assert_eq!(OrList(&[48_000]).shown(En), "48000");
        assert_eq!(OrList(&[]).shown(En), "");
    }

    #[test]
    fn words_and_counts_are_the_same_in_every_language() {
        for language in Language::ALL {
            assert_eq!("in.wav".shown(language), "in.wav");
            assert_eq!(44_100_u32.shown(language), "44100");
            // Said by a proof, words step outside its marks; a number
            // that was handed over as a number stays in.
            assert_eq!("in.wav".proven(language), "⟧in.wav⟦");
            assert_eq!(44_100_u32.proven(language), "44100");
        }
    }
}
