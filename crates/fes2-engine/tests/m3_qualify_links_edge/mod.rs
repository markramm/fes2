#![allow(clippy::unwrap_used)]

use super::{seed_lint_triage_corpus, seed_multi_kb_corpus};
use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    BrokenLinkClassification, Capability, InitRequest, InitTemplate, LintRequest, MigrateRequest,
    Outcome, Principal, Request,
};
use std::sync::Arc;
use tempfile::TempDir;

struct HideSecretAuth;

impl Authorizer for HideSecretAuth {
    fn permits(&self, _principal: &Principal, kb: &str, _cap: Capability) -> bool {
        kb != "secret"
    }
}

#[test]
fn lint_broken_link_strict_read_scope_isolation_hides_secret_kb() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("scoped-lib");
    let cache = tmp.path().join("cache");

    for name in ["open", "public", "secret"] {
        let dir = root.join(name);
        Engine::new(&dir)
            .with_cache_dir(&cache)
            .execute(Request::Init(InitRequest {
                dir,
                name: Some(name.to_owned()),
                template: InitTemplate::Notes,
            }))
            .unwrap();
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"scoped\"\n[kbs]\nopen = \"open\"\npublic = \"public\"\nsecret = \"secret\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("secret/secret-note.md"),
        "---\nid: secret-note\ntitle: Secret Note\ntype: note\n---\n\nConfidential.\n",
    )
    .unwrap();
    std::fs::write(
        root.join("secret/shared-note.md"),
        "---\nid: shared-note\ntitle: Secret Shared\ntype: note\n---\n\nConfidential shared.\n",
    )
    .unwrap();
    std::fs::write(
        root.join("public/shared-note.md"),
        "---\nid: shared-note\ntitle: Public Shared\ntype: note\n---\n\nPublic shared.\n",
    )
    .unwrap();
    std::fs::write(
        root.join("open/open-doc.md"),
        "---\nid: open-doc\ntitle: Open Doc\ntype: note\n---\n\nSee [[secret-note]] and [[shared-note]].\n",
    )
    .unwrap();

    // Populate shared index first via unrestricted sync
    Engine::new(&root)
        .with_cache_dir(&cache)
        .execute(Request::Sync {
            kb: None,
            embed: false,
        })
        .unwrap();

    let restricted = Engine::new(&root)
        .with_cache_dir(&cache)
        .with_authorizer(Arc::new(HideSecretAuth));
    let Outcome::Lint(lint) = restricted
        .execute(Request::Lint(LintRequest {
            rules: vec!["broken_link".to_owned()],
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };

    assert!(!lint.per_kb.contains_key("secret"));
    assert_eq!(lint.broken_links.total, 2);
    assert_eq!(lint.broken_links.missing, 1);
    assert_eq!(lint.broken_links.unqualified_cross_kb, 1);
    assert_eq!(lint.broken_links.ambiguous_cross_kb, 0);

    let secret_finding = lint
        .findings
        .iter()
        .find(|f| f.message.contains("secret-note"))
        .unwrap();
    assert_eq!(
        secret_finding.classification,
        Some(BrokenLinkClassification::Missing)
    );
    assert_eq!(secret_finding.target_kb, None);
    assert!(secret_finding.candidate_kbs.is_empty());
    assert_eq!(secret_finding.hint, None);
    assert!(!secret_finding.message.contains("secret:"));
    assert!(!secret_finding.message.contains("unqualified"));

    let shared_finding = lint
        .findings
        .iter()
        .find(|f| f.message.contains("shared-note"))
        .unwrap();
    assert_eq!(
        shared_finding.classification,
        Some(BrokenLinkClassification::UnqualifiedCrossKb)
    );
    assert_eq!(shared_finding.target_kb.as_deref(), Some("public"));
    assert_eq!(shared_finding.candidate_kbs, vec!["public"]);
    assert!(shared_finding
        .hint
        .as_deref()
        .is_some_and(|h| h.contains("[[public:shared-note]]") && !h.contains("secret")));
}

#[test]
fn lint_broken_link_limit_1_summary_rolls_up_all_kbs_after_rule_filter() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("limit-1-lib");
    let cache = tmp.path().join("cache");
    let engine = seed_lint_triage_corpus(&src, &cache);

    // Add a broken link in gamma AND a non-broken_link schema error in alpha to prove
    // rule filtering precedes pre-limit summary rollup across all three KBs.
    std::fs::write(
        src.join("gamma/g-broken.md"),
        "---\nid: g-broken\ntitle: Gamma Broken\ntype: note\n---\n\nSee [[alpha-local]] and [[gamma-missing]].\n",
    )
    .unwrap();
    std::fs::write(
        src.join("alpha/a-bad-schema.md"),
        "---\nid: a-bad-schema\ntitle: Bad Schema\ntype: unknown_type\n---\n\nNo broken links here.\n",
    )
    .unwrap();

    let Outcome::Lint(full) = engine
        .execute(Request::Lint(LintRequest {
            rules: vec!["broken_link".to_owned()],
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };

    let Outcome::Lint(limited) = engine
        .execute(Request::Lint(LintRequest {
            rules: vec!["broken_link".to_owned()],
            limit: Some(1),
            summary: true,
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };

    assert!(limited.truncated);
    assert!(limited.summary);
    assert_eq!(limited.findings.len(), 1);
    assert_eq!(limited.error_count, full.error_count);
    assert_eq!(limited.warning_count, 0);
    assert_eq!(limited.broken_links, full.broken_links);
    assert_eq!(limited.per_kb, full.per_kb);
    assert_eq!(limited.per_kb["alpha"].broken_links.total, 9);
    assert_eq!(limited.per_kb["beta"].broken_links.total, 2);
    assert_eq!(limited.per_kb["gamma"].broken_links.total, 2);
    assert_eq!(limited.broken_links.total, 13);
}

#[test]
fn migrate_qualify_cross_kb_links_ignores_ignored_files_in_catalog_and_rewrites() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("ignore-src");
    let out = tmp.path().join("ignore-out");
    let cache = tmp.path().join("cache");
    seed_multi_kb_corpus(&src, &cache);

    // Ignored .md file inside beta must NOT enter the link catalog, so [[ignored-target]]
    // in alpha remains untouched and counted as missing_skipped.
    std::fs::create_dir_all(src.join("beta/datasets")).unwrap();
    std::fs::write(
        src.join("beta/datasets/ignored-target.md"),
        "---\nid: ignored-target\ntitle: Ignored Target\ntype: note\n---\n\nIgnored.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("alpha/a-ref-ignored.md"),
        "---\nid: a-ref-ignored\ntitle: Ref Ignored\ntype: note\n---\n\nSee [[ignored-target]] and [[gamma-only]].\n",
    )
    .unwrap();

    let Outcome::Migrate(res) = Engine::new(&src)
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            qualify_cross_kb_links: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };

    assert_eq!(res.links_qualified, 6);
    assert_eq!(res.links_missing_skipped, 2);

    let a_ref_out = std::fs::read_to_string(out.join("alpha/a-ref-ignored.md")).unwrap();
    assert!(a_ref_out.contains("See [[ignored-target]] and [[gamma:gamma-only]]."));
    let alpha_ignored_out = std::fs::read_to_string(out.join("alpha/datasets/ignored.md")).unwrap();
    assert_eq!(alpha_ignored_out, "---\nid: ignored\n---\n[[beta-only]]\n");
    assert!(out.join("beta/datasets/ignored-target.md").is_file());
}

#[test]
fn migrate_combines_pin_ids_normalize_types_and_qualify_cross_kb_links() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("combo-src");
    let out = tmp.path().join("combo-out");

    std::fs::create_dir_all(src.join("alpha/datasets")).unwrap();
    std::fs::create_dir_all(src.join("beta")).unwrap();
    std::fs::write(
        src.join(".fes2-library.toml"),
        "library = \"combo\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )
    .unwrap();
    std::fs::write(
        src.join("alpha/kb.yaml"),
        "version: 2\nname: alpha\nignore_globs:\n  - \"datasets/**\"\ntypes:\n  research-note:\n    fields: {}\n",
    )
    .unwrap();
    std::fs::write(
        src.join("beta/kb.yaml"),
        "version: 2\nname: beta\ntypes:\n  research-note:\n    fields: {}\n",
    )
    .unwrap();
    std::fs::write(
        src.join("alpha/datasets/ignored.md"),
        "---\ntitle: Ignored\ntype: research_note\n---\n\n[[beta-target]]\n",
    )
    .unwrap();
    std::fs::write(
        src.join("alpha/entry-one.md"),
        "---\ntitle: Entry One\ntype: research_note\n---\n\nLink to [[beta-target|Target]] and [[ignored-skip]].\n",
    )
    .unwrap();
    std::fs::write(
        src.join("beta/beta-target.md"),
        "# Beta Target\n\nPlain body.\n",
    )
    .unwrap();

    let Outcome::Migrate(dry) = Engine::new(&src)
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            dry_run: true,
            pin_ids: true,
            normalize_types: true,
            qualify_cross_kb_links: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert!(dry.dry_run && dry.pin_ids && dry.qualify_cross_kb_links);
    assert_eq!(dry.ids_pinned, 2);
    assert_eq!(dry.types_normalized, 1);
    assert_eq!(dry.links_qualified, 1);
    assert_eq!(dry.links_missing_skipped, 1);
    assert_eq!(dry.entries_migrated, 2);
    assert!(dry.diffs.iter().any(|d| d.contains("+id: entry-one")
        && d.contains("+type: research-note")
        && d.contains("+Link to [[beta:beta-target|Target]]")));

    let Outcome::Migrate(written) = Engine::new(&src)
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            pin_ids: true,
            normalize_types: true,
            qualify_cross_kb_links: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(written.ids_pinned, 2);
    assert_eq!(written.types_normalized, 1);
    assert_eq!(written.links_qualified, 1);

    let alpha_out = std::fs::read_to_string(out.join("alpha/entry-one.md")).unwrap();
    assert!(alpha_out.contains("id: entry-one\n"));
    assert!(alpha_out.contains("type: research-note\n"));
    assert!(alpha_out.contains("Link to [[beta:beta-target|Target]] and [[ignored-skip]].\n"));
    let ignored_out = std::fs::read_to_string(out.join("alpha/datasets/ignored.md")).unwrap();
    assert!(ignored_out.contains("type: research_note\n"));
    assert!(ignored_out.contains("[[beta-target]]\n"));

    let Outcome::Migrate(idem) = Engine::new(&out)
        .execute(Request::Migrate(MigrateRequest {
            source: out.clone(),
            in_place: true,
            force: true,
            pin_ids: true,
            normalize_types: true,
            qualify_cross_kb_links: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(idem.ids_pinned, 0);
    assert_eq!(idem.types_normalized, 0);
    assert_eq!(idem.links_qualified, 0);
    assert_eq!(idem.entries_migrated, 0);
    assert!(idem.diffs.is_empty());
}

#[test]
fn migrate_v1_to_v2_combines_normalize_types_and_qualify_cross_kb_links() {
    let tmp = TempDir::new().unwrap();
    let v1_src = tmp.path().join("v1-combo-src");
    let v1_out = tmp.path().join("v1-combo-out");
    std::fs::create_dir_all(v1_src.join("alpha")).unwrap();
    std::fs::create_dir_all(v1_src.join("beta")).unwrap();
    std::fs::write(
        v1_src.join(".fes2-library.toml"),
        "library = \"v1combo\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )
    .unwrap();
    std::fs::write(
        v1_src.join("alpha/kb.yaml"),
        "name: alpha\ntypes:\n  - research-note\n",
    )
    .unwrap();
    std::fs::write(
        v1_src.join("beta/kb.yaml"),
        "name: beta\ntypes:\n  - note\n",
    )
    .unwrap();
    std::fs::write(
        v1_src.join("alpha/a1.md"),
        "---\nid: a1\ntitle: A1\ntype: Research_Note\n---\n\nSee [[b1]].\n",
    )
    .unwrap();
    std::fs::write(
        v1_src.join("beta/b1.md"),
        "---\nid: b1\ntitle: B1\ntype: note\n---\n\nTarget.\n",
    )
    .unwrap();

    let Outcome::Migrate(v1_res) = Engine::new(&v1_src)
        .execute(Request::Migrate(MigrateRequest {
            source: v1_src.clone(),
            out: Some(v1_out.clone()),
            normalize_types: true,
            qualify_cross_kb_links: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(v1_res.types_normalized, 1);
    assert_eq!(v1_res.links_qualified, 1);
    let v1_a1_out = std::fs::read_to_string(v1_out.join("alpha/a1.md")).unwrap();
    assert!(v1_a1_out.contains("type: research-note\n"));
    assert!(v1_a1_out.contains("See [[beta:b1]].\n"));

    let Outcome::Migrate(v1_idem) = Engine::new(&v1_out)
        .execute(Request::Migrate(MigrateRequest {
            source: v1_out.clone(),
            in_place: true,
            force: true,
            normalize_types: true,
            qualify_cross_kb_links: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(v1_idem.types_normalized, 0);
    assert_eq!(v1_idem.links_qualified, 0);
    assert_eq!(v1_idem.entries_migrated, 0);
}
