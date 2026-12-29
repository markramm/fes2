#![allow(clippy::unwrap_used)]

use crate::common;

use common::isolated_command;
use fes2_engine::Engine;
use fes2_model::{
    GetRequest, LintRequest, MigrateRequest, Outcome, QueryRequest, Request, SchemaRequest,
};
use serde_json::Value;
use std::io::Write;
use std::process::Stdio;
use tempfile::TempDir;

fn fes_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fes")
}

#[test]
fn n1_refused_meta_fields_degrades_on_read_and_reports_via_schema_and_lint() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("served-kb");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(kb.join("notes")).unwrap();
    std::fs::write(
        kb.join("kb.yaml"),
        concat!(
            "version: 1\n",
            "name: served-kb\n",
            "types:\n",
            "  note:\n",
            "    dir: notes\n",
            "    meta_fields:\n",
            "      - title\n",
            "      - work_log\n",
        ),
    )
    .unwrap();
    std::fs::write(
        kb.join("notes/n1.md"),
        "---\nid: n1\ntitle: Readable Note\ntype: note\n---\n\n# Readable Note\n\nBody.\n",
    )
    .unwrap();

    let engine = Engine::new(&kb).with_cache_dir(&cache);

    // Reads succeed despite the refused `title` declaration.
    let Outcome::Entry(got) = engine
        .execute(Request::Get(GetRequest {
            id: "n1".into(),
            with_meta_fields: true,
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(got.id, "n1");
    assert_eq!(got.title, "Readable Note");
    assert!(
        got.warnings
            .iter()
            .any(|w| w.contains("refused meta_fields") && w.contains("'title'")),
        "expected refused warning on get --with-meta-fields: {:?}",
        got.warnings
    );

    let Outcome::Query(q) = engine
        .execute(Request::Query(QueryRequest::default()))
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(q.hits.len(), 1);

    // `schema` reports `refused_meta_fields` with exact scope + declaration.
    let Outcome::Schema(sc) = engine
        .execute(Request::Schema(SchemaRequest::default()))
        .unwrap()
    else {
        panic!("expected Schema");
    };
    assert_eq!(sc.kbs.len(), 1);
    assert_eq!(sc.kbs[0].refused_meta_fields.len(), 1);
    assert_eq!(sc.kbs[0].refused_meta_fields[0].scope, "types.note");
    assert_eq!(sc.kbs[0].refused_meta_fields[0].declaration, "title");

    // `lint` surfaces the refused declaration as a warning.
    let Outcome::Lint(lint) = engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert!(
        lint.findings
            .iter()
            .any(|f| f.rule == "refused_meta_fields" && f.message.contains("'title'")),
        "expected refused_meta_fields finding: {:?}",
        lint.findings
    );

    // Malformed scalar `meta_fields: bogus` also degrades on read rather than breaking reads.
    let kb_bad = tmp.path().join("bad-scalar-kb");
    std::fs::create_dir_all(kb_bad.join("notes")).unwrap();
    std::fs::write(
        kb_bad.join("kb.yaml"),
        "version: 1\nname: bad-scalar-kb\nmeta_fields: bogus\ntypes:\n  note:\n    dir: notes\n",
    )
    .unwrap();
    std::fs::write(
        kb_bad.join("notes/a.md"),
        "---\nid: a\ntitle: A\ntype: note\n---\n\nBody.\n",
    )
    .unwrap();
    let eng_bad = Engine::new(&kb_bad).with_cache_dir(tmp.path().join("cache2"));
    let Outcome::Entry(a) = eng_bad
        .execute(Request::Get(GetRequest {
            id: "a".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(a.id, "a");
}

#[test]
fn n2_f8_f7_migrate_surgically_strips_flow_style_items_and_preserves_floats() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("flow-kb");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(kb.join("notes")).unwrap();
    std::fs::write(
        kb.join("kb.yaml"),
        concat!(
            "version: 1\n",
            "name: flow-kb\n",
            "types:\n",
            "  note:\n",
            "    dir: notes\n",
            "    meta_fields:\n",
            "      - claims[].read\n",
            "      - claims[].outcome\n",
            "    fields:\n",
            "      claims:\n",
            "        type: list\n",
        ),
    )
    .unwrap();
    let orig = concat!(
        "---\n",
        "id: award-check\n",
        "title: Award Check\n",
        "type: note\n",
        "claims:\n",
        "  - {id: c1, type: figure, value: 2935308.00, read: fetched, outcome: verified} # award 1\n",
        "  - {id: c2, type: figure, value: 796000.00, quote: \"Exact, $796,000.00\", read: fetched}\n",
        "---\n\nBody text.\n",
    );
    std::fs::write(kb.join("notes/award-check.md"), orig).unwrap();

    let engine = Engine::new(&kb).with_cache_dir(&cache);
    let Outcome::Migrate(mig) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: kb.clone(),
            in_place: true,
            force: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(
        mig.meta_records_written, 2,
        "skipped={:?} warnings={:?}",
        mig.skipped, mig.warnings
    );

    let after = std::fs::read_to_string(kb.join("notes/award-check.md")).unwrap();
    assert!(
        after.contains("  - {id: c1, type: figure, value: 2935308.00} # award 1\n"),
        "expected surgical flow edit preserving 2935308.00:\n{after}"
    );
    assert!(
        after.contains(
            "  - {id: c2, type: figure, value: 796000.00, quote: \"Exact, $796,000.00\"}\n"
        ),
        "expected surgical flow edit preserving 796000.00:\n{after}"
    );
    assert!(!after.contains("read:"));
    assert!(!after.contains("outcome:"));

    // Rebuilt read via kb_meta confirms both moved items reattach cleanly.
    let Outcome::Entry(got) = engine
        .execute(Request::Get(GetRequest {
            id: "award-check".into(),
            with_meta_fields: true,
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    let kb_meta = got.kb_meta.as_ref().expect("kb_meta populated");
    assert!(kb_meta.stale.is_empty(), "stale={:?}", kb_meta.stale);
    assert!(
        kb_meta.orphaned.is_empty(),
        "orphaned={:?}",
        kb_meta.orphaned
    );
    let claims = kb_meta
        .fields
        .get("claims")
        .and_then(Value::as_array)
        .expect("rebuilt claims in kb_meta.fields");
    assert_eq!(claims.len(), 2);
    assert_eq!(claims[0]["read"], serde_json::json!("fetched"));
    assert_eq!(claims[0]["outcome"], serde_json::json!("verified"));
    assert_eq!(claims[1]["read"], serde_json::json!("fetched"));
}

#[test]
fn n9_migrate_skips_duplicate_id_entries_instead_of_writing_shared_ledger() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("dup-kb");
    let out = tmp.path().join("dup-out");
    std::fs::create_dir_all(src.join("notes")).unwrap();
    std::fs::write(
        src.join("kb.yaml"),
        concat!(
            "version: 1\n",
            "name: dup-kb\n",
            "types:\n",
            "  note:\n",
            "    dir: notes\n",
            "    meta_fields:\n",
            "      - claims[].read\n",
            "    fields:\n",
            "      claims:\n",
            "        type: list\n",
        ),
    )
    .unwrap();
    let doc_a = "---\nid: dup-id\ntitle: First\ntype: note\nclaims:\n  - {id: c1, text: \"A\", read: fetched}\n---\n\nA.\n";
    let doc_b = "---\nid: dup-id\ntitle: Second\ntype: note\nclaims:\n  - {id: c2, text: \"B\", read: unread}\n---\n\nB.\n";
    let doc_ok = "---\nid: unique-id\ntitle: Unique\ntype: note\nclaims:\n  - {id: c3, text: \"C\", read: fetched}\n---\n\nC.\n";
    std::fs::write(src.join("notes/a.md"), doc_a).unwrap();
    std::fs::write(src.join("notes/b.md"), doc_b).unwrap();
    std::fs::write(src.join("notes/c.md"), doc_ok).unwrap();

    let engine = Engine::new(&src).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Migrate(mig) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(mig.meta_records_written, 1, "only unique-id should move");
    assert!(
        mig.skipped.iter().any(|s| s.ends_with("notes/a.md"))
            && mig.skipped.iter().any(|s| s.ends_with("notes/b.md")),
        "expected both duplicate-id files skipped: {:?}",
        mig.skipped
    );
    assert!(
        mig.warnings
            .iter()
            .any(|w| w.contains("duplicate entry id 'dup-id'")),
        "warnings={:?}",
        mig.warnings
    );
    assert!(!out.join(".kb/meta/dup-id.jsonl").exists());
    assert!(out.join(".kb/meta/unique-id.jsonl").is_file());
    assert_eq!(
        std::fs::read_to_string(out.join("notes/a.md")).unwrap(),
        doc_a
    );
    assert_eq!(
        std::fs::read_to_string(out.join("notes/b.md")).unwrap(),
        doc_b
    );
}

#[test]
fn f6_cli_get_stdin_batch_by_id_survives_ambiguous_duplicate_id() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("batch-kb");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(kb.join("notes")).unwrap();
    std::fs::write(
        kb.join("kb.yaml"),
        "version: 1\nname: batch-kb\ntypes:\n  note:\n    dir: notes\n",
    )
    .unwrap();
    std::fs::write(
        kb.join("notes/alpha.md"),
        "---\nid: alpha\ntitle: Alpha\ntype: note\n---\n\nAlpha.\n",
    )
    .unwrap();
    std::fs::write(
        kb.join("notes/dup1.md"),
        "---\nid: dup\ntitle: Dup 1\ntype: note\n---\n\nDup 1.\n",
    )
    .unwrap();
    std::fs::write(
        kb.join("notes/dup2.md"),
        "---\nid: dup\ntitle: Dup 2\ntype: note\n---\n\nDup 2.\n",
    )
    .unwrap();
    std::fs::write(
        kb.join("notes/gamma.md"),
        "---\nid: gamma\ntitle: Gamma\ntype: note\n---\n\nGamma.\n",
    )
    .unwrap();

    let mut child = isolated_command(fes_bin())
        .args(["-C", &kb.to_string_lossy(), "--format", "jsonl", "get", "-"])
        .env("FES2_CACHE_DIR", &cache)
        .env("FES2_NO_DAEMON", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"alpha\ndup\ngamma\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    let lines: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let ids: Vec<&str> = lines.iter().map(|v| v["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["alpha", "gamma"], "stderr={stderr}");
    assert!(
        stderr.contains("dup") && stderr.contains("ambiguous"),
        "expected ambiguity warning on stderr, got: {stderr}"
    );
    assert!(
        !output.status.success(),
        "partial failure should exit non-zero"
    );
}

#[test]
fn n4_n5_n6_rulings_preserve_floats_skip_double_spellings_and_ignore_writer_tokens() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("rulings-kb");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(kb.join("tasks")).unwrap();
    std::fs::write(
        kb.join("kb.yaml"),
        concat!(
            "version: 1\n",
            "name: rulings-kb\n",
            "types:\n",
            "  task:\n",
            "    dir: tasks\n",
            "    meta_fields:\n",
            "      - status_change_log\n",
            "      - agent_context\n",
            "      - revision_log\n",
            "      - reviews\n",
            "      - checkpoints\n",
            "      - qa_assessments\n",
            "      - sources[].confidence\n",
            "    fields:\n",
            "      sources:\n",
            "        type: list\n",
        ),
    )
    .unwrap();
    std::fs::write(
        kb.join("tasks/t1.md"),
        concat!(
            "---\n",
            "id: t1\n",
            "title: Task Rulings\n",
            "type: task\n",
            "reviews: piece-being-reviewed\n",
            "checkpoints: [cp-content]\n",
            "qa_assessments: content-qa\n",
            "agent_context:\n",
            "  confidence: 1.0\n",
            "  retries: 2\n",
            "status_change_log:\n",
            "  - {status: open, score: 1.0}\n",
            "revision_log:\n",
            "  - {date: \"2026-01-01\", note: top}\n",
            "metadata:\n",
            "  revision_log:\n",
            "    - {date: \"2026-01-01\", note: nested}\n",
            "sources:\n",
            "  - url: https://example.com/a\n",
            "    title: Source A\n",
            "    confidence: 1.0\n",
            "---\n\nBody.\n",
        ),
    )
    .unwrap();

    let engine = Engine::new(&kb).with_cache_dir(&cache);
    let Outcome::Migrate(mig) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: kb.clone(),
            in_place: true,
            force: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };

    let after = std::fs::read_to_string(kb.join("tasks/t1.md")).unwrap();
    // N6: writer names stay untouched content in frontmatter.
    assert!(after.contains("reviews: piece-being-reviewed"));
    assert!(after.contains("checkpoints: [cp-content]"));
    assert!(after.contains("qa_assessments: content-qa"));
    // N5: double-spelled revision_log stays untouched and reports `spelled_twice`.
    assert!(after.contains("revision_log:"));
    assert!(
        mig.warnings
            .iter()
            .any(|w| w.contains("spelled_twice") && w.contains("revision_log")),
        "expected spelled_twice warning: {:?}",
        mig.warnings
    );
    // Moved fields left frontmatter.
    assert!(!after.contains("agent_context:"));
    assert!(!after.contains("status_change_log:"));
    assert!(!after.contains("confidence: 1.0"));

    // N4: ledger JSONL preserves float `1.0` vs int `2` while `value_hash` stays JCS.
    let ledger_raw = std::fs::read_to_string(kb.join(".kb/meta/t1.jsonl")).unwrap();
    assert!(
        ledger_raw.contains("\"confidence\":1.0"),
        "expected float 1.0 preserved in ledger:\n{ledger_raw}"
    );
    assert!(
        ledger_raw.contains("\"score\":1.0"),
        "expected float score 1.0 preserved in ledger:\n{ledger_raw}"
    );
    assert!(
        ledger_raw.contains("\"retries\":2"),
        "expected int retries 2 preserved in ledger:\n{ledger_raw}"
    );
    assert!(!ledger_raw.contains("\"source_key\":\"reviews\""));
    assert!(!ledger_raw.contains("\"source_key\":\"checkpoints\""));
    assert!(!ledger_raw.contains("\"source_key\":\"qa_assessments\""));
    assert!(!ledger_raw.contains("\"source_key\":\"revision_log\""));
}
