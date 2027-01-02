//! Compare selections by function, module or file.

use super::{GroupBy, Picked, RowLimit};
use evp_analysis::{Cost, Costs, Selection};
use evp_model::{SKIPPED, SymbolOrigin, Unit};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt;

/// what orders the rows of a comparison.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffSort {
    /// by the change in share of the selection.
    #[default]
    Share,
    /// by the change in weight, or in the mean weight of one occurrence
    /// when the sides have [`Occurrences`].
    Weight,
}

/// which cost of a function a comparison is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffCost {
    /// what the function's own frames cost.
    #[default]
    Own,
    /// what the function cost with everything it called. The compiler
    /// moves own cost when it inlines; the total stays where it was.
    Total,
}

impl DiffCost {
    /// The one of the two costs of a function that is compared.
    #[must_use]
    pub fn of(self, cost: Cost) -> u64 {
        match self {
            Self::Own => cost.own,
            Self::Total => cost.total,
        }
    }

    /// `own` or `total`, as the option and the headings write it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Total => "total",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffError {
    /// the two selections differ in unit. Their kinds may differ.
    Units {
        before: Unit,
        after: Unit,
    },
    /// both selections carry an event, and the two are not the same.
    Events {
        before: String,
        after: String,
    },
    /// no function of the first selection is in this module.
    NoModule(String),
    /// file keys never use module names.
    FileAlias,
    /// Name-origin categories do not use module aliases.
    OriginAlias,
    ObservedLineAlias,
    ObservedLineCost,
    /// Source-line listing is not a comparison.
    LineGrouping,
    /// Inline evidence listing is not a comparison.
    InlineGrouping,
    /// a selection that holds nothing has no shares to order by.
    Empty(EmptySide),
    /// no occurrence of a side is counted, so there is no mean.
    NoOccurrence(EmptySide),
}

/// Which of the two selections of a comparison holds nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptySide {
    Before,
    After,
    Both,
}

impl fmt::Display for DiffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Units { before, after } => write!(
                f,
                "the selections measure different things: {before} before, {after} after"
            ),
            Self::Events { before, after } => write!(
                f,
                "the selections count different events: {before} before, {after} after"
            ),
            Self::FileAlias => f.write_str("--alias cannot be used with --by file"),
            Self::OriginAlias => f.write_str("--alias cannot be used with --by origin"),
            Self::ObservedLineAlias => {
                f.write_str("--alias cannot be used with --by observed-line")
            }
            Self::ObservedLineCost => {
                f.write_str("--by observed-line comparisons support only own cost")
            }
            Self::LineGrouping => f.write_str("--by line is available for top only"),
            Self::InlineGrouping => f.write_str("--by inline is available for top only"),
            Self::NoModule(module) => write!(f, "no function is in module {module}"),
            Self::Empty(side) => {
                f.write_str(match side {
                    EmptySide::Before => "the selection of BEFORE holds no samples",
                    EmptySide::After => "the selection of AFTER holds no samples",
                    EmptySide::Both => "neither selection holds samples",
                })?;
                f.write_str(": there is no share to compare. --sort weight compares the weights")
            }
            Self::NoOccurrence(side) => {
                let side = match side {
                    EmptySide::Before => "BEFORE",
                    EmptySide::After => "AFTER",
                    EmptySide::Both => "BEFORE or AFTER",
                };
                write!(
                    f,
                    "no chosen occurrence of {side} lies inside its range and its recorded \
                     samples: --each has nothing to divide by"
                )
            }
        }
    }
}

impl std::error::Error for DiffError {}

