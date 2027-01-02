//! The human form. Everything here renders a value of `evp_query`;
//! nothing is computed from the profile, so text and JSON cannot
//! disagree.

use crate::Answer;
use evp_analysis::Sort;
use evp_model::{Kind, SymbolOrigin, Unit};
use evp_query::{
    CallerRows, Diff, DiffCost, DiffSort, Each, Function, Functions, GroupBy, Groups, MarkRows,
    Omitted, REPLACEMENT, RecordedIdentitySource, Recording, SelectionSummary, ShareChange, Skip,
    SourceLineOrigin, SpanNames, SpanRows, Stacks, Status, Tree, share_change, unsafe_to_print,
};
use std::cmp::Reverse;
use std::fmt::Write as _;

/// a name from a recording, made safe to print on one line.
pub fn sanitize(name: &str) -> String {
    // nearly every name is plain ASCII, which holds nothing to replace
    // but controls: a listing of all stacks prints millions of them.
    if name.bytes().all(|b| matches!(b, b' '..=b'~')) {
        return name.to_owned();
    }
    name.chars()
        .map(|c| if unsafe_to_print(c) { REPLACEMENT } else { c })
        .collect()
}

/// `value / unit` with two decimals, rounded half up, as hundredths.
fn hundredths(value: u128, unit: u128) -> u128 {
    (value * 100 + unit / 2) / unit
}

/// `value / parts` in the largest unit that leaves a whole part below
/// `step`, rounded once. What is not zero never prints as none.
fn scaled(value: u128, parts: u128, step: u128, units: [&str; 4]) -> String {
    let whole = (value + parts / 2) / parts;
    if whole < step {
        return match whole {
            0 if value != 0 => format!("<1 {}", units[0]),
            _ => format!("{whole} {}", units[0]),
        };
    }
    let mut unit = step;
    let mut name = 1;
    // rounding can reach the next unit: 999.999 ms is 1.00 s.
    while name < 3 && hundredths(value, unit * parts) >= step * 100 {
        unit *= step;
        name += 1;
    }
    let h = hundredths(value, unit * parts);
    format!("{}.{:02} {}", h / 100, h % 100, units[name])
}

pub fn time(ns: u64) -> String {
    weight(Unit::Time, ns)
}

/// a weight in its unit.
pub fn weight(unit: Unit, value: u64) -> String {
    match unit {
        Unit::Samples | Unit::Count => value.to_string(),
        Unit::Time | Unit::Bytes => mean(unit, value.into(), 1),
    }
}

/// One of `parts` equal parts of a weight, in its unit. The product of two
/// numbers of occurrences fits here with a wide margin: each of them is a
/// record in memory.
fn mean(unit: Unit, value: u128, parts: u128) -> String {
    match unit {
        Unit::Time => scaled(value, parts, 1000, ["ns", "us", "ms", "s"]),
        Unit::Bytes => scaled(value, parts, 1024, ["B", "KiB", "MiB", "GiB"]),
        Unit::Samples | Unit::Count => match hundredths(value, parts) {
            0 if value != 0 => "<0.01".to_owned(),
            h => format!("{}.{:02}", h / 100, h % 100),
        },
    }
}

/// A share of a whole as a percentage with two decimals, rounded half
/// up in integers. A part that is not zero never prints as `0.00%`, and
/// a part below the whole never as `100.00%`. Without a whole there is
/// no share: `-`.
pub fn share(part: u64, whole: u64) -> String {
    if whole == 0 {
        return "-".to_owned();
    }
    let (part_wide, whole_wide) = (u128::from(part), u128::from(whole));
    let h = (part_wide * 10_000 + whole_wide / 2) / whole_wide;
    match h {
        0 if part != 0 => "<0.01%".to_owned(),
        10_000 if part < whole => "99.99%".to_owned(),
        h => format!("{}.{:02}%", h / 100, h % 100),
    }
}

/// A count and its noun, which is singular for 1.
pub fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// Rows of cells. Every column is as wide as its widest cell; the last
/// is left as it is, so no line ends in spaces.
struct Table {
    /// one flag per column but the last: right-aligned.
    right: Vec<bool>,
    rows: Vec<Vec<String>>,
}

impl Table {
    fn new(right: &[bool], header: &[&str]) -> Self {
        Self {
            right: right.to_vec(),
            rows: vec![header.iter().map(|&cell| cell.to_owned()).collect()],
        }
    }

    fn row(&mut self, cells: Vec<String>) {
        self.rows.push(cells);
    }

    fn render(&self, out: &mut String) {
        let width = |column: usize| {
            self.rows
                .iter()
                .map(|row| row[column].chars().count())
                .max()
                .unwrap_or(0)
        };
        let widths: Vec<usize> = (0..self.right.len()).map(width).collect();
        for row in &self.rows {
            let start = out.len();
            for (cell, (&width, &right)) in row.iter().zip(widths.iter().zip(&self.right)) {
                let pad = std::iter::repeat_n(' ', width - cell.chars().count());
                out.push_str("  ");
                if right {
                    out.extend(pad);
                    out.push_str(cell);
                } else {
                    out.push_str(cell);
                    out.extend(pad);
                }
            }
            out.push_str("  ");
            out.push_str(&row[self.right.len()]);
            out.truncate(start + out[start..].trim_end().len());
            out.push('\n');
        }
    }
}

fn parts(path: &str) -> impl Iterator<Item = &str> {
    path.rsplit(['/', '\\']).filter(|part| !part.is_empty())
}

/// Only visible rows compete for a label. In reversed path order, the
/// longest shared suffix of each path is with one of its two neighbours.
pub fn places<'a>(list: &'a Functions<'_>) -> impl Iterator<Item = Option<String>> + 'a {
    let rows = &list.rows;
    let at = |i: usize| rows[i].function;
    let key = |f: Function<'a>| (f.name, f.module, f.line);
    let mut order: Vec<_> = (0..rows.len()).collect();
    order.sort_unstable_by(|&a, &b| {
        let (a, b) = (at(a), at(b));
        key(a)
            .cmp(&key(b))
            .then_with(|| parts(a.file).cmp(parts(b.file)))
    });
    let mut parents = vec![0; rows.len()];
    for pair in order.windows(2) {
        let (i, j) = (pair[0], pair[1]);
        let (a, b) = (at(i), at(j));
        if key(a) == key(b) && a.file != b.file {
            let same = parts(a.file)
                .zip(parts(b.file))
                .take_while(|(x, y)| x == y)
                .count();
            parents[i] = parents[i].max(same);
            parents[j] = parents[j].max(same);
        }
    }
    rows.iter()
        .zip(parents)
        .map(|(row, n)| place(&row.function, n))
}

fn place(function: &Function<'_>, parents: usize) -> Option<String> {
    let mut path = parts(function.file);
    let Some(file) = path.next() else {
        return (!function.module.is_empty()).then(|| function.module.to_owned());
    };
    // room for what most frames add: a line number and its origin.
    let mut place = String::with_capacity(function.module.len() + 1 + file.len() + 32);
    if !function.module.is_empty() {
        place.push_str(function.module);
        place.push(' ');
    }
    if parents > 0 {
        let directories: Vec<_> = path.take(parents).collect();
        for directory in directories.into_iter().rev() {
            place.push_str(directory);
            place.push('/');
        }
    }
    place.push_str(file);
    if function.line != 0 {
        let _ = write!(place, ":{}", function.line);
        if function.source_line_origin == Some(SourceLineOrigin::Symbol) {
            place.push_str(" (symbol line)");
        }
    }
    Some(place)
}

