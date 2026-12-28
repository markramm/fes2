//! Turns a `fes meta` subcommand into its engine request. Meta records are the notes about an
//! entry (verifications, work logs, reviews, comments) kept in `.kb/meta/*.jsonl`.

use crate::cli::args::MetaSubcommand;
use crate::cli::convert::resolve_actor;
use crate::cli::meta_args::MetaVerifyArgs;
use crate::proviso_common::parse_proviso_json;
use fes2_model::{
    ErrorCode, FesError, MetaAppendRequest, MetaIngestProvisoRequest, MetaInlineRequest, MetaKind,
    MetaListRequest, MetaResolveRequest, MetaStaleDiffRequest, ProvisoIngestMode, Request,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn base_meta_append(
    kb: Option<String>,
    id: String,
    author: Option<String>,
    kind: MetaKind,
    note: String,
) -> MetaAppendRequest {
    MetaAppendRequest {
        kb,
        id,
        author: resolve_actor(author),
        kind,
        target: "entry".to_owned(),
        quote: None,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note,
    }
}

fn resolve_proviso_path(base_cwd: &Path, raw: PathBuf) -> PathBuf {
    if raw == Path::new("-") || raw.is_absolute() || raw.exists() {
        raw
    } else {
        base_cwd.join(raw)
    }
}

pub(crate) fn build_meta_request(m: MetaSubcommand, base_cwd: &Path) -> Result<Request, FesError> {
    match m {
        MetaSubcommand::List {
            id,
            kb,
            kind,
            compact: _,
            limit,
        } => {
            if let Some(lim) = limit {
                fes2_model::param_bounds::validate_query_limit(lim, false)?;
            }
            Ok(Request::MetaList(MetaListRequest {
                kb,
                id,
                kind: kind.map(Into::into),
                stale_only: false,
            }))
        }
        MetaSubcommand::StaleDiff { id, kb, record_id } => {
            Ok(Request::MetaStaleDiff(MetaStaleDiffRequest {
                kb,
                id,
                record_id,
            }))
        }
        MetaSubcommand::Verify(verify) => build_verify_meta(*verify, base_cwd),
        sweep @ MetaSubcommand::Sweep { .. } => build_sweep_meta(sweep, base_cwd),
        MetaSubcommand::Challenge {
            id,
            kb,
            target,
            quote,
            source_ref,
            author,
            note,
        } => {
            let mut req = base_meta_append(kb, id, author, MetaKind::Challenge, note);
            req.target = target;
            req.quote = quote;
            req.source_ref = source_ref;
            req.verdict = Some("contested".to_owned());
            Ok(Request::MetaAppend(req))
        }
        MetaSubcommand::Resolve {
            id,
            challenge_id,
            kb,
            author,
            note,
        } => Ok(Request::MetaResolve(MetaResolveRequest {
            kb,
            id,
            challenge_id,
            author: resolve_actor(author),
            note,
        })),
        MetaSubcommand::Inline { kb, id, dry_run } => {
            Ok(Request::MetaInline(MetaInlineRequest { kb, id, dry_run }))
        }
        MetaSubcommand::MergeDriver { .. } => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "'meta merge-driver' runs offline and cannot be sent as an engine request",
        )),
        MetaSubcommand::Log {
            id,
            kb,
            kind,
            verdict,
            author,
            note,
        } => {
            let mut req = base_meta_append(kb, id, author, kind.into(), note);
            req.verdict = verdict;
            Ok(Request::MetaAppend(req))
        }
    }
}

fn build_verify_meta(args: MetaVerifyArgs, base_cwd: &Path) -> Result<Request, FesError> {
    let MetaVerifyArgs {
        id,
        kb,
        target,
        quote,
        source_ref,
        source_tier,
        source_hash,
        layer_hash,
        locator,
        excerpt,
        as_of,
        from_proviso,
        verdict,
        supersedes,
        author,
        note,
    } = args;
    let clean_supersedes = supersedes
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if let Some(proviso_path) = from_proviso {
        let resolved = resolve_proviso_path(base_cwd, proviso_path);
        let payload = parse_proviso_json(&resolved)?;
        return Ok(Request::MetaIngestProviso(MetaIngestProvisoRequest {
            kb,
            id,
            mode: ProvisoIngestMode::Verify,
            payload,
            target: Some(target),
            quote,
            source_ref,
            source_tier,
            source_hash,
            layer_hash,
            locator,
            excerpt,
            verdict: Some(verdict),
            as_of,
            supersedes: clean_supersedes,
            author: Some(resolve_actor(author)),
            note,
            scope: None,
            retest_after: None,
        }));
    }
    let note_val = note.ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            "verify requires --note <text> (or --from-proviso <path|->)",
        )
    })?;
    let mut req = base_meta_append(kb, id, author, MetaKind::Verification, note_val);
    req.target = target;
    req.quote = quote;
    req.source_ref = source_ref;
    req.verdict = Some(verdict);
    req.supersedes = clean_supersedes;
    if let Some(tier) = source_tier {
        req.data
            .insert("source_tier".to_owned(), Value::String(tier));
    }
    insert_opt_str(&mut req.data, "source_hash", source_hash);
    insert_opt_str(&mut req.data, "layer_hash", layer_hash);
    insert_opt_str(&mut req.data, "source_locator", locator);
    insert_opt_str(&mut req.data, "source_excerpt", excerpt);
    insert_opt_str(&mut req.data, "as_of", as_of);
    Ok(Request::MetaAppend(req))
}

fn build_sweep_meta(m: MetaSubcommand, base_cwd: &Path) -> Result<Request, FesError> {
    let MetaSubcommand::Sweep {
        id,
        kb,
        scope,
        verdict,
        from_proviso,
        author,
        note,
    } = m
    else {
        return Ok(Request::Health);
    };
    if let Some(proviso_path) = from_proviso {
        let resolved = resolve_proviso_path(base_cwd, proviso_path);
        let payload = parse_proviso_json(&resolved)?;
        return Ok(Request::MetaIngestProviso(MetaIngestProvisoRequest {
            kb,
            id,
            mode: ProvisoIngestMode::Sweep,
            payload,
            target: None,
            quote: None,
            source_ref: None,
            source_tier: None,
            source_hash: None,
            layer_hash: None,
            locator: None,
            excerpt: None,
            verdict: None,
            as_of: None,
            supersedes: None,
            author: Some(resolve_actor(author)),
            note,
            scope,
            retest_after: None,
        }));
    }
    let scope_val = scope.ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            "sweep requires --scope <archive> (or --from-proviso <path|->)",
        )
    })?;
    let note_val = note.ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            "sweep requires --note <text> (or --from-proviso <path|->)",
        )
    })?;
    let mut req = base_meta_append(kb, id, author, MetaKind::Sweep, note_val);
    req.scope = Some(scope_val);
    req.verdict = Some(verdict);
    Ok(Request::MetaAppend(req))
}

fn insert_opt_str(map: &mut BTreeMap<String, Value>, key: &str, val: Option<String>) {
    if let Some(v) = val.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
        map.insert(key.to_owned(), Value::String(v));
    }
}
