//! L0: one wrong answer fails exactly the case that asks for it.

use fes2_conformance::{Json, Level, Object, Verdict};

use crate::support::{
    all, assert_failed, at, entry, json, names, only, push, Question, SuiteCopy, Tool,
};

const RIVER: &str = "notes/river-survey.md";
const SECOND: &str = "notes/second-survey.md";

fn is_read(question: &Question, path: &str) -> bool {
    question.name == "read" && question.path == path
}

#[test]
fn a_right_tool_passes_every_case() {
    let report = SuiteCopy::new().grade(&Tool::right(), &all(Level::L0, ""));
    assert_failed(&report, &[]);
    assert_eq!(report.count(Verdict::Gap), 0);
    let passed = names(&report, Verdict::Pass);
    for case in [
        "hash/float-one",
        "filename/case-fold-unicode",
        "parse/blank-lines",
        "rebuild/orphaned-key",
        "rebuild/orphaned-key:meta",
        "typed/manifest",
        "typed/list",
        "typed/notes/river-survey.md:meta",
        "typed/meta-deleted",
        "typed/meta-deleted/notes/river-survey.md:meta",
        "typed/declarations",
        "typed/declarations:types.source_note:sources[].verified",
        "defaults/defaults:person",
        "hand-written/2026.md:frontmatter",
    ] {
        assert!(passed.contains(case), "{case} was not graded");
    }
    assert!(!passed.iter().any(|case| case.contains("/pin/")));
}

#[test]
fn a_wrong_answer_fails_its_own_aspect() {
    let suite = SuiteCopy::new();
    let wrong: [(&str, &[&str], &str); 9] = [
        ("id", &["id"], "\"river-survey-2\""),
        ("type", &["type"], "\"source-note\""),
        ("frontmatter", &["frontmatter", "rating"], "3.0"),
        ("frontmatter", &["frontmatter", "rating"], "\"3\""),
        (
            "frontmatter",
            &["frontmatter", "claims", "0", "value"],
            "true",
        ),
        ("frontmatter", &["frontmatter", "extra"], "null"),
        ("body", &["body_sha256"], "\"0000\""),
        ("body", &["body"], "\"Another text.\""),
        ("links", &["links", "0", "relation"], "null"),
    ];
    for (aspect, path, value) in wrong {
        let tool = Tool::wrong(move |question, answer| {
            if is_read(question, RIVER) {
                *at(answer, path) = json(value);
            }
        });
        let report = suite.grade(&tool, &only("typed", Level::L0, ""));
        assert_failed(&report, &[&format!("typed/{RIVER}:{aspect}")]);
    }
}

#[test]
fn links_are_a_set_and_a_body_may_be_text_or_its_hash() {
    let tool = Tool::wrong(|question, answer| {
        if is_read(question, RIVER) {
            let Json::Array(links) = at(answer, &["links"]) else {
                panic!("no links");
            };
            links.reverse();
            links.push(links[0].clone());
            let body = "The river rose in March, as [[ada-example]] recorded.";
            *at(answer, &["body"]) = body.into();
            *at(answer, &["body_sha256"]) = Json::Null;
        }
    });
    let report = SuiteCopy::new().grade(&tool, &only("typed", Level::L0, ""));
    assert_failed(&report, &[]);
}

#[test]
fn a_listed_non_entry_is_named_as_one() {
    let tool = Tool::wrong(|question, answer| {
        if question.name == "list" {
            push(at(answer, &["paths"]), "README.md".into());
        }
    });
    let report = SuiteCopy::new().grade(&tool, &only("hand-written", Level::L0, ""));
    let why = assert_failed(&report, &["hand-written/list"]);
    assert!(why.contains("are not entries: [README.md]"), "{why}");
}

#[test]
fn a_tool_that_gives_no_answer_fails_only_the_cases_that_needed_it() {
    let suite = SuiteCopy::new();
    let tool = Tool::wrong(|question, answer| {
        if is_read(question, RIVER) {
            *answer = Json::Null;
        }
    });
    let of_river = ["id", "type", "frontmatter", "body", "links", "meta"];
    let mut failed: Vec<_> = of_river.map(|a| format!("typed/{RIVER}:{a}")).into();
    failed.push(format!("typed/meta-deleted/{RIVER}:meta"));
    let failed: Vec<_> = failed.iter().map(String::as_str).collect();
    let report = suite.grade(&tool, &only("typed", Level::L0, ""));
    assert_failed(&report, &failed);

    let tool = Tool::wrong(|question, answer| {
        if question.name == "declarations" {
            *answer = Json::Null;
        }
    });
    let report = suite.grade(&tool, &only("typed", Level::L0, ""));
    assert_failed(&report, &["typed/declarations"]);
}

