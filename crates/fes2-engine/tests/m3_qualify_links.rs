#![allow(clippy::unwrap_used)]

#[path = "m3_qualify_links_edge/mod.rs"]
mod edge_cases;

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    BrokenLinkClassification, Capability, InitRequest, InitTemplate, LintRequest, MigrateRequest,
    Outcome, Principal, Request,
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

    // Local + sibling targets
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

    // Ignored file + non-entry asset to verify migrate copy/ignore preservation
    std::fs::create_dir_all(alpha.join("datasets")).unwrap();
    std::fs::write(
        alpha.join("datasets/ignored.md"),
        "---\nid: ignored\n---\n[[beta-only]]\n",
    )
    .unwrap();
    std::fs::write(alpha.join("README.md"), "Keep [[beta-only]] in README.\n").unwrap();

    // Entry with BOM + CRLF + comment + mixed wikilinks + code spans/fences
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

#[test]
fn migrate_qualify_cross_kb_links_dry_run_out_in_place_and_idempotency() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src-lib");
    let out = tmp.path().join("out-lib");
    let cache = tmp.path().join("cache");
    seed_multi_kb_corpus(&src, &cache);

    let a1_before = std::fs::read(src.join("alpha/a-1.md")).unwrap();
    let local_before = std::fs::read(src.join("alpha/alpha-local.md")).unwrap();

    let engine = Engine::new(&src).with_cache_dir(&cache);
    let Outcome::Migrate(dry) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            dry_run: true,
            qualify_cross_kb_links: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert!(dry.dry_run);
    assert!(dry.qualify_cross_kb_links);
    assert_eq!(dry.links_qualified, 5);
    assert_eq!(dry.links_ambiguous_skipped, 1);
    assert_eq!(dry.links_missing_skipped, 1);
    assert_eq!(dry.entries_migrated, 1);
    assert_eq!(dry.diffs.len(), 1);
    assert!(dry.diffs[0].contains("[[beta:beta-only]]"));
    assert!(dry.diffs[0].contains("[[beta:beta-only|Beta Alias]]"));
    assert!(dry.diffs[0].contains("[[beta:beta-only#Decision]]"));
    assert!(dry.diffs[0].contains("[[beta:beta-only^blk1]]"));
    assert!(dry.diffs[0].contains("[[beta:sub-doc|Sub]]"));
    assert_eq!(std::fs::read(src.join("alpha/a-1.md")).unwrap(), a1_before);
    assert!(!out.exists());

    // --out copies non-entry/ignored files and rewrites only unique bare cross-KB links
    let Outcome::Migrate(out_res) = engine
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
    assert_eq!(out_res.links_qualified, 5);
    assert_eq!(out_res.links_ambiguous_skipped, 1);
    assert_eq!(out_res.links_missing_skipped, 1);
    assert!(out.join("alpha/datasets/ignored.md").is_file());
    assert_eq!(
        std::fs::read_to_string(out.join("alpha/README.md")).unwrap(),
        "Keep [[beta-only]] in README.\n"
    );

    let a1_after = std::fs::read(out.join("alpha/a-1.md")).unwrap();
    assert!(a1_after.starts_with(&[0xEF, 0xBB, 0xBF]));
    let a1_str = std::str::from_utf8(&a1_after[3..]).unwrap();
    assert!(a1_str.contains("# Preserve YAML comment\r\n"));
    assert!(a1_str.contains("Local [[alpha-local]] and qualified [[beta:beta-only]].\r\n"));
    assert!(a1_str.contains("[[beta:beta-only]], [[beta:beta-only|Beta Alias]], [[beta:beta-only#Decision]], [[beta:beta-only^blk1]], [[beta:sub-doc|Sub]].\r\n"));
    assert!(a1_str.contains("Ambiguous [[shared-slug]] and missing [[truly-missing]].\r\n"));
    assert!(a1_str.contains("Code span `[[beta-only]]` untouched.\r\n"));
    assert!(a1_str.contains("```\r\n[[beta-only]]\r\n```\r\n"));

    // Second run --in-place on `out` is completely idempotent
    let Outcome::Migrate(idem) = Engine::new(&out)
        .execute(Request::Migrate(MigrateRequest {
            source: out.clone(),
            in_place: true,
            force: true,
            qualify_cross_kb_links: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(idem.links_qualified, 0);
    assert_eq!(idem.entries_migrated, 0);
    assert!(idem.diffs.is_empty());
    assert!(idem.qualified_links.is_empty());
    assert_eq!(std::fs::read(out.join("alpha/a-1.md")).unwrap(), a1_after);
    assert_eq!(
        std::fs::read(out.join("alpha/alpha-local.md")).unwrap(),
        local_before
    );

    // Verify in-place mode directly on `src` too
    let Outcome::Migrate(inp) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            in_place: true,
            force: true,
            qualify_cross_kb_links: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(inp.links_qualified, 5);
    assert_eq!(std::fs::read(src.join("alpha/a-1.md")).unwrap(), a1_after);
}

#[test]
fn migrate_pin_ids_plus_qualify_cross_kb_links_works_across_kbs() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("pin-qualify");
    std::fs::create_dir_all(src.join("alpha")).unwrap();
    std::fs::create_dir_all(src.join("beta")).unwrap();
    std::fs::write(src.join("alpha/kb.yaml"), "name: alpha\n").unwrap();
    std::fs::write(src.join("beta/kb.yaml"), "name: beta\n").unwrap();
    std::fs::write(
        src.join("alpha/a.md"),
        "---\ntitle: Alpha\ntype: note\n---\n\nSee [[beta-target|Target]].\n",
    )
    .unwrap();
    std::fs::write(
        src.join("beta/beta-target.md"),
        "# Beta Target\n\nPlain body.\n",
    )
    .unwrap();

    let Outcome::Migrate(res) = Engine::new(&src)
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            in_place: true,
            force: true,
            pin_ids: true,
            qualify_cross_kb_links: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(res.ids_pinned, 2);
    assert_eq!(res.links_qualified, 1);
    let a_raw = std::fs::read_to_string(src.join("alpha/a.md")).unwrap();
    assert!(a_raw.contains("id: a\n"));
    assert!(a_raw.contains("See [[beta:beta-target|Target]].\n"));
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
    assert!(unqual_wl.hint.as_deref().is_some_and(
        |h| h.contains("[[beta:beta-only]]") && h.contains("--qualify-cross-kb-links")
    ));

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
fn lint_broken_link_respects_authz_and_roundtrips_with_migrate() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("lint-lib");
    let cache = tmp.path().join("cache");
    let engine = seed_lint_triage_corpus(&src, &cache);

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

    engine
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            in_place: true,
            force: true,
            qualify_cross_kb_links: true,
            ..MigrateRequest::default()
        }))
        .unwrap();
    let Outcome::Lint(after_mig) = engine
        .execute(Request::Lint(LintRequest {
            rules: vec!["broken_link".to_owned()],
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(after_mig.broken_links.unqualified_cross_kb, 1);
    assert!(after_mig.findings.iter().all(|f| {
        !f.message.contains("wikilink")
            || f.classification != Some(BrokenLinkClassification::UnqualifiedCrossKb)
    }));
}
