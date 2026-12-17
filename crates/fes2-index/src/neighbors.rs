use crate::epistemic::compute_epistemic_summary;
use crate::schema_sql::SqliteIndex;
use fes2_model::{ErrorCode, FesError, KbSchema, NeighborEdge, NeighborsRequest, ReadScope};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub struct NeighborsQuery<'a> {
    pub root_kb: &'a str,
    pub root_id: &'a str,
    pub schemas: &'a BTreeMap<&'a str, &'a KbSchema>,
    pub scope: &'a ReadScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TraversalDir {
    Out,
    In,
    Both,
}

impl TraversalDir {
    fn parse(raw: Option<&str>) -> Result<Self, FesError> {
        match raw.map(str::trim) {
            None | Some("" | "both") => Ok(Self::Both),
            Some("out" | "outgoing") => Ok(Self::Out),
            Some("in" | "incoming") => Ok(Self::In),
            Some(other) => Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid neighbors direction '{other}'; expected 'out', 'in', or 'both'"),
            )),
        }
    }

    fn wants_out(self) -> bool {
        matches!(self, Self::Out | Self::Both)
    }

    fn wants_in(self) -> bool {
        matches!(self, Self::In | Self::Both)
    }
}

struct BfsState<'a> {
    index: &'a SqliteIndex,
    query: &'a NeighborsQuery<'a>,
    max_depth: usize,
    limit: Option<usize>,
    rel_filter: BTreeSet<&'a str>,
    visited_nodes: BTreeSet<(String, String)>,
    seen_edges: BTreeSet<(String, String, String, String)>,
    queue: VecDeque<(String, String, usize)>,
    edges: Vec<NeighborEdge>,
}

impl<'a> BfsState<'a> {
    fn matches_relation(&self, raw_rel: &str, display_rel: &str) -> bool {
        self.rel_filter.is_empty()
            || self.rel_filter.contains(raw_rel)
            || self.rel_filter.contains(display_rel)
    }

    fn limit_reached(&self) -> bool {
        self.limit.is_some_and(|lim| self.edges.len() >= lim)
    }

    fn expand_outgoing(
        &mut self,
        cur_kb: &str,
        cur_id: &str,
        depth: usize,
    ) -> Result<(), FesError> {
        let links = self
            .index
            .outgoing_links_in_scope(cur_kb, cur_id, self.query.scope)?;
        for (rel, dst_kb, raw_dst_id) in links {
            if !self.matches_relation(&rel, &rel) {
                continue;
            }
            let resolved_id = self.index.resolve_link_target(&dst_kb, &raw_dst_id);
            let dst_id = resolved_id.clone().unwrap_or(raw_dst_id);
            if dst_kb == self.query.root_kb && dst_id == self.query.root_id {
                continue;
            }
            let resolved = resolved_id.is_some();
            let title = resolved_id
                .as_deref()
                .and_then(|tid| self.index.entry_title(&dst_kb, tid));
            let epistemic_state = resolved_id
                .as_deref()
                .and_then(|tid| {
                    compute_epistemic_summary(self.index, &dst_kb, tid, self.query.scope).ok()
                })
                .map(|s| s.state);

            let hop = depth + 1;
            let via = (depth > 0).then(|| format!("{cur_kb}:{cur_id}"));
            let edge_key = (
                "outgoing".to_owned(),
                rel.clone(),
                dst_kb.clone(),
                dst_id.clone(),
            );
            if self.seen_edges.insert(edge_key) {
                self.edges.push(NeighborEdge {
                    direction: "outgoing".to_owned(),
                    relation: rel,
                    kb: dst_kb.clone(),
                    id: dst_id.clone(),
                    title,
                    resolved,
                    epistemic_state,
                    hop,
                    via,
                });
                if self.limit_reached() {
                    return Ok(());
                }
            }
            if resolved
                && depth + 1 < self.max_depth
                && self.visited_nodes.insert((dst_kb.clone(), dst_id.clone()))
            {
                self.queue.push_back((dst_kb, dst_id, depth + 1));
            }
        }
        Ok(())
    }

