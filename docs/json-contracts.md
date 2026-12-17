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
- CLI exit code categories:
  - `0`: success (`Outcome`)
  - `1`: domain refusal (`NOT_FOUND`, `DUPLICATE_ID`, `VALIDATION_FAILED`, `TRANSITION_DENIED`, `CONFLICT`, `TRUNCATED_READ_WRITE_REFUSED`, `UNSAFE_YAML_CONSTRUCT`, `SCHEMA_MISMATCH`, `LIBRARY_TRUST_VIOLATION`, `OUTSIDE_KB_ROOT`, `KB_NOT_FOUND`, `PERMISSION_DENIED`)
  - `2`: usage error (`INVALID_ARGUMENT`)
  - `3`: operational error (`IO_ERROR`, `INDEX_ERROR`)
  - `4`: claim race lost (`LEASE_HELD`)

---

## 2. HTTP `/api/v2/rpc` & Unix Socket `RpcEnvelope`

Requests use tagged `{"op": "<snake_case>", "params": { ... }}` JSON:

- **Query (`op: "query"`):**
  - `mode`: `"lexical"` (default) | `"semantic"` | `"hybrid"`
  - `rerank`: `boolean` (default `false`; ignored when `text` is absent or blank)
  - `where_clauses` (alias `where`), `kbs`, `entry_type`, `entry_types`, `tag`, `tags`, `epistemic_filter`, `group_by`, `sort`, `since`, `until`, `include_fields`, `fields`, `limit` (`25`), `offset` (`0`)
- **Sync (`op: "sync"`):**
  - `kb`: optional string (omit to sync all authorized KBs)
  - `embed`: `boolean` (default `false`; incrementally populates `idx_vec_chunk`)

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
- `match_basis`: includes `"fts5_bm25"` (`lexical`/`hybrid`), `"semantic_cosine"` (`semantic`/`hybrid`), `"rrf_fusion"` (`hybrid`), `"cross_encoder_rerank"` (`rerank: true`), `"structured_facets"`, `"protocol_projections"`, and `"graph_traversal"` as applicable.
- `unreadable_kbs`: `[{ "kb": "...", "path": "...", "error_code": "PERMISSION_DENIED", "reason": "..." }]` (omitted when empty; strictly filtered by `ReadScope`).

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
  "value_hash": "blake3:...",
  "content": "First wrapped line\nsecond middle line\nthird closing line. ^para-1\n"
}
```

- For `block:^<id>` selectors, `start_line..=end_line` spans the full enclosing Markdown block (multi-line paragraph, blockquote, table, list item for trailing `^id`, whole list or immediately preceding fenced code block for standalone `^id`), not only the marker line. `get` (`spans`) emits the same 1-based `start_line`/`end_line` range.
- `value_hash` for `block:^<id>` strips the trailing or standalone `^<id>` marker and collapses ASCII whitespace (`' '`, `'\t'`, `'\r'`, `'\n'`) before hashing with `blake3`, so pure line-wrap reflows or LF/CRLF changes preserve the hash while edits anywhere inside the block mark verifications `stale`.
- Inline math expressions such as `x ^2`, `10 ^6`, `x ^-1`, and `a^b` (and any `^id` inside backtick or tilde code fences, including 4-backtick/tilde nested fences) are never parsed as `^block-id` anchors.

### `Patch` (`patch`, `kb_patch`)

- **Full-block `--replace-block` / `replace_block`:** Replaces the entire multi-line block span (`start_line..=end_line`), normalizing payload newlines to the file's detected LF/CRLF ending, preserving trailing vs. standalone `^block-id` placement (unless the payload already ends with `^<id>`), and leaving zero orphan lines.
- **Comment- & indent-preserving list `--append`:** Appending to an existing block sequence preserves existing indentation (0, 2, 4+ spaces) and header/interior/inline/trailing comments; column-0 `# comment: colon` lines inside indented blocks or lists never truncate key spans.
- **Patch-scoped legacy validation:** Unlike `create` (which enforces strict whole-entry schema validation), `patch` validates only caller-touched frontmatter fields (`set`, `append`, `remove`, `unset`) and state requirements relevant to touched fields or transitioned states. Legacy entries carrying pre-existing undeclared fields, legacy enum values, missing newly-required fields, or undeclared legacy `type`s can be patched on unrelated fields/tags/body blocks or cleaned up via `--unset`, while caller-introduced undeclared fields, invalid values on touched declared fields, missing required fields on touched keys, or disallowed `state_machine` transitions are still strictly rejected (`VALIDATION_FAILED` / `TRANSITION_DENIED`).

---

## 5. MCP Tool Contract (`tools/call`)

MCP preserves the static 15-tool surface (`ADR-0003`):

- `kb_query` accepts `mode` (`"lexical" | "semantic" | "hybrid"`) and `rerank` (`boolean`).
- `tools/call` responses return `{ "content": [{ "type": "text", "text": "..." }], "structuredContent": <Outcome>, "isError": false }` on success, or `{ "content": [{ "type": "text", "text": "<FesError JSON>" }], "isError": true }` on refusal.
- Builds compiled with `--no-default-features` refuse `"semantic"`, `"hybrid"`, `rerank: true`, and `sync { embed: true }` with `INVALID_ARGUMENT` across CLI, HTTP `/api/v2/rpc`, and MCP.
