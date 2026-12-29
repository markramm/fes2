//! JSON and JSONL output of outcomes and RPC envelopes. An entry's `fields` are left out when the
//! request set `include_fields` to false.

use crate::render::RenderView;
use fes2_model::{EntryProjection, Outcome, Request, RpcEnvelope};
use serde_json::{json, Value};

/// Per-entry field-omission mask derived from `Get` / `GetMany` `include_fields` flags.
pub(crate) enum EntryFieldsHideMask {
    All,
    PerEntry(Vec<bool>),
}

impl EntryFieldsHideMask {
    pub(crate) fn hides(&self, idx: usize) -> bool {
        match self {
            Self::All => true,
            Self::PerEntry(mask) => mask.get(idx).copied().unwrap_or(false),
        }
    }

    pub(crate) fn hides_first(&self) -> bool {
        self.hides(0)
    }
}

/// Returns a field-omission mask when `request` is `Get` or `GetMany` with any `include_fields == false`.
pub(crate) fn entry_fields_hide_mask(request: &Request) -> Option<EntryFieldsHideMask> {
    match request {
        Request::Get(g) => (!g.include_fields).then_some(EntryFieldsHideMask::All),
        Request::GetMany(list) => {
            if list.is_empty() || list.iter().all(|g| g.include_fields) {
                None
            } else if list.iter().all(|g| !g.include_fields) {
                Some(EntryFieldsHideMask::All)
            } else {
                Some(EntryFieldsHideMask::PerEntry(
                    list.iter().map(|g| !g.include_fields).collect(),
                ))
            }
        }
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
        | Request::Claims(_)
        | Request::Changes(_)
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
pub(crate) fn strip_hidden_fields_from_outcome_value(val: &mut Value, mask: &EntryFieldsHideMask) {
    match val {
        Value::Object(obj) => {
            if mask.hides(0) {
                obj.remove("fields");
            }
        }
        Value::Array(items) => {
            for (idx, item) in items.iter_mut().enumerate() {
                if mask.hides(idx) {
                    if let Some(obj) = item.as_object_mut() {
                        obj.remove("fields");
                    }
                }
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// Serializes `outcome` to a JSON `Value`, omitting `"fields"` on entries masked by `hide_mask`.
pub(crate) fn outcome_to_json_value_with_mask(
    outcome: &Outcome,
    hide_mask: Option<&EntryFieldsHideMask>,
) -> Value {
    let mut val = serde_json::to_value(outcome).unwrap_or(Value::Null);
    if let Some(mask) = hide_mask {
        if matches!(outcome, Outcome::Entry(_) | Outcome::Entries(_)) {
            strip_hidden_fields_from_outcome_value(&mut val, mask);
        }
    }
    val
}

/// Serializes `outcome` for `req`, omitting `"fields"` when `include_fields == false`.
pub(crate) fn outcome_to_json_value_for_request(req: &Request, outcome: &Outcome) -> Value {
    let mask = entry_fields_hide_mask(req);
    outcome_to_json_value_with_mask(outcome, mask.as_ref())
}

/// Serializes `env` to a JSON `Value`, omitting `"fields"` on `result` entries masked by `hide_mask`.
pub(crate) fn rpc_envelope_to_json_value_with_mask(
    env: &RpcEnvelope,
    hide_mask: Option<&EntryFieldsHideMask>,
) -> Value {
    let mut val = serde_json::to_value(env).unwrap_or(Value::Null);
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

/// Returns an adjusted JSON `Value` when `view` strips `Query` hits (`tags_only`) or entry `fields`.
pub(crate) fn outcome_value_for_render(outcome: &Outcome, view: RenderView) -> Option<Value> {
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
        return Some(outcome_to_json_value_with_mask(
            outcome,
            Some(&EntryFieldsHideMask::All),
        ));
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
    strip_hidden_fields_from_outcome_value(&mut val, &EntryFieldsHideMask::All);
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
        Outcome::Claims(c) => join_jsonl(&c.claims),
        Outcome::Changes(c) => join_jsonl(&c.changes),
        Outcome::GitChanges(g) => join_jsonl(&g.files),
        Outcome::MetaStaleDiff(m) => join_jsonl(&m.diffs),
        Outcome::QueueReady(r) => join_jsonl(&r.items),
        Outcome::QueueReviewQueue(r) => join_jsonl(&r.items),
        Outcome::QueueOldest(o) => join_jsonl(&o.items),
        Outcome::QueueRetestDue(r) => join_jsonl(&r.items),
        Outcome::QueueAsks(a) => join_jsonl(&a.items),
        // A rollup has no findings to stream; emit it as one record instead of empty output.
        Outcome::Lint(l) if l.summary && l.findings.is_empty() => {
            serde_json::to_string(l).unwrap_or_else(|_| "{}".to_owned())
        }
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
