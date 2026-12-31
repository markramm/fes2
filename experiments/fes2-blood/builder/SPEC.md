# `fes`, the slice: what to build

Build a command-line program that reads and edits a folder of Markdown files. The files are the only
truth: people edit them in other programs at the same time, so an edit changes what was asked and not
one byte more.

This folder is all you get:

- this file: the rules, each with a short code such as **P3**;
- `cases/`: one JSON file per example, each naming the rules it shows;
- `kb/basic.yaml`: the schema the cases use;
- `run_cases.py`: runs the cases against your program (`python3 run_cases.py --bin PATH`);
- `format/`: the record format (`meta-format.md`) and its test vectors.

The rules decide; the cases show them. Some cases are kept from you and also follow these rules, so
build the rule and not the example. **If a rule is unclear or two rules disagree, ask.** Do not guess
and do not look for another implementation: each question is a hole in this document, and finding them
is part of the work.

Speed is measured at the end but has no pass mark.

## Reading a case

| Key | Meaning |
|---|---|
| `rule` | the rules it shows |
| `basis` | `format`: any tool that shares these files must agree; `documented`: promised by the first implementation's documents; `observed`: what the first implementation does, with no document that says so |
| `files` | the KB at the start, beside `kb.yaml`. A list is lines, each ended by LF; a string is the exact content |
| `records` | record files at the start, under `.kb/meta/` |
| `steps` | done in order |

A step is one command (`run`), several started together (`parallel`, with the count of each exit code in
`exits`, or a list of the codes allowed), a change made by someone else (`write`; `null` deletes), `chmod`,
or `wait_seconds`. For a command:

| Key | Meaning |
|---|---|
| `exit` | the exit code; 0 when absent |
| `out` | what the JSON on stdout must hold. Objects may hold more keys; lists must have the same length |
| `err` | the same, for `error` in the JSON on stderr |
| `files` | files that now have this content. **Every other file must be unchanged**, and no new file may appear outside `.kb/` |
| `records` | the records added by this step, per file. Earlier lines must keep their bytes |
| `any_bytes`, `any_records` | files whose exact content this case does not check |
| `save` | keeps a value from `out`, used later as `${name}` |

Matchers: `{"$re": …}` a regular expression, `{"$exact": …}` no further keys, `{"$set": …}` any order,
`{"$ids": …}` the `id`s in any order, `{"$contains": …}` at least these, `{"$absent": true}` no such key.

## Commands

The runner calls `fes -C KB --json COMMAND …`. `-C` names the KB folder; `--json` asks for JSON, the only
output described here.

```text
get ID [--max-lines N]
query [TEXT] [--type T]… [--tag T]… [--where EXPR]… [--sort title|id] [--limit N] [--offset N]
create --title TITLE [--id ID] [-t TYPE] [--summary S] [--tag T]… [-f KEY=VALUE]… [-b BODY] [--dry-run]
patch ID [--set KEY=VALUE]… [--append KEY=VALUE]… [--remove KEY=VALUE]… [--unset KEY]…
         [--replace-section HEADING | --append-section HEADING | --replace-block MARKER | --replace-body [FILE|-]]
         [--content TEXT | --content-file FILE]
         [--expect-hash H] [--expect-body-hash H] [--expect-frontmatter-hash H]
         [--force] [--reason TEXT] [--dry-run]
delete ID [--expect-hash H | --force] [--dry-run]
meta verify ID --target TARGET [--quote TEXT] [--source REF] [--source-tier 1A|1B|2|3] [--author A] --note TEXT
meta log ID --kind KIND [--author A] --note TEXT
meta list ID
queue ready
queue check-ready ID
queue claim|heartbeat ID --worker W [--ttl SECONDS]
queue release ID --worker W
queue transition ID STATE --worker W [--reason TEXT]
queue pull-next --worker W
```