/// What `diff` answers. The weights of the two selections are in their
/// own summaries, so a reader can compute every share exactly.
#[derive(Clone, Debug, Serialize)]
pub struct Diff<'a> {
    /// absent for the default function comparison.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<GroupBy>,
    pub sort: DiffSort,
    /// the cost that `sort`, `changed` and the order of the
    /// rows are about.
    pub cost: DiffCost,
    pub aliases: &'a [(String, String)],
    /// groups whose `cost` changed in the measure of `sort`, shown
    /// or not.
    pub changed: usize,
    pub unchanged: usize,
    /// what the weights of each side are divided by where they are
    /// compared. The rows hold the sums.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub each: Option<Each>,
    /// absolute address groups across both selections, including
    /// unchanged groups and those beyond the row limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_addresses: Option<std::num::NonZeroUsize>,
    /// the groups that are an offset in a build of their module which
    /// the other selection has no sample in, while it has samples in
    /// another build of that module. Such a group has no match: it is
    /// not code that came or went. Counted as `raw_addresses` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_builds: Option<std::num::NonZeroUsize>,
    /// Cost without the requested grouping evidence, even if unchanged or outside the limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unknown: Option<UnknownCosts>,
    /// Own weight that `--skip` moved to a caller, for observed lines:
    /// the evidence, if any, is the caller's, not that of the innermost
    /// frame recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved: Option<Moved>,
    /// Whole-recording advisory identity comparison, independent of selections.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded_identity_context: Option<super::RecordedIdentityContext<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_period_mismatch: Option<SamplePeriodMismatch>,
    /// Named comparison groups merging multiple active model symbols on
    /// either side, including unchanged and undisplayed groups.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coalesced_named_groups: Option<CoalescedNamedGroups>,
    pub rows: Vec<DiffRow<'a>>,
}

/// The occurrences of both sides of a comparison per occurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Each {
    pub before: Occurrences,
    pub after: Occurrences,
}

/// The occurrences that share the weight of a selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Occurrences {
    /// the chosen ones that reach into the range and into the time from
    /// the first to the last sample of the selected tracks. One that is
    /// cut by either counts as one, and so does one without a sample.
    pub counted: u64,
    /// the chosen ones that do not: nothing was recorded of them, which
    /// is not a weight of zero.
    pub left_out: u64,
    /// of the counted, those that start while an earlier one is open.
    /// What they share is in the weight once.
    pub overlapping: u64,
}

impl Occurrences {
    /// `None` when the selection was not narrowed to a span.
    pub fn of(picked: &Picked<'_>) -> Option<Self> {
        let during = picked.during.as_ref()?;
        let (range, recorded) = (picked.selection.range(), picked.selection.recorded());
        let (from, to) = (range.start.max(recorded.start), range.end.min(recorded.end));
        let (mut counted, mut overlapping, mut open) = (0, 0, 0);
        // in order of start.
        for placed in &during.on_clock {
            let (start, end) = (placed.range.start.max(from), placed.range.end.min(to));
            if start < end {
                counted += 1;
                overlapping += u64::from(start < open);
                open = open.max(end);
            }
        }
        Some(Self {
            counted,
            left_out: during.chosen as u64 - counted,
            overlapping,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CoalescedNamedGroups {
    pub before: usize,
    pub after: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CoalescedSymbols {
    pub before: bool,
    pub after: bool,
}

impl CoalescedSymbols {
    fn from_counts(counts: [u8; 2]) -> Option<Self> {
        let [before, after] = counts.map(|count| count == 2);
        (before || after).then_some(Self { before, after })
    }
}

/// Advisory declared sampling cadence, never a change to selected weights.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SamplePeriodMismatch {
    pub before_ns: u64,
    pub after_ns: u64,
}

impl SamplePeriodMismatch {
    fn of(before: &evp_model::Profile, after: &evp_model::Profile) -> Option<Self> {
        let before_ns = before.sample_period_ns()?;
        let after_ns = after.sample_period_ns()?;
        (before_ns != after_ns).then_some(Self {
            before_ns,
            after_ns,
        })
    }
}

/// Own weight of each side that has another frame than was recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Moved {
    pub before: u64,
    pub after: u64,
}

/// own counts leaves without a name for the grouping key. total counts
/// stacks that visit at least one such frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct UnknownCosts {
    #[serde(serialize_with = "super::ser::cost")]
    pub before: Cost,
    #[serde(serialize_with = "super::ser::cost")]
    pub after: Cost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Changed,
    /// no cost at all before.
    New,
    /// no cost at all after.
    Gone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct DiffRow<'a> {
    /// function name or group key. an empty group key means unknown.
    pub name: &'a str,
    /// Positive observed source line, present only in observed-line groups.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<std::num::NonZeroU32>,
    pub module: &'a str,
    #[serde(flatten, serialize_with = "super::ser::origin")]
    pub origin: SymbolOrigin,
    #[serde(serialize_with = "super::ser::cost")]
    pub before: Cost,
    #[serde(serialize_with = "super::ser::cost")]
    pub after: Cost,
    pub status: Status,
    /// Multiple already-distinct named model symbols share this key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coalesced_symbols: Option<CoalescedSymbols>,
}

/// The build in the name of an offset, as the pprof reader writes it:
/// `+0x197be1 (build 3f2a9c1e)`.
fn build_of(name: &str) -> Option<&str> {
    name.strip_suffix(')')?
        .rsplit_once(" (build ")
        .map(|(_, build)| build)
}

/// How many groups are offsets in a build that the other side has no
/// cost in, of a module that the other side has in another build.
fn other_builds(names: &[(&str, &str, SymbolOrigin)], before: &[Cost], after: &[Cost]) -> usize {
    // which sides have a cost in each module, and in each build of it.
    let mut modules = HashMap::<&str, [bool; 2]>::new();
    let mut builds = HashMap::<(&str, &str), [bool; 2]>::new();
    let offsets = || {
        names
            .iter()
            .enumerate()
            .filter(|(_, group)| group.2 == SymbolOrigin::BuildOffset)
            .filter_map(|(i, &(name, module, _))| {
                let sides = [before[i].total != 0, after[i].total != 0];
                Some((module, build_of(name)?, sides))
            })
    };
    for (module, build, [b, a]) in offsets() {
        let seen = modules.entry(module).or_default();
        *seen = [seen[0] | b, seen[1] | a];
        let seen = builds.entry((module, build)).or_default();
        *seen = [seen[0] | b, seen[1] | a];
    }
    offsets()
        .filter(|&(module, build, _)| {
            let (module, build) = (modules[module], builds[&(module, build)]);
            // the build is on one side, and the module on both.
            build != [true, true] && module == [true, true]
        })
        .count()
}

/// One side of a comparison.
#[derive(Clone, Copy)]
pub struct Side<'a> {
    pub selection: &'a Selection<'a>,
    pub costs: &'a Costs,
    /// Divide the weights by the counted ones. It takes those of both
    /// sides: with one of them the sums are compared.
    pub occurrences: Option<Occurrences>,
}

/// How the cost of a group changed, in the measure of a comparison.
struct Measure {
    /// what the weights of the two sides are divided by.
    wholes: (u64, u64),
    each: Option<Each>,
}

impl Measure {
    fn size(&self, before: u64, after: u64) -> u128 {
        share_change(before, self.wholes.0, after, self.wholes.1).size
    }
}

/// how a share of one whole differs from a share of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareChange {
    /// the share after is the larger one.
    pub grew: bool,
    /// the difference of the shares, as a numerator over the product
    /// of the two wholes.
    pub size: u128,
}

