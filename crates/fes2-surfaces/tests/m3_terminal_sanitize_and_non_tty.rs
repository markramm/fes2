#![allow(clippy::unwrap_used)]

mod common;

use common::TestCache;
use fes2_model::{EntryHit, EpistemicState, MatchVerdict, Outcome, QueryOutcome};
use fes2_surfaces::cli_args::OutputFormat;
use fes2_surfaces::render::{render_outcome_with_view, RenderOptions, RenderView};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

const LONG_ID: &str =
    "very-long-kb-entry-identifier-that-must-never-be-ellipsis-truncated-when-piped-to-scripts-001";
const CHILD_ID: &str =
    "very-long-child-entry-identifier-referencing-parent-handle-without-any-ellipsis-cut-002";
const PARKED_ID: &str =
    "very-long-parked-entry-identifier-waiting-on-retest-due-without-ellipsis-truncation-003";

fn fes_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fes2")
}

fn run_fes(
    cache: &TestCache,
    cwd: &Path,
    args: &[&str],
    columns: Option<&str>,
) -> (i32, String, String) {
    let mut cmd = cache.fes_command(fes_bin(), cwd);
    cmd.env("FES2_ACTOR", "sanitize-tester");
    match columns {
        Some(cols) => {
            cmd.env("COLUMNS", cols);
        }
        None => {
            cmd.env_remove("COLUMNS");
        }
    }
    let out = cmd.args(args).output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn assert_no_raw_terminal_controls(label: &str, text: &str) {
    for (idx, ch) in text.char_indices() {
        let forbidden = match ch {
            '\n' | '\t' => false,
            '\u{0000}'..='\u{001F}'
            | '\u{007F}'
            | '\u{0080}'..='\u{009F}'
            | '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}' => true,
            _ => false,
        };
        assert!(
            !forbidden,
            "{label}: leaked raw control/BiDi char U+{:04X} at byte {idx} in:\n{text}",
            ch as u32
        );
    }
}

fn seed_poisoned_kb(cache: &TestCache, kb_dir: &Path) {
    let (code, _, err) = run_fes(
        cache,
        kb_dir,
        &["init", ".", "--template", "software"],
        None,
    );
    assert_eq!(code, 0, "init failed: {err}");

    let title = "Alert \x1b[31mRED\x1b[0m \x1b]0;pwned\x07 \u{009B}2J \u{202E}exe\u{202C} \u{2066}iso\u{2069}";
    let tag = "sec-\x1b[1m-\u{202E}-tag";
    let assignee = "owner-\x1b]8;;https://evil.example\x1b\\click\x1b]8;;\x1b\\-\u{009D}0;osc\u{009C}-\u{2066}x\u{2069}";
    let body = "Café 日本語 — 🔬\n\tindented\nharmless\roverwrite \x1b[31mred\x1b[0m \x07 \x08 \u{009B}K \u{202E}rlo \u{2066}lri\u{2069}\n\nSee [[missing-\x1b[31m-\u{202E}-target]].\n";

    let (create_code, _, create_err) = run_fes(
        cache,
        kb_dir,
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            "poisoned-1",
            "--title",
            title,
            "-f",
            "kind=bug",
            "-f",
            "status=accepted",
            "-f",
            "priority=high",
            "-f",
            &format!("assignee={assignee}"),
            "--tag",
            tag,
            "-b",
            body,
        ],
        None,
    );
    assert_eq!(create_code, 0, "create poisoned-1 failed: {create_err}");
}

