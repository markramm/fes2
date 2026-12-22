---
id: design
title: "FeS2's design, on one page"
type: note
summary: "Governing design principles, three-tier storage, protocol model, dual human+agent UX architecture, and engineering guardrails for FeS2."
tags:
  - design
  - architecture
  - principles
---

# FeS2's design, on one page

> Read this before authoring an ADR, planning a crate, or implementing a ticket; judge every change against it.

## What FeS2 is

**FeS2** ($\text{FeS}_2$ — iron disulfide; Pyrite, distilled in Rust) is a **verifiable local-first knowledge substrate** designed to run either serverless against disk or as a persistent daemon (`fes2 serve`) on a workstation or trusted shared server (`[[adr-0009]]`). It ships a single headless binary (`fes2`, with `fes` interactive alias) sitting cleanly between upstream ingest tools and downstream human or agent applications:

- **Ingest below (`Proviso`, importers, scrapers)** handles volatile external APIs, primary document archival, and OCR/transcription—handing FeS2 typed entries and layered SHA-256 artifact bundles (`raw_sha256` + immutable `layer_hash` text/OCR/table layers, `[[adr-0008]]`, `[[adr-0009]]`).
- **FeS2 in the middle** provides byte-preserving writes, pluggable per-KB storage (`markdown_dir` with optional Git by default, plus planned `sqlite`, `log_stream`, and `artifact_store` backends), derived SQLite FTS5 + protocol indexing, truth-functional epistemic tracking, and multi-agent work queues through one shared daemon/engine layer.
- **Applications & actors above** build cleanly on top:
  1. **AI Agent Users** (interactive coding/research assistants, bounded queue workers, conductor loops, and cold reviewers) — via a sub-5ms CLI (with auto-JSON piping, `batch` mode, and auto-daemon / remote `FES2_URL` routing) plus stdio and Streamable HTTP `/mcp` tools (`[[m2a-coordination-leases-orient-commit-mcp]]`).
  2. **Human Users & Downstream Applications** (local note-takers, team knowledge tools, custom review/pipeline UIs, and editors like VS Code/Zed/Neovim/Obsidian) — via plain `.md` files on disk, the shared `fes2 serve` REST + SSE service daemon (`[[m2a-coordination-leases-orient-commit-mcp]]`, `[[m2b-protocols-query-algebra-and-rest-sse]]`), and a planned built-in LSP (`[[m4-editor-lsp-and-polish]]`).

Its purpose is to make **knowledge that agents and humans build fast to query, structured to compound, and truth-functionally verifiable**—across tens of thousands of entries and multiple federated knowledge bases.

## The twelve principles

1. **The `.md` files are the entries; companion `.kb/meta/` files hold facts *about* them.**
   - Every entry is a plain Markdown file with slim YAML frontmatter (universal base fields `id`, `title`, `type`, optional `summary`, `tags`, `aliases`, plus type-declared domain fields) and prose body. Removing `fes2` loses none of your content.
   - Logs, pass histories, review verdicts, anchored comments, `proviso` negative sweeps, and hash-anchored field/claim verifications live in per-entry append-only `.kb/meta/<encoded-id>.jsonl` files inside the KB—keeping `.md` files clean to read in any editor and eliminating cross-entry Git merge conflicts.
2. **A write changes what was asked, loses nothing, refuses conflicts, and quotes safely.**
   - Updates are surgical, byte-preserving patch operations (`set`, `append`, `remove`, `unset`, and targeted body section/block edits) serialized under a per-KB lockfile and guarded by whole-file `blake3` `content_hash` CAS (refusing stale writes with `CONFLICT`, `retryable: true`).
   - Hand-written comments, key order, blank lines, and untouched lines survive byte-for-byte; unsafe YAML constructs (anchors/aliases, root flow mappings) are refused untouched. Newly written scalars quote YAML 1.1/1.2 ambiguous tokens (`"yes"`, `"no"`, leading-zero sequences `"0005"`, colons, `#`). `create` never emits empty placeholder keys. A no-op writes zero bytes and exits `0`.
