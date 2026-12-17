## 2026-12-17 · Uncoached research-worker task workflow in <research-kb> (`FES2_LIBRARY=shadow`) · antigravity-agent

### Summary & Placeholder Legend
Executed full research-worker loop on migrated `<research-kb>` (`fes2 0.1.0`): discovered ready work, ran `fes orient research-worker ... --claim hallway-research-1`, queried/inspected neighbors and `.kb/meta/`, logged `work_log` via `fes meta log`, created a synthetic note via `fes create` + `fes link`, committed both touched files (`fes commit`), and released the lease (`fes queue release`).

- `<research-kb>`: migrated research KB under `FES2_LIBRARY=shadow`
- `<kb-b>`, `<kb-c>`, `<kb-d>`: sibling KBs in the `shadow` library
- `<task-a>`: open non-epic research task (`type=task`, `priority=medium`, `status=open`, `parent=<epic-a>`)
- `<epic-a>`: parent epic task linked via `parent` and `wikilink_from`
- `<hub-a>`: hub tag/entry referenced by `<task-a>`
- `<entry-a>`: verified related note (`type=note`) with 15 neighbor edges and 26 `.kb/meta/` records
- `<person-a>`: investigative subject named in `<task-a>` and `<entry-a>`

---

### Friction 1 — `fes orient --kb <research-kb> --format text` dumps ~49.6 KB due to uncollapsed `select[...]` enums
- **Command:** `FES2_LIBRARY=shadow fes orient --kb <research-kb> --format text`
- **Expected:** A concise schema overview of `<research-kb>` (types, key fields, relations, epistemic counts, `orient_profiles`).
- **Observed:** Exited `0`, emitted `49,577` bytes (middle `39,685` bytes truncated by runner). Every inferred field across 63 `schema_types` was printed inline, including a massive `role:select[...|...|...]` enum on `actor` containing hundreds of individual biographical role descriptions.
- **Worked around / had to look up:** Switched to `FES2_LIBRARY=shadow fes schema --kb <research-kb> --json` piped into `python3` to inspect type names and the `note`/`task` schemas without flooding output.
- **Would have helped:** Truncating/summarizing `select[...]` lists above N items (e.g., `select[214 values; use fes schema -t actor]`) in `fes orient --format text`, and adding a `--summary` or `-t/--type` filter.
- **Severity:** slowed

### Friction 2 — `fes schema` has no `-t/--type` filter and mixes core fields with hundreds of legacy fields
- **Command:** `FES2_LIBRARY=shadow fes schema --help` then `FES2_LIBRARY=shadow fes schema --kb <research-kb> --json | python3 -c '...'`
- **Expected:** A flag like `-t note` / `-t task` on `fes schema` (matching `fes query -t`) to inspect just the relevant entry type schemas before `fes create`.
- **Observed:** `fes schema --help` exited `0` with only `-k, --kb <KB>` and global output flags. Even slicing JSON output to 1,500 chars per type showed dozens of ad-hoc inferred legacy fields alphabetically with no indication of required vs. optional/legacy fields.
- **Worked around / had to look up:** Piped `fes schema --json` through `python3` and relied on `fes create --dry-run` to confirm minimal valid frontmatter for `-t note`.
- **Would have helped:** Adding `-t, --type <ENTRY_TYPE>` to `fes schema`, and separating required/recommended fields from inferred/legacy fields.
- **Severity:** slowed

### Friction 3 — `fes queue board --kb <research-kb> --format text` emitted 1.2 MB and lacks `--limit` or lane filtering
- **Command:** `FES2_LIBRARY=shadow fes queue board --kb <research-kb> --format text` (followed by `FES2_LIBRARY=shadow fes queue board --help`)
- **Expected:** A bounded operational board showing active leases (`in_progress`), top `ready`, `review`, and `blocked` summary.
- **Observed:** Exited `0`, emitted `1,228,083` bytes (`1,218,195` bytes truncated by runner). `[blocked]` (28) included multi-line/very long `awaiting=...` parked notes, and the middle dumped huge lane listings. `fes queue board --help` confirmed there is no `--limit`, `--lane`, or `--summary` option.
- **Worked around / had to look up:** Abandoned `queue board` and used `fes queue pulse --kb <research-kb> --format text` to inspect active leases and `fes queue ready --kb <research-kb> --limit 0 --format text` to inspect ready work.
- **Would have helped:** Defaulting `queue board` to bounded per-lane limits (with `--limit <N>`), adding `--lane <LANE>`, and truncating long `awaiting=...` strings in text mode.
- **Severity:** slowed

### Friction 4 — `fes orient research-worker <id> --claim <worker>` omits frontmatter in `--format text` and omits neighbors/meta in both text and JSON
- **Command:** `FES2_LIBRARY=shadow fes orient research-worker <research-kb>:<task-a> --claim hallway-research-1 --format text` and `FES2_LIBRARY=shadow fes orient research-worker <research-kb>:<task-a> --json`
- **Expected:** Orienting on a task with `research-worker` would present task metadata (`status`, `priority`, `parent`, `tags`, `hubs`, `content_hash`), linked neighbors/parent epic, and existing `.kb/meta/` records in one turn.
- **Observed:** Both exited `0`. `--format text` printed `library`, `profile`, `lease`, focal entry path + `[unverified]`, and prose body—completely omitting all frontmatter fields (`status`, `priority`, `parent`, `tags`). `--json` included `fields` and `epistemic` counts, proving they were loaded but suppressed in `--format text`; neither text nor JSON included `neighbors` or `.kb/meta/` records.
- **Worked around / had to look up:** Ran three separate follow-up commands (`fes get`, `fes neighbors`, `fes meta list`) on `<research-kb>:<task-a>` to see its `fields`, `content_hash`, incoming links, and meta status.
- **Would have helped:** Rendering key frontmatter fields (`status`, `priority`, `parent`, `tags`, `hubs`), `content_hash`, and a neighbor/meta summary in `fes orient <profile> <id> --format text` (and JSON).
- **Severity:** slowed

