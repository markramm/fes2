//! Breadth-first walk of the link graph around one entry: outgoing links, incoming links or both,
//! to a given depth.
//!
//! Also resolves a link target as written to an entry id, and picks the label for the far end of a
//! relation when the walk follows an edge backwards.

use crate::epistemic::compute_epistemic_summary;
use crate::schema::sql::SqliteIndex;
use fes2_model::param_bounds::{
    validate_neighbor_depth, validate_neighbor_direction, validate_neighbor_limit,
};
use fes2_model::{
    EntryKey, ErrorCode, FesError, KbSchema, NeighborEdge, NeighborsRequest, ReadScope,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub struct NeighborsQuery<'a> {
    pub root_kb: &'a str,
    pub root_id: &'a str,
    pub schemas: &'a BTreeMap<&'a str, &'a KbSchema>,
    pub scope: &'a ReadScope,
    /// When true (caller can read every KB mounted in the library), outgoing edges naming an
    /// unmounted external KB (e.g. `[[atlas:meadow-map]]`) are emitted as unresolved leaves
    /// without ever querying or traversing out-of-scope KBs.
    pub include_unmounted_external: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TraversalDir {
    Out,
    In,
    Both,
}

impl TraversalDir {
    fn parse(raw: Option<&str>) -> Result<Self, FesError> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None => Ok(Self::Both),
            Some(val) => match validate_neighbor_direction(val)? {
                "out" => Ok(Self::Out),
                "in" => Ok(Self::In),
                _ => Ok(Self::Both),
            },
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
    visited_nodes: BTreeSet<EntryKey>,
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
        let links = if self.query.include_unmounted_external {
            self.index
                .outgoing_links_including_external(cur_kb, cur_id, self.query.scope)?
        } else {
            self.index
                .outgoing_links_in_scope(cur_kb, cur_id, self.query.scope)?
        };
        for (rel, dst_kb, raw_dst_id) in links {
            if !self.matches_relation(&rel, &rel) {
                continue;
            }
            let in_scope = self.query.scope.contains(&dst_kb);
            let resolved_id = if in_scope {
                self.index.resolve_edge_target(&dst_kb, &rel, &raw_dst_id)
            } else {
                None
            };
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
            let candidate_kbs: Vec<String> = if resolved || !in_scope {
                Vec::new()
            } else {
                let mut cands = BTreeSet::new();
                for cand in
                    self.index
                        .resolve_link_target_across_scope(&dst_kb, &dst_id, self.query.scope)
                {
                    cands.insert(cand.kb);
                }
                cands.into_iter().collect()
            };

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
                    candidate_kbs,
                });
                if self.limit_reached() {
                    return Ok(());
                }
            }
            if resolved
                && depth + 1 < self.max_depth
                && self
                    .visited_nodes
                    .insert(EntryKey::new(dst_kb.clone(), dst_id.clone()))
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
                .and_then(|s| declared_inverse_relation(s, &rel))
                .unwrap_or_else(|| default_inverse_relation(&rel));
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
                    candidate_kbs: Vec::new(),
                });
                if self.limit_reached() {
                    return Ok(());
                }
            }
            if resolved
                && depth + 1 < self.max_depth
                && self
                    .visited_nodes
                    .insert(EntryKey::new(src_kb.clone(), src_id.clone()))
            {
                self.queue.push_back((src_kb, src_id, depth + 1));
            }
        }
        Ok(())
    }
}

/// The label for the other end of `rel`, when `kb.yaml` declares it in either direction.
fn declared_inverse_relation(schema: &KbSchema, rel: &str) -> Option<String> {
    if let Some(spec) = schema.relations.get(rel) {
        return Some(spec.inverse.clone());
    }
    let (forward, _) = schema.relations.iter().find(|(_, s)| s.inverse == rel)?;
    Some(forward.clone())
}

