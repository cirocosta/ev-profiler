//! Functions by cost, one by one and added up by module or file.

use super::RowLimit;
use evp_analysis::{Cost, Costs, Sort};
use evp_model::{FrameId, FrameSite, Profile, SKIPPED, Symbol, SymbolId, SymbolOrigin};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::HashMap;

/// A function as an answer names it. `module` and `file` may be empty,
/// and a `line` of 0 is not known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Function<'a> {
    pub name: &'a str,
    pub module: &'a str,
    pub file: &'a str,
    pub line: u32,
    /// Provenance of a known physical stack location. Absent for logical answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_line_origin: Option<SourceLineOrigin>,
    /// Positive recorded inline evidence, only for physical stacks.
    #[serde(rename = "recorded_inline", skip_serializing_if = "std::ops::Not::not")]
    pub recorded_inlined: bool,
    /// whether the name is an address that no symbol was found for, or
    /// made up for skipped stacks. A function that its author named
    /// `0x42` or `[skipped]` is `Named`.
    #[serde(flatten, serialize_with = "super::ser::origin")]
    pub origin: SymbolOrigin,
}

/// Whether a stack line comes from an observed frame or symbol metadata.
/// A symbol line is not evidence of the sampled instruction's location.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceLineOrigin {
    Observed,
    Symbol,
}

// Keep query rows at their previous size; provenance occupies existing padding.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Function<'_>>() == 56);

impl<'a> Function<'a> {
    pub(crate) fn at_site(profile: &'a Profile, frame: FrameId) -> Self {
        let site = profile.site(frame);
        let mut function = Self::from(profile.symbol(site.symbol));
        function.file = site.file;
        function.line = site.line;
        function.recorded_inlined = site.recorded_inlined;
        if !site.file.is_empty() && site.line != 0 {
            function.source_line_origin = Some(if site.source_file.is_some() {
                SourceLineOrigin::Observed
            } else {
                SourceLineOrigin::Symbol
            });
        }
        function
    }
}

impl<'a> From<&'a Symbol> for Function<'a> {
    fn from(symbol: &'a Symbol) -> Self {
        Self {
            name: &symbol.name,
            module: &symbol.module,
            file: &symbol.file,
            line: symbol.line,
            source_line_origin: None,
            recorded_inlined: false,
            origin: symbol.origin,
        }
    }
}

/// What `summary` and `top` answer: functions with their costs, in the
/// order of `sort`.
#[derive(Clone, Debug, Serialize)]
pub struct Functions<'a> {
    #[serde(serialize_with = "super::ser::sort")]
    pub sort: Sort,
    /// how many functions qualify, shown or not.
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matching: Option<Matching<'a>>,
    pub rows: Vec<FunctionRow<'a>>,
}

/// The functions a listing was asked for by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Matching<'a> {
    pub name_contains: &'a str,
    /// the own cost of all of them, shown or not. Own costs add up, and
    /// inclusive ones do not: one of these may call another.
    pub own: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct FunctionRow<'a> {
    #[serde(flatten)]
    pub function: Function<'a>,
    pub own: u64,
    pub total: u64,
}

/// the functions of a selection in some order. `own_only`
/// leaves out functions that only call others.
pub fn functions<'a>(
    profile: &'a Profile,
    costs: &Costs,
    sort: Sort,
    own_only: bool,
    limit: RowLimit,
) -> Functions<'a> {
    let ids = if own_only {
        costs.hot()
    } else {
        costs.functions()
    };
    listing(profile, costs, sort, ids, None, limit)
}

/// Whether the name of a function contains `text`. Rust writes a method as
/// `<app::Reader>::next`, and a reader asks for `Reader::next`: the
/// bracket before the `::` may be left out. What stands for skipped
/// stacks is no function of the recording, and no text finds it.
pub fn named(symbol: &Symbol, text: &str) -> bool {
    let name = &symbol.name;
    symbol.origin != SymbolOrigin::Skipped
        && (name.contains(text)
            || (text.contains("::") && name.replace(">::", "::").contains(text)))
}

