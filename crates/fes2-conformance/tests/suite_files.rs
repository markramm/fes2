//! Mistakes in the suite: each fails as its own case, or stops the run with a clear error.

use fes2_conformance::{run, Error, Json, Level, Options, Suite};

use crate::support::{assert_failed, at, json, only, push, SuiteCopy, Tool};

#[test]
fn a_wrong_vector_fails_its_own_case() {
    let bad_hash = format!("\"sha256:{}\"", "0".repeat(64));
    let wrong: [(&str, &[&str], &str, &str); 12] = [
        (
            "hash/float-one",
            &["expected", "value_hash"],
            &bad_hash,
            "value_hash is sha256:000",
        ),
        (
            "hash/float-one",
            &["expected", "jcs"],
            "\"1.0\"",
            "JCS of expected.json is \"1\"",
        ),
        (
            "hash/float-one",
            &["expected", "json"],
            "2",
            "JCS of expected.json is \"2\"",
        ),
        (
            "hash/float-one",
            &["expected", "json"],
            "NaN",
            "no canonical form",
        ),
        (
            "hash/source-item-declared",
            &["same_hash_as"],
            "\"source-item-other-passage\"",
            "differs from",
        ),
        (
            "hash/entry-content-body-changed",
            &["differs_from"],
            "\"entry-content-body-changed\"",
            "equals",
        ),
        (
            "hash/source-item-declared",
            &["same_hash_as"],
            "\"no-such\"",
            "is not a vector",
        ),
        (
            "hash/float-nan",
            &["expected", "refuse"],
            "1",
            "a reason class",
        ),
        (
            "filename/slash",
            &["expected", "name"],
            "\"notes%2fintro.jsonl\"",
            "notes%2Fintro.jsonl",
        ),
        (
            "filename/decode-lowercase-escape-refused",
            &["expected"],
            r#"{"id": "notes/intro"}"#,
            "refuse",
        ),
        (
            "filename/case-only-pair",
            &["expected", "same_ledger"],
            "false",
            "same_ledger: true",
        ),
        (
            "parse/blank-lines",
            &["input", "lines"],
            "[]",
            "not a vector",
        ),
    ];
    for (vector, path, value, says) in wrong {
        let suite = SuiteCopy::new();
        suite.edit(&format!("meta/{vector}.json"), |data| {
            *at(data, path) = json(value)
        });
        let report = suite.grade(&Tool::right(), &only("defaults", Level::L0, ""));
        let why = assert_failed(&report, &[vector]);
        assert!(why.contains(says), "{vector}: {why}");
    }
}

#[test]
fn a_file_that_is_not_a_vector_is_reported_and_a_hidden_one_is_skipped() {
    let extra_key = r#"{"description": "x", "input": {"yaml": "value: 1\n"}, "expected":
                        {"refuse": "x"}, "canonical": "1"}"#;
    let files = [
        ("hash/broken.json", "{not json", "hash/broken"),
        ("hash/list.json", "[]", "hash/list"),
        ("hash/extra-key.json", extra_key, "hash/extra-key"),
        ("hash/README.md", "# notes\n", "hash/README.md"),
        ("rebuild/broken.json", "{", "rebuild/broken"),
    ];
    let suite = SuiteCopy::new();
    for (path, text, _) in files {
        suite.write(&format!("meta/{path}"), text);
    }
    suite.write("meta/hash/.DS_Store", "\u{0}Bud1");
    suite.write("meta/hash/._river.json", "junk");
    let report = suite.grade(&Tool::right(), &only("defaults", Level::L0, ""));
    let why = assert_failed(&report, &files.map(|(_, _, case)| case));
    assert!(why.contains("not a vector"), "{why}");
}

/// The mirror has no `convert/` or `inline/` vectors yet, so their shapes are checked here.
#[test]
fn convert_and_inline_vectors_are_graded_by_shape() {
    let suite = SuiteCopy::new();
    let vector = |expected: &str| {
        format!(
            r#"{{"description": "x", "input": {{"entry": "", "declared": [], "ledger": ""}},
                "expected": {expected}}}"#
        )
    };
    for class in ["convert", "inline"] {
        std::fs::create_dir(suite.path().join("meta").join(class)).expect("a folder");
        suite.write(
            &format!("meta/{class}/short.json"),
            &vector(r#"{"file": ""}"#),
        );
    }
    let convert = r#"{"file": "", "records": [], "skipped": [], "kept": []}"#;
    suite.write("meta/convert/right.json", &vector(convert));
    let inline = r#"{"file": "", "frontmatter": {}, "inlined": [], "both": [], "stale": [],
                     "orphaned": []}"#;
    suite.write("meta/inline/right.json", &vector(inline));
    let report = suite.grade(&Tool::right(), &only("defaults", Level::L0, ""));
    assert_failed(&report, &["convert/short", "inline/short"]);
    assert!(report
        .cases()
        .iter()
        .any(|case| case.name == "inline/right"));
}

