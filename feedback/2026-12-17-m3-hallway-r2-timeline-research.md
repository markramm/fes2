## 2026-12-17 · Round-2 Hallway Usability Test (`<timeline-kb>` & `<research-kb>`) · antigravity-agent

### Summary of Tasks Executed
Tested `fes` (`fes2 0.1.0`, `FES2_LIBRARY=shadow`) across `<timeline-kb>` and `<research-kb>`:
- Audited schemas (`fes schema`), queue discovery (`fes queue ready`, `fes queue board --summary`), cross-KB graph links (`fes neighbors`), and timeline/cross-KB queries (`fes timeline`, `fes query --group-by kb`).
- Exercised full `<timeline-kb>` write lifecycle (`create` → `patch --expect-hash` → `move` → `meta log` → `commit` → `delete` → `commit`), leaving `git status` clean.
- Exercised `<research-kb>` worker lifecycle (`orient research-worker --claim`, `meta list --compact`, `queue board --summary`, `queue release`), returning `active_leases=0`.

---

### 1. Schema Inspection (`fes schema`)
- **Command:** `FES2_LIBRARY=shadow fes schema -k <research-kb>` (followed by `FES2_LIBRARY=shadow fes schema -k <research-kb> -t task`)
- **Expected:** A compact overview of declared types, fields, enums, state machines, relations, and orient profiles in `<research-kb>`.
- **Observed:** Exited `0`, emitting `91116` bytes (truncated mid-output by the terminal tool). On `actor`, inferred fields produced a massive `role:select[...]` enum listing hundreds of individual sentence-length role descriptions, and `canon:Object{...}` listed full prose question strings as object keys. Filtering with `-t task` exited `0` with a concise, complete schema including `states`, `settled`, `transitions`, `relations`, and `orient_profiles`.
- **Worked around / had to look up:** Re-ran with `-t task` (`fes schema -k <research-kb> -t task`) to inspect a single type cleanly without hitting output truncation.
- **Would have helped:** A `--summary` / `--compact` mode on `fes schema` (or capping long inferred `select[...]` value lists and object schemas by default with a `--verbose` opt-in).
- **Worked well:** `-k` and `-t` filtering, explicit `(protocol: claimable)` / `(protocol: temporal)` / `(protocol: locatable)` annotations, and `transitions` showing `(reason required)` rules clearly.
- **Severity:** slowed

### 2. Queue Discovery (`fes queue ready` & `fes queue board`)
- **Command:** `FES2_LIBRARY=shadow fes queue ready -k <research-kb> --limit 15` (then `--limit 35`), and `FES2_LIBRARY=shadow fes queue board -k <research-kb> --summary`
- **Expected:** Ready, actionable non-epic leaf tasks surfaced clearly, or a flag to exclude epic trackers.
- **Observed:** Exited `0`, `[shadow] ready: 33`. In the top 15 results, 14 were `epic-*` entries (`9` `prio=critical`, `5` `prio=high`) and only 1 was a non-epic task (`<task-non-epic-1>`). `fes queue board -k <research-kb> --summary` exited `0` with `[shadow] queue board: ready=33 proposed=0 active_leases=0` followed by `[blocked] (28)`, `[in_progress] (679)`, `[open] (63)`, `[review] (1)`.
- **Worked around / had to look up:** Increased `--limit 35` and visually scanned past `epic-*` entries to locate a non-epic task (`<research-kb>:<task-a>`).
- **Would have helped:** A `--exclude-epics` / `--leaf-only` flag (or separate epic grouping) on `fes queue ready`.
- **Worked well:** `fes queue board --summary` gives instant lane counts + `ready` + `active_leases` without dumping 771 items.
- **Severity:** slowed

### 3. Cross-KB Graph Links (`fes neighbors`)
- **Command:** `FES2_LIBRARY=shadow fes neighbors <timeline-kb>:<event-a>` (followed by `FES2_LIBRARY=shadow fes get <linked-id-a> -k <research-kb> --format ids`)
- **Expected:** Outgoing `[[wikilinks]]` pointing to entries in `<research-kb>` to resolve or hint their KB rather than reporting `[missing]`.
- **Observed:** `fes neighbors` exited `0` with `14 edges`. Incoming `wikilink_from` edges from `<research-kb>` resolved with full `<research-kb>:<id>` handles and epistemic badges (`[verified]`/`[unverified]`), while 4 outgoing `wikilink` edges appeared as `<timeline-kb>:<linked-id> [missing]`. Checking one target via `fes get <linked-id-a> -k <research-kb> --format ids` exited `0` and returned `<research-kb>:<linked-id-a>`.
- **Worked around / had to look up:** Ran `fes get <linked-id-a> -k <research-kb> --format ids` manually to confirm the target existed in the sibling KB rather than being dangling.
- **Would have helped:** Cross-KB fallback resolution (or `[missing in <timeline-kb>; found in <research-kb>]` annotation) for unqualified `[[wikilinks]]` when multiple KBs are loaded in the library.
- **Worked well:** Unified outgoing + incoming edges with inverse relation names and neighbor epistemic states in a single command.
- **Severity:** annoyed

