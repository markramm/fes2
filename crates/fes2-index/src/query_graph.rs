use crate::query_graph_algo::{
    bfs_ancestors, bfs_descendants, bfs_forward, bfs_reverse, compute_tarjan_sccs,
    load_distinct_scope_relations, load_edges_with_via, load_relation_parents, resolve_seeds,
    scope_has_relation_in_index,
};
use crate::query_protocol_sql::parse_overlap_interval;
use crate::query_validate::{collect_schema_relations, rank_close_suggestions};
use crate::schema_sql::SqliteIndex;
use fes2_model::{ErrorCode, FesError, KbSchema, ReadScope, WhereClause, WhereOperator};
use std::collections::{BTreeMap, BTreeSet};

const DEFAULT_MAX_GRAPH_DEPTH: usize = 32;
const MAX_GRAPH_DEPTH_CAP: usize = 128;

/// Directed edge loaded from `idx_edge` after `ReadScope` filtering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedEdge {
    pub src_kb: String,
    pub src_id: String,
    pub relation: String,
    pub dst_kb: String,
    pub dst_id: String,
    pub via_kb: Option<String>,
    pub via_id: Option<String>,
    pub source_kind: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct GraphViaFilter {
    pub(crate) temporal_overlap: Option<(i64, i64)>,
    pub(crate) verif_state: Option<String>,
}

impl GraphViaFilter {
    pub(crate) fn is_active(&self) -> bool {
        self.temporal_overlap.is_some() || self.verif_state.is_some()
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct GraphWherePlan {
    pub(crate) has_predicates: bool,
    pub(crate) uses_via_temporal: bool,
    allowed_sets: Vec<BTreeSet<(String, String)>>,
    excluded_sets: Vec<BTreeSet<(String, String)>>,
}

impl GraphWherePlan {
    pub(crate) fn matches_entry(&self, kb: &str, id: &str) -> bool {
        if !self.has_predicates {
            return true;
        }
        let key = (kb.to_owned(), id.to_owned());
        self.allowed_sets.iter().all(|s| s.contains(&key))
            && self.excluded_sets.iter().all(|s| !s.contains(&key))
    }
}

#[derive(Debug, Clone)]
enum GraphPred {
    Reachable {
        relations: Vec<String>,
        seed: String,
        negated: bool,
    },
    Descendants {
        relations: Vec<String>,
        seed: String,
        negated: bool,
    },
    Ancestors {
        relations: Vec<String>,
        seed: String,
        negated: bool,
    },
    Downstream {
        relations: Vec<String>,
        seed: String,
        negated: bool,
    },
    Upstream {
        relations: Vec<String>,
        seed: String,
        negated: bool,
    },
    Cycles {
        relations: Vec<String>,
        want_cycles: bool,
    },
}

impl GraphPred {
    fn relations(&self) -> &[String] {
        match self {
            Self::Reachable { relations, .. }
            | Self::Descendants { relations, .. }
            | Self::Ancestors { relations, .. }
            | Self::Downstream { relations, .. }
            | Self::Upstream { relations, .. }
            | Self::Cycles { relations, .. } => relations,
        }
    }
}

/// Returns `true` when `clause` targets the `graph.*` query algebra namespace.
pub(crate) fn is_graph_target(target: &str) -> bool {
    target
        .trim()
        .split_once('.')
        .is_some_and(|(head, _)| head.eq_ignore_ascii_case("graph"))
}

/// Compiles all `graph.*` `WhereClause` predicates up front into bounded reachable/SCC node sets.
pub(crate) fn build_graph_where_plan(
    clauses: &[&WhereClause],
    index: &SqliteIndex,
    scope: &ReadScope,
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
) -> Result<GraphWherePlan, FesError> {
    if clauses.is_empty() {
        return Ok(GraphWherePlan::default());
    }
    let mut max_depth = DEFAULT_MAX_GRAPH_DEPTH;
    let mut has_max_depth = false;
    let mut via_filter = GraphViaFilter::default();
    let mut preds = Vec::new();

    for clause in clauses {
        match parse_graph_clause(clause)? {
            ParsedGraphClause::MaxDepth(d) => {
                max_depth = d;
                has_max_depth = true;
            }
            ParsedGraphClause::ViaTemporal(interval) => {
                via_filter.temporal_overlap = Some(interval)
            }
            ParsedGraphClause::ViaVerifState(st) => via_filter.verif_state = Some(st),
            ParsedGraphClause::Pred(p) => preds.push(p),
        }
    }

    if preds.is_empty() && via_filter.is_active() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "graph.via.* filters require at least one graph.* traversal predicate",
        ));
    }
    if preds.is_empty() && has_max_depth {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "graph.max_depth requires at least one graph.* traversal predicate",
        ));
    }
    if preds.is_empty() {
        return Ok(GraphWherePlan::default());
    }

    validate_graph_pred_relations(&preds, index, scope, schemas)?;

    let mut plan = GraphWherePlan {
        has_predicates: true,
        uses_via_temporal: via_filter.temporal_overlap.is_some(),
        allowed_sets: Vec::new(),
        excluded_sets: Vec::new(),
    };
    let parent_meta = load_relation_parents(index, scope)?;
    let ctx = GraphEvalCtx {
        index,
        scope,
        max_depth,
        via_filter: &via_filter,
        parent_meta: &parent_meta,
    };
    for pred in preds {
        eval_graph_pred(&mut plan, pred, &ctx)?;
    }
    Ok(plan)
}

