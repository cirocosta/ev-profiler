//! What the line formats share. Rules are STACKS-n in
//! docs/spec/import-stacks.md.

/// STACKS-3: ASCII digits and nothing else, within 64 bits.
#[inline]
pub fn count(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// STACKS-1, STACKS-2: lines with their 1-based numbers.
#[inline]
pub fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines().enumerate().map(|(i, line)| (i + 1, line))
}

/// The last component of a path, for a module name.
#[inline]
pub fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stacks_3_a_count_is_digits_within_64_bits() {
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
    fn stacks_1_lines_end_at_a_line_feed_with_or_without_a_return() {
        let rows: Vec<_> = lines("a\r\nb\n\nc").collect();
        assert_eq!(rows, [(1, "a"), (2, "b"), (3, ""), (4, "c")]);
        assert_eq!(file_name("/usr/lib/libc.so.6"), "libc.so.6");
        assert_eq!(file_name("C:\\bin\\app.exe"), "app.exe");
        assert_eq!(file_name("[kernel.kallsyms]"), "[kernel.kallsyms]");
    }
}
