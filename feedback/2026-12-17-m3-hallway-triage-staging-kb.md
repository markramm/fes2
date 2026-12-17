## 2026-12-17 · Uncoached hallway test across <triage-kb> and <staging-kb> · antigravity-agent

### Summary of Task Execution
Tested `fes` (`fes2 0.1.0`, `FES2_LIBRARY=shadow`) across `<triage-kb>` (read/write) and `<staging-kb>` (read-only):
- Queried open asks and ready tasks in `<triage-kb>` (`fes queue asks`, `fes queue ready`, `fes queue board`, `fes query`) and recent unprocessed items in `<staging-kb>` (`fes tags`, `fes query`, `fes timeline`, `fes search`).
- Created synthetic task `<triage-kb>:hallway-usability-test-scratch-task`, dry-ran and applied `fes patch` (`--expect-hash`, `--set`, `--append-section`), and committed via `fes commit`.
- Moved the synthetic task with `fes move`, committed (`2 paths`), then dry-ran and executed `fes delete` and committed the deletion + `.kb/meta/hallway-usability-test-scratch-task.jsonl` tombstone via `fes commit`, leaving both shadow repos clean (`git status -s` empty).

---

### Friction 1 — `fes queue asks` misses unparked operator asks in `<triage-kb>` and `--for <operator-a>` returns 0
- **Command:** `FES2_LIBRARY=shadow fes queue asks -k <triage-kb>` and `FES2_LIBRARY=shadow fes queue asks -k <triage-kb> --for <operator-a>` (plus `FES2_LIBRARY=shadow fes queue asks -k <triage-kb> --limit 0 --json | head -n 60`)
- **Expected:** `fes queue asks -k <triage-kb>` (and `--for <operator-a>`) would return open asks waiting on `<operator-a>` in `<triage-kb>`.
- **Observed:**
  - `fes queue asks -k <triage-kb>` exited `0` with `[shadow] asks: 20`. All 20 items had `kind=parked_awaiting, status=open` and in `--json` carried `"from_fallback": true` and `"ask": { "for": "<parked-condition>", "kind": "parked_awaiting" }`.
  - `fes queue asks -k <triage-kb> --for <operator-a>` exited `0` with `[shadow] asks: 0`.
  - By contrast, `FES2_LIBRARY=shadow fes query -k <triage-kb> -t task -w status=open --group-by assignee --limit 1` exited `0` with `total=139` and `facets[assignee]: <operator-a>=93, ...` (and `--group-by ask_kind` showed `facets[ask_kind]: deep=77, quick=40, (unset)=12, errand=7, editorial=1, milestone=1, voice=1`). `FES2_LIBRARY=shadow fes queue ready -k <triage-kb>` exited `0` with `[shadow] ready: 119` (the 139 open tasks minus the 20 `parked_awaiting` items).
- **Worked around / had to look up:** Checked `fes schema -k <triage-kb>` and saw `<triage-kb>` tasks store asks in flat fields (`ask_kind`, `assignee`, `why_me`) rather than nested `ask` objects; bypassed `fes queue asks` via `FES2_LIBRARY=shadow fes query -k <triage-kb> -t task -w status=open -w assignee=<operator-a>`.
- **Would have helped:** Have `queue asks` fall back to `assignee` / `ask_kind` when nested `ask` objects are absent, or warn when `from_fallback` only captures `parked_awaiting` while unparked `ask_kind` / `assignee` open tasks exist.
- **Worked well:** `fes queue ready -k <triage-kb>` accurately excluded the 20 parked items (`139 - 20 = 119`).
- **Severity:** slowed