/// a name and, when it is known, where the function lives.
fn function(function: &Function<'_>) -> String {
    let mut result = located(function, place(function, 0));
    if function.recorded_inlined {
        result.push_str(" (recorded inline)");
    }
    result
}

fn located(function: &Function<'_>, place: Option<String>) -> String {
    match place {
        Some(place) => [&sanitize(function.name), "  ", &sanitize(&place)].concat(),
        None => sanitize(function.name),
    }
}

fn numbers(tracks: &[usize]) -> String {
    if tracks.len() > FEW {
        return count(tracks.len(), "track");
    }
    let list: Vec<String> = tracks.iter().map(ToString::to_string).collect();
    format!(
        "track{} {}",
        if tracks.len() == 1 { "" } else { "s" },
        list.join(",")
    )
}

/// The most tracks that are listed before an answer. A server or a build
/// has a track for each of thousands of threads.
const FEW: usize = 12;

/// The numbers of the selected tracks that are listed, in order: all of
/// a few, and of more the ones with the most weight.
pub fn listed(recording: &Recording<'_>, selected: &[usize]) -> Vec<usize> {
    let mut listed = selected.to_vec();
    if listed.len() > FEW {
        listed.sort_by_key(|&number| Reverse(recording.tracks[number - 1].weight));
        listed.truncate(FEW);
        listed.sort_unstable();
    }
    listed
}

/// The block that every text output starts with: one line about the
/// recording, then its tracks, with `>` at the selected ones. The
/// samples and the weight are of the whole track, whatever the range.
/// `all` lists every track, however many there are, and else a few of
/// the selected ones are listed when there are many.
pub fn recording(out: &mut String, recording: &Recording<'_>, selected: &[usize], all: bool) {
    let path = if recording.path == "-" {
        "stdin"
    } else {
        recording.path
    };
    let _ = write!(out, "{}: {}", sanitize(path), recording.format);
    if recording.duration_ns != 0 {
        let _ = write!(out, ", {} recorded", time(recording.duration_ns));
    }
    let _ = writeln!(
        out,
        ", {}, {}\n",
        count(recording.tracks.len(), "track"),
        count(recording.functions, "function")
    );
    if let Some(filter) = recording
        .pprof
        .as_ref()
        .and_then(|p| p.label_filter.as_ref())
    {
        let _ = writeln!(
            out,
            "pprof input label{}: {}={} ({} matched, {} discarded, {} unresolved)\n",
            filter.type_suffix(),
            sanitize(filter.key),
            sanitize(filter.value),
            filter.matched,
            filter.discarded,
            filter.unresolved
        );
    }
    let every = all || recording.tracks.len() <= FEW;
    let listed = if every {
        Vec::new()
    } else {
        listed(recording, selected)
    };
    let mut table = Table::new(
        &[false, true, false, false, true, true],
        &["", "#", "kind", "unit", "samples", "weight", "name"],
    );
    for track in &recording.tracks {
        if !every && !listed.contains(&track.number) {
            continue;
        }
        // Membership is guaranteed for the bounded list. The full table
        // still marks the selected rows.
        let chosen = !every || selected.contains(&track.number);
        table.row(vec![
            if chosen { ">" } else { "" }.to_owned(),
            track.number.to_string(),
            track.kind.to_string(),
            track.unit.to_string(),
            track.samples.to_string(),
            weight(track.unit, track.weight),
            sanitize(track.name),
        ]);
    }
    table.render(out);
    let hidden = recording.tracks.len() - listed.len();
    if !every && hidden != 0 {
        let of_them = match selected.len() - listed.len() {
            0 => String::new(),
            chosen if chosen == hidden => ", also selected".to_owned(),
            chosen => format!(", {chosen} of them selected"),
        };
        let _ = writeln!(
            out,
            "  ({}{of_them}; ev-profiler summary lists them)",
            count(hidden, "more track")
        );
    }
}

/// what one record of a track of this kind is called.
pub fn record_noun(kind: Kind) -> &'static str {
    match kind {
        Kind::Points => "sample",
        Kind::Intervals => "interval",
        Kind::Aggregate => "stack",
    }
}

/// what the windows of a track of this kind hold.
fn held_noun(kind: Kind) -> &'static str {
    match kind {
        Kind::Points => "samples",
        Kind::Intervals | Kind::Aggregate => "intervals",
    }
}

/// one line about what narrowed a selection: `Label: text`.
pub struct NarrowedLine {
    pub label: &'static str,
    pub text: String,
}

/// what narrowed a selection and what its windows hold, one
/// line each. `quote` renders a name from the recording or the user.
pub fn narrowed(
    selected: &SelectionSummary<'_>,
    quote: impl Fn(&str) -> String,
) -> Vec<NarrowedLine> {
    let mut lines = Vec::new();
    let mut line = |label, text| lines.push(NarrowedLine { label, text });
    if let Some(during) = &selected.during {
        let mut choice = Vec::new();
        if let Some(numbers) = &during.numbers {
            let list: Vec<String> = numbers.iter().map(ToString::to_string).collect();
            choice.push(format!("number {}", list.join(", ")));
        }
        if let Some(ns) = during.longer_ns {
            choice.push(format!("at least {}", time(ns)));
        }
        if let Some(label) = &during.label {
            choice.push(format!("labelled {}", quote(label)));
        }
        if let Some(n) = during.slowest {
            choice.push(format!("the {n} longest"));
        }
        let choice = if choice.is_empty() {
            String::new()
        } else {
            format!(": {}", choice.join(", "))
        };
        // the spans are of another recording: say which.
        let file = during
            .file
            .map(|file| if file == "-" { "stdin" } else { file });
        let of_file = file.map_or(String::new(), |file| format!(" of {}", quote(file)));
        let text = format!(
            "{} of {} of {} on {}{of_file}{choice}",
            during.chosen,
            count(during.occurrences, "occurrence"),
            quote(during.name),
            numbers(&during.tracks),
        );
        line("During", text);
        if let (Some(file), Some([there, here])) = (file, during.anchor_ns) {
            let text = format!(
                "{there} ns on the clock of {} is {here} ns on the clock of this recording",
                quote(file)
            );
            line("Anchor", text);
        }
    }
    if let Some(windows) = &selected.windows {
        let noun = held_noun(selected.kind);
        // the verb follows the number that the sentence is about.
        let verb =
            |n: usize, one: &'static str, many: &'static str| if n == 1 { one } else { many };
        let mut text = format!(
            "{} of {} {} {noun}",
            windows.sampled,
            count(windows.count, "window"),
            verb(windows.sampled, "holds", "hold"),
        );
        if windows.empty != 0 {
            let _ = write!(
                text,
                ", {} {} none",
                windows.empty,
                verb(windows.empty, "holds", "hold")
            );
        }
        if windows.unrecorded != 0 {
            let _ = write!(
                text,
                ", {} {} before the first or after the last of the {noun}",
                windows.unrecorded,
                verb(windows.unrecorded, "lies", "lie")
            );
        }
        if windows.outside != 0 {
            let _ = write!(
                text,
                ", {} more {} outside the range",
                windows.outside,
                verb(windows.outside, "lies", "lie")
            );
        }
        // only a weight in time compares with the clock.
        if selected.kind == Kind::Points && selected.unit == Unit::Time {
            let _ = write!(
                text,
                "; the samples weigh {} of the windows' time",
                share(windows.weight, windows.time_ns)
            );
        }
        line("Coverage", text);
    }
    lines
}

