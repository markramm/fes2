//! Text and Markdown lines that describe a type's `claimable` protocol: which states can be
//! pulled, the review and approved states, and the fields that hold assignee, priority and
//! blockers.

use crate::render::sanitize::sanitize_terminal_inline as s_in;
use fes2_model::{ClaimableProtocolSummary, SchemaKbDetail};

fn join_s_in(items: &[String]) -> String {
    items.iter().map(|s| s_in(s)).collect::<Vec<_>>().join(", ")
}

fn format_exclusion_parts(cl: &ClaimableProtocolSummary) -> Vec<String> {
    let mut parts = Vec::new();
    if !cl.exclude_id_prefixes.is_empty() {
        parts.push(format!(
            "exclude_id_prefixes=[{}]",
            join_s_in(&cl.exclude_id_prefixes)
        ));
    }
    if !cl.exclude_types.is_empty() {
        parts.push(format!("exclude_types=[{}]", join_s_in(&cl.exclude_types)));
    }
    if !cl.exclude_assignees.is_empty() {
        parts.push(format!(
            "exclude_assignees=[{}]",
            join_s_in(&cl.exclude_assignees)
        ));
    }
    if !cl.exclude_if_present.is_empty() {
        parts.push(format!(
            "exclude_if_present=[{}]",
            join_s_in(&cl.exclude_if_present)
        ));
    }
    if !cl.exclude_blocked {
        parts.push("exclude_blocked=false".to_owned());
    }
    if !cl.exclude_fields.is_empty() {
        let pairs: Vec<String> = cl
            .exclude_fields
            .iter()
            .map(|(k, vals)| {
                let vs: Vec<String> = vals.iter().map(|v| s_in(&v.to_string())).collect();
                format!("{}=[{}]", s_in(k), vs.join(", "))
            })
            .collect();
        parts.push(format!("exclude_fields={{{}}}", pairs.join(", ")));
    }
    parts
}

fn format_policy_parts(cl: &ClaimableProtocolSummary) -> Vec<String> {
    let mut parts = Vec::new();
    if cl.write_through {
        parts.push("write_through=true".to_owned());
    }
    if let Some(st) = &cl.claimed_state {
        parts.push(format!("claimed_state={}", s_in(st)));
    }
    if let Some(st) = &cl.release_state {
        parts.push(format!("release_state={}", s_in(st)));
    }
    if let Some(ttl) = cl.default_ttl_secs {
        parts.push(format!("default_ttl_secs={ttl}"));
    }
    if !cl.claimable_states.is_empty() {
        parts.push(format!(
            "claimable_states=[{}]",
            join_s_in(&cl.claimable_states)
        ));
    }
    if cl.allow_reclaim_in_progress {
        parts.push("allow_reclaim_in_progress=true".to_owned());
    }
    parts
}

fn format_ask_parts(cl: &ClaimableProtocolSummary) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some(v) = &cl.ask_for {
        parts.push(format!("ask_for={}", s_in(v)));
    }
    if let Some(v) = &cl.ask_kind {
        parts.push(format!("ask_kind={}", s_in(v)));
    }
    if let Some(v) = &cl.park_until {
        parts.push(format!("park_until={}", s_in(v)));
    }
    if !cl.ask_fields.is_empty() {
        let pairs: Vec<String> = cl
            .ask_fields
            .iter()
            .map(|(k, v)| format!("{}: {}", s_in(k), s_in(v)))
            .collect();
        parts.push(format!("ask_fields={{{}}}", pairs.join(", ")));
    }
    parts
}

pub(crate) fn render_claimable_protocol_summary(
    lines: &mut Vec<String>,
    cl: &ClaimableProtocolSummary,
) {
    lines.push("      protocols.claimable:".to_owned());
    lines.push(format!(
        "        dispatchable_states=[{}], effective_in_progress_state={}, review_state={}, approved_state={}",
        join_s_in(&cl.dispatchable_states),
        s_in(&cl.effective_in_progress_state),
        s_in(&cl.review_state),
        s_in(&cl.approved_state),
    ));
    lines.push(format!(
        "        slots: state={}, assignee={}, priority={}, rank={}, blocked_by={}, parked_awaiting={}, retest_after={}, ask={}",
        s_in(&cl.state),
        s_in(&cl.assignee),
        s_in(&cl.priority),
        s_in(&cl.rank),
        s_in(&cl.blocked_by),
        s_in(&cl.parked_awaiting),
        s_in(&cl.retest_after),
        s_in(&cl.ask),
    ));
    let policy = format_policy_parts(cl);
    if !policy.is_empty() {
        lines.push(format!("        policy: {}", policy.join(", ")));
    }
    let ask_parts = format_ask_parts(cl);
    if !ask_parts.is_empty() {
        lines.push(format!("        ask_slots: {}", ask_parts.join(", ")));
    }
    let exclusions = format_exclusion_parts(cl);
    if !exclusions.is_empty() {
        lines.push(format!("        exclusions: {}", exclusions.join(", ")));
    }
}

pub(crate) fn render_type_protocols_summary(
    lines: &mut Vec<String>,
    protos: &fes2_model::TypeProtocolsSummary,
) {
    if !protos.bound.is_empty() {
        lines.push(format!("      protocols: {}", join_s_in(&protos.bound)));
    }
    if let Some(cl) = protos.claimable.as_ref() {
        render_claimable_protocol_summary(lines, cl);
    }
}

pub(crate) fn format_orient_claimable_line(cl: &ClaimableProtocolSummary) -> String {
    let mut parts = vec![
        format!(
            "dispatchable_states=[{}]",
            join_s_in(&cl.dispatchable_states)
        ),
        format!("review_state={}", s_in(&cl.review_state)),
        format!("approved_state={}", s_in(&cl.approved_state)),
        format!("parked_awaiting={}", s_in(&cl.parked_awaiting)),
        format!("retest_after={}", s_in(&cl.retest_after)),
        format!("ask={}", s_in(&cl.ask)),
    ];
    parts.extend(format_policy_parts(cl));
    parts.extend(format_ask_parts(cl));
    parts.extend(format_exclusion_parts(cl));
    format!("      claimable: {}", parts.join(", "))
}

pub(crate) fn append_claimable_schema_markdown(lines: &mut Vec<String>, kb: &SchemaKbDetail) {
    let claimable_types: Vec<(&str, &ClaimableProtocolSummary)> = kb
        .types
        .iter()
        .filter_map(|(tname, tsum)| {
            tsum.protocols
                .as_ref()
                .and_then(|p| p.claimable.as_ref())
                .map(|cl| (tname.as_str(), cl))
        })
        .collect();
    if claimable_types.is_empty() {
        return;
    }
    lines.push(String::new());
    lines.push("### Claimable Protocols".to_owned());
    lines.push(String::new());
    for (tname, cl) in claimable_types {
        let mut parts = vec![
            format!(
                "dispatchable_states=[{}]",
                join_s_in(&cl.dispatchable_states)
            ),
            format!("review_state={}", s_in(&cl.review_state)),
            format!("approved_state={}", s_in(&cl.approved_state)),
            format!("parked_awaiting={}", s_in(&cl.parked_awaiting)),
            format!("retest_after={}", s_in(&cl.retest_after)),
            format!("ask={}", s_in(&cl.ask)),
        ];
        parts.extend(format_policy_parts(cl));
        parts.extend(format_ask_parts(cl));
        parts.extend(format_exclusion_parts(cl));
        lines.push(format!("- `{}`: {}", s_in(tname), parts.join(", ")));
    }
}
