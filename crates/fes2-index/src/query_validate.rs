use crate::query_protocol::{ProtoTable, ProtocolWherePlan};
use crate::query_semantic::SemanticQueryContext;
use crate::query_where::{CompiledWhere, WhereOp};
use crate::schema_sql::SqliteIndex;
use crate::sync_entry::sql_err;
use fes2_model::param_bounds::levenshtein_distance;
use fes2_model::{
    ErrorCode, FesError, FieldItemSpec, FieldSpec, FieldType, KbSchema, QueryRequest, ReadScope,
};
use rusqlite::{params, params_from_iter, types::Value as SqlValue};
use std::collections::{BTreeMap, BTreeSet};

/// Universal frontmatter and built-in entry fields always accepted as `--where` targets.
pub(crate) const UNIVERSAL_WHERE_FIELDS: &[&str] = &[
    "id",
    "title",
    "type",
    "entry_type",
    "summary",
    "tags",
    "aliases",
    "date",
    "updated",
    "updated_at",
    "created",
    "status",
    "importance",
    "epistemic_state",
    "has_meta",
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
    pub compiled_where: &'a [CompiledWhere],
    pub protocol_plan: &'a ProtocolWherePlan,
    pub schemas: Option<&'a BTreeMap<&'a str, &'a KbSchema>>,
}

/// Validates plain `--where` fields, declared numeric operands, and protocol bindings against
/// searched KB schemas and the dynamic field index. Returns partial-scope notes for `filters_dropped`.
pub(crate) fn validate_query_where_targets(
    ctx: &WhereValidationCtx<'_>,
) -> Result<Vec<String>, FesError> {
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
            &mut partial_notes,
        )?;
        validate_numeric_field_operand(ctx.searched, schemas, ctx.req, compiled)?;
    }
    for table in ctx.protocol_plan.used_tables() {
        validate_protocol_bound(ctx.searched, schemas, table, &mut partial_notes)?;
    }
    Ok(partial_notes)
}

