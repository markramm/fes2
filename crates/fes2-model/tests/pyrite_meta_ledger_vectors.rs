//! Conformance verification against Pyrite's single-copy `meta/{filename,parse,rebuild}/*.json`
//! vectors synced verbatim into `tests/conformance/pyrite/` (ADR-0055 §8.7).
#![allow(clippy::expect_used, clippy::panic)]

use fes2_model::{
    encode_meta_filename_str, ledger_casefold_key, parse_and_validate_meta_field_list,
    parse_meta_field_list_tolerant, parse_meta_jsonl_tolerant, parse_yaml12_frontmatter,
    read_adr0055_ledger_name, rebuild_kb_meta, rebuild_meta_fields, LedgerNameKind, MetaFieldDecl,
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

/// Reads a vector's `declared` list as FeS2 reads `kb.yaml`: a refused declaration is ignored and
/// the others stand. The only refusal a shared vector may rely on is a sub-key of a list that has
/// no split list in Pyrite's `meta-lists.json`; any other refusal fails the vector.
fn read_vector_declarations(
    name: &str,
    raw_decls: &[String],
    split_lists: &serde_json::Map<String, Value>,
) -> Vec<MetaFieldDecl> {
    let (decls, refused) = parse_meta_field_list_tolerant("rebuild", raw_decls);
    for r in &refused {
        let list = r.declaration.split_once("[].").map(|(field, _)| field);
        assert!(
            list.is_some_and(|field| !split_lists.contains_key(field)),
            "rebuild/{name}: FeS2 refused '{}': {}",
            r.declaration,
            r.reason
        );
    }
    assert_eq!(
        parse_and_validate_meta_field_list("rebuild", raw_decls).is_err(),
        !refused.is_empty(),
        "rebuild/{name}: the strict parser must refuse the list exactly when a declaration is refused"
    );
    decls
}

#[test]
fn all_pyrite_meta_rebuild_vectors_pass() {
    let vectors = load_vectors("rebuild");
    let lists_raw = fs::read_to_string(pyrite_meta_dir("../meta-lists.json")).expect("meta-lists");
    let lists: Value = serde_json::from_str(&lists_raw).expect("parse meta-lists");
    let split_lists = lists["split_lists"].as_object().expect("split_lists");
    for (name, vec_doc) in &vectors {
        let given = &vec_doc["input"];
        let want = &vec_doc["expected"];
        let entry_raw = given["entry"].as_str().expect("input.entry");
        let (fm, body) = split_entry_frontmatter_and_body(entry_raw);
        let raw_decls: Vec<String> =
            serde_json::from_value(given["declared"].clone()).expect("input.declared");
        let decls = read_vector_declarations(name, &raw_decls, split_lists);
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

/// `meta_fields` is each file item with the values `kb_meta` gives it, without explicit nulls.
/// Returns how many list fields it compared.
fn assert_meta_fields_agree_with_kb_meta(
    name: &str,
    fm: &BTreeMap<String, Value>,
    records: &[fes2_model::MetaRecord],
    decls: &[MetaFieldDecl],
) -> usize {
    let view = rebuild_kb_meta(fm, "", records, decls);
    let rebuilt = rebuild_meta_fields(fm, records, decls);
    let lists: BTreeSet<&str> = decls
        .iter()
        .filter_map(|d| match d {
            MetaFieldDecl::ListItemSubKey { field, .. } => Some(field.as_str()),
            MetaFieldDecl::Whole(_) | MetaFieldDecl::SubKey { .. } => None,
        })
        .filter(|field| fm.get(*field).is_some_and(Value::is_array))
        .collect();
    for field in &lists {
        let mut want = fm[*field].clone();
        for (idx, item) in want.as_array_mut().expect("list").iter_mut().enumerate() {
            let given = view.fields.get(*field).and_then(|v| v[idx].as_object());
            for (sub, value) in given.into_iter().flatten().filter(|(_, v)| !v.is_null()) {
                item[sub] = value.clone();
            }
        }
        assert_eq!(rebuilt.fields[*field], want, "{name}: {field}");
    }
    let of_lists = |diags: &[fes2_model::MetaRebuildDiagnostic]| -> BTreeSet<String> {
        diags
            .iter()
            .filter(|d| lists.contains(d.field.as_str()))
            .map(|d| d.record_id.clone())
            .collect()
    };
    let is_of_lists = |id: &&String| {
        records.iter().any(|r| {
            let key = r.data.get("source_key").and_then(Value::as_str);
            r.id == **id && key.is_some_and(|k| lists.contains(k))
        })
    };
    let ids = |lists: &[&Vec<String>]| -> BTreeSet<String> {
        let all = lists.iter().flat_map(|l| l.iter());
        all.filter(is_of_lists).cloned().collect()
    };
    assert_eq!(
        of_lists(&rebuilt.stale_records),
        ids(&[&view.stale]),
        "{name}: stale"
    );
    assert_eq!(
        of_lists(&rebuilt.orphaned_records),
        ids(&[&view.orphaned, &view.duplicates]),
        "{name}: orphaned and duplicates"
    );
    lists.len()
}

#[test]
fn meta_fields_agree_with_kb_meta_on_every_rebuild_vector_with_a_list() {
    let mut compared = 0;
    for (name, vec_doc) in load_vectors("rebuild") {
        let given = &vec_doc["input"];
        let (fm, _) = split_entry_frontmatter_and_body(given["entry"].as_str().expect("entry"));
        let raw: Vec<String> = serde_json::from_value(given["declared"].clone()).expect("declared");
        let (decls, _) = parse_meta_field_list_tolerant("rebuild", &raw);
        let ledger = parse_meta_jsonl_tolerant(given["ledger"].as_str().expect("ledger"));
        compared += assert_meta_fields_agree_with_kb_meta(&name, &fm, &ledger.all_records, &decls);
    }
    assert!(compared > 10, "only {compared} list fields compared");
}

/// The ways a record can name a source. Pyrite writes only `source_ref`, also for a source that has
/// an `id:`; `fes` adds `data.item_id` for one.
#[test]
fn meta_fields_and_kb_meta_find_a_source_by_the_same_key() {
    use serde_json::json;
    let url = "https://example.org/a";
    let plain = json!({"url": url, "title": "A"});
    let with_id = json!({"id": "s1", "url": url, "title": "A"});
    let decls = parse_and_validate_meta_field_list("rebuild", &["sources[].verified".to_owned()])
        .expect("decls");
    for (name, item, source_ref, item_id, attaches) in [
        ("url", &plain, Some(url), None, true),
        (
            "url with spaces",
            &plain,
            Some(" https://example.org/a "),
            None,
            true,
        ),
        ("url as item_id", &plain, None, Some(url), true),
        (
            "url of a source with an id",
            &with_id,
            Some(url),
            None,
            true,
        ),
        ("id", &with_id, Some(url), Some("s1"), true),
        ("another id", &with_id, Some(url), Some("s2"), false),
        (
            "another url",
            &plain,
            Some("https://example.org/b"),
            None,
            false,
        ),
    ] {
        let hash = fes2_model::compute_item_value_hash("sources", item).expect("hash");
        let mut data = json!({"source_key": "sources", "verified": true});
        if let Some(id) = item_id {
            data["item_id"] = json!(id);
        }
        let line = json!({
            "id": "r-1", "ts": "2026-02-01T09:00:00Z", "author": "checker", "kind": "verification",
            "target": "field:sources", "note": "", "source_ref": source_ref, "value_hash": hash,
            "data": data,
        });
        let ledger = parse_meta_jsonl_tolerant(&format!("{line}\n"));
        let other = json!({"url": url, "title": "B"});
        let fm = BTreeMap::from([("sources".to_owned(), json!([other, item]))]);
        assert_meta_fields_agree_with_kb_meta(name, &fm, &ledger.all_records, &decls);
        let got = rebuild_meta_fields(&fm, &ledger.all_records, &decls);
        assert_eq!(
            got.fields["sources"][1].get("verified").is_some(),
            attaches,
            "{name}: {got:?}"
        );
        assert!(got.fields["sources"][0].get("verified").is_none(), "{name}");
    }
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
