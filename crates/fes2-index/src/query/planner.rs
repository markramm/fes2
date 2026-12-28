//! [`QueryPlanner`]: runs one query over a search backend, then filters, ranks and pages the hits.

pub use crate::fts_backend::FtsSearchBackend;
use crate::query::facets::{
    extract_facet_values, finalize_facets, load_custom_facet_map, parse_sort_spec_with_schemas,
    rescue_tag_and_id_matches, sort_filtered_candidates,
};
use crate::query::hydrate::{
    build_match_basis, materialize_hits_slice, materialize_paged_hits, HydrateOpts,
};
use crate::query::inline_filters::inline_filter_notes;
use crate::query::protocol::{
    entry_matches_protocol_plan, partition_where_clauses, ProtocolWherePlan,
};
use crate::query::protocol_agg::{
    compute_quantity_aggregations, compute_sql_quantity_aggregations,
};
use crate::query::semantic::{
    apply_optional_rerank, classify_query_verdict, ensure_semantic_feature_available,
    fetch_candidates_for_text, format_effective_min_score_filter, SemanticFetchOutput,
    SemanticQueryContext, VerdictSignals,
};
use crate::query::sql::{
    non_text_sql_order, run_filtered_lexical_batch, run_filtered_non_text_all,
    run_filtered_non_text_paged, CandidateWithEp, SqlFilterPlan,
};
use crate::query::transparency::{
    build_full_query_outcome, compute_query_transparency, empty_query_outcome, partition_scope_kbs,
    FullOutcomeParts, TransparencyInputs,
};
use crate::query::validate::{validate_query_where_targets, QueryExecCtx, WhereValidationCtx};
use crate::query::where_clause::compile_where_clauses;
use crate::schema::sql::SqliteIndex;
use fes2_model::{
    EpistemicState, ErrorCode, FesError, MatchVerdict, QueryOutcome, QueryRequest, ReadScope,
    SearchMode,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// One ranked full-text hit returned by a `SearchBackend`.
#[derive(Debug, Clone)]
pub struct LexicalCandidate {
    pub entry_rowid: i64,
    pub score: f64,
    pub fts_expr: String,
}

#[derive(Debug, Clone, Default)]
pub struct LexicalSearchResult {
    pub candidates: Vec<LexicalCandidate>,
    pub relaxed_or: bool,
}

/// A source of ranked full-text hits. A backend only ranks text matches; filters, facets and
/// epistemic checks are applied by `QueryPlanner` whatever the backend. See ADR-0004 §1.
pub trait SearchBackend {
    fn search_lexical(
        &self,
        index: &SqliteIndex,
        searched_kbs: &[String],
        query_text: &str,
    ) -> Result<LexicalSearchResult, FesError>;
}

/// Runs a query: takes ranked text hits from a `SearchBackend`, then applies field filters,
/// epistemic filters and facets in one place. See ADR-0004.
#[derive(Debug, Clone, Copy)]
pub struct QueryPlanner<B: SearchBackend = FtsSearchBackend> {
    backend: B,
    now_s: Option<i64>,
}

impl Default for QueryPlanner<FtsSearchBackend> {
    fn default() -> Self {
        Self::new(FtsSearchBackend)
    }
}

impl<B: SearchBackend> QueryPlanner<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            now_s: None,
        }
    }

    /// Overrides the reference UTC epoch timestamp used to evaluate relative `--since`/`--until`
    /// bounds (primarily for deterministic clock-boundary testing).
    pub const fn with_now_s(mut self, now_s: i64) -> Self {
        self.now_s = Some(now_s);
        self
    }

    pub fn execute_query(
        &self,
        index: &SqliteIndex,
        library_name: &str,
        scope: &ReadScope,
        req: &QueryRequest,
    ) -> Result<QueryOutcome, FesError> {
        let sem = SemanticQueryContext::default();
        self.execute_query_with_semantic(index, library_name, scope, req, &sem)
    }

    pub fn execute_query_with_semantic(
        &self,
        index: &SqliteIndex,
        library_name: &str,
        scope: &ReadScope,
        req: &QueryRequest,
        semantic_ctx: &SemanticQueryContext<'_>,
    ) -> Result<QueryOutcome, FesError> {
        let ctx = QueryExecCtx {
            index,
            library_name,
            scope,
            semantic_ctx,
            schemas: None,
        };
        self.execute(&ctx, req)
    }

    pub fn execute(
        &self,
        exec_ctx: &QueryExecCtx<'_>,
        req: &QueryRequest,
    ) -> Result<QueryOutcome, FesError> {
        let (index, library_name, scope, semantic_ctx) = (
            exec_ctx.index,
            exec_ctx.library_name,
            exec_ctx.scope,
            exec_ctx.semantic_ctx,
        );
        ensure_semantic_feature_available(req)?;
        let (searched, mut not_searched) = partition_scope_kbs(scope, &req.kbs, &req.exclude_kbs);
        let sort_spec =
            parse_sort_spec_with_schemas(req.sort.as_deref(), &searched, exec_ctx.schemas)?;
        if let Some(min_score) = req.min_score {
            fes2_model::validate_semantic_min_score(
                min_score,
                ErrorCode::InvalidArgument,
                "query 'min_score'",
            )?;
        }
        let has_text = req.text.as_deref().is_some_and(|s| !s.trim().is_empty());
        if searched.is_empty() {
            return Ok(empty_query_outcome(
                library_name,
                searched,
                not_searched,
                req,
                scope,
                &sort_spec,
            ));
        }

        let searched_scope = ReadScope::from_kbs(searched.iter().cloned());
        let (plain_clauses, protocol_plan) =
            partition_where_clauses(&req.where_clauses, index, &searched_scope, exec_ctx.schemas)?;
        let compiled_where = compile_where_clauses(&plain_clauses)?;
        let mut notes = validate_query_where_targets(&WhereValidationCtx {
            index,
            searched: &searched,
            req,
            sort_spec: &sort_spec,
            compiled_where: &compiled_where,
            protocol_plan: &protocol_plan,
            schemas: exec_ctx.schemas,
        })?;
        if let Some(text) = req.text.as_deref() {
            notes.extend(inline_filter_notes(
                index,
                &searched,
                scope,
                exec_ctx.schemas,
                text,
            )?);
        }
        let now_s = self.now_s.unwrap_or_else(|| chrono::Utc::now().timestamp());
        let sql_plan = SqlFilterPlan::build_at_now(
            scope,
            &searched,
            req,
            &compiled_where,
            &protocol_plan,
            now_s,
        )?;

        if !has_text {
            if let Some(mut outcome) = try_execute_fast_paged_query(
                index,
                library_name,
                (&searched, &not_searched, scope),
                req,
                &sort_spec,
                (&plain_clauses, &protocol_plan, &sql_plan),
            )? {
                append_unique_notes(&mut outcome.filters_dropped, notes);
                return Ok(outcome);
            }
        }

        let (candidates, fetch_meta) = fetch_candidates(
            &self.backend,
            index,
            (&searched, exec_ctx.schemas),
            req,
            &sql_plan,
            semantic_ctx,
        )?;
        not_searched.extend(fetch_meta.unembedded_notes.iter().cloned());
        let ctx = RankCtx {
            index,
            library_name,
            scope,
            req,
            sort_spec: &sort_spec,
            plain_clauses: &plain_clauses,
            protocol_plan: &protocol_plan,
            semantic_ctx,
            schemas: exec_ctx.schemas,
            has_text,
        };
        let mut outcome = rank_and_finalize(&ctx, searched, not_searched, candidates, fetch_meta)?;
        append_unique_notes(&mut outcome.filters_dropped, notes);
        Ok(outcome)
    }
}