fn validate_graph_pred_relations(
    preds: &[GraphPred],
    index: &SqliteIndex,
    scope: &ReadScope,
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
) -> Result<(), FesError> {
    let mut schema_rels = BTreeSet::new();
    if let Some(map) = schemas {
        for kb in scope.kbs() {
            if let Some(schema) = map.get(kb.as_str()) {
                collect_schema_relations(schema, &mut schema_rels);
            }
        }
    }
    for pred in preds {
        for rel in pred.relations() {
            if rel == "wikilink"
                || schema_rels.contains(rel)
                || scope_has_relation_in_index(index, scope, rel)?
            {
                continue;
            }
            let mut known = load_distinct_scope_relations(index, scope)?;
            known.extend(schema_rels.iter().cloned());
            known.insert("wikilink".to_owned());
            let refs: Vec<&str> = known.iter().map(String::as_str).collect();
            let (best, ranked) = rank_close_suggestions(rel, &refs);
            let msg = match best {
                Some(ref closest) => {
                    format!("unknown graph relation '{rel}'; did you mean '{closest}'?")
                }
                None => format!("unknown graph relation '{rel}'"),
            };
            let mut err = FesError::new(ErrorCode::InvalidArgument, msg);
            if !ranked.is_empty() {
                err = err.with_did_you_mean(ranked);
            }
            return Err(err);
        }
    }
    Ok(())
}

struct GraphEvalCtx<'a> {
    index: &'a SqliteIndex,
    scope: &'a ReadScope,
    max_depth: usize,
    via_filter: &'a GraphViaFilter,
    parent_meta: &'a BTreeMap<(String, String), String>,
}

