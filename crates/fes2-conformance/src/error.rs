//! Why a run could not be done. A wrong answer is never an error: it is a failed case.

use std::fmt;

/// A run that could not start or could not go on.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The suite directory cannot be read as a suite.
    Suite(String),
    /// An option names a fixture the suite does not have.
    UnknownFixture(String),
    /// The known-gaps file has a line that is not `<case>  #<issue>`.
    KnownGaps(String),
    /// The command line of an adapter cannot be read.
    CommandLine(String),
    /// A copy of a fixture could not be prepared (a full disk, no `git`).
    Setup(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Suite(why) => write!(f, "cannot read the suite: {why}"),
            Self::UnknownFixture(why) => write!(f, "no such fixture: {why}"),
            Self::KnownGaps(why) => write!(f, "cannot read the known gaps: {why}"),
            Self::CommandLine(why) => write!(f, "cannot read the adapter's command line: {why}"),
            Self::Setup(why) => write!(f, "cannot prepare a copy to grade: {why}"),
        }
    }
}

impl std::error::Error for Error {}
