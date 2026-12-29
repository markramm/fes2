use chrono::Utc;
use fes2_index::epistemic::{
    is_kb_self_citation_ref, is_promoting_verification, REDACTED_ID, REDACTED_KB,
};
use fes2_index::{compute_epistemic_summary, KbDiskSource, SqliteIndex};
use fes2_model::{
    compute_item_value_hash, render_init_kb_yaml, EntryId, EpistemicPolicySpec, EpistemicState,
    InitTemplate, KbSchema, MetaAnchorTarget, MetaKind, MetaRecord, ReadScope,
};
use fes2_patch::{
    compute_target_hash, create_entry_markdown, encode_meta_jsonl_line, parse_entry, NewEntrySpec,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn write_meta(root: &Path, eid: &str, rec: &MetaRecord) -> TestResult {
    let meta_dir = root.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let id = EntryId::parse(eid)?;
    let path = meta_dir.join(id.encoded_meta_filename());
    let line = encode_meta_jsonl_line(rec)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    f.write_all(line.as_bytes())?;
    Ok(())
}

fn make_verif(
    id: &str,
    vhash: String,
    source_ref: Option<&str>,
    source_tier: Option<&str>,
) -> MetaRecord {
    let mut data = BTreeMap::new();
    if let Some(tier) = source_tier {
        data.insert("source_tier".into(), json!(tier));
    }
    MetaRecord {
        id: id.into(),
        ts: Utc::now(),
        author: "auditor".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        value_hash: Some(vhash),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: source_ref.map(str::to_owned),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data,
        note: "verification check".into(),
    }
}

fn write_claim_entry(
    dir: &Path,
    id: &str,
    fields: BTreeMap<String, serde_json::Value>,
) -> std::io::Result<()> {
    std::fs::write(
        dir.join(format!("{id}.md")),
        create_entry_markdown(&NewEntrySpec {
            id,
            title: id,
            entry_type: "claim",
            summary: None,
            tags: &[],
            fields: &fields,
            body: "Body.",
        }),
    )
}

#[test]
fn epistemic_read_scope_redacts_restricted_cross_kb_ids() -> TestResult {
    let tmp = TempDir::new()?;
    let pub_dir = tmp.path().join("pub_kb");
    let sec_dir = tmp.path().join("sec_kb");
    std::fs::create_dir_all(&pub_dir)?;
    std::fs::create_dir_all(&sec_dir)?;

    let pub_yaml = render_init_kb_yaml("pub_kb", InitTemplate::Notes);
    let sec_yaml = render_init_kb_yaml("sec_kb", InitTemplate::Notes);
    std::fs::write(pub_dir.join("kb.yaml"), &pub_yaml)?;
    std::fs::write(sec_dir.join("kb.yaml"), &sec_yaml)?;
    let pub_schema = KbSchema::parse_yaml(&pub_yaml)?;
    let sec_schema = KbSchema::parse_yaml(&sec_yaml)?;

    write_claim_entry(&pub_dir, "claim-1", BTreeMap::new())?;
    write_claim_entry(
        &pub_dir,
        "claim-2",
        BTreeMap::from([("depends_on".into(), json!(["sec_kb:refuted-secret"]))]),
    )?;
    write_claim_entry(
        &pub_dir,
        "claim-3",
        BTreeMap::from([("depends_on".into(), json!(["sec_kb:bridge-secret"]))]),
    )?;
    write_claim_entry(
        &pub_dir,
        "bad-pub",
        BTreeMap::from([("status".into(), json!("refuted"))]),
    )?;
    write_claim_entry(
        &sec_dir,
        "sup-secret",
        BTreeMap::from([("supports".into(), json!(["pub_kb:claim-1"]))]),
    )?;
    write_claim_entry(
        &sec_dir,
        "contra-secret",
        BTreeMap::from([("contradicts".into(), json!(["pub_kb:claim-1"]))]),
    )?;
    write_claim_entry(
        &sec_dir,
        "refuted-secret",
        BTreeMap::from([("status".into(), json!("refuted"))]),
    )?;
    write_claim_entry(
        &sec_dir,
        "bridge-secret",
        BTreeMap::from([("depends_on".into(), json!(["pub_kb:bad-pub"]))]),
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

    assert_read_scope_redaction(&idx)?;
    Ok(())
}

fn assert_read_scope_redaction(idx: &SqliteIndex) -> TestResult {
    let pub_scope = ReadScope::from_kbs(["pub_kb"]);
    let both_scope = ReadScope::from_kbs(["pub_kb", "sec_kb"]);

    let c1_pub = compute_epistemic_summary(idx, "pub_kb", "claim-1", &pub_scope)?;
    assert_eq!(c1_pub.state, EpistemicState::Unverified);
    assert!(c1_pub.supported_by.is_empty());
    assert!(c1_pub.contradicted_by.is_empty());

    let c1_both = compute_epistemic_summary(idx, "pub_kb", "claim-1", &both_scope)?;
    assert_eq!(c1_both.state, EpistemicState::Contested);
    assert_eq!(c1_both.supported_by, vec!["sec_kb:sup-secret"]);
    assert_eq!(c1_both.contradicted_by, vec!["sec_kb:contra-secret"]);

    let c2_pub = compute_epistemic_summary(idx, "pub_kb", "claim-2", &pub_scope)?;
    assert_eq!(c2_pub.state, EpistemicState::Compromised);
    assert_eq!(c2_pub.compromised_premises.len(), 1);
    assert_eq!(c2_pub.compromised_premises[0].kb, REDACTED_KB);
    assert_eq!(c2_pub.compromised_premises[0].id, REDACTED_ID);
    assert_eq!(
        c2_pub.compromised_premises[0].state,
        EpistemicState::Refuted
    );
    assert!(!c2_pub.compromised_premises[0].reason.contains("sec_kb"));
    assert!(!c2_pub.compromised_premises[0]
        .reason
        .contains("refuted-secret"));

    let c3_pub = compute_epistemic_summary(idx, "pub_kb", "claim-3", &pub_scope)?;
    assert_eq!(c3_pub.state, EpistemicState::Compromised);
    assert_eq!(c3_pub.compromised_premises.len(), 1);
    assert_eq!(c3_pub.compromised_premises[0].kb, REDACTED_KB);
    assert_eq!(c3_pub.compromised_premises[0].id, REDACTED_ID);

    let c2_both = compute_epistemic_summary(idx, "pub_kb", "claim-2", &both_scope)?;
    assert_eq!(c2_both.compromised_premises[0].kb, "sec_kb");
    assert_eq!(c2_both.compromised_premises[0].id, "refuted-secret");
    Ok(())
}

#[test]
fn status_supported_never_self_promotes_and_refuted_sources_deactivate_edges() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("ep", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let write_claim = |id: &str, fields: BTreeMap<String, serde_json::Value>| {
        std::fs::write(
            root.join(format!("{id}.md")),
            create_entry_markdown(&NewEntrySpec {
                id,
                title: id,
                entry_type: "claim",
                summary: None,
                tags: &[],
                fields: &fields,
                body: "Claim body.",
            }),
        )
    };

    // status: supported with zero verifications / edges stays Unverified.
    write_claim(
        "c-self",
        BTreeMap::from([("status".into(), json!("supported"))]),
    )?;
    write_claim("c-sup-target", BTreeMap::new())?;
    write_claim("c-con-target", BTreeMap::new())?;
    write_claim(
        "src-sup",
        BTreeMap::from([
            ("status".into(), json!("hypothesis")),
            ("supports".into(), json!(["c-sup-target"])),
        ]),
    )?;
    write_claim(
        "src-con",
        BTreeMap::from([
            ("status".into(), json!("hypothesis")),
            ("contradicts".into(), json!(["c-con-target"])),
        ]),
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    let src = KbDiskSource {
        kb_name: "ep",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    let scope = ReadScope::from_kbs(["ep"]);
    idx.sync_kb(&src)?;

    assert_eq!(
        compute_epistemic_summary(&idx, "ep", "c-self", &scope)?.state,
        EpistemicState::Unverified
    );
    assert_eq!(
        compute_epistemic_summary(&idx, "ep", "c-sup-target", &scope)?.state,
        EpistemicState::Supported
    );
    assert_eq!(
        compute_epistemic_summary(&idx, "ep", "c-con-target", &scope)?.state,
        EpistemicState::Contested
    );

    // Refuting src-sup and retracting src-con deactivates their outgoing supports/contradicts edges.
    write_claim(
        "src-sup",
        BTreeMap::from([
            ("status".into(), json!("refuted")),
            ("supports".into(), json!(["c-sup-target"])),
        ]),
    )?;
    write_claim(
        "src-con",
        BTreeMap::from([
            ("status".into(), json!("retracted")),
            ("contradicts".into(), json!(["c-con-target"])),
        ]),
    )?;
    idx.sync_kb(&src)?;

    let sup_after = compute_epistemic_summary(&idx, "ep", "c-sup-target", &scope)?;
    assert_eq!(sup_after.state, EpistemicState::Unverified);
    assert!(sup_after.supported_by.is_empty());

    let con_after = compute_epistemic_summary(&idx, "ep", "c-con-target", &scope)?;
    assert_eq!(con_after.state, EpistemicState::Unverified);
    assert!(con_after.contradicted_by.is_empty());
    Ok(())
}

#[test]
fn is_promoting_verification_enforces_provenance_cross_kb_refs_and_policy() -> TestResult {
    for kb_ref in [
        "kb:other",
        "KB:events/1",
        "research:claim-1",
        "my-kb:sub/n1",
    ] {
        assert!(is_kb_self_citation_ref(kb_ref), "expected kb ref: {kb_ref}");
    }
    for ext_ref in [
        "https://example.org/doc",
        "http://sec.gov/filing.pdf",
        "proviso:record:12345",
        "doi:10.1000/xyz",
        "sha256:abcdef012345",
        "filing.pdf",
        "envoy-access.log#L42",
        "C:/docs/filing.pdf",
    ] {
        assert!(
            !is_kb_self_citation_ref(ext_ref),
            "expected external ref: {ext_ref}"
        );
    }

    let default_policy = EpistemicPolicySpec::default();
    let strict_policy = EpistemicPolicySpec {
        require_primary_tier: true,
        allow_kb_self_citation: false,
    };
    let self_cite_allowed = EpistemicPolicySpec {
        require_primary_tier: false,
        allow_kb_self_citation: true,
    };

    let empty_prov = make_verif("v0", "blake3:abc".into(), None, None);
    let blank_prov = make_verif("v0b", "blake3:abc".into(), Some("   "), None);
    let cross_kb = make_verif("v1", "blake3:abc".into(), Some("research:c1"), Some("1A"));
    let untiered_ext = make_verif("v2", "blake3:abc".into(), Some("filing.pdf"), None);
    let tier3 = make_verif("v3", "blake3:abc".into(), Some("blog.html"), Some("3"));
    let tier1a = make_verif("v4", "blake3:abc".into(), Some("filing.pdf"), Some("1A"));
    let tier2 = make_verif(
        "v5",
        "blake3:abc".into(),
        Some("https://news.example/story"),
        Some("2"),
    );

    assert!(!is_promoting_verification(&empty_prov, &default_policy));
    assert!(!is_promoting_verification(&blank_prov, &default_policy));
    assert!(!is_promoting_verification(&cross_kb, &default_policy));
    assert!(is_promoting_verification(&cross_kb, &self_cite_allowed));
    assert!(is_promoting_verification(&untiered_ext, &default_policy));
    assert!(!is_promoting_verification(&untiered_ext, &strict_policy));
    assert!(!is_promoting_verification(&tier3, &default_policy));
    assert!(!is_promoting_verification(&tier3, &strict_policy));
    assert!(is_promoting_verification(&tier1a, &strict_policy));
    assert!(is_promoting_verification(&tier2, &strict_policy));
    Ok(())
}

#[test]
fn kb_yaml_require_primary_tier_is_honored_end_to_end() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = format!(
        "{}\nepistemic:\n  require_primary_tier: true\n",
        render_init_kb_yaml("strict", InitTemplate::Notes)
    );
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;
    let scope = ReadScope::from_kbs(["strict"]);

    let md = create_entry_markdown(&NewEntrySpec {
        id: "c-strict",
        title: "Strict Claim",
        entry_type: "claim",
        summary: None,
        tags: &[],
        fields: &BTreeMap::new(),
        body: "Primary filing required.",
    });
    std::fs::write(root.join("c-strict.md"), &md)?;
    let parsed = parse_entry(&md)?;
    let vhash = compute_target_hash(&parsed, &MetaAnchorTarget::Entry, None)?;

    write_meta(
        root,
        "c-strict",
        &make_verif("m1", vhash.clone(), None, None),
    )?;
    write_meta(
        root,
        "c-strict",
        &make_verif("m2", vhash.clone(), Some("filing.pdf"), None),
    )?;
    write_meta(
        root,
        "c-strict",
        &make_verif("m3", vhash.clone(), Some("other-kb:note-1"), Some("1A")),
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.set_known_library_kbs(["strict", "other-kb"]);
    let src = KbDiskSource {
        kb_name: "strict",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    idx.sync_kb(&src)?;
    let ep_before = compute_epistemic_summary(&idx, "strict", "c-strict", &scope)?;
    assert_eq!(ep_before.state, EpistemicState::Unverified);
    assert_eq!(ep_before.verified_anchors, 0);

    write_meta(
        root,
        "c-strict",
        &make_verif("m4", vhash, Some("proviso:record:42"), Some("1A")),
    )?;
    idx.sync_kb(&src)?;
    let ep_after = compute_epistemic_summary(&idx, "strict", "c-strict", &scope)?;
    assert_eq!(ep_after.state, EpistemicState::Verified);
    assert_eq!(ep_after.verified_anchors, 1);
    Ok(())
}

#[test]
fn rejected_sources_non_positive_verdicts_and_redacted_state_dedup() -> TestResult {
    let default_policy = EpistemicPolicySpec::default();
    let strict_policy = EpistemicPolicySpec {
        require_primary_tier: true,
        allow_kb_self_citation: false,
    };

    // Non-positive verdicts and whitespace-only source_tier never promote.
    for verdict in [
        "wrong",
        "overstated",
        "understated",
        "unconfirmed",
        "unknown",
    ] {
        let mut rec = make_verif(
            "v-neg",
            "blake3:abc".into(),
            Some("https://sec.gov/1"),
            Some("1A"),
        );
        rec.verdict = Some(verdict.into());
        assert!(
            !is_promoting_verification(&rec, &default_policy),
            "verdict={verdict} must not promote"
        );
    }
    let blank_tier = make_verif(
        "v-blank-tier",
        "blake3:abc".into(),
        Some("https://sec.gov/1"),
        Some("   "),
    );
    assert!(!is_promoting_verification(&blank_tier, &strict_policy));
    assert!(is_promoting_verification(&blank_tier, &default_policy));

    // Multiple restricted refuted premises deduplicate to one redacted Refuted row;
    // rejected source deactivates outgoing supports edge.
    let tmp = TempDir::new()?;
    let pub_dir = tmp.path().join("pub_kb");
    let sec_dir = tmp.path().join("sec_kb");
    std::fs::create_dir_all(&pub_dir)?;
    std::fs::create_dir_all(&sec_dir)?;
    let pub_yaml = render_init_kb_yaml("pub_kb", InitTemplate::Notes);
    let sec_yaml = render_init_kb_yaml("sec_kb", InitTemplate::Notes);
    std::fs::write(pub_dir.join("kb.yaml"), &pub_yaml)?;
    std::fs::write(sec_dir.join("kb.yaml"), &sec_yaml)?;
    let pub_schema = KbSchema::parse_yaml(&pub_yaml)?;
    let sec_schema = KbSchema::parse_yaml(&sec_yaml)?;

    write_claim_entry(
        &pub_dir,
        "c-multi",
        BTreeMap::from([(
            "depends_on".into(),
            json!(["sec_kb:ref-a", "sec_kb:ref-b", "sec_kb:missing-secret"]),
        )]),
    )?;
    write_claim_entry(&pub_dir, "c-rej-target", BTreeMap::new())?;
    write_claim_entry(
        &pub_dir,
        "src-rejected",
        BTreeMap::from([
            ("status".into(), json!("rejected")),
            ("supports".into(), json!(["c-rej-target"])),
        ]),
    )?;
    write_claim_entry(
        &sec_dir,
        "ref-a",
        BTreeMap::from([("status".into(), json!("refuted"))]),
    )?;
    write_claim_entry(
        &sec_dir,
        "ref-b",
        BTreeMap::from([("status".into(), json!("retracted"))]),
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
    let rej_ep = compute_epistemic_summary(&idx, "pub_kb", "c-rej-target", &pub_scope)?;
    assert_eq!(rej_ep.state, EpistemicState::Unverified);
    assert!(rej_ep.supported_by.is_empty());

    let multi_ep = compute_epistemic_summary(&idx, "pub_kb", "c-multi", &pub_scope)?;
    assert_eq!(multi_ep.state, EpistemicState::Compromised);
    // Two restricted refuted premises dedup to a single redacted entry; missing restricted premise is hidden.
    assert_eq!(multi_ep.compromised_premises.len(), 1);
    assert_eq!(multi_ep.compromised_premises[0].kb, REDACTED_KB);
    assert_eq!(multi_ep.compromised_premises[0].id, REDACTED_ID);
    assert_eq!(
        multi_ep.compromised_premises[0].state,
        EpistemicState::Refuted
    );
    Ok(())
}

/// An index that an earlier release built holds anchor counts made while a moved record still
/// counted as a check. Its files are unchanged, so only the rule version can force a recount.
#[test]
fn an_index_built_while_moved_records_counted_is_counted_again() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("moves", InitTemplate::Research);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;
    write_claim_entry(root, "c1", BTreeMap::new())?;
    let src = KbDiskSource {
        kb_name: "moves",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&src)?;
    idx.connection()
        .execute("UPDATE idx_entry SET verified_anchors = 1", [])?;
    let scope = ReadScope::from_kbs(["moves"]);
    idx.sync_kb(&src)?;
    let kept = compute_epistemic_summary(&idx, "moves", "c1", &scope)?;
    assert_eq!(
        kept.verified_anchors, 1,
        "unchanged files are not recounted"
    );

    idx.connection().execute(
        "UPDATE idx_kb_state SET schema_hash = 'v6-fts3-meta1-links3-nested1-dc1-paths2:'
             || substr(schema_hash, instr(schema_hash, ':') + 1)",
        [],
    )?;
    idx.sync_kb(&src)?;
    let recounted = compute_epistemic_summary(&idx, "moves", "c1", &scope)?;
    assert_eq!(recounted.verified_anchors, 0);
    Ok(())
}

/// An index built when a record of a source was matched by its URL alone counts a check of the
/// second of two sources with one URL as stale (`meta2`, `meta3`). Its files are unchanged too.
#[test]
fn an_index_built_when_sources_were_matched_by_url_alone_is_counted_again() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("urls", InitTemplate::Research);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;
    let url = "https://example.org/a";
    let second = json!({"title": "B", "url": url});
    let sources = json!([{"title": "A", "url": url}, second]);
    write_claim_entry(root, "c1", BTreeMap::from([("sources".into(), sources)]))?;
    let hash = compute_item_value_hash("sources", &second)?;
    let mut rec = make_verif("m-1", hash, Some(url), None);
    rec.target = "field:sources".into();
    rec.data = BTreeMap::from([
        ("source_key".into(), json!("sources")),
        ("item_id".into(), json!(url)),
        ("source_index".into(), json!(1)),
    ]);
    write_meta(root, "c1", &rec)?;
    let src = KbDiskSource {
        kb_name: "urls",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&src)?;
    let scope = ReadScope::from_kbs(["urls"]);
    for old in ["meta2", "meta3"] {
        idx.connection().execute(
            "UPDATE idx_entry SET verified_anchors = 0, stale_anchors = 1",
            [],
        )?;
        idx.connection().execute(
            "UPDATE idx_kb_state SET schema_hash = 'v6-fts3-' || ?1 || '-links3-nested1-dc1-paths2:'
                 || substr(schema_hash, instr(schema_hash, ':') + 1)",
            [old],
        )?;
        idx.sync_kb(&src)?;
        let got = compute_epistemic_summary(&idx, "urls", "c1", &scope)?;
        assert_eq!((got.verified_anchors, got.stale_anchors), (1, 0), "{old}");
        assert_eq!(got.state, EpistemicState::Verified, "{old}");
    }
    Ok(())
}
