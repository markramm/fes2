---
id: m4-editor-lsp-and-polish
title: "M4: Built-in fes2 lsp for VS Code / Zed / Neovim and remote mount evaluation"
type: backlog_item
kind: milestone
status: planned
milestone: M4
priority: medium
effort: M
blocked_by:
  - m2-core-protocols-queues-and-daemon
tracks:
  - adr-0002
  - adr-0003
  - adr-0005
touches:
  - fes2-engine
  - fes2-surfaces
tags:
  - milestone
  - lsp
  - dx
rank: 16
---

# M4: Built-in `fes2 lsp` for IDE ergonomics

## Goal

Give humans editing KB Markdown files in VS Code, Zed, or Neovim real-time schema, link, and provenance intelligence directly from the `fes2` binary—without a separate web editor.

## Scope

1. **`fes2 lsp` (Stdio Language Server)**
   - Respect `[[adr-0003]]` §2 `.fes2-library.toml` containment rules on workspace startup (never indexing paths escaping the workspace unless listed in `trusted_library_files`).
   - Autocomplete `[[kb:id]]` and `[[id]]` wikilinks (matching titles, `aliases`, and `identifiable` IDs across readable KBs in the active library).
   - Hover previews over `[[wikilinks]]` and `ref` fields showing entry title, type, effective status, summary, and any `stale` verification warnings.
   - Go-to-definition (`gd` / Cmd+Click) resolving `[[kb:id#heading]]` and `[[id^block-id]]` across multi-root KB folders.
   - Live diagnostics on save/change: `kb.yaml` enum/type/protocol violations, broken links, `DUPLICATE_ID` collisions, and fields/quotes whose `verifiable` hash in `.kb/meta/<encoded-id>.jsonl` just became stale.
2. **Optional Loopback/Tailscale Read-Only WebDAV Spike**
   - Evaluate whether an opt-in read-only WebDAV mount adds value for mobile/tablet reading or Obsidian vault browsing, gated on an explicit multi-principal auth ADR if write scoping is ever desired.

## Acceptance Criteria

- `fes2 lsp` passes automated LSP protocol integration tests covering completion, hover, go-to-definition, live schema/staleness diagnostics, and untrusted-clone path-containment refusal within `<20ms` per request.
- Human IDE workflow test in VS Code / Zed verifies live diagnostic updates when editing a verified field scalar in an `.md` entry.