fn append_unique_notes(dst: &mut Vec<String>, notes: Vec<String>) {
    for note in notes {
        if !dst.contains(&note) {
            dst.push(note);
        }
    }
}

struct RankCtx<'a> {
    index: &'a SqliteIndex,
    library_name: &'a str,
    scope: &'a ReadScope,
    req: &'a QueryRequest,
    sort_spec: &'a crate::query::sort::SortSpec,
    plain_clauses: &'a [fes2_model::WhereClause],
    protocol_plan: &'a ProtocolWherePlan,
    semantic_ctx: &'a SemanticQueryContext<'a>,
    schemas: Option<&'a BTreeMap<&'a str, &'a fes2_model::KbSchema>>,
    has_text: bool,
}

fn rank_and_finalize(
    ctx: &RankCtx<'_>,
    searched: Vec<String>,
    not_searched: Vec<String>,
    candidates: Vec<CandidateWithEp>,
    fetch_meta: SemanticFetchOutput,
) -> Result<QueryOutcome, FesError> {
    let (mut filtered, facet_counts) = filter_rust_and_tally_facets(
        ctx.index,
        &searched,
        ctx.req,
        ctx.protocol_plan,
        ctx.schemas,
        candidates,
    )?;
    let total = filtered.len();
    sort_filtered_candidates(
        ctx.index,
        &searched,
        ctx.protocol_plan,
        ctx.sort_spec.clone(),
        &mut filtered,
    )?;
    let reranked = apply_optional_rerank(
        ctx.index,
        ctx.req,
        ctx.sort_spec,
        &fetch_meta.sem_hits,
        &mut filtered,
        ctx.semantic_ctx,
    )?;
    let aggregations =
        compute_quantity_aggregations(ctx.index, &searched, &filtered, ctx.protocol_plan)?;
    let (tag_matches, identifier_matches) = match ctx.req.text.as_deref() {
        Some(qtext) => rescue_tag_and_id_matches(ctx.index, &searched, qtext)?,
        None => (Vec::new(), Vec::new()),
    };
    let verdict = compute_verdict(ctx.req, ctx.has_text, total, &filtered, &fetch_meta);
    let match_basis = build_match_basis(ctx.req, ctx.plain_clauses, ctx.protocol_plan, reranked);
    let model_ran =
        (ctx.req.mode != SearchMode::Lexical && fetch_meta.has_any_embedded) || reranked;
    let opts = HydrateOpts {
        sem_hits: &fetch_meta.sem_hits,
        check_model_truncation: ctx.has_text && model_ran,
    };
    let paged_hits = materialize_paged_hits(ctx.index, ctx.scope, filtered, ctx.req, &opts)?;
    let facets = finalize_facets(ctx.req.group_by.as_deref(), facet_counts);
    let effective_min_score = if ctx.has_text {
        format_effective_min_score_filter(&searched, ctx.req, ctx.schemas, ctx.semantic_ctx.tau_cos)
    } else {
        None
    };
    Ok(build_full_query_outcome(
        ctx.library_name,
        ctx.scope,
        ctx.req,
        ctx.sort_spec,
        FullOutcomeParts {
            verdict,
            match_basis,
            searched,
            not_searched,
            total,
            hits: paged_hits,
            tag_matches,
            identifier_matches,
            facets,
            aggregations,
            has_text: ctx.has_text,
            reranked,
            has_unembedded: fetch_meta.has_unembedded,
            has_any_embedded: fetch_meta.has_any_embedded,
            effective_min_score,
        },
    ))
}

