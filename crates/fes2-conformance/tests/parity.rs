//! Pyrite's `run.py` is the reference: on the same suite and adapter, both graders must give the
//! same verdict for every case and the same exit code.

use std::collections::BTreeSet;
use std::path::Path;
use std::thread;

use crate::support::programs::{
    grader, in_ci, in_tests, python, script, stderr, stdout, without_git, word,
};
use fes2_conformance::Json;

use crate::support::{at, entry, json, mirror, push, SuiteCopy};

/// `VERDICT case` for every case, and the exit code.
type Verdicts = (BTreeSet<String>, Option<i32>);

fn verdicts(output: &std::process::Output) -> Verdicts {
    let text = stdout(output);
    let case = |line: &str| {
        let mut words = line.split_whitespace();
        let verdict = words
            .next()
            .filter(|v| ["PASS", "GAP", "FAIL"].contains(v))?;
        Some(format!("{verdict} {}", words.next()?))
    };
    let cases: BTreeSet<_> = text.lines().filter_map(case).collect();
    assert!(!cases.is_empty(), "no case was graded: {}", stderr(output));
    (cases, output.status.code())
}

/// Run both graders, check that they agree, and return what they said.
fn both(python: &str, suite: &Path, adapter: &str, options: &[&str]) -> Verdicts {
    let run = |mut command: std::process::Command| {
        command
            .args(["--adapter", adapter, "--verbose"])
            .args(options);
        command.env("FES2_CONFORMANCE_CLI", fes());
        verdicts(&command.output().expect("it runs"))
    };
    let mut reference = without_git(python);
    reference
        .args(["-I", "-X", "utf8"])
        .arg(suite.join("run.py"));
    let (reference, ours) = (run(reference), run(grader(suite)));
    let differ: Vec<_> = reference.0.symmetric_difference(&ours.0).collect();
    assert!(differ.is_empty(), "{adapter} {options:?}: {differ:#?}");
    assert_eq!(reference.1, ours.1, "{adapter} {options:?}: exit codes");
    ours
}

fn failed(verdicts: &Verdicts) -> BTreeSet<&str> {
    let cases = verdicts.0.iter();
    cases
        .filter_map(|case| case.strip_prefix("FAIL "))
        .collect()
}

/// The `fes` built beside this crate's program, which `cargo test --workspace` builds first.
fn fes() -> std::path::PathBuf {
    let ours = Path::new(env!("CARGO_BIN_EXE_fes2-conformance"));
    ours.with_file_name(format!("fes{}", std::env::consts::EXE_SUFFIX))
}

const LEVELS: [&str; 2] = ["L0", "L0+"];

#[test]
fn both_graders_agree_on_the_stub() {
    let Some(python) = python() else { return };
    let suite = mirror();
    let stub = script(python, &[&word(&suite.join("adapters/stub"))]);
    for level in LEVELS {
        let verdicts = both(python, &suite, &stub, &["--level", level]);
        assert_eq!(failed(&verdicts), BTreeSet::new());
        assert_eq!(verdicts.1, Some(0));
    }
}

/// FeS2 as it is, with no known gaps excused. What it fails is not this test's business.
#[test]
fn both_graders_agree_on_fes2() {
    let Some(python) = python() else { return };
    if !fes().is_file() {
        assert!(!in_ci(), "CI must build `fes` before this test");
        eprintln!("skipped: no `fes` beside the grader; `cargo test --workspace` builds it");
        return;
    }
    let adapter = in_tests("../../../scripts/conformance-adapter.py");
    let adapter = script(python, &[&word(&adapter)]);
    for level in LEVELS {
        both(
            python,
            &mirror(),
            &adapter,
            &["--level", level, "--no-known-gaps"],
        );
    }
}

/// Each mode of `wrong.py`, a fixture that shows it, and the cases it fails at L0 and, with those,
/// at L0+.
type Wrong = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);

const RIVER: [&str; 7] = [
    "typed/notes/river-survey.md:id",
    "typed/notes/river-survey.md:type",
    "typed/notes/river-survey.md:frontmatter",
    "typed/notes/river-survey.md:body",
    "typed/notes/river-survey.md:links",
    "typed/notes/river-survey.md:meta",
    "typed/meta-deleted/notes/river-survey.md:meta",
];

