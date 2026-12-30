//! From a path to the bytes a decoder reads. A small gzip file can
//! expand far beyond memory, so the same bound applies on both sides of
//! the decompressor.

use crate::ImportError;
use flate2::bufread::GzDecoder;
use std::borrow::Cow;
use std::io::{BufRead, BufReader, Cursor, ErrorKind, Read};

/// the default bound on input bytes, compressed
/// and expanded.
pub const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// the default bound on the text of `perf script`, which is read in
/// blocks and not held in memory.
pub const MAX_PERF_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// How much of an input is read before its format is looked for, and at
/// a time where it is read in blocks.
pub(crate) const BLOCK: usize = 8 * 1024 * 1024;

/// Borrow input already in memory unless one layer of gzip must be removed.
pub(crate) fn from_slice(bytes: &[u8], limit: u64) -> Result<Cow<'_, [u8]>, ImportError> {
    if is_gzip(bytes)? {
        inflate(bytes, limit).map(Cow::Owned)
    } else if bytes.len() as u64 > limit {
        Err(ImportError::TooLarge { limit })
    } else {
        Ok(Cow::Borrowed(bytes))
    }
}

/// The first block of an input, or all of a shorter one. `size` is that
/// of a file, where it is known.
pub(crate) fn start(
    input: &mut impl Read,
    size: Option<u64>,
    block: usize,
) -> std::io::Result<Vec<u8>> {
    let size = size.map_or(0, |size| usize::try_from(size).unwrap_or(block));
    // one byte more than the file has, to see its end without growing.
    let mut head = Vec::with_capacity(size.saturating_add(1).min(block));
    more(&mut head, input, block)?;
    Ok(head)
}

/// Up to `count` bytes more. Says whether the input went on that far.
fn more(bytes: &mut Vec<u8>, input: &mut impl Read, count: usize) -> std::io::Result<bool> {
    let read = input.by_ref().take(count as u64).read_to_end(bytes)?;
    Ok(read == count)
}

/// the content that starts with `head`, with one layer of gzip removed.
pub(crate) fn rest(
    head: Vec<u8>,
    mut input: impl Read,
    limit: u64,
    size: Option<u64>,
) -> Result<Vec<u8>, ImportError> {
    if is_gzip(&head)? {
        return inflate(Cursor::new(head).chain(input), limit);
    }
    let mut bytes = head;
    // a regular file's size is a reserve hint, not an end-of-file or
    // limit guarantee. leave room for the read that observes EOF.
    if bytes.len() == BLOCK
        && let Some(size) = size.filter(|&size| size <= limit)
        && let Ok(capacity) = usize::try_from(size.saturating_add(1))
    {
        // an inaccurate hint or failed reservation must not change the read.
        let _ = bytes.try_reserve_exact(capacity.saturating_sub(bytes.len()));
    }
    let room = limit.saturating_add(1).saturating_sub(bytes.len() as u64);
    input.by_ref().take(room).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(ImportError::TooLarge { limit });
    }
    Ok(bytes)
}

/// The whole lines at the start of `bytes`.
pub(crate) fn whole_lines(bytes: &[u8]) -> &[u8] {
    let end = bytes.iter().rposition(|&byte| byte == b'\n');
    &bytes[..end.map_or(0, |at| at + 1)]
}

/// How an input is read in blocks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Blocks {
    /// the bytes that are read at a time.
    pub size: usize,
    /// the most that is held at a time.
    pub held: u64,
    /// the most that is read.
    pub limit: u64,
}

