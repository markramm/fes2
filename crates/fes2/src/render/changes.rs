//! Text, Markdown, JSON lines and MCP summaries for `changes`.

use crate::render::sanitize::sanitize_terminal_inline as s_in;
use fes2_model::{ChangedEntry, ChangesOutcome, GitChangesOutcome};

/// Joins output lines, each cleaned of terminal control sequences: ids, paths, actors and commit
/// subjects all come from files or callers.
fn joined(lines: &[String]) -> String {
    lines.iter().map(|l| s_in(l)).collect::<Vec<_>>().join("\n")
}

fn entry_name(e: &ChangedEntry) -> String {
    match (&e.id, &e.path) {
        (Some(id), _) => format!("{}:{id}", e.kb),
        (None, Some(path)) => format!("{}:{path}", e.kb),
        (None, None) => format!("{} (whole KB)", e.kb),
    }
}

fn entry_line(e: &ChangedEntry) -> String {
    let layers = if e.changed_layers.is_empty() {
        String::new()
    } else {
        format!(" [{}]", e.changed_layers.join(","))
    };
    let times = if e.changes > 1 {
        format!(" ({} changes)", e.changes)
    } else {
        String::new()
    };
    format!(
        "{}  {}{layers} by {}  {}{times}",
        entry_name(e),
        e.last_op,
        e.actors.join(", "),
        e.last_ts,
    )
}

fn header(c: &ChangesOutcome) -> Vec<String> {
    let mut lines = vec![format!(
        "[{}] {} entries changed; next: {}",
        c.library,
        c.entries.len(),
        c.next
    )];
    if c.resync_required {
        lines.push(
            "resync required: the cursor is from another cache or older than the log; reload, then use next"
                .to_owned(),
        );
    }
    if c.truncated {
        lines.push("more changes follow; ask again with next".to_owned());
    }
    lines
}

pub(crate) fn render_changes_text(c: &ChangesOutcome) -> String {
    let mut lines = header(c);
    lines.extend(c.entries.iter().map(entry_line));
    joined(&lines)
}

pub(crate) fn render_changes_markdown(c: &ChangesOutcome) -> String {
    let mut lines: Vec<String> = header(c).into_iter().map(|l| format!("{l}  ")).collect();
    lines.push(String::new());
    lines.push("| Entry | Last change | By | When | Changes |".to_owned());
    lines.push("|---|---|---|---|---|".to_owned());
    for e in &c.entries {
        lines.push(format!(
            "| {} | {} | {} | {} | {} |",
            entry_name(e).replace('|', "\\|"),
            e.last_op,
            e.actors.join(", ").replace('|', "\\|"),
            e.last_ts,
            e.changes
        ));
    }
    joined(&lines)
}

pub(crate) fn summarize_changes_mcp(c: &ChangesOutcome) -> String {
    render_changes_text(c)
}

pub(crate) fn changes_ids(c: &ChangesOutcome) -> String {
    let ids = c
        .entries
        .iter()
        .filter_map(|e| e.id.as_ref().map(|id| format!("{}:{id}", e.kb)))
        .collect::<Vec<_>>();
    joined(&ids)
}

pub(crate) fn render_git_changes_text(g: &GitChangesOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {}..{}: {} commits, {} files",
        g.library,
        g.from,
        g.to,
        g.commits.len(),
        g.files.len()
    )];
    for f in &g.files {
        let name =
            f.id.as_ref()
                .map_or_else(|| f.path.clone(), |id| format!("{id} ({})", f.path));
        match &f.from_path {
            Some(from) => lines.push(format!("{}:{name}  {} from {from}", f.kb, f.status)),
            None => lines.push(format!("{}:{name}  {}", f.kb, f.status)),
        }
    }
    if !g.commits.is_empty() {
        lines.push(String::new());
        for c in &g.commits {
            let short = c.sha.get(..10).unwrap_or(&c.sha);
            lines.push(format!("{short}  {}  {}  {}", c.date, c.author, c.subject));
        }
    }
    joined(&lines)
}

pub(crate) fn render_git_changes_markdown(g: &GitChangesOutcome) -> String {
    let mut lines = vec![
        format!("**{}..{}**: {} commits", g.from, g.to, g.commits.len()),
        String::new(),
        "| KB | Path | Status | Entry |".to_owned(),
        "|---|---|---|---|".to_owned(),
    ];
    for f in &g.files {
        let path = match &f.from_path {
            Some(from) => format!("{from} → {}", f.path),
            None => f.path.clone(),
        };
        lines.push(format!(
            "| {} | {} | {} | {} |",
            f.kb,
            path.replace('|', "\\|"),
            f.status,
            f.id.as_deref().unwrap_or("-")
        ));
    }
    joined(&lines)
}

pub(crate) fn git_changes_ids(g: &GitChangesOutcome) -> String {
    let ids = g
        .files
        .iter()
        .filter_map(|f| f.id.as_ref().map(|id| format!("{}:{id}", f.kb)))
        .collect::<Vec<_>>();
    joined(&ids)
}
