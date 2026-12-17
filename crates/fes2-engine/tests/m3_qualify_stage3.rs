#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    BrokenLinkClassification, CreateRequest, EntryId, InitRequest, InitTemplate, LintRequest,
    MetaAppendRequest, MetaKind, MigrateRequest, Outcome, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[cfg(unix)]
struct ChmodRestoreGuard {
    paths: Vec<(PathBuf, u32)>,
}

#[cfg(unix)]
impl ChmodRestoreGuard {
    fn new() -> Self {
        Self { paths: Vec::new() }
    }

    fn lock_dir(&mut self, path: &Path) {
        self.paths.push((path.to_path_buf(), 0o755));
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
}

#[cfg(unix)]
impl Drop for ChmodRestoreGuard {
    fn drop(&mut self) {
        for (path, mode) in self.paths.iter().rev() {
            if path.exists() {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(*mode));
            }
        }
    }
}

fn init_two_kb_library(root: &Path, cache_dir: &Path, lib_name: &str) -> Engine {
    for kb in ["alpha", "beta"] {
        let dir = root.join(kb);
        Engine::new(&dir)
            .with_cache_dir(cache_dir)
            .execute(Request::Init(InitRequest {
                dir,
                name: Some(kb.into()),
                template: InitTemplate::Notes,
            }))
            .unwrap();
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        format!("library = \"{lib_name}\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n"),
    )
    .unwrap();
    Engine::new(root).with_cache_dir(cache_dir)
}

