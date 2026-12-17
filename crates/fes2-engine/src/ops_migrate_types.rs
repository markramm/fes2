use crate::ops_migrate_logs::{make_meta_record, NewMetaSpec};
use crate::ops_migrate_transform::{value_as_trimmed_string, TransformedEntry};
use crate::ops_migrate_yaml::{
    has_v1_empty_placeholder, serialize_entry_bytes, split_frontmatter_bytes,
};
use fes2_model::glob::{is_dir_ignored_by_globs, is_ignored_by_globs, validate_ignore_globs};
use fes2_model::{
    ErrorCode, FesError, FieldType, KbSchema, MetaAnchorTarget, MetaKind, MigrateRequest, PatchOp,
};
use fes2_patch::{apply_patch_ops, compute_target_hash, parse_entry, parse_entry_lenient};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub(crate) struct KbMigrateConfig {
    pub(crate) ignore_globs: Vec<String>,
    pub(crate) schema_types: BTreeSet<String>,
    pub(crate) is_valid_v2: bool,
    pub(crate) raw_yaml: Option<String>,
}

pub(crate) struct TypeNormalizer {
    pub(crate) normalize_types: bool,
    pub(crate) type_map: BTreeMap<String, String>,
}

impl TypeNormalizer {
    pub(crate) fn from_request(req: &MigrateRequest) -> Result<Self, FesError> {
        let type_map = match &req.type_map {
            Some(path) => load_type_map_file(path)?,
            None => BTreeMap::new(),
        };
        Ok(Self {
            normalize_types: req.normalize_types,
            type_map,
        })
    }

    pub(crate) fn is_active(&self) -> bool {
        self.normalize_types || !self.type_map.is_empty()
    }

    pub(crate) fn resolve(
        &self,
        raw_type: &str,
        schema_types: &BTreeSet<String>,
    ) -> Result<String, FesError> {
        let trimmed = raw_type.trim();
        if let Some(mapped) = self.type_map.get(trimmed) {
            return Ok(mapped.clone());
        }
        if !self.normalize_types {
            return Ok(trimmed.to_owned());
        }
        if schema_types.contains(trimmed) {
            return Ok(trimmed.to_owned());
        }
        let Some(kebab) = normalize_type_kebab(trimmed) else {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!("cannot normalize empty or punctuation-only type '{raw_type}'"),
            ));
        };
        let matching: Vec<&String> = schema_types
            .iter()
            .filter(|st| normalize_type_kebab(st).as_deref() == Some(kebab.as_str()))
            .collect();
        if matching.len() == 1 {
            return Ok(matching[0].clone());
        }
        Ok(kebab)
    }
}

pub(crate) fn load_kb_migrate_config(kb_dir: &Path) -> Result<KbMigrateConfig, FesError> {
    let kb_yaml_path = kb_dir.join("kb.yaml");
    if !kb_yaml_path.exists() {
        return Ok(KbMigrateConfig {
            ignore_globs: Vec::new(),
            schema_types: BTreeSet::new(),
            is_valid_v2: false,
            raw_yaml: None,
        });
    }
    let raw = std::fs::read_to_string(&kb_yaml_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", kb_yaml_path.display()),
        )
    })?;
    match KbSchema::parse_yaml(&raw) {
        Ok(schema) => Ok(KbMigrateConfig {
            ignore_globs: schema.ignore_globs,
            schema_types: if schema.version >= 2 {
                schema.types.keys().cloned().collect()
            } else {
                BTreeSet::new()
            },
            is_valid_v2: schema.version >= 2,
            raw_yaml: Some(raw),
        }),
        Err(v2_err) => parse_v1_kb_migrate_config(&raw, v2_err),
    }
}

fn parse_v1_kb_migrate_config(raw: &str, v2_err: FesError) -> Result<KbMigrateConfig, FesError> {
    let root: serde_yaml::Value = serde_yaml::from_str(raw).map_err(|_| v2_err.clone())?;
    let Some(map) = root.as_mapping() else {
        return Err(v2_err);
    };
    let version_key = serde_yaml::Value::String("version".to_owned());
    if map.get(&version_key).and_then(serde_yaml::Value::as_u64) == Some(2) {
        return Err(v2_err);
    }

    let ignore_key = serde_yaml::Value::String("ignore_globs".to_owned());
    let ignore_globs = match map.get(&ignore_key) {
        None | Some(serde_yaml::Value::Null) => Vec::new(),
        Some(val) => {
            let globs: Vec<String> = serde_yaml::from_value(val.clone()).map_err(|e| {
                FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!("invalid 'ignore_globs' in kb.yaml: {e}"),
                )
            })?;
            validate_ignore_globs(&globs)?;
            globs
        }
    };

    Ok(KbMigrateConfig {
        ignore_globs,
        schema_types: BTreeSet::new(),
        is_valid_v2: false,
        raw_yaml: Some(raw.to_owned()),
    })
}

