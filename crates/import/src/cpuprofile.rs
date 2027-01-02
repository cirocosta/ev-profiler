//! A V8 `.cpuprofile`, and the same profile carried by trace events.
//!
//! A profile is a tree of call frames and a list of samples that name
//! tree nodes. A trace delivers it in chunks, so [`CpuProfile`] collects
//! nodes and samples first and checks the tree only when all of them are
//! in.

use crate::budget::Budget;
use crate::demangle::demangle;
use crate::error::Flaw;
use crate::index::Index;
use crate::json::{Json, ValueKind, scaled, whole};
use evp_model::{
    BuildError, Builder, Kind, Limits, PathId, Profile, SymbolId, SymbolRef, TrackSpec, Unit,
};
use std::collections::HashMap;
use std::mem::take;

pub(crate) const FORMAT: &str = "cpuprofile";

/// the parts that positional errors name.
const PROFILE: &str = "CPU profile";
const NODES: &str = "CPU nodes";
const CHILDREN: &str = "CPU children";
const SAMPLES: &str = "CPU samples";
const DELTAS: &str = "CPU timeDeltas";
const CHUNK: &str = "CPU profile chunk";

/// What one profile may hold, over all its chunks.
const MAX_NODES: usize = 2_000_000;
const _: () = assert!(MAX_NODES <= u32::MAX as usize);
const MAX_LINKS: usize = 2_000_000;
const MAX_SAMPLES: usize = 4_000_000;

const MISSING: &str = "a CPU profile sample or link names a node that is not in the profile";
const MISMATCH: &str = "CPU timeDeltas do not match samples: there must be one per sample";
const CYCLE: &str = "cycle in the CPU profile tree: a node is its own ancestor";
const RANGE: &str = "a CPU sample falls outside the clock range that can be held";
const TIME: &str = "a CPU profile startTime or endTime is negative, not a number or too large";

/// The states of a node while [`CpuProfile::link_nodes`] looks for rings.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Unknown,
    /// the walk that is under way passed the node.
    OnWalk,
    ReachesRoot,
}

/// microseconds as written, to whole nanoseconds. A sign is
/// refused, also on zero.
pub(crate) fn micros_to_nanos(text: &str) -> Option<u64> {
    match scaled(text, 3)? {
        (false, ns) => Some(ns),
        (true, _) => None,
    }
}

/// A node id: an integer from 0 to 4,294,967,295.
fn node_id(json: &mut Json<'_>) -> Result<u32, Flaw> {
    json.peek()?;
    let at = json.offset();
    u32::try_from(json.unsigned()?).map_err(|_| json.invalid_at(at))
}

/// The next node id of an array, or `None` when the array is closed.
fn next_node_id(json: &mut Json<'_>) -> Result<Option<u32>, Flaw> {
    let before = json.clone();
    let Some(id) = json.unsigned_element()? else {
        return Ok(None);
    };
    if let Ok(id) = u32::try_from(id) {
        return Ok(Some(id));
    }
    // the place of the number, which the reader has passed.
    *json = before;
    json.element()?;
    node_id(json).map(Some)
}

/// a hit count or a delta is whole in any spelling: `10.0` and
/// `1e1` are 10. A delta may be negative, because V8 can write samples
/// slightly out of order.
fn whole_number(json: &mut Json<'_>, signed: bool) -> Result<i128, Flaw> {
    json.peek()?;
    let at = json.offset();
    match whole(json.number()?) {
        Some((false, value)) => Ok(i128::from(value)),
        Some((true, value)) if signed => Ok(-i128::from(value)),
        _ => Err(json.invalid_at(at)),
    }
}

/// the time of each sample in nanoseconds,
/// and whether it lies before `start` or after `end`. `None` for a time
/// that 64 bits cannot hold.
fn times(
    deltas: &[i64],
    start: u64,
    end: Option<u64>,
) -> impl Iterator<Item = Option<(u64, bool)>> {
    let mut sum = 0i128;
    deltas.iter().map(move |&delta| {
        // 4,000,000 deltas of 64 bits cannot overflow the sum.
        sum += i128::from(delta) * 1000;
        let at = u64::try_from(i128::from(start) + sum).ok()?;
        Some((at, sum < 0 || end.is_some_and(|end| at > end)))
    })
}

