#![allow(clippy::unwrap_used)]

use fes2_engine::{discover_library, AllowAllAuthorizer, Engine, ScopedLibrary};
use fes2_model::{
    Capability, CreateRequest, DeleteRequest, ErrorCode, GetRequest, InitRequest, InitTemplate,
    LintRequest, LintSeverity, MetaAppendRequest, MetaKind, MetaResolveRequest, MoveRequest,
    OrientRequest, Outcome, PatchOp, PatchRequest, Principal, QueryRequest, QueueClaimRequest,
    QueueTransitionRequest, Request,
};
use fes2_patch::{parse_entry, qualify_bare_wikilinks, WikilinkResolution};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn init_research_kb(dir: &Path, cache_dir: &Path, name: &str) -> TestResult {
    let eng = Engine::new(dir).with_cache_dir(cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: dir.to_path_buf(),
        name: Some(name.to_owned()),
        template: InitTemplate::Research,
    }))?;
    Ok(())
}

fn create_ticket(eng: &Engine, kb: Option<&str>, id: &str, title: &str) -> TestResult {
    eng.execute(Request::Create(CreateRequest {
        kb: kb.map(str::to_owned),
        entry_type: "ticket".into(),
        id: Some(id.into()),
        title: title.into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("status".into(), json!("open"))]),
        body: "Initial ticket body.\n".into(),
        dry_run: false,
    }))?;
    Ok(())
}

fn create_note(eng: &Engine, id: &str, title: &str, body: &str) -> TestResult {
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "note".into(),
        id: Some(id.into()),
        title: title.into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: body.into(),
        dry_run: false,
    }))?;
    Ok(())
}

fn build_denied_write_requests() -> Vec<(&'static str, Request)> {
    vec![
        (
            "create",
            Request::Create(CreateRequest {
                kb: Some("ref".into()),
                entry_type: "ticket".into(),
                id: Some("t-new".into()),
                title: "Blocked".into(),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::from([("status".into(), json!("open"))]),
                body: "nope\n".into(),
                dry_run: false,
            }),
        ),
        (
            "patch",
            Request::Patch(PatchRequest {
                kb: Some("ref".into()),
                id: "t-1".into(),
                expect_hash: None,
                ops: vec![PatchOp::Set {
                    field: "title".into(),
                    value: json!("Edited"),
                }],
                dry_run: false,
                reason: None,
                ..Default::default()
            }),
        ),
        (
            "move",
            Request::Move(MoveRequest {
                kb: Some("ref".into()),
                id: "t-1".into(),
                new_rel_path: "tickets/t-1-moved.md".into(),
                expect_hash: None,
                dry_run: false,
                force: true,
            }),
        ),
        (
            "delete",
            Request::Delete(DeleteRequest {
                kb: Some("ref".into()),
                id: "t-1".into(),
                expect_hash: None,
                dry_run: false,
                purge_meta: false,
                force: true,
            }),
        ),
    ]
}

fn build_denied_meta_and_queue_requests(challenge_id: String) -> Vec<(&'static str, Request)> {
    vec![
        (
            "meta_append",
            Request::MetaAppend(MetaAppendRequest {
                kb: Some("ref".into()),
                id: "t-1".into(),
                author: "consumer".into(),
                kind: MetaKind::WorkLog,
                target: "entry".into(),
                quote: None,
                source_ref: None,
                scope: None,
                verdict: None,
                resolved: false,
                supersedes: None,
                data: BTreeMap::new(),
                note: "Blocked log".into(),
            }),
        ),
        (
            "meta_resolve",
            Request::MetaResolve(MetaResolveRequest {
                kb: Some("ref".into()),
                id: "t-1".into(),
                challenge_id,
                author: "consumer".into(),
                note: "Blocked resolve".into(),
            }),
        ),
        (
            "queue_claim",
            Request::QueueClaim(QueueClaimRequest {
                kb: Some("ref".into()),
                id: "t-1".into(),
                worker_id: "consumer".into(),
                run_id: None,
                ttl_secs: Some(600),
                durable: false,
            }),
        ),
        (
            "queue_transition",
            Request::QueueTransition(QueueTransitionRequest {
                kb: Some("ref".into()),
                id: "t-1".into(),
                to_status: "in_progress".into(),
                worker_id: Some("consumer".into()),
                reason: None,
                expect_hash: None,
                release_lease: true,
                force: false,
            }),
        ),
        (
            "orient_claim",
            Request::Orient(OrientRequest {
                kb: Some("ref".into()),
                id: Some("t-1".into()),
                claim_worker: Some("consumer".into()),
                ..OrientRequest::default()
            }),
        ),
    ]
}

