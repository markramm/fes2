#![allow(clippy::unwrap_used)]

mod common;

use common::TestCache;
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes(cache: &TestCache, cwd: &Path, args: &[&str]) -> TestResult<(i32, Value, String)> {
    let out = cache
        .fes_command(env!("CARGO_BIN_EXE_fes"), cwd)
        .env("XDG_CONFIG_HOME", cache.state_path())
        .arg("--format")
        .arg("json")
        .args(args)
        .output()?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let val = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    Ok((code, val, stderr))
}

fn init_git_repo(dir: &Path) -> TestResult {
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Test User"][..],
        &["config", "user.email", "test@example.com"][..],
        &["add", "."][..],
        &["commit", "-q", "-m", "initial"][..],
    ] {
        let status = Command::new("git").current_dir(dir).args(args).status()?;
        assert!(status.success(), "git {args:?} failed in {}", dir.display());
    }
    Ok(())
}

fn git_status_porcelain(dir: &Path) -> TestResult<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["status", "--porcelain"])
        .output()?;
    assert!(out.status.success());
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn seed_format1_workspace(ws: &Path) -> TestResult {
    let kb_a = ws.join("alpha");
    let kb_b = ws.join("beta");
    std::fs::create_dir_all(kb_a.join("notes"))?;
    std::fs::create_dir_all(kb_b.join("notes"))?;
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"f1-lib\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )?;
    std::fs::write(
        kb_a.join("kb.yaml"),
        concat!(
            "schema_version: 2\n",
            "name: alpha\n",
            "description: Format-1 alpha KB\n",
            "extensions: [software-kb]\n",
            "templates:\n",
            "  note: _templates/note.md\n",
            "types:\n",
            "  note:\n",
            "    fields:\n",
            "      done: { type: checkbox }\n",
            "      created_at: { type: datetime }\n",
            "      owner: { type: object-ref }\n",
            "      labels: { type: multi-select, options: [research, ops, draft] }\n",
            "      alias_label: { type: string }\n",
            "      keywords: { type: tags }\n",
            "      widget: { type: custom_widget }\n",
        ),
    )?;
    std::fs::write(
        kb_b.join("kb.yaml"),
        "schema_version: 99\nname: beta\ntypes:\n  note:\n    fields: {}\n",
    )?;
    std::fs::write(
        kb_a.join("notes/source-a.md"),
        concat!(
            "---\n",
            "id: source-a\n",
            "title: Source Alpha\n",
            "type: note\n",
            "done: true\n",
            "created_at: \"2026-04-12T10:00:00Z\"\n",
            "owner: target-a\n",
            "labels: [research, ops]\n",
            "alias_label: primary\n",
            "keywords: [alpha, f1]\n",
            "widget: hello\n",
            "links:\n",
            "  - target: target-a\n",
            "    relation: supports\n",
            "    note: local support link\n",
            "  - target: remote-b\n",
            "    kb: beta\n",
            "    relation: depends_on\n",
            "  - target: target-a.md\n",
            "---\n\n# Source Alpha\n\nFormat-1 body content.\n",
        ),
    )?;
    std::fs::write(
        kb_a.join("notes/target-a.md"),
        "---\nid: target-a\ntitle: Target Alpha\ntype: note\n---\n\n# Target Alpha\n\nTarget body.\n",
    )?;
    std::fs::write(
        kb_b.join("notes/remote-b.md"),
        "---\nid: remote-b\ntitle: Remote Beta\ntype: note\n---\n\n# Remote Beta\n\nRemote body.\n",
    )?;
    init_git_repo(ws)
}

fn assert_format1_links_neighbors(cache: &TestCache, ws: &Path) -> TestResult {
    let (nc, n_val, ne) = run_fes(
        cache,
        ws,
        &["neighbors", "alpha:source-a", "--direction", "out"],
    )?;
    assert_eq!(nc, 0, "neighbors out failed: {ne}");
    let out_edges = n_val["edges"].as_array().unwrap();
    for (rel, kb, id) in [
        ("supports", "alpha", "target-a"),
        ("related", "alpha", "target-a"),
        ("depends_on", "beta", "remote-b"),
    ] {
        assert!(
            out_edges.iter().any(|e| e["relation"] == rel
                && e["kb"] == kb
                && e["id"] == id
                && e["resolved"] == true),
            "missing outgoing {rel} -> {kb}:{id}: {out_edges:?}"
        );
    }

    for target in ["alpha:target-a", "beta:remote-b"] {
        let (bc, b_val, be) = run_fes(cache, ws, &["neighbors", target, "--direction", "in"])?;
        assert_eq!(bc, 0, "backlinks {target} failed: {be}");
        assert!(
            b_val["edges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["direction"] == "incoming"
                    && e["kb"] == "alpha"
                    && e["id"] == "source-a"),
            "missing backlink on {target}: {b_val}"
        );
    }
    Ok(())
}

