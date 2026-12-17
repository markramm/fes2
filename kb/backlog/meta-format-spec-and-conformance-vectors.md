---
id: meta-format-spec-and-conformance-vectors
title: "Meta-ledger format: written spec, format version, and language-neutral conformance vectors"
type: backlog_item
effort: M
kind: docs
milestone: M3
priority: high
rank: 0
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

- **Written spec** (`docs/meta-format.md`, linked from ADR-0001 §4), with a `record_format_version` (confirm naming vs `meta_format_version`):
  - **Declaration & version marker in `kb.yaml`:** `version: 2`, `record_format_version: <n>` beside it, and per-type list of fields kept in the record file (never `id`, `type`, `title`, `tags`, `aliases`, or `links`). A reader learns from `kb.yaml` alone where every field lives and refuses an unknown `record_format_version` before opening any record file.
  - **Filename encoding:** both the direct `%2F`/`%25` percent-encoded form and the hashed `<prefix>--h<32-hex fnv1a_128>.jsonl` form for ids over 180 bytes (`fes2-model/src/id.rs` `encoded_meta_filename`), including exact UTF-8 byte bounds, case-only differences on case-insensitive filesystems, and stating that `/` is disallowed in new Format-2 ids (encoded only for legacy ids).
  - **Record envelope (pinned to code):** resolve the ADR-0001 (`actor` + object `target`) vs code (`author` + string `target`) discrepancy once and pin the canonical envelope, required keys, record kinds, and which fields are public/stable vs internal.
  - **v1 migration mapping & rebuild rules:** `source_key`, `pass_index`, `raw_text`, lifted `verdict`, `v1_snapshot` comments, and deterministic rebuild rules turning records back into v1-shaped field values (list / mapping / string).
  - **Inverse (`inline`), untouched keys, identity, rename/delete & hand edits:** move-then-inline round-trip contract, byte-identical preservation of untouched entry keys, id & type stability, numeric value preservation, and what tools do with record files on rename, delete, or orphan records.
- **Language-neutral conformance vectors** under `tests/conformance/meta/` using one directory per class (plain JSON `{input, expected}` files, no code, ready to mirror into shared `conformance/records/` once frozen):
  - `filename/`: short id, `%`, `/`, non-ASCII, exactly 180 and 181 bytes, >180-byte `fnv1a_128` hash, and case-only collision cases;
  - `parse/`: `.jsonl` inputs with expected parsed records, including blank and malformed lines to skip;
  - `rebuild/`: records -> expected rebuilt v1 fields (list, mapping, string, `pass_index` ordering, lifted `verdict`, ignoring internal snapshots);
  - `convert/`: v1 frontmatter + `kb.yaml` declarations -> expected records, untouched-keys byte identity, id-less / id-differs-from-filename / `_`-and-`-` type stability, and numeric `priority`;
  - `inline/`: move-then-inline round-trip vectors (list log, mapping log, string log, `sources`, `claims`, and an entry with nothing declared).
- **fes2 runs all vectors in CI.** A change to encoding, envelope, or rebuild rules either updates the vectors with a `record_format_version` bump or fails CI.

## Acceptance criteria

- `docs/meta-format.md` exists and ADR-0001 §4 links to it; both the hashed-filename rule and the canonical envelope (`author` / `target`) are pinned.
- `kb.yaml` carries `record_format_version` and per-type declared record fields; unknown versions are refused loudly before reading records.
- fes2's CI tests pass every vector across `filename/`, `parse/`, `rebuild/`, `convert/`, and `inline/`.
- An external reader can pass `filename/` and `rebuild/` using only `docs/meta-format.md` and the JSON vectors, without reading fes2 source.
- A deliberate encoding or rebuild change without a version bump fails CI.
