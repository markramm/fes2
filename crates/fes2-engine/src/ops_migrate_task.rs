use fes2_model::{FieldSpec, FieldType, StateMachineSpec, TransitionRule};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const BASE_TASK_STATES: &[&str] = &[
    "open",
    "in_progress",
    "review",
    "done",
    "cancelled",
    "blocked",
];

const TERMINAL_TASK_STATES: &[&str] = &[
    "done",
    "cancelled",
    "canceled",
    "dropped",
    "decided",
    "wont_do",
    "wont-do",
    "retired",
    "closed",
    "completed",
    "archived",
    "resolved",
    "abandoned",
    "superseded",
];

pub(crate) fn collect_task_states(
    observed_statuses: &[Value],
    v1_fields: Option<&serde_json::Map<String, Value>>,
) -> Vec<String> {
    let mut states = Vec::new();
    let mut seen = BTreeSet::new();
    for base in BASE_TASK_STATES {
        if seen.insert((*base).to_owned()) {
            states.push((*base).to_owned());
        }
    }
    if let Some(v1_status) = v1_fields
        .and_then(|f| f.get("status"))
        .and_then(Value::as_object)
    {
        for opt in v1_status
            .get("options")
            .or_else(|| v1_status.get("values"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let trimmed = opt.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
                states.push(trimmed.to_owned());
            }
        }
    }
    for val in observed_statuses {
        if let Some(s) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if seen.insert(s.to_owned()) {
                states.push(s.to_owned());
            }
        }
    }
    states
}

pub(crate) fn insert_task_fields(fields: &mut BTreeMap<String, FieldSpec>, states: &[String]) {
    fields.insert(
        "status".to_owned(),
        FieldSpec {
            field_type: FieldType::Select,
            required: true,
            options: states.to_vec(),
            default: Some(Value::String("open".to_owned())),
            format: None,
            items: None,
            properties: BTreeMap::new(),
            target_types: Vec::new(),
            inverse: None,
        },
    );
    fields.insert(
        "priority".to_owned(),
        FieldSpec {
            field_type: FieldType::Select,
            required: false,
            options: ["critical", "high", "medium", "low"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            default: Some(Value::String("medium".to_owned())),
            format: None,
            items: None,
            properties: BTreeMap::new(),
            target_types: Vec::new(),
            inverse: None,
        },
    );
    fields.insert(
        "rank".to_owned(),
        FieldSpec {
            field_type: FieldType::Number,
            required: false,
            options: Vec::new(),
            default: Some(Value::Number(0.into())),
            format: None,
            items: None,
            properties: BTreeMap::new(),
            target_types: Vec::new(),
            inverse: None,
        },
    );
    fields.insert("assignee".to_owned(), simple_field(FieldType::Text));
    fields.insert(
        "blocked_by".to_owned(),
        FieldSpec {
            field_type: FieldType::RefList,
            required: false,
            options: Vec::new(),
            default: None,
            format: None,
            items: None,
            properties: BTreeMap::new(),
            target_types: Vec::new(),
            inverse: Some("blocks".to_owned()),
        },
    );
    fields.insert("parked_awaiting".to_owned(), simple_field(FieldType::Text));
    fields.insert("retest_after".to_owned(), simple_field(FieldType::Date));
}

fn simple_field(field_type: FieldType) -> FieldSpec {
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

pub(crate) fn task_claimable_binding() -> serde_yaml::Value {
    let mut claimable = serde_yaml::Mapping::new();
    let s = |v: &str| serde_yaml::Value::String(v.to_owned());
    claimable.insert(s("state"), s("status"));
    claimable.insert(
        s("dispatchable_states"),
        serde_yaml::Value::Sequence(vec![s("open")]),
    );
    claimable.insert(s("effective_in_progress_state"), s("in_progress"));
    claimable.insert(s("review_state"), s("review"));
    claimable.insert(s("approved_state"), s("done"));
    claimable.insert(s("priority"), s("priority"));
    claimable.insert(s("rank"), s("rank"));
    claimable.insert(s("assignee"), s("assignee"));
    claimable.insert(s("blocked_by"), s("blocked_by"));
    claimable.insert(s("parked_awaiting"), s("parked_awaiting"));
    claimable.insert(s("retest_after"), s("retest_after"));
    serde_yaml::Value::Mapping(claimable)
}

pub(crate) fn build_task_state_machine(states: &[String]) -> StateMachineSpec {
    let rule = |from: &str, to: &[&str], reason_required: bool| TransitionRule {
        from: from.to_owned(),
        to: to.iter().map(|x| (*x).to_owned()).collect(),
        reason_required,
    };
    let mut settled = vec!["done".to_owned(), "cancelled".to_owned()];
    let mut extra_active = Vec::new();
    let mut extra_settled = Vec::new();
    for st in states {
        if BASE_TASK_STATES.contains(&st.as_str()) {
            continue;
        }
        let low = st.to_ascii_lowercase();
        if TERMINAL_TASK_STATES.contains(&low.as_str()) {
            settled.push(st.clone());
            extra_settled.push(st.clone());
        } else {
            extra_active.push(st.clone());
        }
    }

    let mut open_to: Vec<String> = ["in_progress", "review", "done", "blocked"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    open_to.extend(extra_active.iter().cloned());
    open_to.extend(extra_settled.iter().cloned());

    let mut transitions = vec![
        TransitionRule {
            from: "open".to_owned(),
            to: open_to,
            reason_required: false,
        },
        rule("open", &["cancelled"], true),
        rule("in_progress", &["review", "done", "blocked"], false),
        rule("in_progress", &["open", "cancelled"], true),
        rule("blocked", &["open", "in_progress"], false),
        rule("blocked", &["cancelled"], true),
        rule("review", &["done"], false),
        rule("review", &["in_progress", "open"], true),
        rule("done", &["open"], true),
    ];

    for st in &extra_active {
        transitions.push(TransitionRule {
            from: st.clone(),
            to: vec![
                "open".to_owned(),
                "in_progress".to_owned(),
                "review".to_owned(),
                "done".to_owned(),
                "blocked".to_owned(),
            ],
            reason_required: false,
        });
        transitions.push(TransitionRule {
            from: st.clone(),
            to: vec!["cancelled".to_owned()],
            reason_required: true,
        });
    }
    for st in &extra_settled {
        transitions.push(TransitionRule {
            from: st.clone(),
            to: vec!["open".to_owned()],
            reason_required: true,
        });
    }

    StateMachineSpec {
        field: "status".to_owned(),
        initial: "open".to_owned(),
        settled,
        states: states.to_vec(),
        transitions,
        state_requirements: BTreeMap::new(),
    }
}
