---
id: get-no-fields-ignored-in-json-output
title: get --no-fields is ignored in JSON output
type: backlog_item
effort: XS
kind: bug
milestone: M3
priority: high
rank: 0
status: proposed
touches:
  - fes2-surfaces
tags:
  - agent-ux
---

# get --no-fields is ignored in JSON output

## Problem

`fes get --no-fields` omits frontmatter `fields` in text output but is ignored in JSON output. Agents read JSON (piped stdout defaults to JSON, and MCP returns JSON), so the flag does nothing on the surface that needs it most.

## Reproduction

On a migrated timeline KB entry with a large `claims` list (body about 9 KB):

```bash
fes get <kb>:<entry-a> --format text | wc -c              # 44771
fes get <kb>:<entry-a> --format text --no-fields | wc -c  # 9226
fes get <kb>:<entry-a> --json | wc -c                     # 113257
fes get <kb>:<entry-a> --json --no-fields | wc -c         # 113257, `fields` still present (37203 bytes)
```

## Acceptance

- `--no-fields` omits `fields` in `json`, `jsonl`, `yaml` and `markdown` output, as it does in `text`.
- A red-first test pins the JSON behaviour.
- The MCP `get` tool exposes the same option, if it does not already.
