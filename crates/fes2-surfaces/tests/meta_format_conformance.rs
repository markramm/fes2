#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Shared conformance runner for `tests/conformance/meta/{filename,parse,rebuild,convert,inline}/*.json`.
//!
//! Loads every JSON vector file across all 5 classes, asserts `format_version == CURRENT_META_FORMAT_VERSION`,
//! and runs each case against FeS2's real `fes2-model` and `fes2-engine` implementations.

use fes2_engine::{extract_declared_meta_from_markdown, inline_entry_markdown, Engine};
use fes2_model::{
    decode_direct_meta_filename_str, encode_meta_filename_str, meta_filenames_collide_ci,
    parse_and_validate_meta_field_list, parse_meta_jsonl_tolerant, rebuild_meta_fields, ErrorCode,
    FieldType, GetRequest, KbSchema, MetaRecord, MigrateRequest, Outcome, PatchOp, PatchRequest,
    Request, CURRENT_META_FORMAT_VERSION,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn vectors_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("tests/conformance/meta")
}

fn load_class_vectors(class: &str) -> Vec<(PathBuf, Value)> {
    let dir = vectors_root().join(class);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read dir {}: {e}", dir.display()))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "conformance class '{class}' must contain at least one JSON vector"
    );
    files
        .into_iter()
        .map(|p| {
            let raw = std::fs::read_to_string(&p)
                .unwrap_or_else(|e| panic!("read vector {}: {e}", p.display()));
            let val: Value = serde_json::from_str(&raw)
                .unwrap_or_else(|e| panic!("parse vector {}: {e}", p.display()));
            assert_eq!(
                val["format_version"].as_u64(),
                Some(u64::from(CURRENT_META_FORMAT_VERSION)),
                "vector {} must match CURRENT_META_FORMAT_VERSION",
                p.display()
            );
            (p, val)
        })
        .collect()
}

