#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use common::TestCache;
use serde_json::Value;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

const FES_BIN: &str = env!("CARGO_BIN_EXE_fes");

fn run_fes(
    cache: &TestCache,
    cwd: &Path,
    args: &[&str],
    env: &[(&str, &str)],
) -> (i32, String, String) {
    let mut cmd = cache.fes_command(FES_BIN, cwd);
    cmd.args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn fes");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn seed_two_kb_workspace() -> (TempDir, TestCache) {
    let tmp = TempDir::new().expect("tempdir");
    let cache = TestCache::new();
    let root = tmp.path();

    let (code, _, err) = run_fes(
        &cache,
        root,
        &["init", "alpha", "--template", "software", "--name", "alpha"],
        &[],
    );
    assert_eq!(code, 0, "init alpha failed: {err}");
    let (code, _, err) = run_fes(
        &cache,
        root,
        &["init", "beta", "--template", "software", "--name", "beta"],
        &[],
    );
    assert_eq!(code, 0, "init beta failed: {err}");

    let manifest = "\
library = \"two-kb-test\"

[kbs.alpha]
path = \"alpha\"

[kbs.beta]
path = \"beta\"
";
    fs::write(root.join(".fes2-library.toml"), manifest).expect("write manifest");

    let ready_body = "# Ready Task\n\nImplement the fast path cleanly.\n\n## Acceptance Criteria\n\n- Works in one call.\n";
    let (code, _, err) = run_fes(
        &cache,
        root,
        &[
            "create",
            "-k",
            "alpha",
            "-t",
            "backlog_item",
            "--id",
            "t-ready-1",
            "--title",
            "Ship compact agent format",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
            "-f",
            "priority=high",
            "-b",
            ready_body,
        ],
        &[],
    );
    assert_eq!(code, 0, "create ready item failed: {err}");

    let ask_body = "# Blocked Ask\n\nNeed maintainer call on API.\n\n## Acceptance Criteria\n\n- Decision recorded.\n";
    let (code, _, err) = run_fes(
        &cache,
        root,
        &[
            "create",
            "-k",
            "beta",
            "-t",
            "backlog_item",
            "--id",
            "t-ask-1",
            "--title",
            "Decide compact footer keys",
            "-f",
            "kind=feature",
            "-f",
            "status=proposed",
            "-f",
            "priority=high",
            "-f",
            r#"ask={"for":"maintainer","kind":"decision","question":"Keep fm_hash?"}"#,
            "-b",
            ask_body,
        ],
        &[],
    );
    assert_eq!(code, 0, "create ask item failed: {err}");

    (tmp, cache)
}

#[test]
fn agent_format_cuts_orient_and_query_size_while_preserving_cas_hashes() {
    let (tmp, cache) = seed_two_kb_workspace();
    let root = tmp.path();

    let (c1, orient_json, e1) = run_fes(&cache, root, &["orient", "--json"], &[]);
    assert_eq!(c1, 0, "{e1}");
    let (c2, orient_agent, e2) = run_fes(&cache, root, &["orient", "--format", "agent"], &[]);
    assert_eq!(c2, 0, "{e2}");
    assert!(
        orient_json.len() >= orient_agent.len() * 2,
        "expected orient --format agent ({}B) to be >=2x smaller than --json ({}B)",
        orient_agent.len(),
        orient_json.len()
    );

    let (c3, query_json, e3) = run_fes(
        &cache,
        root,
        &["query", "-t", "backlog_item", "--json"],
        &[],
    );
    assert_eq!(c3, 0, "{e3}");
    let (c4, query_agent, e4) = run_fes(
        &cache,
        root,
        &["query", "-t", "backlog_item"],
        &[("FES2_FORMAT", "agent")],
    );
    assert_eq!(c4, 0, "{e4}");
    assert!(
        query_agent.contains("verdict="),
        "missing verdict: {query_agent}"
    );
    assert!(
        query_agent.contains("alpha:t-ready-1"),
        "missing ref: {query_agent}"
    );
    assert!(
        query_json.len() * 10 >= query_agent.len() * 25,
        "expected query --format agent ({}B) to be >=2.5x smaller than --json ({}B)",
        query_agent.len(),
        query_json.len()
    );

    let (c5, get_agent, e5) = run_fes(
        &cache,
        root,
        &["get", "alpha:t-ready-1", "--format", "agent"],
        &[],
    );
    assert_eq!(c5, 0, "{e5}");
    assert!(get_agent.contains("ref=alpha:t-ready-1"), "{get_agent}");
    assert!(get_agent.contains("hash=blake3:"), "{get_agent}");
    assert!(get_agent.contains("fm_hash=blake3:"), "{get_agent}");
    assert!(get_agent.contains("body_hash=blake3:"), "{get_agent}");

    let (c6, _, err_agent) = run_fes(
        &cache,
        root,
        &["get", "alpha:no-such-id", "--format", "agent"],
        &[],
    );
    assert_eq!(c6, 1);
    assert!(err_agent.contains("error code=NOT_FOUND"), "{err_agent}");
}

