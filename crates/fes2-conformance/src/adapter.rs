//! The seam between the grader and the tool it grades.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::json::Object;

/// How a tool answers. Implement this to grade a tool in the same process, or use
/// [`CommandAdapter`](crate::CommandAdapter) to run a program.
///
/// Every answer is a JSON object, in the shape Pyrite's `conformance/ADAPTER.md` gives. An `Err`
/// fails the cases that needed the answer, and the run goes on. Up to four calls may run at once,
/// each on its own KB.
pub trait Adapter: Sync {
    /// `{"paths": [...]}`: every entry file the tool finds, relative to the KB, with `/`.
    ///
    /// # Errors
    /// When the tool gives no answer.
    fn list(&self, kb: &KbCopy) -> Result<Object, AdapterError>;

    /// The tool's reading of one entry file, or `{"refuse": "<reason>"}`.
    ///
    /// # Errors
    /// When the tool gives no answer. A refusal is an answer.
    fn read(&self, kb: &KbCopy, path: &str) -> Result<Object, AdapterError>;

    /// `{"declarations": [...]}`: the tool's answer to each `meta_fields` declaration, and, when
    /// a type takes `defaults`, what the tool expands it to.
    ///
    /// # Errors
    /// When the tool gives no answer.
    fn declarations(&self, kb: &KbCopy) -> Result<Object, AdapterError>;

    /// Write the id the tool reads into each entry file that has none, and answer the refused
    /// paths. Called only at [`Level::L0Plus`](crate::Level::L0Plus), on a copy of its own.
    ///
    /// # Errors
    /// When the tool gives no answer.
    fn pin(&self, kb: &KbCopy) -> Result<Object, AdapterError>;
}

/// A temporary copy of a KB, committed to a new git repository, for a tool to work on.
#[derive(Debug)]
pub struct KbCopy {
    pub(crate) dir: PathBuf,
    pub(crate) scratch: PathBuf,
    pub(crate) fixture: String,
}

impl KbCopy {
    /// The KB's folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// A folder outside the KB where an adapter may keep an index or a registry. It lasts as
    /// long as this copy.
    #[must_use]
    pub fn scratch(&self) -> &Path {
        &self.scratch
    }

    /// The fixture's name, or `rebuild/<vector>`. It is there for test doubles: a real adapter
    /// must not use it to answer.
    #[must_use]
    pub fn fixture(&self) -> &str {
        &self.fixture
    }
}

/// Why a tool gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterError(String);

impl AdapterError {
    /// An error with a message for the report.
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for AdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AdapterError {}
