---
id: get-many-returns-the-entries-it-found
title: get_many returns the entries it found
type: backlog_item
summary: Over RPC one missing id fails the whole read; the CLI and MCP return the rest.
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-surfaces
  - fes2-engine
tags:
  - interop
---

# get_many returns the entries it found

## Problem

Found in [[spike-drive-fes2-as-an-engine-from-outside]]. Over RPC, one missing id in `get_many` fails the whole call with `NOT_FOUND`, and the entries that exist are not returned. The error does not say which others were fine. `fes get a b` and MCP `kb_get` return what they found and list the rest as skipped. A `["get", "a", "b"]` line in `fes batch` fails as the RPC does. A host that reads a page of entries while someone deletes one has to ask again without it, or send separate `get` requests, which are answered one by one.

## Acceptance Criteria

- Test: `get_many` over HTTP and the socket, and `get` with several ids in `fes batch`, return the entries found and list each skipped id with its error.
- It fails only when no id resolves, as MCP does.
- For the maintainer: this changes the shape of an answer in `/api/v2`. An opt-in parameter would keep the present one.