fn compute_verdict(
    req: &QueryRequest,
    has_text: bool,
    total: usize,
    filtered: &[CandidateWithEp],
    fetch_meta: &SemanticFetchOutput,
) -> MatchVerdict {
    let top_cos = filtered
        .iter()
        .filter_map(|(c, _)| fetch_meta.sem_hits.get(&c.entry_rowid).map(|h| h.cos_sim))
        .max_by(f64::total_cmp);
    let has_exact_lex_hit = filtered
        .iter()
        .any(|(c, _)| fetch_meta.exact_lex_rowids.contains(&c.entry_rowid));
    classify_query_verdict(&VerdictSignals {
        mode: req.mode,
        has_text,
        total,
        used_relaxed_or: fetch_meta.used_relaxed_or,
        has_unembedded: fetch_meta.has_unembedded,
        top_cos,
        has_exact_lex_hit,
    })
}

fn try_execute_fast_paged_query(
    index: &SqliteIndex,
    library_name: &str,
    (searched, not_searched, scope): (&[String], &[String], &ReadScope),
    req: &QueryRequest,
    sort_spec: &crate::query::sort::SortSpec,
    (plain_clauses, protocol_plan, sql_plan): (
        &[fes2_model::WhereClause],
        &ProtocolWherePlan,
        &SqlFilterPlan,
    ),
) -> Result<Option<QueryOutcome>, FesError> {
    if req.group_by.is_some() || protocol_plan.has_rust_filters() {
        return Ok(None);
    }
    let Some(sql_order) = non_text_sql_order(sort_spec) else {
        return Ok(None);
    };
    let (total, paged_rows) =
        run_filtered_non_text_paged(index, sql_plan, sql_order, req.limit, req.offset)?;
    let aggregations =
        compute_sql_quantity_aggregations(index, searched, total, sql_plan, protocol_plan)?;
    let match_verdict = classify_query_verdict(&VerdictSignals {
        mode: req.mode,
        has_text: false,
        total,
        used_relaxed_or: false,
        has_unembedded: false,
        top_cos: None,
        has_exact_lex_hit: false,
    });
    let match_basis = build_match_basis(req, plain_clauses, protocol_plan, false);
    let empty_sem = HashMap::new();
    let hits = if req.facets_only {
        Vec::new()
    } else {
        materialize_hits_slice(
            index,
            scope,
            paged_rows,
            req,
            &HydrateOpts {
                sem_hits: &empty_sem,
                check_model_truncation: false,
            },
        )?
    };
    let tr = compute_query_transparency(&TransparencyInputs {
        req,
        scope,
        searched,
        has_text: false,
        has_unembedded: false,
        has_any_embedded: false,
        reranked: false,
        effective_min_score: None,
        sort_spec,
        total,
        returned_hits: hits.len(),
        suppress_hits: req.facets_only,
    });
    Ok(Some(QueryOutcome {
        library: library_name.to_owned(),
        match_verdict,
        match_basis,
        searched: searched.to_vec(),
        not_searched: not_searched.to_vec(),
        total,
        hits,
        tag_matches: Vec::new(),
        identifier_matches: Vec::new(),
        facets: BTreeMap::new(),
        aggregations,
        unreadable_kbs: Vec::new(),
        skipped_files: Vec::new(),
        filters_applied: tr.filters_applied,
        filters_dropped: tr.filters_dropped,
        truncated_by: tr.truncated_by,
        body_truncated_by_model: false,
    }))
}

