#![allow(clippy::unwrap_used, clippy::panic)]
//! Parameterless `fes orient <profile>`: static profiles run without an entry ID; profiles that
//! interpolate `{id}` (or walk the graph from the focal entry) still demand one.

use fes2_engine::Engine;
use fes2_model::{CreateRequest, ErrorCode, OrientRequest, Outcome, Request};
use std::collections::BTreeMap;
use tempfile::TempDir;

const YAML: &str = r#"version: 2
name: primer-kb
types:
  note:
    fields: {}
orient_profiles:
  primer:
    budget_words: 400
    sections:
      - name: charter
        source: entry
        id: "charter"
      - name: house_rules
        source: file
        path: "docs/rules.md#Rules"
  focal:
    budget_words: 400
    sections:
      - name: self
        source: entry
        id: "{id}"
  nested_path:
    budget_words: 400
    sections:
      - name: static_part
        source: entry
        id: "charter"
      - name: per_entry_doc
        source: file
        path: "docs/{id}.md"
  graph:
    budget_words: 400
    sections:
      - name: neighbours
        source: refs
        follow: [related]
  charter:
    budget_words: 400
    sections:
      - name: only
        source: entry
        id: "charter"
"#;

fn engine(tmp: &TempDir) -> Engine {
    let kb = tmp.path().join("kb");
    std::fs::create_dir_all(kb.join("docs")).unwrap();
    std::fs::write(kb.join("kb.yaml"), YAML).unwrap();
    std::fs::write(
        kb.join("docs/rules.md"),
        "# Docs\n\n## Rules\n\nAlways run lint before commit.\n",
    )
    .unwrap();
    let engine = Engine::new(&kb).with_cache_dir(tmp.path().join("cache"));
    for id in ["charter", "n-1"] {
        engine
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "note".into(),
                id: Some(id.into()),
                title: format!("Title {id}"),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::new(),
                body: format!("Body of {id}."),
                dry_run: false,
            }))
            .unwrap();
    }
    engine
}

fn orient(
    engine: &Engine,
    req: OrientRequest,
) -> Result<fes2_model::OrientOutcome, fes2_model::FesError> {
    let Outcome::Orient(o) = engine.execute(Request::Orient(req))? else {
        panic!("expected Orient outcome");
    };
    Ok(*o)
}

fn profile_only(name: &str) -> OrientRequest {
    OrientRequest {
        profile: Some(name.into()),
        ..OrientRequest::default()
    }
}

#[test]
fn static_profile_runs_without_entry_id() {
    let tmp = TempDir::new().unwrap();
    let e = engine(&tmp);
    let out = orient(&e, profile_only("primer")).unwrap();
    assert_eq!(out.profile.as_deref(), Some("primer"));
    assert!(out.focal_entry.is_none());
    assert!(out.lease.is_none());
    assert_eq!(out.sections["charter"][0].id, "charter");
    let snip = out.sections["house_rules"][0].snippet.as_deref().unwrap();
    assert!(snip.contains("Always run lint"), "{snip}");
}

#[test]
fn static_profile_honors_budget_override() {
    let tmp = TempDir::new().unwrap();
    let e = engine(&tmp);
    let mut req = profile_only("primer");
    req.budget_words = Some(1);
    let out = orient(&e, req).unwrap();
    assert!(
        out.sections.len() < 2 || !out.left_out.is_empty(),
        "1-word budget must trim something: {out:?}"
    );
}

#[test]
fn id_dependent_profiles_still_require_an_entry_id() {
    let tmp = TempDir::new().unwrap();
    let e = engine(&tmp);
    for (name, section) in [
        ("focal", "self"),
        ("nested_path", "per_entry_doc"),
        ("graph", "neighbours"),
    ] {
        let err = orient(&e, profile_only(name)).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "{name}");
        assert!(
            err.message.contains("requires an entry ID"),
            "{}",
            err.message
        );
        assert!(err.message.contains(section), "{}", err.message);
    }
}

#[test]
fn profile_with_id_still_works_and_entry_id_wins_over_profile_name() {
    let tmp = TempDir::new().unwrap();
    let e = engine(&tmp);
    let mut req = profile_only("focal");
    req.id = Some("n-1".into());
    let out = orient(&e, req).unwrap();
    assert_eq!(out.focal_entry.unwrap().id, "n-1");
    // `charter` is both an entry ID and a static profile name: the entry keeps precedence.
    let out = orient(&e, profile_only("charter")).unwrap();
    assert_eq!(out.focal_entry.unwrap().id, "charter");
}

#[test]
fn static_profile_rejects_claim_and_cold_copy_without_entry() {
    let tmp = TempDir::new().unwrap();
    let e = engine(&tmp);
    let mut claim = profile_only("primer");
    claim.claim_worker = Some("w1".into());
    let err = orient(&e, claim).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    assert!(err.message.contains("--claim"), "{}", err.message);
    let mut cold = profile_only("primer");
    cold.cold_copy = true;
    let err = orient(&e, cold).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
}

#[test]
fn unknown_name_stays_not_found() {
    let tmp = TempDir::new().unwrap();
    let e = engine(&tmp);
    let err = orient(&e, profile_only("nope")).unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
}

#[test]
fn pack_key_lints_with_zero_unknown_schema_key_and_other_keys_still_warn() {
    use fes2_model::LintRequest;
    for (extra, expect_unknown) in [
        (
            "pack:\n  name: seam-reference\n  version: 1.4.0\n  covers_version: \"2.1\"\n  freshness_days: 90\n",
            false,
        ),
        ("pack: { name: p }\nsomething_else: 1\n", true),
    ] {
        let tmp = TempDir::new().unwrap();
        let kb = tmp.path().join("kb");
        std::fs::create_dir_all(&kb).unwrap();
        std::fs::write(
            kb.join("kb.yaml"),
            format!("version: 2\nname: seam\n{extra}types:\n  note:\n    fields: {{}}\n"),
        )
        .unwrap();
        let engine = Engine::new(&kb).with_cache_dir(tmp.path().join("cache"));
        let Outcome::Lint(lint) = engine
            .execute(Request::Lint(LintRequest::default()))
            .unwrap()
        else {
            panic!("expected Lint");
        };
        let unknown: Vec<_> = lint
            .findings
            .iter()
            .filter(|f| f.rule == "unknown_schema_key")
            .collect();
        assert_eq!(unknown.len(), usize::from(expect_unknown), "{lint:?}");
        if expect_unknown {
            assert!(unknown[0].message.contains("something_else"));
            assert!(!unknown[0].message.contains("pack"));
        }
    }
}

#[test]
fn static_profile_runs_from_index_without_entry_id() {
    let tmp = TempDir::new().unwrap();
    let e = engine(&tmp);
    let mut req = profile_only("primer");
    req.from_index = true;
    let out = orient(&e, req).unwrap();
    assert!(out.from_index && out.focal_entry.is_none());
    assert_eq!(out.sections["charter"][0].id, "charter");
}
