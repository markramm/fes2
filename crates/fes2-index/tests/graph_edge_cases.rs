use chrono::Utc;
use fes2_index::{KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{
    EntryId, EntryKey, ErrorCode, KbSchema, MetaAnchorTarget, MetaKind, MetaRecord, QueryOutcome,
    QueryRequest, ReadScope, WhereClause, WhereOperator,
};
use fes2_patch::{compute_target_hash, encode_meta_jsonl_line, parse_entry};
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn edge_kb_yaml(name: &str) -> String {
    format!(
        r#"version: 2
name: {name}
relations:
  parent_org: {{ inverse: child_orgs, topology: tree, parent: dst }}
  depends_on: {{ inverse: depended_on_by, topology: dag }}
  owns: {{ inverse: owned_via }}
  owner: {{ inverse: owned_by }}
  asset: {{ inverse: asset_of }}
types:
  entity:
    fields:
      parent_org: {{ type: ref, target_types: [entity, "secret:entity"], inverse: child_orgs }}
      depends_on: {{ type: ref_list, target_types: [entity], inverse: depended_on_by }}
  ownership:
    protocols:
      temporal: {{ start: start_date, end: end_date }}
      connective:
        from: owner
        to: asset
        relation: owns
    fields:
      start_date: {{ type: text }}
      end_date: {{ type: text }}
      owner: {{ type: ref, target_types: [entity, "secret:entity"], inverse: owned_by }}
      asset: {{ type: ref, target_types: [entity, "secret:entity"], inverse: asset_of }}
"#
    )
}

fn append_verif_record(
    root: &Path,
    eid: &str,
    value_hash: String,
    source_tier: &str,
) -> TestResult {
    let meta_dir = root.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let id = EntryId::parse_lenient(eid)?;
    let rec = MetaRecord {
        id: "v-1".into(),
        ts: Utc::now(),
        author: "reviewer".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        value_hash: Some(value_hash),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("registry-filing".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::from([
            ("source_tier".into(), serde_json::json!(source_tier)),
            ("as_of".into(), serde_json::json!("2025-05-01")),
        ]),
        note: "checked".into(),
    };
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(meta_dir.join(id.encoded_meta_filename()))?;
    f.write_all(encode_meta_jsonl_line(&rec)?.as_bytes())?;
    Ok(())
}

fn write_edge_case_entries(pub_dir: &Path, sec_dir: &Path) -> TestResult {
    let own_fresh_md = "---\nid: own-fresh\ntitle: Fresh Stake\ntype: ownership\nowner: holding\nasset: mid-co\nstart_date: \"2025-01-01\"\nend_date: \"2026-01-01\"\n---\n\nFresh.\n";
    let own_stale_md = "---\nid: own-stale\ntitle: Stale Stake\ntype: ownership\nowner: holding\nasset: stale-co\nstart_date: \"2025-01-01\"\nend_date: \"2026-01-01\"\n---\n\nStale.\n";
    let own_old_fresh_md = "---\nid: own-old-fresh\ntitle: Old Fresh Stake\ntype: ownership\nowner: holding\nasset: old-co\nstart_date: \"2020-01-01\"\nend_date: \"2020-12-31\"\n---\n\nOld.\n";
    let own_unverified_md = "---\nid: own-unverified\ntitle: Unverified Stake\ntype: ownership\nowner: holding\nasset: unverified-co\nstart_date: \"2025-01-01\"\n---\n\nUnverified.\n";

    let files = [
        ("holding.md", "---\nid: holding\ntitle: Holding\ntype: entity\n---\n\nRoot.\n"),
        ("mid-co.md", "---\nid: mid-co\ntitle: Mid Co\ntype: entity\nparent_org: holding\ndepends_on: [holding]\n---\n\nMid.\n"),
        ("leaf-co.md", "---\nid: leaf-co\ntitle: Leaf Co\ntype: entity\nparent_org: mid-co\ndepends_on: [mid-co]\n---\n\nLeaf.\n"),
        ("stale-co.md", "---\nid: stale-co\ntitle: Stale Co\ntype: entity\n---\n\nStale target.\n"),
        ("old-co.md", "---\nid: old-co\ntitle: Old Co\ntype: entity\n---\n\nOld target.\n"),
        ("unverified-co.md", "---\nid: unverified-co\ntitle: Unverified Co\ntype: entity\n---\n\nUnverified target.\n"),
        ("self-loop.md", "---\nid: self-loop\ntitle: Self Loop\ntype: entity\ndepends_on: [self-loop]\n---\n\nSelf.\n"),
        ("isolated.md", "---\nid: isolated\ntitle: Isolated\ntype: entity\n---\n\nIsolated.\n"),
        ("own-fresh.md", own_fresh_md),
        ("own-stale.md", own_stale_md),
        ("own-old-fresh.md", own_old_fresh_md),
        ("own-unverified.md", own_unverified_md),
    ];
    for (name, body) in files {
        std::fs::write(pub_dir.join(name), body)?;
    }
    std::fs::write(
        sec_dir.join("secret-bridge.md"),
        "---\nid: secret-bridge\ntitle: Secret Bridge\ntype: ownership\nowner: \"corp:holding\"\nasset: \"corp:isolated\"\nstart_date: \"2025-01-01\"\n---\n\nBridge.\n",
    )?;

    let hash_fresh =
        compute_target_hash(&parse_entry(own_fresh_md)?, &MetaAnchorTarget::Entry, None)?;
    append_verif_record(pub_dir, "own-fresh", hash_fresh, "1A")?;

    let hash_old = compute_target_hash(
        &parse_entry(own_old_fresh_md)?,
        &MetaAnchorTarget::Entry,
        None,
    )?;
    append_verif_record(pub_dir, "own-old-fresh", hash_old, "1A")?;

    // Mismatched hash produces state = "stale"
    append_verif_record(pub_dir, "own-stale", "blake3:000000".into(), "1A")?;
    Ok(())
}

fn setup_edge_case_index() -> Result<(TempDir, SqliteIndex, KbSchema), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let pub_dir = tmp.path().join("corp");
    let sec_dir = tmp.path().join("secret");
    std::fs::create_dir_all(&pub_dir)?;
    std::fs::create_dir_all(&sec_dir)?;
    let pub_y = edge_kb_yaml("corp");
    let sec_y = edge_kb_yaml("secret");
    std::fs::write(pub_dir.join("kb.yaml"), &pub_y)?;
    std::fs::write(sec_dir.join("kb.yaml"), &sec_y)?;
    write_edge_case_entries(&pub_dir, &sec_dir)?;

    let pub_schema = KbSchema::parse_yaml(&pub_y)?;
    let sec_schema = KbSchema::parse_yaml(&sec_y)?;
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "corp",
        root_dir: &pub_dir,
        schema: &pub_schema,
        schema_raw: &pub_y,
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "secret",
        root_dir: &sec_dir,
        schema: &sec_schema,
        schema_raw: &sec_y,
    })?;
    Ok((tmp, idx, pub_schema))
}

