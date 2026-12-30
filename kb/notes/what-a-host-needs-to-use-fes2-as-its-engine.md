---
id: what-a-host-needs-to-use-fes2-as-its-engine
title: What a host program needs to use FeS2 as its engine
type: note
summary: "Which operations of Pyrite's proposed engine interface FeS2 offers, over which transport and at what cost; recommends the Unix socket and names what is missing."
tags:
  - research
  - interop
---

# What a host program needs to use FeS2 as its engine

Answers [[spike-drive-fes2-as-an-engine-from-outside]]. The two Pyrite decisions it measures against, ADR-0058 (four ports: entry files, index, meta ledgers, lock) and ADR-0059 (the caller as data on every call), are both only proposed. This note is evidence and commits FeS2 to nothing.

**How it was made (2026-12-29).** FeS2 `main` at `b1996cb`, release build, macOS on an Apple M4. Pyrite `dev` at `21531d95`. Every row marked *works* or *differs* was run by `benches/host-engine-spike/host_engine.py`, unless the row says otherwise. The script uses only public surfaces and synthetic files.

## Answer

- **Could Pyrite run on FeS2 through public surfaces alone?** For a single trusted user, mostly: reading, searching, writing with a conflict check, and ledgers all work. For many users, only clumsily: a request cannot say what its caller may do, so a host needs a separate FeS2 library, and a daemon, for each set of rights.
- **Which surface?** The Unix socket of `fes serve`. It is the fastest, keeps value types, and lets the host name who is acting on each call. HTTP is the fallback where there is no Unix socket.
- **What is missing most?** Three things: the caller's grants on a call, an answer that tells an unreadable entry from a missing one, and changing an entry's id.
- **In-process bindings?** Not worth a spike now. See the end.

## Operations

"RPC" is the JSON request that HTTP and the socket both take. "CLI" covers `fes` and `fes batch`, which take the same arguments.

### Entry files

| Operation | FeS2 | Result |
|---|---|---|
| Read one entry | `get` | Works. Parsed fields, body, and hashes of the file, frontmatter and body |
| The file's raw text | `GET /api/v2/assets/<kb>/<path>` | Differs. HTTP only, by path, and separate from `get`. It also returns a file that cannot be parsed. ADR-0057's `Loaded` has the text in the read |
| Read many | `get_many` | Differs. One missing id fails the whole RPC call with `NOT_FOUND`. `fes get a b` prints the entries it found and exits 1; `fes batch` fails the step. Separate `get` requests in one HTTP batch are answered one by one |
| Read an unreadable entry | `get` | Missing. Answers `NOT_FOUND`, as for an entry that does not exist |
| Scan a KB | `query` with `limit` and `offset`, then `get_many` | Differs. Two steps, because a hit has no body. Unreadable files are listed in `skipped_files` by path, with no id and no reason |
| Why a file is unreadable | `lint` | Works. Names the rule, line and column |
| Create | `create` | Works. A taken id is refused with `DUPLICATE_ID` |
| Create, when an unreadable file states the id | `create` | Differs. Succeeds with no warning; Pyrite's rule is a warning, or a refusal if the id is known |
| Set, append, remove, unset in one write | `patch` | Works. Other lines keep their bytes. Two spaces before a comment on the edited line became one |
| Value types in a write | `patch` | Works over RPC. Differs on the CLI: it guesses the type, so the text `1.10` is refused in a text field, and quoting it writes the quote marks |
| Replace the body | `patch` | Works |
| Preview a write | `dry_run` | Works. Returns a diff |
| Compare-and-swap | `expect_hash` | Works. A stale hash gives `CONFLICT`, `retryable: true` and the current hashes |
| A write with no expected hash | `patch`, `delete` | Differs. `delete` refuses it; a field `patch` accepts it. ADR-0057 always compares |
| Write to an unreadable entry | `patch` | Refused and untouched, but as `NOT_FOUND` |
| Move to another path | `move` | Works |
| Change an id | none | Missing for an entry that states its `id`. `patch` with `id` changes the file, but links to the old id break. PR #91 (open) refuses it |
| Delete | `delete` | Works |

### Index

