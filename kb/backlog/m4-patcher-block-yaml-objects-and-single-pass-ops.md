---
id: m4-patcher-block-yaml-objects-and-single-pass-ops
title: "M4: Emit clean block YAML for edited objects/lists in fes2-patch and parse frontmatter once per patch"
type: backlog_item
summary: "Replace minified JSON-in-YAML emission in yaml_emit.rs with readable multi-line block YAML for edited Object and List<Object> fields, preserve sibling item comments on structured list edits, and parse frontmatter once per apply_patch_ops call."
effort: M
kind: refactor
milestone: M4
priority: medium
rank: 8
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-patch
  - fes2-engine
tracks:
  - adr-0001
tags:
  - m4
  - patcher
  - yaml
  - wave-d
---

# M4: Emit clean block YAML for edited objects/lists in `fes2-patch` and parse frontmatter once per patch

## Goal

Make `fes2-patch`'s byte-preservation guarantee hold for human-authored nested `object` and `list`-of-`object` fields (`claims[]`, `sources[]`, `schedule`, `verdicts`), not just top-level scalars:

1. **Multi-line block-YAML emission (`crates/fes2-patch/src/yaml_emit.rs`):** Replace `serde_json::to_string` fallback on `Value::Object` and `Value::Array` of objects with clean, properly indented, YAML 1.1/1.2 hazard-quoted block YAML so editing `claims`, `sources`, or nested objects never collapses them into single-line minified JSON (`- {"assertion":"...","id":"c1"}`).
2. **Surgical list-of-object item edits (`patcher.rs`):** Preserve untouched sibling items and inline YAML comments byte-for-byte when appending or removing a structured list item by item key (`id` / `source_ref` / exact value).
3. **Single-pass `apply_patch_ops` (`patcher.rs`):** Parse frontmatter once per `apply_patch_ops` batch (and scan the Markdown body lazily only when body/section/block ops are present) instead of re-parsing the full document `N + 2` times for `N` ops.
4. **Evaluate replacing archived `serde_yaml = "0.9"`:** Document (or execute if low-risk and offline-clean) the migration path off deprecated `serde_yaml` to an actively maintained YAML 1.2 parser while keeping all `patch_oracle` proptests green.

## Acceptance Criteria

- Patching a `type: object` or `list`-of-`object` field (`claims`, `sources`, `meta inline`) emits readable block YAML with zero single-line JSON blobs and passes `verify_untouched_frontmatter_keys` + `patch_oracle` proptests.
- Appending or removing an item from a block-YAML list preserves untouched sibling items and comments.
- Multi-op `apply_patch_ops` parses frontmatter once and skips body scanning on frontmatter-only patches.
- All protected pins (`patch_oracle.rs`, `replace_body_proptest.rs`, `meta_format_conformance.rs`) pass cleanly.
