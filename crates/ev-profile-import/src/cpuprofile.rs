//! A V8 `.cpuprofile`, and the same profile carried by trace events.
//! Rules are CPUPROFILE-n in docs/spec/import-chrome.md.
//!
//! A profile is a tree of call frames and a list of samples that name
//! tree nodes. A trace delivers it in chunks, so [`CpuProfile`] collects
//! nodes and samples first and checks the tree only when all of them are
//! in.

use crate::demangle::demangle;
use crate::error::Flaw;
use crate::index::Index;
use crate::json::{Json, ValueKind, scaled, whole};
use ev_profile::{
    BuildError, Builder, Kind, Limits, PathId, Profile, SymbolId, SymbolRef, TrackSpec, Unit,
};
use std::collections::HashMap;
use std::mem::take;

pub(crate) const FORMAT: &str = "cpuprofile";

/// CPUPROFILE-21: the parts that positional errors name.
const PROFILE: &str = "CPU profile";
const NODES: &str = "CPU nodes";
const CHILDREN: &str = "CPU children";
const SAMPLES: &str = "CPU samples";
const DELTAS: &str = "CPU timeDeltas";
const CHUNK: &str = "CPU profile chunk";

/// CPUPROFILE-20
const MAX_NODES: usize = 2_000_000;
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

/// TRACE-14: microseconds as written, to whole nanoseconds. A sign is
/// refused, also on zero (JSON-24).
pub(crate) fn micros_to_nanos(text: &str) -> Option<u64> {
    match scaled(text, 3)? {
        (false, ns) => Some(ns),
        (true, _) => None,
    }
}

/// JSON-6: a member that is `null` is absent. Any other value is set
/// aside to be read later (JSON-17).
pub(crate) fn aside<'a>(json: &mut Json<'a>) -> Result<Option<Json<'a>>, Flaw> {
    Ok(if json.null()? {
        None
    } else {
        Some(json.raw()?)
    })
}

/// A node id: an integer from 0 to 4,294,967,295 (CPUPROFILE-4).
fn node_id(json: &mut Json<'_>) -> Result<u32, Flaw> {
    json.peek()?;
    let at = json.offset();
    u32::try_from(json.unsigned()?).map_err(|_| json.invalid_at(at))
}

/// CPUPROFILE-28: a hit count or a delta is whole in any spelling
/// (JSON-23). A delta may be negative (CPUPROFILE-14).
fn whole_number(json: &mut Json<'_>, signed: bool) -> Result<i128, Flaw> {
    json.peek()?;
    let at = json.offset();
    match whole(json.number()?) {
        Some((false, value)) => Ok(i128::from(value)),
        Some((true, value)) if signed => Ok(-i128::from(value)),
        _ => Err(json.invalid_at(at)),
    }
}

/// CPUPROFILE-13, CPUPROFILE-25: the time of each sample in nanoseconds,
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

/// The members of one profile object, set aside. JSON-37: when a member
/// comes twice the last one counts.
#[derive(Default)]
pub(crate) struct Members<'a> {
    nodes: Option<Json<'a>>,
    samples: Option<Json<'a>>,
    deltas: Option<Json<'a>>,
    start: Option<Json<'a>>,
    end: Option<Json<'a>>,
}

impl<'a> Members<'a> {
    /// Take the value of member `key`, or pass over it (CPUPROFILE-2).
    fn take(&mut self, key: &str, json: &mut Json<'a>) -> Result<(), Flaw> {
        let slot = match key {
            "nodes" => &mut self.nodes,
            "samples" => &mut self.samples,
            "timeDeltas" => &mut self.deltas,
            "startTime" => &mut self.start,
            "endTime" => &mut self.end,
            _ => return json.skip(),
        };
        *slot = aside(json)?;
        Ok(())
    }

