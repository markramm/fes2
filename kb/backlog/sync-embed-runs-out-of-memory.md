---
id: sync-embed-runs-out-of-memory
title: "`fes sync --embed` runs out of memory on a 211-entry KB and saves nothing"
type: backlog_item
summary: "On a 16 GB Mac, embedding this project's own KB used so much memory that macOS killed the process and swap nearly filled the disk. Nothing was stored, so a retry starts again from zero."
effort: M
kind: bug
priority: high
rank: 10
status: accepted
touches:
  - fes2-index
tags:
  - semantic
  - embeddings
  - memory
milestone: M5
---

# `fes sync --embed` runs out of memory on a 211-entry KB and saves nothing

## Problem

Seen on 7d23b14, release build with default features, macOS on Apple silicon with 16 GB of memory, daemon off. The KB is this repository's `kb/` (211 entries).

`fes sync --embed --json` was killed with signal 9 after 109 seconds. Free disk fell from about 7 GB to 152 MB while it ran and returned to 11 GB afterwards, which points to swap. An earlier run also stored nothing, and free disk was down to 633 MB when it ended.

After both runs, `fes query … --mode semantic` reported `211 unembedded` and returned no hits. Other builds and tests were running on the machine, so the exact peak is not known.

## What the code shows

The cause is not confirmed. Two facts from `crates/fes2-index/src/vector/store.rs`:

- `embed_and_store_chunks` embeds 64 passages at a time. Memory for a batch grows with its size and its longest passage. Whether that explains this much, or whether the ONNX runtime keeps memory between batches, needs measuring.
- It holds every vector until the whole KB is embedded, then writes them in one transaction. A run that is killed loses all of its work.

## Scope

1. Measure peak memory for this KB at several batch sizes, for example 1, 8, 16 and 64. Start with a few entries and set a memory limit, so that a test cannot fill the machine's swap.
2. Fix the cause. Smaller batches and grouping passages by length are the first things to try.
3. Store results as they are produced, so an interrupted run resumes where it stopped. An entry must not count as embedded until all of its chunks are stored: `collect_pending_entries` treats any stored chunk as complete.

## Acceptance Criteria

- `fes sync --embed` finishes on this repository's `kb/` with peak memory under 1.5 GB, and the PR gives the measured figure and the command.
- Killing it partway and running it again embeds only what is missing, and leaves no entry partly embedded. A test covers this with `FES2_EMBEDDER=hash`.
- A semantic query on the embedded KB returns hits with nothing listed as unembedded.
- The docs say how much memory and time embedding needs, or that it is bounded.
