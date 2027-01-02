//! The call graph of a macOS `sample` report. Every thread is a tree of
//! rows, indented two columns for each level. The count of a row includes
//! those of the rows below it.

use crate::demangle::demangle;
use crate::error::{AtLine, Flaw};
use crate::text::{count, lines};
use evp_model::{
    Builder, Kind, Limits, PathId, Profile, SymbolId, SymbolOrigin, SymbolRef, TrackId, TrackSpec,
    Unit,
};

pub(crate) const FORMAT: &str = "sample";

const START: &str = "Call graph:";
const END: [&str; 3] = [
    "Total number in stack",
    "Sort by top of stack",
    "Binary Images:",
];
/// The most bytes that may follow ` (in ` in a frame label.
const MAX_IMAGE_TEXT: usize = 128 * 1024;
const MAX_DEPTH: usize = 1024;
/// As with the other recording catalogs, bound parsed image definitions.
const MAX_IMAGE_DEFINITIONS: usize = 1024;

/// The report starts with `Analysis of sampling `, or one of its lines
/// is `Call graph:`.
pub(crate) fn looks_like(text: &str) -> bool {
    text.starts_with("Analysis of sampling ") || text.lines().any(|line| line.trim() == START)
}

/// the row that starts a thread.
struct ThreadHeader {
    /// the id of the thread, when it is a number that is kept.
    tid: Option<u64>,
}

/// `Thread_23 ...`, `Thread 0x1a2b`, but not a frame that
/// happens to be named like one. `Thread_<multiple>` is a dispatch queue
/// that several threads served, which the tool reports as one.
fn thread_header(label: &str) -> Option<ThreadHeader> {
    let rest = label
        .strip_prefix("Thread_")
        .or_else(|| label.strip_prefix("Thread "))?;
    if label.contains(" (in ") {
        return None;
    }
    let id = rest.split([' ', ':']).next().unwrap_or_default();
    if id == "<multiple>" {
        return Some(ThreadHeader { tid: None });
    }
    // an id too long for 64 bits is still a thread. it has no number.
    let tid = match id.strip_prefix("0x") {
        Some(hex) if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
            u64::from_str_radix(hex, 16).ok()
        }
        None if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => count(id),
        Some(_) | None => return None,
    };
    Some(ThreadHeader { tid })
}

/// The source file and observed line of a location such as
/// `+ 7  (App.m:27)` or `App.m:27`. The line is not a definition line.
fn source_location(candidate: &str) -> (&str, u32) {
    let mut text = candidate.trim();
    if let Some(offset) = text.strip_prefix('+') {
        text = offset
            .trim_start()
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == ',')
            .trim_start();
    }
    let text = text
        .strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
        .unwrap_or(text);
    match text.rsplit_once(':') {
        Some((file, line)) => match count(line) {
            Some(line) => (file, u32::try_from(line).unwrap_or(0)),
            None => (text, 0),
        },
        None => (text, 0),
    }
}

/// A frame label as a logical symbol and an optional observed line.
fn frame(label: &str, line_number: usize) -> Result<(SymbolRef<'_>, u32), Flaw> {
    let Some(at) = label.rfind(" (in ") else {
        return Ok((SymbolRef::new(label), 0));
    };
    let mut name = label[..at].trim_end();
    let rest = &label[at + " (in ".len()..];
    if rest.len() > MAX_IMAGE_TEXT {
        return Err(format!("oversized image details on line {line_number}").into());
    }
    let mut depth = 1usize;
    let close = rest.char_indices().find_map(|(i, c)| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        (depth == 0).then_some(i)
    });
    let Some(close) = close else {
        return Err(format!("unclosed image name on line {line_number}").into());
    };
    let (image, trailer) = (rest[..close].trim(), &rest[close + 1..]);
    if image.is_empty() {
        return Err(format!("empty image name on line {line_number}").into());
    }
    // an address in brackets names a frame that has no name. the
    // location is after the address when that text has a `:`, and before
    // it otherwise.
    let mut origin = SymbolOrigin::Named;
    let mut candidate = trailer;
    if let Some(open) = trailer.rfind('[')
        && let Some(len) = trailer[open..].find(']')
    {
        let address = &trailer[open + 1..open + len];
        if name == "???" && !address.trim().is_empty() {
            name = address.trim();
            origin = SymbolOrigin::Absolute;
        }
        let after = &trailer[open + len + 1..];
        candidate = if after.contains(':') {
            after
        } else {
            &trailer[..open]
        };
    }
    // only a candidate with a `:` is a location. an offset alone names
    // no file.
    let (file, line) = if candidate.contains(':') {
        source_location(candidate)
    } else {
        ("", 0)
    };
    Ok((
        SymbolRef {
            origin,
            ..SymbolRef::new(name).module(image).file(file, 0)
        },
        line,
    ))
}

