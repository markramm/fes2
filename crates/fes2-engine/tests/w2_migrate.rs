#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    EpistemicState, ErrorCode, GetRequest, LintRequest, MigrateRequest, NeighborsRequest, Outcome,
    QueueReadyRequest, Request,
};
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn write_v1_fixture(src: &Path) {
    let kb_a = src.join("alpha-kb");
    let kb_b = src.join("beta-kb");
    std::fs::create_dir_all(kb_a.join("claims")).unwrap();
    std::fs::create_dir_all(kb_a.join("tasks")).unwrap();
    std::fs::create_dir_all(kb_b.join("notes")).unwrap();

    std::fs::write(
        kb_a.join("kb.yaml"),
        "name: alpha-kb\ndescription: Legacy v1 alpha KB\ntypes:\n  claim:\n    subdirectory: claims\n    fields:\n      review_stage:\n        type: select\n        values: [draft, verified]\n",
    )
    .unwrap();
    std::fs::write(
        kb_b.join("kb.yaml"),
        "name: beta-kb\ndescription: Legacy v1 beta KB\n",
    )
    .unwrap();

    let body_a = "\r\n# Exact Claim Body\r\n\r\nFederal award 70CMSD26C00000006 obligated $13M in July 2026.\r\n";
    let entry_a = format!(
        "---\nid: claim-one\ntitle: Claim One\ntype: claim\nsummary: Award 70CMSD26C00000006 obligated $13M.\nreview_stage: verified\nverification: source-verified\nlast_verified: 2026-08-01\nsource_template: &src_tpl\n  source_kind: primary\n  url: https://www.usaspending.gov/award/123\nclaims:\n  - id: c1\n    type: amount\n    value: \"Federal award 70CMSD26C00000006 obligated $13M in July 2026.\"\n    source_kind: primary\n    url: https://www.usaspending.gov/award/123\n    read: fetched\n  - id: c2\n    type: comment\n    value: \"Tier 3 blog commentary\"\n    source_kind: commentary\n    url: https://example.com/blog\n    read: fetched\nlinks:\n  - kb: beta-kb\n    target: beta-note\n    relation: supports\n    note: Primary record supports beta overview\n  - kb: gamma-kb\n    target: missing-ext\n    relation: related\nupdates:\n  - date: 2026-08-01\n    heading: Initial verification\n---{body_a}"
    );
    std::fs::write(kb_a.join("claims/claim-one.md"), entry_a).unwrap();

    let entry_task = "---\nid: task-one\ntitle: Follow up\ntype: task\nstatus: open\npriority: 9\nwork_log: checked docket\n---\n\n# Follow up\n\nVerify docket.\n";
    std::fs::write(kb_a.join("tasks/task-one.md"), entry_task).unwrap();

    let entry_b = "---\nid: beta-note\ntitle: Beta Note\ntype: note\n---\n\n# Beta Note\n\nBody.\n";
    std::fs::write(kb_b.join("notes/beta-note.md"), entry_b).unwrap();
}

#[test]
fn migrate_dry_run_and_out_preserve_bodies_shrink_fm_and_pass_sync_lint_queue() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("v1-src");
    let out = tmp.path().join("v2-out");
    write_v1_fixture(&src);

    let engine = Engine::new(&src);
    let Outcome::Migrate(dry) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            dry_run: true,
            legacy_v1_move: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    assert!(dry.dry_run);
    assert_eq!(dry.entries_migrated, 3);
    assert_eq!(dry.tier3_downgrades, 1);
    assert_eq!(dry.yaml_aliases_resolved, 1);
    assert_eq!(dry.out_of_scope_links, 1);
    assert!(!out.exists(), "dry-run must not write output directory");

    let Outcome::Migrate(res) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            legacy_v1_move: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    assert!(!res.dry_run);
    assert_eq!(res.kbs_migrated, vec!["alpha-kb", "beta-kb"]);
    assert!(res.frontmatter_bytes_after < res.frontmatter_bytes_before);
    assert!(res.meta_records_written >= 4);
    assert!(out.join(".fes2-library.toml").is_file());

    // Verify Markdown body bytes preserved byte-for-byte (including CRLF)
    let migrated_a = std::fs::read_to_string(out.join("alpha-kb/claims/claim-one.md")).unwrap();
    assert!(
        migrated_a.ends_with("\r\n# Exact Claim Body\r\n\r\nFederal award 70CMSD26C00000006 obligated $13M in July 2026.\r\n")
    );
    assert!(!migrated_a.contains("claims:"));

    // Open migrated library with Engine and verify sync, get, neighbors, lint, and queue ready
    let mig_engine = Engine::new(&out).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Entry(got) = mig_engine
        .execute(Request::Get(GetRequest {
            kb: Some("alpha-kb".into()),
            id: "claim-one".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(got.epistemic.state, EpistemicState::Verified);
    assert_eq!(got.epistemic.stale_anchors, 0);

    let Outcome::Neighbors(nbrs) = mig_engine
        .execute(Request::Neighbors(NeighborsRequest {
            kb: Some("alpha-kb".into()),
            id: "claim-one".into(),
            ..NeighborsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Neighbors");
    };
    assert!(nbrs
        .edges
        .iter()
        .any(|e| e.kb == "beta-kb" && e.id == "beta-note" && e.relation == "supports"));

    let Outcome::Lint(lint) = mig_engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    let schema_errors: Vec<_> = lint
        .findings
        .iter()
        .filter(|f| f.rule == "schema_validation")
        .collect();
    assert!(
        schema_errors.is_empty(),
        "unexpected schema errors: {schema_errors:?}"
    );

    let Outcome::QueueReady(ready) = mig_engine
        .execute(Request::QueueReady(QueueReadyRequest {
            kb: Some("alpha-kb".into()),
            limit: 10,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    assert!(ready
        .items
        .iter()
        .any(|it| it.id == "task-one" && it.priority.as_deref() == Some("critical")));
}

#[test]
fn migrate_guards_dirty_in_place_and_non_empty_out_unless_forced() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("git-kb");
    write_v1_fixture(&repo);
    let single_kb = repo.join("alpha-kb");

    assert!(Command::new("git")
        .args(["init"])
        .current_dir(&single_kb)
        .output()
        .unwrap()
        .status
        .success());

    let engine = Engine::new(&single_kb);
    let err_dirty = engine
        .execute(Request::Migrate(MigrateRequest {
            source: single_kb.clone(),
            in_place: true,
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_dirty.code, ErrorCode::Conflict);

    let out = tmp.path().join("non-empty-out");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("keep.txt"), "existing").unwrap();

    let err_out = engine
        .execute(Request::Migrate(MigrateRequest {
            source: single_kb.clone(),
            out: Some(out.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_out.code, ErrorCode::Conflict);

    // Passing --force overrides both guards cleanly
    let Outcome::Migrate(forced) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: single_kb,
            out: Some(out),
            force: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(forced.entries_migrated, 2);
}