/// The functions whose name contains `text`, with the costs they have in
/// the whole selection: this chooses rows, not samples.
pub fn functions_named<'a>(
    profile: &'a Profile,
    costs: &Costs,
    sort: Sort,
    text: &'a str,
    limit: RowLimit,
) -> Functions<'a> {
    let wanted = |id: &&SymbolId| named(profile.symbol(**id), text);
    let ids: Vec<_> = costs.functions().iter().filter(wanted).copied().collect();
    let matching = Matching {
        name_contains: text,
        own: ids.iter().map(|&id| costs.function(id).own).sum(),
    };
    listing(profile, costs, sort, &ids, Some(matching), limit)
}

/// `ids` are in the order of own cost.
fn listing<'a>(
    profile: &'a Profile,
    costs: &Costs,
    sort: Sort,
    ids: &[SymbolId],
    matching: Option<Matching<'a>>,
    limit: RowLimit,
) -> Functions<'a> {
    let count = ids.len();
    let take = limit.rows().min(count);
    let sorted;
    let rows = if sort == Sort::Own {
        &ids[..take]
    } else {
        sorted = costs.function_prefix(profile, sort, ids, take);
        &sorted
    };
    Functions {
        sort,
        count,
        matching,
        rows: rows
            .iter()
            .map(|&id| {
                let cost = costs.function(id);
                FunctionRow {
                    function: profile.symbol(id).into(),
                    own: cost.own,
                    total: cost.total,
                }
            })
            .collect(),
    }
}

/// The key for grouping functions in a listing or comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupBy {
    Module,
    File,
    Line,
    #[serde(rename = "observed-line")]
    ObservedLine,
    Origin,
    Inline,
}

/// What `top --by` answers in place of functions: one row per module
/// per file, per source line, per recorded name origin or inline evidence.
#[derive(Clone, Debug, Serialize)]
pub struct Groups<'a> {
    pub by: GroupBy,
    #[serde(serialize_with = "super::ser::sort")]
    pub sort: Sort,
    /// how many groups have a cost, shown or not.
    pub count: usize,
    pub rows: Vec<GroupRow<'a>>,
    /// Own weight across the entire selection, independent of row limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_line_evidence: Option<SourceLineEvidence>,
    /// Own and inclusive recorded inline evidence, independent of row limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_evidence: Option<InlineEvidence>,
}

/// A partition of selection weight, not inclusive per-line totals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SourceLineEvidence {
    pub observed: u64,
    pub symbol: u64,
    pub unknown: u64,
    /// stacks that were skipped as a whole.
    #[serde(skip_serializing_if = "super::ser::zero")]
    pub skipped: u64,
    /// The part of the weights above that `--skip` moved to a caller:
    /// the evidence, if any, is the caller's, not that of the innermost
    /// frame recorded.
    #[serde(skip_serializing_if = "super::ser::zero")]
    pub moved: u64,
}

/// Own weights partition the selection; inclusive weights can overlap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct InlineEvidence {
    pub leaf_recorded_inline: u64,
    pub leaf_unknown: u64,
    pub stack_with_recorded_inline: u64,
    pub stack_with_unknown: u64,
    /// stacks that were skipped as a whole, own and inclusive alike.
    #[serde(skip_serializing_if = "super::ser::zero")]
    pub skipped: u64,
    /// The part of the leaf weights that `--skip` moved to a caller: the
    /// evidence, if any, is the caller's, not that of the innermost
    /// frame recorded.
    #[serde(skip_serializing_if = "super::ser::zero")]
    pub moved: u64,
}

/// The weight of the stacks that lost all of their frames. What was
/// recorded of them is not unknown: it was left out.
fn skipped_weight(profile: &Profile, costs: &Costs) -> u64 {
    profile.skipped().map_or(0, |id| costs.function(id).own)
}

