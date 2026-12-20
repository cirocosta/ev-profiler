//! The only way to make a profile. Every format goes through the same
//! limits, checks and clock normalization.

use crate::hash::Seeded;
use crate::limits::{MAX_NOTE_BYTES, MAX_NOTES};
use crate::path::{Node, mark_outermost};
use crate::symbol::Interner;
use crate::{
    BuildError, Kind, Limit, Limits, Mark, PathId, Profile, Sample, SymbolId, SymbolRef, Thread,
    ThreadCpu, Track, TrackId, Unit,
};
use std::collections::HashMap;
use std::ops::Range;

/// What an importer says about a track before it has any samples.
#[derive(Clone, Copy, Debug)]
pub struct TrackSpec<'a> {
    pub name: &'a str,
    pub kind: Kind,
    pub unit: Unit,
    pub event: Option<&'a str>,
    pub pid: Option<u64>,
    pub tid: Option<u64>,
    pub process: &'a str,
}

impl<'a> TrackSpec<'a> {
    pub fn new(name: &'a str, kind: Kind, unit: Unit) -> Self {
        Self {
            name,
            kind,
            unit,
            event: None,
            pid: None,
            tid: None,
            process: "",
        }
    }

    #[must_use]
    pub fn event(mut self, event: &'a str) -> Self {
        self.event = Some(event);
        self
    }

    #[must_use]
    pub fn thread(mut self, pid: Option<u64>, tid: Option<u64>) -> Self {
        self.pid = pid;
        self.tid = tid;
        self
    }

    #[must_use]
    pub fn process(mut self, name: &'a str) -> Self {
        self.process = name;
        self
    }
}

pub struct Builder {
    format: &'static str,
    limits: Limits,
    records_left: usize,
    text_left: usize,
    symbols: Interner,
    nodes: Vec<Node>,
    paths: HashMap<u64, PathId, Seeded>,
    tracks: Vec<Track>,
    notes: Vec<String>,
    // CLOCK-5: the first and last tick declared without a cost.
    clock: Option<(u64, u64)>,
    preferred: Option<TrackId>,
}

fn over(limit: Limit, max: impl TryInto<u64>) -> BuildError {
    BuildError::Limit {
        limit,
        max: max.try_into().unwrap_or(u64::MAX),
    }
}

impl Builder {
    pub fn new(format: &'static str) -> Self {
        Self::with_limits(format, Limits::default())
    }

