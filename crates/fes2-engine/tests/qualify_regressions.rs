#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    BrokenLinkClassification, CreateRequest, InitRequest, InitTemplate, LintRequest, Outcome,
    Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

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
