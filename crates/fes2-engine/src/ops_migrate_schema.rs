use crate::ops_migrate_protocols::{
    infer_relation_spec, normalize_relation_name, synthesize_type_protocols,
};
use crate::ops_migrate_schema_synth::{
    is_date_like_field_name, is_universal_field, is_valid_schema_date_str, plain_field_spec,
};
use crate::ops_migrate_task::{
    build_task_state_machine, collect_task_states, default_orient_profiles, insert_task_fields,
    resolve_type_default_path,
};
use crate::ops_migrate_transform::RELATION_FIELDS;
use crate::ops_migrate_types::normalize_type_kebab;
use crate::ops_migrate_yaml::yaml_to_json_map;
use fes2_model::{
    EpistemicPolicySpec, ErrorCode, FesError, FieldSpec, FieldType, KbSchema, RareFieldReport,
    RelationSpec, TypeSpec, CURRENT_META_FORMAT_VERSION,
};
use fes2_protocols::validate_schema_protocols;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct SynthesizedSchema {
    pub yaml: String,
    pub field_types: BTreeMap<(String, String), FieldType>,
    pub warnings: Vec<String>,
    pub rare_fields: Vec<RareFieldReport>,
}

pub(crate) struct SchemaSynthOptions {
    pub target_version: u32,
    pub had_meta_records: bool,
    pub mixed_scalars_as_any: bool,
    pub preserve_numeric_priority: bool,
}

pub(crate) struct SchemaEntryInput {
    pub entry_type: String,
    pub fields: BTreeMap<String, Value>,
    pub emitted_relations: BTreeSet<String>,
}

pub(crate) fn build_v2_kb_yaml(
    kb_name: &str,
    existing_kb_yaml: Option<&str>,
    ignore_globs: &[String],
    entry_inputs: &[SchemaEntryInput],
) -> Result<SynthesizedSchema, FesError> {
    build_kb_yaml_with_options(
        kb_name,
        existing_kb_yaml,
        ignore_globs,
        entry_inputs,
        &SchemaSynthOptions {
            target_version: 2,
            had_meta_records: false,
            mixed_scalars_as_any: false,
            preserve_numeric_priority: false,
        },
    )
}

pub(crate) fn build_kb_yaml_with_options(
    kb_name: &str,
    existing_kb_yaml: Option<&str>,
    ignore_globs: &[String],
    entry_inputs: &[SchemaEntryInput],
    opts: &SchemaSynthOptions,
) -> Result<SynthesizedSchema, FesError> {
    let v1_root = existing_kb_yaml.and_then(|raw| {
        serde_yaml::from_str::<serde_yaml::Value>(raw)
            .ok()
            .and_then(|v| yaml_to_json_map(&v))
    });

    let description = v1_root
        .as_ref()
        .and_then(|m| m.get("description"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| Some(format!("Migrated FeS2 v2 knowledge base ({kb_name})")));

    let read_only = v1_root
        .as_ref()
        .and_then(|m| m.get("read_only").or_else(|| m.get("readonly")))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let v1_relations = v1_root
        .as_ref()
        .and_then(|m| m.get("relations"))
        .and_then(Value::as_object);

    let (by_type, type_relations, relations) =
        collect_schema_observations(entry_inputs, v1_relations);

    let v1_types = v1_root
        .as_ref()
        .and_then(|m| m.get("types"))
        .and_then(Value::as_object);

    let mut type_counts: BTreeMap<String, usize> = BTreeMap::new();
    for input in entry_inputs {
        *type_counts.entry(input.entry_type.clone()).or_insert(0) += 1;
    }

    let mut types = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut rare_fields = Vec::new();
    for (etype, observed) in by_type {
        collect_rare_fields(kb_name, &etype, &observed, &mut rare_fields);
        let entry_count = type_counts.get(&etype).copied().unwrap_or(0);
        let v1_type_obj = find_v1_type_obj(v1_types, &etype);
        let tspec = build_type_spec(
            &TypeBuildCtx {
                kb_name,
                etype: &etype,
                all_relations: &relations,
                v1_type: v1_type_obj,
                opts,
                entry_count,
            },
            &observed,
            type_relations.get(&etype),
            &mut warnings,
        );
        types.insert(etype, tspec);
    }

    let mut field_types = BTreeMap::new();
    for (etype, tspec) in &types {
        for (fname, fspec) in &tspec.fields {
            field_types.insert((etype.clone(), fname.clone()), fspec.field_type);
        }
    }

    let schema = KbSchema {
        version: opts.target_version,
        schema_version: None,
        meta_format_version: opts.had_meta_records.then_some(CURRENT_META_FORMAT_VERSION),
        meta_fields: None,
        name: kb_name.to_owned(),
        description,
        read_only,
        strict_fields: None,
        allow_undeclared_fields: None,
        ignore_globs: ignore_globs.to_vec(),
        epistemic: EpistemicPolicySpec::default(),
        context: BTreeMap::new(),
        relations,
        types,
        orient_profiles: default_orient_profiles(),
        archives: BTreeMap::new(),
        extra: BTreeMap::new(),
        is_schemaless: false,
        unknown_field_types: Vec::new(),
    };

    let yaml = serde_yaml::to_string(&schema).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed serializing v2 kb.yaml for '{kb_name}': {e}"),
        )
    })?;
    let clean_yaml = yaml.strip_prefix("---\n").unwrap_or(&yaml).to_owned();
    let parsed = KbSchema::parse_yaml(&clean_yaml)?;
    validate_schema_protocols(&parsed)?;
    Ok(SynthesizedSchema {
        yaml: clean_yaml,
        field_types,
        warnings,
        rare_fields,
    })
}

