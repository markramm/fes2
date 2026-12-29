//! Turns a parsed `fes` subcommand into the engine `Request` it stands for, checking numeric
//! bounds on the way.
//!
//! `resolve_actor` picks the name a write is attributed to: an explicit flag, then `FES2_ACTOR`,
//! `FES2_AUTHOR` and `USER`, then `agent`.

use crate::cli::args::{CacheSubcommand, Commands};
use crate::cli::artifact_args::build_artifact_request;
use crate::cli::meta_convert::build_meta_request;
use crate::cli::query_convert::{
    build_link_request, build_migrate_request, build_query_request, build_tags_request,
    build_timeline_request,
};
use crate::cli::write_convert::{build_create_request, build_patch_request};
use fes2_model::param_bounds::{
    validate_budget_words, validate_lease_ttl_secs, validate_lint_limit, validate_max_body_lines,
    validate_neighbor_depth, validate_neighbor_limit,
};
use fes2_model::{
    CacheGcRequest, ChangesRequest, ClaimsRequest, CommitRequest, DeleteRequest, ErrorCode,
    FeedbackRequest, FesError, GetRequest, InitRequest, LintRequest, MoveRequest, NeighborsRequest,
    OrientRequest, Request, SchemaRequest, SectionRequest,
};
use std::io::Read;
use std::path::{Path, PathBuf};

pub fn into_engine_request(cmd: Commands, base_cwd: &Path) -> Result<Request, FesError> {
    match cmd {
        Commands::Query(q) => build_query_request(q),
        Commands::Tags(t) => build_tags_request(t),
        Commands::Timeline(t) => build_timeline_request(t),
        Commands::Link(l) => build_link_request(l),
        Commands::Create(c) => build_create_request(c, base_cwd),
        Commands::Patch(p) => build_patch_request(p),
        Commands::Meta(m) => build_meta_request(m, base_cwd),
        Commands::Changes(c) => Ok(Request::Changes(ChangesRequest {
            since: c.since,
            kb: c.kb,
            limit: c.limit,
            git: c.git,
        })),
        Commands::Claims(c) => Ok(Request::Claims(ClaimsRequest {
            kb: c.kb,
            id: c.id,
            outcome: c.outcome,
            read: c.read,
            claim_type: c.claim_type,
        })),
        Commands::Artifact(a) => build_artifact_request(a, base_cwd),
        Commands::Queue(q) => q.into_request(),
        Commands::Migrate(m) => build_migrate_request(m, base_cwd),
        Commands::Sync { kb, embed } => Ok(Request::Sync { kb, embed }),
        Commands::Health => Ok(Request::Health),
        Commands::Cache {
            action: CacheSubcommand::Gc { dry_run },
        } => Ok(Request::CacheGc(CacheGcRequest { dry_run })),
        Commands::Schema { kb, entry_type, .. } => {
            Ok(Request::Schema(SchemaRequest { kb, entry_type }))
        }
        Commands::Move {
            id,
            new_path,
            kb,
            expect_hash,
            force,
            dry_run,
        } => Ok(Request::Move(MoveRequest {
            kb,
            id,
            new_rel_path: new_path,
            expect_hash,
            dry_run,
            force,
        })),
        Commands::Delete {
            id,
            kb,
            expect_hash,
            force,
            dry_run,
            purge_meta,
        } => Ok(Request::Delete(DeleteRequest {
            kb,
            id,
            expect_hash,
            dry_run,
            purge_meta,
            force,
        })),
        Commands::Commit {
            targets,
            kb,
            message,
            dry_run,
        } => Ok(Request::Commit(CommitRequest {
            kb,
            ids: targets,
            message,
            dry_run,
        })),
        Commands::Batch
        | Commands::Adopt(_)
        | Commands::Demo { .. }
        | Commands::Status(_)
        | Commands::Pulse(_)
        | Commands::Edit(_)
        | Commands::Complete(_)
        | Commands::Serve { .. }
        | Commands::Mcp(_)
        | Commands::McpSetup { .. }
        | Commands::Skill { .. }
        | Commands::Kb { .. }
        | Commands::Library { .. }
        | Commands::Version
        | Commands::Guide { .. }
        | Commands::Completions { .. } => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "transport subcommands cannot be invoked inside 'fes batch'",
        )),
        other @ (Commands::Init { .. }
        | Commands::Orient { .. }
        | Commands::Get { .. }
        | Commands::Section { .. }
        | Commands::Neighbors { .. }
        | Commands::Lint(_)
        | Commands::Feedback { .. }) => into_core_request(other, base_cwd),
    }
}