fn run_graph_clauses(
    idx: &SqliteIndex,
    scope: &ReadScope,
    clauses: Vec<WhereClause>,
) -> Result<Vec<String>, fes2_model::FesError> {
    let out: QueryOutcome = QueryPlanner::default().execute_query(
        idx,
        "lib",
        scope,
        &QueryRequest {
            where_clauses: clauses,
            sort: Some("id:asc".into()),
            ..QueryRequest::default()
        },
    )?;
    Ok(out.hits.into_iter().map(|h| h.id).collect())
}

fn run_graph_exprs(
    idx: &SqliteIndex,
    scope: &ReadScope,
    exprs: &[&str],
) -> Result<Vec<String>, fes2_model::FesError> {
    let clauses = exprs
        .iter()
        .map(|s| WhereClause::parse_expr(s))
        .collect::<Result<Vec<_>, _>>()?;
    run_graph_clauses(idx, scope, clauses)
}

#[test]
fn graph_via_verifiable_state_and_temporal_overlaps_filter_connectives() -> TestResult {
    let (_tmp, idx, _) = setup_edge_case_index()?;
    let scope = ReadScope::from_kbs(["corp"]);

    // Fresh verification filter includes own-fresh (mid-co) and own-old-fresh (old-co),
    // excluding own-stale (stale-co) and own-unverified (unverified-co).
    assert_eq!(
        run_graph_exprs(
            &idx,
            &scope,
            &[
                "graph.reachable(owns)=corp:holding",
                "graph.via.verifiable.state=fresh",
            ],
        )?,
        ["mid-co", "old-co"]
    );

    // Combining via.verifiable.state=fresh with `graph.via.temporal OVERLAPS 2025-06`
    // (both parsed expression and structured WhereOperator::Overlaps) keeps ONLY mid-co.
    assert_eq!(
        run_graph_exprs(
            &idx,
            &scope,
            &[
                "graph.reachable(owns)=corp:holding",
                "graph.via.verifiable.state=fresh",
                "graph.via.temporal OVERLAPS 2025-06",
            ],
        )?,
        ["mid-co"]
    );
    assert_eq!(
        run_graph_clauses(
            &idx,
            &scope,
            vec![
                WhereClause::new("graph.reachable(owns)", WhereOperator::Eq, "corp:holding"),
                WhereClause::new("graph.via.verifiable.state", WhereOperator::Eq, "fresh"),
                WhereClause::new("graph.via.temporal", WhereOperator::Overlaps, "2025-06"),
            ],
        )?,
        ["mid-co"]
    );

    // Direct ref edges (no via_kb/via_id) must be filtered out when graph.via.* is active.
    assert_eq!(
        run_graph_exprs(
            &idx,
            &scope,
            &[
                "graph.ancestors_of(parent_org)=corp:leaf-co",
                "graph.via.verifiable.state=fresh",
            ],
        )?,
        Vec::<String>::new()
    );
    Ok(())
}

