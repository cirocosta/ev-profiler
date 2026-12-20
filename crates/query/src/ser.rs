//! How values of the model and of the analysis are written in the
//! JSON form. Those crates know nothing of serialization, so the
//! members that hold their types name one of these.
//!
//! The names are part of schema 1 (JSON-OUT-2) and are spelled out
//! here: how a kind prints for a person may change, what a program
//! reads may not, and a new variant does not compile until it has a
//! name.

use evp_analysis::{Cost, Sort};
use evp_model::{Kind, Unit};
use serde::Serializer;
use serde::ser::SerializeStruct;

pub(super) fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Intervals => "intervals",
        Kind::Points => "points",
        Kind::Aggregate => "aggregate",
    }
}

pub(super) fn unit_name(unit: Unit) -> &'static str {
    match unit {
        Unit::Time => "time",
        Unit::Samples => "samples",
        Unit::Bytes => "bytes",
        Unit::Count => "count",
    }
}

pub(super) fn sort_name(sort: Sort) -> &'static str {
    match sort {
        Sort::Own => "own",
        Sort::Total => "total",
        Sort::Name => "name",
    }
}

// serde hands a reference to whatever it writes.
#[allow(clippy::trivially_copy_pass_by_ref)]
pub(super) fn kind<S: Serializer>(kind: &Kind, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(kind_name(*kind))
}

// serde hands a reference to whatever it writes.
#[allow(clippy::trivially_copy_pass_by_ref)]
pub(super) fn unit<S: Serializer>(unit: &Unit, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(unit_name(*unit))
}

// serde hands a reference to whatever it writes.
#[allow(clippy::trivially_copy_pass_by_ref)]
pub(super) fn sort<S: Serializer>(sort: &Sort, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(sort_name(*sort))
}

/// JSON-OUT-8: `{"own", "total"}`.
pub(super) fn cost<S: Serializer>(cost: &Cost, to: S) -> Result<S::Ok, S::Error> {
    let mut members = to.serialize_struct("Cost", 2)?;
    members.serialize_field("own", &cost.own)?;
    members.serialize_field("total", &cost.total)?;
    members.end()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_out_2_the_names_of_schema_1() {
        let kinds = [Kind::Intervals, Kind::Points, Kind::Aggregate].map(kind_name);
        assert_eq!(kinds, ["intervals", "points", "aggregate"]);
        let units = [Unit::Time, Unit::Samples, Unit::Bytes, Unit::Count].map(unit_name);
        assert_eq!(units, ["time", "samples", "bytes", "count"]);
        let sorts = [Sort::Own, Sort::Total, Sort::Name].map(sort_name);
        assert_eq!(sorts, ["own", "total", "name"]);
    }
}
