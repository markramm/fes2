# FeS2 Architecture Overview

FeS2 (`fes2` / `fes`) is a headless, local-first knowledge engine compiled as a single Rust binary. This guide summarizes the workspace crate DAG, storage tiers, byte-preserving patcher, truth-functional epistemic lattice, authorization seams, and transport surfaces. For the twelve governing principles, see [`kb/design.md`](../kb/design.md) and [`kb/adrs/`](../kb/adrs/).

---

## 1. Strict 6-Crate Workspace DAG (`ADR-0006`)

Dependencies flow strictly upward from leaf models to thin transport surfaces, enforced by `Cargo.toml` boundaries and zero-mock integration tests:

```text
                       ┌───────────────────┐
                       │       fes2        │  CLI (`fes2`/`fes`), `batch`, `fes2 serve`
                       │                   │  (HTTP/SSE/Unix + /mcp), stdio 15-tool MCP
                       └────┬─────────┬────┘
                            │         │
                            ▼         │
                       ┌────────────┐ │
                       │ fes2-engine│ │  Library containment, flock, CAS dispatch,
                       └──┬──┬──┬──┬┘ │  orient, queue, commit, lint, migrate, Authorizer
                          │  │  │  │  │
               ┌──────────┘  │  │  └──┼──────────┐
               ▼             │  │     │          ▼
        ┌────────────┐       │  │     │   ┌────────────────┐
        │ fes2-index │───────┼──┼─────┼──▶│ fes2-protocols │
        └─────┬───┬──┘       │  │     │   └────┬──────┬────┘
              │   │          │  │     │        │      │
              │   ▼          ▼  │     │        ▼      │
              │ ┌────────────┐  │     │               │
              │ │ fes2-patch │◀─┼─────┼───────────────┘
              │ └──────┬─────┘  │     │
              ▼        ▼        ▼     ▼
              ┌─────────────────────────┐
              │       fes2-model        │  Pure domain types, kb.yaml v2 parser,
              └─────────────────────────┘  Request/Outcome/FesError contracts
```

| Crate | Direct Workspace Dependencies | Responsibilities |
| :--- | :--- | :--- |
| **`fes2-model`** | *(none — leaf crate)* | Pure domain structs, `kb.yaml` v2 schema & protocol descriptors, `Request`/`Outcome`/`FesError`, `WhereClause` AST, `EpistemicState`, `Principal`, `Capability`. |
| **`fes2-patch`** | `fes2-model` | Byte-preserving YAML frontmatter + Markdown section/block patcher, YAML 1.1/1.2 hazard quoting, `blake3` CAS hashes and `sha256` meta anchor `value_hash` computation, multi-line `^block-id` spans. |
| **`fes2-protocols`** | `fes2-model`, `fes2-patch` | Compiled Rust protocols (`temporal`, `locatable`, `quantifiable`/`financial`, `identifiable`, `claimable`, `verifiable`, `connective`, `synthesizing`), typed row projections, and gate validators. |
| **`fes2-index`** | `fes2-model`, `fes2-patch`, `fes2-protocols` | Disposable SQLite WAL cache: 8-column FTS5 (`idx_fts`), dynamic `idx_field_*`, protocol projection tables + `idx_location_rtree`, unified `idx_edge`, `idx_vec_chunk` passage embeddings + lazy ONNX `fastembed`, `QueryPlanner`, and `ReadScope` filtering. |
| **`fes2-engine`** | `fes2-model`, `fes2-patch`, `fes2-protocols`, `fes2-index` | Single `Engine::execute(Request, Principal)` chokepoint, `.fes2-library.toml` containment & trust, per-KB `flock`, shared `<cache_dir>/leases.db`, role `orient`, `queue`, path-scoped `commit`, `lint`, `migrate`, `Authorizer`/`ScopedLibrary`. |
| **`fes2`** (the surfaces) | `fes2-engine`, `fes2-model` | Thin transport adapters with zero business logic: `fes2`/`fes` CLI, `batch`, loopback `fes2 serve` (HTTP `/api/v2/rpc`, SSE, Streamable HTTP `/mcp`, Unix socket), static 15-tool stdio MCP, `proviso` ingest adapter, `mcp-setup`, `skill install`. |

A seventh crate, [`fes2-conformance`](../crates/fes2-conformance/README.md), stands outside this DAG. It grades any tool, FeS2 included, against the shared KB format conformance suite. It depends on no `fes2` crate and none depends on it, so a FeS2 bug cannot pass its own test.

---

## 2. Three-Tier Storage Model (`ADR-0001`, `ADR-0009`)

1. **Canonical Markdown entries (`<kb>/**/*.md`, in Git):**
   - Plain Markdown prose with slim YAML frontmatter (`id`, `title`, `type`, optional `summary`, `tags`, `aliases`, plus domain fields declared in `kb.yaml`).
   - `README.md`, in any folder and any letter case, is never an entry. Exclude other non-entry files, such as exports, with top-level `ignore_globs` in `kb.yaml`.
   - A file with no `id:` is identified by its KB-relative path without `.md`, letter case kept (`Notes/My_Note.md` is `Notes/My_Note`). A path segment that cannot be an id, such as one with a space, or that a link could not name, such as one with `:` or `#`, is slugified.