/// The members of one profile object, set aside. When a member comes
/// twice the last one counts.
#[derive(Default)]
pub(crate) struct Members<'a> {
    nodes: Option<Json<'a>>,
    samples: Option<Json<'a>>,
    deltas: Option<Json<'a>>,
    start: Option<Json<'a>>,
    end: Option<Json<'a>>,
}

impl<'a> Members<'a> {
    /// Take the value of member `key`, or pass over it. A member that is
    /// null is absent.
    fn take(&mut self, key: &str, json: &mut Json<'a>) -> Result<(), Flaw> {
        let slot = match key {
            "nodes" => &mut self.nodes,
            "samples" => &mut self.samples,
            "timeDeltas" => &mut self.deltas,
            "startTime" => &mut self.start,
            "endTime" => &mut self.end,
            _ => return json.skip(),
        };
        *slot = json.nullable_raw()?;
        Ok(())
    }

    /// `startTime` and `endTime` in nanoseconds.
    pub fn time_range(&self) -> Result<(Option<u64>, Option<u64>), Flaw> {
        let time = |member: &Option<Json<'_>>| {
            let Some(mut json) = member.clone() else {
                return Ok(None);
            };
            if json.peek()? != ValueKind::Number {
                return Err(Flaw::from(TIME));
            }
            micros_to_nanos(json.number()?)
                .map(Some)
                .ok_or(Flaw::from(TIME))
        };
        let (start, end) = (time(&self.start)?, time(&self.end)?);
        if let (Some(start), Some(end)) = (start, end)
            && end < start
        {
            return Err("CPU profile endTime precedes startTime".into());
        }
        Ok((start, end))
    }
}

/// What the profiles of one file held, for its notes.
#[derive(Default)]
pub(crate) struct Stats {
    samples: u128,
    idle: u128,
    outside: u64,
}

impl Stats {
    pub fn notes(&self, notes: &mut Vec<String>) {
        if self.outside > 0 {
            notes.push(format!(
                "CPU samples before startTime or after endTime ({}). They are kept at their \
                 own times",
                self.outside
            ));
        }
        // `(idle)` stays an ordinary frame, so the totals match what other
        // tools show for the file. the note says how much of it there is.
        if self.idle > 0 {
            notes.push(format!(
                "{} of {} CPU samples are in (idle), where the thread ran nothing. They count \
                 like any other sample",
                self.idle, self.samples
            ));
        }
    }
}

struct Node {
    /// the position of the parent node. a root has none.
    parent: Option<Index>,
    symbol: SymbolId,
    /// the call path down to this node, once a sample needed it.
    path: PathId,
    /// `hitCount`, and in the end the weight of the node.
    weight: u64,
    idle: bool,
}

/// Keep the insertion-ordered prefix of IDs from 1 implicit. Once
/// that prefix ends, store only the remaining IDs in the map.
#[derive(Default)]
struct Positions {
    prefix: u32,
    extra: HashMap<u32, u32>,
}

impl Positions {
    fn insert(&mut self, id: u32, position: u32) -> bool {
        if self.prefix == position && id == position + 1 {
            self.prefix += 1;
            true
        } else if (1..=self.prefix).contains(&id) {
            false
        } else {
            self.extra.insert(id, position).is_none()
        }
    }

    fn get(&self, id: u32) -> Option<u32> {
        if (1..=self.prefix).contains(&id) {
            Some(id - 1)
        } else {
            self.extra.get(&id).copied()
        }
    }
}

/// The nodes and samples of one profile, from one file or from the
/// chunks of a trace in the order they apply.
pub(crate) struct CpuProfile {
    /// how many more nodes, links and samples may come.
    node_budget: Budget,
    link_budget: Budget,
    sample_budget: Budget,
    nodes: Vec<Node>,
    /// Node ID to position in `nodes`, including sparse IDs.
    positions: Positions,
    /// `children`: the position of the parent and the id of the child.
    child_links: Vec<(u32, u32)>,
    /// `parent`: the position of the child and the id of the parent.
    parent_links: Vec<(u32, u32)>,
    /// node ids, then node positions once the tree is checked.
    samples: Vec<u32>,
    /// microseconds, one per sample when the profile is timed.
    deltas: Vec<i64>,
    /// whether the chunks that carry samples carry deltas.
    timed: Option<bool>,
    /// positions, reused by every walk towards the root.
    walk: Vec<usize>,
}

impl Default for CpuProfile {
    fn default() -> Self {
        Self::new(MAX_NODES)
    }
}