`-f` and `--set` are the same flag on `patch`. `FES2_CACHE_DIR` names a folder for anything that is not part
of the KB: a cache, if you keep one, and the claims. `FES2_ACTOR` is the author when `--author` is absent.

### `kb.yaml`

`name`; `ignore_globs`, paths that are not entries; and `types`. A type has `fields`, each with a `type`
(`text`, `number`, `boolean`, `date`, `select` with `options`, `list`, `ref_list`, `any`) and optionally
`required` and `default`. It may have a `state_machine` (**V4**) and `protocols.claimable` (the queue).
Every type also has `id`, `title`, `type`, `summary` (text), `tags` and `aliases` (lists). Ignore any key not named here.

## E. Replies and errors

- **E1** Success: exit code 0 and one JSON document on stdout.
- **E2** Failure: nothing on stdout, and on stderr `{"error": {"code", "message", "retryable", …}}`.
  Details with nothing to say are left out, not empty.
- **E3** Exit codes:

  | Exit | Codes |
  |---|---|
  | 1 | `NOT_FOUND`, `KB_NOT_FOUND`, `AMBIGUOUS`, `DUPLICATE_ID`, `VALIDATION_FAILED`, `TRANSITION_DENIED`, `PROTOCOL_NOT_BOUND`, `CONFLICT`, `TRUNCATED_READ_WRITE_REFUSED`, `UNSAFE_YAML_CONSTRUCT` |
  | 2 | `INVALID_ARGUMENT`: the command line is wrong, including an unknown command or flag |
  | 3 | `IO_ERROR`, `INDEX_ERROR` |
  | 4 | `LEASE_HELD` |

  Finding nothing, and a change that changes nothing, are successes.
- **E4** `retryable` is true for `CONFLICT` and `LEASE_HELD` only.
- **E5** A command that fails has changed no file and added no record, even if part of it was valid.

## W. Which files are entries

- **W1** A KB is a folder that holds `kb.yaml`.
- **W2** Its entries are the files ending in `.md` (any letter case) at any depth, except: names that start
  with `.` and everything under such a folder; folders named `_templates`; files named `README.md` (both in any
  letter case); paths that match `ignore_globs`; and symbolic links.
- **W3** A file whose frontmatter cannot be read (**R5**, **P11**) is not an entry. It stops nothing else, and
  `query` names it in `skipped_files` as `"<kb>:<path>"`. A command that asks for that entry, by path or by the id on the
  file's `id:` line (with no such line, by the id **I2** gives), fails with the path in `candidate_paths`: `UNSAFE_YAML_CONSTRUCT`
  for the cases in **P11**, else `NOT_FOUND`.
- **W4** When two files have the same id, any command that names that id fails with `AMBIGUOUS` and lists both in
  `candidate_paths`, sorted.

## I. Ids

- **I1** The frontmatter key `id`, when it is a string, is the id exactly as written, even where **I3** would
  refuse it. Any other value is not an id.
- **I2** Otherwise the id is the path from the KB folder without `.md`, joined with `/`. A path segment stays as
  written unless it holds white space, a control character or one of `` : # ^ | [ ] \ ` ``; then it is slugified (**I4**).
- **I3** The id of a new entry has 1 to 180 characters from `a-z 0-9 . _ / -`, starts with a letter or digit, and has
  no `..`, no empty segment and no segment that starts with `.`. Otherwise `INVALID_ARGUMENT`.
- **I4** To slugify: ASCII letters to lower case; every run of anything but `a-z` and `0-9` becomes one `-`; no
  `-` at either end; if nothing is left, `untitled`.
- **I5** Two ids that differ only in letter case count as the same when creating.
- **I6** `KB:ID` also names an entry. An unknown KB is `KB_NOT_FOUND` with `candidate_kbs`. Letter case matters
  when reading; if only the case is wrong, `NOT_FOUND` carries the right id in `did_you_mean`.

## R. Reading

