use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, EpistemicState, ErrorCode, FesError, GetRequest, InitRequest, InitTemplate,
    LintRequest, MetaAppendRequest, MetaKind, MetaOutcome, Outcome, PatchOp, PatchRequest,
    QueryRequest, Request, VerificationStatus,
};
#[cfg(unix)]
use fes2_model::{MetaListRequest, OrientRequest};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn init_notes_kb(
    dir: &Path,
    cache_dir: &Path,
    name: &str,
) -> Result<Engine, Box<dyn std::error::Error>> {
    let eng = Engine::new(dir).with_cache_dir(cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: dir.to_path_buf(),
        name: Some(name.to_owned()),
        template: InitTemplate::Notes,
    }))?;
    Ok(eng)
}

fn create_claim(
    eng: &Engine,
    id: &str,
    title: &str,
    body: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "claim".into(),
        id: Some(id.into()),
        title: title.into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("status".into(), json!("hypothesis"))]),
        body: body.into(),
        dry_run: false,
    }))?;
    Ok(())
}

fn make_meta_req(id: &str, kind: MetaKind, target: &str, note: &str) -> MetaAppendRequest {
    MetaAppendRequest {
        kb: None,
        id: id.into(),
        author: "tester".into(),
        kind,
        target: target.into(),
        quote: None,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: note.into(),
    }
}

fn exec_meta(
    eng: &Engine,
    req: MetaAppendRequest,
) -> Result<MetaOutcome, Box<dyn std::error::Error>> {
    let Outcome::Meta(out) = eng.execute(Request::MetaAppend(req))? else {
        return Err("expected Meta outcome".into());
    };
    Ok(out)
}

fn expect_err(eng: &Engine, req: Request) -> Result<FesError, Box<dyn std::error::Error>> {
    eng.execute(req)
        .err()
        .ok_or_else(|| "expected request to fail".into())
}

#[cfg(unix)]
#[test]
fn meta_symlink_file_escape_fails_closed_on_read_and_write_paths() -> TestResult {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new()?;
    let (kb_dir, cache_dir, outside) = (
        tmp.path().join("kb"),
        tmp.path().join("cache"),
        tmp.path().join("outside"),
    );
    std::fs::create_dir_all(&outside)?;
    let secret_file = outside.join("secret.jsonl");
    let sentinel = "SECRET_SENTINEL_DO_NOT_LEAK\n";
    std::fs::write(&secret_file, sentinel)?;

    let eng = init_notes_kb(&kb_dir, &cache_dir, "sec")?;
    create_claim(&eng, "doc-1", "Doc One", "Claim alpha. ^b1\n")?;

    let meta_dir = kb_dir.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    symlink(&secret_file, meta_dir.join("doc-1.jsonl"))?;

    for req in [
        Request::Get(GetRequest {
            kb: None,
            id: "doc-1".into(),
            include_fields: true,
            max_body_lines: None,
            from_index: false,
            with_meta_fields: false,
            outline: false,
            ..Default::default()
        }),
        Request::MetaList(MetaListRequest {
            kb: None,
            id: "doc-1".into(),
            kind: None,
            stale_only: false,
        }),
        Request::Orient(OrientRequest {
            kb: None,
            id: Some("doc-1".into()),
            ..OrientRequest::default()
        }),
        Request::Lint(LintRequest::default()),
    ] {
        let err = expect_err(&eng, req)?;
        assert_eq!(err.code, ErrorCode::OutsideKbRoot);
        assert!(!err.message.contains("SECRET_SENTINEL"));
    }

    let mut sweep = make_meta_req("doc-1", MetaKind::Sweep, "entry", "sweep attempt");
    sweep.verdict = Some("negative".into());
    let mut verif = make_meta_req("doc-1", MetaKind::Verification, "entry", "verify attempt");
    verif.source_ref = Some("https://example.org/src".into());
    verif.verdict = Some("verified".into());
    for req in [
        make_meta_req("doc-1", MetaKind::WorkLog, "entry", "log attempt"),
        sweep,
        make_meta_req("doc-1", MetaKind::Challenge, "entry", "challenge attempt"),
        verif,
    ] {
        assert_eq!(
            expect_err(&eng, Request::MetaAppend(req))?.code,
            ErrorCode::OutsideKbRoot
        );
    }
    assert_eq!(std::fs::read_to_string(&secret_file)?, sentinel);
    Ok(())
}

