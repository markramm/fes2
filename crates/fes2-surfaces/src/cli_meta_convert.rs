use crate::cli_args::MetaSubcommand;
use crate::cli_convert::resolve_actor;
use crate::cli_meta_args::MetaVerifyArgs;
use crate::proviso::parse_proviso_sweep;
use crate::proviso_verify::{parse_proviso_verify, VerifyProvisoInputs};
use fes2_model::{
    ErrorCode, FesError, MetaAppendRequest, MetaKind, MetaListRequest, MetaResolveRequest, Request,
};
use serde_json::Value;
use std::collections::BTreeMap;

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

pub(crate) fn build_meta_request(m: MetaSubcommand) -> Result<Request, FesError> {
    match m {
        MetaSubcommand::List {
            id,
            kb,
            kind,
            compact: _,
            limit,
        } => {
            if limit == Some(0) {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "meta list --limit must be >= 1",
                ));
            }
            Ok(Request::MetaList(MetaListRequest {
                kb,
                id,
                kind: kind.map(Into::into),
            }))
        }
        MetaSubcommand::Verify(verify) => build_verify_meta(*verify),
        sweep @ MetaSubcommand::Sweep { .. } => build_sweep_meta(sweep),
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

fn build_verify_meta(args: MetaVerifyArgs) -> Result<Request, FesError> {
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
        let parsed = parse_proviso_verify(
            &proviso_path,
            VerifyProvisoInputs {
                verdict: verdict.clone(),
                source_ref,
                source_tier,
                source_hash,
                layer_hash,
                locator,
                excerpt,
                as_of,
                note,
            },
        )?;
        let mut req = base_meta_append(kb, id, author, MetaKind::Verification, parsed.note);
        req.target = target;
        req.quote = quote;
        req.source_ref = parsed.source_ref;
        req.verdict = Some(verdict);
        req.supersedes = clean_supersedes;
        req.data = parsed.data;
        insert_opt_str(&mut req.data, "source_tier", parsed.source_tier);
        insert_opt_str(&mut req.data, "source_hash", parsed.source_hash);
        insert_opt_str(&mut req.data, "layer_hash", parsed.layer_hash);
        insert_opt_str(&mut req.data, "source_locator", parsed.locator);
        insert_opt_str(&mut req.data, "source_excerpt", parsed.excerpt);
        insert_opt_str(&mut req.data, "as_of", Some(parsed.as_of));
        return Ok(Request::MetaAppend(req));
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

fn build_sweep_meta(m: MetaSubcommand) -> Result<Request, FesError> {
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
        let parsed = parse_proviso_sweep(&proviso_path, scope, note)?;
        let mut req = base_meta_append(kb, id, author, MetaKind::Sweep, parsed.note);
        req.scope = Some(parsed.scope);
        req.verdict = Some(parsed.verdict);
        req.data = parsed.data;
        return Ok(Request::MetaAppend(req));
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
