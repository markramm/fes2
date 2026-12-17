#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "m3_lossless_migrate_oracle_helpers/mod.rs"]
mod helpers;

use fes2_engine::Engine;
use fes2_model::{
    ErrorCode, KbSchema, LintRequest, MetaKind, MetaRecord, MigrateRequest, Outcome, Request,
};
use fes2_patch::{encode_meta_jsonl_line, parse_entry, parse_meta_jsonl};
use helpers::{assert_exact_body_preserved, assert_zero_loss_entry, parse_yaml_fm_map};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_migrate(source: &Path, out: Option<&Path>, force: bool) -> fes2_model::MigrateOutcome {
    let Outcome::Migrate(res) = Engine::new(source)
        .execute(Request::Migrate(MigrateRequest {
            source: source.to_path_buf(),
            out: out.map(Path::to_path_buf),
            in_place: out.is_none(),
            force,
            legacy_v1_move: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    res
}

fn assert_entry_oracle(src_kb: &Path, out_kb: &Path, rel: &str, id: &str) {
    let v1_raw = std::fs::read_to_string(src_kb.join(rel)).unwrap();
    let v2_raw = std::fs::read_to_string(out_kb.join(rel)).unwrap();
    assert_exact_body_preserved(rel, &v1_raw, &v2_raw);
    let v1_fm = parse_yaml_fm_map(&v1_raw);
    let v2_fm = parse_entry(&v2_raw).unwrap().fields;
    let meta_path = out_kb.join(format!(".kb/meta/{id}.jsonl"));
    let meta = if meta_path.is_file() {
        parse_meta_jsonl(&std::fs::read_to_string(&meta_path).unwrap()).unwrap()
    } else {
        Vec::new()
    };
    assert_zero_loss_entry(rel, &v1_fm, &v2_fm, &meta);
}

fn assert_zero_schema_errors(out_kb: &Path, cache_dir: &Path) {
    let Outcome::Lint(lint) = Engine::new(out_kb)
        .with_cache_dir(cache_dir)
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint outcome");
    };
    let errs: Vec<_> = lint
        .findings
        .iter()
        .filter(|f| f.rule == "schema_validation")
        .collect();
    assert!(errs.is_empty(), "schema_validation errors: {errs:?}");
}

#[test]
fn stage3_b1_b2_b3_h1_h2_h3_m1_m3_m5_m6_adversarial_corpus_is_lossless_and_lint_clean() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("adv-v1");
    let out = tmp.path().join("adv-v2");
    write_stage3_adversarial_notes(&src);
    write_stage3_adversarial_tasks(&src);

    let res = run_migrate(&src, Some(&out), false);
    assert!(res.skipped.is_empty(), "skipped: {:?}", res.skipped);

    for (rel, id) in [
        ("notes/entry-b1.md", "entry-b1"),
        ("notes/entry-target.md", "entry-target"),
        ("notes/entry-quoted.md", "entry-quoted"),
        ("notes/entry-alias.md", "entry-alias"),
        ("tasks/task-adv.md", "task-adv"),
        ("tasks/task-clean.md", "task-clean"),
    ] {
        assert_entry_oracle(&src, &out, rel, id);
    }

    assert_stage3_schema_and_frontmatter(&out);
    assert_stage3_tiers_and_meta(&out);
    assert_zero_schema_errors(&out, &tmp.path().join("cache"));
}

fn write_stage3_adversarial_notes(src: &Path) {
    std::fs::create_dir_all(src.join("notes")).unwrap();
    std::fs::create_dir_all(src.join("tasks")).unwrap();

    // B3: custom relations.blocked_by.inverse = unblocks
    std::fs::write(
        src.join("kb.yaml"),
        concat!(
            "name: adv-kb\n",
            "relations:\n",
            "  blocked_by:\n",
            "    inverse: unblocks\n",
        ),
    )
    .unwrap();

    // B1 + M1 + M3: structured verification/last_verified, scalar claims, numeric/alias/self-ref sources,
    // path-.gov/.mil press URLs, "tier-3"/"tier-1" normalization, colliding source_key/source_index.
    std::fs::write(
        src.join("notes/entry-b1.md"),
        concat!(
            "---\n",
            "id: entry-b1\n",
            "title: Adversarial B1\n",
            "type: note\n",
            "state: draft\n",
            "code: PROJ-99\n",
            "verification:\n",
            "  level: verified\n",
            "  reviewer: bob-auditor\n",
            "last_verified:\n",
            "  - \"2024-05-01\"\n",
            "  - \"2024-06-01\"\n",
            "claims: \"Scalar claim text preserved verbatim\"\n",
            "sources:\n",
            "  - 98765\n",
            "  - \"[[entry-target|Custom Display Alias#Sec2]]\"\n",
            "  - \"entry-b1\"\n",
            "  - title: \"Governance PDF Press Report\"\n",
            "    url: \"https://press.example.org/files/budget.governance.pdf\"\n",
            "    source_key: \"custom-src-key\"\n",
            "    source_index: 99\n",
            "  - title: \"Defense Million Article\"\n",
            "    url: \"https://news.example.org/defense.million\"\n",
            "  - title: \"Tier Three Blog\"\n",
            "    url: \"https://blog.example.org/post-1\"\n",
            "    tier: \"tier-3\"\n",
            "  - title: \"Tier One Filing\"\n",
            "    url: \"https://mirror.example.org/filing\"\n",
            "    tier: \"tier-1\"\n",
            "  - title: \"Official SEC Filing\"\n",
            "    url: \"https://www.sec.gov/Archives/edgar/data/12345\"\n",
            "    tier: \"tier 1\"\n",
            "links:\n",
            "  - \"entry-b1\"\n",
            "  - target: entry-target\n",
            "    relation: awarded_to\n",
            "related_events:\n",
            "  - \"entry-b1\"\n",
            "---\n\n",
            "# Adversarial B1\n\nExact body line 1.\n\nExact body line 2.\n",
        ),
    )
    .unwrap();

    // B2 + H2b (sibling Object collision on `awarded_to` + `related`/`funded_by` object collision)
    std::fs::write(
        src.join("notes/entry-target.md"),
        concat!(
            "---\n",
            "id: entry-target\n",
            "title: Collision Target\n",
            "type: note\n",
            "awarded_to:\n",
            "  org: acme-corp\n",
            "related:\n",
            "  - note: keep-related-obj\n",
            "funded_by:\n",
            "  - fund: keep-funded-obj\n",
            "links:\n",
            "  - target: entry-b1\n",
            "    relation: related\n",
            "  - target: entry-b1\n",
            "    relation: funded_by\n",
            "---\n\n",
            "# Collision Target\n\nBody.\n",
        ),
    )
    .unwrap();
}

fn write_stage3_adversarial_tasks(src: &Path) {
    // H1 + L2: quoted "sources" YAML key AND YAML anchor/alias
    std::fs::write(
        src.join("notes/entry-quoted.md"),
        concat!(
            "---\n",
            "id: entry-quoted\n",
            "title: Quoted Key Entry\n",
            "type: note\n",
            "\"sources\":\n",
            "  - title: \"Quoted Key Source\"\n",
            "    url: \"https://example.org/quoted\"\n",
            "---\n\n",
            "# Quoted Key Entry\n\nBody stays identical.\n",
        ),
    )
    .unwrap();
    std::fs::write(
        src.join("notes/entry-alias.md"),
        concat!(
            "---\n",
            "id: entry-alias\n",
            "title: Alias Entry\n",
            "type: note\n",
            "shared_meta: &shared\n",
            "  owner: alice\n",
            "mirror_meta: *shared\n",
            "---\n\n",
            "# Alias Entry\n\nBody stays identical.\n",
        ),
    )
    .unwrap();

    // H2a + H3 + M6: task with relation: status, array status, float priority 7.5, non-numeric rank,
    // numeric scalar inside blocked_by
    std::fs::write(
        src.join("tasks/task-adv.md"),
        concat!(
            "---\n",
            "id: task-adv\n",
            "title: Adversarial Task\n",
            "type: task\n",
            "status:\n",
            "  - weird-status\n",
            "priority: 7.5\n",
            "rank: \"top\"\n",
            "blocked_by:\n",
            "  - 123\n",
            "  - task-clean\n",
            "links:\n",
            "  - target: entry-b1\n",
            "    relation: status\n",
            "---\n\n",
            "# Adversarial Task\n\nTask body.\n",
        ),
    )
    .unwrap();
    std::fs::write(
        src.join("tasks/task-clean.md"),
        "---\nid: task-clean\ntitle: Clean Task\ntype: task\nstatus: open\npriority: high\n---\n\nClean.\n",
    )
    .unwrap();
}

fn assert_stage3_schema_and_frontmatter(out: &Path) {
    // B3 + M5: custom blocked_by inverse preserved; state/code alone did NOT synthesize locatable
    let schema =
        KbSchema::parse_yaml(&std::fs::read_to_string(out.join("kb.yaml")).unwrap()).unwrap();
    assert_eq!(
        schema
            .relations
            .get("blocked_by")
            .map(|r| r.inverse.as_str()),
        Some("unblocks")
    );
    let note_spec = schema.types.get("note").unwrap();
    assert!(
        !note_spec.protocols.contains_key("locatable"),
        "non-geographic state/code must not synthesize locatable"
    );

    // H1 + L2: quoted "sources" key removed from v2 frontmatter; YAML alias expanded
    let quoted_fm =
        parse_entry(&std::fs::read_to_string(out.join("notes/entry-quoted.md")).unwrap())
            .unwrap()
            .fields;
    assert!(!quoted_fm.contains_key("sources"));
    let alias_raw = std::fs::read_to_string(out.join("notes/entry-alias.md")).unwrap();
    assert!(
        !alias_raw.contains("*shared"),
        "YAML alias must be expanded"
    );

    // B2: colliding `related` and `funded_by` disambiguated to `rel_related` and `rel_funded_by`
    let target_fm =
        parse_entry(&std::fs::read_to_string(out.join("notes/entry-target.md")).unwrap())
            .unwrap()
            .fields;
    assert!(target_fm.contains_key("rel_related"));
    assert!(target_fm.contains_key("rel_funded_by"));
    assert_eq!(
        target_fm
            .get("related")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1)
    );

    // H2a + H3 + M6: task-adv disambiguates relation `status` -> `rel_status`, snapshots non-string
    // status, float priority 7.5, non-numeric rank "top", and coerces blocked_by [123, "task-clean"]
    let task_fm = parse_entry(&std::fs::read_to_string(out.join("tasks/task-adv.md")).unwrap())
        .unwrap()
        .fields;
    assert_eq!(task_fm.get("status").and_then(Value::as_str), Some("open"));
    assert_eq!(
        task_fm.get("priority").and_then(Value::as_str),
        Some("high")
    );
    assert!(task_fm.contains_key("rel_status"));
    assert_eq!(
        task_fm.get("blocked_by"),
        Some(&serde_json::json!(["123", "task-clean"]))
    );
}

