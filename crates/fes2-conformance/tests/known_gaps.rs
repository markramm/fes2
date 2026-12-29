//! What a known-gaps line does, and what it can never do.

use std::collections::BTreeSet;

use fes2_conformance::{Error, KnownGaps, Level, Verdict};

use crate::support::{all, assert_failed, at, names, only, SuiteCopy, Tool};

#[test]
fn a_listed_case_that_passes_or_does_not_exist_fails() {
    let gaps =
        "# a remark\n\ntyped/notes/river-survey.md:id  #1 and why\ntyped/no-such.md:id  #2\n";
    let report = SuiteCopy::new().grade(&Tool::right(), &only("typed", Level::L0, gaps));
    assert_failed(
        &report,
        &["typed/no-such.md:id", "typed/notes/river-survey.md:id"],
    );
    let reasons: Vec<_> = report.with(Verdict::Fail).flat_map(|c| &c.reason).collect();
    assert!(
        reasons.iter().all(|why| why.contains("remove the line")),
        "{reasons:?}"
    );
}

#[test]
fn a_line_about_something_that_did_not_run_is_left_alone() {
    let gaps = "hand-written/no-such.md:id  #1\nhash/no-such  #2\ntyped/pin/x.md:value  #3\n";
    let suite = SuiteCopy::new();
    let report = suite.grade(&Tool::right(), &only("typed", Level::L0, gaps));
    assert_failed(&report, &[]);
    let report = suite.grade(&Tool::right(), &all(Level::L0Plus, gaps));
    assert_failed(
        &report,
        &[
            "hand-written/no-such.md:id",
            "hash/no-such",
            "typed/pin/x.md:value",
        ],
    );
}

#[test]
fn no_line_excuses_a_mistake_in_the_suite() {
    let suite = SuiteCopy::new();
    suite.edit("expected/typed/read.json", |data| {
        *at(data, &["not_entries"]) = vec!["no-such.md".into()].into();
    });
    let vectors = [
        "hash/float-one",
        "filename/slash",
        "parse/blank-lines",
        "rebuild/no-ledger",
    ];
    for vector in vectors {
        suite.edit(&format!("meta/{vector}.json"), |data| {
            *at(data, &["extra"]) = 1.into();
        });
    }
    let mut cases = vectors.to_vec();
    cases.push("typed/manifest");
    let gaps: String = cases.iter().map(|case| format!("{case}  #1\n")).collect();
    let report = suite.grade(&Tool::right(), &only("typed", Level::L0, &gaps));
    assert_failed(&report, &cases);
    assert_eq!(names(&report, Verdict::Gap), BTreeSet::new());
}

#[test]
fn a_malformed_line_is_an_error() {
    for line in [
        "typed/list",
        "typed/list 12",
        "typed/list #",
        " typed/list #1",
        "a #1x",
    ] {
        let read = KnownGaps::parse(&format!("typed/list  #1\n{line}\n"));
        let Err(Error::KnownGaps(why)) = read else {
            panic!("{line:?} was accepted");
        };
        assert!(why.starts_with("line 2"), "{why}");
    }
    // Python ends a line here too, which leaves the rest of the remark on a line of its own.
    assert!(KnownGaps::parse("# a remark\u{2028}goes on\n").is_err());
    let missing = SuiteCopy::new().path().join("no-such.txt");
    assert!(KnownGaps::read(&missing).is_ok(), "no file means no gaps");
}
