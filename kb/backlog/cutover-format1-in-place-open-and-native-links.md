---
id: cutover-format1-in-place-open-and-native-links
title: "Format 1 compatibility: open v1 and schema-less KBs in place, read native links:, accept format-1 field types, opt-in strict fields"
type: backlog_item
effort: M
kind: feature
milestone: M3
priority: critical
rank: 0
status: accepted
subtask_of: m3-migration-and-production-cutover
---

# Format 1 compatibility: open v1 and schema-less KBs in place, read native links:, accept format-1 field types, opt-in strict fields

## Why

Under the shared KB file format contract (Format 1 = canonical Markdown files with optional `kb.yaml`; Format 2 = opt-in per-KB declared record files), FeS2 must be able to open and serve existing Format-1 KBs directly in place without requiring `fes migrate` or rewriting `kb.yaml`:

1. **`kb.yaml` version & schema-less KBs:** Today FeS2 requires `version: 2` for live operations, rejects `version: 1` or omitted `version:`, cannot open a directory of Markdown files that has no `kb.yaml`, and treats `schema_version` as an alias of `version` (even though `schema_version` is the KB author's own revision counter in Format 1).
2. **Native `links:` list of objects:** Format-1 entries store typed links in `links: [{target, relation, kb?, note?}]`. Today FeS2 does not index `links:` objects as graph edges unless `fes migrate` rewrites them into top-level per-relation keys.
3. **Format-1 field type names:** Today FeS2 rejects Format-1 type names (`checkbox`, `datetime`, `object-ref`, `multi-select`, `string`) unless converted.
4. **Opt-in strictness on undeclared fields:** Today FeS2 refuses `create`/`patch` whenever a frontmatter key is not declared in `kb.yaml`. Under the format contract, unknown frontmatter keys are legal by default (emitted as lint warnings), and strict refusal of undeclared fields is opt-in per KB or per type.

## Scope

- **Open Format-1 and schema-less KBs in place:**
  - Open KBs with `version: 1`, absent `version:`, legacy FeS2 `version: 2`, or no `kb.yaml` at all, leaving `git status` completely clean on register/sync/list/search/get.
  - Stop treating `schema_version` as an alias of `version`. Preserve unknown `kb.yaml` keys if FeS2 ever updates `kb.yaml`.
  - Keep `version: 1` (or leave `version:` alone) even when a KB uses `meta_fields` + `meta_format_version` — moving meta out of frontmatter is NOT a `version:` bump.
  - Continue refusing unsupported future `version:` (> 2) clearly without modifying files, whereas an unknown `meta_format_version` degrades gracefully (reads entry content normally, skips `.kb/meta/`, and reports a diagnostic warning).
- **Native `links:` graph indexing:**
  - Index Format-1 `links: [{target, relation, kb?, note?}]` entries directly into `idx_edge` alongside top-level relation fields and body wikilinks, without requiring migration or rewriting frontmatter.
  - Surface them in `neighbors`, `backlinks`, `graph`, and `lint` (including cross-KB `kb:` qualifiers).
- **Accept Format-1 field type names natively:**
  - Accept `text`, `number`, `date`, `datetime`, `checkbox`, `select`, `multi-select`, `object-ref`, `list`, `tags` (and `string` as a read-side synonym) in `kb.yaml` parsing and validation alongside FeS2's own synonyms (`boolean`, `timestamp`, `sequence`, `object`, `ref`, `ref_list`).
  - Unknown field types in Format-1 `kb.yaml` are treated as `text` and reported once in `fes lint`, not rejected as fatal schema errors.
- **Opt-in strict undeclared fields:**
  - Make allowing undeclared frontmatter fields the default for Format-1 KBs (preserving values on `create`/`patch` with a `fes lint` warning), with an explicit per-KB / per-type `kb.yaml` opt-in for strict refusal (and per-KB / per-type override on Format-2 KBs).

## Acceptance criteria

- Opening a synthetic Format-1 KB (no `version:` key, Format-1 field types, `links:` list of objects) and a schema-less KB (no `kb.yaml`) succeeds on `sync`, `query`, `get`, `neighbors`, and `lint`, leaving `git status --porcelain` empty.
- `links: [{target: other-id, relation: supports}]` appears in `fes neighbors` and `fes backlinks` without running `fes migrate`.
- `kb.yaml` with `schema_version: 2` and no `version:` is treated as Format 1 (not Format 2).
- A KB with an unknown `meta_format_version` (e.g. `99`) still reads entry content normally, skips `.kb/meta/`, and emits a clear warning (and deleting `.kb/` never prevents reading entries).
- `fes create` / `fes patch` with an undeclared field succeeds on a Format-1 KB by default (and emits a `fes lint` warning), while a KB/type opting into strict mode refuses it.
