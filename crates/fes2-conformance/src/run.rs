//! One run of a suite against one tool.

use std::collections::BTreeSet;
use std::fmt;

use crate::adapter::Adapter;
use crate::error::Error;
use crate::gaps::KnownGaps;
use crate::report::{report, Report};
use crate::suite::Suite;
use crate::{fixture, pin, rebuild, vectors};

/// How much to grade. Each level includes the ones before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Level {
    /// Reads.
    L0,
    /// Reads, and writing an id into the files that have none.
    L0Plus,
}

impl Level {
    /// Every level, lowest first.
    pub const ALL: [Self; 2] = [Self::L0, Self::L0Plus];

    /// `L0` or `L0+`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::L0 => "L0",
            Self::L0Plus => "L0+",
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What to grade, and what is known to fail.
#[derive(Debug, Clone)]
pub struct Options {
    /// The level to grade.
    pub level: Level,
    /// Grade only these fixtures. When empty, grade them all, and the `rebuild/` vectors' values.
    pub fixtures: Vec<String>,
    /// The cases the tool is known to fail.
    pub known_gaps: KnownGaps,
}

impl Options {
    /// Grade everything at `level`, with no known gaps.
    #[must_use]
    pub fn new(level: Level) -> Self {
        Self {
            level,
            fixtures: Vec::new(),
            known_gaps: KnownGaps::none(),
        }
    }
}

/// Grade `adapter` against `suite`. This prints nothing: the caller decides what to do with the
/// report. It needs `git` on the `PATH`.
///
/// # Errors
/// When the run cannot be done. A wrong answer, or no answer, is a failed case and not an error.
pub fn run(suite: &Suite, adapter: &dyn Adapter, options: &Options) -> Result<Report, Error> {
    let everything = options.fixtures.is_empty();
    let names = selected(suite, &options.fixtures)?;
    // Read every manifest first, so that a broken suite is reported before any time is spent.
    let fixtures = names
        .iter()
        .map(|name| suite.fixture(name))
        .collect::<Result<Vec<_>, _>>()?;
    let mut graded = vectors::check_hash(&suite.vectors("hash"));
    graded.extend(vectors::check_filename(&suite.vectors("filename")));
    for class in ["parse", "rebuild", "convert", "inline"] {
        graded.extend(vectors::check_shapes(&suite.vectors(class), class));
    }
    let scratch = tempfile::Builder::new()
        .prefix("kb-conformance-")
        .tempdir()
        .map_err(|e| Error::Setup(e.to_string()))?;
    for fixture in &fixtures {
        let scratch = scratch.path();
        graded.extend(fixture::grade(fixture, suite.lists(), adapter, scratch)?);
        if options.level == Level::L0Plus {
            graded.extend(pin::grade(fixture, adapter, scratch));
        }
    }
    if everything {
        let vectors = suite.vectors("rebuild");
        graded.extend(rebuild::grade(&vectors, adapter, scratch.path()));
    }
    let gaps = &options.known_gaps;
    Ok(report(graded, options.level, names, gaps, everything))
}

fn selected(suite: &Suite, wanted: &[String]) -> Result<Vec<String>, Error> {
    let known = suite.fixtures();
    if wanted.is_empty() {
        return Ok(known.to_vec());
    }
    let unknown: BTreeSet<_> = wanted.iter().filter(|w| !known.contains(w)).collect();
    if !unknown.is_empty() {
        let list = |names: Vec<&str>| names.join(", ");
        let unknown = list(unknown.into_iter().map(String::as_str).collect());
        let known = list(known.iter().map(String::as_str).collect());
        return Err(Error::UnknownFixture(format!("{unknown} (have: {known})")));
    }
    let chosen = known.iter().filter(|name| wanted.contains(name));
    Ok(chosen.cloned().collect())
}