fn load_type_map_file(path: &Path) -> Result<BTreeMap<String, String>, FesError> {
    if !path.exists() {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("type-map file '{}' does not exist", path.display()),
        ));
    }
    if !path.is_file() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("type-map path '{}' is not a file", path.display()),
        ));
    }
    let raw = std::fs::read_to_string(path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading type-map '{}': {e}", path.display()),
        )
    })?;
    let val: serde_yaml::Value = serde_yaml::from_str(&raw).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("invalid YAML/JSON in type-map '{}': {e}", path.display()),
        )
    })?;
    let Some(root_map) = val.as_mapping() else {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!(
                "type-map '{}' must be a key-to-string mapping",
                path.display()
            ),
        ));
    };
    let effective_map = unwrap_optional_type_map_wrapper(root_map);
    let mut out = BTreeMap::new();
    for (k, v) in effective_map {
        let Some(k_str) = k.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "type-map '{}' contains an empty or non-string key",
                    path.display()
                ),
            ));
        };
        let Some(v_str) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "type-map '{}' entry for '{k_str}' must map to a non-empty string",
                    path.display()
                ),
            ));
        };
        out.insert(k_str.to_owned(), v_str.to_owned());
    }
    Ok(out)
}

fn unwrap_optional_type_map_wrapper(root: &serde_yaml::Mapping) -> &serde_yaml::Mapping {
    if root.len() == 1 {
        let wrapper_key = serde_yaml::Value::String("type_map".to_owned());
        if let Some(serde_yaml::Value::Mapping(inner)) = root.get(&wrapper_key) {
            return inner;
        }
    }
    root
}

pub(crate) fn normalize_type_kebab(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    (!out.is_empty()).then_some(out)
}

pub(crate) fn patch_type_byte_preserving(
    raw_str: &str,
    target_type: &str,
) -> Result<(String, bool), FesError> {
    let patched = apply_patch_ops(
        raw_str,
        &[PatchOp::Set {
            field: "type".to_owned(),
            value: Value::String(target_type.to_owned()),
        }],
    )?;
    Ok((patched.content, patched.changed))
}

pub(crate) fn apply_preserve_v2_type(
    raw: &[u8],
    etype: &str,
    type_normalized: bool,
    fm_map: &mut BTreeMap<String, Value>,
) -> Result<(Vec<u8>, usize, bool), FesError> {
    let raw_str = std::str::from_utf8(raw).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("non-UTF-8 entry bytes: {e}"),
        )
    })?;
    let (cleaned_bytes, changed_type) = if type_normalized {
        let (patched, ch) = patch_type_byte_preserving(raw_str, etype)?;
        fm_map.insert("type".to_owned(), Value::String(etype.to_owned()));
        (patched.into_bytes(), ch)
    } else {
        (raw.to_vec(), false)
    };
    let (_, _, _, fm_bytes_after) =
        crate::ops_migrate_yaml::split_frontmatter_bytes(&cleaned_bytes);
    Ok((cleaned_bytes, fm_bytes_after, changed_type))
}

pub(crate) fn can_preserve_v2_frontmatter(
    raw: &[u8],
    fm_map: &BTreeMap<String, Value>,
    resolved_type: &str,
    strip_keys: &[&str],
    is_valid_v2: bool,
) -> bool {
    let Ok(raw_str) = std::str::from_utf8(raw) else {
        return false;
    };
    if parse_entry(raw_str).is_err() {
        return false;
    }
    for req in ["id", "title", "type"] {
        let ok = fm_map
            .get(req)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !ok {
            return false;
        }
    }
    if fm_map
        .iter()
        .any(|(k, v)| v.is_null() || strip_keys.contains(&k.as_str()))
    {
        return false;
    }
    if !is_valid_v2 && fm_map.values().any(has_v1_empty_placeholder) {
        return false;
    }
    if let Some(tags) = fm_map.get("tags") {
        let valid_tags = tags.as_array().is_some_and(|arr| {
            arr.iter()
                .all(|item| item.as_str().is_some_and(|s| !s.trim().is_empty()))
        });
        if !valid_tags {
            return false;
        }
    }
    if fm_map.get("summary").is_some_and(|v| !v.is_string()) {
        return false;
    }
    if resolved_type == "task" && !is_valid_v2 {
        let valid_status = fm_map
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| s == s.trim() && !s.is_empty());
        let valid_prio = fm_map
            .get("priority")
            .and_then(Value::as_str)
            .is_some_and(|p| matches!(p, "critical" | "high" | "medium" | "low"));
        let valid_rank = fm_map.get("rank").is_none_or(|v| v.as_i64().is_some());
        if !valid_status || !valid_prio || !valid_rank {
            return false;
        }
    }
    true
}

