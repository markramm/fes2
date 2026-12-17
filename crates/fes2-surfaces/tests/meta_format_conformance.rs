#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Shared conformance runner for `tests/conformance/meta/{filename,parse,rebuild,convert,inline}/*.json`.
//!
//! Loads every JSON vector file across all 5 classes, asserts `format_version == CURRENT_META_FORMAT_VERSION`,
//! and runs each case against FeS2's real `fes2-model` and `fes2-engine` implementations.

mod meta_format_conformance_convert;

use fes2_engine::Engine;
use fes2_model::{
    decode_direct_meta_filename_str, encode_meta_filename_str, meta_filenames_collide_ci,
    parse_and_validate_meta_field_list, parse_meta_jsonl_tolerant, rebuild_meta_fields, ErrorCode,
    GetRequest, KbSchema, MetaAppendRequest, MetaKind, MetaRecord, Outcome, Request,
    CURRENT_META_FORMAT_VERSION,
};
use meta_format_conformance_convert::{run_convert_vector, run_inline_vector};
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
                meta_filenames_collide_ci(a, b),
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
    let schema = KbSchema::parse_yaml(val["input"]["kb_yaml"].as_str().expect("kb_yaml"))
        .expect("parse future kb.yaml");
    assert_eq!(
        schema.has_unsupported_meta_format(),
        val["expected"]["unsupported_meta_format"]
            .as_bool()
            .expect("unsupported_meta_format")
    );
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
    assert!(proj.body.contains(
        val["expected"]["body_contains"]
            .as_str()
            .expect("body_contains")
    ));
    assert_eq!(
        proj.meta_tail.len(),
        val["expected"]["meta_tail_len"]
            .as_u64()
            .expect("meta_tail_len") as usize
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
    let write_err = engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "n-future".into(),
            author: "tester".into(),
            kind: MetaKind::Comment,
            target: "entry".into(),
            quote: None,
            source_ref: None,
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "blocked write".into(),
        }))
        .expect_err("meta write must be refused on unsupported meta_format_version");
    assert_eq!(write_err.code, ErrorCode::SchemaMismatch);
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
    assert_eq!(
        before.title,
        val["expected"]["entry_title"]
            .as_str()
            .expect("entry_title")
    );
    assert_eq!(
        before.body.trim(),
        val["expected"]["body_trimmed"]
            .as_str()
            .expect("body_trimmed")
    );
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
