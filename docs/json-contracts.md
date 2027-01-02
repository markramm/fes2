# FeS2 JSON Wire & Envelope Contracts

Canonical JSON shapes shared across `fes --json` / `fes --jsonl`, HTTP `POST /api/v2/rpc`, Unix socket RPC, and MCP `structuredContent`.

---

## 1. Error Envelope & Exit Codes

All structured surfaces serialize `FesError` with `SCREAMING_SNAKE_CASE` error codes:

```json
{
  "error": {
    "code": "INVALID_ARGUMENT",
    "message": "semantic/hybrid search and reranking require the `semantic` Cargo feature",
    "retryable": false,
    "suggestion": "Rebuild with default Cargo features (`semantic`) enabled, or pass `--mode lexical` without `--rerank`.",
    "did_you_mean": [],
    "candidate_kbs": [],
    "violations": []
  }
}
```

- Optional detail fields (`suggestion`, `did_you_mean`, `candidate_kbs`, `violations`) are omitted when empty/null.
- `CONFLICT` from a stale `--expect-*` hash also carries the hashes to retry with: `current_hash`, `current_body_hash` and `current_frontmatter_hash`. Other conflicts, such as a Git ref race, carry none.
- Batch `fes get <id> <id> ...` / `fes get -` writes the entries it resolved to stdout and, when any item was skipped, one error document to stderr: `error` is the first failure, and `skipped` lists every skipped item as `{ "id", "error" }`. The exit code is the first failure's.
- `fes lint --summary` returns the rollup only: `findings` is empty, and `truncated: true` is set when findings were omitted. Add `--limit N` to include up to `N` findings.
- `-C <dir>` (`--cwd`) must name an existing directory. If it is missing, is not a directory, or cannot be inspected (a folder above it is locked, for example), every command, including `mcp` and `serve`, fails with `INVALID_ARGUMENT`, naming the path as given and the reason, before any library, cache or daemon is used. `init` and `demo` do not refuse a missing directory: `init <dir>` and `demo --dir <dir>` create their target below it, and `demo` alone does not use it. A directory that exists but is itself locked is reported in `unreadable_kbs`, and is never taken for a subfolder of the KB around it. In the same way, a locked `kb` subfolder counts as the KB of the directory that holds it wherever a readable `kb/kb.yaml` would, unless it can be listed and shows no `kb.yaml`. With `-C`, a `kb` subfolder whose notes cannot be read is reported too, unless the directory has notes of its own. The default library is not used in place of either.
- A write that names neither a KB nor an existing entry (`create`, `artifact attach`, `attach-layer` and `ingest`) needs `--kb` when the library lists more than one KB the caller may write to, including those that cannot be read right now. Otherwise it fails with `INVALID_ARGUMENT`, lists them in `candidate_kbs` and names the unreadable ones. A KB that the library mounts `read_only` does not count. Reads without `--kb` still use the readable KBs and list the others in `unreadable_kbs`.
- A write that finds its entry by id or path (`patch`, `link`, `move`, `delete`, `edit`, `commit`, the `meta` writes, `queue` commands on one item, and `orient --claim`) needs `--kb` or `<kb>:<id>` while a KB that the caller may write to cannot be read, because that KB may have the same id. Otherwise it fails with `INVALID_ARGUMENT`, lists the KBs in `candidate_kbs` and names the unreadable ones. A KB that the library mounts `read_only` does not count. Reads by id are not affected. One exception: a worker that holds the active lease can still renew it (`queue heartbeat`) or give it back (`queue release`, without `--force`) by bare id. The lease store in the cache directory must show that worker's active lease on the entry that was found. It must show no lease of that worker on the same id in the unreadable KB, not even an expired one, and no active one in another library that shares the cache. A lease counts for the KB name it was last claimed under, so one claimed under another library's name for the same folder is not enough, and of two Git worktrees of one repository only the last claimed is known. A durable claim whose lease is not in this cache cannot be seen. In these cases, name the KB. A path, or an id that starts with the unreadable KB's name and a colon, is still refused.
- `fes lint` with every KB in scope unreadable prints its report (`checked_entries: 0`, `unreadable_kbs`) to stdout and one error document to stderr. The error and the exit code are the first unreadable KB's, as with `fes lint --kb <name>`. If at least one KB was read, unreadable ones are only listed. In `fes batch` the step stays `ok: true` with `unreadable_kbs` in its result, and the exit code is the same.
- CLI exit code categories:
  - `0`: success (`Outcome`)
  - `1`: domain refusal (`NOT_FOUND`, `AMBIGUOUS`, `DUPLICATE_ID`, `VALIDATION_FAILED`, `TRANSITION_DENIED`, `PROTOCOL_NOT_BOUND`, `CONFLICT`, `TRUNCATED_READ_WRITE_REFUSED`, `META_ITEM_UNMATCHED`, `UNSAFE_YAML_CONSTRUCT`, `SCHEMA_MISMATCH`, `LIBRARY_TRUST_VIOLATION`, `OUTSIDE_KB_ROOT`, `KB_NOT_FOUND`, `PERMISSION_DENIED`)
  - `2`: usage error (`INVALID_ARGUMENT`)
  - `3`: operational error (`IO_ERROR`, `INDEX_ERROR`)
  - `4`: claim race lost (`LEASE_HELD`)
  - `5`: lint or artifact integrity findings (`fes lint` or `fes artifact verify` with `error_count > 0`)

---

## 2. HTTP `/api/v2/rpc` & Unix Socket `RpcEnvelope`

Requests use tagged `{"op": "<snake_case>", "params": { ... }}` JSON. A field in `params` that the op does not define fails with `INVALID_ARGUMENT` and names the field; it is never ignored, so `expectHash` for `expect_hash` cannot skip a conflict check.

The CLI sends a request to a running daemon when it finds one. If the request was sent and no answer came back (a timeout, a closed connection), a read runs again locally. A write does not: it fails with `IO_ERROR`, `retryable: false`, and a message that the daemon may have applied it, so the caller checks before retrying.

Ops and their params:

- **Query (`op: "query"`):**
  - `mode`: `"lexical"` (default) | `"semantic"` | `"hybrid"`
  - `rerank`: `boolean` (default `false`; ignored when `text` is absent or blank)
  - `min_score`: optional finite `number` in `[-1.0, 1.0]` (default: per-KB `kb.yaml` `search.semantic.min_score`, or `0.38`; overrides `kb.yaml` per query; out-of-range values fail with `INVALID_ARGUMENT`; ignored with a `filters_dropped` note on lexical or textless queries)
  - `where_clauses` (alias `where`), `kbs`, `exclude_kbs`, `entry_type`, `entry_types`, `exclude_types` (expanded via `TypeSpec.aliases`), `tag`, `tags`, `exclude_tags`, `epistemic_filter`, `group_by`, `sort`, `since`, `until`, `include_fields`, `with_meta_fields` (`boolean`, default `false` — rebuilds declared `meta_fields` from `.kb/meta/` onto each hit under `hit.meta_fields`, never mixed into `hit.fields`), `fields`, `limit` (`25`), `offset` (`0`). Empty/whitespace-only exclusion elements fail with `INVALID_ARGUMENT`.
