use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, EpistemicState, EpistemicSummary, ErrorCode, GetRequest,
    InitRequest, InitTemplate, MetaAppendRequest, MetaKind, MetaListRequest, OrientRequest,
    Outcome, PatchOp, PatchRequest, Principal, QueryRequest, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const REDACTED: &str = "<restricted>";

struct ScopedEpistemicAuthorizer;

impl Authorizer for ScopedEpistemicAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "public-reader" => kb == "pub_kb" && matches!(cap, Capability::Read),
            _ => false,
        }
    }
}

fn create_claim(
    engine: &Engine,
    principal: &Principal,
    kb: &str,
    id: &str,
    fields: BTreeMap<String, serde_json::Value>,
) -> Result<EpistemicState, Box<dyn std::error::Error>> {
    let Outcome::Write(w) = engine.execute_as(
        principal,
        Request::Create(CreateRequest {
            kb: Some(kb.into()),
            entry_type: "claim".into(),
            id: Some(id.into()),
            title: id.into(),
            summary: None,
            tags: Vec::new(),
            fields,
            body: format!("Body for {kb}:{id}."),
            dry_run: false,
        }),
    )?
    else {
        return Err("expected Write outcome".into());
    };
    Ok(w.epistemic_state)
}

fn get_epistemic(
    engine: &Engine,
    principal: &Principal,
    kb: &str,
    id: &str,
) -> Result<EpistemicSummary, Box<dyn std::error::Error>> {
    let Outcome::Entry(proj) = engine.execute_as(
        principal,
        Request::Get(GetRequest {
            kb: Some(kb.into()),
            id: id.into(),
            ..GetRequest::default()
        }),
    )?
    else {
        return Err(format!("expected Get outcome for {kb}:{id}").into());
    };
    Ok(proj.epistemic)
}

fn patch_status(
    engine: &Engine,
    principal: &Principal,
    kb: &str,
    id: &str,
    status: &str,
) -> TestResult {
    engine.execute_as(
        principal,
        Request::Patch(PatchRequest {
            kb: Some(kb.into()),
            id: id.into(),
            expect_hash: None,
            reason: None,
            ops: vec![PatchOp::Set {
                field: "status".into(),
                value: json!(status),
            }],
            ..Default::default()
        }),
    )?;
    Ok(())
}

fn verif_request(
    kb: &str,
    id: &str,
    source_ref: Option<&str>,
    source_tier: Option<&str>,
    note: &str,
) -> Request {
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
        note: note.into(),
    })
}

fn seed_scoped_epistemic_library(root: &Path) -> Result<Engine, Box<dyn std::error::Error>> {
    let pub_dir = root.join("pub_kb");
    let sec_dir = root.join("sec_kb");
    let boot = Engine::new(root).with_cache_dir(root.join("cache"));
    for (dir, name) in [(&pub_dir, "pub_kb"), (&sec_dir, "sec_kb")] {
        boot.execute(Request::Init(InitRequest {
            dir: dir.clone(),
            name: Some(name.into()),
            template: InitTemplate::Notes,
        }))?;
    }
    let claim_schema = |name: &str| {
        format!(
            concat!(
                "version: 2\nname: {name}\n",
                "relations:\n",
                "  supports: {{ inverse: supported_by, epistemic_role: supports }}\n",
                "  contradicts: {{ inverse: contradicted_by, epistemic_role: contradicts }}\n",
                "  depends_on: {{ inverse: depended_on_by, epistemic_role: depends_on }}\n",
                "types:\n  claim:\n    fields:\n",
                "      status: {{ type: text }}\n",
                "      supports: {{ type: ref_list }}\n",
                "      contradicts: {{ type: ref_list }}\n",
                "      depends_on: {{ type: ref_list }}\n",
            ),
            name = name
        )
    };
    std::fs::write(pub_dir.join("kb.yaml"), claim_schema("pub_kb"))?;
    std::fs::write(sec_dir.join("kb.yaml"), claim_schema("sec_kb"))?;
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"ep-scope\"\n\n[kbs.pub_kb]\npath = \"pub_kb\"\n\n[kbs.sec_kb]\npath = \"sec_kb\"\n",
    )?;

    let auth: Arc<dyn Authorizer> = Arc::new(ScopedEpistemicAuthorizer);
    let engine = Engine::new(root)
        .with_cache_dir(root.join("cache"))
        .with_authorizer(auth);
    let admin = Principal::local("admin");

    create_claim(&engine, &admin, "pub_kb", "claim-1", BTreeMap::new())?;
    create_claim(
        &engine,
        &admin,
        "pub_kb",
        "claim-2",
        BTreeMap::from([("depends_on".into(), json!(["sec_kb:refuted-secret"]))]),
    )?;
    create_claim(
        &engine,
        &admin,
        "pub_kb",
        "claim-3",
        BTreeMap::from([("depends_on".into(), json!(["sec_kb:bridge-secret"]))]),
    )?;
    create_claim(
        &engine,
        &admin,
        "pub_kb",
        "bad-pub",
        BTreeMap::from([("status".into(), json!("refuted"))]),
    )?;
    create_claim(
        &engine,
        &admin,
        "sec_kb",
        "sup-secret",
        BTreeMap::from([("supports".into(), json!(["pub_kb:claim-1"]))]),
    )?;
    create_claim(
        &engine,
        &admin,
        "sec_kb",
        "contra-secret",
        BTreeMap::from([("contradicts".into(), json!(["pub_kb:claim-1"]))]),
    )?;
    create_claim(
        &engine,
        &admin,
        "sec_kb",
        "refuted-secret",
        BTreeMap::from([("status".into(), json!("refuted"))]),
    )?;
    create_claim(
        &engine,
        &admin,
        "sec_kb",
        "bridge-secret",
        BTreeMap::from([("depends_on".into(), json!(["pub_kb:bad-pub"]))]),
    )?;
    Ok(engine)
}

