# v1-to-FeS2 Cutover Plan & Imperative Extension Boundaries

This document records the settled cutover strategy from legacy Pyrite v1 knowledge bases to native **FeS2** (`fes2` / `fes`), the concrete cutover checklist and rollback criteria, and the clean FeS2-native equivalents and external adapter boundaries for imperative legacy v1 plugin behaviors that declarative `kb.yaml` v2 intentionally omits.

For day-one installation, shadow workspace setup, and daily workflows, see [`docs/shadow-trial.md`](shadow-trial.md). For wire JSON envelopes, exit codes, and daemon security contracts, see [`docs/json-contracts.md`](json-contracts.md).

---

## 1. Settled Decision: Native Cutover (No v1 Compatibility Shim)

Downstream consumers, agent skill suites, and operator UIs cut over **directly to native FeS2 CLI (`fes2` / `fes`), HTTP `/api/v2/rpc` + SSE, and static 15-tool MCP contracts**. No opt-in v1 CLI or MCP compatibility facade will be built.

**Rationale:**
- **Single wire & flag contract:** Maintaining a v1 emulation layer (`search`, `list-entries`, `task *`, `backlinks`, `qa`, `index sync` no-op with legacy JSON shapes) would double the public surface and contradict `ADR-0003` (static thin transport adapters) and `ADR-0006` (anti-sprawl guardrails).
- **No lossy translation of v2 guarantees:** FeS2's core improvements—whole-file `blake3` CAS (`--expect-hash`), ephemeral SQLite WAL claim leases, `.kb/meta/<encoded-id>.jsonl` hash-anchored verifications, role-profiled `orient`, and epistemic search verdicts (`match_verdict`, `searched`, `not_searched`)—cannot be faithfully expressed behind legacy v1 JSON shapes without stripping safety signals.
- **Low-risk incremental migration without a shim:** `fes migrate` supports dry-run unified diffs and side-by-side shadow workspaces (`--out`), `fes kb import-v1` imports legacy multi-KB registries atomically, and `fes patch` uses patch-scoped legacy validation so untouched pre-existing legacy fields do not block edits during incremental cleanup.

### Legacy v1 to Native FeS2 Quick Reference

| Legacy v1 Command / Concept | Native FeS2 Equivalent | Notes |
| :--- | :--- | :--- |
| `config.yaml` multi-KB registry | `fes kb import-v1 <config.yaml> [--library <lib>] [--dry-run]` | Writes `~/.config/fes2/config.toml` atomically; switch libraries via `FES2_LIBRARY=<lib>`. |
| `search "<q>"` | `fes query "<q>" [--mode lexical\|semantic\|hybrid]` (`fes search` alias) | Returns `QueryOutcome` with `match_verdict`, `total`, `hits`, `searched`, `not_searched`, `facets`. |
| `list-entries` | `fes query --where <expr> --sort <field> [--jsonl \| --ids]` | Pure filtered query sets `match_verdict: "filtered"` (exit `0` even on `0` hits). |
| `task list \| claim \| update \| create \| get` | `fes queue ready \| board \| claim \| transition \| submit \| review \| park`, `fes create`, `fes get` | Claims use ephemeral WAL leases (no `.md` dirtying); `orient <profile> <id> --claim` is atomic. |
| `backlinks <id>` | `fes neighbors <id> --direction in` (`fes links` alias) | Returns typed outgoing/incoming edges, inverse relations, and neighbor epistemic states. |
| `qa` | `fes lint [--rule <rule>] [--summary]` | Checks schema, paths, duplicates, broken links (classified), topology, and epistemic staleness. |
| `index sync` | Automatic on read; `fes sync [--embed]` | Incremental stat-based sync runs before reads; `--embed` computes passage vectors lazily. |
| Per-entry frontmatter logs | `fes meta list \| log \| verify \| sweep \| challenge \| resolve` | Stored in `.kb/meta/<encoded-id>.jsonl` outside YAML frontmatter (`ADR-0001`). |
| In-process Python plugins | Declarative `kb.yaml` v2 (`fields`, `relations`, `state_machine`, `state_requirements`, `protocols`, `orient_profiles`) + external adapters (§3) | Zero in-process code plugins (`ADR-0002`). |

---

## 2. Cutover Checklist & Consumer Verification Plan

Execute cutover in four discrete phases on a clean Git working tree so every step is diff-reviewable and reversible.

### Phase 0: Pre-Flight Registry & Shadow Workspace
1. Install `fes2` and `fes` onto `PATH` (`cargo install --path crates/fes2-surfaces`) and verify `fes --version`.
2. Preview and import the legacy multi-KB registry into a dedicated `shadow` library profile:
   ```bash
   fes kb import-v1 path/to/config.yaml --library shadow --dry-run
   ```
