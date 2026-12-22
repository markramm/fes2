use crate::common;

use common::isolated_command;
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, EpistemicState, ErrorCode, GetRequest, InitRequest, InitTemplate, LintRequest,
    MetaAppendRequest, MetaKind, OrientRequest, Outcome, PatchOp, PatchRequest, QueryRequest,
    Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use tempfile::TempDir;

#[test]
fn dogfoods_cleanly_on_real_fes2_kb() {
    let cache_tmp = TempDir::new().unwrap();
    let fes2_kb_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("kb");
    let engine = Engine::new(&fes2_kb_dir).with_cache_dir(cache_tmp.path());

    // 1. Lint passes with 0 errors and 0 warnings across all fes2-kb entries
    let Outcome::Lint(lint) = engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint outcome");
    };
    assert!(
        lint.checked_entries >= 26,
        "expected >= 26 entries in fes2-kb, got {}",
        lint.checked_entries
    );
    assert_eq!(lint.error_count, 0, "lint findings: {:?}", lint.findings);
    assert_eq!(lint.warning_count, 0);

    // 2. Role-profiled `orient dev m1-storage-patcher-and-core-cli` traverses 1-hop and 2-hop relations
    let Outcome::Orient(orient) = engine
        .execute(Request::Orient(OrientRequest {
            kb: None,
            profile: Some("dev".into()),
            id: Some("m1-storage-patcher-and-core-cli".into()),
            budget_words: None,
            claim_worker: None,
            claim_ttl_secs: None,
            claim_durable: false,
            cold_copy: false,
            strip_sections: Vec::new(),
            from_index: false,
        }))
        .unwrap()
    else {
        panic!("expected Orient outcome");
    };
    assert!(orient.focal_entry.is_some());
    assert!(orient.sections.contains_key("components"));
    assert!(orient.sections.contains_key("governing_adrs"));
    assert!(orient.sections.contains_key("standards"));
    assert!(orient.sections.contains_key("design"));

    // 3. Lexical + facet query works
    let Outcome::Query(q) = engine
        .execute(Request::Query(QueryRequest {
            text: Some("blake3".into()),
            group_by: Some("type".into()),
            limit: 10,
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query outcome");
    };
    assert!(q.total >= 2);
    assert!(q.facets.contains_key("type"));
}

#[test]
fn enforces_library_containment_on_untrusted_parent_escape() {
    let tmp = TempDir::new().unwrap();
    let outside_kb = tmp.path().join("outside-kb");
    let untrusted_clone = tmp.path().join("untrusted-clone");
    std::fs::create_dir_all(&outside_kb).unwrap();
    std::fs::create_dir_all(&untrusted_clone).unwrap();

    let init_engine = Engine::new(&outside_kb).with_cache_dir(tmp.path().join("cache"));
    init_engine
        .execute(Request::Init(InitRequest {
            dir: outside_kb.clone(),
            name: Some("outside".into()),
            template: InitTemplate::Empty,
        }))
        .unwrap();

    std::fs::write(
        untrusted_clone.join(".fes2-library.toml"),
        "library = \"evil\"\n[kbs]\noutside = \"../outside-kb\"\n",
    )
    .unwrap();

    let untrusted_engine = Engine::new(&untrusted_clone).with_cache_dir(tmp.path().join("cache"));
    let err = untrusted_engine.execute(Request::Health).unwrap_err();
    assert_eq!(err.code, ErrorCode::LibraryTrustViolation);
}

fn seed_incident_kb(
    kb_dir: &std::path::Path,
    cache_dir: PathBuf,
) -> Result<Engine, fes2_model::FesError> {
    let engine = Engine::new(kb_dir).with_cache_dir(cache_dir);
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir.to_path_buf(),
        name: Some("incident".into()),
        template: InitTemplate::Notes,
    }))?;
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "claim".into(),
        id: Some("claim-tls-cert".into()),
        title: "Ingress TLS cert expired at 03:14Z".into(),
        summary: None,
        tags: vec!["tls".into()],
        fields: BTreeMap::new(),
        body: "Envoy logs show certificate expired at 03:14:09Z on edge-east.".into(),
        dry_run: false,
    }))?;
    let mut syn_fields = BTreeMap::new();
    syn_fields.insert("depends_on".into(), json!(["claim-tls-cert"]));
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "synthesis".into(),
        id: Some("syn-postmortem".into()),
        title: "Outage caused by expired edge TLS cert".into(),
        summary: None,
        tags: vec!["postmortem".into()],
        fields: syn_fields,
        body: "Root cause rests on [[claim-tls-cert]].".into(),
        dry_run: false,
    }))?;
    Ok(engine)
}

