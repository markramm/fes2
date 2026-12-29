//! Known gaps: the cases a tool does not pass yet, each beside an open issue.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::error::Error;

/// Cases a tool is known to fail. A listed case that passes, or that does not exist, fails the
/// run, so the list only shrinks.
#[derive(Debug, Clone, Default)]
pub struct KnownGaps {
    cases: BTreeMap<String, String>,
}

impl KnownGaps {
    /// No known gaps: every failing case fails the run.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// Read a known-gaps file. A file that does not exist holds no gaps.
    ///
    /// # Errors
    /// [`Error::KnownGaps`] when the file cannot be read or a line is malformed.
    pub fn read(path: &Path) -> Result<Self, Error> {
        if !path.exists() {
            return Ok(Self::none());
        }
        let named = |why: String| Error::KnownGaps(format!("{}: {why}", path.display()));
        let text = fs::read_to_string(path).map_err(|e| named(e.to_string()))?;
        Self::parse_lines(&text).map_err(named)
    }

    /// Read known gaps from text: one `<case>  #<issue>` per line, with blank lines and lines
    /// that start with `#` skipped.
    ///
    /// # Errors
    /// [`Error::KnownGaps`] when a line is malformed.
    pub fn parse(text: &str) -> Result<Self, Error> {
        Self::parse_lines(text).map_err(Error::KnownGaps)
    }

    fn parse_lines(text: &str) -> Result<Self, String> {
        let mut cases = BTreeMap::new();
        for (index, line) in text.replace("\r\n", "\n").split(is_line_break).enumerate() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((case, issue)) = gap(line) else {
                let number = index + 1;
                return Err(format!("line {number}: not `<case>  #<issue>`: {line:?}"));
            };
            cases.insert(case.to_owned(), issue.to_owned());
        }
        Ok(Self { cases })
    }

    pub(crate) fn issue(&self, case: &str) -> Option<&str> {
        self.cases.get(case).map(String::as_str)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.cases.iter().map(|(c, i)| (c.as_str(), i.as_str()))
    }
}

/// The characters that end a line in Python.
pub(crate) fn is_line_break(c: char) -> bool {
    matches!(c, '\n'..='\r' | '\u{1c}'..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// `<case>  #<issue>`, then nothing or a remark after a space.
fn gap(line: &str) -> Option<(&str, &str)> {
    let (case, rest) = line.split_once(char::is_whitespace)?;
    let issue = rest.split_whitespace().next()?;
    let digits = issue.strip_prefix('#')?;
    let numbered = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    (!case.is_empty() && numbered).then_some((case, issue))
}
