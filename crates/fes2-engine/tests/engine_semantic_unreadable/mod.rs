use fes2_engine::Engine;
use fes2_index::{HashEmbedder, HashReranker};
use fes2_model::{
    render_init_kb_yaml, CreateRequest, ErrorCode, InitTemplate, MatchVerdict, Outcome,
    QueryRequest, Request, SearchMode,
};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

struct ChmodRestoreGuard {
    paths: Vec<(PathBuf, u32)>,
}

impl ChmodRestoreGuard {
    fn new() -> Self {
        Self { paths: Vec::new() }
    }

    fn lock_dir(&mut self, path: &Path) {
        self.paths.push((path.to_path_buf(), 0o755));
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
}

impl Drop for ChmodRestoreGuard {
    fn drop(&mut self) {
        for (path, mode) in self.paths.iter().rev() {
            if path.exists() {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(*mode));
            }
        }
    }
}

fn seed_unreadable_pair(root: &Path, cache: &Path) -> (Engine, PathBuf, PathBuf) {
    let alpha = root.join("alpha");
    let beta = root.join("beta");
    let beta_notes = beta.join("notes");
    std::fs::create_dir_all(&alpha).unwrap();
    std::fs::create_dir_all(&beta_notes).unwrap();
    std::fs::write(
        alpha.join("kb.yaml"),
        render_init_kb_yaml("alpha", InitTemplate::Notes),
    )
    .unwrap();
    std::fs::write(
        beta.join("kb.yaml"),
        render_init_kb_yaml("beta", InitTemplate::Notes),
    )
    .unwrap();
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"unrd-sem\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )
    .unwrap();

    let eng = Engine::new(root)
        .with_cache_dir(cache)
        .with_embedder(Arc::new(HashEmbedder::default()))
        .with_reranker(Arc::new(HashReranker));
    eng.execute(Request::Create(CreateRequest {
        kb: Some("alpha".into()),
        entry_type: "note".into(),
        id: Some("a-1".into()),
        title: "Municipal conduit bond".into(),
        summary: None,
        tags: vec![],
        fields: BTreeMap::new(),
        body: "Municipal conduit bond disclosure.".into(),
        dry_run: false,
    }))
    .unwrap();
    std::fs::write(
        beta_notes.join("b-1.md"),
        "---\nid: b-1\ntitle: Beta Note\ntype: note\n---\n\nMunicipal conduit beta.\n",
    )
    .unwrap();
    (eng, beta, beta_notes)
}

#[test]
fn unreadable_kb_chmod_000_degrades_gracefully_during_sync_embed() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cache = root.join("cache");
    let (eng, beta, beta_notes) = seed_unreadable_pair(root, &cache);

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&beta_notes);
    let Outcome::Sync(s_sub) = eng
        .execute(Request::Sync {
            kb: None,
            embed: true,
        })
        .unwrap()
    else {
        panic!("expected Sync");
    };
    assert_eq!(s_sub.kbs_synced, vec!["alpha"]);
    assert_eq!(s_sub.entries_embedded, 1);

    drop(guard);
    let mut guard_root = ChmodRestoreGuard::new();
    guard_root.lock_dir(&beta);

    let Outcome::Sync(s_root) = eng
        .execute(Request::Sync {
            kb: None,
            embed: true,
        })
        .unwrap()
    else {
        panic!("expected Sync");
    };
    assert_eq!(s_root.kbs_synced, vec!["alpha"]);
    assert_eq!(s_root.entries_embedded, 0);
    assert_eq!(s_root.chunks_skipped, 1);

    let err_beta = eng
        .execute(Request::Sync {
            kb: Some("beta".into()),
            embed: true,
        })
        .unwrap_err();
    assert_eq!(err_beta.code, ErrorCode::PermissionDenied);

    let Outcome::Query(q) = eng
        .execute(Request::Query(QueryRequest {
            text: Some("municipal conduit bond".into()),
            mode: SearchMode::Hybrid,
            rerank: true,
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(q.total, 1);
    assert_eq!(q.hits[0].entry_ref, "alpha:a-1");
    assert_eq!(q.match_verdict, MatchVerdict::Strong);
    assert_eq!(q.unreadable_kbs.len(), 1);
    assert_eq!(q.unreadable_kbs[0].kb, "beta");
    assert!(q.not_searched.iter().any(|s| s == "beta"));
}
