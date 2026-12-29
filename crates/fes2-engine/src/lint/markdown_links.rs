//! `broken_link` findings for relative Markdown links (`[text](../other.md)`).
//!
//! A link is broken when no file exists at its path, read relative to the linking file. A link
//! to a file that is not an entry, such as a `README.md`, is fine: it goes somewhere.

use crate::library::KbHandle;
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
    let entry_dir = handle.root_dir().join(
        Path::new(rel_path)
            .parent()
            .unwrap_or_else(|| Path::new("")),
    );
    let mut seen = BTreeSet::new();
    for link in &parsed.markdown_links {
        if !seen.insert(link.path.as_str()) || entry_dir.join(&link.path).exists() {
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
