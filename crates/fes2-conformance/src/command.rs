//! An adapter that is a program, as Pyrite's `conformance/ADAPTER.md` describes.

use std::ffi::OsStr;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use crate::adapter::{Adapter, AdapterError, KbCopy};
use crate::error::Error;
use crate::gaps::is_line_break;
use crate::json::{Json, Object};
use crate::process::{self, Ended, Limits};

const TIMEOUT: Duration = Duration::from_secs(120);

/// Runs `<program> <args> list|read|declarations|pin <kb-dir> [<path>]` for each question and
/// reads one JSON object from its standard output.
///
/// The program gets `CONFORMANCE_SCRATCH` ([`KbCopy::scratch`]) and `CONFORMANCE_FIXTURE`
/// ([`KbCopy::fixture`]). Each call has 120 seconds unless [`with_timeout`](Self::with_timeout)
/// says otherwise. A call that fails or runs out of time is stopped with everything it started.
#[derive(Debug, Clone)]
pub struct CommandAdapter {
    program: String,
    args: Vec<String>,
    limits: Limits,
}

impl CommandAdapter {
    /// An adapter that runs `program` with `args` before the question.
    pub fn new(
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            limits: Limits::time(TIMEOUT),
        }
    }

    /// An adapter from one string, split as a POSIX shell splits words. On Windows, write a path
    /// with `/` or in single quotes, because `\` escapes the next character.
    ///
    /// # Errors
    /// [`Error::CommandLine`] when it is empty or a quote is not closed.
    pub fn from_command_line(line: &str) -> Result<Self, Error> {
        let mut words = split_words(line).map_err(Error::CommandLine)?.into_iter();
        let program = words
            .next()
            .ok_or_else(|| Error::CommandLine("it is empty".to_owned()))?;
        Ok(Self::new(program, words))
    }

    /// Give each call this long to answer.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.limits.timeout = timeout;
        self
    }

    /// Stop the call in progress, and answer no more, once `stop` is set. A program needs this to
    /// handle Ctrl-C: each call runs in a process group of its own, which a terminal's signal does
    /// not reach. The run still ends in the usual way, and removes its copies.
    #[must_use]
    pub fn stopped_by(mut self, stop: Arc<AtomicBool>) -> Self {
        self.limits.stop = Some(stop);
        self
    }

    /// The file name of the last word, which names the adapter's known-gaps file.
    #[must_use]
    pub fn name(&self) -> String {
        let last = self.args.last().unwrap_or(&self.program);
        crate::suite::file_name(last.as_ref())
    }

    fn call(
        &self,
        kb: &KbCopy,
        question: &str,
        path: Option<&str>,
    ) -> Result<Object, AdapterError> {
        let mut command = Command::new(&self.program);
        command.args(&self.args).arg(question).arg(&kb.dir);
        command.args(path);
        for (name, _) in std::env::vars_os() {
            if is_runners_own(&name) {
                command.env_remove(name);
            }
        }
        command.env("CONFORMANCE_SCRATCH", &kb.scratch);
        command.env("CONFORMANCE_FIXTURE", &kb.fixture);
        process::run(command, &self.limits, answer)
            .map_err(|why| AdapterError::new(format!("`{question}` {why}")))
    }
}

impl Adapter for CommandAdapter {
    fn list(&self, kb: &KbCopy) -> Result<Object, AdapterError> {
        self.call(kb, "list", None)
    }

    fn read(&self, kb: &KbCopy, path: &str) -> Result<Object, AdapterError> {
        self.call(kb, "read", Some(path))
    }

    fn declarations(&self, kb: &KbCopy) -> Result<Object, AdapterError> {
        self.call(kb, "declarations", None)
    }

    fn pin(&self, kb: &KbCopy) -> Result<Object, AdapterError> {
        self.call(kb, "pin", None)
    }
}

/// Variables that belong to whoever started the runner: another run's, and the repository a git
/// hook works on, which would lead a tool away from the KB it is given.
fn is_runners_own(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with("CONFORMANCE_")
        || matches!(
            &*name,
            "GIT_DIR"
                | "GIT_WORK_TREE"
                | "GIT_INDEX_FILE"
                | "GIT_COMMON_DIR"
                | "GIT_OBJECT_DIRECTORY"
                | "GIT_NAMESPACE"
                | "GIT_PREFIX"
        )
}

fn answer(ended: &Ended) -> Result<Object, String> {
    if !ended.status.success() {
        return Err(format!("failed ({}): {}", ended.status, last_words(ended)));
    }
    let text = std::str::from_utf8(&ended.stdout)
        .map_err(|e| format!("printed text that is not UTF-8: {e}"))?;
    let answer = Json::parse(text).map_err(|e| format!("printed no JSON document: {e}"))?;
    let object = answer.as_object().cloned();
    object.ok_or_else(|| format!("printed {}, not a JSON object", answer.kind()))
}

/// The last five lines a failed program printed.
pub(crate) fn last_words(ended: &Ended) -> String {
    let printed = if ended.stderr.is_empty() {
        &ended.stdout
    } else {
        &ended.stderr
    };
    let text = String::from_utf8_lossy(printed);
    let text = text.trim().replace("\r\n", "\n");
    let lines: Vec<_> = text.split(is_line_break).collect();
    lines[lines.len().saturating_sub(5)..].join(" | ")
}

/// Split a command line as Python's `shlex.split` does.
fn split_words(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if matches!(c, ' ' | '\t' | '\r' | '\n') {
            words.extend(word.take());
            continue;
        }
        let word = word.get_or_insert_with(String::new);
        match c {
            '\\' => word.push(chars.next().ok_or("nothing follows the last `\\`")?),
            '\'' | '"' => quoted_part(c, &mut chars, word)?,
            c => word.push(c),
        }
    }
    words.extend(word);
    Ok(words)
}

fn quoted_part(quote: char, chars: &mut std::str::Chars, word: &mut String) -> Result<(), String> {
    let unclosed = || format!("no closing {quote}");
    loop {
        match chars.next().ok_or_else(unclosed)? {
            c if c == quote => return Ok(()),
            '\\' if quote == '"' => {
                let next = chars.next().ok_or_else(unclosed)?;
                if !matches!(next, '"' | '\\') {
                    word.push('\\');
                }
                word.push(next);
            }
            c => word.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::split_words;

    #[test]
    fn a_command_line_splits_as_a_shell_splits_it() {
        let words = |line| split_words(line).expect(line);
        assert_eq!(
            words("python3  -I\tan\\ adapter"),
            ["python3", "-I", "an adapter"]
        );
        assert_eq!(
            words(r#"'C:\a b\x' "say \"hi\" \n" ''"#),
            [r"C:\a b\x", r#"say "hi" \n"#, ""]
        );
        assert_eq!(words("  "), Vec::<String>::new());
        assert!(split_words("'open").is_err());
        assert!(split_words("end\\").is_err());
    }
}
