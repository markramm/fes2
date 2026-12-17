# FeS2 Shadow-Trial Runbook (`M3.1`)

Use this runbook to trial `fes2` / `fes` side-by-side against your research and editorial Markdown knowledge bases without disrupting existing legacy tools or Git history.

---

## 1. Install `fes2` and `fes` onto `PATH`

Requires Rust 1.89+ and a C toolchain for bundled SQLite:

```bash
cargo install --path crates/fes2-surfaces
which fes fes2
fes --version
```

By default `cargo install` places both `fes2` (canonical binary for MCP and scripts) and `fes` (3-keystroke interactive CLI alias) into `~/.cargo/bin/` with the default `semantic` feature enabled. To compile a lean lexical-only binary without ONNX/vector dependencies, pass `--no-default-features`.

---

## 2. Configure Multi-KB Discovery (`~/.config/fes2/config.toml`)

Create `~/.config/fes2/config.toml` (or set `$FES2_CONFIG` to a custom TOML path) so `fes` resolves your personal research and editorial libraries from any working directory:

```toml
default_library = "personal"

# Optional: allow .fes2-library.toml files to reference KBs outside their folder
# trusted_library_files = ["~/kb/.fes2-library.toml"]

[libraries.personal]
research = "~/kb/research"
drafts   = "~/kb/drafts"

[libraries.shadow]
research = "~/kb-shadow/research"
drafts   = "~/kb-shadow/drafts"
```

- Switch between named libraries in any terminal session with `FES2_LIBRARY=shadow fes health`.
- Manage `~/.config/fes2/config.toml` atomically from the CLI without hand-editing TOML:
  - `fes kb add <name> <path> [--library <lib>]` / `fes kb remove <name> [--library <lib>]`
  - `fes kb discover <root> [--library <lib>]` / `fes kb list`
  - `fes kb import-v1 <path/to/config.yaml> [--library <lib>] [--dry-run] [--skip-missing]` (imports a legacy v1 multi-KB `config.yaml` while preserving custom KB registry names, `~/` and `config.yaml`-relative paths, and unrelated libraries/settings; pass `--dry-run` to preview and `--skip-missing` to skip non-existent directories)
  - `fes library trust [path]` (records canonical `.fes2-library.toml` paths in `trusted_library_files`)
- SQLite FTS5/protocol caches and the shared `<cache_dir>/leases.db` lease database are stored outside your Git repos in `$FES2_CACHE_DIR`, `$XDG_CACHE_HOME/fes2/`, or `~/.cache/fes2/` (including on macOS), failing closed with `IO_ERROR` (exit code `3`) if the resolved directory is unwritable so agents never split-brain across separate caches or dirty working trees. Run `fes health` to inspect the exact `cache_db_path`.
- **Dual-running & multi-sandbox queue safety (`write_through: true` + `default_ttl_secs`):** Ephemeral WAL leases (`write_through: false`, the default) live only in `<cache_dir>/leases.db` and are **single-host / single-`FES2_CACHE_DIR` only**. When running FeS2 alongside v1 tools or across workers with separate `FES2_CACHE_DIR` directories, set `write_through: true` (and optional `default_ttl_secs: 3600` or `7200`, `release_state: open`, `allow_reclaim_in_progress: true`) under `protocols.claimable` in `kb.yaml`. Long-running passes should also periodically call `fes queue heartbeat <id> --worker <worker>` to extend both the local WAL lease and the on-disk `.kb/meta/` expiry.

---

## 3. Pre-Flight ID Pinning, `ignore_globs`, Type Normalization & Shadow Migration

If your KB directory contains auxiliary non-entry Markdown files (READMEs, provenance sidecars, dataset exports), declare top-level `ignore_globs` in `kb.yaml` (honored identically by `sync`, `lint`, `orient` `fallback_glob`, and `migrate`):

```yaml
ignore_globs:
  - "**/README*.md"
  - "**/*.PROVENANCE.md"
  - "datasets/**"
```

Before migrating a legacy v1 KB—or before running v1 and v2 side by side—pin missing `id:` fields cleanly, optionally collapse legacy `type:` spelling drift (`--normalize-types` for separator/case drift into canonical kebab-case schema names, and `--type-map <file>` for explicit YAML/JSON legacy-to-canonical overrides), and for multi-KB libraries optionally rewrite unambiguous bare `[[slug]]` cross-KB wikilinks (`--qualify-cross-kb-links`, leaving ambiguous/missing targets, `ignore_globs`, code fences/spans, and frontmatter untouched):