2. **Append-only companion ledger (`<kb>/.kb/meta/<encoded-id>.jsonl`, in Git):**
   - Holds metadata *about* entries: hash-anchored `verification` records, `sweep` coverage/absence records, adversarial `challenge` and resolution records, `work_log`, `pass_log`, `review`, `absorption`, `comment`, and deletion tombstones.
   - One JSONL file per entry eliminates cross-entry Git merge conflicts and keeps `.md` frontmatter readable in any editor.
3. **Disposable derived SQLite WAL cache (outside Git):**
   - Stored under `$FES2_CACHE_DIR`, `$XDG_CACHE_HOME/fes2/`, or `~/.cache/fes2/` (failing closed with `IO_ERROR` if unwritable; never silently falling back to `/tmp`).
   - Rebuilt deterministically from disk via stat-based incremental sync on every direct CLI read (with a `blake3(kb.yaml)` schema stamp).
   - Houses:
     - **FTS5 full-text index (`idx_fts`):** 8 columns (`kb`, `id`, `title`, `summary`, `tags_text`, `body_text`, `aliases_text`, `identifiers_text`) supporting exact phrases, prefix wildcards, and boolean operators.
     - **Dynamic facets (`idx_field_*`) & Protocol tables (`ADR-0007`):** `idx_temporal`, `idx_location` + `idx_location_rtree` (antimeridian-safe Haversine), `idx_quantity` (unit-partitioned summable aggregations), `idx_identifier`, `idx_alias`, `idx_hub_spoke`, `idx_verification`.
     - **Unified graph (`idx_edge`):** Consolidates typed `ref`/`ref_list` fields, reified `connective` hyperedges (`via_kb`, `via_id`), Markdown `[[wikilinks]]`, and relative Markdown links (`[text](../other.md)`, stored by target path and resolved to the entry at that path when read) with `tree`/`dag`/`network`/`symmetric` topology lint and bounded BFS / Tarjan SCC `graph.*` predicates. A BFS walk visits at most 50,000 entries; one that leaves any out sets `graph_truncated` on the result.
     - **Semantic vectors (`idx_vec_chunk`):** Opt-in passage chunks embedded by `fes sync --embed` (`AllMiniLML6V2Q`, cached in `$FES2_MODEL_CACHE_DIR` or `~/.cache/fes2/models/`), queried with exact pure-Rust cosine scan, RRF hybrid fusion, and optional `--rerank` cross-encoder rescoring.
     - **Shared WAL lease store (`<cache_dir>/leases.db`):** Ephemeral worker claim leases keyed by `(blake3(kb_root), id)`, where a linked Git worktree uses the main checkout's KB path. Library aliases and worktrees of the same KB therefore share contention without dirtying `.md` files in Git.

### Which edits sync sees

`fes sync`, and the sync that commands run by themselves, read a file again when:

- its size or modification time differs from what the index stored, in either direction, so a file replaced by an older one is seen; or
- its content differs, for a file that was modified just before it was indexed. Two writes that close together can get the same timestamp, so FeS2 also stores a content hash for such a file. "Just before" is 0.1 seconds, or 3 seconds when the timestamp is in whole seconds, as on filesystems that store nothing finer. Git has the same rule for "racily clean" files.

Entries, `.kb/meta/` ledgers and the artifact manifest all follow this rule. `fes serve` follows it too, but syncs shortly after a file event and on a timer instead of on each read.

`kb.yaml` is compared by content, and a change re-indexes the whole KB. A running `fes mcp` reads it only at startup, so restart it after editing `kb.yaml`.

Sync misses an edit when the size stays the same, the modification time is exactly the stored one, and FeS2 holds no hash for the file: its time was no longer recent when it was indexed, or a later sync found the time old enough to trust and dropped the hash. It can happen when:

- a tool gives new content the same time as the old: `cp -p`, unpacking an archive, `touch -r`, or `rsync -t` with `-c` or `-I` (without them, `rsync` skips such a file);
- the clock of a network filesystem runs behind the local one, so a new file already looks old, and the file is edited twice within one tick.

The index then keeps the old content. To fix one file, `touch` it. To be sure of all of them, rebuild the index: stop `fes serve` and `fes mcp`, delete the `cache_db_path` file that `fes health` prints, and run `fes sync`. Embeddings and the change log are not rebuilt from the files; `fes sync --embed` makes the embeddings again.

---

## 3. Byte-Preserving CAS Patcher (`fes2-patch`)

FeS2 never deserializes an existing `.md` file into a struct and re-emits YAML. Every mutation (`patch`, `link`, `queue transition|submit|review|park`, `migrate` declared `meta_fields:` extract & `--inline`):

