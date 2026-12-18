//! Integration tests for M3.x case-folded wikilink resolution against lowercased/pinned IDs.

use fes2_engine::Engine;
use fes2_model::{LintRequest, NeighborsRequest, Outcome, Request};
use std::path::Path;
use tempfile::TempDir;

fn seed_case_folded_library(lib_root: &Path) -> std::io::Result<()> {
    let alpha = lib_root.join("alpha");
    let beta = lib_root.join("beta");
    std::fs::create_dir_all(alpha.join("notes"))?;
    std::fs::create_dir_all(beta.join("docs"))?;

    std::fs::write(
        lib_root.join(".fes2-library.toml"),
        "library = \"demo\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )?;
    std::fs::write(
        alpha.join("kb.yaml"),
        "version: 1\nname: alpha\ntypes:\n  note:\n    dir: notes\n",
    )?;
    std::fs::write(
        beta.join("kb.yaml"),
        "version: 1\nname: beta\ntypes:\n  note:\n    dir: docs\n",
    )?;
    std::fs::write(
        alpha.join("notes/target-alpha.md"),
        "---\nid: mixedcase-id\ntitle: Target Alpha\ntype: note\n---\n\nAlpha target body.\n",
    )?;
    std::fs::write(
        beta.join("docs/target-beta.md"),
        "---\nid: beta-mixed-id\ntitle: Target Beta\ntype: note\n---\n\nBeta target body.\n",
    )?;
    std::fs::write(
        alpha.join("notes/source.md"),
        concat!(
            "---\n",
            "id: source-note\n",
            "title: Source Note\n",
            "type: note\n",
            "---\n\n",
            "Links: [[MixedCase-ID]], [[notes/MixedCase-ID]], [[beta:Beta-Mixed-ID]], and [[beta:docs/Target-Beta.md]].\n",
        ),
    )?;
    Ok(())
}

#[test]
fn mixed_case_wikilinks_resolve_case_folded_in_lint_and_neighbors() {
    let tmp = TempDir::new().expect("tempdir");
    let cache = TempDir::new().expect("cache");
    let lib_root = tmp.path().join("lib");
    seed_case_folded_library(&lib_root).expect("seed library");

    let engine = Engine::new(&lib_root).with_cache_dir(cache.path());
    engine
        .execute(Request::Sync {
            kb: None,
            embed: false,
        })
        .expect("sync");

    let Outcome::Lint(lint) = engine
        .execute(Request::Lint(LintRequest {
            rules: vec!["broken_link".into()],
            ..LintRequest::default()
        }))
        .expect("lint")
    else {
        panic!("expected Lint outcome");
    };
    assert!(
        lint.findings.is_empty(),
        "expected zero broken_link findings for case-folded wikilinks, got: {:?}",
        lint.findings
    );

    let Outcome::Neighbors(out_nb) = engine
        .execute(Request::Neighbors(NeighborsRequest {
            id: "source-note".into(),
            kb: Some("alpha".into()),
            direction: Some("out".into()),
            depth: Some(1),
            ..NeighborsRequest::default()
        }))
        .expect("outgoing neighbors")
    else {
        panic!("expected Neighbors outcome");
    };
    let resolved_targets: Vec<(&str, &str, bool)> = out_nb
        .edges
        .iter()
        .map(|e| (e.kb.as_str(), e.id.as_str(), e.resolved))
        .collect();
    assert!(
        resolved_targets.contains(&("alpha", "mixedcase-id", true)),
        "missing resolved local case-folded edge: {resolved_targets:?}"
    );
    assert!(
        resolved_targets.contains(&("beta", "beta-mixed-id", true)),
        "missing resolved cross-KB case-folded edge: {resolved_targets:?}"
    );

    for (kb, target_id) in [("alpha", "mixedcase-id"), ("beta", "beta-mixed-id")] {
        let Outcome::Neighbors(in_nb) = engine
            .execute(Request::Neighbors(NeighborsRequest {
                id: target_id.into(),
                kb: Some(kb.into()),
                direction: Some("in".into()),
                depth: Some(1),
                ..NeighborsRequest::default()
            }))
            .expect("incoming neighbors")
        else {
            panic!("expected Neighbors outcome");
        };
        assert!(
            in_nb
                .edges
                .iter()
                .any(|e| e.kb == "alpha" && e.id == "source-note" && e.resolved),
            "expected incoming edge from alpha:source-note on {kb}:{target_id}, got: {:?}",
            in_nb.edges
        );
    }
}