- **Get (`op: "get"` / `op: "get_many"`):**
  - `id`, optional `kb`, `max_body_lines`, `include_fields` (default `true`; when `false`, omits `fields` across JSON, JSONL, YAML, Markdown, Text, HTTP RPC, and MCP `kb_get`), `with_meta_fields` (`boolean`, default `false` — populates `meta_fields`, `meta_field_stale`, and `meta_field_orphaned` on `EntryProjection` without mixing rebuilt values into `fields`), `from_index` (`boolean`, default `false`), `outline` (`boolean`, default `false` — populates `EntryProjection.outline` with `headings`, `block_anchors`, `total_lines`, and `total_bytes` matching `section` spans while omitting the full `body`). When the file has no `title:`, the title inferred from its first heading or its id is only in the top-level `title`, never in `fields`; `query` hits do the same.
  - Opt-in includes & field projection: `include` (`string[]`, optional; accepts `"claims"`, `"meta"` / `"meta_tail"`, `"all"`, or any `detail: true` field name) and `fields` (`string[]`, optional; projects named frontmatter fields matching `query --fields`, and fails with `INVALID_ARGUMENT` if combined with `include_fields: false`). By default, `get` omits `meta_tail` (when meta records exist) and any `detail: true` fields (plus `claims` by default when present) unless requested via `include` or `fields`, reporting omitted keys in `EntryProjection.omitted` (`string[]`, omitted when empty) and a one-line `omitted: ...` note in Text/Markdown.
- **Claims (`op: "claims"`):**
  - `id`, optional `kb`, optional `outcome`, optional `read`, optional `claim_type` (alias `type`). Returns `ClaimsOutcome` (`library`, `entry_ref`, `kb`, `id`, `total_claims`, `matched_claims`, `claims`, `epistemic`, `warnings`) joining each frontmatter `claims[]` item with its active `.kb/meta/` verification state (`outcome`, `read`, `checked`, `verifier`, `found_by`, `stale`, `record_id`, `verified_at`, `source_ref`, `note`).
- **Changes (`op: "changes"`; CLI `fes changes`; MCP `queue_inspect` action `changes`):**
  - `since` (optional: the `next` cursor of an earlier answer, a duration such as `2h`, or a date), `kb` (optional), `limit` (default `500`), `git` (optional; exclusive with `since`).
  - From the change log, returns `ChangesOutcome`: `next` (the cursor to pass back, `<epoch>:<seq>`), `changes` (one `ChangeRecord` per change, oldest first: `seq`, `ts`, `kb`, `id`, `path`, `op`, `actor`, `changed_layers`), `entries` (the records folded per entry, newest first: `last_op`, `last_ts`, `last_seq`, `changes`, `actors`, `changed_layers`), `truncated` (more follow; ask again with `next`) and `resync_required` (the cursor is from another cache or older than the log; reload, then continue from `next`).
  - `op` uses the daemon's event names (`entry.created`, `entry.patched`, `entry.moved`, `entry.deleted`, `meta.appended`, `meta.resolved`, `lease.changed`, `commit.created`, `artifact.*`, `asset.uploaded`) for changes made through FeS2, with the caller as `actor` (a write that changed nothing is not logged; CLI heartbeats are not logged, while a heartbeat through the daemon, and a lease change the daemon's watcher finds that no process logged, add a `lease.changed` row); and `fs.changed`, `fs.removed`, or `fs.reindexed` (the whole KB was indexed again, after its `kb.yaml` changed or a KB was added to or removed from the library; reload it) with `actor: "external"` for changes found on disk (falling back to `fs.synced` only when a KB sync detects disk changes with no entry-level row). A change on disk is found at the next sync, so `ts` can be later than the edit, and several edits between syncs are one record.
  - The log lives in the index cache: one per machine, kept for 30 days and at most 100,000 records, and started over when the cache is rebuilt. The daemon's live event streams (SSE `GET /api/v2/events` and Unix-socket `subscribe`) use the same `seq` as this log, so a client can read `changes` and pass its `next` (`<epoch>:<seq>`) to `subscribe.since_seq`, `Last-Event-ID` or `?since_seq=`: it is sent every logged change it may read since then, once. A client that is already connected is not sent everything that is logged; see [Subscribing](#the-unix-socket-as-a-session). With `git: "<rev>"` or `"<rev>..<rev>"` (default end `HEAD`), returns `GitChangesOutcome` from git instead: `commits` (`sha`, `author`, `date`, `subject`) and `files` (`kb`, `path`, `status` `added`/`modified`/`deleted`/`renamed`, `from_path` for a rename, `id` when the index knows the entry at `path`). It sees committed work only, and does not depend on how long the log reaches back.
- **Meta Inline (`op: "meta_inline"`):**
  - `kb` (optional), `id` (optional), `dry_run` (`boolean`, default `false`). Inverse of declared `meta_fields:` extraction: writes rebuilt declared meta fields/sub-keys back into entry frontmatter, and marks the records it wrote back in the ledger (returns `MetaInlineOutcome`; `meta_records_written` counts the ledger records appended).
- **Patch (`op: "patch"`):**
  - Whole-field `Set` on list fields with declared split sub-keys or active `.kb/meta/` item records preserves unchanged items' split sub-keys (by RFC 8785 JCS `sha256:` `value_hash`), moves changed items' old check keys to stale `.kb/meta/` records (reported in `WriteOutcome.warnings`), and refuses unmatched or same-key duplicate items with `META_ITEM_UNMATCHED` (pointing to item-level `PatchOp::Remove` by `source_ref` / `item_id` or explicit `id:`).
- **Sync (`op: "sync"`):**
  - `kb`: optional string (omit to sync all authorized KBs)
  - `embed`: `boolean` (default `false`; incrementally populates `idx_vec_chunk`)
  - `SyncOutcome.warnings` (omitted when empty): path-qualified (`<kb>:<rel_path>`) parse/meta diagnostics collected during sync.
- **Delete (`op: "delete"`):**
  - `kb`: optional string; `id`: entry ID or `<kb>:<id>` handle; `expect_hash`: optional `blake3:...` CAS guard; `dry_run`: `boolean` (default `false`); `purge_meta`: `boolean` (default `false`).
  - By default (`purge_meta: false`), deletes only the `.md` file, retains `.kb/meta/<encoded-id>.jsonl`, and appends a `work_log` deletion tombstone record (`verdict: "deleted"`, `data: { "event": "deleted", "tombstone": true, "deleted_path": "<rel>", "deleted_hash": "blake3:..." }`). `lint` skips `orphan_meta` warnings for ledgers ending in a valid deletion tombstone.
  - Setting `purge_meta: true` (CLI `--purge-meta`) removes `.kb/meta/<encoded-id>.jsonl` (including dangling symlinks) as well.
