//! Running the graders and adapters that are programs.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Python 3.11 or later, which `run.py` needs. Without it a test is skipped, except in CI, which
/// must have it.
pub fn python() -> Option<&'static str> {
    let check = "import sys; sys.exit(sys.version_info < (3, 11))";
    let found = ["python3", "python"].into_iter().find(|python| {
        let mut command = Command::new(python);
        command.args(["-I", "-c", check]).stderr(Stdio::null());
        command.status().is_ok_and(|status| status.success())
    });
    if found.is_none() {
        assert!(!in_ci(), "CI needs Python 3.11 or later");
        eprintln!("skipped: no Python 3.11 or later");
    }
    found
}

pub fn in_ci() -> bool {
    std::env::var_os("CI").is_some()
}

/// A path as one word of a command line. Single quotes keep Windows' backslashes.
pub fn word(path: &Path) -> String {
    format!("'{}'", path.display())
}

/// The command line of a Python script and its arguments.
pub fn script(python: &str, words: &[&str]) -> String {
    format!("{python} -X utf8 {}", words.join(" "))
}

pub fn in_tests(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(path)
}

/// `fes2-conformance` on `suite`, away from the repository a git hook may be running for.
pub fn grader(suite: &Path) -> Command {
    let mut command = without_git(env!("CARGO_BIN_EXE_fes2-conformance"));
    command.arg("--suite").arg(suite);
    command
}

pub fn without_git(program: &str) -> Command {
    let mut command = Command::new(program);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("UTF-8")
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
