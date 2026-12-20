//! Two selections compared function by function.

use super::RowLimit;
use crate::{Cost, Costs, Profile, Selection, Unit};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt;

/// DIFF-6: what orders the rows of a comparison.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffSort {
    /// by the change in share of the selection.
    #[default]
    Share,
    /// by the change in weight.
    Weight,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffError {
    /// DIFF-2
    Units { before: Unit, after: Unit },
    /// DIFF-2
    Events { before: String, after: String },
    /// DIFF-4: no function of the first selection is in this module.
    NoModule(String),
    /// DIFF-7
    Empty,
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
            Self::NoModule(module) => write!(f, "no function is in module {module}"),
            Self::Empty => f.write_str("one selection holds no samples"),
        }
    }
}

impl std::error::Error for DiffError {}

/// DIFF-9
#[derive(Clone, Debug, Serialize)]
pub struct Diff<'a> {
    pub sort: DiffSort,
    pub aliases: &'a [(String, String)],
    /// functions that changed in the measure of `sort`, shown or not.
    pub changed: usize,
    pub unchanged: usize,
    pub rows: Vec<DiffRow<'a>>,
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
    pub name: &'a str,
    pub module: &'a str,
    pub before: Cost,
    pub after: Cost,
    pub status: Status,
}

/// One side of a comparison.
#[derive(Clone, Copy)]
pub struct Side<'a> {
    pub profile: &'a Profile,
    pub selection: &'a Selection<'a>,
    pub costs: &'a Costs,
}

/// DIFF-5: how much the share of `a` in `whole_a` differs from that of
/// `b` in `whole_b`, as a numerator over `whole_a * whole_b`, and
/// whether it grew.
pub fn share_change(b: u64, whole_b: u64, a: u64, whole_a: u64) -> (bool, u128) {
    let left = u128::from(b) * u128::from(whole_a);
    let right = u128::from(a) * u128::from(whole_b);
    (right > left, left.abs_diff(right))
}

/// DIFF-1 to DIFF-7.
pub fn diff<'a>(
    before: Side<'a>,
    after: Side<'a>,
    aliases: &'a [(String, String)],
    sort: DiffSort,
    limit: RowLimit,
) -> Result<Diff<'a>, DiffError> {
    let (units, events) = (
        (before.selection.unit(), after.selection.unit()),
        (before.selection.event(), after.selection.event()),
    );
    if units.0 != units.1 {
        return Err(DiffError::Units {
            before: units.0,
            after: units.1,
        });
    }
    if let (Some(b), Some(a)) = events
        && b != a
    {
        return Err(DiffError::Events {
            before: b.to_owned(),
            after: a.to_owned(),
        });
    }
    let (whole_b, whole_a) = (before.costs.total(), after.costs.total());
    if sort == DiffSort::Share && (whole_b == 0 || whole_a == 0) {
        return Err(DiffError::Empty);
    }
    // DIFF-3: a function is a name and a module.
    let mut keys = HashMap::<(&str, &str), u32>::new();
    let mut names = Vec::<(&str, &str)>::new();
    let mut group = |side: Side<'a>, rename: &dyn Fn(&'a str) -> &'a str| {
        let mut group_of = vec![u32::MAX; side.profile.symbols().len()];
        for &id in side.costs.functions() {
            let symbol = side.profile.symbol(id);
            let key = (&*symbol.name, rename(&symbol.module));
            group_of[id.index()] = *keys.entry(key).or_insert_with(|| {
                names.push(key);
                u32::try_from(names.len() - 1).expect("fewer functions than the symbol limit")
            });
        }
        group_of
    };
    // DIFF-4
    let mut used = vec![false; aliases.len()];
    let groups_b = {
        let used = std::cell::RefCell::new(&mut used);
        group(
            before,
            &|module| match aliases.iter().position(|(old, _)| old == module) {
                Some(i) => {
                    used.borrow_mut()[i] = true;
                    &aliases[i].1
                }
                None => module,
            },
        )
    };
    if let Some(i) = used.iter().position(|used| !used) {
        return Err(DiffError::NoModule(aliases[i].0.clone()));
    }
    let groups_a = group(after, &|module| module);
    let costs_b = before
        .costs
        .by_group(before.profile, &groups_b, names.len());
    let costs_a = after.costs.by_group(after.profile, &groups_a, names.len());
    // DIFF-5, DIFF-6
    let mut rows: Vec<(u128, DiffRow<'a>)> = Vec::new();
    for (i, &(name, module)) in names.iter().enumerate() {
        let (b, a) = (costs_b[i], costs_a[i]);
        let size = match sort {
            DiffSort::Share => share_change(b.own, whole_b, a.own, whole_a).1,
            DiffSort::Weight => u128::from(b.own.abs_diff(a.own)),
        };
        if size == 0 {
            continue;
        }
        let status = if b.total == 0 {
            Status::New
        } else if a.total == 0 {
            Status::Gone
        } else {
            Status::Changed
        };
        rows.push((
            size,
            DiffRow {
                name,
                module,
                before: b,
                after: a,
                status,
            },
        ));
    }
    rows.sort_unstable_by_key(|&(size, row)| (Reverse(size), row.name, row.module));
    let changed = rows.len();
    Ok(Diff {
        sort,
        aliases,
        changed,
        unchanged: names.len() - changed,
        rows: rows
            .into_iter()
            .take(limit.rows())
            .map(|(_, row)| row)
            .collect(),
    })
}