const WRONG: [Wrong; 22] = [
    (
        "number-kind",
        "typed",
        &["typed/notes/river-survey.md:frontmatter"],
        &[],
    ),
    (
        "true-for-one",
        "typed",
        &["typed/notes/river-survey.md:frontmatter"],
        &[],
    ),
    (
        "ledger-key",
        "typed",
        &[
            "typed/notes/river-survey.md:frontmatter",
            "typed/meta-deleted",
        ],
        &[],
    ),
    (
        "non-entry",
        "hand-written",
        &["hand-written/list"],
        &["hand-written/pin/files"],
    ),
    (
        "wrong-declaration",
        "typed",
        &["typed/declarations:types.source_note:sources[].verified"],
        &[],
    ),
    (
        "wider-defaults",
        "defaults",
        &["defaults/defaults:person"],
        &[],
    ),
    ("refuses", "typed", &RIVER, &[]),
    ("crash", "typed", &RIVER, &["typed/pin/reads"]),
    ("no-json", "typed", &RIVER, &["typed/pin/reads"]),
    ("not-an-object", "typed", &RIVER, &["typed/pin/reads"]),
    ("cut-short", "typed", &RIVER, &["typed/pin/reads"]),
    ("text-then-hash", "typed", &["typed/meta-deleted"], &[]),
    (
        "odd-hash",
        "typed",
        &["typed/notes/river-survey.md:body", "typed/meta-deleted"],
        &[],
    ),
    (
        "odd-body",
        "typed",
        &["typed/notes/river-survey.md:body"],
        &[],
    ),
    ("odd-extras", "typed", &[], &[]),
    ("leaves-a-pipe", "hand-written", &[], &[]),
    (
        "bare-link",
        "typed",
        &["typed/notes/river-survey.md:links"],
        &[],
    ),
    ("one-bare-link", "typed", &[], &[]),
    ("crash-in-parts", "typed", &RIVER, &["typed/pin/reads"]),
    (
        "pin-other-byte",
        "hand-written",
        &[],
        &["hand-written/pin/files"],
    ),
    (
        "pin-suffix",
        "hand-written",
        &[],
        &[
            "hand-written/pin/Mixed-Case.md:line",
            "hand-written/pin/Mixed-Case.md:value",
            "hand-written/pin/reads",
        ],
    ),
    (
        "pin-relinks",
        "typed",
        &[],
        &["typed/pin/files", "typed/pin/reads"],
    ),
];

const AT_BOTH_LEVELS: [&str; 5] = [
    "number-kind",
    "ledger-key",
    "non-entry",
    "wrong-declaration",
    "pin-other-byte",
];

#[test]
fn both_graders_fail_a_wrong_adapter_on_the_case_it_was_built_to_fail() {
    let Some(python) = python() else { return };
    let suite = mirror();
    let stub = word(&suite.join("adapters/stub"));
    let wrong = word(&in_tests("adapters/wrong.py"));
    thread::scope(|scope| {
        for (mode, fixture, l0, more) in WRONG {
            let (suite, stub, wrong) = (&suite, &stub, &wrong);
            scope.spawn(move || {
                let adapter = script(python, &[wrong, mode, stub]);
                // L0+ repeats every L0 case, so only some modes are run at both.
                let levels = if AT_BOTH_LEVELS.contains(&mode) {
                    &LEVELS[..]
                } else {
                    &["L0+"]
                };
                for &level in levels {
                    let options = ["--level", level, "--no-known-gaps", "--fixture", fixture];
                    let verdicts = both(python, suite, &adapter, &options);
                    let more = if level == "L0+" { more } else { &[] };
                    let want: BTreeSet<_> = l0.iter().chain(more).copied().collect();
                    assert_eq!(failed(&verdicts), want, "{mode} at {level}");
                    assert_eq!(verdicts.1, Some(i32::from(!want.is_empty())), "{mode}");
                }
            });
        }
    });
}

