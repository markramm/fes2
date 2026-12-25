---
id: m4-adopt-existing-vault-and-inspector-a11y
title: "M4: Cold-start vault adoption (fes adopt), embedded Web Inspector a11y, and org-transfer metadata prep"
type: backlog_item
summary: "Add non-destructive fes adopt for existing Markdown/Obsidian vaults, complete keyboard navigation and ARIA roles in the embedded GET / Web Inspector, and prepare repo metadata for pyrite-wiki/fes2."
effort: M
kind: feature
milestone: M4
priority: medium
rank: 0
status: done
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0005
tags:
  - m4
  - ux
  - release
---

# M4: Cold-start vault adoption (`fes adopt`), embedded Web Inspector a11y, and org-transfer metadata prep

## Status (checked 2026-12-21, main @ 927d761)

**Shipped:** `fes adopt` and keyboard access in the Web Inspector. The state before this work: there was no `fes adopt`, and the Web Inspector had ARIA labels on its panes and filters, but its only key handler was Enter in the search box. Repository URLs still point at `markramm/fes2` until the transfer.

## Goal

Promote the remaining unshipped front-door items from `kb-fes2-ecosystem:fes2-upstream-public-release-readme-and-web-inspector` into `fes2/kb` alongside `[[m4-front-door-v010-wedge-and-demo-polish]]`:

1. **Cold-start vault adoption (`fes adopt` / `fes init --from-existing`):** Provide a guided, non-destructive command that inspects an existing plain Markdown / Obsidian / Pyrite folder, infers safe starter `kb.yaml` v2 types and `ignore_globs`, previews findings with `--dry-run`, and never mutates existing notes unless explicitly asked.
2. **Embedded `GET /` Web Inspector accessibility (`daemon_http_inspector_ui.rs`):** Complete keyboard navigation (roving tabindex / arrow / Escape / Enter), semantic ARIA roles and live status announcements across the bundled CSP-safe read-only inspector.
3. **Org-transfer package/repo metadata readiness:** Prepare repository URLs, crate metadata (`Cargo.toml`), Homebrew tap URLs, and release workflow links for the `markramm/fes2` → `pyrite-wiki/fes2` transfer when `pyrite-wiki` org refresh executes.

## Acceptance Criteria

- `fes adopt --dry-run` inspects an existing plain-Markdown or Obsidian vault and proposes a valid `kb.yaml` v2 without modifying any `.md` files.
- Keyboard-only navigation (tabs, cards, Escape) and semantic ARIA roles and live regions in the embedded `GET /` Web Inspector are covered by HTML assertions in `daemon_http_inspector::tests`. An automated accessibility audit (for example axe-core) is deferred to a later release.
- Crate metadata and release URLs have a clean, single-switch update checklist ready for the `pyrite-wiki/fes2` org transfer.