#[test]
fn format1_kb_opens_in_place_git_clean_with_native_links_and_f1_field_types() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let ws = tmp.path().join("ws");
    seed_format1_workspace(&ws)?;

    let (sc, s_val, se) = run_fes(&cache, &ws, &["sync"])?;
    assert_eq!(sc, 0, "sync failed: {se}");
    assert_eq!(s_val["files_indexed"], 3);

    let (qc, q_val, qe) = run_fes(&cache, &ws, &["query", "Format-1 body"])?;
    assert_eq!(qc, 0, "query failed: {qe}");
    assert_eq!(q_val["total"], 1);
    assert_eq!(q_val["hits"][0]["id"], "source-a");

    let (gc, g_val, ge) = run_fes(&cache, &ws, &["get", "alpha:source-a"])?;
    assert_eq!(gc, 0, "get failed: {ge}");
    assert_eq!(g_val["fields"]["done"], true);
    assert_eq!(
        g_val["fields"]["labels"],
        serde_json::json!(["research", "ops"])
    );

    assert_format1_links_neighbors(&cache, &ws)?;

    let (lc, l_val, le) = run_fes(&cache, &ws, &["lint"])?;
    assert_eq!(lc, 0, "lint failed: {le}");
    assert_eq!(l_val["error_count"], 0, "unexpected lint errors: {l_val}");
    let findings = l_val["findings"].as_array().unwrap();
    assert_eq!(
        findings
            .iter()
            .filter(|f| f["rule"] == "unknown_field_type")
            .count(),
        1
    );
    assert_eq!(
        findings
            .iter()
            .filter(|f| f["rule"] == "unknown_schema_key")
            .count(),
        1
    );
    assert_eq!(git_status_porcelain(&ws)?, "");

    let (bad_ms, _, _) = run_fes(
        &cache,
        &ws,
        &[
            "create",
            "-k",
            "alpha",
            "-t",
            "note",
            "--id",
            "bad-ms",
            "--title",
            "Bad Multi Select",
            "-f",
            "labels=bogus_opt",
        ],
    )?;
    assert_eq!(
        bad_ms, 1,
        "invalid multi-select option must fail validation"
    );
    Ok(())
}

#[test]
fn schemaless_kb_opens_in_place_git_clean_and_supports_full_ops() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let kb_dir = tmp.path().join("plain-notes");
    std::fs::create_dir_all(kb_dir.join("sub"))?;
    std::fs::write(
        kb_dir.join("alpha.md"),
        concat!(
            "---\n",
            "id: alpha\n",
            "title: Alpha Schemaless\n",
            "custom_tag: experimental\n",
            "links:\n",
            "  - target: sub/beta\n",
            "    relation: supports\n",
            "---\n\n# Alpha Schemaless\n\nSchemaless body text.\n",
        ),
    )?;
    std::fs::write(
        kb_dir.join("sub/beta.md"),
        "# Beta Heading Only\n\nPlain Markdown without frontmatter.\n",
    )?;
    init_git_repo(&kb_dir)?;

    let (sc, s_val, se) = run_fes(&cache, &kb_dir, &["sync"])?;
    assert_eq!(sc, 0, "sync failed: {se}");
    assert_eq!(s_val["files_indexed"], 2);

    let (qc, q_val, qe) = run_fes(&cache, &kb_dir, &["query", "Schemaless body"])?;
    assert_eq!(qc, 0, "query failed: {qe}");
    assert_eq!(q_val["total"], 1);
    assert_eq!(q_val["hits"][0]["id"], "alpha");

    let (gc, g_val, ge) = run_fes(&cache, &kb_dir, &["get", "sub/beta"])?;
    assert_eq!(gc, 0, "get sub/beta failed: {ge}");
    assert_eq!(g_val["entry_type"], "note");

    let (nc, n_val, ne) = run_fes(
        &cache,
        &kb_dir,
        &["neighbors", "sub/beta", "--direction", "in"],
    )?;
    assert_eq!(nc, 0, "neighbors failed: {ne}");
    assert!(
        n_val["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == "alpha" && e["direction"] == "incoming"),
        "expected backlink from alpha to beta: {n_val}"
    );

    let (lc, l_val, le) = run_fes(&cache, &kb_dir, &["lint"])?;
    assert_eq!(lc, 0, "lint failed: {le}");
    assert_eq!(l_val["error_count"], 0, "schemaless lint errors: {l_val}");

    assert_eq!(
        git_status_porcelain(&kb_dir)?,
        "",
        "opening and querying schemaless KB must leave git status clean"
    );

    // Create + patch also work cleanly on a schema-less KB
    let (cc, c_val, ce) = run_fes(
        &cache,
        &kb_dir,
        &[
            "create",
            "-t",
            "memo",
            "--id",
            "gamma",
            "--title",
            "Gamma Memo",
            "-f",
            "extra_key=hello",
        ],
    )?;
    assert_eq!(cc, 0, "create on schemaless KB failed: {ce}");
    assert_eq!(c_val["id"], "gamma");

    let (pc, p_val, pe) = run_fes(
        &cache,
        &kb_dir,
        &["patch", "gamma", "--set", "another_key=world"],
    )?;
    assert_eq!(pc, 0, "patch on schemaless KB failed: {pe}");
    assert_eq!(p_val["changed"], true);

    // Empty directory with no kb.yaml and no .md files is still refused
    let empty_dir = tmp.path().join("empty-dir");
    std::fs::create_dir_all(&empty_dir)?;
    let (ec, e_val, _) = run_fes(&cache, &empty_dir, &["health"])?;
    assert_eq!(ec, 1);
    assert_eq!(e_val["error"]["code"], "KB_NOT_FOUND");
    Ok(())
}