impl CpuProfile {
    fn new(max_nodes: usize) -> Self {
        Self {
            node_budget: Budget::new(max_nodes, "CPU profile nodes"),
            link_budget: Budget::new(MAX_LINKS, "CPU node links"),
            sample_budget: Budget::new(MAX_SAMPLES, "CPU profile samples"),
            nodes: Vec::new(),
            positions: Positions::default(),
            child_links: Vec::new(),
            parent_links: Vec::new(),
            samples: Vec::new(),
            deltas: Vec::new(),
            timed: None,
            walk: Vec::new(),
        }
    }

    /// the symbol of a call frame, and
    /// whether it is V8's `(idle)`.
    fn call_frame(builder: &mut Builder, json: &mut Json<'_>) -> Result<(SymbolId, bool), Flaw> {
        json.peek()?;
        let at = json.offset();
        let (mut name, mut url, mut line, mut script) = (None, None, None, None);
        json.object()?;
        while let Some(key) = json.key()? {
            match &*key {
                // required: null is not absent here.
                "functionName" => name = Some(json.raw()?),
                "url" => url = json.nullable_raw()?,
                "lineNumber" => line = json.nullable_raw()?,
                "scriptId" => script = json.nullable_raw()?,
                _ => json.skip()?,
            }
        }
        let Some(mut name) = name else {
            return Err(json.invalid_at(at));
        };
        let name = name.string()?;
        let url = url.map_or(Ok("".into()), |mut url| url.string())?;
        let mut file = url;
        // a script without a url is known only by its id, and 0 is the
        // id of no script.
        if file.is_empty()
            && let Some(mut script) = script
        {
            let id = match script.peek()? {
                ValueKind::String => script.string()?,
                ValueKind::Number => script.number()?.into(),
                _ => "".into(),
            };
            if !matches!(&*id, "" | "0") {
                file = format!("script {id}").into();
            }
        }
        // the line counts from 0, and -1 says that it is not known.
        let line = match line {
            Some(mut line) => {
                let at = line.offset();
                let zero_based = i32::try_from(line.integer()?);
                let zero_based = zero_based.map_err(|_| line.invalid_at(at))?;
                u32::try_from(zero_based).map_or(0, |line| line + 1)
            }
            None => 0,
        };
        let shown = if name.trim().is_empty() {
            "(anonymous)".into()
        } else {
            demangle(&name)
        };
        let symbol = builder.symbol(SymbolRef::new(&shown).file(&file, line))?;
        Ok((symbol, name == "(idle)"))
    }

    /// the `nodes` array of a file or of one chunk.
    fn nodes(&mut self, builder: &mut Builder, mut json: Json<'_>) -> Result<(), Flaw> {
        json.array()?;
        while json.element()? {
            self.node_budget.take(1)?;
            let position = u32::try_from(self.nodes.len()).expect("the node budget fits u32");
            json.peek()?;
            let at = json.offset();
            // a member is read once the node has ended, so only
            // the last of its name is.
            let (mut node, mut frame) = (None, None);
            let (mut children, mut parent, mut hits) = (None, None, None);
            json.object()?;
            while let Some(key) = json.key()? {
                match &*key {
                    // required: null is not absent here.
                    "id" => node = Some(json.raw()?),
                    "callFrame" => frame = Some(json.raw()?),
                    "children" => children = json.nullable_raw()?,
                    "parent" => parent = json.nullable_raw()?,
                    "hitCount" => hits = json.nullable_raw()?,
                    _ => json.skip()?,
                }
            }
            let (Some(mut node), Some(mut frame)) = (node, frame) else {
                return Err(json.invalid_at(at));
            };
            if !self.positions.insert(node_id(&mut node)?, position) {
                return Err("duplicate CPU node id".into());
            }
            let (symbol, idle) = Self::call_frame(builder, &mut frame)?;
            if let Some(children) = children {
                self.children(position, children.named(CHILDREN))?;
            }
            if let Some(mut parent) = parent {
                self.parent_links.push((position, node_id(&mut parent)?));
            }
            let weight = match hits {
                Some(mut hits) => {
                    u64::try_from(whole_number(&mut hits, false)?).map_err(|_| hits.invalid())?
                }
                None => 0,
            };
            self.nodes.push(Node {
                parent: None,
                symbol,
                path: PathId::ROOT,
                weight,
                idle,
            });
        }
        Ok(())
    }

