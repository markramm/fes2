#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    EpistemicState, ErrorCode, GetRequest, LintRequest, MigrateRequest, NeighborsRequest, Outcome,
    Request,
};
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn write_declared_fixture(src: &Path) {
    let kb_a = src.join("alpha-kb");
    let kb_b = src.join("beta-kb");
    std::fs::create_dir_all(kb_a.join("claims")).unwrap();
    std::fs::create_dir_all(kb_a.join("tasks")).unwrap();
    std::fs::create_dir_all(kb_b.join("notes")).unwrap();

    std::fs::write(
        kb_a.join("kb.yaml"),
        concat!(
            "version: 1\n",
            "name: alpha-kb\n",
            "description: Declared meta alpha KB\n",
            "types:\n",
            "  claim:\n",
            "    dir: claims\n",
            "    meta_fields:\n",
            "      - claims[].read\n",
            "      - claims[].outcome\n",
            "      - updates\n",
            "    fields:\n",
            "      claims:\n",
            "        type: list\n",
            "      review_stage:\n",
            "        type: select\n",
            "        options: [draft, verified]\n",
            "  task:\n",
            "    dir: tasks\n",
            "    meta_fields:\n",
            "      - work_log\n",
            "    fields:\n",
            "      status:\n",
            "        type: text\n",
            "      priority:\n",
            "        type: number\n",
        ),
    )
    .unwrap();
    std::fs::write(
        kb_b.join("kb.yaml"),
        "version: 1\nname: beta-kb\ndescription: Beta KB\n",
    )
    .unwrap();

    let body_a = "\r\n# Exact Claim Body\r\n\r\nFederal award 70CMSD26C00000006 obligated $13M in July 2026.\r\n";
    let entry_a = format!(
        concat!(
            "---\n",
            "id: claim-one\n",
            "title: Claim One\n",
            "type: claim\n",
            "summary: Award 70CMSD26C00000006 obligated $13M.\n",
            "review_stage: verified\n",
            "claims:\n",
            "  - id: c1\n",
            "    value: \"Federal award 70CMSD26C00000006 obligated $13M in July 2026.\"\n",
            "    url: https://www.usaspending.gov/award/123\n",
            "    read: fetched\n",
            "    outcome: verified\n",
            "links:\n",
            "  - kb: beta-kb\n",
            "    target: beta-note\n",
            "    relation: supports\n",
            "updates:\n",
            "  - date: 2026-08-01\n",
            "    heading: Initial verification\n",
            "---",
            "{}"
        ),
        body_a
    );
    std::fs::write(kb_a.join("claims/claim-one.md"), entry_a).unwrap();

    let entry_task = "---\nid: task-one\ntitle: Follow up\ntype: task\nstatus: open\npriority: 9\nwork_log: checked docket\n---\n\n# Follow up\n\nVerify docket.\n";
    std::fs::write(kb_a.join("tasks/task-one.md"), entry_task).unwrap();

    let entry_b = "---\nid: beta-note\ntitle: Beta Note\ntype: note\n---\n\n# Beta Note\n\nBody.\n";
    std::fs::write(kb_b.join("notes/beta-note.md"), entry_b).unwrap();
}

#[test]
fn migrate_dry_run_out_and_inline_roundtrip_preserve_bodies_and_pass_sync_lint() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src-ws");
    let out = tmp.path().join("extracted-ws");
    let inlined = tmp.path().join("inlined-ws");
    write_declared_fixture(&src);

    let engine = Engine::new(&src);
    let Outcome::Migrate(dry) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            dry_run: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    assert!(dry.dry_run);
    assert_eq!(dry.entries_migrated, 3);
    assert!(!dry.diffs.is_empty());
    assert!(!out.exists(), "dry-run must not write output directory");

    let Outcome::Migrate(res) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    assert!(!res.dry_run);
    assert_eq!(res.kbs_migrated, vec!["alpha-kb", "beta-kb"]);
    assert!(res.frontmatter_bytes_after < res.frontmatter_bytes_before);
    assert_eq!(res.meta_records_written, 3);
    assert!(out.join(".fes2-library.toml").is_file());

    // Verify Markdown body bytes preserved byte-for-byte (including CRLF) and declared fields moved
    let migrated_a = std::fs::read_to_string(out.join("alpha-kb/claims/claim-one.md")).unwrap();
    assert!(migrated_a.ends_with(
        "\r\n# Exact Claim Body\r\n\r\nFederal award 70CMSD26C00000006 obligated $13M in July 2026.\r\n"
    ));
    assert!(!migrated_a.contains("updates:"));
    assert!(migrated_a.contains("claims:"));

    // Open extracted library with Engine and verify sync, get, neighbors, and lint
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
    // The move carried `outcome: verified`, but moving it checked nothing.
    assert_eq!(got.epistemic.state, EpistemicState::Unverified);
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

    // Inverse `--inline` restores declared fields cleanly
    let Outcome::Migrate(inl) = Engine::new(&out)
        .execute(Request::Migrate(MigrateRequest {
            source: out,
            out: Some(inlined.clone()),
            inline: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate inline outcome");
    };
    assert_eq!(inl.entries_migrated, 2);
    let restored_task =
        std::fs::read_to_string(inlined.join("alpha-kb/tasks/task-one.md")).unwrap();
    assert!(restored_task.contains("work_log: checked docket"));
}

#[test]
fn migrate_guards_dirty_in_place_and_non_empty_out_unless_forced() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("git-kb");
    write_declared_fixture(&repo);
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
