//! Validates `--where` targets before a query runs. A field must be declared in a searched KB's
//! schema or set by one of its entries, a numeric field needs a numeric operand, and a protocol
//! column needs a KB that binds the protocol.
//!
//! An unknown name is rejected with the closest known names as suggestions.

use crate::query::protocol::{ProtoTable, ProtocolWherePlan};
use crate::query::semantic::SemanticQueryContext;
use crate::query::sort::SortSpec;
use crate::query::validate_protocol::{
    add_protocol_prefix_candidates, parse_protocol_group_by_table_with_schemas,
    sort_spec_protocol_table, validate_protocol_bound,
};
use crate::query::where_clause::{CompiledWhere, WhereOp};
use crate::schema::sql::SqliteIndex;
use crate::sql_read::row_exists;
use crate::sync::entry::sql_err;
use fes2_model::param_bounds::levenshtein_distance;
use fes2_model::{
    ErrorCode, FesError, FieldItemSpec, FieldSpec, FieldType, KbSchema, QueryRequest, ReadScope,
};
use rusqlite::{params, params_from_iter, types::Value as SqlValue};
use std::collections::{BTreeMap, BTreeSet};

/// Universal frontmatter fields and built-in `idx_entry` columns always accepted in `--where`.
pub(crate) const UNIVERSAL_WHERE_FIELDS: &[&str] = &[
    "id",
    "title",
    "type",
    "entry_type",
    "summary",
    "tags",
    "aliases",
    "kb",
    "path",
];

/// Execution context for `QueryPlanner::execute`, bundling optional KB schemas for strict target validation.
pub struct QueryExecCtx<'a> {
    pub index: &'a SqliteIndex,
    pub library_name: &'a str,
    pub scope: &'a ReadScope,
    pub semantic_ctx: &'a SemanticQueryContext<'a>,
    pub schemas: Option<&'a BTreeMap<&'a str, &'a KbSchema>>,
}

pub(crate) struct WhereValidationCtx<'a> {
    pub index: &'a SqliteIndex,
    pub searched: &'a [String],
    pub req: &'a QueryRequest,
    pub sort_spec: &'a SortSpec,
    pub compiled_where: &'a [CompiledWhere],
    pub protocol_plan: &'a ProtocolWherePlan,
    pub schemas: Option<&'a BTreeMap<&'a str, &'a KbSchema>>,
}

#[derive(Clone, Copy)]
enum PlainFieldContext {
    Where,
    Sort,
    GroupBy,
}

impl PlainFieldContext {
    fn label(self) -> &'static str {
        match self {
            Self::Where => "where",
            Self::Sort => "sort",
            Self::GroupBy => "group_by",
        }
    }
}

/// Validates `--where` fields, declared numeric operands, and protocol bindings across `--where`,
/// `--group-by`, and `--sort`. Returns partial-scope notes for `filters_dropped`.
pub(crate) fn validate_query_where_targets(
    ctx: &WhereValidationCtx<'_>,
) -> Result<Vec<String>, FesError> {
    let group_proto = match ctx.req.group_by.as_deref() {
        Some(field) if !field.trim().is_empty() => {
            parse_protocol_group_by_table_with_schemas(field, ctx.searched, ctx.schemas)?
        }
        _ => None,
    };
    let Some(schemas) = ctx.schemas else {
        return Ok(Vec::new());
    };
    let mut partial_notes = Vec::new();
    for compiled in ctx.compiled_where {
        validate_plain_field_known(
            ctx.index,
            ctx.searched,
            schemas,
            &compiled.field,
            PlainFieldContext::Where,
            &mut partial_notes,
        )?;
        validate_numeric_field_operand(ctx.searched, schemas, ctx.req, compiled)?;
    }
    if let SortSpec::ScalarField { field, .. } = ctx.sort_spec {
        validate_plain_field_known(
            ctx.index,
            ctx.searched,
            schemas,
            field,
            PlainFieldContext::Sort,
            &mut partial_notes,
        )?;
    }
    if group_proto.is_none() {
        if let Some(group_field) = ctx
            .req
            .group_by
            .as_deref()
            .map(str::trim)
            .filter(|f| f.contains('.'))
        {
            validate_plain_field_known(
                ctx.index,
                ctx.searched,
                schemas,
                group_field,
                PlainFieldContext::GroupBy,
                &mut partial_notes,
            )?;
        }
    }

    let mut used_protocols = ctx.protocol_plan.used_tables();
    if let Some(gp) = group_proto {
        push_unique_protocol(&mut used_protocols, gp);
    }
    if let Some(sp) = sort_spec_protocol_table(ctx.sort_spec, ctx.req.sort.as_deref()) {
        push_unique_protocol(&mut used_protocols, sp);
    }
    for (table, label) in used_protocols {
        validate_protocol_bound(ctx.searched, schemas, table, label, &mut partial_notes)?;
    }
    Ok(partial_notes)
}

