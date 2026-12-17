use chrono::Utc;
use fes2_index::epistemic::{
    is_kb_self_citation_ref, is_kb_self_citation_ref_with_kbs, is_promoting_verification,
    is_promoting_verification_with_kbs, REDACTED_KB,
};
use fes2_index::{compute_epistemic_summary, KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{
    render_init_kb_yaml, EpistemicPolicySpec, EpistemicState, InitTemplate, KbSchema, MetaKind,
    MetaRecord, QueryRequest, ReadScope,
};
use fes2_patch::{create_entry_markdown, NewEntrySpec};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn make_verif(
    source_ref: Option<&str>,
    source_tier: Option<&str>,
    source_hash: Option<&str>,
) -> MetaRecord {
    let mut data = BTreeMap::new();
    if let Some(tier) = source_tier {
        data.insert("source_tier".into(), json!(tier));
    }
    if let Some(hash) = source_hash {
        data.insert("source_hash".into(), json!(hash));
    }
    MetaRecord {
        id: "v-1".into(),
        ts: Utc::now(),
        author: "auditor".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        value_hash: Some("blake3:abc".into()),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: source_ref.map(str::to_owned),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data,
        note: "check".into(),
    }
}

fn query_ids(
    idx: &SqliteIndex,
    scope: &ReadScope,
    q: &str,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let out = QueryPlanner::default().execute_query(
        idx,
        "lib",
        scope,
        &QueryRequest {
            text: Some(q.to_owned()),
            ..QueryRequest::default()
        },
    )?;
    Ok(out.hits.into_iter().map(|h| h.id).collect())
}

#[test]
fn fts5_implicit_conjunction_next_to_parens_and_nul_bytes_never_crash() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("fts3", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    for (id, title, body) in [
        (
            "doc-bond",
            "Municipal Bond Report",
            "Municipal revenue conduit and bond underwriting analysis.",
        ),
        (
            "doc-ice",
            "ICE Facility Audit",
            "ICE detention inspection report for county facility.",
        ),
        (
            "doc-other",
            "Municipal Park",
            "Municipal park benches with zero financing terms.",
        ),
    ] {
        std::fs::write(
            root.join(format!("{id}.md")),
            create_entry_markdown(&NewEntrySpec {
                id,
                title,
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &BTreeMap::new(),
                body,
            }),
        )?;
    }

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "fts3",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;
    let scope = ReadScope::from_kbs(["fts3"]);

    for (q, expected) in [
        ("municipal (conduit OR bond)", vec!["doc-bond"]),
        ("(municipal OR conduit) bond", vec!["doc-bond"]),
        ("(municipal) (bond)", vec!["doc-bond"]),
        ("(\"municipal\")(\"bond\")", vec!["doc-bond"]),
        ("ICE (detention)", vec!["doc-ice"]),
    ] {
        let hits = query_ids(&idx, &scope, q)?;
        assert_eq!(hits, expected, "query={q:?}");
    }

    // Embedded NUL bytes must never trigger SQLite `unterminated string` or FTS5 errors.
    for nul_q in [
        "municipal\0bond",
        "\"municipal\0bond\"",
        "conduit\0",
        "\0",
        "\"foo\0\" (\"bar\0\")",
    ] {
        let out = QueryPlanner::default().execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                text: Some(nul_q.to_owned()),
                ..QueryRequest::default()
            },
        )?;
        assert!(out.total <= 3, "nul_q={nul_q:?}");
    }
    Ok(())
}

#[test]
fn fts5_relaxed_or_keeps_negated_parenthesized_group_excluded() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("neg", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    for (id, body) in [
        ("doc-keep", "Alpha foo statement with clean context."),
        ("doc-has-baz", "Alpha foo statement mentioning baz."),
        ("doc-has-qux", "Beta bar statement mentioning qux."),
        ("doc-only-qux", "Unrelated qux note."),
    ] {
        std::fs::write(
            root.join(format!("{id}.md")),
            create_entry_markdown(&NewEntrySpec {
                id,
                title: id,
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &BTreeMap::new(),
                body,
            }),
        )?;
    }

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "neg",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;
    let scope = ReadScope::from_kbs(["neg"]);

    // No single doc has both `foo` and `bar`, so primary query relaxes to OR.
    // Negated parenthesized group `NOT (baz OR qux)` must exclude both `baz` and `qux`.
    let hits = query_ids(&idx, &scope, "foo AND bar NOT (baz OR qux)")?;
    assert_eq!(hits, vec!["doc-keep"]);
    Ok(())
}

