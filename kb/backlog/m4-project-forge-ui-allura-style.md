---
id: m4-project-forge-ui-allura-style
title: "M4: External Allura-style project hub UI over the fes2 API"
type: backlog_item
summary: "Build a customizable external project-hub UI over the versioned fes2 API surfacing software-KB wikis, discussions, tickets/backlog, ADRs, commits, and PRs."
effort: L
kind: epic
milestone: M4
priority: medium
rank: 22
status: proposed
touches:
  - fes2-surfaces
  - fes2-engine
tracks:
  - adr-0003
  - adr-0009
  - adr-0010
tags:
  - m4
  - ui
  - forge
  - software-kb
  - external-app
---

# M4: External Allura-style project hub UI over the `fes2` API

## Goal

Build a clean, customizable, Apache Allura-inspired external web application on top of the versioned `fes2` HTTP/SSE API (`[[m4-api-versioning-and-cli-version-management]]`) and collection authorization (`[[authz-collection-acls-scoped-tokens-and-retention]]`) that turns a `software` KB (co-located in a code repo or linked alongside it) into an integrated project workspace.

## Scope

- **API-Driven External App:** Decoupled frontend/UI talking strictly to `fes serve` `/api/v2/*` RPC, query, graph, and `/api/v2/events` SSE endpoints using scoped tokens.
- **Customizable Tool-Tab Project Hub:** Single project shell with customizable enabled tools inspired by Allura:
  - **Wiki / Docs & Components:** Rendered entries, `[[wikilink]]` graph navigation, backlinks, and live component/ADR browsers.
  - **Tickets & Pull-Kanban Backlog:** Interactive board/list views backed by `queue board`, `queue ready`, `pull-next`, filters, and dependency graphs.
  - **Threaded Discussions & Reviews:** Comment/review/annotation threads backed by entry bodies and `.kb/meta/` append logs.
  - **Commits & Pull Requests:** Cross-linked code activity views linking commits/PRs to backlog tickets, ADRs, validations, and components.

## Acceptance Criteria

- Project hub loads and updates live over `fes serve` `/api/v2/*` + SSE with scoped-token enforcement (unauthorized collections stay hidden).
- Supports toggling/reordering project tool tabs per repository/KB via declarative config and supports end-to-end ticket, ADR, discussion, and wiki workflows without bypassing `fes2` validation/lint contracts.