fn push_unique_protocol(
    list: &mut Vec<(ProtoTable, &'static str)>,
    item: (ProtoTable, &'static str),
) {
    if !list.iter().any(|(t, _)| *t == item.0) {
        list.push(item);
    }
}

/// Ranks near-match candidate names by edit distance (plus substring matches for queries >= 3 chars).
pub(crate) fn rank_close_suggestions(
    input: &str,
    candidates: &[&str],
) -> (Option<String>, Vec<String>) {
    let q = input.trim().to_ascii_lowercase();
    let q_chars = q.chars().count();
    let threshold = (q_chars / 2).clamp(1, 3);
    let mut seen = BTreeSet::new();
    let mut scored: Vec<(usize, String)> = Vec::new();
    for &cand in candidates {
        if !seen.insert(cand) {
            continue;
        }
        let c_low = cand.to_ascii_lowercase();
        let dist = levenshtein_distance(&q, &c_low);
        let is_substr = q_chars >= 3 && (c_low.contains(&q) || q.contains(&c_low));
        if dist <= threshold || is_substr {
            scored.push((dist, cand.to_owned()));
        }
    }
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    scored.truncate(5);
    let best = scored.first().map(|(_, s)| s.clone());
    let ranked = scored.into_iter().map(|(_, s)| s).collect();
    (best, ranked)
}

/// Collects all declared forward relation names, recursive `ref`/`ref_list` field paths, and
/// `connective` protocol relation names from `schema`.
pub(crate) fn collect_schema_relations(schema: &KbSchema, out: &mut BTreeSet<String>) {
    for rel in schema.relations.keys() {
        out.insert(rel.clone());
    }
    for (type_name, tspec) in &schema.types {
        collect_ref_paths_from_fields(&tspec.fields, "", out);
        if let Some(rel) = tspec.connective_relation_name(type_name) {
            out.insert(rel);
        }
    }
}

fn collect_ref_paths_from_fields(
    fields: &BTreeMap<String, FieldSpec>,
    prefix: &str,
    out: &mut BTreeSet<String>,
) {
    for (fname, fspec) in fields {
        let path = if prefix.is_empty() {
            fname.clone()
        } else {
            format!("{prefix}.{fname}")
        };
        match fspec.field_type {
            FieldType::Ref | FieldType::RefList => {
                out.insert(path);
            }
            FieldType::Object => collect_ref_paths_from_fields(&fspec.properties, &path, out),
            FieldType::List => {
                if let Some(item) = &fspec.items {
                    collect_ref_paths_from_item(item, &path, out);
                }
            }
            FieldType::Text
            | FieldType::Number
            | FieldType::Boolean
            | FieldType::Date
            | FieldType::Timestamp
            | FieldType::Select
            | FieldType::Sequence
            | FieldType::Any => {}
        }
    }
}

fn collect_ref_paths_from_item(item: &FieldItemSpec, path: &str, out: &mut BTreeSet<String>) {
    match item.item_type {
        FieldType::Ref | FieldType::RefList => {
            out.insert(path.to_owned());
        }
        FieldType::Object => collect_ref_paths_from_fields(&item.properties, path, out),
        FieldType::List => {
            if let Some(inner) = &item.items {
                collect_ref_paths_from_item(inner, path, out);
            }
        }
        FieldType::Text
        | FieldType::Number
        | FieldType::Boolean
        | FieldType::Date
        | FieldType::Timestamp
        | FieldType::Select
        | FieldType::Sequence
        | FieldType::Any => {}
    }
}

const MAX_DECLARED_FIELD_DEPTH: usize = 32;

/// Resolves a top-level or dotted `object.properties` field path against a type's declared fields.
pub(crate) fn resolve_declared_field_spec<'a>(
    fields: &'a BTreeMap<String, FieldSpec>,
    path: &str,
) -> Option<&'a FieldSpec> {
    if !path.contains('.') {
        return fields.get(path);
    }
    let mut parts = path.split('.');
    let first = parts.next()?;
    let mut cur = fields.get(first)?;
    let mut depth = 0usize;
    for seg in parts {
        depth += 1;
        if depth > MAX_DECLARED_FIELD_DEPTH || cur.field_type != FieldType::Object {
            return None;
        }
        cur = cur.properties.get(seg)?;
    }
    Some(cur)
}

