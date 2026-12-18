use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_queue_helpers::claimable_slots_for;
use fes2_index::SqliteIndex;
use fes2_model::{
    Capability, ClaimableProtocolSummary, ErrorCode, FesError, FieldItemSpec, FieldSpec, FieldType,
    HealthOutcome, KbTypeSummary, SchemaKbDetail, SchemaOutcome, SchemaRequest,
    TypeProtocolsSummary, TypeSpec,
};
use std::collections::{BTreeMap, BTreeSet};

pub fn exec_health(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
) -> Result<HealthOutcome, FesError> {
    let scope = scoped.read_scope();
    Ok(HealthOutcome {
        library: scoped.library_name().to_owned(),
        cache_db_path: scoped.cache_db_path().to_string_lossy().into_owned(),
        total_entries: index.total_entries_in_scope(&scope),
        kbs: scope.kbs(),
        unreadable_kbs: scoped.unreadable_kbs(),
    })
}

pub(crate) fn summarize_schema_relations(handle: &KbHandle) -> BTreeMap<String, String> {
    handle
        .schema()
        .relations
        .iter()
        .map(|(k, r)| {
            let role = r
                .effective_epistemic_role(k)
                .map(|er| format!(" (epistemic: {er:?})"))
                .unwrap_or_default();
            (k.clone(), format!("inverse: {}{role}", r.inverse))
        })
        .collect()
}

fn summarize_item_spec(item: &FieldItemSpec) -> String {
    if matches!(item.item_type, FieldType::Select) {
        format!("select[{}]", item.options.join("|"))
    } else if !item.target_types.is_empty() {
        format!("{:?}->[{}]", item.item_type, item.target_types.join("|"))
    } else if matches!(item.item_type, FieldType::Object) && !item.properties.is_empty() {
        let props: Vec<String> = item
            .properties
            .iter()
            .map(|(pk, pv)| format!("{pk}:{}", summarize_field_spec(pv)))
            .collect();
        format!("Object{{{}}}", props.join(", "))
    } else if let Some(inner) = &item.items {
        format!("{:?}[{}]", item.item_type, summarize_item_spec(inner))
    } else {
        format!("{:?}", item.item_type)
    }
}

fn summarize_field_spec(fspec: &FieldSpec) -> String {
    let req = if fspec.required { " (required)" } else { "" };
    let det = if fspec.detail { " (detail)" } else { "" };
    let base = if matches!(fspec.field_type, FieldType::Select) {
        format!("select[{}]", fspec.options.join("|"))
    } else if !fspec.target_types.is_empty() {
        format!("{:?}->[{}]", fspec.field_type, fspec.target_types.join("|"))
    } else if matches!(fspec.field_type, FieldType::Object) && !fspec.properties.is_empty() {
        let props: Vec<String> = fspec
            .properties
            .iter()
            .map(|(pk, pv)| format!("{pk}:{}", summarize_field_spec(pv)))
            .collect();
        format!("Object{{{}}}", props.join(", "))
    } else if matches!(fspec.field_type, FieldType::List) {
        if let Some(item) = &fspec.items {
            format!("List[{}]", summarize_item_spec(item))
        } else if !fspec.options.is_empty() {
            format!("List[{}]", fspec.options.join("|"))
        } else {
            "List".to_owned()
        }
    } else {
        format!("{:?}", fspec.field_type)
    };
    format!("{base}{req}{det}")
}

fn collect_protocol_bound_fields(tspec: &TypeSpec) -> BTreeMap<String, Vec<String>> {
    let mut by_field: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (proto_name, proto_val) in &tspec.protocols {
        match proto_val {
            serde_yaml::Value::Mapping(map) => {
                for (_, val) in map {
                    if let Some(fname) = val.as_str() {
                        if tspec.fields.contains_key(fname) {
                            by_field
                                .entry(fname.to_owned())
                                .or_default()
                                .insert(proto_name.clone());
                        }
                    } else if let Some(seq) = val.as_sequence() {
                        for item in seq {
                            if let Some(fname) = item.as_str() {
                                if tspec.fields.contains_key(fname) {
                                    by_field
                                        .entry(fname.to_owned())
                                        .or_default()
                                        .insert(proto_name.clone());
                                }
                            }
                        }
                    }
                }
            }
            serde_yaml::Value::Bool(true) => {
                let defaults: &[&str] = match proto_name.as_str() {
                    "claimable" => &[
                        "status",
                        "priority",
                        "rank",
                        "assignee",
                        "blocked_by",
                        "parked_awaiting",
                        "retest_after",
                        "ask",
                    ],
                    "temporal" => &["date", "start_date", "end_date"],
                    "quantifiable" => &["value", "amount", "unit", "currency"],
                    "locatable" => &["lat", "lon", "location", "address"],
                    "identifiable" => &["canonical_id", "external_id"],
                    _ => &[],
                };
                for &fname in defaults {
                    if tspec.fields.contains_key(fname) {
                        by_field
                            .entry(fname.to_owned())
                            .or_default()
                            .insert(proto_name.clone());
                    }
                }
            }
            serde_yaml::Value::Null
            | serde_yaml::Value::Bool(false)
            | serde_yaml::Value::Number(_)
            | serde_yaml::Value::String(_)
            | serde_yaml::Value::Sequence(_)
            | serde_yaml::Value::Tagged(_) => {}
        }
    }
    by_field
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect()
}

