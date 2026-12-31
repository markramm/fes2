//! `fes query --batch`: run one query per stdin line over a single engine session. A line is
//! plain search text, or a JSON object that overrides fields of the base query.
//!
//! Also holds the multi-id `fes get` runner, which skips ids it cannot resolve and returns the
//! rest.

use crate::cli::args::OutputFormat;
use crate::cli::convert::resolve_actor;
use crate::cli::query_args::QueryArgs;
use crate::cli::query_convert::build_query_request_inner;
use crate::render::sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use crate::render::{render_error, render_outcome_with_view, RenderView};
use fes2_engine::Engine;
use fes2_model::{
    EpistemicState, ErrorCode, FesError, Outcome, Principal, QueryOutcome, QueryRequest, Request,
    SearchMode, WhereClause,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::{BufRead, ErrorKind, Write};
use std::path::Path;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchQueryOverride {
    kbs: Option<Vec<String>>,
    text: Option<String>,
    mode: Option<SearchMode>,
    rerank: Option<bool>,
    min_score: Option<f64>,
    entry_type: Option<String>,
    entry_types: Option<Vec<String>>,
    exclude_types: Option<Vec<String>>,
    tag: Option<String>,
    tags: Option<Vec<String>>,
    exclude_tags: Option<Vec<String>>,
    exclude_kbs: Option<Vec<String>>,
    #[serde(alias = "where")]
    where_clauses: Option<Vec<WhereClause>>,
    #[serde(alias = "epistemic")]
    epistemic_filter: Option<EpistemicState>,
    has_meta: Option<bool>,
    meta_kinds: Option<Vec<String>>,
    group_by: Option<String>,
    sort: Option<String>,
    since: Option<String>,
    until: Option<String>,
    include_fields: Option<bool>,
    with_meta_fields: Option<bool>,
    fields: Option<Vec<String>>,
    facets_only: Option<bool>,
    limit: Option<usize>,
    offset: Option<usize>,
}

#[derive(Debug, Serialize)]
struct BatchQueryItem {
    index: usize,
    query: String,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<QueryOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<FesError>,
}

pub(crate) fn run_query_batch(
    q: QueryArgs,
    cwd: &Path,
    has_explicit_cwd: bool,
    format: OutputFormat,
    view: RenderView,
) -> i32 {
    if q.text.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        let err = FesError::new(
            ErrorCode::InvalidArgument,
            "cannot combine positional query text with --batch; pipe newline-delimited queries via stdin",
        );
        emit_batch_error(&err, format);
        return err.code.exit_category().exit_code();
    }
    let base = match build_query_request_inner(q) {
        Ok(req) => req,
        Err(err) => {
            emit_batch_error(&err, format);
            return err.code.exit_category().exit_code();
        }
    };
    let stdin = std::io::stdin();
    let specs = match parse_batch_stdin_lines(stdin.lock(), &base) {
        Ok(list) => list,
        Err(err) => {
            emit_batch_error(&err, format);
            return err.code.exit_category().exit_code();
        }
    };
    let engine = Engine::new(cwd).with_explicit_cwd(has_explicit_cwd);
    let principal = Principal::local(resolve_actor(None));
    let (items, exit_code) =
        match execute_batch_specs(cwd, has_explicit_cwd, &engine, &principal, specs) {
            Ok(res) => res,
            Err(err) => {
                emit_batch_error(&err, format);
                return err.code.exit_category().exit_code();
            }
        };

    if matches!(format, OutputFormat::Ids) {
        for item in &items {
            if let Some(err) = &item.error {
                eprintln!(
                    "batch query [{}] ({}): {}",
                    item.index + 1,
                    s_in(&item.query),
                    render_error(err, OutputFormat::Text)
                );
            }
        }
    }

    let rendered = render_batch_items(&items, format, view);
    if !rendered.is_empty() || !matches!(format, OutputFormat::Ids | OutputFormat::Jsonl) {
        let _ = write_batch_stdout(&rendered);
    }
    exit_code
}