fn collect_rare_fields(
    kb_name: &str,
    etype: &str,
    observed: &BTreeMap<String, Vec<Value>>,
    out: &mut Vec<RareFieldReport>,
) {
    for (fname, vals) in observed {
        if !is_universal_field(fname) && !vals.is_empty() && vals.len() < 3 {
            out.push(RareFieldReport {
                kb: kb_name.to_owned(),
                entry_type: etype.to_owned(),
                field: fname.clone(),
                count: vals.len(),
            });
        }
    }
}

fn find_v1_type_obj<'a>(
    v1_types: Option<&'a serde_json::Map<String, Value>>,
    etype: &str,
) -> Option<&'a serde_json::Map<String, Value>> {
    v1_types
        .and_then(|t| {
            t.get(etype).or_else(|| {
                t.iter()
                    .find(|(k, _)| normalize_type_kebab(k).as_deref() == Some(etype))
                    .map(|(_, v)| v)
            })
        })
        .and_then(Value::as_object)
}

type SchemaObsTuple = (
    BTreeMap<String, BTreeMap<String, Vec<Value>>>,
    BTreeMap<String, BTreeSet<String>>,
    BTreeMap<String, RelationSpec>,
);

fn collect_schema_observations(
    entry_inputs: &[SchemaEntryInput],
    v1_relations: Option<&serde_json::Map<String, Value>>,
) -> SchemaObsTuple {
    let mut by_type: BTreeMap<String, BTreeMap<String, Vec<Value>>> = BTreeMap::new();
    let mut type_relations: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut all_rel_names: BTreeSet<String> = [
        "related",
        "depends_on",
        "supports",
        "contradicts",
        "blocked_by",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    if let Some(v1_rels) = v1_relations {
        for raw_name in v1_rels.keys() {
            all_rel_names.insert(normalize_relation_name(raw_name));
        }
    }

    for input in entry_inputs {
        let bucket = by_type.entry(input.entry_type.clone()).or_default();
        for (k, v) in &input.fields {
            if is_universal_field(k) {
                continue;
            }
            bucket.entry(k.clone()).or_default().push(v.clone());
        }
        let rel_set = type_relations.entry(input.entry_type.clone()).or_default();
        for rel in &input.emitted_relations {
            rel_set.insert(rel.clone());
            all_rel_names.insert(rel.clone());
        }
    }
    by_type.entry("task".to_owned()).or_default();

    let mut relations = BTreeMap::new();
    for rel_name in all_rel_names {
        let spec = infer_relation_spec(&rel_name, v1_relations);
        relations.insert(rel_name, spec);
    }
    (by_type, type_relations, relations)
}

struct TypeBuildCtx<'a> {
    kb_name: &'a str,
    etype: &'a str,
    all_relations: &'a BTreeMap<String, RelationSpec>,
    v1_type: Option<&'a serde_json::Map<String, Value>>,
    opts: &'a SchemaSynthOptions,
    entry_count: usize,
}

