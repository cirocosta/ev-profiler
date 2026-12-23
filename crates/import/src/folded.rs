//! Folded stacks: one call path and a weight per line. The frames of a
//! path run root first, with a `;` between them.

use crate::demangle::demangle;
use crate::error::{AtLine, Flaw};
use crate::text::{count, lines};
use evp_model::{Builder, Kind, Limits, PathId, Profile, SymbolRef, TrackSpec, Unit};

pub(crate) const FORMAT: &str = "folded";

/// the first line that carries a stack has a `;`.
pub(crate) fn looks_like(text: &str) -> bool {
    text.lines()
        .map(str::trim_start)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .is_some_and(|line| line.contains(';'))
}

/// Whether the first line of `text` is a line of this format and
/// nothing else: frames with a `;` between them, then whitespace and a
/// weight in digits. It tells a stack whose outermost frame is
/// `[kernel]`, `<main>` or `{closure}` from the array, the document or
/// the object that such a line starts like.
pub(crate) fn starts_with_a_stack(text: &str) -> bool {
    let line = text.lines().next().unwrap_or_default().trim_end();
    // from the end, and no further than the weight: the first line of
    // a document can be all of it.
    let stack = line.trim_end_matches(|c: char| c.is_ascii_digit());
    stack.len() < line.len() && stack.ends_with(char::is_whitespace) && stack.contains(';')
}

pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    let mut builder = Builder::with_limits(FORMAT, limits);
    // the format does not say what the weight measures.
    let track = builder.track(TrackSpec::new("All stacks", Kind::Aggregate, Unit::Count))?;
    // the frames of the line before and the path down to each. lines
    // that follow one another share their outer frames, more so in a
    // sorted file, and a shared frame needs no lookup.
    let mut last: Vec<(&str, PathId)> = Vec::new();
    for (line_number, line) in lines(text) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // the weight follows the last whitespace of the line. separators
        // before it stay with the stack and are trimmed with its last frame.
        let (stack, weight) = line
            .rsplit_once(char::is_whitespace)
            .and_then(|(stack, weight)| Some((stack, count(weight).filter(|&w| w > 0)?)))
            .ok_or_else(|| {
                format!("line {line_number} needs a stack and a positive integer weight")
            })?;
        let mut path = PathId::ROOT;
        // frames run root first: the leftmost is the outermost caller.
        let mut depth = 0;
        for frame in stack.split(';') {
            let frame = frame.trim();
            if frame.is_empty() {
                return Err(format!("empty frame on line {line_number}").into());
            }
            match last.get(depth) {
                Some(&(same, known)) if same == frame => path = known,
                _ => {
                    last.truncate(depth);
                    let symbol = builder
                        .symbol(SymbolRef::new(&demangle(frame)))
                        .at(line_number)?;
                    path = builder.push(path, symbol).at(line_number)?;
                    last.push((frame, path));
                }
            }
            depth += 1;
        }
        last.truncate(depth);
        builder.add(track, weight, path).at(line_number)?;
    }
    Ok(builder.finish()?)
}
