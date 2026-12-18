#![allow(clippy::unwrap_used)]

use fes2_engine::{discover_library, Engine};
use fes2_model::{ErrorCode, MigrateRequest, Request};
use std::path::Path;
use tempfile::TempDir;

fn make_migrate_req(source: &Path, out: Option<&Path>, inline: bool, force: bool) -> Request {
    Request::Migrate(MigrateRequest {
        source: source.to_path_buf(),
        out: out.map(Path::to_path_buf),
        in_place: false,
        dry_run: out.is_none(),
        kb_name: None,
        max_entries: None,
        force,
        inline,
    })
}

#[test]
fn cache_path_and_leases_traversal_rejected_in_library_toml_and_kb_yaml() {
    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&cache_dir).unwrap();

    // 1. Malicious .fes2-library.toml `library` values must fail with SchemaMismatch.
    let lib_root = tmp.path().join("lib");
    let kb_a = lib_root.join("alpha");
    std::fs::create_dir_all(&kb_a).unwrap();
    std::fs::write(
        kb_a.join("kb.yaml"),
        "version: 2\nname: alpha\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();
    for bad_lib in ["../../pwn/x", "a\\b", "..", ".", "bad\x07lib", "bad\nlib"] {
        std::fs::write(
            lib_root.join(".fes2-library.toml"),
            format!(
                "library = {}\n\n[kbs.alpha]\npath = \"alpha\"\n",
                serde_json::json!(bad_lib)
            ),
        )
        .unwrap();
        let err = discover_library(&lib_root, Some(&cache_dir)).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch, "bad_lib={bad_lib:?}");
    }
    assert!(!tmp.path().join("pwn").exists());

    // 2. Malicious kb.yaml `name` must fail with SchemaMismatch.
    let solo = tmp.path().join("solo");
    std::fs::create_dir_all(&solo).unwrap();
    std::fs::write(
        solo.join("kb.yaml"),
        "version: 2\nname: \"foo/../../../pwn\"\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();
    let err = Engine::new(&solo)
        .with_cache_dir(&cache_dir)
        .execute(Request::Health)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::SchemaMismatch);
    assert!(!tmp.path().join("pwn").exists());
}

