//! The report: a Markdown document to paste into a pull request or an
//! issue. Like the text form it renders values of `evp_query` and
//! computes nothing itself.

use crate::text::{
    address_notes, caveats, coalesced_names_note, coalesced_symbols_suffix, count,
    differ_in_weight, group_noun, grouping, listed, moved_note, narrowed, places, points,
    record_noun, recorded_identity_note, sample_period_note, share, skipped, time, totals_overlap,
    unknown_note, weight,
};
use evp_model::{SymbolOrigin, Unit};
use evp_query::{
    Diff, DiffCost, DiffSort, Functions, GroupBy, Recording, SelectionSummary, ShareChange,
    SourceLineOrigin, Stacks, Status, share_change, unsafe_to_print,
};
use std::fmt::Write as _;

/// text from a recording as one code span that cannot start a
/// heading, a link or a table cell, break the line or reorder it.
pub fn code(text: &str) -> String {
    if text.is_empty() {
        return "(empty)".to_owned();
    }
    let mut out = String::from("`");
    for c in text.chars() {
        match c {
            '`' => out.push_str("\\x60"),
            '|' => out.push_str("\\|"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if unsafe_to_print(c) => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('`');
    out
}

fn path(recording: &Recording<'_>) -> String {
    code(if recording.path == "-" {
        "stdin"
    } else {
        recording.path
    })
}

/// One side of a report: a recording, its selection and its answers.
pub struct Part<'a> {
    pub recording: Recording<'a>,
    pub selected: SelectionSummary<'a>,
    pub functions: Functions<'a>,
    pub stacks: Stacks<'a>,
}

/// what was looked at, as list items.
fn selection(out: &mut String, label: &str, part: &Part<'_>) {
    let (recording, selected) = (&part.recording, &part.selected);
    let _ = write!(
        out,
        "- {label}{}, {}, {}, {}",
        path(recording),
        recording.format,
        count(recording.tracks.len(), "track"),
        count(recording.functions, "function")
    );
    if recording.duration_ns != 0 {
        let _ = write!(out, ", {} recorded", time(recording.duration_ns));
    }
    out.push('\n');
    if let Some(filter) = recording
        .pprof
        .as_ref()
        .and_then(|p| p.label_filter.as_ref())
    {
        let _ = writeln!(
            out,
            "  - pprof input label{} {}={} ({} matched, {} discarded, {} unresolved)",
            filter.type_suffix(),
            code(filter.key),
            code(filter.value),
            filter.matched,
            filter.discarded,
            filter.unresolved
        );
    }
    let listed = listed(recording, &selected.tracks);
    for &number in &listed {
        let track = &recording.tracks[number - 1];
        let _ = writeln!(
            out,
            "  - track {number} {} ({}, {})",
            code(track.name),
            track.kind,
            track.unit
        );
    }
    let more = selected.tracks.len() - listed.len();
    if more != 0 {
        let _ = writeln!(out, "  - and {}", count(more, "more track"));
    }
    let noun = record_noun(selected.kind);
    let mut range = if selected.explicit {
        let [start, end] = selected.range;
        format!("from {} to {}", time(start), time(end))
    } else if selected.windows.is_some() {
        String::new()
    } else {
        "all of it".to_owned()
    };
    // a narrowed selection names its windows in place of `all of it`,
    // as the text form does.
    if let Some(windows) = &selected.windows {
        if !range.is_empty() {
            range.push_str(", ");
        }
        let _ = write!(
            range,
            "{} ({})",
            count(windows.count, "window"),
            time(windows.time_ns)
        );
    }
    let total = weight(selected.unit, selected.weight);
    let total = match selected.unit {
        Unit::Time | Unit::Bytes => total,
        Unit::Samples | Unit::Count => format!("weight {total}"),
    };
    let _ = writeln!(
        out,
        "  - {range}: {}, {total}",
        count(selected.samples, noun)
    );
    // the lines of the text form, as list items.
    for line in narrowed(selected, code) {
        let _ = writeln!(out, "  - {}: {}", line.label.to_lowercase(), line.text);
    }
    if let Some(filter) = &selected.filter {
        let mut parts = Vec::new();
        if let Some(text) = filter.focus {
            parts.push(format!("focus {}", code(text)));
        }
        if let Some(text) = filter.ignore {
            parts.push(format!("ignore {}", code(text)));
        }
        let _ = writeln!(
            out,
            "  - filter: {}: {} of {}, {} of the weight",
            parts.join(", "),
            selected.samples,
            count(filter.samples, noun),
            share(selected.weight, filter.weight)
        );
    }
    if let Some(text) = skipped(selected, code) {
        let _ = writeln!(out, "  - skip: {text}");
    }
    for line in caveats(selected) {
        let _ = writeln!(out, "  - {line}");
    }
}

/// The table of the functions with the largest own cost, and under it
/// how many of how many are shown.
fn functions(out: &mut String, part: &Part<'_>) {
    let (list, selected) = (&part.functions, &part.selected);
    if list.rows.is_empty() {
        out.push_str("No function has a cost of its own in this selection.\n");
        return;
    }
    out.push_str(
        "| # | Function | In | Own | Own share | Total | Total share |\n\
         | ---: | --- | --- | ---: | ---: | ---: | ---: |\n",
    );
    for (i, (row, place)) in list.rows.iter().zip(places(list)).enumerate() {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} |",
            i + 1,
            code(row.function.name),
            place.map_or_else(String::new, |place| code(&place)),
            weight(selected.unit, row.own),
            share(row.own, selected.weight),
            weight(selected.unit, row.total),
            share(row.total, selected.weight)
        );
    }
    let _ = writeln!(
        out,
        "\n{} of {} with a cost of their own. Total includes callees, so total shares overlap.",
        list.rows.len(),
        count(list.count, "function")
    );
}

