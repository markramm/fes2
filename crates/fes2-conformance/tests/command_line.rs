//! The `fes2-conformance` program: options, exit codes and output.

use std::fs;
use std::process::Output;

use fes2_conformance::Json;
use tempfile::TempDir;

use crate::support::programs::{grader, python, script, stderr, stdout, without_git, word};
use crate::support::{at, mirror, SuiteCopy};

fn grade(suite: &SuiteCopy, python: &str, options: &[&str]) -> Output {
    let stub = script(python, &[&word(&suite.path().join("adapters/stub"))]);
    let mut command = grader(suite.path());
    command.args(["--adapter", &stub, "--level", "L0", "--fixture", "typed"]);
    command.args(options).output().expect("it runs")
}

#[test]
fn a_usage_error_exits_2_and_says_why() {
    let missing = mirror().join("nothing-here");
    let suite = mirror();
    for (suite, options, says) in [
        (
            &suite,
            ["--level", "L1", "--adapter", "x"],
            "not in this suite yet",
        ),
        (
            &suite,
            ["--level", "l0", "--adapter", "x"],
            "unknown level \"l0\"",
        ),
        (&suite, ["--level", "L0", "--adapter", ""], "it is empty"),
        (&suite, ["--level", "L0", "--adapter", "'x"], "no closing '"),
        (
            &missing,
            ["--level", "L0", "--adapter", "x"],
            "cannot read the suite",
        ),
    ] {
        let output = grader(suite).args(options).output().expect("it runs");
        assert_eq!(output.status.code(), Some(2), "{options:?}");
        assert!(stderr(&output).contains(says), "{}", stderr(&output));
    }
    let output = grader(&suite)
        .args(["--level", "L0", "--adapter", "x", "--fixture", "nope"])
        .output()
        .expect("it runs");
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("no such fixture: nope"));
}

#[test]
fn the_exit_code_and_the_output_say_what_failed() {
    let Some(python) = python() else { return };
    let suite = SuiteCopy::new();
    let output = grade(&suite, python, &[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.starts_with("L0: ") && text.contains(" 0 failed (1 fixtures;"),
        "{text}"
    );
    let verbose = stdout(&grade(&suite, python, &["-v"]));
    assert!(verbose.contains("PASS typed/list\n"), "{verbose}");

    // The stub's own known-gaps file is used unless told otherwise.
    suite.write("known-gaps/stub.txt", "typed/list  #7\n");
    let output = grade(&suite, python, &[]);
    assert_eq!(output.status.code(), Some(1));
    let line = "FAIL typed/list  -- passes but is on the known-gaps list (#7): remove the line\n";
    assert!(stdout(&output).starts_with(line), "{}", stdout(&output));
    let output = grade(&suite, python, &["--no-known-gaps"]);
    assert_eq!(output.status.code(), Some(0));
    let gaps = suite.path().join("other.txt");
    suite.write("other.txt", "typed/list  7\n");
    let output = grade(
        &suite,
        python,
        &["--known-gaps", gaps.to_str().expect("UTF-8")],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("line 1"), "{}", stderr(&output));
}

#[test]
fn the_report_can_be_json() {
    let Some(python) = python() else { return };
    let suite = SuiteCopy::new();
    suite.write("known-gaps/stub.txt", "typed/list  #7\n");
    let output = grade(&suite, python, &["--json"]);
    assert_eq!(output.status.code(), Some(1));
    let mut report = Json::parse(&stdout(&output)).expect("one JSON document");
    assert_eq!(*at(&mut report, &["level"]), "L0".into());
    assert_eq!(*at(&mut report, &["failed"]), 1.into());
    assert_eq!(*at(&mut report, &["gaps"]), 0.into());
    let cases = at(&mut report, &["cases"]).clone();
    let list =
        cases.as_array().expect("cases").iter().find(|case| {
            case.as_object().and_then(|case| case["name"].as_str()) == Some("typed/list")
        });
    let list = list.and_then(Json::as_object).expect("the case");
    assert_eq!(list["verdict"], "fail".into());
    assert!(list.contains_key("reason"));
}

/// The user's git setup, and a git hook that started the run, stay out of it.
#[test]
fn the_users_git_setup_does_not_reach_the_copies() {
    let Some(python) = python() else { return };
    let home = TempDir::new().expect("a temporary folder");
    let hooks = home.path().join("hooks");
    let template = home.path().join("template");
    fs::create_dir_all(template.join("hooks")).expect("a folder");
    fs::create_dir(&hooks).expect("a folder");
    let mark = home.path().join("hook-ran");
    let hook = format!("#!/bin/sh\ntouch {}\nexit 1\n", slashed(&mark));
    for dir in [&hooks, &template.join("hooks")] {
        for name in ["pre-commit", "post-commit"] {
            fs::write(dir.join(name), &hook).expect("a hook");
            executable(&dir.join(name));
        }
    }
    // A hook named in the config is not a file, so `core.hooksPath` does not turn it off.
    let config = format!(
        "[core]\nautocrlf = input\nsafecrlf = true\nhooksPath = {}\n[init]\ntemplateDir = {}\n\
         [commit]\ngpgSign = true\n[hook \"x\"]\nevent = pre-commit\ncommand = touch {}\n",
        slashed(&hooks),
        slashed(&template),
        slashed(&mark)
    );
    fs::write(home.path().join(".gitconfig"), config).expect("a config");
    let elsewhere = home.path().join("elsewhere.git");

    let suite = SuiteCopy::new();
    let stub = script(python, &[&word(&suite.path().join("adapters/stub"))]);
    let output = grader(suite.path())
        .args(["--adapter", &stub, "--level", "L0", "--fixture", "typed"])
        .args(["--fixture", "hand-written"])
        .env("HOME", home.path())
        .env("GIT_DIR", &elsewhere)
        .output()
        .expect("it runs");
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(!mark.exists(), "a hook of the user's ran");
    assert!(
        !elsewhere.exists(),
        "it wrote to the repository of the hook that started it"
    );

    // The same setup does stop an ordinary commit, or this would prove nothing.
    let git = |args: &[&str]| {
        let mut command = without_git("git");
        command.current_dir(home.path()).env("HOME", home.path());
        command.args(["-c", "user.name=x", "-c", "user.email=x@invalid"]);
        let output = command
            .args(["-c", "commit.gpgSign=false"])
            .args(args)
            .output();
        output.expect("git runs").status.success()
    };
    assert!(git(&["init", "--quiet", "work"]));
    assert!(!git(&["-C", "work", "commit", "--allow-empty", "-m", "x"]));
    assert!(mark.exists());
}

fn slashed(path: &std::path::Path) -> String {
    path.display().to_string().replace('\\', "/")
}

#[cfg(unix)]
fn executable(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("a mode");
}

#[cfg(windows)]
fn executable(_: &std::path::Path) {}
