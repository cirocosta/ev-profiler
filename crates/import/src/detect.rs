//! From content to a decoder. The first decoder chosen owns the input:
//! its error is final, and no other decoder is tried after it.

use crate::error::Flaw;
use crate::json::{Json, ValueKind};
use crate::{Format, ImportError, bpftrace, folded, perf, pprof, sample};

/// the extension of a file name, lowercased, with
/// one trailing `.gz` set aside.
pub(crate) fn extension(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    let name = name.strip_suffix(".gz").unwrap_or(&name);
    let (stem, extension) = name.rsplit_once('.')?;
    (!stem.is_empty()).then(|| extension.to_owned())
}

/// one byte order mark at the very start.
pub(crate) fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)
}

/// What [`detect`] says of a file that starts with `head`, where that is
/// a format that is read in blocks: without a gzip layer and a byte order
/// mark. `None` where that depends on what follows. An incomplete
/// binary-looking prefix must use the ordinary bound and whole-file
/// detector.
pub(crate) fn in_blocks(name: &str, head: &[u8], complete: bool) -> Option<Format> {
    let extension = extension(name);
    let extension = extension.as_deref();
    if matches!(extension, Some("pprof" | "prof" | "pb")) {
        return None;
    }
    if has_controls(head) && (!complete || pprof::looks_like(head)) {
        return None;
    }
    let head = if complete {
        head
    } else {
        crate::source::whole_lines(head)
    };
    let payload = head.trim_ascii_start();
    // a raw capture and an empty file have errors of their own.
    if payload.is_empty() || is_raw_perf(payload) {
        return None;
    }
    match extension {
        Some("folded" | "collapsed") => return Some(Format::Folded),
        Some("perf" | "perf-script") => return Some(Format::PerfScript),
        _ => {}
    }
    let text = std::str::from_utf8(payload).ok()?;
    // XML, JSON and folded stacks that look like them start with one of
    // these.
    if matches!(payload[0], b'<' | b'[' | b'{') {
        return folded::starts_with_a_stack(text).then_some(Format::Folded);
    }
    if sample::looks_like(text) {
        None
    } else if perf::looks_like(text) {
        Some(Format::PerfScript)
    } else {
        folded::looks_like(text).then_some(Format::Folded)
    }
}

/// Whether there is a byte below a tab, which no text holds. In blocks,
/// and a block without an early exit: the compiler then takes many bytes
/// at once, and the whole of a text is read here.
fn has_controls(bytes: &[u8]) -> bool {
    bytes
        .chunks(4096)
        .any(|block| block.iter().fold(0, |found, &b| found | u8::from(b < 0x09)) != 0)
}

/// a raw `perf.data` file, by its magic alone: a text export that is
/// named `perf.data` is read as text.
fn is_raw_perf(payload: &[u8]) -> bool {
    [&b"PERFILE2"[..], b"2ELIFREP", b"PERFFILE"]
        .iter()
        .any(|magic| payload.starts_with(magic))
}

