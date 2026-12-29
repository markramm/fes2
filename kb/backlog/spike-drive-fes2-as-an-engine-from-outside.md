---
id: spike-drive-fes2-as-an-engine-from-outside
title: "Spike: what a host program needs to use FeS2 as its engine"
type: backlog_item
summary: "Pyrite's proposed ADR-0058 puts entry files, the index, meta ledgers and the write lock behind an engine interface that FeS2 could also implement. Find out which operations FeS2 already offers, over which transport, at what cost, and what is missing."
effort: M
kind: spike
priority: medium
rank: 15
status: accepted
touches:
  - fes2-surfaces
  - fes2-engine
tracks:
  - adr-0003
tags:
  - interop
  - spike
milestone: M5
---

# Spike: what a host program needs to use FeS2 as its engine

## Question

Could a program such as Pyrite run on FeS2 through its public surfaces alone, and which surface should it use: the CLI, `fes batch`, or `fes2 serve` over HTTP or the Unix socket?

Pyrite's ADR-0058 (proposed, in `kb/adrs/` of pyrite-wiki/pyrite) names four ports: entry files, the index, meta ledgers and the lock. ADR-0059 (also proposed) adds the caller, passed as data on every call. Both may change; this spike is evidence for that decision and commits FeS2 to nothing.

## Scope

1. A table with one row per operation in those two ADRs: the FeS2 command or RPC that does it, or "missing", or "differs" with how. Include value-level writes (set, append, remove, unset), reading an unreadable entry, refusals and their error shape, compare-and-swap, and who the caller is.
2. A small script outside the crates that reads, queries, writes and handles a refusal through each transport.
3. Timings on a synthetic KB of about 5,000 entries: first call, warm read, warm query and one write, for each transport. Keep each run to about a minute.
4. A recommendation: which transport, and the shortest list of missing operations. Say whether in-process bindings look worth a spike of their own; do not build them.

Out of scope: changes to Pyrite, new public commands or RPC methods, and real KB data.

## Acceptance Criteria

- A note in `kb/notes/` holds the table, the timings with the exact commands, and the recommendation.
- Every "works" row was run, not read from the docs.
- Each missing operation worth adding is filed as a `proposed` ticket for the maintainer.