/// Default inverse label for common relations when a KB's `kb.yaml` omits a `relations:` entry.
/// Declared schema inverses always win. Unknown `*_by` names never append `_from`.
fn default_inverse_relation(rel: &str) -> String {
    match rel {
        "amends" => return "amended_by".to_owned(),
        "amended_by" => return "amends".to_owned(),
        "supersedes" => return "superseded_by".to_owned(),
        "superseded_by" => return "supersedes".to_owned(),
        "implements" => return "implemented_by".to_owned(),
        "implemented_by" => return "implements".to_owned(),
        "supports" => return "supported_by".to_owned(),
        "supported_by" => return "supports".to_owned(),
        "contradicts" => return "contradicted_by".to_owned(),
        "contradicted_by" => return "contradicts".to_owned(),
        "depends_on" => return "depended_on_by".to_owned(),
        "depended_on_by" => return "depends_on".to_owned(),
        "blocked_by" => return "blocks".to_owned(),
        "blocks" => return "blocked_by".to_owned(),
        "tracks" => return "tracked_by".to_owned(),
        "tracked_by" => return "tracks".to_owned(),
        "touches" => return "touched_by".to_owned(),
        "touched_by" => return "touches".to_owned(),
        "validates" => return "validated_by".to_owned(),
        "validated_by" => return "validates".to_owned(),
        "governs" => return "governed_by".to_owned(),
        "governed_by" => return "governs".to_owned(),
        "documents" => return "documented_by".to_owned(),
        "documented_by" => return "documents".to_owned(),
        "subtask_of" => return "has_subtask".to_owned(),
        "has_subtask" => return "subtask_of".to_owned(),
        "related_adrs" => return "related_adrs".to_owned(),
        _ => {}
    }
    if rel.ends_with("_by") {
        rel.to_owned()
    } else {
        format!("{rel}_from")
    }
}

