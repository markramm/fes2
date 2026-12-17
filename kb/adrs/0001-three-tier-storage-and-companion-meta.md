---
id: adr-0001
adr_number: "0001"
title: "Three-tier storage: slim Markdown entries, per-entry .kb/meta/ JSONL, and SQLite WAL index + leases"
type: adr
status: accepted
date: "2026-12-16"
deciders:
  - mark
tags:
  - storage
  - identity
  - concurrency
---

# ADR-0001: Three-tier storage, entry identity, and byte-preserving patches

## Context

In Pyrite v1, storing *everything* inside each entry's YAML frontmatter—or splitting truth inconsistently between config files, `.md` files, and SQLite—created four operational failures at ~28,000 entries:

1. **Frontmatter bloat:** Editorial pieces in `drafts` accumulated 700+ lines (>200 KB) of append-only `editorial_notes`, `fact_check_log`, and pass histories inside YAML frontmatter, burying the prose body in editors (VS Code, Obsidian) and forcing custom >64 KB byte scanners in external queue scripts.
2. **YAML serialization noise & dialect drift:** Round-trip YAML emitters (`ruamel.yaml`) silently rewrote 5.5%–25.6% of hand-edited files, and YAML 1.2 unquoted scalars (`decision: yes`, leading-zero `"0010"`, unquoted `#` or colons) broke YAML 1.1 readers (`PyYAML`).
3. **High-churn coordination dirtying Git:** Worker task claims and conductor absorption passes edited `.md` files directly, causing shared `.git/index` staging collisions across 4–6 parallel workers and breaking 2-hour file-`mtime` liveness heuristics.
4. **Index lag:** Manual `index sync` (~1s+ per Python CLI call) left SQLite behind disk edits, forcing operator UIs and queue wrappers to bypass the index and scan `.md` files directly.

## Decision

### 1. Three storage tiers by durability and owner

| Tier | Location | Tracked in Git? | Holds | Rebuildable? |
| :--- | :--- | :--- | :--- | :--- |
| **1. Authoritative Entries** | `<kb>/**/*.md` | **Yes** | Universal base fields (`id`, `title`, `type`, optional `summary`, `tags`, `aliases`), type-declared domain fields, and Markdown prose body. | Source of truth |
| **2. Companion Meta-Ledger** | `<kb>/.kb/meta/<encoded-id>.jsonl` | **Yes** | Append-only "facts *about* fields/blocks/quotes" and logs: `verification`, `sweep`, `comment`, `pass_log`, `work_log`, `review`, `absorption`, plus declared custom kinds. | Source of truth (per-entry file avoids cross-entry merge conflicts) |
| **3. Local SQLite WAL** | `$XDG_CACHE_HOME/fes2/<lib>-<hash8>.db` | **No** | **(a) Derived Index:** `kb.yaml` hash stamp, FTS5, dynamic field facets, headings/`^block-id`/line spans, protocol projection tables.<br>**(b) Runtime Leases:** Active worker claim TTLs, `run_id`, heartbeats, `fes2 serve` watcher lease. | **(a)** 100% rebuildable from Tiers 1 & 2.<br>**(b)** Ephemeral runtime state only. |

### 2. Entry identity, ID grammar, and filesystem safety

- **Universal base fields:** Every entry supports `id`, `title`, and `type` (required on `create`), plus optional `summary` (`text`), `tags` (`list<text>`), and `aliases` (`list<text>`).
- **ID grammar:** Valid pinned `id`s match lowercase ASCII `^[a-z0-9][a-z0-9._/-]{0,199}$` with no `..` segments, no leading/trailing `/`, and no consecutive `//`. IDs are compared case-insensitively on case-insensitive filesystems (APFS/NTFS) to prevent file collisions (`DUPLICATE_ID` `lint` error and `load_problems` deterministic path-sorted tie-breaker when two branch-merged files claim the same `id`).
- **Companion file path encoding:** `.kb/meta/<encoded-id>.jsonl` percent-encodes `/` as `%2F` so path-derived IDs (e.g., `notes/sub/foo` on unpinned hand-authored files) map cleanly to one flat directory `<kb>/.kb/meta/` without nested folder ambiguity or traversal. Deleting an entry removes its `.kb/meta/<encoded-id>.jsonl` file (Git history retains prior versions); `fes2 lint` flags orphaned `.kb/meta/*.jsonl` files with no matching entry.
- **Walk predicate:** One shared function governs every walk, write placement, and reconciler: `*.md` (case-folded) beneath the KB root, excluding dot-prefixed segments (`.git/`, `.kb/`), `_templates/` (case-folded), and `README.md` (case-folded). Symlinks escaping the KB root are refused (`OUTSIDE_KB_ROOT`).

