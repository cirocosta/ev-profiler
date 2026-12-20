//! A place in a table that may also be no place.

use std::num::NonZeroU32;

/// A row of a table that has fewer than `u32::MAX` rows. A decoder keeps
/// millions of rows that may or may not name another row, and
/// `Option<Index>` is as small as the number alone: no number has to
/// stand for "none".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Index(NonZeroU32);

impl Index {
    /// `None` for `u32::MAX`, which the bounds of every table rule out.
    #[inline]
    pub fn new(row: u32) -> Option<Self> {
        row.checked_add(1).and_then(NonZeroU32::new).map(Self)
    }

    #[inline]
    pub fn get(self) -> usize {
        (self.0.get() - 1) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_optional_index_is_four_bytes() {
        assert_eq!(size_of::<Option<Index>>(), size_of::<u32>());
        for row in [0, 1, 4_000_000, u32::MAX - 1] {
            assert_eq!(Index::new(row).map(Index::get), Some(row as usize));
        }
        assert_eq!(Index::new(u32::MAX), None);
    }
}