#[test]
fn migrate_and_pin_reject_escaping_library_toml_paths_and_out_symlinks() {
    let tmp = TempDir::new().unwrap();
    let outside = tmp.path().join("pwn");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(
        outside.join("kb.yaml"),
        "version: 2\nname: pwn\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();
    std::fs::write(
        outside.join("secret.md"),
        "---\nid: secret\ntitle: Secret\ntype: note\n---\n\nTop secret.\n",
    )
    .unwrap();

    let src = tmp.path().join("ws").join("src");
    let alpha = src.join("alpha");
    std::fs::create_dir_all(&alpha).unwrap();
    std::fs::write(
        alpha.join("kb.yaml"),
        "version: 2\nname: alpha\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();
    std::fs::write(alpha.join("a.md"), "# Alpha\n\nBody.\n").unwrap();

    let eng = Engine::new(&src).with_cache_dir(tmp.path().join("cache"));
    let abs_outside = outside.to_string_lossy().replace('\\', "/");
    for bad_toml in [
        "library = \"evil\"\n\n[kbs.evil]\npath = \"../../pwn\"\n".to_owned(),
        format!("library = \"evil\"\n\n[kbs.evil]\npath = '{abs_outside}'\n"),
        "library = \"evil\"\n\n[kbs]\nevil = \"../../pwn\"\n".to_owned(),
        "library = \"evil\"\n\n[kbs.evil]\npath = \"/tmp/pwn\"\n".to_owned(),
    ] {
        std::fs::write(src.join(".fes2-library.toml"), &bad_toml).unwrap();
        for inline in [false, true] {
            let out_dir = tmp.path().join(format!("out-{inline}-{}", bad_toml.len()));
            let err = eng
                .execute(make_migrate_req(&src, Some(&out_dir), inline, false))
                .unwrap_err();
            assert_eq!(
                err.code,
                ErrorCode::OutsideKbRoot,
                "inline={inline}, toml={bad_toml}, err={err:?}"
            );
            assert!(!out_dir.exists(), "must fail before creating out_dir");
        }
    }

    #[cfg(unix)]
    {
        // Escaping symlink inside source_root referenced by .fes2-library.toml
        let link_in_src = src.join("sym_kb");
        std::os::unix::fs::symlink(&outside, &link_in_src).unwrap();
        std::fs::write(
            src.join(".fes2-library.toml"),
            "library = \"evil\"\n\n[kbs.sym]\npath = \"sym_kb\"\n",
        )
        .unwrap();
        for inline in [false, true] {
            let out_dir = tmp.path().join(format!("out-src-sym-{inline}"));
            let err = eng
                .execute(make_migrate_req(&src, Some(&out_dir), inline, false))
                .unwrap_err();
            assert_eq!(err.code, ErrorCode::OutsideKbRoot);
        }
        std::fs::remove_file(&link_in_src).unwrap();

        // Pre-existing symlink inside out_root pointing outside out_root
        std::fs::write(
            src.join(".fes2-library.toml"),
            "library = \"clean\"\n\n[kbs.alpha]\npath = \"alpha\"\n",
        )
        .unwrap();
        let victim = tmp.path().join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        for inline in [false, true] {
            let out_dir = tmp.path().join(format!("out-dst-sym-{inline}"));
            std::fs::create_dir_all(&out_dir).unwrap();
            std::os::unix::fs::symlink(&victim, out_dir.join("alpha")).unwrap();
            let err = eng
                .execute(make_migrate_req(&src, Some(&out_dir), inline, true))
                .unwrap_err();
            assert_eq!(err.code, ErrorCode::OutsideKbRoot, "inline={inline}");
            assert!(
                std::fs::read_dir(&victim).unwrap().next().is_none(),
                "victim dir must remain untouched"
            );
        }
    }
}

#[test]
fn migrate_propagates_malformed_meta_jsonl_and_escapes_special_toml_keys_and_paths() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src");
    let out = tmp.path().join("out");
    std::fs::create_dir_all(src.join(".kb").join("meta")).unwrap();
    std::fs::create_dir_all(out.join(".kb").join("meta")).unwrap();
    std::fs::write(
        src.join("kb.yaml"),
        "version: 2\nname: meta_err\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();
    std::fs::write(
        src.join("n1.md"),
        "---\nid: n1\ntitle: Note 1\ntype: note\n---\n\nBody.\n",
    )
    .unwrap();
    std::fs::write(src.join(".kb/meta/n1.jsonl"), "{not-valid-json\n").unwrap();
    std::fs::write(out.join(".kb/meta/n1.jsonl"), "").unwrap();

    // Malformed source meta JSONL during merge must propagate Err instead of silently dropping!
    let eng = Engine::new(&src).with_cache_dir(tmp.path().join("cache"));
    let err = eng
        .execute(make_migrate_req(&src, Some(&out), false, true))
        .unwrap_err();
    assert!(
        err.message.contains("failed parsing source meta ledger"),
        "unexpected error: {err:?}"
    );

    // Malformed destination meta JSONL during merge must also propagate Err!
    std::fs::write(src.join(".kb/meta/n1.jsonl"), "").unwrap();
    std::fs::write(out.join(".kb/meta/n1.jsonl"), "{broken-dest\n").unwrap();
    let err2 = eng
        .execute(make_migrate_req(&src, Some(&out), false, true))
        .unwrap_err();
    assert!(
        err2.message
            .contains("failed parsing destination meta ledger"),
        "unexpected error: {err2:?}"
    );

    // Special-char TOML keys and paths must round-trip as valid TOML!
    let multi_src = tmp.path().join("multi-src");
    let multi_out = tmp.path().join("multi-out");
    #[cfg(unix)]
    let (kb1_rel, kb1_toml) = ("sub/dir \"quoted\"", "sub/dir \\\"quoted\\\"");
    #[cfg(not(unix))]
    let (kb1_rel, kb1_toml) = ("sub/dir 'quoted'", "sub/dir 'quoted'");
    let kb2_rel = "second kb";
    std::fs::create_dir_all(multi_src.join(kb1_rel)).unwrap();
    std::fs::create_dir_all(multi_src.join(kb2_rel)).unwrap();
    for (dir, name) in [(kb1_rel, "my.kb"), (kb2_rel, "second kb")] {
        std::fs::write(
            multi_src.join(dir).join("kb.yaml"),
            format!("version: 2\nname: \"{name}\"\ntypes:\n  note:\n    fields: {{}}\n"),
        )
        .unwrap();
        std::fs::write(
            multi_src.join(dir).join("item.md"),
            "---\nid: item-1\ntitle: Item\ntype: note\n---\n\nBody.\n",
        )
        .unwrap();
    }
    std::fs::write(
        multi_src.join(".fes2-library.toml"),
        format!(
            "library = \"my \\\"lib\\\"\"\n\n[kbs.\"my.kb\"]\npath = \"{kb1_toml}\"\n\n[kbs.\"second kb\"]\npath = \"second kb\"\n"
        ),
    )
    .unwrap();
    Engine::new(&multi_src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(make_migrate_req(&multi_src, Some(&multi_out), false, false))
        .unwrap();
    let emitted = std::fs::read_to_string(multi_out.join(".fes2-library.toml")).unwrap();
    let parsed: toml::Value = toml::from_str(&emitted)
        .unwrap_or_else(|e| panic!("invalid emitted TOML ({e}):\n{emitted}"));
    assert_eq!(
        parsed.get("library").and_then(toml::Value::as_str),
        Some("my \"lib\"")
    );
    let kbs_tbl = parsed.get("kbs").and_then(toml::Value::as_table).unwrap();
    assert_eq!(
        kbs_tbl
            .get("my.kb")
            .and_then(|v| v.get("path"))
            .and_then(toml::Value::as_str),
        Some(kb1_rel)
    );
    assert_eq!(
        kbs_tbl
            .get("second kb")
            .and_then(|v| v.get("path"))
            .and_then(toml::Value::as_str),
        Some(kb2_rel)
    );
}
