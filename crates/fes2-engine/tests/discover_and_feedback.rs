#![allow(clippy::unwrap_used)]

use fes2_engine::{discover_library, library_which, Engine};
use fes2_model::{FeedbackRequest, Outcome, Request};
use std::path::Path;
use std::sync::MutexGuard;
use tempfile::tempdir;

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    prev: Vec<(String, Option<String>)>,
}

impl EnvGuard {
    fn set(vars: &[(&str, Option<&str>)]) -> Self {
        let lock = crate::env_lock();
        let mut prev = Vec::new();
        for (k, v) in vars {
            prev.push(((*k).to_owned(), std::env::var(k).ok()));
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        Self { _lock: lock, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in self.prev.drain(..).rev() {
            match v {
                Some(val) => std::env::set_var(&k, val),
                None => std::env::remove_var(&k),
            }
        }
    }
}

fn write_kb_yaml(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("kb.yaml"),
        format!("name: {name}\nversion: 1\ntypes: {{}}\n"),
    )
    .unwrap();
}

#[test]
fn discover_finds_kb_subfolder_without_global_config() {
    let tmp = tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let kb_dir = repo.join("kb");
    write_kb_yaml(&kb_dir, "repo-kb");
    // Simulate a code repo root with README.md + Cargo.toml
    std::fs::write(repo.join("README.md"), "# Repo\n").unwrap();
    std::fs::write(repo.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();

    let cache = tmp.path().join("cache");
    let xdg = tmp.path().join("empty-xdg").to_string_lossy().into_owned();
    let home = tmp.path().join("empty-home").to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("FES2_CONFIG", None),
        ("FES2_LIBRARY", None),
        ("XDG_CONFIG_HOME", Some(&xdg)),
        ("HOME", Some(&home)),
    ]);

    let ctx = discover_library(&repo, Some(&cache)).unwrap();
    assert_eq!(ctx.library_name, "local-repo-kb");
    assert_eq!(ctx.kb_names(), vec!["repo-kb".to_owned()]);

    let which = library_which(&repo, false).unwrap();
    assert_eq!(which.library_name, "local-repo-kb");
    assert_eq!(which.precedence_reason, "./kb/kb.yaml (standalone KB)");
}

#[test]
fn discover_prefers_kb_subfolder_over_default_library_and_reports_fallback() {
    let tmp = tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let repo_kb = repo.join("kb");
    write_kb_yaml(&repo_kb, "repo-kb");

    let other_dir = tmp.path().join("unrelated");
    std::fs::create_dir_all(&other_dir).unwrap();

    let shadow_kb = tmp.path().join("shadow-kb");
    write_kb_yaml(&shadow_kb, "shadow");

    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "default_library = \"shadow-lib\"\n\n[libraries.shadow-lib]\nshadow = '{}'\n",
            shadow_kb.display()
        ),
    )
    .unwrap();

    let cache = tmp.path().join("cache");
    let cfg_s = cfg_path.to_string_lossy().into_owned();
    let home = tmp.path().join("empty-home").to_string_lossy().into_owned();
    let xdg = tmp.path().join("empty-xdg").to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("FES2_CONFIG", Some(&cfg_s)),
        ("FES2_LIBRARY", None),
        ("XDG_CONFIG_HOME", Some(&xdg)),
        ("HOME", Some(&home)),
    ]);

    // From repo root with ./kb/kb.yaml, local KB wins over default_library.
    let ctx = discover_library(&repo, Some(&cache)).unwrap();
    assert_eq!(ctx.library_name, "local-repo-kb");
    assert_eq!(ctx.kb_names(), vec!["repo-kb".to_owned()]);

    let which_repo = library_which(&repo, false).unwrap();
    assert_eq!(which_repo.library_name, "local-repo-kb");
    assert_eq!(which_repo.precedence_reason, "./kb/kb.yaml (standalone KB)");

    // From unrelated dir without ./kb/kb.yaml, fallback to default_library is explicit.
    let fallback_ctx = discover_library(&other_dir, Some(&cache)).unwrap();
    assert_eq!(fallback_ctx.library_name, "shadow-lib");

    let which_fallback = library_which(&other_dir, false).unwrap();
    assert_eq!(which_fallback.library_name, "shadow-lib");
    assert!(
        which_fallback.precedence_reason.contains("fallback")
            && which_fallback.precedence_reason.contains("default_library"),
        "unexpected precedence_reason: {}",
        which_fallback.precedence_reason
    );
}

