---
id: a-second-submit-keeps-its-note
title: A second submit keeps its note
type: backlog_item
summary: Submitting an item already in review reports success and drops the note.
effort: S
kind: bug
priority: medium
rank: 23
status: accepted
touches:
  - fes2-engine
tags:
  - agent-ux
  - queue
---

# A second submit keeps its note

## Problem

`queue_act` `submit` on an item that is already in review reports `transition:review` as if it had worked, but the note is written nowhere. It happens when a worker submits again to add something the reviewer needs, such as a commit hash or a second fix. The worker believes the reviewer has it.

It also happens when the second submit comes from another worker: the first submit released the lease, so nothing stops it, and the reply is the same.

`transition` to the status an item already has does the same with its `reason`. In both, the work log is written only when the file or the status changed (`exec_queue_submit` in `crates/fes2-engine/src/queue/workflows.rs`, and the same test in `queue/mod.rs`).

## Reproduction (main @ 3e0c7a5, MCP over stdio)

In a new KB from `fes init --template software`, with an accepted `backlog_item` named `i-high`:

```text
queue_act {"action":"claim","id":"i-high","worker_id":"w1"}
queue_act {"action":"submit","id":"i-high","worker_id":"w1","note":"first note"}   -> transition:review
queue_act {"action":"submit","id":"i-high","worker_id":"w1","note":"second note"}  -> transition:review
kb_meta_list {"id":"i-high"}  -> records=1, "accepted -> review: first note"
```

`fes queue submit i-high --worker w1 --note cli-note` answers the same way and also leaves one record.

## Acceptance Criteria

- A note given to `submit` for an item already in review is either kept in the work log or refused with an error that says so. Which one is open.
- The reply does not report a transition when the status did not change.
- `transition` to the current status treats its `reason` the same way.
- Tests cover the same worker and a different worker.
