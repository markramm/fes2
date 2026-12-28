use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, ErrorCode, FeedbackRequest, InitRequest, InitTemplate, KbSchema,
    MigrateRequest, MoveRequest, Outcome, Principal, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

struct PolicyTestAuthorizer;

impl Authorizer for PolicyTestAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "single-kb-admin" => kb == "main",
            "reader-agent" => kb == "main" && matches!(cap, Capability::Read),
            _ => false,
        }
    }
}

fn seed_templated_kb(root: &Path) -> Result<PathBuf, String> {
    let kb_dir = root.join("main");
    std::fs::create_dir_all(&kb_dir).map_err(|e| e.to_string())?;
    let schema = r#"version: 2
name: main
types:
  agreement:
    default_path: "agreements/{us_state}/{id}.md"
    fields:
      us_state: { type: text, required: true }
  chained:
    default_path: "items/{a}/{b}.md"
    fields:
      a: { type: text, required: true }
      b: { type: text, required: true }
  component:
    default_path: "components/{id}.md"
    fields:
      path: { type: text, required: true }
  deep_note:
    default_path: "deep/nested/folder/{id}.md"
    fields: {}
"#;
    std::fs::write(kb_dir.join("kb.yaml"), schema).map_err(|e| e.to_string())?;
    Ok(kb_dir)
}

#[test]
fn create_rejects_traversal_fields_and_escaping_default_path_templates() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = seed_templated_kb(tmp.path()).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    for bad_tmpl in [
        "../escape/{id}.md",
        "agreements/../../{id}.md",
        "/tmp/escape/{id}.md",
        "C:/escape/{id}.md",
        "agreements\\\\..\\\\{id}.md",
        "agreements/./{id}.md",
        "",
    ] {
        let yaml = format!(
            "version: 2\nname: bad\ntypes:\n  note:\n    default_path: \"{bad_tmpl}\"\n    fields: {{}}\n"
        );
        let err = KbSchema::parse_yaml(&yaml).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch, "tmpl={bad_tmpl}");
    }

    for (idx, bad_val) in [
        "../../escape",
        "../outside",
        "nested/sub",
        "nested\\sub",
        ".",
        "C:evil",
    ]
    .iter()
    .enumerate()
    {
        let err = engine
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "agreement".into(),
                id: Some(format!("bad-{idx}")),
                title: format!("Bad {idx}"),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::from([("us_state".into(), json!(bad_val))]),
                body: "Must not write.".into(),
                dry_run: false,
            }))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "bad_val={bad_val}");
        assert!(!tmp.path().join(format!("bad-{idx}.md")).exists());
    }

    let err_chain = engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "chained".into(),
            id: Some("chain-1".into()),
            title: "Chain".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("a".into(), json!("{b}")), ("b".into(), json!("../pwn"))]),
            body: "No escape.".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(err_chain.code, ErrorCode::InvalidArgument);
}

#[test]
fn create_allows_nested_dirs_and_non_path_slashes_but_blocks_symlink_escapes() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = seed_templated_kb(tmp.path()).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    let ok_comp = engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "component".into(),
            id: Some("eng".into()),
            title: "Engine".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("path".into(), json!("crates/fes2-engine/src/lib.rs"))]),
            body: "Allowed slash in non-path field.".into(),
            dry_run: false,
        }))
        .unwrap();
    let Outcome::Write(w_comp) = ok_comp else {
        panic!("expected Write");
    };
    assert_eq!(w_comp.path, "components/eng.md");

    let ok_deep = engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "deep_note".into(),
            id: Some("d-1".into()),
            title: "Deep".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Creates nested dirs cleanly.".into(),
            dry_run: false,
        }))
        .unwrap();
    let Outcome::Write(w_deep) = ok_deep else {
        panic!("expected Write");
    };
    assert!(kb_dir.join(&w_deep.path).is_file());

    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, kb_dir.join("agreements")).unwrap();

        for dry_run in [true, false] {
            let err_sym = engine
                .execute(Request::Create(CreateRequest {
                    kb: None,
                    entry_type: "agreement".into(),
                    id: Some("sym-1".into()),
                    title: "Symlink Escape".into(),
                    summary: None,
                    tags: Vec::new(),
                    fields: BTreeMap::from([("us_state".into(), json!("CA"))]),
                    body: "Must not escape.".into(),
                    dry_run,
                }))
                .unwrap_err();
            assert_eq!(err_sym.code, ErrorCode::InvalidArgument);
        }
        assert!(!outside.join("CA").exists());

        let dangling_target = outside.join("dangling.md");
        std::fs::create_dir_all(kb_dir.join("components")).unwrap();
        std::os::unix::fs::symlink(&dangling_target, kb_dir.join("components/dangle.md")).unwrap();
        let err_dangle = engine
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "component".into(),
                id: Some("dangle".into()),
                title: "Dangle".into(),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::from([("path".into(), json!("a/b.rs"))]),
                body: "Must not follow dangling symlink.".into(),
                dry_run: false,
            }))
            .unwrap_err();
        assert_eq!(err_dangle.code, ErrorCode::InvalidArgument);
        assert!(!dangling_target.exists());
    }
}

