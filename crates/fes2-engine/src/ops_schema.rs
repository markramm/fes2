use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use fes2_model::{
    Capability, FesError, FieldType, KbTypeSummary, SchemaKbDetail, SchemaOutcome, SchemaRequest,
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

pub(crate) fn summarize_schema_types(handle: &KbHandle) -> BTreeMap<String, KbTypeSummary> {
    handle
        .schema()
        .types
        .iter()
        .map(|(tname, tspec)| {
            let fields = tspec
                .fields
                .iter()
                .map(|(fname, fspec)| {
                    let req = if fspec.required { " (required)" } else { "" };
                    let detail = if matches!(fspec.field_type, FieldType::Select) {
                        format!("select[{}]{req}", fspec.options.join("|"))
                    } else if !fspec.target_types.is_empty() {
                        format!(
                            "{:?}->[{}]{req}",
                            fspec.field_type,
                            fspec.target_types.join("|")
                        )
                    } else {
                        format!("{:?}{req}", fspec.field_type)
                    };
                    (fname.clone(), detail)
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
                    fields,
                    states,
                    state_machine: tspec.state_machine.clone(),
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
