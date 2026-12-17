---
id: cutover-write-through-claims-and-declarative-dispatch-rules
title: "Queue: write-through claims visible to v1 tools, and declarable dispatch rules (epics, human gating, blocked_by)"
type: backlog_item
effort: M
kind: feature
milestone: M3
priority: high
rank: 0
status: accepted
subtask_of: m3-migration-and-production-cutover
---

# Queue: write-through claims visible to v1 tools, and declarable dispatch rules (epics, human gating, blocked_by)

## Why

The Dec 17 shadow trial showed two gaps that make it unsafe to run fes alongside Pyrite and existing automation scripts.

**Leases are invisible on disk.** A `fes queue claim` lease leaves `status: open` in the file and writes no `assignee`. Every script that reads frontmatter or `kb task list` sees a leased task as free, so during dual-running two dispatchers double-claim. In the other direction, fes won't claim a Pyrite `in_progress` task (`expected one of [open]`). Leases live in `$cache/leases.db`: the code review reproduced a double claim by giving a second worker a different `FES2_CACHE_DIR`, so cloud routines, sandboxes or a cleared cache also double-claim. The default TTL (30 min) is shorter than a typical research pass.

**The ready queue doesn't encode the workflow's dispatch rules.** On a production research KB, `fes queue ready` returns 33 while the existing dispatcher returns 9. The extra 24 are 22 `epic-*` tasks, one human-assigned task (e.g. `assignee: alice`) and one `research-conductor:epic`. `fes queue retest-due` lists 164 against the existing dispatcher's 44, because fes doesn't skip human-assigned tasks, tasks with a `human_step`, or tasks with `blocked_by`.

## Scope

- A write-through claim mode (per KB in `kb.yaml`, or `--durable` made fit for this): on claim, patch `status` and `assignee` into the file under CAS. On release or expiry, restore or park. The lease DB remains a fast lock, not the only record. Document that ephemeral leases are single-host only.
- Claim from v1 states (`in_progress` with an expired or empty assignee) when configured.
- Queue rules declarable in `kb.yaml`: exclude by id prefix or type (epics), by assignee pattern (`alice`, `conductor:*`, `*-conductor:*`), and by the presence of `parked_awaiting`, `human_step` or unresolved `blocked_by`. Apply the same rules to `retest-due`.
- Heartbeat guidance, or a configurable default TTL per KB.

## Acceptance criteria

- After `fes queue claim`, `git diff` shows `status`/`assignee` changed, and Pyrite's `kb task list` shows the task claimed.
- Two claims with different `FES2_CACHE_DIR` values: exactly one succeeds in write-through mode.
- On a production research KB shadow with the declared rules, `fes queue ready` equals the existing dispatcher's ready set (9) and `retest-due` equals its `retest_due` set (44), on the same snapshot.
