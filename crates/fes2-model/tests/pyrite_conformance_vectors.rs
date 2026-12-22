//! Conformance verification against Pyrite's single-copy `meta-lists.json` and all 44
//! `meta/hash/*.json` vectors synced verbatim into `tests/conformance/pyrite/` (ADR-0055 §8.7).
#![allow(clippy::expect_used, clippy::panic)]

use fes2_model::{
    compute_entry_content_value, default_meta_fields_for_type, jcs_serialize,
    jcs_sha256_value_hash, parse_yaml12_for_jcs, strip_closed_split_keys, Yaml12Error,
    CLAIMS_CLOSED_SPLIT_KEYS, NEVER_META_FIELDS, SOURCES_CLOSED_SPLIT_KEYS,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn pyrite_conformance_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("tests/conformance/pyrite")
}

#[test]
fn meta_lists_match_pyrite_single_copy_verbatim() {
    let path = pyrite_conformance_root().join("meta-lists.json");
    let raw = fs::read_to_string(&path).expect("read tests/conformance/pyrite/meta-lists.json");
    let doc: Value = serde_json::from_str(&raw).expect("parse meta-lists.json");

    let expected_never: BTreeSet<String> = doc["never_meta"]
        .as_array()
        .expect("never_meta array")
        .iter()
        .map(|v| v.as_str().expect("string").to_owned())
        .collect();
    let actual_never: BTreeSet<String> =
        NEVER_META_FIELDS.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(
        actual_never, expected_never,
        "NEVER_META_FIELDS drifted from Pyrite meta-lists.json"
    );

    let expected_sources: BTreeSet<String> = doc["split_lists"]["sources"]
        .as_array()
        .expect("split_lists.sources array")
        .iter()
        .map(|v| v.as_str().expect("string").to_owned())
        .collect();
    let actual_sources: BTreeSet<String> = SOURCES_CLOSED_SPLIT_KEYS
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert_eq!(
        actual_sources, expected_sources,
        "SOURCES_CLOSED_SPLIT_KEYS drifted from Pyrite meta-lists.json"
    );

    let expected_claims: BTreeSet<String> = doc["split_lists"]["claims"]
        .as_array()
        .expect("split_lists.claims array")
        .iter()
        .map(|v| v.as_str().expect("string").to_owned())
        .collect();
    let actual_claims: BTreeSet<String> = CLAIMS_CLOSED_SPLIT_KEYS
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert_eq!(
        actual_claims, expected_claims,
        "CLAIMS_CLOSED_SPLIT_KEYS drifted from Pyrite meta-lists.json"
    );
}

#[test]
fn default_meta_fields_match_pyrite_single_copy() {
    let path = pyrite_conformance_root().join("meta-lists.json");
    let raw = fs::read_to_string(&path).expect("read tests/conformance/pyrite/meta-lists.json");
    let doc: Value = serde_json::from_str(&raw).expect("parse meta-lists.json");
    let names = |list: &Value| -> BTreeSet<String> {
        let list = list.as_array().expect("a list of names");
        list.iter()
            .map(|v| v.as_str().expect("a name").to_owned())
            .collect()
    };
    let defaults = &doc["defaults"];
    let every = names(&defaults["every_type"]);
    let types = defaults["types"].as_object().expect("defaults.types");
    assert_eq!(
        types.keys().collect::<Vec<_>>(),
        ["task"],
        "Pyrite gives another type defaults; default_meta_fields_for_type covers only task"
    );
    let ours = |is_task| BTreeSet::from_iter(default_meta_fields_for_type(is_task));
    assert_eq!(ours(false), every);
    assert_eq!(ours(true), &every | &names(&types["task"]));
}

