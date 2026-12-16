use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use fes2_model::{
    Capability, FesError, FieldItemSpec, FieldSpec, FieldType, KbTypeSummary, SchemaKbDetail,
    SchemaOutcome, SchemaRequest,
};
use std::collections::BTreeMap;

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
    if matches!(fspec.field_type, FieldType::Select) {
        format!("select[{}]{req}", fspec.options.join("|"))
    } else if !fspec.target_types.is_empty() {
        format!(
            "{:?}->[{}]{req}",
            fspec.field_type,
            fspec.target_types.join("|")
        )
    } else if matches!(fspec.field_type, FieldType::Object) && !fspec.properties.is_empty() {
        let props: Vec<String> = fspec
            .properties
            .iter()
            .map(|(pk, pv)| format!("{pk}:{}", summarize_field_spec(pv)))
            .collect();
        format!("Object{{{}}}{req}", props.join(", "))
    } else if matches!(fspec.field_type, FieldType::List) {
        if let Some(item) = &fspec.items {
            format!("List[{}]{req}", summarize_item_spec(item))
        } else {
            format!("List{req}")
        }
    } else {
        format!("{:?}{req}", fspec.field_type)
    }
}

pub(crate) fn summarize_schema_types(handle: &KbHandle) -> BTreeMap<String, KbTypeSummary> {
    handle
        .schema()
        .types
        .iter()
        .map(|(tname, tspec)| {
            let fields = tspec
                .fields
                .iter()
                .map(|(fname, fspec)| (fname.clone(), summarize_field_spec(fspec)))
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
                    fields,
                    states,
                    state_machine: tspec.state_machine.clone(),
                    unique_while_open: tspec.unique_while_open.clone(),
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
    let kbs = handles
        .into_iter()
        .map(|h| SchemaKbDetail {
            kb: h.name().to_owned(),
            description: h.schema().description.clone(),
            storage: h.storage(),
            retention: h.retention(),
            relations: summarize_schema_relations(h),
            types: summarize_schema_types(h),
            context: h.schema().context.clone(),
            orient_profiles: h.schema().orient_profiles.keys().cloned().collect(),
            orient_profile_details: h.schema().orient_profiles.clone(),
        })
        .collect();
    Ok(SchemaOutcome {
        library: scoped.library_name().to_owned(),
        kbs,
    })
}
