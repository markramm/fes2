---
id: m3-schema-docs-and-nested-defaults
title: "M3.x: Document nested schema & state rules and evaluate nested defaults/CLI flags"
type: backlog_item
effort: S
kind: docs
milestone: M3
priority: low
rank: 35
status: proposed
tags:
  - m3
  - schema
  - docs
---

# M3.x: Document nested schema & state rules and evaluate nested defaults/CLI flags

## Goal

Document `object.properties`, `list.items`, `state_requirements` (including `any_item_matches`), and `unique_while_open` in CLI help and user/agent docs so callers can author schemas without reading source code, and evaluate nested property defaults plus dotted CLI `-f obj.prop=val` shorthands.

## Acceptance Criteria

- Authoritative user/CLI docs cover `object.properties`, `list.items`, `state_requirements`, `any_item_matches`, and `unique_while_open`.
- Nested default/coercion and dotted `-f`/`--set` flag tradeoffs are documented and decided.
