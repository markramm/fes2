//! Graph work behind `graph.*` predicates: loads the edges a read scope allows, walks them
//! breadth-first from seed entries, and finds cycles with Tarjan's algorithm.
//!
//! A walk stops adding entries once it has visited `MAX_GRAPH_VISITED` of them.

use crate::protocol::read::scope_in_clause;
use crate::query::graph::{GraphViaFilter, ScopedEdge};
use crate::schema::sql::SqliteIndex;
use crate::sync::entry::sql_err;
use fes2_model::{split_entry_ref, EntryKey, ErrorCode, FesError, ReadScope};
use rusqlite::{params, params_from_iter, types::Value as SqlValue};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

const MAX_GRAPH_VISITED: usize = 50_000;

/// The `source_kind`s of links written in an entry's body rather than declared in its fields.
pub(crate) const BODY_LINK_KINDS: [&str; 2] = ["wikilink", crate::sync::body_links::MARKDOWN_LINK];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EdgeTraversal {
    Forward,
    Reverse,
    Descendants,
    Ancestors,
}

#[derive(Debug, Clone, Copy, Default)]
struct RelationMeta {
    is_symmetric: bool,
    parent_is_src: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct RelationMetaMap {
    by_kb: HashMap<String, HashMap<String, RelationMeta>>,
}

impl RelationMetaMap {
    fn resolve_edge_meta(&self, edge: &ScopedEdge) -> RelationMeta {
        let kbs = [
            edge.via_kb.as_deref(),
            Some(edge.src_kb.as_str()),
            Some(edge.dst_kb.as_str()),
        ];
        for kb in kbs.into_iter().flatten() {
            if let Some(meta) = self
                .by_kb
                .get(kb)
                .and_then(|rels| rels.get(edge.relation.as_str()))
            {
                return *meta;
            }
        }
        RelationMeta::default()
    }

    fn edge_uses_parent_src(&self, edge: &ScopedEdge) -> bool {
        self.resolve_edge_meta(edge).parent_is_src
    }

