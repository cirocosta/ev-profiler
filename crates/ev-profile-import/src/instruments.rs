//! The XML of `xctrace export` for a Time Profiler table. Rules are
//! XML-n in docs/spec/import-instruments.md.

use crate::error::Flaw;
use ev_profile::{Limits, Profile};

pub(crate) const FORMAT: &str = "instruments";

pub(crate) fn read(_text: &str, _limits: Limits) -> Result<Profile, Flaw> {
    Err("this format is not read yet".into())
}
