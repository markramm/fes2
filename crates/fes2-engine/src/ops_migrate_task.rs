use fes2_model::{
    FieldSpec, FieldType, OrientProfileSpec, OrientSectionSpec, StateMachineSpec, TransitionRule,
};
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

pub(crate) fn insert_task_fields(
    fields: &mut BTreeMap<String, FieldSpec>,
    states: &[String],
    blocked_by_inverse: &str,
) {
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
            extra: BTreeMap::new(),
            unknown_type_name: None,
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
            extra: BTreeMap::new(),
            unknown_type_name: None,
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
            extra: BTreeMap::new(),
            unknown_type_name: None,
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
            inverse: Some(blocked_by_inverse.to_owned()),
            extra: BTreeMap::new(),
            unknown_type_name: None,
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
        extra: BTreeMap::new(),
        unknown_type_name: None,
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

pub(crate) fn default_orient_profiles() -> BTreeMap<String, OrientProfileSpec> {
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

pub(crate) fn resolve_type_default_path(
    kb_name: &str,
    etype: &str,
    v1_type: Option<&serde_json::Map<String, Value>>,
    warnings: &mut Vec<String>,
) -> Option<String> {
    if let Some(raw_dp) = v1_type
        .and_then(|t| t.get("default_path"))
        .and_then(Value::as_str)
    {
        if let Some(clean_dp) = sanitize_rel_path_segments(raw_dp) {
            return Some(clean_dp);
        }
        if !raw_dp.trim().is_empty() {
            warnings.push(format!(
                "kb '{kb_name}' type '{etype}': rejected unsafe default_path '{raw_dp}'; falling back"
            ));
        }
    }

    let filename = resolve_v1_file_pattern(kb_name, etype, v1_type, warnings);

    if let Some(sub_val) = v1_type.and_then(|t| t.get("subdirectory")) {
        match sub_val {
            Value::Null => return Some(filename),
            Value::String(raw_sub) => {
                return match sanitize_rel_path_segments(raw_sub) {
                    Some(clean_sub) => Some(format!("{clean_sub}/{filename}")),
                    None => {
                        if !raw_sub.trim().is_empty() {
                            warnings.push(format!(
                                "kb '{kb_name}' type '{etype}': rejected unsafe subdirectory '{raw_sub}'; falling back to root '{filename}'"
                            ));
                        }
                        Some(filename)
                    }
                };
            }
            Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {}
        }
    }

    if etype == "timeline_event" {
        Some(filename)
    } else if etype == "task" {
        Some(format!("notes/{filename}"))
    } else {
        Some(format!("{etype}s/{filename}"))
    }
}

fn resolve_v1_file_pattern(
    kb_name: &str,
    etype: &str,
    v1_type: Option<&serde_json::Map<String, Value>>,
    warnings: &mut Vec<String>,
) -> String {
    let Some(raw) = v1_type
        .and_then(|t| t.get("file_pattern"))
        .and_then(Value::as_str)
    else {
        return "{id}.md".to_owned();
    };
    let Some(mut clean) = sanitize_rel_path_segments(raw) else {
        if !raw.trim().is_empty() {
            warnings.push(format!(
                "kb '{kb_name}' type '{etype}': rejected unsafe file_pattern '{raw}'; falling back to '{{id}}.md'"
            ));
        }
        return "{id}.md".to_owned();
    };
    if !clean.ends_with(".md") {
        clean.push_str(".md");
    }
    clean
}

fn sanitize_rel_path_segments(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains('\\') {
        return None;
    }
    let has_drive = trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':';
    if has_drive {
        return None;
    }
    let mut segs = Vec::new();
    for seg in trimmed.split('/') {
        let s = seg.trim();
        if s.is_empty() || s == "." {
            continue;
        }
        if s == ".." {
            return None;
        }
        segs.push(s);
    }
    (!segs.is_empty()).then(|| segs.join("/"))
}
