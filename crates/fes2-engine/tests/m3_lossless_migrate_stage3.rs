#![allow(clippy::unwrap_used, clippy::panic)]

use fes2_engine::Engine;
use fes2_model::{ErrorCode, KbSchema, MetaKind, MetaRecord, MigrateRequest, Outcome, Request};
use fes2_patch::{encode_meta_jsonl_line, parse_meta_jsonl};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_migrate(source: &Path, out: Option<&Path>, force: bool) -> fes2_model::MigrateOutcome {
    let Outcome::Migrate(mig) = Engine::new(source)
        .execute(Request::Migrate(MigrateRequest {
            source: source.to_path_buf(),
            out: out.map(Path::to_path_buf),
            in_place: out.is_none(),
            force,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    mig
}

#[test]
fn stage3_h4_out_force_merges_new_source_meta_records_without_clobbering_dest() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src-kb");
    let out = tmp.path().join("out-kb");
    std::fs::create_dir_all(src.join(".kb/meta")).unwrap();
    std::fs::write(
        src.join("kb.yaml"),
        "version: 1\nname: merge-kb\ntypes:\n  note:\n    meta_fields:\n      - sources[].verified\n",
    )
    .unwrap();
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
            "    verified: true\n",
            "---\n\nBody.\n",
        ),
    )
    .unwrap();
    std::fs::write(
        src.join("plain.md"),
        "---\nid: plain\ntitle: Plain\ntype: note\n---\n\nBody.\n",
    )
    .unwrap();

    run_migrate(&src, Some(&out), false);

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

    run_migrate(&ignored_kb, None, true);
    assert!(
        KbSchema::parse_yaml(&std::fs::read_to_string(ignored_kb.join("kb.yaml")).unwrap()).is_ok()
    );
}
