//! A V8 `.cpuprofile`. Rules are CPUPROFILE-n in
//! docs/spec/import-chrome.md.

use crate::error::Flaw;
use ev_profile::{Limits, Profile};

pub(crate) const FORMAT: &str = "cpuprofile";

pub(crate) fn read(_text: &str, _limits: Limits) -> Result<Profile, Flaw> {
    Err("this format is not read yet".into())
}