fn eval_graph_pred(
    plan: &mut GraphWherePlan,
    pred: GraphPred,
    ctx: &GraphEvalCtx<'_>,
) -> Result<(), FesError> {
    match pred {
        GraphPred::Reachable {
            relations,
            seed,
            negated,
        }
        | GraphPred::Downstream {
            relations,
            seed,
            negated,
        } => {
            let edges =
                load_edges_with_via(ctx.index, ctx.scope, &relations, ctx.via_filter, false)?;
            let seeds = resolve_seeds(ctx.index, ctx.scope, &seed)?;
            push_node_set(plan, bfs_forward(&edges, &seeds, ctx.max_depth), negated);
        }
        GraphPred::Upstream {
            relations,
            seed,
            negated,
        } => {
            let edges =
                load_edges_with_via(ctx.index, ctx.scope, &relations, ctx.via_filter, false)?;
            let seeds = resolve_seeds(ctx.index, ctx.scope, &seed)?;
            push_node_set(plan, bfs_reverse(&edges, &seeds, ctx.max_depth), negated);
        }
        GraphPred::Descendants {
            relations,
            seed,
            negated,
        } => {
            let edges =
                load_edges_with_via(ctx.index, ctx.scope, &relations, ctx.via_filter, false)?;
            let seeds = resolve_seeds(ctx.index, ctx.scope, &seed)?;
            let set = bfs_descendants(&edges, ctx.parent_meta, &seeds, ctx.max_depth);
            push_node_set(plan, set, negated);
        }
        GraphPred::Ancestors {
            relations,
            seed,
            negated,
        } => {
            let edges =
                load_edges_with_via(ctx.index, ctx.scope, &relations, ctx.via_filter, false)?;
            let seeds = resolve_seeds(ctx.index, ctx.scope, &seed)?;
            let set = bfs_ancestors(&edges, ctx.parent_meta, &seeds, ctx.max_depth);
            push_node_set(plan, set, negated);
        }
        GraphPred::Cycles {
            relations,
            want_cycles,
        } => {
            let edges =
                load_edges_with_via(ctx.index, ctx.scope, &relations, ctx.via_filter, false)?;
            let cycle_nodes = compute_tarjan_sccs(&edges).into_iter().flatten().collect();
            push_node_set(plan, cycle_nodes, !want_cycles);
        }
    }
    Ok(())
}

fn push_node_set(plan: &mut GraphWherePlan, set: BTreeSet<(String, String)>, negated: bool) {
    if negated {
        plan.excluded_sets.push(set);
    } else {
        plan.allowed_sets.push(set);
    }
}

enum ParsedGraphClause {
    MaxDepth(usize),
    ViaTemporal((i64, i64)),
    ViaVerifState(String),
    Pred(GraphPred),
}

fn parse_graph_clause(clause: &WhereClause) -> Result<ParsedGraphClause, FesError> {
    let raw_target = clause.target.trim();
    let (_, rest) = raw_target.split_once('.').ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid graph target '{raw_target}'"),
        )
    })?;

    if rest.eq_ignore_ascii_case("max_depth") {
        if clause.op != WhereOperator::Eq {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "graph.max_depth only supports '='",
            ));
        }
        let d = clause.value.trim().parse::<usize>().map_err(|_| {
            FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid graph.max_depth '{}'", clause.value),
            )
        })?;
        if d == 0 || d > MAX_GRAPH_DEPTH_CAP {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("graph.max_depth must be between 1 and {MAX_GRAPH_DEPTH_CAP}"),
            ));
        }
        return Ok(ParsedGraphClause::MaxDepth(d));
    }

    if rest.eq_ignore_ascii_case("via.temporal.overlaps")
        || (rest.eq_ignore_ascii_case("via.temporal") && clause.op == WhereOperator::Overlaps)
    {
        if !matches!(clause.op, WhereOperator::Eq | WhereOperator::Overlaps) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "graph.via.temporal.overlaps only supports '=' or 'OVERLAPS'",
            ));
        }
        let bounds = parse_overlap_interval(&clause.value)?;
        return Ok(ParsedGraphClause::ViaTemporal(bounds));
    }

    if rest.eq_ignore_ascii_case("via.verifiable.state") {
        if clause.op != WhereOperator::Eq {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "graph.via.verifiable.state only supports '='",
            ));
        }
        let state = clause.value.trim().to_ascii_lowercase();
        const VALID_VERIF_STATES: &[&str] = &[
            "fresh",
            "stale",
            "unverified",
            "contested",
            "refuted",
            "compromised",
            "verified",
            "supported",
            "superseded",
            "wrong",
        ];
        if !VALID_VERIF_STATES.contains(&state.as_str()) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "invalid graph.via.verifiable.state '{}'; expected one of: {}",
                    clause.value.trim(),
                    VALID_VERIF_STATES.join(", ")
                ),
            ));
        }
        return Ok(ParsedGraphClause::ViaVerifState(state));
    }

    if rest.len() >= 4 && rest[..4].eq_ignore_ascii_case("via.") {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "unknown graph.via predicate '{raw_target}'; supported: graph.via.temporal.overlaps, graph.via.verifiable.state"
            ),
        ));
    }

    parse_traversal_clause(raw_target, rest, clause)
}