    fn edge_is_symmetric(&self, edge: &ScopedEdge) -> bool {
        self.resolve_edge_meta(edge).is_symmetric
    }
}

fn build_edges_sql(
    scope: &ReadScope,
    relations: &[String],
    via_filter_active: bool,
    force_exclude_wikilinks: bool,
) -> Option<(String, Vec<SqlValue>)> {
    let (src_in, src_args) = scope_in_clause(scope, "src_kb")?;
    let (dst_in, dst_args) = scope_in_clause(scope, "dst_kb")?;
    let (via_in, via_args) = scope_in_clause(scope, "via_kb")?;

    // Links written in the body carry no declared relation; a walk follows them only when asked.
    let skipped_body_links: Vec<&str> = BODY_LINK_KINDS
        .iter()
        .copied()
        .filter(|kind| force_exclude_wikilinks || !relations.iter().any(|r| r == kind))
        .collect();
    let mut conds = Vec::new();
    let mut args: Vec<SqlValue> = Vec::new();
    if !relations.is_empty() {
        let ph = vec!["?"; relations.len()].join(", ");
        conds.push(format!("relation IN ({ph})"));
        for r in relations {
            args.push(SqlValue::Text(r.clone()));
        }
    }
    if !skipped_body_links.is_empty() {
        let quoted: Vec<String> = skipped_body_links
            .iter()
            .map(|k| format!("'{k}'"))
            .collect();
        conds.push(format!("source_kind NOT IN ({})", quoted.join(", ")));
    }
    conds.push(src_in);
    args.extend(src_args);
    conds.push(dst_in);
    args.extend(dst_args);
    if via_filter_active {
        conds.push(via_in);
        args.extend(via_args);
        conds.push("via_id IS NOT NULL".to_owned());
    } else {
        conds.push(format!("(via_kb IS NULL OR {via_in})"));
        args.extend(via_args);
    }

    let sql = format!(
        "SELECT src_kb, src_id, relation, dst_kb, dst_id, via_kb, via_id, source_kind
         FROM idx_edge
         WHERE {}
         ORDER BY src_kb, src_id, relation, dst_kb, dst_id",
        conds.join(" AND ")
    );
    Some((sql, args))
}

pub(crate) fn load_edges_with_via(
    index: &SqliteIndex,
    scope: &ReadScope,
    relations: &[String],
    via_filter: &GraphViaFilter,
    force_exclude_wikilinks: bool,
) -> Result<Vec<ScopedEdge>, FesError> {
    let Some((sql, args)) = build_edges_sql(
        scope,
        relations,
        via_filter.is_active(),
        force_exclude_wikilinks,
    ) else {
        return Ok(Vec::new());
    };
    let mut stmt = index.connection().prepare(&sql).map_err(sql_err)?;
    let rows = stmt
        .query_map(params_from_iter(args), |r| {
            Ok(ScopedEdge {
                src_kb: r.get(0)?,
                src_id: r.get(1)?,
                relation: r.get(2)?,
                dst_kb: r.get(3)?,
                dst_id: r.get(4)?,
                via_kb: r.get(5)?,
                via_id: r.get(6)?,
                source_kind: r.get(7)?,
            })
        })
        .map_err(sql_err)?;

    let mut out = Vec::new();
    let mut via_cache: HashMap<EntryKey, bool> = HashMap::new();
    for row in rows {
        let mut e = row.map_err(sql_err)?;
        if e.source_kind == crate::sync::body_links::MARKDOWN_LINK {
            // The edge names a file; walk to the entry stored there, or not at all.
            let Some(id) = index.entry_id_by_rel_path(&e.dst_kb, &e.dst_id) else {
                continue;
            };
            e.dst_id = id;
        }
        if via_filter.is_active() {
            let (Some(vkb), Some(vid)) = (&e.via_kb, &e.via_id) else {
                continue;
            };
            let key = EntryKey::new(vkb.clone(), vid.clone());
            let allowed = if let Some(&cached) = via_cache.get(&key) {
                cached
            } else {
                let ok = via_entry_matches(index, vkb, vid, via_filter)?;
                via_cache.insert(key, ok);
                ok
            };
            if !allowed {
                continue;
            }
        }
        out.push(e);
    }
    Ok(out)
}

fn via_entry_matches(
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    filter: &GraphViaFilter,
) -> Result<bool, FesError> {
    let conn = index.connection();
    if let Some((q_start, q_end)) = filter.temporal_overlap {
        let hit: i64 = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM idx_temporal WHERE kb = ?1 AND id = ?2 AND start_s < ?3 AND end_excl_s > ?4)",
                params![kb, id, q_end, q_start],
                |r| r.get(0),
            )
            .map_err(sql_err)?;
        if hit == 0 {
            return Ok(false);
        }
    }
    if let Some(st) = &filter.verif_state {
        let hit: i64 = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM idx_verification WHERE kb = ?1 AND id = ?2 AND LOWER(state) = ?3)",
                params![kb, id, st],
                |r| r.get(0),
            )
            .map_err(sql_err)?;
        if hit == 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn load_relation_meta(
    index: &SqliteIndex,
    scope: &ReadScope,
) -> Result<RelationMetaMap, FesError> {
    let Some((kb_in, kb_args)) = scope_in_clause(scope, "kb") else {
        return Ok(RelationMetaMap::default());
    };
    let sql = format!("SELECT kb, relation, topology, parent FROM idx_relation_meta WHERE {kb_in}");
    let mut meta = RelationMetaMap::default();
    let mut stmt = index.connection().prepare(&sql).map_err(sql_err)?;
    let rows = stmt
        .query_map(params_from_iter(kb_args), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(sql_err)?;
    for row in rows {
        let (kb, rel, topo, parent) = row.map_err(sql_err)?;
        meta.by_kb.entry(kb).or_default().insert(
            rel,
            RelationMeta {
                is_symmetric: topo == "symmetric",
                parent_is_src: parent.as_deref() == Some("src"),
            },
        );
    }
    Ok(meta)
}

pub(crate) fn scope_has_relation_in_index(
    index: &SqliteIndex,
    scope: &ReadScope,
    relation: &str,
) -> Result<bool, FesError> {
    let Some((kb_in, kb_args)) = scope_in_clause(scope, "kb") else {
        return Ok(false);
    };
    let conn = index.connection();
    let mut meta_args = vec![SqlValue::Text(relation.to_owned())];
    meta_args.extend(kb_args);
    let meta_sql =
        format!("SELECT EXISTS(SELECT 1 FROM idx_relation_meta WHERE relation = ? AND {kb_in})");
    let meta_hit: i64 = conn
        .query_row(&meta_sql, params_from_iter(meta_args), |r| r.get(0))
        .map_err(sql_err)?;
    if meta_hit != 0 {
        return Ok(true);
    }
    let (Some((src_in, src_args)), Some((dst_in, dst_args)), Some((via_in, via_args))) = (
        scope_in_clause(scope, "src_kb"),
        scope_in_clause(scope, "dst_kb"),
        scope_in_clause(scope, "via_kb"),
    ) else {
        return Ok(false);
    };
    let mut edge_args = vec![SqlValue::Text(relation.to_owned())];
    edge_args.extend(src_args);
    edge_args.extend(dst_args);
    edge_args.extend(via_args);
    let edge_sql = format!(
        "SELECT EXISTS(SELECT 1 FROM idx_edge WHERE relation = ? AND {src_in} AND {dst_in} AND (via_kb IS NULL OR {via_in}))"
    );
    let edge_hit: i64 = conn
        .query_row(&edge_sql, params_from_iter(edge_args), |r| r.get(0))
        .map_err(sql_err)?;
    Ok(edge_hit != 0)
}

pub(crate) fn load_distinct_scope_relations(
    index: &SqliteIndex,
    scope: &ReadScope,
) -> Result<BTreeSet<String>, FesError> {
    let Some((kb_in, kb_args)) = scope_in_clause(scope, "kb") else {
        return Ok(BTreeSet::new());
    };
    let conn = index.connection();
    let mut out = BTreeSet::new();
    let meta_sql = format!("SELECT DISTINCT relation FROM idx_relation_meta WHERE {kb_in}");
    let mut meta_stmt = conn.prepare(&meta_sql).map_err(sql_err)?;
    for row in meta_stmt
        .query_map(params_from_iter(kb_args), |r| r.get::<_, String>(0))
        .map_err(sql_err)?
    {
        out.insert(row.map_err(sql_err)?);
    }
    if let (Some((src_in, src_args)), Some((dst_in, dst_args)), Some((via_in, via_args))) = (
        scope_in_clause(scope, "src_kb"),
        scope_in_clause(scope, "dst_kb"),
        scope_in_clause(scope, "via_kb"),
    ) {
        let mut edge_args = src_args;
        edge_args.extend(dst_args);
        edge_args.extend(via_args);
        let edge_sql = format!(
            "SELECT DISTINCT relation FROM idx_edge WHERE {src_in} AND {dst_in} AND (via_kb IS NULL OR {via_in})"
        );
        let mut edge_stmt = conn.prepare(&edge_sql).map_err(sql_err)?;
        for row in edge_stmt
            .query_map(params_from_iter(edge_args), |r| r.get::<_, String>(0))
            .map_err(sql_err)?
        {
            out.insert(row.map_err(sql_err)?);
        }
    }
    Ok(out)
}

pub(crate) fn resolve_seeds(
    index: &SqliteIndex,
    scope: &ReadScope,
    raw_seed: &str,
) -> Result<Vec<EntryKey>, FesError> {
    let (kb_opt, id) = split_entry_ref(raw_seed);
    if id.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "graph predicate target value cannot be empty",
        ));
    }
    let not_found = || {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("graph anchor entry '{raw_seed}' not found in searched KBs"),
        )
    };
    if let Some(kb) = kb_opt {
        if !scope.contains(kb) || !index.entry_exists(kb, id) {
            return Err(not_found());
        }
        return Ok(vec![EntryKey::new(kb, id)]);
    }
    let Some((kb_in, kb_args)) = scope_in_clause(scope, "kb") else {
        return Err(not_found());
    };
    let mut args = vec![SqlValue::Text(id.to_owned())];
    args.extend(kb_args);
    let sql = format!("SELECT kb FROM idx_entry WHERE id = ? AND {kb_in} ORDER BY kb");
    let mut stmt = index.connection().prepare(&sql).map_err(sql_err)?;
    let rows = stmt
        .query_map(params_from_iter(args), |r| r.get::<_, String>(0))
        .map_err(sql_err)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(EntryKey::new(row.map_err(sql_err)?, id));
    }
    if out.is_empty() {
        return Err(not_found());
    }
    Ok(out)
}