    fn children(&mut self, parent: u32, mut json: Json<'_>) -> Result<(), Flaw> {
        json.array()?;
        while let Some(child) = next_node_id(&mut json)? {
            self.link_budget.take(1)?;
            self.child_links.push((parent, child));
        }
        Ok(())
    }

    /// the `samples` array of a file or of one chunk: node ids. Gives
    /// how many were read.
    fn samples(&mut self, mut json: Json<'_>) -> Result<usize, Flaw> {
        let before = self.samples.len();
        json.array()?;
        while let Some(node) = next_node_id(&mut json)? {
            self.sample_budget.take(1)?;
            self.samples.push(node);
        }
        Ok(self.samples.len() - before)
    }

    /// the `timeDeltas` array: whole microseconds, one per sample. Gives
    /// how many were read.
    fn deltas(&mut self, mut json: Json<'_>) -> Result<usize, Flaw> {
        let before = self.deltas.len();
        json.array()?;
        loop {
            let waiting = self.deltas.len() < self.samples.len();
            if waiting && let Some(delta) = json.few_element() {
                // a few digits are far below the sign.
                self.deltas.push(delta.cast_signed());
                continue;
            }
            if !json.element()? {
                break;
            }
            // no sample can be waiting for this one.
            if !waiting {
                return Err(MISMATCH.into());
            }
            json.peek()?;
            let at = json.offset();
            let delta = i64::try_from(whole_number(&mut json, true)?);
            self.deltas.push(delta.map_err(|_| json.invalid_at(at))?);
        }
        Ok(self.deltas.len() - before)
    }

    /// Add the nodes and samples of a file, or of one chunk of a trace.
    /// `beside` is the `timeDeltas` a chunk carries next to its profile
    /// object. It is used before the one inside the object.
    fn add(
        &mut self,
        builder: &mut Builder,
        members: &Members<'_>,
        beside: Option<&Json<'_>>,
    ) -> Result<(), Flaw> {
        if let Some(nodes) = &members.nodes {
            self.nodes(builder, nodes.clone().named(NODES))?;
        }
        let samples = match &members.samples {
            Some(samples) => self.samples(samples.clone().named(SAMPLES))?,
            None => 0,
        };
        let deltas = beside.or(members.deltas.as_ref());
        if let Some(deltas) = deltas
            && self.deltas(deltas.clone().named(DELTAS))? != samples
        {
            return Err(MISMATCH.into());
        }
        // the chunks agree on whether samples have a time.
        if samples > 0 && *self.timed.get_or_insert(deltas.is_some()) != deltas.is_some() {
            return Err(MISMATCH.into());
        }
        Ok(())
    }