/// The own weight that a caller has because what it called was skipped.
pub(crate) fn moved_weight(profile: &Profile, costs: &Costs) -> u64 {
    costs.skipped() - skipped_weight(profile, costs)
}

fn line_evidence(profile: &Profile, costs: &Costs) -> SourceLineEvidence {
    let mut evidence = SourceLineEvidence::default();
    if profile.has_sampled_sites() {
        for path in costs.leaves() {
            let site = profile.site(profile.frame_site(path).expect("not root"));
            if !site.file.is_empty() && site.line != 0 {
                let own = costs.path(path).own;
                if site.source_file.is_some() {
                    evidence.observed += own;
                } else {
                    evidence.symbol += own;
                }
            }
        }
    } else {
        for &id in costs.hot() {
            let symbol = profile.symbol(id);
            if !symbol.file.is_empty() && symbol.line != 0 {
                evidence.symbol += costs.function(id).own;
            }
        }
    }
    evidence.skipped = skipped_weight(profile, costs);
    evidence.moved = moved_weight(profile, costs);
    evidence.unknown = costs.total() - evidence.observed - evidence.symbol - evidence.skipped;
    evidence
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct GroupRow<'a> {
    /// empty for functions whose module or file is not known.
    pub name: &'a str,
    /// Present for source-line groups, zero for an unknown line. The
    /// group of skipped stacks has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// the group of stacks that `--skip` left nothing of. A recorded
    /// module or file can have the same name.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
    /// how many of its functions have a cost.
    pub functions: usize,
    pub own: u64,
    pub total: u64,
}

/// The functions of a selection added up by module, file, line or name origin.
/// A group's total counts a stack once, however many of its functions are on it.
pub fn groups<'a>(
    profile: &'a Profile,
    costs: &Costs,
    by: GroupBy,
    sort: Sort,
    limit: RowLimit,
) -> Groups<'a> {
    if by == GroupBy::Inline {
        return inline_groups(profile, costs, sort, limit);
    }
    let mut groups = group_rows(profile, costs, by, sort, limit);
    if matches!(by, GroupBy::Line | GroupBy::ObservedLine) {
        groups.source_line_evidence = Some(line_evidence(profile, costs));
    }
    groups
}

fn group_rows<'a>(
    profile: &'a Profile,
    costs: &Costs,
    by: GroupBy,
    sort: Sort,
    limit: RowLimit,
) -> Groups<'a> {
    if by == GroupBy::ObservedLine {
        return groups_by_site(
            profile,
            costs,
            by,
            sort,
            limit,
            observed_line_key,
            |(name, line)| (name, Some(line)),
        );
    }
    if profile.has_sampled_sites() {
        match by {
            GroupBy::File => {
                return groups_by_site(
                    profile,
                    costs,
                    by,
                    sort,
                    limit,
                    |s| s.file,
                    |name| (name, None),
                );
            }
            GroupBy::Line => {
                return groups_by_site(
                    profile,
                    costs,
                    by,
                    sort,
                    limit,
                    |s| (s.file, if s.file.is_empty() { 0 } else { s.line }),
                    |(name, line)| (name, Some(line)),
                );
            }
            GroupBy::Module | GroupBy::Origin => {}
            GroupBy::Inline | GroupBy::ObservedLine => {
                unreachable!("physical groups handled separately")
            }
        }
    }
    match by {
        GroupBy::Module => groups_by_key(
            profile,
            costs,
            by,
            sort,
            limit,
            |s| &*s.module,
            |name| (name, None),
        ),
        GroupBy::File => groups_by_key(
            profile,
            costs,
            by,
            sort,
            limit,
            |s| &*s.file,
            |name| (name, None),
        ),
        GroupBy::Line => groups_by_key(
            profile,
            costs,
            by,
            sort,
            limit,
            |s| (&*s.file, if s.file.is_empty() { 0 } else { s.line }),
            |(name, line)| (name, Some(line)),
        ),
        GroupBy::Origin => origin_groups(profile, costs, sort, limit),
        GroupBy::Inline | GroupBy::ObservedLine => {
            unreachable!("physical groups handled separately")
        }
    }
}

