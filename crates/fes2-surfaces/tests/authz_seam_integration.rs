use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, DeleteRequest, ErrorCode, GetRequest, InitRequest, InitTemplate,
    LintRequest, MetaAppendRequest, MetaKind, NeighborsRequest, OrientRequest, Outcome, Principal,
    QueryRequest, Request, RetentionPolicy, SchemaRequest, StorageKind,
};
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
use serde_json::json;
#[cfg(unix)]
use serde_json::Value;
use std::collections::BTreeMap;
#[cfg(unix)]
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;

struct ScopedTestAuthorizer;

impl Authorizer for ScopedTestAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "reader-agent" => {
                kb == "public" && matches!(cap, Capability::Read | Capability::MetaAppend)
            }
            _ => false,
        }
    }
}

fn seed_two_kb_library(root: &Path) -> Result<Engine, String> {
    let pub_dir = root.join("public");
    let sec_dir = root.join("secret");
    let bootstrap = Engine::new(root).with_cache_dir(root.join("cache"));
    for (dir, name) in [(&pub_dir, "public"), (&sec_dir, "secret")] {
        bootstrap
            .execute(Request::Init(InitRequest {
                dir: dir.clone(),
                name: Some(name.to_owned()),
                template: InitTemplate::Notes,
            }))
            .map_err(|e| e.to_string())?;
    }
    let notes_schema = "version: 2\nname: notes\nrelations:\n  depends_on: { inverse: depended_on_by }\ntypes:\n  note:\n    fields:\n      depends_on: { type: ref_list, target_types: [note, \"secret:note\", \"public:note\"], inverse: depended_on_by }\n";
    std::fs::write(pub_dir.join("kb.yaml"), notes_schema).map_err(|e| e.to_string())?;
    std::fs::write(sec_dir.join("kb.yaml"), notes_schema).map_err(|e| e.to_string())?;

    let lib_toml = r#"library = "authz-test"

[kbs.public]
path = "public"
storage = "markdown_dir"
retention_ttl_days = 7

[kbs.secret]
path = "secret"
"#;
    std::fs::write(root.join(".fes2-library.toml"), lib_toml).map_err(|e| e.to_string())?;

    let auth: Arc<dyn Authorizer> = Arc::new(ScopedTestAuthorizer);
    let engine = Engine::new(root)
        .with_cache_dir(root.join("cache"))
        .with_authorizer(auth);
    let admin = Principal::local("admin");

    engine
        .execute_as(
            &admin,
            Request::Create(CreateRequest {
                kb: Some("secret".into()),
                entry_type: "note".into(),
                id: Some("s-1".into()),
                title: "Classified Target".into(),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::new(),
                body: "Top secret details.".into(),
                dry_run: false,
            }),
        )
        .map_err(|e| e.to_string())?;
    engine
        .execute_as(
            &admin,
            Request::Create(CreateRequest {
                kb: Some("public".into()),
                entry_type: "note".into(),
                id: Some("p-1".into()),
                title: "Public Overview".into(),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::from([("depends_on".into(), json!(["secret:s-1"]))]),
                body: "Public text referencing [[secret:s-1]].".into(),
                dry_run: false,
            }),
        )
        .map_err(|e| e.to_string())?;
    Ok(engine)
}

