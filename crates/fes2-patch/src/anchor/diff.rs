//! Builds the before-and-after report for a stale anchor: the recorded and current hashes and
//! excerpts, a unified diff when both excerpts exist, and the reason the anchor went stale.

use crate::anchor::{evaluate_verification, extract_target_excerpt};
use crate::document::ParsedEntry;
use crate::patcher::render_unified_diff;
use fes2_model::{MetaAnchorTarget, MetaRecord, StaleAnchorDiff, VerificationStatus};

/// Computes structured prior-vs-current diff ONLY when `status` is `VerificationStatus::Stale`.
pub fn compute_stale_anchor_diff(
    doc: &ParsedEntry,
    record: &MetaRecord,
    status: &VerificationStatus,
) -> Option<StaleAnchorDiff> {
    let VerificationStatus::Stale {
        recorded_hash,
        current_hash,
        reason: status_reason,
    } = status
    else {
        return None;
    };
    let parsed_target = MetaAnchorTarget::parse(&record.target).ok();
    let current_excerpt = parsed_target
        .as_ref()
        .and_then(|t| extract_target_excerpt(doc, t, record.quote.as_deref()).ok())
        .map(|(text, _)| text);
    let prior_excerpt = record.anchored_excerpt.clone().or_else(|| {
        (record.target == "quote")
            .then(|| record.quote.clone())
            .flatten()
    });

    let is_layer_superseded = status_reason.starts_with("anchored artifact layer_hash ")
        && matches!(
            evaluate_verification(doc, record),
            Some(VerificationStatus::Fresh)
        );
    if is_layer_superseded {
        return Some(StaleAnchorDiff {
            target: record.target.clone(),
            prior_hash: recorded_hash.clone(),
            current_hash: current_hash.clone(),
            prior_excerpt,
            current_excerpt,
            unified_diff: None,
            reason: "layer_superseded".to_owned(),
        });
    }

    if current_hash.is_none() {
        let reason = if status_reason.starts_with("ambiguous duplicate block id") {
            "ambiguous_anchor"
        } else {
            "anchor_removed"
        };
        return Some(StaleAnchorDiff {
            target: record.target.clone(),
            prior_hash: recorded_hash.clone(),
            current_hash: None,
            prior_excerpt,
            current_excerpt: None,
            unified_diff: None,
            reason: reason.to_owned(),
        });
    }

    match (prior_excerpt, current_excerpt) {
        (Some(prior), Some(current)) => {
            let unified_diff = build_excerpt_unified_diff(&record.target, &prior, &current);
            let reason = if unified_diff.is_none() && prior == current {
                "modified_beyond_excerpt"
            } else {
                "content_modified"
            };
            Some(StaleAnchorDiff {
                target: record.target.clone(),
                prior_hash: recorded_hash.clone(),
                current_hash: current_hash.clone(),
                unified_diff,
                prior_excerpt: Some(prior),
                current_excerpt: Some(current),
                reason: reason.to_owned(),
            })
        }
        (None, current) => Some(StaleAnchorDiff {
            target: record.target.clone(),
            prior_hash: recorded_hash.clone(),
            current_hash: current_hash.clone(),
            prior_excerpt: None,
            current_excerpt: current,
            unified_diff: None,
            reason: "prior_excerpt_unavailable".to_owned(),
        }),
        (prior, None) => Some(StaleAnchorDiff {
            target: record.target.clone(),
            prior_hash: recorded_hash.clone(),
            current_hash: current_hash.clone(),
            prior_excerpt: prior,
            current_excerpt: None,
            unified_diff: None,
            reason: "anchor_removed".to_owned(),
        }),
    }
}

fn build_excerpt_unified_diff(target: &str, prior: &str, current: &str) -> Option<String> {
    let mut old_buf = prior.to_owned();
    if !old_buf.ends_with('\n') {
        old_buf.push('\n');
    }
    let mut new_buf = current.to_owned();
    if !new_buf.ends_with('\n') {
        new_buf.push('\n');
    }
    let diff = render_unified_diff(target, &old_buf, &new_buf);
    (!diff.is_empty()).then_some(diff)
}
