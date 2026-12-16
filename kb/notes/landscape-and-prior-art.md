---
id: landscape-and-prior-art
title: "Prior art & operational lessons shaping FeS2"
type: note
summary: "Distilled lessons from Pyrite v1, Proviso, external operator UIs, agent skill loops, and eight external human+agent KB projects."
tags:
  - research
  - prior-art
  - architecture
  - agent-ux
---

# Prior art & operational lessons shaping FeS2

**FeS2** (`fes2` / `fes`) synthesizes empirical lessons from four internal production systems (**Pyrite v1**, **Proviso**, external operator UIs, and agent skill loops operating across 17+ KBs and ~28,000+ entries) alongside eight external projects in the human + agent knowledge-base ecosystem.

## 1. Internal systems (the ground-truth workload)

### Pyrite v1 (`pyrite-wiki/pyrite`)
- **What earned its keep:**
  - Plain Markdown + YAML frontmatter in Git as source of truth, with a disposable derived SQLite index.
  - Byte-preserving surgical patch writes (`set`, `append`, `remove`, `unset`) + `content_hash` CAS after measuring that round-trip YAML (`ruamel.yaml`) mutated 5.5%–25.6% of real files.
  - Treating **AI agents as first-class users** (`[[adr-0005]]`): `orient` separating `kb_authored` from engine guidance, epistemic search verdicts (`match: strong | weak | none`, `searched`, `tag_matches`), bounded reads refusing `body_truncated: true` write-backs, strict unknown-argument refusals on writes (`did_you_mean`), and deterministic CLI exit codes.
  - Hard-won code & test quality lessons (`[[adr-0006]]`): red-first test verification, driving real surfaces instead of mocking internal services, and incremental rebuild-equivalence invariants.
- **What caused 80% of the friction (left behind in `FeS2`):**
  - Speculative multi-user SaaS machinery (OAuth, invite codes, per-user Git worktree overlays, WebSocket session epochs) and a monolithic SvelteKit Wiki/Notion clone.
  - 20-method imperative Python plugin classes + model inheritance producing 9 different answers to "what is type `T` in KB `K`", 112 MCP tools, 156 CLI commands, and 135 REST routes with drifting validation/pagination.
  - 4,000-line god services, 600+ internal test mocks hiding wiring failures, ~1s Python CLI startup latency, and manual `index sync` lag.

### Proviso (`pyrite-wiki/proviso`)
- **What to carry directly into `FeS2`:**
  - **Structural epistemics:** Making `VerifiedAbsence` unconstructible unless coverage is clean, bounded by `ASKED`, `not_searched`, and `caveats`; separating empirical empty findings (exit `0`) from tool refusals (exit `1`).
  - **Proviso-sized surface:** Static, small MCP toolset (split cleanly into `readOnlyHint: true` read tools and mutating write tools), `skill install --target ...`, built-in usability friction capture (`feedback`), and SQLite WAL multi-agent coordination.
  - **Cryptographic provenance:** SHA-256 archived primary documents, upstream `record_id` retention, deterministic ID extraction (`PIID`, `UEI`, `CAGE`, `EIN`, `docket`), and `verbatim_text_layer` tracking.

### Operator UIs & Agent Skill Loops
- **What production workarounds exposed:**
  - Ad-hoc queue dashboards and agent wrapper scripts all bypassed Pyrite's index to scan `.md` files directly because index sync lagged disk edits—requiring separate custom YAML/regex scanners handling >200KB frontmatter logs, BOMs, unquoted `#`, and YAML 1.1 `yes`/`no` boolean bugs.
  - Drafts accumulated **700+ lines / >200KB of frontmatter** (`editorial_notes`, `fact_check_log`, `claims`) hiding the prose body.
  - Parallel workers sharing one Git repo collided on `.git/index` whenever `git commit` lacked pathspecs, and file-`mtime` worker-liveness heuristics broke whenever conductor absorption touched a task file.
- **High-leverage patterns promoted to `FeS2` core:**
  - **Separate Interface Models from the Domain Model (`[[adr-0005]]`):** Role-profiled, word-budgeted `orient` with exact 1-based frontmatter/body line spans, 2-hop relation traversal, `.kb/meta/` `meta_tail` log tailing, `left_out` accounting, and atomic `--claim`.
  - **Hallway Agent Usability Testing (`hallway-agent-testing`):** One-file-per-report `feedback/YYYY-MM-DD-<slug>.md` friction logs with `<person-a>` / `<vendor-b>` subject redaction and visible `[fixed <sha>]` loop closure.
  - **Queue & Lease Primitives:** `board`, `ready`, `oldest` anti-starvation, `retest_due`, ephemeral WAL TTL leases projecting `effective_status = in_progress` without dirtying `.md` files, and atomic `absorb` receipts.
  - Clean boundary between `FeS2` (the fast cross-KB query/patch/queue engine) and external operator UIs (attention & decision routers merging KB items with GitHub, CI, Proviso gates, and live agent sessions).

---

## 2. External landscape takeaways

| Project | Key Pattern Adopted | Pitfall Avoided |
| :--- | :--- | :--- |
| **NotedThat** (`NotedThat/NotedThat`) | Rust multi-crate trait boundaries, lean MCP wrapping the core contract, `ETag`/hash CAS, and live `notify` FS watcher | Heavy external Qdrant/S3 daemon requirement for local use; untyped path blobs; storing auth manifests inside the KB tree |
| **Basic Memory** (`basicmachines-co/basic-memory`) | Canonical entity addressing, 1-call multi-hop neighborhood context (`neighbors`), MCP `readOnlyHint`/`destructiveHint` annotations | Lack of write-time schema/enum enforcement |
| **QMD** (`tobi/qmd`) | Folder-level `context` annotations (`context:` in `kb.yaml`) framing subtrees for agents & rankers; tiered lexical vs. hybrid/reranked retrieval | Read-only design; heavy mandatory GGUF startup memory on simple CLI calls |
| **Obsidian 1.12+ (Bases & CLI)** | Compatibility with `[[wikilinks]]`, `![[transclusions]]`, `^block-id`, and declarative YAML collection/view files | Desktop Electron IPC dependency; unvalidated frontmatter drift |
| **Zk** (`zk-org/zk`) | Embedding a **Language Server Protocol (LSP)** server in the same single binary so VS Code / Zed / Neovim get native completion, hover, and diagnostics | Pre-MCP text-only CLI without structured JSON refusal contracts |
| **SilverBullet** (`silverbulletmd/silverbullet`) | Sub-page heading, block, and line-span indexing | Turing-complete embedded scripting (Space Lua) inside KB data |
| **Beads** (`gastownhall/beads`) | Dependency-aware `ready` execution frontier | Abandoning human-editable `.md` files for an all-SQL/Dolt store |
| **Graphiti & Karpathy's LLM Wiki** | Bi-temporal validity (`valid_from`..`valid_until`), non-destructive supersession, and `raw/ -> compile -> lint` knowledge compounding | Mandatory LLM calls and graph-DB daemons on every write |
