//! ADR-0055 minimal schema synthesis & augmentation for `fes migrate`:
//! - Stays on `version: 1` (or preserves existing `version:`; never bumps `1 -> 2`).
//! - Sets `meta_format_version: 1` when `meta_fields` are declared or meta records exist.
//! - Declares EVERY observed frontmatter field on every type (no frequency cutoff), using
//!   `FieldType::Any` for heterogeneous fields and reporting `rare_fields` (`< 3` entries).
//! - Preserves numeric `priority` (`type: number`) when source KB uses numbers.

use crate::ops_migrate_util::KbMigrateConfig;
use chrono::{DateTime, NaiveDate};
use fes2_model::{
    EpistemicPolicySpec, ErrorCode, FesError, FieldSpec, FieldType, KbSchema, RareFieldReport,
    TypeSpec, CURRENT_META_FORMAT_VERSION, UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};
use serde_json::Value;
use std::collections::BTreeMap;

const RARE_FIELD_THRESHOLD: usize = 3;

const DATE_LIKE_FIELDS: &[&str] = &[
    "date",
    "start_date",
    "end_date",
    "date_start",
    "date_end",
    "valid_from",
    "valid_to",
    "effective_date",
    "expiration_date",
    "period_start",
    "period_end",
    "event_date",
    "happened_on",
    "occurred_on",
    "published_date",
    "source_published_date",
    "retest_after",
    "as_of",
];

pub(crate) struct DeclaredSchemaObservation {
    pub entry_type: String,
    pub fields: BTreeMap<String, Value>,
}

pub(crate) struct SynthesizedDeclaredSchema {
    pub yaml: String,
    pub unchanged: bool,
    pub rare_fields: Vec<RareFieldReport>,
    pub warnings: Vec<String>,
}

pub(crate) fn parse_v1_kb_migrate_config(
    raw: &str,
    v2_err: FesError,
) -> Result<KbMigrateConfig, FesError> {
    let root: serde_yaml::Value = serde_yaml::from_str(raw).map_err(|_| v2_err.clone())?;
    let Some(map) = root.as_mapping() else {
        return Err(v2_err);
    };
    let version_key = serde_yaml::Value::String("version".to_owned());
    if v2_err.message.contains("meta_fields")
        || raw_yaml_declares_meta_fields(raw)
        || map.get(&version_key).and_then(serde_yaml::Value::as_u64) == Some(2)
    {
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
            fes2_model::glob::validate_ignore_globs(&globs)?;
            globs
        }
    };
    Ok(KbMigrateConfig {
        ignore_globs,
        raw_yaml: Some(raw.to_owned()),
    })
}

pub(crate) fn raw_yaml_declares_meta_fields(raw: &str) -> bool {
    let Ok(val) = serde_yaml::from_str::<serde_yaml::Value>(raw) else {
        return false;
    };
    let Some(map) = val.as_mapping() else {
        return false;
    };
    let mf_key = serde_yaml::Value::String("meta_fields".to_owned());
    if map.contains_key(&mf_key) {
        return true;
    }
    let types_key = serde_yaml::Value::String("types".to_owned());
    map.get(&types_key)
        .and_then(serde_yaml::Value::as_mapping)
        .is_some_and(|types_map| {
            types_map.values().any(|v| {
                v.as_mapping()
                    .is_some_and(|tmap| tmap.contains_key(&mf_key))
            })
        })
}

pub(crate) fn synthesize_or_augment_kb_yaml(
    kb_name: &str,
    existing_schema: Option<&KbSchema>,
    existing_raw_yaml: Option<&str>,
    ignore_globs: &[String],
    observations: &[DeclaredSchemaObservation],
    had_meta_records: bool,
) -> Result<SynthesizedDeclaredSchema, FesError> {
    let by_type = collect_observed_fields_by_type(observations);

    let Some(existing) = existing_schema else {
        return synthesize_fresh_v1_schema(
            kb_name,
            existing_raw_yaml,
            ignore_globs,
            &by_type,
            had_meta_records,
        );
    };

    let mut schema = existing.clone();
    if schema.name.trim().is_empty() {
        schema.name = kb_name.to_owned();
    }

    let mut changed = false;
    if (had_meta_records || schema.has_declared_meta_fields())
        && schema.meta_format_version.is_none()
    {
        schema.meta_format_version = Some(CURRENT_META_FORMAT_VERSION);
        changed = true;
    }

    let mut rare_fields = Vec::new();
    for (etype, observed_fields) in &by_type {
        if augment_existing_type(
            kb_name,
            &mut schema,
            etype,
            observed_fields,
            &mut rare_fields,
        ) {
            changed = true;
        }
    }

    if !changed {
        if let Some(raw) = existing_raw_yaml {
            return Ok(SynthesizedDeclaredSchema {
                yaml: raw.to_owned(),
                unchanged: true,
                rare_fields,
                warnings: Vec::new(),
            });
        }
    }

    let clean_yaml = serialize_and_validate_schema(kb_name, &schema)?;
    Ok(SynthesizedDeclaredSchema {
        yaml: clean_yaml,
        unchanged: false,
        rare_fields,
        warnings: Vec::new(),
    })
}