/// how much the share of `a` in `whole_a` differs from that of
/// `b` in `whole_b`. The same is the change of a mean when the
/// wholes are the numbers of what was added up.
pub fn share_change(b: u64, whole_b: u64, a: u64, whole_a: u64) -> ShareChange {
    let left = u128::from(b) * u128::from(whole_a);
    let right = u128::from(a) * u128::from(whole_b);
    ShareChange {
        grew: right > left,
        size: left.abs_diff(right),
    }
}

/// two selections compare when they measure the same,
/// by share only when both hold something, and per occurrence only when
/// both have one.
fn comparable(before: Side<'_>, after: Side<'_>, sort: DiffSort) -> Result<Measure, DiffError> {
    let (unit_b, unit_a) = (before.selection.unit(), after.selection.unit());
    if unit_b != unit_a {
        return Err(DiffError::Units {
            before: unit_b,
            after: unit_a,
        });
    }
    if let (Some(b), Some(a)) = (before.selection.event(), after.selection.event())
        && b != a
    {
        return Err(DiffError::Events {
            before: b.to_owned(),
            after: a.to_owned(),
        });
    }
    let empty = |wholes| match wholes {
        (0, 0) => Some(EmptySide::Both),
        (0, _) => Some(EmptySide::Before),
        (_, 0) => Some(EmptySide::After),
        _ => None,
    };
    let each = before.occurrences.zip(after.occurrences);
    let each = each.map(|(before, after)| Each { before, after });
    let counted = each.map_or((1, 1), |each| (each.before.counted, each.after.counted));
    if let Some(side) = empty(counted) {
        return Err(DiffError::NoOccurrence(side));
    }
    let wholes = match sort {
        DiffSort::Share => (before.costs.total(), after.costs.total()),
        // without occurrences the sums are compared.
        DiffSort::Weight => counted,
    };
    if let Some(side) = empty(wholes) {
        return Err(DiffError::Empty(side));
    }
    Ok(Measure { wholes, each })
}

