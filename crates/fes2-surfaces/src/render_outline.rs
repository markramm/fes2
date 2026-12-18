//! Rendering helpers for `QueryOutcome` filter/truncation transparency and `EntryOutline` views.
//!
//! Every inline string is sanitized via `sanitize_terminal_inline` (`s_in`) for human formats.

use crate::render::RenderView;
use crate::render_sanitize::sanitize_terminal_inline as s_in;
use fes2_model::{
    EntryHit, EntryOutline, EntryProjection, Outcome, QueryOutcome, Request, RpcEnvelope,
};
use serde_json::json;

fn join_sanitized(items: &[String]) -> String {
    items.iter().map(|s| s_in(s)).collect::<Vec<_>>().join(", ")
}

pub(crate) fn hit_model_truncation_tag(hit: &EntryHit) -> &'static str {
    if hit.body_truncated_by_model {
        " [body_truncated_by_model]"
    } else {
        ""
    }
}

pub(crate) fn append_query_transparency_text(lines: &mut Vec<String>, q: &QueryOutcome) {
    if !q.filters_applied.is_empty() {
        lines.push(format!("filters: {}", join_sanitized(&q.filters_applied)));
    }
    if !q.filters_dropped.is_empty() {
        lines.push(format!(
            "filters_dropped: {}",
            join_sanitized(&q.filters_dropped)
        ));
    }
    if let Some(trunc) = &q.truncated_by {
        lines.push(format!(
            "truncated_by: {} (showing {}/{})",
            s_in(trunc),
            q.hits.len(),
            q.total
        ));
    }
    if q.body_truncated_by_model {
        lines.push(
            "note: one or more hits had body_truncated_by_model=true (chunked/windowed for model)"
                .to_owned(),
        );
    }
}

pub(crate) fn append_query_transparency_markdown(lines: &mut Vec<String>, q: &QueryOutcome) {
    if !q.filters_applied.is_empty() {
        lines.push(format!(
            "- Filters applied: `{}`",
            q.filters_applied
                .iter()
                .map(|s| s_in(s))
                .collect::<Vec<_>>()
                .join("`, `")
        ));
    }
    if !q.filters_dropped.is_empty() {
        lines.push(format!(
            "- Filters dropped: `{}`",
            q.filters_dropped
                .iter()
                .map(|s| s_in(s))
                .collect::<Vec<_>>()
                .join("`, `")
        ));
    }
    if let Some(trunc) = &q.truncated_by {
        lines.push(format!(
            "- Truncated by: `{}` ({}/{})",
            s_in(trunc),
            q.hits.len(),
            q.total
        ));
    }
    if q.body_truncated_by_model {
        lines.push("- Body truncated by model: `true`".to_owned());
    }
}

pub(crate) fn render_entry_outline_text(lines: &mut Vec<String>, outline: &EntryOutline) {
    lines.push(format!(
        "outline: {} lines, {} bytes ({} headings, {} block anchors)",
        outline.total_lines,
        outline.total_bytes,
        outline.headings.len(),
        outline.block_anchors.len()
    ));
    if !outline.headings.is_empty() {
        lines.push("headings:".to_owned());
        for h in &outline.headings {
            let hashes = "#".repeat(usize::from(h.level.clamp(1, 6)));
            let anchor_tag = h
                .anchor
                .as_deref()
                .map(|a| format!(" (#{})", s_in(a)))
                .unwrap_or_default();
            lines.push(format!(
                "  {hashes} {} [L{}-L{}]{anchor_tag}",
                s_in(&h.text),
                h.start_line,
                h.end_line
            ));
        }
    }
    if !outline.block_anchors.is_empty() {
        lines.push("block_anchors:".to_owned());
        for b in &outline.block_anchors {
            let span = if b.start_line == b.end_line {
                format!("L{}", b.line)
            } else {
                format!("L{}-L{}", b.start_line, b.end_line)
            };
            lines.push(format!(
                "  ^{} [{span}]: {}",
                s_in(&b.block_id),
                s_in(&b.preview)
            ));
        }
    }
}