fn collect_observed_fields_by_type(
    observations: &[DeclaredSchemaObservation],
) -> BTreeMap<String, BTreeMap<String, Vec<Value>>> {
    let mut by_type: BTreeMap<String, BTreeMap<String, Vec<Value>>> = BTreeMap::new();
    for obs in observations {
        let bucket = by_type.entry(obs.entry_type.clone()).or_default();
        for (k, v) in &obs.fields {
            if is_universal_field(k) {
                continue;
            }
            bucket.entry(k.clone()).or_default().push(v.clone());
        }
    }
    by_type
}

fn synthesize_fresh_v1_schema(
    kb_name: &str,
    existing_raw_yaml: Option<&str>,
    ignore_globs: &[String],
    by_type: &BTreeMap<String, BTreeMap<String, Vec<Value>>>,
    had_meta_records: bool,
) -> Result<SynthesizedDeclaredSchema, FesError> {
    let raw_map = existing_raw_yaml.and_then(|raw| {
        serde_yaml::from_str::<serde_yaml::Value>(raw)
            .ok()
            .and_then(|v| v.as_mapping().cloned())
    });
    let description = raw_map
        .as_ref()
        .and_then(|m| m.get(serde_yaml::Value::String("description".to_owned())))
        .and_then(serde_yaml::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let read_only = raw_map
        .as_ref()
        .and_then(|m| {
            m.get(serde_yaml::Value::String("read_only".to_owned()))
                .or_else(|| m.get(serde_yaml::Value::String("readonly".to_owned())))
        })
        .and_then(serde_yaml::Value::as_bool)
        .unwrap_or(false);

    let mut types = BTreeMap::new();
    let mut rare_fields = Vec::new();
    for (etype, observed_fields) in by_type {
        let mut fields = BTreeMap::new();
        for (fname, vals) in observed_fields {
            fields.insert(fname.clone(), infer_field_spec(fname, vals));
            if !vals.is_empty() && vals.len() < RARE_FIELD_THRESHOLD {
                rare_fields.push(RareFieldReport {
                    kb: kb_name.to_owned(),
                    entry_type: etype.clone(),
                    field: fname.clone(),
                    count: vals.len(),
                });
            }
        }
        let mut protocols = fes2_model::ProtocolBindings::default();
        if etype == "task" && fields.contains_key("status") {
            protocols.claimable = Some(minimal_task_claimable_binding(&fields));
        }
        types.insert(
            etype.clone(),
            TypeSpec {
                fields,
                protocols,
                ..TypeSpec::default()
            },
        );
    }

    let schema = KbSchema {
        version: 1,
        schema_version: None,
        meta_format_version: had_meta_records.then_some(CURRENT_META_FORMAT_VERSION),
        meta_fields: None,
        name: kb_name.to_owned(),
        description,
        read_only,
        strict_fields: None,
        allow_undeclared_fields: None,
        ignore_globs: ignore_globs.to_vec(),
        epistemic: EpistemicPolicySpec::default(),
        context: BTreeMap::new(),
        relations: BTreeMap::new(),
        types,
        orient_profiles: BTreeMap::new(),
        archives: BTreeMap::new(),
        extra: BTreeMap::new(),
        is_schemaless: false,
        unknown_field_types: Vec::new(),
    };

    let clean_yaml = serialize_and_validate_schema(kb_name, &schema)?;
    Ok(SynthesizedDeclaredSchema {
        yaml: clean_yaml,
        unchanged: false,
        rare_fields,
        warnings: Vec::new(),
    })
}

fn serialize_and_validate_schema(kb_name: &str, schema: &KbSchema) -> Result<String, FesError> {
    let yaml = serde_yaml::to_string(schema).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed serializing kb.yaml for '{kb_name}': {e}"),
        )
    })?;
    let clean_yaml = yaml.strip_prefix("---\n").unwrap_or(&yaml).to_owned();
    let parsed = KbSchema::parse_yaml(&clean_yaml)?;
    fes2_protocols::validate_schema_protocols(&parsed)?;
    Ok(clean_yaml)
}

