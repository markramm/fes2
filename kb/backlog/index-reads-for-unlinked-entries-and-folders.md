---
id: index-reads-for-unlinked-entries-and-folders
title: Index reads for unlinked entries and folders
type: backlog_item
summary: A host has to page through the whole KB to find entries with no links or below a folder.
effort: S
kind: feature
priority: low
rank: 0
status: proposed
touches:
  - fes2-surfaces
  - fes2-engine
tags:
  - interop
---

# Index reads for unlinked entries and folders

## Problem

Found in [[spike-drive-fes2-as-an-engine-from-outside]]. Pyrite's index interface has reads that FeS2 cannot answer in one call:

- entries with no links in or out;
- entries in a folder: `path=` matches one exact path, not a prefix.

A host has to page through the KB and ask for each entry's neighbors. A graph in one call is covered by [[m4-graph-snapshot-rpc-and-stage0-virtual-vaults]].

## Acceptance Criteria

- `query` can select entries with no links, counting only links from KBs the caller may read.
- `query` can select entries below a folder.
- Both combine with other filters, paging and counts, on the CLI, RPC and MCP.