fn assert_json_preserves_poisoned_payloads(cache: &TestCache, kb_dir: &Path) {
    let (jcode, jout, jerr) = run_fes(
        cache,
        kb_dir,
        &["--format", "json", "get", "poisoned-1"],
        None,
    );
    assert_eq!(jcode, 0, "stderr: {jerr}");
    let parsed: Value = serde_json::from_str(&jout).unwrap();
    let jtitle = parsed["title"].as_str().unwrap();
    let jbody = parsed["body"].as_str().unwrap();
    let jassignee = parsed["fields"]["assignee"].as_str().unwrap();
    assert!(
        jtitle.contains("\x1b[31mRED\x1b[0m"),
        "title mutated: {jtitle:?}"
    );
    assert!(
        jtitle.contains("\x1b]0;pwned\x07"),
        "OSC mutated: {jtitle:?}"
    );
    assert!(jtitle.contains('\u{009B}'), "C1 mutated: {jtitle:?}");
    assert!(jtitle.contains('\u{202E}'), "BiDi RLO mutated: {jtitle:?}");
    assert!(jtitle.contains('\u{2066}'), "BiDi LRI mutated: {jtitle:?}");
    assert!(
        jassignee.contains("\x1b]8;;https://evil.example\x1b\\"),
        "{jassignee:?}"
    );
    assert!(
        jbody.contains("harmless\roverwrite"),
        "CR mutated in JSON: {jbody:?}"
    );
    assert!(
        jbody.contains('\x07') && jbody.contains('\x08'),
        "{jbody:?}"
    );

    let (_, lint_json, _) = run_fes(cache, kb_dir, &["--format", "json", "lint"], None);
    let lint_doc: Value = serde_json::from_str(&lint_json).unwrap();
    let findings = lint_doc["findings"].as_array().unwrap();
    assert!(
        findings.iter().any(|f| {
            let msg = f["message"].as_str().unwrap_or("");
            msg.contains("\x1b[31m") && msg.contains('\u{202E}')
        }),
        "lint json did not preserve raw broken-link payload: {lint_json}"
    );

    let (qcode, qjson, qerr) = run_fes(
        cache,
        kb_dir,
        &["--format", "json", "query", "--include-fields"],
        None,
    );
    assert_eq!(qcode, 0, "stderr: {qerr}");
    let qdoc: Value = serde_json::from_str(&qjson).unwrap();
    let qhit_title = qdoc["hits"][0]["title"].as_str().unwrap();
    assert!(
        qhit_title.contains("\x1b[31mRED\x1b[0m") && qhit_title.contains('\u{202E}'),
        "query json title mutated: {qhit_title:?}"
    );
}

fn assert_error_diagnostics_sanitized_in_text_only(cache: &TestCache, kb_dir: &Path) {
    let bad_id = "missing-\x1b[31m-\u{009B}-\u{202E}-id";
    let (ecode, _, etext_err) = run_fes(cache, kb_dir, &["--format", "text", "get", bad_id], None);
    assert_ne!(ecode, 0);
    assert_no_raw_terminal_controls("error text stderr", &etext_err);
    assert!(etext_err.contains("\\x1b[31m"), "{etext_err}");
    assert!(etext_err.contains("\\u{202e}"), "{etext_err}");

    let (ejcode, _, ejson_err) = run_fes(cache, kb_dir, &["--format", "json", "get", bad_id], None);
    assert_ne!(ejcode, 0);
    let err_doc: Value = serde_json::from_str(&ejson_err).unwrap();
    let err_msg = err_doc["error"]["message"].as_str().unwrap();
    assert!(err_msg.contains('\x1b'), "JSON error escaped: {err_msg:?}");
    assert!(
        err_msg.contains('\u{202E}'),
        "JSON error BiDi escaped: {err_msg:?}"
    );
}

