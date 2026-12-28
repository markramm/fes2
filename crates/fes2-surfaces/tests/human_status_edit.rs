#![allow(clippy::unwrap_used)]

use crate::common;

use common::Fes;
use fes2_surfaces::cli_status::collect_status_report_with_cache;
use serde_json::Value;
use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

fn fes_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fes")
}

fn fes2_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fes2")
}

fn run_bin(
    bin: &str,
    cwd: &Path,
    cache_dir: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> TestResult<(i32, String, String)> {
    Ok(Fes::bin(bin)
        .cache(cache_dir)
        .env("FES2_ACTOR", "human-tester")
        .envs(extra_env)
        .args([OsStr::new("-C"), cwd.as_os_str()])
        .args(args)
        .text())
}

fn seed_software_kb(tmp: &Path) -> TestResult<(PathBuf, PathBuf)> {
    let kb_dir = tmp.join("eng");
    let cache_dir = tmp.join("cache");
    let (c1, _, e1) = run_bin(
        fes_bin(),
        tmp,
        &cache_dir,
        &[
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            "eng",
            "--template",
            "software",
        ],
        &[],
    )?;
    assert_eq!(c1, 0, "init failed: {e1}");

    let (c2, _, e2) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            "task-1",
            "--title",
            "Implement daily status",
            "--tag",
            "cli",
            "--tag",
            "human-ux",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
            "-b",
            "Core verified claim paragraph. ^b1\n",
        ],
        &[],
    )?;
    assert_eq!(c2, 0, "create task-1 failed: {e2}");

    let (c3, _, e3) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "note",
            "--id",
            "note-alpha",
            "--title",
            "Alpha Architecture Note",
            "--tag",
            "architecture",
            "-b",
            "Notes on architecture.\n",
        ],
        &[],
    )?;
    assert_eq!(c3, 0, "create note-alpha failed: {e3}");
    Ok((kb_dir, cache_dir))
}

fn seed_git_lease_and_stale_state(kb_dir: &Path, cache_dir: &Path) -> TestResult {
    assert!(Command::new("git")
        .arg("-C")
        .arg(kb_dir)
        .arg("init")
        .output()?
        .status
        .success());
    assert!(Command::new("git")
        .arg("-C")
        .arg(kb_dir)
        .args(["remote", "add", "origin", "https://example.invalid/eng.git"])
        .output()?
        .status
        .success());
    let (cc, _, ce) = run_bin(
        fes_bin(),
        kb_dir,
        cache_dir,
        &[
            "queue", "claim", "task-1", "--worker", "alice", "--ttl", "1800",
        ],
        &[],
    )?;
    assert_eq!(cc, 0, "claim failed: {ce}");
    let (vc, _, ve) = run_bin(
        fes_bin(),
        kb_dir,
        cache_dir,
        &[
            "meta",
            "verify",
            "task-1",
            "--target",
            "^b1",
            "--source",
            "spec-v1",
            "--note",
            "Verified initial claim",
        ],
        &[],
    )?;
    assert_eq!(vc, 0, "verify failed: {ve}");
    let (pc, _, pe) = run_bin(
        fes_bin(),
        kb_dir,
        cache_dir,
        &[
            "patch",
            "task-1",
            "--replace-block",
            "^b1",
            "--content",
            "Updated claim paragraph.",
        ],
        &[],
    )?;
    assert_eq!(pc, 0, "patch failed: {pe}");
    Ok(())
}