3. **The derived index stays synchronized with disk.**
   - SQLite WAL (stored under `$XDG_CACHE_HOME/fes2/` by default, outside Git trees) holds the disposable derived index: FTS5, `blake3(kb.yaml)` schema stamp, dynamic `kb.yaml` field facets, headings/`^block-id`/line spans, and protocol projection tables.
   - CLI reads stat every entry/meta file in the queried KB(s) (never relying on directory `mtime`s, which miss in-place saves) and incrementally re-index changed files in-transaction before answering.
4. **Ephemeral leases live in SQLite WAL; `.md` state transitions never depend on them.**
   - Active worker claim leases (`worker_id`, `run_id`, `expires_at`, `heartbeat_at`) live strictly in a local SQLite WAL runtime table, projecting `effective_status = in_progress` for `board`/`wip_limit`/`ready` without dirtying Git working trees or bumping `.md` `mtime`s.
   - Because WAL leases are ephemeral locks rather than required file states, `submit` (`-> review`) and `done` transitions remain valid directly from `accepted`/`open` on disk even if a lease expired or `<library>.db` was rebuilt.
5. **Types are pure data; Protocols give behaviour.**
   - There are **zero in-process imperative code plugins** and zero model-inheritance classes that serialize themselves.
   - `kb.yaml` declares `relations`, `types`, `fields` (all automatically indexed for filtering, sorting, ranges, and `group_by` facets), `sequence` generators, directed `state_machine` transitions, folder `context` hints, and explicit **`protocols:` bindings with slot-to-field mapping** (e.g., `claimable: { state: readiness }`).
   - Protocols project each bound entry into fixed-schema SQLite index tables (`temporal`, `locatable`, `quantifiable`, `identifiable`, `claimable`, `verifiable`, `connective`, `synthesizing`) contributing slot validators, unified topology graphs (`tree`/`dag`/`network`), composable dotted queries, and `lint` rules (`[[adr-0007]]`).
6. **Agents are users; Interface Models are distinct from the Domain Model.**
   - Storage primitives (Entries, Meta-records, Leases) are **not** the user interface. `fes2` designs explicit task-oriented interface projections for distinct AI personas (interactive assistant, bounded worker, conductor loop, cold reviewer) alongside human personas (editor author, pipeline operator).
   - Agent UX is validated empirically through pre-freeze agent interviews, zero-coaching hallway usability tests (`feedback/YYYY-MM-DD-<slug>.md`), and built-in `fes2 feedback` friction capture.
7. **Content-anchored metadata makes staleness automatic.**
   - `.kb/meta/<encoded-id>.jsonl` verifications anchor cleanly to `"field:<name>"` (canonical scalar/JSON hash), `"^block-id"`, `"#heading-slug"` (subtree normalized text hash), or `"quote"` (whitespace-normalized quote containment). Editing a verified figure or sentence in any editor automatically marks only that verification `stale` on the next read, and truth-functional states (`refuted > contested > stale > compromised > verified > supported > unverified`) propagate across `depends_on` chains (`[[adr-0008]]`).
8. **Epistemic honesty on every read and search.**
   - Search and queries report `match: strong | weak | none`, `match_basis`, `legs_run`, `searched`, `not_searched`, `tag_matches` / `identifier_matches`, and exact `total` counts. Empty search or queue results are empirical findings (exit `0`), never conflated with tool refusals (exit `1`).
   - Bounded reads carry `body_truncated: true` markers refused by every write path. Role-profiled `orient` budgets words deterministically, reports exact frontmatter/body line numbers, traverses multi-hop relations (`touches -> implements`), and prints an explicit `left_out` ledger.
9. **Explicit library scope and path containment; zero silent fallback.**
   - Named operator library profiles (`default = prod`) plus `.fes2-library.toml` walk-up overrides replace implicit global fallbacks. Paths in `.fes2-library.toml` cannot escape their containing directory unless explicitly trusted in `~/.config/fes2/config.toml`. Every response names the active `library`.
10. **One engine chokepoint; static, thin transport adapters.**
    - Internal functions accept only a compile-time `KbHandle`—never raw KB name strings. CLI, REST+SSE, and MCP expose static, predictable tool/route schemas (separating read vs. write tools for accurate MCP `readOnlyHint`s) and map exhaustively from one `FesError` enum.