fn into_core_request(cmd: Commands, base_cwd: &Path) -> Result<Request, FesError> {
    match cmd {
        Commands::Init {
            dir,
            name,
            template,
        } => Ok(build_init_request(base_cwd, dir, name, template)),
        Commands::Orient { .. } => build_orient_request(cmd),
        Commands::Get { .. } => build_get_cmd(cmd),
        Commands::Section {
            id,
            selector,
            kb,
            heading,
            block,
        } => Ok(Request::Section(build_section_request(
            id, selector, kb, heading, block,
        ))),
        Commands::Neighbors {
            id,
            kb,
            depth,
            direction,
            relations,
            limit,
        } => build_neighbors_request(id, kb, depth, direction, relations, limit),
        Commands::Lint(args) => build_lint_request(args),
        Commands::Feedback {
            slug,
            persona,
            context,
            friction,
            worked_well,
            dir,
        } => Ok(build_feedback_request(
            dir.unwrap_or_else(|| base_cwd.join("feedback")),
            slug,
            persona,
            context,
            friction,
            worked_well,
        )),
        Commands::Query(_)
        | Commands::Tags(_)
        | Commands::Timeline(_)
        | Commands::Link(_)
        | Commands::Create(_)
        | Commands::Patch(_)
        | Commands::Meta(_)
        | Commands::Claims(_)
        | Commands::Changes(_)
        | Commands::Artifact(_)
        | Commands::Queue(_)
        | Commands::Migrate(_)
        | Commands::Sync { .. }
        | Commands::Health
        | Commands::Cache { .. }
        | Commands::Schema { .. }
        | Commands::Move { .. }
        | Commands::Delete { .. }
        | Commands::Commit { .. }
        | Commands::Batch
        | Commands::Adopt(_)
        | Commands::Demo { .. }
        | Commands::Status(_)
        | Commands::Pulse(_)
        | Commands::Edit(_)
        | Commands::Complete(_)
        | Commands::Serve { .. }
        | Commands::Mcp(_)
        | Commands::McpSetup { .. }
        | Commands::Skill { .. }
        | Commands::Kb { .. }
        | Commands::Library { .. }
        | Commands::Version
        | Commands::Guide { .. }
        | Commands::Completions { .. } => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "unexpected command dispatched to into_core_request",
        )),
    }
}

fn build_orient_request(cmd: Commands) -> Result<Request, FesError> {
    if let Commands::Orient {
        profile_or_id,
        id,
        kb,
        budget,
        claim,
        ttl,
        durable,
        cold_copy,
        strip_sections,
        from_index,
    } = cmd
    {
        if let Some(b) = budget {
            validate_budget_words(b)?;
        }
        if let Some(t) = ttl {
            validate_lease_ttl_secs(t)?;
        }
        Ok(Request::Orient(OrientRequest {
            kb,
            profile: profile_or_id,
            id,
            budget_words: budget,
            claim_worker: claim,
            claim_ttl_secs: ttl,
            claim_durable: durable,
            cold_copy,
            strip_sections,
            from_index,
        }))
    } else {
        Err(FesError::new(
            ErrorCode::InvalidArgument,
            "unexpected command dispatched to build_orient_request",
        ))
    }
}

fn build_neighbors_request(
    id: String,
    kb: Option<String>,
    depth: Option<usize>,
    direction: Option<crate::cli::args::CliNeighborDirection>,
    relations: Vec<String>,
    limit: Option<usize>,
) -> Result<Request, FesError> {
    if let Some(d) = depth {
        validate_neighbor_depth(d)?;
    }
    if let Some(l) = limit {
        validate_neighbor_limit(l)?;
    }
    Ok(Request::Neighbors(NeighborsRequest {
        kb,
        id,
        depth,
        direction: direction.map(|d| d.as_str().to_owned()),
        relations,
        limit,
    }))
}