- **Commit (`op: "commit"`):**
  - `kb`: optional string; `ids`: non-empty list of entry IDs or `<kb>:<id>` handles; `message`: non-empty commit message; `dry_run`: `boolean` (default `false`).
  - Resolves live `.md` paths, prior moved/deleted `HEAD`/index `.md` paths matching each entry ID, and companion `.kb/meta/<encoded-id>.jsonl` files strictly literally (`GIT_LITERAL_PATHSPECS=1`), preserving unrelated staged files via path-scoped `git commit --only`.
  - Retries transient `.git/index.lock` and concurrent `HEAD` ref CAS contention with bounded jittered exponential backoff (returning retryable `CONFLICT` on timeout), serializes unborn-repo initial commits, and treats concurrent same-entry commits that become clean against `HEAD` as idempotent no-ops (`commit_sha: null`, `committed_paths: []`).
  - Fails closed with non-retryable `CONFLICT` on mid-merge/rebase/cherry-pick/revert/bisect or unmerged index states, and with `OUTSIDE_KB_ROOT` on symlink escapes (including multi-hop dangling symlinks).

Responses wrap `Outcome` in `RpcEnvelope`:

```json
{
  "ok": true,
  "kind": "sync",
  "result": {
    "library": "my-lib",
    "kbs_synced": ["alpha"],
    "files_indexed": 2,
    "files_removed": 0,
    "entries_embedded": 2,
    "chunks_embedded": 3,
    "chunks_skipped": 0,
    "chunks_pruned": 0
  }
}
```

On failure, `ok` is `false`, `kind`/`result` are omitted, and `error` holds the `FesError` object.

### The Unix socket as a session

A connection to the daemon's Unix socket (`fes2 serve --socket <path>`) carries one JSON object per line in each direction, and stays open for as many requests as the client sends. The daemon closes it after a minute without a request; a client keeping a connection reconnects when it is closed. While the daemon shuts down, a request gets a retryable `IO_ERROR` and the connection closes.

- **Requests:** `{"cwd": "<path>", "request": {"op": ..., "params": ...}, "principal"?: {"actor": "<name>", "auth_mode": "local"}, "id"?: <any JSON>}`. Answers come back in the order the requests were sent, so a client may write several lines before reading. An answer carries the request's `id`, when it had one. The socket is owner-only, so `principal.actor` names the writer, for events and records, but proves nothing; under policy auth every caller is `unix-local`.
- **Subscribing:** `{"subscribe": {"kb"?: "<name>", "since_seq"?: <u64 | "<epoch>:<seq>">}}` turns the connection into an event stream. The daemon answers `{"op": "stream.subscribed", "epoch"?: "<hex>"}`, then sends what the client missed after `since_seq`, then live events. Each event line is the same object `GET /api/v2/events` sends as `data` (`seq`, `ts`, `op`, `kb`, `id`, `actor`, `changed_layers`, and the payload).
  - **Cursors:** an event's `seq` is the `seq` of its row in the change log, so the `next` cursor of `changes` works as `since_seq`, SSE `Last-Event-ID` or `?since_seq=`. With `<epoch>:<seq>` the daemon checks that the cursor is from this cache. The SSE `id:` is the bare `<seq>`, which it cannot check: after the cache is rebuilt, an old `Last-Event-ID` can resume at the wrong place without a resync. A client that must notice a rebuild should resume with the `next` of `changes`.
  - **Replay:** every logged change after the cursor that the client may read, whichever process made it. Recent events have their full payload. The rest come from the log and carry only `seq`, `ts`, `op`, `kb`, `id`, `path`, `actor` and `changed_layers`: a replayed `lease.changed` has no `action`, `lease` or `worker_id`, so read the lease to learn its state. A change found on disk (`fs.changed`, `fs.removed` or `fs.reindexed` in the log) is replayed as `fs.synced`, one per entry, with `"truncated": true` when the whole KB was indexed again. A commit across several KBs is withheld from a client that may not read all of them, while the daemon still holds the event. Subscribing with a cursor waits for a write in progress to finish.
  - **Live events do not cover everything that is logged.** A write by another FeS2 process that shares the cache (`--no-daemon`, stdio MCP, `fes edit`), `meta_inline`, `sync`, the files in which a move rewrote links, and an outside edit found while a request runs are logged but not sent to clients already connected; a lease change by another process is sent, unless a later one undoes or replaces it before the daemon looks (within a fraction of a second). Later events carry a higher `seq`, so a client that needs every change should also poll `changes` with its own `next`.
  - **`"seq": null`:** the daemon could not give the event a place in the stream, because the log could not be written or because the event's row (another process's lease change) is older than one already sent. Handle the event, but do not store a cursor from it. Over SSE it has no `id:`.
  - **`{"op": "stream.resync_required", "seq", "oldest_available"}`:** sent instead of a replay when the `<epoch>` is another cache's, the cursor is past the end of the log, the log no longer reaches it or cannot be read, or more than `4096` changes would have to come from the log. The client should reload. The two numbers cover only KBs it may read.
  - **Keepalive and refusals:** A quiet stream gets `{"op": "ping"}` lines. A malformed subscription is refused with `INVALID_ARGUMENT` and the connection stays open. When the daemon already has as many subscribers as it allows, the answer is a retryable `IO_ERROR` and the connection closes.

### Who made a change: `actor`

Every event says who made the change. For a request to the daemon, `actor` is the caller's principal: the token's name over HTTP, or `principal.actor` over the Unix socket. When the daemon finds a file changed on disk that no request made (an editor, `git`, or an agent writing files directly), the event is `fs.synced` and `actor` is `"external"`. It finds them through its file watcher, and through the sync each write runs first, so an outside edit is reported even when a write gets to it before the watcher does. A lease mutated through the daemon is announced once (never duplicated by the watcher); when the request's own event does not report it (parking a claimed item releases its lease), a separate `lease.changed` event does. A lease mutated by another process and detected in `leases.db` is a `lease.changed` event with `source: "external_watch"` and `actor` set to the lease's worker; it takes the `seq` of the row that process logged, and is logged by the daemon only when there is none.

---

## 3. `QueryOutcome` Contract (`query`, `kb_query`)

```json
{
  "library": "my-lib",
  "match_verdict": "strong",
  "match_basis": ["fts5_bm25", "semantic_cosine", "rrf_fusion", "cross_encoder_rerank"],
  "searched": ["alpha"],
  "not_searched": [],
  "total": 1,
  "hits": [
    {
      "entry_ref": "alpha:a-1",
      "kb": "alpha",
      "id": "a-1",
      "title": "Municipal conduit bond",
      "entry_type": "claim",
      "path": "a-1.md",
      "content_hash": "blake3:...",
      "summary": "Bond summary",
      "epistemic_state": "unverified",
      "score": 0.87,
      "snippet": "... Municipal conduit bond underwriting ...",
      "fields": {}
    }
  ],
  "tag_matches": [],
  "identifier_matches": [],
  "facets": {},
  "aggregations": {},
  "unreadable_kbs": []
}
```