/// Compare two selections function by function. A function is a name
/// and a module, whatever the file and the line of its symbols, so one
/// that moved in its file still matches itself. Functions that did not
/// change in the measure of `sort` are counted and are not rows.
pub fn diff<'a>(
    before: Side<'a>,
    after: Side<'a>,
    aliases: &'a [(String, String)],
    sort: DiffSort,
    cost: DiffCost,
    limit: RowLimit,
) -> Result<Diff<'a>, DiffError> {
    diff_by(before, after, aliases, sort, cost, limit, None)
}

enum DiffGroups {
    Symbols(Vec<u32>),
    Sites(super::functions::SiteIndex),
}

impl DiffGroups {
    fn cost(&self, side: Side<'_>, groups: usize) -> Vec<Cost> {
        let profile = side.selection.table();
        match self {
            Self::Symbols(ids) => side.costs.by_group(profile, ids, groups),
            Self::Sites(ids) => ids.cost(profile, side.costs, groups),
        }
    }
}

fn group_key<'a>(
    symbol: &'a evp_model::Symbol,
    by: Option<GroupBy>,
    rename: &mut dyn FnMut(&'a str) -> &'a str,
) -> (&'a str, &'a str, SymbolOrigin) {
    if by.is_some() && symbol.origin == SymbolOrigin::Skipped {
        return SKIPPED_KEY;
    }
    match by {
        None => (&symbol.name, rename(&symbol.module), symbol.origin),
        Some(GroupBy::Module) => (rename(&symbol.module), "", SymbolOrigin::Named),
        Some(GroupBy::File) => (&symbol.file, "", SymbolOrigin::Named),
        Some(GroupBy::Line | GroupBy::Inline | GroupBy::ObservedLine) => {
            unreachable!("physical grouping is rejected before comparison")
        }
        Some(GroupBy::Origin) => (
            super::functions::origin_label(symbol.origin),
            "",
            SymbolOrigin::Named,
        ),
    }
}

type GroupKey<'a> = (&'a str, &'a str, SymbolOrigin);

/// The group of the stacks that were skipped as a whole. The origin
/// keeps it apart from a module or a file of this name.
const SKIPPED_KEY: GroupKey<'_> = (SKIPPED, "", SymbolOrigin::Skipped);

struct DiffKeys<'a> {
    by: Option<GroupBy>,
    index: HashMap<GroupKey<'a>, u32>,
    names: Vec<GroupKey<'a>>,
    multiplicity: Vec<[u8; 2]>,
    coalesced: [usize; 2],
}

impl<'a> DiffKeys<'a> {
    fn new(by: Option<GroupBy>) -> Self {
        Self {
            by,
            index: HashMap::new(),
            names: Vec::new(),
            multiplicity: Vec::new(),
            coalesced: [0; 2],
        }
    }

    fn intern(&mut self, key: GroupKey<'a>, side_index: usize) -> u32 {
        let id = *self.index.entry(key).or_insert_with(|| {
            self.names.push(key);
            if self.by.is_none() {
                self.multiplicity.push([0; 2]);
            }
            u32::try_from(self.names.len() - 1).expect("fewer groups than the model limit")
        });
        // Each active SymbolId is visited once per side. Count only named
        // function keys, not address keys or explicit grouping.
        if self.by.is_none() && key.2 == SymbolOrigin::Named {
            let seen = &mut self.multiplicity[id as usize][side_index];
            if *seen < 2 {
                *seen += 1;
                self.coalesced[side_index] += usize::from(*seen == 2);
            }
        }
        id
    }

