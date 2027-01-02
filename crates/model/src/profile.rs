//! A finished recording. Nothing in it changes after the builder is done.

use crate::path::{Frame, LogicalPathId, Node};
use crate::site::Sites;
use crate::{
    Draw, FrameId, FrameSite, LabelId, Mark, PathId, SourceFileId, Symbol, SymbolId, SymbolOrigin,
    Track, TrackId,
};
use std::ops::Range;

#[derive(Debug)]
pub struct Profile {
    pub(crate) format: &'static str,
    pub(crate) tracks: Vec<Track>,
    pub(crate) go_mark_tasks: Vec<u64>,
    pub(crate) draws: Vec<Draw>,
    pub(crate) presentation_source: Option<(u64, u64)>,
    pub(crate) multi_presentation: Option<Box<crate::MultiPresentation>>,
    pub(crate) notes: Vec<String>,
    pub(crate) pprof: Option<Box<PprofMetadata>>,
    pub(crate) images: Option<Box<ImageCatalog>>,
    pub(crate) sample_period_ns: Option<std::num::NonZeroU64>,
    pub(crate) preferred: Option<TrackId>,
    pub(crate) origin: i128,
    pub(crate) duration: u64,
    pub(crate) symbols: Vec<Symbol>,
    pub(crate) sites: Option<Sites>,
    pub(crate) logical: Option<Vec<LogicalPathId>>,
    pub(crate) labels: Vec<Box<str>>,
    pub(crate) nodes: Vec<Node>,
}

/// Informational pprof capture metadata, separate from the normalized clock.
#[derive(Debug)]
pub struct PprofMetadata {
    /// The recorded Unix timestamp; it does not define a sample clock.
    pub capture_time_unix_ns: Option<i64>,
    pub capture_duration_ns: Option<u64>,
    pub period: Option<u64>,
    pub period_type: Option<Box<str>>,
    pub period_unit: Option<Box<str>>,
    pub mappings: Option<Box<PprofMappingCatalog>>,
    pub label_filter: Option<Box<PprofLabelFilter>>,
}

/// Explicit input-scope filter. Counts refer to sample messages, not
/// measurements, because one message may contain several sample types.
#[derive(Debug)]
pub struct PprofLabelFilter {
    pub key: Box<str>,
    pub value: Box<str>,
    /// Numeric raw decimal with no recorded nonempty unit, not a string label.
    pub numeric_unitless: bool,
    pub matched: u64,
    pub labelled: u64,
    pub discarded: u64,
    pub unresolved: u64,
}

/// Advisory mapping definitions observed in pprof, not a proof of local artifact identity.
#[derive(Debug)]
pub struct PprofMappingCatalog {
    pub(crate) entries: Vec<PprofMapping>,
    pub(crate) omitted: usize,
}

#[derive(Debug)]
pub struct PprofMapping {
    pub module: Option<Box<str>>,
    /// Opaque recorded build ID, without an inferred namespace.
    pub build_id: Option<Box<str>>,
}

impl PprofMappingCatalog {
    pub fn entries(&self) -> &[PprofMapping] {
        &self.entries
    }

    pub fn omitted(&self) -> usize {
        self.omitted
    }
}

/// Advisory image definitions supplied by a recording, not a frame-to-image map.
#[derive(Debug, Default)]
pub struct ImageCatalog {
    pub(crate) entries: Vec<RecordedImage>,
    pub(crate) omitted: usize,
    pub(crate) bytes: usize,
}

#[derive(Debug)]
pub struct RecordedImage {
    pub module: Box<str>,
    /// Canonical Mach-O UUID when the recording supplied a valid nonzero UUID.
    pub mach_o_uuid: Option<Box<str>>,
    /// Architecture as recorded, not inferred from the importing host.
    pub architecture: Option<Box<str>>,
}

impl ImageCatalog {
    pub fn entries(&self) -> &[RecordedImage] {
        &self.entries
    }

    pub fn omitted(&self) -> usize {
        self.omitted
    }
}

impl Profile {
    /// The cadence explicitly declared in a macOS sample report. Not a
    /// sample clock, measured interval, or CPU time.
    pub fn sample_period_ns(&self) -> Option<u64> {
        self.sample_period_ns.map(std::num::NonZeroU64::get)
    }