/// A tool that cannot list one fixture, and one that rebuilds no meta anywhere.
#[test]
fn both_graders_agree_when_much_is_missing() {
    let Some(python) = python() else { return };
    let suite = mirror();
    let stub = word(&suite.join("adapters/stub"));
    let wrong = word(&in_tests("adapters/wrong.py"));
    let adapter = |mode| script(python, &[&wrong, mode, &stub]);
    let options = ["--level", "L0+", "--no-known-gaps"];
    let everything = both(python, &suite, &adapter("no-meta"), &options);
    assert!(failed(&everything).contains("rebuild/orphaned-key:meta"));
    let typed = [&options[..], &["--fixture", "typed"]].concat();
    let typed = both(python, &suite, &adapter("list-crash"), &typed);
    assert!(failed(&typed).contains("typed/list"));
}

#[test]
fn both_graders_agree_on_known_gaps_and_on_a_broken_suite() {
    let Some(python) = python() else { return };
    let suite = SuiteCopy::new();
    suite.write("meta/hash/broken.json", "{");
    suite.write("meta/filename/notes.md", "");
    suite.write("meta/parse/empty.json", "{}");
    suite.edit("expected/typed/declarations.json", |data| {
        let status = r#"{"scope": "kb", "declaration": "status", "expected": "accepted"}"#;
        let list = at(data, &["declarations"]);
        push(list, json(status));
    });
    suite.write(
        "known-gaps/gaps.txt",
        "# one of each kind\n\
         typed/notes/river-survey.md:frontmatter  #1\n\
         typed/notes/river-survey.md:id  #2\n\
         typed/no-such.md:id  #3\n\
         typed/manifest  #4\n\
         typed/meta-deleted  #5\n\
         typed/pin/reads  #6\n\
         typed/pin/no-such.md:value  #7\n\
         hash/broken  #8\n\
         hash/no-such  #9\n\
         rebuild/no-ledger:meta  #10\n",
    );
    let stub = word(&mirror().join("adapters/stub"));
    let wrong = word(&in_tests("adapters/wrong.py"));
    let adapter = script(python, &[&wrong, "ledger-key", &stub]);
    let gaps = suite.path().join("known-gaps/gaps.txt");
    let gaps = ["--known-gaps", gaps.to_str().expect("UTF-8")];
    // Everything at one level and one fixture at the other: a gap out of scope is left alone.
    for scope in [
        &["--level", "L0+"][..],
        &["--level", "L0", "--fixture", "typed"],
    ] {
        let options = [scope, &gaps].concat();
        let verdicts = both(python, suite.path(), &adapter, &options);
        let gap = "GAP typed/notes/river-survey.md:frontmatter";
        assert!(verdicts.0.contains(gap), "{verdicts:?}");
        assert!(failed(&verdicts).contains("typed/meta-deleted"));
    }
}

/// A suite written loosely, but not so loosely that `run.py` stops.
#[test]
fn both_graders_agree_on_a_loosely_written_suite() {
    let Some(python) = python() else { return };
    let suite = SuiteCopy::new();
    suite.edit("expected/typed/read.json", |data| {
        let river = entry(data, "notes/river-survey.md");
        *at(river, &["may_refuse"]) = 1.into();
        let second = entry(data, "notes/second-survey.md");
        *at(second, &["refuse"]) = "a_reason".into();
    });
    suite.edit("expected/typed/declarations.json", |data| {
        *at(data, &["defaults_types"]) = Json::Null;
    });
    suite.edit("meta/rebuild/no-ledger.json", |data| {
        *at(data, &["input", "ledger"]) = json("[]");
    });
    let link = suite.path().join("fixtures/typed/linked.txt");
    #[cfg(unix)]
    std::os::unix::fs::symlink("kb.yaml", link).expect("a link");
    #[cfg(not(unix))]
    std::fs::write(link, "").expect("a file");
    let stub = word(&mirror().join("adapters/stub"));
    let wrong = word(&in_tests("adapters/wrong.py"));
    for mode in ["refuses", "crash"] {
        let adapter = script(python, &[&wrong, mode, &stub]);
        let options = ["--level", "L0+", "--fixture", "typed"];
        both(python, suite.path(), &adapter, &options);
    }
    both(
        python,
        suite.path(),
        &script(python, &[&stub]),
        &["--level", "L0"],
    );
}
