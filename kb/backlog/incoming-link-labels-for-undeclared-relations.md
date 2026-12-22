---
id: incoming-link-labels-for-undeclared-relations
title: Label incoming links correctly when the KB does not declare the relation
type: backlog_item
summary: "Incoming links show as amends_from / amended_by_from on KBs with no relations block, instead of amended_by / amends."
effort: S
kind: bug
priority: low
rank: 0
status: accepted
touches:
  - fes2-index
tags:
  - cli
  - hallway-friction
milestone: M4
---

# Incoming links with an undeclared relation are labelled `amends_from` / `amended_by_from`

## Decision (2026-12-22)

Accepted for M4. It does not block v0.1.0.

## Problem

`fes neighbors` names an incoming link by the inverse that the KB's `relations:` block declares. When the relation is not declared there, `expand_incoming` in `crates/fes2-index/src/neighbors.rs` appends `_from` to the stored name.

On Pyrite's `kb/`, whose `kb.yaml` declares no relations, that yields `amends_from` and `amended_by_from`. Neither is a relation the KB uses. The second reads as an inverse of an inverse, so a reader cannot tell which ADR amends which. A KB that declares `amends: { inverse: amended_by }` is labelled correctly.

## Scope

- Label an incoming `amends` link `amended_by`, and an incoming `amended_by` link `amends`, when the KB does not declare them.
- Decide where the built-in inverses come from (for example the relation names the bundled templates already declare), and what an unknown relation is called. The reply already carries `direction: incoming`, so the stored name alone would be unambiguous.
- Keep filtering by relation working for both the stored name and the label.
- `wikilink_from` uses the same fallback. Decide whether it changes too, because clients may read it.

## Acceptance Criteria

- On a KB with no `relations:` block, incoming `amends` and `amended_by` links are labelled `amended_by` and `amends`.
- No label ends in `_by_from`.
- A declared inverse still wins over any built-in one.
- If `wikilink_from` or another existing label changes, `docs/json-contracts.md` and the changelog say so.
