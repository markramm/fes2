//! Convert & inline vector runners for `meta_format_conformance`.

use fes2_engine::{extract_declared_meta_from_markdown, inline_entry_markdown, Engine};
use fes2_model::{
    parse_and_validate_meta_field_list, ErrorCode, FieldType, KbSchema, MigrateRequest, Outcome,
    PatchOp, PatchRequest, Request,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

pub fn parse_frontmatter_json(md: &str) -> BTreeMap<String, Value> {
    let body = md
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .map(|(fm, _)| fm)
        .expect("markdown frontmatter");
    let yaml_val: serde_yaml::Value = serde_yaml::from_str(body).expect("parse yaml");
    let json_val = fes2_model::yaml_value_to_jcs_json(&yaml_val).expect("yaml to json");
    json_val
        .as_object()
        .expect("frontmatter map")
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub fn run_convert_vector(val: &Value) {
    match val["id"].as_str().expect("id") {
        "convert-declarations-and-refusals" => run_convert_declarations(val),
        "convert-move-only-declared-and-priority" => run_convert_move_only_and_priority(val),
        "convert-bounded-writeback" => run_convert_bounded_writeback(val),
        other => panic!("unexpected convert vector id: {other}"),
    }
}

fn run_convert_declarations(val: &Value) {
    let valid: Vec<String> =
        serde_json::from_value(val["input"]["valid_declarations"].clone()).expect("valid");
    let parsed =
        parse_and_validate_meta_field_list("conformance", &valid).expect("valid decls accepted");
    assert_eq!(parsed.len(), valid.len());
    let yaml = format!(
        "version: 1\nmeta_format_version: 1\nname: demo\ntypes:\n  report:\n    dir: reports\n    meta_fields:\n{}\n",
        valid
            .iter()
            .map(|d| format!("      - {d}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let schema = KbSchema::parse_yaml(&yaml).expect("schema parses on version: 1");
    assert_eq!(
        schema.version,
        val["expected"]["schema_version_unchanged"]
            .as_u64()
            .expect("version") as u32
    );

    let invalid: Vec<String> =
        serde_json::from_value(val["input"]["invalid_declarations"].clone()).expect("invalid");
    for bad in invalid {
        let err = parse_and_validate_meta_field_list("conformance", std::slice::from_ref(&bad))
            .expect_err(&format!("expected refusal for '{bad}'"));
        assert_eq!(
            err.code,
            ErrorCode::SchemaMismatch,
            "expected SCHEMA_MISMATCH for '{bad}', got {:?}",
            err.code
        );
        assert!(
            err.message.contains("meta_fields"),
            "error message for '{bad}' must mention meta_fields: {}",
            err.message
        );
    }
}

fn run_convert_move_only_and_priority(val: &Value) {
    let tmp = TempDir::new().expect("tmp");
    let cache = TempDir::new().expect("cache");
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    std::fs::create_dir_all(src.join("tasks")).expect("mkdir src");
    let entry_raw = val["input"]["entry_without_declared_meta"]
        .as_str()
        .expect("entry_without_declared_meta");
    std::fs::write(src.join("tasks/task-1.md"), entry_raw).expect("write task");

    let engine = Engine::new(tmp.path()).with_cache_dir(cache.path());
    let Outcome::Migrate(mig) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(dst.clone()),
            ..Default::default()
        }))
        .expect("migrate succeeds")
    else {
        panic!("expected Migrate");
    };
    assert_eq!(
        mig.moved_fields.values().sum::<usize>(),
        val["expected"]["without_declared_moved_count"]
            .as_u64()
            .expect("count") as usize
    );
    let copied = std::fs::read_to_string(dst.join("tasks/task-1.md")).expect("read copied");
    assert_eq!(copied, entry_raw, "untouched entry bytes must be identical");
    let synth_yaml = std::fs::read_to_string(dst.join("kb.yaml")).expect("read synth kb.yaml");
    let synth = KbSchema::parse_yaml(&synth_yaml).expect("parse synth kb.yaml");
    assert_eq!(
        synth.version,
        val["expected"]["schema_version"].as_u64().expect("v") as u32
    );
    assert_eq!(
        val["expected"]["priority_field_type"].as_str(),
        Some("number")
    );
    assert_eq!(
        synth.types["task"].fields["priority"].field_type,
        FieldType::Number
    );
    assert!(
        !mig.rare_fields.is_empty(),
        "expected rare_fields reported for single-entry KB"
    );

    let declared: Vec<String> =
        serde_json::from_value(val["input"]["declared_meta_fields"].clone()).expect("decl");
    let decls = parse_and_validate_meta_field_list("conformance", &declared).expect("valid decls");
    let rich_raw = val["input"]["entry_with_declared_meta"]
        .as_str()
        .expect("rich");
    let rich_fm = parse_frontmatter_json(rich_raw);
    let extracted =
        extract_declared_meta_from_markdown("dossier-1", "dossier", rich_raw, &rich_fm, &decls)
            .expect("extract declared");
    let cleaned_str = String::from_utf8(extracted.cleaned_bytes).expect("utf8");
    let fm = parse_frontmatter_json(&cleaned_str);
    for removed in val["expected"]["with_declared_removed_whole_keys"]
        .as_array()
        .expect("removed")
    {
        let k = removed.as_str().expect("k");
        assert!(!fm.contains_key(k), "expected whole key '{k}' removed");
    }
    for kept in val["expected"]["with_declared_kept_frontmatter_keys"]
        .as_array()
        .expect("kept")
    {
        let k = kept.as_str().expect("k");
        assert!(fm.contains_key(k), "expected key '{k}' kept in frontmatter");
    }
    let exp_moved: BTreeMap<String, usize> =
        serde_json::from_value(val["expected"]["with_declared_moved_fields"].clone())
            .expect("exp_moved");
    assert_eq!(extracted.moved_counts, exp_moved);
}

fn run_convert_bounded_writeback(val: &Value) {
    let tmp = TempDir::new().expect("tmp");
    let cache = TempDir::new().expect("cache");
    let kb_dir = tmp.path().join("demo");
    std::fs::create_dir_all(kb_dir.join("reports")).expect("mkdir");
    let mf: Vec<String> =
        serde_json::from_value(val["input"]["meta_fields"].clone()).expect("meta_fields");
    let kb_yaml = format!(
        "version: 1\nmeta_format_version: 1\nname: demo\ntypes:\n  report:\n    dir: reports\n    meta_fields:\n{}\n    fields:\n      sources:\n        type: list\n      claims:\n        type: list\n",
        mf.iter()
            .map(|m| format!("      - {m}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml).expect("write kb.yaml");
    std::fs::write(
        kb_dir.join("reports/case-1.md"),
        val["input"]["initial_entry"].as_str().expect("initial"),
    )
    .expect("write initial");

    let engine = Engine::new(&kb_dir).with_cache_dir(cache.path());
    verify_bounded_writeback_preserve_and_stale(&engine, &kb_dir, val);
    verify_bounded_writeback_refusals_and_remove(&engine, &kb_dir, val);
}

fn verify_bounded_writeback_preserve_and_stale(engine: &Engine, kb_dir: &Path, val: &Value) {
    engine
        .execute(Request::Patch(PatchRequest {
            id: "case-1".into(),
            kb: Some("demo".into()),
            ops: vec![PatchOp::Set {
                field: "sources".into(),
                value: val["input"]["unchanged_sources_set"].clone(),
            }],
            ..Default::default()
        }))
        .expect("unchanged set preserves split keys");
    let after_unchanged = std::fs::read_to_string(kb_dir.join("reports/case-1.md")).expect("read");
    assert_eq!(
        after_unchanged.contains("verified: true"),
        val["expected"]["unchanged_preserves_verified"]
            .as_bool()
            .expect("unchanged_preserves_verified"),
        "expected split key preserved:\n{after_unchanged}"
    );

    let Outcome::Write(patch_out) = engine
        .execute(Request::Patch(PatchRequest {
            id: "case-1".into(),
            kb: Some("demo".into()),
            ops: vec![PatchOp::Set {
                field: "claims".into(),
                value: val["input"]["changed_claims_set"].clone(),
            }],
            ..Default::default()
        }))
        .expect("changed claim succeeds with stale warning")
    else {
        panic!("expected Write");
    };
    assert_eq!(
        !patch_out.warnings.is_empty(),
        val["expected"]["changed_claim_emits_stale_warning"]
            .as_bool()
            .expect("changed_claim_emits_stale_warning"),
        "expected stale warning"
    );
}

fn verify_bounded_writeback_refusals_and_remove(engine: &Engine, kb_dir: &Path, val: &Value) {
    let missing_err = engine
        .execute(Request::Patch(PatchRequest {
            id: "case-1".into(),
            kb: Some("demo".into()),
            ops: vec![PatchOp::Set {
                field: "sources".into(),
                value: val["input"]["missing_item_sources_set"].clone(),
            }],
            ..Default::default()
        }))
        .expect_err("missing item refused");
    assert_eq!(
        missing_err.code.as_str(),
        val["expected"]["missing_item_error_code"]
            .as_str()
            .expect("missing_item_error_code")
    );

    let dup_err = engine
        .execute(Request::Patch(PatchRequest {
            id: "case-1".into(),
            kb: Some("demo".into()),
            ops: vec![PatchOp::Set {
                field: "sources".into(),
                value: val["input"]["duplicate_key_sources_set"].clone(),
            }],
            ..Default::default()
        }))
        .expect_err("duplicate key refused");
    assert_eq!(
        dup_err.code.as_str(),
        val["expected"]["duplicate_key_error_code"]
            .as_str()
            .expect("duplicate_key_error_code")
    );

    let remove_key = val["input"]["escape_hatch_remove_key"]
        .as_str()
        .expect("remove key");
    engine
        .execute(Request::Patch(PatchRequest {
            id: "case-1".into(),
            kb: Some("demo".into()),
            ops: vec![PatchOp::Remove {
                field: "sources".into(),
                value: Value::String(remove_key.to_owned()),
            }],
            ..Default::default()
        }))
        .expect("item-level remove escape hatch succeeds");
    let final_md = std::fs::read_to_string(kb_dir.join("reports/case-1.md")).expect("read");
    let final_fm = parse_frontmatter_json(&final_md);
    assert_eq!(
        final_fm["sources"].as_array().expect("sources").len(),
        val["expected"]["escape_hatch_remaining_source_count"]
            .as_u64()
            .expect("count") as usize
    );
}

pub fn run_inline_vector(val: &Value) {
    let raw_decls: Vec<String> =
        serde_json::from_value(val["input"]["declared_meta_fields"].clone()).expect("decls");
    let decls = parse_and_validate_meta_field_list("conformance", &raw_decls).expect("valid decls");
    for entry in val["input"]["entries"].as_array().expect("entries") {
        let id = entry["id"].as_str().expect("id");
        let original = entry["markdown"].as_str().expect("markdown");
        let orig_fm = parse_frontmatter_json(original);
        let extracted =
            extract_declared_meta_from_markdown(id, "report", original, &orig_fm, &decls)
                .expect("extract");
        let cleaned_str = String::from_utf8(extracted.cleaned_bytes).expect("utf8");
        if id == "plain-entry" {
            assert_eq!(cleaned_str, original, "plain entry must be byte-identical");
            assert!(extracted.meta_records.is_empty());
        }
        let inlined = inline_entry_markdown(id, &cleaned_str, &extracted.meta_records, &decls)
            .expect("inline");
        assert_eq!(
            parse_frontmatter_json(&inlined.content),
            orig_fm,
            "extract->inline roundtrip frontmatter mismatch for '{id}'"
        );
    }
}