| Operation | FeS2 | Result |
|---|---|---|
| Text, field, tag and date filters; paging; counts by type and tag | `query` | Works |
| Semantic search | `sync` with `embed`, then `query` | Works, with vectors FeS2 computes (tried with the test embedder). A host cannot store its own vectors |
| Backlinks and outlinks | `neighbors` | Works |
| Limit a read to some KBs | `kbs` on `query` | Works for `query`. Missing for `neighbors`: a backlink from a KB the caller may not read is returned, unless the library leaves that KB out |
| Which KBs hold an id | `query` with `id=` | Works |
| Find an id in another letter case | `get` | Differs. The refusal is `NOT_FOUND`, with the right id in `did_you_mean` |
| Entries with no links | none | Missing |
| Entries in a folder | `query` with `path>=sub/` and `path<sub0` | Works, as a range: `0` is the character after `/`. There is no prefix filter, and a folder named with digits needs another upper bound: [[a-text-range-works-when-its-bound-looks-like-a-number]] |
| Sync, health | `sync`, `health` | Works. `health` returns an absolute path, which ADR-0058 does not allow to cross |
| An outside edit is seen | every read | The CLI and batch see it on the next query. The daemon missed it on the first query and had it within a second. `get` through the daemon saw it at once |
| Learn what changed | `changes` with a cursor | Works. Not in the ADRs, but a host needs it |

Not run: most-linked entries, edge-type endpoints, edges between two entries, object references as a separate read, tags by prefix, link counts, ledger state for many entries at once, timeline order, multi-hop graphs and embedding statistics.

### Meta ledgers and the lock

| Operation | FeS2 | Result |
|---|---|---|
| Append a record, read a ledger | `meta_append`, `meta_list` | Works |
| Record a declared field's value and read it rebuilt | `meta_append` with `data`, `get` with `with_meta_fields` | Works over RPC, if the host builds `data` as `docs/meta-format.md` says. The CLI has no command for one record: `fes meta log` has no `--data`. `fes migrate` moves declared values for a whole KB (not run here) |
| A record whose value has changed is reported stale | `meta_list` | Works. `stale_anchors` went from 0 to 1 after the edit |
| Claim an entry | `queue_claim` | Differs. A second worker is refused with `LEASE_HELD`, but by default the claim is a lease in FeS2's cache and the file does not change. Pyrite writes it to the file. FeS2 has a `durable` option for that (not run) |
| Hold the lock across calls | none | Missing as an operation. A host that locks `.kb/.write.lock` itself does make FeS2 writes wait |
| Share a lock with Pyrite | none | Differs. Pyrite locks files under `<git-dir>/pyrite/locks` (read in its source, not run). The two do not wait for each other, so if both write one KB, only the hash check protects it. See [[the-write-lock-is-kept-outside-the-kb]] |

### Caller, errors and values

| Operation | FeS2 | Result |
|---|---|---|
| Who is acting | `principal.actor` on the socket, `FES2_ACTOR` for the CLI | Works on the socket per call, and on the CLI per process. Differs over HTTP: the change log always has the token's name, `http-token`. A ledger record can name its `author` |
| Grants per KB, on a call | none | Missing. HTTP refuses the extra field. **The socket ignores it and does the write** |
| Grants per KB, fixed for a connection | a library file listing only the allowed KBs, `read_only` where needed | Differs. Enforced for reads, backlinks and writes. It needs one trusted library file per set of rights, plus a daemon for each on HTTP or the socket, and knows only read and write |
| Reach (local or network) | none | Missing. The socket treats every caller as local, whatever `auth_mode` says. Both daemon transports refuse host-level work such as `init` |
| Landing (which change set a write goes to) | none | Missing. A host would run one daemon per Git worktree (not tried) |
| Read-only KB | `read_only` in `kb.yaml` | Works. `PERMISSION_DENIED` whoever calls |
| Refusals | `error` | Works. `code`, `message`, `retryable`, and details such as `violations`. The same codes on every transport |
| Every call and answer as JSON | RPC | Works. Schemas at `GET /api/v2/schema.json` and `fes schema export` |
| Hash algorithm | `content_hash` | Differs. BLAKE3, where Pyrite uses SHA-256. This matters only if a host does more than pass it back |

One trap on the socket: a request whose `cwd` is outside the library is answered with `{"library_mismatch":true}`, with no `ok` and no `error`.

## Timings