impl Blocks {
    /// Hands the input that starts with `head`, its first block, to
    /// `read`: a block of whole lines at a time, and whether it is the
    /// last. `read` says how much of it was used, and what it leaves
    /// starts the next block.
    pub fn read(
        self,
        head: Vec<u8>,
        mut input: impl Read,
        mut read: impl FnMut(&[u8], bool) -> Result<usize, ImportError>,
    ) -> Result<(), ImportError> {
        let refused = |limit| Err(ImportError::TooLarge { limit });
        let mut block = head;
        let mut total = block.len() as u64;
        let mut goes_on = block.len() >= self.size;
        loop {
            if total > self.limit {
                return refused(self.limit);
            }
            if !goes_on {
                return read(&block, true).map(drop);
            }
            let used = read(whole_lines(&block), false)?;
            block.drain(..used);
            let left = block.len();
            if left as u64 > self.held {
                return refused(self.held);
            }
            // what is left is read again with what follows. where that is
            // much, much more follows, so that no byte is read often.
            // Read at most one byte beyond the retained-block limit to
            // distinguish EOF from more input, even on the final block.
            let count = if left == 0 {
                self.size
            } else {
                let room = self.held.saturating_sub(left as u64).saturating_add(1);
                left.max(self.size)
                    .min(usize::try_from(room).unwrap_or(usize::MAX))
            };
            block.reserve_exact(count);
            goes_on = more(&mut block, &mut input, count)?;
            total += (block.len() - left) as u64;
        }
    }
}

pub(crate) fn is_gzip(head: &[u8]) -> Result<bool, ImportError> {
    // these are not read. the error names the compression.
    if head.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        return Err(ImportError::Compressed("zstd"));
    }
    if head.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
        return Err(ImportError::Compressed("xz"));
    }
    Ok(head.starts_with(&[0x1f, 0x8b]))
}

fn inflate(source: impl Read, limit: u64) -> Result<Vec<u8>, ImportError> {
    // A pipe has no size to check first, and a file can grow while it is read.
    let mut compressed = BufReader::new(source.take(limit.saturating_add(1)));
    let mut bytes = Vec::new();
    let fits = members(&mut compressed, limit, &mut bytes);
    if compressed.get_ref().limit() == 0 {
        return Err(ImportError::TooLarge { limit });
    }
    if fits.map_err(ImportError::Gzip)? {
        Ok(bytes)
    } else {
        Err(ImportError::ExpandsTooLarge { limit })
    }
}