fn assert_stage3_tiers_and_meta(out: &Path) {
    // M1 + M3: check source tiers and v1_source_key backup on entry-b1 meta
    let b1_meta =
        parse_meta_jsonl(&std::fs::read_to_string(out.join(".kb/meta/entry-b1.jsonl")).unwrap())
            .unwrap();
    let gov_path_rec = b1_meta
        .iter()
        .find(|r| {
            r.source_ref.as_deref() == Some("https://press.example.org/files/budget.governance.pdf")
        })
        .unwrap();
    assert_eq!(
        gov_path_rec.data.get("source_tier").and_then(Value::as_str),
        Some("2")
    );
    assert_eq!(
        gov_path_rec
            .data
            .get("v1_source_key")
            .and_then(Value::as_str),
        Some("custom-src-key")
    );
    assert_eq!(
        gov_path_rec
            .data
            .get("v1_source_index")
            .and_then(Value::as_i64),
        Some(99)
    );
    let mil_path_rec = b1_meta
        .iter()
        .find(|r| r.source_ref.as_deref() == Some("https://news.example.org/defense.million"))
        .unwrap();
    assert_eq!(
        mil_path_rec.data.get("source_tier").and_then(Value::as_str),
        Some("2")
    );
    let tier3_rec = b1_meta
        .iter()
        .find(|r| r.source_ref.as_deref() == Some("https://blog.example.org/post-1"))
        .unwrap();
    assert_eq!(
        tier3_rec.data.get("source_tier").and_then(Value::as_str),
        Some("3")
    );
    let tier1_rec = b1_meta
        .iter()
        .find(|r| r.source_ref.as_deref() == Some("https://mirror.example.org/filing"))
        .unwrap();
    assert_eq!(
        tier1_rec.data.get("source_tier").and_then(Value::as_str),
        Some("1B")
    );
    let sec_rec = b1_meta
        .iter()
        .find(|r| r.source_ref.as_deref() == Some("https://www.sec.gov/Archives/edgar/data/12345"))
        .unwrap();
    assert_eq!(
        sec_rec.data.get("source_tier").and_then(Value::as_str),
        Some("1A")
    );
}