fn execute_batch_specs(
    cwd: &Path,
    explicit_cwd: bool,
    engine: &Engine,
    principal: &Principal,
    specs: Vec<(String, QueryRequest)>,
) -> Result<(Vec<BatchQueryItem>, i32), FesError> {
    let mut session: Option<fes2_engine::EngineSession> = None;
    let mut items = Vec::with_capacity(specs.len());
    let mut exit_code = 0;
    for (idx, (label, req)) in specs.into_iter().enumerate() {
        let request = Request::Query(req);
        let outcome_res = if let Some(daemon_res) =
            crate::daemon::client::try_execute_via_daemon(cwd, explicit_cwd, principal, &request)
        {
            daemon_res
        } else {
            let sess = match session.as_mut() {
                Some(existing) => existing,
                None => session.insert(engine.open_session()?),
            };
            sess.execute_as(principal, request)
        };
        let res = match outcome_res {
            Ok(Outcome::Query(outcome)) => Ok(*outcome),
            Ok(_) => Err(FesError::new(
                ErrorCode::IndexError,
                "unexpected non-query outcome in query --batch",
            )),
            Err(err) => Err(err),
        };
        match res {
            Ok(outcome) => items.push(BatchQueryItem {
                index: idx,
                query: label,
                ok: true,
                result: Some(outcome),
                error: None,
            }),
            Err(err) => {
                if exit_code == 0 {
                    exit_code = err.code.exit_category().exit_code();
                }
                items.push(BatchQueryItem {
                    index: idx,
                    query: label,
                    ok: false,
                    result: None,
                    error: Some(err),
                });
            }
        }
    }
    Ok((items, exit_code))
}

fn parse_batch_stdin_lines<R: BufRead>(
    reader: R,
    base: &QueryRequest,
) -> Result<Vec<(String, QueryRequest)>, FesError> {
    let mut specs = Vec::new();
    for (line_idx, line_res) in reader.lines().enumerate() {
        let line_no = line_idx + 1;
        let line = line_res.map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("query --batch stdin error: {e}"),
            )
        })?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (label, req) = if trimmed.starts_with('{') {
            let ov: BatchQueryOverride = serde_json::from_str(trimmed).map_err(|e| {
                FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("query --batch line {line_no}: malformed JSON query object: {e}"),
                )
            })?;
            let merged = merge_override(base, ov);
            let lbl = merged
                .text
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| trimmed.to_owned());
            (lbl, merged)
        } else {
            let mut req = base.clone();
            req.text = Some(trimmed.to_owned());
            (trimmed.to_owned(), req)
        };
        fes2_model::param_bounds::validate_request_params(&Request::Query(req.clone())).map_err(
            |err| {
                FesError::new(
                    err.code,
                    format!("query --batch line {line_no}: {}", err.message),
                )
            },
        )?;
        specs.push((label, req));
    }
    if specs.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "query --batch received no queries on stdin (provide one query or JSON object per line)",
        ));
    }
    Ok(specs)
}

fn merge_override(base: &QueryRequest, mut ov: BatchQueryOverride) -> QueryRequest {
    let mut req = base.clone();
    if let Some(kbs) = ov.kbs.take() {
        req.kbs = kbs;
    }
    if let Some(text) = ov.text.take() {
        req.text = Some(text);
    }
    if let Some(mode) = ov.mode.take() {
        req.mode = mode;
    }
    if let Some(rerank) = ov.rerank.take() {
        req.rerank = rerank;
    }
    if let Some(min_score) = ov.min_score.take() {
        req.min_score = Some(min_score);
    }
    if ov.entry_type.is_some() || ov.entry_types.is_some() {
        req.entry_type = ov.entry_type.take();
        req.entry_types = ov.entry_types.take().unwrap_or_default();
    }
    if let Some(exclude_types) = ov.exclude_types.take() {
        req.exclude_types = exclude_types;
    }
    if ov.tag.is_some() || ov.tags.is_some() {
        req.tag = ov.tag.take();
        req.tags = ov.tags.take().unwrap_or_default();
    }
    if let Some(exclude_tags) = ov.exclude_tags.take() {
        req.exclude_tags = exclude_tags;
    }
    if let Some(exclude_kbs) = ov.exclude_kbs.take() {
        req.exclude_kbs = exclude_kbs;
    }
    merge_override_tail(&mut req, ov);
    req
}

