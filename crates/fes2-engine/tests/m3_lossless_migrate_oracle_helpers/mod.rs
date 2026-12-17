use fes2_model::MetaRecord;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// Independent zero-loss oracle: collects every non-null leaf scalar from v1 frontmatter
/// and verifies it survives untruncated in `v2 frontmatter ∪ .kb/meta/`.
pub fn assert_zero_loss_entry(
    entry_label: &str,
    v1_fm: &BTreeMap<String, Value>,
    v2_fm: &BTreeMap<String, Value>,
    meta_records: &[MetaRecord],
) {
    let mut v2_haystack_vals: Vec<String> = Vec::new();
    for (k, val) in v2_fm {
        v2_haystack_vals.push(k.clone());
        collect_leaf_strings(val, &mut v2_haystack_vals);
    }
    for rec in meta_records {
        v2_haystack_vals.push(rec.note.clone());
        if let Some(q) = &rec.quote {
            v2_haystack_vals.push(q.clone());
        }
        if let Some(sr) = &rec.source_ref {
            v2_haystack_vals.push(sr.clone());
        }
        if let Some(v) = &rec.verdict {
            v2_haystack_vals.push(v.clone());
        }
        for val in rec.data.values() {
            collect_leaf_strings(val, &mut v2_haystack_vals);
        }
    }

    let mut v1_leaves: Vec<(String, String)> = Vec::new();
    for (k, v) in v1_fm {
        collect_labeled_leaves(k, v, &mut v1_leaves);
    }

    for (path, leaf) in v1_leaves {
        let trimmed = leaf.trim();
        if trimmed.is_empty() {
            continue;
        }
        let require_exact = trimmed.len() <= 4 || trimmed.bytes().all(|b| b.is_ascii_digit());
        let found = v2_haystack_vals.iter().any(|cand| {
            if require_exact {
                cand == trimmed
            } else {
                cand == trimmed || cand.contains(trimmed)
            }
        });
        assert!(
            found,
            "ZERO-LOSS ORACLE FAILURE on '{entry_label}' at v1 path '{path}': value {trimmed:?} was lost or truncated!"
        );
    }
}

/// Asserts exact byte-for-byte Markdown body preservation across migration.
pub fn assert_exact_body_preserved(entry_label: &str, v1_raw: &str, v2_raw: &str) {
    assert_eq!(
        extract_markdown_body(v1_raw),
        extract_markdown_body(v2_raw),
        "BODY DRIFT on '{entry_label}': Markdown body changed during migration"
    );
}

fn extract_markdown_body(raw: &str) -> &str {
    let Some(rest) = raw.strip_prefix("---\n") else {
        return raw;
    };
    let Some((_, after)) = rest.split_once("\n---") else {
        return raw;
    };
    after
        .strip_prefix("\r\n")
        .or_else(|| after.strip_prefix('\n'))
        .unwrap_or(after)
}

fn collect_leaf_strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Null => {}
        Value::Bool(b) => out.push(b.to_string()),
        Value::Number(n) => out.push(n.to_string()),
        Value::String(s) => out.push(s.trim().to_owned()),
        Value::Array(arr) => {
            for item in arr {
                collect_leaf_strings(item, out);
            }
        }
        Value::Object(map) => {
            for val in map.values() {
                collect_leaf_strings(val, out);
            }
        }
    }
}

fn collect_labeled_leaves(prefix: &str, v: &Value, out: &mut Vec<(String, String)>) {
    match v {
        Value::Null => {}
        Value::Bool(b) => out.push((prefix.to_owned(), b.to_string())),
        Value::Number(n) => out.push((prefix.to_owned(), n.to_string())),
        Value::String(s) => out.push((prefix.to_owned(), s.clone())),
        Value::Array(arr) => {
            for (idx, item) in arr.iter().enumerate() {
                collect_labeled_leaves(&format!("{prefix}[{idx}]"), item, out);
            }
        }
        Value::Object(map) => {
            for (k, val) in map {
                collect_labeled_leaves(&format!("{prefix}.{k}"), val, out);
            }
        }
    }
}

