use fes2_index::{
    find_relation_cycles, list_relation_edges_in_scope, KbDiskSource, QueryPlanner, SqliteIndex,
};
use fes2_model::{KbSchema, QueryOutcome, QueryRequest, ReadScope, WhereClause};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SYM_KB_YAML: &str = r#"version: 2
name: pt
relations:
  related_events: { inverse: related_events }
  ally_of: { inverse: allied_with, topology: symmetric }
  depends_on: { inverse: depended_on_by, topology: dag }
types:
  event:
    fields:
      related_events: { type: ref_list, target_types: [event], inverse: related_events }
      ally_of: { type: ref_list, target_types: [event], inverse: allied_with }
      depends_on: { type: ref_list, target_types: [event], inverse: depended_on_by }
"#;

fn query_ids(
    idx: &SqliteIndex,
    scope: &ReadScope,
    exprs: &[&str],
) -> Result<Vec<String>, fes2_model::FesError> {
    let clauses = exprs
        .iter()
        .map(|s| WhereClause::parse_expr(s))
        .collect::<Result<Vec<_>, _>>()?;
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

fn setup_single_kb_symmetric() -> TestResult<(TempDir, SqliteIndex)> {
    let tmp = TempDir::new()?;
    let pt_dir = tmp.path().join("pt");
    std::fs::create_dir_all(&pt_dir)?;
    std::fs::write(pt_dir.join("kb.yaml"), SYM_KB_YAML)?;
    let entries = [
        (
            "a.md",
            "---\nid: a\ntitle: Event A\ntype: event\nrelated_events: [n]\nally_of: [b]\n---\n\nA.\n",
        ),
        (
            "b.md",
            "---\nid: b\ntitle: Event B\ntype: event\ndepends_on: [d]\n---\n\nB.\n",
        ),
        (
            "c.md",
            "---\nid: c\ntitle: Event C\ntype: event\nrelated_events: [n]\n---\n\nC.\n",
        ),
        (
            "d.md",
            "---\nid: d\ntitle: Event D\ntype: event\n---\n\nD.\n",
        ),
        (
            "e.md",
            "---\nid: e\ntitle: Event E\ntype: event\nrelated_events: [c]\n---\n\nE.\n",
        ),
        (
            "n.md",
            "---\nid: n\ntitle: Event N\ntype: event\n---\n\nN.\n",
        ),
    ];
    for (name, body) in entries {
        std::fs::write(pt_dir.join(name), body)?;
    }
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "pt",
        root_dir: &pt_dir,
        schema: &KbSchema::parse_yaml(SYM_KB_YAML)?,
        schema_raw: SYM_KB_YAML,
    })?;
    Ok((tmp, idx))
}

#[test]
fn symmetric_relation_one_sided_multihop_max_depth_and_directional_predicates() -> TestResult {
    let (_tmp, idx) = setup_single_kb_symmetric()?;
    let scope = ReadScope::from_kbs(["pt"]);

    // One-sided symmetric link (`a -> n`, `c -> n`, `e -> c`) is reachable from any node.
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(related_events)=pt:a"])?,
        ["c", "e", "n"]
    );
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(related_events)=pt:n"])?,
        ["a", "c", "e"]
    );
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(related_events)=pt:c"])?,
        ["a", "e", "n"]
    );
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(ally_of)=pt:b"])?,
        ["a"]
    );

    // Unfiltered graph.reachable traverses symmetric edges bidirectionally (`n -> a -> b`)
    // and directed edges forward (`b -> d`), while never reversing directed `depends_on` (`d`).
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable=pt:n"])?,
        ["a", "b", "c", "d", "e"]
    );
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable=pt:d"])?,
        Vec::<String>::new()
    );
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(depends_on)=pt:d"])?,
        Vec::<String>::new()
    );
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(ally_of, depends_on)=pt:b"])?,
        ["a", "d"]
    );

    // graph.max_depth honors hop count across symmetric edges.
    assert_eq!(
        query_ids(
            &idx,
            &scope,
            &["graph.reachable(related_events)=pt:a", "graph.max_depth=1"],
        )?,
        ["n"]
    );
    assert_eq!(
        query_ids(
            &idx,
            &scope,
            &["graph.reachable(related_events)=pt:a", "graph.max_depth=2"],
        )?,
        ["c", "n"]
    );
    assert_eq!(
        query_ids(
            &idx,
            &scope,
            &["graph.reachable(related_events)=pt:n", "graph.max_depth=1"],
        )?,
        ["a", "c"]
    );

    // Directional predicates traverse symmetric relations bidirectionally as well.
    for pred in [
        "graph.upstream_of(related_events)=pt:n",
        "graph.downstream_of(related_events)=pt:n",
        "graph.ancestors_of(related_events)=pt:n",
        "graph.descendants_of(related_events)=pt:n",
    ] {
        assert_eq!(query_ids(&idx, &scope, &[pred])?, ["a", "c", "e"], "{pred}");
        assert_eq!(
            query_ids(&idx, &scope, &[pred, "graph.max_depth=1"])?,
            ["a", "c"],
            "{pred} depth=1"
        );
    }
    // Negation on symmetric relation excludes reachable nodes while keeping seed & unrelated nodes.
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(related_events)!=pt:n"])?,
        ["b", "d", "n"]
    );
    // One-sided symmetric links (`a -> n`, `c -> n`, `e -> c`) do NOT report false 2-node SCC cycles.
    assert_eq!(
        query_ids(&idx, &scope, &["graph.cycles(related_events)=true"])?,
        Vec::<String>::new()
    );
    Ok(())
}

