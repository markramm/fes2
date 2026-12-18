#![allow(clippy::unwrap_used)]

mod common;

use common::TestCache;
use fes2_engine::sha256::sha256_bytes_hex;
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes_raw(
    cache: &TestCache,
    cwd: &Path,
    use_explicit_c: bool,
    extra_env: &[(&str, &str)],
    args: &[&str],
    stdin_payload: Option<&str>,
) -> TestResult<(i32, Value, String, String)> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.env("FES2_CACHE_DIR", cache.path())
        .env("FES2_STATE_DIR", cache.state_path())
        .env("FES2_NO_DAEMON", "1")
        .env("XDG_CONFIG_HOME", cache.state_path())
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_DAEMON_SOCKET")
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_TRUSTED_LIBRARY_FILES");
    if use_explicit_c {
        cmd.arg("-C").arg(cwd);
    } else {
        cmd.current_dir(cwd);
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.arg("--format").arg("json").args(args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_payload.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn()?;
    if let Some(payload) = stdin_payload {
        if let Some(mut sin) = child.stdin.take() {
            sin.write_all(payload.as_bytes())?;
        }
    }
    let out = child.wait_with_output()?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let val = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    Ok((code, val, stdout, stderr))
}

#[test]
fn proviso_archive_root_hint_emits_valid_toml_and_clarifies_kb_yaml_containment() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let kb_dir = tmp.path().join("no-arch-kb");

    let (c0, _, _, e0) = run_fes_raw(
        &cache,
        tmp.path(),
        true,
        &[],
        &["init", kb_dir.to_str().unwrap(), "--template", "research"],
        None,
    )?;
    assert_eq!(c0, 0, "init failed: {e0}");

    let raw_hex = "a".repeat(64);
    let payload = format!(r#"{{"raw_sha256":"{raw_hex}"}}"#);
    let (code, val, _, _) = run_fes_raw(
        &cache,
        &kb_dir,
        true,
        &[],
        &["artifact", "ingest", "--from-proviso", "-"],
        Some(&payload),
    )?;
    assert_ne!(code, 0);
    assert_eq!(val["error"]["code"], "VALIDATION_FAILED");
    let suggestion = val["error"]["suggestion"].as_str().unwrap_or("");
    assert!(
        suggestion.contains("[archives.proviso]")
            && suggestion.contains("path = \"$PROVISO_ARCHIVE\"")
            && suggestion.contains("kind = \"proviso_manifest\"")
            && suggestion.contains("fes library trust")
            && suggestion.contains("kb.yaml"),
        "expected TOML archive hint + trust + kb.yaml containment note, got: {suggestion}"
    );
    assert!(
        !suggestion.contains("archives: { proviso:"),
        "must not emit YAML syntax for .fes2-library.toml: {suggestion}"
    );

    // Declaring an external archive root inside standalone kb.yaml fails with LIBRARY_TRUST_VIOLATION
    // and also suggests TOML syntax for .fes2-library.toml.
    let mut yaml = std::fs::read_to_string(kb_dir.join("kb.yaml"))?;
    yaml.push_str(
        "\narchives:\n  proviso:\n    path: \"$PROVISO_ARCHIVE\"\n    kind: proviso_manifest\n",
    );
    std::fs::write(kb_dir.join("kb.yaml"), yaml)?;
    let (c2, v2, _, _) = run_fes_raw(&cache, &kb_dir, true, &[], &["health"], None)?;
    assert_ne!(c2, 0);
    assert_eq!(v2["error"]["code"], "LIBRARY_TRUST_VIOLATION");
    let s2 = v2["error"]["suggestion"].as_str().unwrap_or("");
    assert!(
        s2.contains("[archives.proviso]") && s2.contains("fes library trust"),
        "got: {s2}"
    );
    Ok(())
}

#[test]
fn non_kb_code_repo_fails_fast_and_schemaless_skips_build_trees() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();

    // 1. Code repository with README/AGENTS/CLAUDE + docs/guide.md + huge/broken build trees.
    let repo = tmp.path().join("code-repo");
    for d in [
        ".git",
        "docs",
        "target/debug",
        "node_modules/pkg",
        ".venv/lib",
        "venv/lib",
        "dist/out",
        "build/out",
        "__pycache__/mod",
        "vendor/lib",
    ] {
        std::fs::create_dir_all(repo.join(d))?;
    }
    std::fs::write(repo.join("Cargo.toml"), "[package]\nname = \"demo\"\n")?;
    std::fs::write(repo.join("README.md"), "# Demo Repo\n")?;
    std::fs::write(repo.join("AGENTS.md"), "# Agent Rules\n")?;
    std::fs::write(repo.join("CLAUDE.md"), "# Claude Rules\n")?;
    std::fs::write(
        repo.join("docs/guide.md"),
        "---\nid: guide\ntitle: Guide\n---\nReal markdown doc.\n",
    )?;
    for broken_dir in [
        "target/debug",
        "node_modules/pkg",
        ".venv/lib",
        "venv/lib",
        "dist/out",
        "build/out",
        "__pycache__/mod",
        "vendor/lib",
    ] {
        std::fs::write(
            repo.join(broken_dir).join("broken.md"),
            "---\n: invalid yaml [\n---\nShould never be walked.\n",
        )?;
    }

    // Without -C: code repository root fails fast with KB_NOT_FOUND instead of auto-opening.
    let (c_lint, v_lint, _, _) = run_fes_raw(&cache, &repo, false, &[], &["lint"], None)?;
    assert_ne!(c_lint, 0);
    assert_eq!(v_lint["error"]["code"], "KB_NOT_FOUND", "got: {v_lint}");

    let (c_which, v_which, _, _) =
        run_fes_raw(&cache, &repo, false, &[], &["library", "which"], None)?;
    assert_ne!(c_which, 0);
    assert_eq!(v_which["error"]["code"], "KB_NOT_FOUND", "got: {v_which}");

    // With explicit -C: schema-less mode opens cleanly and skips all build/dependency trees.
    let (c_exp, v_exp, _, e_exp) = run_fes_raw(&cache, &repo, true, &[], &["lint"], None)?;
    assert_eq!(c_exp, 0, "explicit -C lint failed: {v_exp} {e_exp}");
    assert_eq!(v_exp["error_count"], 0, "got: {v_exp}");

    let (c_q, v_q, _, e_q) = run_fes_raw(&cache, &repo, true, &[], &["query"], None)?;
    assert_eq!(c_q, 0, "query failed: {e_q}");
    let hit_paths: Vec<&str> = v_q["hits"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h["path"].as_str())
        .collect();
    assert!(hit_paths.contains(&"docs/guide.md"), "hits={hit_paths:?}");
    assert!(
        !hit_paths.iter().any(|p| p.contains("broken.md")),
        "build/dependency trees must never be indexed: {hit_paths:?}"
    );

    // 2. Directory containing ONLY repo meta-files (AGENTS.md, CLAUDE.md, README.md, SECURITY.md,
    // CODE_OF_CONDUCT.md) must fail fast with KB_NOT_FOUND even with -C.
    let meta_only = tmp.path().join("meta-only");
    std::fs::create_dir_all(&meta_only)?;
    for f in [
        "README.md",
        "CONTRIBUTING.md",
        "CHANGELOG.md",
        "LICENSE.md",
        "AGENTS.md",
        "CLAUDE.md",
        "SECURITY.md",
        "CODE_OF_CONDUCT.md",
    ] {
        std::fs::write(meta_only.join(f), format!("# {f}\n"))?;
    }
    let (c_meta, v_meta, _, _) = run_fes_raw(&cache, &meta_only, true, &[], &["lint"], None)?;
    assert_ne!(c_meta, 0);
    assert_eq!(v_meta["error"]["code"], "KB_NOT_FOUND", "got: {v_meta}");

    // 3. Genuine plain-notes folder without code-repo markers opens seamlessly without -C.
    let notes = tmp.path().join("plain-vault");
    std::fs::create_dir_all(&notes)?;
    std::fs::write(
        notes.join("note-1.md"),
        "---\nid: note-1\ntitle: Note One\n---\nStandalone note.\n",
    )?;
    let (c_notes, v_notes, _, e_notes) = run_fes_raw(&cache, &notes, false, &[], &["lint"], None)?;
    assert_eq!(c_notes, 0, "plain notes lint failed: {v_notes} {e_notes}");
    assert_eq!(v_notes["error_count"], 0);
    Ok(())
}