    /// add what the `args` of a trace event carry.
    /// Gives the members of its profile object, for their times.
    pub fn add_chunk<'a>(
        &mut self,
        builder: &mut Builder,
        args: &Json<'a>,
    ) -> Result<Members<'a>, Flaw> {
        let mut args = args.clone().named(CHUNK);
        let whole = args.clone();
        let mut data = None;
        args.object()?;
        while let Some(key) = args.key()? {
            if key == "data" {
                data = args.nullable_raw()?;
            } else {
                args.skip()?;
            }
        }
        let Some(mut data) = data else {
            return Err(whole.invalid());
        };
        let (mut profile, mut beside) = (None, None);
        data.object()?;
        while let Some(key) = data.key()? {
            match &*key {
                "cpuProfile" => profile = data.nullable_raw()?,
                "timeDeltas" => beside = data.nullable_raw()?,
                _ => data.skip()?,
            }
        }
        let mut members = Members::default();
        if let Some(mut profile) = profile {
            profile.object()?;
            while let Some(key) = profile.key()? {
                members.take(&key, &mut profile)?;
            }
        }
        self.add(builder, &members, beside.as_ref())?;
        Ok(members)
    }

    /// turn the links into one parent per node and check
    /// that the nodes are one tree.
    fn link_nodes(&mut self) -> Result<(), Flaw> {
        let Self {
            nodes,
            positions,
            parent_links,
            child_links,
            walk,
            ..
        } = self;
        let find = |id: u32| positions.get(id).ok_or(Flaw::from(MISSING));
        let mut attach = |child: u32, parent: u32| {
            let slot = &mut nodes[child as usize].parent;
            let parent = Index::new(parent);
            if slot.is_some() && *slot != parent {
                return Err(Flaw::from("a CPU profile node has two parents"));
            }
            *slot = parent;
            Ok(())
        };
        for &(child, parent) in &*parent_links {
            attach(child, find(parent)?)?;
        }
        for &(parent, child) in &*child_links {
            attach(find(child)?, parent)?;
        }
        match nodes.iter().filter(|node| node.parent.is_none()).count() {
            // every node has a parent, so the links close a ring.
            0 if !nodes.is_empty() => return Err(CYCLE.into()),
            0 | 1 => {}
            _ => return Err("disconnected CPU profile nodes: more than one has no parent".into()),
        }
        // with one root, a node that does not reach it is on a ring or
        // below one. each node is walked once, and nothing recurses.
        let mut reach = vec![Reach::Unknown; nodes.len()];
        for first in 0..nodes.len() {
            let mut at = first;
            while reach[at] != Reach::ReachesRoot {
                if reach[at] == Reach::OnWalk {
                    return Err(CYCLE.into());
                }
                reach[at] = Reach::OnWalk;
                walk.push(at);
                let Some(parent) = nodes[at].parent else {
                    break;
                };
                at = parent.get();
            }
            for at in walk.drain(..) {
                reach[at] = Reach::ReachesRoot;
            }
        }
        Ok(())
    }

    /// the call path of a node. Paths are made on demand,
    /// from the nearest ancestor that has one, so each node is extended
    /// once. The model refuses a path that is too long, whatever the
    /// order of the nodes, and only when a sample or a hit count needs it:
    /// a branch that is too deep and never sampled is not refused.
    fn path(&mut self, builder: &mut Builder, node: usize) -> Result<PathId, BuildError> {
        self.walk.clear();
        let mut at = node;
        let mut path = loop {
            let node = &self.nodes[at];
            if node.path != PathId::ROOT {
                break node.path;
            }
            self.walk.push(at);
            let Some(parent) = node.parent else {
                break PathId::ROOT;
            };
            at = parent.get();
        };
        while let Some(at) = self.walk.pop() {
            let node = &mut self.nodes[at];
            path = builder.push(path, node.symbol)?;
            node.path = path;
        }
        Ok(path)
    }

    /// Check the profile and write it to one track of `builder`, which
    /// is made from `spec` with the kind the profile has. Gives false,
    /// and makes no track, when the profile holds no samples and no
    /// positive hit count. `start` is where the deltas
    /// count from.
    pub fn finish(
        mut self,
        builder: &mut Builder,
        mut spec: TrackSpec<'_>,
        start: u64,
        end: Option<u64>,
        stats: &mut Stats,
    ) -> Result<bool, Flaw> {
        self.link_nodes()?;
        // a sample that names no node is refused in every mode.
        for sample in &mut self.samples {
            *sample = self.positions.get(*sample).ok_or(MISSING)?;
        }
        // all links and node IDs have been resolved. release decoder-only
        // lookup storage before constructing the model paths and samples.
        self.child_links = Vec::new();
        self.parent_links = Vec::new();
        self.positions = Positions::default();
        // timed: with deltas every sample is a point of weight 1, and the
        // hit counts are not read.
        if !self.samples.is_empty() && self.timed == Some(true) {
            let (samples, deltas) = (take(&mut self.samples), take(&mut self.deltas));
            // nothing is written before every time is known to fit.
            let mut outside = 0;
            for time in times(&deltas, start, end) {
                outside += u64::from(time.ok_or(RANGE)?.1);
            }
            stats.outside += outside;
            let track = builder.track(spec)?;
            for (time, node) in times(&deltas, start, end).zip(samples) {
                let (at, _) = time.ok_or(RANGE)?;
                let path = self.path(builder, node as usize)?;
                builder.point(track, at, 1, path)?;
                stats.idle += u128::from(self.nodes[node as usize].idle);
                stats.samples += 1;
            }
            return Ok(true);
        }
        // samples replace the hit counts.
        if !self.samples.is_empty() {
            self.nodes.iter_mut().for_each(|node| node.weight = 0);
            for node in take(&mut self.samples) {
                self.nodes[node as usize].weight += 1;
            }
        }
        if self.nodes.iter().all(|node| node.weight == 0) {
            return Ok(false);
        }
        // one sample per node with a weight, in file order.
        spec.kind = Kind::Aggregate;
        let track = builder.track(spec)?;
        for at in 0..self.nodes.len() {
            let Node { weight, idle, .. } = self.nodes[at];
            if weight > 0 {
                let path = self.path(builder, at)?;
                builder.add(track, weight, path)?;
                stats.samples += u128::from(weight);
                stats.idle += u128::from(if idle { weight } else { 0 });
            }
        }
        Ok(true)
    }
}