fn build_lint_request(args: crate::cli::args::LintArgs) -> Result<Request, FesError> {
    if let Some(l) = args.limit {
        validate_lint_limit(l)?;
    }
    Ok(Request::Lint(LintRequest {
        kb: args.kb,
        rules: args.rules,
        min_severity: args.severity.map(|s| s.as_str().to_owned()),
        limit: args.limit,
        permissive: args.permissive,
        summary: args.summary,
        ungrouped: args.ungrouped,
    }))
}

fn build_init_request(
    base_cwd: &Path,
    dir: PathBuf,
    name: Option<String>,
    template: crate::cli::args::CliTemplate,
) -> Request {
    let resolved_dir = if dir.is_absolute() {
        dir
    } else {
        base_cwd.join(dir)
    };
    Request::Init(InitRequest {
        dir: resolved_dir,
        name,
        template: template.into(),
    })
}

fn build_feedback_request(
    dir: PathBuf,
    slug: String,
    persona: String,
    command_context: String,
    friction: String,
    worked_well: Option<String>,
) -> Request {
    Request::Feedback(FeedbackRequest {
        dir,
        slug,
        persona,
        command_context,
        friction,
        worked_well,
    })
}

struct GetCliOptions {
    kb: Option<String>,
    path_override: Option<String>,
    max_lines: Option<usize>,
    include_fields: bool,
    with_meta_fields: bool,
    from_index: bool,
    outline: bool,
    include: Vec<String>,
    fields: Vec<String>,
}

fn build_get_cmd(cmd: Commands) -> Result<Request, FesError> {
    let Commands::Get {
        targets,
        kb,
        path,
        max_lines,
        no_fields,
        with_meta_fields,
        from_index,
        outline,
        include,
        fields,
    } = cmd
    else {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "unexpected command dispatched to build_get_cmd",
        ));
    };
    build_get_request(
        targets,
        GetCliOptions {
            kb,
            path_override: path,
            max_lines,
            include_fields: !no_fields,
            with_meta_fields,
            from_index,
            outline,
            include,
            fields,
        },
    )
}

fn build_get_request(raw_ids: Vec<String>, opts: GetCliOptions) -> Result<Request, FesError> {
    let GetCliOptions {
        kb,
        path_override,
        max_lines,
        include_fields,
        with_meta_fields,
        from_index,
        outline,
        include,
        fields,
    } = opts;
    if let Some(lines) = max_lines {
        validate_max_body_lines(lines)?;
    }
    if !include_fields && !fields.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "cannot combine --no-fields (include_fields: false) with --fields",
        ));
    }
    if let Some(raw_path) = path_override {
        let clean_path = raw_path.trim();
        if clean_path.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "--path cannot be empty",
            ));
        }
        if !raw_ids.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "cannot combine positional entry IDs with --path; pass either positional IDs or --path (with optional -k <kb>)",
            ));
        }
        return Ok(Request::Get(GetRequest {
            kb,
            id: clean_path.to_owned(),
            max_body_lines: max_lines,
            include_fields,
            with_meta_fields,
            from_index,
            outline,
            include,
            fields,
        }));
    }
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
            include_fields,
            with_meta_fields,
            from_index,
            outline,
            include,
            fields,
        }))
    } else {
        let reqs = expanded
            .into_iter()
            .map(|id| GetRequest {
                kb: kb.clone(),
                id,
                max_body_lines: max_lines,
                include_fields,
                with_meta_fields,
                from_index,
                outline,
                include: include.clone(),
                fields: fields.clone(),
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

pub(crate) fn resolve_actor(explicit: Option<String>) -> String {
    if let Some(a) = explicit.filter(|s| !s.trim().is_empty()) {
        return a;
    }
    for var in ["FES2_ACTOR", "FES2_AUTHOR", "USER"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    "agent".to_owned()
}