pub(crate) fn render_entry_outline_markdown(lines: &mut Vec<String>, outline: &EntryOutline) {
    lines.push(format!(
        "- Outline: {} lines, {} bytes ({} headings, {} block anchors)",
        outline.total_lines,
        outline.total_bytes,
        outline.headings.len(),
        outline.block_anchors.len()
    ));
    if !outline.headings.is_empty() {
        lines.push(String::new());
        lines.push("## Headings".to_owned());
        lines.push(String::new());
        for h in &outline.headings {
            let hashes = "#".repeat(usize::from(h.level.clamp(1, 6)));
            let anchor_tag = h
                .anchor
                .as_deref()
                .map(|a| format!(" (`#{}`)", s_in(a)))
                .unwrap_or_default();
            lines.push(format!(
                "- `{hashes} {}` [L{}-L{}]{anchor_tag}",
                s_in(&h.text),
                h.start_line,
                h.end_line
            ));
        }
    }
    if !outline.block_anchors.is_empty() {
        lines.push(String::new());
        lines.push("## Block Anchors".to_owned());
        lines.push(String::new());
        for b in &outline.block_anchors {
            let span = if b.start_line == b.end_line {
                format!("L{}", b.line)
            } else {
                format!("L{}-L{}", b.start_line, b.end_line)
            };
            lines.push(format!(
                "- `^{}` [{span}]: {}",
                s_in(&b.block_id),
                s_in(&b.preview)
            ));
        }
    }
}

/// Returns per-entry `hide_fields` flags when `request` is `Get` or `GetMany` with any `include_fields == false`.
pub(crate) fn entry_fields_hide_mask(request: &Request) -> Option<Vec<bool>> {
    match request {
        Request::Get(g) => (!g.include_fields).then(|| vec![true]),
        Request::GetMany(list) => list
            .iter()
            .any(|g| !g.include_fields)
            .then(|| list.iter().map(|g| !g.include_fields).collect()),
        Request::Init(_)
        | Request::Orient(_)
        | Request::Query(_)
        | Request::Section(_)
        | Request::Create(_)
        | Request::Patch(_)
        | Request::Move(_)
        | Request::Delete(_)
        | Request::MetaAppend(_)
        | Request::MetaResolve(_)
        | Request::MetaList(_)
        | Request::MetaStaleDiff(_)
        | Request::MetaIngestProviso(_)
        | Request::MetaInline(_)
        | Request::Neighbors(_)
        | Request::Schema(_)
        | Request::Lint(_)
        | Request::Feedback(_)
        | Request::QueueBoard(_)
        | Request::QueueReady(_)
        | Request::QueueCheckReady(_)
        | Request::QueueReviewQueue(_)
        | Request::QueueOldest(_)
        | Request::QueueRetestDue(_)
        | Request::QueueAsks(_)
        | Request::QueuePullNext(_)
        | Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueueRelease(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_)
        | Request::QueuePark(_)
        | Request::QueueUnpark(_)
        | Request::QueueAbsorb(_)
        | Request::QueueTransition(_)
        | Request::QueuePulse(_)
        | Request::Commit(_)
        | Request::ArtifactAttach(_)
        | Request::ArtifactAttachLayer(_)
        | Request::ArtifactIngestProviso(_)
        | Request::ArtifactVerify(_)
        | Request::ArtifactSlice(_)
        | Request::Migrate(_)
        | Request::CacheGc(_)
        | Request::Sync { .. }
        | Request::Health => None,
    }
}

/// Removes `"fields"` from serialized `Entry` / `Entries` JSON values according to `mask`.
pub(crate) fn strip_hidden_fields_from_outcome_value(val: &mut serde_json::Value, mask: &[bool]) {
    match val {
        serde_json::Value::Object(obj) => {
            if mask.first().copied().unwrap_or(false) {
                obj.remove("fields");
            }
        }
        serde_json::Value::Array(items) => {
            for (idx, item) in items.iter_mut().enumerate() {
                let hide = mask
                    .get(idx)
                    .copied()
                    .unwrap_or_else(|| mask.first().copied().unwrap_or(false));
                if hide {
                    if let Some(obj) = item.as_object_mut() {
                        obj.remove("fields");
                    }
                }
            }
        }
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => {}
    }
}

/// Serializes `outcome` to a JSON `Value`, omitting `"fields"` on entries masked by `hide_mask`.
pub(crate) fn outcome_to_json_value_with_mask(
    outcome: &Outcome,
    hide_mask: Option<&[bool]>,
) -> serde_json::Value {
    let mut val = serde_json::to_value(outcome).unwrap_or(serde_json::Value::Null);
    if let Some(mask) = hide_mask {
        if matches!(outcome, Outcome::Entry(_) | Outcome::Entries(_)) {
            strip_hidden_fields_from_outcome_value(&mut val, mask);
        }
    }
    val
}

