//! Folded stacks: one call path and a weight per line. Rules are
//! FOLDED-n in docs/spec/import-stacks.md.

use crate::demangle::demangle;
use crate::error::{AtLine, Flaw};
use crate::text::{count, lines};
use ev_profile::{Builder, Kind, Limits, PathId, Profile, SymbolRef, TrackSpec, Unit};

pub(crate) const FORMAT: &str = "folded";

/// DETECT-30: the first line that carries a stack has a `;`.
pub(crate) fn looks_like(text: &str) -> bool {
    text.lines()
        .map(str::trim_start)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .is_some_and(|line| line.contains(';'))
}

pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    let mut builder = Builder::with_limits(FORMAT, limits);
    // FOLDED-7: the format does not say what the weight measures.
    let track = builder.track(TrackSpec::new("All stacks", Kind::Aggregate, Unit::Count))?;
    for (line_number, line) in lines(text) {
        // FOLDED-1
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // FOLDED-2, FOLDED-3, FOLDED-11
        let (stack, weight) = line
            .rsplit_once(char::is_whitespace)
            .and_then(|(stack, weight)| Some((stack, count(weight).filter(|&w| w > 0)?)))
            .ok_or_else(|| {
                format!("line {line_number} needs a stack and a positive integer weight")
            })?;
        let mut path = PathId::ROOT;
        // FOLDED-4, FOLDED-5
        for frame in stack.split(';') {
            let frame = frame.trim();
            if frame.is_empty() {
                return Err(format!("empty frame on line {line_number}").into());
            }
            let symbol = builder
                .symbol(SymbolRef::new(&demangle(frame)))
                .at(line_number)?;
            path = builder.push(path, symbol).at(line_number)?;
        }
        builder.add(track, weight, path).at(line_number)?;
    }
    Ok(builder.finish()?)
}