    fn expand_incoming(
        &mut self,
        cur_kb: &str,
        cur_id: &str,
        depth: usize,
    ) -> Result<(), FesError> {
        let links = self
            .index
            .incoming_links_in_scope(cur_kb, cur_id, self.query.scope)?;
        for (rel, src_kb, src_id) in links {
            if src_kb == self.query.root_kb && src_id == self.query.root_id {
                continue;
            }
            let inv_rel = self
                .query
                .schemas
                .get(src_kb.as_str())
                .or_else(|| self.query.schemas.get(cur_kb))
                .and_then(|s| s.relations.get(&rel))
                .map_or_else(|| format!("{rel}_from"), |r| r.inverse.clone());
            if !self.matches_relation(&rel, &inv_rel) {
                continue;
            }
            let title = self.index.entry_title(&src_kb, &src_id);
            let resolved = title.is_some();
            let epistemic_state = resolved
                .then(|| {
                    compute_epistemic_summary(self.index, &src_kb, &src_id, self.query.scope).ok()
                })
                .flatten()
                .map(|s| s.state);

            let hop = depth + 1;
            let via = (depth > 0).then(|| format!("{cur_kb}:{cur_id}"));
            let edge_key = (
                "incoming".to_owned(),
                inv_rel.clone(),
                src_kb.clone(),
                src_id.clone(),
            );
            if self.seen_edges.insert(edge_key) {
                self.edges.push(NeighborEdge {
                    direction: "incoming".to_owned(),
                    relation: inv_rel,
                    kb: src_kb.clone(),
                    id: src_id.clone(),
                    title,
                    resolved,
                    epistemic_state,
                    hop,
                    via,
                });
                if self.limit_reached() {
                    return Ok(());
                }
            }
            if resolved
                && depth + 1 < self.max_depth
                && self.visited_nodes.insert((src_kb.clone(), src_id.clone()))
            {
                self.queue.push_back((src_kb, src_id, depth + 1));
            }
        }
        Ok(())
    }
}

/// Traverses deduplicated graph neighbors using BFS up to `depth`, filtered by `direction`, `relations`, and `limit`.
pub fn traverse_neighbors(
    index: &SqliteIndex,
    query: &NeighborsQuery<'_>,
    req: &NeighborsRequest,
) -> Result<Vec<NeighborEdge>, FesError> {
    let max_depth = match req.depth {
        Some(0) => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "neighbors depth must be >= 1",
            ))
        }
        Some(d) => d,
        None => 1,
    };
    if req.limit == Some(0) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "neighbors limit must be >= 1",
        ));
    }
    let dir = TraversalDir::parse(req.direction.as_deref())?;
    let rel_filter: BTreeSet<&str> = req
        .relations
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();

    let mut visited_nodes = BTreeSet::new();
    visited_nodes.insert((query.root_kb.to_owned(), query.root_id.to_owned()));
    let mut queue = VecDeque::new();
    queue.push_back((query.root_kb.to_owned(), query.root_id.to_owned(), 0));

    let mut state = BfsState {
        index,
        query,
        max_depth,
        limit: req.limit,
        rel_filter,
        visited_nodes,
        seen_edges: BTreeSet::new(),
        queue,
        edges: Vec::new(),
    };

    while let Some((cur_kb, cur_id, depth)) = state.queue.pop_front() {
        if depth >= state.max_depth || state.limit_reached() {
            continue;
        }
        if dir.wants_out() {
            state.expand_outgoing(&cur_kb, &cur_id, depth)?;
            if state.limit_reached() {
                break;
            }
        }
        if dir.wants_in() {
            state.expand_incoming(&cur_kb, &cur_id, depth)?;
            if state.limit_reached() {
                break;
            }
        }
    }
    Ok(state.edges)
}
