#![allow(clippy::unwrap_used)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    BrokenLinkClassification, Capability, InitRequest, InitTemplate, LintRequest, Outcome,
    Principal, Request,
};
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

fn seed_multi_kb_corpus(root: &Path, cache: &Path) {
    let alpha = root.join("alpha");
    let beta = root.join("beta");
    let gamma = root.join("gamma");

    for (dir, name) in [(&alpha, "alpha"), (&beta, "beta"), (&gamma, "gamma")] {
        Engine::new(dir)
            .with_cache_dir(cache)
            .execute(Request::Init(InitRequest {
                dir: dir.clone(),
                name: Some(name.to_owned()),
                template: InitTemplate::Notes,
            }))
            .unwrap();
    }

    let schema_tpl = |kb: &str| {
        format!(
            "version: 2\nname: {kb}\nignore_globs:\n  - \"datasets/**\"\nrelations:\n  depends_on: {{ inverse: depended_on_by }}\ntypes:\n  note:\n    fields:\n      depends_on: {{ type: ref_list, target_types: [note, \"alpha:note\", \"beta:note\", \"gamma:note\"], inverse: depended_on_by }}\n"
        )
    };
    for (dir, name) in [(&alpha, "alpha"), (&beta, "beta"), (&gamma, "gamma")] {
        std::fs::write(dir.join("kb.yaml"), schema_tpl(name)).unwrap();
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"tri-kb\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\ngamma = \"gamma\"\n",
    )
    .unwrap();

    std::fs::write(
        alpha.join("alpha-local.md"),
        "---\nid: alpha-local\ntitle: Alpha Local\ntype: note\n---\n\nLocal note.\n",
    )
    .unwrap();
    std::fs::create_dir_all(beta.join("notes")).unwrap();
    std::fs::write(
        beta.join("beta-only.md"),
        "---\nid: beta-only\ntitle: Beta Only\ntype: note\n---\n\n## Decision\n\nFact. ^blk1\n",
    )
    .unwrap();
    std::fs::write(
        beta.join("notes/sub-doc.md"),
        "---\nid: sub-doc\ntitle: Beta Sub\ntype: note\n---\n\nSub note.\n",
    )
    .unwrap();
    std::fs::write(
        beta.join("shared-slug.md"),
        "---\nid: shared-slug\ntitle: Shared Beta\ntype: note\n---\n\nShared in beta.\n",
    )
    .unwrap();
    std::fs::write(
        gamma.join("shared-slug.md"),
        "---\nid: shared-slug\ntitle: Shared Gamma\ntype: note\n---\n\nShared in gamma.\n",
    )
    .unwrap();
    std::fs::write(
        gamma.join("gamma-only.md"),
        "---\nid: gamma-only\ntitle: Gamma Only\ntype: note\n---\n\nGamma note.\n",
    )
    .unwrap();

    std::fs::create_dir_all(alpha.join("datasets")).unwrap();
    std::fs::write(
        alpha.join("datasets/ignored.md"),
        "---\nid: ignored\n---\n[[beta-only]]\n",
    )
    .unwrap();
    std::fs::write(alpha.join("README.md"), "Keep [[beta-only]] in README.\n").unwrap();

    let mut a1_bytes = Vec::from(&[0xEF, 0xBB, 0xBF][..]);
    a1_bytes.extend_from_slice(
        concat!(
            "---\r\n",
            "# Preserve YAML comment\r\n",
            "id: a-1\r\n",
            "title: Alpha One\r\n",
            "type: note\r\n",
            "---\r\n",
            "\r\n",
            "Local [[alpha-local]] and qualified [[beta:beta-only]].\r\n",
            "Unambiguous [[beta-only]], [[beta-only|Beta Alias]], [[beta-only#Decision]], [[beta-only^blk1]], [[notes/sub-doc|Sub]].\r\n",
            "Ambiguous [[shared-slug]] and missing [[truly-missing]].\r\n",
            "Code span `[[beta-only]]` untouched.\r\n",
            "```\r\n",
            "[[beta-only]]\r\n",
            "```\r\n",
        )
        .as_bytes(),
    );
    std::fs::write(alpha.join("a-1.md"), a1_bytes).unwrap();
}

struct AlphaBetaOnlyAuth;

impl Authorizer for AlphaBetaOnlyAuth {
    fn permits(&self, _principal: &Principal, kb: &str, _cap: Capability) -> bool {
        kb != "gamma"
    }
}