fn collect_declared_field_paths(
    fields: &BTreeMap<String, FieldSpec>,
    prefix: &str,
    depth: usize,
    out: &mut BTreeSet<String>,
) {
    if depth > MAX_DECLARED_FIELD_DEPTH {
        return;
    }
    for (fname, fspec) in fields {
        let path = if prefix.is_empty() {
            fname.clone()
        } else {
            format!("{prefix}.{fname}")
        };
        out.insert(path.clone());
        if fspec.field_type == FieldType::Object && !fspec.properties.is_empty() {
            collect_declared_field_paths(&fspec.properties, &path, depth + 1, out);
        }
    }
}

fn validate_plain_field_known(
    index: &SqliteIndex,
    searched: &[String],
    schemas: &BTreeMap<&str, &KbSchema>,
    field: &str,
    ctx: PlainFieldContext,
    partial_notes: &mut Vec<String>,
) -> Result<(), FesError> {
    let trimmed = field.trim();
    if UNIVERSAL_WHERE_FIELDS.contains(&trimmed) {
        return Ok(());
    }
    let mut known_kbs = Vec::new();
    let mut missing_kbs = Vec::new();
    for kb in searched {
        let known_in_schema = schemas.get(kb.as_str()).is_some_and(|s| {
            s.types
                .values()
                .any(|ts| resolve_declared_field_spec(&ts.fields, trimmed).is_some())
        });
        let known_in_kb = known_in_schema || kb_has_dynamic_field(index, kb, trimmed)?;
        if known_in_kb {
            known_kbs.push(kb.as_str());
        } else {
            missing_kbs.push(kb.as_str());
        }
    }
    if known_kbs.is_empty() {
        let mut all_empty_schemaless = !searched.is_empty();
        for kb in searched {
            all_empty_schemaless =
                all_empty_schemaless && is_empty_schemaless_kb(index, schemas, kb)?;
        }
        if all_empty_schemaless {
            return Ok(());
        }
        return Err(unknown_plain_field_error(
            index, searched, schemas, trimmed, ctx,
        )?);
    }
    if !missing_kbs.is_empty() {
        let note = format!(
            "{}:{trimmed} (absent in KB(s): {})",
            ctx.label(),
            missing_kbs.join(", ")
        );
        if !partial_notes.contains(&note) {
            partial_notes.push(note);
        }
    }
    Ok(())
}