/// the answer of a command, after the head.
/// `min_millionths` is the share below which a tree leaves rows out.
pub fn answer(
    out: &mut String,
    answer: &Answer<'_>,
    selected: &SelectionSummary<'_>,
    min_millionths: u32,
) {
    match answer {
        Answer::Functions(list) => functions(out, list, selected),
        Answer::Groups(list) => groups(out, list, selected),
        Answer::Tree(shown) => tree(out, shown, selected, min_millionths),
        Answer::Callers(list) => callers(out, list, selected, min_millionths),
        Answer::Stacks(list) => stacks(out, list, selected),
        Answer::Occurrences(list) => occurrences(out, list, selected),
    }
}

/// The names of the spans of a recording, one row for each.
pub fn span_names(out: &mut String, list: &SpanNames<'_>) {
    if list.total == 0 {
        out.push_str("\nThe recording holds no spans: nothing in it says when a named thing began and ended.\n");
        return;
    }
    let _ = writeln!(
        out,
        "\nSpans by time ({} of {})",
        list.names.len(),
        list.total
    );
    let mut table = Table::new(
        &[true; 5],
        &[
            "occurrences",
            "time",
            "shortest",
            "longest",
            "tracks",
            "name",
        ],
    );
    for row in &list.names {
        let tracks: Vec<String> = row.tracks.iter().map(ToString::to_string).collect();
        table.row(vec![
            row.occurrences.to_string(),
            time(row.time_ns),
            time(row.shortest_ns),
            time(row.longest_ns),
            tracks.join(","),
            sanitize(row.name),
        ]);
    }
    table.render(out);
}

/// Recorded instant points, with exact relative nanoseconds rather than
/// rounded elapsed cost. Display the exact original clock origin too.
pub fn mark_rows(out: &mut String, list: &MarkRows<'_>, origin_ns: &str) {
    let _ = writeln!(
        out,
        "\nMarks by time ({} of {}, range {}..{} ns; no elapsed weight)",
        list.rows.len(),
        list.total,
        list.range_ns[0],
        list.range_ns[1]
    );
    let _ = writeln!(out, "Original clock origin: {origin_ns} ns");
    if let Some(task) = &list.go_task {
        let _ = writeln!(out, "Go task filter: {task}");
    }
    if list.rows.is_empty() {
        return;
    }
    let tasks = list.rows.iter().any(|row| row.go_task_id.is_some());
    let mut table = if tasks {
        Table::new(
            &[true, true, true, false],
            &["at ns", "track", "Go task", "in", "name"],
        )
    } else {
        Table::new(&[true, true, false], &["at ns", "track", "in", "name"])
    };
    for row in &list.rows {
        let mut cells = Vec::with_capacity(if tasks { 5 } else { 4 });
        cells.extend([row.at_ns.to_string(), row.track.to_string()]);
        if tasks {
            cells.push(
                row.go_task_id
                    .map_or_else(|| "-".to_owned(), |id| id.to_string()),
            );
        }
        cells.extend([sanitize(row.module), sanitize(row.name)]);
        table.row(cells);
    }
    table.render(out);
}

/// The chosen occurrences of a span, one row for each, with what the
/// selected tracks hold of it. A short one shows here that it caught
/// one sample or none.
pub fn occurrences(out: &mut String, list: &SpanRows, selected: &SelectionSummary<'_>) {
    let _ = writeln!(
        out,
        "\nOccurrences in order of start ({} of {})",
        list.rows.len(),
        list.total
    );
    let noun = held_noun(selected.kind);
    let mut table = Table::new(
        &[true; 6],
        &["#", "track", "start", "length", noun, "weight", "label"],
    );
    for row in &list.rows {
        let [start, end] = row.range_ns;
        table.row(vec![
            row.number.to_string(),
            row.track.to_string(),
            time(start),
            time(end - start),
            row.samples.to_string(),
            weight(selected.unit, row.weight),
            row.label.as_deref().map(sanitize).unwrap_or_default(),
        ]);
    }
    table.render(out);
}

/// The selection line and the lines under it: what narrowed it, the
/// filter, the tracks that measure the same, and the warning that
/// sampled time is not a measured duration.
pub fn selection(out: &mut String, selected: &SelectionSummary<'_>) {
    let _ = write!(out, "Selection: {}", numbers(&selected.tracks));
    if selected.explicit {
        let [start, end] = selected.range;
        let _ = write!(out, " from {} to {}", time(start), time(end));
    }
    // a narrowed selection names its windows in place of `all of it`.
    match &selected.windows {
        Some(windows) => {
            let _ = write!(
                out,
                ", {} ({})",
                count(windows.count, "window"),
                time(windows.time_ns)
            );
        }
        None if selected.explicit => {}
        None => out.push_str(", all of it"),
    }
    let noun = record_noun(selected.kind);
    let _ = write!(out, ": {}", count(selected.samples, noun));
    if selected.marks != 0 {
        let _ = write!(out, ", {}", count(selected.marks, "mark"));
    }
    let total = weight(selected.unit, selected.weight);
    let _ = match selected.unit {
        Unit::Time | Unit::Bytes => writeln!(out, ", {total}"),
        Unit::Samples | Unit::Count => writeln!(out, ", weight {total}"),
    };
    for line in narrowed(selected, |name| format!("\"{}\"", sanitize(name))) {
        let _ = writeln!(out, "{}: {}", line.label, line.text);
    }
    if let Some(filter) = &selected.filter {
        let mut parts = Vec::new();
        if let Some(text) = filter.focus {
            parts.push(format!("focus \"{}\"", sanitize(text)));
        }
        if let Some(text) = filter.ignore {
            parts.push(format!("ignore \"{}\"", sanitize(text)));
        }
        let _ = writeln!(
            out,
            "Filter: {}: {} of {}, {} of the weight",
            parts.join(", "),
            selected.samples,
            count(filter.samples, noun),
            share(selected.weight, filter.weight)
        );
    }
    if let Some(text) = skipped(selected, |text| format!("\"{}\"", sanitize(text))) {
        let _ = writeln!(out, "Skip: {text}");
    }
    for line in caveats(selected) {
        let _ = writeln!(out, "{line}");
    }
}

/// The frames that were left out of the stacks, and the own cost they
/// had, which other functions have now. `quote` renders the text of the user.
pub fn skipped(selected: &SelectionSummary<'_>, quote: impl Fn(&str) -> String) -> Option<String> {
    let skipped = selected.skip.as_ref()?;
    let frames: Vec<String> = skipped
        .frames
        .iter()
        .map(|skip| match skip {
            Skip::Module(text) => format!("module {}", quote(text)),
            Skip::Function(text) => format!("function {}", quote(text)),
        })
        .collect();
    Some(format!(
        "{}: {} left out of the stacks; their own cost was {} of the weight",
        frames.join(", "),
        count(skipped.functions, "function"),
        share(skipped.weight, selected.weight)
    ))
}

/// What a reader has to know before the numbers of a selection, one
/// sentence each. Every form that a person reads prints them.
pub fn caveats(selected: &SelectionSummary<'_>) -> Vec<String> {
    let mut lines = Vec::new();
    if selected.during.as_ref().is_some_and(|d| d.other_thread) {
        lines.push(format!(
            "No timed stacks here are known to be of a thread with these spans. The default, {}, \
             is of another thread.",
            numbers(&selected.tracks)
        ));
    }
    if selected.default && !selected.compatible.is_empty() {
        let more = selected.compatible.len();
        lines.push(format!(
            "{} measure{} the same: --track all",
            count(more, "more track"),
            if more == 1 { "s" } else { "" }
        ));
    }
    if selected.kind == Kind::Points && selected.unit == Unit::Time {
        lines
            .push("Time is the statistical weight of samples, not a measured duration.".to_owned());
    }
    lines
}