#[test]
fn symmetric_cycles_self_loops_and_negation_terminate_cleanly() -> TestResult {
    let tmp = TempDir::new()?;
    let pt_dir = tmp.path().join("pt");
    std::fs::create_dir_all(&pt_dir)?;
    std::fs::write(pt_dir.join("kb.yaml"), SYM_KB_YAML)?;
    for (file, body) in [
        (
            "x.md",
            "---\nid: x\ntitle: X\ntype: event\nrelated_events: [y]\n---\n\nX.\n",
        ),
        (
            "y.md",
            "---\nid: y\ntitle: Y\ntype: event\nrelated_events: [z]\n---\n\nY.\n",
        ),
        (
            "z.md",
            "---\nid: z\ntitle: Z\ntype: event\nrelated_events: [x]\n---\n\nZ.\n",
        ),
        (
            "s.md",
            "---\nid: s\ntitle: S\ntype: event\nrelated_events: [s]\n---\n\nS.\n",
        ),
    ] {
        std::fs::write(pt_dir.join(file), body)?;
    }
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "pt",
        root_dir: &pt_dir,
        schema: &KbSchema::parse_yaml(SYM_KB_YAML)?,
        schema_raw: SYM_KB_YAML,
    })?;
    let scope = ReadScope::from_kbs(["pt"]);
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(related_events)=pt:x"])?,
        ["y", "z"]
    );
    assert_eq!(
        query_ids(&idx, &scope, &["graph.reachable(related_events)=pt:s"])?,
        Vec::<String>::new()
    );
    assert_eq!(
        query_ids(&idx, &scope, &["graph.cycles(related_events)=true"])?,
        ["s", "x", "y", "z"]
    );
    Ok(())
}

fn setup_scoped_symmetric_fixture() -> TestResult<(TempDir, SqliteIndex)> {
    let tmp = TempDir::new()?;
    let pub_dir = tmp.path().join("pub_kb");
    let sec_dir = tmp.path().join("sec_kb");
    std::fs::create_dir_all(&pub_dir)?;
    std::fs::create_dir_all(&sec_dir)?;

    let mk_yaml = |name: &str| {
        format!(
            r#"version: 2
name: {name}
relations:
  related_events: {{ inverse: related_events }}
  left_ref: {{ inverse: left_of }}
  right_ref: {{ inverse: right_of }}
types:
  event:
    fields:
      related_events: {{ type: ref_list, target_types: [event, "pub_kb:event", "sec_kb:event"], inverse: related_events }}
  bridge:
    protocols:
      temporal: {{ start: start_date, end: end_date }}
      connective:
        from: left_ref
        to: right_ref
        relation: related_events
    fields:
      start_date: {{ type: text }}
      end_date: {{ type: text }}
      left_ref: {{ type: ref, target_types: ["pub_kb:event", "sec_kb:event"], inverse: left_of }}
      right_ref: {{ type: ref, target_types: ["pub_kb:event", "sec_kb:event"], inverse: right_of }}
"#
        )
    };
    let pub_y = mk_yaml("pub_kb");
    let sec_y = mk_yaml("sec_kb");
    std::fs::write(pub_dir.join("kb.yaml"), &pub_y)?;
    std::fs::write(sec_dir.join("kb.yaml"), &sec_y)?;

    for (file, body) in [
        ("p1.md", "---\nid: p1\ntitle: P1\ntype: event\nrelated_events: [\"sec_kb:s1\", p3]\n---\n\nP1.\n"),
        ("p2.md", "---\nid: p2\ntitle: P2\ntype: event\nrelated_events: [\"sec_kb:s1\"]\n---\n\nP2.\n"),
        ("p3.md", "---\nid: p3\ntitle: P3\ntype: event\n---\n\nP3.\n"),
        ("p4.md", "---\nid: p4\ntitle: P4\ntype: event\n---\n\nP4.\n"),
        ("b_pub.md", "---\nid: b_pub\ntitle: Pub Bridge\ntype: bridge\nleft_ref: \"pub_kb:p5\"\nright_ref: \"pub_kb:p1\"\nstart_date: \"2025-01-01\"\nend_date: \"2025-12-31\"\n---\n\nPub bridge.\n"),
        ("p5.md", "---\nid: p5\ntitle: P5\ntype: event\n---\n\nP5.\n"),
    ] {
        std::fs::write(pub_dir.join(file), body)?;
    }
    for (file, body) in [
        ("s1.md", "---\nid: s1\ntitle: S1\ntype: event\n---\n\nS1.\n"),
        ("s2.md", "---\nid: s2\ntitle: S2\ntype: event\nrelated_events: [\"pub_kb:p3\"]\n---\n\nS2.\n"),
        ("b1.md", "---\nid: b1\ntitle: Secret Bridge\ntype: bridge\nleft_ref: \"pub_kb:p4\"\nright_ref: \"pub_kb:p1\"\nstart_date: \"2025-01-01\"\nend_date: \"2025-12-31\"\n---\n\nBridge.\n"),
    ] {
        std::fs::write(sec_dir.join(file), body)?;
    }

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "pub_kb",
        root_dir: &pub_dir,
        schema: &KbSchema::parse_yaml(&pub_y)?,
        schema_raw: &pub_y,
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "sec_kb",
        root_dir: &sec_dir,
        schema: &KbSchema::parse_yaml(&sec_y)?,
        schema_raw: &sec_y,
    })?;
    Ok((tmp, idx))
}