#[test]
fn init_migrate_and_feedback_reject_non_local_and_restricted_principals() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = seed_templated_kb(tmp.path()).unwrap();
    let src_v1 = tmp.path().join("v1-src");
    std::fs::create_dir_all(&src_v1).unwrap();
    std::fs::write(src_v1.join("kb.yaml"), "name: v1\n").unwrap();
    std::fs::write(
        src_v1.join("n1.md"),
        "---\nid: n1\ntitle: Note 1\ntype: note\n---\nBody.\n",
    )
    .unwrap();

    let engine = Engine::new(&kb_dir)
        .with_cache_dir(tmp.path().join("cache"))
        .with_authorizer(Arc::new(PolicyTestAuthorizer));

    for denied in [
        Principal::local("reader-agent"),
        Principal::local("single-kb-admin"),
        Principal::token("admin"),
    ] {
        let init_dir = tmp.path().join(format!("denied-init-{}", denied.actor));
        let err_init = engine
            .execute_as(
                &denied,
                Request::Init(InitRequest {
                    dir: init_dir.clone(),
                    name: Some("denied".into()),
                    template: InitTemplate::Notes,
                }),
            )
            .unwrap_err();
        assert_eq!(err_init.code, ErrorCode::PermissionDenied);
        assert!(!init_dir.exists());

        let mig_out = tmp.path().join(format!("denied-mig-{}", denied.actor));
        let err_mig = engine
            .execute_as(
                &denied,
                Request::Migrate(MigrateRequest {
                    source: src_v1.clone(),
                    out: Some(mig_out.clone()),
                    force: true,
                    ..MigrateRequest::default()
                }),
            )
            .unwrap_err();
        assert_eq!(err_mig.code, ErrorCode::PermissionDenied);
        assert!(!mig_out.exists());

        let fb_dir = tmp.path().join(format!("denied-fb-{}", denied.actor));
        let err_fb = engine
            .execute_as(
                &denied,
                Request::Feedback(FeedbackRequest {
                    dir: fb_dir.clone(),
                    slug: "x".into(),
                    persona: "agent".into(),
                    command_context: "test".into(),
                    friction: "none".into(),
                    worked_well: None,
                }),
            )
            .unwrap_err();
        assert_eq!(err_fb.code, ErrorCode::PermissionDenied);
        assert!(!fb_dir.exists());
    }

    let mut session = engine.open_session().unwrap();
    let sess_err = session
        .execute_as(
            &Principal::token("admin"),
            Request::Migrate(MigrateRequest {
                source: src_v1,
                out: Some(tmp.path().join("sess-mig")),
                force: true,
                ..MigrateRequest::default()
            }),
        )
        .unwrap_err();
    assert_eq!(sess_err.code, ErrorCode::PermissionDenied);
}

#[test]
fn init_and_migrate_succeed_for_authorized_local_principals() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = seed_templated_kb(tmp.path()).unwrap();
    let src_v1 = tmp.path().join("v1-src");
    std::fs::create_dir_all(&src_v1).unwrap();
    std::fs::write(src_v1.join("kb.yaml"), "name: v1\n").unwrap();
    std::fs::write(
        src_v1.join("n1.md"),
        "---\nid: n1\ntitle: Note 1\ntype: note\n---\nBody.\n",
    )
    .unwrap();

    let engine = Engine::new(&kb_dir)
        .with_cache_dir(tmp.path().join("cache"))
        .with_authorizer(Arc::new(PolicyTestAuthorizer));
    let local_admin = Principal::local("admin");

    let ok_init_dir = tmp.path().join("allowed-init");
    assert!(engine
        .execute_as(
            &local_admin,
            Request::Init(InitRequest {
                dir: ok_init_dir.clone(),
                name: Some("allowed".into()),
                template: InitTemplate::Notes,
            }),
        )
        .is_ok());
    assert!(ok_init_dir.join("kb.yaml").is_file());

    let ok_mig_out = tmp.path().join("allowed-mig");
    assert!(engine
        .execute_as(
            &local_admin,
            Request::Migrate(MigrateRequest {
                source: src_v1,
                out: Some(ok_mig_out.clone()),
                ..MigrateRequest::default()
            }),
        )
        .is_ok());
    assert!(ok_mig_out.join("kb.yaml").is_file());

    let fresh_cwd = tmp.path().join("empty-cwd");
    std::fs::create_dir_all(&fresh_cwd).unwrap();
    let fresh_target = fresh_cwd.join("new-kb");
    assert!(Engine::new(&fresh_cwd)
        .execute(Request::Init(InitRequest {
            dir: fresh_target.clone(),
            name: None,
            template: InitTemplate::Notes,
        }))
        .is_ok());
    assert!(fresh_target.join("kb.yaml").is_file());
}

