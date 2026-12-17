use crate::ops_migrate_protocols::{
    infer_relation_spec, normalize_relation_name, synthesize_type_protocols,
};
use crate::ops_migrate_task::{
    build_task_state_machine, collect_task_states, default_orient_profiles, insert_task_fields,
};
use crate::ops_migrate_transform::{is_iso_date_str, RELATION_FIELDS};
use crate::ops_migrate_types::normalize_type_kebab;
use crate::ops_migrate_yaml::yaml_to_json_map;
use fes2_model::{
    EpistemicPolicySpec, ErrorCode, FesError, FieldSpec, FieldType, KbSchema, RelationSpec,
    TypeSpec, UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};
use fes2_protocols::validate_schema_protocols;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct SynthesizedSchema {
    pub yaml: String,
    pub field_types: BTreeMap<(String, String), FieldType>,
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

    let mut types = BTreeMap::new();
    for (etype, observed) in by_type {
        let v1_type_obj = v1_types
            .and_then(|t| {
                t.get(&etype).or_else(|| {
                    t.iter()
                        .find(|(k, _)| normalize_type_kebab(k).as_deref() == Some(etype.as_str()))
                        .map(|(_, v)| v)
                })
            })
            .and_then(Value::as_object);
        let extra_rels = type_relations.get(&etype);
        let tspec = build_type_spec(
            kb_name,
            &etype,
            &observed,
            extra_rels,
            &relations,
            v1_type_obj,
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
        version: 2,
        name: kb_name.to_owned(),
        description,
        read_only,
        ignore_globs: ignore_globs.to_vec(),
        epistemic: EpistemicPolicySpec::default(),
        context: BTreeMap::new(),
        relations,
        types,
        orient_profiles: default_orient_profiles(),
        archives: BTreeMap::new(),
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
    })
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

fn is_universal_field(name: &str) -> bool {
    UNIVERSAL_REQUIRED_FIELDS.contains(&name) || UNIVERSAL_OPTIONAL_FIELDS.contains(&name)
}

fn build_type_spec(
    kb_name: &str,
    etype: &str,
    observed: &BTreeMap<String, Vec<Value>>,
    extra_rels: Option<&BTreeSet<String>>,
    all_relations: &BTreeMap<String, RelationSpec>,
    v1_type: Option<&serde_json::Map<String, Value>>,
) -> TypeSpec {
    let v1_fields = v1_type
        .and_then(|t| t.get("fields"))
        .and_then(Value::as_object);
    let mut fields = populate_type_fields(etype, observed, extra_rels, all_relations, v1_fields);

    let description = v1_type
        .and_then(|t| t.get("description"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| Some(format!("Migrated v2 '{etype}' entries in {kb_name}")));
    let default_path = resolve_type_default_path(etype, v1_type);

    let state_machine = if etype == "task" {
        let observed_statuses = observed.get("status").map(Vec::as_slice).unwrap_or(&[]);
        let states = collect_task_states(observed_statuses, v1_fields);
        let blocked_inv = all_relations
            .get("blocked_by")
            .map_or("blocks", |r| r.inverse.as_str());
        insert_task_fields(&mut fields, &states, blocked_inv);
        Some(build_task_state_machine(&states))
    } else {
        None
    };

    let protocols = synthesize_type_protocols(etype, &fields, v1_type, v1_fields);

    TypeSpec {
        description,
        id_template: None,
        default_path,
        enforce_path: false,
        protocols,
        state_machine,
        unique_while_open: None,
        fields,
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
    etype: &str,
    observed: &BTreeMap<String, Vec<Value>>,
    extra_rels: Option<&BTreeSet<String>>,
    all_relations: &BTreeMap<String, RelationSpec>,
    v1_fields: Option<&serde_json::Map<String, Value>>,
) -> BTreeMap<String, FieldSpec> {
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
        fields.insert(fname.clone(), infer_field_spec(fname, vals, v1_f));
    }
    fields
}

fn resolve_type_default_path(
    etype: &str,
    v1_type: Option<&serde_json::Map<String, Value>>,
) -> Option<String> {
    v1_type
        .and_then(|t| t.get("default_path"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            v1_type
                .and_then(|t| t.get("subdirectory"))
                .and_then(Value::as_str)
                .map(|sub| format!("{}/{{id}}.md", sub.trim_matches('/')))
        })
        .or_else(|| {
            if etype == "timeline_event" {
                Some("{id}.md".to_owned())
            } else if etype == "task" {
                Some("notes/{id}.md".to_owned())
            } else {
                Some(format!("{etype}s/{{id}}.md"))
            }
        })
}

fn infer_field_spec(
    fname: &str,
    vals: &[Value],
    v1_field: Option<&serde_json::Map<String, Value>>,
) -> FieldSpec {
    let non_null: Vec<&Value> = vals.iter().filter(|v| !v.is_null()).collect();
    if let Some(v1) = v1_field {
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
            for v in &non_null {
                if let Some(s) = v.as_str() {
                    opts.insert(s.to_owned());
                }
            }
            if !opts.is_empty() {
                return FieldSpec {
                    field_type: FieldType::Select,
                    required: false,
                    options: opts.into_iter().collect(),
                    default: None,
                    format: None,
                    items: None,
                    properties: BTreeMap::new(),
                    target_types: Vec::new(),
                    inverse: None,
                };
            }
        }
        if matches!(v1_ty.as_str(), "date") && non_null.iter().all(|v| v.is_string()) {
            return plain_field_spec(FieldType::Date);
        }
        if matches!(v1_ty.as_str(), "datetime" | "timestamp")
            && non_null.iter().all(|v| v.is_string())
        {
            return plain_field_spec(FieldType::Timestamp);
        }
        if matches!(v1_ty.as_str(), "ref" | "entry_ref" | "reference")
            && non_null.iter().all(|v| v.is_string())
        {
            return plain_field_spec(FieldType::Ref);
        }
        if matches!(v1_ty.as_str(), "ref_list")
            && non_null.iter().all(|v| v.is_array() || v.is_string())
        {
            return plain_field_spec(FieldType::RefList);
        }
    }

    let field_type = if non_null.is_empty() {
        FieldType::Text
    } else if non_null.iter().all(|v| v.is_boolean()) {
        FieldType::Boolean
    } else if non_null.iter().all(|v| v.is_number()) {
        FieldType::Number
    } else if non_null.iter().all(|v| v.is_array()) {
        FieldType::List
    } else if non_null.iter().all(|v| v.is_object()) {
        FieldType::Object
    } else if non_null.iter().any(|v| v.is_array())
        && non_null
            .iter()
            .all(|v| v.is_array() || v.is_string() || v.is_number() || v.is_boolean())
    {
        FieldType::List
    } else if is_date_like_field_name(fname)
        && non_null
            .iter()
            .all(|v| v.as_str().is_some_and(is_iso_date_str))
    {
        FieldType::Date
    } else {
        FieldType::Text
    };

    plain_field_spec(field_type)
}

fn is_date_like_field_name(fname: &str) -> bool {
    matches!(
        fname,
        "date"
            | "start_date"
            | "end_date"
            | "date_start"
            | "date_end"
            | "valid_from"
            | "valid_to"
            | "effective_date"
            | "expiration_date"
            | "period_start"
            | "period_end"
            | "event_date"
            | "happened_on"
            | "occurred_on"
            | "published_date"
            | "source_published_date"
            | "retest_after"
            | "as_of"
    ) || fname.ends_with("_date")
}

fn plain_field_spec(field_type: FieldType) -> FieldSpec {
    FieldSpec {
        field_type,
        required: false,
        options: Vec::new(),
        default: None,
        format: None,
        items: None,
        properties: BTreeMap::new(),
        target_types: Vec::new(),
        inverse: None,
    }
}

fn relation_field_spec(inverse: &str) -> FieldSpec {
    FieldSpec {
        field_type: FieldType::RefList,
        required: false,
        options: Vec::new(),
        default: None,
        format: None,
        items: None,
        properties: BTreeMap::new(),
        target_types: Vec::new(),
        inverse: Some(inverse.to_owned()),
    }
}
