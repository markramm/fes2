use crate::library::{KbHandle, LibraryContext};
use crate::ops_read::{load_entry_projection, locate_entry};
use crate::validate::validate_entry_fields;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    EntryHit, ErrorCode, FesError, FieldType, KbOrientSummary, KbTypeSummary, LeftOutItem,
    LintFinding, LintOutcome, LintRequest, LintSeverity, OrientOutcome, OrientRequest,
    SchemaKbDetail, SchemaOutcome, SchemaRequest,
};
use fes2_patch::{parse_entry, parse_entry_lenient};
use fes2_protocols::lint_protocol_gates;
use std::collections::{BTreeMap, BTreeSet};

pub fn exec_orient(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    req: &OrientRequest,
) -> Result<OrientOutcome, FesError> {
    if let (Some(profile_name), Some(focal_id)) = (&req.profile, &req.id) {
        return exec_profile_orient(ctx, index, req, profile_name, focal_id);
    }
    if let (Some(single_arg), None) = (&req.profile, &req.id) {
        return exec_single_arg_orient(ctx, index, req, single_arg);
    }
    if req.claim_worker.is_some() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "orient --claim requires a target entry ID",
        ));
    }

    let handles: Vec<&KbHandle> = if let Some(kb_name) = &req.kb {
        vec![ctx.resolve_kb(Some(kb_name))?]
    } else {
        ctx.handles().collect()
    };

    let mut kbs = Vec::with_capacity(handles.len());
    for h in handles {
        let mut type_counts = BTreeMap::new();
        let mut epistemic_counts = BTreeMap::new();
        let rows = index.list_kb_entries_with_paths(h.name())?;

        for (eid, etype, _) in &rows {
            *type_counts.entry(etype.clone()).or_insert(0) += 1;
            if let Ok(ep) = compute_epistemic_summary(index, h.name(), eid) {
                *epistemic_counts
                    .entry(ep.state.as_str().to_owned())
                    .or_insert(0) += 1;
            }
        }
        kbs.push(KbOrientSummary {
            kb: h.name().to_owned(),
            description: h.schema().description.clone(),
            total_entries: rows.len(),
            type_counts,
            epistemic_counts,
            relations: summarize_schema_relations(h),
            types: summarize_schema_types(h),
            context: h.schema().context.clone(),
            orient_profiles: h.schema().orient_profiles.keys().cloned().collect(),
        });
    }

    Ok(OrientOutcome {
        library: ctx.library_name.clone(),
        profile: None,
        kbs,
        focal_entry: None,
        sections: BTreeMap::new(),
        left_out: Vec::new(),
    })
}