fn inline_groups<'a>(
    profile: &'a Profile,
    costs: &Costs,
    sort: Sort,
    limit: RowLimit,
) -> Groups<'a> {
    // At most three rows, so retain all until the evidence is computed,
    // even when the user limits the table. No sampled sites means every
    // frame is unknown; use the selection totals rather than a path walk.
    let mut result = if profile.has_sampled_sites() {
        inline_site_groups(profile, costs, sort)
    } else {
        let skipped = skipped_weight(profile, costs);
        let whole = |total| Cost { own: total, total };
        let left_out = usize::from(skipped != 0);
        ranked_groups(
            GroupBy::Inline,
            sort,
            RowLimit::NONE,
            &[Some(false), None],
            &[whole(costs.total() - skipped), whole(skipped)],
            &[costs.functions().len() - left_out, left_out],
            |key| key.map(inline_label),
        )
    };
    let mut evidence = InlineEvidence {
        moved: moved_weight(profile, costs),
        ..InlineEvidence::default()
    };
    for row in &result.rows {
        if row.name == "recorded_inline" {
            evidence.leaf_recorded_inline = row.own;
            evidence.stack_with_recorded_inline = row.total;
        } else if row.skipped {
            evidence.skipped = row.own;
        } else {
            evidence.leaf_unknown = row.own;
            evidence.stack_with_unknown = row.total;
        }
    }
    result.inline_evidence = Some(evidence);
    result.rows.truncate(limit.rows());
    result
}

fn inline_label(inlined: bool) -> (&'static str, Option<u32>) {
    (
        if inlined {
            "recorded_inline"
        } else {
            "unknown"
        },
        None,
    )
}

fn inline_site_groups<'a>(profile: &'a Profile, costs: &Costs, sort: Sort) -> Groups<'a> {
    let active = costs.functions().len();
    let symbols = profile.symbols().len();
    let broad = active >= symbols.div_ceil(2);
    let skipped = profile.skipped();
    // A single byte per symbol records membership in the possible classes.
    // Keep narrow selections sparse rather than clearing the whole profile.
    let mut dense = broad.then(|| vec![0u8; symbols]);
    let mut sparse = HashMap::<SymbolId, u8>::with_capacity(if broad { 0 } else { active });
    let mut groups = [usize::MAX; 3];
    let mut names = [None; 3];
    let mut functions = [0usize; 3];
    let mut used = 0;
    // The cost fold visits each active path once and deduplicates the
    // inclusive contribution within each class. Register the possible
    // groups in encounter order, and count distinct logical functions here.
    let grouped = costs.by_growing_path_group(|path| {
        let frame = profile.frame_site(path).expect("not root");
        let site = profile.site(frame);
        let inlined = (skipped != Some(site.symbol)).then_some(site.recorded_inlined);
        let class = inlined.map_or(2, usize::from);
        let group = &mut groups[class];
        if *group == usize::MAX {
            *group = used;
            names[used] = inlined;
            used += 1;
        }
        let bits = if let Some(dense) = &mut dense {
            &mut dense[site.symbol.index()]
        } else {
            sparse.entry(site.symbol).or_default()
        };
        let bit = 1u8 << class;
        functions[*group] += usize::from(*bits & bit == 0);
        *bits |= bit;
        *group
    });
    ranked_groups(
        GroupBy::Inline,
        sort,
        RowLimit::NONE,
        &names[..used],
        &grouped,
        &functions[..used],
        |key| key.map(inline_label),
    )
}

/// The name form the importer retained, not verified binary identity.
pub(crate) fn origin_label(origin: SymbolOrigin) -> &'static str {
    match origin {
        SymbolOrigin::Named => "named",
        SymbolOrigin::BuildOffset => "build_offset",
        SymbolOrigin::Absolute => "absolute",
        SymbolOrigin::Skipped => SKIPPED,
    }
}

