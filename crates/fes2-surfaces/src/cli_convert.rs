use crate::cli_args::{Commands, CreateArgs, MetaSubcommand, PatchArgs, QueryArgs};
use fes2_model::{
    CreateRequest, DeleteRequest, ErrorCode, FeedbackRequest, FesError, GetRequest, InitRequest,
    LintRequest, MetaAppendRequest, MetaKind, MetaListRequest, MoveRequest, NeighborsRequest,
    OrientRequest, PatchOp, PatchRequest, QueryRequest, Request, SectionRequest,
};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

pub fn into_engine_request(cmd: Commands, base_cwd: &Path) -> Result<Request, FesError> {
    match cmd {
        Commands::Init {
            dir,
            name,
            template,
        } => {
            let resolved_dir = if dir.is_absolute() {
                dir
            } else {
                base_cwd.join(dir)
            };
            Ok(Request::Init(InitRequest {
                dir: resolved_dir,
                name,
                template: template.into(),
            }))
        }
        Commands::Orient {
            profile_or_id,
            id,
            kb,
            budget,
        } => Ok(Request::Orient(OrientRequest {
            kb,
            profile: profile_or_id,
            id,
            budget_words: budget,
        })),
        Commands::Query(q) => build_query_request(q),
        Commands::Get {
            targets,
            kb,
            max_lines,
        } => build_get_request(targets, kb, max_lines),
        Commands::Section {
            id,
            selector,
            kb,
            heading,
            block,
        } => Ok(Request::Section(build_section_request(
            id, selector, kb, heading, block,
        ))),
        Commands::Neighbors { id, kb } => Ok(Request::Neighbors(NeighborsRequest { kb, id })),
        Commands::Create(c) => build_create_request(c),
        Commands::Patch(p) => build_patch_request(p),
        Commands::Move { id, new_path, kb } => Ok(Request::Move(MoveRequest {
            kb,
            id,
            new_rel_path: new_path,
        })),
        Commands::Delete {
            id,
            kb,
            expect_hash,
        } => Ok(Request::Delete(DeleteRequest {
            kb,
            id,
            expect_hash,
        })),
        Commands::Meta(m) => Ok(build_meta_request(m)),
        Commands::Lint { kb } => Ok(Request::Lint(LintRequest { kb })),
        Commands::Sync { kb } => Ok(Request::Sync { kb }),
        Commands::Health | Commands::Batch => Ok(Request::Health),
        Commands::Feedback {
            slug,
            persona,
            context,
            friction,
            worked_well,
            dir,
        } => Ok(Request::Feedback(FeedbackRequest {
            dir: dir.unwrap_or_else(|| base_cwd.join("feedback")),
            slug,
            persona,
            command_context: context,
            friction,
            worked_well,
        })),
    }
}

fn build_get_request(
    raw_ids: Vec<String>,
    kb: Option<String>,
    max_lines: Option<usize>,
) -> Result<Request, FesError> {
    let mut expanded = Vec::new();
    for item in raw_ids {
        if item == "-" {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf).map_err(|e| {
                FesError::new(ErrorCode::IoError, format!("stdin read failed: {e}"))
            })?;
            for line in buf.lines() {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    expanded.push(trimmed.to_owned());
                }
            }
        } else {
            expanded.push(item);
        }
    }
    if expanded.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "no entry IDs provided",
        ));
    }
    if expanded.len() == 1 {
        Ok(Request::Get(GetRequest {
            kb,
            id: expanded.remove(0),
            max_body_lines: max_lines,
        }))
    } else {
        let reqs = expanded
            .into_iter()
            .map(|id| GetRequest {
                kb: kb.clone(),
                id,
                max_body_lines: max_lines,
            })
            .collect();
        Ok(Request::GetMany(reqs))
    }
}

