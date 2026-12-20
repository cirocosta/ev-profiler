//! Trace Event JSON. Rules are TRACE-n and SPANS-n in
//! docs/spec/import-chrome.md.

use crate::error::Flaw;
use ev_profile::{Limits, Profile};

pub(crate) const FORMAT: &str = "chrome-trace";

pub(crate) fn read(_text: &str, _limits: Limits) -> Result<Profile, Flaw> {
    Err("this format is not read yet".into())
}