#[test]
fn discover_keeps_env_and_ancestor_precedence_over_kb_subfolder() {
    let tmp = tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let repo = ws.join("repo");
    write_kb_yaml(&repo.join("kb"), "repo-kb");
    write_kb_yaml(&ws.join("ws-kb"), "ws-kb");

    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"ws-lib\"\n[kbs]\nws-kb = \"ws-kb\"\n",
    )
    .unwrap();

    let env_kb = tmp.path().join("env-kb");
    write_kb_yaml(&env_kb, "env-kb");
    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "default_library = \"other\"\n\n[libraries.env-lib]\nenv-kb = '{}'\n\n[libraries.other]\nenv-kb = '{}'\n",
            env_kb.display(),
            env_kb.display()
        ),
    )
    .unwrap();

    let cache = tmp.path().join("cache");
    let cfg_s = cfg_path.to_string_lossy().into_owned();
    let home = tmp.path().join("empty-home").to_string_lossy().into_owned();
    let xdg = tmp.path().join("empty-xdg").to_string_lossy().into_owned();

    // 1. Ancestor .fes2-library.toml beats ./kb/kb.yaml
    {
        let _env = EnvGuard::set(&[
            ("FES2_CONFIG", Some(&cfg_s)),
            ("FES2_LIBRARY", None),
            ("XDG_CONFIG_HOME", Some(&xdg)),
            ("HOME", Some(&home)),
        ]);
        let ctx = discover_library(&repo, Some(&cache)).unwrap();
        assert_eq!(ctx.library_name, "ws-lib");
    }

    // 2. Ancestor kb.yaml beats ./kb/kb.yaml
    {
        let ancestor_root = tmp.path().join("ancestor-kb");
        let nested_repo = ancestor_root.join("nested-repo");
        write_kb_yaml(&ancestor_root, "ancestor-kb");
        write_kb_yaml(&nested_repo.join("kb"), "nested-repo-kb");
        let _env = EnvGuard::set(&[
            ("FES2_CONFIG", Some(&cfg_s)),
            ("FES2_LIBRARY", None),
            ("XDG_CONFIG_HOME", Some(&xdg)),
            ("HOME", Some(&home)),
        ]);
        let ctx = discover_library(&nested_repo, Some(&cache)).unwrap();
        assert_eq!(ctx.library_name, "local-ancestor-kb");
        assert_eq!(ctx.kb_names(), vec!["ancestor-kb".to_owned()]);
    }

    // 3. Explicit FES2_LIBRARY beats both ancestor .fes2-library.toml and ./kb/kb.yaml
    {
        let _env = EnvGuard::set(&[
            ("FES2_CONFIG", Some(&cfg_s)),
            ("FES2_LIBRARY", Some("env-lib")),
            ("XDG_CONFIG_HOME", Some(&xdg)),
            ("HOME", Some(&home)),
        ]);
        let ctx = discover_library(&repo, Some(&cache)).unwrap();
        assert_eq!(ctx.library_name, "env-lib");
    }
}

#[test]
fn feedback_appends_numeric_suffix_instead_of_overwriting_same_day() {
    let tmp = tempdir().unwrap();
    let fb_dir = tmp.path().join("feedback");
    let engine = Engine::new(tmp.path());

    let make_req = |friction: &str| {
        Request::Feedback(FeedbackRequest {
            dir: fb_dir.clone(),
            slug: "cli-friction".to_owned(),
            persona: "agent".to_owned(),
            command_context: "fes status".to_owned(),
            friction: friction.to_owned(),
            worked_well: None,
        })
    };

    let Outcome::Feedback(first) = engine.execute(make_req("first report")).unwrap() else {
        panic!("expected Feedback outcome");
    };
    let Outcome::Feedback(second) = engine.execute(make_req("second report")).unwrap() else {
        panic!("expected Feedback outcome");
    };
    let Outcome::Feedback(third) = engine.execute(make_req("third report")).unwrap() else {
        panic!("expected Feedback outcome");
    };

    assert_eq!(first.slug, "cli-friction");
    assert_eq!(second.slug, "cli-friction-2");
    assert_eq!(third.slug, "cli-friction-3");

    assert_ne!(first.path, second.path);
    assert_ne!(second.path, third.path);

    let c1 = std::fs::read_to_string(&first.path).unwrap();
    let c2 = std::fs::read_to_string(&second.path).unwrap();
    let c3 = std::fs::read_to_string(&third.path).unwrap();

    assert!(c1.contains("first report"));
    assert!(c2.contains("second report"));
    assert!(c3.contains("third report"));
    assert!(c2.contains("slug: cli-friction-2"));
    assert!(c3.contains("slug: cli-friction-3"));
}
