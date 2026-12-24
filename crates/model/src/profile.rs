//! A finished recording. Nothing in it changes after the builder is done.

use crate::path::{Frame, LogicalPathId, Node};
use crate::site::Sites;
use crate::{FrameId, FrameSite, LabelId, PathId, Symbol, SymbolId, Track, TrackId};
use std::ops::Range;

#[derive(Debug)]
pub struct Profile {
    pub(crate) format: &'static str,
    pub(crate) tracks: Vec<Track>,
    pub(crate) notes: Vec<String>,
    pub(crate) preferred: Option<TrackId>,
    pub(crate) origin: i128,
    pub(crate) duration: u64,
    pub(crate) symbols: Vec<Symbol>,
    pub(crate) sites: Option<Sites>,
    pub(crate) logical: Option<Vec<LogicalPathId>>,
    pub(crate) labels: Vec<Box<str>>,
    pub(crate) nodes: Vec<Node>,
}

impl Profile {
    /// The name of the format the recording was read from.
    pub fn format(&self) -> &'static str {
        self.format
    }

    #[inline]
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    #[inline]
    pub fn track(&self, id: TrackId) -> &Track {
        &self.tracks[id.index()]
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
    fn logical_symbol(&self, frame: FrameId) -> SymbolId {
        self.sites.as_ref().map_or(SymbolId(frame.0), |sites| {
            sites.frames[frame.index()].symbol
        })
    }

    pub fn has_sampled_sites(&self) -> bool {
        self.sites.is_some()
    }

    /// The physical frame at the end of a path.
    #[inline]
    pub fn frame_site(&self, path: PathId) -> Option<FrameId> {
        (path != PathId::ROOT).then(|| self.nodes[path.index()].frame)
    }

    /// Effective source location and logical symbol of a physical frame.
    pub fn site(&self, frame: FrameId) -> FrameSite<'_> {
        if let Some(sites) = &self.sites {
            let site = sites.frames[frame.index()];
            FrameSite {
                symbol: site.symbol,
                file: &sites.files[site.file as usize],
                line: site.line,
            }
        } else {
            let id = SymbolId(frame.0);
            let symbol = self.symbol(id);
            FrameSite {
                symbol: id,
                file: &symbol.file,
                line: symbol.line,
            }
        }
    }

    /// Observed source location, or the definition when there is no
    /// sampled-site table. The root has no location.
    pub fn frame_location(&self, path: PathId) -> Option<(&str, u32)> {
        let site = self.site(self.frame_site(path)?);
        Some((site.file, site.line))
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
