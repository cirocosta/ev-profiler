//! From a path to the bytes a decoder reads. A small gzip file can
//! expand far beyond memory, so the same bound applies on both sides of
//! the decompressor. Rules are in docs/spec/import-detect.md.

use crate::ImportError;
use flate2::read::MultiGzDecoder;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

/// DETECT-7, DETECT-11: the default bound on input bytes, compressed
/// and expanded.
pub const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// DETECT-35: read anything that is not a directory, up to the limit.
pub(crate) fn read_path(path: &Path, limit: u64) -> Result<Vec<u8>, ImportError> {
    let meta = path.metadata()?;
    if meta.is_file() && meta.len() > limit {
        return Err(ImportError::TooLarge { limit });
    }
    read(BufReader::new(std::fs::File::open(path)?), limit)
}

/// DETECT-9 to DETECT-14: the content, with one layer of gzip removed.
pub(crate) fn read(mut source: impl BufRead, limit: u64) -> Result<Vec<u8>, ImportError> {
    let head = source.fill_buf()?;
    // DETECT-37
    if head.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        return Err(ImportError::Compressed("zstd"));
    }
    if head.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
        return Err(ImportError::Compressed("xz"));
    }
    if head.starts_with(&[0x1f, 0x8b]) {
        // the compressed side is bounded too: a pipe has no size to check
        // first, and a file can grow while it is read.
        let mut compressed = source.take(limit.saturating_add(1));
        let bytes = bounded(MultiGzDecoder::new(&mut compressed), limit);
        if compressed.limit() == 0 {
            return Err(ImportError::TooLarge { limit });
        }
        return bytes
            .map_err(ImportError::Gzip)?
            .ok_or(ImportError::ExpandsTooLarge { limit });
    }
    bounded(source, limit)?.ok_or(ImportError::TooLarge { limit })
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
    use std::io::Write;

    fn gzip(content: &[u8]) -> Vec<u8> {
        let mut writer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        writer.write_all(content).unwrap();
        writer.finish().unwrap()
    }

    #[test]
    fn detect_9_10_gzip_is_decided_by_content_and_members_are_joined() {
        assert_eq!(read(&b"profile"[..], 64).unwrap(), b"profile");
        assert_eq!(read(&gzip(b"profile")[..], 64).unwrap(), b"profile");
        let two = [gzip(b"pro"), gzip(b"file")].concat();
        assert_eq!(read(&two[..], 64).unwrap(), b"profile");
        assert_eq!(read(&b""[..], 64).unwrap(), b"");
    }

    #[test]
    fn detect_11_12_the_same_bound_holds_on_both_sides_of_gzip() {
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
    fn detect_13_14_damaged_gzip_is_an_error_and_one_layer_is_removed() {
        let whole = gzip(b"profile");
        assert!(matches!(
            read(&whole[..whole.len() - 1], 64),
            Err(ImportError::Gzip(_))
        ));
        let nested = gzip(&whole);
        assert_eq!(read(&nested[..], 64).unwrap(), whole);
    }

    #[test]
    fn detect_37_other_compressions_are_named() {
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
    fn detect_35_36_a_file_over_the_limit_is_refused_before_it_is_read() {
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