### Friction 2 — `fes queue board -k <triage-kb>` dumps settled `[cancelled]` entries (~207 KB output)
- **Command:** `FES2_LIBRARY=shadow fes queue board -k <triage-kb>`
- **Expected:** A concise board of active/open work lanes and active leases.
- **Observed:** Exited `0` with `207,474` bytes (truncated mid-stream by output buffer), opening with `[shadow] queue board: ready=119 proposed=0 active_leases=0` followed immediately by `[cancelled] (51)` listing all 51 cancelled tasks before `[open]`.
- **Worked around / had to look up:** Abandoned `queue board` and switched to `fes queue ready -k <triage-kb>` and `fes query -k <triage-kb> -t task -w status=open --group-by ...`.
- **Would have helped:** Omit settled states (`done`, `cancelled`) from `queue board` by default (opt-in via `--include-settled` / `--all`), and cap per-lane items in text output.
- **Worked well:** Header line (`ready=119 proposed=0 active_leases=0`) immediately communicated summary counts.
- **Severity:** slowed

### Friction 3 — `fes query --fields ...` is silently ignored in `text` output
- **Command:** `FES2_LIBRARY=shadow fes query -k <triage-kb> -t task -w status=open -w assignee=<operator-a> --limit 5 --fields assignee,ask_kind,priority,why_me,parked_awaiting`
- **Expected:** The projected fields (`assignee`, `ask_kind`, `priority`, `why_me`, `parked_awaiting`) would be printed per hit in text output.
- **Observed:** Exited `0`, printing `[shadow] match=Filtered total=93 searched=[<triage-kb>] not_searched=[<research-kb>, <staging-kb>, <editorial-kb>]` followed by 5 standard lines (`<triage-kb>:<entry-a> [unverified] (task) — <title-a>`) with none of the requested fields shown. Re-running with `-j` (`FES2_LIBRARY=shadow fes query -k <triage-kb> -t task -w status=open -w assignee=<operator-a> --limit 2 --fields assignee,ask_kind,priority -j`) exited `0` and included `"fields": { "ask_kind": "deep", "assignee": "<operator-a>", "priority": "medium" }` on each hit.
- **Worked around / had to look up:** Re-ran the query with `-j` to read the projected fields.
- **Would have helped:** Render `--fields` key/value pairs in `text` output (or note in `--help` that `--fields` only appears in structured formats).
- **Worked well:** `-j` projection returned the exact requested fields cleanly without dumping unrelated frontmatter.
- **Severity:** annoyed

### Friction 4 — `fes query --group-by` cannot suppress hit rows (`--limit 0` rejected, inconsistent with `queue`)
- **Command:** `FES2_LIBRARY=shadow fes query -k <triage-kb> -w status=open --limit 0` (after running `FES2_LIBRARY=shadow fes query -k <triage-kb> --group-by status`)
- **Expected:** Either `--group-by` could return facets without 25 hit rows, or `--limit 0` would work as on `fes queue asks --limit 0` / `fes queue ready --limit 0`.
- **Observed:**
  - `fes query ... --limit 0` exited `2` with `error[InvalidArgument]: query --limit must be >= 1`.
  - Without `--limit 1`, `fes query -k <triage-kb> --group-by status` printed 25 full hits (20,245 bytes) before printing `facets[...]` at the bottom.
  - Meanwhile `fes queue ready -k <triage-kb> --limit 0` and `fes queue asks -k <triage-kb> --limit 0` both exited `0` (`--limit 0` means unlimited in `queue`).
- **Worked around / had to look up:** Passed `--limit 1` alongside `--group-by` to minimize hit noise while still retrieving `facets[...]`.
- **Would have helped:** Add `--facets-only` (or allow `--limit 0` to mean 0 hits when `--group-by` is set) and align `--limit` semantics across `query` and `queue`.
- **Worked well:** `facets[...]` counts at the bottom of `query --group-by` were fast and accurate (`facets[status]: promoted=1168, (unset)=1052, dropped=781, ...` in `<staging-kb>`).
- **Severity:** annoyed