fn merge_override_tail(req: &mut QueryRequest, ov: BatchQueryOverride) {
    if let Some(where_clauses) = ov.where_clauses {
        req.where_clauses = where_clauses;
    }
    if let Some(ep) = ov.epistemic_filter {
        req.epistemic_filter = Some(ep);
    }
    match (ov.has_meta, ov.meta_kinds) {
        (Some(false), None) => {
            req.has_meta = false;
            req.meta_kinds.clear();
        }
        (None, Some(meta_kinds)) => {
            req.has_meta = !meta_kinds.is_empty();
            req.meta_kinds = meta_kinds;
        }
        (Some(has_meta), Some(meta_kinds)) => {
            req.has_meta = has_meta;
            req.meta_kinds = meta_kinds;
        }
        (Some(true), None) => {
            req.has_meta = true;
        }
        (None, None) => {}
    }
    if let Some(group_by) = ov.group_by {
        req.group_by = Some(group_by);
    }
    if let Some(sort) = ov.sort {
        req.sort = Some(sort);
    }
    if let Some(since) = ov.since {
        req.since = Some(since);
    }
    if let Some(until) = ov.until {
        req.until = Some(until);
    }
    if let Some(include_fields) = ov.include_fields {
        req.include_fields = include_fields;
    }
    if let Some(with_meta_fields) = ov.with_meta_fields {
        req.with_meta_fields = with_meta_fields;
    }
    if let Some(fields) = ov.fields {
        req.fields = fields;
    }
    if let Some(facets_only) = ov.facets_only {
        req.facets_only = facets_only;
    }
    if let Some(limit) = ov.limit {
        req.limit = limit;
    }
    if let Some(offset) = ov.offset {
        req.offset = offset;
    }
}

fn render_batch_items(items: &[BatchQueryItem], format: OutputFormat, view: RenderView) -> String {
    match format {
        OutputFormat::Json => {
            let env = json!({ "count": items.len(), "results": items });
            serde_json::to_string_pretty(&env).unwrap_or_else(|_| "{}".to_owned())
        }
        OutputFormat::Jsonl => items
            .iter()
            .filter_map(|item| serde_json::to_string(item).ok())
            .collect::<Vec<_>>()
            .join("\n"),
        OutputFormat::Yaml => {
            let env = json!({ "count": items.len(), "results": items });
            fes2_model::yaml::to_string(&env).unwrap_or_else(|_| "---\n".to_owned())
        }
        OutputFormat::Ids => items
            .iter()
            .flat_map(|item| item.result.iter().flat_map(|q| q.hits.iter()))
            .map(|h| s_in(&h.entry_ref))
            .collect::<Vec<_>>()
            .join("\n"),
        OutputFormat::Text | OutputFormat::Agent => render_batch_text(items, view),
        OutputFormat::Markdown => render_batch_markdown(items, view),
    }
}

fn render_batch_text(items: &[BatchQueryItem], view: RenderView) -> String {
    let total = items.len();
    let mut sections = Vec::with_capacity(total);
    for item in items {
        let header = format!(
            "=== [{}/{}] {} ===",
            item.index + 1,
            total,
            s_in(&item.query)
        );
        let body = match (&item.result, &item.error) {
            (Some(q), _) => render_outcome_with_view(
                &Outcome::Query(Box::new(q.clone())),
                OutputFormat::Text,
                view,
            ),
            (_, Some(err)) => render_error(err, OutputFormat::Text),
            (None, None) => String::new(),
        };
        sections.push(format!("{header}\n{}", s_ml(&body)));
    }
    sections.join("\n\n")
}

fn render_batch_markdown(items: &[BatchQueryItem], view: RenderView) -> String {
    let total = items.len();
    let mut sections = vec![format!("# Batch Query Results ({total})")];
    for item in items {
        let header = format!("### [{}/{}] `{}`", item.index + 1, total, s_in(&item.query));
        let body = match (&item.result, &item.error) {
            (Some(q), _) => render_outcome_with_view(
                &Outcome::Query(Box::new(q.clone())),
                OutputFormat::Markdown,
                view,
            ),
            (_, Some(err)) => render_error(err, OutputFormat::Markdown),
            (None, None) => String::new(),
        };
        sections.push(format!("{header}\n\n{}", s_ml(&body)));
    }
    sections.join("\n\n")
}

fn emit_batch_error(err: &FesError, format: OutputFormat) {
    eprintln!("{}", render_error(err, format));
}

