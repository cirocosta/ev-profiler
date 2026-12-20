//! From content to a decoder. The first decoder chosen owns the input:
//! its error is final (DETECT-3). Rules are in
//! docs/spec/import-detect.md.

use crate::{Format, ImportError, folded, perf, pprof, sample};

/// DETECT-15, DETECT-16: the extension of a file name, lowercased, with
/// one trailing `.gz` set aside.
pub(crate) fn extension(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    let name = name.strip_suffix(".gz").unwrap_or(&name);
    let (stem, extension) = name.rsplit_once('.')?;
    (!stem.is_empty()).then(|| extension.to_owned())
}

/// DETECT-17: one byte order mark at the very start.
pub(crate) fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)
}

/// The decoder for content that has no gzip layer and no byte order
/// mark, and the bytes it should read.
pub(crate) fn detect<'a>(name: &str, bytes: &'a [u8]) -> Result<(Format, &'a [u8]), ImportError> {
    let extension = extension(name);
    let extension = extension.as_deref();
    // DETECT-34: before whitespace goes. a profile message starts with
    // a line feed byte more often than not.
    let binary = bytes.iter().any(|&b| b < 0x09);
    if matches!(extension, Some("pprof" | "prof" | "pb")) || (binary && pprof::looks_like(bytes)) {
        return Ok((Format::Pprof, bytes));
    }
    // DETECT-19
    let payload = bytes.trim_ascii_start();
    // DETECT-38
    if [&b"PERFILE2"[..], b"2ELIFREP", b"PERFFILE"]
        .iter()
        .any(|magic| payload.starts_with(magic))
    {
        return Err(ImportError::RawPerf);
    }
    // DETECT-22
    if payload.is_empty() {
        return Err(ImportError::Empty);
    }
    // DETECT-23: lines of these formats can start with `<` or `[`, which
    // sniffing would take for XML or JSON.
    match extension {
        Some("folded" | "collapsed") => return Ok((Format::Folded, payload)),
        Some("perf" | "perf-script") => return Ok((Format::PerfScript, payload)),
        _ => {}
    }
    // DETECT-27
    let text = std::str::from_utf8(payload).map_err(|_| ImportError::NotText)?;
    // DETECT-28 to DETECT-30, in this order.
    let sniffed = if sample::looks_like(text) {
        Format::Sample
    } else if perf::looks_like(text) {
        Format::PerfScript
    } else if folded::looks_like(text) {
        Format::Folded
    } else {
        return Err(ImportError::Unrecognized);
    };
    Ok((sniffed, payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_15_16_the_extension_ignores_case_and_one_gz() {
        for (name, expected) in [
            ("Run.Folded", Some("folded")),
            ("run.perf-script.gz", Some("perf-script")),
            ("profile.folded.gz", Some("folded")),
            ("PERF.DATA.GZ", Some("data")),
            ("cpu.pb.gz", Some("pb")),
            (".folded", None),
            ("capture", None),
            ("capture.gz", None),
            ("", None),
        ] {
            assert_eq!(extension(name).as_deref(), expected, "{name}");
        }
    }

    #[test]
    fn detect_17_only_a_leading_bom_is_removed() {
        assert_eq!(strip_bom(b"\xef\xbb\xbfx"), b"x");
        assert_eq!(strip_bom(b" \xef\xbb\xbfx"), b" \xef\xbb\xbfx");
        assert_eq!(strip_bom(b"x"), b"x");
    }

    #[test]
    fn detect_20_22_27_31_what_no_decoder_takes() {
        for magic in [&b"PERFILE2\0\0"[..], b"2ELIFREP", b"  PERFFILE"] {
            assert!(matches!(
                detect("capture", magic),
                Err(ImportError::RawPerf)
            ));
        }
        // DETECT-38: the name alone decides nothing.
        assert!(matches!(
            detect("perf.data", b"plain text"),
            Err(ImportError::Unrecognized)
        ));
        for empty in [&b""[..], b" \n\t\r\x0c"] {
            assert!(matches!(detect("capture", empty), Err(ImportError::Empty)));
        }
        assert!(matches!(
            detect("capture", b"\xff"),
            Err(ImportError::NotText)
        ));
        assert!(matches!(
            detect("capture", b"plain text"),
            Err(ImportError::Unrecognized)
        ));
    }

    #[test]
    fn detect_32_messages_hold_no_bytes_of_the_input() {
        let secret = b"hunter2 is not a profile";
        let error = detect("capture", secret).unwrap_err().to_string();
        assert!(!error.contains("hunter2"), "{error}");
        assert!(error.contains("perf script"), "{error}");
        assert!(error.contains("name the format"), "{error}");
    }

    #[test]
    fn detect_34_pprof_by_extension_or_by_its_look() {
        // sample_type {1, 2}, then strings "", "a", "b".
        let message = [0x0a, 4, 8, 1, 16, 2, 0x32, 0, 0x32, 1, b'a', 0x32, 1, b'b'];
        assert_eq!(detect("capture", &message).unwrap().0, Format::Pprof);
        // the leading line feed byte is part of the message.
        assert_eq!(detect("capture", &message).unwrap().1, message);
        for name in ["cpu.pprof", "cpu.prof", "heap.pb.gz", "CPU.PPROF"] {
            assert_eq!(
                detect(name, b"anything").unwrap().0,
                Format::Pprof,
                "{name}"
            );
        }
        // text that happens to parse as a message is still text.
        let text = b"\n\x042222\n";
        assert!(matches!(
            detect("capture", text),
            Err(ImportError::Unrecognized)
        ));
        // binary that is no profile message.
        assert!(matches!(
            detect("capture", &[0x0a, 1, 0]),
            Err(ImportError::Unrecognized)
        ));
    }
}