fn assert_get_redaction(engine: &Engine, reader: &Principal, admin: &Principal) -> TestResult {
    let c1_pub = get_epistemic(engine, reader, "pub_kb", "claim-1")?;
    assert_eq!(c1_pub.state, EpistemicState::Unverified);
    assert!(c1_pub.supported_by.is_empty());
    assert!(c1_pub.contradicted_by.is_empty());

    let c1_admin = get_epistemic(engine, admin, "pub_kb", "claim-1")?;
    assert_eq!(c1_admin.state, EpistemicState::Contested);
    assert_eq!(c1_admin.supported_by, vec!["sec_kb:sup-secret"]);
    assert_eq!(c1_admin.contradicted_by, vec!["sec_kb:contra-secret"]);

    for cid in ["claim-2", "claim-3"] {
        let ep = get_epistemic(engine, reader, "pub_kb", cid)?;
        assert_eq!(ep.state, EpistemicState::Compromised);
        assert_eq!(ep.compromised_premises.len(), 1);
        let dep = &ep.compromised_premises[0];
        assert_eq!(dep.kb, REDACTED);
        assert_eq!(dep.id, REDACTED);
        assert!(!dep.reason.contains("sec_kb"));
        assert!(!dep.reason.contains("refuted-secret"));
        assert!(!dep.reason.contains("bridge-secret"));
    }
    Ok(())
}

fn assert_query_redaction(engine: &Engine, reader: &Principal, admin: &Principal) -> TestResult {
    let Outcome::Query(q_contested) = engine.execute_as(
        reader,
        Request::Query(QueryRequest {
            epistemic_filter: Some(EpistemicState::Contested),
            ..QueryRequest::default()
        }),
    )?
    else {
        return Err("expected Query".into());
    };
    assert_eq!(q_contested.total, 0);

    let Outcome::Query(q_comp) = engine.execute_as(
        reader,
        Request::Query(QueryRequest {
            epistemic_filter: Some(EpistemicState::Compromised),
            ..QueryRequest::default()
        }),
    )?
    else {
        return Err("expected Query".into());
    };
    let comp_ids: Vec<&str> = q_comp.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(comp_ids, vec!["claim-2", "claim-3"]);

    let Outcome::Query(q_admin) = engine.execute_as(
        admin,
        Request::Query(QueryRequest {
            kbs: vec!["pub_kb".into()],
            epistemic_filter: Some(EpistemicState::Contested),
            ..QueryRequest::default()
        }),
    )?
    else {
        return Err("expected Query for admin".into());
    };
    assert_eq!(q_admin.total, 1);
    assert_eq!(q_admin.hits[0].id, "claim-1");
    Ok(())
}

