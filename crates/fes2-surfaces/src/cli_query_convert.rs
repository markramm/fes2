use crate::cli_query_args::{
    CreateArgs, LinkArgs, MigrateArgs, PatchArgs, QueryArgs, TagsArgs, TimelineArgs,
};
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

pub(crate) fn build_tags_request(t: TagsArgs) -> Result<Request, FesError> {
    let mut where_clauses = Vec::with_capacity(t.where_clauses.len());
    for raw in &t.where_clauses {
        where_clauses.push(WhereClause::parse_expr(raw)?);
    }
    let entry_types = clean_non_empty(t.entry_types);
    let entry_type = (entry_types.len() == 1).then(|| entry_types[0].clone());
    Ok(Request::Query(QueryRequest {
        kbs: t.kbs,
        text: None,
        entry_type,
        entry_types,
        tag: None,
        tags: Vec::new(),
        where_clauses,
        epistemic_filter: None,
        group_by: Some("tags".to_owned()),
        sort: None,
        since: t.since,
        until: t.until,
        include_fields: false,
        fields: Vec::new(),
        limit: 1,
        offset: 0,
    }))
}

pub(crate) fn build_timeline_request(t: TimelineArgs) -> Result<Request, FesError> {
    if t.limit == 0 {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "timeline --limit must be >= 1",
        ));
    }
    let mut where_clauses = Vec::with_capacity(t.where_clauses.len());
    for raw in &t.where_clauses {
        where_clauses.push(WhereClause::parse_expr(raw)?);
    }
    let (range_since, range_until) = match t.range.as_deref() {
        Some(raw) => parse_timeline_range(raw)?,
        None => (None, None),
    };
    let mut since = t.since.or(range_since);
    let until = t.until.or(range_until);
    if since.is_none() && until.is_none() {
        since = Some("0000-01-01".to_owned());
    }

    let entry_types = clean_non_empty(t.entry_types);
    let entry_type = (entry_types.len() == 1).then(|| entry_types[0].clone());
    let tags = clean_non_empty(t.tags);
    let tag = (tags.len() == 1).then(|| tags[0].clone());
    let mut fields = clean_non_empty(t.fields);
    if fields.is_empty() && !t.include_fields {
        fields.push("date".to_owned());
    }

    Ok(Request::Query(QueryRequest {
        kbs: t.kbs,
        text: None,
        entry_type,
        entry_types,
        tag,
        tags,
        where_clauses,
        epistemic_filter: None,
        group_by: None,
        sort: Some(t.sort.unwrap_or_else(|| "date:asc".to_owned())),
        since,
        until,
        include_fields: t.include_fields,
        fields,
        limit: t.limit,
        offset: t.offset,
    }))
}

pub(crate) fn build_link_request(l: LinkArgs) -> Result<Request, FesError> {
    let field = l.rel.trim().to_owned();
    let target = l.dst.trim().to_owned();
    if field.is_empty() || target.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "link requires non-empty <REL> and <DST>",
        ));
    }
    Ok(Request::Patch(PatchRequest {
        kb: l.kb,
        id: l.src,
        expect_hash: l.expect_hash,
        reason: None,
        ops: vec![PatchOp::Append {
            field,
            value: serde_json::Value::String(target),
        }],
        dry_run: l.dry_run,
    }))
}

fn clean_non_empty(items: Vec<String>) -> Vec<String> {
    items
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_timeline_range(raw: &str) -> Result<(Option<String>, Option<String>), FesError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "timeline range must not be empty",
        ));
    }
    if let Some((a, b)) = trimmed.split_once("..") {
        let a_t = a.trim();
        let b_t = b.trim();
        if a_t.is_empty() && b_t.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid timeline range '{raw}'"),
            ));
        }
        let since = (!a_t.is_empty()).then(|| expand_timeline_bound(a_t, false));
        let until = (!b_t.is_empty()).then(|| expand_timeline_bound(b_t, true));
        return Ok((since, until));
    }
    Ok((
        Some(expand_timeline_bound(trimmed, false)),
        Some(expand_timeline_bound(trimmed, true)),
    ))
}

fn expand_timeline_bound(raw: &str, is_upper: bool) -> String {
    if raw.len() == 4 && raw.bytes().all(|b| b.is_ascii_digit()) {
        return if is_upper {
            format!("{raw}-12-31")
        } else {
            format!("{raw}-01-01")
        };
    }
    if raw.len() == 7 {
        if let Some((y_s, m_s)) = raw.split_once('-') {
            if let (Ok(year), Ok(month)) = (y_s.parse::<i32>(), m_s.parse::<u32>()) {
                if (1..=12).contains(&month) {
                    if !is_upper {
                        return format!("{raw}-01");
                    }
                    let last_day = days_in_month(year, month);
                    return format!("{raw}-{last_day:02}");
                }
            }
        }
    }
    raw.to_owned()
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if is_leap {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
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
