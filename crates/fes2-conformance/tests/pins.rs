//! L0+: `pin` writes the tool's own id, as one last line, and nothing else.

use std::fs;

use fes2_conformance::{Json, Level, Verdict};

use crate::support::{
    assert_failed, at, entry, fixtures, json, names, only, Question, SuiteCopy, Tool,
};

const TARGETS: [&str; 5] = [
    "2026.md",
    "Mixed-Case.md",
    "crlf-note.md",
    "no-title.md",
    "notes/untitled-idea.md",
];

/// A tool that replaces `old` with `new` in one file when it pins.
fn also_edits(path: &'static str, old: &'static str, new: &'static str) -> Tool {
    Tool::wrong(move |question, _| {
        if question.name == "pin" {
            let file = question.kb.dir().join(path);
            let text = fs::read_to_string(&file).expect(path);
            assert!(text.contains(old), "{path} has no {old:?}");
            fs::write(file, text.replace(old, new)).expect(path);
        }
    })
}

#[test]
fn a_right_tool_passes_and_a_kb_that_needs_no_pin_gets_no_write() {
    let report = SuiteCopy::new().grade(&Tool::right(), &fixtures(Level::L0Plus));
    assert_failed(&report, &[]);
    let passed = names(&report, Verdict::Pass);
    let typed: Vec<_> = passed
        .iter()
        .filter(|c| c.starts_with("typed/pin/"))
        .collect();
    assert_eq!(typed, [&"typed/pin/files", &"typed/pin/reads"]);
    for path in TARGETS {
        assert!(passed.contains(format!("hand-written/pin/{path}:line").as_str()));
        assert!(passed.contains(format!("hand-written/pin/{path}:value").as_str()));
    }
    for path in ["empty-id.md", "no-frontmatter.md"] {
        assert!(passed.contains(format!("hand-written/pin/{path}:refuse").as_str()));
    }
}

#[test]
fn a_wrong_byte_names_the_file_even_with_a_gap_on_its_value() {
    let suite = SuiteCopy::new();
    // Path, what the pin gets wrong, and what the reason must mention.
    let wrong = [
        (
            "Mixed-Case.md",
            "id: Mixed-Case",
            "id: mixedcase",
            "last id line",
        ),
        (
            "Mixed-Case.md",
            "id: Mixed-Case",
            "id: Mixed-Case-2",
            "collision",
        ),
        ("2026.md", "id: '2026'", "id: 2026", "last id line"),
        ("crlf-note.md", "\r\n", "\n", "last id line"),
        (
            "notes/untitled-idea.md",
            "A file",
            "An edited file",
            "last id line",
        ),
        (
            "sub/README.md",
            "\n---",
            "\nid: readme\n---",
            "sub/README.md",
        ),
        (
            "_templates/x.md",
            "\n---",
            "\nid: x\n---",
            "_templates/x.md",
        ),
        ("empty-id.md", "id:\n", "id: filled\n", "empty-id.md"),
        (
            "no-frontmatter.md",
            "This",
            "---\nid: a\n---\nThis",
            "no-frontmatter.md",
        ),
    ];
    for (path, old, new, says) in wrong {
        let target = TARGETS.contains(&path);
        let gaps = format!("hand-written/pin/{path}:value  #2579\n");
        let gaps = if target { gaps.as_str() } else { "" };
        // The stub shows a pinned id only for the exact golden, so its reads change too.
        let line = format!("hand-written/pin/{path}:line");
        let failed: &[&str] = if target {
            &[&line, "hand-written/pin/reads"]
        } else {
            &["hand-written/pin/files"]
        };
        let options = only("hand-written", Level::L0Plus, gaps);
        let why = assert_failed(&suite.grade(&also_edits(path, old, new), &options), failed);
        assert!(why.contains(says), "{path}: {why}");
    }
}

#[test]
fn a_file_added_or_removed_is_a_write() {
    let suite = SuiteCopy::new();
    let options = only("typed", Level::L0Plus, "");
    let adds = Tool::wrong(|question, _| {
        if question.name == "pin" {
            fs::write(question.kb.dir().join(".kb/index.db"), "x").expect("a file");
        }
    });
    let why = assert_failed(&suite.grade(&adds, &options), &["typed/pin/files"]);
    assert!(why.contains(".kb/index.db"), "{why}");
    let removes = Tool::wrong(|question, _| {
        if question.name == "pin" {
            fs::remove_file(question.kb.dir().join("kb.yaml")).expect("kb.yaml");
        }
    });
    let why = assert_failed(&suite.grade(&removes, &options), &["typed/pin/files"]);
    assert!(why.contains("kb.yaml"), "{why}");
}

#[test]
fn the_right_bytes_fail_when_the_tool_reads_another_id() {
    let tool = Tool::wrong(|question, answer| {
        if question.name == "read" && question.path == "Mixed-Case.md" {
            *at(answer, &["id"]) = "untitled-idea".into();
            if at(answer, &["frontmatter"])
                .as_object()
                .expect("fields")
                .contains_key("id")
            {
                *at(answer, &["frontmatter", "id"]) = "untitled-idea".into();
            }
        }
    });
    let gaps = "hand-written/Mixed-Case.md:id  #2579\n";
    let report = SuiteCopy::new().grade(&tool, &only("hand-written", Level::L0Plus, gaps));
    let why = assert_failed(&report, &["hand-written/pin/Mixed-Case.md:line"]);
    assert!(
        why.contains("the reader's value \"untitled-idea\""),
        "{why}"
    );
    let passed = names(&report, Verdict::Pass);
    assert!(passed.contains("hand-written/pin/Mixed-Case.md:value"));
}

