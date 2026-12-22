---
id: queue-unpark-records-answer
title: "Let fes queue unpark record the answer to an [ASK] atomically"
type: backlog_item
effort: S
kind: feature
milestone: M4
priority: medium
rank: 0
status: proposed
tags:
  - queue
  - asks
  - meta
---

# Let `fes queue unpark` record the answer to an `[ASK]` atomically

## Problem

Answering a human `[ASK]` takes two calls. `fes queue unpark` already clears the schema-declared park fields (`parked_awaiting_field`, `retest_after_field`) under the write lock, with `--expect-hash`, `--force` and `--dry-run`. But it cannot record the answer itself, so a client must also call `meta log`. If the second call fails, or another writer gets in between, the item is back in the queue with no record of the answer, or the answer is logged on an item that is still parked.

Companion apps (`lodestone`) make the two calls today.

## Proposal

- Add `--answer <text>` (and `--author <who>`) to `fes queue unpark`, the matching field on the `queue_unpark` RPC request, and the MCP `queue_act` unpark action.
- When given, append the answer as a `.kb/meta/` record and clear the park fields under one `KbWriteLock`, after the `--expect-hash` check. Either both happen or neither does.
- Without `--answer`, unpark behaves exactly as now.

## Open question

Parking in fes2 sets a field, not a status. Check whether any schema in use also moves `status` when parking (for example `parked` → `accepted`). If one does, decide whether unpark should restore the status from the schema's state machine, or leave status alone.

## Acceptance Criteria

- `fes queue unpark <id> --answer "..."` writes the answer record and clears the park fields atomically across CLI, HTTP RPC and MCP; a failed CAS check writes neither.
- The answer record names the `[ASK]` it answers and its author, and shows up in `queue pulse`.
- The unparked item returns to `queue ready`.
- `unpark` without `--answer` is unchanged (existing tests still pass).