#[test]
fn cas_conflict_refuses_stale_patch_with_retryable_flag() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("incident-kb");
    let engine = seed_incident_kb(&kb_dir, tmp.path().join("cache")).unwrap();

    let cas_err = engine
        .execute(Request::Patch(PatchRequest {
            kb: None,
            id: "claim-tls-cert".into(),
            expect_hash: Some("blake3:00000000".into()),
            reason: None,
            ops: vec![PatchOp::Set {
                field: "status".into(),
                value: json!("verified"),
            }],
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(cas_err.code, ErrorCode::Conflict);
    assert!(cas_err.retryable);
}

#[test]
fn truth_functional_workflow_propagates_refuted_premise_to_synthesis() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("incident-kb");
    let engine = seed_incident_kb(&kb_dir, tmp.path().join("cache")).unwrap();

    engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "claim-tls-cert".into(),
            author: "sre-agent".into(),
            kind: MetaKind::Verification,
            target: "quote".into(),
            quote: Some("certificate expired at 03:14:09Z on edge-east".into()),
            source_ref: Some("envoy-access.log#L8821".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Verified timestamp against raw Envoy log.".into(),
        }))
        .unwrap();

    let Outcome::Entry(entry_before) = engine
        .execute(Request::Get(GetRequest {
            id: "claim-tls-cert".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(entry_before.epistemic.state, EpistemicState::Verified);

    engine
        .execute(Request::Patch(PatchRequest {
            kb: None,
            id: "claim-tls-cert".into(),
            expect_hash: Some(entry_before.content_hash),
            reason: None,
            ops: vec![PatchOp::Set {
                field: "status".into(),
                value: json!("refuted"),
            }],
            ..Default::default()
        }))
        .unwrap();

    let Outcome::Entry(syn_after) = engine
        .execute(Request::Get(GetRequest {
            id: "syn-postmortem".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(syn_after.epistemic.state, EpistemicState::Compromised);
    assert_eq!(
        syn_after.epistemic.compromised_premises[0].id,
        "claim-tls-cert"
    );
    assert_eq!(
        syn_after.epistemic.compromised_premises[0].state,
        EpistemicState::Refuted
    );
}

#[test]
fn orient_exposes_schema_and_single_scalar_coerces_on_ref_list() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("research-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    let Outcome::Init(init_out) = engine
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("lab".into()),
            template: InitTemplate::Research,
        }))
        .unwrap()
    else {
        panic!("expected Init");
    };
    assert!(init_out.types.contains(&"hypothesis".to_owned()));

    let Outcome::Orient(kb_orient) = engine
        .execute(Request::Orient(OrientRequest {
            kb: None,
            profile: None,
            id: None,
            budget_words: None,
            claim_worker: None,
            claim_ttl_secs: None,
            claim_durable: false,
            cold_copy: false,
            strip_sections: Vec::new(),
            from_index: false,
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(kb_orient.kbs[0].types.contains_key("hypothesis"));
    assert!(kb_orient.kbs[0].relations.contains_key("contradicts"));

    engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "hypothesis".into(),
            id: Some("hyp-pool".into()),
            title: "Socket pool hit 500 ceiling".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Pool peaked at 500 sockets. ^pool-stat".into(),
            dry_run: false,
        }))
        .unwrap();

    let mut syn_fields = BTreeMap::new();
    syn_fields.insert("depends_on".into(), json!("hyp-pool"));
    engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "synthesis".into(),
            id: Some("syn-plan".into()),
            title: "Remediation plan".into(),
            summary: None,
            tags: Vec::new(),
            fields: syn_fields,
            body: "See [[hyp-pool]].".into(),
            dry_run: false,
        }))
        .unwrap();

    let Outcome::Meta(sweep_cov) = engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "lab:hyp-pool".into(),
            author: "agent".into(),
            kind: MetaKind::Sweep,
            target: "entry".into(),
            quote: None,
            source_ref: None,
            scope: Some("prometheus".into()),
            verdict: Some("negative".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Checked metric".into(),
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(sweep_cov.epistemic.state, EpistemicState::Unverified);
}

