//! Turns `fes create` and `fes patch` arguments into engine requests: parses `key=value` fields
//! and reads body text from a flag, a file or stdin.

use crate::cli::query_args::{CreateArgs, PatchArgs};
use fes2_model::{CreateRequest, ErrorCode, FesError, PatchOp, PatchRequest, Request};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

pub(crate) fn build_create_request(c: CreateArgs, base_cwd: &Path) -> Result<Request, FesError> {
    if c.body.is_some() && c.body_file.is_some() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "conflicting body inputs: specify either --body or --body-file, not both",
        ));
    }
    let mut fields: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    let mut list_fields_cache: Option<BTreeSet<String>> = None;
    for raw in &c.fields {
        let (k, val) = parse_kv_value(raw)?;
        if let Some(existing) = fields.get_mut(&k) {
            let list_fields = list_fields_cache.get_or_insert_with(|| {
                fes2_engine::declared_list_fields_for_create(
                    base_cwd,
                    c.kb.as_deref(),
                    &c.entry_type,
                )
            });
            if !list_fields.contains(&k) {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "duplicate -f/--field key '{k}'; pass each field once (use JSON array syntax -f '{k}=[\"a\",\"b\"]' for lists)"
                    ),
                ));
            }
            accumulate_list_value(existing, val);
        } else {
            fields.insert(k, val);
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

fn accumulate_list_value(existing: &mut serde_json::Value, new_val: serde_json::Value) {
    let mut items = match std::mem::replace(existing, serde_json::Value::Null) {
        serde_json::Value::Array(arr) => arr,
        other @ (serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_)
        | serde_json::Value::Object(_)) => vec![other],
    };
    match new_val {
        serde_json::Value::Array(more) => items.extend(more),
        other @ (serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_)
        | serde_json::Value::Object(_)) => items.push(other),
    }
    *existing = serde_json::Value::Array(items);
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
            "patch requires at least one operation (--set, --append, --remove, --unset, --replace-section, --append-section, --replace-block, or --replace-body)",
        ));
    }
    Ok(Request::Patch(PatchRequest {
        kb: p.kb,
        id: p.id,
        expect_hash: p.expect_hash,
        expect_body_hash: p.expect_body_hash,
        expect_frontmatter_hash: p.expect_frontmatter_hash,
        reason: p.reason,
        ops,
        dry_run: p.dry_run,
        force: p.force,
        validate_link_targets: false,
    }))
}

fn append_body_patch_ops(p: &PatchArgs, ops: &mut Vec<PatchOp>) -> Result<(), FesError> {
    let replace_body_bare = p.replace_body.as_deref().is_some_and(str::is_empty);
    let replace_body_file = p
        .replace_body
        .as_deref()
        .filter(|path| !path.is_empty())
        .map(Path::new);
    let has_section_or_block =
        p.replace_section.is_some() || p.append_section.is_some() || p.replace_block.is_some();
    if replace_body_bare && has_section_or_block {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "cannot combine bare `--replace-body` with `--replace-section`, `--append-section`, or `--replace-block`",
        ));
    }
    if replace_body_file.is_some()
        && !has_section_or_block
        && (p.content.is_some() || p.content_file.is_some())
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "cannot combine `--replace-body <FILE>` with `--content` / `--content-file`; pass bare `--replace-body --content <TEXT>` instead",
        ));
    }
    let needs_content = has_section_or_block || replace_body_bare;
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
        let text = payload.clone().ok_or_else(|| {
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
    if replace_body_bare {
        let body_text = payload.ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                "--replace-body requires a file path (`--replace-body <PATH|->`), `--content <TEXT>`, or `--content-file <PATH|->`",
            )
        })?;
        ops.push(PatchOp::ReplaceBody { content: body_text });
    } else if let Some(body_path) = replace_body_file {
        if has_section_or_block
            && p.content_file.as_deref() == Some(Path::new("-"))
            && body_path == Path::new("-")
        {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "cannot read stdin '-' for both --replace-body and --content-file",
            ));
        }
        let body_text = read_optional_text_input(None, Some(body_path))?.unwrap_or_default();
        ops.push(PatchOp::ReplaceBody { content: body_text });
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
