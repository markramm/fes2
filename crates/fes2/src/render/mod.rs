//! Turns an [`Outcome`] into what the caller asked for: text, JSON, JSONL, ids, YAML, Markdown or
//! the agent format.

pub(crate) mod agent;
pub(crate) mod artifact;
pub(crate) mod changes;
pub(crate) mod claims;
pub(crate) mod json;
pub(crate) mod markdown;
pub(crate) mod markdown_ops;
pub(crate) mod markdown_queue;
pub(crate) mod meta;
pub(crate) mod orient;
pub(crate) mod outline;
pub mod queue;
pub(crate) mod reports;
pub mod sanitize;
pub mod schema;
pub(crate) mod schema_compact;
pub(crate) mod schema_protocols;
pub mod style;
pub(crate) mod text;

use crate::cli::args::OutputFormat;
use crate::render::json::{outcome_value_for_render, render_jsonl_outcome};
use crate::render::markdown::render_markdown_outcome;
use crate::render::meta::slice_meta_for_limit;
pub use crate::render::sanitize::{render_error, RenderOptions};
use crate::render::sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use fes2_model::Outcome;

pub(crate) use text::{epistemic_badge, format_neighbor_status, render_text_outcome};

#[derive(Debug, Clone, Copy, Default)]
pub struct RenderView {
    pub hide_entry_fields: bool,
    pub projected_fields: bool,
    pub tags_only: bool,
    pub meta_latest_only: bool,
    pub meta_compact: bool,
    pub meta_limit: Option<usize>,
    pub schema_compact: bool,
    pub verbose: bool,
    pub color: bool,
    pub terminal: RenderOptions,
}

pub fn render_outcome(outcome: &Outcome, format: OutputFormat) -> String {
    render_outcome_with_view(outcome, format, RenderView::default())
}

pub fn render_outcome_with_opts(
    outcome: &Outcome,
    format: OutputFormat,
    hide_entry_fields: bool,
) -> String {
    render_outcome_with_view(
        outcome,
        format,
        RenderView {
            hide_entry_fields,
            ..RenderView::default()
        },
    )
}

pub fn render_outcome_with_view(
    outcome: &Outcome,
    format: OutputFormat,
    view: RenderView,
) -> String {
    match format {
        OutputFormat::Json => {
            if let (Outcome::Meta(m), Some(lim)) = (outcome, view.meta_limit) {
                let sliced = Outcome::Meta(slice_meta_for_limit(m, lim));
                return serde_json::to_string_pretty(&sliced).unwrap_or_else(|_| "{}".to_owned());
            }
            if let Some(val) = outcome_value_for_render(outcome, view) {
                return serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_owned());
            }
            serde_json::to_string_pretty(outcome).unwrap_or_else(|_| "{}".to_owned())
        }
        OutputFormat::Jsonl => {
            if let (Outcome::Meta(m), Some(lim)) = (outcome, view.meta_limit) {
                let sliced = Outcome::Meta(slice_meta_for_limit(m, lim));
                return render_jsonl_outcome(&sliced, view.tags_only, view.hide_entry_fields);
            }
            render_jsonl_outcome(outcome, view.tags_only, view.hide_entry_fields)
        }
        OutputFormat::Ids => render_ids_outcome(outcome, view.tags_only),
        OutputFormat::Yaml => {
            if let (Outcome::Meta(m), Some(lim)) = (outcome, view.meta_limit) {
                let sliced = Outcome::Meta(slice_meta_for_limit(m, lim));
                return fes2_model::yaml::to_string(&sliced).unwrap_or_else(|_| "---\n".to_owned());
            }
            if let Some(val) = outcome_value_for_render(outcome, view) {
                return fes2_model::yaml::to_string(&val).unwrap_or_else(|_| "---\n".to_owned());
            }
            fes2_model::yaml::to_string(outcome).unwrap_or_else(|_| "---\n".to_owned())
        }
        OutputFormat::Text => {
            let rendered = render_text_outcome(outcome, view);
            if view.color {
                rendered
            } else {
                s_ml(&rendered)
            }
        }
        OutputFormat::Markdown => s_ml(&render_markdown_outcome(outcome, view)),
        OutputFormat::Agent => crate::render::agent::render_agent_outcome(outcome, view),
    }
}

fn join_s_in(items: &[String]) -> String {
    items.iter().map(|s| s_in(s)).collect::<Vec<_>>().join(", ")
}

fn render_ids_outcome(outcome: &Outcome, tags_only: bool) -> String {
    match outcome {
        Outcome::Query(q) if tags_only => q
            .facets
            .get("tags")
            .into_iter()
            .flatten()
            .filter(|b| b.value != "(unset)")
            .map(|b| s_in(&b.value))
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::Query(q) => q
            .hits
            .iter()
            .map(|h| s_in(&h.entry_ref))
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueReady(r) => r
            .items
            .iter()
            .map(|i| s_in(&i.entry_ref))
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueReviewQueue(r) => r
            .items
            .iter()
            .map(|i| s_in(&i.entry_ref))
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueOldest(o) => o
            .items
            .iter()
            .map(|i| s_in(&i.item.entry_ref))
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueRetestDue(r) => r
            .items
            .iter()
            .map(|i| s_in(&i.item.entry_ref))
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueAsks(a) => a
            .items
            .iter()
            .map(|i| s_in(&i.entry_ref))
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueCheckReady(c) => s_in(&c.entry_ref),
        Outcome::QueuePullNext(p) => p
            .item
            .as_ref()
            .map(|i| s_in(&i.entry_ref))
            .unwrap_or_default(),
        Outcome::QueueReview(r) => format!("{}:{}", s_in(&r.kb), s_in(&r.id)),
        Outcome::Entry(e) => s_in(&e.entry_ref),
        Outcome::Entries(list) => list
            .iter()
            .map(|e| s_in(&e.entry_ref))
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::Write(w) => s_in(&w.entry_ref),
        Outcome::Section(s) => s_in(&s.entry_ref),
        Outcome::Lease(l) => format!("{}:{}", s_in(&l.kb), s_in(&l.id)),
        Outcome::Neighbors(n) => n
            .edges
            .iter()
            .map(|e| format!("{}:{}", s_in(&e.kb), s_in(&e.id)))
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::Orient(o) => {
            if let Some(f) = &o.focal_entry {
                s_in(&f.entry_ref)
            } else {
                String::new()
            }
        }
        Outcome::Changes(c) => changes::changes_ids(c),
        Outcome::GitChanges(g) => changes::git_changes_ids(g),
        Outcome::Claims(c) => claims::claim_ids(c, s_in),
        Outcome::Init(_)
        | Outcome::Meta(_)
        | Outcome::MetaStaleDiff(_)
        | Outcome::MetaInline(_)
        | Outcome::Schema(_)
        | Outcome::Lint(_)
        | Outcome::Feedback(_)
        | Outcome::QueueBoard(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactAttach(_)
        | Outcome::ArtifactVerify(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_) => String::new(),
    }
}
