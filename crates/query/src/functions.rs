//! Functions by cost, one by one and added up by module or file.

use super::RowLimit;
use evp_analysis::{Costs, Sort};
use evp_model::{Profile, Symbol, SymbolOrigin};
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
    /// whether the name is an address that no symbol was found for.
    /// A function that its author named `0x42` is `Named`.
    #[serde(
        rename = "address",
        skip_serializing_if = "super::ser::named",
        serialize_with = "super::ser::address"
    )]
    pub origin: SymbolOrigin,
}

impl<'a> From<&'a Symbol> for Function<'a> {
    fn from(symbol: &'a Symbol) -> Self {
        Self {
            name: &symbol.name,
            module: &symbol.module,
            file: &symbol.file,
            line: symbol.line,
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
    pub rows: Vec<FunctionRow<'a>>,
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
}

impl GroupBy {
    pub(crate) fn key(self, symbol: &Symbol) -> &str {
        match self {
            Self::Module => &symbol.module,
            Self::File => &symbol.file,
        }
    }
}

/// What `top --by` answers in place of functions: one row per module
/// or per file.
#[derive(Clone, Debug, Serialize)]
pub struct Groups<'a> {
    pub by: GroupBy,
    #[serde(serialize_with = "super::ser::sort")]
    pub sort: Sort,
    /// how many groups have a cost, shown or not.
    pub count: usize,
    pub rows: Vec<GroupRow<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct GroupRow<'a> {
    /// empty for functions whose module or file is not known.
    pub name: &'a str,
    /// how many of its functions have a cost.
    pub functions: usize,
    pub own: u64,
    pub total: u64,
}

/// the functions of a selection added up by module or by
/// file. A group's total counts a stack once, however many of the
/// group's functions are on it.
pub fn groups<'a>(
    profile: &'a Profile,
    costs: &Costs,
    by: GroupBy,
    sort: Sort,
    limit: RowLimit,
) -> Groups<'a> {
    let mut names: Vec<&str> = Vec::new();
    let mut numbers: HashMap<&str, u32> = HashMap::new();
    let active = costs.functions();
    let mut group_for = |symbol: &'a Symbol| {
        let name = by.key(symbol);
        *numbers.entry(name).or_insert_with(|| {
            names.push(name);
            u32::try_from(names.len() - 1).expect("the symbol limit fits u32")
        })
    };
    // The cost tree visits only functions with a cost. On a narrow
    // selection, avoid interning every name; on a broad one, the ordered
    // symbol scan has better memory locality than the cost-ordered IDs.
    let group_of = if active.len() >= profile.symbols().len().div_ceil(2) {
        profile.symbols().iter().map(&mut group_for).collect()
    } else {
        let slots = active.iter().map(|id| id.index() + 1).max().unwrap_or(0);
        let mut group_of = vec![0u32; slots];
        for &id in active {
            group_of[id.index()] = group_for(profile.symbol(id));
        }
        group_of
    };
    let grouped = costs.by_group(profile, &group_of, names.len());
    let mut functions = vec![0usize; names.len()];
    for function in active {
        functions[group_of[function.index()] as usize] += 1;
    }
    let mut rows: Vec<_> = (0..names.len())
        .filter(|&group| grouped[group].total != 0)
        .map(|group| GroupRow {
            name: names[group],
            functions: functions[group],
            own: grouped[group].own,
            total: grouped[group].total,
        })
        .collect();
    match sort {
        Sort::Own => rows.sort_unstable_by_key(|r| (Reverse(r.own), Reverse(r.total), r.name)),
        Sort::Total => rows.sort_unstable_by_key(|r| (Reverse(r.total), Reverse(r.own), r.name)),
        Sort::Name => rows.sort_unstable_by_key(|r| r.name),
    }
    let count = rows.len();
    rows.truncate(limit.rows());
    Groups {
        by,
        sort,
        count,
        rows,
    }
}