- **R1** `get` replies with `kb`, `id`, `entry_ref` (`kb:id`), `title`, `entry_type`, `path`, `fields`, `body`,
  `body_truncated`, `frontmatter_lines`, `body_lines`, `spans`, the three hashes (**H1**) and `epistemic` (**M4**).
  `fields` is the frontmatter as JSON. If the file does not give `id` or `type`, `fields` holds the inferred ones;
  an inferred title is not in `fields`. `type` defaults to `note`.
- **R2** The title is the `title` key when that is a string, else the text of the first heading, else the id.
- **R3** Frontmatter is a first line `---` (a BOM may precede it) up to the next line `---`. A file that does not
  start that way has none, and all of it is body. An empty file is an entry.
- **R4** `frontmatter_lines` and `body_lines` are `[first, last]`, counted from 1. The frontmatter's include both `---`
  lines; with no frontmatter they are `[0, 0]`.
- **R5** Frontmatter is YAML 1.2 (core schema): `yes`, `off`, `12:30` and dates are strings, `0x1F` and `0o17` are
  integers, `1_000` is a string. A `.inf` or `.nan` makes the file unreadable (**W3**).
- **R6** `spans` lists every heading in order, then every marked block in order, as
  `{"kind", "selector", "start_line", "end_line"}`. A heading's selector is its slug (**I4**) and its lines are its section
  (**B1**). A block's is `^` and its marker, and its lines are the block (**B4**). `spans` is absent when there are none.
- **R7** `--max-lines N` returns at most N body lines, without the last line's ending when it cuts. A cut body has
  `body_truncated: true`. N below 1 is `INVALID_ARGUMENT`.

## H. Hashes

- **H1** `blake3:` and the hex BLAKE3 of raw bytes. `content_hash`: the whole file. `frontmatter_hash`: from the first
  byte (a BOM included) through the closing `---`, without its line ending. `body_hash`: everything after that line
  ending.
- **H2** With no frontmatter, `frontmatter_hash` is the hash of zero bytes and `body_hash` equals `content_hash`.
- **H3** `create` and `patch` reply with `id`, `path`, `changed`, `dry_run`, `changed_layers` (`frontmatter`, `body`; absent
  when nothing changed), `epistemic_state`, and the three hashes of the file as it now is.
- **H4** When the body is cut (**R7**), `content_hash` and `body_hash` start with `truncated:`, before `blake3:`.

## P. Editing frontmatter

- **P1** One `patch` applies all its edits in this order, whatever their order on the command line: `--set`,
  `--append`, `--remove`, `--unset`, then the body edit. It writes once. With no edit at all: `INVALID_ARGUMENT`.
- **P2** `KEY=VALUE` splits at the first `=`; with none, `INVALID_ARGUMENT`. For `--set` the value is trimmed, then: `[…]`
  and `{…}` are JSON; `true` and `false` are booleans; a number is a number, unless it has a leading zero (`007`);
  anything else, `null` included, is text. For `--append` and `--remove`, `{…}` is JSON and anything else is text.
- **P3** Setting a key that exists replaces its value and nothing else. A comment on the key's line stays there, one space
  before it, whether the old and the new value take one line or several. Comments and blank lines before the next
  key stay. Only top-level keys count: not a nested key, nor a line inside a multi-line text.
- **P4** A new key goes after the last key's value, before any comment or blank line that ends the frontmatter.
- **P5** Setting a key to the value it already has changes nothing, however it is quoted. `1` and `1.0` are different
  values. When nothing changes, nothing is written and `changed` is false.
- **P6** New lines end in CRLF if the file has any CRLF, else LF. A BOM stays.
- **P7** `--unset` removes the key with all lines of its value, and no comment that stands on its own line. A missing key is no
  change. `id`, `title` and `type` cannot be removed (exit 1).
- **P8** `--append` adds one item at the end of a list, at the indent its items already have. A missing or empty key becomes
  a list. An item already there is no change. A `[a, b]` list is rewritten with one item per line. A value that
  is not a list: `VALIDATION_FAILED`.