#[test]
fn migrate_max_entries_keeps_full_catalog_and_out_preserves_library_name() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let out_dir = tmp.path().join("different-out-name");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    let eng = init_two_kb_library(&root, &cache_dir, "original-lib");

    // In alpha: 01-first links to z-later (which is local in alpha AND also exists in beta).
    // With max_entries = 1, alpha's catalog must still see z-later so [[z-later]] is NOT rewritten to [[beta:z-later]].
    for (kb, id, body) in [
        ("alpha", "01-first", "Local ref [[z-later]] stays bare.\n"),
        ("alpha", "z-later", "Local target beyond max_entries.\n"),
        ("beta", "z-later", "Sibling entry with colliding ID.\n"),
    ] {
        eng.execute(Request::Create(CreateRequest {
            kb: Some(kb.into()),
            entry_type: "note".into(),
            id: Some(id.into()),
            title: id.into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: body.into(),
            dry_run: false,
        }))
        .unwrap();
    }

    let Outcome::Migrate(m) = eng
        .execute(Request::Migrate(MigrateRequest {
            source: root.clone(),
            out: Some(out_dir.clone()),
            in_place: false,
            force: true,
            dry_run: false,
            max_entries: Some(1),
            kb_name: None,
            pin_ids: false,
            normalize_types: false,
            type_map: None,
            qualify_cross_kb_links: true,
            inline: false,
            legacy_v1_move: false,
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };

    assert_eq!(m.links_qualified, 0);
    let copied = std::fs::read_to_string(out_dir.join("alpha/notes/01-first.md")).unwrap();
    assert!(copied.contains("Local ref [[z-later]] stays bare."));
    assert!(!copied.contains("[[beta:z-later]]"));

    let lib_toml = std::fs::read_to_string(out_dir.join(".fes2-library.toml")).unwrap();
    assert!(
        lib_toml.contains("library = \"original-lib\""),
        "expected preserved library name in:\n{lib_toml}"
    );
}

#[test]
fn migrate_qualify_cross_kb_refreshes_verified_v2_meta_hashes_for_default_and_pin_ids() {
    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join("cache");

    for use_pin in [false, true] {
        let root = tmp.path().join(if use_pin { "pin" } else { "std" });
        let out_dir = tmp.path().join(if use_pin { "pin-out" } else { "std-out" });
        std::fs::create_dir_all(&root).unwrap();
        let eng = init_two_kb_library(&root, &cache_dir, "verified-lib");

        eng.execute(Request::Create(CreateRequest {
            kb: Some("beta".into()),
            entry_type: "note".into(),
            id: Some("beta-only".into()),
            title: "Beta Only".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Target note.\n".into(),
            dry_run: false,
        }))
        .unwrap();
        eng.execute(Request::Create(CreateRequest {
            kb: Some("alpha".into()),
            entry_type: "note".into(),
            id: Some("alpha-ver".into()),
            title: "Verified Alpha".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Verified body linking [[beta-only]]. ^p1\n".into(),
            dry_run: false,
        }))
        .unwrap();
        eng.execute(Request::MetaAppend(MetaAppendRequest {
            kb: Some("alpha".into()),
            id: "alpha-ver".into(),
            author: "tester".into(),
            kind: MetaKind::Verification,
            target: "block:p1".into(),
            quote: None,
            source_ref: Some("source:doc".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "checked block".into(),
        }))
        .unwrap();

        let Outcome::Migrate(m) = eng
            .execute(Request::Migrate(MigrateRequest {
                source: root.clone(),
                out: Some(out_dir.clone()),
                in_place: false,
                force: true,
                dry_run: false,
                max_entries: None,
                kb_name: None,
                pin_ids: use_pin,
                normalize_types: false,
                type_map: None,
                qualify_cross_kb_links: true,
                inline: false,
                legacy_v1_move: false,
            }))
            .unwrap()
        else {
            panic!("expected Migrate");
        };
        assert_eq!(m.links_qualified, 1);

        let migrated_eng = Engine::new(&out_dir).with_cache_dir(&cache_dir);
        migrated_eng
            .execute(Request::Sync {
                kb: None,
                embed: false,
            })
            .unwrap();
        let Outcome::Lint(l) = migrated_eng
            .execute(Request::Lint(LintRequest::default()))
            .unwrap()
        else {
            panic!("expected Lint");
        };
        assert!(
            !l.findings.iter().any(|f| f.rule == "stale_verification"),
            "unexpected stale verification for pin_ids={use_pin}: {:?}",
            l.findings
        );
        assert_eq!(l.error_count, 0, "findings: {:?}", l.findings);

        let meta_name = EntryId::parse("alpha-ver").unwrap().encoded_meta_filename();
        assert!(out_dir.join("alpha/.kb/meta").join(meta_name).is_file());
    }
}

#[cfg(unix)]
#[test]
fn migrate_warns_on_unreadable_sibling_and_name_override_avoids_self_qualify() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    let eng = init_two_kb_library(&root, &cache_dir, "warn-lib");

    for (kb, id, body) in [
        ("alpha", "a-1", "Links to [[a-2]] and [[b-only]].\n"),
        ("alpha", "a-2", "Local second.\n"),
        ("beta", "b-only", "Beta note.\n"),
    ] {
        eng.execute(Request::Create(CreateRequest {
            kb: Some(kb.into()),
            entry_type: "note".into(),
            id: Some(id.into()),
            title: id.into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: body.into(),
            dry_run: false,
        }))
        .unwrap();
    }

    // 1. `--name custom-alpha` on alpha must not treat on-disk `alpha` as a distinct sibling KB.
    let custom_out = tmp.path().join("custom-out");
    let Outcome::Migrate(m_custom) = eng
        .execute(Request::Migrate(MigrateRequest {
            source: root.join("alpha"),
            out: Some(custom_out),
            in_place: false,
            force: true,
            dry_run: true,
            max_entries: None,
            kb_name: Some("custom-alpha".into()),
            pin_ids: false,
            normalize_types: false,
            type_map: None,
            qualify_cross_kb_links: true,
            inline: false,
            legacy_v1_move: false,
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(m_custom.links_qualified, 1);
    assert!(m_custom
        .qualified_links
        .iter()
        .all(|d| d.from == "b-only" && d.to == "beta:b-only"));

    // 2. Unreadable sibling emits explicit warning in MigrateOutcome.warnings.
    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));
    let Outcome::Migrate(m_warn) = eng
        .execute(Request::Migrate(MigrateRequest {
            source: root.join("alpha"),
            out: Some(tmp.path().join("warn-out")),
            in_place: false,
            force: true,
            dry_run: true,
            max_entries: None,
            kb_name: None,
            pin_ids: false,
            normalize_types: false,
            type_map: None,
            qualify_cross_kb_links: true,
            inline: false,
            legacy_v1_move: false,
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert!(
        m_warn
            .warnings
            .iter()
            .any(|w| w.contains("unreadable sibling KB") && w.contains("beta")),
        "expected unreadable sibling warning, got: {:?}",
        m_warn.warnings
    );
}

#[test]
fn lint_classifies_md_suffixed_frontmatter_ref_and_ignores_title_collisions() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    let eng = init_two_kb_library(&root, &cache_dir, "md-ref-lib");

    for (id, title) in [
        ("beta-only", "Beta Only"),
        ("b-pref", "Beta Prefixed Target"),
    ] {
        eng.execute(Request::Create(CreateRequest {
            kb: Some("beta".into()),
            entry_type: "note".into(),
            id: Some(id.into()),
            title: title.into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Target body.\n".into(),
            dry_run: false,
        }))
        .unwrap();
    }
    eng.execute(Request::Create(CreateRequest {
        kb: Some("alpha".into()),
        entry_type: "note".into(),
        id: Some("alpha-ref".into()),
        title: "b-pref".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("depends_on".into(), json!(["beta-only.md"])),
            ("supports".into(), json!(["alpha:b-pref"])),
        ]),
        body: "Frontmatter relation test.\n".into(),
        dry_run: false,
    }))
    .unwrap();

    eng.execute(Request::Sync {
        kb: None,
        embed: false,
    })
    .unwrap();
    let Outcome::Lint(l) = eng
        .execute(Request::Lint(LintRequest {
            rules: vec!["broken_link".into()],
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };

    let dep = l
        .findings
        .iter()
        .find(|f| f.message.contains("depends_on"))
        .unwrap();
    assert_eq!(
        dep.classification,
        Some(BrokenLinkClassification::UnqualifiedCrossKb)
    );
    assert_eq!(dep.target_kb.as_deref(), Some("beta"));

    let sup = l
        .findings
        .iter()
        .find(|f| f.message.contains("supports"))
        .unwrap();
    assert_eq!(sup.classification, Some(BrokenLinkClassification::Missing));
}