fn write_batch_stdout(text: &str) -> bool {
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{text}") {
        Ok(()) => true,
        Err(e) if e.kind() == ErrorKind::BrokenPipe => false,
        Err(_) => false,
    }
}

pub(crate) struct GetManyRunOpts<'a> {
    pub(crate) cwd: &'a Path,
    pub(crate) explicit_cwd: bool,
    pub(crate) format: OutputFormat,
    pub(crate) view: RenderView,
}

/// Whether a failed lookup of one id leaves the other ids of a batch `get` readable: the entry is
/// missing, two entries share the id, or its file could not be read.
pub(crate) fn is_skippable_get_error(err: &FesError) -> bool {
    matches!(
        err.code,
        ErrorCode::NotFound | ErrorCode::Ambiguous | ErrorCode::UnsafeYamlConstruct
    )
}

/// Runs a multi-id `fes get -` / `fes get a b ...` over one session. When one id fails to
/// resolve (see [`is_skippable_get_error`]), the other entries are still returned
/// instead of the whole command failing with no records.
///
/// Resolved entries go to stdout; every skipped item is reported on stderr as one document in the
/// requested format, so `--json` callers can parse both streams.
pub(crate) fn execute_get_many_tolerant(
    reqs: &[fes2_model::GetRequest],
    principal: &Principal,
    opts: GetManyRunOpts<'_>,
    first_err: FesError,
) -> i32 {
    let engine = Engine::new(opts.cwd).with_explicit_cwd(opts.explicit_cwd);
    let mut session = match engine.open_session() {
        Ok(s) => s,
        Err(_) => {
            emit_batch_error(&first_err, opts.format);
            return first_err.code.exit_category().exit_code();
        }
    };
    let mut entries = Vec::with_capacity(reqs.len());
    let mut skipped: Vec<(&str, FesError)> = Vec::new();
    for req in reqs {
        match session.execute_as(principal, Request::Get(req.clone())) {
            Ok(Outcome::Entry(proj)) => entries.push(*proj),
            Ok(_) => {}
            Err(item_err) => skipped.push((&req.id, item_err)),
        }
    }
    if !skipped.is_empty() {
        eprintln!("{}", render_skipped_gets(&skipped, opts.format));
    }
    if entries.is_empty() {
        if skipped.is_empty() || !is_structured(opts.format) {
            emit_batch_error(&first_err, opts.format);
        }
        return first_err.code.exit_category().exit_code();
    }
    let rendered = render_outcome_with_view(&Outcome::Entries(entries), opts.format, opts.view);
    if !rendered.is_empty() || !matches!(opts.format, OutputFormat::Ids | OutputFormat::Jsonl) {
        let _ = write_batch_stdout(&rendered);
    }
    skipped
        .first()
        .map_or(0, |(_, err)| err.code.exit_category().exit_code())
}

fn is_structured(format: OutputFormat) -> bool {
    match format {
        OutputFormat::Json | OutputFormat::Jsonl | OutputFormat::Yaml => true,
        OutputFormat::Text | OutputFormat::Agent | OutputFormat::Ids | OutputFormat::Markdown => {
            false
        }
    }
}

/// Renders skipped batch-get items: the standard `error` envelope (first failure) plus a
/// `skipped` list naming every requested ID in structured formats, or one warning line per item.
fn render_skipped_gets(skipped: &[(&str, FesError)], format: OutputFormat) -> String {
    if !is_structured(format) {
        return skipped
            .iter()
            .map(|(id, err)| format!("warning: skipped '{}': {}", s_in(id), s_in(&err.message)))
            .collect::<Vec<_>>()
            .join("\n");
    }
    let items: Vec<_> = skipped
        .iter()
        .map(|(id, err)| json!({ "id": id, "error": err }))
        .collect();
    let env = json!({ "error": skipped.first().map(|(_, err)| err), "skipped": items });
    let rendered = match format {
        OutputFormat::Yaml => fes2_model::yaml::to_string(&env).ok(),
        OutputFormat::Jsonl => serde_json::to_string(&env).ok(),
        OutputFormat::Json
        | OutputFormat::Text
        | OutputFormat::Agent
        | OutputFormat::Ids
        | OutputFormat::Markdown => serde_json::to_string_pretty(&env).ok(),
    };
    rendered.unwrap_or_else(|| "{}".to_owned())
}
