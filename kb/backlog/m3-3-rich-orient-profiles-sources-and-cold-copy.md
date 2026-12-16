---
id: m3-3-rich-orient-profiles-sources-and-cold-copy
title: "M3.3: Rich orient_profiles (field interpolation, siblings/hubs/file sources, cold-copy, and word-capped meta_tail)"
type: backlog_item
summary: "Extend orient_profiles with frontmatter field interpolation ({parent}), siblings/hubs/file section sources, per-kind meta_tail word caps and priority_kinds, and --cold-copy body-only blind-review mode."
effort: M
kind: feature
milestone: M3
priority: high
rank: 6
status: in_progress
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0005
tags:
  - m3
  - orient
  - agent-ux
  - editorial
---

# M3.3: Rich `orient_profiles` (field interpolation, `siblings`/`hubs`/`file` sources, `--cold-copy`, and word-capped `meta_tail`)

## Goal

Give multi-role agent conductors complete declarative `orient_profiles` parity so workers receive exact budgeted task, sibling, hub, map, and pass-log context—and cold readers receive clean body-only blind copies—directly from `fes2`.

## Scope

- **Field interpolation on `source: entry` (`fes2-engine`):** Resolve `{<field>}` placeholders (such as `{parent}`) from the focal entry frontmatter, gracefully skipping missing optional refs without erroring.
- **New `orient` section sources (`fes2-model`, `fes2-engine`):**
  - `source: siblings` — load entries sharing the focal entry reference field (`from: <field>`, bounded by `max`).
  - `source: hubs` — expand focal hub/topic reference fields with bounded `max` and lenient `keep`.
  - `source: file` — load a static workspace Markdown path (with optional `fallback_glob` + `#heading` section extract), enforcing strict canonical KB-root containment (`OUTSIDE_KB_ROOT` on `..` or symlink escapes).
- **Word-capped `meta_tail` & `priority_kinds` (`fes2-model`, `fes2-engine`):** Allow `meta_tail` word caps per role so long verification or pass histories summarize older counts and fit within `budget_words`.
- **Blind-review `--cold-copy` (`fes2-model`, `fes2-engine`, `fes2-surfaces`):** Add `--cold-copy` to `fes orient` (and `cold_copy: true` in MCP `kb_orient`) to strip all frontmatter fields, `meta_tail`, and linked sections, emitting prose body only.

## Acceptance Criteria

- `orient_profiles` using `id: "{parent}"`, `source: siblings`, `source: hubs`, `source: file` (including section extract and fallback glob), and word-capped `meta_tail` work across CLI, JSON, and MCP with strict path containment tests blocking traversal escapes.
- `fes orient <profile> <id> --cold-copy` omits every frontmatter field and `.kb/meta/` record from JSON and text output while still honoring `--budget`.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