/// The call paths with the largest own cost, each on one line from the
/// leaf outward.
fn stacks(out: &mut String, part: &Part<'_>) {
    let (list, selected) = (&part.stacks, &part.selected);
    for (i, row) in list.rows.iter().enumerate() {
        let frames: Vec<String> = row
            .frames
            .iter()
            .map(|frame| {
                let mut name = code(frame.name);
                if frame.line != 0
                    && let Some(file) = frame.file.rsplit(['/', '\\']).find(|part| !part.is_empty())
                {
                    let _ = write!(name, " {}", code(&format!("{file}:{}", frame.line)));
                    if frame.source_line_origin == Some(SourceLineOrigin::Symbol) {
                        name.push_str(" (symbol line)");
                    }
                }
                if frame.recorded_inlined {
                    name.push_str(" (recorded inline)");
                }
                name
            })
            .collect();
        let _ = write!(
            out,
            "{}. **{}** ({}) {}",
            i + 1,
            weight(selected.unit, row.own),
            share(row.own, selected.weight),
            frames.join(" <- ")
        );
        if row.omitted != 0 {
            let _ = write!(out, " <- ({})", count(row.omitted, "more frame"));
        }
        out.push('\n');
    }
    let _ = writeln!(
        out,
        "\n{} of {} with a cost of their own, leaf first.",
        list.rows.len(),
        count(list.count, "call path")
    );
}

/// the sentences a reader should not have to derive.
fn lead(out: &mut String, part: &Part<'_>) {
    let (list, selected) = (&part.functions, &part.selected);
    let Some(first) = list.rows.first() else {
        out.push_str("The selection holds no samples.\n");
        return;
    };
    let _ = writeln!(
        out,
        "{} accounts for **{}** of the own cost ({} of {}).",
        code(first.function.name),
        share(first.own, selected.weight),
        weight(selected.unit, first.own),
        weight(selected.unit, selected.weight)
    );
    let top = list.rows.len().min(5);
    if top > 1 {
        let own: u64 = list.rows[..top].iter().map(|row| row.own).sum();
        let _ = writeln!(
            out,
            "The top {top} functions account for **{}** of it.",
            share(own, selected.weight)
        );
    }
}

fn notes(out: &mut String, recording: &Recording<'_>) {
    for note in recording.notes {
        let _ = writeln!(out, "- {}: {}", path(recording), code(note));
    }
}

/// names in a report are the recording's, not ours.
const CAUTION: &str = "Names of functions, modules and tracks below come from the recording. \
                       Read them before you share this.";

/// one recording.
pub fn report(part: &Part<'_>) -> String {
    let mut out = format!("# Profile of {}\n\n", path(&part.recording));
    lead(&mut out, part);
    let _ = write!(out, "\n{CAUTION}\n\n## Selection\n\n");
    selection(&mut out, "", part);
    out.push_str("\n## Functions\n\n");
    functions(&mut out, part);
    if !part.stacks.rows.is_empty() {
        out.push_str("\n## Heaviest stacks\n\n");
        stacks(&mut out, part);
    }
    if !part.recording.notes.is_empty() {
        out.push_str("\n## Notes\n\n");
        notes(&mut out, &part.recording);
    }
    out
}