#[test]
fn pull_next_with_orient_claims_and_returns_context_atomically() {
    let (tmp, cache) = seed_two_kb_workspace();
    let root = tmp.path();

    // Unknown orient profile must fail BEFORE claiming a lease.
    let (bad_code, _, bad_err) = run_fes(
        &cache,
        root,
        &[
            "queue",
            "pull-next",
            "-k",
            "alpha",
            "--worker",
            "w-bad",
            "--orient",
            "no-such-profile",
            "--format",
            "agent",
        ],
        &[],
    );
    assert_eq!(bad_code, 1, "expected NOT_FOUND refusal");
    assert!(bad_err.contains("NOT_FOUND"), "{bad_err}");

    // Verify item is still unleased and ready.
    let (rc, ready_json, rerr) = run_fes(
        &cache,
        root,
        &["queue", "ready", "-k", "alpha", "--json"],
        &[],
    );
    assert_eq!(rc, 0, "{rerr}");
    let ready_val: Value = serde_json::from_str(&ready_json).expect("ready json");
    assert_eq!(ready_val["total_ready"], 1);

    // Now pull-next with valid `dev` profile in one call.
    let (code, agent_out, err) = run_fes(
        &cache,
        root,
        &[
            "queue",
            "pull-next",
            "-k",
            "alpha",
            "--worker",
            "w-fast",
            "--orient",
            "dev",
            "--budget",
            "1200",
            "--format",
            "agent",
        ],
        &[],
    );
    assert_eq!(code, 0, "pull-next --orient failed: {err}");
    assert!(
        agent_out.contains("claimed=true ref=alpha:t-ready-1 worker=w-fast"),
        "{agent_out}"
    );
    assert!(agent_out.contains("profile: dev"), "{agent_out}");
    assert!(agent_out.contains("hash=blake3:"), "{agent_out}");
    assert!(agent_out.contains("fm_hash=blake3:"), "{agent_out}");

    // Second pull-next sees queue empty (lease already held).
    let (c2, empty_out, e2) = run_fes(
        &cache,
        root,
        &[
            "queue",
            "pull-next",
            "-k",
            "alpha",
            "--worker",
            "w-other",
            "--format",
            "agent",
        ],
        &[],
    );
    assert_eq!(c2, 0, "{e2}");
    assert!(empty_out.contains("claimed=false"), "{empty_out}");
}

#[test]
fn native_multi_kb_pulse_aggregates_asks_leases_and_ready_items() {
    let (tmp, cache) = seed_two_kb_workspace();
    let root = tmp.path();

    let (code, pulse_json, err) = run_fes(&cache, root, &["pulse", "--json"], &[]);
    assert_eq!(code, 0, "pulse --json failed: {err}");
    let v: Value = serde_json::from_str(&pulse_json).expect("pulse json");
    assert_eq!(v["library"], "two-kb-test");
    assert_eq!(v["kb_count"], 2);
    assert_eq!(v["asks_total"], 1);
    assert_eq!(v["ready_total"], 1);
    assert_eq!(v["lint_errors"], 0);

    let (c2, oneline, e2) = run_fes(
        &cache,
        root,
        &["pulse", "--oneline", "--format", "text"],
        &[],
    );
    assert_eq!(c2, 0, "{e2}");
    assert!(oneline.contains("[two-kb-test] ATTENTION"), "{oneline}");
    assert!(oneline.contains("asks=1"), "{oneline}");
    assert!(oneline.contains("ready=1"), "{oneline}");

    let (c3, agent_out, e3) = run_fes(&cache, root, &["pulse", "--format", "agent"], &[]);
    assert_eq!(c3, 0, "{e3}");
    assert!(agent_out.contains("ask ref=beta:t-ask-1"), "{agent_out}");
    assert!(
        agent_out.contains("ready ref=alpha:t-ready-1"),
        "{agent_out}"
    );
}