- **P9** `--remove` takes out the equal item, with its line. A missing key or item is no change. Removing the last item removes the key.
  A value that is not a list: `VALIDATION_FAILED`.
- **P10** How values are written:
  - children are indented two spaces from their key, list items as `- `; mapping keys are sorted; an empty list is `[]`, an empty
    mapping `{}`; a list inside a list starts on the line after its `-`;
  - text is plain unless it needs double quotes: when it is empty; starts or ends with white space; is, in any letter case,
    `y n yes no true false on off null ~ = <<` or `.inf`, `.nan` in any form; starts with `-`; looks like a number (a leading
    zero, `0x`, `_` between digits included) or a date; or holds a control character, U+2028, U+2029 or any of
    ``: # [ ] { } , & * ! | > ' " % @ ` ?``;
  - inside quotes: `\\`, `\"`, `\n`, `\r`, `\t`, and `\u` with four hex digits for other control characters;
  - keys follow the same rule, and are also quoted when they hold white space or `\`, or start with `+` or `.`.
- **P11** A file whose frontmatter has an anchor or alias, a merge key (`<<`), a repeated key, or is one `{…}` mapping is
  never edited: `UNSAFE_YAML_CONSTRUCT`, file unchanged.
- **P12** A file with no frontmatter can be read but not patched: `VALIDATION_FAILED`.
- **P13** An entry keeps its id. Setting `id` to anything but the id it has: `VALIDATION_FAILED`.

## B. Editing the body

- **B1** A heading is a line of one to six `#` and a space, indented at most three spaces, outside code fences (```` ``` ````
  and `~~~`), indented code and HTML comments. Its section runs to the next heading of the same or a higher level, or the end. A heading
  is named by its slug or its text, in any letter case; the first match counts.
- **B2** `--replace-section` keeps the heading line and replaces the rest of the section, sub-headings included, with a blank line,
  the content without leading and trailing line breaks, and a blank line. Empty content leaves one blank
  line. A missing heading: `NOT_FOUND`.
- **B3** `--append-section` puts the content on the line after the section's last text, and a blank line after it. In a section with no
  text, one blank line comes between heading and content. A `---` that ends the section stays last. A missing heading is added at
  the end of the body: a blank line, `## HEADING`, a blank line, the content.
- **B4** A block is marked by `^marker` at the end of its last line after a space, or alone on the line directly below it. A marker
  has letters, digits, `_` and `-`, starts with a letter or digit and holds at least one letter; code fences hide markers.
  At the end of a line it marks that paragraph, quote or table, or in a list that one item. Alone on a line it marks the quote or
  fenced code directly above, or the whole list. `--replace-block` (with or without `^`) replaces the whole block and keeps
  the marker where it was. Not found: `NOT_FOUND`. Used twice: `VALIDATION_FAILED`.
- **B5** `--replace-body` writes the content exactly as given, from `--content`, a file, or stdin (`-`).
- **B6** The other body edits need `--content` or `--content-file`, else `INVALID_ARGUMENT`.

## G. Guards against overwriting

- **G1** `--expect-hash` must equal the file's `content_hash`, else `CONFLICT` with `current_hash`, `current_body_hash` and
  `current_frontmatter_hash`. An empty guard is `INVALID_ARGUMENT`.
- **G2** `--expect-frontmatter-hash` and `--expect-body-hash` do the same for one part and ignore changes to the other. If they are the
  only guards, each part the patch edits needs its own, else `INVALID_ARGUMENT`.
- **G3** `--replace-body` and `--replace-section` need `--expect-hash`, `--expect-body-hash` or `--force`; `delete` needs
  `--expect-hash` or `--force`. Otherwise `INVALID_ARGUMENT`.