fn exec_profile_orient(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    req: &OrientRequest,
    profile_name: &str,
    focal_id: &str,
) -> Result<OrientOutcome, FesError> {
    let (handle, clean_id, rel_path) = locate_entry(ctx, index, req.kb.as_deref(), focal_id)?;
    let Some(prof) = handle.schema().orient_profiles.get(profile_name) else {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!(
                "orient profile '{profile_name}' not defined in KB '{}'",
                handle.name()
            ),
        )
        .with_did_you_mean(handle.schema().orient_profiles.keys().cloned().collect()));
    };
    if let Some(worker) = &req.claim_worker {
        let _ = index.claim_lease(
            handle.name(),
            &clean_id,
            worker,
            None,
            req.claim_ttl_secs.unwrap_or(1800),
        )?;
    }

    let focal = load_entry_projection(ctx, index, handle, &clean_id, &rel_path, None)?;
    let budget = req.budget_words.unwrap_or(prof.budget_words);
    let mut used_words = focal.body.split_whitespace().count();
    let mut sections: BTreeMap<String, Vec<EntryHit>> = BTreeMap::new();
    let mut left_out = Vec::new();

    for sec in &prof.sections {
        if sec.source == "entry" && sec.id.as_deref() == Some("{id}") {
            continue;
        }
        let target_refs: Vec<(String, String)> = if sec.source == "entry" {
            sec.id
                .as_deref()
                .map(|id_s| vec![(handle.name().to_owned(), id_s.replace("{id}", &clean_id))])
                .unwrap_or_default()
        } else {
            follow_relation_paths(ctx, index, handle, &clean_id, &sec.follow)
        };

        let mut sec_hits = Vec::new();
        for (tkb, tid) in target_refs {
            if let Some(hit) = load_hit_for_orient(index, &tkb, &tid) {
                let est_words = hit
                    .summary
                    .as_deref()
                    .unwrap_or(&hit.title)
                    .split_whitespace()
                    .count()
                    + 12;
                if used_words + est_words > budget {
                    left_out.push(LeftOutItem {
                        section: sec.name.clone(),
                        id: format!("{tkb}:{tid}"),
                        reason: format!("exceeded {budget}-word budget"),
                    });
                } else {
                    used_words += est_words;
                    sec_hits.push(hit);
                }
            }
        }
        if !sec_hits.is_empty() {
            sections.insert(sec.name.clone(), sec_hits);
        }
    }

    Ok(OrientOutcome {
        library: ctx.library_name.clone(),
        profile: Some(profile_name.to_owned()),
        kbs: Vec::new(),
        focal_entry: Some(focal),
        sections,
        left_out,
    })
}

fn follow_relation_paths(
    ctx: &LibraryContext,
    index: &SqliteIndex,
    start_handle: &KbHandle,
    start_id: &str,
    paths: &[String],
) -> Vec<(String, String)> {
    let mut collected = BTreeSet::new();
    let start_pair = (start_handle.name().to_owned(), start_id.to_owned());
    for path_expr in paths {
        let hops: Vec<&str> = path_expr.split("->").map(str::trim).collect();
        let mut frontier = vec![start_pair.clone()];
        for hop in hops {
            let mut next_frontier = BTreeSet::new();
            for (cur_kb, cur_id) in &frontier {
                let schema = ctx
                    .resolve_kb(Some(cur_kb))
                    .map_or_else(|_| start_handle.schema(), KbHandle::schema);
                for (nxt_kb, nxt_id) in index.step_relation_hop(cur_kb, schema, cur_id, hop) {
                    next_frontier.insert((nxt_kb, nxt_id));
                }
            }
            frontier = next_frontier.into_iter().collect();
        }
        for pair in frontier {
            if pair != start_pair {
                collected.insert(pair);
            }
        }
    }
    collected.into_iter().collect()
}

fn exec_single_arg_orient(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    req: &OrientRequest,
    single_arg: &str,
) -> Result<OrientOutcome, FesError> {
    if let Ok((handle, clean_id, rel_path)) =
        locate_entry(ctx, index, req.kb.as_deref(), single_arg)
    {
        if let Some(worker) = &req.claim_worker {
            let _ = index.claim_lease(
                handle.name(),
                &clean_id,
                worker,
                None,
                req.claim_ttl_secs.unwrap_or(1800),
            )?;
        }
        let focal = load_entry_projection(ctx, index, handle, &clean_id, &rel_path, None)?;
        let mut sections: BTreeMap<String, Vec<EntryHit>> = BTreeMap::new();
        for (_, dst_kb, dst_id) in index.outgoing_links(handle.name(), &clean_id)? {
            if let Some(hit) = load_hit_for_orient(index, &dst_kb, &dst_id) {
                sections
                    .entry("outgoing_links".to_owned())
                    .or_default()
                    .push(hit);
            }
        }
        for (_, src_kb, src_id) in index.incoming_links(handle.name(), &clean_id)? {
            if let Some(hit) = load_hit_for_orient(index, &src_kb, &src_id) {
                sections
                    .entry("incoming_links".to_owned())
                    .or_default()
                    .push(hit);
            }
        }
        return Ok(OrientOutcome {
            library: ctx.library_name.clone(),
            profile: Some("default".to_owned()),
            kbs: Vec::new(),
            focal_entry: Some(focal),
            sections,
            left_out: Vec::new(),
        });
    }
    for h in ctx.handles() {
        if h.schema().orient_profiles.contains_key(single_arg) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("orient profile '{single_arg}' requires an entry ID: 'fes orient {single_arg} <id>'"),
            ));
        }
    }
    Err(FesError::new(
        ErrorCode::NotFound,
        format!("'{single_arg}' is neither an entry ID nor a declared orient profile"),
    ))
}

