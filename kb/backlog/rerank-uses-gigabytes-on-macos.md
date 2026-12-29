---
id: rerank-uses-gigabytes-on-macos
title: "`--rerank` uses about 2 GB of memory on macOS for a handful of passages"
type: backlog_item
summary: "The reranker still lets ONNX Runtime pick CoreML, the cause of the sync --embed memory problem. Nine passages took 2 GB."
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-index
tags:
  - semantic
  - memory
---

# `--rerank` uses about 2 GB of memory on macOS for a handful of passages

## Problem

Measured on macOS on Apple silicon while fixing [[sync-embed-runs-out-of-memory]]. A semantic query with `--rerank` over nine hits on this repository's `kb/` peaked at 2.0 GB:

```bash
fes -C kb query "knowledge base index" --mode semantic --limit 60 --rerank --format ids
```

With one hit the peak was 233 MB. A query can rerank up to 64 passages, which has not been measured.

## Likely cause

`init_fastembed_reranker` in `crates/fes2-index/src/vector/embed.rs` leaves ONNX Runtime's device choice at its default, which picks CoreML on macOS. For the embedder, that default was the cause of the memory use. `FastEmbedReranker::rerank` also scores all passages in one run.

## Scope

1. Measure peak memory and time with CoreML and with the CPU, for 1, 9 and 64 passages. Set a memory limit while testing.
2. Use the CPU (`with_auto_device(AutoDevicePolicy::PreferCPU)`), and smaller runs if they are still needed.
3. Check whether scores and order change, because the reranker model is also quantized.

## Acceptance Criteria

- `--rerank` on 64 passages peaks under 1 GB on macOS, and the PR gives the measured figure and the command.
- The PR says how the ranking changed, if it did.
