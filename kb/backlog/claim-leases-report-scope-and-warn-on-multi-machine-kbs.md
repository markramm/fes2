---
id: claim-leases-report-scope-and-warn-on-multi-machine-kbs
title: "Claims: report where the lease lives, and warn when ephemeral leases cannot cover a multi-machine KB"
type: backlog_item
effort: S
kind: feature
milestone: M4
priority: medium
rank: 0
status: done
touches:
  - fes2-engine
  - fes2-surfaces
  - fes2-index
tags:
  - queue
---

# Claims: report where the lease lives, and warn when ephemeral leases cannot cover a multi-machine KB

## Decision (2026-12-22)

Accepted, and to be done before v0.1.0, with one change: messages and docs say that ephemeral leases coordinate **one machine only**. They must not offer a shared daemon as the way out, because `fes serve` accepts only loopback connections and the remote client ([[m2b-6-remote-daemon-client-and-retention-lint]]) is deferred to M5.

## Problem

`claimable` guarantees atomic, idempotent claims only within one lease store. Ordinary (ephemeral) leases live in the local SQLite cache, so two machines working the same KB through Git (for example a workstation and a cloud agent session) each have their own lease table and can both claim the same task. Nothing in the output says so. [[m3-queue-claim-validation-lease-ownership-and-cache-split-brain]] closed the same problem across two caches on one machine; this item is the cross-machine case, which remains until [[m2b-6-remote-daemon-client-and-retention-lint]] provides a shared coordinator.
## Scope

Claims are for coordinating agents that share one fes2 instance: today, a local swarm on one host. They are good enough for reversible agent work, where a rare duplicate claim wastes effort but does no harm. They are not meant to govern one-way doors; anything that must happen exactly once belongs in a dedicated queue or behind a human gate. This item makes that boundary visible rather than extending claims across machines.

## Measured (main @ f7c6fb2, scratch KB with a `claimable` type)

On one lease store the guarantees hold:

- 10 concurrent `queue claim` on one ticket: exactly 1 succeeds, 9 get `LEASE_HELD`.
- Repeat claim by the holder renews; release by another worker is refused naming the owner; a second release is a no-op.
- 12 concurrent `queue pull-next` on 12 tickets: 12 distinct claims, no duplicates.
- TTL expiry frees the task; `blocked_by` gates both `ready` and direct `claim`.

With two lease stores (`XDG_CACHE_HOME` pointed elsewhere, standing in for a second machine):

```bash
fes queue claim kb:t4 --worker mac                          # claimed
XDG_CACHE_HOME=/other fes queue claim kb:t4 --worker cloud  # also claimed
```

With `--durable` the second store is refused ("durably claimed on disk by 'mac'"), but only because both read the same files; across machines that holds only after a Git sync, and two claims made before a sync appear as a merge conflict in the claim fields.

Also: leases are the only non-derived state in the otherwise disposable cache, so rebuilding or deleting the cache drops active leases.

## Status (done, 2026-12-22)

- Every lease record has a `scope`, `local_cache` or `durable`, shown by `claim`, `pull-next`, `orient --claim` and `queue board` in text, markdown, JSON and MCP. The hostname suggested below was left out: "this machine only" says the same without putting a machine name in shared output.
- The same four replies carry one warning when a KB with a Git remote has a `local_cache` lease in the reply.
- `docs/kb-yaml-reference.md` §6 and the generated skill state the scope and warn against a cache on a network filesystem.
- A test runs two lease stores over one KB: both ephemeral claims succeed with the warning, and the durable claim is refused.
- Shipped earlier: `fes status` says leases are local-cache only, and `fes cache gc` skips `leases.db`.


## Proposal

1. **Say where the lease lives.** `claim`, `pull-next`, `orient --claim` and `queue board` report the lease scope, for example `lease: local cache (host <h>)` or `lease: on disk (durable)`, in text and JSON.
2. **Warn when the scope is narrower than the KB's sharing.** When the KB is in a Git repository with a remote and the type's leases are ephemeral (`write_through: false`), `queue` warns once per run that other machines cannot see these leases, and names the option that exists: `write_through: true` / `--durable`, which coordinate only after a Git sync.
3. **Protect leases from cache maintenance.** `fes cache gc` and rebuilds keep or refuse to drop active leases, or warn with a count.
4. **Docs.** `docs/kb-yaml-reference.md` §6 and the queue skill state the scope above: ephemeral leases coordinate one host. They also warn against sharing a KB's cache over a network filesystem (NFS, SMB): SQLite WAL is not safe there, so the lease table can corrupt or double-claim.

## Decided by the maintainer

`write_through` stays opt-in. Defaulting it on for KBs with a Git remote would turn every claim into a file write and a commit, a high cost for multi-machine coordination that is outside the intended scope. The warning in item 2 is enough.

## Acceptance Criteria

- Lease scope appears in claim and board output (text and JSON).
- The warning fires for an ephemeral-lease KB with a Git remote, and not for durable or remote-less KBs.
- Cache maintenance cannot silently drop active leases.
- A test covers two lease stores over one KB: ephemeral leases double-claim with the warning shown; durable leases refuse.
- Docs state the scope (one host; not for one-way doors), do not offer a shared daemon, and warn against sharing the cache over a network filesystem.