struct ProvisoArchiveFixture {
    ws: std::path::PathBuf,
    raw_hex: String,
    text_hex: String,
    ocr_hex: String,
    extra_text_hex: String,
}

fn setup_proviso_text_fixture(
    tmp: &TempDir,
    cache: &TestCache,
) -> TestResult<ProvisoArchiveFixture> {
    let ws = tmp.path().join("ws");
    let kb_dir = ws.join("cases");
    let archive_dir = ws.join("proviso-store");
    std::fs::create_dir_all(&archive_dir)?;

    let (c0, _, _, e0) = run_fes_raw(
        cache,
        tmp.path(),
        true,
        &[],
        &["init", kb_dir.to_str().unwrap(), "--template", "research"],
        None,
    )?;
    assert_eq!(c0, 0, "init failed: {e0}");
    std::fs::write(
        ws.join(".fes2-library.toml"),
        concat!(
            "library = \"cases-lib\"\n",
            "[kbs]\ncases = \"cases\"\n",
            "[archives.proviso]\npath = \"proviso-store\"\nkind = \"proviso_manifest\"\n",
        ),
    )?;

    let raw_bytes = b"%PDF-1.4\nraw-pdf-bytes\n";
    let text_bytes = b"Line 1\nNative PDF verbatim line\n";
    let ocr_bytes = b"Line 1\nOCR scanned line\n";
    let extra_text_bytes = b"Line 1\nExtra text layer line\n";
    let raw_hex = sha256_bytes_hex(raw_bytes);
    let text_hex = sha256_bytes_hex(text_bytes);
    let ocr_hex = sha256_bytes_hex(ocr_bytes);
    let extra_text_hex = sha256_bytes_hex(extra_text_bytes);

    std::fs::write(archive_dir.join("doc.pdf"), raw_bytes)?;
    std::fs::write(archive_dir.join("doc.txt"), text_bytes)?;
    std::fs::write(archive_dir.join("doc-ocr.txt"), ocr_bytes)?;
    std::fs::write(archive_dir.join("doc-extra.txt"), extra_text_bytes)?;
    std::fs::write(
        archive_dir.join("MANIFEST-proviso.txt"),
        format!(
            "#timestamp\tstored_name\tsha256\tbytes\tmethod\turl\n\
             2026-12-18T00:00:00Z\tdoc.pdf\t{raw_hex}\t{}\tpdf#cap=cap-text\thttps://example.gov/doc.pdf\n\
             2026-12-18T00:00:01Z\tdoc.txt\t{text_hex}\t{}\tpdf:text#cap=cap-text\thttps://example.gov/doc.pdf\n\
             2026-12-18T00:00:02Z\tdoc-ocr.txt\t{ocr_hex}\t{}\tpdf:extracted_text\thttps://example.gov/doc.pdf\n\
             2026-12-18T00:00:03Z\tdoc-extra.txt\t{extra_text_hex}\t{}\ttext\thttps://example.gov/doc.pdf\n",
            raw_bytes.len(),
            text_bytes.len(),
            ocr_bytes.len(),
            extra_text_bytes.len()
        ),
    )?;
    Ok(ProvisoArchiveFixture {
        ws,
        raw_hex,
        text_hex,
        ocr_hex,
        extra_text_hex,
    })
}

