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

- **Written spec** (`docs/meta-format.md`, linked from ADR-0001), with a `format_version`:
  - filename encoding: both the direct and the hashed form, with the exact character rules and the 180-byte bounds;
  - the record envelope and required keys; record kinds;
  - the v1-migration mapping (`source_key`, `pass_index`, `raw_text`, lifted `verdict`, snapshots);
  - the rebuild rules that turn records back into v1-shaped field values (list / mapping / string);
  - append-only and tombstone semantics;
  - which fields readers may rely on, and which are internal.
- **Conformance test cases** (`tests/conformance/meta/`) that are language-neutral and readable without fes2:
  - id → filename pairs, covering short ids, slashes, non-ASCII ids and ids over 180 characters;
  - `.jsonl` inputs with the expected parsed records, including malformed lines to skip;
  - migration inputs (v1 frontmatter) with the expected records;
  - records with the expected rebuilt v1 fields.
- **fes2 runs the cases in CI.** A change to the format either updates the cases with a `format_version` bump or fails.
- **A version marker on disk**, so readers can refuse a version they don't know. For example, `meta_format_version` in kb.yaml v2, or a header record.

## Acceptance criteria

- `docs/meta-format.md` exists and ADR-0001 §4 links to it. The hashed-filename rule is documented.
- fes2's own tests pass every conformance case: filename encoding, parse, migrate and rebuild.
- An external reader passes the filename and rebuild cases using only the spec and the cases, without reading fes2 source.
- A deliberate encoding change without a `format_version` bump fails CI.
