use crate::library::{KbHandle, LibraryContext};
use crate::validate::validate_entry_fields;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    EpistemicState, ErrorCode, FesError, LintFinding, LintOutcome, LintRequest, LintSeverity,
};
use fes2_patch::{parse_entry, parse_entry_lenient};
use fes2_protocols::lint_protocol_gates;

pub fn exec_lint(
    ctx: &LibraryContext,
    index: &SqliteIndex,
    req: &LintRequest,
) -> Result<LintOutcome, FesError> {
    let handles: Vec<&KbHandle> = if let Some(kb) = &req.kb {
        vec![ctx.resolve_kb(Some(kb))?]
    } else {
        ctx.handles().collect()
    };

    let mut findings = Vec::new();
    let mut checked_entries = 0usize;
    for handle in handles {
        lint_single_kb(handle, index, &mut checked_entries, &mut findings)?;
    }

    let error_count = findings
        .iter()
        .filter(|f| f.severity == LintSeverity::Error)
        .count();
    let warning_count = findings
        .iter()
        .filter(|f| f.severity == LintSeverity::Warning)
        .count();

    Ok(LintOutcome {
        library: ctx.library_name.clone(),
        checked_entries,
        error_count,
        warning_count,
        findings,
    })
}

fn lint_kb_index_hygiene(
    handle: &KbHandle,
    index: &SqliteIndex,
    checked_entries: &mut usize,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    for corrupt_rel in index.list_corrupt_files(handle.name())? {
        *checked_entries += 1;
        let msg = match std::fs::read_to_string(handle.root_dir().join(&corrupt_rel)) {
            Ok(raw) => match parse_entry(&raw) {
                Ok(_) => "entry failed lenient frontmatter/ID validation during sync".to_owned(),
                Err(err) => err.message,
            },
            Err(err) => format!("failed reading file: {err}"),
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
    handle: &KbHandle,
    index: &SqliteIndex,
    checked_entries: &mut usize,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    lint_kb_index_hygiene(handle, index, checked_entries, findings)?;
    let rows = index.list_kb_entries_with_paths(handle.name())?;

    for (id, etype, rel_path) in rows {
        *checked_entries += 1;
        let raw = std::fs::read_to_string(handle.root_dir().join(&rel_path))
            .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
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

        if let Err(err) = validate_entry_fields(handle, &etype, &parsed.fields) {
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
        check_links_and_epistemic(handle, index, &id, &rel_path, direct_status, findings)?;
    }
    Ok(())
}

fn check_links_and_epistemic(
    handle: &KbHandle,
    index: &SqliteIndex,
    id: &str,
    rel_path: &str,
    direct_status: Option<&str>,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    for (rel, dst_kb, dst_id) in index.outgoing_links(handle.name(), id)? {
        if index.entry_title(&dst_kb, &dst_id).is_none() {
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