#[test]
fn fes_status_overview_formats_git_remote_warning_and_warm_speed() -> TestResult {
    let tmp = TempDir::new()?;
    let (kb_dir, cache_dir) = seed_software_kb(tmp.path())?;
    seed_git_lease_and_stale_state(&kb_dir, &cache_dir)?;

    let (jc, jout, jerr) = run_bin(fes_bin(), &kb_dir, &cache_dir, &["status"], &[])?;
    assert_eq!(jc, 0, "status json stderr={jerr}");
    let v: Value = serde_json::from_str(&jout)?;
    assert_eq!(v["library"], "local-eng");
    assert_eq!(v["total_entries"], 2);
    assert_eq!(v["stale_count"], 1);
    assert_eq!(v["has_git_remote"], true);
    assert!(v["ephemeral_lease_warning"]
        .as_str()
        .is_some_and(|s| s.contains("local SQLite cache")));
    assert_eq!(v["active_leases"].as_array().map(Vec::len), Some(1));
    assert!(v["hints"]
        .as_array()
        .unwrap()
        .iter()
        .any(|h| h.as_str() == Some("fes query --epistemic stale")));

    let (tc, tout, terr) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &["--format", "text", "status"],
        &[("NO_COLOR", "1")],
    )?;
    assert_eq!(tc, 0, "status text stderr={terr}");
    assert!(!tout.contains('\x1b'), "NO_COLOR=1 leaked ANSI:\n{tout}");
    assert!(tout.contains("Library: local-eng"), "{tout}");
    assert!(tout.contains("Leases:  1 active"), "{tout}");
    assert!(tout.contains("local cache only"), "{tout}");
    assert!(tout.contains("expires in "), "{tout}");
    assert!(tout.contains("1 stale"), "{tout}");
    assert!(tout.contains("Lint:"), "{tout}");
    assert!(tout.contains("fes query --epistemic stale"), "{tout}");
    assert!(tout.lines().count() <= 12, "status too verbose:\n{tout}");

    let (t2c, t2out, _) = run_bin(
        fes2_bin(),
        &kb_dir,
        &cache_dir,
        &["--format", "text", "status"],
        &[],
    )?;
    assert_eq!(t2c, 0);
    assert!(t2out.contains("fes2 query --epistemic stale"), "{t2out}");

    for fmt in ["yaml", "markdown", "ids"] {
        let (fc, fout, ferr) = run_bin(
            fes_bin(),
            &kb_dir,
            &cache_dir,
            &["--format", fmt, "status"],
            &[],
        )?;
        assert_eq!(fc, 0, "status --format {fmt} stderr={ferr}");
        assert!(fout.contains("eng"), "fmt={fmt} out={fout}");
    }

    // A warm status is fast because it re-indexes nothing: the cached index stays byte-identical.
    let status = || collect_status_report_with_cache(&kb_dir, true, Some(&cache_dir), None, "fes");
    status()?;
    let warm = index_bytes(&cache_dir)?;
    assert!(!warm.is_empty(), "no index files in the cache");
    assert_eq!(status()?.total_entries, 2);
    assert!(
        index_bytes(&cache_dir)? == warm,
        "warm status rewrote the index"
    );

    std::fs::write(
        kb_dir.join("added.md"),
        "---\nid: added\ntype: note\ntitle: Added\n---\nNew.\n",
    )?;
    assert_eq!(status()?.total_entries, 3);
    assert!(
        index_bytes(&cache_dir)? != warm,
        "re-indexing must be visible in the index files"
    );
    Ok(())
}

/// Contents of every SQLite database and write-ahead log below `dir`.
fn index_bytes(dir: &Path) -> TestResult<BTreeMap<PathBuf, Vec<u8>>> {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.to_string_lossy().into_owned();
        if path.is_dir() {
            files.append(&mut index_bytes(&path)?);
        } else if name.ends_with(".db") || name.ends_with("-wal") {
            let bytes = std::fs::read(&path)?;
            if !bytes.is_empty() {
                files.insert(path, bytes);
            }
        }
    }
    Ok(files)
}