### 4. Timeline Range Query (`fes timeline` & `fes query`)
- **Command:** `FES2_LIBRARY=shadow fes timeline -k <timeline-kb> 2026-12-01..2026-12-16 --epistemic verified --limit 5` (followed by `FES2_LIBRARY=shadow fes timeline -k <timeline-kb> --sort date:desc --limit 5` and `FES2_LIBRARY=shadow fes query "<person-a>" -k <timeline-kb> -k <research-kb> --group-by kb --limit 10`)
- **Expected:** `fes timeline` to support `--epistemic verified` like `fes query` does.
- **Observed:** `fes timeline ... --epistemic verified` exited `2` with `error: unexpected argument '--epistemic' found`. Dropping `--epistemic` exited `0` (`[shadow] match=Filtered total=7803 searched=[<timeline-kb>] not_searched=[<research-kb>, <staging-kb>, <triage-kb>, <editorial-kb>]`). Cross-KB `fes query` with repeated `-k` flags and `--group-by kb` exited `0` (`total=300`, `facets[kb]: <research-kb>=229, <timeline-kb>=71`).
- **Worked around / had to look up:** Removed `--epistemic` on `fes timeline` and relied on `fes query` when epistemic filtering was needed.
- **Would have helped:** Adding `--epistemic` to `fes timeline` for parity with `fes query`.
- **Worked well:** `fes query` multi-KB `-k` repeatability, `--group-by kb` facet counts, and explicit `searched=[...]` / `not_searched=[...]` footer.
- **Severity:** annoyed

### 5. Write Lifecycle (`create`, `patch --expect-hash`, `move`, `meta log`, `commit`, `delete`)
- **Command:**
  - `FES2_LIBRARY=shadow fes create -k <timeline-kb> -t timeline-event --id 2026-12-17--hallway-r2-synthetic-test-event --title "Hallway R2 Synthetic Test Event" -f date=2026-12-17 -f status=reported --tag synthetic-test -b "Synthetic test body for Round-2 hallway usability testing." --dry-run` (then applied)
  - `FES2_LIBRARY=shadow fes patch <timeline-kb>:2026-12-17--hallway-r2-synthetic-test-event --expect-hash blake3:5f9155ee... --set importance=5 --set status=confirmed --dry-run` (then applied)
  - `FES2_LIBRARY=shadow fes move <timeline-kb>:2026-12-17--hallway-r2-synthetic-test-event events/2026-12-17--hallway-r2-synthetic-test-event.md --dry-run` (then applied)
  - `FES2_LIBRARY=shadow fes meta log <timeline-kb>:2026-12-17--hallway-r2-synthetic-test-event --kind work-log --author hallway-r2-1 --note "Synthetic Round-2 hallway usability test work_log"`
  - `FES2_LIBRARY=shadow fes commit <timeline-kb>:2026-12-17--hallway-r2-synthetic-test-event -m "test: hallway r2 synthetic event" --dry-run` (then applied)
  - `FES2_LIBRARY=shadow fes delete <timeline-kb>:2026-12-17--hallway-r2-synthetic-test-event --dry-run` (then applied)
  - `FES2_LIBRARY=shadow fes commit <timeline-kb>:2026-12-17--hallway-r2-synthetic-test-event -m "test: delete hallway r2 synthetic event"`
- **Expected:** Safe dry-run previews, CAS-guarded patching, clean move, work_log append, and scoped git commits including post-delete tombstone commit.
- **Observed:** All commands exited `0`. `create` emitted the `blake3:...` hash inline; `patch --expect-hash` produced a clean unified diff and coerced `importance=5`; `move` relocated the `.md` file; `meta log` recorded `m-... work_log entry (hallway-r2-1)`; first `fes commit` committed both `.kb/meta/...jsonl` and `events/....md`; `fes delete` retained the tombstone and removed `.md`; second `fes commit` cleanly committed both `.kb/meta/` update and deleted `.md`, leaving `git status -s` empty.
- **Worked around / had to look up:** Checked `fes meta log --help` once to confirm `--kind work-log` and `--note`.
- **Worked well:** `create` returning `blake3:...` hash inline saved an extra `fes get` before `patch --expect-hash`; `fes commit` resolving deleted entry paths cleanly after `fes delete` worked seamlessly.
- **Severity:** cosmetic

### 6. Worker Orient, Compact Meta, and Lease Release (`fes orient --claim`, `fes meta list --compact`, `fes queue release`)
- **Command:** `FES2_LIBRARY=shadow fes orient research-worker <research-kb>:<task-a> --claim hallway-r2-1`, `FES2_LIBRARY=shadow fes meta list <research-kb>:<task-a> --compact`, `FES2_LIBRARY=shadow fes meta list <timeline-kb>:<event-a> --compact`, `FES2_LIBRARY=shadow fes queue board -k <research-kb> --summary`, `FES2_LIBRARY=shadow fes queue release <research-kb>:<task-a> --worker hallway-r2-1`
- **Observed:** All commands exited `0`. `orient` printed the lease expiry and exact copy-paste `release:` command alongside focal metadata and body; while leased, `queue board --summary` updated live (`ready=32 active_leases=1`); `meta list --compact` truncated long verification notes cleanly; `queue release` restored `ready=33, active_leases=0`.
- **Worked well:** Ephemeral WAL lease projection onto `queue board`, copy-pasteable `release:` hint in `orient --claim`, and `--compact` truncation on multi-record `.kb/meta/` ledgers.
- **Severity:** cosmetic