/// Written by hand from the format, as Pyrite's own test of its runner has them.
#[test]
fn a_manifest_may_accept_only_what_the_format_allows() {
    let refused = [
        ("status", "never_meta"),
        ("sources", "never_meta"),
        ("sources[]", "never_meta"),
        ("metadata.status", "never_meta"),
        ("sources[].url", "not_on_split_list"),
        ("links[].relation", "not_on_split_list"),
        ("links.relation", "not_on_split_list"),
        ("steps[].done", "not_on_split_list"),
        ("metadata.steps[].done", "not_on_split_list"),
        ("review.steps[].done", "not_on_split_list"),
        ("claims[].outcome.detail", "not_on_split_list"),
        ("évaluation[].note", "not_on_split_list"),
        ("sources[0].verified", "indexed_path"),
        ("steps[0].done", "indexed_path"),
        ("claims.outcome", "needs_brackets"),
        ("steps[]", "not_a_declaration"),
        ("review.steps[]", "not_a_declaration"),
        ("review.agent.note", "not_a_declaration"),
        ("metadata", "not_a_declaration"),
        ("metadata[].note", "not_a_declaration"),
        ("metadata.metadata.steps", "not_a_declaration"),
        ("sources[].verified!", "unparsable"),
        ("sources[", "unparsable"),
        ("sources[x].verified", "unparsable"),
        ("2nd_pass", "unparsable"),
        ("", "unparsable"),
    ];
    let allowed = [
        "sources[].verified",
        "claims[].found_by",
        "metadata.sources[].verified",
        "provenance.agent_confidence",
        "provenance.confiança",
        "título",
        "steps",
        "defaults",
        "findings[].note",
    ];
    let suite = SuiteCopy::new();
    suite.edit("meta-lists.json", |data| {
        // A plugin may give any list of its own a split list.
        *at(data, &["split_lists", "findings"]) = json(r#"["note"]"#);
    });
    let accept = |data: &mut Json, path: &str| {
        let mut declared = json(r#"{"scope": "kb", "expected": "accepted"}"#);
        *at(&mut declared, &["declaration"]) = path.into();
        push(at(data, &["declarations"]), declared);
    };
    suite.edit("expected/typed/declarations.json", |data| {
        for path in allowed.into_iter().chain(refused.map(|(path, _)| path)) {
            accept(data, path);
        }
    });
    let tool = Tool::right().answering_from(&suite);
    let report = suite.grade(&tool, &only("typed", Level::L0, "typed/manifest  #1\n"));
    let why = assert_failed(&report, &["typed/manifest"]);
    let want: Vec<_> = refused
        .iter()
        .map(|(path, reason)| {
            format!("kb: {path} is marked accepted, the format refuses it ({reason})")
        })
        .collect();
    assert_eq!(why.split("; ").collect::<Vec<_>>(), want);
}

#[test]
fn a_suite_that_cannot_be_read_is_an_error() {
    let options = Options::new(Level::L0);
    let missing = Suite::load("no/such/suite");
    assert!(matches!(missing, Err(Error::Suite(_))), "{missing:?}");

    let suite = SuiteCopy::new();
    suite.edit("meta-lists.json", |data| {
        *at(data, &["split_lists", "findings"]) = "note".into();
    });
    let loaded = Suite::load(suite.path());
    assert!(matches!(&loaded, Err(Error::Suite(why)) if why.contains("split_lists.findings")));

    let suite = SuiteCopy::new();
    suite.write("expected/typed/read.json", "{}");
    let loaded = Suite::load(suite.path()).expect("the lists are fine");
    let result = run(&loaded, &Tool::right(), &options);
    assert!(matches!(&result, Err(Error::Suite(why)) if why.contains("entries")));
}

#[test]
fn a_bad_defaults_block_is_an_error_where_it_is_used() {
    let blocks: [(&[&str], &str, &str); 3] = [
        (
            &["defaults", "sub_keys"],
            r#"{"claims": ["read"]}"#,
            "sub_keys must be empty",
        ),
        (
            &["defaults", "writer_names"],
            r#"["nowhere"]"#,
            "no default list has",
        ),
        (
            &["defaults", "every_type"],
            "[1]",
            "every_type must be a list",
        ),
    ];
    for (path, value, says) in blocks {
        let suite = SuiteCopy::new();
        suite.edit("meta-lists.json", |data| *at(data, path) = json(value));
        let loaded = Suite::load(suite.path()).expect("the other lists are fine");
        let used = run(&loaded, &Tool::right(), &only("defaults", Level::L0, ""));
        assert!(
            matches!(&used, Err(Error::Suite(why)) if why.contains(says)),
            "{used:?}"
        );
        let unused = suite.grade(&Tool::right(), &only("typed", Level::L0, ""));
        assert_failed(&unused, &[]);
    }
}

#[test]
fn an_unknown_fixture_is_an_error() {
    let suite = SuiteCopy::new();
    let loaded = Suite::load(suite.path()).expect("the suite loads");
    let result = run(&loaded, &Tool::right(), &only("nope", Level::L0, ""));
    let Err(Error::UnknownFixture(why)) = result else {
        panic!("it ran");
    };
    assert_eq!(why, "nope (have: defaults, hand-written, typed)");
}

/// Either would have the run change files outside its temporary folder.
#[test]
fn a_fixture_that_leads_out_of_its_copy_is_refused() {
    let outside = SuiteCopy::new();
    let refused = |suite: &SuiteCopy, level| {
        let loaded = Suite::load(suite.path()).expect("the suite loads");
        let result = run(&loaded, &Tool::right(), &only("typed", level, ""));
        assert!(matches!(&result, Err(Error::Setup(_))), "{result:?}");
    };
    let suite = SuiteCopy::new();
    let elsewhere = outside.path().join("repository.git");
    suite.write(
        "fixtures/typed/.git",
        &format!("gitdir: {}\n", elsewhere.display()),
    );
    refused(&suite, Level::L0Plus);
    assert!(!elsewhere.exists());

    #[cfg(unix)]
    {
        let suite = SuiteCopy::new();
        let mine = outside.path().join("fixtures/typed/.kb");
        let kb = suite.path().join("fixtures/typed/.kb");
        std::fs::remove_dir_all(&kb).expect("the ledgers");
        std::os::unix::fs::symlink(&mine, &kb).expect("a link");
        refused(&suite, Level::L0);
        assert!(
            mine.join("meta/river-survey.jsonl").is_file(),
            "it was deleted"
        );
    }
}
