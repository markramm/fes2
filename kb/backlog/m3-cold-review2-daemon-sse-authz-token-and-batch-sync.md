---
id: m3-cold-review2-daemon-sse-authz-token-and-batch-sync
title: "Cold Review #2 (Daemon/Dispatch): commit.created SSE authz, daemon token hardening, FES2_LIBRARY socket routing, batch/cross-KB sync & protocol sugar"
type: backlog_item
effort: M
kind: bug
milestone: M3
priority: high
rank: 17
status: accepted
---

# Cold Review #2 — Daemon SSE Authz, Token Hardening, Socket Routing & Dispatch Sync

Addresses Cold Review #2 High findings (A-H1, B-H4) and Medium findings (A-M2, B-M5, B-M6, B-M7, B-M8):

1. **`commit.created` SSE authz bypass & scoped `fs.synced` (`daemon_events.rs`, `daemon_limits.rs`, `ops_commit.rs`, `daemon.rs`):** Derive SSE event KB(s) from the actual committed KB(s) in `CommitOutcome` (never trusting optional/mismatched `req.kb`), and scope `fs.synced` broadcasts per-KB (or only to principals holding `Read` on all changed KBs) so restricted subscribers never see cross-KB commit paths or activity counts.
2. **`FES2_LIBRARY` respected with `FES2_DAEMON_SOCKET` (`daemon_client.rs`, `daemon.rs`):** Pass `FES2_LIBRARY` override in `RpcWireRequest` (or verify against daemon library name) and return `library_mismatch` when the client requests a different library so CLI falls back cleanly to local execution.
3. **Daemon token file hardening (`daemon_auth.rs`):** Remove predictable `/tmp/fes2-serve.token` fallback (fail closed with actionable suggestion when `FES2_STATE_DIR`/`XDG_STATE_HOME`/`HOME` are unset), reject symlinked parent dirs in `ensure_token_parent_dir`, and propagate `chmod 0600` errors instead of ignoring them.
4. **Batch & cross-KB sync freshness (`fes2-surfaces/src/lib.rs`, `fes2-engine/src/lib.rs`):** Call `sess.sync_for_request` on every step in `fes batch` (cheap because unchanged KBs take 0 write locks); ensure KB-scoped reads/epistemic/queue checks (`Get`, `Query`, `Orient`, `QueueCheckReady`, `MetaList`) stay fresh across sibling KBs when cross-KB edges/blockers exist.
5. **Protocol sugar & cutover doc fix (`fes2-model/src/where_clause.rs`, `docs/v1-cutover-and-extension-boundaries.md`):** Normalize `temporal.overlaps OVERLAPS <range>` and `locatable.within WITHIN <circle>` in addition to `=`; fix the broken `--where "kind="` example in `docs/v1-cutover-and-extension-boundaries.md:126`.

## Acceptance Criteria
- Restricted SSE subscribers never receive `commit.created` payloads or `fs.synced` counts for unauthorized KBs even when `req.kb` is omitted or mismatched.
- Setting `FES2_LIBRARY` to a different library while `FES2_DAEMON_SOCKET` is set returns `library_mismatch` and falls back to the requested local library.
- Daemon token storage never falls back to `/tmp/fes2-serve.token`, rejects symlinked parent dirs, and fails closed if `0600` permissions cannot be applied.
- Multi-step `fes batch` syncs per step, KB-scoped reads/check-ready observe fresh cross-KB sibling edits, `OVERLAPS`/`WITHIN` sugar works, and `docs/v1-cutover-and-extension-boundaries.md` has valid examples.