    /// CPUPROFILE-12: `startTime` and `endTime` in nanoseconds.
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
        // CPUPROFILE-25
        if self.outside > 0 {
            notes.push(format!(
                "CPU samples before startTime or after endTime ({}). They are kept at their \
                 own times",
                self.outside
            ));
        }
        // CPUPROFILE-24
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

/// The nodes and samples of one profile, from one file or from the
/// chunks of a trace in the order they apply.
pub(crate) struct CpuProfile {
    max_nodes: usize,
    nodes: Vec<Node>,
    /// node id to position in `nodes`. ids are sparse (CPUPROFILE-5).
    positions: HashMap<u32, u32>,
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
            max_nodes,
            nodes: Vec::new(),
            positions: HashMap::new(),
            child_links: Vec::new(),
            parent_links: Vec::new(),
            samples: Vec::new(),
            deltas: Vec::new(),
            timed: None,
            walk: Vec::new(),
        }
    }

    /// CPUPROFILE-6, CPUPROFILE-26: the symbol of a call frame, and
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
                "url" => url = aside(json)?,
                "lineNumber" => line = aside(json)?,
                "scriptId" => script = aside(json)?,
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

    /// CPUPROFILE-4: the `nodes` array of a file or of one chunk.
    fn nodes(&mut self, builder: &mut Builder, mut json: Json<'_>) -> Result<(), Flaw> {
        json.array()?;
        while json.element()? {
            if self.nodes.len() == self.max_nodes {
                return Err(format!("more than {} CPU profile nodes", self.max_nodes).into());
            }
            let position = u32::try_from(self.nodes.len()).expect("the node budget fits u32");
            json.peek()?;
            let at = json.offset();
            // JSON-37: a member is read once the node has ended, so only
            // the last of its name is.
            let (mut node, mut frame) = (None, None);
            let (mut children, mut parent, mut hits) = (None, None, None);
            json.object()?;
            while let Some(key) = json.key()? {
                match &*key {
                    // required: null is not absent here.
                    "id" => node = Some(json.raw()?),
                    "callFrame" => frame = Some(json.raw()?),
                    "children" => children = aside(&mut json)?,
                    "parent" => parent = aside(&mut json)?,
                    "hitCount" => hits = aside(&mut json)?,
                    _ => json.skip()?,
                }
            }
            let (Some(mut node), Some(mut frame)) = (node, frame) else {
                return Err(json.invalid_at(at));
            };
            if self
                .positions
                .insert(node_id(&mut node)?, position)
                .is_some()
            {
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
        while json.element()? {
            if self.child_links.len() == MAX_LINKS {
                return Err(format!("more than {MAX_LINKS} CPU node links").into());
            }
            self.child_links.push((parent, node_id(&mut json)?));
        }
        Ok(())
    }

    /// CPUPROFILE-10. Gives how many samples were read.
    fn samples(&mut self, mut json: Json<'_>) -> Result<usize, Flaw> {
        let before = self.samples.len();
        json.array()?;
        while json.element()? {
            if self.samples.len() == MAX_SAMPLES {
                return Err(format!("more than {MAX_SAMPLES} CPU profile samples").into());
            }
            self.samples.push(node_id(&mut json)?);
        }
        Ok(self.samples.len() - before)
    }

    /// CPUPROFILE-11. Gives how many deltas were read.
    fn deltas(&mut self, mut json: Json<'_>) -> Result<usize, Flaw> {
        let before = self.deltas.len();
        json.array()?;
        while json.element()? {
            // no sample can be waiting for this one.
            if self.deltas.len() == self.samples.len() {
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
    /// object, which comes first (TRACE-33).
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
        // CPUPROFILE-11: the chunks agree on whether samples have a time.
        if samples > 0 && *self.timed.get_or_insert(deltas.is_some()) != deltas.is_some() {
            return Err(MISMATCH.into());
        }
        Ok(())
    }

    /// TRACE-33, TRACE-36: add what the `args` of a trace event carry.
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
                data = aside(&mut args)?;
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
                "cpuProfile" => profile = aside(&mut data)?,
                "timeDeltas" => beside = aside(&mut data)?,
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

    /// CPUPROFILE-8: turn the links into one parent per node and check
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
        let find = |id: u32| positions.get(&id).copied().ok_or(Flaw::from(MISSING));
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

    /// CPUPROFILE-9: the call path of a node. Paths are made on demand,
    /// from the nearest ancestor that has one, so each node is extended
    /// once and CPUPROFILE-27 holds: the model refuses a path that is too
    /// long, whatever the order of the nodes.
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
    /// positive hit count (CPUPROFILE-3). `start` is where the deltas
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
        // CPUPROFILE-10: in every mode.
        for sample in &mut self.samples {
            *sample = *self.positions.get(sample).ok_or(MISSING)?;
        }
        // CPUPROFILE-16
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
        // CPUPROFILE-17: samples replace the hit counts.
        if !self.samples.is_empty() {
            self.nodes.iter_mut().for_each(|node| node.weight = 0);
            for &node in &self.samples {
                self.nodes[node as usize].weight += 1;
            }
        }
        if self.nodes.iter().all(|node| node.weight == 0) {
            return Ok(false);
        }
        // CPUPROFILE-19: one sample per node with a weight, in file order.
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

pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    decode(text, limits, MAX_NODES)
}

fn decode(text: &str, limits: Limits, max_nodes: usize) -> Result<Profile, Flaw> {
    // CPUPROFILE-2. a forced decoder finds its members itself (JSON-39),
    // and reads the document to its end (JSON-14).
    let mut json = Json::new(text, PROFILE);
    let mut members = Members::default();
    json.object()?;
    while let Some(key) = json.key()? {
        members.take(&key, &mut json)?;
    }
    json.end()?;
    let mut builder = Builder::with_limits(FORMAT, limits);
    let mut cpu = CpuProfile::new(max_nodes);
    cpu.add(&mut builder, &members, None)?;
    // CPUPROFILE-12: a file without startTime starts at 0.
    let (start, end) = members.time_range()?;
    let spec = TrackSpec::new("JavaScript", Kind::Points, Unit::Samples);
    let mut stats = Stats::default();
    if !cpu.finish(&mut builder, spec, start.unwrap_or(0), end, &mut stats)? {
        // CPUPROFILE-3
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
    fn cpuprofile_20_the_node_budget_is_checked_before_a_node_is_kept() {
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
        assert!(decode(&doc(3), Limits::default(), 3).is_ok());
        match decode(&doc(4), Limits::default(), 3) {
            Err(Flaw::Malformed(what)) => assert_eq!(what, "more than 3 CPU profile nodes"),
            other => panic!("{other:?}"),
        }
    }
}