#[test]
fn create_and_move_reject_escaping_caller_ids_and_paths() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = seed_templated_kb(tmp.path()).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    for bad_id in [
        "../escape",
        "sub/../escape",
        "/etc/passwd",
        "sub\\escape",
        "foo/",
        "foo//bar",
        "a/./b",
    ] {
        for dry_run in [true, false] {
            let err = engine
                .execute(Request::Create(CreateRequest {
                    kb: None,
                    entry_type: "component".into(),
                    id: Some(bad_id.into()),
                    title: "Bad Id".into(),
                    summary: None,
                    tags: Vec::new(),
                    fields: BTreeMap::from([("path".into(), json!("src/lib.rs"))]),
                    body: "Must fail closed.".into(),
                    dry_run,
                }))
                .unwrap_err();
            assert_eq!(
                err.code,
                ErrorCode::InvalidArgument,
                "create bad_id={bad_id} dry_run={dry_run}"
            );
        }
    }
    assert!(!tmp.path().join("escape.md").exists());

    let created = engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "component".into(),
            id: Some("orig".into()),
            title: "Original".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("path".into(), json!("src/lib.rs"))]),
            body: "Keep safe.".into(),
            dry_run: false,
        }))
        .unwrap();
    assert!(matches!(created, Outcome::Write(_)));

    for bad_move_id in ["../escape", "sub/../orig", "/etc/passwd", "sub\\orig"] {
        let err = engine
            .execute(Request::Move(MoveRequest {
                kb: None,
                id: bad_move_id.into(),
                new_rel_path: "components/renamed.md".into(),
                expect_hash: None,
                dry_run: false,
                force: true,
            }))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::NotFound, "move bad_id={bad_move_id}");
    }

    for bad_dest in [
        "../escape.md",
        "components/../../escape.md",
        "/tmp/escape.md",
        "components\\escape.md",
        "C:/escape.md",
        "components/./escape.md",
        "components//escape.md",
    ] {
        let err = engine
            .execute(Request::Move(MoveRequest {
                kb: None,
                id: "orig".into(),
                new_rel_path: bad_dest.into(),
                expect_hash: None,
                dry_run: false,
                force: true,
            }))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "move dest={bad_dest}");
    }
    assert!(kb_dir.join("components/orig.md").is_file());
    assert!(!tmp.path().join("escape.md").exists());
}

#[cfg(unix)]
#[test]
fn create_and_move_block_nested_symlink_dir_and_dangling_md_on_dry_run_and_write() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = seed_templated_kb(tmp.path()).unwrap();
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    // Existing nested subdir symlinked outside root_dir
    std::fs::create_dir_all(kb_dir.join("deep")).unwrap();
    std::os::unix::fs::symlink(&outside, kb_dir.join("deep/nested")).unwrap();
    for dry_run in [true, false] {
        let err = engine
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "deep_note".into(),
                id: Some("n-1".into()),
                title: "Nested Symlink".into(),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::new(),
                body: "Must not escape.".into(),
                dry_run,
            }))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "dry_run={dry_run}");
    }
    assert!(!outside.join("folder").exists());

    // Caller-supplied nested '/' ID traversing symlinked subdir + dangling target .md symlink
    std::fs::create_dir_all(kb_dir.join("components")).unwrap();
    std::os::unix::fs::symlink(&outside, kb_dir.join("components/extlink")).unwrap();
    let dangling_target = outside.join("never-created.md");
    std::os::unix::fs::symlink(&dangling_target, kb_dir.join("components/dry-dangle.md")).unwrap();

    for id in ["extlink/pwn", "dry-dangle"] {
        for dry_run in [true, false] {
            let err = engine
                .execute(Request::Create(CreateRequest {
                    kb: None,
                    entry_type: "component".into(),
                    id: Some(id.into()),
                    title: "Symlink Target".into(),
                    summary: None,
                    tags: Vec::new(),
                    fields: BTreeMap::from([("path".into(), json!("src/lib.rs"))]),
                    body: "No write.".into(),
                    dry_run,
                }))
                .unwrap_err();
            assert_eq!(
                err.code,
                ErrorCode::InvalidArgument,
                "id={id} dry_run={dry_run}"
            );
        }
    }
    assert!(!outside.join("pwn.md").exists());
    assert!(!dangling_target.exists());

    // Move into symlinked subdir and dangling target .md symlink also fails closed
    engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "component".into(),
            id: Some("movable".into()),
            title: "Movable".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("path".into(), json!("src/lib.rs"))]),
            body: "Stay inside KB.".into(),
            dry_run: false,
        }))
        .unwrap();
    for bad_dest in ["components/extlink/moved.md", "components/dry-dangle.md"] {
        let err = engine
            .execute(Request::Move(MoveRequest {
                kb: None,
                id: "movable".into(),
                new_rel_path: bad_dest.into(),
                expect_hash: None,
                dry_run: false,
                force: true,
            }))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "bad_dest={bad_dest}");
    }
    assert!(kb_dir.join("components/movable.md").is_file());
    assert!(!outside.join("moved.md").exists());
    assert!(!dangling_target.exists());
}