/// Borrowed exact raw labels and stable interned frame IDs. After a
/// miss streak, retry periodically rather than paying on unique labels.
#[derive(Default)]
struct FrameCache<'a> {
    recent: [Option<(&'a str, evp_model::FrameId)>; 4],
    misses: u16,
    bypass: u16,
}

impl<'a> FrameCache<'a> {
    #[inline]
    fn push(
        &mut self,
        builder: &mut Builder,
        above: PathId,
        label: &'a str,
        line_number: usize,
    ) -> Result<PathId, Flaw> {
        if self.bypass == 0
            && let Some((_, id)) = self
                .recent
                .iter()
                .flatten()
                .find(|(text, _)| *text == label)
        {
            self.misses = 0;
            return builder.push_frame(above, *id).at(line_number);
        }
        let (raw, line) = frame(label, line_number)?;
        let name = demangle(raw.name);
        let located = line != 0 && !raw.file.is_empty();
        let symbol = SymbolRef { name: &name, ..raw };
        let symbol = builder.symbol(symbol).at(line_number)?;
        if self.bypass != 0 {
            self.bypass -= 1;
            return if located {
                builder
                    .push_site(above, symbol, raw.file, line)
                    .at(line_number)
            } else {
                builder.push(above, symbol).at(line_number)
            };
        }
        let (file, line) = if located { (raw.file, line) } else { ("", 0) };
        let id = builder.frame_id(symbol, file, line).at(line_number)?;
        self.recent = [
            Some((label, id)),
            self.recent[0],
            self.recent[1],
            self.recent[2],
        ];
        self.misses += 1;
        if self.misses == 32 {
            self.recent = [None; 4];
            self.misses = 0;
            self.bypass = 512;
        }
        builder.push_frame(above, id).at(line_number)
    }
}

/// Read only the module label and reported UUID from a Binary Images row.
/// Ignore its address range, version and path.
fn image_identity(mut row: &str) -> Option<(&str, &str)> {
    if row.len() > MAX_IMAGE_TEXT {
        return None;
    }
    for field in 0..3 {
        row = row.trim_start();
        let end = row.find(char::is_whitespace)?;
        let token = &row[..end];
        if field == 1 {
            if token != "-" {
                return None;
            }
        } else if !token
            .strip_prefix("0x")
            .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return None;
        }
        row = &row[end..];
    }
    let (label, suffix) = row.trim_start().split_once(" <")?;
    // The version can itself contain parentheses. Match the final
    // balanced group rather than taking a nested version as part of a name.
    if !label.ends_with(')') {
        return None;
    }
    let mut depth = 0usize;
    let open = label.char_indices().rev().find_map(|(i, c)| {
        match c {
            ')' => depth += 1,
            '(' => depth -= 1,
            _ => {}
        }
        (depth == 0).then_some(i)
    })?;
    let module = label[..open].strip_suffix(' ')?.trim_end();
    let module = module.strip_prefix('+').unwrap_or(module).trim();
    let (uuid, _) = suffix.split_once('>')?;
    (!module.is_empty() && !module.contains(['/', '\\']) && !module.chars().any(char::is_control))
        .then_some((module, uuid))
}

/// Scan only the text after the graph, without walking large summaries row
/// by row. A marker must be a whole line (including CRLF support).
fn read_image_footer(builder: &mut Builder, tail: &str) {
    fn after_header(text: &str) -> Option<&str> {
        let (header, rest) = text.split_once('\n').unwrap_or((text, ""));
        (header.trim_end() == "Binary Images:").then_some(rest)
    }
    let Some(footer) = after_header(tail).or_else(|| {
        tail.match_indices("\nBinary Images:")
            .find_map(|(offset, _)| after_header(&tail[offset + 1..]))
    }) else {
        return;
    };
    for (index, line) in footer
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
    {
        if index < MAX_IMAGE_DEFINITIONS
            && let Some((module, uuid)) = image_identity(line)
        {
            builder.recorded_image(module, || (Some(uuid), None));
        } else {
            builder.omit_recorded_image();
        }
    }
}