#[test]
fn graph_negation_upstream_downstream_and_self_loop_cycles() -> TestResult {
    let (_tmp, idx, _) = setup_edge_case_index()?;
    let scope = ReadScope::from_kbs(["corp"]);

    // Negation: exclude descendants of holding (leaf-co, mid-co) while keeping entities only.
    assert_eq!(
        run_graph_exprs(
            &idx,
            &scope,
            &[
                "type=entity",
                "graph.descendants_of(parent_org)!=corp:holding",
            ],
        )?,
        [
            "holding",
            "isolated",
            "old-co",
            "self-loop",
            "stale-co",
            "unverified-co",
        ]
    );

    // upstream_of(depends_on)=mid-co -> nodes that transitively depend on mid-co (leaf-co).
    assert_eq!(
        run_graph_exprs(&idx, &scope, &["graph.upstream_of(depends_on)=corp:mid-co"])?,
        ["leaf-co"]
    );
    // downstream_of(depends_on)=leaf-co -> nodes leaf-co transitively depends on (holding, mid-co).
    assert_eq!(
        run_graph_exprs(
            &idx,
            &scope,
            &["graph.downstream_of(depends_on)=corp:leaf-co"],
        )?,
        ["holding", "mid-co"]
    );
    // Negated upstream_of / downstream_of: excludes holding & mid-co (downstream of leaf-co)
    // as well as leaf-co (upstream of mid-co).
    assert_eq!(
        run_graph_exprs(
            &idx,
            &scope,
            &[
                "type=entity",
                "graph.downstream_of(depends_on)!=corp:leaf-co",
                "graph.upstream_of(depends_on)!=corp:mid-co",
            ],
        )?,
        [
            "isolated",
            "old-co",
            "self-loop",
            "stale-co",
            "unverified-co",
        ]
    );

    // Self-loop cycles detected by graph.cycles(depends_on)=true and excluded by =false / !=true.
    assert_eq!(
        run_graph_exprs(&idx, &scope, &["graph.cycles(depends_on)=true"])?,
        ["self-loop"]
    );
    let acyclic_entities = run_graph_exprs(
        &idx,
        &scope,
        &["type=entity", "graph.cycles(depends_on)=false"],
    )?;
    assert!(!acyclic_entities.contains(&"self-loop".to_owned()));
    assert!(acyclic_entities.contains(&"leaf-co".to_owned()));

    let not_cyclic = run_graph_exprs(
        &idx,
        &scope,
        &["type=entity", "graph.cycles(depends_on)!=true"],
    )?;
    assert_eq!(not_cyclic, acyclic_entities);

    // Unfiltered `graph.reachable=<seed>` traverses all non-wikilink relations
    // (`leaf-co -> mid-co -> holding` via parent_org/depends_on, then `holding -> *` via owns).
    assert_eq!(
        run_graph_exprs(&idx, &scope, &["graph.reachable=corp:leaf-co"])?,
        ["holding", "mid-co", "old-co", "stale-co", "unverified-co"]
    );
    Ok(())
}