enum CoerceAction {
    Keep,
    Unset,
    Set(Value, Option<Value>),
}

fn coerce_value_for_field_type(ftype: FieldType, val: &Value) -> CoerceAction {
    match ftype {
        FieldType::List => match val {
            Value::String(s) if s.trim().is_empty() => CoerceAction::Unset,
            Value::String(s) => {
                CoerceAction::Set(Value::Array(vec![Value::String(s.clone())]), None)
            }
            Value::Number(n) => {
                CoerceAction::Set(Value::Array(vec![Value::String(n.to_string())]), None)
            }
            Value::Bool(b) => {
                CoerceAction::Set(Value::Array(vec![Value::String(b.to_string())]), None)
            }
            Value::Object(_) => CoerceAction::Set(Value::Array(Vec::new()), Some(val.clone())),
            Value::Array(_) | Value::Null => CoerceAction::Keep,
        },
        FieldType::RefList => match val {
            Value::String(s) if s.trim().is_empty() => CoerceAction::Unset,
            Value::String(s) => {
                CoerceAction::Set(Value::Array(vec![Value::String(s.clone())]), None)
            }
            Value::Number(n) => {
                CoerceAction::Set(Value::Array(vec![Value::String(n.to_string())]), None)
            }
            Value::Bool(b) => {
                CoerceAction::Set(Value::Array(vec![Value::String(b.to_string())]), None)
            }
            Value::Array(arr)
                if arr.iter().any(|item| {
                    !item.is_string() || item.as_str().is_some_and(|s| s.trim().is_empty())
                }) =>
            {
                let mut coerced = Vec::with_capacity(arr.len());
                let mut displaced = Vec::new();
                for item in arr {
                    if let Some(s) = value_as_trimmed_string(item) {
                        if !s.is_empty() {
                            coerced.push(Value::String(s));
                        }
                    } else if !item.is_null() {
                        displaced.push(item.clone());
                    }
                }
                if coerced.is_empty() && displaced.is_empty() {
                    CoerceAction::Unset
                } else {
                    let snap = (!displaced.is_empty()).then_some(Value::Array(displaced));
                    CoerceAction::Set(Value::Array(coerced), snap)
                }
            }
            Value::Object(_) => CoerceAction::Set(Value::Array(Vec::new()), Some(val.clone())),
            Value::Array(_) | Value::Null => CoerceAction::Keep,
        },
        FieldType::Object => match val {
            Value::Object(_) => CoerceAction::Keep,
            Value::Null => CoerceAction::Unset,
            Value::String(s) if s.trim().is_empty() => CoerceAction::Unset,
            Value::Array(arr) if arr.is_empty() => CoerceAction::Unset,
            Value::Array(_) => {
                let mut map = serde_json::Map::new();
                map.insert("items".to_owned(), val.clone());
                CoerceAction::Set(Value::Object(map), Some(val.clone()))
            }
            Value::String(_) | Value::Number(_) | Value::Bool(_) => {
                let mut map = serde_json::Map::new();
                map.insert("value".to_owned(), val.clone());
                CoerceAction::Set(Value::Object(map), Some(val.clone()))
            }
        },
        FieldType::Text | FieldType::Date | FieldType::Timestamp | FieldType::Ref => match val {
            Value::String(s) if s.trim().is_empty() => CoerceAction::Unset,
            Value::Number(n) => CoerceAction::Set(Value::String(n.to_string()), None),
            Value::Bool(b) => CoerceAction::Set(Value::String(b.to_string()), None),
            Value::Array(_) => serde_json::to_string(val).map_or(CoerceAction::Keep, |s| {
                CoerceAction::Set(Value::String(s), None)
            }),
            Value::Object(_) | Value::String(_) | Value::Null => CoerceAction::Keep,
        },
        FieldType::Select | FieldType::Sequence | FieldType::Number | FieldType::Boolean => {
            CoerceAction::Keep
        }
    }
}