type FilteredAndFacets = (Vec<CandidateWithEp>, BTreeMap<String, usize>);

fn filter_rust_and_tally_facets(
    index: &SqliteIndex,
    searched: &[String],
    req: &QueryRequest,
    protocol_plan: &ProtocolWherePlan,
    schemas: Option<&BTreeMap<&str, &fes2_model::KbSchema>>,
    candidates: Vec<CandidateWithEp>,
) -> Result<FilteredAndFacets, FesError> {
    let has_rust_proto = protocol_plan.has_rust_filters();
    let facet_lookup = match req.group_by.as_deref() {
        Some(field)
            if !matches!(
                field.trim(),
                "kb" | "type" | "entry_type" | "epistemic" | "epistemic_state"
            ) =>
        {
            Some(load_custom_facet_map(index, searched, field, schemas)?)
        }
        _ => None,
    };

    let mut filtered = Vec::with_capacity(candidates.len());
    let mut facet_counts = BTreeMap::new();
    for (cand, ep_opt) in candidates {
        if has_rust_proto && !entry_matches_protocol_plan(index, &cand, protocol_plan)? {
            continue;
        }
        if let Some(group_field) = &req.group_by {
            let state_for_facet = ep_opt.unwrap_or(EpistemicState::Unverified);
            for bucket_val in
                extract_facet_values(&cand, state_for_facet, group_field, facet_lookup.as_ref())
            {
                *facet_counts.entry(bucket_val).or_insert(0) += 1;
            }
        }
        filtered.push((cand, ep_opt));
    }
    Ok((filtered, facet_counts))
}