fn assert_scoped_read_only_choke_point(root: &Path, cache_dir: &Path) -> TestResult {
    let ctx = discover_library(root, Some(cache_dir))?;
    let principal = Principal::local("consumer");
    let auth = AllowAllAuthorizer;
    let scoped = ScopedLibrary::new(&ctx, &principal, &auth);
    assert!(scoped.permits("ref", Capability::Read));
    for cap in [
        Capability::Write,
        Capability::MetaAppend,
        Capability::Claim,
        Capability::TransitionApprove,
        Capability::Admin,
    ] {
        assert!(!scoped.permits("ref", cap), "ref must deny {cap:?}");
        assert!(
            scoped.require_capability("ref", cap).is_err(),
            "require_capability must deny {cap:?}"
        );
        assert!(
            !scoped
                .authorized_handles(cap)
                .iter()
                .any(|h| h.name() == "ref"),
            "authorized_handles must exclude ref for {cap:?}"
        );
    }
    assert!(scoped.permits("work", Capability::Write));
    Ok(())
}

#[test]
fn mount_read_only_in_library_toml_enforces_permission_denied_while_author_stays_writable(
) -> TestResult {
    let tmp = TempDir::new()?;
    let ref_kb = tmp.path().join("ref-kb");
    let work_kb = tmp.path().join("work-kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&ref_kb)?;
    std::fs::create_dir_all(&work_kb)?;

    init_research_kb(&ref_kb, &cache_dir, "ref-kb")?;
    init_research_kb(&work_kb, &cache_dir, "work-kb")?;

    let author_eng = Engine::new(&ref_kb).with_cache_dir(&cache_dir);
    create_ticket(&author_eng, None, "t-1", "Reference Ticket")?;
    let Outcome::Meta(ch_out) = author_eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "t-1".into(),
        author: "author".into(),
        kind: MetaKind::Challenge,
        target: "entry".into(),
        quote: None,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Open challenge".into(),
    }))?
    else {
        return Err("expected meta outcome".into());
    };

    std::fs::write(
        tmp.path().join(".fes2-library.toml"),
        "library = \"consumer\"\n[kbs]\nref = { path = \"ref-kb\", read_only = true }\nwork = { path = \"work-kb\" }\n",
    )?;
    assert_scoped_read_only_choke_point(tmp.path(), &cache_dir)?;

    let consumer_eng = Engine::new(tmp.path()).with_cache_dir(&cache_dir);
    assert!(consumer_eng
        .execute(Request::Get(GetRequest {
            kb: Some("ref".into()),
            id: "t-1".into(),
            max_body_lines: None,
            include_fields: true,
            from_index: false,
            with_meta_fields: false,
            outline: false,
            ..Default::default()
        }))
        .is_ok());
    assert!(consumer_eng
        .execute(Request::Query(QueryRequest {
            kbs: vec!["ref".into()],
            ..QueryRequest::default()
        }))
        .is_ok());
    create_ticket(&consumer_eng, Some("work"), "w-1", "Writable Ticket")?;

    let challenge_id = ch_out.records[0].record.id.clone();
    let mut denied = build_denied_write_requests();
    denied.extend(build_denied_meta_and_queue_requests(challenge_id));
    for (label, req) in denied {
        let err = consumer_eng
            .execute(req)
            .expect_err(&format!("{label} must fail on read_only mount"));
        assert_eq!(
            err.code,
            ErrorCode::PermissionDenied,
            "{label} returned wrong error code: {err}"
        );
    }

    create_ticket(&author_eng, None, "t-2", "Still Writable By Author")?;
    Ok(())
}