#[test]
fn stage3_h4_out_force_merges_new_source_meta_records_without_clobbering_dest() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src-kb");
    let out = tmp.path().join("out-kb");
    std::fs::create_dir_all(src.join(".kb/meta")).unwrap();
    std::fs::write(src.join("kb.yaml"), "name: merge-kb\n").unwrap();
    // Entry with migrated meta (sources)
    std::fs::write(
        src.join("with-meta.md"),
        concat!(
            "---\n",
            "id: with-meta\n",
            "title: With Meta\n",
            "type: note\n",
            "sources:\n",
            "  - title: \"Initial Source\"\n",
            "    url: \"https://example.org/init\"\n",
            "---\n\nBody.\n",
        ),
    )
    .unwrap();
    // Entry without migrated meta (copied via copy_existing_meta_files)
    std::fs::write(
        src.join("plain.md"),
        "---\nid: plain\ntitle: Plain\ntype: note\n---\n\nBody.\n",
    )
    .unwrap();

    run_migrate(&src, Some(&out), false);

    // Add a hand-authored record in `out` for BOTH entries
    let hand_out = MetaRecord {
        id: "m_hand_out".to_owned(),
        ts: chrono::Utc::now(),
        author: "reviewer".to_owned(),
        kind: MetaKind::Comment,
        target: "entry".to_owned(),
        quote: None,
        value_hash: None,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Hand-added in destination".to_owned(),
    };
    let hand_line = encode_meta_jsonl_line(&hand_out).unwrap();
    std::fs::create_dir_all(out.join(".kb/meta")).unwrap();
    let out_with = out.join(".kb/meta/with-meta.jsonl");
    let existing = std::fs::read_to_string(&out_with).unwrap();
    std::fs::write(&out_with, format!("{existing}{hand_line}\n")).unwrap();
    std::fs::write(out.join(".kb/meta/plain.jsonl"), format!("{hand_line}\n")).unwrap();

    // Now add a NEW source meta record in `src` for BOTH entries
    let new_src = MetaRecord {
        id: "m_new_src".to_owned(),
        ts: chrono::Utc::now(),
        author: "analyst".to_owned(),
        kind: MetaKind::Comment,
        target: "entry".to_owned(),
        quote: None,
        value_hash: None,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Newly added in source".to_owned(),
    };
    let src_line = format!("{}\n", encode_meta_jsonl_line(&new_src).unwrap());
    std::fs::write(src.join(".kb/meta/with-meta.jsonl"), &src_line).unwrap();
    std::fs::write(src.join(".kb/meta/plain.jsonl"), &src_line).unwrap();

    // Re-run migrate --out --force
    run_migrate(&src, Some(&out), true);

    for name in ["with-meta.jsonl", "plain.jsonl"] {
        let recs =
            parse_meta_jsonl(&std::fs::read_to_string(out.join(".kb/meta").join(name)).unwrap())
                .unwrap();
        assert!(
            recs.iter().any(|r| r.id == "m_hand_out"),
            "{name} lost dest record"
        );
        assert!(
            recs.iter().any(|r| r.id == "m_new_src"),
            "{name} missed new source record"
        );
    }
}

