use crate::cli_query_args::{CreateArgs, MigrateArgs, PatchArgs, QueryArgs};
use fes2_model::{
    CreateRequest, ErrorCode, FesError, MigrateRequest, PatchOp, PatchRequest, QueryRequest,
    Request, WhereClause,
};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

pub(crate) fn build_query_request(q: QueryArgs) -> Result<Request, FesError> {
    if q.limit == 0 {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "query --limit must be >= 1",
        ));
    }
    let mut where_clauses = Vec::with_capacity(q.where_clauses.len());
    for raw in &q.where_clauses {
        where_clauses.push(WhereClause::parse_expr(raw)?);
    }
    let entry_types: Vec<String> = q
        .entry_types
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let entry_type = (entry_types.len() == 1).then(|| entry_types[0].clone());

    let tags: Vec<String> = q
        .tags
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let tag = (tags.len() == 1).then(|| tags[0].clone());

    let fields: Vec<String> = q
        .fields
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();

    Ok(Request::Query(QueryRequest {
        kbs: q.kbs,
        text: q.text,
        entry_type,
        entry_types,
        tag,
        tags,
        where_clauses,
        epistemic_filter: q.epistemic.map(Into::into),
        group_by: q.group_by,
        sort: q.sort,
        since: q.since,
        until: q.until,
        include_fields: q.include_fields,
        fields,
        limit: q.limit,
        offset: q.offset,
    }))
}

pub(crate) fn build_create_request(c: CreateArgs) -> Result<Request, FesError> {
    let mut fields: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    for raw in &c.fields {
        let (k, val) = parse_kv_value(raw)?;
        match fields.get_mut(&k) {
            Some(serde_json::Value::Array(arr)) => arr.push(val),
            Some(prev) => {
                let first = prev.clone();
                *prev = serde_json::Value::Array(vec![first, val]);
            }
            None => {
                fields.insert(k, val);
            }
        }
    }
    let body = read_text_input(c.body, c.body_file)?;
    Ok(Request::Create(CreateRequest {
        kb: c.kb,
        entry_type: c.entry_type,
        id: c.id,
        title: c.title,
        summary: c.summary,
        tags: c.tags,
        fields,
        body,
        dry_run: c.dry_run,
    }))
}

pub(crate) fn build_patch_request(p: PatchArgs) -> Result<Request, FesError> {
    let mut ops = Vec::new();
    for raw in &p.sets {
        let (field, value) = parse_kv_value(raw)?;
        ops.push(PatchOp::Set { field, value });
    }
    for raw in &p.appends {
        let (field, value) = parse_kv_scalar_item(raw)?;
        ops.push(PatchOp::Append { field, value });
    }
    for raw in &p.removes {
        let (field, value) = parse_kv_scalar_item(raw)?;
        ops.push(PatchOp::Remove { field, value });
    }
    for key in &p.unsets {
        ops.push(PatchOp::Unset {
            field: key.trim().to_owned(),
        });
    }
    append_body_patch_ops(&p, &mut ops)?;
    if ops.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "patch requires at least one operation (--set, --append, --remove, --unset, --replace-section, --append-section, or --replace-block)",
        ));
    }
    Ok(Request::Patch(PatchRequest {
        kb: p.kb,
        id: p.id,
        expect_hash: p.expect_hash,
        reason: p.reason,
        ops,
        dry_run: p.dry_run,
    }))
}

pub(crate) fn build_migrate_request(m: MigrateArgs, base_cwd: &Path) -> Request {
    let resolve = |p: PathBuf| if p.is_absolute() { p } else { base_cwd.join(p) };
    Request::Migrate(MigrateRequest {
        source: resolve(m.source),
        out: m.out.map(resolve),
        in_place: m.in_place,
        force: m.force,
        dry_run: m.dry_run,
        max_entries: m.max_entries,
        kb_name: m.name,
        pin_ids: m.pin_ids,
    })
}

