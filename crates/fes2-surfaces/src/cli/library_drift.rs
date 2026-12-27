//! Human-readable (text, markdown, ids) rendering for `fes library which` and `fes library diff`.

use crate::render::markdown::esc_cell;
use crate::render::sanitize::sanitize_terminal_inline as s_in;
use fes2_model::{LibraryDiffOutcome, LibraryWhichOutcome};

pub(crate) fn render_which_ids(w: &LibraryWhichOutcome) -> String {
    w.kbs
        .iter()
        .map(|k| format!("{}:{}", s_in(&w.library_name), s_in(&k.kb)))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn render_diff_ids(d: &LibraryDiffOutcome) -> String {
    let mut ids = Vec::new();
    for k in &d.only_in_active {
        ids.push(format!("+{}", s_in(&k.kb)));
    }
    for k in &d.only_in_other {
        ids.push(format!("-{}", s_in(&k.kb)));
    }
    for item in &d.drifted {
        ids.push(format!("~{}", s_in(&item.kb)));
    }
    ids.join("\n")
}

pub(crate) fn render_which_text(w: &LibraryWhichOutcome) -> String {
    let mut lines = vec![
        format!("library: {}", s_in(&w.library_name)),
        format!("source_kind: {}", s_in(&w.source_kind)),
        format!("active_config: {}", s_in(&w.active_config_path)),
        format!("precedence: {}", s_in(&w.precedence_reason)),
    ];
    if w.kbs.is_empty() {
        lines.push("kbs: (none)".to_owned());
    } else {
        lines.push("kbs:".to_owned());
        for k in &w.kbs {
            let ro = if k.read_only { " [read_only]" } else { "" };
            let missing = if k.exists { "" } else { " [missing]" };
            lines.push(format!(
                "  {}{ro}{missing} -> {}",
                s_in(&k.kb),
                s_in(&k.path)
            ));
        }
    }
    if w.shadowed_configs.is_empty() {
        lines.push("shadowed_configs: (none)".to_owned());
    } else {
        lines.push("shadowed_configs:".to_owned());
        for sh in &w.shadowed_configs {
            let lib_part = sh
                .library_name
                .as_deref()
                .map(|n| format!(" library={}", s_in(n)))
                .unwrap_or_default();
            lines.push(format!(
                "  - [{}]{lib_part} {} (kbs={}, {})",
                s_in(&sh.source_kind),
                s_in(&sh.config_path),
                sh.kb_count,
                s_in(&sh.reason)
            ));
        }
    }
    lines.join("\n")
}

pub(crate) fn render_which_markdown(w: &LibraryWhichOutcome) -> String {
    let mut lines = vec![
        format!("## Active Library (`{}`)", esc_cell(&w.library_name)),
        String::new(),
        format!("- Source kind: `{}`", s_in(&w.source_kind)),
        format!("- Active config: `{}`", s_in(&w.active_config_path)),
        format!("- Precedence: {}", s_in(&w.precedence_reason)),
        String::new(),
    ];
    if w.kbs.is_empty() {
        lines.push("_No knowledge bases configured._".to_owned());
    } else {
        lines.push("| KB | Read-Only | Exists | Path |".to_owned());
        lines.push("| --- | --- | --- | --- |".to_owned());
        for k in &w.kbs {
            lines.push(format!(
                "| `{}` | {} | {} | `{}` |",
                esc_cell(&k.kb),
                k.read_only,
                k.exists,
                esc_cell(&k.path)
            ));
        }
    }
    lines.push(String::new());
    lines.push("### Shadowed / Competing Configs".to_owned());
    lines.push(String::new());
    if w.shadowed_configs.is_empty() {
        lines.push("_None._".to_owned());
    } else {
        lines.push("| Source | Library | KBs | Path | Reason |".to_owned());
        lines.push("| --- | --- | --- | --- | --- |".to_owned());
        for sh in &w.shadowed_configs {
            let lib_cell = sh.library_name.as_deref().unwrap_or("-");
            lines.push(format!(
                "| `{}` | `{}` | {} | `{}` | {} |",
                esc_cell(&sh.source_kind),
                esc_cell(lib_cell),
                sh.kb_count,
                esc_cell(&sh.config_path),
                esc_cell(&sh.reason)
            ));
        }
    }
    lines.join("\n")
}

pub(crate) fn render_diff_text(d: &LibraryDiffOutcome) -> String {
    let mut lines = vec![format!(
        "active: {} [{}] ({})",
        s_in(&d.active_library),
        s_in(&d.active_source_kind),
        s_in(&d.active_config_path)
    )];
    if !d.has_competing_config {
        lines.push("status: no competing library config found".to_owned());
        return lines.join("\n");
    }
    lines.push(format!(
        "other: {} [{}] ({})",
        s_in(d.other_library.as_deref().unwrap_or("-")),
        s_in(d.other_source_kind.as_deref().unwrap_or("-")),
        s_in(d.other_config_path.as_deref().unwrap_or("-"))
    ));
    if !d.has_drift {
        lines.push(format!(
            "status: no drift ({} matching KB(s))",
            d.matching_count
        ));
        return lines.join("\n");
    }
    lines.push(format!(
        "status: drift detected (only_in_active={}, only_in_other={}, drifted={}, matching={})",
        d.only_in_active.len(),
        d.only_in_other.len(),
        d.drifted.len(),
        d.matching_count
    ));
    for k in &d.only_in_active {
        let ro = if k.read_only { " [read_only]" } else { "" };
        lines.push(format!(
            "  + only in active: {}{ro} -> {}",
            s_in(&k.kb),
            s_in(&k.path)
        ));
    }
    for k in &d.only_in_other {
        let ro = if k.read_only { " [read_only]" } else { "" };
        lines.push(format!(
            "  - only in other: {}{ro} -> {}",
            s_in(&k.kb),
            s_in(&k.path)
        ));
    }
    for item in &d.drifted {
        let mut diffs = Vec::new();
        if item.path_differs {
            diffs.push(format!(
                "path active='{}' vs other='{}'",
                s_in(&item.active_path),
                s_in(&item.other_path)
            ));
        }
        if item.read_only_differs {
            diffs.push(format!(
                "read_only active={} vs other={}",
                item.active_read_only, item.other_read_only
            ));
        }
        lines.push(format!(
            "  ~ drifted {}: {}",
            s_in(&item.kb),
            diffs.join("; ")
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_diff_markdown(d: &LibraryDiffOutcome) -> String {
    let mut lines = vec![
        "## Library Drift Diff".to_owned(),
        String::new(),
        format!(
            "- Active: `{}` (`{}` — `{}`)",
            s_in(&d.active_library),
            s_in(&d.active_source_kind),
            s_in(&d.active_config_path)
        ),
    ];
    if !d.has_competing_config {
        lines.push("- Status: **no competing library config found**".to_owned());
        return lines.join("\n");
    }
    lines.push(format!(
        "- Other: `{}` (`{}` — `{}`)",
        s_in(d.other_library.as_deref().unwrap_or("-")),
        s_in(d.other_source_kind.as_deref().unwrap_or("-")),
        s_in(d.other_config_path.as_deref().unwrap_or("-"))
    ));
    if !d.has_drift {
        lines.push(format!(
            "- Status: **no drift** ({} matching KB(s))",
            d.matching_count
        ));
        return lines.join("\n");
    }
    lines.push(format!(
        "- Status: **drift detected** (only in active: {}, only in other: {}, drifted: {}, matching: {})",
        d.only_in_active.len(),
        d.only_in_other.len(),
        d.drifted.len(),
        d.matching_count
    ));
    lines.push(String::new());
    lines.push("| KB | Change | Active | Other |".to_owned());
    lines.push("| --- | --- | --- | --- |".to_owned());
    for k in &d.only_in_active {
        lines.push(format!(
            "| `{}` | only_in_active | `{}` (ro={}) | - |",
            esc_cell(&k.kb),
            esc_cell(&k.path),
            k.read_only
        ));
    }
    for k in &d.only_in_other {
        lines.push(format!(
            "| `{}` | only_in_other | - | `{}` (ro={}) |",
            esc_cell(&k.kb),
            esc_cell(&k.path),
            k.read_only
        ));
    }
    for item in &d.drifted {
        let mut kind = Vec::new();
        if item.path_differs {
            kind.push("path");
        }
        if item.read_only_differs {
            kind.push("read_only");
        }
        lines.push(format!(
            "| `{}` | drifted ({}) | `{}` (ro={}) | `{}` (ro={}) |",
            esc_cell(&item.kb),
            kind.join("+"),
            esc_cell(&item.active_path),
            item.active_read_only,
            esc_cell(&item.other_path),
            item.other_read_only
        ));
    }
    lines.join("\n")
}