fn summarize_type_protocols(tspec: &TypeSpec) -> Option<TypeProtocolsSummary> {
    let slots = claimable_slots_for(tspec)?;
    let exclude_fields = slots
        .exclusions
        .exclude_fields
        .into_iter()
        .map(|(field, vals)| (field, vals.into_iter().map(|v| v.to_json_value()).collect()))
        .collect();
    let claimable = ClaimableProtocolSummary {
        state: slots.state_field,
        assignee: slots.assignee_field,
        priority: slots.priority_field,
        rank: slots.rank_field,
        blocked_by: slots.blocked_by_field,
        parked_awaiting: slots.parked_awaiting_field,
        retest_after: slots.retest_after_field,
        ask: slots.ask_field,
        dispatchable_states: slots.dispatchable_states,
        effective_in_progress_state: slots.effective_in_progress_state,
        review_state: slots.review_state,
        approved_state: slots.approved_state,
        write_through: slots.write_through,
        claimed_state: slots.claimed_state,
        release_state: slots.release_state,
        default_ttl_secs: slots.default_ttl_secs,
        claimable_states: slots.claimable_states,
        allow_reclaim_in_progress: slots.allow_reclaim_in_progress,
        ask_for: slots.ask_slots.ask_for_field,
        ask_kind: slots.ask_slots.ask_kind_field,
        park_until: slots.ask_slots.park_until_field,
        ask_fields: slots.ask_slots.raw_ask_fields,
        exclude_id_prefixes: slots.exclusions.exclude_id_prefixes,
        exclude_types: slots.exclusions.exclude_types,
        exclude_assignees: slots.exclusions.exclude_assignees,
        exclude_if_present: slots.exclusions.exclude_if_present,
        exclude_blocked: slots.exclusions.exclude_blocked,
        exclude_fields,
    };
    Some(TypeProtocolsSummary {
        claimable: Some(claimable),
    })
}

pub(crate) fn summarize_schema_types(handle: &KbHandle) -> BTreeMap<String, KbTypeSummary> {
    handle
        .schema()
        .types
        .iter()
        .map(|(tname, tspec)| {
            let proto_fields = collect_protocol_bound_fields(tspec);
            let fields = tspec
                .fields
                .iter()
                .map(|(fname, fspec)| {
                    let mut desc = summarize_field_spec(fspec);
                    if let Some(protos) = proto_fields.get(fname) {
                        desc.push_str(&format!(" (protocol: {})", protos.join(", ")));
                    }
                    (fname.clone(), desc)
                })
                .collect();
            let states = tspec
                .state_machine
                .as_ref()
                .map(|sm| sm.states.clone())
                .unwrap_or_default();
            (
                tname.clone(),
                KbTypeSummary {
                    description: tspec.description.clone(),
                    aliases: tspec.aliases.clone(),
                    fields,
                    states,
                    state_machine: tspec.state_machine.clone(),
                    unique_while_open: tspec.unique_while_open.clone(),
                    protocols: summarize_type_protocols(tspec),
                },
            )
        })
        .collect()
}

pub fn exec_schema(
    scoped: &ScopedLibrary<'_>,
    req: &SchemaRequest,
) -> Result<SchemaOutcome, FesError> {
    let handles: Vec<&KbHandle> = if let Some(kb_name) = &req.kb {
        vec![scoped.resolve_kb_for(Some(kb_name), Capability::Read)?]
    } else {
        scoped.authorized_handles(Capability::Read)
    };
    let type_filter = req
        .entry_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut all_declared_types = BTreeSet::new();
    let mut kbs = Vec::with_capacity(handles.len());
    for h in &handles {
        let mut types = summarize_schema_types(h);
        if let Some(target_type) = type_filter {
            all_declared_types.extend(types.keys().cloned());
            let resolved = h
                .schema()
                .resolve_type_name(target_type)
                .unwrap_or(target_type);
            types.retain(|k, _| k == resolved);
            if types.is_empty() {
                continue;
            }
        }
        kbs.push(SchemaKbDetail {
            kb: h.name().to_owned(),
            description: h.schema().description.clone(),
            storage: h.storage(),
            retention: h.retention(),
            relations: summarize_schema_relations(h),
            types,
            context: h.schema().context.clone(),
            orient_profiles: h.schema().orient_profiles.keys().cloned().collect(),
            orient_profile_details: h.schema().orient_profiles.clone(),
        });
    }
    if let Some(target_type) = type_filter {
        if kbs.is_empty() {
            let scope_label = match &req.kb {
                Some(kb) => format!("KB '{kb}'"),
                None => format!("library '{}'", scoped.library_name()),
            };
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!("entry type '{target_type}' not found in {scope_label}"),
            )
            .with_did_you_mean(all_declared_types.into_iter().collect()));
        }
    }
    Ok(SchemaOutcome {
        library: scoped.library_name().to_owned(),
        kbs,
    })
}