/// The invariant behind `.kb/meta/`: nothing in it may show in what a tool says a file holds.
#[test]
fn an_answer_that_changes_with_the_ledgers_fails_even_where_the_aspect_is_a_known_gap() {
    let suite = SuiteCopy::new();
    let aspects: [(&str, &[&str], &str, &str); 5] = [
        ("frontmatter", &["frontmatter", "rating"], "5", "4"),
        ("body", &["body_sha256"], "\"00\"", "\"11\""),
        ("links", &["links"], "[]", "null"),
        ("type", &["type"], "\"note\"", "\"verified_note\""),
        ("id", &["id"], "\"notes/river-survey\"", "\"r-0001\""),
    ];
    for (aspect, path, gap, leak) in aspects {
        let tool = |leak: &'static str| {
            Tool::wrong(move |question, answer| {
                if is_read(question, RIVER) {
                    let value = if question.has_meta() { leak } else { gap };
                    *at(answer, path) = json(value);
                }
            })
        };
        let case = format!("typed/{RIVER}:{aspect}");
        let gaps = format!("{case}  #2402\ntyped/meta-deleted  #2402\n");
        let report = suite.grade(&tool(leak), &only("typed", Level::L0, &gaps));
        assert_eq!(names(&report, Verdict::Gap), [case.as_str()].into());
        let why = assert_failed(&report, &["typed/meta-deleted"]);
        assert!(why.contains(&format!("{RIVER}:{aspect}")), "{why}");

        // The same gap in both passes is that gap's business alone.
        let gaps = format!("{case}  #2402\n");
        let report = suite.grade(&tool(gap), &only("typed", Level::L0, &gaps));
        assert_failed(&report, &[]);
    }
}

#[test]
fn a_tool_that_rebuilds_no_meta_fails_only_the_meta_cases() {
    let tool = Tool::wrong(|_, answer| {
        if let Json::Object(answer) = answer {
            answer.remove("meta");
        }
    });
    let report = SuiteCopy::new().grade(&tool, &only("typed", Level::L0, ""));
    let failed = [RIVER, SECOND].map(|path| {
        let given = format!("typed/{path}:meta");
        [given, format!("typed/meta-deleted/{path}:meta")]
    });
    let failed: Vec<_> = failed.iter().flatten().map(String::as_str).collect();
    assert_failed(&report, &failed);
}

#[test]
fn meta_fields_compare_by_position_and_meta_lists_in_any_order() {
    let suite = SuiteCopy::new();
    let tool = |swap: &'static str| {
        Tool::wrong(move |question, answer| {
            if is_read(question, SECOND) && question.has_meta() {
                let path: Vec<_> = swap.split('.').collect();
                let Json::Array(items) = at(answer, &path) else {
                    panic!("{swap} is not a list");
                };
                assert!(items.len() > 1, "{swap}: reversing it would prove nothing");
                items.reverse();
            }
        })
    };
    let report = suite.grade(&tool("meta.unknown"), &only("typed", Level::L0, ""));
    assert_failed(&report, &[]);
    let report = suite.grade(&tool("meta.fields.sources"), &only("typed", Level::L0, ""));
    assert_failed(&report, &[&format!("typed/{SECOND}:meta")]);
}