- **G4** A `truncated:` hash (**H4**) as guard for a body edit or a delete is `TRUNCATED_READ_WRITE_REFUSED`. For a patch
  that edits only frontmatter, a `truncated:` content hash works as the full one.

## C. Creating

- **C1** The id is `--id`, or the slug of the title. The file is `<id>.md`; folders are made as needed. The type defaults to `note`.
- **C2** Keys in this order: `id`, `title`, `type`, `summary`, the other fields by name, `tags`. Absent ones are left out. Values as in
  **P10**.
- **C3** Then `---`, a blank line and the body. With no `-b` that is `# TITLE`. A body that starts with `# ` is
  used as it is; any other goes below `# TITLE` and a blank line. The file ends with one line break.
- **C4** A declared `default` is written when no value is given. A missing required field: `VALIDATION_FAILED`.
- **C5** An id in use: `DUPLICATE_ID`. If the id is free but its file exists, exit 1 and the file is unchanged.

## D. Deleting

- **D1** `delete` removes the file, under the guards **G1**, **G3** and **G4**. It replies with `id`, `path`, `changed`, `dry_run`.
- **D2** It adds a record: `kind` `work_log`, `target` `entry`, `verdict` `deleted`, and `data` with `tombstone: true`, `deleted_hash`
  (the `content_hash`) and `deleted_path`.
- **D3** An entry created later under that id starts with no records.

## V. Checking values

- **V1** `create` refuses an unknown type (`did_you_mean` lists the known ones). `create` and `patch` refuse to set a field the type does not
  declare. Both are `VALIDATION_FAILED`; for a field, `violations` names it: `[{"field", "message", …}]`.
- **V2** A value must fit its declared type; `date` is a real `YYYY-MM-DD` date or an RFC 3339 time. `patch` checks only the fields it
  touches: problems already in the file do not block it.
- **V3** Before the check, a number or boolean given for a `text`, `select` or `date` field becomes text, and a single value given for a
  list field becomes a list of one.
- **V4** A `state_machine` names a `field`, its `states`, the `settled` ones and the allowed `transitions`. Any other move is
  `TRANSITION_DENIED`. So is a move marked `reason_required` without a `--reason`. When `patch` moves the state with a
  `--reason`, it adds a `work_log` record with `data.transition` `{"from", "to"}` and `data.reason`.

## M. Records

`format/meta-format.md` is the full definition; sections 2, 3 and 4 apply here, and 1, 5 and 6 do not.

- **M1** Records about an entry are lines of JSON in `.kb/meta/<encoded id>.jsonl`. They are only ever added. `meta log` adds one
  with the given `kind` (`work-log` is stored as `work_log`), `target` `entry`, `author` and `note`.
- **M2** `meta verify` adds a record of kind `verification` with `verdict` `verified`, `source_ref`, `data.source_tier` and `value_hash`. `--target`
  is `entry`, `field:NAME`, `^MARKER` (stored as `block:^MARKER`), `#HEADING` (stored as `heading:<slug>`) or `quote` with `--quote`.
  If that is not in the entry, exit 1 and no record.
- **M3** `value_hash` follows section 4 of the format.
- **M4** A verification is `fresh` while the hash of its target, computed from the file now, equals `value_hash`, else `stale`.
  `epistemic` is `{"state", "verified_anchors", "stale_anchors"}`: the counts of each, and `state` is `stale` if any is
  stale, else `verified` if any is fresh, else `unverified`.
- **M5** A verification needs a `--source`; tier `3` alone and a source inside a KB (`<kb>:…`) are refused: `VALIDATION_FAILED`.
- **M6** `meta list`, `log` and `verify` reply with `epistemic` and `records`, oldest first:
  `[{"record", "verification_status"}]`. The status is there for verifications: `{"state"}`, and when stale also `recorded_hash` and
  `current_hash`. Lines that are not valid JSON are skipped.

## S. Searching