fn summarize_schema_relations(handle: &KbHandle) -> BTreeMap<String, String> {
    handle
        .schema()
        .relations
        .iter()
        .map(|(k, r)| {
            let role = r
                .effective_epistemic_role(k)
                .map(|er| format!(" (epistemic: {er:?})"))
                .unwrap_or_default();
            (k.clone(), format!("inverse: {}{role}", r.inverse))
        })
        .collect()
}

fn summarize_schema_types(handle: &KbHandle) -> BTreeMap<String, KbTypeSummary> {
    handle
        .schema()
        .types
        .iter()
        .map(|(tname, tspec)| {
            let fields = tspec
                .fields
                .iter()
                .map(|(fname, fspec)| {
                    let req = if fspec.required { " (required)" } else { "" };
                    let detail = if matches!(fspec.field_type, FieldType::Select) {
                        format!("select[{}]{req}", fspec.options.join("|"))
                    } else if !fspec.target_types.is_empty() {
                        format!(
                            "{:?}->[{}]{req}",
                            fspec.field_type,
                            fspec.target_types.join("|")
                        )
                    } else {
                        format!("{:?}{req}", fspec.field_type)
                    };
                    (fname.clone(), detail)
                })
                .collect();
            let states = tspec
                .state_machine
                .as_ref()
                .map(|sm| sm.states.clone())
                .unwrap_or_default();
            (
                tname.clone(),
                KbTypeSummary {
                    description: tspec.description.clone(),
                    fields,
                    states,
                },
            )
        })
        .collect()
}

fn load_hit_for_orient(index: &SqliteIndex, kb: &str, id: &str) -> Option<EntryHit> {
    let summary_row = index.get_entry_summary(kb, id)?;
    let ep = compute_epistemic_summary(index, kb, id).ok()?;
    let fields = serde_json::from_str(&summary_row.fields_json).unwrap_or_default();
    Some(EntryHit {
        entry_ref: format!("{kb}:{id}"),
        kb: kb.to_owned(),
        id: id.to_owned(),
        title: summary_row.title,
        entry_type: summary_row.entry_type,
        path: summary_row.rel_path,
        content_hash: summary_row.content_hash,
        summary: summary_row.summary,
        epistemic_state: ep.state,
        score: None,
        snippet: None,
        fields,
    })
}

pub fn exec_schema(ctx: &LibraryContext, req: &SchemaRequest) -> Result<SchemaOutcome, FesError> {
    let handles: Vec<&KbHandle> = if let Some(kb_name) = &req.kb {
        vec![ctx.resolve_kb(Some(kb_name))?]
    } else {
        ctx.handles().collect()
    };
    let kbs = handles
        .into_iter()
        .map(|h| SchemaKbDetail {
            kb: h.name().to_owned(),
            description: h.schema().description.clone(),
            relations: summarize_schema_relations(h),
            types: summarize_schema_types(h),
            context: h.schema().context.clone(),
            orient_profiles: h.schema().orient_profiles.keys().cloned().collect(),
        })
        .collect();
    Ok(SchemaOutcome {
        library: ctx.library_name.clone(),
        kbs,
    })
}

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

        check_links_and_epistemic(handle, index, &id, &rel_path, findings)?;
    }
    Ok(())
}

fn check_links_and_epistemic(
    handle: &KbHandle,
    index: &SqliteIndex,
    id: &str,
    rel_path: &str,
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