- `match_verdict`: `"strong" | "weak" | "none" | "filtered"`.
  - When `text` is absent/blank, returns `"filtered"` if `total > 0` else `"none"`.
  - In `"semantic"` or `"hybrid"` modes, any unembedded/stale authorized KB in `searched` caps `match_verdict` at `"weak"` and appends `"semantic_vectors:<kb> (<n> unembedded)"` to `not_searched`.
- **Lexical FTS5 syntax & indexed columns (`idx_fts`):**
  - Supports exact contiguous phrases (`"municipal conduit bond"` — never relaxes a single exact phrase to unordered `OR`), prefix wildcards (`surveill*`, `"municipal cond"*`), Unicode phrases/prefixes, boolean operators (`AND`, `OR`, `NOT`), and parenthesized grouping.
  - Hostile punctuation (unbalanced quotes, stray `*`, bare boolean operators, and `col:term` column-filter injection) is quoted/normalized so SQLite FTS5 never fails with syntax or missing-column errors.
  - Indexes 8 columns: `kb` (unindexed), `id`, `title`, `summary`, `tags_text`, `body_text`, `aliases_text` (from frontmatter `aliases`), and `identifiers_text` (from `identifiable` protocol schemes). Legacy 6-column caches auto-upgrade transparently on open and repopulate on sync.
- **Vector dimension mismatch guard (`SCHEMA_MISMATCH`):**
  - In `"semantic"` or `"hybrid"` modes, if any current `idx_vec_chunk` row in `searched` has `dim` or `vec_blob` byte length disagreeing with the active embedding model's dimension, `query` fails fast with `SCHEMA_MISMATCH` (CLI exit `1`) and a suggestion to run `fes sync --embed`.
  - `sync --embed` prunes chunks whose `model_id`, `dim`, or `LENGTH(vec_blob)` does not match the active model before re-embedding.
- `match_basis`: includes `"fts5_bm25"` (`lexical`/`hybrid`), `"semantic_cosine"` (`semantic`/`hybrid`), `"rrf_fusion"` (`hybrid`), `"cross_encoder_rerank"` (`rerank: true`), `"structured_facets"`, `"protocol_projections"`, and `"graph_traversal"` as applicable.
- **Filter & truncation transparency (`QueryOutcome` & `EntryHit`):**
  - `filters_applied`: list of active filters actually enforced (e.g. `"mode=hybrid"`, `"min_score=0.38"`, `"kb=alpha"`, `"exclude_kb=scratch"`, `"type=task"`, `"exclude_type=conductor-tick"`, `"tag=urgent"`, `"exclude_tag=wip"`, `"where:priority>=7"`, `"has_meta=verification"`), omitted when empty. For `semantic`/`hybrid` text queries, `min_score=<val>` (or `min_score=<kb1>:<v1>,<kb2>:<v2>` when searched KBs configure different cutoffs) always reports the effective cutoff used.
  - `filters_dropped`: list of requested filters that were dropped, ignored, or degraded (e.g. `"exclude_kb=unknown (not in scope)"` without leaking unauthorized KB existence, `"exclude_type=unknown (unknown type)"`, or `"mode=hybrid (degraded to lexical: unembedded KBs)"`), omitted when empty. Inline `field:value` text is searched as text, so each such token that names `type`, `tag`, or a field of a searched KB is listed here with the parameter that would apply it (e.g. ``"status:open (searched as text, not a filter; use `--where status=open` (`where` over MCP and HTTP))"``). Quoted phrases, URLs, and `kb:id` references are not listed.
  - `truncated_by`: explicit truncation reason when hits were capped (`"limit"`, `"offset"`, or `"facets_only"`), omitted when null.
  - `graph_truncated` (omitted when `false`): `true` when a `graph.*` walk (`reachable`, `descendants_of`, `ancestors_of`, `downstream_of`, `upstream_of`) reached its cap of 50,000 visited entries, the starting entry included, and left out at least one more within `graph.max_depth`. Entries may then be missing from the result, `total` and `facets`; with `!=`, entries that should have been excluded may be present. Name fewer relations or set a lower `graph.max_depth` to get a complete answer. It is separate from `truncated_by`, so both can be set. `queue ready` (`QueueReadyOutcome`) has the same field. Stopping at `graph.max_depth` is not reported, and `graph.cycles` has no cap. `--format ids`, and `--jsonl` without `--batch`, print hits only, so they do not carry it.
  - `body_truncated_by_model` (on both `EntryHit` and `QueryOutcome`, omitted when `false`): `true` when semantic/hybrid embedding or cross-encoder reranking windowed/chunked a hit's body beyond the single-passage model cap.
- `unreadable_kbs`: `[{ "kb": "...", "path": "...", "error_code": "PERMISSION_DENIED", "reason": "..." }]` (omitted when empty; strictly filtered by `ReadScope`).
- `skipped_files`: `["<kb>:<path>"]`, the entry files in the searched KBs that could not be parsed, so no hit can come from them (omitted when empty; filtered by `ReadScope`). `queue ready` (`QueueReadyOutcome`) has the same field. `lint` gives the error for each file.

---

## 4. `SectionOutcome` & `Patch` Contracts (`section`, `patch`, `kb_section`, `kb_patch`)

### `SectionOutcome` (`section`, `kb_section`)

```json
{
  "library": "my-lib",
  "entry_ref": "alpha:a-1",
  "kb": "alpha",
  "id": "a-1",
  "selector": "block:^para-1",
  "start_line": 8,
  "end_line": 10,
  "content_hash": "blake3:...",
  "value_hash": "sha256:...",
  "content": "First wrapped line\nsecond middle line\nthird closing line. ^para-1\n"
}
```

- For `block:^<id>` selectors, `start_line..=end_line` spans the full enclosing Markdown block (multi-line paragraph, blockquote, table, list item for trailing `^id`, whole list or immediately preceding fenced code block for standalone `^id`), not only the marker line. `get` (`spans`) emits the same 1-based `start_line`/`end_line` range.
- `value_hash` for `block:^<id>` strips the trailing or standalone `^<id>` marker and collapses ASCII whitespace (`' '`, `'\t'`, `'\r'`, `'\n'`) before hashing with `sha256`, so pure line-wrap reflows or LF/CRLF changes preserve the hash while edits anywhere inside the block mark verifications `stale` (historical `blake3:` records remain verified read-only). `content_hash` stays `blake3:`.
- Inline math expressions such as `x ^2`, `10 ^6`, `x ^-1`, and `a^b` (and any `^id` inside backtick or tilde code fences, including 4-backtick/tilde nested fences) are never parsed as `^block-id` anchors.

### `Patch` (`patch`, `kb_patch`)

