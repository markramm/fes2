#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{MetaInlineRequest, MigrateRequest, Outcome, PatchOp, PatchRequest, Request};
use serde_json::json;
use tempfile::TempDir;

const KB_YAML: &str = r#"version: 1
meta_format_version: 1
name: editorial
types:
  report:
    dir: reports
    meta_fields:
      - verdicts
      - schedule.review_due
      - sources[].verified
      - claims[].outcome
    fields:
      sources:
        type: list
      claims:
        type: list
      schedule:
        type: object
      verdicts:
        type: list
"#;

const INITIAL_REPORT: &str = r#"---
# Preserve editorial header comment
id: r-inline
type: report
title: Wave D Block YAML Inline
verdicts:
  - reviewer: agent:factcheck
    verdict: verified
schedule:
  cadence: quarterly
  review_due: "2026-12-31"
sources:
  - url: https://example.gov/filing/1
    title: Primary Filing
    verified: true
claims:
  - id: c1
    assertion: Obligated $13M across 14 sites.
    outcome: supported
---

# Wave D Block YAML Inline

Report prose body.
"#;

#[test]
fn migrate_inline_and_patch_emit_readable_block_yaml_without_json_blobs() {
    let tmp = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let src = tmp.path().join("src-kb");
    let extracted = tmp.path().join("extracted-kb");
    let inlined_out = tmp.path().join("inlined-kb");

    std::fs::create_dir_all(src.join("reports")).unwrap();
    std::fs::write(src.join("kb.yaml"), KB_YAML).unwrap();
    std::fs::write(src.join("reports/r-inline.md"), INITIAL_REPORT).unwrap();

    let engine = Engine::new(tmp.path()).with_cache_dir(cache.path());
    let Outcome::Migrate(_) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            out: Some(extracted.clone()),
            ..Default::default()
        }))
        .unwrap()
    else {
        return;
    };

    // 1. `fes migrate --inline` back to a destination KB emits multi-line block YAML, zero JSON blobs.
    let Outcome::Migrate(mig_inline) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: extracted.clone(),
            out: Some(inlined_out.clone()),
            inline: true,
            ..Default::default()
        }))
        .unwrap()
    else {
        return;
    };
    assert_eq!(mig_inline.entries_migrated, 1);
    let migrated_md = std::fs::read_to_string(inlined_out.join("reports/r-inline.md")).unwrap();
    assert!(
        !migrated_md.contains("{\""),
        "migrate --inline must emit block YAML without single-line JSON:\n{migrated_md}"
    );
    assert!(migrated_md.contains("# Preserve editorial header comment\n"));
    assert!(migrated_md
        .contains("verdicts:\n  - reviewer: \"agent:factcheck\"\n    verdict: verified\n"));
    assert!(migrated_md.contains("claims:\n  - assertion: Obligated $13M across 14 sites.\n    id: c1\n    outcome: supported\n"));
    assert!(migrated_md.contains("schedule:\n  cadence: quarterly\n  review_due: \"2026-12-31\"\n"));
    let migrated_parsed = fes2_patch::parse_entry(&migrated_md).unwrap();
    assert_eq!(
        migrated_parsed.fields["schedule"]["review_due"],
        json!("2026-12-31")
    );
    assert_eq!(
        migrated_parsed.fields["sources"][0]["verified"],
        json!(true)
    );
    assert_eq!(
        migrated_parsed.fields["claims"][0]["outcome"],
        json!("supported")
    );

    // 2. `fes meta inline` + `fes patch` on extracted KB also emit block YAML and preserve sibling items.
    let extracted_engine = Engine::new(&extracted).with_cache_dir(cache.path());
    extracted_engine
        .execute(Request::MetaInline(MetaInlineRequest::default()))
        .unwrap();
    extracted_engine
        .execute(Request::Patch(PatchRequest {
            id: "r-inline".into(),
            kb: Some("editorial".into()),
            ops: vec![PatchOp::Append {
                field: "claims".into(),
                value: json!({"id": "c2", "assertion": "Option years remain unfunded."}),
            }],
            ..Default::default()
        }))
        .unwrap();

    let final_md = std::fs::read_to_string(extracted.join("reports/r-inline.md")).unwrap();
    assert!(
        !final_md.contains("{\""),
        "patched + inlined entry must contain zero minified JSON blobs:\n{final_md}"
    );
    assert!(final_md.contains("  - assertion: Option years remain unfunded.\n    id: c2\n"));
    assert_eq!(
        fes2_patch::parse_entry(&final_md).unwrap().fields["claims"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
