//! Functions and named events, interned once per recording.

use crate::hash::Seeded;
use std::collections::HashMap;
use std::hash::BuildHasher;

#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq, Ord, PartialOrd)]
pub struct SymbolId(pub(crate) u32);

impl SymbolId {
    #[inline]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// How the importer obtained a symbol's name. A literal function name
/// can look exactly like a synthesized address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SymbolOrigin {
    #[default]
    Named,
    Absolute,
    /// File offset with the complete build ID recorded by pprof.
    BuildOffset,
    /// No name of the recording: [`crate::SKIPPED`], which stands for
    /// the stacks that lost all of their frames. No importer gives it.
    Skipped,
}

/// A function or a named event. An empty `module` or `file`, or a zero
/// `line`, means that the recording did not say.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Symbol {
    pub name: Box<str>,
    /// the binary image, library, script or event category.
    pub module: Box<str>,
    /// where the function is defined, when known.
    pub file: Box<str>,
    pub line: u32,
    pub origin: SymbolOrigin,
}

/// A symbol as an importer sees it, before interning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SymbolRef<'a> {
    pub name: &'a str,
    pub module: &'a str,
    pub file: &'a str,
    pub line: u32,
    pub origin: SymbolOrigin,
}

impl<'a> SymbolRef<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn module(mut self, module: &'a str) -> Self {
        self.module = module;
        self
    }

    #[must_use]
    pub fn file(mut self, file: &'a str, line: u32) -> Self {
        self.file = file;
        self.line = line;
        self
    }

    pub(crate) fn bytes(&self) -> usize {
        self.name.len() + self.module.len() + self.file.len()
    }
}

impl Symbol {
    fn is(&self, other: &SymbolRef<'_>) -> bool {
        *self.name == *other.name
            && same(&self.module, other.module)
            && same(&self.file, other.file)
            && self.line == other.line
            && self.origin == other.origin
    }
}

/// Whether two texts that are often empty are equal. An empty `Box<str>`
/// has no memory behind it, and points at address 1. The `memcmp` that
/// glibc picks for AVX-512 loads from there even for no bytes: the mask
/// hides the fault, but a processor can take 90 ns to find that out.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && (a.is_empty() || a == b)
}

const END: u32 = u32::MAX;

/// Lookups hash the borrowed fields, so a hit allocates nothing. Symbols
/// with the same hash form a chain through `next`.
pub(crate) struct Interner {
    pub symbols: Vec<Symbol>,
    // equal symbols from different source files of one import.
    discriminators: Vec<Option<u32>>,
    heads: HashMap<u64, u32, Seeded>,
    next: Vec<u32>,
    names: Seeded,
}

impl Interner {
    pub fn new() -> Self {
        Self {
            symbols: Vec::new(),
            discriminators: Vec::new(),
            heads: HashMap::with_hasher(Seeded::new()),
            next: Vec::new(),
            names: Seeded::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.symbols.len()
    }

    pub fn finish(self) -> Vec<Symbol> {
        self.symbols
    }

    /// The id of an equal symbol, or the hash to insert it under.
    pub fn find(
        &self,
        symbol: &SymbolRef<'_>,
        discriminator: Option<u32>,
    ) -> Result<SymbolId, u64> {
        let hash = self.names.hash_one((symbol, discriminator));
        let mut at = self.heads.get(&hash).copied().unwrap_or(END);
        while at != END {
            let i = at as usize;
            if self.discriminators[i] == discriminator && self.symbols[i].is(symbol) {
                return Ok(SymbolId(at));
            }
            at = self.next[i];
        }
        Err(hash)
    }

    pub fn insert(
        &mut self,
        hash: u64,
        symbol: &SymbolRef<'_>,
        discriminator: Option<u32>,
    ) -> SymbolId {
        let id = u32::try_from(self.symbols.len()).expect("the symbol limit fits u32");
        self.symbols.push(Symbol {
            name: symbol.name.into(),
            module: symbol.module.into(),
            file: symbol.file.into(),
            line: symbol.line,
            origin: symbol.origin,
        });
        self.discriminators.push(discriminator);
        self.next.push(self.heads.insert(hash, id).unwrap_or(END));
        SymbolId(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_field_equals_only_an_empty_field() {
        let texts = ["", "a", "b", "ab"];
        for module in texts {
            for file in texts {
                let mut interner = Interner::new();
                let symbol = SymbolRef {
                    module,
                    file,
                    ..SymbolRef::new("f")
                };
                let hash = interner.find(&symbol, None).unwrap_err();
                interner.insert(hash, &symbol, None);
                assert_eq!(interner.find(&symbol, None), Ok(SymbolId(0)));
                for other_module in texts {
                    for other_file in texts {
                        let other = SymbolRef {
                            module: other_module,
                            file: other_file,
                            ..symbol
                        };
                        assert_eq!(
                            interner.symbols[0].is(&other),
                            (module, file) == (other_module, other_file),
                        );
                    }
                }
            }
        }
    }
}