/// Ranks near-match candidate names by edit distance (plus substring matches for queries >= 3 chars).
pub(crate) fn rank_close_suggestions(
    input: &str,
    candidates: &[&str],
) -> (Option<String>, Vec<String>) {
    let q = input.trim().to_ascii_lowercase();
    let threshold = (q.chars().count() / 2).clamp(1, 3);
    let mut seen = BTreeSet::new();
    let mut scored: Vec<(usize, String)> = Vec::new();
    for &cand in candidates {
        if !seen.insert(cand) {
            continue;
        }
        let c_low = cand.to_ascii_lowercase();
        let dist = levenshtein_distance(&q, &c_low);
        let is_substr = q.len() >= 3 && (c_low.contains(&q) || q.contains(&c_low));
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

fn validate_plain_field_known(
    index: &SqliteIndex,
    searched: &[String],
    schemas: &BTreeMap<&str, &KbSchema>,
    field: &str,
    partial_notes: &mut Vec<String>,
) -> Result<(), FesError> {
    if UNIVERSAL_WHERE_FIELDS.contains(&field) {
        return Ok(());
    }
    let mut known_kbs = Vec::new();
    let mut missing_kbs = Vec::new();
    for kb in searched {
        let schema_opt = schemas.get(kb.as_str()).copied();
        let known_in_schema = schema_opt.is_some_and(|s| {
            s.is_schemaless || s.types.values().any(|ts| ts.fields.contains_key(field))
        });
        let known_in_kb = known_in_schema || kb_has_dynamic_field(index, kb, field)?;
        if known_in_kb {
            known_kbs.push(kb.as_str());
        } else {
            missing_kbs.push(kb.as_str());
        }
    }
    if known_kbs.is_empty() {
        return Err(unknown_where_field_error(index, searched, schemas, field)?);
    }
    if !missing_kbs.is_empty() {
        let note = format!(
            "where:{field} (absent in KB(s): {})",
            missing_kbs.join(", ")
        );
        if !partial_notes.contains(&note) {
            partial_notes.push(note);
        }
    }
    Ok(())
}

fn unknown_where_field_error(
    index: &SqliteIndex,
    searched: &[String],
    schemas: &BTreeMap<&str, &KbSchema>,
    unknown: &str,
) -> Result<FesError, FesError> {
    let mut pool: BTreeSet<String> = UNIVERSAL_WHERE_FIELDS
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    for kb in searched {
        if let Some(schema) = schemas.get(kb.as_str()) {
            for tspec in schema.types.values() {
                for fname in tspec.fields.keys() {
                    pool.insert(fname.clone());
                }
            }
        }
    }
    for dyn_field in distinct_dynamic_fields(index, searched)? {
        pool.insert(dyn_field);
    }
    let refs: Vec<&str> = pool.iter().map(String::as_str).collect();
    let (best, ranked) = rank_close_suggestions(unknown, &refs);
    let scope_label = format_scope_label(searched);
    let message = match best {
        Some(ref closest) => {
            format!("unknown where field '{unknown}' in {scope_label}; did you mean '{closest}'?")
        }
        None => format!("unknown where field '{unknown}' in {scope_label}"),
    };
    let mut err = FesError::new(ErrorCode::InvalidArgument, message);
    if !ranked.is_empty() {
        err = err.with_did_you_mean(ranked);
    }
    Ok(err.with_suggestion("Inspect declared fields in the KB schema."))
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
                        .and_then(|ts| ts.fields.get(field))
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
                    if let Some(fspec) = tspec.fields.get(field) {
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

fn validate_protocol_bound(
    searched: &[String],
    schemas: &BTreeMap<&str, &KbSchema>,
    table: ProtoTable,
    partial_notes: &mut Vec<String>,
) -> Result<(), FesError> {
    let proto_name = match table {
        ProtoTable::Temporal => "temporal",
        ProtoTable::Location => "locatable",
        ProtoTable::Quantity => "quantifiable",
        ProtoTable::Identifier => "identifiable",
        ProtoTable::HubSpoke => "synthesizing",
        ProtoTable::Alias | ProtoTable::Verification => return Ok(()),
    };
    let mut bound_kbs = Vec::new();
    let mut unbound_kbs = Vec::new();
    for kb in searched {
        let is_bound = schemas
            .get(kb.as_str())
            .is_some_and(|schema| schema_binds_protocol(schema, table));
        if is_bound {
            bound_kbs.push(kb.as_str());
        } else {
            unbound_kbs.push(kb.as_str());
        }
    }
    if bound_kbs.is_empty() {
        let scope_label = format_scope_label(searched);
        let suggestion = if table == ProtoTable::Temporal {
            "Bind `protocols: { temporal: { point: date } }` (or `{ start: ..., end: ... }`) in kb.yaml, or filter with `since`/`until` or `date>=...`.".to_owned()
        } else {
            format!(
                "Declare `protocols: {{ {proto_name}: ... }}` on a type in kb.yaml, or inspect bound protocols in the KB schema."
            )
        };
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("no type in {scope_label} binds the '{proto_name}' protocol"),
        )
        .with_suggestion(suggestion));
    }
    if !unbound_kbs.is_empty() {
        let note = format!(
            "protocol:{proto_name} (not bound in KB(s): {})",
            unbound_kbs.join(", ")
        );
        if !partial_notes.contains(&note) {
            partial_notes.push(note);
        }
    }
    Ok(())
}

fn schema_binds_protocol(schema: &KbSchema, table: ProtoTable) -> bool {
    match table {
        ProtoTable::Temporal => schema
            .types
            .values()
            .any(|ts| ts.binds_protocol_mapping("temporal")),
        ProtoTable::Location => schema
            .types
            .values()
            .any(|ts| ts.binds_protocol_mapping("locatable")),
        ProtoTable::Quantity => schema.types.values().any(|ts| {
            ts.binds_protocol_mapping("quantifiable") || ts.binds_protocol_mapping("financial")
        }),
        ProtoTable::Identifier => schema
            .types
            .values()
            .any(|ts| ts.binds_protocol_mapping("identifiable")),
        ProtoTable::HubSpoke => schema
            .types
            .values()
            .any(|ts| ts.binds_protocol_present("synthesizing")),
        ProtoTable::Alias | ProtoTable::Verification => true,
    }
}

fn kb_has_dynamic_field(index: &SqliteIndex, kb: &str, field: &str) -> Result<bool, FesError> {
    let conn = index.connection();
    let hit: i64 = conn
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

fn format_scope_label(searched: &[String]) -> String {
    if searched.len() == 1 {
        format!("KB '{}'", searched[0])
    } else {
        format!("searched KBs ({})", searched.join(", "))
    }
}