    pub fn with_limits(format: &'static str, limits: Limits) -> Self {
        Self {
            format,
            limits,
            records_left: limits.records,
            text_left: limits.text_bytes,
            symbols: Interner::new(),
            nodes: vec![Node::ROOT],
            paths: HashMap::with_hasher(Seeded::new()),
            tracks: Vec::new(),
            notes: Vec::new(),
            clock: None,
            preferred: None,
        }
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    fn spend_text(&mut self, bytes: usize) -> Result<(), BuildError> {
        self.text_left = self
            .text_left
            .checked_sub(bytes)
            .ok_or_else(|| over(Limit::TextBytes, self.limits.text_bytes))?;
        Ok(())
    }

    /// Intern a symbol. SYM-1: all four fields identify it.
    pub fn symbol(&mut self, symbol: SymbolRef<'_>) -> Result<SymbolId, BuildError> {
        self.symbol_in(symbol, None)
    }

    /// SYM-4: intern a symbol that belongs to one source file of the
    /// import. Equal symbols with different discriminators stay distinct.
    pub fn symbol_in(
        &mut self,
        symbol: SymbolRef<'_>,
        discriminator: Option<u32>,
    ) -> Result<SymbolId, BuildError> {
        if symbol.name.trim().is_empty() {
            return Err(BuildError::EmptyName);
        }
        if symbol.bytes() > self.limits.label_bytes {
            return Err(over(Limit::LabelBytes, self.limits.label_bytes));
        }
        let hash = match self.symbols.find(&symbol, discriminator) {
            Ok(id) => return Ok(id),
            Err(hash) => hash,
        };
        if self.symbols.len() >= self.limits.symbols {
            return Err(over(Limit::Symbols, self.limits.symbols));
        }
        self.spend_text(symbol.bytes())?;
        Ok(self.symbols.insert(hash, &symbol, discriminator))
    }

    /// PATH-2: the path that extends `parent` by one frame.
    pub fn push(&mut self, parent: PathId, symbol: SymbolId) -> Result<PathId, BuildError> {
        let key = u64::from(parent.0) << 32 | u64::from(symbol.0);
        if let Some(&id) = self.paths.get(&key) {
            return Ok(id);
        }
        if symbol.index() >= self.symbols.len() {
            return Err(BuildError::Unknown("symbol"));
        }
        let Some(above) = self.nodes.get(parent.index()) else {
            return Err(BuildError::Unknown("call path"));
        };
        if above.depth >= self.limits.depth {
            return Err(over(Limit::Depth, self.limits.depth));
        }
        if self.paths.len() >= self.limits.paths {
            return Err(over(Limit::Paths, self.limits.paths));
        }
        let id = PathId(u32::try_from(self.nodes.len()).expect("the path limit fits u32"));
        self.nodes.push(Node {
            parent,
            symbol,
            depth: above.depth + 1,
            // found for all nodes at once when the recording is done.
            outermost: false,
        });
        self.paths.insert(key, id);
        Ok(id)
    }

    /// The path with these frames, outermost caller first.
    pub fn path(&mut self, frames: &[SymbolId]) -> Result<PathId, BuildError> {
        frames
            .iter()
            .try_fold(PathId::ROOT, |parent, &symbol| self.push(parent, symbol))
    }

    pub fn track(&mut self, spec: TrackSpec<'_>) -> Result<TrackId, BuildError> {
        if spec.kind == Kind::Intervals && spec.unit != Unit::Time {
            return Err(BuildError::IntervalsNeedTime);
        }
        if spec.name.trim().is_empty() {
            return Err(BuildError::EmptyName);
        }
        let bytes = spec.name.len() + spec.event.map_or(0, str::len) + spec.process.len();
        if bytes > self.limits.label_bytes {
            return Err(over(Limit::LabelBytes, self.limits.label_bytes));
        }
        if self.tracks.len() >= self.limits.tracks {
            return Err(over(Limit::Tracks, self.limits.tracks));
        }
        self.spend_text(bytes)?;
        let id = TrackId(u32::try_from(self.tracks.len()).expect("the track limit fits u32"));
        self.tracks.push(Track {
            name: spec.name.into(),
            kind: spec.kind,
            unit: spec.unit,
            event: spec.event.map(Into::into),
            thread: Thread {
                pid: spec.pid,
                tid: spec.tid,
                process: spec.process.into(),
            },
            total: 0,
            samples: Vec::new(),
            marks: Vec::new(),
            cpu: None,
        });
        Ok(id)
    }

    // LIMIT-1: take from the budget before the table grows.
    fn reserve(&mut self, track: TrackId) -> Result<&mut Track, BuildError> {
        let track = self
            .tracks
            .get_mut(track.index())
            .ok_or(BuildError::Unknown("track"))?;
        self.records_left = self
            .records_left
            .checked_sub(1)
            .ok_or_else(|| over(Limit::Records, self.limits.records))?;
        Ok(track)
    }

    fn sample(&mut self, track: TrackId, kind: Kind, mut sample: Sample) -> Result<(), BuildError> {
        if sample.path == PathId::ROOT {
            return Err(BuildError::NoPath);
        }
        if sample.path.index() >= self.nodes.len() {
            return Err(BuildError::Unknown("call path"));
        }
        if sample.weight == 0 {
            return Err(BuildError::NoWeight);
        }
        let track = self.reserve(track)?;
        if track.kind != kind {
            return Err(BuildError::WrongKind {
                track: track.kind,
                sample: kind,
            });
        }
        if kind == Kind::Aggregate {
            sample.at = track.total;
        }
        track.total = track
            .total
            .checked_add(sample.weight)
            .ok_or(BuildError::TotalOverflow)?;
        track.samples.push(sample);
        Ok(())
    }

    /// The leaf of `path` ran exclusively from `range.start` to `range.end`.
    pub fn span(
        &mut self,
        track: TrackId,
        range: Range<u64>,
        path: PathId,
    ) -> Result<(), BuildError> {
        let weight = range
            .end
            .checked_sub(range.start)
            .ok_or(BuildError::Reversed)?;
        let at = range.start;
        self.sample(track, Kind::Intervals, Sample { at, weight, path })
    }

    /// `path` was observed at tick `at`, with a statistical weight.
    pub fn point(
        &mut self,
        track: TrackId,
        at: u64,
        weight: u64,
        path: PathId,
    ) -> Result<(), BuildError> {
        self.sample(track, Kind::Points, Sample { at, weight, path })
    }

    /// `path` accumulated `weight`. The track has no clock.
    pub fn add(&mut self, track: TrackId, weight: u64, path: PathId) -> Result<(), BuildError> {
        let at = 0;
        self.sample(track, Kind::Aggregate, Sample { at, weight, path })
    }

    pub fn mark(&mut self, track: TrackId, at: u64, label: SymbolId) -> Result<(), BuildError> {
        if label.index() >= self.symbols.len() {
            return Err(BuildError::Unknown("symbol"));
        }
        let track = self.reserve(track)?;
        if track.kind == Kind::Aggregate {
            return Err(BuildError::MarkWithoutClock);
        }
        track.marks.push(Mark { at, label });
        Ok(())
    }

    /// TRACK-8: one delta per sample added so far, in the order added.
    pub fn thread_cpu(&mut self, track: TrackId, cpu: ThreadCpu) -> Result<(), BuildError> {
        let track = self
            .tracks
            .get_mut(track.index())
            .ok_or(BuildError::Unknown("track"))?;
        if track.kind == Kind::Aggregate {
            return Err(BuildError::ThreadCpu("need a track with a clock"));
        }
        if track.cpu.is_some() {
            return Err(BuildError::ThreadCpu("were given twice for one track"));
        }
        track.cpu = Some(cpu);
        Ok(())
    }

    /// CLOCK-5: a tick the recording covers without a cost to attribute.
    pub fn clock(&mut self, tick: u64) {
        let (first, last) = self.clock.get_or_insert((tick, tick));
        *first = (*first).min(tick);
        *last = (*last).max(tick);
    }

    /// TRACK-10: the track to show when the reader names none.
    pub fn prefer(&mut self, track: TrackId) {
        self.preferred = Some(track);
    }

    /// A sentence for the reader. Notes past the limit are dropped.
    pub fn note(&mut self, message: impl Into<String>) {
        let message = message.into();
        if self.notes.len() < MAX_NOTES && message.len() <= MAX_NOTE_BYTES {
            self.notes.push(message);
        }
    }

    pub fn finish(self) -> Result<Profile, BuildError> {
        let Self {
            format,
            mut tracks,
            notes,
            clock,
            preferred,
            symbols,
            mut nodes,
            ..
        } = self;
        // TRACK-9. the preferred track moves down by the tracks dropped
        // before it, and is forgotten if it was dropped itself.
        let used = |t: &Track| !t.samples.is_empty() || !t.marks.is_empty();
        let preferred = preferred
            .filter(|id| tracks.get(id.index()).is_some_and(used))
            .map(|id| tracks[..id.index()].iter().filter(|t| used(t)).count())
            .map(|i| TrackId(u32::try_from(i).expect("the track limit fits u32")));
        tracks.retain(used);
        if tracks.is_empty() {
            return Err(BuildError::Empty);
        }
        let origin = normalize(&mut tracks, clock.map(|(first, _)| first))?;
        let declared = clock
            .map(|(_, last)| {
                (last - origin)
                    .checked_add(1)
                    .ok_or(BuildError::ClockOverflow)
            })
            .transpose()?;
        let duration = tracks
            .iter()
            .filter(|t| t.kind != Kind::Aggregate)
            .map(|t| t.extent().end)
            .chain(declared)
            .max()
            .unwrap_or_default();
        mark_outermost(&mut nodes, symbols.symbols.len());
        Ok(Profile {
            format,
            tracks,
            notes,
            preferred,
            origin: i128::from(origin),
            duration,
            symbols: symbols.symbols,
            nodes,
        })
    }
}

// CLOCK-3: by position, equal positions in input order.
fn sort(track: &mut Track) -> Result<(), BuildError> {
    let Some(cpu) = &mut track.cpu else {
        track.samples.sort_by_key(|s| s.at);
        return Ok(());
    };
    if cpu.deltas_ns.len() != track.samples.len() {
        return Err(BuildError::ThreadCpu("do not match the samples"));
    }
    if track.samples.is_sorted_by_key(|s| s.at) {
        return Ok(());
    }
    let mut rows: Vec<_> =
        std::iter::zip(track.samples.drain(..), cpu.deltas_ns.drain(..)).collect();
    rows.sort_by_key(|(sample, _)| sample.at);
    (track.samples, cpu.deltas_ns) = rows.into_iter().unzip();
    Ok(())
}

// CLOCK-2: rebase every timed position on the earliest tick.
fn normalize(tracks: &mut [Track], mut earliest: Option<u64>) -> Result<u64, BuildError> {
    for track in tracks.iter_mut().filter(|t| t.kind != Kind::Aggregate) {
        sort(track)?;
        track.marks.sort_by_key(|m| m.at);
        let first = [
            track.samples.first().map(|s| s.at),
            track.marks.first().map(|m| m.at),
        ];
        earliest = first.into_iter().chain([earliest]).flatten().min();
    }
    let origin = earliest.unwrap_or_default();
    for track in tracks.iter_mut().filter(|t| t.kind != Kind::Aggregate) {
        let mut end = 0;
        for sample in &mut track.samples {
            sample.at -= origin;
            if track.kind == Kind::Intervals {
                // CLOCK-6
                if sample.at < end {
                    return Err(BuildError::Overlap {
                        track: track.name.to_string(),
                        at: sample.at,
                    });
                }
                end = sample.at + sample.weight;
            } else if sample.at == u64::MAX {
                // CLOCK-7
                return Err(BuildError::ClockOverflow);
            }
        }
        for mark in &mut track.marks {
            mark.at -= origin;
            if mark.at == u64::MAX {
                return Err(BuildError::ClockOverflow);
            }
        }
    }
    Ok(origin)
}
