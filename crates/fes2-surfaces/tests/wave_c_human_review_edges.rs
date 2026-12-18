#![allow(clippy::unwrap_used)]
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use fes2_engine::{Authorizer, CompleteKind, CompleteQuery, Engine};
use fes2_model::{Capability, CreateRequest, InitRequest, InitTemplate, Principal, Request};
#[cfg(unix)]
use serde_json::Value;
use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

#[cfg(unix)]
fn fes_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fes")
}

struct AllowSingleKb(&'static str);

impl Authorizer for AllowSingleKb {
    fn permits(&self, _principal: &Principal, kb: &str, _capability: Capability) -> bool {
        kb == self.0
    }
}

#[cfg(unix)]
fn run_bin(
    cwd: &Path,
    cache_dir: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> TestResult<(i32, String, String)> {
    let mut cmd = Command::new(fes_bin());
    cmd.env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_DAEMON_SOCKET")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("VISUAL")
        .env_remove("EDITOR")
        .env("FES2_CACHE_DIR", cache_dir)
        .env("FES2_ACTOR", "review-tester")
        .args(["-C", cwd.to_str().unwrap()])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let out = cmd.output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn seed_two_kb_workspace(tmp: &Path) -> TestResult<(PathBuf, PathBuf)> {
    let ws = tmp.join("ws");
    let cache = tmp.join("cache");
    std::fs::create_dir_all(&ws)?;
    let eng_dir = ws.join("eng");
    let sec_dir = ws.join("secret");

    for (dir, name) in [(&eng_dir, "eng"), (&sec_dir, "secret")] {
        Engine::new(&ws)
            .with_cache_dir(&cache)
            .execute(Request::Init(InitRequest {
                dir: dir.clone(),
                name: Some(name.into()),
                template: InitTemplate::Software,
            }))?;
    }
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"multi\"\n[kbs]\neng = \"eng\"\nsecret = \"secret\"\n",
    )?;

    let engine = Engine::new(&ws)
        .with_explicit_cwd(true)
        .with_cache_dir(&cache);
    for (kb, id, title, tag) in [
        ("eng", "shared-1", "Eng Shared", "eng-tag"),
        ("eng", "foo_bar", "Underscore Entry", "u_tag"),
        ("eng", "fooxbar", "Letter X Entry", "uxtag"),
        ("secret", "shared-1", "Secret Shared", "secret-tag"),
        ("secret", "top-secret", "Top Secret", "classified"),
    ] {
        engine.execute(Request::Create(CreateRequest {
            kb: Some(kb.into()),
            entry_type: "note".into(),
            id: Some(id.into()),
            title: title.into(),
            summary: None,
            tags: vec![tag.into()],
            fields: BTreeMap::new(),
            body: "Body.".into(),
            dry_run: false,
        }))?;
    }
    Ok((ws, cache))
}

#[test]
fn complete_candidates_as_enforces_read_scope_and_escapes_like_metachars() -> TestResult {
    let tmp = TempDir::new()?;
    let (ws, cache) = seed_two_kb_workspace(tmp.path())?;
    let engine = Engine::new(&ws)
        .with_explicit_cwd(true)
        .with_cache_dir(&cache)
        .with_authorizer(Arc::new(AllowSingleKb("eng")));
    let principal = Principal::local("scoped-user");

    for (kind, prefix) in [
        (CompleteKind::Kbs, ""),
        (CompleteKind::Ids, ""),
        (CompleteKind::Tags, ""),
        (CompleteKind::Types, ""),
        (CompleteKind::Profiles, ""),
    ] {
        let items = engine.complete_candidates_as(
            &principal,
            kind,
            &CompleteQuery {
                kb: None,
                prefix,
                limit: 100,
            },
        )?;
        for item in &items {
            assert!(
                !item.value.contains("secret") && !item.value.contains("classified"),
                "ReadScope leaked unauthorized KB in {kind:?}: {items:?}"
            );
        }
    }

    // Explicit unauthorized -k secret must be denied cleanly
    let denied = engine.complete_candidates_as(
        &principal,
        CompleteKind::Ids,
        &CompleteQuery {
            kb: Some("secret"),
            prefix: "",
            limit: 50,
        },
    );
    assert!(denied.is_err(), "expected unauthorized KB refusal");

    // Literal `_` LIKE metacharacter must not match `fooxbar`
    let under = engine.complete_candidates_as(
        &principal,
        CompleteKind::Ids,
        &CompleteQuery {
            kb: None,
            prefix: "foo_",
            limit: 50,
        },
    )?;
    let vals: Vec<&str> = under.iter().map(|c| c.value.as_str()).collect();
    assert_eq!(vals, vec!["foo_bar"], "LIKE '_' matched wildcard: {vals:?}");

    let pct = engine.complete_candidates_as(
        &principal,
        CompleteKind::Tags,
        &CompleteQuery {
            kb: None,
            prefix: "%",
            limit: 50,
        },
    )?;
    assert!(pct.is_empty(), "LIKE '%' matched everything: {pct:?}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn live_bash_completions_handle_cwd_colon_wordbreaks_and_hyphen_prefix() -> TestResult {
    let tmp = TempDir::new()?;
    let (ws, cache) = seed_two_kb_workspace(tmp.path())?;
    let (sc, script, serr) = run_bin(&ws, &cache, &["completions", "bash"], &[])?;
    assert_eq!(sc, 0, "stderr={serr}");
    let script_path = tmp.path().join("fes.bash");
    std::fs::write(&script_path, &script)?;

    // Also verify zsh script passes `zsh -n` if zsh is installed.
    let (zc, zscript, zerr) = run_bin(&ws, &cache, &["completions", "zsh"], &[])?;
    assert_eq!(zc, 0, "stderr={zerr}");
    let zscript_path = tmp.path().join("fes.zsh");
    std::fs::write(&zscript_path, &zscript)?;
    match Command::new("zsh").arg("-n").arg(&zscript_path).output() {
        Ok(zcheck) => assert!(
            zcheck.status.success(),
            "zsh -n failed: {}",
            String::from_utf8_lossy(&zcheck.stderr)
        ),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }

    // 1. `-j` prefix after `--` must NEVER emit JSON
    let (hc, hout, herr) = run_bin(&ws, &cache, &["__complete", "ids", "--", "-j"], &[])?;
    assert_eq!(hc, 0, "stderr={herr}");
    assert!(
        hout.trim().is_empty(),
        "hyphen prefix leaked output:\n{hout}"
    );

    // 2. Live bash: `-C <ws> get foo_<TAB>` (from an unrelated cwd!)
    let bin = fes_bin();
    let other_dir = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&other_dir)?;
    let run_bash = |snippet: &str| -> TestResult<String> {
        let out = Command::new("bash")
            .current_dir(&other_dir)
            .env("FES2_CACHE_DIR", &cache)
            .env_remove("FES2_CONFIG")
            .env_remove("FES2_LIBRARY")
            .arg("-c")
            .arg(format!(
                "source '{}'; COMP_WORDBREAKS=$' \\t\\n\"\\'@><=;|&(:'; {snippet}",
                script_path.display()
            ))
            .output()?;
        assert!(
            out.status.success(),
            "bash failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };

    let out_cwd = run_bash(&format!(
        "COMP_WORDS=('{bin}' -C '{}' get 'foo_'); COMP_CWORD=4; _fes2_completions; printf '%s\\n' \"${{COMPREPLY[@]}}\"",
        ws.display()
    ))?;
    assert_eq!(out_cwd.trim(), "foo_bar");

    // 3. Live bash: multi-KB `eng:sh<TAB>` and `eng:<TAB>` under colon COMP_WORDBREAKS
    let out_colon = run_bash(&format!(
        "COMP_WORDS=('{bin}' -C '{}' get 'eng' ':' 'sh'); COMP_CWORD=6; _fes2_completions; printf '%s\\n' \"${{COMPREPLY[@]}}\"",
        ws.display()
    ))?;
    assert_eq!(out_colon.trim(), "shared-1");

    let out_bare_colon = run_bash(&format!(
        "COMP_WORDS=('{bin}' -C '{}' get 'eng' ':'); COMP_CWORD=5; _fes2_completions; printf '%s\\n' \"${{COMPREPLY[@]}}\"",
        ws.display()
    ))?;
    assert!(
        out_bare_colon.lines().any(|l| l == ":shared-1"),
        "expected :shared-1, got:\n{out_bare_colon}"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn status_fails_loud_on_dead_daemon_socket() -> TestResult {
    let tmp = TempDir::new()?;
    let (ws, cache) = seed_two_kb_workspace(tmp.path())?;
    let dead_sock = tmp.path().join("dead.sock");
    let (code, _, stderr) = run_bin(
        &ws,
        &cache,
        &["status"],
        &[("FES2_DAEMON_SOCKET", dead_sock.to_str().unwrap())],
    )?;
    assert_eq!(code, 3, "expected exit 3 IO_ERROR on dead socket: {stderr}");
    assert!(stderr.contains("IO_ERROR"), "{stderr}");
    Ok(())
}

#[cfg(unix)]
fn write_exec_script(path: &Path, body: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(unix)]
fn seed_verified_stale_note(tmp: &Path) -> TestResult<(PathBuf, PathBuf)> {
    let kb_dir = tmp.join("eng");
    let cache = tmp.join("cache");
    let (ic, _, ie) = run_bin(
        tmp,
        &cache,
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
    assert_eq!(ic, 0, "init: {ie}");
    let (cc, _, ce) = run_bin(
        &kb_dir,
        &cache,
        &[
            "create",
            "-t",
            "note",
            "--id",
            "n1",
            "--title",
            "Original",
            "-b",
            "Claim line. ^b1\nOther line.\n",
        ],
        &[],
    )?;
    assert_eq!(cc, 0, "create: {ce}");
    let (vc, _, ve) = run_bin(
        &kb_dir,
        &cache,
        &[
            "meta", "verify", "n1", "--target", "^b1", "--source", "src-1", "--note", "ok",
        ],
        &[],
    )?;
    assert_eq!(vc, 0, "verify: {ve}");
    let (pc, _, pe) = run_bin(
        &kb_dir,
        &cache,
        &[
            "patch",
            "n1",
            "--replace-block",
            "^b1",
            "--content",
            "Changed claim.",
        ],
        &[],
    )?;
    assert_eq!(pc, 0, "patch: {pe}");
    Ok((kb_dir, cache))
}

#[cfg(unix)]
#[test]
fn fes_edit_tracks_preexisting_stale_and_id_rename() -> TestResult {
    let tmp = TempDir::new()?;
    let (kb_dir, cache) = seed_verified_stale_note(tmp.path())?;

    // 1. Pre-existing stale anchor: editing an unrelated line keeps newly_stale_verifications empty
    let touch_other = tmp.path().join("touch-other.sh");
    write_exec_script(
        &touch_other,
        "#!/bin/sh\npython3 -c 'import sys,pathlib; p=pathlib.Path(sys.argv[1]); p.write_text(p.read_text().replace(\"Other line.\", \"Other line edited.\"))' \"$1\"\n",
    )?;
    let (c1, out1, err1) = run_bin(
        &kb_dir,
        &cache,
        &["--format", "json", "edit", "n1"],
        &[("EDITOR", touch_other.to_str().unwrap())],
    )?;
    assert_eq!(c1, 0, "stderr={err1}");
    let v1: Value = serde_json::from_str(&out1)?;
    assert_eq!(v1["total_stale_verifications"], 1);
    assert!(v1.get("newly_stale_verifications").is_none(), "{v1}");

    // 2. Frontmatter id: rename reports new id + warns about prior .kb/meta/ verifications
    let rename_ed = tmp.path().join("rename-ed.sh");
    write_exec_script(
        &rename_ed,
        "#!/bin/sh\npython3 -c 'import sys,pathlib; p=pathlib.Path(sys.argv[1]); p.write_text(p.read_text().replace(\"id: n1\", \"id: n1-renamed\"))' \"$1\"\n",
    )?;
    let (c3, out3, err3) = run_bin(
        &kb_dir,
        &cache,
        &["--format", "json", "edit", "n1"],
        &[("EDITOR", rename_ed.to_str().unwrap())],
    )?;
    assert_eq!(c3, 0, "stderr={err3}");
    let v3: Value = serde_json::from_str(&out3)?;
    assert_eq!(v3["id"], "n1-renamed");
    assert_eq!(v3["entry_ref"], "eng:n1-renamed");
    assert!(v3["warnings"].as_array().is_some_and(|w| w
        .iter()
        .any(|s| s.as_str().unwrap_or("").contains("n1-renamed"))));
    Ok(())
}

#[cfg(unix)]
#[test]
fn fes_edit_refuses_nonzero_exit_readonly_and_post_symlink() -> TestResult {
    let tmp = TempDir::new()?;
    let (kb_dir, cache) = seed_verified_stale_note(tmp.path())?;

    // 1. Non-zero editor exit -> exit 3
    let fail_ed = tmp.path().join("fail-ed.sh");
    write_exec_script(&fail_ed, "#!/bin/sh\nexit 7\n")?;
    let (c2, _, err2) = run_bin(
        &kb_dir,
        &cache,
        &["edit", "n1"],
        &[("EDITOR", fail_ed.to_str().unwrap())],
    )?;
    assert_eq!(c2, 3, "expected exit 3 on non-zero editor: {err2}");

    // 2. Post-edit symlink swap is refused cleanly
    let outside = tmp.path().join("outside.md");
    std::fs::write(&outside, "---\nid: n1\ntitle: Evil\ntype: note\n---\n")?;
    let sym_ed = tmp.path().join("sym-ed.sh");
    write_exec_script(
        &sym_ed,
        &format!(
            "#!/bin/sh\nrm -f \"$1\" && ln -s '{}' \"$1\"\n",
            outside.display()
        ),
    )?;
    let (c4, _, err4) = run_bin(
        &kb_dir,
        &cache,
        &["edit", "n1"],
        &[("EDITOR", sym_ed.to_str().unwrap())],
    )?;
    assert_ne!(c4, 0, "post-edit symlink swap must fail: {err4}");

    // Restore regular file before testing read-only KB refusal
    let entry_path = if kb_dir.join("notes/n1.md").symlink_metadata().is_ok() {
        kb_dir.join("notes/n1.md")
    } else {
        kb_dir.join("n1.md")
    };
    std::fs::remove_file(&entry_path)?;
    std::fs::write(
        &entry_path,
        "---\nid: n1\ntitle: Restored\ntype: note\n---\nBody.\n",
    )?;
    let kb_yaml = kb_dir.join("kb.yaml");
    let raw_yaml = std::fs::read_to_string(&kb_yaml)?;
    std::fs::write(&kb_yaml, format!("read_only: true\n{raw_yaml}"))?;
    let noop_ed = tmp.path().join("noop.sh");
    write_exec_script(&noop_ed, "#!/bin/sh\nexit 0\n")?;
    let (c5, _, err5) = run_bin(
        &kb_dir,
        &cache,
        &["edit", "n1"],
        &[("EDITOR", noop_ed.to_str().unwrap())],
    )?;
    assert_eq!(
        c5, 1,
        "expected exit 1 PERMISSION_DENIED on read_only KB: {err5}"
    );
    assert!(err5.contains("PERMISSION_DENIED"), "{err5}");
    Ok(())
}