fn build_section_request(
    id: String,
    selector: Option<String>,
    kb: Option<String>,
    heading: Option<String>,
    block: Option<String>,
) -> SectionRequest {
    if heading.is_some() || block.is_some() {
        return SectionRequest {
            kb,
            id,
            heading,
            block,
        };
    }
    if let Some(sel) = selector {
        if let Some(b) = sel.strip_prefix("block:") {
            return SectionRequest {
                kb,
                id,
                heading: None,
                block: Some(b.to_owned()),
            };
        }
        if sel.starts_with('^') {
            return SectionRequest {
                kb,
                id,
                heading: None,
                block: Some(sel),
            };
        }
        let h = sel
            .strip_prefix("heading:")
            .or_else(|| sel.strip_prefix('#'))
            .unwrap_or(&sel)
            .to_owned();
        return SectionRequest {
            kb,
            id,
            heading: Some(h),
            block: None,
        };
    }
    SectionRequest {
        kb,
        id,
        heading: None,
        block: None,
    }
}

fn build_query_request(q: QueryArgs) -> Result<Request, FesError> {
    let mut where_clauses = Vec::with_capacity(q.where_clauses.len());
    for raw in &q.where_clauses {
        let Some((k, v)) = raw.split_once('=') else {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid --where clause '{raw}'; expected FIELD=VALUE"),
            ));
        };
        where_clauses.push((k.trim().to_owned(), v.trim().to_owned()));
    }
    Ok(Request::Query(QueryRequest {
        kbs: q.kbs,
        text: q.text,
        entry_type: q.entry_type,
        tag: q.tag,
        where_clauses,
        epistemic_filter: q.epistemic.map(Into::into),
        group_by: q.group_by,
        limit: q.limit,
        offset: q.offset,
    }))
}

fn build_create_request(c: CreateArgs) -> Result<Request, FesError> {
    let mut fields: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    for raw in &c.fields {
        let (k, val) = parse_kv_value(raw)?;
        match fields.get_mut(&k) {
            Some(serde_json::Value::Array(arr)) => arr.push(val),
            Some(prev) => {
                let first = prev.clone();
                *prev = serde_json::Value::Array(vec![first, val]);
            }
            None => {
                fields.insert(k, val);
            }
        }
    }
    Ok(Request::Create(CreateRequest {
        kb: c.kb,
        entry_type: c.entry_type,
        id: c.id,
        title: c.title,
        summary: c.summary,
        tags: c.tags,
        fields,
        body: c.body,
        dry_run: c.dry_run,
    }))
}

fn build_patch_request(p: PatchArgs) -> Result<Request, FesError> {
    let mut ops = Vec::new();
    for raw in &p.sets {
        let (field, value) = parse_kv_value(raw)?;
        ops.push(PatchOp::Set { field, value });
    }
    for raw in &p.appends {
        let (field, value) = parse_kv_scalar_item(raw)?;
        ops.push(PatchOp::Append { field, value });
    }
    for raw in &p.removes {
        let (field, value) = parse_kv_scalar_item(raw)?;
        ops.push(PatchOp::Remove { field, value });
    }
    for key in &p.unsets {
        ops.push(PatchOp::Unset {
            field: key.trim().to_owned(),
        });
    }
    append_body_patch_ops(&p, &mut ops)?;
    if ops.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "patch requires at least one operation (--set, --append, --remove, --unset, --replace-section, --append-section, or --replace-block)",
        ));
    }
    Ok(Request::Patch(PatchRequest {
        kb: p.kb,
        id: p.id,
        expect_hash: p.expect_hash,
        reason: p.reason,
        ops,
        dry_run: p.dry_run,
    }))
}

fn append_body_patch_ops(p: &PatchArgs, ops: &mut Vec<PatchOp>) -> Result<(), FesError> {
    if let Some(h) = &p.replace_section {
        let text = p.content.clone().ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                "--replace-section requires --content <TEXT>",
            )
        })?;
        ops.push(PatchOp::ReplaceSection {
            heading: h.clone(),
            content: text,
        });
    }
    if let Some(h) = &p.append_section {
        let text = p.content.clone().ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                "--append-section requires --content <TEXT>",
            )
        })?;
        ops.push(PatchOp::AppendSection {
            heading: h.clone(),
            content: text,
        });
    }
    if let Some(b) = &p.replace_block {
        let text = p.content.clone().ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                "--replace-block requires --content <TEXT>",
            )
        })?;
        ops.push(PatchOp::ReplaceBlock {
            block_id: b.clone(),
            content: text,
        });
    }
    Ok(())
}