struct Row {
    count: u64,
    children: u64,
    path: PathId,
}

struct Reader {
    builder: Builder,
    track: Option<TrackId>,
    open: Vec<Row>,
    no_stack: Option<SymbolId>,
}

impl Reader {
    /// a finished row leaves what its children
    /// did not account for.
    fn close_row(&mut self, line_number: usize) -> Result<(), Flaw> {
        let row = self.open.pop().expect("a row is open");
        let own = row.count - row.children;
        if own == 0 {
            return Ok(());
        }
        let mut path = row.path;
        if path == PathId::ROOT {
            let symbol = match self.no_stack {
                Some(symbol) => symbol,
                None => self
                    .builder
                    .symbol(SymbolRef::new("[no stack]"))
                    .at(line_number)?,
            };
            self.no_stack = Some(symbol);
            path = self.builder.push(path, symbol).at(line_number)?;
        }
        let track = self.track.expect("a thread comes before its frames");
        self.builder.add(track, own, path).at(line_number)
    }
}

/// Read only the recognized first-line header; do not infer cadence from
/// the sample count, host, or other lines of the report.
fn sample_period(text: &str) -> Option<std::num::NonZeroU64> {
    let prefix = text.strip_prefix("Analysis of sampling ")?;
    // Limit work on malformed first lines without slicing a UTF-8 string at
    // an arbitrary byte boundary. A native header is short.
    let end = prefix
        .as_bytes()
        .get(..prefix.len().min(4096))?
        .iter()
        .position(|&b| b == b'\n')?;
    let line = prefix.get(..end)?.trim_end_matches('\r');
    let (process, cadence) = line.rsplit_once(") every ")?;
    let (name, pid) = process.rsplit_once(" (pid ")?;
    if name.is_empty() || pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (number, unit) = cadence.split_once(' ')?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ms: u32 = number.parse().ok()?;
    if !matches!((ms, unit), (1, "millisecond") | (2.., "milliseconds")) {
        return None;
    }
    std::num::NonZeroU64::new(u64::from(ms) * 1_000_000)
}

pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    let mut rows = lines(text).skip_while(|(_, line)| line.trim() != START);
    // This takes the `Call graph:` line. The prefix is not used for
    // count attribution; only the recognized cadence is read separately.
    if rows.next().is_none() {
        return Err("the call graph is missing".into());
    }
    let mut reader = Reader {
        builder: Builder::with_limits(FORMAT, limits),
        track: None,
        open: Vec::new(),
        no_stack: None,
    };
    if let Some(period) = sample_period(text) {
        reader.builder.sample_period_ns(period);
        reader.builder.note(format!(
            "Declared sampling interval: {} ms (not elapsed CPU time).",
            period.get() / 1_000_000
        ));
    }
    let mut cache = FrameCache::default();
    let mut margin = None;
    let mut last = 0;
    let mut tail = None;
    for (line_number, line) in rows {
        // the call graph ends at a line that starts, at column 0, with
        // one of these.
        if END.iter().any(|end| line.starts_with(end)) {
            // The line is a borrowed subslice of text; recover the
            // remaining document without rescanning the call graph.
            let offset = line.as_ptr() as usize - text.as_ptr() as usize;
            tail = Some(&text[offset..]);
            break;
        }
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        last = line_number;
        // a row is guides, a count, whitespace and a label. a tab is not
        // a guide.
        let body = line.trim_start_matches([' ', '+', '|', ':', '!']);
        let column = line.len() - body.len();
        let digits = body.len() - body.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let label = body[digits..].trim_start();
        let weight = count(&body[..digits]).filter(|&c| c > 0);
        let (Some(weight), false, true) = (
            weight,
            label.is_empty(),
            body[digits..].starts_with(char::is_whitespace),
        ) else {
            return Err(format!("expected a count and a frame on line {line_number}").into());
        };
        // the first row sets the margin. each level is two columns
        // further in, and a row is at most one level below the row before.
        let margin = *margin.get_or_insert(column);
        let depth = column
            .checked_sub(margin)
            .filter(|indent| indent % 2 == 0)
            .map(|indent| indent / 2)
            .filter(|&depth| depth <= reader.open.len() && depth <= MAX_DEPTH)
            .ok_or_else(|| format!("invalid stack depth on line {line_number}"))?;
        while reader.open.len() > depth {
            reader.close_row(line_number)?;
        }
        // a thread header is at depth 0, and nothing else is.
        let thread = thread_header(label);
        if thread.is_some() != (depth == 0) {
            return Err(format!("invalid thread or indentation on line {line_number}").into());
        }
        let path = if let Some(ThreadHeader { tid }) = thread {
            // every header starts a track of its own, also when two have
            // the same label.
            let spec = TrackSpec::new(label, Kind::Aggregate, Unit::Samples).thread(None, tid);
            reader.track = Some(reader.builder.track(spec).at(line_number)?);
            PathId::ROOT
        } else {
            // counts are inclusive, so the children of a row cannot sum
            // to more than the row.
            let parent = &mut reader.open[depth - 1];
            parent.children = parent
                .children
                .checked_add(weight)
                .filter(|&sum| sum <= parent.count)
                .ok_or_else(|| {
                    format!("children exceed their parent's count on line {line_number}")
                })?;
            let above = parent.path;
            cache.push(&mut reader.builder, above, label, line_number)?
        };
        reader.open.push(Row {
            count: weight,
            children: 0,
            path,
        });
    }
    // without a track there was no row: the first row is always a thread.
    if reader.track.is_none() {
        return Err("the call graph is empty. Capture while the process is running".into());
    }
    while !reader.open.is_empty() {
        reader.close_row(last)?;
    }
    if let Some(tail) = tail {
        read_image_footer(&mut reader.builder, tail);
    }
    // `sample` takes every thread at every tick, on a CPU or not, so the
    // counts are not CPU time and the tracks do not add up.
    reader
        .builder
        .note("Samples include waiting threads. Each thread is counted independently.");
    Ok(reader.builder.finish()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORDED_NAME_ONE: &str = "_ZN3foo3bar17h0123456789abcdefE";
    const RECORDED_NAME_TWO: &str = "_ZN3foo3bar17hfedcba9876543210E";

    fn same_site_recorded_names(one: u64, two: u64) -> String {
        format!(
            "Call graph:\n  {} Thread_1\n    {one} {RECORDED_NAME_ONE} (in demo) + 1 shared.rs:4\n    {two} {RECORDED_NAME_TWO} (in demo) + 1 shared.rs:4\n",
            one + two
        )
    }

    #[test]
    fn default_names_coalesce_distinct_recorded_spellings_at_the_same_site() {
        for (one, two) in [(80, 20), (20, 80)] {
            let input = same_site_recorded_names(one, two);
            let profile = read(&input, Limits::default()).unwrap();
            assert_eq!(profile.tracks()[0].total(), 100);
            assert_eq!(profile.symbols().len(), 1);
            assert_eq!(&*profile.symbols()[0].name, "foo::bar");
            assert_eq!(&*profile.symbols()[0].module, "demo");
            let mut paths = profile.path_ids();
            let path = paths.next().unwrap();
            assert!(paths.next().is_none());
            let site = profile.site(profile.frame_site(path).unwrap());
            assert!(site.source_file.is_some());
            assert_eq!((site.file, site.line), ("shared.rs", 4));
            assert_eq!(
                profile.tracks()[0]
                    .samples()
                    .iter()
                    .map(|sample| sample.weight)
                    .sum::<u64>(),
                100
            );
            assert!(
                profile.tracks()[0]
                    .samples()
                    .iter()
                    .all(|sample| sample.path == path)
            );
        }
    }

    #[test]
    fn explicit_cadence_is_bounded_and_advisory() {
        for (header, expected) in [
            (
                "Analysis of sampling demo (pid 123) every 1 millisecond",
                Some(1_000_000),
            ),
            (
                "Analysis of sampling demo app (pid 123) every 10 milliseconds",
                Some(10_000_000),
            ),
            (
                "Analysis of sampling demo (pid 123) every 10 milliseconds\r",
                Some(10_000_000),
            ),
            (
                "Analysis of sampling demo (pid 123) every 0 milliseconds",
                None,
            ),
            (
                "Analysis of sampling demo (pid 123) every 4294967295 milliseconds",
                Some(4_294_967_295_000_000),
            ),
            (
                "Analysis of sampling demo (pid 123) every 4294967296 milliseconds",
                None,
            ),
            (
                "Analysis of sampling demo (pid 123) every 1 milliseconds",
                None,
            ),
            (
                "Analysis of sampling demo (pid 123) every 2 millisecond",
                None,
            ),
            (
                "Analysis of sampling demo (pid 123) every +1 millisecond",
                None,
            ),
            (
                "Analysis of sampling demo (pid 123) every 1.5 milliseconds",
                None,
            ),
            (
                "Analysis of sampling demo (pid x) every 1 millisecond",
                None,
            ),
            ("Analysis of sampling demo (pid 123) every 1 second", None),
            (
                "Analysis of sampling demo (pid 123) every 1 millisecond garbage",
                None,
            ),
            (
                "prefix\nAnalysis of sampling demo (pid 123) every 1 millisecond",
                None,
            ),
            ("", None),
        ] {
            let text = format!("{header}\nCall graph:\n  5 Thread_1\n    5 work (in demo)\n");
            let profile = read(&text, Limits::default()).unwrap();
            assert_eq!(profile.sample_period_ns(), expected, "{header}");
            assert_eq!(profile.tracks()[0].total(), 5);
        }
        let oversized = format!(
            "Analysis of sampling {} (pid 123) every 1 millisecond\n",
            "a".repeat(4096)
        );
        assert_eq!(sample_period(&oversized), None);
        let unicode = format!(
            "Analysis of sampling a{} (pid 123) every 1 millisecond\n",
            "é".repeat(4096)
        );
        assert_eq!(sample_period(&unicode), None);
    }

    #[test]
    fn which_labels_are_thread_headers() {
        // a thread without a number is written as `u64::MAX` here.
        let thread_id = |label| thread_header(label).map(|header| header.tid.unwrap_or(u64::MAX));
        for (label, expected) in [
            ("Thread_23   DispatchQueue_1: main (serial)", Some(23)),
            ("Thread_42: ev-arena", Some(42)),
            ("Thread_1", Some(1)),
            ("Thread 0x1a2b", Some(0x1a2b)),
            ("Thread_99999999999999999999", Some(u64::MAX)),
            (
                "Thread_<multiple>   DispatchQueue_47: events  (serial)",
                Some(u64::MAX),
            ),
            ("Thread_<other>", None),
            ("Thread_", None),
            ("Thread_0x", None),
            ("Thread_x1", None),
            ("Thread_9_start  (in libpthread)", None),
            ("Thread_9  (in libpthread)", None),
            ("main", None),
        ] {
            assert_eq!(thread_id(label), expected, "{label}");
        }
    }

    #[test]
    fn labels_become_name_image_and_file() {
        for (label, expected) in [
            ("start  (in dyld) + 3  [0x1]", ("start", "dyld", "")),
            (
                "-[Obj do:  more:]  (in App Kit) + 7  (App.m:27)  [0x4]",
                ("-[Obj do:  more:]", "App Kit", "App.m"),
            ),
            (
                "???  (in <unknown binary>)  [0x5]",
                ("0x5", "<unknown binary>", ""),
            ),
            (
                "visit  (in App (Beta)) + 40  (/src/My  App/View.mm:18)  [0x1]",
                ("visit", "App (Beta)", "/src/My  App/View.mm"),
            ),
            ("visit  (in App (Beta))", ("visit", "App (Beta)", "")),
            (
                "Thread_9_start  (in libpthread)",
                ("Thread_9_start", "libpthread", ""),
            ),
            // the location after the address, and a file that starts with a digit.
            (
                "main  (in app) + 52  [0x100]  2d_render.c:10",
                ("main", "app", "2d_render.c"),
            ),
            (
                "main  (in app) + 1,024  (a.c:3)  [0x100]",
                ("main", "app", "a.c"),
            ),
            ("semaphore_wait_trap", ("semaphore_wait_trap", "", "")),
            ("f  (in a (in b)) + 1  [0x1]", ("f  (in a", "b", "")),
        ] {
            let (symbol, _) = frame(label, 1).unwrap();
            assert_eq!(
                (symbol.name, symbol.module, symbol.file),
                expected,
                "{label}"
            );
        }
    }

    #[test]
    fn image_marker_uses_last_exact_ascii_match_in_unicode_labels() {
        for (label, name, image, file, line) in [
            ("λ (in α) (in β) + 7 (é.rs:27)", "λ (in α)", "β", "é.rs", 27),
            (
                "f (inapp) (in β) + 7 (é.rs:27)",
                "f (inapp)",
                "β",
                "é.rs",
                27,
            ),
            ("f (incomplete", "f (incomplete", "", "", 0),
            ("☃ (in α) (in β)", "☃ (in α)", "β", "", 0),
        ] {
            let (sym, observed) = frame(label, 7).unwrap();
            assert_eq!(
                (sym.name, sym.module, sym.file, observed),
                (name, image, file, line)
            );
        }
        let without_marker = "λ (incomplete) ".repeat(4096);
        let (sym, _) = frame(&without_marker, 7).unwrap();
        assert_eq!(sym.name, without_marker);
        assert_eq!(sym.module, "");
        let broken = "λ (in α) (in β";
        let error = frame(broken, 7).unwrap_err();
        assert!(matches!(error, Flaw::Malformed(what) if what == "unclosed image name on line 7"));
    }

    #[test]
    fn positive_observed_lines_are_separate_from_logical_symbol_locations() {
        for (label, file, expected) in [
            ("main (in app) + 1,024  (a.c:3) [0x100]", "a.c", 3),
            (
                "main (in app) + 52 [0x100] 2d_render.c:10",
                "2d_render.c",
                10,
            ),
            (
                r"main (in app) + 52 [0x100] C:\src\view.c:21",
                r"C:\src\view.c",
                21,
            ),
            ("main (in app) + 52 [0x100] a.c:4294967295", "a.c", u32::MAX),
            ("main (in app) + 52 [0x100] a.c:4294967296", "a.c", 0),
            ("main (in app) + 52 [0x100] a.c:0", "a.c", 0),
            (
                "main (in app) + 52 [0x100] a.c:18446744073709551616",
                "a.c:18446744073709551616",
                0,
            ),
            ("main (in app) + 52 [0x100] :7", "", 7),
            ("main (in app) + 52 [0x100] ??:0", "??", 0),
            ("main (in app) + 52 [0x100] a.c:-1", "a.c:-1", 0),
            ("main (in app) + 52 [0x100]", "", 0),
        ] {
            let (symbol, line) = frame(label, 1).unwrap();
            assert_eq!(
                (symbol.file, symbol.line, line),
                (file, 0, expected),
                "{label}"
            );
        }
    }

    #[test]
    fn sample_image_rows_ignore_private_paths_and_match_balanced_versions() {
        let uuid = "6376EAC4-A4EE-3AA2-A09C-00F2B651018B";
        for (label, module) in [
            ("+workload (0)", "workload"),
            ("App (Beta) (1.0 (internal))", "App (Beta)"),
            ("Library Name (version 1 - 2)", "Library Name"),
        ] {
            let row = format!("  0x100 - 0x200 {label} <{uuid}> /private/path");
            assert_eq!(image_identity(&row), Some((module, uuid)), "{row}");
        }
        for label in [
            "app (1.0))",
            "app (1.0",
            "app no-version",
            "/private/app (0)",
            "C:\\private\\app (0)",
        ] {
            let row = format!("  0x100 - 0x200 {label} <{uuid}> /private/path");
            assert_eq!(image_identity(&row), None, "{row}");
        }
    }

    #[test]
    fn broken_image_names_are_refused_with_their_line() {
        let message = |label: &str| match frame(label, 7).unwrap_err() {
            Flaw::Malformed(what) => what.into_owned(),
            Flaw::Build(..) => panic!(),
        };
        assert_eq!(
            message("f  (in App (Beta)"),
            "unclosed image name on line 7"
        );
        assert_eq!(message("f  (in )"), "empty image name on line 7");
        let long = format!("f  (in {})", "i".repeat(MAX_IMAGE_TEXT));
        assert_eq!(message(&long), "oversized image details on line 7");
    }
}