pub(crate) fn bfs_traverse(
    edges: &[ScopedEdge],
    meta: &RelationMetaMap,
    seeds: &[EntryKey],
    max_depth: usize,
    mode: EdgeTraversal,
) -> BTreeSet<EntryKey> {
    let mut adj: HashMap<(&str, &str), Vec<(&str, &str)>> = HashMap::new();
    for e in edges {
        let src = (e.src_kb.as_str(), e.src_id.as_str());
        let dst = (e.dst_kb.as_str(), e.dst_id.as_str());
        if meta.edge_is_symmetric(e) {
            adj.entry(src).or_default().push(dst);
            adj.entry(dst).or_default().push(src);
            continue;
        }
        let forward_dir = match mode {
            EdgeTraversal::Forward => true,
            EdgeTraversal::Reverse => false,
            EdgeTraversal::Descendants => meta.edge_uses_parent_src(e),
            EdgeTraversal::Ancestors => !meta.edge_uses_parent_src(e),
        };
        if forward_dir {
            adj.entry(src).or_default().push(dst);
        } else {
            adj.entry(dst).or_default().push(src);
        }
    }
    run_bounded_bfs(&adj, seeds, max_depth)
}

fn run_bounded_bfs(
    adj: &HashMap<(&str, &str), Vec<(&str, &str)>>,
    seeds: &[EntryKey],
    max_depth: usize,
) -> BTreeSet<EntryKey> {
    let mut reached = BTreeSet::new();
    let mut seen: HashSet<EntryKey> = seeds.iter().cloned().collect();
    let mut queue: VecDeque<(String, String, usize)> = seeds
        .iter()
        .map(|key| (key.kb.clone(), key.id.clone(), 0))
        .collect();

    while let Some((kb, id, depth)) = queue.pop_front() {
        if depth >= max_depth || seen.len() >= MAX_GRAPH_VISITED {
            continue;
        }
        let Some(nexts) = adj.get(&(kb.as_str(), id.as_str())) else {
            continue;
        };
        for &(nkb, nid) in nexts {
            if seen.len() >= MAX_GRAPH_VISITED {
                break;
            }
            let next_key = EntryKey::new(nkb, nid);
            if seen.insert(next_key.clone()) {
                reached.insert(next_key.clone());
                if seen.len() < MAX_GRAPH_VISITED {
                    queue.push_back((next_key.kb, next_key.id, depth + 1));
                }
            }
        }
    }
    reached
}