    fn group(
        &mut self,
        side: Side<'a>,
        side_index: usize,
        rename: &mut dyn FnMut(&'a str) -> &'a str,
    ) -> DiffGroups {
        let profile = side.selection.table();
        if self.by == Some(GroupBy::File) && profile.has_sampled_sites() {
            let skipped = profile.skipped();
            return DiffGroups::Sites(super::functions::site_index(profile, side.costs, |site| {
                let key = if skipped == Some(site.symbol) {
                    SKIPPED_KEY
                } else {
                    (site.file, "", SymbolOrigin::Named)
                };
                self.intern(key, side_index)
            }));
        }
        let mut group_of = vec![u32::MAX; profile.symbols().len()];
        for &id in side.costs.functions() {
            let symbol = profile.symbol(id);
            let key = group_key(symbol, self.by, rename);
            group_of[id.index()] = self.intern(key, side_index);
        }
        DiffGroups::Symbols(group_of)
    }
}

/// As [`diff`], optionally combining functions by the same key as
/// [`super::groups`]. A stack contributes once to a group's total even
/// when several of its frames belong to the group.
pub fn diff_by<'a>(
    before: Side<'a>,
    after: Side<'a>,
    aliases: &'a [(String, String)],
    sort: DiffSort,
    cost: DiffCost,
    limit: RowLimit,
    by: Option<GroupBy>,
) -> Result<Diff<'a>, DiffError> {
    if by == Some(GroupBy::ObservedLine) {
        return diff_observed_lines(before, after, aliases, sort, cost, limit);
    }
    match by {
        Some(GroupBy::Line) => return Err(DiffError::LineGrouping),
        Some(GroupBy::Inline) => return Err(DiffError::InlineGrouping),
        _ => {}
    }
    if !aliases.is_empty() {
        match by {
            Some(GroupBy::File) => return Err(DiffError::FileAlias),
            Some(GroupBy::Origin) => return Err(DiffError::OriginAlias),
            _ => {}
        }
    }
    let measure = comparable(before, after, sort)?;
    // A function is a name and a module. Address-derived names never
    // match ordinary named functions.
    let mut keys = DiffKeys::new(by);
    // an alias reads a module of the first side under another name,
    // for matching only. one that no function uses is a mistake.
    let mut used = vec![false; aliases.len()];
    let groups_b = keys.group(before, 0, &mut |module| match aliases
        .iter()
        .position(|(old, _)| old == module)
    {
        Some(i) => {
            used[i] = true;
            &aliases[i].1
        }
        None => module,
    });
    if let Some(i) = used.iter().position(|used| !used) {
        return Err(DiffError::NoModule(aliases[i].0.clone()));
    }
    let groups_a = keys.group(after, 1, &mut |module| module);
    let DiffKeys {
        names,
        multiplicity,
        coalesced,
        ..
    } = keys;
    let costs_b = groups_b.cost(before, names.len());
    let costs_a = groups_a.cost(after, names.len());
    // the size of each change, in the cost and the measure that were
    // asked for. a function or a group that did not change is not a
    // row.
    // keep the exact rank and group index until the displayed prefix is
    // known. names and both costs already live in the group tables.
    let mut rows: Vec<(u128, usize)> = Vec::new();
    let mut unknown = None;
    let mut raw_addresses = 0;
    for (i, &(name, _, origin)) in names.iter().enumerate() {
        raw_addresses += usize::from(origin == SymbolOrigin::Absolute);
        let (b, a) = (costs_b[i], costs_a[i]);
        if by.is_some() && name.is_empty() {
            unknown = Some(UnknownCosts {
                before: b,
                after: a,
            });
        }
        let size = measure.size(cost.of(b), cost.of(a));
        if size == 0 {
            continue;
        }
        rows.push((size, i));
    }
    let changed = rows.len();
    let other_builds = other_builds(&names, &costs_b, &costs_a);
    Ok(Diff {
        by,
        sort,
        cost,
        aliases,
        changed,
        unchanged: names.len() - changed,
        each: measure.each,
        unknown,
        moved: None,
        raw_addresses: std::num::NonZeroUsize::new(raw_addresses),
        other_builds: std::num::NonZeroUsize::new(other_builds),
        recorded_identity_context: super::recorded_identity::context(
            before.selection.profile(),
            after.selection.profile(),
        ),
        sample_period_mismatch: SamplePeriodMismatch::of(
            before.selection.profile(),
            after.selection.profile(),
        ),
        coalesced_named_groups: (coalesced != [0, 0]).then_some(CoalescedNamedGroups {
            before: coalesced[0],
            after: coalesced[1],
        }),
        rows: rank_rows(rows, limit, &names)
            .map(|i| {
                let evidence = multiplicity
                    .get(i)
                    .copied()
                    .and_then(CoalescedSymbols::from_counts);
                diff_row(names[i], costs_b[i], costs_a[i], evidence)
            })
            .collect(),
    })
}