fn origin_groups<'a>(
    profile: &'a Profile,
    costs: &Costs,
    sort: Sort,
    limit: RowLimit,
) -> Groups<'a> {
    let origins = [
        SymbolOrigin::Named,
        SymbolOrigin::BuildOffset,
        SymbolOrigin::Absolute,
        SymbolOrigin::Skipped,
    ];
    // Known keys need neither a name map nor a per-symbol table.
    let (grouped, functions) = group_costs(profile, costs, origins.len(), |id| {
        match profile.symbol(id).origin {
            SymbolOrigin::Named => 0,
            SymbolOrigin::BuildOffset => 1,
            SymbolOrigin::Absolute => 2,
            SymbolOrigin::Skipped => 3,
        }
    });
    ranked_groups(
        GroupBy::Origin,
        sort,
        limit,
        &origins,
        &grouped,
        &functions,
        |origin| {
            let recorded = origin != SymbolOrigin::Skipped;
            recorded.then(|| (origin_label(origin), None))
        },
    )
}

fn groups_by_key<'a, K: Copy + std::hash::Hash + Eq>(
    profile: &'a Profile,
    costs: &Costs,
    by: GroupBy,
    sort: Sort,
    limit: RowLimit,
    key: impl Fn(&'a Symbol) -> K,
    label: impl Fn(K) -> (&'a str, Option<u32>),
) -> Groups<'a> {
    let mut names = Vec::new();
    let mut numbers = HashMap::new();
    let active = costs.functions();
    let mut group_for = |symbol: &'a Symbol| {
        let name = (symbol.origin != SymbolOrigin::Skipped).then(|| key(symbol));
        *numbers.entry(name).or_insert_with(|| {
            names.push(name);
            u32::try_from(names.len() - 1).expect("the symbol limit fits u32")
        })
    };
    let (grouped, functions) = if active.len() >= profile.symbols().len().div_ceil(2) {
        let group_of: Vec<_> = profile.symbols().iter().map(&mut group_for).collect();
        group_costs(profile, costs, names.len(), |id| {
            group_of[id.index()] as usize
        })
    } else {
        // Use dense indexing over just the active ID range when compact, or
        // sparse indexing for a selection spread across a much larger recording.
        let (start, end) = active
            .iter()
            .map(|id| id.index())
            .fold((usize::MAX, 0), |(start, end), id| {
                (start.min(id), end.max(id + 1))
            });
        let start = start.min(end);
        let span = end - start;
        if span <= active.len().saturating_mul(8) {
            let mut group_of = vec![0u32; span];
            for &id in active {
                group_of[id.index() - start] = group_for(profile.symbol(id));
            }
            group_costs(profile, costs, names.len(), |id| {
                group_of[id.index() - start] as usize
            })
        } else {
            let group_of: HashMap<_, _> = active
                .iter()
                .map(|&id| (id, group_for(profile.symbol(id))))
                .collect();
            group_costs(profile, costs, names.len(), |id| group_of[&id] as usize)
        }
    };
    ranked_groups(by, sort, limit, &names, &grouped, &functions, |key| {
        key.map(&label)
    })
}

/// A lookup for the active physical sites of a selection. The file and
/// line of a sampled frame are attributes of its site, not its function.
pub(crate) enum SiteIndex {
    Dense(Vec<u32>),
    Sparse(HashMap<FrameId, u32>),
}

impl SiteIndex {
    fn new(profile: &Profile, costs: &Costs) -> Self {
        // Active paths can vastly outnumber sites. When the selected set
        // is narrow, avoid clearing the recording's entire site table.
        if costs.path_count() >= profile.site_count().div_ceil(2) {
            Self::Dense(vec![u32::MAX; profile.site_count()])
        } else {
            Self::Sparse(HashMap::new())
        }
    }