/// The function table of `summary` and `top`. The heading names the
/// order and says how many rows of how many are shown.
pub fn functions(out: &mut String, list: &Functions<'_>, selected: &SelectionSummary<'_>) {
    if selected.weight == 0 {
        out.push_str("\nThe selection holds no samples.\n");
        return;
    }
    let order = match list.sort {
        Sort::Own => "own cost",
        Sort::Total => "total cost",
        Sort::Name => "name",
    };
    let _ = match list.matching {
        None => writeln!(
            out,
            "\nFunctions by {order} ({} of {})",
            list.rows.len(),
            list.count
        ),
        Some(matching) => writeln!(
            out,
            "\nFunctions named \"{}\" by {order} ({} of {}; own cost of all {}, {})",
            sanitize(matching.name_contains),
            list.rows.len(),
            list.count,
            weight(selected.unit, matching.own),
            share(matching.own, selected.weight)
        ),
    };
    if list.matching.is_some() && list.count == 0 {
        out.push_str("No function in the selection matches.\n");
        return;
    }
    let mut table = Table::new(&[true; 4], &["own", "own%", "total", "total%", "function"]);
    for (row, place) in list.rows.iter().zip(places(list)) {
        table.row(vec![
            weight(selected.unit, row.own),
            share(row.own, selected.weight),
            weight(selected.unit, row.total),
            share(row.total, selected.weight),
            located(&row.function, place),
        ]);
    }
    table.render(out);
}

/// The table of `top --by`: one row per module or per file in place of
/// one per function.
pub fn groups(out: &mut String, list: &Groups<'_>, selected: &SelectionSummary<'_>) {
    if selected.weight == 0 {
        out.push_str("\nThe selection holds no samples.\n");
        return;
    }
    let (plural, column) = match list.by {
        GroupBy::Module => ("Modules", "module"),
        GroupBy::File => ("Files", "file"),
        GroupBy::Line => ("Source lines", "file:line"),
        GroupBy::ObservedLine => ("Observed source lines", "file:line"),
        GroupBy::Origin => ("Name origins", "origin"),
        GroupBy::Inline => ("Recorded inline evidence", "inline"),
    };
    let order = match list.sort {
        Sort::Own => "own cost",
        Sort::Total => "total cost",
        Sort::Name => "name",
    };
    let _ = writeln!(
        out,
        "\n{plural} by {order} ({} of {})",
        list.rows.len(),
        list.count
    );
    let headers = ["own", "own%", "total", "total%", "functions", column];
    let mut table = Table::new(&[true; 5], &headers);
    for row in &list.rows {
        table.row(vec![
            weight(selected.unit, row.own),
            share(row.own, selected.weight),
            weight(selected.unit, row.total),
            share(row.total, selected.weight),
            row.functions.to_string(),
            match row.line {
                Some(0) if row.name.is_empty() => group_label(row.name),
                Some(0) => format!("{}:?", group_label(row.name)),
                Some(line) => format!("{}:{line}", group_label(row.name)),
                None => group_label(row.name),
            },
        ]);
    }
    table.render(out);
    if list.by == GroupBy::Origin {
        out.push_str("Name origin describes the retained label, not verified code identity. Named may include generated labels; inclusive totals can overlap.\n");
    }
    if let Some(evidence) = list.inline_evidence {
        let _ = writeln!(
            out,
            "Own inline evidence: {} recorded inline, {} unknown. Stacks containing recorded inline: {}; stacks containing unknown: {}{}.",
            weight(selected.unit, evidence.leaf_recorded_inline),
            weight(selected.unit, evidence.leaf_unknown),
            weight(selected.unit, evidence.stack_with_recorded_inline),
            weight(selected.unit, evidence.stack_with_unknown),
            match evidence.skipped {
                0 => String::new(),
                skipped => format!("; skipped: {}", weight(selected.unit, skipped)),
            },
        );
        out.push_str("Unknown means no positive inline evidence, not a confirmed non-inlined call. Inclusive totals can overlap; these are weights, not call counts.\n");
        moved(out, evidence.moved, list.by, selected);
    }
    if let Some(evidence) = list.source_line_evidence {
        let _ = writeln!(
            out,
            "Own source-line evidence: {} observed, {} symbol metadata, {} unknown{}",
            weight(selected.unit, evidence.observed),
            weight(selected.unit, evidence.symbol),
            weight(selected.unit, evidence.unknown),
            match evidence.skipped {
                0 => String::new(),
                skipped => format!(", {} skipped", weight(selected.unit, skipped)),
            },
        );
        moved(out, evidence.moved, list.by, selected);
        if list.by == GroupBy::ObservedLine {
            out.push_str(
                "The unknown group combines symbol metadata and missing source-line evidence.\n",
            );
        }
        if evidence.observed == 0 && evidence.symbol == 0 && evidence.unknown > 0 {
            out.push_str(
                "No own cost has a source line. A program needs line information when it is \
                 recorded; on macOS, run dsymutil on it first.\n",
            );
        }
    }
}

/// What the evidence of a grouping is about where `--skip` moved own
/// cost to a caller.
fn moved_to(by: GroupBy) -> &'static str {
    match by {
        GroupBy::Inline => {
            "It counts with the inline evidence of the caller, if any, not with that of the innermost frame recorded."
        }
        _ => {
            "It counts with the line evidence of the caller, if any, not with that of the innermost frame recorded."
        }
    }
}

fn moved(out: &mut String, own: u64, by: GroupBy, selected: &SelectionSummary<'_>) {
    if own != 0 {
        let _ = writeln!(
            out,
            "Moved by --skip: {} ({}) of this own cost. {}",
            weight(selected.unit, own),
            share(own, selected.weight),
            moved_to(by)
        );
    }
}

/// The cells of a row that only says what was left out. It is said
/// only when it adds up to something `--min` would have shown.
fn omitted(
    unit: Unit,
    depth: usize,
    left: Omitted,
    min_weight: u64,
    columns: usize,
) -> Option<Vec<String>> {
    (left.count != 0 && left.weight >= min_weight).then(|| {
        let mut cells = vec![String::new(); columns];
        cells.push(format!(
            "{}({} more, {})",
            "  ".repeat(depth),
            left.count,
            weight(unit, left.weight)
        ));
        cells
    })
}

fn or_dash(unit: Unit, value: u64) -> String {
    if value == 0 {
        "-".to_owned()
    } else {
        weight(unit, value)
    }
}