### 3. Byte-preserving patch contract, locking, and safe YAML 1.1/1.2 quoting

- `fes2` never parses an existing `.md` file into a struct and re-emits the whole frontmatter.
- **Per-KB lock + whole-file `blake3` CAS:** Every write acquires an exclusive advisory lock (`flock` on `<kb>/.kb/.write.lock`), reads the target file's current bytes, verifies `blake3(bytes) == expected_content_hash` when supplied (refusing mismatches immediately with `CONFLICT`, `retryable: true`—never attempting guesswork merges across unknown intermediate states), applies surgical byte-span edits (`set`, `append`, `remove`, `unset`, and body heading/block edits), validates the resulting document against `TypeSpec` + active Protocols, writes to a sibling temporary file with `fsync`, and atomically `rename`s into place.
- **Patch-scoped validation for legacy entries:** While `create` enforces strict whole-entry validation, `patch` scopes validation to caller-touched frontmatter fields (`set`, `append`, `remove`, `unset`) and `state_requirements` affected by touched fields or a state transition. Pre-existing untouched legacy/undeclared fields, legacy enum values, or legacy entry `type`s on disk do not block unrelated edits, body patches, or `--unset` cleanup, whereas any caller-introduced undeclared field, invalid value on a touched declared field, or forbidden state transition is still rejected (`VALIDATION_FAILED` / `TRANSITION_DENIED`).
- **Unsafe YAML refusal & comment/indent preservation:** Files whose frontmatter uses YAML anchors/aliases (`&x`, `*x`), merge keys (`<<`), duplicate keys, or a root-level flow mapping (`{...}`) are readable if valid YAML, but `patch` refuses to edit them (`UNSAFE_YAML_CONSTRUCT`, `retryable: false`) rather than risking corruption. UTF-8 BOMs and CRLF line endings are preserved as-is on existing files. Frontmatter span scanning handles column-0 `# comment: colon` lines inside indented lists/maps without truncating key spans, and `append` on block sequences inserts at the existing indentation while preserving header, interior, inline, and trailing comments.
- **Safe scalar & map-key emission:** Any string scalar or `Value::Object` map key `fes2` writes that could parse ambiguously across YAML 1.1 and YAML 1.2 (`yes`, `no`, `on`, `off`, `y`, `n`, `true`, `false`, `null`, `~` in any case when typed `text`; leading-zero numbers like `"0005"` / `"0123"` or FIPS `"06037"`; ISO dates like `"2026-01-01"`; `:`, `#`, whitespace, YAML punctuation/indicator prefixes, or backslashes) is double-quoted.
- **No placeholder pollution:** `create` writes `id`, `title`, `type`, caller-supplied fields, and non-empty schema `default`s—never empty strings (`effort: ""`) or zero sentinels. An idempotent `patch` that changes zero bytes writes nothing and returns `outcome: "noop"` (exit `0`).

### 4. Uniform `.kb/meta/<encoded-id>.jsonl` envelope & well-defined staleness anchoring

Each line in `.kb/meta/<encoded-id>.jsonl` is a compact UTF-8 JSON object:

```json
{
  "id": "m_01J...",
  "ts": "2026-12-16T13:10:00Z",
  "actor": "agent:claude-opus-4-6",
  "kind": "verification",
  "target": { "kind": "field", "name": "per_diem_rate" },
  "value_hash": "blake3:9f2c...",
  "supersedes": null,
  "data": {
    "level": "record",
    "proviso_record": "rec_88a1",
    "sha256": "e3b0c442...",
    "quote": "$118.50 per detainee day"
  }
}
```

Four deterministic `target` shapes determine `value_hash` and automatic `stale` detection at index/read time:

1. **`null` (entry-level record):** Used by `work_log`, `pass_log`, `review`, `sweep`, and `absorption`. Never becomes content-stale automatically (may expire by `retest_after` or supersession).
2. **`{ "kind": "field", "name": "<field>" }`:** `value_hash` is `blake3(rfc8785_jcs(parsed_field_value))` (using the schema-typed normalized value, so `118.5` and `118.50` on a `number` field hash identically). Flipping or deleting the field marks the record `stale`.
3. **`{ "kind": "block", "id": "<block_id>" }` or `{ "kind": "heading", "slug": "<slug>" }`:**
   - For `block`, `BlockSpan` captures the full enclosing Markdown block (`start_line..=end_line`): multi-line paragraph, blockquote, table, single list item (with wrapped continuations) for trailing `^block-id`, or whole list / immediately preceding fenced code block for standalone `^block-id` (ignoring inline math such as `x ^2` or `10 ^6` and any markers inside backtick/tilde code fences, including 4-backtick/tilde nested fences). `value_hash` strips the trailing/standalone `^block-id` marker and computes `blake3(collapse_ascii_ws(block_text))`, so pure line-wrap reflows and LF/CRLF differences keep the hash stable while middle-line edits flip verifications to `stale`. `--replace-block` replaces the full span, normalizes payload line endings to the file's LF/CRLF convention, and preserves trailing vs. standalone `^block-id` placement.
   - For `heading`, `value_hash` is `blake3(collapse_ascii_ws(heading_subtree))` down to the next sibling/ancestor heading of `<=` level. Editing text inside that section marks the record `stale`, while pure line-wrap reflow does not.
4. **`{ "kind": "quote", "text": "<exact_claim_text>" }`:** `value_hash` is `blake3(collapse_ascii_ws(text))`. At index/read time, the record is `fresh` iff `collapse_ascii_ws(entry_body).contains(collapse_ascii_ws(text))`; changing `$118.50` to `$142.00` anywhere in the quoted claim immediately flips it to `stale` without fragile character offsets.

Built-in `kind`s: `verification`, `sweep`, `comment`, `pass_log`, `work_log`, `review`, and `absorption` (custom `kind`s may be declared in `kb.yaml`).

### 5. Synchronized derived index (no directory-`mtime` blind spots)

- SQLite runs in `WAL` mode with `synchronous = NORMAL` and `busy_timeout = 10000`.
- SQLite stores `blake3` of each KB's `kb.yaml`; any schema hash change triggers an automatic re-projection of that KB's derived rows.
- Because POSIX directory `mtime` does **not** change when an existing child file is edited in place, CLI commands stat every walked `.md` and `.kb/meta/*.jsonl` file in the **target KB(s) only** (`(mtime_ns, size, inode)` compared against indexed metadata)—skipping the walk only when a local `fes2 serve` daemon holds an active `notify` watcher lease refreshed within the last `250ms` (overridable via `--sync`).

## Consequences

- Opening any draft, timeline event, or research ticket in VS Code, Zed, or Obsidian shows clean ~15-line frontmatter + prose.
- Prose and field verification staleness is mathematically exact and resilient to Markdown line wrapping.
- Deleting `<library>.db` loses only in-flight worker lease timers, never entries, pass logs, reviews, comments, or verification stamps.

## Implementation Status

- **Shipped (`M1`, `M2a`, Wave D):** Three-tier `.md` + `.kb/meta/<encoded-id>.jsonl` + SQLite WAL index and leases (`idx_lease`), per-KB `.write.lock` + `blake3` CAS patcher with full multi-line `^block-id` spans, YAML comment/indent preservation, safe YAML 1.1/1.2 scalar/key quoting, patch-scoped legacy validation (`[[m3-patcher-block-spans-yaml-comments-and-legacy-validation]]`), and walk containment (`ignore_globs` + `OUTSIDE_KB_ROOT`).
- **Evolved in code:** Default `fes delete` now retains `.kb/meta/<encoded-id>.jsonl` with a `work_log` deletion tombstone (`verdict: "deleted"`, exempted from `orphan_meta` lint) instead of deleting the ledger; pass `--purge-meta` to remove the companion ledger (`[[m3-commit-move-delete-and-index-lock-retry]]`).
- **Still planned:** Replacing `fes2 serve`'s periodic polling loop with a debounced OS `notify` watcher lease (`[[m3-daemon-notify-watcher-and-concurrent-wal-readers]]`), eliminating `BEGIN IMMEDIATE` locks on unchanged read syncs (`[[m3-large-corpus-read-lock-and-sql-query-pushdown]]`), and fail-closed cache DB / canonical KB-root lease keying (`[[m3-queue-claim-validation-lease-ownership-and-cache-split-brain]]`).
