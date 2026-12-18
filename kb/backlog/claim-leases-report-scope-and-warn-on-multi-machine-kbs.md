---
id: claim-leases-report-scope-and-warn-on-multi-machine-kbs
title: "Claims: report where the lease lives, and warn when ephemeral leases cannot cover a multi-machine KB"
type: backlog_item
effort: S
kind: feature
milestone: M3
priority: high
rank: 0
status: proposed
touches:
  - fes2-engine
  - fes2-surfaces
  - fes2-index
tags:
  - queue
---

# Claims: report where the lease lives, and warn when ephemeral leases cannot cover a multi-machine KB

## Problem

`claimable` guarantees atomic, idempotent claims only within one lease store. Ordinary (ephemeral) leases live in the local SQLite cache, so two machines working the same KB through Git (for example a workstation and a cloud agent session) each have their own lease table and can both claim the same task. Nothing in the output says so. [[m3-queue-claim-validation-lease-ownership-and-cache-split-brain]] closed the same problem across two caches on one machine; this item is the cross-machine case, which remains until [[m2b-6-remote-daemon-client-and-retention-lint]] provides a shared coordinator.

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

## Proposal

1. **Say where the lease lives.** `claim`, `pull-next`, `orient --claim` and `queue board` report the lease scope, for example `lease: local cache (host <h>)` or `lease: on disk (durable)`, in text and JSON.
2. **Warn when the scope is narrower than the KB's sharing.** When the KB is in a Git repository with a remote and the type's leases are ephemeral (`write_through: false`), `queue` warns once per run that other machines cannot see these leases, naming `write_through: true` / `--durable` and the daemon as the fixes.
3. **Protect leases from cache maintenance.** `fes cache gc` and rebuilds keep or refuse to drop active leases, or warn with a count.
4. **Docs.** `docs/kb-yaml-reference.md` §6 and the queue skill state that ephemeral leases coordinate one host, and recommend `write_through: true` for KBs worked from more than one machine until a shared daemon exists.

## Open question for the maintainer

Should `write_through` default to `true` when the KB has a Git remote, or stay opt-in with the warning?

## Acceptance

- Lease scope appears in claim and board output (text and JSON).
- The warning fires for an ephemeral-lease KB with a Git remote, and not for durable or remote-less KBs.
- Cache maintenance cannot silently drop active leases.
- A test covers two lease stores over one KB: ephemeral leases double-claim with the warning shown; durable leases refuse.