fn append_body_patch_ops(p: &PatchArgs, ops: &mut Vec<PatchOp>) -> Result<(), FesError> {
    let needs_content =
        p.replace_section.is_some() || p.append_section.is_some() || p.replace_block.is_some();
    let payload = if needs_content {
        read_optional_text_input(p.content.as_deref(), p.content_file.as_deref())?
    } else {
        None
    };

    if let Some(h) = &p.replace_section {
        let text = payload.clone().ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                "--replace-section requires --content <TEXT> or --content-file <PATH|->",
            )
        })?;
        ops.push(PatchOp::ReplaceSection {
            heading: h.clone(),
            content: text,
        });
    }
    if let Some(h) = &p.append_section {
        let text = payload.clone().ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                "--append-section requires --content <TEXT> or --content-file <PATH|->",
            )
        })?;
        ops.push(PatchOp::AppendSection {
            heading: h.clone(),
            content: text,
        });
    }
    if let Some(b) = &p.replace_block {
        let text = payload.ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                "--replace-block requires --content <TEXT> or --content-file <PATH|->",
            )
        })?;
        ops.push(PatchOp::ReplaceBlock {
            block_id: b.clone(),
            content: text,
        });
    }
    Ok(())
}

fn read_text_input(inline: Option<String>, file: Option<PathBuf>) -> Result<String, FesError> {
    Ok(read_optional_text_input(inline.as_deref(), file.as_deref())?.unwrap_or_default())
}

fn read_optional_text_input(
    inline: Option<&str>,
    file: Option<&Path>,
) -> Result<Option<String>, FesError> {
    if let Some(text) = inline {
        return Ok(Some(text.to_owned()));
    }
    let Some(path) = file else {
        return Ok(None);
    };
    if path == Path::new("-") {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading stdin payload: {e}"),
            )
        })?;
        return Ok(Some(buf));
    }
    let text = std::fs::read_to_string(path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading payload file '{}': {e}", path.display()),
        )
    })?;
    Ok(Some(text))
}

fn parse_kv_value(raw: &str) -> Result<(String, serde_json::Value), FesError> {
    let Some((k, v_raw)) = raw.split_once('=') else {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid KEY=VALUE argument '{raw}'"),
        ));
    };
    let key = k.trim().to_owned();
    let v = v_raw.trim();
    if (v.starts_with('[') && v.ends_with(']')) || (v.starts_with('{') && v.ends_with('}')) {
        let parsed: serde_json::Value = serde_json::from_str(v).map_err(|e| {
            FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid JSON in '{raw}': {e}"),
            )
        })?;
        return Ok((key, parsed));
    }
    if v == "true" {
        return Ok((key, serde_json::Value::Bool(true)));
    }
    if v == "false" {
        return Ok((key, serde_json::Value::Bool(false)));
    }
    let has_leading_zero = v.len() > 1 && v.starts_with('0') && !v.starts_with("0.");
    if !has_leading_zero {
        if let Ok(int_n) = v.parse::<i64>() {
            return Ok((key, serde_json::Value::Number(int_n.into())));
        }
        if let Ok(flt_n) = v.parse::<f64>() {
            if let Some(num) = serde_json::Number::from_f64(flt_n) {
                return Ok((key, serde_json::Value::Number(num)));
            }
        }
    }
    Ok((key, serde_json::Value::String(v.to_owned())))
}

fn parse_kv_scalar_item(raw: &str) -> Result<(String, serde_json::Value), FesError> {
    let Some((k, v_raw)) = raw.split_once('=') else {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid KEY=VALUE argument '{raw}'"),
        ));
    };
    let v = v_raw.trim();
    if v.starts_with('{') && v.ends_with('}') {
        let parsed: serde_json::Value = serde_json::from_str(v).map_err(|e| {
            FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid JSON in '{raw}': {e}"),
            )
        })?;
        return Ok((k.trim().to_owned(), parsed));
    }
    Ok((k.trim().to_owned(), serde_json::Value::String(v.to_owned())))
}

#[cfg(test)]
mod tests {
    use super::parse_kv_scalar_item;

    #[test]
    fn parse_kv_scalar_item_parses_json_objects_and_keeps_scalars_literal() {
        let (k, v) = parse_kv_scalar_item(r#"checks={"name":"a","ok":true}"#).unwrap();
        assert_eq!(k, "checks");
        assert_eq!(v, serde_json::json!({"name": "a", "ok": true}));

        let (k2, v2) = parse_kv_scalar_item("tags=priority,urgent").unwrap();
        assert_eq!(k2, "tags");
        assert_eq!(v2, serde_json::json!("priority,urgent"));

        assert!(parse_kv_scalar_item("checks={broken}").is_err());
    }
}