fn parse_traversal_clause(
    raw_target: &str,
    rest: &str,
    clause: &WhereClause,
) -> Result<ParsedGraphClause, FesError> {
    let (op_name, rel_args) = split_func_and_args(rest, raw_target)?;
    let lower_op = op_name.to_ascii_lowercase();
    if lower_op == "cycles" {
        if !matches!(clause.op, WhereOperator::Eq | WhereOperator::Ne) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "operator {:?} is not supported for '{raw_target}'",
                    clause.op
                ),
            ));
        }
        let val = match clause.value.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => true,
            "false" | "0" | "no" => false,
            _ => {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "'{raw_target}' expects boolean true/false, got '{}'",
                        clause.value
                    ),
                ))
            }
        };
        let want_cycles = if clause.op == WhereOperator::Eq {
            val
        } else {
            !val
        };
        return Ok(ParsedGraphClause::Pred(GraphPred::Cycles {
            relations: rel_args,
            want_cycles,
        }));
    }

    if !matches!(clause.op, WhereOperator::Eq | WhereOperator::Ne) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "operator {:?} is not supported for '{raw_target}'",
                clause.op
            ),
        ));
    }
    let negated = clause.op == WhereOperator::Ne;
    let seed = clause.value.trim().to_owned();
    let requires_rel = !matches!(lower_op.as_str(), "reachable");
    if requires_rel && rel_args.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("'{raw_target}' requires a relation argument, e.g. 'graph.{lower_op}(<rel>)'"),
        ));
    }
    let pred = match lower_op.as_str() {
        "reachable" => GraphPred::Reachable {
            relations: rel_args,
            seed,
            negated,
        },
        "descendants_of" => GraphPred::Descendants {
            relations: rel_args,
            seed,
            negated,
        },
        "ancestors_of" => GraphPred::Ancestors {
            relations: rel_args,
            seed,
            negated,
        },
        "downstream_of" => GraphPred::Downstream {
            relations: rel_args,
            seed,
            negated,
        },
        "upstream_of" => GraphPred::Upstream {
            relations: rel_args,
            seed,
            negated,
        },
        _ => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("unknown graph predicate '{raw_target}'"),
            ))
        }
    };
    Ok(ParsedGraphClause::Pred(pred))
}

fn split_func_and_args<'a>(rest: &'a str, full: &str) -> Result<(&'a str, Vec<String>), FesError> {
    if let Some((name, paren)) = rest.split_once('(') {
        let inner = paren.strip_suffix(')').ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                format!("malformed graph predicate '{full}'"),
            )
        })?;
        let args: Vec<String> = inner
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if args.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("empty relation list in graph predicate '{full}'"),
            ));
        }
        Ok((name, args))
    } else {
        Ok((rest, Vec::new()))
    }
}

/// Lists non-wikilink directed edges for `relation` within `scope` (`src_kb`, `dst_kb`, and `via_kb`).
pub fn list_relation_edges_in_scope(
    index: &SqliteIndex,
    scope: &ReadScope,
    relation: &str,
) -> Result<Vec<ScopedEdge>, FesError> {
    load_edges_with_via(
        index,
        scope,
        &[relation.to_owned()],
        &GraphViaFilter::default(),
        true,
    )
}

/// Returns strongly connected components (length >= 2 or self-loop) over preloaded `ScopedEdge`s.
pub fn find_edge_cycles(edges: &[ScopedEdge]) -> Vec<Vec<(String, String)>> {
    compute_tarjan_sccs(edges)
}

/// Returns strongly connected components (length >= 2 or self-loop) for `relation` inside `scope`.
pub fn find_relation_cycles(
    index: &SqliteIndex,
    scope: &ReadScope,
    relation: &str,
) -> Result<Vec<Vec<(String, String)>>, FesError> {
    let edges = list_relation_edges_in_scope(index, scope, relation)?;
    Ok(compute_tarjan_sccs(&edges))
}
