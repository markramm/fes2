---
id: m4-static-assets-http-routes-and-vibecheck-template
title: "M4: Path-contained HTTP static asset routes (/api/v2/assets/:kb/...) and bundled vibecheck template"
type: backlog_item
summary: "Add path-contained GET/POST /api/v2/assets/:kb/... routes on fes2 serve for screenshots, comps, and inline images, plus a bundled InitTemplate::Vibecheck starter schema."
effort: S
kind: feature
milestone: M4
priority: medium
rank: 3
status: accepted
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0003
  - adr-0010
tags:
  - m4
  - assets
  - http
  - templates
  - ui
blocked_by:
  - m3-image-embed-lint-fix-and-mount-read-only
  - m4-http-ui-surface-batch-cors-sse-replay-and-schema
---

# M4: Path-contained HTTP static asset routes and bundled `vibecheck` template

## Goal

Let external web UIs and native apps render and upload KB-local static assets (screenshots, design comps, diagrams, PDFs) safely under `ReadScope` and canonical path containment, and ship a ready-to-use `vibecheck` project-planning template.

## Scope

- **Path-contained static asset routes (`fes2-surfaces/src/daemon_http.rs`):**
  - Add authenticated `GET /api/v2/assets/:kb/<rel_path>` (strict `ReadScope` + canonical KB-root containment, safe `Content-Type` + `X-Content-Type-Options: nosniff` + `Content-Security-Policy: sandbox` for active types like SVG/HTML) and `POST /api/v2/assets/:kb/<rel_path>` (requires `Capability::Write`, respects `read_only`, `O_EXCL`/atomic write, bounded upload size).
- **Bundled `InitTemplate::Vibecheck` (`fes2-model/src/templates.rs`, `fes2-surfaces`):**
  - Add starter schema template with `comp`, `framework_note`, `adr`, `design`, `milestone`, and `backlog_item` types plus `builder` and `architect` `orient_profiles`.

## Acceptance Criteria

- HTTP tests verify authorized image/asset upload & fetch, `403`/`PERMISSION_DENIED` on unauthorized or `read_only` KBs, and strict path-traversal/symlink rejection.
- `fes init --template vibecheck` initializes a lint-clean KB with valid `orient_profiles`.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
