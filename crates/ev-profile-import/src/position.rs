//! Where in a document a message points.

use std::fmt;

/// JSON-27, XML-41: a line and a column in it, both from 1. Messages of
/// every decoder that reads a document give a place in this one form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Position {
    pub line: usize,
    pub column: usize,
}

impl Position {
    /// The place of byte `at` in `doc`. An offset past the end is the
    /// end.
    pub fn of(doc: &str, at: usize) -> Self {
        let before = &doc.as_bytes()[..at.min(doc.len())];
        // only on the way out with an error: speed does not matter.
        #[allow(clippy::naive_bytecount)]
        let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
        let start = before
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        // a column is a character, not a byte.
        let column = before[start..]
            .iter()
            .filter(|&&b| b & 0xC0 != 0x80)
            .count()
            + 1;
        Self { line, column }
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}, column {}", self.line, self.column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_27_xml_41_a_position_counts_lines_and_characters_from_1() {
        let doc = "ab\né x\n";
        for (at, line, column) in [
            (0, 1, 1),
            (2, 1, 3),
            (3, 2, 1),
            // `é` is two bytes and one column.
            (5, 2, 2),
            (6, 2, 3),
            (8, 3, 1),
            // past the end is the end.
            (99, 3, 1),
        ] {
            assert_eq!(Position::of(doc, at), Position { line, column }, "{at}");
        }
        assert_eq!(Position::of(doc, 5).to_string(), "line 2, column 2");
    }
}
