//! What the line formats share: counts, numbered lines and file names.

/// ASCII digits and nothing else, within 64 bits.
pub(crate) fn count(text: &str) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    // one pass that both checks and adds up: these are most of the
    // numbers of a recording.
    text.bytes().try_fold(0u64, |number, byte| {
        let digit = byte.wrapping_sub(b'0');
        if digit > 9 {
            return None;
        }
        number.checked_mul(10)?.checked_add(digit.into())
    })
}

/// lines with their 1-based numbers.
pub(crate) fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines().enumerate().map(|(i, line)| (i + 1, line))
}

/// The last component of a path, for a module name.
pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_is_digits_within_64_bits() {
        assert_eq!(count("0"), Some(0));
        assert_eq!(count("007"), Some(7));
        assert_eq!(count("18446744073709551615"), Some(u64::MAX));
        for bad in [
            "",
            "+1",
            "-1",
            "1.0",
            "1e3",
            "1_000",
            " 1",
            "18446744073709551616",
            "١",
        ] {
            assert_eq!(count(bad), None, "{bad}");
        }
    }

    #[test]
    fn lines_end_at_a_line_feed_with_or_without_a_return() {
        let rows: Vec<_> = lines("a\r\nb\n\nc").collect();
        assert_eq!(rows, [(1, "a"), (2, "b"), (3, ""), (4, "c")]);
        assert_eq!(file_name("/usr/lib/libc.so.6"), "libc.so.6");
        assert_eq!(file_name("C:\\bin\\app.exe"), "app.exe");
        assert_eq!(file_name("[kernel.kallsyms]"), "[kernel.kallsyms]");
    }
}