#[test]
fn cli_sanitizes_control_and_bidi_in_text_and_markdown_while_preserving_json() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("sec-kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let cache = TestCache::new();
    seed_poisoned_kb(&cache, &kb_dir);

    let commands: &[(&str, &[&str])] = &[
        ("get", &["get", "poisoned-1"]),
        ("query", &["query", "--include-fields"]),
        ("tags", &["tags"]),
        ("lint", &["lint"]),
        ("queue ready", &["queue", "ready"]),
        ("queue board", &["queue", "board"]),
        ("orient", &["orient", "poisoned-1"]),
        ("neighbors", &["neighbors", "poisoned-1"]),
    ];

    for (name, base_args) in commands {
        for fmt in ["text", "markdown"] {
            let mut args = vec!["--format", fmt];
            args.extend_from_slice(base_args);
            let (code, stdout, stderr) = run_fes(&cache, &kb_dir, &args, None);
            if *name != "lint" {
                assert_eq!(code, 0, "{name} ({fmt}) failed: {stderr}");
            }
            assert_no_raw_terminal_controls(&format!("{name} ({fmt}) stdout"), &stdout);
            assert_no_raw_terminal_controls(&format!("{name} ({fmt}) stderr"), &stderr);
        }
    }

    let (get_code, get_txt, get_err) = run_fes(
        &cache,
        &kb_dir,
        &["--format", "text", "get", "poisoned-1"],
        None,
    );
    assert_eq!(get_code, 0, "stderr: {get_err}");
    assert!(get_txt.contains("\\x1b[31mred\\x1b[0m"), "{get_txt}");
    assert!(get_txt.contains("\\r"), "{get_txt}");
    assert!(get_txt.contains("\\u{009b}"), "{get_txt}");
    assert!(get_txt.contains("\\u{202e}"), "{get_txt}");
    assert!(get_txt.contains("\\u{2066}"), "{get_txt}");
    assert!(get_txt.contains("Café 日本語 — 🔬"), "{get_txt}");
    assert!(get_txt.contains("\n\tindented\n"), "{get_txt}");

    let (_, lint_txt, _) = run_fes(&cache, &kb_dir, &["--format", "text", "lint"], None);
    assert!(lint_txt.contains("\\x1b[31m"), "lint text:\n{lint_txt}");
    assert!(lint_txt.contains("\\u{202e}"), "lint text:\n{lint_txt}");

    assert_json_preserves_poisoned_payloads(&cache, &kb_dir);
    assert_error_diagnostics_sanitized_in_text_only(&cache, &kb_dir);
}

fn seed_long_id_kb(cache: &TestCache, kb_dir: &Path) {
    let (init_code, _, init_err) = run_fes(
        cache,
        kb_dir,
        &["init", ".", "--template", "software"],
        None,
    );
    assert_eq!(init_code, 0, "init failed: {init_err}");

    let (c1, _, e1) = run_fes(
        cache,
        kb_dir,
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            LONG_ID,
            "--title",
            "Long Identifier Parent Ticket",
            "-f",
            "kind=bug",
            "-f",
            "status=accepted",
            "-f",
            "priority=high",
            "-b",
            "Parent ticket with a broken [[missing-long-link-target]] for lint coverage.",
        ],
        None,
    );
    assert_eq!(c1, 0, "create parent failed: {e1}");

    let depends_field = format!("depends_on=[\"long-kb:{LONG_ID}\"]");
    let blocked_field = format!("blocked_by=[\"long-kb:{LONG_ID}\"]");
    let child_body = format!("Links back to [[long-kb:{LONG_ID}]].");
    let (c2, _, e2) = run_fes(
        cache,
        kb_dir,
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            CHILD_ID,
            "--title",
            "Long Identifier Child Ticket",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
            "-f",
            "priority=medium",
            "-f",
            &depends_field,
            "-f",
            &blocked_field,
            "-f",
            "ask={\"for\":\"human\",\"kind\":\"decision\",\"summary\":\"approve\"}",
            "-b",
            &child_body,
        ],
        None,
    );
    assert_eq!(c2, 0, "create child failed: {e2}");

    let (c3, _, e3) = run_fes(
        cache,
        kb_dir,
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            PARKED_ID,
            "--title",
            "Long Identifier Parked Ticket",
            "-f",
            "kind=bug",
            "-f",
            "status=accepted",
            "-f",
            "priority=low",
            "-b",
            "Waiting for scheduled retest.",
        ],
        None,
    );
    assert_eq!(c3, 0, "create parked failed: {e3}");

    let (cpark, _, epark) = run_fes(
        cache,
        kb_dir,
        &[
            "queue",
            "park",
            PARKED_ID,
            "--awaiting",
            "waiting on review",
            "--retest-after",
            "2020-01-01",
        ],
        None,
    );
    assert_eq!(cpark, 0, "queue park failed: {epark}");
}

fn assert_wide_vs_narrow_query_fields(cache: &TestCache, kb_dir: &Path, full_parent_ref: &str) {
    let args = [
        "--format",
        "text",
        "query",
        "--fields",
        "depends_on,blocked_by",
    ];
    let (wide_c, wide_out, _) = run_fes(cache, kb_dir, &args, None);
    assert_eq!(wide_c, 0);
    assert!(wide_out.contains(&format!("depends_on=[{full_parent_ref}]")));
    assert!(wide_out.contains(&format!("blocked_by=[{full_parent_ref}]")));

    let (narrow_c, narrow_out, _) = run_fes(cache, kb_dir, &args, Some("50"));
    assert_eq!(narrow_c, 0);
    assert!(
        narrow_out.contains("..."),
        "explicit COLUMNS=50 should keep compact field truncation active:\n{narrow_out}"
    );
}