3. For each KB, declare any non-entry auxiliary files (`**/README*.md`, generated datasets, sidecar docs) in `ignore_globs` so `sync`, `lint`, `orient`, and `migrate` treat them consistently.
4. Preview one-off legacy cleanup or declared `meta_fields:` extraction diffs without modifying source files, then materialize into a shadow copy:
   ```bash
   python3 scripts/fes2-legacy-tools.py pin-ids /path/to/src-kb --dry-run
   python3 scripts/fes2-legacy-tools.py propose-meta-fields /path/to/src-kb
   fes migrate /path/to/src-kb --out /path/to/shadow-kb --dry-run
   fes migrate /path/to/src-kb --out /path/to/shadow-kb
   ```
   For multi-KB libraries with bare cross-KB `[[wikilink]]` references, run `python3 scripts/fes2-legacy-tools.py qualify-cross-kb-links /path/to/library --dry-run` before materializing `--out` or `--in-place`. (FeS2 opens Format-1 and schema-less KBs in place with zero migration required; declare `aliases:` on types in `kb.yaml` instead of rewriting legacy type spellings.)
5. Register shadow KB paths under `[libraries.shadow]` (or `fes kb add <kb> <path> --library shadow`) and mark reference/archive KBs `read_only: true` in `kb.yaml`.

### Phase 1: Schema, Data & Retrieval Parity Checks
Run against `FES2_LIBRARY=shadow`:
1. **Zero-loss & meta ledger audit:** Confirm `fes migrate` reports zero unexpected `skipped` entries, all declared `meta_fields:` moved cleanly into `.kb/meta/<encoded-id>.jsonl` (and round-trip cleanly via `fes migrate --inline`), and untouched `.md` bodies/comments/line endings match byte-for-byte.
2. **Health & schema:** `FES2_LIBRARY=shadow fes health` and `FES2_LIBRARY=shadow fes orient` confirm every expected KB, type, protocol, and `orient_profile` loads cleanly (`unreadable_kbs: []`).
3. **Lint cleanliness:** `FES2_LIBRARY=shadow fes lint` exits `0` with `0` `schema_validation`, `corrupt_meta`, `duplicate_id`, and `relation_topology` errors; inspect `fes lint --rule broken_link --summary` for any remaining unqualified or missing links.
4. **Queue & query parity:** Compare `fes queue ready --json`, `fes queue board --json`, and core filtered `fes query --where ... --json` hit sets against pre-cutover baseline snapshots; verify latency and exact `total` counts.
5. **Optional semantic retrieval:** If consumers use `--mode hybrid` or `--mode semantic`, run `FES2_LIBRARY=shadow fes sync --embed` and verify `not_searched` reports zero unembedded KBs.

### Phase 2: Downstream Consumer Lockstep Update & Test Plan
Update all consumers against `FES2_LIBRARY=shadow` before switching production:
1. **Agent skill suites & prompt harnesses:**
   - Install bundled FeS2 skills (`fes skill install --target claude|codex|cursor|antigravity|pi`) and generate `.mcp.json` (`fes mcp-setup --project` or `--no-cwd`).
   - Replace legacy CLI wrappers with native `fes` commands (`--json`, `--jsonl`, `--ids`, `fes batch`) and static 15-tool MCP calls (`kb_orient`, `kb_query`, `kb_get`, `kb_section`, `kb_neighbors`, `kb_meta_list`, `kb_lint`, `queue_inspect`; `kb_create`, `kb_patch`, `kb_move`, `kb_delete`, `kb_meta_append`, `queue_act`, `kb_feedback`).
   - Run an end-to-end smoke suite per workflow role:
     - *Read/search:* `fes query`, `fes get --max-lines`, `fes section`, `fes neighbors`.
     - *Orient & blind review:* `fes orient <profile> <id> --format text` and `--cold-copy` (confirming prose-only output within `budget_words`).
     - *Queue lifecycle:* `queue pull-next` or `orient <profile> <id> --claim <worker>` -> `patch --expect-hash --dry-run` -> `patch` -> `meta verify` / `meta log` -> `queue submit` -> `queue review --approve` / `--request-changes` -> `queue park` / `retest-due`.
     - *Git commit hygiene:* `fes commit <id> -m "..." --dry-run` followed by `fes commit`, verifying unrelated staged hunks stay untouched and `git status` is clean.
2. **External operator UIs & automation scripts:**
   - Migrate read/write calls to `fes2 serve` (`POST /api/v2/rpc`, `GET /api/v2/events?kb=<name>`, `POST /mcp`) or single-session `fes batch` / `fes --jsonl`.
   - For browser UIs, authenticate by exchanging the `0600` bearer token via `POST /auth/session` for an ephemeral `HttpOnly; SameSite=Strict` `fes2_session` cookie (never passing `?token=` query strings or raw master tokens as cookies; see `docs/json-contracts.md` §6).
   - Verify refusal handling on `FesError` (`{"error": {"code": "...", "retryable": ...}}`) and CLI exit codes (`0` success/empty/noop, `1` domain refusal, `2` usage error, `3` operational error, `4` `LEASE_HELD`, `5` lint/artifact findings).