- **S1** `query TEXT` looks in id, title, summary, tags, aliases and body. A word is a run of letters and digits. Case and accents do not matter,
  and English word forms match (Porter stemming: `runs` finds `running`). Several words must all be there. `"…"` is a phrase, `word*` a
  prefix, and `AND`, `OR`, `NOT` and brackets combine.
- **S2** The reply has `match_verdict`, `total` and `hits`. The verdict is `strong`; or `weak`, when no entry had all the plain words
  and entries with some of them are returned; or `none`. A phrase is never loosened. With no text it is `filtered`, or `none` when
  empty.
- **S3** A search never fails because of its text, whatever punctuation it holds.
- **S4** `--where` compares a field: `=`, `!=`, `>`, `>=`, `<`, `<=`, and `FIELD IN a,b`. Numbers compare as numbers, dates by time. Several `--where` must all
  hold; several `--tag`, or `--type`, need one. An unknown field or type is `INVALID_ARGUMENT`.
- **S5** `total` counts all matches. `--limit` (25 unless given, at least 1) and `--offset` pick a page; `truncated_by` is `limit` when more
  follow. With no text the order is by id. A hit has `id`, `kb`, `entry_ref`, `title`, `entry_type`, `path`, `content_hash`.
- **S6** Every search sees the files as they are at that moment, whoever changed them.

## Q. The task queue

`protocols.claimable` names the fields: `state`, `priority`, `rank`, `blocked_by`, `parked_awaiting`, and the
`dispatchable_states`.

- **Q1** A task is ready when its state is dispatchable, nobody holds it, everything in `blocked_by` is settled (**V4**) and
  `parked_awaiting` is empty.
- **Q2** `ready` replies with `total_ready` and `items`, ordered by priority (`critical`, `high`, `medium`, `low`, none), then `rank` (lowest
  first, none last), then id. `check-ready` replies with `ready` and `unresolved_blocked_by`.
- **Q3** `claim` gives one worker the task and replies with `action` and `lease` (with `worker_id`). `action` is `claimed`, or `renewed` for the worker who
  has it. The file does not change. Refusals: held by another, `LEASE_HELD`; wrong state, `TRANSITION_DENIED`; blocked or parked,
  `VALIDATION_FAILED`; a type without the queue, `PROTOCOL_NOT_BOUND`.
- **Q4** A claim ends after `--ttl` seconds (1800 unless given); then anyone may take the task. `heartbeat` starts that time again (`action` `heartbeat`); with no claim it is
  `NOT_FOUND`. `release` ends the claim (`released`), or does nothing when there is none (`noop`). Both are `LEASE_HELD` for a
  worker who does not hold it.
- **Q5** `pull-next` claims the first ready task and replies with `claimed: true`, `item` and `lease`, or `claimed: false` when there is none. If
  others take every candidate while it runs, `LEASE_HELD`.
- **Q6** `transition` sets the state field as `patch` does (**V4** applies), adds a `work_log` record with `data.transition` `{"from", "to"}`, ends the claim
  and replies with `action` `transition:STATE`. A task held by another worker: `LEASE_HELD`.

## L. Writing safely

- **L1** Any number of processes may work on one KB at once. No edit is lost, and a guard is checked against the bytes it replaces.
- **L2** A process killed at any moment leaves every file either as it was or complete. (No case shows this.)
- **L3** A write keeps the file's permissions.
- **L4** `--dry-run` replies as the real command would, with `dry_run: true` and, for `create` and `patch`, a unified `diff`. It writes nothing.
- **L5** Anything else you store in the KB goes under `.kb/`.

## Left open on purpose

No case depends on these. Choose what is simplest and say what you chose.

- The words of messages and suggestions; reply keys not named here; scores, snippets and the order of text search results.
- The error code for **P7**'s refusal and for the second half of **C5**.
- Whether `patch` may repair files that share an id by giving one of them another (an exception to **P13**).
- A marker alone on a line with a blank line above it.
- Whether a `[a, b]` list keeps that form after `--remove`.