- **Full-block `--replace-block` / `replace_block`:** Replaces the entire multi-line block span (`start_line..=end_line`), normalizing payload newlines to the file's detected LF/CRLF ending, preserving trailing vs. standalone `^block-id` placement (unless the payload already ends with `^<id>`), and leaving zero orphan lines.
- **Comment- & indent-preserving list `--append`:** Appending to an existing block sequence preserves existing indentation (0, 2, 4+ spaces) and header/interior/inline/trailing comments; column-0 `# comment: colon` lines inside indented blocks or lists never truncate key spans.
- **Truncated-read write safety (`TRUNCATED_READ_WRITE_REFUSED`):** Whenever an `EntryProjection` truncates the Markdown body (`body_truncated: true` from `get --max-lines` or `orient` word-budget truncation), `content_hash` and `body_hash` are emitted as `"truncated:blake3:<hex>"`, while `frontmatter_hash` remains the real `"blake3:<hex>"` frontmatter digest on live-disk reads (`""` on `--from-index` reads). Passing `"truncated"` or `"truncated:*"` into any body-mutating `patch` op (`replace_body`, `replace_section`, `append_section`, `replace_block`) or whole-entry `move`/`delete` (even when `--force` is set) fails with `TRUNCATED_READ_WRITE_REFUSED` and an operation-specific recovery suggestion. Frontmatter-only `patch` ops (`set`, `append`, `remove`, `unset`) succeed with `expect_frontmatter_hash` and also accept `expect_hash: "truncated:blake3:<hex>"` by verifying the underlying `blake3:<hex>` whole-file digest against disk (supporting `--from-index` and queue transitions). `get --outline` omits body prose by request (`body_truncated: false`, hashes unmarked), and `section` returns the real whole-file `content_hash` alongside the section/block `value_hash`.
- **Tolerant `.kb/meta/` diagnostics (`MetaOutcome.warnings` & `EntryProjection.warnings`):** Reads and `sync` parse `.kb/meta/<encoded-id>.jsonl` line-by-line as raw bytes, preserving all valid active records after the latest `deleted` tombstone boundary even when a line contains malformed JSON or a torn multibyte UTF-8 sequence; skipped line counts and first-line diagnostics are surfaced in `warnings` (`string[]`, omitted when empty) while `lint --rule corrupt_meta` flags corrupt lines strictly as errors.
- **Patch-scoped legacy validation:** Unlike `create` (which enforces strict whole-entry schema validation), `patch` validates only caller-touched frontmatter fields (`set`, `append`, `remove`, `unset`) and state requirements relevant to touched fields or transitioned states. Legacy entries carrying pre-existing undeclared fields, legacy enum values, missing newly-required fields, or undeclared legacy `type`s can be patched on unrelated fields/tags/body blocks or cleaned up via `--unset`, while caller-introduced undeclared fields, invalid values on touched declared fields, missing required fields on touched keys, or disallowed `state_machine` transitions are still strictly rejected (`VALIDATION_FAILED` / `TRANSITION_DENIED`).

---

## 5. MCP Tool Contract (`tools/call`)

Transport, over stdio and `POST /mcp`:

- A JSON-RPC batch (up to 64 messages) runs in order and is answered by one array with a reply per request. Notifications and client responses get no reply; a batch of only those gets `202` over HTTP and nothing over stdio. An empty or longer batch gets one `-32600` error and runs nothing. `initialize` inside a batch gets `-32600`. Batches are answered whatever protocol version was agreed, although MCP dropped them in `2025-06-18`.
- A message with neither a string `method` nor a `result` or `error` gets `-32600`.
- `/mcp` answers any method but `POST` (and `OPTIONS` preflight) with `405` and `Allow: POST`.
- An `MCP-Protocol-Version` header naming an unsupported version gets `400` with a `-32600` error that lists the supported ones. Without the header the request is served.

MCP preserves the static 15-tool surface (`ADR-0003`):

- `kb_query` accepts `mode` (`"lexical" | "semantic" | "hybrid"`), `rerank` (`boolean`), `min_score` (`number` in `[-1.0, 1.0]`), `kb` (`string`, merges with `kbs`), `exclude_types` (`string[]`), `exclude_tags` (`string[]`), and `exclude_kbs` (`string[]`).
- Batch `kb_get` (`ids`) returns `{ "entries": [...] }` in `structuredContent`, which MCP requires to be an object. IDs that are missing or ambiguous are listed in `skipped` as `{ "id", "error" }` next to the entries that resolved; the call fails only when no ID resolves.
- `kb_lint` returns at most `50` findings unless `limit` is passed (CLI and HTTP RPC stay unlimited). Errors are always listed before warnings, so a limit never cuts an error to keep a warning.
- `kb_lint`, `fes lint`, and the `lint` RPC group undeclared-field warnings: one finding per entry type and field, with `count` (entries that use the field), `examples` (up to 3 entry IDs), `id: null`, and `path: "kb.yaml"`. A field that only one entry uses keeps its per-entry finding, without `count`. `error_count` and `warning_count` count findings, so a group counts once. Pass `ungrouped: true` (`--ungrouped`) for one finding per entry.
- `kb_get` accepts optional `outline` (`boolean`, default `false`) to return heading/block outline spans without emitting the full body (and omits the redundant top-level `spans` array from MCP `structuredContent`).
- `kb_get` accepts optional `include` (`string[]`, e.g. `["claims", "meta"]`, `["all"]`, or a `detail: true` field name) and `fields` (`string[]`, mutually exclusive with `include_fields: false`).
- `kb_orient` is strictly read-only (`readOnlyHint: true`) over MCP — it never mutates files or acquires leases (passing `claim_worker`, `claim_ttl_secs`, or `claim_durable` over MCP returns `INVALID_ARGUMENT` pointing to `queue_act(action='claim')`; CLI `orient --claim` and HTTP RPC `orient` remain supported). It accepts optional `schema_only` (`boolean`, default `false`) and `entry_type` (`string`, implies `schema_only=true`; mutually exclusive with `schema_only=false` and orient-only parameters) to return full `SchemaOutcome` including `orient_profile_details`.
- `kb_meta_list` accepts optional `view` (`"meta"` default | `"claims"`), `stale_only` (`boolean`, default `false`, also available on `op: "meta_list"` HTTP RPC) to filter returned records to stale verifications only, `stale_diff` (`boolean`, default `false`, mutually exclusive with `kind`, `stale_only`, and `view: "claims"`) with optional `record_id` (`string`) to return `MetaStaleDiffOutcome`, or `claim_outcome`, `claim_read`, and `claim_type` when `view: "claims"` to return `ClaimsOutcome` while preserving the 15-tool MCP surface (`MCP_STATIC_TOOL_COUNT = 15`).
- `kb_meta_append` exposes typed verification properties (`source_tier`, `source_hash`, `layer_hash`, `source_locator`, `source_excerpt`, `as_of`) merged into `data` (backwards-compatible with `data: {}`, rejected with `INVALID_ARGUMENT` + `did_you_mean` on non-verification kinds except `as_of` on `sweep`), plus `from_proviso` (`object`) for direct Proviso `Hit`/`VerifiedAbsence` ingestion with strict per-mode top-level and `data` key validation.
- `kb_delete` accepts optional `purge_meta` (`boolean`, default `false`) to delete `.kb/meta/<encoded-id>.jsonl` instead of retaining the append-only ledger with a deletion tombstone.
- `queue_act` accepts optional `durable` (`boolean`, default `false`, for `claim` / `pull_next`), `force` (`boolean`, default `false`, for `release` / `transition` / `park` / `unpark` / `submit` / `review`), review verdict aliases (`approve` / `request_changes` alongside canonical `approved` / `changes_requested`), `action: "commit"` (`ids`/`id`, `message`, `dry_run`, optional `kb`; requires `Capability::Admin`), and `action: "sync"` (`kb`, `embed`; requires `Capability::Read`).
- Polymorphic `queue_inspect` and `queue_act` enforce strict per-action parameter allowlists: wrong-action non-null arguments fail fast with `INVALID_ARGUMENT` and action-scoped `did_you_mean` suggestions instead of being silently ignored.
- `tools/call` responses return `{ "content": [{ "type": "text", "text": "..." }], "structuredContent": <Outcome>, "isError": false }` on success — with full, token-compact Text/Markdown projections in `content[0].text` (untruncated `kb_get` body/outline + projected fields + hashes, full `kb_section` content + `value_hash`, full budgeted `kb_orient` brief, all `kb_query` hits up to `limit` with snippets while keeping `content_hash` in `structuredContent`, and full `Schema`/`MetaStaleDiff`/`Commit`/`Sync` summaries) — or `{ "content": [{ "type": "text", "text": "<FesError JSON>" }], "isError": true }` on refusal. The text of `kb_lint` names every KB that could not be read. If none could be read, the result has `"isError": true` and the error as its text, and `structuredContent` still holds the report.
- Builds compiled with `--no-default-features` refuse `"semantic"`, `"hybrid"`, `rerank: true`, and `sync { embed: true }` with `INVALID_ARGUMENT` across CLI, HTTP `/api/v2/rpc`, and MCP.

