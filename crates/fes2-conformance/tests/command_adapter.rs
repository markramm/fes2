//! `CommandAdapter`: time limits, and no process left behind.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use fes2_conformance::{run, CommandAdapter, Error, Level, Report, Suite};
use tempfile::TempDir;

use crate::support::programs::{in_tests, python};
use crate::support::{assert_failed, mirror, only};

struct Child {
    heartbeat: PathBuf,
    _dir: TempDir,
}

impl Child {
    fn beats(&self) -> u64 {
        fs::metadata(&self.heartbeat).map_or(0, |file| file.len())
    }

    fn is_running(&self) -> bool {
        // A process told to stop may finish its last write.
        sleep(Duration::from_millis(300));
        let before = self.beats();
        sleep(Duration::from_millis(1500));
        self.beats() > before
    }
}

/// Grade `typed` with an adapter that starts a child on `declarations` and then does `how`.
fn grade(python: &str, how: &str, timeout: Duration) -> (Report, Child) {
    let dir = TempDir::new().expect("a temporary folder");
    let heartbeat = dir.path().join("heartbeat");
    let text = |path: &Path| path.to_str().expect("UTF-8").to_owned();
    let args = [
        "-I".to_owned(),
        "-X".to_owned(),
        "utf8".to_owned(),
        text(&in_tests("adapters/leaves_a_child.py")),
        how.to_owned(),
        text(&heartbeat),
        text(&mirror().join("adapters/stub")),
    ];
    let adapter = CommandAdapter::new(python, args).with_timeout(timeout);
    let suite = Suite::load(mirror()).expect("the suite loads");
    let report = run(&suite, &adapter, &only("typed", Level::L0, "")).expect("it runs");
    let child = Child {
        heartbeat,
        _dir: dir,
    };
    assert!(
        child.beats() > 0,
        "the child never ran, so this proves nothing"
    );
    (report, child)
}

const LONG: Duration = Duration::from_secs(120);
/// Long enough for Python to start on a busy machine.
const SHORT: Duration = Duration::from_secs(8);

#[test]
fn a_crash_or_no_json_fails_its_own_case_and_stops_what_the_adapter_started() {
    let Some(python) = python() else { return };
    for (how, says) in [
        ("crashes", "failed"),
        ("prints-no-json", "no JSON document"),
    ] {
        let (report, child) = grade(python, how, LONG);
        let why = assert_failed(&report, &["typed/declarations"]);
        assert!(why.contains(says), "{how}: {why}");
        assert!(!child.is_running(), "{how}: a process is left");
    }
}

#[test]
fn a_call_that_takes_too_long_fails_its_own_case_and_is_stopped() {
    let Some(python) = python() else { return };
    // The second adapter ends at once, but its child keeps the output open.
    for how in ["hangs", "holds-the-pipe"] {
        let started = Instant::now();
        let (report, child) = grade(python, how, SHORT);
        let why = assert_failed(&report, &["typed/declarations"]);
        assert!(why.contains("timed out after 8s"), "{how}: {why}");
        assert!(
            started.elapsed() < Duration::from_secs(50),
            "{how}: it waited"
        );
        assert!(!child.is_running(), "{how}: a process is left");
    }
}

#[test]
fn what_an_adapter_leaves_running_after_a_good_answer_is_its_own_business() {
    let Some(python) = python() else { return };
    let (report, child) = grade(python, "answers", LONG);
    // It answers no declarations, which is wrong but is an answer.
    let why = assert_failed(
        &report,
        &[
            "typed/declarations",
            "typed/declarations:types.source_note:claims[].outcome",
            "typed/declarations:types.source_note:provenance.agent_confidence",
            "typed/declarations:types.source_note:sources[].verified",
            "typed/declarations:types.source_note:sources[].verified_date",
        ],
    );
    assert!(why.contains("does not report"), "{why}");
    assert!(child.is_running(), "the adapter's server was stopped");
    // Without its folder the child cannot write, and ends.
}