#[test]
fn proviso_ingest_captures_text_layers_and_preserves_verbatim_text_layer() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let fx = setup_proviso_text_fixture(&tmp, &cache)?;
    let ingest = |payload: &str| {
        run_fes_raw(
            &cache,
            &fx.ws,
            true,
            &[],
            &["artifact", "ingest", "--from-proviso", "-", "-k", "cases"],
            Some(payload),
        )
    };

    // 1. `archived.text.sha256` + `archived.text.verbatim_text_layer: true`
    let p1 = format!(
        r#"{{"raw_sha256":"{}","archived":{{"raw":{{"sha256":"{}"}},"text":{{"sha256":"{}","verbatim_text_layer":true,"extractor":"pypdf"}}}}}}"#,
        fx.raw_hex, fx.raw_hex, fx.text_hex
    );
    let (c1, v1, _, e1) = ingest(&p1)?;
    assert_eq!(c1, 0, "p1 ingest failed: {v1} {e1}");
    assert_eq!(v1["zero_copy"], true);
    assert_eq!(v1["layer_hash"], format!("sha256:{}", fx.text_hex));
    let txt_rec = v1["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_kind"] == "layer")
        .unwrap();
    assert_eq!(txt_rec["layer_kind"], "extracted_text");
    assert_eq!(txt_rec["verbatim_text_layer"], true);

    // 2. `archived.extracted_text` + `layers[].kind == "text"` with `verbatim_text_layer`
    let p2 = format!(
        r#"{{"raw_sha256":"{}","archived":{{"extracted_text":{{"sha256":"{}","verbatim_text_layer":false}}}},"layers":[{{"kind":"text","sha256":"{}","verbatim_text_layer":true}}]}}"#,
        fx.raw_hex, fx.ocr_hex, fx.extra_text_hex
    );
    let (c2, v2, _, e2) = ingest(&p2)?;
    assert_eq!(c2, 0, "p2 ingest failed: {v2} {e2}");
    let recs2 = v2["records"].as_array().unwrap();
    let ocr_rec = recs2
        .iter()
        .find(|r| r["layer_hash"] == format!("sha256:{}", fx.ocr_hex))
        .unwrap();
    assert_eq!(ocr_rec["layer_kind"], "ocr_text");
    assert_eq!(ocr_rec["verbatim_text_layer"], false);
    let extra_rec = recs2
        .iter()
        .find(|r| r["layer_hash"] == format!("sha256:{}", fx.extra_text_hex))
        .unwrap();
    assert_eq!(extra_rec["layer_kind"], "extracted_text");
    assert_eq!(extra_rec["verbatim_text_layer"], true);

    // 3. Manifest `:text#cap=cap-text` triple pickup via capture_id alone.
    let (c3, v3, _, e3) = ingest(r#"{"capture_id":"cap-text","verbatim_text_layer":true}"#)?;
    assert_eq!(c3, 0, "p3 capture_id ingest failed: {v3} {e3}");
    assert_eq!(v3["layer_hash"], format!("sha256:{}", fx.text_hex));

    // 4. Inline `text` + `verbatim_text_layer: true` when not in archive -> local blob + sliceable.
    let p4 = format!(
        r#"{{"raw_sha256":"{}","text":"Header\nInline extracted finding\n","verbatim_text_layer":true,"extractor":"pypdf"}}"#,
        fx.raw_hex
    );
    let (c4, v4, _, e4) = ingest(&p4)?;
    assert_eq!(c4, 0, "p4 inline text ingest failed: {v4} {e4}");
    assert_eq!(v4["zero_copy"], false);
    assert_eq!(v4["created_blobs"], 1);
    let inline_hash = v4["layer_hash"].as_str().unwrap().to_owned();
    let (c_sl, v_sl, _, e_sl) = run_fes_raw(
        &cache,
        &fx.ws,
        true,
        &[],
        &["artifact", "slice", &inline_hash, "line:2", "-k", "cases"],
        None,
    )?;
    assert_eq!(c_sl, 0, "slice inline text failed: {e_sl}");
    assert_eq!(v_sl["content"], "Inline extracted finding");
    assert_eq!(v_sl["verbatim_text_layer"], true);
    Ok(())
}