#[cfg(unix)]
#[test]
fn meta_symlink_dir_and_dangling_escape_fail_closed() -> TestResult {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new()?;
    let (kb_dir, cache_dir, outside) = (
        tmp.path().join("kb"),
        tmp.path().join("cache"),
        tmp.path().join("outside"),
    );
    std::fs::create_dir_all(&outside)?;

    let eng = init_notes_kb(&kb_dir, &cache_dir, "sec2")?;
    create_claim(&eng, "doc-1", "Doc One", "Claim alpha.\n")?;
    create_claim(&eng, "doc-2", "Doc Two", "Healthy sibling.\n")?;

    let meta_dir = kb_dir.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let evil_link = meta_dir.join("doc-1.jsonl");
    let never_created = outside.join("never-created.jsonl");
    symlink(&never_created, &evil_link)?;
    assert_eq!(
        expect_err(
            &eng,
            Request::MetaAppend(make_meta_req("doc-1", MetaKind::WorkLog, "entry", "dangle"))
        )?
        .code,
        ErrorCode::OutsideKbRoot
    );
    assert!(!never_created.exists());

    std::fs::remove_file(&evil_link)?;
    std::fs::remove_dir_all(&meta_dir)?;
    symlink(&outside, &meta_dir)?;

    for req in [
        Request::MetaList(MetaListRequest {
            kb: None,
            id: "doc-2".into(),
            kind: None,
            stale_only: false,
        }),
        Request::MetaAppend(make_meta_req("doc-2", MetaKind::WorkLog, "entry", "dir")),
        Request::Lint(LintRequest::default()),
    ] {
        assert_eq!(expect_err(&eng, req)?.code, ErrorCode::OutsideKbRoot);
    }
    assert!(!outside.join("doc-2.jsonl").exists());
    Ok(())
}

#[test]
fn non_utf8_binary_md_is_isolated_across_sync_query_get_patch_and_lint() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_notes_kb(&kb_dir, &cache_dir, "utf8")?;

    create_claim(
        &eng,
        "healthy-1",
        "Healthy Entry",
        "Original healthy body.\n",
    )?;
    create_claim(&eng, "turns-bad", "Soon Corrupt", "Valid initially.\n")?;

    let bad_path = kb_dir.join("claims").join("binary-garbage.md");
    std::fs::create_dir_all(bad_path.parent().ok_or("missing parent")?)?;
    std::fs::write(&bad_path, [0xff, 0xfe, 0x00, 0x80, b'\n'])?;

    // Sync succeeds with warning instead of bricking the KB.
    let Outcome::Sync(sync_out) = eng.execute(Request::Sync {
        kb: None,
        embed: false,
    })?
    else {
        return Err("expected Sync outcome".into());
    };
    assert!(
        sync_out
            .warnings
            .iter()
            .any(|w| w.contains("binary-garbage.md")),
        "expected warning for binary-garbage.md, got {:?}",
        sync_out.warnings
    );

    // Query, Get, and Patch all succeed on healthy sibling entries.
    let Outcome::Query(q) = eng.execute(Request::Query(QueryRequest {
        text: Some("Healthy".into()),
        limit: 10,
        ..QueryRequest::default()
    }))?
    else {
        return Err("expected Query outcome".into());
    };
    assert_eq!(q.total, 1);
    assert_eq!(q.hits[0].id, "healthy-1");

    let Outcome::Entry(got) = eng.execute(Request::Get(GetRequest {
        kb: None,
        id: "healthy-1".into(),
        include_fields: true,
        max_body_lines: None,
        from_index: false,
        with_meta_fields: false,
        outline: false,
        ..Default::default()
    }))?
    else {
        return Err("expected Entry outcome".into());
    };
    assert_eq!(got.id, "healthy-1");

    let Outcome::Write(patched) = eng.execute(Request::Patch(PatchRequest {
        kb: None,
        id: "healthy-1".into(),
        expect_hash: Some(got.content_hash),
        reason: None,
        ops: vec![PatchOp::Set {
            field: "title".into(),
            value: json!("Healthy Entry Patched"),
        }],
        ..Default::default()
    }))?
    else {
        return Err("expected Write outcome".into());
    };
    assert!(patched.changed);

    // Overwriting a previously valid entry with invalid UTF-8 is also isolated cleanly.
    let turns_bad_path = kb_dir.join("claims").join("turns-bad.md");
    std::fs::write(&turns_bad_path, [0x80, 0x81, 0xff])?;

    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected Lint outcome".into());
    };
    assert_eq!(lint.error_count, 2, "findings: {:?}", lint.findings);
    let syntax_findings: Vec<_> = lint
        .findings
        .iter()
        .filter(|f| f.rule == "frontmatter_syntax")
        .collect();
    assert_eq!(syntax_findings.len(), 2);
    assert!(syntax_findings.iter().all(|f| f.message.contains("UTF-8")));

    // Fixing both files restores full health with zero lint errors.
    std::fs::remove_file(&bad_path)?;
    std::fs::remove_file(&turns_bad_path)?;
    let Outcome::Lint(clean_lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected Lint outcome".into());
    };
    assert_eq!(
        clean_lint.error_count, 0,
        "findings: {:?}",
        clean_lint.findings
    );
    Ok(())
}