fn json_values_equivalent(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::String(a), Value::String(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => {
            if a == b {
                return true;
            }
            match (a.as_f64(), b.as_f64()) {
                (Some(fa), Some(fb)) => fa == fb,
                _ => false,
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|(x, y)| json_values_equivalent(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.get(k).is_some_and(|bv| json_values_equivalent(v, bv)))
        }
        _ => false,
    }
}

fn evaluate_hash_vector(name: &str, vec_doc: &Value) -> Option<String> {
    let input = &vec_doc["input"];
    let expected = &vec_doc["expected"];

    let computed: Result<Value, Yaml12Error> = if let Some(yaml_src) = input["yaml"].as_str() {
        parse_yaml12_for_jcs(yaml_src).and_then(|root| {
            let Value::Object(mut map) = root else {
                return Err(Yaml12Error::Syntax(
                    "vector input.yaml must be a mapping with 'value'".to_owned(),
                ));
            };
            let val = map.remove("value").ok_or_else(|| {
                Yaml12Error::Syntax("vector input.yaml missing 'value' key".to_owned())
            })?;
            if let Some(item_of) = input["item_of"].as_str() {
                Ok(strip_closed_split_keys(item_of, &val))
            } else {
                Ok(val)
            }
        })
    } else if let Some(entry_src) = input["entry"].as_str() {
        compute_entry_content_value(entry_src)
    } else {
        panic!("vector {name}: expected input.yaml or input.entry");
    };

    if let Some(refuse_code) = expected["refuse"].as_str() {
        let err = computed.expect_err(&format!(
            "vector {name}: expected refusal '{refuse_code}', got Ok"
        ));
        match err {
            Yaml12Error::Refused(reason) => {
                assert_eq!(
                    reason.code(),
                    refuse_code,
                    "vector {name}: wrong refusal reason class"
                );
            }
            Yaml12Error::Syntax(msg) => {
                panic!("vector {name}: expected refusal '{refuse_code}', got syntax error: {msg}");
            }
        }
        return None;
    }

    let actual_val = computed.unwrap_or_else(|err| {
        panic!("vector {name}: expected Ok, got error: {err}");
    });
    assert!(
        json_values_equivalent(&actual_val, &expected["json"]),
        "vector {name}: JSON mismatch\n  actual:   {actual_val}\n  expected: {}",
        expected["json"]
    );

    let actual_jcs = jcs_serialize(&actual_val)
        .unwrap_or_else(|err| panic!("vector {name}: jcs_serialize failed: {err}"));
    let expected_jcs = expected["jcs"].as_str().expect("expected.jcs string");
    assert_eq!(actual_jcs, expected_jcs, "vector {name}: JCS mismatch");

    let actual_hash = jcs_sha256_value_hash(&actual_val)
        .unwrap_or_else(|err| panic!("vector {name}: value_hash failed: {err}"));
    let expected_hash = expected["value_hash"]
        .as_str()
        .expect("expected.value_hash string");
    assert_eq!(
        actual_hash, expected_hash,
        "vector {name}: value_hash mismatch"
    );
    Some(actual_hash)
}

#[test]
fn all_pyrite_meta_hash_vectors_pass_end_to_end() {
    let dir = pyrite_conformance_root().join("meta/hash");
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("read tests/conformance/pyrite/meta/hash")
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    files.sort();
    assert!(
        files.len() >= 44,
        "expected at least 44 Pyrite hash vectors, found {}",
        files.len()
    );

    let mut hashes: BTreeMap<String, String> = BTreeMap::new();
    let mut same_pairs: Vec<(String, String)> = Vec::new();
    let mut diff_pairs: Vec<(String, String)> = Vec::new();

    for path in &files {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("vector stem")
            .to_owned();
        let raw = fs::read_to_string(path).expect("read vector json");
        let vec_doc: Value = serde_json::from_str(&raw).expect("parse vector json");
        if let Some(actual_hash) = evaluate_hash_vector(&name, &vec_doc) {
            hashes.insert(name.clone(), actual_hash);
            if let Some(other) = vec_doc["same_hash_as"].as_str() {
                same_pairs.push((name.clone(), other.to_owned()));
            }
            if let Some(other) = vec_doc["differs_from"].as_str() {
                diff_pairs.push((name.clone(), other.to_owned()));
            }
        }
    }

    for (a, b) in same_pairs {
        assert_eq!(
            hashes.get(&a),
            hashes.get(&b),
            "expected same_hash_as between {a} and {b}"
        );
    }
    for (a, b) in diff_pairs {
        assert_ne!(
            hashes.get(&a),
            hashes.get(&b),
            "expected differs_from between {a} and {b}"
        );
    }
}
