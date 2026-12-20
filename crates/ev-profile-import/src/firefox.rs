//! Processed profiles of the Firefox Profiler and of Samply. Rules are
//! FIREFOX-n in docs/spec/import-firefox.md.

use crate::error::Flaw;
use ev_profile::{Limits, Profile};

pub(crate) const FORMAT: &str = "firefox";

pub(crate) fn read(_text: &str, _limits: Limits) -> Result<Profile, Flaw> {
    Err("this format is not read yet".into())
}
