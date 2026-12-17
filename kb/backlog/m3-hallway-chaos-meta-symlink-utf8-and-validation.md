---
id: m3-hallway-chaos-meta-symlink-utf8-and-validation
title: "Hallway & Chaos Fix 1 (Security/Index/Meta): block .kb/meta symlink read/append escape, isolate non-UTF-8 .md files, and validate sweep/challenge/quote dedupe"
type: backlog_item
summary: "Close critical .kb/meta/<id>.jsonl outside-root symlink escape, prevent a single non-UTF-8 .md from bricking a KB, enforce sweep verdict and challenge target validation, and auto-supersede duplicate quote verifications."
kind: bug
priority: high
rank: 19
status: accepted
tags:
  - m3
  - security
  - hallway
  - chaos
---

# Hallway & Chaos Fix 1 (Security/Index/Meta): block .kb/meta symlink read/append escape, isolate non-UTF-8 .md files, and validate sweep/challenge/quote dedupe

## Scope
Fixes Critical/High/Medium security, index resilience, and epistemic ledger validation bugs discovered in Pre-Cutover Chaos (`c2`) and Zero-Coaching Hallway Testing (`H3`):

1. **[Critical/High] `.kb/meta/<id>.jsonl` symlink escape (read + write-through append):** Validate `.kb`, `.kb/meta`, and `.kb/meta/<encoded-id>.jsonl` with `symlink_metadata` + canonical KB-root containment before any read (`get`, `meta list`, `orient`, `lint`) or write (`meta log`, `meta verify`, `meta sweep`, `meta challenge`, `meta resolve`, `queue` meta append), refusing symlinks/escapes with `OutsideKbRoot` (`O_NOFOLLOW` where supported).
2. **[High] Single non-UTF-8 / binary `.md` file bricks entire KB:** Catch invalid UTF-8 read errors per file in `fes2-index` sync and `ops_lint`, isolating the unreadable `.md` as a structured lint error while keeping all healthy sibling entries queryable, readable, and patchable.
3. **[High] `meta sweep --verdict` & `meta challenge --target` validation:** Reject unknown sweep verdicts (`negative`, `supports_absence`, `contradicts`, `corroborates`) in CLI + engine with `VALIDATION_FAILED` + `did_you_mean`; share target anchor validation (`quote` requires `--quote`, `^block-id`/`#heading`/`field:` must resolve) between `meta verify` and `meta challenge`.
4. **[Medium] Duplicate `quote` re-verification auto-supersession:** Auto-supersede prior fresh `quote` verifications matching the same normalized `quote` (`target` + `value_hash`) so `[FRESH]` record count matches `epistemic.verified_anchors`.
5. **[Low] Stale `.fes2-tmp-*` cleanup:** Ignore `.fes2-tmp-*` in `fs_scan` and opportunistically clean stale temp files left by `SIGKILL` during write-locked operations.

## Acceptance Criteria
- Outside-root symlink at `.kb/meta/<id>.jsonl` fails closed (`OutsideKbRoot`) on `get`, `meta list`, and `meta log` without leaking or appending to the external target.
- A binary/non-UTF-8 `.md` file in a KB produces a lint error without failing `sync`, `query`, `get`, `patch`, or `lint` on healthy entries.
- `meta sweep --verdict bogus`, `meta challenge --target quote` (no `--quote`), and `meta challenge --target "^missing"` all return clean validation/not-found errors.
- Re-verifying an identical quote supersedes the prior fresh quote verification so `meta list` `[FRESH]` count equals `epistemic.verified_anchors`.
- Regression tests pass under `cargo test` (`--no-default-features` and default features) and `check-code-health` stays green.
