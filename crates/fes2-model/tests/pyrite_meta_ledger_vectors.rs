//! Conformance verification against Pyrite's single-copy `meta/{filename,parse,rebuild}/*.json`
//! vectors synced verbatim into `tests/conformance/pyrite/` (ADR-0055 §8.7).
#![allow(clippy::expect_used, clippy::panic)]

use fes2_model::{
    encode_meta_filename_str, ledger_casefold_key, parse_and_validate_meta_field_list,
    parse_meta_jsonl_tolerant, parse_yaml12_frontmatter, read_adr0055_ledger_name, rebuild_kb_meta,
    LedgerNameKind,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn pyrite_meta_dir(class: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("tests/conformance/pyrite/meta")
        .join(class)
}

fn load_vectors(class: &str) -> Vec<(String, Value)> {
    let dir = pyrite_meta_dir(class);
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read dir {}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no vectors in {}", dir.display());
    files
        .into_iter()
        .map(|p| {
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .expect("stem")
                .to_owned();
            let raw = fs::read_to_string(&p).expect("read vector");
            let val: Value = serde_json::from_str(&raw).expect("parse vector");
            (stem, val)
        })
        .collect()
}

fn split_entry_frontmatter_and_body(raw: &str) -> (BTreeMap<String, Value>, String) {
    let normalized = raw.replace("\r\n", "\n");
    let rest = normalized
        .strip_prefix("---\n")
        .expect("entry must start with ---");
    let close = rest.find("\n---\n").or_else(|| rest.find("\n---"));
    let (fm_text, body) = match close {
        Some(pos) => {
            let after = &rest[pos + 4..];
            let body = after.strip_prefix('\n').unwrap_or(after);
            (&rest[..pos], body)
        }
        None => ("", normalized.as_str()),
    };
    let fm = parse_yaml12_frontmatter(fm_text).expect("parse entry frontmatter");
    (fm, body.to_owned())
}

#[test]
fn all_pyrite_meta_filename_vectors_pass() {
    let vectors = load_vectors("filename");
    for (name, vec_doc) in &vectors {
        let given = &vec_doc["input"];
        let want = &vec_doc["expected"];
        if let Some(id) = given["id"].as_str() {
            let want_name = want["name"].as_str().expect("expected.name");
            assert_eq!(
                encode_meta_filename_str(id),
                want_name,
                "filename/{name}: encode mismatch for '{id}'"
            );
            match read_adr0055_ledger_name(want_name) {
                LedgerNameKind::Direct(decoded) => {
                    assert_eq!(decoded, id, "filename/{name}: roundtrip decode mismatch");
                }
                LedgerNameKind::Hashed => {}
                LedgerNameKind::Refused => {
                    panic!("filename/{name}: writer output '{want_name}' was refused by reader");
                }
            }
        } else if let Some(fname) = given["name"].as_str() {
            let got = read_adr0055_ledger_name(fname);
            if let Some(want_id) = want["id"].as_str() {
                assert_eq!(
                    got,
                    LedgerNameKind::Direct(want_id.to_owned()),
                    "filename/{name}: decode mismatch for '{fname}'"
                );
            } else if want["hashed"].as_bool() == Some(true) {
                assert_eq!(
                    got,
                    LedgerNameKind::Hashed,
                    "filename/{name}: expected Hashed for '{fname}'"
                );
            } else {
                assert_eq!(
                    got,
                    LedgerNameKind::Refused,
                    "filename/{name}: expected Refused for '{fname}'"
                );
            }
        } else {
            let ids = given["ids"].as_array().expect("input.ids");
            let a = ids[0].as_str().expect("id a");
            let b = ids[1].as_str().expect("id b");
            let want_same = want["same_ledger"].as_bool().expect("same_ledger");
            let got_same = ledger_casefold_key(a) == ledger_casefold_key(b);
            assert_eq!(
                got_same, want_same,
                "filename/{name}: same_ledger mismatch for '{a}' vs '{b}'"
            );
        }
    }
}

#[test]
fn all_pyrite_meta_parse_vectors_pass() {
    let vectors = load_vectors("parse");
    for (name, vec_doc) in &vectors {
        let text = vec_doc["input"]["text"].as_str().expect("input.text");
        let parsed = parse_meta_jsonl_tolerant(text);
        let got_records: Vec<&str> = parsed.all_records.iter().map(|r| r.id.as_str()).collect();
        let want_records: Vec<&str> = vec_doc["expected"]["records"]
            .as_array()
            .expect("expected.records")
            .iter()
            .map(|v| v.as_str().expect("str"))
            .collect();
        assert_eq!(
            got_records, want_records,
            "parse/{name}: record ids mismatch"
        );

        let got_skipped: Vec<usize> = parsed.skipped_lines.iter().map(|s| s.line_number).collect();
        let want_skipped: Vec<usize> = vec_doc["expected"]["skipped"]
            .as_array()
            .expect("expected.skipped")
            .iter()
            .map(|v| v.as_u64().expect("u64") as usize)
            .collect();
        assert_eq!(
            got_skipped, want_skipped,
            "parse/{name}: skipped line numbers mismatch"
        );
    }
}

fn json_string_set(val: &Value) -> BTreeSet<String> {
    val.as_array()
        .expect("array of strings")
        .iter()
        .map(|v| v.as_str().expect("string").to_owned())
        .collect()
}

#[test]
fn all_pyrite_meta_rebuild_vectors_pass() {
    let vectors = load_vectors("rebuild");
    for (name, vec_doc) in &vectors {
        let given = &vec_doc["input"];
        let want = &vec_doc["expected"];
        let entry_raw = given["entry"].as_str().expect("input.entry");
        let (fm, body) = split_entry_frontmatter_and_body(entry_raw);
        let raw_decls: Vec<String> =
            serde_json::from_value(given["declared"].clone()).expect("input.declared");
        let decls = parse_and_validate_meta_field_list("rebuild", &raw_decls)
            .unwrap_or_else(|e| panic!("rebuild/{name}: decl parse failed: {}", e.message));
        let ledger_text = given["ledger"].as_str().expect("input.ledger");
        let parsed = parse_meta_jsonl_tolerant(ledger_text);
        assert!(
            parsed.skipped_lines.is_empty(),
            "rebuild/{name}: unexpected skipped ledger lines: {:?}",
            parsed.skipped_lines
        );

        let got = rebuild_kb_meta(&fm, &body, &parsed.all_records, &decls);
        let got_fields = serde_json::to_value(&got.fields).expect("serialize fields");
        assert_eq!(
            got_fields, want["fields"],
            "rebuild/{name}: fields mismatch"
        );
        assert_eq!(
            got.unknown.iter().cloned().collect::<BTreeSet<_>>(),
            json_string_set(&want["unknown"]),
            "rebuild/{name}: unknown mismatch"
        );
        assert_eq!(
            got.current.iter().cloned().collect::<BTreeSet<_>>(),
            json_string_set(&want["current"]),
            "rebuild/{name}: current mismatch"
        );
        assert_eq!(
            got.history.iter().cloned().collect::<BTreeSet<_>>(),
            json_string_set(&want["history"]),
            "rebuild/{name}: history mismatch"
        );
        assert_eq!(
            got.stale.iter().cloned().collect::<BTreeSet<_>>(),
            json_string_set(&want["stale"]),
            "rebuild/{name}: stale mismatch"
        );
        assert_eq!(
            got.orphaned.iter().cloned().collect::<BTreeSet<_>>(),
            json_string_set(&want["orphaned"]),
            "rebuild/{name}: orphaned mismatch"
        );
        assert_eq!(
            got.duplicates.iter().cloned().collect::<BTreeSet<_>>(),
            json_string_set(&want["duplicates"]),
            "rebuild/{name}: duplicates mismatch"
        );
        assert_eq!(
            got.both.iter().cloned().collect::<BTreeSet<_>>(),
            json_string_set(&want["both"]),
            "rebuild/{name}: both mismatch"
        );
    }
}
