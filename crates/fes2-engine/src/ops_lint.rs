use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::library_cache::is_unreadable_error;
use crate::lint_topology::lint_kb_topology;
use crate::validate::{validate_entry_fields_for_lint, LintValidationContext};
use crate::validate_state_rules::lint_kb_unique_while_open;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    Capability, EpistemicState, ErrorCode, FesError, LintFinding, LintOutcome, LintRequest,
    LintSeverity, ReadScope, KNOWN_LINT_RULES,
};
use fes2_patch::{parse_entry, parse_entry_lenient, parse_meta_jsonl};
use fes2_protocols::lint_protocol_gates;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MinSeverityFilter {
    Warning,
    Error,
}

impl MinSeverityFilter {
    fn parse(raw: Option<&str>) -> Result<Self, FesError> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None => Ok(Self::Warning),
            Some(s) if s.eq_ignore_ascii_case("warning") || s.eq_ignore_ascii_case("warn") => {
                Ok(Self::Warning)
            }
            Some(s) if s.eq_ignore_ascii_case("error") || s.eq_ignore_ascii_case("err") => {
                Ok(Self::Error)
            }
            Some(other) => Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid lint min_severity '{other}'; expected 'error' or 'warning'"),
            )),
        }
    }
}

fn normalize_lint_rule(raw: &str) -> Result<String, FesError> {
    let lower = raw.trim().to_ascii_lowercase();
    let canonical = match lower.as_str() {
        "schema" => "schema_validation",
        other => other,
    };
    if KNOWN_LINT_RULES.contains(&canonical) {
        return Ok(canonical.to_owned());
    }
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        format!(
            "unknown lint rule '{}'; valid rules: {}",
            raw.trim(),
            KNOWN_LINT_RULES.join(", ")
        ),
    )
    .with_did_you_mean(KNOWN_LINT_RULES.iter().map(|s| (*s).to_owned()).collect()))
}

pub fn exec_lint(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &LintRequest,
) -> Result<LintOutcome, FesError> {
    if req.limit == Some(0) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "lint limit must be >= 1",
        ));
    }
    let mut rule_filter = BTreeSet::new();
    for raw_rule in &req.rules {
        if !raw_rule.trim().is_empty() {
            rule_filter.insert(normalize_lint_rule(raw_rule)?);
        }
    }
    let min_severity = MinSeverityFilter::parse(req.min_severity.as_deref())?;
    let handles: Vec<&KbHandle> = if let Some(kb) = &req.kb {
        vec![scoped.resolve_kb_for(Some(kb), Capability::Read)?]
    } else {
        scoped.authorized_handles(Capability::Read)
    };
    let scope = scoped.read_scope();

    let mut findings = Vec::new();
    let mut checked_entries = 0usize;
    let mut unreadable_kbs = if req.kb.is_none() {
        scoped.unreadable_kbs()
    } else {
        Vec::new()
    };
    for handle in handles {
        let vctx = LintValidationContext {
            scoped,
            handle,
            index,
            scope: &scope,
            permissive: req.permissive,
        };
        let mut kb_checked = 0usize;
        let mut kb_findings = Vec::new();
        match lint_single_kb(&vctx, &mut kb_checked, &mut kb_findings) {
            Ok(()) => {
                checked_entries += kb_checked;
                findings.extend(kb_findings);
            }
            Err(err) if req.kb.is_none() && is_unreadable_error(&err) => {
                unreadable_kbs.push(fes2_model::UnreadableKb {
                    kb: handle.name().to_owned(),
                    path: handle.root_dir().to_string_lossy().into_owned(),
                    error_code: err.code,
                    reason: err.message,
                });
            }
            Err(err) => return Err(err),
        }
    }
    unreadable_kbs.sort_by(|a, b| a.kb.cmp(&b.kb));

    if !rule_filter.is_empty() {
        findings.retain(|f| rule_filter.contains(&f.rule.to_ascii_lowercase()));
    }
    if min_severity == MinSeverityFilter::Error {
        findings.retain(|f| f.severity == LintSeverity::Error);
    }

    let error_count = findings
        .iter()
        .filter(|f| f.severity == LintSeverity::Error)
        .count();
    let warning_count = findings
        .iter()
        .filter(|f| f.severity == LintSeverity::Warning)
        .count();

    let truncated = req.limit.is_some_and(|lim| findings.len() > lim);
    if let Some(lim) = req.limit {
        findings.truncate(lim);
    }

    Ok(LintOutcome {
        library: scoped.library_name().to_owned(),
        checked_entries,
        error_count,
        warning_count,
        truncated,
        findings,
        unreadable_kbs,
    })
}

