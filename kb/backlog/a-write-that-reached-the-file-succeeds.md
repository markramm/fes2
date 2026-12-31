---
id: a-write-that-reached-the-file-succeeds
title: A write that reached the file is not reported as failed
type: backlog_item
summary: "On a damaged index, a patch or a durable claim can write the file and then exit 3."
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
---
# A write that reached the file is not reported as failed

## Problem

Found in review of [[index-reads-do-not-drop-sqlite-errors]]. After `fes patch` has written the file it reads the index again, for the epistemic state it returns. If those pages are damaged the command exits 3 with `INDEX_ERROR`, though the file has the change. The error says to check whether the write reached the files, but a caller that only looks at the exit code runs the write again. It was so before that change for most pages; the change added those of `idx_entry` that hold the entries an entry depends on.

Other writes share the cause. `fes queue pull-next --durable` patches the status and assignee, fails on the read after it, and stops before it writes the ledger record and the lease. Run again, it claims a second item. `claim --durable`, `release`, `submit`, `transition`, `unpark`, `move` and `delete` can fail in the same place.

## Wanted

Once the file is written, the write is a success. What cannot be read from the index afterwards is left out of the reply, with a warning, as `queue pull-next --orient` does for the brief.

## Acceptance Criteria

- Test: for each page of the index, zero it and run `fes patch`: either the command succeeds, or the file is unchanged.
- The same test for `fes queue pull-next --durable`: no page makes it change an item and then fail.