### Friction 5 — Bare `fes orient` dumps ~111 KB across all KBs
- **Command:** `FES2_LIBRARY=shadow fes orient`
- **Expected:** A compact library-level overview of KBs, entry counts, and type names before drilling into a specific KB.
- **Observed:** Exited `0` with `110,941` bytes (truncated in the middle), listing every field and huge verbatim `select[...]` enum values across all 4 KBs in `shadow`.
- **Worked around / had to look up:** Used `FES2_LIBRARY=shadow fes health` and `FES2_LIBRARY=shadow fes schema -k <triage-kb>` / `fes schema -k <staging-kb>` to inspect one KB at a time.
- **Would have helped:** Make bare `fes orient` (without `-k` or `<ID>`) print a compact per-KB summary (entry counts, type names, relations) and reserve full field/enum listings for `fes orient -k <kb>` or `fes schema`.
- **Severity:** annoyed

### Friction 6 — `--dry-run` header lacks a `dry-run` indicator on `create`/`patch`/`delete`, and `fes move` has no `--dry-run`
- **Command:**
  - `FES2_LIBRARY=shadow fes create -k <triage-kb> -t task --title "Hallway usability test scratch task" --dry-run`
  - `FES2_LIBRARY=shadow fes patch <triage-kb>:hallway-usability-test-scratch-task --expect-hash blake3:... --set priority=high --set kind=chore --append-section "Test Notes" --content "Appended section body via fes patch." --dry-run`
  - `FES2_LIBRARY=shadow fes delete <triage-kb>:hallway-usability-test-scratch-task --dry-run`
  - `FES2_LIBRARY=shadow fes commit <triage-kb>:hallway-usability-test-scratch-task -m "Add synthetic hallway test scratch task" --dry-run`
  - `FES2_LIBRARY=shadow fes move --help`
- **Expected:** `--dry-run` header lines would explicitly say `dry-run` across all mutating commands, and `fes move` would also accept `--dry-run`.
- **Observed:**
  - `create --dry-run`, `patch --dry-run`, and `delete --dry-run` exited `0` with `[shadow] <triage-kb>:hallway-usability-test-scratch-task -> tasks/... [unverified] (changed=true, hash=blake3:...)` followed by a unified diff—using the same header prefix as a live write (only `commit --dry-run` printed `[shadow] commit dry-run (1 paths): ...`).
  - `fes move --help` exited `0` with no `--dry-run` option.
- **Worked around / had to look up:** Checked `fes move --help` first and verified state via `git status -s`.
- **Would have helped:** Add `(dry-run)` to the status header for `create`/`patch`/`delete` dry-runs and add `--dry-run` to `fes move`.
- **Severity:** cosmetic

### Clean Runs — What Worked Well
- **Query & timeline ergonomics (`<staging-kb>` & `<triage-kb>`):** `fes timeline -k <staging-kb> 2026-12 -w status=unprocessed --sort date:desc` (total=14), `--since 2026-12-08` (total=8), omitted `[RANGE]` (`total=16`), `fes search -k <staging-kb> "<topic>" --limit 5` (`match=Strong total=568`), and `fes tags` worked cleanly on the first try.
- **`fes create` routing & defaults:** `fes create -k <triage-kb> -t task --title "..." --tag hallway-test -f priority=low -f project=fes2 -b "..."` auto-routed to `tasks/hallway-usability-test-scratch-task.md` with schema defaults (`status: open`, `priority: medium`, `rank: 0`).
- **CAS `fes patch`:** `--expect-hash`, `--set`, and `--append-section` preserved untouched bytes cleanly, returned updated `blake3:` hashes, and emitted clean diffs on `--dry-run`.
- **`fes commit` on `move` and `delete`:** Staged and committed old deletion + new path (`2 paths`) after `fes move`, and resolved the deleted entry ID via its tombstone to commit both `.md` removal and `.kb/meta/hallway-usability-test-scratch-task.jsonl` (`2 paths`) after `fes delete`, leaving unrelated workspace files untouched. `fes get` on the deleted entry cleanly returned exit `1` (`NotFound`).
- **TTY vs pipe auto-formatting & `--help`:** Direct text output vs piped JSON switching and clear `--help` examples carried their weight throughout.