/// The change of a cost between two selections, as a weight and as
/// a share. A selection that holds nothing has no shares: `-`.
struct Change {
    unit: Unit,
    whole_before: u64,
    whole_after: u64,
}

impl Change {
    fn weight(&self, before: u64, after: u64) -> String {
        match after.cmp(&before) {
            std::cmp::Ordering::Equal => "0".to_owned(),
            std::cmp::Ordering::Greater => format!("+{}", weight(self.unit, after - before)),
            std::cmp::Ordering::Less => format!("-{}", weight(self.unit, before - after)),
        }
    }

    fn share(&self, before: u64, after: u64) -> String {
        let (whole_b, whole_a) = (self.whole_before, self.whole_after);
        if whole_b == 0 || whole_a == 0 {
            return "-".to_owned();
        }
        let ShareChange { grew, size } = share_change(before, whole_b, after, whole_a);
        points(grew, size, u128::from(whole_b) * u128::from(whole_a))
    }

    fn or_dash(&self, value: u64) -> String {
        if value == 0 {
            "-".to_owned()
        } else {
            weight(self.unit, value)
        }
    }
}

fn diff_group_name(row: &evp_query::DiffRow<'_>) -> String {
    match row.line {
        Some(line) => code(&format!("{}:{line}", row.name)),
        None => group_name(row.name),
    }
}

fn group_name(name: &str) -> String {
    if name.is_empty() {
        "(unknown)".to_owned()
    } else {
        code(name)
    }
}

/// the section with the table of changes.
fn changes(out: &mut String, diff: &Diff<'_>, change: &Change) {
    let cost = diff.cost;
    let measure = match diff.sort {
        DiffSort::Share => "share",
        DiffSort::Weight => "weight",
    };
    let _ = write!(
        out,
        "\n## Change in {} cost{}, by {measure}\n\n",
        cost.name(),
        grouping(diff.by)
    );
    // the notes come in the order of the text form.
    let (whole_b, whole_a) = (change.whole_before, change.whole_after);
    if differ_in_weight(whole_b, whole_a) {
        let _ = write!(
            out,
            "The selections differ in weight ({}, {}): share shows the mix, change shows the cost.\n\n",
            weight(change.unit, whole_b),
            weight(change.unit, whole_a)
        );
    }
    if let Some(note) = unknown_note(diff, change.unit, whole_b, whole_a) {
        let _ = write!(out, "{note}\n\n");
    }
    if let Some(note) = moved_note(diff, change.unit, whole_b, whole_a) {
        let _ = write!(out, "{note}\n\n");
    }
    for note in address_notes(diff) {
        let _ = write!(out, "{note}\n\n");
    }
    if let Some(note) = recorded_identity_note(diff) {
        let _ = write!(out, "{note}\n\n");
    }
    if let Some(note) = sample_period_note(diff) {
        let _ = write!(out, "{note}\n\n");
    }
    if let Some(note) = coalesced_names_note(diff) {
        let _ = write!(out, "{note}\n\n");
    }
    if let Some(note) = crate::text::grouping_caution(diff.by) {
        let _ = write!(out, "{note}\n\n");
    }
    if cost == DiffCost::Total {
        let _ = write!(out, "{}\n\n", totals_overlap(diff.by));
    }
    if !diff.rows.is_empty() {
        let (columns, rules) = match diff.by {
            None => ("Function | Module", "--- | ---"),
            Some(GroupBy::Module) => ("Module", "---"),
            Some(GroupBy::File) => ("File", "---"),
            Some(GroupBy::Line) => ("Line", "---"),
            Some(GroupBy::ObservedLine) => ("Observed line", "---"),
            Some(GroupBy::Origin) => ("Name origin", "---"),
            Some(GroupBy::Inline) => unreachable!("inline grouping is rejected for comparisons"),
        };
        let _ = write!(
            out,
            "| # | {columns} | Before | After | Change | Share | |\n\
             | ---: | {rules} | ---: | ---: | ---: | ---: | --- |\n"
        );
    }
    for (i, row) in diff.rows.iter().enumerate() {
        let (b, a) = (cost.of(row.before), cost.of(row.after));
        let _ = write!(out, "| {} | ", i + 1);
        if diff.by.is_some() {
            out.push_str(&diff_group_name(row));
        } else {
            out.push_str(&code(row.name));
            out.push_str(coalesced_symbols_suffix(row));
            if row.origin == SymbolOrigin::Absolute {
                out.push_str(" (absolute)");
            }
            out.push_str(" | ");
            if !row.module.is_empty() {
                out.push_str(&code(row.module));
            }
        }
        let _ = writeln!(
            out,
            " | {} | {} | {} | {} | {} |",
            change.or_dash(b),
            change.or_dash(a),
            change.weight(b, a),
            change.share(b, a),
            match row.status {
                Status::New => "new",
                Status::Gone => "gone",
                Status::Changed => "",
            }
        );
    }
    let _ = writeln!(
        out,
        "{}{} of {} changed; {} unchanged.",
        if diff.rows.is_empty() { "" } else { "\n" },
        diff.rows.len(),
        diff.changed,
        diff.unchanged
    );
}

