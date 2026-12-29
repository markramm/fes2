//! Conformance verification against Pyrite's single-copy `meta/{filename,parse,rebuild}/*.json`
//! vectors synced verbatim into `tests/conformance/pyrite/` (ADR-0055 §8.7).
#![allow(clippy::expect_used, clippy::panic)]

use fes2_model::{
    encode_meta_filename_str, ledger_casefold_key, parse_and_validate_meta_field_list,
    parse_meta_jsonl_tolerant, parse_yaml12_frontmatter, read_adr0055_ledger_name, rebuild_kb_meta,
    rebuild_meta_fields, LedgerNameKind,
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

/// Pyrite rebuild vectors that FeS2 intentionally refuses per maintainer decision, with reason.
/// Each entry MUST fail `parse_and_validate_meta_field_list`; the test fails if it starts passing
/// so this list is removed once Pyrite updates the vector.
const KNOWN_REFUSED_REBUILD_VECTORS: &[&str] = &[
    // Maintainer decision (2026-12-29): `steps[].done` has no closed split-list, so FeS2 keeps
    // refusing it (`docs/meta-format.md` §1.1) to preserve the invariant that `value_hash` never
    // depends on `kb.yaml`. Pyrite's vector is the side that changes; superseded-as-history is
    // covered on a declarable field in `superseded_record_is_history_on_declarable_field`.
    "superseded-is-history",
];

#[test]
fn all_pyrite_meta_rebuild_vectors_pass() {
    let vectors = load_vectors("rebuild");
    let mut seen_known_gaps = BTreeSet::new();
    for (name, vec_doc) in &vectors {
        let given = &vec_doc["input"];
        let want = &vec_doc["expected"];
        let entry_raw = given["entry"].as_str().expect("input.entry");
        let (fm, body) = split_entry_frontmatter_and_body(entry_raw);
        let raw_decls: Vec<String> =
            serde_json::from_value(given["declared"].clone()).expect("input.declared");
        if KNOWN_REFUSED_REBUILD_VECTORS.contains(&name.as_str()) {
            let err = parse_and_validate_meta_field_list("rebuild", &raw_decls).expect_err(
                &format!(
                    "rebuild/{name}: known gap now accepted — remove from KNOWN_REFUSED_REBUILD_VECTORS"
                ),
            );
            assert!(
                err.message.contains("steps"),
                "rebuild/{name}: unexpected refusal reason: {}",
                err.message
            );
            seen_known_gaps.insert(name.as_str());
            continue;
        }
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
    assert_eq!(
        seen_known_gaps.len(),
        KNOWN_REFUSED_REBUILD_VECTORS.len(),
        "stale KNOWN_REFUSED_REBUILD_VECTORS entry no longer present in vendored vectors"
    );
}

#[test]
fn superseded_record_is_history_on_declarable_field() {
    let entry_raw = "---\nid: river-survey\ntype: source_note\ntitle: River survey\nclaims:\n  - id: c1\n    assertion: The gauge read 7.\n---\nThe river rose.\n";
    let (fm, body) = split_entry_frontmatter_and_body(entry_raw);
    let item_hash =
        fes2_model::compute_item_value_hash("claims", &fm["claims"].as_array().expect("claims")[0])
            .expect("hash");
    let decls = parse_and_validate_meta_field_list(
        "rebuild",
        &["claims[].outcome".to_owned(), "claims[].checked".to_owned()],
    )
    .expect("decls");
    let ledger = format!(
        "{{\"id\":\"r-1\",\"ts\":\"2026-02-01T09:00:00Z\",\"author\":\"checker\",\"kind\":\"verification\",\"target\":\"field:claims\",\"note\":\"\",\"value_hash\":\"sha256:0000000000000000000000000000000000000000000000000000000000000000\",\"data\":{{\"source_key\":\"claims\",\"item_id\":\"c1\",\"outcome\":\"wrong\"}}}}\n\
         {{\"id\":\"r-2\",\"ts\":\"2026-02-02T09:00:00Z\",\"author\":\"checker\",\"kind\":\"verification\",\"target\":\"field:claims\",\"note\":\"\",\"value_hash\":\"{item_hash}\",\"supersedes\":\"r-1\",\"data\":{{\"source_key\":\"claims\",\"item_id\":\"c1\",\"outcome\":\"verified\"}}}}\n\
         {{\"id\":\"r-3\",\"ts\":\"2026-02-03T09:00:00Z\",\"author\":\"checker\",\"kind\":\"verification\",\"target\":\"field:claims\",\"note\":\"\",\"value_hash\":\"{item_hash}\",\"data\":{{\"source_key\":\"claims\",\"item_id\":\"c1\",\"checked\":\"2026-02-03\"}}}}\n"
    );
    let parsed = parse_meta_jsonl_tolerant(&ledger);
    let got = rebuild_kb_meta(&fm, &body, &parsed.all_records, &decls);
    assert_eq!(got.history, vec!["r-1"]);
    assert!(got.stale.is_empty());
    assert!(got.current.is_empty());
    assert!(got.orphaned.is_empty());
    assert!(got.duplicates.is_empty());
    assert!(got.both.is_empty());
    assert!(got.unknown.is_empty());
    assert_eq!(
        serde_json::to_value(&got.fields).expect("fields"),
        serde_json::json!({
            "claims": [{ "outcome": "verified", "checked": "2026-02-03" }]
        })
    );
}

/// Rebuilds one entry whose `provenance` mapping is `provenance_yaml`, with one record that gives
/// both declared sub-keys and was recorded over `hashed`.
fn rebuild_map_split(
    provenance_yaml: &str,
    hashed: serde_json::Value,
) -> (fes2_model::KbMetaView, fes2_model::RebuiltMetaFields) {
    let entry_raw =
        format!("---\nid: e1\ntype: claim\ntitle: Map Split\n{provenance_yaml}---\nBody.\n");
    let (fm, body) = split_entry_frontmatter_and_body(&entry_raw);
    let decls = parse_and_validate_meta_field_list(
        "rebuild",
        &[
            "provenance.agent_confidence".to_owned(),
            "provenance.review_note".to_owned(),
        ],
    )
    .expect("decls");
    let hash = fes2_model::compute_field_value_hash("provenance", &hashed).expect("hash");
    let kb_line = format!(
        "{{\"id\":\"r-1\",\"ts\":\"2026-02-01T09:00:00Z\",\"author\":\"a\",\"kind\":\"verification\",\"target\":\"field:provenance\",\"note\":\"\",\"value_hash\":\"{hash}\",\"data\":{{\"source_key\":\"provenance\",\"agent_confidence\":0.9,\"review_note\":\"checked\"}}}}\n"
    );
    let fes_line = format!(
        "{{\"id\":\"r-2\",\"ts\":\"2026-02-01T09:00:00Z\",\"author\":\"a\",\"kind\":\"comment\",\"target\":\"field:provenance\",\"note\":\"\",\"value_hash\":\"{hash}\",\"data\":{{\"source_key\":\"provenance.review_note\",\"subkey\":\"review_note\",\"value\":\"checked\"}}}}\n"
    );
    let view = rebuild_kb_meta(
        &fm,
        &body,
        &parse_meta_jsonl_tolerant(&kb_line).all_records,
        &decls,
    );
    let fields = rebuild_meta_fields(
        &fm,
        &parse_meta_jsonl_tolerant(&fes_line).all_records,
        &decls,
    );
    (view, fields)
}

/// ADR-0055 3.2: a mapping has no closed split list, so its hash covers every key in the file,
/// declared or not, and a declaration never changes it.
#[test]
fn map_split_file_override_reports_both_and_history_and_attaches_siblings() {
    use serde_json::json;
    for (yaml, whole) in [
        (
            "provenance:\n  model: m1\n  agent_confidence: ~\n",
            json!({"model": "m1", "agent_confidence": null}),
        ),
        (
            "provenance:\n  model: m1\n  agent_confidence: 0.5\n",
            json!({"model": "m1", "agent_confidence": 0.5}),
        ),
    ] {
        let (got, fields) = rebuild_map_split(yaml, whole);
        assert!(got.stale.is_empty(), "{yaml}: {got:?}");
        assert_eq!(got.both, vec!["provenance.agent_confidence"], "{yaml}");
        assert_eq!(got.history, vec!["r-1"], "{yaml}");
        assert_eq!(
            serde_json::to_value(&got.fields).expect("fields"),
            json!({ "provenance": { "review_note": "checked" } }),
            "{yaml}"
        );
        assert!(fields.stale_records.is_empty(), "{yaml}");
        assert_eq!(
            fields.fields["provenance"]["review_note"], "checked",
            "{yaml}"
        );
    }

    let (got, fields) = rebuild_map_split("provenance:\n  model: m1\n", json!({"model": "m1"}));
    assert!(got.stale.is_empty() && got.both.is_empty(), "{got:?}");
    assert!(fields.stale_records.is_empty());
}

#[test]
fn map_split_record_is_stale_when_hash_omits_file_keys_or_mapping_is_absent() {
    use serde_json::json;
    for (yaml, hashed) in [
        (
            "provenance:\n  model: m1\n  agent_confidence: ~\n",
            json!({"model": "m1"}),
        ),
        (
            "provenance:\n  model: m1\n  agent_confidence: 0.5\n",
            json!({"model": "m1"}),
        ),
        ("", json!({})),
        ("provenance: text\n", json!({})),
    ] {
        let (got, fields) = rebuild_map_split(yaml, hashed);
        assert_eq!(got.stale, vec!["r-1"], "{yaml:?}: {got:?}");
        assert!(got.both.is_empty() && got.history.is_empty(), "{yaml:?}");
        assert!(got.fields.is_empty(), "{yaml:?}");
        assert_eq!(fields.stale_records.len(), 1, "{yaml:?}");
        assert_eq!(fields.stale_records[0].record_id, "r-2");
    }
}

#[test]
fn rebuild_meta_fields_matches_inlined_marker_and_shape_value_rules() {
    let entry_raw = "---\nid: t1\ntype: task\ntitle: Task\n---\nBody.\n";
    let (fm, _body) = split_entry_frontmatter_and_body(entry_raw);
    let decls = parse_and_validate_meta_field_list(
        "rebuild",
        &["review_note".to_owned(), "revision_log".to_owned()],
    )
    .expect("decls");
    // r-1 is retired by work_log verdict=inlined r-2; r-3 after r-2 survives;
    // non-work_log comment r-4 with verdict=inlined does NOT retire r-3;
    // review_note shape:value scalar r-5 survives item record r-6 after it.
    let ledger = "\
{\"id\":\"r-1\",\"ts\":\"2026-02-01T09:00:00Z\",\"author\":\"a\",\"kind\":\"work_log\",\"target\":\"entry\",\"note\":\"\",\"data\":{\"source_key\":\"revision_log\",\"value\":{\"rev\":1}}}\n\
{\"id\":\"r-2\",\"ts\":\"2026-02-02T09:00:00Z\",\"author\":\"a\",\"kind\":\"work_log\",\"target\":\"entry\",\"note\":\"\",\"verdict\":\"inlined\",\"data\":{\"inlined\":[\"r-1\",{\"id\":\"r-3\"},\"r-3\"]}}\n\
{\"id\":\"r-3\",\"ts\":\"2026-02-03T09:00:00Z\",\"author\":\"a\",\"kind\":\"work_log\",\"target\":\"entry\",\"note\":\"\",\"data\":{\"source_key\":\"revision_log\",\"value\":{\"rev\":2}}}\n\
{\"id\":\"r-4\",\"ts\":\"2026-02-04T09:00:00Z\",\"author\":\"a\",\"kind\":\"comment\",\"target\":\"entry\",\"note\":\"\",\"verdict\":\"inlined\",\"data\":{\"inlined\":[\"r-3\"]}}\n\
{\"id\":\"r-5\",\"ts\":\"2026-02-05T09:00:00Z\",\"author\":\"a\",\"kind\":\"work_log\",\"target\":\"entry\",\"note\":\"\",\"data\":{\"source_key\":\"review_note\",\"shape\":\"value\",\"value\":\"checked\"}}\n\
{\"id\":\"r-6\",\"ts\":\"2026-02-06T09:00:00Z\",\"author\":\"a\",\"kind\":\"work_log\",\"target\":\"entry\",\"note\":\"\",\"data\":{\"source_key\":\"review_note\",\"value\":\"stray item\"}}\n";
    let parsed = parse_meta_jsonl_tolerant(ledger);
    let rebuilt = rebuild_meta_fields(&fm, &parsed.all_records, &decls);
    assert_eq!(
        serde_json::to_value(&rebuilt.fields).expect("fields"),
        serde_json::json!({
            "revision_log": [{ "rev": 2 }],
            "review_note": "checked"
        })
    );
}
