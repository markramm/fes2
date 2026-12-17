use crate::ops_migrate_protocols::{
    infer_relation_spec, normalize_relation_name, synthesize_type_protocols,
};
use crate::ops_migrate_task::{build_task_state_machine, collect_task_states, insert_task_fields};
use crate::ops_migrate_transform::{is_iso_date_str, RELATION_FIELDS};
use crate::ops_migrate_types::normalize_type_kebab;
use crate::ops_migrate_yaml::yaml_to_json_map;
use fes2_model::{
    EpistemicPolicySpec, ErrorCode, FesError, FieldSpec, FieldType, KbSchema, OrientProfileSpec,
    OrientSectionSpec, RelationSpec, TypeSpec, UNIVERSAL_OPTIONAL_FIELDS,
    UNIVERSAL_REQUIRED_FIELDS,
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

    let mut fields = BTreeMap::new();
    let mut declared_rels: BTreeSet<String> =
        RELATION_FIELDS.iter().map(|r| (*r).to_owned()).collect();
    if let Some(rels) = extra_rels {
        for r in rels {
            declared_rels.insert(r.clone());
        }
    }
    for rel in &declared_rels {
        let inverse = all_relations
            .get(rel)
            .map_or("related", |spec| spec.inverse.as_str());
        fields.insert(rel.clone(), relation_field_spec(inverse));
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

    let description = v1_type
        .and_then(|t| t.get("description"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| Some(format!("Migrated v2 '{etype}' entries in {kb_name}")));

    let default_path = v1_type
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
        });

    let state_machine = if etype == "task" {
        let observed_statuses = observed.get("status").map(Vec::as_slice).unwrap_or(&[]);
        let states = collect_task_states(observed_statuses, v1_fields);
        insert_task_fields(&mut fields, &states);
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

fn default_orient_profiles() -> BTreeMap<String, OrientProfileSpec> {
    let mut profiles = BTreeMap::new();
    let keep_summary: Vec<String> = ["id", "title", "type", "status", "summary"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let evidence_follow: Vec<String> = [
        "supports",
        "contradicts",
        "depends_on",
        "related",
        "supported_by",
        "contradicted_by",
        "depended_on_by",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let reviser_follow: Vec<String> = [
        "related",
        "supports",
        "depends_on",
        "supported_by",
        "depended_on_by",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    profiles.insert(
        "investigator".to_owned(),
        build_two_section_profile(
            "Focal entry with verification tail and 1-hop relations",
            1200,
            (
                "focal",
                600,
                &[("verification", 5), ("work_log", 3), ("comment", 3)],
            ),
            ("linked", 600, &evidence_follow, &keep_summary),
        ),
    );
    profiles.insert(
        "research-worker".to_owned(),
        build_two_section_profile(
            "Research worker context: focal entry, verifications/sweeps, and 1-hop evidence",
            2400,
            (
                "focal",
                1200,
                &[
                    ("verification", 8),
                    ("sweep", 5),
                    ("challenge", 5),
                    ("work_log", 5),
                ],
            ),
            ("evidence", 1200, &evidence_follow, &keep_summary),
        ),
    );
    profiles.insert(
        "editorial-reviser".to_owned(),
        build_two_section_profile(
            "Editorial reviser context: draft body, pass logs, review notes, and sources",
            3500,
            (
                "draft",
                2200,
                &[
                    ("pass_log", 10),
                    ("review", 5),
                    ("comment", 5),
                    ("challenge", 5),
                ],
            ),
            ("sources", 1300, &reviser_follow, &keep_summary),
        ),
    );
    profiles.insert(
        "editorial-fact-checker".to_owned(),
        build_two_section_profile(
            "Adversarial editorial fact-checker context: draft anchors, verifications, challenges, sweeps, and evidence",
            4000,
            (
                "draft",
                2000,
                &[
                    ("verification", 15),
                    ("challenge", 10),
                    ("sweep", 5),
                    ("pass_log", 10),
                    ("review", 5),
                    ("comment", 10),
                ],
            ),
            ("evidence", 2000, &evidence_follow, &keep_summary),
        ),
    );
    profiles
}

fn build_two_section_profile(
    description: &str,
    budget_words: usize,
    focal_spec: (&str, usize, &[(&str, usize)]),
    refs_spec: (&str, usize, &[String], &[String]),
) -> OrientProfileSpec {
    let mut meta_tail = BTreeMap::new();
    for (k, n) in focal_spec.2 {
        meta_tail.insert((*k).to_owned(), *n);
    }
    OrientProfileSpec {
        description: Some(description.to_owned()),
        budget_words,
        meta_tail_cap_words: None,
        priority_kinds: Vec::new(),
        sections: vec![
            OrientSectionSpec {
                name: focal_spec.0.to_owned(),
                source: "entry".to_owned(),
                id: Some("{id}".to_owned()),
                cap_words: Some(focal_spec.1),
                meta_tail,
                ..OrientSectionSpec::default()
            },
            OrientSectionSpec {
                name: refs_spec.0.to_owned(),
                source: "refs".to_owned(),
                follow: refs_spec.2.to_vec(),
                keep: refs_spec.3.to_vec(),
                cap_words: Some(refs_spec.1),
                ..OrientSectionSpec::default()
            },
        ],
    }
}
