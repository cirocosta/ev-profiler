//! From content to a decoder. The first decoder chosen owns the input:
//! its error is final (DETECT-3). Rules are in
//! docs/spec/import-detect.md.

use crate::{Format, ImportError};
use evp_import_base::Flaw;
use evp_import_json::{Json, ValueKind};
use evp_import_stacks::{folded, perf, sample};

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
    // in blocks, and a block without an early exit: the compiler then
    // takes many bytes at once, and the whole of a text is read here.
    let binary = bytes
        .chunks(4096)
        .any(|block| block.iter().fold(0, |found, &b| found | u8::from(b < 0x09)) != 0);
    if matches!(extension, Some("pprof" | "prof" | "pb"))
        || (binary && evp_import_pprof::looks_like(bytes))
    {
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
    match payload[0] {
        // DETECT-25
        b'<' => return Ok((Format::Instruments, payload)),
        // DETECT-26
        b'{' | b'[' => {
            let format = json(text).map_err(|flaw| ImportError::in_format("json", flaw))?;
            return Ok((format, payload));
        }
        _ => {}
    }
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

/// Which JSON format a document is, from the members of its outer
/// object (JSON-4 to JSON-12, JSON-36). An object is checked for syntax
/// to its end (JSON-15).
fn json(text: &str) -> Result<Format, Flaw> {
    let mut json = Json::new(text, "profile JSON");
    if json.peek()? == ValueKind::Array {
        return Ok(Format::ChromeTrace);
    }
    let mut seen = [false; NAMES.len()];
    json.object()?;
    while let Some(key) = json.key()? {
        // JSON-6: a member that is null is absent.
        let present = json.nullable(Json::skip)?.is_some();
        if let Some(i) = NAMES.iter().position(|&name| name == key) {
            seen[i] = present;
        }
    }
    json.end()?;
    let [
        events,
        nodes,
        head,
        profiles,
        shared,
        meta,
        threads,
        schema,
        snapshot,
    ] = seen;
    // JSON-9
    Ok(if events {
        Format::ChromeTrace
    } else if nodes && !snapshot {
        Format::CpuProfile
    } else if meta && threads {
        Format::Firefox
    } else if profiles || schema || (shared && !meta) {
        Format::Speedscope
    } else if snapshot {
        return Err("a V8 heap snapshot holds no samples of time. Record a CPU profile".into());
    } else if head {
        // JSON-11
        return Err(
            "a CPU profile in the legacy layout, or a sampling heap profile. \
             Export a .cpuprofile that has nodes and samples"
                .into(),
        );
    } else {
        // JSON-12
        return Err(
            "expected Chrome traceEvents, an event array, a .cpuprofile with nodes, \
             speedscope or processed Firefox JSON"
                .into(),
        );
    })
}

/// JSON-5, JSON-36: the member names that say what a document is.
const NAMES: [&str; 9] = [
    "traceEvents",
    "nodes",
    "head",
    "profiles",
    "shared",
    "meta",
    "threads",
    "$schema",
    "snapshot",
];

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

    #[test]
    fn detect_25_26_a_first_byte_sends_to_xml_or_json() {
        assert_eq!(
            detect("capture", b" \n<?xml?>").unwrap().0,
            Format::Instruments
        );
        assert_eq!(detect("x.json", b"[]").unwrap().0, Format::ChromeTrace);
        // DETECT-24: the extension says nothing.
        assert_eq!(detect("x.xml", b"[1").unwrap().0, Format::ChromeTrace);
    }

    #[test]
    fn json_4_to_12_36_the_outer_members_choose_the_decoder() {
        let chosen = |doc: &str| match detect("capture", doc.as_bytes()) {
            Ok((format, _)) => Ok(format),
            Err(error) => Err(error.to_string()),
        };
        for (doc, format) in [
            ("[]", Format::ChromeTrace),
            (
                r#"{"displayTimeUnit":"ns","traceEvents":[]}"#,
                Format::ChromeTrace,
            ),
            (r#"{"nodes":[],"traceEvents":[]}"#, Format::ChromeTrace),
            (r#"{"traceEvents":null,"nodes":[]}"#, Format::CpuProfile),
            (r#"{"nodes":[],"meta":{},"threads":[]}"#, Format::CpuProfile),
            (r#"{"head":{},"nodes":7}"#, Format::CpuProfile),
            (
                r#"{"meta":{},"threads":[],"shared":{},"profiles":[]}"#,
                Format::Firefox,
            ),
            (r#"{"threads":[],"profiles":[]}"#, Format::Speedscope),
            (r#"{"shared":{"frames":[]}}"#, Format::Speedscope),
            (r#"{"$schema":"x"}"#, Format::Speedscope),
            // JSON-37: the last of a repeated member counts.
            (r#"{"nodes":null,"nodes":[]}"#, Format::CpuProfile),
            (
                r#"{"nodes":[],"nodes":null,"profiles":[]}"#,
                Format::Speedscope,
            ),
        ] {
            assert_eq!(chosen(doc), Ok(format), "{doc}");
        }
        for (doc, part) in [
            ("{}", "json: expected Chrome traceEvents, an event array"),
            (r#"{"meta":{}}"#, "json: expected Chrome traceEvents"),
            (
                r#"{"meta":{},"shared":{}}"#,
                "json: expected Chrome traceEvents",
            ),
            (r#"{"Nodes":[]}"#, "json: expected Chrome traceEvents"),
            (
                r#"{"head":{}}"#,
                "legacy layout, or a sampling heap profile",
            ),
            (r#"{"snapshot":{},"nodes":[1,2]}"#, "heap snapshot"),
            // JSON-15: an object is checked to its end before a decoder runs.
            ("{", "json: invalid profile JSON at line 1, column 2"),
            (
                "{\"traceEvents\":[],\n\"x\":[1,]}",
                "json: invalid profile JSON at line 2, column 8",
            ),
            (
                r#"{"traceEvents":[]} {}"#,
                "invalid profile JSON at line 1, column 20",
            ),
        ] {
            let error = chosen(doc).unwrap_err();
            assert!(error.contains(part), "{doc}: {error}");
        }
    }
}