fn fetch_candidates<B: SearchBackend>(
    backend: &B,
    index: &SqliteIndex,
    (searched_kbs, schemas): (&[String], Option<&BTreeMap<&str, &fes2_model::KbSchema>>),
    req: &QueryRequest,
    sql_plan: &SqlFilterPlan,
    semantic_ctx: &SemanticQueryContext<'_>,
) -> Result<(Vec<CandidateWithEp>, SemanticFetchOutput), FesError> {
    if let Some(qraw) = req.text.as_deref().filter(|s| !s.trim().is_empty()) {
        let out = fetch_candidates_for_text(
            backend,
            index,
            (searched_kbs, qraw, schemas),
            req,
            sql_plan,
            semantic_ctx,
        )?;
        let rows = run_filtered_lexical_batch(index, sql_plan, &out.candidates)?;
        Ok((rows, out))
    } else {
        Ok((
            run_filtered_non_text_all(index, sql_plan)?,
            SemanticFetchOutput {
                candidates: Vec::new(),
                used_relaxed_or: false,
                sem_hits: HashMap::new(),
                has_unembedded: false,
                has_any_embedded: false,
                unembedded_notes: Vec::new(),
                exact_lex_rowids: BTreeSet::new(),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::QueryPlanner;
    use crate::schema::sql::SqliteIndex;
    use crate::sync::KbDiskSource;
    use fes2_model::{render_init_kb_yaml, InitTemplate, KbSchema, MatchVerdict, QueryRequest};
    use fes2_patch::{create_entry_markdown, NewEntrySpec};
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    #[test]
    fn small_kb_exact_and_match_returns_strong_and_relaxed_or_returns_weak() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let kb_yaml = render_init_kb_yaml("tiny", InitTemplate::Notes);
        std::fs::write(root.join("kb.yaml"), &kb_yaml).unwrap();
        let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();
        let empty = BTreeMap::new();
        std::fs::write(
            root.join("alpha.md"),
            create_entry_markdown(&NewEntrySpec {
                id: "alpha",
                title: "Alpha note",
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &empty,
                body: "Contains cobalt catalyst observation.",
            }),
        )
        .unwrap();
        std::fs::write(
            root.join("beta.md"),
            create_entry_markdown(&NewEntrySpec {
                id: "beta",
                title: "Beta note",
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &empty,
                body: "Contains nickel solvent control.",
            }),
        )
        .unwrap();

        let mut idx = SqliteIndex::open_in_memory().unwrap();
        idx.sync_kb(&KbDiskSource {
            kb_name: "tiny",
            root_dir: root,
            schema: &schema,
            schema_raw: &kb_yaml,
        })
        .unwrap();

        let planner = QueryPlanner::default();
        let scope = fes2_model::ReadScope::from_kbs(["tiny"]);
        let and_out = planner
            .execute_query(
                &idx,
                "tiny-lib",
                &scope,
                &QueryRequest {
                    kbs: vec!["tiny".into()],
                    text: Some("cobalt catalyst".into()),
                    limit: 10,
                    ..QueryRequest::default()
                },
            )
            .unwrap();
        assert_eq!(and_out.match_verdict, MatchVerdict::Strong);
        assert_eq!(and_out.total, 1);

        let or_out = planner
            .execute_query(
                &idx,
                "tiny-lib",
                &scope,
                &QueryRequest {
                    kbs: vec!["tiny".into()],
                    text: Some("cobalt unicorn".into()),
                    limit: 10,
                    ..QueryRequest::default()
                },
            )
            .unwrap();
        assert_eq!(or_out.match_verdict, MatchVerdict::Weak);
        assert_eq!(or_out.total, 1);
    }
}