---

## 6. HTTP Daemon Security, Sessions & Host-Op Authorization (`fes2 serve`)

- **Loopback `Host` & Exact `Origin` CSRF Guards (`403 Forbidden`):**
  - Every HTTP request must carry a loopback `Host` header (`127.0.0.1[:port]`, `localhost[:port]`, or `[::1][:port]`).
  - Whenever an `Origin` header is present, it must match `http://<bound-addr>` (case-insensitive, e.g. `http://127.0.0.1:8787`) or an origin explicitly registered via `DaemonHandle::allow_origin`. Cross-port localhost origins (`http://127.0.0.1:<other-port>`), hostname mismatches (`http://localhost:<same-port>` when bound to `127.0.0.1`), `Origin: null`, and non-loopback origins are rejected with `403`.
- **JSON Media-Type Enforcement (`415 Unsupported Media Type`):**
  - `POST /api/v2/rpc`, `POST /mcp`, and JSON-body `POST /auth/session` require a `Content-Type` header whose media type is `application/json` (case-insensitive, optional parameters such as `; charset=utf-8` accepted). Missing `Content-Type` or non-JSON types (`text/plain`, `application/x-www-form-urlencoded`) are rejected with `415`.
- **Request Bodies:**
  - Every route accepts `Content-Length` or `Transfer-Encoding: chunked`, up to 4 MiB decoded (`413`). Chunk extensions and trailers are ignored and limited to 16 KiB together. Both headers at once, a repeated one, or malformed chunks get `400`; any other transfer coding gets `501`. A body that stops arriving for 10 seconds gets `408`.
- **Ephemeral Session Exchange (`POST /auth/session`):**
  - Exchange a verified bearer token (`Authorization: Bearer <tok>`, `X-Fes2-Token`, or JSON body `{"token": "<tok>"}` with `Content-Type: application/json`) via `POST /auth/session` for an ephemeral, TTL-bounded (`3600s`) `Set-Cookie: fes2_session=<ephemeral-id>; HttpOnly; SameSite=Strict; Path=/; Max-Age=3600` response (`{"ok": true, "expires_in_secs": 3600}`).
  - `GET /auth/session` (and all non-`POST` methods) returns `405 Method Not Allowed` (`Allow: POST`) with no `Set-Cookie`.
  - Query-string tokens (`POST /auth/session?token=...`) are rejected with `400 Bad Request` and no `Set-Cookie`.
  - Presenting the raw static master token as a `fes2_session` cookie is rejected with `401 Unauthorized`; only server-minted ephemeral session IDs are accepted as cookies.
- **Server-Bound `Principal` Derivation:**
  - HTTP routes (`/api/v2/*`, `/mcp`) derive `Principal` exclusively from the verified bearer token (`serve.token` or `DaemonHandle::issue_token`) or server-side session record; caller-supplied `X-Fes2-Actor` headers are ignored and cannot escalate privileges.
  - Under policy auth (`DaemonConfig.authorizer.is_some()`), Unix socket requests pin `Principal` to `Principal::local("unix-local")` and ignore caller-supplied `wire.principal`.
- **Host-Level Filesystem Operations (`init`, `migrate`, `feedback`):**
  - `Request::Init`, `Request::Migrate`, and `Request::Feedback` require `AuthMode::Local` plus `Capability::Admin` across `"*"` and all loaded KBs. HTTP RPC/MCP callers (`AuthMode::Token`) and restricted principals are rejected with `PERMISSION_DENIED` (and CLI daemon routing bypasses the daemon for `init`, `migrate`, and `feedback`).
- **Bounded Concurrency & Backpressure (`503 Service Unavailable`):**
  - Concurrent HTTP/Unix connections are capped (`DEFAULT_MAX_CONCURRENT_CONNECTIONS = 64`) alongside SSE subscribers (`DEFAULT_MAX_SSE_SUBSCRIBERS = 32`) using RAII permits.
  - Saturated HTTP connections and SSE subscriptions return `503 Service Unavailable` with `Retry-After: 1`, `Content-Type: application/json`, and `{"error": "..."}`; saturated Unix socket connections return a canonical `RpcEnvelope` failure (`ok: false`, `error.code: "IO_ERROR"`).
- **CORS Preflight, Local Dev/Webview Origins & `SameSite=Strict` Host Alignment:**
  - `OPTIONS` preflight for validated origins returns `204 No Content` with `Access-Control-Allow-Methods: GET, POST, OPTIONS` and `Access-Control-Allow-Headers: Authorization, Content-Type, Last-Event-ID, X-Fes2-Token`; actual responses for validated origins also emit `Access-Control-Expose-Headers: X-Fes2-Api-Version, Retry-After`.
  - `--allow-origin` / `DaemonHandle::allow_origin` accepts exact loopback `http`/`https` origins (`127.0.0.1`, `localhost`, `<label>.localhost`, `[::1]`, with optional non-zero port) plus explicit local desktop webview origins (`tauri://localhost`, `app://localhost`, `capacitor://localhost`).
  - When `--bind localhost:<port>` is passed explicitly, `http://localhost:<port>` is registered as the bound origin. When an allowlisted `Origin` uses a non-HTTP webview scheme or a different loopback hostname than the daemon `Host` (e.g. `http://localhost:5173` against `Host: 127.0.0.1:8787`), `POST /auth/session` preserves `SameSite=Strict; HttpOnly` and includes an advisory `"cookie_warning"` field recommending `Authorization: Bearer` / `X-Fes2-Token` headers (or host alignment for `http://` loopback origins).
