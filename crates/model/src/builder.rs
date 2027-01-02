//! The only way to make a profile. Every format goes through the same
//! limits, checks and clock normalization.

use crate::hash::Seeded;
use crate::limits::{MAX_NOTE_BYTES, MAX_NOTES};
use crate::path::{Node, logical_paths, mark_outermost};
use crate::site::{FrameId, MAX_SITE_FILE_ID, Site, SiteBuilder};
use crate::symbol::Interner;
use crate::{
    BuildError, Draw, Kind, LabelId, Limit, Limits, Mark, PathId, Profile, Sample, Span, SymbolId,
    SymbolRef, Thread, ThreadCpu, Track, TrackId, Unit,
};
use std::cmp::Reverse;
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
    pub thread_number: Option<u32>,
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
            thread_number: None,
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

    /// Number the thread within the recording. See [`Thread::number`].
    #[must_use]
    pub fn thread_number(mut self, number: u32) -> Self {
        self.thread_number = Some(number);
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
    spans_left: usize,
    symbols: Interner,
    sites: Option<SiteBuilder>,
    // each text once.
    labels: HashMap<Box<str>, LabelId>,
    nodes: Vec<Node>,
    paths: HashMap<u64, PathId, Seeded>,
    tracks: Vec<Track>,
    go_mark_tasks: Vec<u64>,
    // Only explicitly located span frames need an auxiliary entry while
    // pending. The finalized Span retains its physical path without growth.
    span_sites: HashMap<TrackId, Vec<(usize, FrameId)>>,
    draws: Vec<Draw>,
    presentation_source: Option<(u64, u64)>,
    multi_presentation: Option<Box<crate::MultiPresentation>>,
    notes: Vec<String>,
    pprof: Option<Box<crate::PprofMetadata>>,
    images: Option<Box<crate::ImageCatalog>>,
    sample_period_ns: Option<std::num::NonZeroU64>,
    // the first and last tick declared without a cost.
    clock: Option<(u64, u64)>,
    /// where tick 0 lies on the clock of the recording.
    base: i128,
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
            spans_left: limits.spans,
            symbols: Interner::new(),
            sites: None,
            labels: HashMap::new(),
            nodes: vec![Node::ROOT],
            paths: HashMap::with_hasher(Seeded::new()),
            tracks: Vec::new(),
            go_mark_tasks: Vec::new(),
            span_sites: HashMap::new(),
            draws: Vec::new(),
            presentation_source: None,
            multi_presentation: None,
            notes: Vec::new(),
            pprof: None,
            images: None,
            sample_period_ns: None,
            clock: None,
            base: 0,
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

    /// Intern a symbol. All four fields identify it.
    pub fn symbol(&mut self, symbol: SymbolRef<'_>) -> Result<SymbolId, BuildError> {
        self.symbol_in(symbol, None)
    }

    /// intern a symbol that belongs to one source file of the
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

    /// The name that a symbol of this builder was given.
    pub fn symbol_name(&self, symbol: SymbolId) -> Option<&str> {
        let symbol = self.symbols.symbols.get(symbol.index())?;
        Some(&symbol.name)
    }

    /// Enable sampled frame locations. Existing frame IDs keep their identity.
    /// Importers call this before interning the first symbol with a source site.
    pub fn sampled_sites(&mut self) {
        if self.sites.is_none() {
            self.sites = Some(SiteBuilder::new(self.symbols.len()));
        }
    }

    /// The path that extends `parent` by a logical symbol with no sampled location.
    pub fn push(&mut self, parent: PathId, symbol: SymbolId) -> Result<PathId, BuildError> {
        if self.sites.is_some() {
            return self.push_site(parent, symbol, "", 0);
        }
        self.push_frame(parent, FrameId(symbol.0))
    }

    /// Retain a sampled source location beside a logical symbol.
    pub fn push_site(
        &mut self,
        parent: PathId,
        symbol: SymbolId,
        file: &str,
        line: u32,
    ) -> Result<PathId, BuildError> {
        if symbol.index() >= self.symbols.len() {
            return Err(BuildError::Unknown("symbol"));
        }
        if let Some(frame) = self.find_frame(symbol, file, line, false) {
            return self.push_frame(parent, frame);
        }
        // A new site cannot extend an existing path. Check the path
        // first so its refusal cannot consume frame or text budget.
        self.new_path_depth(parent)?;
        let frame = self.frame_id(symbol, file, line)?;
        self.push_frame(parent, frame)
    }

    fn find_frame(
        &self,
        symbol: SymbolId,
        file: &str,
        line: u32,
        recorded_inlined: bool,
    ) -> Option<FrameId> {
        if let Some(sites) = &self.sites {
            let file = sites.file(file)?;
            sites.get(Site::new(symbol, file, line, recorded_inlined))
        } else if file.is_empty() && !recorded_inlined {
            Some(FrameId(symbol.0))
        } else {
            None
        }
    }

    /// Intern a physical frame for use in one or more call paths.
    pub fn frame_id(
        &mut self,
        symbol: SymbolId,
        file: &str,
        line: u32,
    ) -> Result<FrameId, BuildError> {
        self.frame_id_with_inline(symbol, file, line, false)
    }

    /// Intern a physical frame with positive inline evidence from a recording.
    pub fn frame_id_with_inline(
        &mut self,
        symbol: SymbolId,
        file: &str,
        line: u32,
        recorded_inlined: bool,
    ) -> Result<FrameId, BuildError> {
        let Some(logical) = self.symbols.symbols.get(symbol.index()) else {
            return Err(BuildError::Unknown("symbol"));
        };
        if let Some(id) = self.find_frame(symbol, file, line, recorded_inlined) {
            return Ok(id);
        }
        if logical
            .name
            .len()
            .saturating_add(logical.module.len())
            .saturating_add(file.len())
            > self.limits.label_bytes
        {
            return Err(over(Limit::LabelBytes, self.limits.label_bytes));
        }
        let count = self
            .sites
            .as_ref()
            .map_or(self.symbols.len(), SiteBuilder::len);
        if count >= self.limits.symbols {
            return Err(over(Limit::Symbols, self.limits.symbols));
        }
        let file_id = if file.is_empty() {
            Some(0)
        } else {
            self.sites.as_ref().and_then(|sites| sites.file(file))
        };
        if file_id.is_none() {
            if self
                .sites
                .as_ref()
                .is_some_and(SiteBuilder::source_files_full)
            {
                return Err(over(Limit::Symbols, MAX_SITE_FILE_ID));
            }
            self.spend_text(file.len())?;
        }
        // All limits passed. Enabling the table and interning the site
        // now cannot be refused by the model.
        self.sampled_sites();
        let sites = self.sites.as_mut().expect("enabled");
        let file = file_id.unwrap_or_else(|| sites.add_file(file));
        Ok(sites.intern(Site::new(symbol, file, line, recorded_inlined)))
    }

    /// The frame with the symbol and the observed file of `frame`, at
    /// another line of it. A recording can name one file for very many
    /// lines, and this does not read its path again.
    pub fn frame_at_line(
        &mut self,
        frame: FrameId,
        line: u32,
        recorded_inlined: bool,
    ) -> Result<FrameId, BuildError> {
        let known = self
            .sites
            .as_mut()
            .and_then(|sites| sites.by_id(frame).map(|site| (sites, site)));
        let Some((sites, site)) = known else {
            return Err(BuildError::Unknown("frame"));
        };
        let site = Site::new(site.symbol, site.file(), line, recorded_inlined);
        if let Some(id) = sites.get(site) {
            return Ok(id);
        }
        if sites.len() >= self.limits.symbols {
            return Err(over(Limit::Symbols, self.limits.symbols));
        }
        Ok(sites.intern(site))
    }

    fn new_path_depth(&self, parent: PathId) -> Result<u16, BuildError> {
        let Some(above) = self.nodes.get(parent.index()) else {
            return Err(BuildError::Unknown("call path"));
        };
        if above.depth >= self.limits.depth {
            return Err(over(Limit::Depth, self.limits.depth));
        }
        if self.paths.len() >= self.limits.paths {
            return Err(over(Limit::Paths, self.limits.paths));
        }
        Ok(above.depth + 1)
    }

    /// The path extending `parent` by an interned physical frame.
    pub fn push_frame(&mut self, parent: PathId, frame: FrameId) -> Result<PathId, BuildError> {
        let key = u64::from(parent.0) << 32 | u64::from(frame.0);
        if let Some(&id) = self.paths.get(&key) {
            return Ok(id);
        }
        if frame.index()
            >= self
                .sites
                .as_ref()
                .map_or(self.symbols.len(), SiteBuilder::len)
        {
            return Err(BuildError::Unknown(if self.sites.is_some() {
                "frame"
            } else {
                "symbol"
            }));
        }
        let depth = self.new_path_depth(parent)?;
        let id = PathId(u32::try_from(self.nodes.len()).expect("the path limit fits u32"));
        self.nodes.push(Node {
            parent,
            frame,
            depth,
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
                number: spec.thread_number,
            },
            total: 0,
            samples: Vec::new(),
            spans: Vec::new(),
            marks: Vec::new(),
            cpu: None,
        });
        Ok(id)
    }

    // take from the budget before the table grows.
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
        if !track.spans.is_empty() {
            return Err(BuildError::SpansAndSamples {
                track: track.name.to_string(),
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

    /// The leaf of `path` ran exclusively from `range.start` to
    /// `range.end`: one sample of an intervals track that has no spans.
    pub fn interval(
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

    /// The id of a text that is a label already.
    pub fn label_id(&self, text: &str) -> Option<LabelId> {
        self.labels.get(text).copied()
    }

    /// The id of a label's text, which is kept once.
    pub fn label(&mut self, text: &str) -> Result<LabelId, BuildError> {
        if let Some(&id) = self.labels.get(text) {
            return Ok(id);
        }
        if text.len() > self.limits.label_bytes {
            return Err(over(Limit::LabelBytes, self.limits.label_bytes));
        }
        self.spend_text(text.len())?;
        // the bytes of all names bound the count far below 32 bits.
        let id = LabelId::new(self.labels.len()).ok_or(BuildError::Unknown("label"))?;
        self.labels.insert(text.into(), id);
        Ok(id)
    }

    /// `symbol` was open from `range.start` to `range.end` on an
    /// intervals track. The samples of the track follow from its spans
    /// when the recording is done: at every tick the innermost open
    /// span runs alone.
    pub fn span(
        &mut self,
        track: TrackId,
        range: Range<u64>,
        symbol: SymbolId,
        label: Option<&str>,
    ) -> Result<(), BuildError> {
        let label = label.map(|text| self.label(text)).transpose()?;
        self.labelled_span(track, range, symbol, label)
    }

    /// [`Builder::span`] with a label that this builder keeps already.
    pub fn labelled_span(
        &mut self,
        track: TrackId,
        range: Range<u64>,
        symbol: SymbolId,
        label: Option<LabelId>,
    ) -> Result<(), BuildError> {
        if label.is_some_and(|label| label.index() >= self.labels.len()) {
            return Err(BuildError::Unknown("label"));
        }
        if symbol.index() >= self.symbols.len() {
            return Err(BuildError::Unknown("symbol"));
        }
        match range.start.cmp(&range.end) {
            std::cmp::Ordering::Less => {}
            std::cmp::Ordering::Equal => return Err(BuildError::NoWeight),
            std::cmp::Ordering::Greater => return Err(BuildError::Reversed),
        }
        let held = self
            .tracks
            .get_mut(track.index())
            .ok_or(BuildError::Unknown("track"))?;
        if held.kind != Kind::Intervals {
            return Err(BuildError::WrongKind {
                track: held.kind,
                sample: Kind::Intervals,
            });
        }
        if !held.samples.is_empty() {
            return Err(BuildError::SpansAndSamples {
                track: held.name.to_string(),
            });
        }
        self.spans_left = self
            .spans_left
            .checked_sub(1)
            .ok_or_else(|| over(Limit::Spans, self.limits.spans))?;
        held.spans.push(Span {
            start: range.start,
            end: range.end,
            symbol,
            label,
            // known when every span of the track is.
            path: PathId::ROOT,
            depth: 0,
        });
        Ok(())
    }

    /// A span with an observed source site or recorded inline evidence. Its symbol identity remains
    /// unchanged; only the physical path used for derived samples differs.
    pub fn span_frame(
        &mut self,
        track: TrackId,
        range: Range<u64>,
        frame: FrameId,
        label: Option<&str>,
    ) -> Result<(), BuildError> {
        let (symbol, observed) = if let Some(sites) = &self.sites {
            let site = sites.by_id(frame).ok_or(BuildError::Unknown("frame"))?;
            (site.symbol, site.file() != 0 || site.recorded_inlined())
        } else {
            (SymbolId(frame.0), false)
        };
        self.span(track, range, symbol, label)?;
        if observed {
            let index = self.tracks[track.index()].spans.len() - 1;
            self.span_sites
                .entry(track)
                .or_default()
                .push((index, frame));
        }
        Ok(())
    }

    /// put the spans of every track in order, find
    /// what is around each, and derive the samples.
    fn nest_spans(&mut self) -> Result<(), BuildError> {
        // open spans, outermost first: where each ends, and its path.
        // every track drains the stack; keep its storage for the next.
        let mut open: Vec<(u64, PathId)> = Vec::new();
        for index in 0..self.tracks.len() {
            if self.tracks[index].spans.is_empty() {
                continue;
            }
            let id = TrackId(u32::try_from(index).expect("the track limit fits u32"));
            let mut spans = std::mem::take(&mut self.tracks[index].spans);
            // in order of start, the outer of two that start together
            // first. Stable sort preserves the order of equal ranges.
            if let Some(sites) = self.span_sites.remove(&id) {
                let mut sites = sites.into_iter().peekable();
                let mut frame_at = |index| {
                    if sites.peek().is_some_and(|&(at, _)| at == index) {
                        sites.next().map(|(_, frame)| frame)
                    } else {
                        None
                    }
                };
                // Importers that already placed their spans in chronological
                // order need no temporary expanded span vector.
                if spans.is_sorted_by_key(|span| (span.start, Reverse(span.end))) {
                    self.nest_track_spans(
                        id,
                        &mut open,
                        spans
                            .iter_mut()
                            .enumerate()
                            .map(|(index, span)| (span, frame_at(index))),
                    )?;
                } else {
                    let mut located: Vec<_> = spans
                        .into_iter()
                        .enumerate()
                        .map(|(index, span)| (span, frame_at(index)))
                        .collect();
                    located.sort_by_key(|(span, _)| (span.start, Reverse(span.end)));
                    self.nest_track_spans(
                        id,
                        &mut open,
                        located.iter_mut().map(|(span, frame)| (span, *frame)),
                    )?;
                    spans = located.into_iter().map(|(span, _)| span).collect();
                }
                debug_assert!(sites.next().is_none());
            } else {
                spans.sort_by_key(|span| (span.start, Reverse(span.end)));
                self.nest_track_spans(id, &mut open, spans.iter_mut().map(|span| (span, None)))?;
            }
            self.tracks[index].spans = spans;
        }
        Ok(())
    }

    fn nest_track_spans<'a>(
        &mut self,
        id: TrackId,
        open: &mut Vec<(u64, PathId)>,
        spans: impl Iterator<Item = (&'a mut Span, Option<FrameId>)>,
    ) -> Result<(), BuildError> {
        debug_assert_eq!(open.as_slice(), []);
        open.clear();
        // samples cover the track up to here.
        let mut written = 0;
        for (span, frame) in spans {
            // what ended before this one starts owned the time
            // since the track was last written.
            while let Some(&(end, path)) = open.last()
                && end <= span.start
            {
                self.own(id, written..end, path)?;
                written = end;
                open.pop();
            }
            let around = open.last().copied();
            if let Some((end, path)) = around {
                // it starts inside the one around it and ends after
                // it: the two cross, and spans of one track nest.
                if span.end > end {
                    return Err(BuildError::Crossing {
                        track: self.tracks[id.index()].name.to_string(),
                        at: span.start,
                    });
                }
                // the one around it ran until it started.
                self.own(id, written..span.start, path)?;
            }
            let parent = around.map_or(PathId::ROOT, |(_, path)| path);
            span.path = if let Some(frame) = frame {
                self.push_frame(parent, frame)?
            } else {
                self.push(parent, span.symbol)?
            };
            span.depth = u32::try_from(open.len()).expect("the depth limit fits u32");
            open.push((span.end, span.path));
            written = span.start;
        }
        while let Some((end, path)) = open.pop() {
            self.own(id, written..end, path)?;
            written = end;
        }
        Ok(())
    }

    /// one derived sample, when the stretch is not empty.
    fn own(&mut self, track: TrackId, range: Range<u64>, path: PathId) -> Result<(), BuildError> {
        if range.start >= range.end {
            return Ok(());
        }
        let held = self.reserve(track)?;
        let weight = range.end - range.start;
        held.total = held
            .total
            .checked_add(weight)
            .ok_or(BuildError::TotalOverflow)?;
        held.samples.push(Sample {
            at: range.start,
            weight,
            path,
        });
        Ok(())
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
        self.mark_value(track, Mark::new(at, label))
    }

    /// Construct a pending mark with optional recorded Go task provenance.
    /// Used by decoders that assign tracks after reading the whole event file.
    pub fn go_task_mark(
        &mut self,
        at: u64,
        label: SymbolId,
        task_id: u64,
    ) -> Result<Mark, BuildError> {
        if label.index() >= self.symbols.len() {
            return Err(BuildError::Unknown("symbol"));
        }
        if self.go_mark_tasks.len() >= self.limits.records {
            return Err(over(Limit::Records, self.limits.records));
        }
        let index = u32::try_from(self.go_mark_tasks.len())
            .ok()
            .and_then(|i| i.checked_add(1))
            .and_then(std::num::NonZeroU32::new)
            .ok_or_else(|| over(Limit::Records, self.limits.records))?;
        self.go_mark_tasks.push(task_id);
        Ok(Mark {
            at,
            label,
            go_task: Some(index),
        })
    }

    /// Retain a mark created for this builder. Its symbol and optional
    /// provenance indices are local to this builder, like path indices.
    pub fn mark_value(&mut self, track: TrackId, mark: Mark) -> Result<(), BuildError> {
        if mark.label.index() >= self.symbols.len() {
            return Err(BuildError::Unknown("symbol"));
        }
        if mark
            .go_task
            .is_some_and(|id| id.get() as usize > self.go_mark_tasks.len())
        {
            return Err(BuildError::Unknown("mark task"));
        }
        let track = self.reserve(track)?;
        if track.kind == Kind::Aggregate {
            return Err(BuildError::MarkWithoutClock);
        }
        track.marks.push(mark);
        Ok(())
    }

    /// one delta per sample added so far, in the order added.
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

    /// Tick 0 lies at `base` on the clock of the recording, for a clock
    /// that starts below zero. The origin of the profile counts it in.
    pub fn clock_base(&mut self, base: i64) {
        self.base = base.into();
    }

    /// a tick the recording covers without a cost to attribute.
    pub fn clock(&mut self, tick: u64) {
        let (first, last) = self.clock.get_or_insert((tick, tick));
        *first = (*first).min(tick);
        *last = (*last).max(tick);
    }

    /// the track to show when the reader names none.
    pub fn prefer(&mut self, track: TrackId) {
        self.preferred = Some(track);
    }

    /// A sentence for the reader. Notes past the limit are dropped.
    /// Preserve toolkit dispatch diagnostics in input order. They spend
    /// the same record budget as the marks/samples that were imported.
    /// Tick values are on the input clock; finish shifts them with the
    /// tracks. Call once for the complete table, never for partial rows.
    pub fn presentation(
        &mut self,
        draws: Vec<Draw>,
        source: Option<(u64, u64)>,
    ) -> Result<(), BuildError> {
        self.records_left = self
            .records_left
            .checked_sub(draws.len())
            .ok_or_else(|| over(Limit::Records, self.limits.records))?;
        self.presentation_source = source.filter(|_| !draws.is_empty());
        self.draws = draws;
        Ok(())
    }

    /// Preserve an opt-in bounded multi-window table, without changing the legacy draws.
    pub fn multi_presentation(
        &mut self,
        capture: Box<crate::MultiPresentation>,
    ) -> Result<(), BuildError> {
        for window in &capture.windows {
            self.records_left = self
                .records_left
                .checked_sub(window.draws.len())
                .ok_or_else(|| over(Limit::Records, self.limits.records))?;
        }
        self.multi_presentation = Some(capture);
        Ok(())
    }

    /// Capture metadata is informational; it never extends the shared clock.
    /// Record once, after importing samples. Omit strings that exceed text limits.
    pub fn pprof_metadata(
        &mut self,
        time_ns: Option<i64>,
        duration_ns: i64,
        period: i64,
        kind: &str,
        unit: &str,
    ) {
        let mut keep = |name: &str| {
            if name.is_empty()
                || name.len() > self.limits.label_bytes
                || self.spend_text(name.len()).is_err()
            {
                None
            } else {
                Some(Box::<str>::from(name))
            }
        };
        let period_type = keep(kind);
        let period_unit = keep(unit);
        self.pprof = Some(Box::new(crate::PprofMetadata {
            capture_time_unix_ns: time_ns.filter(|&n| n != 0),
            capture_duration_ns: u64::try_from(duration_ns).ok().filter(|&n| n > 0),
            period: u64::try_from(period).ok().filter(|&n| n > 0),
            period_type,
            period_unit,
            mappings: None,
            label_filter: None,
        }));
    }

    /// Record the explicit pprof import scope; a predicate is bounded by
    /// the importer, not part of the measurement's sample or symbol data.
    pub fn pprof_label_filter(&mut self, filter: crate::PprofLabelFilter) {
        if let Some(metadata) = &mut self.pprof {
            metadata.label_filter = Some(Box::new(filter));
        }
    }

    /// Keep the first mapping definitions, without reading binaries or altering
    /// any sample. Inspect at most 1,024 definitions and keep at most 1 MiB
    /// of text independently of measurement limits. Unknown fields stay null.
    pub fn pprof_mappings<'a>(
        &mut self,
        mappings: impl ExactSizeIterator<Item = (Option<&'a str>, Option<&'a str>)>,
    ) {
        const MAX_MAPPINGS: usize = 1024;
        const MAX_MAPPING_TEXT: usize = 1024 * 1024;
        let total = mappings.len();
        let Some(metadata) = self.pprof.as_mut().filter(|_| total != 0) else {
            return;
        };
        let mut entries = Vec::new();
        let mut bytes_left = MAX_MAPPING_TEXT;
        for (module, id) in mappings.take(MAX_MAPPINGS) {
            let module = module.filter(|s| !s.is_empty() && s.len() <= 4096);
            let id = id.filter(|s| {
                s.len() <= 256 && !s.trim().is_empty() && !s.chars().any(char::is_control)
            });
            let bytes = module.map_or(0, str::len) + id.map_or(0, str::len);
            if bytes > bytes_left {
                continue;
            }
            bytes_left -= bytes;
            entries.push(crate::PprofMapping {
                module: module.map(Into::into),
                build_id: id.map(Into::into),
            });
        }
        metadata.mappings = Some(Box::new(crate::PprofMappingCatalog {
            omitted: total - entries.len(),
            entries,
        }));
    }

    /// Keep recording-supplied image identity without resolving files or changing
    /// sample attribution. A separate metadata allowance cannot exhaust the
    /// existing measurement budget. Excess definitions are counted, not fatal.
    pub fn recorded_image<'a>(
        &mut self,
        module: &str,
        identity: impl FnOnce() -> (Option<&'a str>, Option<&'a str>),
    ) {
        const MAX_IMAGES: usize = 1024;
        const MAX_IMAGE_TEXT: usize = 1024 * 1024;
        let catalog = self.images.get_or_insert_with(Default::default);
        if catalog.entries.len() >= MAX_IMAGES || module.len() > MAX_IMAGE_TEXT - catalog.bytes {
            catalog.omitted = catalog.omitted.saturating_add(1);
            return;
        }
        let (uuid, arch) = identity();
        let uuid = uuid.filter(|s| {
            let b = s.as_bytes();
            b.len() == 36
                && b.iter().enumerate().all(|(i, &c)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        c == b'-'
                    } else {
                        c.is_ascii_hexdigit()
                    }
                })
                && b.iter().any(|&c| !matches!(c, b'0' | b'-'))
        });
        let arch = arch.filter(|s| {
            !s.is_empty()
                && s.len() <= 32
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        });
        let bytes = module
            .len()
            .saturating_add(uuid.map_or(0, str::len))
            .saturating_add(arch.map_or(0, str::len));
        if bytes > MAX_IMAGE_TEXT - catalog.bytes {
            catalog.omitted = catalog.omitted.saturating_add(1);
            return;
        }
        catalog.bytes += bytes;
        catalog.entries.push(crate::RecordedImage {
            module: module.into(),
            mach_o_uuid: uuid.map(|s| s.to_ascii_uppercase().into_boxed_str()),
            architecture: arch.map(Into::into),
        });
    }

    /// A recording contained an image row whose identity could not be retained.
    pub fn omit_recorded_image(&mut self) {
        let catalog = self.images.get_or_insert_with(Default::default);
        catalog.omitted = catalog.omitted.saturating_add(1);
    }

    /// Advisory cadence from the sample report header.
    pub fn sample_period_ns(&mut self, period: std::num::NonZeroU64) {
        self.sample_period_ns = Some(period);
    }

    pub fn note(&mut self, message: impl Into<String>) {
        let message = message.into();
        if self.notes.len() < MAX_NOTES && message.len() <= MAX_NOTE_BYTES {
            self.notes.push(message);
        }
    }

    pub fn finish(self) -> Result<Profile, BuildError> {
        self.finish_retaining_empty(false)
    }

    /// Preserve a declared zero count for a complete count snapshot.
    /// The importer must distinguish an empty measurement from missing data.
    pub fn finish_empty_count_snapshot(self) -> Result<Profile, BuildError> {
        if !matches!(self.tracks.as_slice(), [track]
            if track.kind == Kind::Aggregate && track.unit == Unit::Count
            && track.samples.is_empty() && track.marks.is_empty())
        {
            return Err(BuildError::Empty);
        }
        self.finish_retaining_empty(true)
    }

    fn finish_retaining_empty(mut self, retain_empty: bool) -> Result<Profile, BuildError> {
        self.nest_spans()?;
        let Self {
            format,
            mut tracks,
            go_mark_tasks,
            mut draws,
            presentation_source,
            mut multi_presentation,
            notes,
            pprof,
            images,
            sample_period_ns,
            clock,
            base,
            preferred,
            symbols,
            sites,
            labels,
            paths,
            mut nodes,
            ..
        } = self;
        // Import-only interning tables must not coexist with the logical path projection.
        drop(paths);
        let symbols = symbols.finish();
        // each label at the place its id says.
        let mut texts = vec![Box::<str>::default(); labels.len()];
        for (text, id) in labels {
            texts[id.index()] = text;
        }
        // a track with neither samples nor marks is dropped. the
        // preferred track moves down by the tracks dropped before it,
        // and is forgotten if it was dropped itself.
        let used = |t: &Track| retain_empty || !t.samples.is_empty() || !t.marks.is_empty();
        let preferred = preferred
            .filter(|id| tracks.get(id.index()).is_some_and(used))
            .map(|id| tracks[..id.index()].iter().filter(|t| used(t)).count())
            .map(|i| TrackId(u32::try_from(i).expect("the track limit fits u32")));
        tracks.retain(used);
        if tracks.is_empty() {
            return Err(BuildError::Empty);
        }
        let origin = normalize(&mut tracks, clock.map(|(first, _)| first))?;
        for draw in &mut draws {
            draw.shifted(origin)?;
        }
        if let Some(capture) = &mut multi_presentation {
            capture.shifted(origin)?;
        }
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
        let sites = sites.map(SiteBuilder::finish);
        let logical = if let Some(table) = &sites {
            mark_outermost(&mut nodes, symbols.len(), |id| {
                table.frames[id.index()].symbol
            });
            logical_paths(&nodes, table, symbols.len())
        } else {
            mark_outermost(&mut nodes, symbols.len(), |id| SymbolId(id.0));
            None
        };
        Ok(Profile {
            format,
            tracks,
            go_mark_tasks,
            draws,
            presentation_source,
            multi_presentation,
            notes,
            pprof,
            images,
            sample_period_ns,
            preferred,
            origin: base + i128::from(origin),
            duration,
            symbols,
            sites,
            logical,
            labels: texts,
            nodes,
        })
    }
}

// by position, equal positions in input order.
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
    // Release the input capacities before sorting and unzipping.
    let samples = std::mem::take(&mut track.samples);
    let deltas = std::mem::take(&mut cpu.deltas_ns);
    let mut rows: Vec<_> = samples.into_iter().zip(deltas).collect();
    rows.sort_by_key(|(sample, _)| sample.at);
    (track.samples, cpu.deltas_ns) = rows.into_iter().unzip();
    Ok(())
}

// rebase every timed position on the earliest tick.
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
                // intervals of one track may touch and not overlap.
                if sample.at < end {
                    return Err(BuildError::Overlap {
                        track: track.name.to_string(),
                        at: sample.at,
                    });
                }
                end = sample.at + sample.weight;
            } else if sample.at == u64::MAX {
                // the end of a point is its tick + 1, and that must fit.
                return Err(BuildError::ClockOverflow);
            }
        }
        // the samples of a track with spans start and end with them.
        for span in &mut track.spans {
            span.start -= origin;
            span.end -= origin;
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