/// The share that `--min` stands for, as it was typed.
fn min(millionths: u32) -> String {
    let text = format!("{}.{:04}", millionths / 10_000, millionths % 10_000);
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// A printed row whose subtree is still open.
struct Open {
    depth: usize,
    weight: u64,
    indent: usize,
    omitted: Omitted,
}

/// Print rows in depth-first order, each followed, once its subtree is
/// done, by the line that says what was left out under it. A level
/// indents by two spaces, but a row with all the weight of the row above
/// it, which has no other row under it, stays at its indent behind a `>`:
/// a chain of single calls would push what it leads to out of sight.
fn nested<R>(
    table: &mut Table,
    rows: &[R],
    top: Omitted,
    shift: usize,
    row: impl Fn(&R) -> (usize, u64, Omitted, Vec<String>),
    left: impl Fn(usize, Omitted) -> Option<Vec<String>>,
) {
    let mut open: Vec<Open> = Vec::new();
    let close = |table: &mut Table, open: &mut Vec<Open>, down_to: usize| {
        while let Some(done) = open.pop_if(|row| row.depth >= down_to) {
            if let Some(cells) = left(done.indent + 1, done.omitted) {
                table.row(cells);
            }
        }
    };
    for item in rows {
        let (depth, weight, omitted, mut cells) = row(item);
        close(table, &mut open, depth);
        let (indent, mark) = match open.last() {
            Some(caller) if caller.weight == weight => (caller.indent, "> "),
            Some(caller) => (caller.indent + 1, ""),
            None => (shift, ""),
        };
        let name = cells.last_mut().expect("a row names its function");
        name.insert_str(0, &format!("{}{mark}", "  ".repeat(indent)));
        table.row(cells);
        open.push(Open {
            depth,
            weight,
            indent,
            omitted,
        });
    }
    close(table, &mut open, 0);
    if let Some(cells) = left(shift, top) {
        table.row(cells);
    }
}

/// The call tree, depth first and the heaviest child first.
pub fn tree(out: &mut String, tree: &Tree<'_>, selected: &SelectionSummary<'_>, millionths: u32) {
    if selected.weight == 0 {
        out.push_str("\nThe selection holds no samples.\n");
        return;
    }
    let unit = selected.unit;
    let _ = writeln!(
        out,
        "\nCall tree ({} of {}, down to {}% of the selection)",
        tree.rows.len(),
        count(tree.count, "path"),
        min(millionths)
    );
    let mut table = Table::new(&[true; 3], &["total", "total%", "own", "function"]);
    table.row(vec![
        weight(unit, selected.weight),
        share(selected.weight, selected.weight),
        "-".to_owned(),
        "(all)".to_owned(),
    ]);
    nested(
        &mut table,
        &tree.rows,
        tree.omitted,
        1,
        |row| {
            let cells = vec![
                weight(unit, row.total),
                share(row.total, selected.weight),
                or_dash(unit, row.own),
                function(&row.function),
            ];
            (row.depth, row.total, row.omitted, cells)
        },
        |depth, left| omitted(unit, depth, left, tree.min_weight, 3),
    );
    table.render(out);
}

/// Each starting function and, under it, the chains of its callers,
/// the nearest caller first.
pub fn callers(
    out: &mut String,
    list: &CallerRows<'_>,
    selected: &SelectionSummary<'_>,
    millionths: u32,
) {
    if selected.weight == 0 {
        out.push_str("\nThe selection holds no samples.\n");
        return;
    }
    let unit = selected.unit;
    let heading = if list.cost == DiffCost::Total {
        "Callers (bottom-up total, down to"
    } else {
        "Callers (bottom-up, down to"
    };
    let _ = writeln!(out, "\n{heading} {}% of the selection)", min(millionths));
    if list.rows.is_empty() && list.omitted.count == 0 {
        let _ = match list.without_own_cost {
            0 => writeln!(out, "No function in the selection matches."),
            n => writeln!(
                out,
                "No function with a cost of its own matches. {} with inclusive cost only: \
                 use --cost total.",
                count(n, "matching function")
            ),
        };
        return;
    }
    // a table of only headings would look like an answer of nothing.
    if list.rows.is_empty() {
        // starting functions overlap in total mode: their sum says little.
        let sum = match (list.cost, u64::try_from(list.omitted.weight)) {
            (DiffCost::Own, Ok(sum)) => format!(" ({})", weight(unit, sum)),
            _ => String::new(),
        };
        let _ = writeln!(
            out,
            "{}{sum} below this share: use --min 0.",
            count(list.omitted.count, "matching function")
        );
        return;
    }
    let columns = match list.cost {
        DiffCost::Own => ["own", "own%", "function"],
        DiffCost::Total => ["total", "total%", "function"],
    };
    let mut table = Table::new(&[true; 2], &columns);
    let left = list.omitted;
    let narrow = u64::try_from(left.weight).ok().map(|weight| Omitted {
        count: left.count,
        weight,
    });
    nested(
        &mut table,
        &list.rows,
        narrow.unwrap_or_default(),
        0,
        |row| {
            let cells = vec![
                weight(unit, row.weight),
                share(row.weight, selected.weight),
                function(&row.function),
            ];
            (row.depth, row.weight, row.omitted, cells)
        },
        |depth, left| omitted(unit, depth, left, list.min_weight, 2),
    );
    // Only overlapping inclusive roots can need a wider sum than the
    // regular omitted renderer accepts. Preserve exact base units.
    if narrow.is_none() {
        let value = match unit {
            Unit::Time => format!("{} ns", left.weight),
            Unit::Bytes => format!("{} B", left.weight),
            Unit::Samples | Unit::Count => left.weight.to_string(),
        };
        table.row(vec![
            String::new(),
            String::new(),
            format!("({} more, {value})", left.count),
        ]);
    }
    table.render(out);
}

/// The call paths with the largest own cost: each leaf with its cost,
/// then its callers from the nearest outward.
pub fn stacks(out: &mut String, list: &Stacks<'_>, selected: &SelectionSummary<'_>) {
    if selected.weight == 0 {
        out.push_str("\nThe selection holds no samples.\n");
        return;
    }
    let _ = writeln!(
        out,
        "\nHeaviest stacks ({} of {}, leaf first)",
        list.rows.len(),
        list.count
    );
    let mut table = Table::new(&[true; 2], &["own", "own%", "function"]);
    for row in &list.rows {
        for (i, frame) in row.frames.iter().enumerate() {
            let (own, part) = if i == 0 {
                (
                    weight(selected.unit, row.own),
                    share(row.own, selected.weight),
                )
            } else {
                (String::new(), String::new())
            };
            let indent = if i == 0 { "" } else { "  " };
            table.row(vec![own, part, [indent, &function(frame)].concat()]);
        }
        if row.omitted != 0 {
            let more = format!("  ({})", count(row.omitted, "more frame"));
            table.row(vec![String::new(), String::new(), more]);
        }
    }
    table.render(out);
}

/// a share change in percentage points, from its numerator
/// over the product of the two selection weights.
pub fn points(grew: bool, size: u128, whole: u128) -> String {
    let sign = if grew { '+' } else { '-' };
    // weights near the 64-bit limit: give up digits, never the sign.
    let (size, whole) = if size.leading_zeros() < 14 {
        (size >> 14, (whole >> 14).max(1))
    } else {
        (size, whole)
    };
    let h = (size * 10_000 + whole / 2) / whole;
    match (size, h) {
        (0, _) => "0.00pp".to_owned(),
        (_, 0) => format!("{sign}<0.01pp"),
        (_, h) => format!("{sign}{}.{:02}pp", h / 100, h % 100),
    }
}

/// How the costs of two selections are written beside each other: as they
/// are, or as the mean of the occurrences of each.
pub struct Change {
    unit: Unit,
    before: u64,
    after: u64,
    each: Option<Each>,
}

impl Change {
    pub fn of(
        diff: &Diff<'_>,
        before: &SelectionSummary<'_>,
        after: &SelectionSummary<'_>,
    ) -> Self {
        Self {
            unit: after.unit,
            before: before.weight,
            after: after.weight,
            each: diff.each,
        }
    }

    /// what the weights before and after are divided by.
    fn parts(&self) -> (u64, u64) {
        let counted = |each: Each| (each.before.counted, each.after.counted);
        self.each.map_or((1, 1), counted)
    }

    fn one(&self, value: u64, parts: u64) -> String {
        match self.each {
            Some(_) => mean(self.unit, value.into(), parts.into()),
            None => weight(self.unit, value),
        }
    }

    fn mean_before(&self, value: u64) -> String {
        self.one(value, self.parts().0)
    }

    fn mean_after(&self, value: u64) -> String {
        self.one(value, self.parts().1)
    }

    fn before_with_share(&self, value: u64) -> String {
        format!(
            "{} ({})",
            self.mean_before(value),
            share(value, self.before)
        )
    }

    fn after_with_share(&self, value: u64) -> String {
        format!("{} ({})", self.mean_after(value), share(value, self.after))
    }

    /// The two cells of a row, where no cost is a dash.
    pub fn cells(&self, before: u64, after: u64) -> [String; 2] {
        let or_dash = |value, text| if value == 0 { "-".to_owned() } else { text };
        [
            or_dash(before, self.mean_before(before)),
            or_dash(after, self.mean_after(after)),
        ]
    }

    /// The change of the weight, with its sign.
    pub fn weight(&self, before: u64, after: u64) -> String {
        let (parts_b, parts_a) = self.parts();
        let ShareChange { grew, size } = share_change(before, parts_b, after, parts_a);
        if size == 0 {
            return "0".to_owned();
        }
        let size = match self.each {
            Some(_) => mean(self.unit, size, u128::from(parts_b) * u128::from(parts_a)),
            None => weight(self.unit, before.abs_diff(after)),
        };
        format!("{}{size}", if grew { '+' } else { '-' })
    }

    /// The change of the share. A selection that holds nothing has no
    /// shares: `-`.
    pub fn share(&self, before: u64, after: u64) -> String {
        if self.before == 0 || self.after == 0 {
            return "-".to_owned();
        }
        let ShareChange { grew, size } = share_change(before, self.before, after, self.after);
        points(grew, size, u128::from(self.before) * u128::from(self.after))
    }

    /// What the two selections weigh, where that is not the same.
    pub fn wholes(&self) -> Vec<String> {
        let (before, after) = (self.before, self.after);
        let Some(each) = self.each else {
            let differ = differ_in_weight(before, after).then(|| {
                format!(
                    "The selections differ in weight ({}, {}): share shows the mix, change \
                     shows the cost.",
                    weight(self.unit, before),
                    weight(self.unit, after)
                )
            });
            return differ.into_iter().collect();
        };
        let (b, a) = (each.before, each.after);
        let mut lines = vec![format!(
            "Mean weight of one occurrence: {} before (of {}), {} after (of {}), {}.",
            self.mean_before(before),
            b.counted,
            self.mean_after(after),
            a.counted,
            match self.weight(before, after).as_str() {
                "0" => "no change",
                change => change,
            }
        )];
        if (b.left_out, a.left_out) != (0, 0) {
            lines.push(format!(
                "Not counted, as they lie outside the range or the recorded samples: {} before, \
                 {} after.",
                b.left_out, a.left_out
            ));
        }
        if (b.overlapping, a.overlapping) != (0, 0) {
            lines.push(format!(
                "Start while an earlier occurrence is open: {} before, {} after. What they share \
                 is counted once.",
                b.overlapping, a.overlapping
            ));
        }
        lines
    }
}

/// what a comparison is of, after the cost and the grouping.
pub fn per_occurrence(diff: &Diff<'_>) -> &'static str {
    if diff.each.is_some() {
        " for one occurrence"
    } else {
        ""
    }
}

/// what a reader of a table of totals has to know.
pub fn totals_overlap(by: Option<GroupBy>) -> &'static str {
    match by {
        None => {
            "Total cost includes callees: one change shows in every function above it; rows do not add up."
        }
        Some(_) => "Total cost counts a stack once per group it visits. Rows can overlap.",
    }
}

pub fn grouping_caution(by: Option<GroupBy>) -> Option<&'static str> {
    match by {
        Some(GroupBy::Origin) => {
            Some("Name origin changes can reflect symbolization, not changes in executed code.")
        }
        Some(GroupBy::ObservedLine) => Some(
            "Compare only independently established matching source coordinates. Recorded paths may be basenames; missing or symbol-derived lines are unknown, included in the selection denominator. No build or source identity is verified.",
        ),
        _ => None,
    }
}

