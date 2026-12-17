---
id: m4-api-versioning-and-cli-version-management
title: "M4: HTTP/MCP API versioning policy and CLI version management"
type: backlog_item
summary: Formalize HTTP/MCP API version negotiation and backwards-compatibility contracts alongside CLI build/schema version inspection and upgrade checks.
effort: M
kind: feature
milestone: M4
priority: high
rank: 5
status: accepted
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0009
tags:
  - m4
  - api
  - versioning
  - cli
  - contracts
subtask_of: m4-api-ui-readiness-and-public-launch
---

# M4: HTTP/MCP API versioning policy and CLI version management

## Goal

Give external UIs, automations, and long-lived installations stable version contracts across the HTTP/SSE/MCP daemon APIs and predictable CLI/schema version management.

## Scope

- **API Versioning & Capability Negotiation (`fes2-model`, `fes2-surfaces`):**
  - Codify `/api/v2` compatibility guarantees, additive evolution vs. breaking `/api/v3` policy, deprecation response headers, and `GET /api/v2` capability/schema discovery metadata (including supported API version range and feature flags).
  - Document MCP protocol/tool-contract versioning alongside the static 15-tool contract (`[[adr-0003]]`).
- **CLI & Schema Version Management:**
  - Enrich `fes --version` / `fes version --format json` with semantic binary version, git commit/build metadata, supported API version, `kb.yaml` schema version, and SQLite index schema version.
  - Detect out-of-date SQLite cache schema versions or unsupported future `kb.yaml` schema versions cleanly with actionable upgrade diagnostics instead of raw SQL or parse failures.
  - Document release packaging, upgrade compatibility, and binary version management (`homebrew` / cargo / checksummed releases).

## Acceptance Criteria

- External clients can inspect `GET /api/v2` and `fes version --format json` to verify API, `kb.yaml`, and index schema compatibility programmatically.
- Running a newer/older binary against mismatched `kb.yaml` or cache index versions emits structured, actionable diagnostics with contract tests covering version mismatch behavior.