```bash
# 1. Preview deterministic unified diffs without writing any bytes
fes migrate ~/kb/drafts --pin-ids --normalize-types --type-map type-map.yaml --dry-run
fes migrate ~/kb-library --pin-ids --normalize-types --qualify-cross-kb-links --dry-run

# 2. Materialize pinned/normalized/qualified copies into a safe shadow workspace first
fes migrate ~/kb/drafts --pin-ids --normalize-types --out /tmp/shadow-pin-drafts
fes migrate ~/kb-library --qualify-cross-kb-links --out /tmp/shadow-qualified

# 3. Full v1 -> v2 shadow migration (synthesizes kb.yaml v2 preserving ignore_globs,
#    extracts frontmatter revision_log/fact_check_log/drafter_log/editorial_notes -> .kb/meta/*.jsonl)
fes migrate ~/kb/research --normalize-types --out ~/kb-shadow/research
fes migrate /tmp/shadow-pin-drafts --out ~/kb-shadow/drafts
```

Wait until you are satisfied with diff review on a clean Git checkout before running `--in-place`:

```bash
fes migrate ~/kb/drafts --pin-ids --normalize-types --in-place
fes migrate ~/kb-library --qualify-cross-kb-links --in-place
```

Every untouched `.md` body, BOM/CRLF line ending, YAML comment, custom key order, and existing `id:` is preserved verbatim; re-running `--pin-ids`, `--normalize-types` / `--type-map`, and `--qualify-cross-kb-links` is a clean idempotent no-op (`ids_pinned=0`, `types_normalized=0`, `links_qualified=0`).

---

## 4. Install Bundled Agent Skills & Configure MCP

Install client-native FeS2 skills pointing directly at `fes` / `fes2`:

```bash
# Pick the client(s) you use (writes to project or --dir ~):
fes skill install --target claude      --dir ~
fes skill install --target codex       --dir ~
fes skill install --target antigravity --dir ~
fes skill install --target cursor      --dir ~/kb-shadow
```

Generate or merge `.mcp.json`:

```bash
# Write .mcp.json scoped to a workspace directory:
fes mcp-setup --project -C ~/kb-shadow

# Or print a config-driven snippet that honors ~/.config/fes2/config.toml:
fes mcp-setup --no-cwd
```

If an MCP client cannot find `fes2` via `PATH`, pass `--command ~/.cargo/bin/fes2`.

---

## 5. Daily-Driver Research & Editorial Workflows

Freshly initialized (`fes init --template research|editorial`) and migrated KBs include role-tuned `orient_profiles`:

- **Research worker (`research-worker`):**
  ```bash
  fes orient research-worker <ticket-or-claim-id> --claim worker-1
  fes meta verify <id> --target ^b1 --source-tier 1A --source "<primary-url>" --note "Confirmed figure"
  fes meta sweep <id> --from-proviso sweep.json
  ```
- **Editorial reviser (`editorial-reviser`):**
  ```bash
  fes orient editorial-reviser <draft-id>
  fes patch <draft-id> --expect-hash blake3:... --replace-section Intro --content-file intro.md --dry-run
  fes meta log <draft-id> --kind pass-log --verdict revised --note "Tightened lede and citations"
  ```
- **Editorial fact-checker (`editorial-fact-checker`):**
  ```bash
  fes orient editorial-fact-checker <draft-id>
  fes meta challenge <draft-id> --target quote --quote "exact phrase" --note "Needs primary docket citation"
  fes meta resolve <draft-id> --challenge m-... --note "Replaced with primary filing cite"
  ```
- **Blind-review cold copy (`--cold-copy`):**
  ```bash
  fes orient editorial-reviser <draft-id> --cold-copy --budget 800 --format text
  ```
  Strips all frontmatter fields, `meta_tail` logs, epistemic claims, and linked sections, emitting prose body only while still enforcing `--budget`. Custom `orient_profiles` in `kb.yaml` also support `{<field>}` interpolation (`id: "{parent}"`), `source: siblings` (`from: <field>`, `max`), `source: hubs`, `source: file` (`path` with `#Heading` and `fallback_glob`, strictly confined to KB root), and `meta_tail_cap_words` + `priority_kinds`.

