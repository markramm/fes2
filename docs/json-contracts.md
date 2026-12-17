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

## 4. MCP Tool Contract (`tools/call`)

MCP preserves the static 15-tool surface (`ADR-0003`):

- `kb_query` accepts `mode` (`"lexical" | "semantic" | "hybrid"`) and `rerank` (`boolean`).
- `tools/call` responses return `{ "content": [{ "type": "text", "text": "..." }], "structuredContent": <Outcome>, "isError": false }` on success, or `{ "content": [{ "type": "text", "text": "<FesError JSON>" }], "isError": true }` on refusal.
- Builds compiled with `--no-default-features` refuse `"semantic"`, `"hybrid"`, `rerank: true`, and `sync { embed: true }` with `INVALID_ARGUMENT` across CLI, HTTP `/api/v2/rpc`, and MCP.

---

## 5. Migration & Read-Only KB Contracts (`migrate`, `KbSchema.read_only`)

- **Read-only KB enforcement (`kb.yaml`):**
  - `read_only: true` (default `false`) marks a KB as immutable at runtime.
  - All mutating requests targeting a read-only KB (`create`, `patch`, `delete`, `claim`, `release`, `transition`, `annotate`, `meta_resolve`, `schema_evolve`) fail with `PERMISSION_DENIED`.
- **Fail-closed `--in-place` migration:**
  - `migrate --in-place` without `--force` fails with `CONFLICT` when the source directory is dirty, is not inside a git work tree, or is gitignored inside a parent git repository.
- **Lossless meta merge & skipped accounting (`MigrateOutcome`):**
  - Re-running `migrate` merges `.kb/meta/<encoded-id>.jsonl` idempotently by deterministic record ID and content fingerprint, preserving hand-authored destination records and merging newly added source records on `--out --force`.
  - Unparseable files and `--max-entries`-excluded files are reported in `skipped` and `warnings`; unparseable files are also copied verbatim into `--out` so non-migrated files never vanish silently.