- **RFC 3986 Query String Percent-Decoding & Parameter-Pollution Guard:**
  - HTTP query string keys and values are RFC 3986 `%XX` percent-decoded into UTF-8 (preserving literal `+` characters without form-urlencoded `+`-to-space coercion). Duplicate query parameter keys, malformed `%XX` escapes, invalid UTF-8 sequences, and `%00` NUL bytes are rejected with `400 Bad Request` (and percent-encoded `?%74%6F%6B%65%6E=...` query tokens on `POST /auth/session` are likewise rejected with `400 Bad Request`).
- **Route Discovery (`GET /api/v2`) & Static Assets (`/api/v2/assets/:kb/<path>`) Envelope:**
  - `GET /api/v2` includes the active `"library"` name, `"inspector_endpoint": "/"`, `"features": { ..., "inspector": true }`, and `"kbs"` (`[{ "kb", "description"?, "read_only", "storage", "retention", "types", "orient_profiles"? }]`) strictly filtered by the authenticated principal's `Capability::Read` scope (`ReadScope`).
  - Authenticated error responses on `/api/v2/assets/*` (`400`, `403`, `404`, `405`, `409`, `413`, `500`) return the canonical `RpcEnvelope` failure shape (`{"ok": false, "error": {"code": "<ErrorCode>", "message": "...", "retryable": <bool>}}`) matching `POST /api/v2/rpc` (with `PERMISSION_DENIED` on both unauthorized and `read_only` KBs and zero host filesystem paths in HTTP bodies).
- **Surgical `fs.synced` & Normalized `lease.changed` SSE Events (`GET /api/v2/events`):**
  - External filesystem changes detected by the daemon watcher emit per-KB `fs.synced` SSE events (`{ "kb", "files_indexed", "files_removed", "changed_ids": [...], "removed_ids": [...], "changed_paths": [...], "truncated"?: true }`, capping each list at `MAX_FS_SYNC_DELTA_ITEMS = 500` and setting `"truncated": true` when capped, plus standard SSE envelope fields `seq`, `ts`, `op`, `id`, `actor` (always `"external"`), `changed_layers`), gated on live streams and `Last-Event-ID` replay by caller `Capability::Read` (`ReadScope`) so unauthorized KBs never leak IDs or paths.
  - All `lease.changed` SSE events (`queue_claim`, `queue_heartbeat`, `queue_release`, `queue_submit`, `queue_transition`, `queue_review`, `queue_pull_next`, and `orient --claim`) share a normalized payload shape containing `{ "library", "kb", "id", "action", "lease": <LeaseRecord|null>, "worker_id": <string|null> }` (preserving `"claimed": true` and `"item"` on `queue_pull_next`, and including `"verdict"`, `"from_status"`, `"to_status"`, and `"review_id"` on `queue_review`).
