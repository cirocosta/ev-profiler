//! What goes wrong inside a decoder.

use evp_model::BuildError;
use std::borrow::Cow;
use std::fmt;

/// What goes wrong inside one decoder, before it is tagged with the
/// decoder's format name.
#[derive(Debug)]
pub enum Flaw {
    Malformed(Cow<'static, str>),
    Build(BuildError, Option<usize>),
}

/// What went wrong, without the name of the format: whoever knows
/// which decoder ran puts that first.
impl fmt::Display for Flaw {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(what) => f.write_str(what),
            Self::Build(error, None) => write!(f, "{error}"),
            Self::Build(error, Some(line)) => write!(f, "{error}, at line {line}"),
        }
    }
}

impl From<BuildError> for Flaw {
    fn from(error: BuildError) -> Self {
        Self::Build(error, None)
    }
}

/// Say on which line of a text format the model refused.
pub trait AtLine<T> {
    fn at(self, line: usize) -> Result<T, Flaw>;
}

impl<T> AtLine<T> for Result<T, BuildError> {
    fn at(self, line: usize) -> Result<T, Flaw> {
        self.map_err(|error| Flaw::Build(error, Some(line)))
    }
}

impl From<&'static str> for Flaw {
    fn from(what: &'static str) -> Self {
        Self::Malformed(what.into())
    }
}

impl From<String> for Flaw {
    fn from(what: String) -> Self {
        Self::Malformed(what.into())
    }
}
