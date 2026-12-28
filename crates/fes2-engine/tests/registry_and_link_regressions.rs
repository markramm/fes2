#![allow(clippy::unwrap_used)]

use fes2_engine::{
    add_registered_kb, list_registered_kbs, list_registered_libraries, untrust_library_file, Engine,
};
use fes2_model::{
    CreateRequest, ErrorCode, InitRequest, InitTemplate, Outcome, PatchOp, PatchRequest, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::MutexGuard;
use tempfile::TempDir;

struct ScopedFes2Config<'a> {
    _guard: MutexGuard<'a, ()>,
    prev: Option<std::ffi::OsString>,
}

impl<'a> ScopedFes2Config<'a> {
    fn set(path: &Path) -> Self {
        let guard = crate::env_lock();
        let prev = std::env::var_os("FES2_CONFIG");
        std::env::set_var("FES2_CONFIG", path);
        Self {
            _guard: guard,
            prev,
        }
    }
}

impl Drop for ScopedFes2Config<'_> {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var("FES2_CONFIG", v),
            None => std::env::remove_var("FES2_CONFIG"),
        }
    }
}

fn init_kb(dir: &Path, cache: &Path, name: &str, template: InitTemplate) {
    Engine::new(dir)
        .with_cache_dir(cache)
        .execute(Request::Init(InitRequest {
            dir: dir.to_path_buf(),
            name: Some(name.to_owned()),
            template,
        }))
        .unwrap();
}

#[test]
fn inline_table_libraries_container_adds_new_library_without_panicking() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let kb_a = tmp.path().join("kb-a");
    let kb_b = tmp.path().join("kb-b");
    init_kb(&kb_a, &cache, "alpha", InitTemplate::Notes);
    init_kb(&kb_b, &cache, "beta", InitTemplate::Notes);

    let cfg_path = tmp.path().join("config.toml");
    let _env = ScopedFes2Config::set(&cfg_path);

    // Case 1: empty inline table `libraries = {}`
    std::fs::write(&cfg_path, "# keep\nlibraries = {}\n").unwrap();
    let added1 = add_registered_kb(tmp.path(), "alpha", &kb_a, Some("work")).unwrap();
    assert_eq!(added1.action, "added");
    assert_eq!(added1.library, "work");
    let listed1 = list_registered_kbs(Some("work")).unwrap();
    assert_eq!(listed1.kbs.len(), 1);
    assert!(std::fs::read_to_string(&cfg_path)
        .unwrap()
        .contains("# keep"));

    // Case 2: populated inline table `libraries = { existing = { a = '...' } }`
    std::fs::write(
        &cfg_path,
        format!(
            "# keep2\nlibraries = {{ existing = {{ a = '{}' }} }}\n",
            kb_a.display()
        ),
    )
    .unwrap();
    let added2 = add_registered_kb(tmp.path(), "beta", &kb_b, Some("other")).unwrap();
    assert_eq!(added2.action, "added");
    let all = list_registered_libraries(tmp.path()).unwrap();
    assert_eq!(all.libraries.len(), 2);
    assert!(std::fs::read_to_string(&cfg_path)
        .unwrap()
        .contains("# keep2"));
}

#[test]
fn untrust_matches_deleted_manifest_stored_with_relative_dot_and_symlinked_paths() {
    let tmp = TempDir::new().unwrap();
    let cfg_dir = tmp.path().join("cfg");
    let ws_dir = tmp.path().join("ws");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::create_dir_all(&ws_dir).unwrap();

    let manifest = ws_dir.join(".fes2-library.toml");
    let cfg_path = cfg_dir.join("config.toml");

    // Store a relative `../ws/./.fes2-library.toml` entry and ensure untrust matches even when
    // the manifest file AND its parent directory no longer exist on disk.
    std::fs::write(
        &cfg_path,
        "# header\ntrusted_library_files = [\"../ws/./.fes2-library.toml\"]\n",
    )
    .unwrap();
    let _env = ScopedFes2Config::set(&cfg_path);

    let out = untrust_library_file(tmp.path(), Some(&manifest)).unwrap();
    assert_eq!(out.removed_count, 1);
    assert!(list_registered_libraries(tmp.path())
        .unwrap()
        .trusted_library_files
        .is_empty());

    // Also verify deletion of parent directory + non-canonical `/tmp/...` style input
    let deleted_dir = tmp.path().join("gone-ws");
    let deleted_manifest = deleted_dir.join(".fes2-library.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "trusted_library_files = ['{}']\n",
            deleted_manifest.display()
        ),
    )
    .unwrap();
    let out2 = untrust_library_file(tmp.path(), Some(&deleted_manifest)).unwrap();
    assert_eq!(out2.removed_count, 1);
}

#[test]
fn link_validation_skips_non_link_fields_on_mixed_patch() {
    let _env = crate::env_lock();
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let kb_dir = tmp.path().join("sw");
    init_kb(&kb_dir, &cache, "sw", InitTemplate::Software);
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache);

    for (etype, id, fields) in [
        ("adr", "adr-0001", BTreeMap::new()),
        (
            "validation",
            "val-1",
            BTreeMap::from([
                ("category".into(), json!("style")),
                ("check_command".into(), json!("cargo fmt --check")),
                ("pass_criteria".into(), json!("exit 0")),
            ]),
        ),
    ] {
        eng.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: etype.into(),
            id: Some(id.into()),
            title: id.into(),
            summary: None,
            tags: Vec::new(),
            fields,
            body: "Body.\n".into(),
            dry_run: false,
        }))
        .unwrap();
    }

    // Mixed PatchRequest with `validate_link_targets: true` touching non-link fields (`category`,
    // `tags`) AND valid `validates` ref_list must succeed without treating `security`/`arch` as IDs.
    let Outcome::Write(w) = eng
        .execute(Request::Patch(PatchRequest {
            id: "val-1".into(),
            ops: vec![
                PatchOp::Set {
                    field: "category".into(),
                    value: json!("security"),
                },
                PatchOp::Append {
                    field: "tags".into(),
                    value: json!("arch"),
                },
                PatchOp::Append {
                    field: "validates".into(),
                    value: json!("adr-0001"),
                },
            ],
            validate_link_targets: true,
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Write");
    };
    assert!(w.changed);
}

#[test]
fn link_validation_validates_format1_links_objects() {
    let _env = crate::env_lock();
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let f1_dir = tmp.path().join("f1-kb");
    std::fs::create_dir_all(&f1_dir).unwrap();
    std::fs::write(
        f1_dir.join("kb.yaml"),
        "version: 1\nname: f1\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();
    let f1_eng = Engine::new(&f1_dir).with_cache_dir(&cache);
    for id in ["n-src", "n-dst"] {
        f1_eng
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "note".into(),
                id: Some(id.into()),
                title: id.into(),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::new(),
                body: "Body.\n".into(),
                dry_run: false,
            }))
            .unwrap();
    }

    let err = f1_eng
        .execute(Request::Patch(PatchRequest {
            id: "n-src".into(),
            ops: vec![PatchOp::Set {
                field: "links".into(),
                value: json!([{ "target": "no-such-node", "relation": "related" }]),
            }],
            validate_link_targets: true,
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);

    let ok = f1_eng
        .execute(Request::Patch(PatchRequest {
            id: "n-src".into(),
            ops: vec![PatchOp::Set {
                field: "links".into(),
                value: json!([{ "target": "n-dst", "relation": "related" }]),
            }],
            validate_link_targets: true,
            ..Default::default()
        }))
        .unwrap();
    assert!(matches!(ok, Outcome::Write(w) if w.changed));
}
