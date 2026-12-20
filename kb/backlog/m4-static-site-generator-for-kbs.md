---
id: m4-static-site-generator-for-kbs
title: "M4: Static site generator for publishing public KB and project sites"
type: backlog_item
summary: "Publish static HTML sites from any fes2 KB with visibility filtering, wikilink resolution, feeds, and deterministic incremental builds."
effort: M
kind: feature
milestone: M5
priority: medium
rank: 1
status: deferred
touches:
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0010
tags:
  - m4
  - ssg
  - publishing
  - docs
subtask_of: m4-editor-lsp-and-polish
---

# M4: Static site generator for publishing public KB and project sites

## Goal

Publish clean, static HTML websites directly from any `fes2` knowledge base—supporting public-facing views of GitHub-hosted KBs or public project hubs generated from a `software` KB living in the same repository as code or in a companion repo.

## Scope

- **Collection & Visibility Filtering:** Honor collection/visibility policies compatible with `[[authz-collection-acls-scoped-tokens-and-retention]]` (`[[adr-0010]]`) so private collections, restricted fields, and internal workflow metadata are never emitted to static artifacts.
- **Markdown, Wikilink & Anchor Rendering:** Resolve `[[kb:id]]`, `[[id#heading]]`, `[[id^block-id]]`, backlinks, tags, timelines, and typed field views (ADRs, backlog cards, components, notes) into static HTML routes and stable anchor permalinks.
- **Themes, Templates & Feeds:** Support customizable site templates/themes, navigation indexes, search index assets (client-side JSON/minisearch), and RSS/Atom feeds.
- **CLI Integration & Incremental Builds:** Add `fes2 site build` (and clean watch/preview ergonomics) with deterministic output paths suitable for GitHub Pages and static CDN deploys.

## Acceptance Criteria

- Generating a site from a mixed public/restricted KB or a `software` KB produces valid, self-contained static HTML with resolved wikilinks and zero leakage of non-public collections or internal `.kb/meta` working notes.
- Re-running static site generation on an unchanged KB produces byte-identical output and passes automated integration tests.