#[test]
fn unquoted_numeric_identifiable_fields_are_indexed_in_identifiers_and_fts() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = concat!(
        "version: 2\n",
        "name: geo\n",
        "types:\n",
        "  county:\n",
        "    protocols:\n",
        "      identifiable:\n",
        "        schemes:\n",
        "          fips: fips\n",
        "    fields:\n",
        "      fips: { type: number }\n",
    );
    std::fs::write(root.join("kb.yaml"), kb_yaml)?;
    let schema = KbSchema::parse_yaml(kb_yaml)?;
    std::fs::write(
        root.join("yazoo.md"),
        "---\nid: yazoo-ms\ntitle: Yazoo County\ntype: county\nfips: 28163\n---\n\nMississippi delta.\n",
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "geo",
        root_dir: root,
        schema: &schema,
        schema_raw: kb_yaml,
    })?;
    let scope = ReadScope::from_kbs(["geo"]);

    let ident_val: String = idx.connection().query_row(
        "SELECT value FROM idx_identifier WHERE kb = 'geo' AND id = 'yazoo-ms' AND scheme = 'fips'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(ident_val, "28163");
    assert_eq!(query_ids(&idx, &scope, "28163")?, vec!["yazoo-ms"]);
    Ok(())
}

#[test]
fn citation_normalization_and_provenance_rules_block_bypasses_and_allow_external_refs() {
    let known = vec![
        "pub_kb".to_owned(),
        "other-kb".to_owned(),
        "sec_kb".to_owned(),
    ];

    for ext in [
        "local: documents/foo.txt",
        "Exhibit: A-1",
        "docket:2026-1234",
        "filing:p12",
        "usaspending:CONT_AWD_123",
    ] {
        assert!(!is_kb_self_citation_ref(ext), "stateless external={ext:?}");
        assert!(
            !is_kb_self_citation_ref_with_kbs(ext, &known),
            "known-kbs external={ext:?}"
        );
    }

    for self_cite in [
        "[[other-kb:entry-1]]",
        "[[other-kb:entry-1|Display Alias]]",
        "other-kb:entry-1#sec",
        "other-kb:entry-1^b1",
        "OTHER-KB:entry-1",
        "[[KB:entry-1#section|Note]]",
    ] {
        assert!(
            is_kb_self_citation_ref(self_cite),
            "stateless self={self_cite:?}"
        );
        assert!(
            is_kb_self_citation_ref_with_kbs(self_cite, &known),
            "known-kbs self={self_cite:?}"
        );
    }

    let default_policy = EpistemicPolicySpec::default();
    let strict_policy = EpistemicPolicySpec {
        require_primary_tier: true,
        allow_kb_self_citation: false,
    };

    // Tier 1A without source_ref or source_hash must NOT promote.
    let tier_only = make_verif(None, Some("1A"), None);
    let blank_ref_tier = make_verif(Some("   "), Some("1A"), None);
    let hash_only = make_verif(None, Some("1A"), Some("blake3:deadbeef"));
    let wf5_local = make_verif(Some("local: documents/foo.txt"), Some("1A"), None);
    let docket_ref = make_verif(Some("docket:2026-1234"), Some("1A"), None);

    assert!(!is_promoting_verification(&tier_only, &default_policy));
    assert!(!is_promoting_verification(&tier_only, &strict_policy));
    assert!(!is_promoting_verification(&blank_ref_tier, &default_policy));
    assert!(!is_promoting_verification(&blank_ref_tier, &strict_policy));
    assert!(is_promoting_verification(&hash_only, &strict_policy));
    assert!(is_promoting_verification_with_kbs(
        &wf5_local,
        &strict_policy,
        Some(&known)
    ));
    assert!(is_promoting_verification_with_kbs(
        &docket_ref,
        &strict_policy,
        Some(&known)
    ));
}