/// Serializes `outcome` for `req`, omitting `"fields"` when `include_fields == false`.
pub(crate) fn outcome_to_json_value_for_request(
    req: &Request,
    outcome: &Outcome,
) -> serde_json::Value {
    let mask = entry_fields_hide_mask(req);
    outcome_to_json_value_with_mask(outcome, mask.as_deref())
}

/// Serializes `env` to a JSON `Value`, omitting `"fields"` on `result` entries masked by `hide_mask`.
pub(crate) fn rpc_envelope_to_json_value_with_mask(
    env: &RpcEnvelope,
    hide_mask: Option<&[bool]>,
) -> serde_json::Value {
    let mut val = serde_json::to_value(env).unwrap_or(serde_json::Value::Null);
    if let Some(mask) = hide_mask {
        if env
            .result
            .as_ref()
            .is_some_and(|o| matches!(o, Outcome::Entry(_) | Outcome::Entries(_)))
        {
            if let Some(res) = val.get_mut("result") {
                strip_hidden_fields_from_outcome_value(res, mask);
            }
        }
    }
    val
}

pub(crate) fn outcome_value_for_render(
    outcome: &Outcome,
    view: RenderView,
) -> Option<serde_json::Value> {
    if view.tags_only {
        if let Outcome::Query(q) = outcome {
            if let Ok(mut val) = serde_json::to_value(q) {
                if let Some(obj) = val.as_object_mut() {
                    obj.remove("hits");
                }
                return Some(val);
            }
        }
    }
    if view.hide_entry_fields && matches!(outcome, Outcome::Entry(_) | Outcome::Entries(_)) {
        if let Ok(mut val) = serde_json::to_value(outcome) {
            strip_hidden_fields_from_outcome_value(&mut val, &[true]);
            return Some(val);
        }
    }
    None
}

fn join_jsonl<T: serde::Serialize>(items: &[T]) -> String {
    items
        .iter()
        .filter_map(|item| serde_json::to_string(item).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_jsonl_entry(entry: &EntryProjection, hide_entry_fields: bool) -> Option<String> {
    if !hide_entry_fields {
        return serde_json::to_string(entry).ok();
    }
    let mut val = serde_json::to_value(entry).ok()?;
    strip_hidden_fields_from_outcome_value(&mut val, &[true]);
    serde_json::to_string(&val).ok()
}

pub(crate) fn render_jsonl_outcome(
    outcome: &Outcome,
    tags_only: bool,
    hide_entry_fields: bool,
) -> String {
    match outcome {
        Outcome::Query(q) if tags_only => q
            .facets
            .get("tags")
            .into_iter()
            .flatten()
            .filter(|b| b.value != "(unset)")
            .filter_map(|b| {
                serde_json::to_string(&json!({ "tag": b.value, "count": b.count })).ok()
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::Query(q) => join_jsonl(&q.hits),
        Outcome::Entry(e) => {
            render_jsonl_entry(e, hide_entry_fields).unwrap_or_else(|| "{}".to_owned())
        }
        Outcome::Entries(entries) => entries
            .iter()
            .filter_map(|e| render_jsonl_entry(e, hide_entry_fields))
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::Neighbors(n) => join_jsonl(&n.edges),
        Outcome::Meta(m) => join_jsonl(&m.records),
        Outcome::MetaStaleDiff(m) => join_jsonl(&m.diffs),
        Outcome::QueueReady(r) => join_jsonl(&r.items),
        Outcome::QueueReviewQueue(r) => join_jsonl(&r.items),
        Outcome::QueueOldest(o) => join_jsonl(&o.items),
        Outcome::QueueRetestDue(r) => join_jsonl(&r.items),
        Outcome::QueueAsks(a) => join_jsonl(&a.items),
        Outcome::Lint(l) => join_jsonl(&l.findings),
        Outcome::ArtifactVerify(v) => join_jsonl(&v.issues),
        other @ (Outcome::Init(_)
        | Outcome::Orient(_)
        | Outcome::Section(_)
        | Outcome::Write(_)
        | Outcome::MetaInline(_)
        | Outcome::Schema(_)
        | Outcome::Feedback(_)
        | Outcome::QueueBoard(_)
        | Outcome::QueueCheckReady(_)
        | Outcome::QueuePullNext(_)
        | Outcome::QueueReview(_)
        | Outcome::Lease(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactAttach(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_)) => serde_json::to_string(other).unwrap_or_else(|_| "{}".to_owned()),
    }
}