#[test]
fn scoped_authorizer_enforces_read_scope_and_verb_capabilities() {
    let tmp = TempDir::new().unwrap();
    let engine = seed_two_kb_library(tmp.path()).unwrap();
    let reader = Principal::token("reader-agent");

    let Outcome::Health(health) = engine.execute_as(&reader, Request::Health).unwrap() else {
        panic!("expected Health");
    };
    assert_eq!(health.kbs, vec!["public"]);
    assert_eq!(health.total_entries, 1);

    let Outcome::Schema(schema) = engine
        .execute_as(
            &reader,
            Request::Schema(SchemaRequest {
                kb: None,
                entry_type: None,
            }),
        )
        .unwrap()
    else {
        panic!("expected Schema");
    };
    assert_eq!(schema.kbs.len(), 1);
    assert_eq!(schema.kbs[0].storage, StorageKind::MarkdownDir);
    assert_eq!(schema.kbs[0].retention, RetentionPolicy::TtlDays(7));

    let Outcome::Query(q) = engine
        .execute_as(
            &reader,
            Request::Query(QueryRequest {
                text: Some("secret".into()),
                limit: 10,
                ..QueryRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(q.total, 1);
    assert_eq!(q.hits[0].entry_ref, "public:p-1");
    assert!(q.not_searched.is_empty());

    let Outcome::Neighbors(n) = engine
        .execute_as(
            &reader,
            Request::Neighbors(NeighborsRequest {
                id: "public:p-1".into(),
                ..NeighborsRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Neighbors");
    };
    assert!(n.edges.is_empty());

    let Outcome::Orient(o) = engine
        .execute_as(
            &reader,
            Request::Orient(OrientRequest {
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
            }),
        )
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert_eq!(o.kbs.len(), 1);
    assert_eq!(o.kbs[0].kb, "public");

    let err_get = engine
        .execute_as(
            &reader,
            Request::Get(GetRequest {
                id: "secret:s-1".into(),
                ..GetRequest::default()
            }),
        )
        .unwrap_err();
    assert_eq!(err_get.code, ErrorCode::PermissionDenied);

    let err_missing = engine
        .execute_as(
            &reader,
            Request::Get(GetRequest {
                kb: Some("nonexistent".into()),
                id: "p-1".into(),
                ..GetRequest::default()
            }),
        )
        .unwrap_err();
    assert_eq!(err_missing.code, ErrorCode::KbNotFound);
    assert_eq!(err_missing.candidate_kbs(), &["public".to_owned()]);
}

#[test]
fn scoped_authorizer_allows_meta_append_blocks_writes_and_filters_lint() {
    let tmp = TempDir::new().unwrap();
    let engine = seed_two_kb_library(tmp.path()).unwrap();
    let reader = Principal::token("reader-agent");

    let err_create = engine
        .execute_as(
            &reader,
            Request::Create(CreateRequest {
                kb: Some("public".into()),
                entry_type: "note".into(),
                id: Some("p-2".into()),
                title: "Denied".into(),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::new(),
                body: String::new(),
                dry_run: false,
            }),
        )
        .unwrap_err();
    assert_eq!(err_create.code, ErrorCode::PermissionDenied);

    let err_del = engine
        .execute_as(
            &reader,
            Request::Delete(DeleteRequest {
                kb: Some("public".into()),
                id: "p-1".into(),
                expect_hash: None,
                dry_run: true,
                purge_meta: false,
                force: true,
            }),
        )
        .unwrap_err();
    assert_eq!(err_del.code, ErrorCode::PermissionDenied);

    let Outcome::Meta(meta) = engine
        .execute_as(
            &reader,
            Request::MetaAppend(MetaAppendRequest {
                kb: Some("public".into()),
                id: "p-1".into(),
                author: String::new(),
                kind: MetaKind::WorkLog,
                target: "entry".into(),
                quote: None,
                source_ref: None,
                scope: None,
                verdict: None,
                resolved: false,
                supersedes: None,
                data: BTreeMap::new(),
                note: "Reviewed public note".into(),
            }),
        )
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(meta.records[0].record.author, "reader-agent");

    let Outcome::Lint(lint) = engine
        .execute_as(&reader, Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(lint.checked_entries, 1);
    assert_eq!(lint.error_count, 0);
}

#[cfg(unix)]
#[test]
fn sse_events_filter_by_subscriber_principal_and_sqlite_backend_is_gated() {
    let tmp = TempDir::new().unwrap();
    let _ = seed_two_kb_library(tmp.path()).unwrap();
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp.path().join("state/serve.token")),
        sync_interval_ms: 150,
        authorizer: Some(Arc::new(ScopedTestAuthorizer)),
    })
    .unwrap();
    let addr = daemon.http_addr();
    let reader_tok = daemon.issue_token("reader-agent").unwrap();
    let admin_tok = daemon.issue_token("admin").unwrap();

    let mut sse_stream = daemon.open_http_pair_stream().unwrap();
    sse_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let sub_req = format!("GET /api/v2/events HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {reader_tok}\r\nConnection: close\r\n\r\n");
    sse_stream.write_all(sub_req.as_bytes()).unwrap();
    let mut sse_reader = BufReader::new(sse_stream);
    let mut hdr_buf = String::new();
    while !hdr_buf.ends_with(": connected\n\n") {
        let mut l = String::new();
        sse_reader.read_line(&mut l).unwrap();
        hdr_buf.push_str(&l);
    }

    for (kb, id) in [("secret", "s-2"), ("public", "p-2")] {
        let mut rpc_stream = daemon.open_http_pair_stream().unwrap();
        let body = json!({"op":"create","params":{"kb":kb,"entry_type":"note","id":id,"title":id,"summary":null,"tags":[],"fields":{},"body":"x","dry_run":false}}).to_string();
        let raw = format!("POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {admin_tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
        rpc_stream.write_all(raw.as_bytes()).unwrap();
        let mut resp = String::new();
        rpc_stream.read_to_string(&mut resp).unwrap();
        assert!(resp.contains("\"ok\":true"));
    }

    let mut next_data = String::new();
    for _ in 0..20 {
        let mut l = String::new();
        sse_reader.read_line(&mut l).unwrap();
        if let Some(d) = l.strip_prefix("data: ") {
            next_data = d.trim().to_owned();
            break;
        }
    }
    let evt_val: Value = serde_json::from_str(&next_data).unwrap();
    assert_eq!(evt_val["kb"], "public");
    assert_eq!(evt_val["id"], "p-2");
    drop(sse_reader);
    daemon.shutdown();

    let bad_toml = "library = \"bad\"\n[kbs.public]\npath = \"public\"\nstorage = \"sqlite\"\n";
    std::fs::write(tmp.path().join(".fes2-library.toml"), bad_toml).unwrap();
    let err_storage = Engine::new(tmp.path())
        .execute(Request::Health)
        .unwrap_err();
    assert_eq!(err_storage.code, ErrorCode::InvalidArgument);
    assert!(err_storage.message.contains("planned for M2b"));
}
