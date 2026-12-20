//! speedscope files. Rules are SPEEDSCOPE-n in
//! docs/spec/import-speedscope.md.

use crate::error::Flaw;
use ev_profile::{Limits, Profile};

pub(crate) const FORMAT: &str = "speedscope";

pub(crate) fn read(_text: &str, _limits: Limits) -> Result<Profile, Flaw> {
    Err("this format is not read yet".into())
}