/// The decoder for content that has no gzip layer and no byte order
/// mark. The decoder reads all of `bytes`, with the whitespace they
/// start with: the lines it counts are the lines of the file.
pub(crate) fn detect(name: &str, bytes: &[u8]) -> Result<Format, ImportError> {
    let extension = extension(name);
    let extension = extension.as_deref();
    // pprof is looked for before leading whitespace is removed: a
    // profile message starts with a line feed byte more often than not.
    let binary = has_controls(bytes);
    if matches!(extension, Some("pprof" | "prof" | "pb")) || (binary && pprof::looks_like(bytes)) {
        return Ok(Format::Pprof);
    }
    // leading whitespace is not content: the tests below do not see it.
    let payload = bytes.trim_ascii_start();
    if is_raw_perf(payload) {
        return Err(ImportError::RawPerf);
    }
    // a file of only whitespace is empty too.
    if payload.is_empty() {
        return Err(ImportError::Empty);
    }
    // lines of these formats can start with `<` or `[`, which
    // sniffing would take for XML or JSON.
    match extension {
        Some("folded" | "collapsed") => return Ok(Format::Folded),
        Some("perf" | "perf-script") => return Ok(Format::PerfScript),
        _ => {}
    }
    // every decoder from here on reads text.
    let whole = std::str::from_utf8(bytes).map_err(|_| ImportError::NotText { format: None })?;
    let text = whole.trim_ascii_start();
    match payload[0] {
        b'<' | b'[' | b'{' if folded::starts_with_a_stack(text) => return Ok(Format::Folded),
        b'<' => return Ok(Format::Instruments),
        // the document is checked from the first byte of the file, so
        // that a flaw is at the line and column an editor shows.
        b'{' | b'[' => return json(whole).map_err(|flaw| flaw.in_format("json")),
        _ => {}
    }
    // in this order. folded stacks have the loosest test, a `;` in one
    // line, which is also in what a program printed before its maps. a
    // file whose first line is a whole stack stays one of folded stacks.
    if sample::looks_like(text) {
        Ok(Format::Sample)
    } else if perf::looks_like(text) {
        Ok(Format::PerfScript)
    } else if bpftrace::starts(text)
        || !folded::first_is_a_stack(text) && bpftrace::looks_like(text)
    {
        Ok(Format::Bpftrace)
    } else if folded::looks_like(text) {
        Ok(Format::Folded)
    } else {
        Err(ImportError::Unrecognized)
    }
}

/// Whether [`detect`] read to the end of `bytes` to tell its format, so
/// that they are known to be JSON: it does for an object.
pub(crate) fn checked(bytes: &[u8]) -> bool {
    bytes.trim_ascii_start().starts_with(b"{")
}

/// Which JSON format a document is, from the members of its outer
/// object. An array is a list of trace events. An object is checked for
/// syntax to its end, also inside the members that no decoder reads.
/// bpftrace writes one object after another, and the first tells it.
fn json(text: &str) -> Result<Format, Flaw> {
    let mut json = Json::new(text).named("profile JSON");
    if json.peek()? == ValueKind::Array {
        return Ok(Format::ChromeTrace);
    }
    let mut seen = [false; NAMES.len()];
    let (mut kind, mut printed) = (false, false);
    json.object()?;
    while let Some(key) = json.key()? {
        if key == "type" && json.peek()? == ValueKind::String {
            kind |= bpftrace::TYPES.contains(&&*json.string()?);
            continue;
        }
        printed |= key == "data" || key == "helper";
        // a member that is null is absent.
        let present = json.nullable(Json::skip)?.is_some();
        if let Some(i) = NAMES.iter().position(|&name| name == key) {
            seen[i] = present;
        }
    }
    // no other format has both without a name of its own.
    if kind && printed && !seen.contains(&true) {
        return Ok(Format::Bpftrace);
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
    // the first test that holds decides.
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
        // the legacy layout of a CPU profile and a sampling heap profile
        // both have `head`.
        return Err(
            "a CPU profile in the legacy layout, or a sampling heap profile. \
             Export a .cpuprofile that has nodes and samples"
                .into(),
        );
    } else {
        return Err(
            "expected Chrome traceEvents, an event array, a .cpuprofile with nodes, \
             speedscope or processed Firefox JSON"
                .into(),
        );
    })
}