#[test]
fn non_tty_piped_tables_preserve_full_long_entry_ids_without_truncation() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("long-kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let cache = TestCache::new();
    seed_long_id_kb(&cache, &kb_dir);

    let full_parent_ref = format!("long-kb:{LONG_ID}");
    let full_child_ref = format!("long-kb:{CHILD_ID}");
    let full_parked_ref = format!("long-kb:{PARKED_ID}");

    let checks: &[(&str, &[&str], &str)] = &[
        ("query", &["--format", "text", "query"], &full_parent_ref),
        (
            "query fields",
            &[
                "--format",
                "text",
                "query",
                "--fields",
                "depends_on,blocked_by",
            ],
            &full_parent_ref,
        ),
        (
            "queue ready",
            &["--format", "text", "queue", "ready"],
            &full_parent_ref,
        ),
        (
            "queue board",
            &["--format", "text", "queue", "board"],
            &full_parent_ref,
        ),
        (
            "queue oldest",
            &["--format", "text", "queue", "oldest"],
            &full_parent_ref,
        ),
        (
            "queue asks",
            &["--format", "text", "queue", "asks"],
            &full_child_ref,
        ),
        (
            "queue retest-due",
            &["--format", "text", "queue", "retest-due"],
            &full_parked_ref,
        ),
        ("lint", &["--format", "text", "lint"], LONG_ID),
        (
            "orient parent",
            &["--format", "text", "orient", LONG_ID],
            &full_parent_ref,
        ),
        (
            "orient child",
            &["--format", "text", "orient", CHILD_ID],
            &full_child_ref,
        ),
        (
            "neighbors",
            &["--format", "text", "neighbors", CHILD_ID],
            &full_parent_ref,
        ),
    ];

    for (label, args, needle) in checks {
        let (code, stdout, stderr) = run_fes(&cache, &kb_dir, args, None);
        if *label != "lint" {
            assert_eq!(code, 0, "{label} failed: {stderr}");
        }
        assert!(
            stdout.contains(needle),
            "{label} truncated or omitted full ID '{needle}':\n{stdout}"
        );
    }

    assert_wide_vs_narrow_query_fields(&cache, &kb_dir, &full_parent_ref);
}

#[test]
fn render_options_toggles_compact_field_truncation_deterministically() {
    let full_ref = format!("kb:{LONG_ID}");
    let outcome = Outcome::Query(Box::new(QueryOutcome {
        library: "lib".to_owned(),
        match_verdict: MatchVerdict::Strong,
        match_basis: Vec::new(),
        total: 1,
        searched: vec!["kb".to_owned()],
        not_searched: Vec::new(),
        unreadable_kbs: Vec::new(),
        tag_matches: Vec::new(),
        identifier_matches: Vec::new(),
        hits: vec![EntryHit {
            kb: "kb".to_owned(),
            id: CHILD_ID.to_owned(),
            entry_ref: format!("kb:{CHILD_ID}"),
            path: "child.md".to_owned(),
            entry_type: "backlog_item".to_owned(),
            title: "Child".to_owned(),
            content_hash: "blake3:0".to_owned(),
            summary: None,
            epistemic_state: EpistemicState::Unverified,
            snippet: None,
            score: None,
            fields: BTreeMap::from([("subtask_of".to_owned(), json!(full_ref))]),
            meta_fields: None,
        }],
        facets: BTreeMap::new(),
        aggregations: BTreeMap::new(),
    }));

    let non_tty = render_outcome_with_view(
        &outcome,
        OutputFormat::Text,
        RenderView {
            terminal: RenderOptions {
                is_tty: false,
                columns: None,
            },
            ..RenderView::default()
        },
    );
    assert!(non_tty.contains(&format!("subtask_of=kb:{LONG_ID}")));
    assert!(!non_tty.contains("..."));

    let tty = render_outcome_with_view(
        &outcome,
        OutputFormat::Text,
        RenderView {
            terminal: RenderOptions {
                is_tty: true,
                columns: None,
            },
            ..RenderView::default()
        },
    );
    assert!(tty.contains("..."));
}