#[test]
fn each_refusal_is_graded_by_its_reason() {
    let suite = SuiteCopy::new();
    let tool = Tool::wrong(|question, answer| {
        if question.name == "pin" {
            *at(answer, &["empty-id.md", "refuse"]) = "other".into();
        }
    });
    let options = only("hand-written", Level::L0Plus, "");
    assert_failed(
        &suite.grade(&tool, &options),
        &["hand-written/pin/empty-id.md:refuse"],
    );
    let refuses_more = Tool::wrong(|question, answer| {
        if question.name == "pin" {
            *at(answer, &["welcome.md"]) = json(r#"{"refuse": "busy"}"#);
        }
    });
    let report = suite.grade(&refuses_more, &options);
    assert_failed(&report, &["hand-written/pin/files"]);
}

fn after_pin(question: &Question) -> bool {
    let marker = question.kb.scratch().join("pinned");
    if question.name == "pin" {
        fs::write(&marker, "").expect("a marker");
    }
    marker.exists()
}

#[test]
fn an_answer_that_changes_after_pin_fails_reads_and_no_gap_excuses_it() {
    let suite = SuiteCopy::new();
    type Edit = fn(&Question, &mut Json);
    let changes: [(&str, &str, Edit); 6] = [
        ("typed", "people/ada-example.md:links", |q, answer| {
            if q.path == "people/ada-example.md" {
                *at(answer, &["links"]) = json(r#"["new"]"#);
            }
        }),
        ("typed", "notes/river-survey.md:meta", |q, answer| {
            if q.path == "notes/river-survey.md" {
                *at(answer, &["meta", "stale"]) = json(r#"["r-9"]"#);
            }
        }),
        ("typed", "list: [x.md]", |q, answer| {
            if q.name == "list" {
                crate::support::push(at(answer, &["paths"]), "x.md".into());
            }
        }),
        ("typed", "declarations", |q, answer| {
            if q.name == "declarations" {
                *at(answer, &["declarations", "0", "answer"]) = "maybe".into();
            }
        }),
        ("defaults", "defaults", |q, answer| {
            if q.name == "declarations" {
                *at(answer, &["defaults", "person"]) = json("[]");
            }
        }),
        ("defaults", "defaults", |q, answer| {
            if let (Json::Object(answer), "declarations") = (answer, q.name) {
                answer.remove("defaults");
            }
        }),
    ];
    for (fixture, says, edit) in changes {
        let tool = Tool::wrong(move |question, answer| {
            if after_pin(question) {
                edit(question, answer);
            }
        });
        let gaps = format!("{fixture}/pin/reads  #1\n");
        let report = suite.grade(&tool, &only(fixture, Level::L0Plus, &gaps));
        let why = assert_failed(&report, &[&format!("{fixture}/pin/reads")]);
        assert_eq!(why, format!("pin changed reads: [{says}]"));
    }
}

#[test]
fn the_order_of_defaults_and_repeats_in_them_may_change() {
    let tool = Tool::wrong(|question, answer| {
        if after_pin(question) && question.name == "declarations" {
            let Json::Array(names) = at(answer, &["defaults", "person"]) else {
                panic!("no names");
            };
            names.reverse();
            names.push(names[0].clone());
        }
    });
    let report = SuiteCopy::new().grade(&tool, &only("defaults", Level::L0Plus, ""));
    assert_failed(&report, &[]);
}

#[test]
fn a_tool_that_cannot_pin_fails_one_case_per_fixture() {
    let tool = Tool::wrong(|question, answer| {
        if question.name == "pin" {
            *answer = Json::Null;
        }
    });
    let report = SuiteCopy::new().grade(&tool, &fixtures(Level::L0Plus));
    assert_failed(
        &report,
        &[
            "defaults/pin/adapter",
            "hand-written/pin/adapter",
            "typed/pin/adapter",
        ],
    );
}

#[test]
fn a_golden_that_is_not_one_added_line_is_a_mistake_in_the_suite() {
    let suite = SuiteCopy::new();
    let options = only("hand-written", Level::L0Plus, "");
    suite.write(
        "expected/hand-written/pin/2026.md",
        "---\nid: '2026'\n---\n",
    );
    assert_failed(
        &suite.grade(&Tool::right(), &options),
        &["hand-written/pin/manifest"],
    );

    let suite = SuiteCopy::new();
    suite.edit("expected/hand-written/read.json", |data| {
        *at(entry(data, "2026.md"), &["frontmatter", "id"]) = "2026".into();
    });
    let report = suite.grade(&Tool::right(), &options);
    assert_failed(
        &report,
        &[
            "hand-written/2026.md:frontmatter",
            "hand-written/pin/manifest",
        ],
    );
}
