# FeS2 (`fes2` / `fes`)

> **Alpha (`v0.1.0`): looking for design feedback.** Commands and the `kb.yaml` format may still change; your notes stay plain Markdown. FeS2 is an open-source, Rust-native knowledge engine inspired by [**Pyrite**](https://github.com/pyrite-wiki/pyrite). One binary. No server or import step needed.

**A folder of Markdown files, plus three primitives coding agents miss:**

1. **Structured queries + graph links.** Ranked search, tags, `[[wikilinks]]` and backlinks over the files you already have, so an agent reads the answer and not whole files. In our [benchmark](docs/adr-0005-benchmark.md), finding notes and their backlinks took 25× fewer tokens than reading every matching file. A query takes about 10 ms on 170 entries and about 80 ms on 28,000.
2. **Epistemic staleness on claims.** Anchor a claim to a line or heading; when anyone edits it, FeS2 flags exactly that claim `stale` and shows the before/after diff.
3. **Crash-safe pull-kanban leases.** Agents claim work with a TTL lease that lives outside Git, so a crashed agent never leaves a dirty diff or a stuck ticket.

Your `.md` files stay canonical in Git. Everything else is optional and additive.

---

## 30 Seconds, Before & After

Same two files, no config, no migration. **Before:** the loop a coding agent runs today. **After:** the same folder with FeS2 (output is JSON when piped, plain text on a terminal):

<!-- doc-test: reset-env cwd=notes expect-exit=0 expect-text="under 90 seconds" output-keys=stale_count -->
```bash
cat > deploy-notes.md <<'EOF'
---
title: Canary Rollback Checklist
tags: [ops, release]
---
Verify database connection pools before shifting traffic back. See [[runbook]].
EOF
cat > runbook.md <<'EOF'
# Production Runbook

Keep rollback latency under 60 seconds. ^sla
EOF

# BEFORE: grep finds files, not meaning. No ranking, no links, no idea what is still true.
grep -ril rollback .

# AFTER, pillar 1: ranked query + who links here
fes query rollback --format text
fes links runbook --format text

# Pillar 2: anchor the claim to its line, then let someone edit it in any editor...
fes meta verify runbook --target ^sla --source-tier 1A --source load-test-2026-12 \
  --note "Measured p99 41s"
cat > runbook.md <<'EOF'
# Production Runbook

Keep rollback latency under 90 seconds. ^sla
EOF

# ...FeS2 flags just that claim stale and shows exactly what changed
fes meta stale-diff runbook
```

Pillar 3 (leases) needs a few typed fields, so it lives in the guided demo below. Everything above worked on bare Markdown: the optional `kb.yaml` schema, JSON envelopes and `.kb/meta/` verification ledgers only show up once you want them (see [Progressive Onboarding](#progressive-3-rung-onboarding)).

---

## Install (`v0.1.0` Alpha)

Both `fes` (3-keystroke interactive/agent CLI) and `fes2` (canonical binary for scripts, `fes2 serve`, and `fes2 mcp`) are installed together:

<!-- doc-test: skip -->
```bash
# 1. Prebuilt Apple silicon macOS / Linux binaries (SHA-256 verified against GitHub Releases)
curl -fsSL https://raw.githubusercontent.com/markramm/fes2/main/scripts/install.sh | sh
# (For a smaller lexical-only binary without ONNX weights:)
# curl -fsSL https://raw.githubusercontent.com/markramm/fes2/main/scripts/install.sh | sh -s -- --variant lexical

# 2. Or via cargo-binstall (prebuilt binary without compiling)
cargo binstall --git https://github.com/markramm/fes2 fes2-surfaces

# 3. Or via Homebrew (add --HEAD to build the latest source instead; requires Rust)
brew tap markramm/fes2 https://github.com/markramm/fes2
brew install markramm/fes2/fes2

# 4. Or build from source (requires Rust 1.89+ and a C toolchain for bundled SQLite)
cargo install --locked --git https://github.com/markramm/fes2 fes2-surfaces
```

Intel Macs have no prebuilt binary, because the ONNX runtime has no Intel Mac build. Use option 3 with `--HEAD`, or option 4 with `--no-default-features`; both leave out semantic search. On Linux the semantic build needs glibc 2.39 (Ubuntu 24.04, Debian 13); the lexical build runs from glibc 2.35 (Ubuntu 22.04, Debian 12).

**macOS browser downloads:** the binary is not signed by an Apple-registered developer, so macOS blocks an archive downloaded in a browser. After unpacking it, run `xattr -d com.apple.quarantine fes` in that folder. The installer script and Homebrew are not affected.

Manual release archives and `SHA256SUMS.txt` are published at [`github.com/markramm/fes2/releases`](https://github.com/markramm/fes2/releases). See [`docs/api-versioning.md`](docs/api-versioning.md#upgrading-fes2--fes) for upgrade verification steps.

---

## Guided Tour: `fes demo`

Run `fes demo` anywhere to seed a self-contained sample KB in a fresh scratch directory (**zero host config mutation** — `FES2_CONFIG` and `~/.config/fes2` are never touched). It prints a 6-step, 30-second walkthrough of the daily loop: `status` (workspace at a glance), `query`, ready-queue filtering, budgeted `orient --claim` (the lease), `meta stale-diff` (a verified claim that was edited, so it is stale), and `edit` (opens `$EDITOR`, then re-syncs and re-checks claims):

<!-- doc-test: reset-env expect-exit=0 expect-text="task-1" output-keys=stale_count -->
```bash
fes demo --dir ./demo-kb
fes -C ./demo-kb status
fes -C ./demo-kb query blake3
fes -C ./demo-kb queue ready
fes -C ./demo-kb orient dev task-1 --claim demo-agent --budget 400
fes -C ./demo-kb meta stale-diff adr-0001
```

<!-- doc-test: skip -->
```bash
fes -C ./demo-kb edit task-1    # opens $VISUAL / $EDITOR; EDITOR=true to skip the editor
```

---

## Under the Hood

```text
  Plain .md + optional kb.yaml (Git)     Primary Sources (Proviso / archives)
                  │                                      │
                  ▼                                      ▼
  ┌─────────────────────────────────────────────────────────────────────────┐
  │                              FeS2 (`fes` / `fes2`)                      │
  │  • Surgical blake3 CAS patcher (zero YAML corruption, flock-serialized) │
  │  • Disposable SQLite WAL index (FTS5, R*Tree, graph, vectors)           │
  │  • Role-budgeted `orient --claim` & ephemeral WAL pull-kanban leases    │
  │  • Opt-in `.kb/meta/<id>.jsonl` hash-anchored verifications & sweeps    │
  └─────────────────────────────────────────────────────────────────────────┘
                  │
                  ▼
    CLI (auto-JSON when piped) · 15-tool MCP · HTTP/SSE daemon
```

1. **Zero YAML corruption, conflict-safe writes.** `fes patch` uses whole-file or layer `blake3` CAS (`--expect-hash`, `--expect-body-hash`, `--expect-frontmatter-hash`) under per-KB `flock`. Comments, key order, indentation, and untouched prose survive byte-for-byte while YAML 1.1/1.2 hazards (`"yes"`, `"no"`, `"0005"`) are quoted safely.
2. **Fast local queries over plain files.** Derived SQLite WAL indexes live outside Git (`$XDG_CACHE_HOME/fes2`) with FTS5 lexical search, optional local ONNX hybrid semantic + cross-encoder rerank (`fes sync --embed`, `--mode hybrid --rerank`), R\*Tree geospatial predicates, unit-partitioned aggregations, and unified `idx_edge` graph topologies (`tree`/`dag`/`network`/`symmetric`).
3. **Budgeted context & multi-agent coordination without Git churn.** `fes orient <profile> <id> --claim <worker> --budget 800` atomically acquires an ephemeral SQLite WAL TTL lease (zero `.md` diffs on worker crash) and returns a deterministic, word-budgeted context brief with multi-hop neighbors and `left_out` accounting.
4. **Hash-verified freshness.** Opt-in `.kb/meta/<encoded-id>.jsonl` ledgers anchor verifications (`1A`/`1B`/`2`/`3` source tiers), negative sweeps, and challenges to `entry`, `field:<name>`, `^block-id`, `#heading`, or `quote`. Editing verified prose automatically flags only affected anchors `stale` (`fes meta stale-diff`), and compromises propagate across `depends_on` (`refuted > contested > stale > compromised > verified > supported > unverified`).
5. **Dual human + agent ergonomics.** Concise text on interactive TTYs, automatic JSON when piped (plus `--json`, `--jsonl`, `--ids`, `--format markdown`, single-session `fes batch`), static 15-tool stdio & Streamable HTTP `/mcp`, and a loopback HTTP + debounced `notify` SSE daemon (`fes2 serve`).

FeS2 dogfoods itself in [`kb/`](kb/) to coordinate its own ADRs, component specs, coding standards, pull-kanban queue, and `fes lint` gates.

---

## Progressive 3-Rung Onboarding

Adopt FeS2 one layer at a time — start on an existing Markdown folder with zero config, add schemas and agent coordination when ready, and opt into hash-anchored verification only where truth tracking matters.

### Rung 1: Instant Zero-Schema Search & Lint on Any Markdown Folder

Point `fes` at any existing directory of `.md` files (`-C <dir>`). No `kb.yaml`, no migration, and no frontmatter rewrite required:

<!-- doc-test: reset-env cwd=plain-notes expect-exit=0 expect-text="deploy-notes" output-keys=checked_entries,error_count -->
```bash
cat <<'EOF' > deploy-notes.md
---
title: Canary Rollback Checklist
tags: [ops, release]
---
Always verify database connection pools before shifting traffic back. See [[runbook]].
EOF

cat <<'EOF' > runbook.md
# Production Runbook

Keep rollback latency under 60 seconds.
EOF

fes query "rollback"
fes tags
fes lint --summary
```

### Rung 2: Structured KB, Agent Skill, `orient --claim` & `fes commit`

Initialize a typed `kb.yaml` (templates: `notes`, `research`, `editorial`, `software`, `vibecheck`, `empty`), install your coding agent's bundled `SKILL.md` (`claude`, `codex`, `cursor`, `antigravity`, `pi`), claim work via WAL leases, patch safely with `blake3` CAS, and commit only the entry + its `.kb/meta/`:

<!-- doc-test: reset-env expect-exit=0 expect-text="task-01" output-keys=lease.worker_id -->
```bash
fes init ./eng-kb --template software
cd eng-kb

# Create a ready backlog item and verify the queue
fes create -t backlog_item --id task-01 --title "Add CAS guard to patcher" \
  -f kind=feature -f status=accepted -f priority=high \
  --body $'## Acceptance Criteria\n\nRefuse stale writes with CONFLICT.'

fes queue ready
fes orient dev task-01 --claim worker-a --budget 500
```

<!-- doc-test: skip -->
```bash
# Install bundled agent skill (CLI-first) and optional .mcp.json
fes skill install --target claude --dir ~    # or --target pi | codex | cursor | antigravity
fes mcp-setup --project

# Surgically patch using content_hash CAS, submit for review, and commit only this entry
HASH="$(fes get task-01 --json | jq -r '.content_hash')"
fes patch task-01 --expect-hash "$HASH" --append tags=verified
fes queue submit task-01 --worker worker-a --note "CAS guard tested"
fes commit task-01 -m "Add CAS guard to patcher"
```

### Rung 3: Opt-In `.kb/meta/` Hash-Anchored Verification & Proviso Sweeps

Anchor claims to exact `^block-id` spans, headings, fields, or quotes (`--source-tier 1A|1B|2|3`). If someone edits verified text in any editor, FeS2 marks only that anchor `stale` and shows the exact prior-vs-current diff:

<!-- doc-test: reset-env expect-exit=0 expect-text="3.8ms p99" output-keys=stale_count -->
```bash
fes init ./res-kb --template research
cd res-kb

fes create -t claim --id claim-latency --title "Widget latency stayed under 5ms" \
  --body $'## Evidence\n\nBenchmarked at 3.8ms p99. ^bench1'

fes meta verify claim-latency \
  --target ^bench1 \
  --source-tier 1A \
  --source "bench-log-2026-12" \
  --note "Confirmed p99=3.8ms in raw benchmark trace"

# Simulate an out-of-band edit to the verified span -> automatically flips to stale
fes patch claim-latency --replace-block ^bench1 \
  --content "Benchmarked at 4.4ms p99 after follow-up run. ^bench1"

fes meta stale-diff claim-latency
```

Pair with [**Proviso**](https://github.com/pyrite-wiki/proviso) for verifiable primary-source retrieval, archive digests (`fes artifact attach|ingest|verify|slice`), and clean absence sweeps (`fes meta sweep <id> --from-proviso ...`; see [`docs/proviso-integration.md`](docs/proviso-integration.md)).

### Inspect FeS2's Own Dogfooded Knowledge Base

<!-- doc-test: repo-root expect-exit=0 expect-text="backlog_item" -->
```bash
fes -C kb orient --format text
fes -C kb queue ready --format text
fes -C kb lint --summary --format text
```

---

## Lint in CI: Reusable GitHub Action

Gate pull requests on broken `[[wikilinks]]`, schema errors, and stale verified claims with one step (no `kb.yaml` required for a plain Markdown folder). Findings show up as inline annotations plus a job summary table; errors fail the check:

```yaml
# .github/workflows/kb-lint.yml
on: pull_request
jobs:
  fes-lint:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: markramm/fes2/.github/actions/fes-lint@v0.1.0
        with:
          kb-path: docs        # any folder of Markdown or a FeS2 KB (default: .)
          fail-on: error       # error | warning (also fail on stale claims) | never
```

Inputs, outputs and the `install-method: source` fallback are in [`docs/fes-lint-action.md`](docs/fes-lint-action.md).

### Offline Utilities: `fes schema export` & `fes meta merge-driver`

Both commands run completely offline (no daemon, KB, or cache directory required):

<!-- doc-test: skip -->
```bash
# Emit the deterministic JSON contract snapshot (ops, error codes, SSE events, versions)
fes schema export --format json

# Configure Git to merge append-only .kb/meta/*.jsonl ledgers as a deduplicated union
git config merge.fes-meta.driver "fes meta merge-driver %O %A %B"
echo "**/.kb/meta/*.jsonl merge=fes-meta" >> .gitattributes
```

`fes meta merge-driver <base> <ours> <theirs>` writes every distinct record, sorted by `(timestamp, id, raw_line)`, to `<ours>` and exits `0`. Two different records that share an `id` are both kept; a record edited on one side replaces the `base` version.

---

## Capabilities: Shipped Today vs. Roadmap

| Capability | Status | Details |
| :--- | :--- | :--- |
| Three-tier storage & surgical CAS patcher | **Shipped** | `.md` + `.kb/meta/*.jsonl` + derived SQLite WAL outside Git (`$XDG_CACHE_HOME/fes2`); `blake3` `--expect-hash` / `--expect-body-hash` / `--expect-frontmatter-hash`, `--dry-run`, full multi-line `^block-id` spans, YAML comment/indent preservation |
| Declarative `kb.yaml` v1/v2 schemas, state machines & lint | **Shipped** | Opens Format-1 & schema-less KBs in place (`version: 1..=2`), `state_requirements`, nested `object.properties` & `list.items`, `unique_while_open`, `ignore_globs`, `read_only`, path/link/topology/epistemic lint rules |
| Compiled protocol projections & unified graph (`idx_edge`) | **Shipped** | `temporal`, `locatable` (+ SQLite `R*Tree` Haversine), `quantifiable`/`financial` unit-partitioned aggregations, `identifiable`/`aliases`, `synthesizing`, `verifiable`; dotted `WhereClause` algebra; `tree`/`dag`/`network`/`symmetric` topologies & `graph.*` predicates |
| Truth-functional epistemics & Proviso sweep ingest | **Shipped** | 7-state lattice, `depends_on` compromise propagation, `source_tier` (`1A`/`1B`/`2`/`3`) & anti-laundering enforcement, `ReadScope` `<restricted>` redaction, `meta verify|sweep|challenge|resolve|stale-diff|log`, `meta sweep --from-proviso` |
| Layered artifacts & zero-copy archive digests | **Shipped** | `fes artifact attach|attach-layer|ingest|verify|slice`, `proviso_manifest` (`$PROVISO_ARCHIVE`), SHA-256 raw + derived text/OCR/table layers, layer supersession staleness |
| Persistent loopback daemon (`fes2 serve`), `notify` watcher, `SqliteReadPool` & 15-tool MCP | **Shipped** | Loopback HTTP `/api/v2/rpc` + debounced OS `notify` watcher + `SqliteReadPool` concurrent read-only WAL sessions + `/api/v2/events?kb=` SSE (with replay) + Streamable HTTP `/mcp` + `POST /auth/session` ephemeral cookies + Unix socket `FES2_DAEMON_SOCKET` + static 15-tool stdio `fes2 mcp` |
| Pull-kanban queues, role `orient`, path-scoped `commit`, `fes demo` | **Shipped** | Ephemeral WAL TTL leases (`--durable` opt-in), `queue board|ready|pull-next|claim|heartbeat|release|submit|review|park|unpark|retest-due|asks|pulse`, role `orient` (`--claim`, `--cold-copy`, `siblings`/`hubs`/`file`), `fes commit` (`git commit --only`), `fes demo` |
| Hybrid semantic search & cross-encoder rerank | **Shipped** | Default-enabled `semantic` feature: `fes sync --embed`, `--mode semantic|hybrid`, `--rerank` over SQLite `idx_vec_chunk` BLOBs (lazy ONNX via `fastembed`; `--no-default-features` or `--variant lexical` for lexical-only) |
| Lossless `meta_fields:` migration, registry & agent skills | **Shipped** | `fes migrate` (`--out`, `--in-place`, `--inline`, `meta_fields:` extraction), `fes kb list|add|remove|discover|import-v1`, `fes library list|which|diff|trust|untrust`, `fes skill install` (`claude`/`codex`/`cursor`/`antigravity`/`pi`), `fes mcp-setup` |
| Pluggable `CollectionStore` backends & remote daemon client | **Planned** | `sqlite`/`log_stream` storage backends, `FES2_URL` remote client |
| Declarative collection ACLs, LSP & static site generator | **Planned** | Config-driven `PolicyAuthorizer` + verb-scoped token CLI + ephemeral TTL GC (`Authorizer` / `ReadScope` seams already enforced in core), `fes2 lsp`, static site publishing |

---

## Documentation

Browse the full task-oriented index in [`docs/README.md`](docs/README.md):

- **AI Agent Integrations:** [`docs/agent-integrations.md`](docs/agent-integrations.md) (Claude Code, Claude Desktop, Antigravity IDE/CLI, Codex, Cursor, Pi; CLI vs. 15-tool MCP vs. `fes2 serve`)
- **`kb.yaml` Schema & File-Editing Guarantees:** [`docs/kb-yaml-reference.md`](docs/kb-yaml-reference.md) · [`docs/how-fes2-edits-your-files.md`](docs/how-fes2-edits-your-files.md)
- **Proviso Integration:** [`docs/proviso-integration.md`](docs/proviso-integration.md) (verifiable primary-source retrieval, `meta sweep --from-proviso`, `pipefail` idiom)
- **Architecture & 6-Crate DAG:** [`docs/architecture.md`](docs/architecture.md) · [`kb/design.md`](kb/design.md) · [`kb/adrs/`](kb/adrs/) (ADR-0001 through ADR-0010)
- **Wire Contracts, Security & Versioning:** [`docs/json-contracts.md`](docs/json-contracts.md) · [`docs/api-versioning.md`](docs/api-versioning.md) · [`docs/meta-format.md`](docs/meta-format.md)
- **Migration & Shadow-Trial Guides:** [`docs/shadow-trial.md`](docs/shadow-trial.md) · [`docs/v1-cutover-and-extension-boundaries.md`](docs/v1-cutover-and-extension-boundaries.md)
- **Contributing & Community:** [`CONTRIBUTING.md`](CONTRIBUTING.md) · [`AGENTS.md`](AGENTS.md) · [`SECURITY.md`](SECURITY.md) · [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md)

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([`LICENSE-APACHE`](LICENSE-APACHE))
- MIT License ([`LICENSE-MIT`](LICENSE-MIT))

at your option.