fn diff_group_label(row: &evp_query::DiffRow<'_>) -> String {
    match row.line {
        Some(line) => format!("{}:{line}", group_label(row.name)),
        None => group_label(row.name),
    }
}

pub fn grouping(by: Option<GroupBy>) -> &'static str {
    match by {
        None => "",
        Some(GroupBy::Module) => " per module",
        Some(GroupBy::File) => " per file",
        Some(GroupBy::Line) => " per line",
        Some(GroupBy::ObservedLine) => " per observed line",
        Some(GroupBy::Origin) => " per name origin",
        Some(GroupBy::Inline) => " per inline evidence",
    }
}

fn group_label(name: &str) -> String {
    match name {
        "" => "(unknown)".to_owned(),
        _ if name == "(unknown)" || name.starts_with('"') => format!("{:?}", sanitize(name)),
        _ => sanitize(name),
    }
}

/// Whether a comparison has to warn that share and weight tell
/// different things: the two selections differ in weight by more than
/// a tenth of the larger. A selection that holds nothing has no shares
/// to warn about.
fn differ_in_weight(before: u64, after: u64) -> bool {
    before != 0 && after != 0 && before.abs_diff(after) > before.max(after) / 10
}

pub fn group_noun(by: GroupBy) -> &'static str {
    match by {
        GroupBy::Module => "module",
        GroupBy::File => "file",
        GroupBy::Line => "line",
        GroupBy::ObservedLine => "observed line",
        GroupBy::Origin => "name origin",
        GroupBy::Inline => "inline evidence",
    }
}

pub fn unknown_note(diff: &Diff<'_>, change: &Change) -> Option<String> {
    let group = group_noun(diff.by?);
    let unknown = diff.unknown?;
    let (before, after) = (
        |value| change.before_with_share(value),
        |value| change.after_with_share(value),
    );
    let mut note = format!(
        "Unknown {group} at the leaf: {} before, {} after.",
        before(unknown.before.own),
        after(unknown.after.own)
    );
    if diff.cost == DiffCost::Total {
        let _ = write!(
            note,
            " Anywhere on the stack: {} before, {} after.",
            before(unknown.before.total),
            after(unknown.after.total)
        );
    }
    Some(note)
}

/// The own cost of both sides that `--skip` moved to a caller.
pub fn moved_note(diff: &Diff<'_>, change: &Change) -> Option<String> {
    let moved = diff.moved?;
    Some(format!(
        "Moved by --skip: {} before, {} after. {}",
        change.before_with_share(moved.before),
        change.after_with_share(moved.after),
        moved_to(diff.by?)
    ))
}

/// What a comparison cannot know about locations without a function
/// name, one note for each kind, in the order they are printed.
pub fn address_notes(diff: &Diff<'_>) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(n) = diff.raw_addresses {
        let locations = match n.get() {
            1 => "1 location is an absolute address".to_owned(),
            n => format!("{n} locations are absolute addresses"),
        };
        notes.push(format!(
            "{locations}. Relocation can split one location into new and gone rows. \
             Reusing an address can hide a change."
        ));
    }
    if let Some(n) = diff.other_builds {
        let locations = match n.get() {
            1 => "1 location is an offset in a build".to_owned(),
            n => format!("{n} locations are offsets in a build"),
        };
        notes.push(format!(
            "{locations} that the other recording does not hold. Nothing there matches \
             them: new and gone say that the build changed, not that the code did."
        ));
    }
    notes
}