When satisfied, stage and commit only the touched entry and its `.kb/meta/` ledger:

```bash
fes commit <id> -m "Verify primary figures and log editorial pass"
```

Everyday query, semantic search, and linking shortcuts:

```bash
fes tags                                   # Faceted tag counts across KBs
fes timeline 2025-01..2025-12              # Chronological range query (date:asc)
fes query --sort -mtime --limit 10         # Recently modified files first
fes link <src-id> supports <dst-id>        # Idempotent typed relation append
fes --format markdown queue ready          # Render Markdown tables for reports

# Hybrid & semantic retrieval (opt-in incremental embedding)
fes sync --embed                           # Embed new/changed passages into idx_vec_chunk
fes sync --embed -k research               # Embed a single KB only
fes query "rate policy" --mode hybrid      # RRF fusion of FTS5 BM25 + semantic cosine
fes query "rate policy" --mode semantic --rerank   # Cosine scan + cross-encoder rescore
```

- **Lazy ML initialization & model cache:** `get`, `patch`, `queue`, `sync` (without `--embed`), and `query --mode lexical` never initialize ONNX models. Semantic/hybrid queries and `sync --embed` cache ONNX weights in `$FES2_MODEL_CACHE_DIR`, `$XDG_CACHE_HOME/fes2/models/`, or `~/.cache/fes2/models/` (with temp fallback). Set `FES2_EMBEDDER=hash` for deterministic offline smoke runs without model downloads.
- **Unembedded-KB honesty:** If any authorized KB in scope contains unembedded or modified entries, `--mode semantic` and `--mode hybrid` cap `match_verdict` at `weak` and list the unembedded counts in `not_searched` (`semantic_vectors:<kb> (<n> unembedded)`).
- **Lean lexical-only builds (`--no-default-features`):** Reject `--mode semantic`, `--mode hybrid`, `--rerank`, and `sync --embed` with `INVALID_ARGUMENT` (exit code `2`).
- **Running the loopback daemon (`fes2 serve`) safely:**
  - `fes2 serve` binds loopback only (`127.0.0.1`, `::1`, or `localhost`), publishes optional Unix sockets with `0600` permissions via a private `0700` staging directory, and rejects cross-port localhost `Origin` headers (`403`) as well as non-`application/json` `POST /api/v2/rpc` / `POST /mcp` requests (`415`).
  - Browser clients exchange the `0600` token via `POST /auth/session` (`Authorization: Bearer <tok>` or JSON body `{"token": "<tok>"}`) for an ephemeral, TTL-bounded `HttpOnly; SameSite=Strict` `fes2_session` cookie; `GET /auth/session` (`405`), `?token=` query strings (`400`), and raw static master tokens sent as cookies (`401`) are refused.
  - Host filesystem operations (`init`, `migrate`, `feedback`) require local admin authorization (`AuthMode::Local`) and are always rejected over HTTP RPC with `PERMISSION_DENIED`; run them locally from the CLI.

---

## 6. Zero-Regression Smoke Checklist

Run these six checks against your `shadow` library before promoting workflows to daily use:

1. `FES2_LIBRARY=shadow fes health` — confirms every configured KB opened and indexed cleanly.
2. `FES2_LIBRARY=shadow fes orient` — verifies entry counts, schemas, and `research-worker` / `editorial-reviser` / `editorial-fact-checker` profiles.
3. `FES2_LIBRARY=shadow fes lint` — exits `0` with `0` `schema_validation`, `broken_link`, or `duplicate_id` errors (use `FES2_LIBRARY=shadow fes lint --rule broken_link --summary` to inspect pre-limit per-KB `missing` / `unqualified_cross_kb` / `ambiguous_cross_kb` totals across large multi-KB libraries).
4. `FES2_LIBRARY=shadow fes queue ready` — lists unleased, unblocked claimable tasks/drafts cleanly.
5. `FES2_LIBRARY=shadow fes query "test" --limit 5` — confirms FTS5 search and JSON/text rendering.
6. `FES2_LIBRARY=shadow fes orient editorial-reviser <draft-id> --format text` — confirms focal prose, bounded `meta_tail` (`pass_log`/`review`), and linked sources render within `budget_words`.