pub(crate) fn coerce_mixed_scalars_for_schema(
    entries: &mut [(std::path::PathBuf, TransformedEntry)],
    field_types: &BTreeMap<(String, String), FieldType>,
) -> Result<isize, FesError> {
    let mut fm_bytes_delta: isize = 0;
    for (_, entry) in entries.iter_mut() {
        let mut coerced_ops = Vec::new();
        let mut unset_keys = Vec::new();
        let mut displaced_map = serde_json::Map::new();
        for (fname, val) in entry.clean_fields.iter_mut() {
            let Some(&ftype) = field_types.get(&(entry.entry_type.clone(), fname.clone())) else {
                continue;
            };
            match coerce_value_for_field_type(ftype, val) {
                CoerceAction::Keep => {}
                CoerceAction::Unset => {
                    unset_keys.push(fname.clone());
                    coerced_ops.push(PatchOp::Unset {
                        field: fname.clone(),
                    });
                }
                CoerceAction::Set(new_val, displaced) => {
                    if let Some(disp) = displaced {
                        displaced_map.insert(fname.clone(), disp);
                    }
                    *val = new_val.clone();
                    coerced_ops.push(PatchOp::Set {
                        field: fname.clone(),
                        value: new_val,
                    });
                }
            }
        }
        for key in unset_keys {
            entry.clean_fields.remove(&key);
        }
        if !displaced_map.is_empty() {
            let mut data = BTreeMap::new();
            data.insert(
                "source_key".to_owned(),
                Value::String("v1_snapshot".to_owned()),
            );
            data.insert("v1_coerced_fields".to_owned(), Value::Object(displaced_map));
            entry.meta_records.push(make_meta_record(NewMetaSpec {
                kind: MetaKind::Comment,
                target: "entry",
                quote: None,
                value_hash: None,
                source_ref: None,
                verdict: None,
                data,
                note: "Archived non-scalar items displaced during schema coercion".to_owned(),
                ts: None,
            }));
        }
        if coerced_ops.is_empty() {
            continue;
        }
        let prev_after = entry.fm_bytes_after;
        let (new_bytes, new_after) = if let Ok(cur_str) = std::str::from_utf8(&entry.cleaned_bytes)
        {
            if let Ok(patched) = apply_patch_ops(cur_str, &coerced_ops) {
                let b = patched.content.into_bytes();
                let after = split_frontmatter_bytes(&b).3;
                (b, after)
            } else {
                let (_, sep, body_bytes, _) = split_frontmatter_bytes(&entry.cleaned_bytes);
                serialize_entry_bytes(&entry.clean_fields, sep, body_bytes)?
            }
        } else {
            let (_, sep, body_bytes, _) = split_frontmatter_bytes(&entry.cleaned_bytes);
            serialize_entry_bytes(&entry.clean_fields, sep, body_bytes)?
        };
        fm_bytes_delta += new_after as isize - prev_after as isize;
        entry.cleaned_bytes = new_bytes;
        entry.fm_bytes_after = new_after;

        if entry
            .meta_records
            .iter()
            .any(|r| r.kind == MetaKind::Verification)
        {
            let lossy = String::from_utf8_lossy(&entry.cleaned_bytes);
            let parsed = parse_entry_lenient(&lossy, &entry.id)?;
            for rec in entry
                .meta_records
                .iter_mut()
                .filter(|r| r.kind == MetaKind::Verification)
            {
                if let Ok(target) = MetaAnchorTarget::parse(&rec.target) {
                    if let Ok(hash) = compute_target_hash(&parsed, &target, rec.quote.as_deref()) {
                        rec.value_hash = Some(hash);
                    }
                }
            }
        }
    }
    Ok(fm_bytes_delta)
}

pub(crate) fn collect_markdown_files(
    root: &Path,
    cur: &Path,
    ignore_globs: &[String],
    out: &mut Vec<PathBuf>,
) -> Result<(), FesError> {
    let canon_root = std::fs::canonicalize(root).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed resolving root '{}': {e}", root.display()),
        )
    })?;
    collect_markdown_files_inner(root, &canon_root, cur, ignore_globs, out)
}

fn collect_markdown_files_inner(
    root: &Path,
    canon_root: &Path,
    cur: &Path,
    ignore_globs: &[String],
    out: &mut Vec<PathBuf>,
) -> Result<(), FesError> {
    let rd = std::fs::read_dir(cur).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading directory '{}': {e}", cur.display()),
        )
    })?;
    let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname.starts_with('.') {
            continue;
        }
        let meta = std::fs::symlink_metadata(&path).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed inspecting '{}': {e}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            let escaped = std::fs::canonicalize(&path)
                .map(|c| !c.starts_with(canon_root))
                .unwrap_or(true);
            if escaped {
                return Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    format!(
                        "refusing symlink escaping migration source root: '{}'",
                        path.display()
                    ),
                ));
            }
            continue;
        }
        let rel_str = path
            .strip_prefix(root)
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if meta.file_type().is_dir() {
            if fname.eq_ignore_ascii_case("_templates")
                || is_dir_ignored_by_globs(ignore_globs, &rel_str)
            {
                continue;
            }
            collect_markdown_files_inner(root, canon_root, &path, ignore_globs, out)?;
        } else if meta.file_type().is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            && !(cur == root && fname.eq_ignore_ascii_case("README.md"))
            && !is_ignored_by_globs(ignore_globs, &rel_str)
        {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_path_buf());
            }
        }
    }
    Ok(())
}
