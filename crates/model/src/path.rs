//! Call paths as a tree. A path is its parent path plus one symbol, so a
//! deep stack shared by many samples is stored once.

use crate::hash::Seeded;
use crate::site::Sites;
use crate::{FrameId, SymbolId};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq, Ord, PartialOrd)]
pub struct PathId(pub(crate) u32);

impl PathId {
    /// The empty path, above every outermost caller.
    pub const ROOT: Self = Self(0);

    #[inline]
    pub fn index(self) -> usize {
        self.0 as usize
    }

    /// The path that [`PathId::index`] gives this number for. It is a
    /// path of a profile only if the profile has that many: an id
    /// made from another number makes the profile panic when asked.
    ///
    /// # Panics
    ///
    /// If the index is beyond the largest id there can be.
    #[inline]
    pub fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("the path limit fits u32"))
    }
}

/// The last frame of a call path, and what the path hangs from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The path without this frame.
    pub parent: PathId,
    pub symbol: SymbolId,
    /// How many frames the path has, this one included.
    pub depth: u16,
    /// No frame above this one on the path is of the same symbol. A
    /// function's total grows only where this holds, so a function
    /// that calls itself counts a sample once.
    pub outermost: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Node {
    pub parent: PathId,
    pub frame: FrameId,
    pub depth: u16,
    /// no path above this one ends in the same symbol. a function's
    /// total grows only where this holds, and it is a fact of
    /// the recording, so it is found once and not per selection.
    pub outermost: bool,
}

/// Set [`Node::outermost`] on every node, in one walk of the tree.
pub(crate) fn mark_outermost(
    nodes: &mut [Node],
    symbols: usize,
    logical: impl Fn(FrameId) -> SymbolId,
) {
    const NONE: u32 = 0; // the root is no one's child.
    // the first child of every node and the next child of its parent.
    let mut first = vec![NONE; nodes.len()];
    let mut next = vec![NONE; nodes.len()];
    for (id, node) in nodes.iter().enumerate().skip(1).rev() {
        let id = u32::try_from(id).expect("the path limit fits u32");
        next[id as usize] = std::mem::replace(&mut first[node.parent.index()], id);
    }
    // Only the outermost frame sets its symbol, and only that frame clears it.
    let mut active = vec![false; symbols];
    let mut above: Vec<u32> = Vec::new();
    let mut at = first[0];
    loop {
        while at != NONE {
            let node = &mut nodes[at as usize];
            let present = &mut active[logical(node.frame).index()];
            node.outermost = !*present;
            *present = true;
            above.push(at);
            at = first[at as usize];
        }
        let Some(done) = above.pop() else { break };
        let node = &nodes[done as usize];
        if node.outermost {
            active[logical(node.frame).index()] = false;
        }
        at = next[done as usize];
    }
}

impl Node {
    // occupies index 0 so that a path id indexes the table directly.
    pub const ROOT: Self = Self {
        parent: PathId::ROOT,
        frame: FrameId(u32::MAX),
        depth: 0,
        outermost: false,
    };
}

/// Logical function path, represented by the first stored physical path
/// with that function sequence. This preserves insertion order under cuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LogicalPathId(pub(crate) u32);
impl LogicalPathId {
    pub const ROOT: Self = Self(0);
    #[inline]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// Only recorded for profiles with paths that collapse when sites are removed.
/// A path's parent is always stored before it.
pub(crate) fn logical_paths(
    nodes: &[Node],
    sites: &Sites,
    symbols: usize,
) -> Option<Vec<LogicalPathId>> {
    // If each logical symbol has one site, every path is already logical.
    let mut seen = vec![false; symbols];
    if !sites
        .frames
        .iter()
        .any(|site| std::mem::replace(&mut seen[site.symbol.index()], true))
    {
        return None;
    }
    drop(seen);
    // Lazy activation may seed identity frames that are never used.
    // Do not project millions of paths merely because an unused frame
    // and an observed site refer to the same function.
    let mut used = vec![FrameId(u32::MAX); symbols];
    if !nodes.iter().skip(1).any(|node| {
        let symbol = sites.frames[node.frame.index()].symbol;
        let first = &mut used[symbol.index()];
        if *first == FrameId(u32::MAX) {
            *first = node.frame;
        }
        *first != node.frame
    }) {
        return None;
    }
    drop(used);
    let mut paths = HashMap::<u64, LogicalPathId, Seeded>::with_hasher(Seeded::new());
    let mut ids = Vec::with_capacity(nodes.len());
    ids.push(LogicalPathId::ROOT);
    let mut aliased = false;
    for (index, node) in nodes.iter().enumerate().skip(1) {
        let parent = ids[node.parent.index()];
        let symbol = sites.frames[node.frame.index()].symbol;
        let key = u64::from(parent.0) << 32 | u64::from(symbol.0);
        let physical = LogicalPathId(u32::try_from(index).expect("the path limit fits u32"));
        let logical = *paths.entry(key).or_insert(physical);
        aliased |= logical != physical;
        ids.push(logical);
    }
    aliased.then_some(ids)
}