Milliseconds, median and (95th percentile) of 30 calls. *Start* and *first call* are one sample each, with an empty cache. *Scan* reads all entries with bodies, 500 at a time, once. The CLI starts a process per call; the script opens a new HTTP connection per call, since the daemon closes each one.

5,000 entries of about 900 bytes:

| | Start | First call | Read | Query | Write | Scan |
|---|---|---|---|---|---|---|
| CLI | 0 | 460 | 36.7 (38.8) | 38.5 (39.1) | 51.1 (53.6) | 2271 |
| `fes batch` | 2 | 483 | 26.7 (27.5) | 28.1 (29.1) | 38.1 (43.0) | 2080 |
| HTTP | 478 | 7 | 18.8 (19.5) | 18.2 (20.5) | 53.2 (63.1) | 1841 |
| Unix socket | 464 | 17 | 0.4 (0.5) | 1.7 (1.9) | 50.1 (68.0) | 1606 |

100 entries:

| | Read | Query | Write |
|---|---|---|---|
| CLI | 8.2 (9.3) | 8.5 (8.7) | 18.3 (21.9) |
| `fes batch` | 1.4 (1.6) | 1.5 (1.6) | 12.3 (18.8) |
| HTTP | 18.5 (19.2) | 17.8 (19.3) | 18.9 (38.0) |
| Unix socket | 0.2 (0.4) | 0.3 (0.4) | 12.8 (19.9) |

- **The CLI and batch slow down with the size of the KB**, because they check every file before each read. The daemon watches the files instead.
- **HTTP is slow for a reason that can be fixed.** The daemon looks for new connections every 15 ms and closes each one after its answer. Fifty reads sent as one HTTP batch took 22 ms (200 entries).
- **Writes also slow down with the size of the KB, on every transport.** Why was not investigated.
- With a warm cache the daemon starts in 55 ms. Eight socket clients read about 9,500 entries a second together, one client about 2,200 (one run).

Other work was running on the machine. Of four runs at 5,000 entries this is the last. Socket reads were 0.4 ms in all of them; its writes ranged from 39 to 50 ms, and CLI reads from 29 to 37 ms, so small differences between transports in the write column mean nothing.

### Commands

```bash
cargo build --release -p fes2 --bins
python3 benches/host-engine-spike/host_engine.py demo  --fes target/release/fes
python3 benches/host-engine-spike/host_engine.py check --fes target/release/fes
scripts/heavy_lock -- python3 benches/host-engine-spike/host_engine.py time --fes target/release/fes --entries 5000 --runs 30
scripts/heavy_lock -- python3 benches/host-engine-spike/host_engine.py time --fes target/release/fes --entries 100 --runs 30
```

`demo` reads, queries, writes and handles a refused write through each transport. The HTTP batch, warm start, eight-client and `library_mismatch` figures came from short throwaway scripts that are not kept.

## Recommendation

**Use the Unix socket, one long-lived connection per worker.** Reconnect when it closes: the daemon ends a connection after a minute without a request. Set `principal.actor` on every call, and send an expected hash with every write.

**Missing operations, most important first:**

1. The caller's grants on each request, applied to reads, graph reads and writes: [[a-host-sends-its-callers-grants-with-a-request]]. A host with only a few sets of rights can start with a library for each. Until then, the socket should refuse fields it does not know: [[the-socket-refuses-unknown-envelope-fields]].
2. An unreadable entry reported as unreadable: [[an-unreadable-entry-is-not-a-missing-one]], partly done in PR #91.
3. Changing an entry's id, with links and ledger: [[change-an-entry-id-and-the-links-to-it]].

Smaller: [[get-many-returns-the-entries-it-found]], [[query-selects-entries-with-no-links]], [[the-daemon-answers-new-connections-without-a-delay]] and [[fes-batch-takes-requests-as-json]].

Not proposed: raw text in `get`, a lock held across calls, vectors from the host, and landing. A host can do without the first two by using hashes, and nothing yet asks for the other two.

**In-process bindings do not look worth a spike now.** On the socket a whole read takes 0.4 ms, so bindings could save at most that. A write takes 39 to 50 ms at this size, and since a read costs 0.4 ms over the same connection, nearly all of that is inside the engine. Bindings would not change that. They would also tie the host to one build of FeS2, while ADR-0058 says the interface may not assume a shared process. Look again if a host needs thousands of small reads in a row that `get_many` cannot group.
