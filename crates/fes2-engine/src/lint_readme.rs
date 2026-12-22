//! `readme_not_an_entry`: a `README.md` whose frontmatter says it is an entry.
//!
//! No README is read as an entry (ADR-0055 §2), so one that declares `id:` or `type:` is missing
//! from every query and link without another sign.

use crate::library::KbHandle;
use fes2_model::{FesError, LintFinding, LintSeverity};
use fes2_patch::parse_entry_lenient;

pub(crate) fn lint_readme_entries(
    handle: &KbHandle,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    for (rel_path, abs_path) in fes2_index::readme_files(handle.root_dir(), handle.schema())? {
        let Ok(raw) = std::fs::read_to_string(&abs_path) else {
            continue;
        };
        let Ok(parsed) = parse_entry_lenient(&raw, "readme") else {
            continue;
        };
        let declares = |key: &str| parsed.key_spans.iter().any(|span| span.key == key);
        let key = match (declares("id"), declares("type")) {
            (true, _) => "id",
            (false, true) => "type",
            (false, false) => continue,
        };
        let mut finding = LintFinding::new(
            handle.name(),
            None,
            rel_path,
            LintSeverity::Warning,
            "readme_not_an_entry",
            format!(
                "this file has `{key}:` in its frontmatter, but a README is never read as an entry"
            ),
        );
        finding.hint = Some(
            "Rename the file, for example to `index.md`, to make it an entry. If it is not one, \
             remove `id:` and `type:` or list it under `ignore_globs`."
                .to_owned(),
        );
        findings.push(finding);
    }
    Ok(())
}