#[test]
fn unknown_meta_format_version_degrades_gracefully_and_deleting_dot_kb_still_reads() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let kb_dir = tmp.path().join("future-meta");
    std::fs::create_dir_all(kb_dir.join(".kb/meta"))?;
    std::fs::write(
        kb_dir.join("kb.yaml"),
        "version: 1\nmeta_format_version: 99\nname: future-meta\ntypes:\n  note:\n    fields: {}\n",
    )?;
    std::fs::write(
        kb_dir.join("e1.md"),
        "---\nid: e1\ntitle: Readable Entry\ntype: note\n---\n\n# Readable Entry\n\nBody intact.\n",
    )?;
    // Unparseable future meta ledger format must be skipped without failing sync/get/lint
    let future_meta_line = "{\"future_schema\":99,\"not_v1\":true}\n";
    std::fs::write(kb_dir.join(".kb/meta/e1.jsonl"), future_meta_line)?;

    let (sc, s_val, se) = run_fes(&cache, &kb_dir, &["sync"])?;
    assert_eq!(
        sc, 0,
        "sync must succeed on unknown meta_format_version: {se}"
    );
    assert_eq!(s_val["files_indexed"], 1);
    assert!(
        s_val["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("meta_format_version: 99")),
        "expected meta_format_version warning in sync: {s_val}"
    );

    let (gc, g_val, ge) = run_fes(&cache, &kb_dir, &["get", "e1"])?;
    assert_eq!(gc, 0, "get must succeed: {ge}");
    assert!(g_val["body"]
        .as_str()
        .unwrap_or("")
        .contains("Body intact."));
    assert!(g_val.get("meta_tail").is_none());
    assert!(
        g_val["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("meta_format_version: 99")),
        "expected meta_format_version warning in get: {g_val}"
    );

    let (lc, l_val, le) = run_fes(&cache, &kb_dir, &["lint"])?;
    assert_eq!(lc, 0, "lint must succeed: {le}");
    assert_eq!(l_val["error_count"], 0, "unexpected lint errors: {l_val}");
    assert!(
        l_val["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["rule"] == "unsupported_meta_format" && f["severity"] == "warning"),
        "expected unsupported_meta_format warning: {l_val}"
    );

    // Attempting to append to .kb/meta/ refuses cleanly without modifying .kb/meta/e1.jsonl
    let (mc, m_val, _) = run_fes(
        &cache,
        &kb_dir,
        &["meta", "log", "e1", "--kind", "comment", "--note", "nope"],
    )?;
    assert_eq!(
        mc, 1,
        "meta write must be refused on unsupported meta_format_version"
    );
    assert_eq!(m_val["error"]["code"], "SCHEMA_MISMATCH");
    assert_eq!(
        std::fs::read_to_string(kb_dir.join(".kb/meta/e1.jsonl"))?,
        future_meta_line
    );

    // Deleting `.kb/` completely never prevents reading entries
    std::fs::remove_dir_all(kb_dir.join(".kb"))?;
    let (gc2, g_val2, ge2) = run_fes(&cache, &kb_dir, &["get", "e1"])?;
    assert_eq!(gc2, 0, "get after deleting .kb/ failed: {ge2}");
    assert!(g_val2["body"]
        .as_str()
        .unwrap_or("")
        .contains("Body intact."));

    // Unsupported version: 0 and version: 99 are refused with SCHEMA_MISMATCH without modifying disk
    for bad_ver in [0u32, 99u32] {
        let bad_dir = tmp.path().join(format!("bad-v{bad_ver}"));
        std::fs::create_dir_all(&bad_dir)?;
        let raw_yaml =
            format!("version: {bad_ver}\nname: bad\ntypes:\n  note:\n    fields: {{}}\n");
        std::fs::write(bad_dir.join("kb.yaml"), &raw_yaml)?;
        let (fc, f_val, _) = run_fes(&cache, &bad_dir, &["health"])?;
        assert_eq!(fc, 1);
        assert_eq!(f_val["error"]["code"], "SCHEMA_MISMATCH");
        let msg = f_val["error"]["message"].as_str().unwrap_or("");
        assert!(
            msg.contains(&bad_ver.to_string()) && msg.contains("1..=2"),
            "msg={msg}"
        );
        assert_eq!(std::fs::read_to_string(bad_dir.join("kb.yaml"))?, raw_yaml);
    }
    Ok(())
}