struct SccGraph {
    nodes: Vec<EntryKey>,
    adj: Vec<Vec<usize>>,
    self_loops: BTreeSet<EntryKey>,
}

fn build_scc_graph(edges: &[ScopedEdge]) -> SccGraph {
    let mut nodes_set: BTreeSet<EntryKey> = BTreeSet::new();
    let mut self_loops: BTreeSet<EntryKey> = BTreeSet::new();
    for e in edges {
        let u = EntryKey::new(e.src_kb.clone(), e.src_id.clone());
        let v = EntryKey::new(e.dst_kb.clone(), e.dst_id.clone());
        if u == v {
            self_loops.insert(u.clone());
        }
        nodes_set.insert(u);
        nodes_set.insert(v);
    }
    let nodes: Vec<EntryKey> = nodes_set.into_iter().collect();
    let idx_map: HashMap<(&str, &str), usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, key)| ((key.kb.as_str(), key.id.as_str()), i))
        .collect();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for e in edges {
        if let (Some(&u), Some(&v)) = (
            idx_map.get(&(e.src_kb.as_str(), e.src_id.as_str())),
            idx_map.get(&(e.dst_kb.as_str(), e.dst_id.as_str())),
        ) {
            adj[u].push(v);
        }
    }
    SccGraph {
        nodes,
        adj,
        self_loops,
    }
}

/// Iterative Tarjan SCC algorithm returning every cyclic SCC (`len >= 2` or self-loop).
pub(crate) fn compute_tarjan_sccs(edges: &[ScopedEdge]) -> Vec<Vec<EntryKey>> {
    let SccGraph {
        nodes,
        adj,
        self_loops,
    } = build_scc_graph(edges);
    let n = nodes.len();
    let mut index_counter = 0usize;
    let mut indices = vec![usize::MAX; n];
    let mut lowlink = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut stack = Vec::new();
    let mut dfs_frames: Vec<(usize, usize)> = Vec::new();
    let mut sccs = Vec::new();

    for start in 0..n {
        if indices[start] != usize::MAX {
            continue;
        }
        indices[start] = index_counter;
        lowlink[start] = index_counter;
        index_counter += 1;
        on_stack[start] = true;
        stack.push(start);
        dfs_frames.push((start, 0));

        while let Some((v, next_pos)) = dfs_frames.pop() {
            if next_pos < adj[v].len() {
                let w = adj[v][next_pos];
                dfs_frames.push((v, next_pos + 1));
                if indices[w] == usize::MAX {
                    indices[w] = index_counter;
                    lowlink[w] = index_counter;
                    index_counter += 1;
                    on_stack[w] = true;
                    stack.push(w);
                    dfs_frames.push((w, 0));
                } else if on_stack[w] && indices[w] < lowlink[v] {
                    lowlink[v] = indices[w];
                }
            } else {
                if let Some(&(parent, _)) = dfs_frames.last() {
                    if lowlink[v] < lowlink[parent] {
                        lowlink[parent] = lowlink[v];
                    }
                }
                if lowlink[v] == indices[v] {
                    let mut comp = Vec::new();
                    while let Some(w) = stack.pop() {
                        on_stack[w] = false;
                        comp.push(nodes[w].clone());
                        if w == v {
                            break;
                        }
                    }
                    if comp.len() >= 2 || (comp.len() == 1 && self_loops.contains(&comp[0])) {
                        comp.sort();
                        sccs.push(comp);
                    }
                }
            }
        }
    }
    sccs.sort();
    sccs
}

#[cfg(test)]
mod tests {
    use super::build_edges_sql;
    use fes2_model::ReadScope;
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
}