#[test]
fn a_full_error_pipe_does_not_stop_the_answer() {
    let Some(python) = python() else { return };
    let noisy = "import sys; sys.stderr.write('x' * 2_000_000); print('{\"paths\": []}')";
    let adapter = CommandAdapter::new(python, ["-I", "-c", noisy]).with_timeout(LONG);
    let suite = Suite::load(mirror()).expect("the suite loads");
    let report = run(&suite, &adapter, &only("defaults", Level::L0, "")).expect("it runs");
    let passed = |name: &str| {
        let case = report.cases().iter().find(|case| case.name == name);
        case.is_some_and(|case| case.reason.is_none())
    };
    assert!(passed("defaults/list") && passed("defaults/meta-deleted"));
}

#[test]
fn a_program_that_does_not_exist_fails_cases_and_an_empty_one_is_an_error() {
    let suite = Suite::load(mirror()).expect("the suite loads");
    let adapter = CommandAdapter::new("no-such-adapter", [""; 0]);
    let report = run(&suite, &adapter, &only("defaults", Level::L0, "")).expect("it runs");
    let why = assert_failed(
        &report,
        &[
            "defaults/list",
            "defaults/meta-deleted",
            "defaults/declarations",
        ],
    );
    assert!(why.contains("could not run"), "{why}");
    let empty = CommandAdapter::from_command_line("  ");
    assert!(matches!(empty, Err(Error::CommandLine(_))));
}

#[test]
fn a_time_limit_may_be_as_long_as_you_like() {
    let suite = Suite::load(mirror()).expect("the suite loads");
    let adapter = CommandAdapter::new("git", ["--version"]).with_timeout(Duration::MAX);
    let report = run(&suite, &adapter, &only("defaults", Level::L0, "")).expect("it runs");
    assert!(!report.is_success(), "git is not an adapter");
}

/// The adapter is in a group of its own, so a terminal's Ctrl-C reaches only the grader.
#[cfg(unix)]
#[test]
fn an_interrupted_run_stops_its_adapter_and_removes_its_copies() {
    use crate::support::programs::{grader, script, word};
    let Some(python) = python() else { return };
    let dir = TempDir::new().expect("a temporary folder");
    let copies = dir.path().join("tmp");
    fs::create_dir(&copies).expect("a folder");
    let child = Child {
        heartbeat: dir.path().join("heartbeat"),
        _dir: dir,
    };
    let (ours, stub) = (
        in_tests("adapters/leaves_a_child.py"),
        mirror().join("adapters/stub"),
    );
    let words = [&word(&ours), "hangs", &word(&child.heartbeat), &word(&stub)];
    let mut run = grader(&mirror())
        .args([
            "--adapter",
            &script(python, &words),
            "--level",
            "L0",
            "--fixture",
            "typed",
        ])
        .env("TMPDIR", &copies)
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("it runs");
    let started = Instant::now();
    while child.beats() == 0 {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the adapter never ran"
        );
        sleep(Duration::from_millis(20));
    }
    let stop = ["-INT".to_owned(), run.id().to_string()];
    let sent = std::process::Command::new("kill").args(stop).status();
    assert!(sent.expect("kill runs").success());
    let status = run.wait().expect("it ends");
    assert_eq!(status.code(), Some(130));
    assert!(
        started.elapsed() < Duration::from_secs(50),
        "it waited for the adapter"
    );
    assert!(!child.is_running(), "a process is left");
    let left: Vec<_> = fs::read_dir(&copies).expect("a folder").collect();
    assert!(left.is_empty(), "{left:?}");
}

#[cfg(unix)]
#[test]
fn an_adapter_that_leaves_its_process_group_is_still_stopped_in_time() {
    let Some(python) = python() else { return };
    let started = Instant::now();
    let (report, _child) = grade(python, "changes-group", SHORT);
    let why = assert_failed(&report, &["typed/declarations"]);
    assert!(why.contains("timed out"), "{why}");
    assert!(
        started.elapsed() < Duration::from_secs(50),
        "it waited for the adapter"
    );
}