#[cfg(unix)]
fn write_exec_script(path: &Path, body: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn fes_edit_syncs_validates_and_reports_newly_stale_anchors() -> TestResult {
    let tmp = TempDir::new()?;
    let (kb_dir, cache_dir) = seed_software_kb(tmp.path())?;

    let (mc, _, merr) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &["--format", "text", "edit", "task-1"],
        &[],
    )?;
    assert_eq!(mc, 2, "expected exit 2 without EDITOR, stderr={merr}");
    assert!(merr.contains("error[INVALID_ARGUMENT]:"), "{merr}");

    let (vc, _, ve) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &[
            "meta",
            "verify",
            "task-1",
            "--target",
            "^b1",
            "--source",
            "design-doc",
            "--note",
            "Confirmed before manual edit",
        ],
        &[],
    )?;
    assert_eq!(vc, 0, "verify failed: {ve}");

    let fake_editor = tmp.path().join("fake-editor.sh");
    write_exec_script(
        &fake_editor,
        "#!/bin/sh\npython3 -c 'import sys,pathlib; p=pathlib.Path(sys.argv[1]); p.write_text(p.read_text().replace(\"Core verified claim paragraph.\", \"Human-edited claim paragraph.\"))' \"$1\"\n",
    )?;
    let (ec, eout, eerr) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &["--format", "text", "edit", "task-1"],
        &[("EDITOR", fake_editor.to_str().unwrap())],
    )?;
    assert_eq!(ec, 0, "fes edit stderr={eerr}");
    assert!(eout.contains("saved & synced"), "{eout}");
    assert!(eout.contains("became stale"), "{eout}");
    assert!(eout.contains("fes meta stale-diff eng:task-1"), "{eout}");

    let bad_editor = tmp.path().join("bad-editor.sh");
    write_exec_script(
        &bad_editor,
        "#!/bin/sh\npython3 -c 'import sys,pathlib; p=pathlib.Path(sys.argv[1]); p.write_text(p.read_text().replace(\"status: accepted\", \"status: bogus_invalid_state\"))' \"$1\"\n",
    )?;
    let (bc, bout, berr) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &["--format", "json", "edit", "task-1"],
        &[("EDITOR", bad_editor.to_str().unwrap())],
    )?;
    assert_eq!(bc, 5, "stdout={bout} stderr={berr}");
    let bv: Value = serde_json::from_str(&bout)?;
    assert!(bv["validation_errors"].as_u64().unwrap_or(0) >= 1, "{bv}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn fes_create_edit_and_symlink_refusal() -> TestResult {
    let tmp = TempDir::new()?;
    let (kb_dir, cache_dir) = seed_software_kb(tmp.path())?;
    let append_editor = tmp.path().join("append-editor.sh");
    write_exec_script(
        &append_editor,
        "#!/bin/sh\nprintf '\\nAdded inside editor.\\n' >> \"$1\"\n",
    )?;
    let ed = append_editor.to_str().unwrap();

    let (dc, _, derr) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "note",
            "--title",
            "Dry run edit",
            "--edit",
            "--dry-run",
        ],
        &[("EDITOR", ed)],
    )?;
    assert_eq!(dc, 2, "stderr={derr}");

    let (cc, cout, cerr) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "note",
            "--id",
            "edited-note",
            "--title",
            "Created Then Edited",
            "--edit",
        ],
        &[("EDITOR", ed)],
    )?;
    assert_eq!(cc, 0, "create --edit stderr={cerr}");
    let cv: Value = serde_json::from_str(&cout)?;
    assert_eq!(cv["entry_ref"], "eng:edited-note");
    assert_eq!(cv["changed"], true);

    let (gc, gout, _) = run_bin(fes_bin(), &kb_dir, &cache_dir, &["get", "edited-note"], &[])?;
    assert_eq!(gc, 0);
    assert!(gout.contains("Added inside editor."), "{gout}");

    let outside = tmp.path().join("outside-secret.md");
    std::fs::write(
        &outside,
        "---\nid: sym-entry\ntitle: Symlinked\ntype: note\n---\nSecret.\n",
    )?;
    std::os::unix::fs::symlink(&outside, kb_dir.join("sym-entry.md"))?;
    let (sc, _, serr) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &["--format", "text", "edit", "sym-entry"],
        &[("EDITOR", ed)],
    )?;
    assert_ne!(sc, 0, "symlink edit must fail, stderr={serr}");
    Ok(())
}

#[test]
fn status_default_library_fallback_hints_only_on_text_stderr(
) -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let kb_dir = tmp.path().join("default-kb");
    std::fs::create_dir_all(&kb_dir)?;
    std::fs::write(
        kb_dir.join("kb.yaml"),
        "name: fallback\nversion: 1\ntypes:\n  note:\n    fields: {}\n",
    )?;
    let empty_dir = tmp.path().join("empty-cwd");
    std::fs::create_dir_all(&empty_dir)?;
    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "default_library = \"fallback-lib\"\n\n[libraries.fallback-lib]\nfallback = '{}'\n",
            kb_dir.display()
        ),
    )?;
    let cache_dir = tmp.path().join("cache");
    let cfg_s = cfg_path.to_string_lossy().into_owned();
    let home = tmp.path().join("empty-home").to_string_lossy().into_owned();
    let xdg = tmp.path().join("empty-xdg").to_string_lossy().into_owned();
    let env = [
        ("FES2_CONFIG", cfg_s.as_str()),
        ("HOME", home.as_str()),
        ("XDG_CONFIG_HOME", xdg.as_str()),
        ("NO_COLOR", "1"),
    ];

    let (tc, tout, terr) = run_bin(
        fes_bin(),
        &empty_dir,
        &cache_dir,
        &["--format", "text", "status"],
        &env,
    )?;
    assert_eq!(tc, 0, "text status failed: stderr={terr}");
    assert!(tout.contains("fallback-lib"), "stdout={tout}");
    assert!(
        terr.contains("fell back to default_library 'fallback-lib'"),
        "expected stderr hint on text fallback, got: {terr:?}"
    );

    let (jc, jout, jerr) = run_bin(
        fes_bin(),
        &empty_dir,
        &cache_dir,
        &["--format", "json", "status"],
        &env,
    )?;
    assert_eq!(jc, 0, "json status failed: stderr={jerr}");
    assert!(
        jerr.trim().is_empty(),
        "JSON stderr must stay clean on fallback, got: {jerr:?}"
    );
    let parsed: Value = serde_json::from_str(&jout)?;
    assert_eq!(parsed["library"], "fallback-lib");
    assert!(
        parsed["precedence_reason"]
            .as_str()
            .is_some_and(|s| s.contains("fallback") && s.contains("default_library")),
        "unexpected precedence_reason: {}",
        parsed["precedence_reason"]
    );
    Ok(())
}
