# FeS2

FeS2 (`fes`) treats a folder of Markdown files as a database that people and coding agents share. The files stay plain Markdown in Git, readable and editable by any tool. FeS2 adds a search index, an optional schema, a record of which claims someone checked, and a way for agents to take a task without colliding.

It is a Rust rewrite of [Pyrite](https://github.com/pyrite-wiki/pyrite). One binary, no server, no import step.

> **Alpha (`v0.1.0`).** Command names and the `kb.yaml` format may still change; your notes are plain Markdown either way. Design feedback is welcome in the issues.

## Why

Coding agents already keep notes, plans and tickets in Markdown. Then they `grep` and read whole files, cannot tell which notes are still true, and two of them can start the same ticket. FeS2 gives them three things:

1. **Search and links instead of reading files.** Ranked search, tags, `[[wikilinks]]`, ordinary `[text](other.md)` links and backlinks over the files you already have. In our [benchmark](docs/adr-0005-benchmark.md), finding notes and their backlinks used 25× fewer tokens than reading every matching file. A query takes about 10 ms on 170 entries and about 80 ms on 28,000.
2. **Claims that know when they are out of date.** Record that a sentence, heading or field was checked against a source. When anyone edits it, in any editor, FeS2 marks that claim stale and shows what changed.
3. **Task claims that expire.** An agent claims a task with a time limit. The claim lives in a local cache, not in Git, so an agent that crashes leaves no stuck ticket and no stray diff.

None of this needs a schema. Start on any folder of Markdown and add structure when you want it.

## Thirty seconds

Two files, no configuration. Output is JSON when piped and plain text on a terminal.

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

# Without FeS2: grep lists files. It cannot rank them, follow links, or say what is still true.
grep -ril rollback .

# 1. Ranked search, and what links to the runbook
fes query rollback --format text
fes links runbook --format text

# 2. Record that the line was checked, then edit the file in any editor...
fes meta verify runbook --target ^sla --source-tier 1A --source load-test-2026-12 \
  --note "Measured p99 41s"
cat > runbook.md <<'EOF'
# Production Runbook

Keep rollback latency under 90 seconds. ^sla
EOF

# ...and FeS2 reports that one claim as stale, with the change
fes meta stale-diff runbook
```

Task claims need a few typed fields, so they appear in the demo below.

## Install

`fes` and `fes2` are the same program; `fes` is shorter to type. Prebuilt binaries cover Apple silicon Macs and Linux (x86_64 and arm64).

<!-- doc-test: skip -->
```bash
# Prebuilt binary, checked against the release's SHA-256 sums
curl -fsSL https://raw.githubusercontent.com/markramm/fes2/main/scripts/install.sh | sh
# without semantic search, a smaller binary:  ... | sh -s -- --variant lexical

# cargo-binstall (prebuilt)
cargo binstall --git https://github.com/markramm/fes2 fes2

# Homebrew
brew tap markramm/fes2 https://github.com/markramm/fes2
brew install markramm/fes2/fes2

# From source: Rust 1.89+ and a C compiler (SQLite is bundled)
cargo install --locked --git https://github.com/markramm/fes2 fes2
```

- **Intel Macs** have no prebuilt binary, because the ONNX runtime used for semantic search has no Intel Mac build. Build from source with `--no-default-features`, or use `brew install --HEAD`; both leave out semantic search.
- **Linux:** the semantic build needs glibc 2.39 (Ubuntu 24.04, Debian 13); the lexical build runs on glibc 2.35 (Ubuntu 22.04, Debian 12).
- **Browser downloads on macOS:** the binary is not signed, so macOS blocks it. Run `xattr -d com.apple.quarantine fes` in the unpacked folder. The install script and Homebrew are not affected.

Release archives and `SHA256SUMS.txt` are on the [releases page](https://github.com/markramm/fes2/releases). Upgrade checks are in [`docs/api-versioning.md`](docs/api-versioning.md#upgrading-fes2--fes).

## A guided tour

`fes demo` builds a small sample KB in a new folder and walks through the daily loop: an overview, a search, the queue of ready tasks, claiming a task, and a checked claim that went stale. It does not touch your configuration.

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

## Adopting it in three steps

### 1. Any folder of Markdown

Point `fes` at a folder with `-C <dir>`, or run it inside one. No `kb.yaml`, no migration, no changes to your files.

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

### 2. Types, a task queue and agent setup

`fes init` writes a `kb.yaml` from a template (`notes`, `research`, `editorial`, `software`, `vibecheck` or `empty`). Types give entries fields and states, so agents can pull work from a queue.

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

`fes skill install` adds a skill file for your coding agent (`claude`, `codex`, `cursor`, `antigravity` or `pi`), and `fes mcp-setup` writes an MCP configuration if you prefer MCP to the CLI.

<!-- doc-test: skip -->
```bash
# Install bundled agent skill (CLI-first) and optional .mcp.json
fes skill install --target claude --dir ~    # or --target pi | codex | cursor | antigravity
fes mcp-setup --project

# Change a field only if the file is still the version you read, then commit just this entry
HASH="$(fes get task-01 --json | jq -r '.content_hash')"
fes patch task-01 --expect-hash "$HASH" --append tags=verified
fes queue submit task-01 --worker worker-a --note "CAS guard tested"
fes commit task-01 -m "Add CAS guard to patcher"
```

### 3. Checked claims

Record which sentence was checked, against which source, and how strong the source is (tiers `1A`, `1B`, `2`, `3`). The records live in `.kb/meta/<id>.jsonl`, next to the notes and in Git.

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

# Someone changes the checked sentence; the record is now stale
fes patch claim-latency --replace-block ^bench1 \
  --content "Benchmarked at 4.4ms p99 after follow-up run. ^bench1"

fes meta stale-diff claim-latency
```

For primary sources, FeS2 works with [Proviso](https://github.com/pyrite-wiki/proviso): attach archived documents with `fes artifact`, and record searches that found nothing with `fes meta sweep --from-proviso`. See [`docs/proviso-integration.md`](docs/proviso-integration.md).

FeS2 keeps its own design records and backlog in [`kb/`](kb/), so you can try it on a real KB:

<!-- doc-test: repo-root expect-exit=0 expect-text="backlog_item" -->
```bash
fes -C kb orient --format text
fes -C kb queue ready --format text
fes -C kb lint --summary --format text
```

## How it works

- **The files are the truth.** Markdown and `kb.yaml` are canonical. Verification records are append-only JSON lines in `.kb/meta/`. Both are in Git.
- **The index is a cache.** A SQLite database outside the repository (under `$XDG_CACHE_HOME/fes2`) holds full-text search, fields, links and, optionally, embeddings for semantic search. When a command fails because it is damaged, FeS2 moves it aside, rebuilds it from the files and warns you.
- **Writes never clobber.** `fes patch` changes a field, a heading's section or a block and leaves every other byte alone, comments and key order included. Pass the hash of the version you read and the write is refused if the file changed since. See [`docs/how-fes2-edits-your-files.md`](docs/how-fes2-edits-your-files.md).
- **One engine, three front ends.** The CLI, the MCP server (`fes2 mcp`) and the local HTTP daemon (`fes2 serve`) all send the same requests to the same engine and return the same errors. `fes schema export` prints that contract (operations, error codes, events, versions) as JSON, with no KB needed.

### Working with Git

Two people can append verification records to the same file on different branches. A merge driver keeps both:

<!-- doc-test: skip -->
```bash
# Merge verification records by keeping every distinct record from both sides
git config merge.fes-meta.driver "fes meta merge-driver %O %A %B"
echo "**/.kb/meta/*.jsonl merge=fes-meta" >> .gitattributes
```

`fes meta merge-driver` writes every distinct record from both sides to the merged file, sorted by time.

### Lint in CI

A GitHub Action fails a pull request on broken links, schema errors or stale claims, and annotates the lines. It works on a plain Markdown folder too.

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

Inputs and outputs are in [`docs/fes-lint-action.md`](docs/fes-lint-action.md).

## Not done yet

- Storage backends other than files, and a client for a remote daemon.
- Access control per collection, with scoped tokens. The checks are already in the engine; the configuration is not.
- A language server and a static site generator.

## Documentation

[`docs/README.md`](docs/README.md) indexes everything. Good places to start:

- [Agent integrations](docs/agent-integrations.md): Claude Code, Codex, Cursor, Pi and others; CLI, MCP or daemon.
- [`kb.yaml` reference](docs/kb-yaml-reference.md) and [how FeS2 edits your files](docs/how-fes2-edits-your-files.md).
- [Architecture](docs/architecture.md), the [design principles](kb/design.md) and the [ADRs](kb/adrs/).
- [JSON contracts](docs/json-contracts.md), [versioning](docs/api-versioning.md) and the [verification record format](docs/meta-format.md).
- [Contributing](CONTRIBUTING.md), [AGENTS.md](AGENTS.md), [security](SECURITY.md) and the [code of conduct](CODE_OF_CONDUCT.md).

## License

Dual-licensed under the [Apache License 2.0](LICENSE-APACHE) or the [MIT License](LICENSE-MIT), at your option.