#[test]
fn meta_sweep_verdict_validation_enforces_allowed_values() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_notes_kb(&kb_dir, &cache_dir, "valsw")?;
    create_claim(&eng, "c-val", "Validation Target", "Claim text.\n")?;

    for bad_verdict in ["bogus", "supports-absence", "   "] {
        let mut req = make_meta_req("c-val", MetaKind::Sweep, "entry", "bad sweep");
        req.scope = Some("archive".into());
        req.verdict = Some(bad_verdict.into());
        let err = eng
            .execute(Request::MetaAppend(req))
            .err()
            .ok_or("expected invalid sweep verdict to fail")?;
        assert_eq!(
            err.code,
            ErrorCode::ValidationFailed,
            "verdict={bad_verdict}"
        );
        assert!(err.did_you_mean().iter().any(|s| s == "negative"));
        assert!(err.did_you_mean().iter().any(|s| s == "supports_absence"));
        assert!(err.did_you_mean().iter().any(|s| s == "contradicts"));
        assert!(err.did_you_mean().iter().any(|s| s == "corroborates"));
    }

    for (input, expected) in [
        ("negative", "negative"),
        ("supports_absence", "supports_absence"),
        ("corroborates", "corroborates"),
        ("CONTRADICTS", "contradicts"),
    ] {
        let mut req = make_meta_req("c-val", MetaKind::Sweep, "entry", "valid sweep");
        req.scope = Some("archive".into());
        req.verdict = Some(input.into());
        let Outcome::Meta(out) = eng.execute(Request::MetaAppend(req))? else {
            return Err("expected Meta outcome".into());
        };
        let last = out.records.last().ok_or("missing last record")?;
        assert_eq!(last.record.verdict.as_deref(), Some(expected));
    }
    Ok(())
}

#[test]
fn meta_challenge_target_validation_matches_verify() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_notes_kb(&kb_dir, &cache_dir, "valch")?;

    create_claim(
        &eng,
        "c-val",
        "Validation Target",
        "## Findings\n\nExact quoted sentence.\n\nAnchored block. ^b1\n",
    )?;

    let quote_missing = expect_err(
        &eng,
        Request::MetaAppend(make_meta_req("c-val", MetaKind::Challenge, "quote", "no q")),
    )?;
    assert_eq!(quote_missing.code, ErrorCode::InvalidArgument);

    let mut quote_not_found = make_meta_req("c-val", MetaKind::Challenge, "quote", "wrong quote");
    quote_not_found.quote = Some("Text not present anywhere".into());
    assert_eq!(
        expect_err(&eng, Request::MetaAppend(quote_not_found))?.code,
        ErrorCode::NotFound
    );

    for bad_target in ["^missing", "#missing-heading", "field:nonexistent"] {
        let err = expect_err(
            &eng,
            Request::MetaAppend(make_meta_req("c-val", MetaKind::Challenge, bad_target, "x")),
        )?;
        assert_eq!(err.code, ErrorCode::NotFound, "target={bad_target}");
    }

    let entry_ch = exec_meta(
        &eng,
        make_meta_req("c-val", MetaKind::Challenge, "entry", "whole entry"),
    )?;
    assert!(entry_ch
        .records
        .last()
        .ok_or("missing")?
        .record
        .value_hash
        .is_none());

    let mut quote_ok = make_meta_req("c-val", MetaKind::Challenge, "quote", "quote challenge");
    quote_ok.quote = Some("Exact   quoted\nsentence.".into());
    let q_ch = exec_meta(&eng, quote_ok)?;
    assert!(q_ch
        .records
        .last()
        .ok_or("missing")?
        .record
        .value_hash
        .is_some());

    for valid_target in ["^b1", "#findings", "field:status"] {
        let res = exec_meta(
            &eng,
            make_meta_req("c-val", MetaKind::Challenge, valid_target, "anchored"),
        )?;
        assert!(
            res.records
                .last()
                .ok_or("missing")?
                .record
                .value_hash
                .is_some(),
            "expected value_hash for target={valid_target}"
        );
    }
    Ok(())
}