- **Embedded Read-Only Web Inspector (`GET /` & `fes2 serve --open`):**
  - `GET /` serves a zero-dependency, read-only local HTML/CSS/JS inspector shell containing zero embedded KB data or secrets, protected by loopback `Host`/`Origin` guards, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Cross-Origin-Opener-Policy: same-origin`, `Cross-Origin-Resource-Policy: same-origin`, `Referrer-Policy: no-referrer`, per-request CSPRNG nonce `Content-Security-Policy` (`default-src 'self'; script-src 'nonce-<hex>'; style-src 'nonce-<hex>'; connect-src 'self'; img-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`), and `textContent`-only DOM construction.
  - `fes2 serve` prints a human-readable startup banner on TTY (`--format text`) while preserving machine-parseable JSON/JSONL output under `--json` / `--jsonl` / piped stdout, and `--open` launches the local browser at the daemon's inspector URL.

---

## 7. Migration & Read-Only KB Contracts (`migrate`, `KbSchema.read_only`)

- **Read-only KB enforcement (`kb.yaml`):**
  - `read_only: true` (default `false`) marks a KB as immutable at runtime.
  - All mutating requests targeting a read-only KB (`create`, `patch`, `delete`, `claim`, `release`, `transition`, `annotate`, `meta_resolve`, `schema_evolve`) fail with `PERMISSION_DENIED`.
- **Fail-closed `--in-place` migration:**
  - `migrate --in-place` without `--force` fails with `CONFLICT` when the source directory is dirty, is not inside a git work tree, or is gitignored inside a parent git repository.
- **Lossless meta merge & skipped accounting (`MigrateOutcome`):**
  - Re-running `migrate` merges `.kb/meta/<encoded-id>.jsonl` idempotently by deterministic record ID and content fingerprint, preserving hand-authored destination records and merging newly added source records on `--out --force`.
  - Unparseable files and `--max-entries`-excluded files are reported in `skipped` and `warnings`; unparseable files are also copied verbatim into `--out` so non-migrated files never vanish silently.

---

## 8. Queue Claim Gates, Lease Ownership, Durable Claims & Fail-Closed Cache (`queue_*`, `orient --claim`)

- **Protocol Binding & Claim Gates (`PROTOCOL_NOT_BOUND`, `TRANSITION_DENIED`, `VALIDATION_FAILED`):**
  - `queue claim`, `queue release`, `queue heartbeat`, `queue transition`, `queue submit`, `queue review`, `queue park`, and `orient --claim` require the target entry's `TypeSpec` to bind `protocols.claimable`; otherwise they fail closed with `PROTOCOL_NOT_BOUND` (exit code `1`).
  - Both `queue claim` and `orient --claim` enforce `claimable` readiness gates before leasing: settled states (`TypeSpec::effective_settled_states`, derived from `state_machine.settled` or default `done`/`wont_do`/`retired`) and non-dispatchable states (outside `dispatchable_states`) are refused with `TRANSITION_DENIED` (exit code `1`); `parked_awaiting`, unresolved `blocked_by` / `depends_on`, and unsatisfied `board.gates.ready` (such as `has_section:<Heading>`) are refused with `VALIDATION_FAILED` (exit code `1`).
- **Owner-Checked Lease Mutations & Idempotent Same-Holder Re-Claim (`LEASE_HELD`):**
  - `queue release`, `queue transition`, `queue park`, and `queue submit` verify that the caller's `--worker` / `worker_id` (falling back to the authenticated principal actor) matches any active WAL or durable lease holder; non-holders are refused with `LEASE_HELD` (exit code `4`) unless `force: true` (`--force`) is explicitly passed. `queue heartbeat` refuses settled entries (`TRANSITION_DENIED`), requires `--worker` / `worker_id` to match the active WAL or durable lease holder (`LEASE_HELD`, exit code `4`, with no `--force` override), and re-establishes the WAL lease cleanly if the matching durable holder heartbeats after a cache wipe.
  - Re-claiming an entry already leased by the same `worker_id` is idempotent while the entry remains in a dispatchable or `effective_in_progress_state` (and unparked): it extends the active lease TTL while preserving `claimed_at` and `run_id`, returning `action: "renewed"` (whereas a different worker racing the claim receives `LEASE_HELD`, exit code `4`).
- **Canonical KB-Root Shared Lease Store & Fail-Closed Cache Dir (`IO_ERROR`):**
  - Cache directory resolution (`override_dir` > `$FES2_CACHE_DIR` > `$XDG_CACHE_HOME/fes2` > `$HOME/.cache/fes2`) verifies directory creation and writability and **fails closed** with `IO_ERROR` (exit code `3`, naming `FES2_CACHE_DIR` in its suggestion) instead of silently falling back to `/tmp/fes2-cache`.
  - Active ephemeral leases (`write_through: false`) are stored strictly in `<cache_dir>/leases.db` keyed by `(kb_root_key, id)` where `kb_root_key = blake3(canonical_kb_root)`, so distinct libraries or aliases sharing the **same** cache directory share lease contention; **ephemeral leases are single-host / single-`FES2_CACHE_DIR` only**.
  - Every lease record has `scope`: `"local_cache"` (only this machine's lease store) or `"durable"` (also recorded in the KB's files). `queue claim`, `queue pull-next`, `queue board`, and `orient --claim` replies add `warnings` (`string[]`, omitted when empty) when a KB with a Git remote has a `local_cache` lease in the reply, because other machines can then claim the same entry.
- **Write-Through & Durable Claims (`write_through: true` in `kb.yaml`, `durable` / `--durable`, `claim_durable`):**
  - Enabling `protocols.claimable.write_through: true` in `kb.yaml` (or passing `durable: true` on `queue claim` / `queue pull-next` or `claim_durable: true` / `--durable` alongside `--claim` on `orient`) serializes competing workers through the KB's on-disk `.kb/.write.lock` (`KbWriteLock`), re-reads live entry bytes under the lock, refuses already-claimed entries across distinct `FES2_CACHE_DIR` caches with `LEASE_HELD` (exit code `4`, naming the active holder), and atomically CAS-patches `status` -> `claimed_state` (`effective_in_progress_state`) and `assignee` -> `worker_id` plus a structured `.kb/meta/` `work_log` record (`data.durable_claim` with `expires_at`). Passing `--durable` on `orient` without `--claim` (or blank `--claim ""` / `claim_worker: "   "`) fails with `INVALID_ARGUMENT` (exit code `2`).
  - Write-through / durable claims survive full cache deletion/rebuild, coordinate cleanly with v1 frontmatter readers and multi-sandbox workers with separate `FES2_CACHE_DIR` paths, and restore `release_state` (defaulting to the first allowed dispatchable state) while clearing `assignee` on `queue release` or `queue park`. When `allow_reclaim_in_progress: true` or `in_progress` is listed in `claimable_states`, unclaimed v1 `in_progress` entries (empty `assignee`) and expired write-through claims (`expires_at <= now`) are cleanly reclaimable; `queue heartbeat` refreshes both the WAL lease and `.kb/meta/` expiry.
  - Per-KB `protocols.claimable.default_ttl_secs` overrides the built-in `1800`s default whenever `--ttl` / `ttl_secs` is omitted or `null`, while any explicit `ttl_secs` overrides the KB default.
- **Declarative Dispatch Rules (`queue ready`, `queue pull-next`, `queue retest-due`, `queue claim`, `orient --claim`):**
  - `protocols.claimable` supports `exclude_id_prefixes`, `exclude_types` (matching `type` or `kind`), `exclude_assignees` (supporting exact and `*`/`?` glob wildcards such as `conductor:*` and `*-conductor:*`), `exclude_if_present` (excluding non-null/non-empty/non-`false` values), `exclude_fields`, and `exclude_blocked` (default `true`). All rules apply consistently across `queue ready`, `queue pull-next`, `queue retest-due` (`--undated` skips only `parked_awaiting` from `exclude_if_present`), `queue check-ready`, `queue claim`, and `orient --claim`.

---

## 9. Epistemic Summary, Policy & `ReadScope` Redaction (`ADR-0008`, `ADR-0010`)

Entries returned by `get`, `orient`, `meta list`/`verify`/`resolve`, and epistemic summaries computed for `query`, `neighbors`, `lint`, and `queue` carry a truth-functional `EpistemicSummary`:

```json
{
  "state": "compromised",
  "verified_anchors": 0,
  "stale_anchors": 0,
  "negative_sweeps": 0,
  "open_challenges": 0,
  "compromised_premises": [
    {
      "kb": "<restricted>",
      "id": "<restricted>",
      "state": "refuted",
      "reason": "restricted premise is compromised"
    }
  ]
}
```

- Empty `supported_by`, `contradicted_by`, and `compromised_premises` lists are omitted from JSON.
- **`ReadScope` redaction (`<restricted>`):**
  - Incoming `supports` and `contradicts` edges from out-of-scope KBs (or routed `via` an out-of-scope connective entry) are excluded from `supported_by`, `contradicted_by`, and `state`.
  - Transitive `depends_on` traversal preserves truth-functional `compromised` taint across out-of-scope KBs without leaking restricted KB names, entry IDs, or failure reasons: restricted compromised premises are deduplicated per failure `EpistemicState` and emitted with `kb: "<restricted>"`, `id: "<restricted>"`, and `reason: "restricted premise is compromised"`. Missing out-of-scope `depends_on` targets are not surfaced as broken-link probes.
- **Policy & edge enforcement (`kb.yaml` `epistemic:`):**
  - Frontmatter `status: supported` never self-promotes an entry; `supported` requires at least one active incoming `supports` edge or corroborating sweep.
  - Sources (or connective `via` nodes) whose `status` is `refuted`, `retracted`, or `rejected` deactivate their outgoing `supports`/`contradicts`/`depends_on` edges.
  - A `verification` record promotes an entry to `verified` only when it has a positive verdict (`verified` or omitted), non-empty provenance (`source_ref` or `source_hash`), a non-Tier-3 `source_tier` (`1A`, `1B`, or `2`), and does not cite an internal KB handle (`kb:<id>` or `<known-kb>:<id>`) unless `epistemic.allow_kb_self_citation: true`.
  - When `epistemic.require_primary_tier: true`, `meta verify`/`meta_append` requires an explicit `source_tier` (`1A`, `1B`, or `2`) with a non-empty `--source` and rejects untiered or sourceless verifications with `VALIDATION_FAILED`, and the index/protocol evaluator likewise refuses to promote them.
