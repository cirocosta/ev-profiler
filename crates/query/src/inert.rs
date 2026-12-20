//! Text of a recording on its way to a line of output.

/// Whether `c` can break a line of output or change how a terminal
/// shows the text around it: a control character (every escape
/// sequence starts with one), a line or paragraph separator, or a mark
/// that sets the direction of text. Names come from the recording, and
/// a recording comes from anywhere, so no form of output prints one of
/// these as it is.
#[must_use]
pub fn unsafe_to_print(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// What stands in for a character that is not printed.
pub const REPLACEMENT: char = '\u{FFFD}';
