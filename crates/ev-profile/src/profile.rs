//! A finished recording. Nothing in it changes after the builder is done.

use crate::path::{Frame, Node};
use crate::{LabelId, PathId, Symbol, SymbolId, Track, TrackId};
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

    /// TRACK-10: the track the format itself would show first, if it says.
    pub fn preferred(&self) -> Option<TrackId> {
        self.preferred
    }

    /// What the reader should know about how the recording was read.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// SPAN-6: the text of a label.
    #[inline]
    pub fn label(&self, id: LabelId) -> &str {
        &self.labels[id.index()]
    }

    /// CLOCK-2: the tick of the source clock that is 0 here, in nanoseconds.
    pub fn origin(&self) -> i128 {
        self.origin
    }

    /// CLOCK-4: the length of the shared clock.
    pub fn duration(&self) -> u64 {
        self.duration
    }

    /// SEL-2, CLOCK-8: the axis a track lies on.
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
        (path != PathId::ROOT).then_some(Frame {
            parent: node.parent,
            symbol: node.symbol,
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
        (path != PathId::ROOT).then(|| self.nodes[path.index()].symbol)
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