pub fn parse_yaml_fm_map(raw: &str) -> BTreeMap<String, Value> {
    let rest = raw.strip_prefix("---\n").unwrap();
    let (fm_str, _) = rest.split_once("\n---").unwrap();
    let yval: serde_yaml::Value = serde_yaml::from_str(fm_str).unwrap();
    let jval: Value = serde_json::to_value(yval).unwrap();
    jval.as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

#[allow(dead_code)]
pub fn write_rich_v1_corpus(src: &Path) -> (String, String, String, String) {
    let research = src.join("research-kb");
    let archive = src.join("archive-kb");
    write_corpus_schemas_and_static(&research, &archive);
    let long_texts = write_rich_claim_entry(&research);
    write_tasks_grant_and_nested(&research);
    long_texts
}

fn write_corpus_schemas_and_static(research: &Path, archive: &Path) {
    std::fs::create_dir_all(research.join("claims")).unwrap();
    std::fs::create_dir_all(research.join("tasks")).unwrap();
    std::fs::create_dir_all(research.join("events")).unwrap();
    std::fs::create_dir_all(research.join("nested")).unwrap();
    std::fs::create_dir_all(archive.join("orgs")).unwrap();

    std::fs::write(
        research.join("kb.yaml"),
        concat!(
            "name: research-kb\n",
            "description: Rich legacy v1 research KB\n",
            "relations:\n",
            "  funded_by:\n",
            "    inverse: funds\n",
            "types:\n",
            "  grant_award:\n",
            "    preset: connective\n",
            "    fields:\n",
            "      from: { type: ref }\n",
            "      to: { type: ref }\n",
            "      amount: { type: currency }\n",
        ),
    )
    .unwrap();
    std::fs::write(
        archive.join("kb.yaml"),
        "name: archive-kb\ndescription: Read-only archival reference KB\nread_only: true\n",
    )
    .unwrap();
    std::fs::write(research.join("README.md"), "# Research Root README\n").unwrap();
    std::fs::write(
        archive.join("orgs/org-acme.md"),
        "---\nid: org-acme\ntitle: Acme Foundation\ntype: org\n---\n\nArchival org record.\n",
    )
    .unwrap();
}

fn write_rich_claim_entry(research: &Path) -> (String, String, String, String) {
    let long_claim_val = format!(
        "Municipal transit grant 2024-TX-9001 obligated $48.2M across three corridor phases {}",
        "with verified quarterly disbursement milestones ".repeat(7)
    );
    let long_claim_span = format!(
        "Verbatim contract exhibit B clause 4.2 states that capital allocation tranche one {}",
        "remains subject to independent state comptroller audit review ".repeat(6)
    );
    let long_update_heading = format!(
        "Comprehensive third-party reconciliation completed across ledger revisions {}",
        "confirming all eight press and archival source citations without discrepancy ".repeat(4)
    );
    let long_link_note = format!(
        "Cross-KB funding chain established via Form 990 Schedule I grant schedule {}",
        "corroborating fiscal year 2024 disbursement and sub-recipient reporting ".repeat(5)
    );

    let mut sources_yaml = String::new();
    for i in 1..=8 {
        sources_yaml.push_str(&format!(
            "  - title: \"Press Investigation Part {i}\"\n    url: \"https://newsroom{i}.example.org/articles/transit-grant-{i}\"\n    publisher: \"Regional Wire {i}\"\n    date: \"2024-05-0{i}\"\n    archive_url: \"https://web.archive.org/web/2024050{i}/transit-{i}\"\n    page_number: {i}\n    author: \"Reporter {i}\"\n    docket_ref: \"DKT-2024-0{i}\"\n"
        ));
    }

    let rich_claim = format!(
        "---\n# Lead YAML comment preserved\nid: rich-claim\ntitle: Rich Claim Record # inline title comment\ntype: claim\nz_marker: keep-order-first # inline z comment\na_marker: keep-order-second\nevent_date_claim: \"2024-04-01\" # event claim comment\nsource_published_date: \"2024-04-05\"\nverification: source-verified\nlast_verified: \"2024-07-01\"\nverified_at: \"2024-07-01T15:45:00Z\"\nclaims:\n  - id: clm-1\n    type: obligation\n    value: \"{long_claim_val}\"\n    span: \"{long_claim_span}\"\n    qualifier: \"FY2024 audited figure\"\n    url: \"https://www.reuters.com/world/us/transit-grant-2024\"\n    read: fetched\n    verified_at: \"2024-05-14T10:30:00Z\"\n    exhibit_code: \"EXH-4B\"\nsources:\n{sources_yaml}links:\n  - kb: archive-kb\n    target: org-acme\n    relation: funded_by\n    note: \"{long_link_note}\"\n    confidence: high\n  - target: grant-2024\n    relation: awarded_to\n  - target: \"https://records.example.org/exhibit 42\"\n    relation: cites\n    note: \"External docket URL with spaces\"\n  - target: \"Senate Report 119-4\"\n    relation: supersedes\nupdates:\n  - date: \"2024-06-20\"\n    heading: \"{long_update_heading}\"\n    editor: alice\n---\n\n# Rich Claim Record\n\nBody text.\n"
    );
    std::fs::write(research.join("claims/rich-claim.md"), rich_claim).unwrap();
    (
        long_claim_val,
        long_claim_span,
        long_update_heading,
        long_link_note,
    )
}

fn write_tasks_grant_and_nested(research: &Path) {
    for (id, status, extra) in [
        (
            "task-backlog",
            "backlog",
            "retest_after: \"2026-11-15\" # keep retest comment\nparked_awaiting: \"foia-desk\"\nassignee: \"analyst-1\"\n",
        ),
        (
            "task-inprog",
            "in-progress",
            "blocked_by:\n  - task-backlog\npriority: \"urgent\"\n",
        ),
        ("task-claimed", "claimed", "priority: high\n"),
        ("task-dropped", "dropped", "priority: low\n"),
        ("task-decided", "decided", "priority: medium\n"),
    ] {
        let md = format!(
            "---\nid: {id}\ntitle: \"Task {id}\"\ntype: task\nstatus: {status}\n{extra}---\n\n# Task {id}\n\nWork item.\n"
        );
        std::fs::write(research.join(format!("tasks/{id}.md")), md).unwrap();
    }

    let grant_md = concat!(
        "---\n",
        "id: grant-2024\n",
        "title: Transit Grant Award 2024\n",
        "type: grant_award\n",
        "start_date: \"2024-01-01\"\n",
        "end_date: \"2024-12-31\"\n",
        "lat: 30.2672\n",
        "lon: -97.7431\n",
        "state: TX\n",
        "address: \"100 Congress Ave, Austin, TX\"\n",
        "amount: 48200000\n",
        "currency: USD\n",
        "fiscal_year: \"2024\"\n",
        "from: \"archive-kb:org-acme\"\n",
        "to: \"rich-claim\"\n",
        "---\n\n",
        "# Transit Grant Award 2024\n\nAward details.\n",
    );
    std::fs::write(research.join("events/grant-2024.md"), grant_md).unwrap();

    std::fs::write(
        research.join("nested/README.md"),
        "---\nid: nested-readme\ntitle: Nested Subdir README\ntype: note\nevent_date_claim: \"2024-03-03\"\n---\n\n# Nested README\n\nIndexed entry.\n",
    )
    .unwrap();
}
