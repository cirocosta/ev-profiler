//! From a path to the bytes a decoder reads. A small gzip file can
//! expand far beyond memory, so the same bound applies on both sides of
//! the decompressor.

use crate::ImportError;
use flate2::bufread::GzDecoder;
use std::borrow::Cow;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::path::Path;

/// the default bound on input bytes, compressed
/// and expanded.
pub const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// read anything that is not a directory, up to the limit.
pub(crate) fn read_path(path: &Path, limit: u64) -> Result<Vec<u8>, ImportError> {
    let meta = path.metadata()?;
    if meta.is_file() && meta.len() > limit {
        return Err(ImportError::TooLarge { limit });
    }
    read(std::fs::File::open(path)?, limit)
}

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

/// the longest of the magics that `is_gzip` knows.
const MAGIC: usize = 6;

/// the content, with one layer of gzip removed.
pub(crate) fn read(mut source: impl Read, limit: u64) -> Result<Vec<u8>, ImportError> {
    // a pipe may hand over one byte, then the rest: the start is read
    // until it can hold a magic, or the input ends.
    let mut head = [0; MAGIC];
    let mut filled = 0;
    while filled < MAGIC {
        match source.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    let head = &head[..filled];
    let whole = head.chain(source);
    if is_gzip(head)? {
        inflate(whole, limit)
    } else {
        bounded(whole, limit)?.ok_or(ImportError::TooLarge { limit })
    }
}

fn is_gzip(head: &[u8]) -> Result<bool, ImportError> {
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

/// At most `limit` bytes, or `None` when there are more.
fn bounded(input: impl Read, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    input
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= limit).then_some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Write};

    fn gzip(content: &[u8]) -> Vec<u8> {
        let mut writer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        writer.write_all(content).unwrap();
        writer.finish().unwrap()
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
    fn other_compressions_are_named() {
        let zstd = [0x28, 0xb5, 0x2f, 0xfd, 0, 0];
        let xz = [0xfd, b'7', b'z', b'X', b'Z', 0, 0];
        assert!(matches!(
            read(&zstd[..], 64),
            Err(ImportError::Compressed("zstd"))
        ));
        assert!(matches!(
            read(&xz[..], 64),
            Err(ImportError::Compressed("xz"))
        ));
    }

    #[test]
    fn a_file_over_the_limit_is_refused_before_it_is_read() {
        let dir = std::env::temp_dir().join(format!("ev-profile-source-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("seven");
        std::fs::write(&path, b"profile").unwrap();
        assert_eq!(read_path(&path, 7).unwrap(), b"profile");
        assert!(matches!(
            read_path(&path, 6),
            Err(ImportError::TooLarge { limit: 6 })
        ));
        assert!(matches!(
            read_path(&dir.join("missing"), 7),
            Err(ImportError::Io(_))
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
