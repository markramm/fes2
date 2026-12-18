use crate::query_graph::{GraphViaFilter, ScopedEdge};
use crate::schema_sql::SqliteIndex;
use crate::sync_entry::sql_err;
use fes2_model::{split_entry_ref, ErrorCode, FesError, ReadScope};
use rusqlite::{params, params_from_iter, types::Value as SqlValue};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

const MAX_GRAPH_VISITED: usize = 50_000;

pub(crate) fn load_edges_with_via(
    index: &SqliteIndex,
    scope: &ReadScope,
    relations: &[String],
    via_filter: &GraphViaFilter,
    force_exclude_wikilinks: bool,
) -> Result<Vec<ScopedEdge>, FesError> {
    let conn = index.connection();
    let wants_wikilink = !force_exclude_wikilinks && relations.iter().any(|r| r == "wikilink");
    let mut conds = Vec::new();
    let mut args: Vec<SqlValue> = Vec::new();
    if !relations.is_empty() {
        let ph = vec!["?"; relations.len()].join(", ");
        conds.push(format!("relation IN ({ph})"));
        for r in relations {
            args.push(SqlValue::Text(r.clone()));
        }
    }
    if !wants_wikilink {
        conds.push("source_kind != 'wikilink'".to_owned());
    }
    let sql = if conds.is_empty() {
        "SELECT src_kb, src_id, relation, dst_kb, dst_id, via_kb, via_id, source_kind
         FROM idx_edge
         ORDER BY src_kb, src_id, relation, dst_kb, dst_id"
            .to_owned()
    } else {
        format!(
            "SELECT src_kb, src_id, relation, dst_kb, dst_id, via_kb, via_id, source_kind
             FROM idx_edge
             WHERE {}
             ORDER BY src_kb, src_id, relation, dst_kb, dst_id",
            conds.join(" AND ")
        )
    };
    let mut stmt = conn.prepare(&sql).map_err(sql_err)?;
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
    let mut via_cache: HashMap<(String, String), bool> = HashMap::new();
    for row in rows {
        let e = row.map_err(sql_err)?;
        if !scope.contains(&e.src_kb) || !scope.contains(&e.dst_kb) {
            continue;
        }
        if let Some(vkb) = &e.via_kb {
            if !scope.contains(vkb) {
                continue;
            }
        }
        if via_filter.is_active() {
            let (Some(vkb), Some(vid)) = (&e.via_kb, &e.via_id) else {
                continue;
            };
            let key = (vkb.clone(), vid.clone());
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

pub(crate) fn load_relation_parents(
    index: &SqliteIndex,
    scope: &ReadScope,
) -> Result<BTreeMap<(String, String), String>, FesError> {
    let mut out = BTreeMap::new();
    let mut stmt = index
        .connection()
        .prepare("SELECT kb, relation, parent FROM idx_relation_meta WHERE parent IS NOT NULL")
        .map_err(sql_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(sql_err)?;
    for row in rows {
        let (kb, rel, parent) = row.map_err(sql_err)?;
        if scope.contains(&kb) {
            out.insert((kb, rel), parent);
        }
    }
    Ok(out)
}

fn edge_uses_parent_src(
    parent_meta: &BTreeMap<(String, String), String>,
    src_kb: &str,
    relation: &str,
) -> bool {
    if let Some(p) = parent_meta.get(&(src_kb.to_owned(), relation.to_owned())) {
        return p == "src";
    }
    parent_meta
        .iter()
        .find(|((_, r), _)| r == relation)
        .is_some_and(|(_, p)| p == "src")
}

pub(crate) fn bfs_descendants(
    edges: &[ScopedEdge],
    parent_meta: &BTreeMap<(String, String), String>,
    seeds: &[(String, String)],
    max_depth: usize,
) -> BTreeSet<(String, String)> {
    let mut adj: HashMap<(&str, &str), Vec<(&str, &str)>> = HashMap::new();
    for e in edges {
        if edge_uses_parent_src(parent_meta, &e.src_kb, &e.relation) {
            adj.entry((&e.src_kb, &e.src_id))
                .or_default()
                .push((&e.dst_kb, &e.dst_id));
        } else {
            adj.entry((&e.dst_kb, &e.dst_id))
                .or_default()
                .push((&e.src_kb, &e.src_id));
        }
    }
    run_bounded_bfs(&adj, seeds, max_depth)
}

pub(crate) fn bfs_ancestors(
    edges: &[ScopedEdge],
    parent_meta: &BTreeMap<(String, String), String>,
    seeds: &[(String, String)],
    max_depth: usize,
) -> BTreeSet<(String, String)> {
    let mut adj: HashMap<(&str, &str), Vec<(&str, &str)>> = HashMap::new();
    for e in edges {
        if edge_uses_parent_src(parent_meta, &e.src_kb, &e.relation) {
            adj.entry((&e.dst_kb, &e.dst_id))
                .or_default()
                .push((&e.src_kb, &e.src_id));
        } else {
            adj.entry((&e.src_kb, &e.src_id))
                .or_default()
                .push((&e.dst_kb, &e.dst_id));
        }
    }
    run_bounded_bfs(&adj, seeds, max_depth)
}

pub(crate) fn scope_has_relation_in_index(
    index: &SqliteIndex,
    scope: &ReadScope,
    relation: &str,
) -> Result<bool, FesError> {
    let conn = index.connection();
    let mut meta_stmt = conn
        .prepare("SELECT kb FROM idx_relation_meta WHERE relation = ?1")
        .map_err(sql_err)?;
    let meta_rows = meta_stmt
        .query_map(params![relation], |r| r.get::<_, String>(0))
        .map_err(sql_err)?;
    for row in meta_rows {
        if scope.contains(&row.map_err(sql_err)?) {
            return Ok(true);
        }
    }
    let mut edge_stmt = conn
        .prepare("SELECT src_kb, dst_kb, via_kb FROM idx_edge WHERE relation = ?1")
        .map_err(sql_err)?;
    let edge_rows = edge_stmt
        .query_map(params![relation], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(sql_err)?;
    for row in edge_rows {
        let (src_kb, dst_kb, via_kb) = row.map_err(sql_err)?;
        if scope.contains(&src_kb)
            && scope.contains(&dst_kb)
            && via_kb.as_deref().is_none_or(|v| scope.contains(v))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn load_distinct_scope_relations(
    index: &SqliteIndex,
    scope: &ReadScope,
) -> Result<BTreeSet<String>, FesError> {
    let conn = index.connection();
    let mut out = BTreeSet::new();
    let mut meta_stmt = conn
        .prepare("SELECT kb, relation FROM idx_relation_meta")
        .map_err(sql_err)?;
    let meta_rows = meta_stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(sql_err)?;
    for row in meta_rows {
        let (kb, rel) = row.map_err(sql_err)?;
        if scope.contains(&kb) {
            out.insert(rel);
        }
    }
    let mut edge_stmt = conn
        .prepare("SELECT DISTINCT relation, src_kb, dst_kb, via_kb FROM idx_edge")
        .map_err(sql_err)?;
    let edge_rows = edge_stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(sql_err)?;
    for row in edge_rows {
        let (rel, src_kb, dst_kb, via_kb) = row.map_err(sql_err)?;
        if scope.contains(&src_kb)
            && scope.contains(&dst_kb)
            && via_kb.as_deref().is_none_or(|v| scope.contains(v))
        {
            out.insert(rel);
        }
    }
    Ok(out)
}

pub(crate) fn resolve_seeds(
    index: &SqliteIndex,
    scope: &ReadScope,
    raw_seed: &str,
) -> Result<Vec<(String, String)>, FesError> {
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
        return Ok(vec![(kb.to_owned(), id.to_owned())]);
    }
    let mut stmt = index
        .connection()
        .prepare("SELECT kb FROM idx_entry WHERE id = ?1 ORDER BY kb")
        .map_err(sql_err)?;
    let rows = stmt
        .query_map(params![id], |r| r.get::<_, String>(0))
        .map_err(sql_err)?;
    let mut out = Vec::new();
    for row in rows {
        let kb = row.map_err(sql_err)?;
        if scope.contains(&kb) {
            out.push((kb, id.to_owned()));
        }
    }
    if out.is_empty() {
        return Err(not_found());
    }
    Ok(out)
}

pub(crate) fn bfs_forward(
    edges: &[ScopedEdge],
    seeds: &[(String, String)],
    max_depth: usize,
) -> BTreeSet<(String, String)> {
    let mut adj: HashMap<(&str, &str), Vec<(&str, &str)>> = HashMap::new();
    for e in edges {
        adj.entry((&e.src_kb, &e.src_id))
            .or_default()
            .push((&e.dst_kb, &e.dst_id));
    }
    run_bounded_bfs(&adj, seeds, max_depth)
}

pub(crate) fn bfs_reverse(
    edges: &[ScopedEdge],
    seeds: &[(String, String)],
    max_depth: usize,
) -> BTreeSet<(String, String)> {
    let mut adj: HashMap<(&str, &str), Vec<(&str, &str)>> = HashMap::new();
    for e in edges {
        adj.entry((&e.dst_kb, &e.dst_id))
            .or_default()
            .push((&e.src_kb, &e.src_id));
    }
    run_bounded_bfs(&adj, seeds, max_depth)
}

fn run_bounded_bfs(
    adj: &HashMap<(&str, &str), Vec<(&str, &str)>>,
    seeds: &[(String, String)],
    max_depth: usize,
) -> BTreeSet<(String, String)> {
    let mut reached = BTreeSet::new();
    let mut seen: HashSet<(String, String)> = seeds.iter().cloned().collect();
    let mut queue: VecDeque<(String, String, usize)> = seeds
        .iter()
        .map(|(k, i)| (k.clone(), i.clone(), 0))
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
            let next_key = (nkb.to_owned(), nid.to_owned());
            if seen.insert(next_key.clone()) {
                reached.insert(next_key.clone());
                if seen.len() < MAX_GRAPH_VISITED {
                    queue.push_back((next_key.0, next_key.1, depth + 1));
                }
            }
        }
    }
    reached
}

struct SccGraph {
    nodes: Vec<(String, String)>,
    adj: Vec<Vec<usize>>,
    self_loops: BTreeSet<(String, String)>,
}

fn build_scc_graph(edges: &[ScopedEdge]) -> SccGraph {
    let mut nodes_set: BTreeSet<(String, String)> = BTreeSet::new();
    let mut self_loops: BTreeSet<(String, String)> = BTreeSet::new();
    for e in edges {
        let u = (e.src_kb.clone(), e.src_id.clone());
        let v = (e.dst_kb.clone(), e.dst_id.clone());
        if u == v {
            self_loops.insert(u.clone());
        }
        nodes_set.insert(u);
        nodes_set.insert(v);
    }
    let nodes: Vec<(String, String)> = nodes_set.into_iter().collect();
    let idx_map: HashMap<(&str, &str), usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, (k, id))| ((k.as_str(), id.as_str()), i))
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
pub(crate) fn compute_tarjan_sccs(edges: &[ScopedEdge]) -> Vec<Vec<(String, String)>> {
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
