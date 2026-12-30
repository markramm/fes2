use super::{bfs_traverse, build_edges_sql, EdgeTraversal, GraphWalk, RelationMetaMap};
use crate::query::graph::ScopedEdge;
use fes2_model::{EntryKey, ReadScope};
use rusqlite::types::Value as SqlValue;

#[test]
fn build_edges_sql_pushes_read_scope_and_fails_closed_when_empty() {
    let empty = ReadScope::from_kbs::<[&str; 0], &str>([]);
    assert!(build_edges_sql(&empty, &[], false, false).is_none());
    assert!(build_edges_sql(&empty, &["related".to_owned()], true, true).is_none());

    let scope = ReadScope::from_kbs(["alpha", "beta"]);
    let (sql, args) = build_edges_sql(&scope, &["related".to_owned()], false, false)
        .expect("non-empty scope builds SQL");
    assert!(sql.contains("src_kb IN (?, ?)"));
    assert!(sql.contains("dst_kb IN (?, ?)"));
    assert!(sql.contains("(via_kb IS NULL OR via_kb IN (?, ?))"));
    assert_eq!(
        args,
        vec![
            SqlValue::Text("related".to_owned()),
            SqlValue::Text("alpha".to_owned()),
            SqlValue::Text("beta".to_owned()),
            SqlValue::Text("alpha".to_owned()),
            SqlValue::Text("beta".to_owned()),
            SqlValue::Text("alpha".to_owned()),
            SqlValue::Text("beta".to_owned()),
        ]
    );

    let (via_sql, via_args) =
        build_edges_sql(&scope, &[], true, false).expect("active via builds SQL");
    assert!(via_sql.contains("via_kb IN (?, ?) AND via_id IS NOT NULL"));
    assert!(!via_sql.contains("via_kb IS NULL OR"));
    assert_eq!(via_args.len(), 6);
}

fn edge(src: &str, dst: &str) -> ScopedEdge {
    ScopedEdge {
        src_kb: "kb".to_owned(),
        src_id: src.to_owned(),
        relation: "tracks".to_owned(),
        dst_kb: "kb".to_owned(),
        dst_id: dst.to_owned(),
        via_kb: None,
        via_id: None,
        source_kind: "ref".to_owned(),
    }
}

/// Walks `edges` forward from `seed`, visiting at most `max_visited` entries.
fn walk(edges: &[ScopedEdge], max_depth: usize, max_visited: usize) -> (Vec<String>, bool) {
    let GraphWalk { reached, truncated } = bfs_traverse(
        edges,
        &RelationMetaMap::default(),
        &[EntryKey::new("kb", "seed")],
        (max_depth, max_visited),
        EdgeTraversal::Forward,
    );
    (reached.into_iter().map(|key| key.id).collect(), truncated)
}

#[test]
fn walk_reports_entries_left_out_by_the_visit_cap() {
    let star = [edge("seed", "a"), edge("seed", "b"), edge("seed", "c")];
    assert_eq!(walk(&star, 8, 3), (vec!["a".into(), "b".into()], true));
    // The last entry the cap admits still has a link the walk could not follow.
    let chain = [edge("seed", "a"), edge("a", "b"), edge("b", "c")];
    assert_eq!(walk(&chain, 8, 3), (vec!["a".into(), "b".into()], true));
}

#[test]
fn walk_that_leaves_nothing_out_is_not_truncated() {
    let all = || vec!["a".to_owned(), "b".to_owned()];
    // Exactly at the cap, with links only to entries already visited.
    let ring = [edge("seed", "a"), edge("a", "b"), edge("b", "seed")];
    assert_eq!(walk(&ring, 8, 3), (all(), false));
    assert_eq!(walk(&ring, 8, 100), (all(), false));
    // Stopped by the depth the caller asked for, not by the cap.
    let chain = [edge("seed", "a"), edge("a", "b"), edge("b", "c")];
    assert_eq!(walk(&chain, 2, 3), (all(), false));
}