#[test]
fn valid_asset_embeds_lint_clean_and_skip_wikilink_qualification() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(kb_dir.join("assets"))?;
    std::fs::create_dir_all(kb_dir.join("notes"))?;
    std::fs::write(kb_dir.join("assets/mockup.png"), b"png-bytes")?;
    std::fs::write(kb_dir.join("assets/spec.pdf"), b"pdf-bytes")?;
    std::fs::write(kb_dir.join("notes/local.svg"), b"<svg/>")?;

    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("design".into()),
        template: InitTemplate::Notes,
    }))?;
    create_note(&eng, "target-note", "Target Note", "Target content.\n")?;
    create_note(
        &eng,
        "visual-spec",
        "Visual Spec",
        concat!(
            "Existing root asset: ![[assets/mockup.png|600]]\n",
            "Existing PDF with page anchor: ![[assets/spec.pdf#page=2|Spec]]\n",
            "Existing sibling asset: ![[local.svg]]\n",
            "Real link: [[target-note]]\n",
        ),
    )?;

    let Outcome::Lint(clean_lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected lint outcome".into());
    };
    assert_eq!(
        clean_lint.error_count, 0,
        "findings: {:?}",
        clean_lint.findings
    );
    assert_eq!(
        clean_lint.warning_count, 0,
        "findings: {:?}",
        clean_lint.findings
    );

    let raw = "---\nid: x\ntitle: X\ntype: note\n---\n\nSee ![[assets/mockup.png]] and [[bare]].\n";
    let parsed = parse_entry(raw)?;
    assert_eq!(parsed.asset_embeds.len(), 1);
    assert_eq!(parsed.wikilinks.len(), 1);
    let rewritten = qualify_bare_wikilinks(raw, |t| WikilinkResolution::Qualify {
        target_kb: "other".into(),
        target_id: t.to_owned(),
    });
    assert!(rewritten.content.contains("![[assets/mockup.png]]"));
    assert!(rewritten.content.contains("[[other:bare]]"));
    Ok(())
}

#[test]
fn missing_and_escaping_asset_embeds_report_distinct_rules_from_broken_wikilinks() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir)?;

    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("design".into()),
        template: InitTemplate::Notes,
    }))?;
    create_note(
        &eng,
        "mixed-issues",
        "Mixed Issues",
        concat!(
            "Missing asset: ![[assets/missing-mockup.png]]\n",
            "Path escape: ![[../outside.png]]\n",
            "Absolute escape: ![[/etc/passwd]]\n",
            "Real broken wikilink: [[missing-entry]]\n",
            "Markdown transclusion missing: ![[missing-transclusion]]\n",
        ),
    )?;

    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected lint outcome".into());
    };

    let broken: Vec<_> = lint
        .findings
        .iter()
        .filter(|f| f.rule == "broken_link")
        .collect();
    assert_eq!(broken.len(), 2, "broken findings: {broken:?}");
    assert!(broken.iter().any(|f| f.message.contains("missing-entry")));
    assert!(broken
        .iter()
        .any(|f| f.message.contains("missing-transclusion")));
    assert!(!broken
        .iter()
        .any(|f| f.message.contains("missing-mockup.png")));

    let missing_assets: Vec<_> = lint
        .findings
        .iter()
        .filter(|f| f.rule == "missing_asset")
        .collect();
    assert_eq!(missing_assets.len(), 1);
    assert_eq!(missing_assets[0].severity, LintSeverity::Warning);

    let escapes: Vec<_> = lint
        .findings
        .iter()
        .filter(|f| f.rule == "outside_kb_root")
        .collect();
    assert_eq!(escapes.len(), 2);
    assert!(escapes.iter().all(|f| f.severity == LintSeverity::Error));

    let Outcome::Lint(filtered) = eng.execute(Request::Lint(LintRequest {
        rules: vec!["missing_asset".into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected lint outcome".into());
    };
    assert_eq!(filtered.findings.len(), 1);
    assert_eq!(filtered.findings[0].rule, "missing_asset");
    Ok(())
}

#[cfg(unix)]
#[test]
fn symlinked_asset_embed_is_rejected_as_outside_kb_root() -> TestResult {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let outside_file = tmp.path().join("secret.png");
    std::fs::write(&outside_file, b"secret")?;
    std::fs::create_dir_all(kb_dir.join("assets"))?;
    symlink(&outside_file, kb_dir.join("assets/escaped.png"))?;

    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("sym".into()),
        template: InitTemplate::Notes,
    }))?;
    create_note(
        &eng,
        "n-sym",
        "Symlink Test",
        "Bad embed: ![[assets/escaped.png]]\n",
    )?;

    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected lint outcome".into());
    };
    assert_eq!(lint.error_count, 1, "findings: {:?}", lint.findings);
    assert_eq!(lint.findings[0].rule, "outside_kb_root");
    assert_eq!(lint.findings[0].severity, LintSeverity::Error);
    Ok(())
}