fn assert_orient_and_meta_redaction(engine: &Engine, reader: &Principal) -> TestResult {
    let Outcome::Orient(ori_lib) =
        engine.execute_as(reader, Request::Orient(OrientRequest::default()))?
    else {
        return Err("expected Orient".into());
    };
    assert_eq!(ori_lib.kbs.len(), 1);
    assert_eq!(ori_lib.kbs[0].kb, "pub_kb");
    assert_eq!(ori_lib.epistemic_counts.get("contested").copied(), None);
    assert_eq!(ori_lib.epistemic_counts.get("compromised"), Some(&2));

    let Outcome::Orient(ori_c2) = engine.execute_as(
        reader,
        Request::Orient(OrientRequest {
            kb: Some("pub_kb".into()),
            id: Some("claim-2".into()),
            ..OrientRequest::default()
        }),
    )?
    else {
        return Err("expected Orient focal".into());
    };
    let focal = ori_c2.focal_entry.ok_or("missing focal_entry")?;
    assert_eq!(focal.epistemic.state, EpistemicState::Compromised);
    assert_eq!(focal.epistemic.compromised_premises[0].kb, REDACTED);
    assert_eq!(focal.epistemic.compromised_premises[0].id, REDACTED);

    let Outcome::Meta(m1) = engine.execute_as(
        reader,
        Request::MetaList(MetaListRequest {
            kb: Some("pub_kb".into()),
            id: "claim-1".into(),
            kind: None,
            stale_only: false,
        }),
    )?
    else {
        return Err("expected MetaList claim-1".into());
    };
    assert_eq!(m1.epistemic.state, EpistemicState::Unverified);
    assert!(m1.epistemic.supported_by.is_empty());
    assert!(m1.epistemic.contradicted_by.is_empty());

    let Outcome::Meta(m2) = engine.execute_as(
        reader,
        Request::MetaList(MetaListRequest {
            kb: Some("pub_kb".into()),
            id: "claim-2".into(),
            kind: None,
            stale_only: false,
        }),
    )?
    else {
        return Err("expected MetaList claim-2".into());
    };
    assert_eq!(m2.epistemic.state, EpistemicState::Compromised);
    assert_eq!(m2.epistemic.compromised_premises[0].kb, REDACTED);
    assert_eq!(m2.epistemic.compromised_premises[0].id, REDACTED);
    Ok(())
}

#[test]
fn read_scope_redacts_epistemic_surfaces_across_get_query_orient_and_meta_list() -> TestResult {
    let tmp = TempDir::new()?;
    let engine = seed_scoped_epistemic_library(tmp.path())?;
    let reader = Principal::token("public-reader");
    let admin = Principal::local("admin");

    assert_get_redaction(&engine, &reader, &admin)?;
    assert_query_redaction(&engine, &reader, &admin)?;
    assert_orient_and_meta_redaction(&engine, &reader)?;
    Ok(())
}

fn seed_policy_library(root: &Path) -> Result<Engine, Box<dyn std::error::Error>> {
    let strict_dir = root.join("strict");
    let relaxed_dir = root.join("relaxed");
    std::fs::create_dir_all(&strict_dir)?;
    std::fs::create_dir_all(&relaxed_dir)?;
    let base_types = concat!(
        "relations:\n",
        "  supports: { inverse: supported_by, epistemic_role: supports }\n",
        "  contradicts: { inverse: contradicted_by, epistemic_role: contradicts }\n",
        "  depends_on: { inverse: depended_on_by, epistemic_role: depends_on }\n",
        "types:\n  claim:\n    fields:\n",
        "      status: { type: text }\n",
        "      supports: { type: ref_list }\n",
        "      contradicts: { type: ref_list }\n",
    );
    std::fs::write(
        strict_dir.join("kb.yaml"),
        format!("version: 2\nname: strict\nepistemic:\n  require_primary_tier: true\n{base_types}"),
    )?;
    std::fs::write(
        relaxed_dir.join("kb.yaml"),
        format!("version: 2\nname: relaxed\n{base_types}"),
    )?;
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"policy-test\"\n\n[kbs.strict]\npath = \"strict\"\n\n[kbs.relaxed]\npath = \"relaxed\"\n",
    )?;
    Ok(Engine::new(root).with_cache_dir(root.join("cache")))
}