/// the member names that say what a document is.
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
    fn the_extension_ignores_case_and_one_gz() {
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
    fn only_a_leading_bom_is_removed() {
        assert_eq!(strip_bom(b"\xef\xbb\xbfx"), b"x");
        assert_eq!(strip_bom(b" \xef\xbb\xbfx"), b" \xef\xbb\xbfx");
        assert_eq!(strip_bom(b"x"), b"x");
    }

    #[test]
    fn what_no_decoder_takes() {
        for magic in [&b"PERFILE2\0\0"[..], b"2ELIFREP", b"  PERFFILE"] {
            assert!(matches!(
                detect("capture", magic),
                Err(ImportError::RawPerf)
            ));
        }
        // the name alone decides nothing.
        assert!(matches!(
            detect("perf.data", b"plain text"),
            Err(ImportError::Unrecognized)
        ));
        for empty in [&b""[..], b" \n\t\r\x0c"] {
            assert!(matches!(detect("capture", empty), Err(ImportError::Empty)));
        }
        assert!(matches!(
            detect("capture", b"\xff"),
            Err(ImportError::NotText { format: None })
        ));
        assert!(matches!(
            detect("capture", b"plain text"),
            Err(ImportError::Unrecognized)
        ));
    }

    #[test]
    fn messages_hold_no_bytes_of_the_input() {
        let secret = b"hunter2 is not a profile";
        let error = detect("capture", secret).unwrap_err().to_string();
        assert!(!error.contains("hunter2"), "{error}");
        assert!(error.contains("perf script"), "{error}");
        assert!(error.contains("name the format"), "{error}");
    }

    #[test]
    fn pprof_by_extension_or_by_its_look() {
        // sample_type {1, 2}, then strings "", "a", "b".
        let message = [0x0a, 4, 8, 1, 16, 2, 0x32, 0, 0x32, 1, b'a', 0x32, 1, b'b'];
        // the message starts with a line feed byte, which is not
        // whitespace here.
        assert_eq!(detect("capture", &message).unwrap(), Format::Pprof);
        for name in ["cpu.pprof", "cpu.prof", "heap.pb.gz", "CPU.PPROF"] {
            assert_eq!(detect(name, b"anything").unwrap(), Format::Pprof, "{name}");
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
    fn a_first_byte_sends_to_xml_or_json() {
        assert_eq!(
            detect("capture", b" \n<?xml?>").unwrap(),
            Format::Instruments
        );
        assert_eq!(detect("x.json", b"[]").unwrap(), Format::ChromeTrace);
        // the extension says nothing.
        assert_eq!(detect("x.xml", b"[1").unwrap(), Format::ChromeTrace);
    }

    #[test]
    fn the_outer_members_choose_the_decoder() {
        let chosen = |doc: &str| match detect("capture", doc.as_bytes()) {
            Ok(format) => Ok(format),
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
            // the last of a repeated member counts.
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
            // an object is checked to its end before a decoder runs.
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

    #[test]
    fn formats_read_in_blocks_are_told_by_their_start() {
        let sample = b"app 1 1.0: cpu:\n 1 main (app)\n";
        let report = b"Call graph:\n    1 Thread_1\n";
        let profile = [0x0a, 4, 8, 1, 16, 2, 0x32, 0, 0x32, 1, b'a', 0x32, 1, b'b'];
        for name in [
            "",
            "a.perf",
            "a.PERF-SCRIPT.gz",
            "a.folded",
            "a.pprof",
            "a.json",
        ] {
            for content in [
                &sample[..],
                &profile[..],
                b"# comment\n\napp 1 1.0: cpu:\n",
                b" \n[worker] 1 1.0: cpu:\n",
                b"<app> 1 1.0: cpu:\n",
                b"PERFILE2\n",
                b"\n \n",
                b"",
                b"main;work 3\n",
                b"app 1 1.0: cpu:\n 1 \xff (app)\n",
                b"app 1 1.0: cpu:\n 1 \x01 (app)\n",
                b"[]\n",
                b"[worker];work 3\n",
                b"<main>;work 3\n",
                b"{\"a;b\": 3\n",
                b"plain\n",
                &[&sample[..], report].concat(),
                &[report, &sample[..]].concat(),
            ] {
                let whole = detect(name, content)
                    .ok()
                    .filter(|format| matches!(format, Format::PerfScript | Format::Folded));
                let text = String::from_utf8_lossy(content);
                assert_eq!(in_blocks(name, content, true), whole, "{name}: {text}");
            }
        }
        let cut = &profile[..profile.len() - 1];
        assert_eq!(in_blocks("profile.perf", cut, false), None);
        // a line that is cut off says nothing yet.
        assert_eq!(in_blocks("", b"main;wo", false), None);
        let folded = Some(Format::Folded);
        assert_eq!(in_blocks("", b"main;work 3\nma", false), folded);
    }
}