fn lint_kb_index_hygiene(
    handle: &KbHandle,
    index: &SqliteIndex,
    checked_entries: &mut usize,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    for corrupt_rel in index.list_corrupt_files(handle.name())? {
        if handle.schema().is_ignored_path(&corrupt_rel) {
            continue;
        }
        *checked_entries += 1;
        let msg = match handle.read_entry_raw(&corrupt_rel) {
            Ok(raw) => match parse_entry(&raw) {
                Ok(_) => "entry failed lenient frontmatter/ID validation during sync".to_owned(),
                Err(err) => err.message,
            },
            Err(err) => err.message,
        };
        findings.push(LintFinding {
            kb: handle.name().to_owned(),
            id: None,
            path: corrupt_rel,
            severity: LintSeverity::Error,
            rule: "frontmatter_syntax".to_owned(),
            message: msg,
        });
    }

    for (dup_id, rel_paths) in index.list_duplicate_ids(handle.name())? {
        for rel in &rel_paths {
            findings.push(LintFinding {
                kb: handle.name().to_owned(),
                id: Some(dup_id.clone()),
                path: rel.clone(),
                severity: LintSeverity::Error,
                rule: "duplicate_id".to_owned(),
                message: format!(
                    "duplicate entry id '{dup_id}' shared across: {}",
                    rel_paths.join(", ")
                ),
            });
        }
    }

    for (meta_rel, entry_id) in index.list_corrupt_meta_files(handle.name())? {
        let full_path = handle.root_dir().join(&meta_rel);
        let msg = match std::fs::read_to_string(&full_path) {
            Ok(raw) => match parse_meta_jsonl(&raw) {
                Ok(_) => format!("corrupt meta ledger '{meta_rel}'"),
                Err(err) => format!("{meta_rel}: {}", err.message),
            },
            Err(err) => format!("failed reading '{meta_rel}': {err}"),
        };
        findings.push(LintFinding {
            kb: handle.name().to_owned(),
            id: Some(entry_id),
            path: meta_rel,
            severity: LintSeverity::Error,
            rule: "corrupt_meta".to_owned(),
            message: msg,
        });
    }

    for (meta_rel, entry_id) in index.list_orphan_meta_files(handle.name())? {
        findings.push(LintFinding {
            kb: handle.name().to_owned(),
            id: Some(entry_id.clone()),
            path: meta_rel,
            severity: LintSeverity::Warning,
            rule: "orphan_meta".to_owned(),
            message: format!("meta ledger references missing entry '{entry_id}'"),
        });
    }
    Ok(())
}