fn assert_edge_deactivation_and_empty_prov(engine: &Engine, local: &Principal) -> TestResult {
    // status: supported without backing verifications stays Unverified.
    let self_state = create_claim(
        engine,
        local,
        "relaxed",
        "c-self",
        BTreeMap::from([("status".into(), json!("supported"))]),
    )?;
    assert_eq!(self_state, EpistemicState::Unverified);

    // Empty-provenance positive verification (no source_ref / source_hash) is rejected at write time.
    let err_empty = engine
        .execute_as(
            local,
            verif_request("relaxed", "c-self", None, None, "empty provenance"),
        )
        .err()
        .ok_or("expected ValidationFailed for empty provenance verification")?;
    assert_eq!(err_empty.code, ErrorCode::ValidationFailed);
    assert_eq!(
        get_epistemic(engine, local, "relaxed", "c-self")?.state,
        EpistemicState::Unverified
    );

    // Refuting supporting and contradicting sources deactivates their outgoing edges.
    create_claim(engine, local, "relaxed", "t-sup", BTreeMap::new())?;
    create_claim(engine, local, "relaxed", "t-con", BTreeMap::new())?;
    create_claim(
        engine,
        local,
        "relaxed",
        "s-sup",
        BTreeMap::from([("supports".into(), json!(["t-sup"]))]),
    )?;
    create_claim(
        engine,
        local,
        "relaxed",
        "s-con",
        BTreeMap::from([("contradicts".into(), json!(["t-con"]))]),
    )?;

    assert_eq!(
        get_epistemic(engine, local, "relaxed", "t-sup")?.state,
        EpistemicState::Supported
    );
    assert_eq!(
        get_epistemic(engine, local, "relaxed", "t-con")?.state,
        EpistemicState::Contested
    );

    patch_status(engine, local, "relaxed", "s-sup", "refuted")?;
    patch_status(engine, local, "relaxed", "s-con", "retracted")?;

    let sup_after = get_epistemic(engine, local, "relaxed", "t-sup")?;
    assert_eq!(sup_after.state, EpistemicState::Unverified);
    assert!(sup_after.supported_by.is_empty());

    let con_after = get_epistemic(engine, local, "relaxed", "t-con")?;
    assert_eq!(con_after.state, EpistemicState::Unverified);
    assert!(con_after.contradicted_by.is_empty());
    Ok(())
}

#[test]
fn epistemic_policy_enforces_non_self_promotion_refuted_edge_deactivation_and_require_primary_tier(
) -> TestResult {
    let tmp = TempDir::new()?;
    let engine = seed_policy_library(tmp.path())?;
    let local = Principal::local("tester");

    assert_edge_deactivation_and_empty_prov(&engine, &local)?;
    create_claim(&engine, &local, "strict", "c-strict", BTreeMap::new())?;

    // Missing source_tier rejected under epistemic.require_primary_tier: true.
    let err_missing = engine
        .execute_as(
            &local,
            verif_request(
                "strict",
                "c-strict",
                Some("https://sec.gov/filing/1"),
                None,
                "missing tier",
            ),
        )
        .err()
        .ok_or("expected missing source_tier rejection")?;
    assert_eq!(err_missing.code, ErrorCode::ValidationFailed);

    // Bare kb:, same-KB, and cross-KB self-citations rejected under ADR-0008.
    for self_ref in ["kb:c-self", "strict:c-strict", "relaxed:c-self"] {
        let err_self = engine
            .execute_as(
                &local,
                verif_request(
                    "strict",
                    "c-strict",
                    Some(self_ref),
                    Some("1A"),
                    "self-cite",
                ),
            )
            .err()
            .ok_or_else(|| format!("expected self-citation rejection for {self_ref}"))?;
        assert_eq!(err_self.code, ErrorCode::ValidationFailed);
    }

    // Tier 3 commentary rejected for positive verification.
    let err_t3 = engine
        .execute_as(
            &local,
            verif_request(
                "strict",
                "c-strict",
                Some("https://blog.example/post"),
                Some("3"),
                "tier 3",
            ),
        )
        .err()
        .ok_or("expected tier 3 rejection")?;
    assert_eq!(err_t3.code, ErrorCode::ValidationFailed);

    // Valid Tier 1A primary source promotes cleanly to Verified.
    let Outcome::Meta(promoted) = engine.execute_as(
        &local,
        verif_request(
            "strict",
            "c-strict",
            Some("https://sec.gov/filing/1"),
            Some("1A"),
            "primary filing",
        ),
    )?
    else {
        return Err("expected Meta".into());
    };
    assert_eq!(promoted.epistemic.state, EpistemicState::Verified);
    assert_eq!(promoted.epistemic.verified_anchors, 1);
    Ok(())
}
