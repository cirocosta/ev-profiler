//! The optional sampled-frame site table. A physical path refers to a
//! frame site; a site refers to one logical symbol and optional source.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Site {
    pub symbol: SymbolId,
    pub file: u32,
    pub line: u32,
}

#[derive(Debug)]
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
            builder.intern(Site {
                symbol: SymbolId(u32::try_from(i).unwrap()),
                file: 0,
                line: 0,
            });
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

    pub fn add_file(&mut self, file: &str) -> u32 {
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

/// The logical symbol and effective source location of a physical frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSite<'a> {
    pub symbol: SymbolId,
    /// Present for an observed file from the sampled-site table.
    pub source_file: Option<SourceFileId>,
    pub file: &'a str,
    pub line: u32,
}