#[test]
fn cli_query_subday_since_and_timeline_relative_duration() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let kb_dir = tmp.path().join("dates-kb");
    let (c0, _, _, e0) = run_fes_raw(
        &cache,
        tmp.path(),
        true,
        &[],
        &["init", kb_dir.to_str().unwrap(), "--template", "notes"],
        None,
    )?;
    assert_eq!(c0, 0, "init failed: {e0}");

    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let old_path = kb_dir.join("untouched-today.md");
    std::fs::write(
        &old_path,
        format!("---\nid: untouched-today\ntitle: Untouched Today\ntype: note\ndate: \"{today}\"\n---\nOld edit.\n"),
    )?;
    let three_hours_ago = SystemTime::now() - Duration::from_secs(3 * 3600);
    std::fs::File::options()
        .write(true)
        .open(&old_path)?
        .set_modified(three_hours_ago)?;

    std::fs::write(
        kb_dir.join("fresh-today.md"),
        format!("---\nid: fresh-today\ntitle: Fresh Today\ntype: note\ndate: \"{today}\"\n---\nFresh edit.\n"),
    )?;

    let (c1, v1, _, e1) = run_fes_raw(
        &cache,
        &kb_dir,
        true,
        &[],
        &["query", "--since", "15m"],
        None,
    )?;
    assert_eq!(c1, 0, "query --since 15m failed: {e1}");
    let ids1: Vec<&str> = v1["hits"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h["id"].as_str())
        .collect();
    assert_eq!(ids1, vec!["fresh-today"]);

    let (c2, v2, _, e2) = run_fes_raw(
        &cache,
        &kb_dir,
        true,
        &[],
        &["query", "--since", &today],
        None,
    )?;
    assert_eq!(c2, 0, "query --since today failed: {e2}");
    assert_eq!(v2["total"], 2);

    let (c3, v3, _, e3) = run_fes_raw(
        &cache,
        &kb_dir,
        true,
        &[],
        &["timeline", "--since", "7d"],
        None,
    )?;
    assert_eq!(c3, 0, "timeline --since 7d failed: {e3}");
    assert_eq!(v3["total"], 2);
    Ok(())
}