11. **Safe path-scoped Git commits when asked; never behind the user's back.**
    - Ordinary writes touch only `.md` and `.kb/meta/` files on disk. `fes2 commit <ids...>` locks `.git/index.lock` briefly (retrying transient lock/ref contention) and updates *both* `HEAD` and those exact `.md` + `.kb/meta/` paths in `.git/index` (equivalent to `git commit --only -- <paths>`), leaving unrelated staged work untouched and `git status` clean.
12. **Compiler-enforced guardrails, red-first tests, and measured weight.**
    - Enforce crate-DAG layer walls, "Boring Rust" lints (`no unwrap/panic/unsafe`, function & file size caps), zero internal mocking, `proptest` rebuild-equivalence oracles, ~2s `verify-red` gates, Small/Medium/Large test tiers, and large-corpus benchmarks before adding ML/index dependencies.

## What FeS2 is not

- **Not an ingest pipeline or web scraper.** Source acquisition, API pagination, and PDF/HTML archiving stay cleanly decoupled in external tools such as Proviso (`[[adr-0008]]`).
- **Not a monolithic Wiki or opinionated SaaS editor.** Humans read/edit `.md` files in any editor (VS Code, Obsidian, Zed, Neovim), while note-taking apps, team workflows, and operator dashboards build on top of FeS2's storage, CLI, and REST+SSE/MCP APIs.
- **Not a multi-tenant untrusted public cloud.** Built for local workstations and trusted team servers (TLS / Tailscale with explicit per-KB `Principal` scopes), never arbitrary untrusted public signups.
- **Not an agent orchestrator.** Conductors, worker prompts, and editorial policies live in external agent skills and clients; `fes2` is the fast, verifiable substrate they coordinate through.
- **Not a formatter.** It never rewrites YAML or Markdown it was not asked to patch.

## Implementation Status (Shipped vs. Planned)

`kb/design.md` describes FeS2's target architecture; this ledger states honestly what is shipped in `crates/` today versus where the code does not match yet.

### Shipped in `crates/` today