/// Traverses deduplicated graph neighbors using BFS up to `depth`, filtered by `direction`, `relations`, and `limit`.
pub fn traverse_neighbors(
    index: &SqliteIndex,
    query: &NeighborsQuery<'_>,
    req: &NeighborsRequest,
) -> Result<Vec<NeighborEdge>, FesError> {
    let max_depth = match req.depth {
        Some(d) => validate_neighbor_depth(d)?,
        None => 1,
    };
    if let Some(lim) = req.limit {
        validate_neighbor_limit(lim)?;
    }
    let dir = TraversalDir::parse(req.direction.as_deref())?;
    let rel_filter: BTreeSet<&str> = req
        .relations
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();

    let mut visited_nodes = BTreeSet::new();
    visited_nodes.insert(EntryKey::new(query.root_kb, query.root_id));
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

impl SqliteIndex {
    /// Resolves the target of an edge with relation `relation` to its entry `id`. A relative
    /// Markdown link names a file, so it resolves only to the entry stored at exactly that path;
    /// every other link goes through [`Self::resolve_link_target`].
    pub fn resolve_edge_target(&self, kb: &str, relation: &str, raw: &str) -> Option<String> {
        if relation == crate::sync::body_links::MARKDOWN_LINK {
            self.entry_id_by_rel_path(kb, raw)
        } else {
            self.resolve_link_target(kb, raw)
        }
    }

    /// Resolves a link target (`id`, `subdir/id`, `subdir/stem.md`, `rel_path`, or case-folded match) to its indexed entry `id`.
    pub fn resolve_link_target(&self, kb: &str, raw_id: &str) -> Option<String> {
        let trimmed = raw_id.trim();
        let clean = if trimmed.len() > 3
            && trimmed.as_bytes()[trimmed.len() - 3..].eq_ignore_ascii_case(b".md")
        {
            &trimmed[..trimmed.len() - 3]
        } else {
            trimmed
        };
        if clean.is_empty() {
            return None;
        }
        if self.entry_exists(kb, clean) {
            return Some(clean.to_owned());
        }
        let rel_with_md = format!("{clean}.md");
        if let Ok(found_id) = self.conn.query_row(
            "SELECT id FROM idx_entry WHERE kb = ?1 AND (rel_path = ?2 OR rel_path = ?3)",
            rusqlite::params![kb, rel_with_md, clean],
            |r| r.get::<_, String>(0),
        ) {
            return Some(found_id);
        }
        if let Ok(found_id) = self.conn.query_row(
            "SELECT id FROM idx_entry
             WHERE kb = ?1
               AND (LOWER(id) = LOWER(?2) OR LOWER(rel_path) = LOWER(?3) OR LOWER(rel_path) = LOWER(?2))
             ORDER BY CASE WHEN LOWER(id) = LOWER(?2) THEN 0 ELSE 1 END, id LIMIT 1",
            rusqlite::params![kb, clean, rel_with_md],
            |r| r.get::<_, String>(0),
        ) {
            return Some(found_id);
        }
        if let Some((_, base)) = clean.rsplit_once('/') {
            if self.entry_exists(kb, base) {
                return Some(base.to_owned());
            }
            if let Ok(found_id) = self.conn.query_row(
                "SELECT id FROM idx_entry WHERE kb = ?1 AND LOWER(id) = LOWER(?2) ORDER BY id LIMIT 1",
                rusqlite::params![kb, base],
                |r| r.get::<_, String>(0),
            ) {
                return Some(found_id);
            }
            let slug = fes2_model::EntryId::slugify(base);
            if slug != base && self.entry_exists(kb, &slug) {
                return Some(slug);
            }
        }
        None
    }

    /// Resolves a bare link target across all readable KBs in `scope` excluding `source_kb`,
    /// returning sorted `(kb, resolved_id)` pairs for every matching KB.
    pub fn resolve_link_target_across_scope(
        &self,
        source_kb: &str,
        raw_id: &str,
        scope: &ReadScope,
    ) -> Vec<EntryKey> {
        let mut matches = Vec::new();
        for kb in scope.kbs() {
            if kb == source_kb {
                continue;
            }
            if let Some(resolved_id) = self.resolve_link_target(&kb, raw_id) {
                matches.push(EntryKey::new(kb, resolved_id));
            }
        }
        matches
    }

    /// Returns `(kb, id)` pairs of entries referenced as parents via `subtask_of` or `parent`
    /// (in `idx_edge`, `idx_field_scalar`, or `idx_field_list`) within `scope`.
    pub fn referenced_parent_targets_in_scope(
        &self,
        scope: &ReadScope,
    ) -> Result<BTreeSet<EntryKey>, FesError> {
        let mut parents = BTreeSet::new();
        if scope.is_empty() {
            return Ok(parents);
        }
        let mut edge_stmt = self
            .conn
            .prepare(
                "SELECT src_kb, dst_kb, dst_id, via_kb FROM idx_edge
                 WHERE relation IN ('subtask_of', 'parent')",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        for (src_kb, dst_kb, dst_id, via_kb) in edge_stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
            .filter_map(Result::ok)
        {
            if scope.contains(&src_kb)
                && scope.contains(&dst_kb)
                && via_kb.as_deref().is_none_or(|v| scope.contains(v))
            {
                let resolved = self.resolve_link_target(&dst_kb, &dst_id).unwrap_or(dst_id);
                parents.insert(EntryKey::new(dst_kb, resolved));
            }
        }
        for sql in [
            "SELECT kb, val_text FROM idx_field_scalar WHERE field IN ('subtask_of', 'parent')",
            "SELECT kb, item_text FROM idx_field_list WHERE field IN ('subtask_of', 'parent')",
        ] {
            let mut stmt = self
                .conn
                .prepare(sql)
                .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
            for (src_kb, raw_val) in stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
                .filter_map(Result::ok)
            {
                if !scope.contains(&src_kb) {
                    continue;
                }
                let cleaned = raw_val
                    .trim()
                    .trim_start_matches("[[")
                    .trim_end_matches("]]")
                    .split('|')
                    .next()
                    .unwrap_or("")
                    .trim();
                let (opt_kb, bare_id) = fes2_model::split_entry_ref(cleaned);
                let dst_kb = opt_kb.unwrap_or(&src_kb);
                if !bare_id.is_empty() && scope.contains(dst_kb) {
                    let resolved = self
                        .resolve_link_target(dst_kb, bare_id)
                        .unwrap_or_else(|| bare_id.to_owned());
                    parents.insert(EntryKey::new(dst_kb.to_owned(), resolved));
                }
            }
        }
        Ok(parents)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{declared_inverse_relation, default_inverse_relation};
    use fes2_model::KbSchema;

    #[test]
    fn a_declared_relation_labels_links_stored_under_either_name() {
        let schema = KbSchema::parse_yaml(
            "version: 2\nname: kb\ntypes: { note: {} }\nrelations:\n  parent: { inverse: child }\n",
        )
        .unwrap();
        assert_eq!(
            declared_inverse_relation(&schema, "parent").as_deref(),
            Some("child")
        );
        assert_eq!(
            declared_inverse_relation(&schema, "child").as_deref(),
            Some("parent")
        );
        assert_eq!(declared_inverse_relation(&schema, "cites"), None);
    }

    #[test]
    fn default_inverse_handles_undeclared_standard_relations() {
        assert_eq!(default_inverse_relation("amends"), "amended_by");
        assert_eq!(default_inverse_relation("amended_by"), "amends");
        assert_eq!(default_inverse_relation("supersedes"), "superseded_by");
        assert_eq!(default_inverse_relation("superseded_by"), "supersedes");
        assert_eq!(default_inverse_relation("implements"), "implemented_by");
        assert_eq!(default_inverse_relation("blocked_by"), "blocks");
        assert_eq!(default_inverse_relation("blocks"), "blocked_by");
        assert_eq!(default_inverse_relation("subtask_of"), "has_subtask");
    }

    #[test]
    fn default_inverse_never_produces_by_from() {
        assert_eq!(default_inverse_relation("reviewed_by"), "reviewed_by");
        assert_eq!(default_inverse_relation("custom_rel"), "custom_rel_from");
        assert_eq!(default_inverse_relation("wikilink"), "wikilink_from");
    }
}
