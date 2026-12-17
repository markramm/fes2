use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, EpistemicState, ErrorCode, LintRequest, MetaAppendRequest, MetaKind,
    Outcome, Principal, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct WritePubNoReadSecAuthorizer;

impl Authorizer for WritePubNoReadSecAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "pub-writer" => {
                kb == "pub_kb"
                    && matches!(
                        cap,
                        Capability::Read | Capability::Write | Capability::MetaAppend
                    )
            }
            _ => false,
        }
    }
}

fn seed_library(root: &Path) -> Result<Engine, Box<dyn std::error::Error>> {
    let pub_dir = root.join("pub_kb");
    let other_dir = root.join("other-kb");
    let sec_dir = root.join("sec_kb");
    std::fs::create_dir_all(&pub_dir)?;
    std::fs::create_dir_all(&other_dir)?;
    std::fs::create_dir_all(&sec_dir)?;

    let schema = |name: &str, require_primary: bool| {
        format!(
            concat!(
                "version: 2\nname: {name}\n",
                "epistemic:\n  require_primary_tier: {req}\n",
                "relations:\n",
                "  supports: {{ inverse: supported_by, epistemic_role: supports }}\n",
                "types:\n  claim:\n    fields:\n",
                "      status: {{ type: text }}\n",
                "      supports: {{ type: ref_list }}\n",
            ),
            name = name,
            req = require_primary
        )
    };
    std::fs::write(pub_dir.join("kb.yaml"), schema("pub_kb", true))?;
    std::fs::write(other_dir.join("kb.yaml"), schema("other-kb", false))?;
    std::fs::write(sec_dir.join("kb.yaml"), schema("sec_kb", false))?;
    std::fs::write(
        root.join(".fes2-library.toml"),
        concat!(
            "library = \"stage3\"\n\n",
            "[kbs.pub_kb]\npath = \"pub_kb\"\n\n",
            "[kbs.other-kb]\npath = \"other-kb\"\n\n",
            "[kbs.sec_kb]\npath = \"sec_kb\"\n",
        ),
    )?;
    let auth: Arc<dyn Authorizer> = Arc::new(WritePubNoReadSecAuthorizer);
    Ok(Engine::new(root)
        .with_cache_dir(root.join("cache"))
        .with_authorizer(auth))
}

fn create_claim(
    engine: &Engine,
    principal: &Principal,
    kb: &str,
    id: &str,
    fields: BTreeMap<String, serde_json::Value>,
) -> TestResult {
    engine.execute_as(
        principal,
        Request::Create(CreateRequest {
            kb: Some(kb.into()),
            entry_type: "claim".into(),
            id: Some(id.into()),
            title: id.into(),
            summary: None,
            tags: Vec::new(),
            fields,
            body: format!("Claim body {id}."),
            dry_run: false,
        }),
    )?;
    Ok(())
}

fn verify_req(kb: &str, id: &str, source_ref: Option<&str>, source_tier: Option<&str>) -> Request {
    let mut data = BTreeMap::new();
    if let Some(tier) = source_tier {
        data.insert("source_tier".into(), json!(tier));
    }
    Request::MetaAppend(MetaAppendRequest {
        kb: Some(kb.into()),
        id: id.into(),
        author: "tester".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        source_ref: source_ref.map(str::to_owned),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data,
        note: "stage3 verification".into(),
    })
}