- **M1 core storage, patcher & CLI (`[[m1-storage-patcher-and-core-cli]]`):** Three-tier storage (`.md` + `.kb/meta/<encoded-id>.jsonl` + derived SQLite WAL FTS5/facets outside Git), byte-preserving `fes2-patch` with whole-file and disjoint-layer `blake3` CAS (`PatchOp::ReplaceBody`), full multi-line `^block-id` spans, YAML comment/indent preservation, clean block YAML for edited objects/lists, declarative `kb.yaml` v2 schemas (`state_requirements`, nested `object` schemas, `dedupe_key`, `ignore_globs`, `read_only`, `pack:`), epistemic lattice & `depends_on` propagation, and `fes2` / `fes` CLI (`text`/`agent`/`json`/`jsonl`/`ids`/`yaml`/`markdown`, `batch`, `status`, `pulse`, `edit`, `demo`).
- **M2a daemon, WAL coordination, `orient`, `commit` & MCP (`[[m2a-coordination-leases-orient-commit-mcp]]`, `[[m3-daemon-notify-watcher-and-concurrent-wal-readers]]`, `[[m4-watch-leases-db-and-locked-daemons-registry]]`, `[[m4-serve-ui-seams-cors-sse-ids-and-embedded-inspector]]`, `[[m4-mcp-schema-diet-and-readonly-orient]]`):** Loopback `fes2 serve` daemon (`POST /auth/session` ephemeral `HttpOnly; SameSite=Strict` cookies, `/api/v2/rpc` + `/api/v2/rpc/batch`, debounced OS `notify` watcher + `SqliteReadPool` concurrent read-only WAL sessions, `leases.db` SSE watch + atomic locked `daemons.json` CLI auto-routing, `/api/v2/events?kb=` SSE with `Last-Event-ID` replay, `/api/v2/assets/:kb/...`, embedded CSP-safe `GET /` Web Inspector, Streamable HTTP `/mcp`, Unix socket CLI routing via `FES2_DAEMON_SOCKET`), static 15-tool stdio + HTTP MCP with `readOnlyHint`, WAL leases & full `queue` verbs (`board`, `ready`, `check-ready`, `review-queue`, `oldest`, `retest-due`, `asks`, `pull-next --orient`, `claim`, `heartbeat`, `release`, `submit`, `review`, `park`, `unpark`, `absorb`, `transition`, `pulse`), rich role-profiled & static `orient`, path-scoped `fes commit`, `fes skill install`, and `fes mcp-setup`.
- **M2b-1..4 protocol projections, dotted query algebra, unified graph & layered artifacts (`[[m2b-1-protocol-table-projections]]`..`[[m2b-4-layered-artifacts-and-proviso-ingest]]`):** Fixed-schema SQLite projections (`idx_temporal`, `idx_location` + `idx_location_rtree`, `idx_quantity` aliasing `financial`, `idx_identifier`, `idx_alias`, `idx_hub_spoke`, `idx_verification`), structured `WhereClause` algebra with same-row correlation and `(unit, kind)`-partitioned summable aggregations, unified `idx_edge` with `tree`/`dag`/`network`/`symmetric` topology `lint`, bounded BFS / Tarjan SCC `graph.*` predicates, layered SHA-256 primary-source artifacts (`fes artifact attach|attach-layer|ingest|slice|verify`, HTTP Proviso ingest, `meta.stale_diff`), and `Authorizer` / `ReadScope` / `SseEvent.kb` seams.
- **M3 migration, cutover hardening, registry & hybrid semantic search (`[[m3-1-trial-readiness-pin-ids-profiles-and-skills]]`..`[[m3-6-hybrid-semantic-search-integration]]`, `[[cutover-format1-in-place-open-and-native-links]]`..`[[cutover-write-through-claims-and-declarative-dispatch-rules]]`, `[[m4-index-scaling-fast-paging-meta-stat-and-targeted-artifact-sync]]`, `[[m4-yaml-parser-serde-saphyr-cutover]]`, `[[m4-seam-orient-footgun-cards-and-single-bet-type]]`):** In-place Format 1 compatibility, lossless `fes migrate` & meta extract/inline, write-path safety (`fes cache gc`, CAS on destructive verbs, crash tests), write-through claims & declarative dispatch rules, zero-lock unchanged reads & SQL `QueryPlanner` pushdown, atomic registry CLI (`kb list|add|remove|discover|import-v1`, `library trust|which|diff`), `tags`/`timeline`/`link`/`claims` shortcuts, `unreadable_kbs` + `--from-index` resilience, YAML 1.2 Core Schema + pure-Rust `yaml-rust2` parser cutover, budgeted Seam `pack_cards` in `orient`, Pyrite L0 conformance adapter, and default-enabled `semantic` Cargo feature (`fes sync --embed`, `--mode semantic|hybrid`, `--rerank`).

### Where the code does not match yet (Planned / Open Backlog)

- **M2b-5..6 remaining slices (deferred to M5):** Pluggable `CollectionStore` `sqlite`/`log_stream` backends (`[[m2b-5-collection-store-backends]]`), and remote `FES2_URL` / `--remote` daemon client + durable->ephemeral retention `lint` (`[[m2b-6-remote-daemon-client-and-retention-lint]]`).
- **Daemon & OpSpec refactors (deferred to M5):** Replacing the hand-rolled HTTP/1.1 accept loop & the single write-session mutex (reads already run on a separate read pool) (`[[m4-daemon-http-server-and-crate-submodule-reorg]]`), and a single `OpSpec` registry + materialized `idx_dep_closure` (`[[m4-opspec-single-registry-and-index-dep-closure]]`).
- **M4 CI, Pyrite interop & adoption hardening:** ADR-0055 meta interop & L0 conformance (all 196 checks of the suite at pyrite@18b9918), a fully green CI run on `main` (`[[m4-windows-ci-green-runtime-tests-and-cfg-gates]]`), `fes adopt` & inspector a11y (`[[m4-adopt-existing-vault-and-inspector-a11y]]`), and `v0.1.0` front-door packaging (`[[m4-front-door-v010-wedge-and-demo-polish]]`).
- **Protocol & search polish:** Exhaustive 9-protocol slot lint (`[[m2b-protocol-slot-lint-and-schema-visibility]]`), docs and lint for list-of-object `each:` bindings, which already project (`[[protocol-bindings-over-list-of-object-fields]]`), and a configurable semantic cutoff (`[[semantic-cutoff-configurable-per-kb-and-query]]`). Hybrid ranking calibration on real KBs is deferred to M5 (`[[semantic-search-calibrate-on-real-kbs-cutoff-fusion-rerank]]`).
- **Declarative collection ACLs & ephemeral TTL GC (`[[authz-collection-acls-scoped-tokens-and-retention]]`):** `Authorizer` / `ReadScope` seams and `read_only: true` enforcement ship today (defaulting to `AllowAllAuthorizer`); config-driven `PolicyAuthorizer`, verb-scoped token management, and TTL GC remain planned (M5).
- **Milestone 5 & ecosystem tooling:** Built-in `fes2 lsp` (`[[m4-editor-lsp-and-polish]]`), static site generator (`[[m4-static-site-generator-for-kbs]]`), KB pack lockfiles (`[[m4-kb-pack-install-lockfile-and-freshness-metadata]]`), and Prometheus `/metrics` (`[[m4-prometheus-metrics-and-observability]]`).