/// A separate coordinate-only comparison avoids widening keys on the normal
/// function path. Cumulative costs are still computed, but rank by own only.
#[cold]
#[inline(never)]
fn diff_observed_lines<'a>(
    before: Side<'a>,
    after: Side<'a>,
    aliases: &'a [(String, String)],
    sort: DiffSort,
    cost: DiffCost,
    limit: RowLimit,
) -> Result<Diff<'a>, DiffError> {
    if !aliases.is_empty() {
        return Err(DiffError::ObservedLineAlias);
    }
    if cost != DiffCost::Own {
        return Err(DiffError::ObservedLineCost);
    }
    let measure = comparable(before, after, sort)?;
    let mut index = HashMap::new();
    let mut names = Vec::new();
    let mut group = |side: Side<'a>| {
        let profile = side.selection.table();
        let skipped = profile.skipped();
        super::functions::site_index(profile, side.costs, |site| {
            // no line is 0 in a file, so this is no observed line.
            let key = if skipped == Some(site.symbol) {
                (SKIPPED, 0)
            } else {
                super::functions::observed_line_key(site)
            };
            *index.entry(key).or_insert_with(|| {
                names.push(key);
                u32::try_from(names.len() - 1).expect("fewer groups than the model limit")
            })
        })
    };
    let groups_b = group(before);
    let groups_a = group(after);
    let costs_b = groups_b.cost(before.selection.table(), before.costs, names.len());
    let costs_a = groups_a.cost(after.selection.table(), after.costs, names.len());
    let moved = |side: Side<'_>| super::functions::moved_weight(side.selection.table(), side.costs);
    let moved = Moved {
        before: moved(before),
        after: moved(after),
    };
    let unknown = index.get(&("", 0)).map(|&id| UnknownCosts {
        before: costs_b[id as usize],
        after: costs_a[id as usize],
    });
    let mut rows = Vec::new();
    for (i, (&b, &a)) in costs_b.iter().zip(&costs_a).enumerate() {
        let size = measure.size(b.own, a.own);
        if size != 0 {
            rows.push((size, i));
        }
    }
    let changed = rows.len();
    let order = |&(size, i): &(u128, usize)| (Reverse(size), names[i]);
    if limit.rows() <= rows.len() / 2 {
        rows.select_nth_unstable_by_key(limit.rows(), order);
        rows.truncate(limit.rows());
    }
    rows.sort_unstable_by_key(order);
    Ok(Diff {
        by: Some(GroupBy::ObservedLine),
        sort,
        cost: DiffCost::Own,
        aliases: &[],
        changed,
        unchanged: names.len() - changed,
        each: measure.each,
        unknown,
        moved: (moved.before != 0 || moved.after != 0).then_some(moved),
        raw_addresses: None,
        other_builds: None,
        recorded_identity_context: super::recorded_identity::context(
            before.selection.profile(),
            after.selection.profile(),
        ),
        sample_period_mismatch: SamplePeriodMismatch::of(
            before.selection.profile(),
            after.selection.profile(),
        ),
        coalesced_named_groups: None,
        rows: rows
            .into_iter()
            .take(limit.rows())
            .map(|(_, i)| {
                let (file, line) = names[i];
                let origin = if (file, line) == (SKIPPED, 0) {
                    SymbolOrigin::Skipped
                } else {
                    SymbolOrigin::Named
                };
                let mut row = diff_row((file, "", origin), costs_b[i], costs_a[i], None);
                row.line = std::num::NonZeroU32::new(line);
                row
            })
            .collect(),
    })
}

fn diff_row<'a>(
    (name, module, origin): (&'a str, &'a str, SymbolOrigin),
    before: Cost,
    after: Cost,
    coalesced_symbols: Option<CoalescedSymbols>,
) -> DiffRow<'a> {
    let status = if before.total == 0 {
        Status::New
    } else if after.total == 0 {
        Status::Gone
    } else {
        Status::Changed
    };
    DiffRow {
        name,
        line: None,
        module,
        origin,
        before,
        after,
        status,
        coalesced_symbols,
    }
}

fn rank_rows(
    mut rows: Vec<(u128, usize)>,
    limit: RowLimit,
    names: &[(&str, &str, SymbolOrigin)],
) -> impl Iterator<Item = usize> + use<> {
    let order = |&(size, i): &(u128, usize)| {
        let (name, module, origin) = names[i];
        (Reverse(size), name, module, origin)
    };
    if limit.rows() <= rows.len() / 2 {
        // sort only the displayed prefix when small; near-full answers use
        // the original sort. counts and diagnostics describe all groups.
        rows.select_nth_unstable_by_key(limit.rows(), order);
        rows.truncate(limit.rows());
    }
    rows.sort_unstable_by_key(order);
    rows.into_iter().take(limit.rows()).map(|(_, i)| i)
}