- Acquires a per-KB advisory lock (`flock`) and validates whole-file `blake3` `content_hash` (`--expect-hash`), refusing concurrent edits with retryable `CONFLICT`.
- Preserves untouched lines, blank lines, key order, indentation (0/2/4+ spaces), and inline/header/trailing YAML comments byte-for-byte.
- Quotes YAML 1.1/1.2 ambiguous scalars (`"yes"`, `"no"`, `"on"`, leading-zero strings like `"0005"`, colons, `#`) and refuses unsafe YAML constructs (anchors/aliases, flow root mappings) untouched.
- Resolves `^block-id` selectors across the full enclosing Markdown block (multi-line paragraphs, blockquotes, lists, tables, fenced code blocks) while ignoring inline math (`x ^2`) and code fences.
- Applies **patch-scoped legacy validation** on `patch` (strict whole-entry validation on `create`, caller-touched field/state validation on `patch`) so legacy entries can be edited incrementally without forced big-bang rewrites.

---

## 4. Truth-Functional Epistemic Lattice (`ADR-0008`)

Every entry's computed `EpistemicState` evaluates dynamically from disk hashes, `.kb/meta/`, and `idx_edge` in strict precedence order:

```text
refuted  >  contested  >  stale  >  compromised  >  verified  >  supported  >  unverified
```

- **Double-ended anchoring:** Verifications bind to a claim selector (`entry`, `field:<name>`, `^block-id`, `#heading`, or normalized `quote`) via `sha256` `value_hash` (with read-only verification of historical `blake3:` records) and to external primary provenance (`source_tier` in `1A`/`1B`/`2`, `source_ref`, optional `source_hash`, `layer_hash`, `source_locator`, `source_excerpt`, `as_of`). Editing verified text automatically marks only affected anchors `stale`.
- **Anti-laundering & primary-source policy:** Internal KB handles (`kb:<id>`) and Tier `3` commentary alone never promote an entry to `verified` (unless `epistemic.allow_kb_self_citation: true`). When `epistemic.require_primary_tier: true`, write and index paths both require explicit `1A`/`1B`/`2` tiering. Frontmatter `status: supported` never self-promotes without active supporting edges or corroborating sweeps.
- **Transitive `depends_on` propagation:** If any transitive premise is `refuted`, `contested`, or `stale`, downstream entries compute `compromised` with causal `compromised_premises` attribution (redacted to `<restricted>` across unauthorized KB boundaries).

---

## 5. Authorization-First Seams (`ADR-0010`)

Collection-level isolation is built into the engine and index core rather than bolted onto HTTP middleware:

- **Verb-scoped `Capability` enum:** `read`, `claim`, `meta:append`, `write`, `transition:approve`, `admin` — routed through `Authorizer` and `ScopedLibrary` (`AllowAllAuthorizer` by default in local CLI mode; `read_only: true` enforced in `kb.yaml`; config-driven `PolicyAuthorizer` planned).
- **Mandatory `ReadScope`:** Every SQLite read (`idx_fts`, `idx_field_*`, `idx_location` + `idx_location_rtree`, `idx_quantity`, `idx_temporal`, `idx_verification`, multi-hop `idx_edge` over `src_kb`/`dst_kb`/`via_kb`, `compute_epistemic_summary`, and `SseEvent.kb`) requires an explicit `ReadScope`.
- **Host-op isolation:** Filesystem-level operations (`init`, `migrate`, `feedback`) require `AuthMode::Local` + `Capability::Admin` and are rejected over HTTP RPC/MCP (`PERMISSION_DENIED`).

---

## 6. Surfaces & Daemon Topology (`ADR-0003`, `ADR-0009`)

All surfaces adapt a single `Engine::execute(Request, Principal)` chokepoint and map exhaustively from `FesError` (see [`docs/json-contracts.md`](json-contracts.md)):

| Surface | Transport | Best For |
| :--- | :--- | :--- |
| **CLI (`fes` / `fes2`)** | Direct SQLite WAL or Unix socket fast-path (`FES2_DAEMON_SOCKET`) | Interactive use, shell piping (`--ids`, `--jsonl`, auto-JSON when piped), single-session `fes batch`, path-scoped `fes commit` |
| **Persistent Daemon (`fes2 serve`)** | Loopback HTTP (`127.0.0.1` / `::1`) + optional `0600` Unix socket | Shared warm `EngineSession`, `POST /api/v2/rpc`, live `GET /api/v2/events?kb=<name>` SSE, Streamable HTTP `POST /mcp`, browser `POST /auth/session` ephemeral `HttpOnly; SameSite=Strict` cookies |
| **Static 15-Tool MCP (`fes2 mcp` or `POST /mcp`)** | Stdio JSON-RPC 2.0 or Streamable HTTP | MCP-native AI clients (Claude Desktop, Claude Code, Cursor, Codex, Antigravity) with static `readOnlyHint`/`destructiveHint` annotations |