    fn group(&mut self, frame: FrameId, register: impl FnOnce() -> u32) -> usize {
        match self {
            Self::Dense(ids) => {
                let slot = &mut ids[frame.index()];
                if *slot == u32::MAX {
                    *slot = register();
                }
                *slot as usize
            }
            Self::Sparse(ids) => *ids.entry(frame).or_insert_with(register) as usize,
        }
    }

    pub(crate) fn cost(&self, profile: &Profile, costs: &Costs, groups: usize) -> Vec<Cost> {
        match self {
            Self::Dense(ids) => costs.by_path_group(groups, |path| {
                ids[profile.frame_site(path).expect("not root").index()] as usize
            }),
            Self::Sparse(ids) => costs.by_path_group(groups, |path| {
                ids[&profile.frame_site(path).expect("not root")] as usize
            }),
        }
    }
}

pub(crate) fn site_index<'a>(
    profile: &'a Profile,
    costs: &Costs,
    mut group_for: impl FnMut(FrameSite<'a>) -> u32,
) -> SiteIndex {
    let mut index = SiteIndex::new(profile, costs);
    for path in costs.active_paths() {
        let frame = profile.frame_site(path).expect("not root");
        index.group(frame, || group_for(profile.site(frame)));
    }
    index
}

/// Only producer-observed positive source lines, without definition fallback.
pub(crate) fn observed_line_key(site: FrameSite<'_>) -> (&str, u32) {
    if site.source_file.is_some() && !site.file.is_empty() && site.line != 0 {
        (site.file, site.line)
    } else {
        ("", 0)
    }
}

fn groups_by_site<'a, K: Copy + std::hash::Hash + Eq>(
    profile: &'a Profile,
    costs: &Costs,
    by: GroupBy,
    sort: Sort,
    limit: RowLimit,
    key: impl Fn(FrameSite<'a>) -> K,
    label: impl Fn(K) -> (&'a str, Option<u32>),
) -> Groups<'a> {
    let mut names = Vec::new();
    let mut numbers = HashMap::new();
    let mut memberships = Vec::new();
    let broad = costs.path_count() >= profile.site_count().div_ceil(2);
    // Observed file names are interned. A broad file query hashes each
    // distinct observed file once; definition fallback still uses its
    // full name, so identical paths from either source share a group.
    let mut source_groups =
        (broad && by == GroupBy::File).then(|| vec![u32::MAX; profile.source_file_count()]);
    let skipped = profile.skipped();
    let mut register = |site: FrameSite<'a>| {
        let mut intern = || {
            let name = (skipped != Some(site.symbol)).then(|| key(site));
            *numbers.entry(name).or_insert_with(|| {
                names.push(name);
                u32::try_from(names.len() - 1).expect("the site limit fits u32")
            })
        };
        let group = if let (Some(file), Some(groups)) = (site.source_file, &mut source_groups) {
            let slot = &mut groups[file.index()];
            if *slot == u32::MAX {
                *slot = intern();
            }
            *slot
        } else {
            intern()
        };
        memberships.push((group, site.symbol));
        group
    };
    // Dense discovery is a sequential scan; the sparse case registers
    // sites while walking the cost tree to avoid scanning it twice.
    let grouped = if broad {
        let index = site_index(profile, costs, &mut register);
        index.cost(profile, costs, names.len())
    } else {
        let mut index = SiteIndex::new(profile, costs);
        costs.by_growing_path_group(|path| {
            let frame = profile.frame_site(path).expect("not root");
            index.group(frame, || register(profile.site(frame)))
        })
    };
    let functions = membership_counts(names.len(), profile.symbols().len(), memberships);
    ranked_groups(by, sort, limit, &names, &grouped, &functions, |key| {
        key.map(&label)
    })
}