/// A warning about whole-recording metadata, not an attribution of samples.
pub fn recorded_identity_note(diff: &Diff<'_>) -> Option<String> {
    let context = diff.recorded_identity_context.as_ref()?;
    let Some(shared) = &context.shared_basenames else {
        return Some(
            "Recorded identity comparison unavailable: at least one catalog is incomplete."
                .to_owned(),
        );
    };
    let count = shared.different_reported_identity.len();
    if count == 0 {
        return None;
    }
    let kind = match context.source {
        RecordedIdentitySource::PprofBuildId => "pprof build IDs",
        RecordedIdentitySource::InstrumentsUuidArchitecture => "Mach-O UUID/architecture labels",
        RecordedIdentitySource::SampleMachOUuid => "sample report Mach-O UUIDs",
    };
    let basenames = if count == 1 { "basename" } else { "basenames" };
    Some(format!(
        "Recorded {kind} differ for {count} shared {basenames}. This is whole-recording metadata; name matches are not proof of identical code."
    ))
}

/// A logical comparison key can intentionally combine multiple named symbols.
pub fn coalesced_names_note(diff: &Diff<'_>) -> Option<String> {
    let context = diff.coalesced_named_groups?;
    Some(format!(
        "Named comparison keys combining distinct model symbols: {} before, {} after. Cost may shift within a group without changing its sum; inspect individual top rows or compare --by file.",
        context.before, context.after,
    ))
}