fn parse_frontmatter_json(md: &str) -> BTreeMap<String, Value> {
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

fn run_filename_vector(val: &Value) {
    if let Some(pairs) = val["input"]["pairs"].as_array() {
        let expected = val["expected"]["pairs"].as_array().expect("expected pairs");
        assert_eq!(pairs.len(), expected.len());
        for (inp, exp) in pairs.iter().zip(expected.iter()) {
            let a = inp["id_a"].as_str().expect("id_a");
            let b = inp["id_b"].as_str().expect("id_b");
            let fa = encode_meta_filename_str(a);
            let fb = encode_meta_filename_str(b);
            assert_eq!(fa, exp["filename_a"].as_str().expect("filename_a"));
            assert_eq!(fb, exp["filename_b"].as_str().expect("filename_b"));
            assert_eq!(
                meta_filenames_collide_ci(&fa, &fb),
                exp["case_insensitive_collision"]
                    .as_bool()
                    .expect("case_insensitive_collision"),
                "ci collision mismatch for {a} vs {b}"
            );
        }
        return;
    }

    let cases = val["input"]["cases"].as_array().expect("input cases");
    let expected = val["expected"]["cases"].as_array().expect("expected cases");
    assert_eq!(cases.len(), expected.len());
    for (inp, exp) in cases.iter().zip(expected.iter()) {
        let entry_id = if let Some(s) = inp["entry_id"].as_str() {
            s.to_owned()
        } else {
            let ch = inp["repeat_char"].as_str().expect("repeat_char");
            let count = inp["repeat_count"].as_u64().expect("repeat_count") as usize;
            ch.repeat(count)
        };
        let encoded = encode_meta_filename_str(&entry_id);
        let expect_hashed = exp["hashed"].as_bool().expect("hashed");
        assert_eq!(encoded.contains("--h"), expect_hashed, "id={entry_id}");
        if let Some(exp_name) = exp["filename"].as_str() {
            assert_eq!(encoded, exp_name, "filename mismatch for {entry_id}");
        }
        if let Some(exp_len) = exp["filename_len"].as_u64() {
            assert_eq!(
                encoded.len(),
                exp_len as usize,
                "len mismatch for {entry_id}"
            );
        }
        if let Some(exp_max) = exp["max_filename_len"].as_u64() {
            assert!(
                encoded.len() <= exp_max as usize,
                "len {} > {} for {entry_id}",
                encoded.len(),
                exp_max
            );
        }
        if let Some(exp_suffix) = exp["hash_suffix"].as_str() {
            assert!(
                encoded.ends_with(exp_suffix),
                "encoded '{encoded}' did not end with '{exp_suffix}'"
            );
        }
        let decoded = decode_direct_meta_filename_str(&encoded).ok();
        let expected_roundtrip = exp["roundtrip_id"].as_str().map(ToOwned::to_owned);
        assert_eq!(
            decoded, expected_roundtrip,
            "roundtrip mismatch for {entry_id}"
        );
    }
}

fn run_parse_vector(val: &Value) {
    match val["id"].as_str().expect("id") {
        "parse-valid-and-malformed-skip" | "parse-delete-boundary" => run_parse_jsonl_vector(val),
        "parse-unknown-meta-format-version" => run_parse_unknown_version_vector(val),
        "parse-l0-without-dot-kb" => run_parse_l0_vector(val),
        other => panic!("unexpected parse vector id: {other}"),
    }
}

fn run_parse_jsonl_vector(val: &Value) {
    let id = val["id"].as_str().expect("id");
    let jsonl = val["input"]["jsonl"].as_str().expect("jsonl");
    let parsed = parse_meta_jsonl_tolerant(jsonl);
    let all_ids: Vec<&str> = parsed.all_records.iter().map(|r| r.id.as_str()).collect();
    let active_ids: Vec<&str> = parsed
        .active_records
        .iter()
        .map(|r| r.id.as_str())
        .collect();
    let skipped: Vec<u64> = parsed
        .skipped_lines
        .iter()
        .map(|s| s.line_number as u64)
        .collect();
    if let Some(exp_all_arr) = val["expected"]["all_ids"].as_array() {
        let exp_all: Vec<&str> = exp_all_arr
            .iter()
            .map(|v| v.as_str().expect("str"))
            .collect();
        assert_eq!(all_ids, exp_all, "{id} all_ids");
    }
    let exp_active: Vec<&str> = val["expected"]["active_ids"]
        .as_array()
        .expect("active_ids")
        .iter()
        .map(|v| v.as_str().expect("str"))
        .collect();
    let exp_skipped: Vec<u64> = val["expected"]["skipped_line_numbers"]
        .as_array()
        .expect("skipped")
        .iter()
        .map(|v| v.as_u64().expect("u64"))
        .collect();
    assert_eq!(active_ids, exp_active, "{id} active_ids");
    assert_eq!(skipped, exp_skipped, "{id} skipped");
}

fn setup_parse_kb(val: &Value, entry_id: &str) -> (TempDir, TempDir, PathBuf) {
    let tmp = TempDir::new().expect("tmp");
    let cache = TempDir::new().expect("cache");
    let kb_dir = tmp.path().join("demo");
    std::fs::create_dir_all(kb_dir.join("notes")).expect("mkdir");
    std::fs::create_dir_all(kb_dir.join(".kb/meta")).expect("mkdir .kb/meta");
    std::fs::write(
        kb_dir.join("kb.yaml"),
        val["input"]["kb_yaml"].as_str().expect("kb_yaml"),
    )
    .expect("write kb.yaml");
    std::fs::write(
        kb_dir.join(format!("notes/{entry_id}.md")),
        val["input"]["entry_md"].as_str().expect("entry_md"),
    )
    .expect("write entry");
    std::fs::write(
        kb_dir.join(format!(".kb/meta/{entry_id}.jsonl")),
        val["input"]["meta_jsonl"].as_str().expect("meta_jsonl"),
    )
    .expect("write meta");
    (tmp, cache, kb_dir)
}

fn run_parse_unknown_version_vector(val: &Value) {
    let (_tmp, cache, kb_dir) = setup_parse_kb(val, "n-future");
    let engine = Engine::new(&kb_dir).with_cache_dir(cache.path());
    let out = engine
        .execute(Request::Get(GetRequest {
            id: "n-future".into(),
            kb: None,
            with_meta_fields: true,
            ..Default::default()
        }))
        .expect("get succeeds on unknown meta_format_version");
    let Outcome::Entry(proj) = out else {
        panic!("expected Outcome::Entry");
    };
    assert_eq!(
        proj.title,
        val["expected"]["entry_title"].as_str().expect("title")
    );
    assert!(
        proj.warnings.iter().any(|w| w.contains(
            val["expected"]["warning_contains"]
                .as_str()
                .expect("warning_contains")
        )),
        "expected warning containing '{}' in {:?}",
        val["expected"]["warning_contains"],
        proj.warnings
    );
}

fn run_parse_l0_vector(val: &Value) {
    let (_tmp, cache, kb_dir) = setup_parse_kb(val, "n-l0");
    let engine = Engine::new(&kb_dir).with_cache_dir(cache.path());
    let Outcome::Entry(before) = engine
        .execute(Request::Get(GetRequest {
            id: "n-l0".into(),
            kb: None,
            ..Default::default()
        }))
        .expect("get before")
    else {
        panic!("expected entry");
    };
    std::fs::remove_dir_all(kb_dir.join(".kb")).expect("rm .kb");
    let Outcome::Entry(after) = engine
        .execute(Request::Get(GetRequest {
            id: "n-l0".into(),
            kb: None,
            ..Default::default()
        }))
        .expect("get after")
    else {
        panic!("expected entry");
    };
    assert_eq!(before.title, after.title);
    assert_eq!(before.body, after.body);
    assert_eq!(before.fields, after.fields);
}

fn run_rebuild_vector(val: &Value) {
    let fm: BTreeMap<String, Value> =
        serde_json::from_value(val["input"]["frontmatter"].clone()).expect("frontmatter");
    let raw_decls: Vec<String> =
        serde_json::from_value(val["input"]["declared_meta_fields"].clone()).expect("decls");
    let decls = parse_and_validate_meta_field_list("conformance", &raw_decls).expect("valid decls");
    let records: Vec<MetaRecord> =
        serde_json::from_value(val["input"]["records"].clone()).expect("records");
    let rebuilt = rebuild_meta_fields(&fm, &records, &decls);

    let expected_fields: BTreeMap<String, Value> =
        serde_json::from_value(val["expected"]["fields"].clone()).expect("expected fields");
    assert_eq!(rebuilt.fields, expected_fields, "rebuilt fields mismatch");

    let stale_ids: Vec<&str> = rebuilt
        .stale_records
        .iter()
        .map(|d| d.record_id.as_str())
        .collect();
    let exp_stale: Vec<&str> = val["expected"]["stale_record_ids"]
        .as_array()
        .expect("stale_record_ids")
        .iter()
        .map(|v| v.as_str().expect("str"))
        .collect();
    assert_eq!(stale_ids, exp_stale, "stale_record_ids mismatch");

    let orphan_ids: Vec<&str> = rebuilt
        .orphaned_records
        .iter()
        .map(|d| d.record_id.as_str())
        .collect();
    let exp_orphan: Vec<&str> = val["expected"]["orphaned_record_ids"]
        .as_array()
        .expect("orphaned_record_ids")
        .iter()
        .map(|v| v.as_str().expect("str"))
        .collect();
    assert_eq!(orphan_ids, exp_orphan, "orphaned_record_ids mismatch");
}

fn run_convert_vector(val: &Value) {
    let id = val["id"].as_str().expect("id");
    match id {
        "convert-declarations-and-refusals" => {
            let valid: Vec<String> =
                serde_json::from_value(val["input"]["valid_declarations"].clone()).expect("valid");
            let parsed = parse_and_validate_meta_field_list("conformance", &valid)
                .expect("valid decls accepted");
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
                serde_json::from_value(val["input"]["invalid_declarations"].clone())
                    .expect("invalid");
            for bad in invalid {
                let err =
                    parse_and_validate_meta_field_list("conformance", std::slice::from_ref(&bad))
                        .expect_err(&format!("expected refusal for '{bad}'"));
                assert_eq!(
                    err.code,
                    ErrorCode::SchemaMismatch,
                    "expected SCHEMA_MISMATCH for '{bad}', got {:?}",
                    err.code
                );
            }
        }
        "convert-move-only-declared-and-priority" => {
            run_convert_move_only_and_priority(val);
        }
        "convert-bounded-writeback" => {
            run_convert_bounded_writeback(val);
        }
        other => panic!("unexpected convert vector id: {other}"),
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
        synth.types["task"].fields["priority"].field_type,
        FieldType::Number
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
    let unchanged = val["input"]["unchanged_sources_set"].clone();
    engine
        .execute(Request::Patch(PatchRequest {
            id: "case-1".into(),
            kb: Some("demo".into()),
            ops: vec![PatchOp::Set {
                field: "sources".into(),
                value: unchanged,
            }],
            ..Default::default()
        }))
        .expect("unchanged set preserves split keys");
    let after_unchanged = std::fs::read_to_string(kb_dir.join("reports/case-1.md")).expect("read");
    assert!(
        after_unchanged.contains("verified: true"),
        "expected split key preserved:\n{after_unchanged}"
    );

    let changed_claims = val["input"]["changed_claims_set"].clone();
    let Outcome::Write(patch_out) = engine
        .execute(Request::Patch(PatchRequest {
            id: "case-1".into(),
            kb: Some("demo".into()),
            ops: vec![PatchOp::Set {
                field: "claims".into(),
                value: changed_claims,
            }],
            ..Default::default()
        }))
        .expect("changed claim succeeds with stale warning")
    else {
        panic!("expected Write");
    };
    assert!(!patch_out.warnings.is_empty(), "expected stale warning");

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
    assert_eq!(missing_err.code, ErrorCode::MetaItemUnmatched);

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
    assert_eq!(dup_err.code, ErrorCode::MetaItemUnmatched);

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

fn run_inline_vector(val: &Value) {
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

#[test]
fn meta_format_conformance_all_vectors_pass() {
    type VectorRunner = fn(&Value);
    let classes: [(&str, VectorRunner); 5] = [
        ("filename", run_filename_vector),
        ("parse", run_parse_vector),
        ("rebuild", run_rebuild_vector),
        ("convert", run_convert_vector),
        ("inline", run_inline_vector),
    ];
    let mut total = 0usize;
    for (class, runner) in classes {
        let vectors = load_class_vectors(class);
        for (path, val) in vectors {
            let _name = Path::file_name(&path);
            runner(&val);
            total += 1;
        }
    }
    assert!(
        total >= 15,
        "expected at least 15 conformance vectors, ran {total}"
    );
}
