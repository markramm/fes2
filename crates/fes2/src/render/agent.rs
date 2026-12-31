//! The `--format agent` output: short prose followed by a `key=value` footer with the entry ref,
//! content hashes and epistemic state.
//!
//! It is for coding agents that read piped output, where pretty-printed JSON costs several times
//! the bytes.

use crate::render::orient::render_orient_text;
use crate::render::outline::{graph_truncated_note, skipped_files_note};
use crate::render::sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use crate::render::{render_text_outcome, RenderView};
use fes2_model::{
    EntryProjection, FesError, OrientOutcome, Outcome, QueryOutcome, QueuePullNextOutcome,
    WriteOutcome,
};
use std::fmt::Write as _;

pub(crate) fn render_agent_outcome(outcome: &Outcome, view: RenderView) -> String {
    let plain_view = RenderView {
        color: false,
        ..view
    };
    let rendered = match outcome {
        Outcome::Orient(o) => render_agent_orient(o, plain_view),
        Outcome::Entry(e) => render_agent_entry(e, plain_view),
        Outcome::Query(q) => render_agent_query(q),
        Outcome::QueuePullNext(p) => render_agent_pull_next(p, plain_view),
        Outcome::Write(w) => render_agent_write(w),
        Outcome::Init(_)
        | Outcome::Entries(_)
        | Outcome::Schema(_)
        | Outcome::Neighbors(_)
        | Outcome::Section(_)
        | Outcome::Claims(_)
        | Outcome::Changes(_)
        | Outcome::GitChanges(_)
        | Outcome::Meta(_)
        | Outcome::MetaStaleDiff(_)
        | Outcome::MetaInline(_)
        | Outcome::Lint(_)
        | Outcome::Sync(_)
        | Outcome::CacheGc(_)
        | Outcome::Migrate(_)
        | Outcome::Feedback(_)
        | Outcome::Health(_)
        | Outcome::QueueBoard(_)
        | Outcome::QueueReady(_)
        | Outcome::QueueCheckReady(_)
        | Outcome::QueueReviewQueue(_)
        | Outcome::QueueOldest(_)
        | Outcome::QueueRetestDue(_)
        | Outcome::QueueAsks(_)
        | Outcome::Lease(_)
        | Outcome::QueueReview(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactAttach(_)
        | Outcome::ArtifactVerify(_)
        | Outcome::ArtifactSlice(_) => render_text_outcome(outcome, plain_view),
    };
    s_ml(&rendered)
}

pub(crate) fn render_agent_error(err: &FesError) -> String {
    let mut out = format!(
        "error code={} retryable={} msg={}",
        err.code.as_str(),
        err.retryable,
        s_in(&err.message)
    );
    if let Some(hint) = err.suggestion() {
        let _ = write!(out, "\nhint={}", s_in(hint));
    }
    out
}

fn render_agent_orient(o: &OrientOutcome, view: RenderView) -> String {
    let mut out = render_orient_text(o, view);
    if let Some(focal) = o.focal_entry.as_ref() {
        out.push_str("\n---\n");
        out.push_str(&format_entry_footer(focal));
    }
    out
}

fn render_agent_entry(e: &EntryProjection, view: RenderView) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} [{}] ({}) {}",
        s_in(&e.entry_ref),
        e.epistemic.state.as_str(),
        s_in(&e.entry_type),
        s_in(&e.title)
    );
    if !view.hide_entry_fields && !e.fields.is_empty() {
        for (k, v) in &e.fields {
            if matches!(k.as_str(), "id" | "title" | "type") {
                continue;
            }
            let val = format_compact_json_value(v);
            if !val.is_empty() {
                let _ = writeln!(out, "{}: {val}", s_in(k));
            }
        }
    }
    if !e.body.trim().is_empty() {
        out.push('\n');
        out.push_str(e.body.trim_end());
        out.push('\n');
    }
    out.push_str("---\n");
    out.push_str(&format_entry_footer(e));
    out
}

fn render_agent_query(q: &QueryOutcome) -> String {
    let mut lines = Vec::with_capacity(q.hits.len() + 2);
    lines.push(format!(
        "verdict={} total={} shown={} kbs={}",
        q.match_verdict.as_str(),
        q.total,
        q.hits.len(),
        q.searched
            .iter()
            .map(|k| s_in(k))
            .collect::<Vec<_>>()
            .join(",")
    ));
    for hit in &q.hits {
        lines.push(format!(
            "{} [{}] ({}) {}",
            s_in(&hit.entry_ref),
            hit.epistemic_state.as_str(),
            s_in(&hit.entry_type),
            s_in(&hit.title)
        ));
    }
    if q.total > q.hits.len() {
        lines.push(format!(
            "more={} (pass --limit 0 for all)",
            q.total - q.hits.len()
        ));
    }
    for note in &q.filters_dropped {
        lines.push(format!("filter_dropped: {}", s_in(note)));
    }
    lines.extend(graph_truncated_note(q.graph_truncated));
    lines.extend(skipped_files_note(&q.skipped_files));
    lines.join("\n")
}

fn render_agent_pull_next(p: &QueuePullNextOutcome, view: RenderView) -> String {
    let (Some(item), Some(lease)) = (&p.item, &p.lease) else {
        return format!("claimed=false library={} ready=0", s_in(&p.library));
    };
    let mut out = format!(
        "claimed=true ref={} worker={} expires={} scope=\"{}\" title={}",
        s_in(&item.entry_ref),
        s_in(&lease.worker_id),
        lease.expires_at.to_rfc3339(),
        lease.scope.label(),
        s_in(&item.title)
    );
    crate::render::queue::append_warnings_text(&mut out, &p.warnings);
    if let Some(orient) = p.orient.as_deref() {
        out.push_str("\n\n");
        out.push_str(&render_agent_orient(orient, view));
    }
    out
}

fn render_agent_write(w: &WriteOutcome) -> String {
    let mut out = format!(
        "ok ref={} changed={} dry_run={} hash={}",
        s_in(&w.entry_ref),
        w.changed,
        w.dry_run,
        s_in(&w.content_hash)
    );
    if !w.frontmatter_hash.is_empty() {
        let _ = write!(out, " fm_hash={}", s_in(&w.frontmatter_hash));
    }
    if !w.body_hash.is_empty() {
        let _ = write!(out, " body_hash={}", s_in(&w.body_hash));
    }
    out
}

fn format_entry_footer(e: &EntryProjection) -> String {
    let mut out = format!("ref={} hash={}", s_in(&e.entry_ref), s_in(&e.content_hash));
    if !e.frontmatter_hash.is_empty() {
        let _ = write!(out, " fm_hash={}", s_in(&e.frontmatter_hash));
    }
    if !e.body_hash.is_empty() {
        let _ = write!(out, " body_hash={}", s_in(&e.body_hash));
    }
    let _ = write!(
        out,
        " epistemic={} truncated={}",
        e.epistemic.state.as_str(),
        e.body_truncated
    );
    out
}

fn format_compact_json_value(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => s_in(s),
        serde_json::Value::Array(arr) => {
            let parts: Vec<String> = arr.iter().map(format_compact_json_value).collect();
            format!("[{}]", parts.join(", "))
        }
        serde_json::Value::Object(_) => s_in(&serde_json::to_string(v).unwrap_or_default()),
    }
}
