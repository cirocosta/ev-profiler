//! Functions by cost, one by one and added up by module or file.

use super::RowLimit;
use crate::{Costs, Profile, Sort, Symbol, SymbolId};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::HashMap;

/// JSON-OUT-5
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Function<'a> {
    pub name: &'a str,
    pub module: &'a str,
    pub file: &'a str,
    pub line: u32,
}

impl<'a> From<&'a Symbol> for Function<'a> {
    fn from(symbol: &'a Symbol) -> Self {
        Self {
            name: &symbol.name,
            module: &symbol.module,
            file: &symbol.file,
            line: symbol.line,
        }
    }
}

/// JSON-OUT-6
#[derive(Clone, Debug, Serialize)]
pub struct Functions<'a> {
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

/// TEXT-10: the functions of a selection in some order. `own_only`
/// leaves out functions that only call others.
pub fn functions<'a>(
    profile: &'a Profile,
    costs: &Costs,
    sort: Sort,
    own_only: bool,
    limit: RowLimit,
) -> Functions<'a> {
    let sorted;
    let ids: &[SymbolId] = match (sort, own_only) {
        (Sort::Own, true) => costs.hot(),
        (Sort::Own, false) => costs.functions(),
        (_, _) => {
            sorted = costs.functions_by(profile, sort);
            &sorted
        }
    };
    let qualifies = |id: &&SymbolId| !own_only || costs.function(**id).own != 0;
    Functions {
        sort,
        count: ids.iter().filter(qualifies).count(),
        rows: ids
            .iter()
            .filter(qualifies)
            .take(limit.rows())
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

/// What `top --by` adds functions up by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupBy {
    Module,
    File,
}

/// JSON-OUT-12
#[derive(Clone, Debug, Serialize)]
pub struct Groups<'a> {
    pub by: GroupBy,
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

/// TEXT-16: the functions of a selection added up by module or by
/// file. A group's total counts a stack once, however many of the
/// group's functions are on it (COST-10).
pub fn groups<'a>(
    profile: &'a Profile,
    costs: &Costs,
    by: GroupBy,
    sort: Sort,
    limit: RowLimit,
) -> Groups<'a> {
    let key = |symbol: &'a Symbol| -> &'a str {
        match by {
            GroupBy::Module => &symbol.module,
            GroupBy::File => &symbol.file,
        }
    };
    let mut names: Vec<&str> = Vec::new();
    let mut numbers: HashMap<&str, u32> = HashMap::new();
    let group_of: Vec<u32> = profile
        .symbols()
        .iter()
        .map(|symbol| {
            *numbers.entry(key(symbol)).or_insert_with(|| {
                names.push(key(symbol));
                u32::try_from(names.len() - 1).expect("the symbol limit fits u32")
            })
        })
        .collect();
    let grouped = costs.by_group(profile, &group_of, names.len());
    let mut functions = vec![0usize; names.len()];
    for function in costs.functions() {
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