/// A logical function may have many sites in a group. A compact bit
/// table is cheap when there are few groups; otherwise sort the observed
/// pairs without allocating a product of group and function counts.
fn membership_counts(
    groups: usize,
    symbols: usize,
    mut memberships: Vec<(u32, SymbolId)>,
) -> Vec<usize> {
    let mut functions = vec![0usize; groups];
    if let Some(bits) = groups.checked_mul(symbols)
        && bits.div_ceil(64) <= memberships.len().div_ceil(2)
    {
        let mut seen = vec![0u64; bits.div_ceil(64)];
        for (group, symbol) in memberships {
            let id = group as usize * symbols + symbol.index();
            let bit = 1u64 << (id % 64);
            let word = &mut seen[id / 64];
            functions[group as usize] += usize::from(*word & bit == 0);
            *word |= bit;
        }
    } else {
        memberships.sort_unstable();
        memberships.dedup();
        for (group, _) in memberships {
            functions[group as usize] += 1;
        }
    }
    functions
}

fn ranked_groups<'a, K: Copy>(
    by: GroupBy,
    sort: Sort,
    limit: RowLimit,
    names: &[K],
    grouped: &[Cost],
    functions: &[usize],
    // none for the group of skipped stacks.
    label: impl Fn(K) -> Option<(&'a str, Option<u32>)>,
) -> Groups<'a> {
    let count = grouped.iter().filter(|cost| cost.total != 0).count();
    let take = limit.rows().min(count);
    let present = || (0..names.len()).filter(|&group| grouped[group].total != 0);
    let group_label = |group: usize| label(names[group]).unwrap_or((SKIPPED, None));
    let row = |group: usize| {
        let (name, line) = group_label(group);
        GroupRow {
            name,
            line,
            skipped: label(names[group]).is_none(),
            functions: functions[group],
            own: grouped[group].own,
            total: grouped[group].total,
        }
    };
    let rows = if take > count / 2 {
        // A full or near-full answer sorts concrete rows directly, avoiding
        // indirection through the cost and name tables on every comparison.
        let mut rows = Vec::with_capacity(count);
        rows.extend(present().map(row));
        match sort {
            Sort::Own => rank(&mut rows, take, |r| {
                (Reverse(r.own), Reverse(r.total), r.name, r.line)
            }),
            Sort::Total => rank(&mut rows, take, |r| {
                (Reverse(r.total), Reverse(r.own), r.name, r.line)
            }),
            Sort::Name => rank(&mut rows, take, |r| (r.name, r.line)),
        }
        rows
    } else {
        // A short answer ranks compact indices and constructs only the rows
        // that will be returned.
        let mut ids = Vec::with_capacity(count);
        ids.extend(present());
        match sort {
            Sort::Own => rank(&mut ids, take, |&group| {
                (
                    Reverse(grouped[group].own),
                    Reverse(grouped[group].total),
                    group_label(group),
                )
            }),
            Sort::Total => rank(&mut ids, take, |&group| {
                (
                    Reverse(grouped[group].total),
                    Reverse(grouped[group].own),
                    group_label(group),
                )
            }),
            Sort::Name => rank(&mut ids, take, |&group| group_label(group)),
        }
        ids.into_iter().map(row).collect()
    };
    Groups {
        by,
        sort,
        count,
        rows,
        source_line_evidence: None,
        inline_evidence: None,
    }
}

fn group_costs(
    profile: &Profile,
    costs: &Costs,
    count: usize,
    group_of: impl Fn(SymbolId) -> usize,
) -> (Vec<Cost>, Vec<usize>) {
    let grouped = costs.by_group_with(profile, count, &group_of);
    let mut functions = vec![0usize; count];
    for &id in costs.functions() {
        functions[group_of(id)] += 1;
    }
    (grouped, functions)
}

fn rank<T, K: Ord>(rows: &mut Vec<T>, take: usize, key: impl Fn(&T) -> K) {
    if take < rows.len() {
        rows.select_nth_unstable_by_key(take, &key);
        rows.truncate(take);
    }
    rows.sort_unstable_by_key(key);
}