fn unknown_plain_field_error(
    index: &SqliteIndex,
    searched: &[String],
    schemas: &BTreeMap<&str, &KbSchema>,
    unknown: &str,
    ctx: PlainFieldContext,
) -> Result<FesError, FesError> {
    let mut pool: BTreeSet<String> = UNIVERSAL_WHERE_FIELDS
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    for kb in searched {
        if let Some(schema) = schemas.get(kb.as_str()) {
            for tspec in schema.types.values() {
                collect_declared_field_paths(&tspec.fields, "", 0, &mut pool);
            }
        }
    }
    for dyn_field in distinct_dynamic_fields(index, searched)? {
        pool.insert(dyn_field);
    }
    if let Some((_, rest)) = unknown.split_once('.') {
        add_protocol_prefix_candidates(searched, schemas, rest, &mut pool);
    }
    let refs: Vec<&str> = pool.iter().map(String::as_str).collect();
    let (best, ranked) = rank_close_suggestions(unknown, &refs);
    let scope_label = format_scope_label(searched);
    let kind_label = ctx.label();
    let message = match best {
        Some(ref closest) => {
            format!(
                "unknown {kind_label} field '{unknown}' in {scope_label}; did you mean '{closest}'?"
            )
        }
        None => format!("unknown {kind_label} field '{unknown}' in {scope_label}"),
    };
    let mut err = FesError::new(ErrorCode::InvalidArgument, message);
    if !ranked.is_empty() {
        err = err.with_did_you_mean(ranked);
    }
    let suggestion = match unknown.to_ascii_lowercase().as_str() {
        "epistemic_state" | "epistemic" => {
            "Use the top-level epistemic filter (`--epistemic <state>` / `epistemic` parameter) instead of a `where` field."
        }
        "has_meta" => {
            "Use the top-level `has_meta` filter (`--has-meta` / `has_meta: true`) instead of a `where` field."
        }
        _ => "Inspect declared fields in the KB schema.",
    };
    Ok(err.with_suggestion(suggestion))
}

fn validate_numeric_field_operand(
    searched: &[String],
    schemas: &BTreeMap<&str, &KbSchema>,
    req: &QueryRequest,
    compiled: &CompiledWhere,
) -> Result<(), FesError> {
    if !is_strictly_declared_numeric(searched, schemas, req, &compiled.field) {
        return Ok(());
    }
    match &compiled.op {
        WhereOp::Eq(v)
        | WhereOp::Ne(v)
        | WhereOp::Gt(v)
        | WhereOp::Gte(v)
        | WhereOp::Lt(v)
        | WhereOp::Lte(v) => {
            if v.num.is_none() {
                return Err(non_numeric_operand_error(&compiled.field, &v.text));
            }
        }
        WhereOp::In(items) => {
            for v in items {
                if v.num.is_none() {
                    return Err(non_numeric_operand_error(&compiled.field, &v.text));
                }
            }
        }
    }
    Ok(())
}

fn is_strictly_declared_numeric(
    searched: &[String],
    schemas: &BTreeMap<&str, &KbSchema>,
    req: &QueryRequest,
    field: &str,
) -> bool {
    let mut requested_types: Vec<&str> = Vec::new();
    if let Some(t) = req
        .entry_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        requested_types.push(t);
    }
    for t in &req.entry_types {
        let trimmed = t.trim();
        if !trimmed.is_empty() && !requested_types.contains(&trimmed) {
            requested_types.push(trimmed);
        }
    }

    let (mut has_num, mut has_non_num) = (false, false);
    if !requested_types.is_empty() {
        for kb in searched {
            if let Some(schema) = schemas.get(kb.as_str()) {
                for req_ty in &requested_types {
                    if let Some(fspec) = schema
                        .get_type_spec(req_ty)
                        .and_then(|ts| resolve_declared_field_spec(&ts.fields, field))
                    {
                        tally_field_type_numeric(fspec.field_type, &mut has_num, &mut has_non_num);
                    }
                }
            }
        }
    }
    if !has_num && !has_non_num {
        for kb in searched {
            if let Some(schema) = schemas.get(kb.as_str()) {
                for tspec in schema.types.values() {
                    if let Some(fspec) = resolve_declared_field_spec(&tspec.fields, field) {
                        tally_field_type_numeric(fspec.field_type, &mut has_num, &mut has_non_num);
                    }
                }
            }
        }
    }
    has_num && !has_non_num
}