fn seed_lint_triage_corpus(root: &Path, cache: &Path) -> Engine {
    seed_multi_kb_corpus(root, cache);
    std::fs::write(
        root.join("alpha/a-2.md"),
        "---\nid: a-2\ntitle: Alpha Two\ntype: note\ndepends_on:\n  - gamma-only\n  - shared-slug\n  - nowhere-ref\n---\n\nExplicit [[beta:missing-in-beta]] and bare [[gamma-only]].\n",
    )
    .unwrap();
    std::fs::write(
        root.join("beta/b-broken.md"),
        "---\nid: b-broken\ntitle: Beta Broken\ntype: note\n---\n\nPoints to [[alpha-local]] and [[nope]].\n",
    )
    .unwrap();
    Engine::new(root).with_cache_dir(cache)
}

#[test]
fn lint_broken_link_classifies_targets_and_rolls_up_before_limit() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("lint-lib");
    let cache = tmp.path().join("cache");
    let engine = seed_lint_triage_corpus(&src, &cache);

    let Outcome::Lint(full) = engine
        .execute(Request::Lint(LintRequest {
            rules: vec!["broken_link".to_owned()],
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };

    assert_eq!(full.broken_links.total, 11, "{:?}", full.findings);
    assert_eq!(full.broken_links.unqualified_cross_kb, 5);
    assert_eq!(full.broken_links.ambiguous_cross_kb, 2);
    assert_eq!(full.broken_links.missing, 4);
    assert_eq!(full.per_kb["alpha"].broken_links.total, 9);
    assert_eq!(full.per_kb["beta"].broken_links.total, 2);
    assert_eq!(full.per_kb["gamma"].broken_links.total, 0);

    let explicit_beta = full
        .findings
        .iter()
        .find(|f| f.message.contains("beta:missing-in-beta"))
        .unwrap();
    assert_eq!(
        explicit_beta.classification,
        Some(BrokenLinkClassification::Missing)
    );
    assert!(explicit_beta.candidate_kbs.is_empty());

    let unqual_wl = full
        .findings
        .iter()
        .find(|f| f.id.as_deref() == Some("a-1") && f.message.contains("beta-only"))
        .unwrap();
    assert_eq!(
        unqual_wl.classification,
        Some(BrokenLinkClassification::UnqualifiedCrossKb)
    );
    assert_eq!(unqual_wl.target_kb.as_deref(), Some("beta"));
    assert_eq!(unqual_wl.candidate_kbs, vec!["beta"]);
    assert_eq!(
        unqual_wl.hint.as_deref(),
        Some("qualify as [[beta:beta-only]]")
    );
    // An installed binary comes without the source checkout's `scripts/`.
    for finding in &full.findings {
        let hint = finding.hint.as_deref().unwrap_or_default();
        assert!(!hint.contains("scripts/"), "{hint}");
    }

    let ambig = full
        .findings
        .iter()
        .find(|f| f.id.as_deref() == Some("a-1") && f.message.contains("shared-slug"))
        .unwrap();
    assert_eq!(
        ambig.classification,
        Some(BrokenLinkClassification::AmbiguousCrossKb)
    );
    assert_eq!(ambig.target_kb, None);
    assert_eq!(ambig.candidate_kbs, vec!["beta", "gamma"]);

    let Outcome::Lint(limited) = engine
        .execute(Request::Lint(LintRequest {
            rules: vec!["broken_link".to_owned()],
            limit: Some(2),
            summary: true,
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert!(limited.truncated);
    assert!(limited.summary);
    assert_eq!(limited.findings.len(), 2);
    assert_eq!(limited.error_count, 11);
    assert_eq!(limited.broken_links, full.broken_links);
    assert_eq!(limited.per_kb, full.per_kb);
}

#[test]
fn lint_broken_link_respects_authz() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("lint-lib");
    let cache = tmp.path().join("cache");
    let _engine = seed_lint_triage_corpus(&src, &cache);

    let scoped_engine = Engine::new(&src)
        .with_cache_dir(&cache)
        .with_authorizer(Arc::new(AlphaBetaOnlyAuth));
    let Outcome::Lint(scoped_lint) = scoped_engine
        .execute(Request::Lint(LintRequest {
            rules: vec!["broken_link".to_owned()],
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert!(!scoped_lint.per_kb.contains_key("gamma"));
    let hidden_gamma = scoped_lint
        .findings
        .iter()
        .find(|f| f.id.as_deref() == Some("a-2") && f.message.contains("gamma-only"))
        .unwrap();
    assert_eq!(
        hidden_gamma.classification,
        Some(BrokenLinkClassification::Missing)
    );
}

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
