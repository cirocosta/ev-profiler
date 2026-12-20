//! How values of the model and of the analysis are written in the
//! JSON form. Those crates know nothing of serialization, so the
//! members that hold their types name one of these.

use crate::Cost;
use serde::Serializer;
use serde::ser::SerializeStruct;
use std::fmt::Display;

/// A kind, a unit or an order by its name, which is how it prints.
pub(super) fn name<T: Display, S: Serializer>(value: &T, to: S) -> Result<S::Ok, S::Error> {
    to.collect_str(value)
}

/// JSON-OUT-8: `{"own", "total"}`.
pub(super) fn cost<S: Serializer>(cost: &Cost, to: S) -> Result<S::Ok, S::Error> {
    let mut members = to.serialize_struct("Cost", 2)?;
    members.serialize_field("own", &cost.own)?;
    members.serialize_field("total", &cost.total)?;
    members.end()
}