#[test]
fn symmetric_read_scope_isolation_and_empty_scope_fail_closed() -> TestResult {
    let (_tmp, idx) = setup_scoped_symmetric_fixture()?;

    let pub_scope = ReadScope::from_kbs(["pub_kb"]);
    assert_eq!(
        query_ids(
            &idx,
            &pub_scope,
            &["graph.reachable(related_events)=pub_kb:p1"]
        )?,
        ["p3", "p5"]
    );
    assert_eq!(
        query_ids(
            &idx,
            &pub_scope,
            &["graph.reachable(related_events)=pub_kb:p3"]
        )?,
        ["p1", "p5"]
    );
    assert_eq!(
        query_ids(
            &idx,
            &pub_scope,
            &[
                "graph.reachable(related_events)=pub_kb:p1",
                "graph.via.temporal.overlaps=2025-06",
            ]
        )?,
        ["p5"]
    );
    assert_eq!(
        query_ids(
            &idx,
            &pub_scope,
            &["graph.reachable(related_events)=pub_kb:p2"]
        )?,
        Vec::<String>::new()
    );
    // Out-of-scope anchors fail loud with identical InvalidArgument (no existence leak across KBs).
    let out_of_scope_err = query_ids(
        &idx,
        &pub_scope,
        &["graph.reachable(related_events)=sec_kb:s1"],
    )
    .expect_err("out-of-scope qualified anchor must fail loud");
    assert_eq!(
        out_of_scope_err.code,
        fes2_model::ErrorCode::InvalidArgument
    );
    assert!(out_of_scope_err
        .message
        .contains("not found in searched KBs"));
    let missing_err = query_ids(
        &idx,
        &pub_scope,
        &["graph.reachable(related_events)=sec_kb:does_not_exist"],
    )
    .expect_err("missing qualified anchor must fail loud");
    assert_eq!(missing_err.code, fes2_model::ErrorCode::InvalidArgument);
    assert!(missing_err.message.contains("not found in searched KBs"));
    // Unprefixed seed existing only in sec_kb fails loud under pub_scope.
    let unprefixed_err = query_ids(&idx, &pub_scope, &["graph.reachable(related_events)=s1"])
        .expect_err("out-of-scope unprefixed anchor must fail loud");
    assert_eq!(unprefixed_err.code, fes2_model::ErrorCode::InvalidArgument);
    assert!(unprefixed_err.message.contains("not found in searched KBs"));

    let scoped_edges = list_relation_edges_in_scope(&idx, &pub_scope, "related_events")?;
    assert_eq!(scoped_edges.len(), 2);
    assert!(scoped_edges
        .iter()
        .all(|e| e.src_kb == "pub_kb" && e.dst_kb == "pub_kb"));

    let full_scope = ReadScope::from_kbs(["pub_kb", "sec_kb"]);
    assert_eq!(
        query_ids(
            &idx,
            &full_scope,
            &["graph.reachable(related_events)=pub_kb:p1"]
        )?,
        ["p2", "p3", "p4", "p5", "s1", "s2"]
    );
    assert_eq!(
        query_ids(
            &idx,
            &full_scope,
            &[
                "graph.reachable(related_events)=pub_kb:p1",
                "graph.via.temporal.overlaps=2025-06",
            ]
        )?,
        ["p4", "p5"]
    );

    let empty_scope = ReadScope::from_kbs::<[&str; 0], &str>([]);
    assert_eq!(
        query_ids(
            &idx,
            &empty_scope,
            &["graph.reachable(related_events)=pub_kb:p1"]
        )?,
        Vec::<String>::new()
    );
    assert_eq!(
        query_ids(&idx, &empty_scope, &["graph.reachable=p1"])?,
        Vec::<String>::new()
    );
    assert!(list_relation_edges_in_scope(&idx, &empty_scope, "related_events")?.is_empty());
    assert!(find_relation_cycles(&idx, &empty_scope, "related_events")?.is_empty());
    Ok(())
}