### Phase 3: Production Promotion
1. Ensure every target KB repository has a clean Git working tree (`git status` clean) and a tagged pre-cutover baseline commit (e.g., `git tag pre-fes2-cutover`).
2. Apply migration in-place (`fes migrate <kb> ... --in-place`, which fails closed with `CONFLICT` on dirty or non-Git trees) and commit the v2 `kb.yaml`, pinned IDs, and `.kb/meta/*.jsonl` ledgers as one atomic cutover commit per KB.
3. Point `default_library = "prod"` in `~/.config/fes2/config.toml`, run the Phase 1 verification checks against `prod`, and switch agent/UI configs from `shadow` to `prod`.

### Rollback Criteria & Procedure
Trigger a rollback immediately if any of the following occur during shadow verification or the initial production soak window:
- **Integrity defect:** Any loss of prose, frontmatter fields, or historical logs, or any `corrupt_meta` / unexpected `schema_validation` error after migration.
- **Queue / coordination drift:** Ready-queue item sets, blocker resolution, or claim exclusivity diverge from the pre-cutover baseline in a way that risks duplicate or dropped work.
- **Consumer breakage:** A critical downstream skill, CI gate, or operator UI cannot complete its core read/write/review cycle against native CLI/RPC/MCP contracts.
- **Operational regression:** Sustained query or sync latency exceeds operational budgets on the target corpus.

**Rollback steps (zero content loss):**
1. Stop `fes2 serve` (if running) and pause automated queue workers.
2. Revert the cutover commit in each affected KB repository (`git revert <cutover-sha>` or reset to `pre-fes2-cutover` before any post-cutover pushes). Because plain `.md` files in Git remain canonical, rolling back restores the exact pre-cutover tree.
3. Delete the disposable derived SQLite cache (`$XDG_CACHE_HOME/fes2/*.db` or `$FES2_CACHE_DIR/*.db`) so stale WAL leases or schema hashes cannot linger.
4. Repoint downstream consumers back to the legacy tooling until the blocking issue is resolved and re-verified on `shadow`.

---

## 3. Imperative Legacy v1 Plugin-Hook Escape Hatches

Per `ADR-0002`, FeS2 eliminates in-process imperative code plugins: `kb.yaml` v2 is 100% declarative (`fields`, `relations`, `state_machine`, `state_requirements`, `dedupe_key`, `ignore_globs`, `read_only`, `orient_profiles`, and compiled `protocols`).

Imperative v1 plugin hooks that compute dynamic defaults, run heuristics over prose, check cross-entry cardinality/completeness policies, or bridge external systems belong **outside the core engine** as thin wrapper scripts, CI validators, ingest/export pipelines, or agent skills consuming FeS2's stable CLI/JSONL/RPC/MCP contracts.

### 3.1 Create-Only Schema Version Stamping

**Legacy v1 pattern:** An `on_create` plugin hook injected `schema_version: 2` or `created_at: <today>` only when an entry was first created, without touching existing entries on update.

- **FeS2-native equivalent (static values):** Declare `default:` on the field in `kb.yaml`. `fes create` writes non-empty schema `default`s on creation, while `fes patch` never inserts or rewrites untouched fields (`ADR-0001` §3):
  ```yaml
  fields:
    schema_version: { type: number, default: 2 }
  ```
- **External adapter boundary (dynamic create-only stamps such as timestamps or producer versions):** Pass the computed value explicitly in the wrapper script, ingest client, or agent skill calling `fes create` (or `POST /api/v2/rpc` `op: "create"`):
  ```bash
  fes create -k notes -t claim \
    --title "Quarterly throughput held steady" \
    -f created_at="$(date -u +%Y-%m-%d)" \
    -f schema_version=2
  ```
  If the stamp must be mandatory on new entries while remaining lenient on historical entries, mark `required: true` in `kb.yaml`: `fes create` enforces it strictly, while `fes patch` uses patch-scoped validation so legacy entries without the field can still be edited until backfilled.

### 3.2 Title-Derived Field Classification

**Legacy v1 pattern:** A `before_save` hook inspected `title` (or filename/body prefixes such as `[RFC]` or `BUG:`) and silently populated or mutated `kind`, `category`, or `priority` inside the write pipeline.