#[test]
fn query_hit_handle_and_hash_compose_into_dry_run_cas_patch() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("research-kb");
    let engine = seed_incident_kb(&kb_dir, tmp.path().join("cache")).unwrap();

    engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "incident:claim-tls-cert".into(),
            author: "agent".into(),
            kind: MetaKind::Verification,
            target: "quote".into(),
            quote: Some("certificate expired at 03:14:09Z on edge-east".into()),
            source_ref: Some("envoy.log".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Anchored".into(),
        }))
        .unwrap();

    let Outcome::Query(q) = engine
        .execute(Request::Query(QueryRequest {
            text: Some("Ingress".into()),
            limit: 5,
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query");
    };
    let hit = &q.hits[0];
    assert_eq!(hit.entry_ref, "incident:claim-tls-cert");

    let Outcome::Write(dry_patch) = engine
        .execute(Request::Patch(PatchRequest {
            kb: None,
            id: hit.entry_ref.clone(),
            expect_hash: Some(hit.content_hash.clone()),
            reason: None,
            ops: vec![PatchOp::Set {
                field: "status".into(),
                value: json!("refuted"),
            }],
            dry_run: true,
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Write");
    };
    assert_eq!(dry_patch.epistemic_state, EpistemicState::Refuted);
}

#[test]
fn session_sync_indexes_out_of_band_files_and_batch_emits_distinct_meta_ids() {
    use std::io::Write;
    use std::process::Stdio;

    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("batch-kb");
    let cache_dir = tmp.path().join("cache");
    let engine = seed_incident_kb(&kb_dir, cache_dir.clone()).unwrap();

    // Open session first, then add an out-of-band file while session is open
    let mut sess = engine.open_session().unwrap();
    std::fs::create_dir_all(kb_dir.join("notes")).unwrap();
    std::fs::write(
        kb_dir.join("notes/oob-note.md"),
        "---\nid: oob-note\ntitle: Out Of Band Note\ntype: note\n---\n\nAdded during open session.\n",
    )
    .unwrap();
    let Outcome::Sync(sync_out) = sess
        .execute(Request::Sync {
            kb: None,
            embed: false,
        })
        .unwrap()
    else {
        panic!("expected Sync");
    };
    assert_eq!(sync_out.files_indexed, 1);

    // Also verify two back-to-back meta verify commands inside `fes batch` emit distinct IDs
    let batch_input = concat!(
        "[\"meta\", \"verify\", \"oob-note\", \"--target\", \"entry\", \"--source\", \"s1\", \"--note\", \"v1\"]\n",
        "[\"meta\", \"verify\", \"oob-note\", \"--target\", \"entry\", \"--source\", \"s2\", \"--note\", \"v2\"]\n",
    );

    let mut child = isolated_command(env!("CARGO_BIN_EXE_fes"))
        .args(["-C", kb_dir.to_str().unwrap(), "batch"])
        .env("FES2_CACHE_DIR", &cache_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(batch_input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());

    let lines: Vec<serde_json::Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    let recs = lines[1]["result"]["records"].as_array().unwrap();
    assert_eq!(recs.len(), 2);
    assert_ne!(recs[0]["record"]["id"], recs[1]["record"]["id"]);
}

#[test]
fn query_jsonl_zero_hits_emits_empty_stdout() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("jsonl-kb");
    let cache_dir = tmp.path().join("cache");
    let _engine = seed_incident_kb(&kb_dir, cache_dir.clone()).unwrap();

    let out = isolated_command(env!("CARGO_BIN_EXE_fes"))
        .args([
            "-C",
            kb_dir.to_str().unwrap(),
            "query",
            "definitelynonexistenttokenxyz",
            "--jsonl",
        ])
        .env("FES2_CACHE_DIR", &cache_dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "");
}

#[test]
fn legacy_uppercase_id_read_patch_verify_and_lint_succeed() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("legacy-kb");
    let cache_dir = tmp.path().join("cache");
    let engine = seed_incident_kb(&kb_dir, cache_dir).unwrap();

    std::fs::create_dir_all(kb_dir.join("notes")).unwrap();
    std::fs::write(
        kb_dir.join("notes/Legacy-Note-1.md"),
        "---\nid: Legacy-Note-1\ntitle: Legacy Uppercase Entry\ntype: note\ntags:\n- legacy\n---\n\nLegacy note body.\n",
    )
    .unwrap();

    let Outcome::Entry(got) = engine
        .execute(Request::Get(GetRequest {
            id: "Legacy-Note-1".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(got.id, "Legacy-Note-1");

    let Outcome::Write(patched) = engine
        .execute(Request::Patch(PatchRequest {
            kb: None,
            id: "Legacy-Note-1".into(),
            expect_hash: Some(got.content_hash),
            reason: None,
            ops: vec![PatchOp::Append {
                field: "tags".into(),
                value: json!("audited"),
            }],
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Write");
    };
    assert!(patched.changed);

    let Outcome::Meta(meta1) = engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "Legacy-Note-1".into(),
            author: "tester".into(),
            kind: MetaKind::Verification,
            target: "entry".into(),
            quote: None,
            source_ref: Some("archive".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Checked legacy ID".into(),
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(meta1.epistemic.state, EpistemicState::Verified);

    let Outcome::Lint(lint) = engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(lint.error_count, 0, "findings: {:?}", lint.findings);
}