#[test]
fn pure_intree_library_toml_never_requires_trust() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let intree = tmp.path().join("intree-ws");
    let local_kb = intree.join("notes");
    std::fs::create_dir_all(intree.join("store"))?;
    let (ci, _, _, ei) = run_fes_raw(
        &cache,
        tmp.path(),
        true,
        &[],
        &["init", local_kb.to_str().unwrap(), "--template", "notes"],
        None,
    )?;
    assert_eq!(ci, 0, "init intree kb failed: {ei}");
    std::fs::write(
        intree.join(".fes2-library.toml"),
        concat!(
            "library = \"intree\"\n",
            "[kbs]\nnotes = \"notes\"\n",
            "[archives.local]\npath = \"store\"\nkind = \"proviso_manifest\"\n",
        ),
    )?;
    let (ch, vh, _, eh) = run_fes_raw(&cache, &intree, true, &[], &["health"], None)?;
    assert_eq!(
        ch, 0,
        "pure in-tree library must work without trust: {vh} {eh}"
    );
    assert_eq!(vh["library"], "intree");
    Ok(())
}

#[test]
fn library_trust_onboarding_preserves_security_boundary_and_unblocks_library_commands() -> TestResult
{
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let ext_kb = tmp.path().join("external-kb");
    std::fs::create_dir_all(tmp.path().join("external-arch"))?;
    let (ce, _, _, ee) = run_fes_raw(
        &cache,
        tmp.path(),
        true,
        &[],
        &["init", ext_kb.to_str().unwrap(), "--template", "notes"],
        None,
    )?;
    assert_eq!(ce, 0, "init ext kb failed: {ee}");

    let untrusted = tmp.path().join("untrusted-ws");
    std::fs::create_dir_all(&untrusted)?;
    let manifest_path = untrusted.join(".fes2-library.toml");
    std::fs::write(
        &manifest_path,
        concat!(
            "library = \"ext-ws\"\n",
            "[kbs]\next = \"../external-kb\"\n",
            "[archives.ext]\npath = \"../external-arch\"\nkind = \"proviso_manifest\"\n",
        ),
    )?;
    let canon_str = std::fs::canonicalize(&manifest_path)?
        .to_string_lossy()
        .into_owned();

    for cmd in [
        &["health"][..],
        &["query"][..],
        &["lint"][..],
        &["orient"][..],
    ] {
        let (code, val, _, _) = run_fes_raw(&cache, &untrusted, true, &[], cmd, None)?;
        assert_ne!(code, 0, "cmd={cmd:?} must be blocked when untrusted");
        assert_eq!(val["error"]["code"], "LIBRARY_TRUST_VIOLATION");
        let msg = val["error"]["message"].as_str().unwrap_or("");
        let sug = val["error"]["suggestion"].as_str().unwrap_or("");
        assert!(msg.contains("external-kb"), "msg={msg}");
        assert!(
            sug.contains(&format!("fes library trust '{canon_str}'"))
                && sug.contains(&format!("FES2_TRUSTED_LIBRARY_FILES='{canon_str}'")),
            "sug={sug}"
        );
    }

    for lib_cmd in [
        &["library", "which"][..],
        &["library", "list"][..],
        &["library", "diff"][..],
    ] {
        let (c, v, _, e) = run_fes_raw(&cache, &untrusted, true, &[], lib_cmd, None)?;
        assert_eq!(c, 0, "cmd={lib_cmd:?} failed: {v} {e}");
    }

    let (c_env, v_env, _, e_env) = run_fes_raw(
        &cache,
        &untrusted,
        true,
        &[("FES2_TRUSTED_LIBRARY_FILES", &canon_str)],
        &["health"],
        None,
    )?;
    assert_eq!(
        c_env, 0,
        "FES2_TRUSTED_LIBRARY_FILES failed: {v_env} {e_env}"
    );
    assert_eq!(v_env["library"], "ext-ws");

    let (ct, vt, _, et) = run_fes_raw(&cache, &untrusted, true, &[], &["library", "trust"], None)?;
    assert_eq!(ct, 0, "library trust failed: {vt} {et}");
    let (c_ok, _, _, e_ok) = run_fes_raw(&cache, &untrusted, true, &[], &["health"], None)?;
    assert_eq!(c_ok, 0, "health after trust failed: {e_ok}");

    let (cu, vu, _, eu) =
        run_fes_raw(&cache, &untrusted, true, &[], &["library", "untrust"], None)?;
    assert_eq!(cu, 0, "library untrust failed: {vu} {eu}");
    let (c_rev, v_rev, _, _) = run_fes_raw(&cache, &untrusted, true, &[], &["health"], None)?;
    assert_ne!(c_rev, 0);
    assert_eq!(v_rev["error"]["code"], "LIBRARY_TRUST_VIOLATION");
    Ok(())
}