/// Every member of a gzip file into `bytes`, one after the other, as
/// `gzip` reads them. `false` when they expand to more than `limit`.
/// After a member comes another, or padding to the end of the input:
/// a line feed that a tool put after the file, or the zeros that fill
/// the last block of a tape. Anything else is a damaged file.
fn members(
    compressed: &mut impl BufRead,
    limit: u64,
    bytes: &mut Vec<u8>,
) -> std::io::Result<bool> {
    loop {
        let room = limit.saturating_add(1) - bytes.len() as u64;
        GzDecoder::new(&mut *compressed)
            .take(room)
            .read_to_end(bytes)?;
        if bytes.len() as u64 > limit {
            return Ok(false);
        }
        loop {
            let ahead = match compressed.fill_buf() {
                Ok(ahead) => ahead,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            if ahead.is_empty() {
                return Ok(true);
            }
            let padding = ahead
                .iter()
                .take_while(|&&byte| byte == 0 || byte.is_ascii_whitespace())
                .count();
            let member = padding < ahead.len();
            compressed.consume(padding);
            if member {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Write};

    fn read(mut input: impl Read, limit: u64) -> Result<Vec<u8>, ImportError> {
        let head = start(&mut input, None, BLOCK)?;
        rest(head, input, limit, None)
    }

    fn gzip(content: &[u8]) -> Vec<u8> {
        let mut writer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        writer.write_all(content).unwrap();
        writer.finish().unwrap()
    }

    #[test]
    fn regular_file_size_is_only_a_hint_and_does_not_change_the_limit() {
        let initial = vec![b'a'; BLOCK];
        let suffix = b"bcdef";
        let actual = BLOCK as u64 + suffix.len() as u64;
        for size in [None, Some(actual - 2), Some(actual), Some(actual + 2)] {
            let result = rest(initial.clone(), &suffix[..], actual + 2, size).unwrap();
            assert_eq!(result.len() as u64, actual);
            assert_eq!(&result[..BLOCK], &initial);
            assert_eq!(&result[BLOCK..], suffix);
        }
        assert!(matches!(
            rest(initial, &suffix[..], actual - 1, Some(actual - 2)),
            Err(ImportError::TooLarge { .. })
        ));
    }

    #[test]
    fn in_memory_plain_borrows_and_only_gzip_owns() {
        let plain = b"profile";
        assert!(matches!(from_slice(plain, 7), Ok(Cow::Borrowed(bytes)) if bytes == plain));
        assert!(matches!(
            from_slice(plain, 6),
            Err(ImportError::TooLarge { limit: 6 })
        ));

        let two = [gzip(b"pro"), gzip(b"file")].concat();
        assert!(matches!(from_slice(&two, 64), Ok(Cow::Owned(bytes)) if bytes == plain));
        assert!(matches!(
            from_slice(&two, two.len() as u64 - 1),
            Err(ImportError::TooLarge { .. })
        ));
        let compressed = gzip(&[0; 256]);
        assert!(matches!(
            from_slice(&compressed, 64),
            Err(ImportError::ExpandsTooLarge { limit: 64 })
        ));
    }

    #[test]
    fn gzip_is_decided_by_content_and_members_are_joined() {
        assert_eq!(read(&b"profile"[..], 64).unwrap(), b"profile");
        assert_eq!(read(&gzip(b"profile")[..], 64).unwrap(), b"profile");
        let two = [gzip(b"pro"), gzip(b"file")].concat();
        assert_eq!(read(&two[..], 64).unwrap(), b"profile");
        assert_eq!(read(&b""[..], 64).unwrap(), b"");
    }

    #[test]
    fn the_same_bound_holds_on_both_sides_of_gzip() {
        assert_eq!(read(&b"profile"[..], 7).unwrap(), b"profile");
        assert!(matches!(
            read(&b"profile"[..], 6),
            Err(ImportError::TooLarge { limit: 6 })
        ));
        let small = gzip(b"profile");
        assert_eq!(read(&small[..], small.len() as u64).unwrap(), b"profile");
        assert!(matches!(
            read(&small[..], small.len() as u64 - 1),
            Err(ImportError::TooLarge { .. })
        ));
        // a megabyte of zeros is a few kilobytes of gzip.
        let bomb = gzip(&vec![0; 1 << 20]);
        assert!(bomb.len() < 16 << 10, "{}", bomb.len());
        assert!(matches!(
            read(&bomb[..], 16 << 10),
            Err(ImportError::ExpandsTooLarge { .. })
        ));
    }

    #[test]
    fn damaged_gzip_is_an_error_and_one_layer_is_removed() {
        let whole = gzip(b"profile");
        assert!(matches!(
            read(&whole[..whole.len() - 1], 64),
            Err(ImportError::Gzip(_))
        ));
        let nested = gzip(&whole);
        assert_eq!(read(&nested[..], 64).unwrap(), whole);
    }

    #[test]
    fn padding_after_the_last_member_is_passed_over() {
        // a line feed that a tool put after the file, and the zeros
        // that fill the last block of a tape: `gzip` reads both.
        let whole = gzip(b"profile");
        for padding in [&b"\n"[..], b"\r\n", &[0; 512], b" \n\0\0"] {
            let padded = [&whole[..], padding].concat();
            assert_eq!(read(&padded[..], 1024).unwrap(), b"profile", "{padding:?}");
            assert_eq!(read(Trickle(&padded), 1024).unwrap(), b"profile");
        }
        // between two members too, and the bound counts what is read.
        let two = [&whole[..], b"\n", &gzip(b"s")[..], b"\n"].concat();
        assert_eq!(read(&two[..], 64).unwrap(), b"profiles");
        assert!(matches!(
            read(&two[..], two.len() as u64 - 1),
            Err(ImportError::TooLarge { .. })
        ));
        // anything else after a member is a damaged file.
        for junk in [&b"x"[..], b"\nprofile", &[0x1f]] {
            let damaged = [&whole[..], junk].concat();
            assert!(
                matches!(read(&damaged[..], 64), Err(ImportError::Gzip(_))),
                "{junk:?}"
            );
        }
    }

    /// One byte for each read, as a pipe may hand them over.
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            match (self.0.split_first(), buffer.first_mut()) {
                (Some((&byte, rest)), Some(slot)) => {
                    *slot = byte;
                    self.0 = rest;
                    Ok(1)
                }
                _ => Ok(0),
            }
        }
    }

    #[test]
    fn the_compression_is_told_when_the_first_read_is_one_byte() {
        let trickle = |bytes| BufReader::with_capacity(1, Trickle(bytes));
        let whole = gzip(b"profile");
        assert_eq!(read(trickle(&whole), 64).unwrap(), b"profile");
        assert!(matches!(
            read(trickle(&[0x28, 0xb5, 0x2f, 0xfd, 0, 0]), 64),
            Err(ImportError::Compressed("zstd"))
        ));
        assert!(matches!(
            read(trickle(&[0xfd, b'7', b'z', b'X', b'Z', 0, 0]), 64),
            Err(ImportError::Compressed("xz"))
        ));
        // shorter than any magic, and the start of one.
        assert_eq!(read(trickle(b"a"), 64).unwrap(), b"a");
        assert_eq!(read(trickle(&[0x1f]), 64).unwrap(), [0x1f]);
        assert_eq!(read(trickle(b""), 64).unwrap(), b"");
        // the limit counts the bytes that were read for the magic.
        assert_eq!(read(trickle(b"1234567"), 7).unwrap(), b"1234567");
        assert!(matches!(
            read(trickle(b"12345678"), 7),
            Err(ImportError::TooLarge { limit: 7 })
        ));
    }

    #[test]
    fn blocks_are_whole_lines_and_start_with_what_was_left() {
        let text = b"one\ntwo\nthree\nfour";
        for size in 1..=text.len() + 1 {
            for take in [0, 1, usize::MAX] {
                let mut input = &text[..];
                let head = start(&mut input, None, size).unwrap();
                let mut seen = Vec::new();
                let mut ends = 0;
                let blocks = Blocks {
                    size,
                    held: 64,
                    limit: text.len() as u64,
                };
                blocks
                    .read(head, input, |block, last| {
                        assert_eq!(ends, 0);
                        // whatever is not used comes again.
                        let used = if last {
                            block.len()
                        } else {
                            take.min(block.len())
                        };
                        assert!(last || block.is_empty() || block.ends_with(b"\n"));
                        assert!(text[seen.len()..].starts_with(block));
                        seen.extend(&block[..used]);
                        ends += usize::from(last);
                        Ok(used)
                    })
                    .unwrap();
                assert_eq!((&seen[..], ends), (&text[..], 1), "{size} {take}");
            }
        }
    }

    #[test]
    fn blocks_are_bounded_in_all_and_in_what_is_held() {
        let read = |text: &[u8], held, limit| {
            let mut input = text;
            let head = start(&mut input, None, 4).unwrap();
            let blocks = Blocks {
                size: 4,
                held,
                limit,
            };
            // the reader takes every whole line.
            blocks.read(head, input, |block, _| Ok(block.len()))
        };
        assert!(read(b"1\n2\n3\n4\n5\n", 4, 10).is_ok());
        assert!(matches!(
            read(b"1\n2\n3\n4\n5\n6", 4, 10),
            Err(ImportError::TooLarge { limit: 10 })
        ));
        // a line without an end is not looked for in all of the input.
        assert!(matches!(
            read(&[b'x'; 1000], 100, 10_000),
            Err(ImportError::TooLarge { limit: 100 })
        ));
    }
    #[test]
    fn review_incomplete_line_is_bounded_at_eof() {
        let text = [b'x'; 110];
        let mut input = &text[..];
        let head = start(&mut input, None, 4).unwrap();
        let blocks = Blocks {
            size: 4,
            held: 100,
            limit: 1000,
        };
        assert!(matches!(
            blocks.read(head, input, |block, _| Ok(block.len())),
            Err(ImportError::TooLarge { limit: 100 })
        ));
    }
}