#[test]
fn a_refusal_fails_unless_the_suite_expects_or_allows_it() {
    let suite = SuiteCopy::new();
    let refuses = Tool::wrong(|question, answer| {
        if is_read(question, "people/ada-example.md") {
            *answer = json(r#"{"refuse": "too hard"}"#);
        }
    });
    let options = only("typed", Level::L0, "");
    let report = suite.grade(&refuses, &options);
    let aspects = ["id", "type", "frontmatter", "body", "links"];
    let failed = aspects.map(|a| format!("typed/people/ada-example.md:{a}"));
    let failed: Vec<_> = failed.iter().map(String::as_str).collect();
    assert_failed(&report, &failed);

    let manifest = "expected/typed/read.json";
    suite.edit(manifest, |data| {
        *at(entry(data, "people/ada-example.md"), &["may_refuse"]) = true.into();
    });
    assert_failed(&suite.grade(&refuses, &options), &[]);
    assert_failed(&suite.grade(&Tool::right(), &options), &[]);

    suite.edit(manifest, |data| {
        *at(entry(data, "people/ada-example.md"), &["refuse"]) = "a_reason".into();
    });
    assert_failed(&suite.grade(&refuses, &options), &[]);
    let report = suite.grade(&Tool::right(), &options);
    assert_failed(&report, &["typed/people/ada-example.md:refuse"]);
}

#[test]
fn a_wrong_answer_about_a_declaration_fails_that_declaration() {
    let suite = SuiteCopy::new();
    suite.edit("expected/typed/declarations.json", |data| {
        let status = r#"{"scope": "types.source_note", "declaration": "status",
                         "expected": {"refused": "never_meta"}}"#;
        push(at(data, &["declarations"]), json(status));
    });
    let options = only("typed", Level::L0, "");
    let right = Tool::right().answering_from(&suite);
    assert_failed(&suite.grade(&right, &options), &[]);

    let accepts_all = Tool::wrong(|question, answer| {
        if question.name == "declarations" {
            *at(answer, &["declarations", "4", "answer"]) = "accepted".into();
        }
    });
    let report = suite.grade(&accepts_all.answering_from(&suite), &options);
    assert_failed(&report, &["typed/declarations:types.source_note:status"]);

    // A tool that never reports it fails the whole list too.
    let report = suite.grade(&Tool::right(), &options);
    assert_failed(
        &report,
        &[
            "typed/declarations",
            "typed/declarations:types.source_note:status",
        ],
    );
}

#[test]
fn defaults_must_expand_to_the_published_list() {
    let suite = SuiteCopy::new();
    let person = &["defaults/defaults:person"];
    let grade = |edit: fn(&mut Json)| {
        let tool = Tool::wrong(move |question, answer| {
            if question.name == "declarations" {
                edit(at(answer, &["defaults", "person"]));
            }
        });
        suite.grade(&tool, &only("defaults", Level::L0, ""))
    };
    let wider = grade(|names| push(names, "revision_log".into()));
    let why = assert_failed(&wider, person);
    assert!(why.contains("extra [revision_log]"), "{why}");

    let narrower = grade(|names| *names = json(r#"["updated_at", "qa_assessments"]"#));
    let why = assert_failed(&narrower, person);
    assert!(why.contains("missing [created_at, reviews]"), "{why}");
    assert!(why.contains("writer names missing: [reviews]"), "{why}");

    let silent = Tool::wrong(|question, answer| {
        if question.name == "declarations" {
            *at(answer, &["defaults"]) = Object::new().into();
        }
    });
    let report = suite.grade(&silent, &only("defaults", Level::L0, ""));
    let why = assert_failed(
        &report,
        &["defaults/defaults:person", "defaults/defaults:task"],
    );
    assert!(why.contains("no `defaults` list for this type"), "{why}");
}

#[test]
fn a_rebuild_vector_is_graded_by_its_values() {
    let suite = SuiteCopy::new();
    let wrong: [(&str, &[&str], &str); 4] = [
        ("stale-and-current", &["meta", "stale"], "[]"),
        (
            "claim-attaches-by-id",
            &["meta", "fields", "claims", "0", "outcome"],
            "\"refuted\"",
        ),
        ("orphaned-key", &["meta", "orphaned"], "[\"r-9\"]"),
        ("file-null-wins", &["meta", "both"], "[]"),
    ];
    let tool = Tool::wrong(move |question, answer| {
        for (vector, path, value) in wrong {
            if question.kb.fixture() == format!("rebuild/{vector}") {
                *at(answer, path) = json(value);
            }
        }
    });
    let cases = wrong.map(|(vector, ..)| format!("rebuild/{vector}:meta"));
    let cases: Vec<_> = cases.iter().map(String::as_str).collect();
    // Half of them are known gaps, which is the one kind of vector case that can be.
    let (known, new) = cases.split_at(2);
    let gaps: String = known
        .iter()
        .map(|case| format!("{case}  #2652\n"))
        .collect();
    let report = suite.grade(&tool, &all(Level::L0, &gaps));
    assert_failed(&report, new);
    let known = known.iter().copied().collect();
    assert_eq!(names(&report, Verdict::Gap), known);
}