## Architecture map

| Topic | Governing Entry |
| :--- | :--- |
| Prior art & lessons from Pyrite v1, Proviso, and 8 external systems | [[landscape-and-prior-art]] |
| Storage split: `.md` entries, `.kb/meta/<id>.jsonl` ledger, SQLite WAL index & leases | [[adr-0001]] |
| `kb.yaml` v2 declarative schemas, sequences, transitions & Protocol architecture | [[adr-0002]] |
| Surfaces (CLI, REST+SSE, MCP, LSP), static verb/tool layout, `orient` & `commit` | [[adr-0003]] |
| `SearchBackend` trait, epistemic verdicts, and the large-corpus search benchmark spike | [[adr-0004]] |
| Agents as users: Interface vs. Domain modeling, personas, interviews & hallway testing | [[adr-0005]] |
| Boring Rust guardrails, crate layer walls, red-first gates & S/M/L test tiers | [[adr-0006]] |
| Protocol table projections, unified graph topologies (`tree`/`dag`/`network`) & dotted query algebra | [[adr-0007]] |
| Truth-functional epistemic lattice, source tiers, double-ended anchors & Proviso bridge | [[adr-0008]] |
| Persistent service daemon (`fes2 serve`), pluggable `CollectionStore`s, layered OCR/log artifacts | [[adr-0009]] |
| Collection durability, ephemeral retention & cross-collection access control seams | [[adr-0010]] |
| Workspace crate seams (DAG leaf -> top) | [[fes2-model]], [[fes2-patch]], [[fes2-index]], [[fes2-protocols]], [[fes2-engine]], [[fes2-surfaces]] |
| Programmatic validations & judgment conventions | [[val-clippy-and-size-budgets]], [[val-red-first-and-prepush-suite]], [[val-patch-and-rebuild-oracles]], [[conv-boring-rust-and-small-seams]], [[conv-agent-interviews-and-hallway-tests]] |
| Milestone 1 (Shipped): Core storage, patcher, FTS5/facets, epistemic lattice & CLI | [[m1-storage-patcher-and-core-cli]] |
| Milestone 2a (Shipped): Service daemon foundation (`fes2 serve`), WAL leases, role `orient`, `commit` & MCP | [[m2a-coordination-leases-orient-commit-mcp]] |
| Milestone 2b (M2b-1..4 Shipped; M2b-5..6 Planned): Protocol tables, graph topologies, layered artifacts, `CollectionStore` backends & remote | [[m2b-protocols-query-algebra-and-rest-sse]] |
| Search Spike (Done) & M3.6 Hybrid Semantic Search (Shipped): SQLite FTS5 + lazy ONNX + pure-Rust cosine + opt-in `--rerank` | [[spike-search-backend-benchmark]], [[m3-6-hybrid-semantic-search-integration]] |
| Milestone 3 (Shipped): Format 1 interop, lossless `fes2 migrate`, cutover safety, registry & semantic search | [[m3-migration-and-production-cutover]], [[m3-v1-compat-shim-and-cutover-parity-plan]] |
| Milestone 4 (In Progress): API/UI readiness, `--format agent`, daemon/YAML hardening, `v0.1.0` launch | [[m4-api-ui-readiness-and-public-launch]] |
| Milestone 5 (Planned): Built-in `fes2 lsp`, static site generator, ACLs & observability | [[m4-editor-lsp-and-polish]], [[authz-collection-acls-scoped-tokens-and-retention]] |
