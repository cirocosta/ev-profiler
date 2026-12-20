//! Call paths as a tree. A path is its parent path plus one symbol, so a
//! deep stack shared by many samples is stored once.

use crate::SymbolId;

#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq, Ord, PartialOrd)]
pub struct PathId(pub(crate) u32);

impl PathId {
    /// The empty path, above every outermost caller.
    pub const ROOT: Self = Self(0);

    pub fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Node {
    pub parent: PathId,
    pub symbol: SymbolId,
    pub depth: u16,
}

impl Node {
    // occupies index 0 so that a path id indexes the table directly.
    pub const ROOT: Self = Self {
        parent: PathId::ROOT,
        symbol: SymbolId(u32::MAX),
        depth: 0,
    };
}
