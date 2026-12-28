//! Text, Markdown and MCP summary output for artifact attach, verify and slice outcomes.

use crate::render::markdown::esc_cell;
use crate::render::sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use fes2_model::{ArtifactAttachOutcome, ArtifactSliceOutcome, ArtifactVerifyOutcome};

pub(crate) fn render_artifact_attach_text(a: &ArtifactAttachOutcome) -> String {
    let mode = if a.zero_copy { "zero-copy" } else { "local" };
    let layer_tag = a
        .layer_hash
        .as_deref()
        .map(|h| format!(" layer={}", s_in(h)))
        .unwrap_or_default();
    let mut lines = vec![format!(
        "[{}] kb={} artifact {} ({mode}, records={}, created_blobs={}){layer_tag}",
        s_in(&a.library),
        s_in(&a.kb),
        s_in(&a.source_hash),
        a.records.len(),
        a.created_blobs
    )];
    for rec in &a.records {
        let kind_str = rec
            .layer_kind
            .map_or(rec.record_kind.as_str(), |k| k.as_str());
        let vtl_tag = rec
            .verbatim_text_layer
            .map(|v| format!(" verbatim_text_layer={v}"))
            .unwrap_or_default();
        lines.push(format!(
            "  - {kind_str}: {} ({} bytes){vtl_tag}",
            s_in(rec.content_hash()),
            rec.size_bytes
        ));
    }
    if a.zero_copy && a.layer_hash.is_none() {
        lines.push(format!(
            "  note: no text layer attached; run `fes artifact attach-layer {} --file <text_file> --kind extracted_text` to attach one",
            s_in(&a.source_hash)
        ));
    }
    if !a.superseded_layers.is_empty() {
        let sup: Vec<String> = a.superseded_layers.iter().map(|s| s_in(s)).collect();
        lines.push(format!("  ! superseded layer(s): {}", sup.join(", ")));
    }
    if !a.stale_entries.is_empty() {
        let stale: Vec<String> = a.stale_entries.iter().map(|s| s_in(s)).collect();
        lines.push(format!("  ! flagged stale entries: {}", stale.join(", ")));
    }
    lines.join("\n")
}

pub(crate) fn render_artifact_verify_text(v: &ArtifactVerifyOutcome) -> String {
    let kbs: Vec<String> = v.checked_kbs.iter().map(|k| s_in(k)).collect();
    let mut lines = vec![format!(
        "[{}] artifact verify kbs=[{}] checked={} verified={} errors={}",
        s_in(&v.library),
        kbs.join(", "),
        v.checked_artifacts,
        v.verified_count,
        v.error_count
    )];
    for issue in &v.issues {
        let entry_tag = issue
            .entry_id
            .as_deref()
            .map(|id| format!(" ({})", s_in(id)))
            .unwrap_or_default();
        lines.push(format!(
            "  [ERROR] {}:{} [{}]{entry_tag}: {}",
            s_in(&issue.kb),
            s_in(&issue.path),
            issue.kind.as_str(),
            s_in(&issue.message)
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_artifact_slice_text(s: &ArtifactSliceOutcome) -> String {
    let layer_tag = s
        .layer_hash
        .as_deref()
        .map(|h| format!(" layer={}", s_in(h)))
        .unwrap_or_default();
    let vtl_tag = s
        .verbatim_text_layer
        .map(|v| format!(" verbatim_text_layer={v}"))
        .unwrap_or_default();
    format!(
        "[{}] kb={} {} ({}, L{}..L{}/{}, slice_sha256={}){layer_tag}{vtl_tag}\n{}",
        s_in(&s.library),
        s_in(&s.kb),
        s_in(&s.source_hash),
        s_in(&s.locator),
        s.start_line,
        s.end_line,
        s.total_lines,
        s_in(&s.slice_sha256),
        s_ml(&s.content)
    )
}

pub(crate) fn render_artifact_attach_markdown(a: &ArtifactAttachOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Artifact Attached (`{}` / `{}`)",
            s_in(&a.library),
            s_in(&a.kb)
        ),
        String::new(),
        format!(
            "- `source_hash`: `{}` | zero_copy=`{}` | created_blobs={}",
            s_in(&a.source_hash),
            a.zero_copy,
            a.created_blobs
        ),
    ];
    if let Some(lh) = &a.layer_hash {
        lines.push(format!("- `layer_hash`: `{}`", s_in(lh)));
    } else if a.zero_copy {
        lines.push(format!(
            "- Note: no text layer attached; run `fes artifact attach-layer {} --file <text_file> --kind extracted_text` to attach one",
            s_in(&a.source_hash)
        ));
    }
    if !a.superseded_layers.is_empty() {
        let sup: Vec<String> = a.superseded_layers.iter().map(|s| s_in(s)).collect();
        lines.push(format!("- Superseded layers: `{}`", sup.join("`, `")));
    }
    if !a.stale_entries.is_empty() {
        let stale: Vec<String> = a.stale_entries.iter().map(|s| s_in(s)).collect();
        lines.push(format!("- Flagged stale entries: `{}`", stale.join("`, `")));
    }
    lines.join("\n")
}

pub(crate) fn render_artifact_verify_markdown(v: &ArtifactVerifyOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Artifact Verify (`{}`): checked={}, verified={}, errors={}",
            s_in(&v.library),
            v.checked_artifacts,
            v.verified_count,
            v.error_count
        ),
        String::new(),
    ];
    if v.issues.is_empty() {
        lines.push("_All artifacts verified._".to_owned());
    } else {
        lines.push("| KB | Kind | Path | Message |".to_owned());
        lines.push("| --- | --- | --- | --- |".to_owned());
        for issue in &v.issues {
            lines.push(format!(
                "| `{}` | `{}` | `{}` | {} |",
                esc_cell(&issue.kb),
                issue.kind.as_str(),
                esc_cell(&issue.path),
                esc_cell(&issue.message)
            ));
        }
    }
    lines.join("\n")
}

pub(crate) fn render_artifact_slice_markdown(s: &ArtifactSliceOutcome) -> String {
    format!(
        "## Artifact Slice `{}` (`{}`)\n\n- Lines: {}..{} / {}\n- `slice_sha256`: `{}`\n\n```text\n{}\n```",
        s_in(s.layer_hash.as_deref().unwrap_or(&s.source_hash)),
        s_in(&s.locator),
        s.start_line,
        s.end_line,
        s.total_lines,
        s_in(&s.slice_sha256),
        s_ml(&s.content)
    )
}

pub(crate) fn summarize_artifact_attach_mcp(a: &ArtifactAttachOutcome) -> String {
    format!(
        "[{}] kb={} artifact {} zero_copy={} records={} superseded={} stale_entries={}",
        a.library,
        a.kb,
        a.source_hash,
        a.zero_copy,
        a.records.len(),
        a.superseded_layers.len(),
        a.stale_entries.len()
    )
}

pub(crate) fn summarize_artifact_verify_mcp(v: &ArtifactVerifyOutcome) -> String {
    format!(
        "[{}] artifact verify checked={} verified={} errors={}",
        v.library, v.checked_artifacts, v.verified_count, v.error_count
    )
}

pub(crate) fn summarize_artifact_slice_mcp(s: &ArtifactSliceOutcome) -> String {
    format!(
        "[{}] kb={} slice {} ({}, L{}..L{}/{}, {})",
        s.library,
        s.kb,
        s.layer_hash.as_deref().unwrap_or(&s.source_hash),
        s.locator,
        s.start_line,
        s.end_line,
        s.total_lines,
        s.slice_sha256
    )
}
