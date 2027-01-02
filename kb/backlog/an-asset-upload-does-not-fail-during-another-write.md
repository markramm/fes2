---
id: an-asset-upload-does-not-fail-during-another-write
title: An asset upload does not fail while another write runs
type: backlog_item
summary: "Any entry write deletes the temporary file of an upload in progress, which then gets a 500."
effort: S
kind: bug
priority: medium
rank: 28
status: accepted
touches:
  - fes2-surfaces
---

# An asset upload does not fail while another write runs

## Problem

Found in a run through the HTTP API at `e7b8a15`. `POST /api/v2/assets/<kb>/<path>` often fails while another client writes an entry in the same KB. The answer is `500`, `IO_ERROR`, `failed committing uploaded asset: No such file or directory (os error 2)`, with `retryable: false`. Nothing is stored, and the same upload works when sent again.

With one client sending `patch` requests in a loop and another sending 200 small uploads, 149 and 150 of the 200 failed in two runs. With no other writes, none of 200 failed.

Cause, from the code: every write takes the KB write lock, and taking it deletes all `.fes2-tmp-*` and `.fes2-asset-tmp-*` files in `.kb/.tmp/`, on the assumption that only a killed process left them. An upload puts its temporary file there without taking the lock, so the other write deletes it before the rename. CLI writes do the same: with `fes --no-daemon patch` in a loop, 12 of 55 uploads failed.

## To reproduce

1. `fes serve` on a KB with an entry `one`.
2. In one loop, `POST /api/v2/rpc` with `{"op":"patch","params":{"id":"one","ops":[{"Set":{"field":"title","value":"T<n>"}}]}}`, a new value each time.
3. In another, `POST /api/v2/assets/<kb>/img/a<n>.png` with a few bytes. Count the `500` answers.

## Acceptance Criteria

- Test: uploads and entry writes to the same KB at the same time all succeed.
- Temporary files left by a killed upload are still removed.

## Notes

Code: `write_contained_asset` in `crates/fes2/src/daemon/http/assets_fs.rs`; the lock in `crates/fes2-engine/src/files/lock.rs`; `cleanup_stale_tmp_files_in_dir` in `crates/fes2-engine/src/write/paths.rs`.