/// two recordings and what changed.
pub fn comparison(before: &Part<'_>, after: &Part<'_>, diff: &Diff<'_>) -> String {
    let mut out = format!(
        "# Profile of {} against {}\n\n",
        path(&after.recording),
        path(&before.recording)
    );
    let change = Change {
        unit: after.selected.unit,
        whole_before: before.selected.weight,
        whole_after: after.selected.weight,
    };
    let cost = diff.cost;
    if let Some(row) = diff.rows.first() {
        let (b, a) = (cost.of(row.before), cost.of(row.after));
        // the first row is the largest in the measure of the order,
        // and that measure is the number the sentence leads with.
        let (measure, first, second) = match diff.sort {
            DiffSort::Share => ("share", change.share(b, a), change.weight(b, a)),
            DiffSort::Weight => ("weight", change.weight(b, a), change.share(b, a)),
        };
        // a selection that holds nothing has no share to put in brackets.
        let second = if second == "-" {
            String::new()
        } else {
            format!(" ({second})")
        };
        if diff.by.is_some() {
            let _ = writeln!(
                out,
                "The largest change in {} cost{} by {measure} is {} with {first}{second}.",
                cost.name(),
                grouping(diff.by),
                diff_group_name(row)
            );
        } else if row.origin == SymbolOrigin::Absolute {
            let _ = writeln!(
                out,
                "The largest change in {} cost by {measure} is at absolute address {} with {first}{second}. The code at that address may differ between runs.",
                cost.name(),
                code(row.name),
            );
        } else {
            let _ = writeln!(
                out,
                "The largest change in {} cost, by {measure}, is {}{}: {first}{second}.",
                cost.name(),
                code(row.name),
                coalesced_symbols_suffix(row),
            );
        }
    } else if let Some(by) = diff.by {
        let group = group_noun(by);
        if diff.unknown.is_some() && diff.unchanged == 1 {
            let _ = writeln!(out, "No {group} names were recorded in either selection.");
        } else {
            let measure = match diff.sort {
                DiffSort::Share => "share",
                DiffSort::Weight => "weight",
            };
            let _ = writeln!(
                out,
                "No {group} group changed in {measure} of {} cost.",
                cost.name()
            );
        }
    } else {
        let measure = match diff.sort {
            DiffSort::Share => "share",
            DiffSort::Weight => "weight",
        };
        let subject = if diff.raw_addresses.is_some() {
            "function or address"
        } else {
            "function"
        };
        let _ = writeln!(
            out,
            "No {subject} changed in {measure} of {} cost.",
            cost.name()
        );
    }
    let _ = write!(out, "\n{CAUTION}\n\n## Selection\n\n");
    selection(&mut out, "before: ", before);
    selection(&mut out, "after: ", after);
    changes(&mut out, diff, &change);
    out.push_str("\n## After: functions\n\n");
    functions(&mut out, after);
    out.push_str("\n## Before: functions\n\n");
    functions(&mut out, before);
    if !before.recording.notes.is_empty() || !after.recording.notes.is_empty() {
        out.push_str("\n## Notes\n\n");
        notes(&mut out, &before.recording);
        notes(&mut out, &after.recording);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_text_is_one_inert_code_span() {
        assert_eq!(code("plain λ"), "`plain λ`");
        assert_eq!(code(""), "(empty)");
        assert_eq!(code("a`b|c\\d"), "`a\\x60b\\|c\\\\d`");
        assert_eq!(code("l1\nl2\r\tx\u{1b}"), "`l1\\nl2\\r\\tx\\u{1b}`");
        assert_eq!(
            code("\u{202E}evil\u{2066}\u{2028}"),
            "`\\u{202e}evil\\u{2066}\\u{2028}`"
        );
        assert_eq!(code("# [link](x) <b>"), "`# [link](x) <b>`");
    }
}