#[test]
fn duplicate_quote_verifications_auto_supersede_and_match_verified_anchors() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_notes_kb(&kb_dir, &cache_dir, "qdedup")?;

    create_claim(
        &eng,
        "c-q",
        "Quote Dedupe",
        "First claim alpha.\n\nSecond claim beta.\n",
    )?;

    let verify_quote = |quote: &str, verdict: &str, src: Option<&str>, note: &str| {
        let mut req = make_meta_req("c-q", MetaKind::Verification, "quote", note);
        req.quote = Some(quote.to_owned());
        req.verdict = Some(verdict.to_owned());
        req.source_ref = src.map(str::to_owned);
        req
    };

    // 1. Two promoting verifications on the same normalized quote auto-supersede.
    let Outcome::Meta(m1) = eng.execute(Request::MetaAppend(verify_quote(
        "First claim alpha.",
        "verified",
        Some("https://example.org/s1"),
        "Initial verify",
    )))?
    else {
        return Err("expected Meta".into());
    };
    let id1 = m1.records[0].record.id.clone();
    assert_eq!(m1.epistemic.verified_anchors, 1);

    let Outcome::Meta(m2) = eng.execute(Request::MetaAppend(verify_quote(
        "First   claim\nalpha.",
        "verified",
        Some("https://example.org/s2"),
        "Duplicate normalized verify",
    )))?
    else {
        return Err("expected Meta".into());
    };
    let id2 = m2.records[1].record.id.clone();
    assert_eq!(
        m2.records[1].record.supersedes.as_deref(),
        Some(id1.as_str())
    );
    assert_eq!(
        m2.records[0].verification_status,
        Some(VerificationStatus::Superseded {
            superseded_by: id2.clone()
        })
    );
    assert_eq!(
        m2.records[1].verification_status,
        Some(VerificationStatus::Fresh)
    );
    let fresh_count_m2 = m2
        .records
        .iter()
        .filter(|r| r.verification_status == Some(VerificationStatus::Fresh))
        .count();
    assert_eq!(fresh_count_m2, 1);
    assert_eq!(m2.epistemic.verified_anchors, 1);
    assert_eq!(m2.epistemic.state, EpistemicState::Verified);

    // 2. An intermediate non-promoting verification does NOT break auto-supersede for a third verify.
    eng.execute(Request::MetaAppend(verify_quote(
        "First claim alpha.",
        "unconfirmed",
        None,
        "Non-promoting note",
    )))?;
    let Outcome::Meta(m4) = eng.execute(Request::MetaAppend(verify_quote(
        "First claim alpha.",
        "verified",
        Some("https://example.org/s3"),
        "Third promoting verify",
    )))?
    else {
        return Err("expected Meta".into());
    };
    let id4 = m4.records[3].record.id.clone();
    assert_eq!(
        m4.records[3].record.supersedes.as_deref(),
        Some(id2.as_str())
    );
    assert_eq!(
        m4.records[1].verification_status,
        Some(VerificationStatus::Superseded { superseded_by: id4 })
    );
    assert_eq!(m4.epistemic.verified_anchors, 1);

    // 3. A distinct quote adds a second verified anchor without superseding the first.
    let Outcome::Meta(m5) = eng.execute(Request::MetaAppend(verify_quote(
        "Second claim beta.",
        "verified",
        Some("https://example.org/s4"),
        "Second distinct quote",
    )))?
    else {
        return Err("expected Meta".into());
    };
    assert!(m5.records[4].record.supersedes.is_none());
    assert_eq!(m5.epistemic.verified_anchors, 2);
    Ok(())
}

#[test]
fn stale_fes2_tmp_files_are_ignored_and_opportunistically_cleaned() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_notes_kb(&kb_dir, &cache_dir, "hygiene")?;

    create_claim(&eng, "c-1", "Claim One", "Body one.\n")?;
    let stale_md_tmp = kb_dir.join("claims").join(".fes2-tmp-deadbeef.md");
    let stale_meta_tmp = kb_dir
        .join(".kb")
        .join("meta")
        .join(".fes2-tmp-cafebabe.jsonl");
    std::fs::write(&stale_md_tmp, "not valid yaml or utf8 partial write")?;
    std::fs::write(&stale_meta_tmp, "{truncated jsonl")?;

    // Sync, query, and lint ignore stale .fes2-tmp-* files.
    let Outcome::Query(q) = eng.execute(Request::Query(QueryRequest {
        limit: 10,
        ..QueryRequest::default()
    }))?
    else {
        return Err("expected Query".into());
    };
    assert_eq!(q.total, 1);
    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected Lint".into());
    };
    assert_eq!(lint.error_count, 0, "findings: {:?}", lint.findings);

    // Subsequent write-locked operations clean up stale .fes2-tmp-* in their target dirs.
    create_claim(&eng, "c-2", "Claim Two", "Body two.\n")?;
    assert!(!stale_md_tmp.exists());

    eng.execute(Request::MetaAppend(make_meta_req(
        "c-1",
        MetaKind::WorkLog,
        "entry",
        "trigger meta cleanup",
    )))?;
    assert!(!stale_meta_tmp.exists());
    Ok(())
}