fn diamond_schema_yaml(name: &str) -> String {
    format!(
        concat!(
            "version: 2\nname: {name}\n",
            "relations:\n",
            "  depends_on: {{ inverse: depended_on_by, epistemic_role: depends_on }}\n",
            "types:\n",
            "  claim:\n",
            "    fields:\n",
            "      status: {{ type: text }}\n",
            "      depends_on: {{ type: ref_list }}\n",
            "  dep_link:\n",
            "    protocols:\n",
            "      connective:\n",
            "        from: src\n",
            "        to: dst\n",
            "        relation: depends_on\n",
            "        epistemic_role: depends_on\n",
            "    fields:\n",
            "      status: {{ type: text }}\n",
            "      src: {{ type: ref }}\n",
            "      dst: {{ type: ref }}\n",
        ),
        name = name
    )
}

fn write_test_doc(
    dir: &std::path::Path,
    id: &str,
    ty: &str,
    fields: BTreeMap<String, serde_json::Value>,
) -> std::io::Result<()> {
    std::fs::write(
        dir.join(format!("{id}.md")),
        create_entry_markdown(&NewEntrySpec {
            id,
            title: id,
            entry_type: ty,
            summary: None,
            tags: &[],
            fields: &fields,
            body: "Body.",
        }),
    )
}

#[test]
fn compromised_premises_diamond_dedups_visible_node_and_skips_refuted_connective_via() -> TestResult
{
    let tmp = TempDir::new()?;
    let pub_dir = tmp.path().join("pub_kb");
    let sec_dir = tmp.path().join("sec_kb");
    std::fs::create_dir_all(&pub_dir)?;
    std::fs::create_dir_all(&sec_dir)?;

    let pub_yaml = diamond_schema_yaml("pub_kb");
    let sec_yaml = diamond_schema_yaml("sec_kb");
    std::fs::write(pub_dir.join("kb.yaml"), &pub_yaml)?;
    std::fs::write(sec_dir.join("kb.yaml"), &sec_yaml)?;
    let pub_schema = KbSchema::parse_yaml(&pub_yaml)?;
    let sec_schema = KbSchema::parse_yaml(&sec_yaml)?;

    // Diamond: short restricted path (root -> sec_kb:bridge -> pub_kb:bad)
    // AND longer visible path (root -> pub_kb:m1 -> pub_kb:m2 -> pub_kb:bad).
    let dep = |targets: &[&str]| BTreeMap::from([("depends_on".into(), json!(targets))]);
    write_test_doc(&pub_dir, "root", "claim", dep(&["sec_kb:bridge", "m1"]))?;
    write_test_doc(&pub_dir, "m1", "claim", dep(&["m2"]))?;
    write_test_doc(&pub_dir, "m2", "claim", dep(&["bad"]))?;
    write_test_doc(
        &pub_dir,
        "bad",
        "claim",
        BTreeMap::from([("status".into(), json!("refuted"))]),
    )?;
    write_test_doc(&sec_dir, "bridge", "claim", dep(&["pub_kb:bad"]))?;

    // Refuted connective `via` link must NOT compromise `root-via`.
    write_test_doc(&pub_dir, "root-via", "claim", BTreeMap::new())?;
    write_test_doc(
        &pub_dir,
        "link-refuted",
        "dep_link",
        BTreeMap::from([
            ("status".into(), json!("refuted")),
            ("src".into(), json!("root-via")),
            ("dst".into(), json!("bad")),
        ]),
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "pub_kb",
        root_dir: &pub_dir,
        schema: &pub_schema,
        schema_raw: &pub_yaml,
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "sec_kb",
        root_dir: &sec_dir,
        schema: &sec_schema,
        schema_raw: &sec_yaml,
    })?;

    let pub_scope = ReadScope::from_kbs(["pub_kb"]);
    let diamond = compute_epistemic_summary(&idx, "pub_kb", "root", &pub_scope)?;
    assert_eq!(diamond.state, EpistemicState::Compromised);
    assert_eq!(diamond.compromised_premises.len(), 1);
    assert_eq!(diamond.compromised_premises[0].kb, "pub_kb");
    assert_eq!(diamond.compromised_premises[0].id, "bad");
    assert!(!diamond
        .compromised_premises
        .iter()
        .any(|d| d.kb == REDACTED_KB));

    let via_ep = compute_epistemic_summary(&idx, "pub_kb", "root-via", &pub_scope)?;
    assert_eq!(via_ep.state, EpistemicState::Unverified);
    assert!(via_ep.compromised_premises.is_empty());
    Ok(())
}