pub(crate) fn read(json: Json<'_>, limits: Limits) -> Result<Profile, Flaw> {
    decode(json, limits, MAX_NODES)
}

fn decode(json: Json<'_>, limits: Limits, max_nodes: usize) -> Result<Profile, Flaw> {
    // the decoder finds its members itself, since a caller may name the
    // format, and reads the document to its end: only whitespace may
    // follow the object.
    let mut json = json.named(PROFILE);
    let mut members = Members::default();
    json.object()?;
    while let Some(key) = json.key()? {
        members.take(&key, &mut json)?;
    }
    json.end()?;
    let mut builder = Builder::with_limits(FORMAT, limits);
    let mut cpu = CpuProfile::new(max_nodes);
    cpu.add(&mut builder, &members, None)?;
    // a file without startTime starts at 0.
    let (start, end) = members.time_range()?;
    let spec = TrackSpec::new("JavaScript", Kind::Points, Unit::Samples);
    let mut stats = Stats::default();
    if !cpu.finish(&mut builder, spec, start.unwrap_or(0), end, &mut stats)? {
        // a file that holds nothing is refused. inside a trace the same
        // profile is only counted.
        return Err("the CPU profile has no samples and no positive hit counts".into());
    }
    let mut notes = Vec::new();
    stats.notes(&mut notes);
    for note in notes {
        builder.note(note);
    }
    Ok(builder.finish()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_prefix_remains_implicit_after_sparse_ids() {
        let mut positions = Positions::default();
        for id in 1..=1024 {
            assert!(positions.insert(id, id - 1));
        }
        assert_eq!(positions.prefix, 1024);
        assert!(positions.extra.is_empty());
        assert_eq!(positions.get(0), None);
        assert_eq!(positions.get(1025), None);
        assert!(!positions.insert(42, 1024));
        assert_eq!(positions.prefix, 1024);
        assert!(positions.extra.is_empty());
        assert!(positions.insert(0, 1024));
        assert_eq!(positions.prefix, 1024);
        assert_eq!(positions.extra.len(), 1);
        assert!(positions.insert(u32::MAX, 1025));
        assert!(positions.insert(1025, 1026));
        for id in 1..=1024 {
            assert_eq!(positions.get(id), Some(id - 1));
        }
        assert_eq!(positions.get(0), Some(1024));
        assert_eq!(positions.get(u32::MAX), Some(1025));
        assert_eq!(positions.get(1025), Some(1026));
        assert_eq!(positions.get(1026), None);
        assert_eq!(positions.prefix, 1024);
        assert_eq!(positions.extra.len(), 3);
        assert!(!positions.insert(42, 1027));
        assert!(!positions.insert(0, 1027));
    }

    #[test]
    fn sparse_first_id_keeps_the_prefix_empty() {
        for id in [0, u32::MAX] {
            let mut positions = Positions::default();
            assert!(positions.insert(id, 0));
            assert!(positions.insert(1, 1));
            assert_eq!(positions.prefix, 0);
            assert_eq!(positions.extra.len(), 2);
            assert_eq!(positions.get(id), Some(0));
            assert_eq!(positions.get(1), Some(1));
            assert_eq!(positions.get(2), None);
            assert!(!positions.insert(id, 2));
        }
    }

    #[test]
    fn the_node_budget_is_checked_before_a_node_is_kept() {
        assert_eq!(
            (MAX_NODES, MAX_LINKS, MAX_SAMPLES),
            (2_000_000, 2_000_000, 4_000_000)
        );
        let doc = |nodes: usize| {
            let nodes: Vec<_> = (1..=nodes)
                .map(|id| {
                    let parent = if id == 1 {
                        "null".into()
                    } else {
                        (id - 1).to_string()
                    };
                    format!(r#"{{"id":{id},"parent":{parent},"callFrame":{{"functionName":"f"}}}}"#)
                })
                .collect();
            format!(r#"{{"nodes":[{}],"samples":[1]}}"#, nodes.join(","))
        };
        assert!(decode(Json::new(&doc(3)), Limits::default(), 3).is_ok());
        match decode(Json::new(&doc(4)), Limits::default(), 3) {
            Err(Flaw::Malformed(what)) => assert_eq!(what, "more than 3 CPU profile nodes"),
            other => panic!("{other:?}"),
        }
    }
}