- **FeS2-native equivalent:** Keep classification explicit at write time and enforce allowed values declaratively with `type: select` (`options: [...]`), `state_requirements` (conditional required fields per status), and `enforce_path: true` in `kb.yaml`. Removing hidden save-time mutations preserves FeS2's core guarantee that `patch` changes *only* what the caller requested.
- **External adapter boundary:** Run a deterministic classifier script or agent skill **before** `fes create` or as an explicit CAS-guarded backfill over `fes patch`:
  1. Read candidate entries via `fes query -t note --include-fields --jsonl` (or `--where status=proposed --include-fields --jsonl`) and filter records whose `fields.kind` is missing or empty.
  2. Compute the proposed classification in external code or an agent step.
  3. Preview and apply safely with whole-file `blake3` CAS (`--expect-hash`) so concurrent edits are never overwritten:
     ```bash
     fes patch <kb:id> --expect-hash blake3:<hash> --set kind=bug --dry-run
     fes patch <kb:id> --expect-hash blake3:<hash> --set kind=bug
     ```
  4. For high-volume backfills, stream `["patch", ...]` commands through `fes batch` in a single engine session.

### 3.3 Cross-Entry Packet Satisfaction Checks

**Legacy v1 pattern:** An imperative validator hook traversed related entries (for example, checking that a dossier or release packet links at least N distinct primary-source records, has zero unverified claims, and satisfies multi-entry completeness thresholds before transitioning status).

- **FeS2-native equivalent (single-entry, blocker, and epistemic checks):**
  - Declarative `state_requirements` in `kb.yaml` enforce per-state required fields and non-empty values on transitions.
  - `claimable` `board.gates.ready` checks `no_unresolved_blockers` and `has_section:<Heading>` during `fes lint` and `fes queue check-ready`.
  - `relations` `topology: tree | dag` enforces structural acyclicity (`relation_topology` lint rule).
  - Truth-functional `depends_on` edges automatically propagate `compromised` state whenever a premise becomes `refuted`, `contested`, or `stale`, surfaced in `fes lint` (`compromised_premise`, `stale_verification`).
  - Role-tuned `orient_profiles` (`follow:` multi-hop relations, `siblings`, `hubs`, `file`) gather the packet's related entries in one budgeted brief for human or agent review.
- **External adapter boundary (arbitrary cross-entry cardinality and policy gates):** Implement a stateless external CI check or pre-transition validator script over FeS2's structured JSON/RPC outputs:
  ```bash
  # 1. Inspect structural & epistemic cleanliness across the KB
  fes lint -k research --format json

  # 2. Fetch the packet entry and its 1..N-hop neighborhood
  fes get research:packet-01 --format json
  fes neighbors research:packet-01 --depth 2 --format json

  # 3. Query linked members with protocol/epistemic filters
  fes query -k research --where "graph.reachable(tracks)=research:packet-01" --jsonl
  ```
  The external validator checks domain-specific counts (e.g., `>= 2` entries with `epistemic_state == "verified"` and `source_tier` in `{"1A", "1B"}`, zero open `challenge` records from `fes meta list --format json`), exits non-zero with a clear diagnostic when unsatisfied, and—when satisfied—invokes `fes queue transition` or `fes queue review --approve` guarded by `--expect-hash`.

### 3.4 Domain-Specific Export & Import Pipelines

**Legacy v1 pattern:** Custom plugin subcommands pulled records from external REST APIs/scrapers directly into KB objects or exported specialized CSV/JSON/HTML bundles inside the core process.

- **FeS2-native primitives:**
  - **Streaming reads:** `fes query ... --jsonl` (one JSON record per line), `fes query ... --ids | fes get -` (bulk hydrate), `fes --format markdown` (reports), and `POST /api/v2/rpc` + `GET /api/v2/events?kb=<name>` SSE (live reactive dashboards).
  - **Structured writes & batching:** `fes create --body-file -`, `fes patch --expect-hash ... --content-file -`, `fes batch` (single-session JSON-argv pipeline), `fes meta sweep --from-proviso -`, and `fes commit <ids...> -m "..."`.
  - **Planned native publishing:** Static HTML publishing for public KBs is tracked separately as a dedicated downstream generator (`m4-static-site-generator-for-kbs`), keeping core storage/engine crates free of presentation templates.
- **External adapter boundary:**
  - **Ingest (below FeS2):** External scrapers, archival tools (such as Proviso), and domain importers handle API auth, retries, rate limits, PDF/OCR extraction, and schema mapping, then emit validated `fes create` / `fes patch` / `fes meta` calls (or `POST /api/v2/rpc` envelopes) with `dedupe_key` preventing duplicate open records.
  - **Export (above FeS2):** External exporters consume `fes query --jsonl` (or `POST /api/v2/rpc` `query` + `get` + `neighbors`) and render domain-specific CSV, JSON feeds, RSS, or static sites without ever parsing raw YAML frontmatter by hand or touching FeS2's internal SQLite cache directly.