    pub fn images(&self) -> Option<&ImageCatalog> {
        self.images.as_deref()
    }

    pub fn pprof(&self) -> Option<&PprofMetadata> {
        self.pprof.as_deref()
    }

    /// The name of the format the recording was read from.
    pub fn format(&self) -> &'static str {
        self.format
    }

    #[inline]
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// Complete toolkit presentation rows, when the recording has them.
    /// They are diagnostics over the whole recording and not CPU samples.
    pub fn draws(&self) -> &[Draw] {
        &self.draws
    }

    /// Explicit source process/thread of the legacy dispatch table, if
    /// the recording actually named both nonzero IDs consistently.
    pub fn presentation_source(&self) -> Option<(u64, u64)> {
        self.presentation_source
    }

    pub fn multi_presentation(&self) -> Option<&crate::MultiPresentation> {
        self.multi_presentation.as_deref()
    }

    #[inline]
    pub fn track(&self, id: TrackId) -> &Track {
        &self.tracks[id.index()]
    }

    /// Raw task identity supplied with a mark from this recording. The
    /// mark must belong to this profile, like other model indices. This
    /// does not establish a request, ownership relationship or causal link.
    pub fn go_mark_task_id(&self, mark: &Mark) -> Option<&u64> {
        let index = mark.go_task?.get() as usize - 1;
        self.go_mark_tasks.get(index)
    }

    /// Whether the raw task context table contains this value. It may
    /// include pending marks not retained by the builder, so absence is
    /// definitive but presence alone is not a query match.
    pub fn contains_go_task_context(&self, task: u64) -> bool {
        self.go_mark_tasks.contains(&task)
    }

    pub fn track_ids(&self) -> impl ExactSizeIterator<Item = TrackId> + use<> {
        (0..u32::try_from(self.tracks.len()).expect("the track limit fits u32")).map(TrackId)
    }

    /// the track the format itself would show first, if it says.
    pub fn preferred(&self) -> Option<TrackId> {
        self.preferred
    }

    /// What the reader should know about how the recording was read.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// the text of a label.
    #[inline]
    pub fn label(&self, id: LabelId) -> &str {
        &self.labels[id.index()]
    }

    /// the tick of the source clock that is 0 here, in nanoseconds.
    pub fn origin(&self) -> i128 {
        self.origin
    }

    /// the length of the shared clock.
    pub fn duration(&self) -> u64 {
        self.duration
    }

    /// the axis a track lies on.
    pub fn domain(&self, track: &Track) -> Range<u64> {
        match track.kind() {
            crate::Kind::Aggregate => 0..track.total(),
            crate::Kind::Intervals | crate::Kind::Points => 0..self.duration,
        }
    }

    #[inline]
    pub fn symbols(&self) -> &[Symbol] {
        &self.symbols
    }

    #[inline]
    pub fn symbol(&self, id: SymbolId) -> &Symbol {
        &self.symbols[id.index()]
    }

    pub fn symbol_ids(&self) -> impl ExactSizeIterator<Item = SymbolId> + use<> {
        (0..u32::try_from(self.symbols.len()).expect("the symbol limit fits u32")).map(SymbolId)
    }

    /// The function that stands for the stacks that lost all of their
    /// frames, if there are any: [`Profile::without_frames`] adds it
    /// last, and a recording has none.
    pub fn skipped(&self) -> Option<SymbolId> {
        let last = self.symbols.len().checked_sub(1)?;
        (self.symbols[last].origin == SymbolOrigin::Skipped)
            .then(|| SymbolId(u32::try_from(last).expect("the symbol limit fits u32")))
    }

    /// All call paths including the root, which is index 0.
    #[inline]
    pub fn path_count(&self) -> usize {
        self.nodes.len()
    }

    /// Every path but the root, parents before their children.
    pub fn path_ids(&self) -> impl DoubleEndedIterator<Item = PathId> + ExactSizeIterator + use<> {
        (1..u32::try_from(self.nodes.len()).expect("the path limit fits u32")).map(PathId)
    }

    /// The last frame of a path, with all that is known of it in one
    /// read. The root has none.
    #[inline]
    pub fn frame(&self, path: PathId) -> Option<Frame> {
        let node = &self.nodes[path.index()];
        (path != PathId::ROOT).then(|| Frame {
            parent: node.parent,
            symbol: self.logical_symbol(node.frame),
            depth: node.depth,
            outermost: node.outermost,
        })
    }

    /// The path without its last frame. The root is its own parent.
    #[inline]
    pub fn parent(&self, path: PathId) -> PathId {
        self.nodes[path.index()].parent
    }

    /// The last frame of a path. The root has none.
    #[inline]
    pub fn leaf(&self, path: PathId) -> Option<SymbolId> {
        (path != PathId::ROOT).then(|| self.logical_symbol(self.nodes[path.index()].frame))
    }

    #[inline]
    pub(crate) fn logical_symbol(&self, frame: FrameId) -> SymbolId {
        self.sites.as_ref().map_or(SymbolId(frame.0), |sites| {
            sites.frames[frame.index()].symbol
        })
    }

    /// Whether a physical site table exists for source or recorded inline metadata.
    pub fn has_sampled_sites(&self) -> bool {
        self.sites.is_some()
    }

    /// The physical frame at the end of a path.
    #[inline]
    pub fn frame_site(&self, path: PathId) -> Option<FrameId> {
        (path != PathId::ROOT).then(|| self.nodes[path.index()].frame)
    }

    /// Observed source location if present, otherwise the symbol's
    /// source metadata when known, its logical symbol, and any positive inline evidence.
    pub fn site(&self, frame: FrameId) -> FrameSite<'_> {
        let (id, recorded_inlined) = if let Some(sites) = &self.sites {
            let site = sites.frames[frame.index()];
            let file = site.file();
            if file != 0 {
                return FrameSite {
                    symbol: site.symbol,
                    source_file: Some(SourceFileId(file)),
                    file: &sites.files[file as usize],
                    line: site.line,
                    recorded_inlined: site.recorded_inlined(),
                };
            }
            (site.symbol, site.recorded_inlined())
        } else {
            (SymbolId(frame.0), false)
        };
        let symbol = self.symbol(id);
        FrameSite {
            symbol: id,
            source_file: None,
            file: &symbol.file,
            line: symbol.line,
            recorded_inlined,
        }
    }

    /// Observed source location, otherwise the symbol's source metadata if known.
    /// The root has no location.
    pub fn frame_location(&self, path: PathId) -> Option<(&str, u32)> {
        let site = self.site(self.frame_site(path)?);
        Some((site.file, site.line))
    }

    /// Number of slots in the interned source-file table (including its
    /// unknown sentinel). Profiles without physical site metadata have no table.
    pub fn source_file_count(&self) -> usize {
        self.sites.as_ref().map_or(0, |sites| sites.files.len())
    }

    pub fn site_count(&self) -> usize {
        self.sites
            .as_ref()
            .map_or(self.symbols.len(), |sites| sites.frames.len())
    }

    /// Whether any physical paths share the same logical function sequence.
    pub fn has_logical_aliases(&self) -> bool {
        self.logical.is_some()
    }

    /// Stable identity of the function sequence, independent of selected sites.
    pub fn logical_path(&self, path: PathId) -> LogicalPathId {
        self.logical
            .as_ref()
            .map_or(LogicalPathId(path.0), |ids| ids[path.index()])
    }

    pub fn logical_leaf(&self, path: LogicalPathId) -> Option<SymbolId> {
        self.leaf(PathId(path.0))
    }

    /// How many frames a path has.
    #[inline]
    pub fn depth(&self, path: PathId) -> u16 {
        self.nodes[path.index()].depth
    }

    /// The frames of a path from the leaf outward.
    pub fn callers(&self, mut path: PathId) -> impl Iterator<Item = SymbolId> + '_ {
        std::iter::from_fn(move || {
            let symbol = self.leaf(path)?;
            path = self.parent(path);
            Some(symbol)
        })
    }

    /// The frames of a path from the outermost caller to the leaf.
    pub fn frames(&self, path: PathId) -> Vec<SymbolId> {
        let mut frames: Vec<_> = self.callers(path).collect();
        frames.reverse();
        frames
    }
}