#[test]
fn invalid_graph_clauses_return_invalid_argument() -> TestResult {
    let (_tmp, idx, _) = setup_edge_case_index()?;
    let scope = ReadScope::from_kbs(["corp"]);

    let invalid_exprs = [
        "graph.via.temporal.overlaps=2025",
        "graph.via.verifiable.state=fresh",
        "graph.max_depth=0",
        "graph.max_depth=129",
        "graph.max_depth=abc",
        "graph.max_depth!=2",
        "graph.via.temporal.overlaps!=2025",
        "graph.via.temporal=2025",
        "graph.via.verifiable.state!=fresh",
        "graph.unknown(depends_on)=holding",
        "graph.descendants_of=corp:holding",
        "graph.descendants_of(parent_org)>=corp:holding",
        "graph.cycles(depends_on)=maybe",
        "graph.cycles(depends_on)>true",
    ];
    for expr in invalid_exprs {
        let parsed = WhereClause::parse_expr(expr)?;
        let err = run_graph_clauses(&idx, &scope, vec![parsed])
            .err()
            .ok_or_else(|| format!("expected InvalidArgument for '{expr}'"))?;
        assert_eq!(err.code, ErrorCode::InvalidArgument, "expr={expr}");
    }

    let empty_target = WhereClause::new(
        "graph.descendants_of(parent_org)",
        WhereOperator::Eq,
        "corp:",
    );
    let err = run_graph_clauses(&idx, &scope, vec![empty_target])
        .err()
        .ok_or("expected InvalidArgument for empty seed target")?;
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    Ok(())
}

#[test]
fn legacy_idx_link_table_auto_upgrades_on_open() -> TestResult {
    let tmp = TempDir::new()?;
    let db_path = tmp.path().join("legacy.db");
    {
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(
            "CREATE TABLE idx_kb_state (kb TEXT PRIMARY KEY, root_path TEXT NOT NULL, schema_hash TEXT NOT NULL);
             CREATE TABLE idx_file_stat (kb TEXT NOT NULL, rel_path TEXT NOT NULL, kind TEXT NOT NULL, entry_id TEXT NOT NULL, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL, PRIMARY KEY (kb, rel_path));
             CREATE TABLE idx_link (src_kb TEXT NOT NULL, src_id TEXT NOT NULL, relation TEXT NOT NULL, epistemic_role TEXT, dst_kb TEXT NOT NULL, dst_id TEXT NOT NULL, is_wikilink INTEGER NOT NULL);
             INSERT INTO idx_kb_state VALUES ('corp', '/tmp/corp', 'old-hash');
             INSERT INTO idx_file_stat VALUES ('corp', 'a.md', 'md', 'a', 1, 10);
             INSERT INTO idx_link VALUES ('corp', 'a', 'depends_on', NULL, 'corp', 'b', 0);",
        )?;
    }

    let mut idx = SqliteIndex::open(&db_path)?;
    let conn = idx.connection();
    let legacy_exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'idx_link'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(legacy_exists, 0);
    let edge_exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'idx_edge'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(edge_exists, 1);
    let kb_state_rows: i64 =
        conn.query_row("SELECT COUNT(*) FROM idx_kb_state", [], |r| r.get(0))?;
    let stat_rows: i64 = conn.query_row("SELECT COUNT(*) FROM idx_file_stat", [], |r| r.get(0))?;
    assert_eq!(kb_state_rows, 0);
    assert_eq!(stat_rows, 0);

    // Re-syncing after upgrade populates idx_edge cleanly.
    let kb_dir = tmp.path().join("corp");
    std::fs::create_dir_all(&kb_dir)?;
    let y = edge_kb_yaml("corp");
    std::fs::write(kb_dir.join("kb.yaml"), &y)?;
    std::fs::write(
        kb_dir.join("a.md"),
        "---\nid: a\ntitle: A\ntype: entity\ndepends_on: [b]\n---\n\nA.\n",
    )?;
    std::fs::write(
        kb_dir.join("b.md"),
        "---\nid: b\ntitle: B\ntype: entity\n---\n\nB.\n",
    )?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "corp",
        root_dir: &kb_dir,
        schema: &KbSchema::parse_yaml(&y)?,
        schema_raw: &y,
    })?;
    let edges = idx.outgoing_links_in_scope("corp", "a", &ReadScope::from_kbs(["corp"]))?;
    assert_eq!(
        edges,
        vec![("depends_on".into(), "corp".into(), "b".into())]
    );
    Ok(())
}