fn augment_existing_type(
    kb_name: &str,
    schema: &mut KbSchema,
    etype: &str,
    observed_fields: &BTreeMap<String, Vec<Value>>,
    rare_fields: &mut Vec<RareFieldReport>,
) -> bool {
    let mut changed = !schema.types.contains_key(etype);
    let tspec = schema.types.entry(etype.to_owned()).or_default();
    for (fname, vals) in observed_fields {
        if !tspec.fields.contains_key(fname) {
            tspec
                .fields
                .insert(fname.clone(), infer_field_spec(fname, vals));
            changed = true;
            if !vals.is_empty() && vals.len() < RARE_FIELD_THRESHOLD {
                rare_fields.push(RareFieldReport {
                    kb: kb_name.to_owned(),
                    entry_type: etype.to_owned(),
                    field: fname.clone(),
                    count: vals.len(),
                });
            }
        } else if etype == "task" && fname == "priority" {
            let all_numeric = vals.iter().filter(|v| !v.is_null()).all(Value::is_number)
                && vals.iter().any(Value::is_number);
            if all_numeric
                && tspec
                    .fields
                    .get("priority")
                    .is_some_and(|f| f.field_type != FieldType::Number)
            {
                tspec
                    .fields
                    .insert("priority".to_owned(), plain_field_spec(FieldType::Number));
                changed = true;
            }
        }
    }
    changed
}

fn infer_field_spec(fname: &str, vals: &[Value]) -> FieldSpec {
    let non_null: Vec<&Value> = vals.iter().filter(|v| !v.is_null()).collect();
    if non_null.is_empty() {
        return plain_field_spec(FieldType::Text);
    }
    if non_null.iter().all(|v| v.is_object()) {
        return infer_object_field_spec(&non_null);
    }
    if non_null.iter().any(|v| v.is_object()) {
        return plain_field_spec(FieldType::Any);
    }
    let field_type = if non_null.iter().all(|v| v.is_boolean()) {
        FieldType::Boolean
    } else if non_null.iter().all(|v| v.is_number()) {
        FieldType::Number
    } else if non_null.iter().any(|v| v.is_array())
        && non_null
            .iter()
            .all(|v| v.is_array() || v.is_string() || v.is_number() || v.is_boolean())
    {
        FieldType::List
    } else if is_date_like_field_name(fname)
        && non_null
            .iter()
            .all(|v| v.as_str().is_some_and(is_valid_schema_date_str))
    {
        FieldType::Date
    } else if non_null.iter().all(|v| v.is_string()) {
        FieldType::Text
    } else {
        FieldType::Any
    };
    plain_field_spec(field_type)
}

fn infer_object_field_spec(objs: &[&Value]) -> FieldSpec {
    let mut sub_buckets: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for val in objs {
        if let Some(map) = val.as_object() {
            for (k, v) in map {
                if !v.is_null() {
                    sub_buckets.entry(k.clone()).or_default().push(v.clone());
                }
            }
        }
    }
    let mut properties = BTreeMap::new();
    for (sub_k, sub_vals) in &sub_buckets {
        properties.insert(sub_k.clone(), infer_field_spec(sub_k, sub_vals));
    }
    let mut spec = plain_field_spec(FieldType::Object);
    spec.properties = properties;
    spec
}

fn is_universal_field(name: &str) -> bool {
    UNIVERSAL_REQUIRED_FIELDS.contains(&name) || UNIVERSAL_OPTIONAL_FIELDS.contains(&name)
}

fn is_valid_schema_date_str(raw: &str) -> bool {
    let trimmed = raw.trim();
    if DateTime::parse_from_rfc3339(trimmed).is_ok() {
        return true;
    }
    let bytes = trimmed.as_bytes();
    let strict_ymd = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
    strict_ymd && NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").is_ok()
}

fn is_date_like_field_name(fname: &str) -> bool {
    DATE_LIKE_FIELDS.contains(&fname) || fname.ends_with("_date")
}

fn minimal_task_claimable_binding(
    fields: &BTreeMap<String, FieldSpec>,
) -> fes2_model::ClaimableBinding {
    fes2_model::ClaimableBinding {
        state: Some("status".to_owned()),
        dispatchable_states: vec!["open".to_owned()],
        priority: fields
            .contains_key("priority")
            .then(|| "priority".to_owned()),
        rank: fields.contains_key("rank").then(|| "rank".to_owned()),
        assignee: fields
            .contains_key("assignee")
            .then(|| "assignee".to_owned()),
        blocked_by: fields
            .contains_key("blocked_by")
            .then(|| "blocked_by".to_owned()),
        is_mapping: true,
        ..fes2_model::ClaimableBinding::default()
    }
}

fn plain_field_spec(field_type: FieldType) -> FieldSpec {
    FieldSpec {
        field_type,
        required: false,
        detail: false,
        options: Vec::new(),
        default: None,
        format: None,
        items: None,
        properties: BTreeMap::new(),
        target_types: Vec::new(),
        inverse: None,
        extra: BTreeMap::new(),
        unknown_type_name: None,
    }
}
