//! The optional sampled-frame site table. A physical path refers to a
//! frame site; a site refers to one logical symbol and optional source or inline evidence.
use crate::SymbolId;
use crate::hash::Seeded;
use std::collections::HashMap;

/// One physical frame site, distinct from its logical symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FrameId(pub(crate) u32);

impl FrameId {
    #[inline]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

const INLINE: u32 = 1 << 31;
pub(crate) const MAX_SITE_FILE_ID: usize = (INLINE - 1) as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Site {
    pub symbol: SymbolId,
    // The site table is bounded (500,000 entries by default). File IDs
    // additionally cannot use the high bit, which records inline evidence.
    file_and_inline: u32,
    pub line: u32,
}

impl Site {
    pub fn new(symbol: SymbolId, file: u32, line: u32, recorded_inlined: bool) -> Self {
        debug_assert!(file < INLINE);
        Self {
            symbol,
            file_and_inline: file | if recorded_inlined { INLINE } else { 0 },
            line: if file == 0 { 0 } else { line },
        }
    }

    pub fn file(self) -> u32 {
        self.file_and_inline & (INLINE - 1)
    }

    pub fn recorded_inlined(self) -> bool {
        self.file_and_inline & INLINE != 0
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Sites {
    pub frames: Vec<Site>,
    pub files: Vec<Box<str>>,
}

pub(crate) struct SiteBuilder {
    frames: Vec<Site>,
    ids: HashMap<Site, FrameId, Seeded>,
    files: HashMap<Box<str>, u32, Seeded>,
}

impl SiteBuilder {
    pub fn new(symbols: usize) -> Self {
        let mut builder = Self {
            frames: Vec::new(),
            ids: HashMap::with_hasher(Seeded::new()),
            files: HashMap::with_hasher(Seeded::new()),
        };
        for i in 0..symbols {
            builder.intern(Site::new(SymbolId(u32::try_from(i).unwrap()), 0, 0, false));
        }
        builder
    }

    pub fn file(&self, file: &str) -> Option<u32> {
        if file.is_empty() {
            Some(0)
        } else {
            self.files.get(file).copied()
        }
    }

    pub fn source_files_full(&self) -> bool {
        self.files.len() >= MAX_SITE_FILE_ID
    }

    pub fn add_file(&mut self, file: &str) -> u32 {
        debug_assert!(!self.source_files_full());
        let id = u32::try_from(self.files.len() + 1).unwrap();
        self.files.insert(file.into(), id);
        id
    }

    pub fn get(&self, site: Site) -> Option<FrameId> {
        self.ids.get(&site).copied()
    }

    pub fn by_id(&self, id: FrameId) -> Option<Site> {
        self.frames.get(id.index()).copied()
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn intern(&mut self, site: Site) -> FrameId {
        let id = FrameId(u32::try_from(self.frames.len()).unwrap());
        self.frames.push(site);
        self.ids.insert(site, id);
        id
    }

    pub fn finish(self) -> Sites {
        let mut files = vec![Box::<str>::default(); self.files.len() + 1];
        for (file, id) in self.files {
            files[id as usize] = file;
        }
        Sites {
            frames: self.frames,
            files,
        }
    }
}

/// An interned observed source file. Definition paths need not have one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceFileId(pub(crate) u32);

impl SourceFileId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// The logical symbol, effective source location and recorded inline evidence of a physical frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSite<'a> {
    pub symbol: SymbolId,
    /// Present for an observed file from the sampled-site table.
    pub source_file: Option<SourceFileId>,
    pub file: &'a str,
    pub line: u32,
    /// Positive inline evidence supplied by the recording. False is unknown.
    pub recorded_inlined: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_site_keeps_file_line_and_inline_evidence_distinct() {
        assert_eq!(std::mem::size_of::<Site>(), 12);
        for file in [0, 1, INLINE - 1] {
            let a = Site::new(SymbolId(42), file, u32::MAX, false);
            let b = Site::new(SymbolId(42), file, u32::MAX, true);
            assert_ne!(a, b);
            assert_eq!(a.file(), file);
            assert_eq!(b.file(), file);
            assert_eq!(a.line, if file == 0 { 0 } else { u32::MAX });
            assert_eq!(a.line, b.line);
            assert!(!a.recorded_inlined());
            assert!(b.recorded_inlined());
        }
    }
}
