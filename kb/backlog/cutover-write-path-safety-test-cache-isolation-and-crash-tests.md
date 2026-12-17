---
id: cutover-write-path-safety-test-cache-isolation-and-crash-tests
title: "Write-path safety: isolate test cache, require CAS on destructive verbs, crash tests"
type: backlog_item
effort: M
kind: bug
milestone: M3
priority: critical
rank: 0
status: proposed
subtask_of: m3-migration-and-production-cutover
---

# Write-path safety: isolate test cache, require CAS on destructive verbs, crash tests

## Why

From the Dec 17 independent code review (verified on a scratch KB). This is the work to do before fes is a co-writer on shared git KBs, ahead of further features.

1. **Tests write into the user's real cache.** Only 30 of 148 integration-test files set `FES2_CACHE_DIR`, `XDG_CACHE_HOME` or `cache_dir_override`. Each run adds a DB named after the temp library (`library_cache.rs:230`), e.g. `authz_seam_integration.rs:47` ("authz-test"). On Dec 17, `~/.cache/fes2` held 6,850 such files (2.5 GB) on a disk with 2 GB free. Nothing garbage-collects caches for KBs that no longer exist.
2. **Hash checks (CAS) are opt-in on destructive verbs.** `patch --replace-body` without `--expect-hash` silently overwrote an out-of-band appended line and dropped a `^x` anchor. `delete` only checks a hash when given one (`ops_write.rs:485`), and `move` has none (`ops_write.rs:410`). Agents' Edit tools and `git pull` bypass the flock.
3. **Crash safety is untested.**
   - `atomic_write_bytes` fsyncs the temp file and renames it, but never fsyncs the parent directory (`fs_lock.rs:137-158`).
   - `.fes2-tmp-*` temp files are created inside the KB, not git-ignored, and can be swept up by `git add .`.
   - `delete` removes the file and then appends meta, which is not atomic (`ops_write.rs:513-544`).
   - The line-based YAML patcher only checks that the result still parses (`ops_write.rs:242`). The proptest covers scalars only (`patch_oracle.rs:243`).
   - There is no kill-mid-write test.

## Scope

- A shared test helper that sets a temp cache dir, and a guard that fails any test run that would touch the real cache. Add `fes cache gc` (drop DBs whose KB path no longer exists).
- Require `--expect-hash` for `replace-body`, `replace-section`, `delete` and `move` on MCP and HTTP (and on the CLI unless `--force`).
- fsync the parent directory after rename. Write temp files outside the KB, or add `.fes2-tmp-*` to an ignore the init/migrate step writes. Make delete+meta atomic, or recoverable on the next command.
- Patcher oracle: after a patch, untouched frontmatter keys must compare equal in meaning before and after. Extend the proptest to lists and maps.
- A kill-mid-write test (SIGKILL during patch, create, delete) that asserts the file is either old or new, never torn, and that the index recovers.

## Acceptance criteria

- `cargo nextest run` leaves `~/.cache/fes2` unchanged (CI asserts it).
- The MCP/HTTP destructive verbs reject a call without `expect_hash`.
- The kill-mid-write test passes 100 iterations.
- `git status` in a KB after a crashed write shows no temp files.
