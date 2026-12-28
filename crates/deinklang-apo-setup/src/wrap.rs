//! Lines for a console: broken between words, where the console itself
//! would break them in the middle of one.

use std::io::{self, Write};

/// `line` in pieces of at most `width` characters. What follows the first
/// is indented as the line is. A word that is longer than that, a path as
/// a rule, stays whole, so that it can still be copied.
pub fn pieces(line: &str, width: usize) -> Vec<String> {
    let length = |text: &str| text.chars().count();
    if length(line) <= width {
        return vec![line.to_owned()];
    }
    let words = line.trim_start_matches(' ');
    let indent = &line[..line.len() - words.len()];
    let mut pieces = Vec::new();
    let mut piece = indent.to_owned();
    // Several spaces in a row line something up, and stay.
    for word in words.split(' ') {
        let empty = piece.len() == indent.len();
        if !empty && length(&piece) + 1 + length(word) > width {
            pieces.push(std::mem::replace(&mut piece, indent.to_owned()));
        } else if !empty {
            piece.push(' ');
        }
        piece.push_str(word);
    }
    pieces.push(piece);
    pieces
}

/// Passes on what is written to it, with every line that is longer than
/// `width` in pieces; without a `width` lines stay whole.
pub struct Wrapped<'a> {
    out: &'a mut dyn Write,
    width: Option<usize>,
    /// The line that is not complete yet.
    line: Vec<u8>,
}

impl<'a> Wrapped<'a> {
    pub fn new(out: &'a mut dyn Write, width: Option<usize>) -> Self {
        Self {
            out,
            width,
            line: Vec::new(),
        }
    }

    fn end_line(&mut self) -> io::Result<()> {
        let line = String::from_utf8_lossy(&std::mem::take(&mut self.line)).into_owned();
        for piece in pieces(&line, self.width.unwrap_or(usize::MAX)) {
            writeln!(self.out, "{piece}")?;
        }
        Ok(())
    }
}

impl Write for Wrapped<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for byte in bytes {
            if *byte == b'\n' {
                self.end_line()?;
            } else {
                self.line.push(*byte);
            }
        }
        Ok(bytes.len())
    }

    /// Leaves a line that is not complete where it is: nothing in this
    /// program ends without the end of a line.
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text;

    fn wrapped(text: &str, width: impl Into<Option<usize>>) -> String {
        let mut out = Vec::new();
        let mut wrapped = Wrapped::new(&mut out, width.into());
        // In two halves, as `writeln!` hands over its parts.
        let (first, second) = text.split_at(text.len() / 2);
        write!(wrapped, "{first}").unwrap();
        wrapped.flush().unwrap();
        write!(wrapped, "{second}").unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_long_line_breaks_between_words_and_keeps_its_indentation() {
        assert_eq!(
            wrapped("  one two three four\n\nfive\n", 10),
            "  one two\n  three\n  four\n\nfive\n"
        );
        // Where nobody reads it on a console it stays as it is.
        assert_eq!(wrapped("one two three\n", None), "one two three\n");
        // Exactly as long as there is room, and one more.
        assert_eq!(wrapped("one two\n", 7), "one two\n");
        assert_eq!(wrapped("one two\n", 6), "one\ntwo\n");
    }

    #[test]
    fn a_path_that_is_longer_than_a_line_stays_whole() {
        assert_eq!(
            wrapped("see C:\\ProgramData\\Deinklang there\n", 10),
            "see\nC:\\ProgramData\\Deinklang\nthere\n"
        );
    }

    #[test]
    fn nothing_is_lost_and_no_line_is_too_long() {
        for text in [text::USAGE, text::SWITCH_EXPLAINED, text::ENHANCEMENTS_OFF] {
            for width in [60, 79, 119] {
                let text = format!("{text}\n");
                let printed = wrapped(&text, width);
                assert!(printed.lines().all(|line| line.chars().count() <= width));
                let words = |text: &str| {
                    text.split_whitespace()
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                };
                assert_eq!(words(&printed), words(&text));
            }
        }
        // Written by hand for a console of the usual width.
        assert_eq!(wrapped(text::USAGE, 79), text::USAGE);
    }
}