fn build_type_spec(
    ctx: &TypeBuildCtx<'_>,
    observed: &BTreeMap<String, Vec<Value>>,
    extra_rels: Option<&BTreeSet<String>>,
    warnings: &mut Vec<String>,
) -> TypeSpec {
    let kb_name = ctx.kb_name;
    let etype = ctx.etype;
    let all_relations = ctx.all_relations;
    let v1_type = ctx.v1_type;
    let v1_fields = v1_type
        .and_then(|t| t.get("fields"))
        .and_then(Value::as_object);
    let mut fields = populate_type_fields(ctx, observed, extra_rels, v1_fields);

    let description = v1_type
        .and_then(|t| t.get("description"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| Some(format!("Migrated v2 '{etype}' entries in {kb_name}")));
    let default_path = resolve_type_default_path(kb_name, etype, v1_type, warnings);

    let state_machine = if etype == "task" {
        let observed_statuses = observed.get("status").map(Vec::as_slice).unwrap_or(&[]);
        let states = collect_task_states(observed_statuses, v1_fields);
        let blocked_inv = all_relations
            .get("blocked_by")
            .map_or("blocks", |r| r.inverse.as_str());
        insert_task_fields(&mut fields, &states, blocked_inv);
        if ctx.opts.preserve_numeric_priority {
            if ctx.entry_count > 0 && observed_statuses.len() < ctx.entry_count {
                if let Some(status_spec) = fields.get_mut("status") {
                    status_spec.required = false;
                }
            }
            let obs_prio = observed.get("priority").map(Vec::as_slice).unwrap_or(&[]);
            let numeric_prio = !obs_prio.is_empty()
                && obs_prio
                    .iter()
                    .filter(|v| !v.is_null())
                    .all(Value::is_number)
                && obs_prio.iter().any(Value::is_number);
            if numeric_prio {
                fields.insert("priority".to_owned(), plain_field_spec(FieldType::Number));
            }
        }
        Some(build_task_state_machine(&states))
    } else {
        None
    };

    let protocols = synthesize_type_protocols(etype, &fields, v1_type, v1_fields);

    TypeSpec {
        description,
        aliases: Vec::new(),
        id_template: None,
        default_path,
        enforce_path: false,
        strict_fields: None,
        allow_undeclared_fields: None,
        protocols,
        state_machine,
        unique_while_open: None,
        meta_fields: None,
        fields,
        extra: BTreeMap::new(),
    }
}

fn is_observed_ref_list_compatible(vals: Option<&Vec<Value>>) -> bool {
    let Some(items) = vals else {
        return true;
    };
    items.iter().all(|v| match v {
        Value::Null | Value::String(_) | Value::Number(_) | Value::Bool(_) => true,
        Value::Array(arr) => arr
            .iter()
            .all(|e| matches!(e, Value::String(_) | Value::Number(_) | Value::Bool(_))),
        Value::Object(_) => false,
    })
}

fn populate_type_fields(
    ctx: &TypeBuildCtx<'_>,
    observed: &BTreeMap<String, Vec<Value>>,
    extra_rels: Option<&BTreeSet<String>>,
    v1_fields: Option<&serde_json::Map<String, Value>>,
) -> BTreeMap<String, FieldSpec> {
    let etype = ctx.etype;
    let all_relations = ctx.all_relations;
    let mut fields = BTreeMap::new();
    let mut candidate_rels: BTreeSet<String> =
        RELATION_FIELDS.iter().map(|r| (*r).to_owned()).collect();
    if let Some(rels) = extra_rels {
        for r in rels {
            candidate_rels.insert(r.clone());
        }
    }
    let mut declared_rels = BTreeSet::new();
    for rel in candidate_rels {
        if is_observed_ref_list_compatible(observed.get(&rel)) {
            let inverse = all_relations
                .get(&rel)
                .map_or("related", |spec| spec.inverse.as_str());
            fields.insert(rel.clone(), relation_field_spec(inverse));
            declared_rels.insert(rel);
        }
    }

    for (fname, vals) in observed {
        if declared_rels.contains(fname) || is_universal_field(fname) {
            continue;
        }
        if etype == "task"
            && matches!(
                fname.as_str(),
                "status"
                    | "priority"
                    | "rank"
                    | "assignee"
                    | "blocked_by"
                    | "parked_awaiting"
                    | "retest_after"
            )
        {
            continue;
        }
        let v1_f = v1_fields
            .and_then(|f| f.get(fname))
            .and_then(Value::as_object);
        fields.insert(
            fname.clone(),
            infer_field_spec(fname, vals, v1_f, ctx.opts.mixed_scalars_as_any),
        );
    }
    fields
}

pub(crate) fn infer_field_spec(
    fname: &str,
    vals: &[Value],
    v1_field: Option<&serde_json::Map<String, Value>>,
    mixed_scalars_as_any: bool,
) -> FieldSpec {
    let non_null: Vec<&Value> = vals.iter().filter(|v| !v.is_null()).collect();
    if let Some(spec) = v1_field.and_then(|v1| infer_v1_hint_spec(v1, &non_null)) {
        return spec;
    }
    if !non_null.is_empty() && non_null.iter().all(|v| v.is_object()) {
        return infer_object_field_spec(&non_null);
    }
    if non_null.iter().any(|v| v.is_object()) {
        return plain_field_spec(FieldType::Object);
    }

    let field_type = if non_null.is_empty() {
        FieldType::Text
    } else if non_null.iter().all(|v| v.is_boolean()) {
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
    } else if mixed_scalars_as_any && !non_null.iter().all(|v| v.is_string()) {
        FieldType::Any
    } else {
        FieldType::Text
    };
    plain_field_spec(field_type)
}

fn infer_v1_hint_spec(
    v1: &serde_json::Map<String, Value>,
    non_null: &[&Value],
) -> Option<FieldSpec> {
    let v1_ty = v1
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if matches!(v1_ty.as_str(), "select" | "enum") && non_null.iter().all(|v| v.is_string()) {
        let mut opts: BTreeSet<String> = v1
            .get("options")
            .or_else(|| v1.get("values"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        for v in non_null {
            if let Some(s) = v.as_str() {
                opts.insert(s.to_owned());
            }
        }
        if !opts.is_empty() {
            let mut spec = plain_field_spec(FieldType::Select);
            spec.options = opts.into_iter().collect();
            return Some(spec);
        }
    }
    if v1_ty == "date"
        && non_null
            .iter()
            .all(|v| v.as_str().is_some_and(is_valid_schema_date_str))
    {
        return Some(plain_field_spec(FieldType::Date));
    }
    if matches!(v1_ty.as_str(), "datetime" | "timestamp") && non_null.iter().all(|v| v.is_string())
    {
        return Some(plain_field_spec(FieldType::Timestamp));
    }
    if matches!(v1_ty.as_str(), "ref" | "entry_ref" | "reference")
        && non_null.iter().all(|v| v.is_string())
    {
        return Some(plain_field_spec(FieldType::Ref));
    }
    if v1_ty == "ref_list" && non_null.iter().all(|v| v.is_array() || v.is_string()) {
        return Some(plain_field_spec(FieldType::RefList));
    }
    if matches!(v1_ty.as_str(), "object" | "dict" | "map") && non_null.iter().all(|v| v.is_object())
    {
        return Some(infer_object_field_spec(non_null));
    }
    None
}

fn infer_object_field_spec(objs: &[&Value]) -> FieldSpec {
    let mut sub_buckets: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for val in objs {
        if let Some(map) = val.as_object() {
            for (k, v) in map {
                if !v.is_null() {
                    sub_buckets.entry(k.clone()).or_default().push(v);
                }
            }
        }
    }
    let mut properties = BTreeMap::new();
    for (sub_k, sub_vals) in &sub_buckets {
        match infer_uniform_nested_spec(sub_k, sub_vals) {
            Some(spec) => {
                properties.insert(sub_k.clone(), spec);
            }
            None => return plain_field_spec(FieldType::Object),
        }
    }
    let mut spec = plain_field_spec(FieldType::Object);
    spec.properties = properties;
    spec
}

fn infer_uniform_nested_spec(fname: &str, vals: &[&Value]) -> Option<FieldSpec> {
    if vals.is_empty() {
        return None;
    }
    if vals.iter().all(|v| v.is_boolean()) {
        return Some(plain_field_spec(FieldType::Boolean));
    }
    if vals.iter().all(|v| v.is_number()) {
        return Some(plain_field_spec(FieldType::Number));
    }
    if vals.iter().all(|v| v.is_array()) {
        return Some(plain_field_spec(FieldType::List));
    }
    if vals.iter().all(|v| v.is_object()) {
        return Some(infer_object_field_spec(vals));
    }
    if vals.iter().all(|v| v.is_string()) {
        let ftype = if is_date_like_field_name(fname)
            && vals
                .iter()
                .all(|v| v.as_str().is_some_and(is_valid_schema_date_str))
        {
            FieldType::Date
        } else {
            FieldType::Text
        };
        return Some(plain_field_spec(ftype));
    }
    None
}

fn relation_field_spec(inverse: &str) -> FieldSpec {
    let mut spec = plain_field_spec(FieldType::RefList);
    spec.inverse = Some(inverse.to_owned());
    spec
}
