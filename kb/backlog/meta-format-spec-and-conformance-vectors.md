---
id: meta-format-spec-and-conformance-vectors
title: "Meta-ledger format: written spec, format version, and language-neutral conformance vectors"
type: backlog_item
effort: M
kind: docs
milestone: M3
priority: high
rank: 1
status: accepted
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0001
  - adr-0008
---

# Meta-ledger format: written spec, format version, and language-neutral conformance vectors

## Why

`.kb/meta/<encoded-id>.jsonl` is becoming a shared format, not an fes2 internal:
- A downstream Python bridge already reads it to rebuild moved frontmatter fields, using a hand-copied `fnv1a_128` and its own reading of the record shape.
- Pyrite has a held interop ticket to read and preserve sidecars. A follow-on would surface moved fields natively, so Pyrite users get the same frontmatter cleanup.
- Static-site and validation scripts will read `sources`, `claims` and `verification` from meta once their KBs migrate.

Today the contract exists only in code:
- ADR-0001 §4 documents the `%2F` percent-encoding, but not the bounded `<prefix>--h<32-hex fnv1a_128>.jsonl` form used for ids over 180 characters (`fes2-model/src/id.rs` `encoded_meta_filename`).
- Nothing documents how migration maps v1 fields into records: `data.source_key`, `data.pass_index`, `raw_text`-only items, a `verdict` lifted to the record's top level, and `v1_snapshot` comments.

Every independent reader re-derives this. Any change to it breaks them silently. ADR-0001 also says the ledger design is still being validated in daily use, which is the reason to version it now.

## Scope

- **Written spec** (`docs/meta-format.md`, linked from ADR-0001 §4) and **fix ADR-0001** to match `meta.rs` (`author` + string `target`), with `meta_format_version`:
  - **Declaration & version marker in `kb.yaml` (no `version:` bump):** Keep `version: 1` (or omit `version:`); signal meta strictly through `meta_format_version: <n>` and per-type `meta_fields: [...]` (including sub-keys like `sources[].verified`, `claims[].outcome`, `provenance.agent_confidence`). Unknown `meta_format_version` degrades gracefully (reads content, ignores `.kb/meta/`, reports diagnostic warning). Deleting `.kb/` must never make entries unreadable.
  - **Never-meta list & closed split-lists (checked after canonical key folding):** Never allow declaring `id`, `type`, `title`, body, `links`, `tags`, `date`, `status`, `summary`, `sources`, `claims`, `corrections`, `aliases`, `assignee`, `lifecycle`, `_schema_version` as whole fields. Closed split sub-keys: `sources[]` (`verified`, `verified_by`, `archive_url`, `confidence`), `claims[]` (`outcome`, `checked`, `read`, `found_by`, `verified_by`), all other never-meta fields: none. Refuse any other sub-key declaration.
  - **Filename encoding:** direct `%`->`%25` / `/`->`%2F` percent-encoding AND the >180-byte `<prefix>--h<32-hex fnv1a_128>.jsonl` form (`fes2-model/src/id.rs` `encoded_meta_filename`), including exact UTF-8 byte bounds, ids containing `/`, literal `%2f`, and case-only differences on case-insensitive filesystems.
  - **Record envelope (pinned to `meta.rs`):** `id, ts, author, kind, target, quote, value_hash, anchored_excerpt, source_ref, scope, verdict, resolved, supersedes, data, note` (`author` + string `target`), `data.source_key`, `data.source_index`, `data.item_id` (replacing `v1_claim_id`), public vs internal keys, and delete boundary (keep ledger with `work_log` record whose `verdict` is `deleted`, ensuring re-created ids never read through `deleted`).
  - **`value_hash` & staleness:** `sha256:<hex>` over RFC 8785 (JCS) canonical JSON of the checked value excluding closed split-list keys (YAML 1.2 core schema, dates as strings, no `Infinity`). Hash mismatch reads as stale (reported, never current); absent split value reads as unknown (never `false`/`"unverified"`).
  - **Move-only-declared, rebuild, inverse (`inline`), bounded writeback, identity & rename/delete:** deterministic rebuild rules, move-then-inline round trip, untouched-keys byte identity, bounded-read writeback preservation + `META_ITEM_UNMATCHED` + item-level `remove`, id/type stability, numeric values, and orphan/rename/delete handling.
- **Language-neutral conformance vectors** under `tests/conformance/meta/` using one directory per class (plain JSON `{input, expected}` files, no code, ready to copy into shared `conformance/meta/` once frozen):
  - `filename/`: short id, `%`, literal `%2f`, `/`, non-ASCII, 180/181-byte boundary, >180-byte `fnv1a_128` hash, and case-only collision cases;
  - `parse/`: `.jsonl` inputs with expected parsed records (including blank/malformed lines to skip, `deleted` boundary, unknown `meta_format_version` graceful degrade, and L0 read with `.kb/` deleted returning identical content);
  - `rebuild/`: records -> rebuilt declared fields/sub-keys (`pass_index`/`source_index` ordering, `source_ref` & `data.item_id`, `sha256:` JCS `value_hash` fresh vs stale, unknown != `false`, lifted `verdict`, orphaned records excluded & reported, ignoring internal snapshots);
  - `convert/`: `kb.yaml` declaration (including sub-keys), never-meta whole-field refusal, out-of-closed-split-list sub-key refusal, move-only-declared (no declaration -> 0 moves), untouched-keys byte identity, id/type stability, numeric `priority`, and bounded-read writeback (`META_ITEM_UNMATCHED` & hash-changed stale);
  - `inline/`: move-then-inline round-trip vectors (split `sources[]`/`claims[]`, list log, mapping log, string log, and an entry with nothing declared).
- **fes2 runs all vectors in CI.** A change to encoding, envelope, JCS hashing, or rebuild rules either updates the vectors with a `meta_format_version` bump or fails CI.

## Acceptance criteria

- `docs/meta-format.md` exists, ADR-0001 §4 links to it, and ADR-0001 matches `meta.rs` (`author` + string `target`).
- `kb.yaml` stays `version: 1` (or unchanged) with `meta_format_version` and per-type `meta_fields`; never-meta & out-of-list sub-key declarations are refused; unknown `meta_format_version` degrades gracefully; deleting `.kb/` leaves L0 content reads unchanged.
- fes2's CI tests pass every vector across `filename/`, `parse/`, `rebuild/`, `convert/`, and `inline/`.
- An external reader can pass `filename/` and `rebuild/` (including RFC 8785 JCS `sha256:` `value_hash`) using only `docs/meta-format.md` and the JSON vectors, without reading fes2 source.
- A deliberate encoding, hashing, or rebuild change without a `meta_format_version` bump fails CI.