#[test]
fn write_and_index_unify_provenance_self_citation_bypasses_and_external_citations() -> TestResult {
    let tmp = TempDir::new()?;
    let engine = seed_library(tmp.path())?;
    let admin = Principal::local("admin");
    let pub_writer = Principal::token("pub-writer");

    create_claim(&engine, &admin, "pub_kb", "c-1", BTreeMap::new())?;
    create_claim(&engine, &admin, "other-kb", "entry-1", BTreeMap::new())?;
    create_claim(&engine, &admin, "sec_kb", "secret-1", BTreeMap::new())?;

    // Missing/whitespace source_ref with --source-tier 1A and empty --source-tier "" rejected.
    for (src, tier) in [
        (None, Some("1A")),
        (Some("   "), Some("1A")),
        (Some("https://sec.gov/1"), Some("")),
    ] {
        let err = engine
            .execute_as(&admin, verify_req("pub_kb", "c-1", src, tier))
            .err()
            .ok_or_else(|| format!("expected ValidationFailed for src={src:?} tier={tier:?}"))?;
        assert_eq!(err.code, ErrorCode::ValidationFailed);
    }

    // Wikilink, fragment, block-ref, case-variant, and out-of-scope KB self-citations rejected.
    for bad_ref in [
        "[[other-kb:entry-1]]",
        "[[other-kb:entry-1|Alias]]",
        "other-kb:entry-1#sec",
        "other-kb:entry-1^b1",
        "OTHER-KB:entry-1",
    ] {
        let err = engine
            .execute_as(
                &admin,
                verify_req("pub_kb", "c-1", Some(bad_ref), Some("1A")),
            )
            .err()
            .ok_or_else(|| format!("expected self-citation rejection for {bad_ref}"))?;
        assert_eq!(err.code, ErrorCode::ValidationFailed);
    }

    // Restricted principal without Read on sec_kb still cannot self-cite sec_kb (no leak in error).
    let err_sec = engine
        .execute_as(
            &pub_writer,
            verify_req("pub_kb", "c-1", Some("sec_kb:secret-1"), Some("1A")),
        )
        .err()
        .ok_or("expected out-of-scope self-citation rejection")?;
    assert_eq!(err_sec.code, ErrorCode::ValidationFailed);
    assert!(!err_sec.message.contains("sec_kb"));

    // Real external citations (including WF5 "local: documents/..." and custom external schemes)
    // succeed at write time AND promote cleanly at index time.
    for (cid, ext_ref) in [
        ("c-wf5", "local: documents/foo.txt"),
        ("c-docket", "docket:2026-1234"),
        ("c-custom", "customscheme:2026-99"),
    ] {
        create_claim(&engine, &admin, "pub_kb", cid, BTreeMap::new())?;
        let Outcome::Meta(m) =
            engine.execute_as(&admin, verify_req("pub_kb", cid, Some(ext_ref), Some("1A")))?
        else {
            return Err("expected Meta outcome".into());
        };
        assert_eq!(
            m.epistemic.state,
            EpistemicState::Verified,
            "external ref {ext_ref:?} should promote"
        );
        assert_eq!(m.epistemic.verified_anchors, 1);
    }
    Ok(())
}

#[test]
fn lint_warns_on_status_supported_mismatch_and_clears_when_supported() -> TestResult {
    let tmp = TempDir::new()?;
    let engine = seed_library(tmp.path())?;
    let admin = Principal::local("admin");

    create_claim(
        &engine,
        &admin,
        "other-kb",
        "c-sup-mismatch",
        BTreeMap::from([("status".into(), json!("supported"))]),
    )?;

    let Outcome::Lint(before) = engine.execute_as(
        &admin,
        Request::Lint(LintRequest {
            kb: Some("other-kb".into()),
            ..LintRequest::default()
        }),
    )?
    else {
        return Err("expected Lint outcome".into());
    };
    assert!(before.findings.iter().any(|f| {
        f.rule == "status_epistemic_mismatch"
            && f.id.as_deref() == Some("c-sup-mismatch")
            && f.message.contains("supported")
    }));

    // Adding an active supporting edge promotes epistemic_state to Supported and clears warning.
    create_claim(
        &engine,
        &admin,
        "other-kb",
        "c-backer",
        BTreeMap::from([("supports".into(), json!(["c-sup-mismatch"]))]),
    )?;
    let Outcome::Lint(after) = engine.execute_as(
        &admin,
        Request::Lint(LintRequest {
            kb: Some("other-kb".into()),
            ..LintRequest::default()
        }),
    )?
    else {
        return Err("expected Lint outcome".into());
    };
    assert!(!after.findings.iter().any(|f| {
        f.rule == "status_epistemic_mismatch" && f.id.as_deref() == Some("c-sup-mismatch")
    }));
    Ok(())
}

#[test]
fn lint_trims_whitespace_padded_verified_and_supported_status() -> TestResult {
    let tmp = TempDir::new()?;
    let engine = seed_library(tmp.path())?;
    let admin = Principal::local("admin");

    create_claim(
        &engine,
        &admin,
        "other-kb",
        "c-pad-verif",
        BTreeMap::from([("status".into(), json!("  verified  "))]),
    )?;
    create_claim(
        &engine,
        &admin,
        "other-kb",
        "c-pad-sup",
        BTreeMap::from([("status".into(), json!("  supported  "))]),
    )?;

    let Outcome::Lint(out) = engine.execute_as(
        &admin,
        Request::Lint(LintRequest {
            kb: Some("other-kb".into()),
            ..LintRequest::default()
        }),
    )?
    else {
        return Err("expected Lint outcome".into());
    };
    assert!(out.findings.iter().any(|f| {
        f.rule == "status_epistemic_mismatch"
            && f.id.as_deref() == Some("c-pad-verif")
            && f.message.contains("verified")
    }));
    assert!(out.findings.iter().any(|f| {
        f.rule == "status_epistemic_mismatch"
            && f.id.as_deref() == Some("c-pad-sup")
            && f.message.contains("supported")
    }));
    Ok(())
}
