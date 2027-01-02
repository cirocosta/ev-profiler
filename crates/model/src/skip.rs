//! Call paths with some of their frames left out.

use crate::hash::Seeded;
use crate::path::{Node, logical_paths, mark_outermost};
use crate::site::{FrameId, Site};
use crate::{PathId, Profile, Symbol, SymbolId, SymbolOrigin};
use std::collections::HashMap;

/// The function that a path of a recording leads to when none of its
/// frames is left. The recording had a stack there, which `[no stack]`
/// would deny.
pub const SKIPPED: &str = "[skipped]";

/// The call paths of a recording without some of its functions, and
/// which of them each path of the recording became.
#[derive(Debug)]
pub struct Shortened {
    table: Profile,
    // by the index of a path of the recording.
    paths: Vec<PathId>,
    // one flag for each symbol of the recording.
    skipped: Vec<bool>,
}

impl Shortened {
    /// The functions and the call paths that are left. It has no
    /// tracks: the paths of the samples are those of the recording.
    #[inline]
    pub fn table(&self) -> &Profile {
        &self.table
    }

    /// What a path of the recording became. Only the root becomes the
    /// root: a path that lost all of its frames is one of `[skipped]`.
    #[inline]
    pub fn path(&self, recorded: PathId) -> PathId {
        self.paths[recorded.index()]
    }

    /// Whether a function of the recording was left out.
    #[inline]
    pub fn skips(&self, recorded: SymbolId) -> bool {
        self.skipped[recorded.index()]
    }

    /// How many functions of the recording were left out.
    pub fn functions(&self) -> usize {
        self.skipped.iter().filter(|&&skipped| skipped).count()
    }
}

impl Profile {
    /// Leave every frame of the functions that match out of every call
    /// path. The frames around one that is left out become neighbors,
    /// and paths that are then the same are one path. `None` when no
    /// function matches: the paths are then those of the recording.
    pub fn without_frames(&self, matches: impl Fn(&Symbol) -> bool) -> Option<Shortened> {
        let skipped: Vec<bool> = self.symbols.iter().map(matches).collect();
        if !skipped.contains(&true) {
            return None;
        }
        let mut nodes = vec![Node::ROOT];
        let mut paths = Vec::with_capacity(self.nodes.len());
        paths.push(PathId::ROOT);
        let mut ids = HashMap::<u64, PathId, Seeded>::with_hasher(Seeded::new());
        // parents come first, here and in what is made.
        for node in &self.nodes[1..] {
            let parent = paths[node.parent.index()];
            if skipped[self.logical_symbol(node.frame).index()] {
                paths.push(parent);
                continue;
            }
            let key = u64::from(parent.0) << 32 | u64::from(node.frame.0);
            let id = *ids.entry(key).or_insert_with(|| {
                let id = PathId::from_index(nodes.len());
                nodes.push(Node {
                    parent,
                    frame: node.frame,
                    depth: nodes[parent.index()].depth + 1,
                    outermost: false,
                });
                id
            });
            paths.push(id);
        }
        drop(ids);
        let mut symbols = self.symbols.clone();
        let mut sites = self.sites.clone();
        if paths[1..].contains(&PathId::ROOT) {
            let symbol = SymbolId(u32::try_from(symbols.len()).expect("the symbol limit fits u32"));
            symbols.push(Symbol {
                name: SKIPPED.into(),
                origin: SymbolOrigin::Skipped,
                ..Symbol::default()
            });
            let frame = match &mut sites {
                Some(sites) => {
                    sites.frames.push(Site::new(symbol, 0, 0, false));
                    FrameId(u32::try_from(sites.frames.len() - 1).expect("the site limit fits u32"))
                }
                None => FrameId(symbol.0),
            };
            let id = PathId::from_index(nodes.len());
            nodes.push(Node {
                parent: PathId::ROOT,
                frame,
                depth: 1,
                outermost: false,
            });
            for path in &mut paths[1..] {
                if *path == PathId::ROOT {
                    *path = id;
                }
            }
        }
        let logical = if let Some(table) = &sites {
            mark_outermost(&mut nodes, symbols.len(), |id| {
                table.frames[id.index()].symbol
            });
            logical_paths(&nodes, table, symbols.len())
        } else {
            mark_outermost(&mut nodes, symbols.len(), |id| SymbolId(id.0));
            None
        };
        Some(Shortened {
            table: Profile {
                format: self.format,
                tracks: Vec::new(),
                go_mark_tasks: Vec::new(),
                draws: Vec::new(),
                presentation_source: None,
                multi_presentation: None,
                notes: Vec::new(),
                pprof: None,
                images: None,
                sample_period_ns: None,
                preferred: None,
                origin: self.origin,
                duration: self.duration,
                symbols,
                sites,
                logical,
                labels: Vec::new(),
                nodes,
            },
            paths,
            skipped,
        })
    }
}
