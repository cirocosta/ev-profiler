//! Call paths as a tree. A path is its parent path plus one symbol, so a
//! deep stack shared by many samples is stored once.

use crate::SymbolId;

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
    pub symbol: SymbolId,
    pub depth: u16,
    /// no path above this one ends in the same symbol. a function's
    /// total grows only where this holds, and it is a fact of
    /// the recording, so it is found once and not per selection.
    pub outermost: bool,
}

/// Set [`Node::outermost`] on every node, in one walk of the tree.
pub(crate) fn mark_outermost(nodes: &mut [Node], symbols: usize) {
    const NONE: u32 = 0; // the root is no one's child.
    // the first child of every node and the next child of its parent.
    let mut first = vec![NONE; nodes.len()];
    let mut next = vec![NONE; nodes.len()];
    for (id, node) in nodes.iter().enumerate().skip(1).rev() {
        let id = u32::try_from(id).expect("the path limit fits u32");
        next[id as usize] = std::mem::replace(&mut first[node.parent.index()], id);
    }
    // how often each symbol is on the path walked so far.
    let mut active = vec![0u32; symbols];
    let mut above: Vec<u32> = Vec::new();
    let mut at = first[0];
    loop {
        while at != NONE {
            let node = &mut nodes[at as usize];
            let count = &mut active[node.symbol.index()];
            node.outermost = *count == 0;
            *count += 1;
            above.push(at);
            at = first[at as usize];
        }
        let Some(done) = above.pop() else { break };
        active[nodes[done as usize].symbol.index()] -= 1;
        at = next[done as usize];
    }
}

impl Node {
    // occupies index 0 so that a path id indexes the table directly.
    pub const ROOT: Self = Self {
        parent: PathId::ROOT,
        symbol: SymbolId(u32::MAX),
        depth: 0,
        outermost: false,
    };
}
