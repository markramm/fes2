use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, InitRequest, InitTemplate, Outcome, Principal, QueryRequest, Request,
};
#[cfg(unix)]
use fes2_model::{CreateRequest, ErrorCode, PatchOp, PatchRequest};
#[cfg(unix)]
use serde_json::json;
#[cfg(unix)]
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

struct PublicOnlyAuthorizer;

impl Authorizer for PublicOnlyAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "reader-agent" => kb == "public" && matches!(cap, Capability::Read),
            _ => false,
        }
    }
}

fn seed_two_kb_workspace(root: &Path) -> Result<(), String> {
    let bootstrap = Engine::new(root).with_cache_dir(root.join("cache"));
    for name in ["public", "secret"] {
        bootstrap
            .execute(Request::Init(InitRequest {
                dir: root.join(name),
                name: Some(name.into()),
                template: InitTemplate::Notes,
            }))
            .map_err(|e| e.to_string())?;
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"stage3-sync\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\n",
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[test]
fn sync_and_sync_for_request_filter_by_read_scope_without_leaking_secret_counts() {
    let tmp = TempDir::new().unwrap();
    seed_two_kb_workspace(tmp.path()).unwrap();

    let engine = Engine::new(tmp.path())
        .with_cache_dir(tmp.path().join("cache"))
        .with_authorizer(Arc::new(PublicOnlyAuthorizer));
    let reader = Principal::token("reader-agent");
    let admin = Principal::local("admin");

    // Prime session before adding out-of-band files in `secret` only.
    let mut session = engine.open_session().unwrap();
    std::fs::create_dir_all(tmp.path().join("secret/notes")).unwrap();
    std::fs::write(
        tmp.path().join("secret/notes/s-oob.md"),
        "---\nid: s-oob\ntitle: Secret OOB\ntype: note\n---\nClassified.\n",
    )
    .unwrap();

    // 1. EngineSession::sync_for_request with reader principal must NOT index `secret`.
    let (pre_idx, pre_rem) = session
        .sync_for_request(&reader, &Request::Query(QueryRequest::default()))
        .unwrap();
    assert_eq!((pre_idx, pre_rem), (0, 0));

    // 2. EngineSession::execute_as Request::Sync { kb: None } must only sync `public` and report 0 indexed.
    let Outcome::Sync(sess_sync) = session
        .execute_as(
            &reader,
            Request::Sync {
                kb: None,
                embed: false,
            },
        )
        .unwrap()
    else {
        panic!("expected Sync outcome");
    };
    assert_eq!(sess_sync.kbs_synced, vec!["public"]);
    assert_eq!(sess_sync.files_indexed, 0);

    // 3. Stateless Engine::execute_as Request::Sync { kb: None } must also not index/leak `secret`.
    let Outcome::Sync(eng_sync) = engine
        .execute_as(
            &reader,
            Request::Sync {
                kb: None,
                embed: false,
            },
        )
        .unwrap()
    else {
        panic!("expected Sync outcome");
    };
    assert_eq!(eng_sync.kbs_synced, vec!["public"]);
    assert_eq!(eng_sync.files_indexed, 0);

    // 4. Admin sync now sees and indexes the out-of-band secret file.
    let Outcome::Sync(admin_sync) = session
        .execute_as(
            &admin,
            Request::Sync {
                kb: None,
                embed: false,
            },
        )
        .unwrap()
    else {
        panic!("expected Sync outcome");
    };
    assert_eq!(admin_sync.files_indexed, 1);
    assert!(admin_sync.kbs_synced.contains(&"secret".to_owned()));
}

#[cfg(unix)]
#[test]
fn atomic_write_preserves_existing_permissions_and_patch_blocks_symlink_escape() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("kb".into()),
            template: InitTemplate::Notes,
        }))
        .unwrap();
    engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "note".into(),
            id: Some("perm-1".into()),
            title: "Perm Test".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Initial.".into(),
            dry_run: false,
        }))
        .unwrap();

    let note_path = kb_dir.join("notes/perm-1.md");
    std::fs::set_permissions(&note_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    engine
        .execute(Request::Patch(PatchRequest {
            kb: None,
            id: "perm-1".into(),
            ops: vec![PatchOp::Set {
                field: "summary".into(),
                value: json!("Updated summary"),
            }],
            expect_hash: None,
            reason: None,
            ..Default::default()
        }))
        .unwrap();
    assert_eq!(
        std::fs::symlink_metadata(&note_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600,
        "atomic_write_bytes must preserve existing Unix file mode"
    );

    // Open a warm session so `perm-1` is indexed, then replace `notes/perm-1.md` with a symlink
    // escaping the KB root; `exec_patch` must fail closed via `resolve_contained_md_path` and
    // include the offending relative path in the error message.
    let mut session = engine.open_session().unwrap();
    let outside = tmp.path().join("outside.md");
    std::fs::write(
        &outside,
        "---\nid: perm-1\ntitle: Outside\ntype: note\n---\nExternal.\n",
    )
    .unwrap();
    std::fs::remove_file(&note_path).unwrap();
    std::os::unix::fs::symlink(&outside, &note_path).unwrap();

    let err = session
        .execute(Request::Patch(PatchRequest {
            kb: None,
            id: "perm-1".into(),
            ops: vec![PatchOp::Set {
                field: "summary".into(),
                value: json!("Must fail"),
            }],
            expect_hash: None,
            reason: None,
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    assert!(
        err.message.contains("notes/perm-1.md"),
        "expected offending path in error: {}",
        err.message
    );
    assert!(std::fs::read_to_string(&outside)
        .unwrap()
        .contains("External."));
}