#[test]
fn stage3_m2_gitignored_subdir_in_place_refuses_without_force() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let ignored_kb = repo.join("ignored-kb");
    std::fs::create_dir_all(&ignored_kb).unwrap();

    assert!(Command::new("git")
        .arg("init")
        .arg(&repo)
        .output()
        .unwrap()
        .status
        .success());
    std::fs::write(repo.join(".gitignore"), "ignored-kb/\n").unwrap();
    std::fs::write(ignored_kb.join("kb.yaml"), "name: ignored-kb\n").unwrap();
    std::fs::write(
        ignored_kb.join("n1.md"),
        "---\nid: n1\ntitle: Ignored\ntype: note\n---\n\nBody.\n",
    )
    .unwrap();

    let err = Engine::new(&ignored_kb)
        .execute(Request::Migrate(MigrateRequest {
            source: ignored_kb.clone(),
            in_place: true,
            force: false,
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(
        err.message.contains("gitignored"),
        "expected gitignored message, got: {}",
        err.message
    );

    // With --force it succeeds
    run_migrate(&ignored_kb, None, true);
    assert!(
        KbSchema::parse_yaml(&std::fs::read_to_string(ignored_kb.join("kb.yaml")).unwrap()).is_ok()
    );
}

#[test]
fn stage3_m4_valid_v2_kb_preserves_custom_task_priority() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("v2-src");
    let out = tmp.path().join("v2-out");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("kb.yaml"),
        concat!(
            "version: 2\n",
            "name: v2-custom-task\n",
            "types:\n",
            "  task:\n",
            "    fields:\n",
            "      status: { type: select, options: [open, closed] }\n",
            "      priority: { type: select, options: [p0, p1, p2] }\n",
        ),
    )
    .unwrap();
    std::fs::write(
        src.join("t1.md"),
        concat!(
            "---\n",
            "id: t1\n",
            "title: Custom P0 Task\n",
            "type: task\n",
            "status: open\n",
            "priority: p0\n",
            "work_log: \"legacy note\"\n",
            "---\n\nBody.\n",
        ),
    )
    .unwrap();

    run_migrate(&src, Some(&out), false);
    let fm = parse_entry(&std::fs::read_to_string(out.join("t1.md")).unwrap())
        .unwrap()
        .fields;
    assert_eq!(
        fm.get("priority").and_then(Value::as_str),
        Some("p0"),
        "valid v2 task priority must not be mutated to 'medium'"
    );
}