fn build_meta_request(m: MetaSubcommand) -> Request {
    match m {
        MetaSubcommand::List { id, kb, kind } => Request::MetaList(MetaListRequest {
            kb,
            id,
            kind: kind.map(Into::into),
        }),
        MetaSubcommand::Verify {
            id,
            kb,
            target,
            quote,
            source_ref,
            author,
            note,
        } => Request::MetaAppend(MetaAppendRequest {
            kb,
            id,
            author,
            kind: MetaKind::Verification,
            target,
            quote,
            source_ref,
            scope: None,
            verdict: Some("verified".to_owned()),
            resolved: false,
            note,
        }),
        MetaSubcommand::Sweep {
            id,
            kb,
            scope,
            verdict,
            author,
            note,
        } => Request::MetaAppend(MetaAppendRequest {
            kb,
            id,
            author,
            kind: MetaKind::Sweep,
            target: "entry".to_owned(),
            quote: None,
            source_ref: None,
            scope: Some(scope),
            verdict: Some(verdict),
            resolved: false,
            note,
        }),
        MetaSubcommand::Challenge {
            id,
            kb,
            target,
            quote,
            source_ref,
            author,
            note,
        } => Request::MetaAppend(MetaAppendRequest {
            kb,
            id,
            author,
            kind: MetaKind::Challenge,
            target,
            quote,
            source_ref,
            scope: None,
            verdict: Some("contested".to_owned()),
            resolved: false,
            note,
        }),
        MetaSubcommand::Log {
            id,
            kb,
            kind,
            verdict,
            author,
            note,
        } => Request::MetaAppend(MetaAppendRequest {
            kb,
            id,
            author,
            kind: kind.into(),
            target: "entry".to_owned(),
            quote: None,
            source_ref: None,
            scope: None,
            verdict,
            resolved: false,
            note,
        }),
    }
}

fn parse_kv_value(raw: &str) -> Result<(String, serde_json::Value), FesError> {
    let Some((k, v_raw)) = raw.split_once('=') else {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid KEY=VALUE argument '{raw}'"),
        ));
    };
    let key = k.trim().to_owned();
    let v = v_raw.trim();
    if (v.starts_with('[') && v.ends_with(']')) || (v.starts_with('{') && v.ends_with('}')) {
        let parsed: serde_json::Value = serde_json::from_str(v).map_err(|e| {
            FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid JSON in '{raw}': {e}"),
            )
        })?;
        return Ok((key, parsed));
    }
    if v == "true" {
        return Ok((key, serde_json::Value::Bool(true)));
    }
    if v == "false" {
        return Ok((key, serde_json::Value::Bool(false)));
    }
    let has_leading_zero = v.len() > 1 && v.starts_with('0') && !v.starts_with("0.");
    if !has_leading_zero {
        if let Ok(int_n) = v.parse::<i64>() {
            return Ok((key, serde_json::Value::Number(int_n.into())));
        }
        if let Ok(flt_n) = v.parse::<f64>() {
            if let Some(num) = serde_json::Number::from_f64(flt_n) {
                return Ok((key, serde_json::Value::Number(num)));
            }
        }
    }
    Ok((key, serde_json::Value::String(v.to_owned())))
}

fn parse_kv_scalar_item(raw: &str) -> Result<(String, serde_json::Value), FesError> {
    let Some((k, v_raw)) = raw.split_once('=') else {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid KEY=VALUE argument '{raw}'"),
        ));
    };
    Ok((
        k.trim().to_owned(),
        serde_json::Value::String(v_raw.trim().to_owned()),
    ))
}