fn tally_field_type_numeric(ft: FieldType, has_num: &mut bool, has_non_num: &mut bool) {
    match ft {
        FieldType::Number => *has_num = true,
        FieldType::Text
        | FieldType::Boolean
        | FieldType::Date
        | FieldType::Timestamp
        | FieldType::Select
        | FieldType::Sequence
        | FieldType::List
        | FieldType::Object
        | FieldType::Ref
        | FieldType::RefList
        | FieldType::Any => *has_non_num = true,
    }
}

fn non_numeric_operand_error(field: &str, raw_val: &str) -> FesError {
    FesError::new(
        ErrorCode::InvalidArgument,
        format!("invalid value '{raw_val}' for numeric field '{field}': expected a number"),
    )
}

fn is_empty_schemaless_kb(
    index: &SqliteIndex,
    schemas: &BTreeMap<&str, &KbSchema>,
    kb: &str,
) -> Result<bool, FesError> {
    let has_entry = "SELECT 1 FROM idx_entry WHERE kb = ?1 LIMIT 1";
    Ok(schemas.get(kb).is_some_and(|s| s.is_schemaless)
        && !row_exists(index.connection(), has_entry, params![kb])?)
}

/// True when a searched KB declares `field` or has an entry that sets it.
pub(crate) fn is_known_plain_field(
    index: &SqliteIndex,
    searched: &[String],
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
    field: &str,
) -> Result<bool, FesError> {
    for kb in searched {
        let declared = schemas.and_then(|s| s.get(kb.as_str())).is_some_and(|s| {
            s.types
                .values()
                .any(|ts| resolve_declared_field_spec(&ts.fields, field).is_some())
        });
        if declared || kb_has_dynamic_field(index, kb, field)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn kb_has_dynamic_field(index: &SqliteIndex, kb: &str, field: &str) -> Result<bool, FesError> {
    let hit: i64 = index
        .connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM idx_field_scalar WHERE kb = ?1 AND field = ?2)
             OR EXISTS(SELECT 1 FROM idx_field_list WHERE kb = ?1 AND field = ?2)",
            params![kb, field],
            |r| r.get(0),
        )
        .map_err(sql_err)?;
    Ok(hit != 0)
}

fn distinct_dynamic_fields(
    index: &SqliteIndex,
    searched: &[String],
) -> Result<BTreeSet<String>, FesError> {
    if searched.is_empty() {
        return Ok(BTreeSet::new());
    }
    let ph = vec!["?"; searched.len()].join(", ");
    let sql = format!(
        "SELECT DISTINCT field FROM idx_field_scalar WHERE kb IN ({ph})
         UNION
         SELECT DISTINCT field FROM idx_field_list WHERE kb IN ({ph})"
    );
    let mut args: Vec<SqlValue> = Vec::with_capacity(searched.len() * 2);
    for kb in searched {
        args.push(SqlValue::Text(kb.clone()));
    }
    for kb in searched {
        args.push(SqlValue::Text(kb.clone()));
    }
    let mut stmt = index.connection().prepare(&sql).map_err(sql_err)?;
    let rows = stmt
        .query_map(params_from_iter(args), |r| r.get::<_, String>(0))
        .map_err(sql_err)?;
    let mut out = BTreeSet::new();
    for row in rows {
        out.insert(row.map_err(sql_err)?);
    }
    Ok(out)
}

pub(crate) fn format_scope_label(searched: &[String]) -> String {
    if searched.len() == 1 {
        format!("KB '{}'", searched[0])
    } else {
        format!("searched KBs ({})", searched.join(", "))
    }
}