#[test]
fn link_and_hop_readers_enforce_via_kb_read_scope() -> TestResult {
    let (_tmp, idx, corp_schema) = setup_edge_case_index()?;
    let corp_only = ReadScope::from_kbs(["corp"]);
    let full_scope = ReadScope::from_kbs(["corp", "secret"]);

    // secret:secret-bridge connects corp:holding -> corp:isolated via `owns`,
    // so both endpoints are in `corp`, but via_kb="secret" must hide it from corp_only.
    let out_corp = idx.outgoing_links_in_scope("corp", "holding", &corp_only)?;
    assert!(out_corp.contains(&("owns".into(), "corp".into(), "mid-co".into())));
    assert!(!out_corp.contains(&("owns".into(), "corp".into(), "isolated".into())));

    let out_full = idx.outgoing_links_in_scope("corp", "holding", &full_scope)?;
    assert!(out_full.contains(&("owns".into(), "corp".into(), "isolated".into())));

    let in_corp = idx.incoming_links_in_scope("corp", "isolated", &corp_only)?;
    assert!(in_corp.is_empty());
    let in_full = idx.incoming_links_in_scope("corp", "isolated", &full_scope)?;
    assert_eq!(
        in_full,
        vec![
            ("asset".into(), "secret".into(), "secret-bridge".into()),
            ("owns".into(), "corp".into(), "holding".into()),
        ]
    );

    let hop_fwd_corp = idx
        .step_relation_hop_in_scope("corp", &corp_schema, "holding", "owns", &corp_only)
        .unwrap();
    assert!(!hop_fwd_corp.contains(&EntryKey::new("corp", "isolated")));
    assert!(hop_fwd_corp.contains(&EntryKey::new("corp", "mid-co")));

    let hop_fwd_full = idx
        .step_relation_hop_in_scope("corp", &corp_schema, "holding", "owns", &full_scope)
        .unwrap();
    assert!(hop_fwd_full.contains(&EntryKey::new("corp", "isolated")));

    // Inverse hop (`owned_via`) also enforces via_kb ReadScope.
    let hop_inv_corp = idx
        .step_relation_hop_in_scope("corp", &corp_schema, "isolated", "owned_via", &corp_only)
        .unwrap();
    assert!(hop_inv_corp.is_empty());
    let hop_inv_full = idx
        .step_relation_hop_in_scope("corp", &corp_schema, "isolated", "owned_via", &full_scope)
        .unwrap();
    assert_eq!(hop_inv_full, vec![EntryKey::new("corp", "holding")]);
    Ok(())
}