pub fn coalesced_symbols_suffix(row: &evp_query::DiffRow<'_>) -> &'static str {
    match row.coalesced_symbols {
        Some(evidence) if evidence.before && evidence.after => {
            " (multiple symbols before and after)"
        }
        Some(evidence) if evidence.before => " (multiple symbols before)",
        Some(_) => " (multiple symbols after)",
        None => "",
    }
}

/// The requested sampling cadence is capture metadata, not measured time.
pub fn sample_period_note(diff: &Diff<'_>) -> Option<String> {
    let context = diff.sample_period_mismatch?;
    Some(format!(
        "Declared sample intervals differ ({} ms before, {} ms after). Observation counts can reflect different sampling density, not CPU time; waiting threads are included.",
        context.before_ns / 1_000_000,
        context.after_ns / 1_000_000,
    ))
}

/// Human-only context: JSON already carries both recording headers.
#[cold]
#[inline(never)]
pub fn append_pprof_period_note(
    out: &mut String,
    before: &evp_model::PprofMetadata,
    after: &evp_model::PprofMetadata,
) {
    let (Some(before_period), Some(after_period), Some(period_type), Some(period_unit)) = (
        before.period,
        after.period,
        before.period_type.as_deref(),
        before.period_unit.as_deref(),
    ) else {
        return;
    };
    // Retained names may contain replacement characters from invalid UTF-8.
    // Do not infer equal raw names in that case, or normalize unlike units.
    if before_period == after_period
        || period_type.is_empty()
        || period_unit.is_empty()
        || period_type.contains(char::REPLACEMENT_CHARACTER)
        || period_unit.contains(char::REPLACEMENT_CHARACTER)
        || Some(period_type) != after.period_type.as_deref()
        || Some(period_unit) != after.period_unit.as_deref()
    {
        return;
    }
    // Only exact integers, not arbitrary recorder labels, enter human output.
    let _ = writeln!(
        out,
        "\nRecorded pprof sampling periods differ ({before_period} before, {after_period} after in the same recorded type and unit). Sampling density or uncertainty may differ; selected weights are unchanged."
    );
}

/// The table of what changed between two selections, in own or in
/// total cost. A line before it warns when the selections differ in
/// weight by more than a tenth of the larger: share and weight then
/// tell different things.
pub fn diff(
    out: &mut String,
    diff: &Diff<'_>,
    before: &SelectionSummary<'_>,
    after: &SelectionSummary<'_>,
) {
    let change = Change::of(diff, before, after);
    for line in change.wholes() {
        let _ = writeln!(out, "\n{line}");
    }
    let measure = match diff.sort {
        DiffSort::Share => "share",
        DiffSort::Weight => "weight",
    };
    if let Some(note) = unknown_note(diff, &change) {
        let _ = writeln!(out, "\n{note}");
    }
    if let Some(note) = moved_note(diff, &change) {
        let _ = writeln!(out, "\n{note}");
    }
    for note in address_notes(diff) {
        let _ = writeln!(out, "\n{note}");
    }
    if let Some(note) = recorded_identity_note(diff) {
        let _ = writeln!(out, "\n{note}");
    }
    if let Some(note) = sample_period_note(diff) {
        let _ = writeln!(out, "\n{note}");
    }
    if let Some(note) = coalesced_names_note(diff) {
        let _ = writeln!(out, "\n{note}");
    }
    if let Some(note) = grouping_caution(diff.by) {
        let _ = writeln!(out, "\n{note}");
    }
    if diff.cost == DiffCost::Total {
        let _ = writeln!(out, "\n{}", totals_overlap(diff.by));
    }
    let _ = writeln!(
        out,
        "\nChange in {} cost{}{}, by {measure} ({} of {} changed; {} unchanged)",
        diff.cost.name(),
        grouping(diff.by),
        per_occurrence(diff),
        diff.rows.len(),
        diff.changed,
        diff.unchanged
    );
    if diff.rows.is_empty() {
        return;
    }
    let mut table = Table::new(
        &[true; 4],
        &[
            "before",
            "after",
            "change",
            "share",
            diff.by.map_or("function", group_noun),
        ],
    );
    for row in &diff.rows {
        let (b, a) = (diff.cost.of(row.before), diff.cost.of(row.after));
        let mut name = if diff.by.is_some() {
            diff_group_label(row)
        } else if row.module.is_empty() {
            sanitize(row.name)
        } else {
            format!("{}  {}", sanitize(row.name), sanitize(row.module))
        };
        if row.origin == SymbolOrigin::Absolute {
            name.push_str("  (absolute)");
        }
        name.push_str(coalesced_symbols_suffix(row));
        match row.status {
            Status::New => name.push_str("  (new)"),
            Status::Gone => name.push_str("  (gone)"),
            Status::Changed => {}
        }
        let [before, after] = change.cells(b, a);
        table.row(vec![
            before,
            after,
            change.weight(b, a),
            change.share(b, a),
            name,
        ]);
    }
    table.render(out);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_function_says_where_it_lives() {
        let at = |module, file, line| {
            place(
                &Function {
                    name: "f",
                    module,
                    file,
                    line,
                    source_line_origin: None,
                    recorded_inlined: false,
                    origin: evp_model::SymbolOrigin::Named,
                },
                0,
            )
        };
        assert_eq!(at("libc.so.6", "", 3).as_deref(), Some("libc.so.6"));
        assert_eq!(at("ui", "src/core.rs", 3).as_deref(), Some("ui core.rs:3"));
        assert_eq!(at("ui", r"src\cache.rs", 0).as_deref(), Some("ui cache.rs"));
        assert_eq!(at("ui", "/", 3).as_deref(), Some("ui"));
        assert_eq!(
            at("", "file:///work/app.js", 16).as_deref(),
            Some("app.js:16")
        );
        assert_eq!(at("", "src/ui.rs", 0).as_deref(), Some("ui.rs"));
        assert_eq!(at("", "node:fs", 7).as_deref(), Some("node:fs:7"));
        assert_eq!(at("", "dir/", 1).as_deref(), Some("dir:1"));
        assert_eq!(at("", "", 9), None);
    }

    #[test]
    fn names_keep_every_character_that_is_safe_to_print() {
        for c in (0..=0x2100).filter_map(char::from_u32) {
            let shown = if unsafe_to_print(c) { REPLACEMENT } else { c };
            assert_eq!(sanitize(&format!("a{c}b")), format!("a{shown}b"), "{c:?}");
        }
    }

    #[test]
    fn a_table_pads_by_characters_and_ends_no_line_in_spaces() {
        let mut table = Table::new(&[true, false], &["own", "name", "place"]);
        table.row(vec!["1".into(), "é".into(), String::new()]);
        table.row(vec![String::new(), String::new(), String::new()]);
        let mut out = "before  \n".to_owned();
        table.render(&mut out);
        assert_eq!(out, "before  \n  own  name  place\n    1  é\n\n");
    }

    #[test]
    fn only_colliding_rows_show_their_shortest_distinguishing_suffix() {
        let row = |file, line| evp_query::FunctionRow {
            function: Function {
                name: "push",
                module: "ui",
                file,
                line,
                source_line_origin: None,
                recorded_inlined: false,
                origin: evp_model::SymbolOrigin::Named,
            },
            own: 1,
            total: 1,
        };
        let mut list = Functions {
            count: 5,
            sort: Sort::Own,
            matching: None,
            rows: vec![
                row("/checkout/a/src/mod.rs", 0),
                row("src/mod.rs", 7),
                row("/checkout/cache.rs", 0),
            ],
        };
        assert_eq!(places(&list).next().unwrap().as_deref(), Some("ui mod.rs"));
        list.rows.push(row(r"C:\checkout\b\src\mod.rs", 0));
        list.rows.push(row("/checkout/c/mod.rs", 0));
        assert_eq!(
            places(&list).flatten().collect::<Vec<_>>(),
            [
                "ui a/src/mod.rs",
                "ui mod.rs:7",
                "ui cache.rs",
                "ui b/src/mod.rs",
                "ui c/mod.rs"
            ]
        );

        list.rows = vec![row("mod.rs", 0), row("a/mod.rs", 0)];
        assert_eq!(
            places(&list).flatten().collect::<Vec<_>>(),
            ["ui mod.rs", "ui a/mod.rs"]
        );
    }

    #[test]
    fn names_cannot_break_a_line_or_reorder_it() {
        assert_eq!(
            sanitize("a\tb\nc\u{1b}[31m"),
            "a\u{FFFD}b\u{FFFD}c\u{FFFD}[31m"
        );
        assert_eq!(
            sanitize("x\u{202E}y\u{2066}z\u{200F}"),
            "x\u{FFFD}y\u{FFFD}z\u{FFFD}"
        );
        assert_eq!(sanitize("函数 λ <T as U>::f"), "函数 λ <T as U>::f");
        // a line separator would start a row that the recording wrote.
        assert_eq!(
            sanitize("a\u{2028}b\u{2029}c\u{061C}d"),
            "a\u{FFFD}b\u{FFFD}c\u{FFFD}d"
        );
    }

    #[test]
    fn weights_use_the_largest_unit_with_a_whole_part() {
        for (ns, text) in [
            (0, "0 ns"),
            (999, "999 ns"),
            (1_000, "1.00 us"),
            (1_005, "1.01 us"),
            (1_004, "1.00 us"),
            (999_994, "999.99 us"),
            (999_995, "1.00 ms"),
            (1_750_000_000, "1.75 s"),
            (999_999_999, "1.00 s"),
            (3_600_000_000_000, "3600.00 s"),
            (u64::MAX, "18446744073.71 s"),
        ] {
            assert_eq!(time(ns), text, "{ns}");
        }
        for (bytes, text) in [
            (1023, "1023 B"),
            (1024, "1.00 KiB"),
            (1536, "1.50 KiB"),
            (202_702_020, "193.31 MiB"),
            (1_048_575, "1.00 MiB"),
            (5 << 30, "5.00 GiB"),
            (5 << 40, "5120.00 GiB"),
        ] {
            assert_eq!(weight(Unit::Bytes, bytes), text, "{bytes}");
        }
        assert_eq!(weight(Unit::Samples, 1_234_567), "1234567");
        assert_eq!(weight(Unit::Count, 0), "0");
    }

    #[test]
    fn a_mean_is_rounded_once_and_never_to_none() {
        for (unit, value, parts, text) in [
            (Unit::Time, 1_000_000, 3, "333.33 us"),
            (Unit::Time, 1_000, 3, "333 ns"),
            (Unit::Time, 1, 2, "1 ns"),
            (Unit::Time, 1, 3, "<1 ns"),
            (Unit::Time, 0, 3, "0 ns"),
            // 999.5 ns is 1000 ns, the next unit.
            (Unit::Time, 1_999, 2, "1.00 us"),
            // 1004.67 ns, which as 1005 ns would be 1.01 us.
            (Unit::Time, 3_014, 3, "1.00 us"),
            (
                Unit::Time,
                u128::from(u64::MAX) << 32,
                1 << 32,
                "18446744073.71 s",
            ),
            (Unit::Bytes, 4_097, 2, "2.00 KiB"),
            (Unit::Bytes, 1, 3, "<1 B"),
            // one table has both sides.
            (Unit::Samples, 7, 1, "7.00"),
            (Unit::Samples, 7, 3, "2.33"),
            (Unit::Count, 1, 201, "<0.01"),
            (Unit::Count, 0, 201, "0.00"),
        ] {
            assert_eq!(mean(unit, value, parts), text, "{value}/{parts}");
        }
    }

    #[test]
    fn a_share_is_never_rounded_to_none_or_to_all() {
        for (part, whole, text) in [
            (0, 7, "0.00%"),
            (7, 7, "100.00%"),
            (3, 7, "42.86%"),
            (1, 7, "14.29%"),
            (1, 8, "12.50%"),
            (1, 800, "0.13%"),
            (1, 20_000, "0.01%"),
            (1, 20_001, "<0.01%"),
            (1, u64::MAX, "<0.01%"),
            (19_999, 20_000, "99.99%"),
            (u64::MAX - 1, u64::MAX, "99.99%"),
            (u64::MAX, u64::MAX, "100.00%"),
            (5, 0, "-"),
            (0, 0, "-"),
        ] {
            assert_eq!(share(part, whole), text, "{part}/{whole}");
        }
    }

    #[test]
    fn diff_a_change_in_share_keeps_its_sign_at_any_size() {
        assert_eq!(points(true, 1086, 10_000), "+10.86pp");
        assert_eq!(points(false, 1, 100), "-1.00pp");
        assert_eq!(points(true, 1, 1_000_000), "+<0.01pp");
        assert_eq!(points(false, 1, 1_000_000), "-<0.01pp");
        assert_eq!(points(true, 0, 5), "0.00pp");
        let whole = u128::from(u64::MAX) * u128::from(u64::MAX);
        assert_eq!(points(false, whole, whole), "-100.00pp");
        assert_eq!(points(true, whole / 3, whole), "+33.33pp");
    }

    #[test]
    fn tables_align_and_leave_no_trailing_space() {
        let mut table = Table::new(&[true, false], &["n", "kind", "name"]);
        table.row(vec!["100".into(), "a".into(), String::new()]);
        table.row(vec!["7".into(), "long".into(), "x  y".into()]);
        let mut out = String::new();
        table.render(&mut out);
        assert_eq!(out, "    n  kind  name\n  100  a\n    7  long  x  y\n");
        assert_eq!(
            (count(1, "track"), count(0, "track"), count(2, "mark")),
            ("1 track".into(), "0 tracks".into(), "2 marks".into())
        );
        assert_eq!(
            (min(10_000), min(25_000), min(1), min(0), min(1_000_000)),
            (
                "1".into(),
                "2.5".into(),
                "0.0001".into(),
                "0".into(),
                "100".into()
            )
        );
    }
}