### Friction 5 — `fes queue ready` has no `--type`, `--tag`, or `--where` filter (default `limit=25` buried non-epic tasks behind epics)
- **Command:** `FES2_LIBRARY=shadow fes queue ready --kb <research-kb> --format text` -> re-ran `FES2_LIBRARY=shadow fes queue ready --kb <research-kb> --limit 0 --format text`
- **Expected:** Ability to filter ready items by type/prefix/priority/tag, or non-epic tasks separated from `epic-*` items.
- **Observed:** First run exited `0` and reported `[shadow] ready: 40`, showing 25 items of which 22 were `epic-*` items (in `fes query`, these epics have `entry_type: "task"` with `epic-` IDs). `fes queue ready --help` shows only `-k/--kb` and `--limit`.
- **Worked around / had to look up:** Re-ran with `--limit 0` and scanned all 40 lines manually to pick a non-epic task (`<research-kb>:<task-a>`).
- **Would have helped:** Supporting `-t/--type`, `--tag`, `-w/--where` (consistent with `fes query`) on `fes queue ready`.
- **Severity:** annoyed

### Friction 6 — Migrated `.kb/meta/` verifications on `<research-kb>:<entry-a>` display as a `[SUPERSEDED]` chain across distinct claims
- **Command:** `FES2_LIBRARY=shadow fes meta list <research-kb>:<entry-a> --format text`
- **Expected:** Distinct migrated claim/source verifications (`[c1:quote]`..`[c18:quote]` and migrated source records) to appear as fresh/active records.
- **Observed:** Exited `0`, `epistemic=[verified] records=26`. Records 1–25 all displayed `[SUPERSEDED by m-mig-...]`, leaving only record 26 marked `[FRESH]`, because every migrated record had target `entry` (`verification entry (fes-migrate) verdict=verified`) despite covering distinct `[cN:quote]`/`[cN:date]` claims and distinct sources.
- **Worked around / had to look up:** Read past the `[SUPERSEDED by ...]` badges to see the underlying claim annotations.
- **Would have helped:** Scoped `quote`/`^block` targets for per-claim migrated verifications, or only marking `entry` records superseded when explicitly linked via `supersedes` rather than automatically chaining distinct `entry`-level verifications.
- **Severity:** annoyed

### Friction 7 — Minor flag-name asymmetry between `orient --claim <WORKER>` and `queue release --worker <WORKER>` (and `USER` default caveat)
- **Command:** `FES2_LIBRARY=shadow fes orient research-worker <research-kb>:<task-a> --claim hallway-research-1 --format text` vs. `FES2_LIBRARY=shadow fes queue release --worker hallway-research-1 <research-kb>:<task-a> --format text`
- **Expected:** Consistent worker flag naming or a reminder of the worker ID needed for release.
- **Observed:** Both exited `0`. Because `USER` in the shell did not match `hallway-research-1`, omitting `--worker` on `fes queue release` would have defaulted to `USER`; checking `fes queue release --help` ahead of time prevented a mismatch error.
- **Worked around / had to look up:** Checked `fes queue release --help` before running `release`.
- **Would have helped:** Accepting `--worker` as an alias/companion on `orient` (or mentioning `release --worker <WORKER>` in the `lease:` output line of `orient --claim`).
- **Severity:** cosmetic

### Worked Well
- **Library scoping (`FES2_LIBRARY=shadow`) from outside the KB workspace:** Running `fes` from another directory with `FES2_LIBRARY=shadow` worked immediately across every command without needing `-C` on every call; `fes health --format text` confirmed `[shadow] KBs=[<research-kb>, <kb-b>, <kb-c>, <kb-d>] entries=16699`.
- **`fes query` and `fes neighbors`:** Fast, high-signal results with epistemic badges (`[unverified]`, `[verified]`), `searched=[...]` vs `not_searched=[...]` transparency, and immediate reflection of both frontmatter `related` edges and body `[[wikilink]]` edges (`4 edges` on `<research-kb>:<task-a>` immediately after `fes link`).
- **`fes create --dry-run` and `fes link --dry-run`:** Auto-routed `-t note` into `research-notes/<id>.md`, preserved untouched formatting on `fes link`, and printed exact unified diffs + `blake3:` hashes before writing.
- **`fes meta log`:** Appended `work_log entry (hallway-research-1)` cleanly in one command.
- **`fes commit --dry-run` and `fes commit`:** Resolved both the new `.md` file (`research-notes/hallway-usability-test-shadow-note-2026-12-17.md`) and `.kb/meta/<task-a>.jsonl` from just the two `<kb>:<id>` handles, committed cleanly, and left `git status` clean.
- **`fes queue pulse` and `fes queue release`:** `pulse` concisely showed `active_leases=1` and placed our newly added `work_log` at the top of `recent_meta=25`; `queue release --worker hallway-research-1` cleanly returned `active_leases=0`.
- **`--help` examples and global `--format` docs:** Clear, consistent `--help` across all subcommands; `--format text` override worked reliably in piped non-TTY execution.
