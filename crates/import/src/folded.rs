//! Folded stacks: one call path and a weight per line. The frames of a
//! path run root first, with a `;` between them.

use crate::demangle::{candidate, demangle};
use crate::error::{AtLine, Flaw};
use crate::text::{count, lines};
use evp_model::{
    BuildError, Builder, Kind, Limits, PathId, Profile, SymbolId, SymbolRef, TrackId, TrackSpec,
    Unit,
};
use std::borrow::Cow;
use std::collections::HashMap;

pub(crate) const FORMAT: &str = "folded";

/// the first line that carries a stack has a `;`.
pub(crate) fn looks_like(text: &str) -> bool {
    text.lines()
        .map(str::trim_start)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .is_some_and(|line| line.contains(';'))
}

/// As [`starts_with_a_stack`], of the first line that is not empty and no
/// comment.
pub(crate) fn first_is_a_stack(text: &str) -> bool {
    text.lines()
        .find(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .is_some_and(starts_with_a_stack)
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

/// Reuse successful demangles by raw spelling, not by caller.
/// The keys are owned, because the text is gone after its block.
#[derive(Default)]
struct Names {
    ids: HashMap<Box<str>, SymbolId>,
    probes: usize,
    hits: usize,
    pause: usize,
}

impl Names {
    const MAX_CACHED: usize = 4096;
    const PAUSE: usize = Self::MAX_CACHED * 4;
    const MIN_HITS: usize = Self::MAX_CACHED / 8;

    fn observe(&mut self, hit: bool) {
        self.probes += 1;
        self.hits += usize::from(hit);
        if self.probes == Self::MAX_CACHED {
            // An occasional old-name hit can hide a changed workload.
            // Pause only when a full cache had few hits over this window.
            if self.ids.len() == Self::MAX_CACHED && self.hits < Self::MIN_HITS {
                self.ids.clear();
                self.pause = Self::PAUSE;
            }
            self.probes = 0;
            self.hits = 0;
        }
    }

    fn intern(&mut self, builder: &mut Builder, raw: &str) -> Result<SymbolId, BuildError> {
        if !candidate(raw) {
            return builder.symbol(SymbolRef::new(raw));
        }
        if self.pause != 0 {
            self.pause -= 1;
            return builder.symbol(SymbolRef::new(&demangle(raw)));
        }
        if let Some(&id) = self.ids.get(raw) {
            self.observe(true);
            return Ok(id);
        }
        let decoded = demangle(raw);
        let id = builder.symbol(SymbolRef::new(&decoded))?;
        if matches!(decoded, Cow::Owned(_)) {
            if self.ids.len() < Self::MAX_CACHED {
                self.ids.insert(raw.into(), id);
            }
            self.observe(false);
        }
        Ok(id)
    }
}

pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    let mut reader = Reader::new(limits)?;
    reader.block(text)?;
    reader.finish()
}

/// Reads stacks in blocks, so that a long file is never held whole.
pub(crate) struct Reader {
    builder: Builder,
    track: TrackId,
    names: Names,
    /// the lines of the blocks before.
    lines: usize,
}

impl Reader {
    pub fn new(limits: Limits) -> Result<Self, Flaw> {
        let mut builder = Builder::with_limits(FORMAT, limits);
        // the format does not say what the weight measures.
        let track = builder.track(TrackSpec::new("All stacks", Kind::Aggregate, Unit::Count))?;
        Ok(Self {
            builder,
            track,
            names: Names::default(),
            lines: 0,
        })
    }

    /// Reads the stacks in `text`, which are whole lines.
    pub fn block(&mut self, text: &str) -> Result<(), Flaw> {
        let Self {
            builder,
            track,
            names,
            lines: before,
        } = self;
        let first = *before;
        // the frames of the line before and the path down to each. lines
        // that follow one another share their outer frames, more so in a
        // sorted file, and a shared frame needs no lookup.
        let mut last: Vec<(&str, PathId)> = Vec::new();
        for (line_number, line) in lines(text).map(|(i, line)| (first + i, line)) {
            *before = line_number;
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
            let mut rest = Some(stack);
            while let Some(text) = rest {
                // a shared frame that is written as before is one comparison,
                // without a search for its end. no frame holds a `;`.
                if let Some(&(same, known)) = last.get(depth)
                    && let Some(after) = text.strip_prefix(same)
                    && let Some(after) = after.strip_prefix(';')
                {
                    path = known;
                    depth += 1;
                    rest = Some(after);
                    continue;
                }
                let (frame, after) = match text.split_once(';') {
                    Some((frame, after)) => (frame, Some(after)),
                    None => (text, None),
                };
                rest = after;
                let frame = frame.trim();
                if frame.is_empty() {
                    return Err(format!("empty frame on line {line_number}").into());
                }
                match last.get(depth) {
                    Some(&(same, known)) if same == frame => path = known,
                    _ => {
                        last.truncate(depth);
                        let symbol = names.intern(builder, frame).at(line_number)?;
                        path = builder.push(path, symbol).at(line_number)?;
                        last.push((frame, path));
                    }
                }
                depth += 1;
            }
            last.truncate(depth);
            builder.add(*track, weight, path).at(line_number)?;
        }
        Ok(())
    }

    pub fn finish(self) -> Result<Profile, Flaw> {
        Ok(self.builder.finish()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    fn legacy(index: usize) -> String {
        format!("_ZN7f{index:06}17h0123456789abcdefE")
    }

    #[test]
    fn cache_is_bounded_and_recovers_after_unique_names() {
        let raw: Vec<_> = (0..Names::MAX_CACHED + Names::PAUSE + 2)
            .map(legacy)
            .collect();
        let mut builder = Builder::new(FORMAT);
        let mut names = Names::default();
        for literal in ["main", "R", "_ZN", "_RNv", "foo::bar", "函数"] {
            names.intern(&mut builder, literal).unwrap();
        }
        assert!(names.ids.is_empty());
        for name in &raw[..Names::MAX_CACHED] {
            assert!(matches!(demangle(name), Cow::Owned(_)));
            names.intern(&mut builder, name).unwrap();
            assert!(names.ids.len() <= Names::MAX_CACHED);
        }
        assert!(names.ids.is_empty());
        assert_eq!(names.pause, Names::PAUSE);
        for name in &raw[Names::MAX_CACHED..][..Names::PAUSE] {
            names.intern(&mut builder, name).unwrap();
            assert!(names.ids.is_empty());
        }
        assert_eq!(names.pause, 0);
        let late = raw.last().unwrap();
        let id = names.intern(&mut builder, late).unwrap();
        assert_eq!(names.ids.get(late.as_str()), Some(&id));
        assert_eq!(names.intern(&mut builder, late).unwrap(), id);
        assert_eq!((names.probes, names.hits), (2, 1));
        // A previously useful cache can stop being useful in another phase.
        for name in &raw[..Names::MAX_CACHED * 2 - 2] {
            names.intern(&mut builder, name).unwrap();
            assert!(names.ids.len() <= Names::MAX_CACHED);
        }
        assert!(names.ids.is_empty());
        assert_eq!(names.pause, Names::PAUSE);
    }

    #[test]
    fn a_shared_frame_ends_where_its_separator_is() {
        // a longer name, a frame set off by spaces, a shorter stack and
        // the same stack again.
        let shared = read(
            "a;b;c 1\na;bc;c 2\na; b ;c 4\na;b 8\na;b;c 16\n",
            Limits::default(),
        );
        let apart = read("a;b;c 21\na;bc;c 2\na;b 8\n", Limits::default());
        let weights = |profile: &Profile| {
            let mut weights = std::collections::BTreeMap::new();
            for sample in profile.tracks()[0].samples() {
                let names: Vec<_> = profile
                    .frames(sample.path)
                    .iter()
                    .map(|symbol| profile.symbols()[symbol.index()].name.to_string())
                    .collect();
                *weights.entry(names.join(";")).or_insert(0) += sample.weight;
            }
            weights
        };
        let shared = weights(&shared.unwrap());
        assert_eq!(shared, weights(&apart.unwrap()));
        assert_eq!(shared["a;b;c"], 21);
        for bad in ["a;b 1\na;;b 1", "a;b 1\na; 1", "a;b 1\n;a 1"] {
            assert!(read(bad, Limits::default()).is_err(), "{bad}");
        }
    }

    #[test]
    fn rare_old_hits_do_not_hide_a_changed_workload() {
        let raw: Vec<_> = (0..Names::MAX_CACHED * 2).map(legacy).collect();
        let mut builder = Builder::new(FORMAT);
        let mut names = Names::default();
        for name in &raw[..Names::MAX_CACHED] {
            for _ in 0..4 {
                names.intern(&mut builder, name).unwrap();
            }
        }
        assert_eq!(names.ids.len(), Names::MAX_CACHED);
        assert_eq!(names.pause, 0);
        for (index, name) in raw[Names::MAX_CACHED..].iter().enumerate() {
            let raw = if index % 16 == 0 { &raw[0] } else { name };
            names.intern(&mut builder, raw).unwrap();
        }
        assert!(names.ids.is_empty());
        assert_eq!(names.pause, Names::PAUSE);
    }

    #[test]
    fn every_cached_symbol_still_extends_its_current_parent() {
        let mut text = String::new();
        let mut oracle = Builder::new(FORMAT);
        let track = oracle
            .track(TrackSpec::new("All stacks", Kind::Aggregate, Unit::Count))
            .unwrap();
        let raw = (0..Names::MAX_CACHED + 5).map(legacy).collect::<Vec<_>>();
        // The alias spellings intern the same symbol but every parent path
        // is distinct; include malformed and non-Rust-looking names.
        let aliases = [
            "_ZN3foo3bar17h0123456789abcdefE",
            "_ZN3foo3bar17hfedcba9876543210E",
            "_RNvCs1234_3foo3bar",
            "foo::bar",
            "_ZN",
            "R",
            "函数",
        ];
        for (index, name) in raw.iter().enumerate() {
            let frames = [
                if index % 2 == 0 { "a" } else { "b" },
                name.as_str(),
                aliases[index % aliases.len()],
            ];
            let weight = u64::try_from(index % 5 + 1).unwrap();
            writeln!(text, "{} {weight}", frames.join(";")).unwrap();
            let mut path = PathId::ROOT;
            for frame in frames {
                let symbol = oracle.symbol(SymbolRef::new(&demangle(frame))).unwrap();
                path = oracle.push(path, symbol).unwrap();
            }
            oracle.add(track, weight, path).unwrap();
        }
        let expected = oracle.finish().unwrap();
        let actual = read(&text, Limits::default()).unwrap();
        // Both models include all symbols, path nodes, sample order/weights,
        // and aggregate track metadata. The oracle avoids all reuse.
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
    }
}