fn lint_single_kb(
    vctx: &LintValidationContext<'_>,
    checked_entries: &mut usize,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    let handle = vctx.handle;
    let index = vctx.index;
    let scope = vctx.scope;
    lint_kb_index_hygiene(handle, index, checked_entries, findings)?;
    lint_kb_topology(handle, index, scope, findings)?;
    lint_kb_unique_while_open(handle, index, findings)?;
    let rows = index.list_kb_entries_with_paths(handle.name())?;

    for (id, etype, rel_path) in rows {
        if handle.schema().is_ignored_path(&rel_path) {
            continue;
        }
        *checked_entries += 1;
        let raw = handle.read_entry_raw(&rel_path)?;
        let parsed = match parse_entry_lenient(&raw, &id) {
            Ok(p) => p,
            Err(err) => {
                findings.push(LintFinding {
                    kb: handle.name().to_owned(),
                    id: Some(id),
                    path: rel_path,
                    severity: LintSeverity::Error,
                    rule: "frontmatter_syntax".to_owned(),
                    message: err.message,
                });
                continue;
            }
        };

        if let Err(err) = validate_entry_fields_for_lint(vctx, &etype, &parsed.fields) {
            findings.push(LintFinding {
                kb: handle.name().to_owned(),
                id: Some(id.clone()),
                path: rel_path.clone(),
                severity: LintSeverity::Error,
                rule: "schema_validation".to_owned(),
                message: err.message,
            });
        }

        if let Some(tspec) = handle.schema().types.get(&etype) {
            if tspec.enforce_path {
                if let Some(def_path) = &tspec.default_path {
                    let expected_prefix = def_path.split('{').next().unwrap_or("");
                    if !expected_prefix.is_empty() && !rel_path.starts_with(expected_prefix) {
                        findings.push(LintFinding {
                            kb: handle.name().to_owned(),
                            id: Some(id.clone()),
                            path: rel_path.clone(),
                            severity: LintSeverity::Error,
                            rule: "enforce_path".to_owned(),
                            message: format!(
                                "type '{etype}' requires path under '{expected_prefix}'"
                            ),
                        });
                    }
                }
            }
            findings.extend(lint_protocol_gates(
                index,
                handle.name(),
                &id,
                &rel_path,
                tspec,
                &parsed,
            ));
        }

        let direct_status = parsed
            .fields
            .get("status")
            .and_then(serde_json::Value::as_str);
        check_links_and_epistemic(
            handle,
            index,
            scope,
            (&id, &rel_path, direct_status),
            findings,
        )?;
    }
    Ok(())
}

fn check_links_and_epistemic(
    handle: &KbHandle,
    index: &SqliteIndex,
    scope: &ReadScope,
    (id, rel_path, direct_status): (&str, &str, Option<&str>),
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    for (rel, dst_kb, dst_id) in index.outgoing_links_in_scope(handle.name(), id, scope)? {
        if index.resolve_link_target(&dst_kb, &dst_id).is_none() {
            findings.push(LintFinding {
                kb: handle.name().to_owned(),
                id: Some(id.to_owned()),
                path: rel_path.to_owned(),
                severity: LintSeverity::Error,
                rule: "broken_link".to_owned(),
                message: format!("unresolved {rel} target '{dst_kb}:{dst_id}'"),
            });
        }
    }

    let ep = compute_epistemic_summary(index, handle.name(), id)?;
    if direct_status.is_some_and(|s| s.eq_ignore_ascii_case("verified"))
        && ep.state != EpistemicState::Verified
    {
        findings.push(LintFinding {
            kb: handle.name().to_owned(),
            id: Some(id.to_owned()),
            path: rel_path.to_owned(),
            severity: LintSeverity::Warning,
            rule: "status_epistemic_mismatch".to_owned(),
            message: format!(
                "frontmatter status is 'verified' while computed epistemic_state is '{}'",
                ep.state.as_str()
            ),
        });
    }
    if ep.stale_anchors > 0 {
        findings.push(LintFinding {
            kb: handle.name().to_owned(),
            id: Some(id.to_owned()),
            path: rel_path.to_owned(),
            severity: LintSeverity::Warning,
            rule: "stale_verification".to_owned(),
            message: format!("{} verification anchor(s) are stale", ep.stale_anchors),
        });
    }
    for comp in &ep.compromised_premises {
        findings.push(LintFinding {
            kb: handle.name().to_owned(),
            id: Some(id.to_owned()),
            path: rel_path.to_owned(),
            severity: LintSeverity::Warning,
            rule: "compromised_premise".to_owned(),
            message: format!(
                "depends on compromised premise '{}:{}' ({})",
                comp.kb, comp.id, comp.reason
            ),
        });
    }
    Ok(())
}
