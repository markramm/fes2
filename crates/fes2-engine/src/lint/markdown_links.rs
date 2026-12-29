//! `broken_link` findings for relative Markdown links (`[text](../other.md)`).
//!
//! A link is broken when no file exists at its path, read relative to the linking file. A link
//! to a file that is not an entry, such as a `README.md`, is fine: it goes somewhere. A link that
//! climbs out of the KB is not checked: lint looks only inside the KB, so a KB cannot learn
//! which files exist elsewhere on the machine that runs it.

use crate::library::KbHandle;
use fes2_index::sync::body_links::resolve_relative_link;
use fes2_model::{BrokenLinkClassification, LintFinding, LintSeverity};
use fes2_patch::ParsedEntry;
use std::collections::BTreeSet;
use std::path::Path;

pub(crate) fn lint_markdown_links(
    handle: &KbHandle,
    parsed: &ParsedEntry,
    (id, rel_path): (&str, &str),
    findings: &mut Vec<LintFinding>,
) {
    let Ok(root) = handle.root_dir().canonicalize() else {
        return;
    };
    let mut seen = BTreeSet::new();
    for link in &parsed.markdown_links {
        let Some(target) = resolve_relative_link(rel_path, &link.path) else {
            continue;
        };
        if !seen.insert(target.clone()) || is_file_inside(&root, &target) {
            continue;
        }
        let mut finding = LintFinding::new(
            handle.name(),
            Some(id.to_owned()),
            rel_path,
            LintSeverity::Error,
            "broken_link",
            format!(
                "link on line {} goes to '{}', and there is no file there",
                link.line, link.path
            ),
        );
        finding.classification = Some(BrokenLinkClassification::Missing);
        findings.push(finding);
    }
}

/// Whether `rel` names a regular file under `root`, after following any symlinks.
fn is_file_inside(root: &Path, rel: &str) -> bool {
    root.join(rel)
        .canonicalize()
        .is_ok_and(|path| path.starts_with(root) && path.is_file())
}
