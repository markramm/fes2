//! A lookup that misses because a file could not be read says which file and why.

#![allow(clippy::expect_used)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, DeleteRequest, ErrorCode, FesError, MoveRequest, PatchOp, PatchRequest, Principal,
    Request,
};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const DUPLICATE_KEY: &[u8] = b"---\nid: river\ntitle: A\ntitle: B\ntype: note\n---\n\nBody.\n";
const MERGE_KEY: &[u8] = b"---\nid: river\ntitle: A\ntype: note\n<<: {a: 1}\n---\n\nBody.\n";
const ANCHOR: &[u8] = b"---\nid: river\ntitle: A\ntype: note\nrefs: &r [a]\n---\n\nBody.\n";
const SYNTAX: &[u8] = b"---\nid: river\ntitle: \"A\ntype: note\n---\n\nBody.\n";
const NOT_UTF8: &[u8] = b"---\nid: river\ntitle: A\ntype: note\n---\n\nBody \xff.\n";
const NO_ID: &[u8] = b"---\ntitle: A\ntitle: B\ntype: note\n---\n\nBody.\n";
const GOOD: &[u8] = b"---\nid: lake\ntitle: Lake\ntype: note\n---\n\nBody.\n";

fn setup(files: &[(&str, &[u8])]) -> TestResult<(TempDir, PathBuf, Engine)> {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("water");
    std::fs::create_dir_all(&kb)?;
    std::fs::write(kb.join("kb.yaml"), "version: 2\nname: water\ntypes: {}\n")?;
    for (rel, bytes) in files {
        std::fs::write(kb.join(rel), bytes)?;
    }
    let engine = Engine::new(&kb).with_cache_dir(tmp.path().join("cache"));
    Ok((tmp, kb, engine))
}

fn get(id: &str) -> Request {
    let req = serde_json::from_value(json!({"id": id})).expect("a valid request");
    Request::Get(req)
}

fn every_command_on(id: &str) -> [Request; 4] {
    [
        get(id),
        Request::Patch(PatchRequest {
            id: id.into(),
            ops: vec![PatchOp::Set {
                field: "title".into(),
                value: json!("New"),
            }],
            ..PatchRequest::default()
        }),
        Request::Move(MoveRequest {
            id: id.into(),
            new_rel_path: "moved.md".into(),
            ..MoveRequest::default()
        }),
        Request::Delete(DeleteRequest {
            id: id.into(),
            force: true,
            ..DeleteRequest::default()
        }),
    ]
}

fn refusal(engine: &Engine, req: Request) -> FesError {
    engine.execute(req).expect_err("expected a refusal")
}

#[test]
fn every_command_names_the_unreadable_file_and_the_reason() -> TestResult {
    let cases: [(&[u8], ErrorCode, &str); 5] = [
        (
            DUPLICATE_KEY,
            ErrorCode::UnsafeYamlConstruct,
            "duplicate frontmatter key 'title'",
        ),
        (MERGE_KEY, ErrorCode::UnsafeYamlConstruct, "merge keys"),
        (ANCHOR, ErrorCode::UnsafeYamlConstruct, "anchors/aliases"),
        (SYNTAX, ErrorCode::NotFound, "line"),
        (NOT_UTF8, ErrorCode::NotFound, "not valid UTF-8"),
    ];
    for (bytes, code, reason) in cases {
        let (_tmp, kb, engine) = setup(&[("old-name.md", bytes)])?;
        for id in ["river", "water:river", "./old-name.md", "water:old-name.md"] {
            for req in every_command_on(id) {
                let err = refusal(&engine, req);
                assert_eq!(err.code, code, "{id}: {}", err.message);
                assert!(err.message.contains("'old-name.md'"), "{}", err.message);
                assert!(err.message.contains(reason), "{}", err.message);
                assert_eq!(err.candidate_paths(), ["old-name.md"]);
            }
        }
        assert_eq!(std::fs::read(kb.join("old-name.md"))?, bytes);
        assert!(!kb.join("moved.md").exists());
    }
    Ok(())
}

#[test]
fn a_file_without_a_readable_id_is_matched_by_its_path() -> TestResult {
    let (_tmp, _kb, engine) = setup(&[("river.md", NO_ID)])?;
    let err = refusal(&engine, get("river"));
    assert_eq!(err.code, ErrorCode::UnsafeYamlConstruct);
    assert_eq!(err.candidate_paths(), ["river.md"]);
    Ok(())
}

#[test]
fn a_file_whose_id_is_not_valid_is_named_with_that_reason() -> TestResult {
    let bad_id = b"---\nid: \"a/../b\"\ntitle: A\ntype: note\n---\n\nBody.\n";
    let (_tmp, _kb, engine) = setup(&[("river.md", bad_id)])?;
    let err = refusal(&engine, get("river.md"));
    assert_eq!(err.code, ErrorCode::NotFound);
    assert!(err.message.contains("'river.md'"), "{}", err.message);
    assert!(err.message.contains("a/../b"), "{}", err.message);
    Ok(())
}

#[test]
fn an_id_no_unreadable_file_holds_is_plainly_not_found() -> TestResult {
    let (_tmp, _kb, engine) = setup(&[("old-name.md", DUPLICATE_KEY), ("lake.md", GOOD)])?;
    // `old-name` is not an id: the file at that path states another one.
    for id in ["pond", "old-name", "pond.md"] {
        for req in every_command_on(id) {
            let err = refusal(&engine, req);
            assert_eq!(err.code, ErrorCode::NotFound);
            assert!(!err.message.contains("old-name.md"), "{}", err.message);
            assert!(err.candidate_paths().is_empty());
        }
    }
    assert!(engine.execute(get("lake")).is_ok());
    Ok(())
}

struct HideSecret;

impl Authorizer for HideSecret {
    fn permits(&self, _principal: &Principal, kb: &str, _cap: Capability) -> bool {
        kb != "secret"
    }
}

#[test]
fn a_file_the_caller_may_not_read_is_never_named() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path().join("lib");
    for kb in ["open", "secret"] {
        std::fs::create_dir_all(root.join(kb))?;
        std::fs::write(
            root.join(kb).join("kb.yaml"),
            format!("version: 2\nname: {kb}\ntypes: {{}}\n"),
        )?;
    }
    std::fs::write(root.join("secret/hidden.md"), DUPLICATE_KEY)?;
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"l\"\n[kbs]\nopen = \"open\"\nsecret = \"secret\"\n",
    )?;
    let engine = Engine::new(&root).with_cache_dir(tmp.path().join("cache"));

    let err = refusal(&engine, get("river"));
    assert_eq!(err.code, ErrorCode::UnsafeYamlConstruct);
    assert!(err.message.contains("KB 'secret'"), "{}", err.message);

    let engine = engine.with_authorizer(Arc::new(HideSecret));
    for id in ["river", "secret:river", "hidden.md"] {
        let err = refusal(&engine, get(id));
        assert!(err.candidate_paths().is_empty(), "{err:?}");
        assert!(!format!("{err:?}").contains("duplicate"), "{err:?}");
    }
    assert!(!refusal(&engine, get("river")).message.contains("hidden"));
    assert_eq!(refusal(&engine, get("river")).code, ErrorCode::NotFound);
    Ok(())
}
