---
id: hardening-review-2026-12-26
title: "Hardening review 2026-12-26"
type: note
summary: "Reports-only hardening review of fes2 at 736a07d: ranked candidates, tests, CI, interfaces, docs accuracy and release readiness."
tags:
  - review
  - hardening
---

# fes2 hardening review

## Summary

Reviewed at `736a07dcb406e97b5b7eb7286a1dbf4a563b74d5` (`main`), Rust workspace version 0.1.0. The write path, the CLI error shape and the packaging are in good condition: about 60 failing CLI calls all returned one JSON error document with the documented exit code, and the published v0.1.0 archives install and run. The weak spots are at the edges. Several paths report success when the caller did not get what they asked for: output that could not be written, a `-C` inside `fes batch`, a misspelled HTTP field. The CLI's fallback from the daemon can apply one write twice. `main` has been red since 2026-12-22 on a test that two pull requests broke together. PRs #30 and #33 contain the fix, but nothing requires a green check before merging.

## Hardening candidates

| # | Item | Where | Why |
| :- | :--- | :--- | :--- |
| 1 | Do not run a write again after the daemon may have applied it | `crates/fes2-surfaces/src/daemon_client.rs:63-69`, `:93` | An auto-discovered daemon that takes over 15 s makes the CLI run the request locally as well. Reproduced: one `fes meta log` left two records. |
| 2 | Reject unknown fields in HTTP RPC params | `crates/fes2-model/src/request.rs:215` | `expectHash` instead of `expect_hash` is ignored, so the patch is written without its conflict check. MCP refuses the same typo. |
| 3 | Honour or refuse `-C` and other global flags in `fes batch` lines | `crates/fes2-surfaces/src/cli_batch.rs:108-110` | The flag is parsed and dropped. A `create` aimed at another KB was written to the outer one, with `ok: true`. |
| 4 | Return an error when output cannot be written | `crates/fes2-surfaces/src/lib.rs:312-316`, `:561` | A full disk gives exit 0 and an empty file. It also hides lint's exit 5. |
| 5 | Report files the index skipped | `query`, `get` | A file with broken front matter is absent from results, and nothing in the reply says so. |
| 6 | Make cache recovery work | `crates/fes2-engine/src/ops_cache.rs:75-78`, `cli_args.rs:400` | The documented rebuild (`cache gc`, then `sync`) keeps the live database, so a damaged one stays damaged. |
| 7 | Require `CI Result` on `main`, with branches up to date | repository settings | PRs #26 and #27 each passed alone and broke `main` together. |
| 8 | Finish the MCP HTTP transport | `daemon_http.rs:129-138`, `mcp.rs:62-87` | `GET /mcp` returns 404, chunked bodies are not read, and JSON-RPC batches get no answer. |
| 9 | Run the conformance suite in CI and update the mirrored vectors | `scripts/conformance-adapter.py`, `tests/conformance/pyrite/` | Today's upstream suite has 8 failures; the pinned one passes. |
| 10 | Gate the release workflow on tests and on tag = version | `.github/workflows/release.yml` | A tag push publishes without running a test or comparing the tag with `Cargo.toml`. |

Details for items 1 to 6:

- **1.** I started `fes serve --socket`, paused the process, and ran `fes meta log task-1 --kind comment --note once-only`. The CLI waited 15 s, wrote the record itself and exited 0. When the daemon resumed it wrote the record again. Any request slower than 15 s can do the same. `create` is protected by its duplicate-id check; meta appends are not, and from reading the code neither is `queue pull-next`, which could lease a second item. The fallback also fires when the daemon itself answers `IO_ERROR`. With `FES2_DAEMON_SOCKET` set there is no fallback, but a timeout still says `retryable: false` without saying that the write may have landed.
- **2.** `{"op":"patch","params":{"id":"wrongplace","expectHash":"blake3:00","ops":[{"Set":{...}}]}}` returned `ok: true` and changed the title. A query with `entrytype` instead of `entry_type` ran unfiltered. The CLI and MCP both refuse unknown arguments.
- **3.** `["-C","/nonexistent","create","-t","note",...]` piped to `fes -C i1 batch` created `i1/notes/zz1.md`.
- **4.** `fes -C mut get task-1 --json > /dev/full; echo $?` prints 0. A script that saves output for later use sees success and an empty file. A closed pipe should stay quiet; other write errors should exit 3.
- **5.** With `b.md` containing `title: [`, a query for its text returned `total: 0`, `searched: ["unk"]` and no warning, and `fes get b` returned `NOT_FOUND` with no suggestion. `fes lint` does name the file. Design principle 8 promises that a search says what it did not cover.
- **6.** With junk in the database file, `query` and `sync` both failed with `INDEX_ERROR: file is not a database`, exit 3, and no suggestion. `cache gc` then exited 0 without removing it: it only deletes databases whose KB folder is gone. The user has to find and delete the file by hand.

## Tests

- **No test for candidates 1 to 6.** I searched `crates/*/tests` for `/dev/full`, `Transfer-Encoding`, `expectHash`, "unknown field" and daemon fallback cases. The closest are `m4_param_parity_matrix.rs:523`, which checks unknown properties for MCP only, and `m4_leases_watch_and_daemons_registry.rs`, which checks routing to a healthy daemon.
- **JSON success shapes are not pinned as a whole.** Tests assert single fields. There is no snapshot of each command's top-level keys or of `/api/v2/schema.json`, so a renamed field fails only if some test happens to read it. ADR-0006 plans `insta` parity snapshots (`kb/adrs/0006-...md:82`); `insta` is not a dependency.
- **Daemon registry.** Concurrent registration and dead-process pruning are tested. A file from a newer version, or an unreadable one, is not. I tried both: a `version: 2` file was rewritten as version 1 with its unknown fields removed, and a truncated file was replaced, dropping any other daemon it listed (`daemon_registry.rs:193-197`).
- **Conformance suite.** The Rust runners cover file naming, parsing, rebuild, conversion, inlining and value hashing. Gaps:
  - `conformance-adapter.py` is not called from any workflow or test except for one parser unit test, so the "all 196 checks" claim in `kb/design.md` rests on manual runs.
  - The adapter has no `pin` command, so all three L0+ pin checks fail.
  - The mirrored Pyrite vectors and the Rust files that run them are missing from `goldens` in `scripts/protected_pins.json`, which lists only `tests/conformance/meta/**`.
  - Writes, search, the queue and the HTTP API are not covered. PR #31 proposes extending it past reads.
- **`extensions/fes2-worker.ts`** (669 lines) has no tests and no type check. It parses `fes status --json`, so a renamed field fails silently in its `catch`.
- **Tests that depend on the machine.**
  - Six permission tests fail when run as root: `cutover_cache_gc::cache_gc_keeps_db_when_kb_root_is_permission_denied`, four in `m3_unreadable_cli` and one in `m3_unreadable_stage3_cli`. They should skip, or say why they failed.
  - Two release-script tests failed in my clone, which has no tags. The reported cause was that `CHANGELOG.md` already has a 0.1.0 section. They pass in CI, which fetches tags.

## CI

- **`main` is red at the reviewed commit.** `wave_e_mcp_error_hygiene::tools_list_is_on_a_schema_diet_with_read_only_orient` fails on Linux and Windows. The MCP tool list is 20,082 bytes against a limit of 20,000. I reproduced it locally.
- **No check is required before merging.** There is no branch rule or ruleset that names one. `ci.yml` was written so that `CI Result` could be the single required check.
- **macOS often does not run.** Three of the last six pushes to `main` ended with "The job was not acquired by Runner". macOS is a release platform, so a regression there can sit unseen until tagging. `CONTRIBUTING.md` tells the maintainer to check by hand.
- **The minimum Rust version is not tested.** `Cargo.toml` says 1.89 and every job uses `stable`. A user on 1.89 would be the first to find a break. The unpinned toolchain also means a new Clippy release can turn CI red with no code change.
- **Release job.** `release.yml` runs on a tag push with no dependency on CI. It does not compare the tag with the crate version: its smoke test checks only that `fes2 --version` starts with `fes2 `. A `v0.1.1` tag on 0.1.0 code would publish archives named 0.1.1. `scripts/release` does check this, but only for someone who uses it.
- **The slow test tiers never run.** `.config/nextest.toml` defines `small`, `prepush` and `large` profiles, and nothing in `.github` or the hooks uses nextest.

## Interfaces

**Errors are consistent.** Every JSON refusal I triggered was `{"error": {"code", "message", "retryable", ...}}` on stderr with empty stdout, including argument-parsing errors. I saw exit codes 0 to 5, each with its documented meaning. The contract page should also say that errors go to stderr; at present it says so only for batch `get`.

**Success output has no common envelope:**

| Surface | Success | Failure |
| :--- | :--- | :--- |
| Most CLI commands | bare result object | `{error}` on stderr |
| `get` with several ids | bare array | array on stdout, plus `{error, skipped}` on stderr |
| `demo`, `serve`, `skill install`, `mcp-setup --project` | object with `ok: true` | `{error}` on stderr |
| `batch` | `{ok, step, result}` on stdout | `{ok, step, error}` on stdout |
| HTTP RPC | `{ok, kind, result}` | `{ok: false, error}`, HTTP 200 for domain errors |
| Other HTTP routes | varies | `{"error": "<string>"}` for 401, 403, 404, 405 and 415 |

A client that reads `error.code` breaks on the string form. Field names also vary: the active library is `library`, `library_name` (`library which`) or `active_library` (`library diff`), and counts are `total` or `total_ready`.

Other observations:

- **Patch operations over HTTP use `Set` and `ReplaceBody`**; everything else on the wire is snake_case, and `json-contracts.md` describes them as `set` and `replace_body`. Sending `set` returns 400. `/api/v2/schema.json` is generated from the real types.
- **MCP over HTTP.** `initialize` always answers protocol `2024-11-05`, which predates the Streamable HTTP transport the docs name. That transport expects 405 when a server offers no `GET` stream; fes2 returns 404. A chunked request gets "Parse error: EOF". A JSON-RPC array gets 202 and an empty body over HTTP, and silence over stdio, so the caller waits.
- **`fes serve` has no signal handler.** After SIGTERM the registry entry and the socket file remain. The next start clears them, and the CLI checks that the process is alive. On Windows that check always answers yes (`daemon_registry.rs:237-240`), so old entries stay.
- **A daemon started with `--token-file` is not auto-discovered.** It registers beside the token file; the CLI looks only in the default state folder (`daemon_registry.rs:64-69`, `:141`).
- **Worker identity defaults to `$USER`.** Two agents under one account that both omit `--worker` count as the same worker: the second `queue claim` returned `renewed`, exit 0. The fallback is documented, but not that it defeats the lock. A warning in the reply would help.
- **`fes feedback` breaks strict KBs.** It writes `date`, `slug` and `persona` with no `type`, inside the KB. On a fresh demo KB, `fes lint` went from exit 0 to exit 5.

## Docs vs code

- `fes sync --help` says to rebuild with `fes cache gc` then `fes sync`. This does not rebuild a live KB.
- `fes init --help` promises a "v2 kb.yaml schema"; the file says `version: 1`. `docs/api-versioning.md` is right.
- `docs/json-contracts.md` omits `AMBIGUOUS`, `candidate_paths` and the current hashes in `CONFLICT`. PR #34 adds `AMBIGUOUS` and the hashes.
- `docs/README.md:48` says `CONTRIBUTING.md` covers `cargo-nextest` tiers; it does not mention them. The standard `val-red-first-and-prepush-suite` gives a nextest command as its check, and the pre-push hook runs plain `cargo test`.
- `README.md` says "Sub-5ms" in several places. PR #34 replaces this with measured figures.

## Release readiness

- **Licence and metadata:** both licence files are present, and the crate and Homebrew metadata agree. GitHub shows "NOASSERTION", probably because there are two licence files.
- **Installer:** I ran `scripts/install.sh` for both variants on Linux x86_64. Checksums matched and both programs started. The v0.1.0 binary could also read a cache written by the current code.
- **Homebrew:** the three checksums in `Formula/fes2.rb` match the published `SHA256SUMS.txt`. I did not run `brew`.
- **cargo-binstall:** the Linux x86_64 archive exists and has the layout the crate metadata expects.
- **npm:** `package.json` is named `fes2`, without the `@pyrite-wiki` scope. It cannot be published under that name, because `fes2` 1.1.2 on npm is a different package. The documented install is `pi install https://github.com/markramm/fes2`, which does not use the registry. Rename it to the project scope. `npm pack --dry-run` gives a sensible four-file package.
- **Old scope:** one `@fes2/` reference remains, in a comment at `daemon_registry.rs:3`. PR #33 fixes it.
- **Upgrade note:** PR #33 moves the lease database to version 2, after which v0.1.0 refuses the shared cache. Its changelog fragment covers this.

## What is already solid

- Conflict checks on writes: `move` and `delete` require a hash, and `CONFLICT` returns the current ones.
- Formats from the future are refused with useful advice, for both `kb.yaml` and the index database.
- Property tests for the patcher and for index rebuilds, plus tests that kill the process mid-write.
- Twelve README and docs examples run as tests, and all pass.
- CI skips the build matrix for prose changes without leaving the summary check pending.

## Method and limits

Tool state was kept in a scratch folder, and the working tree is clean.

| Ran | Result |
| :--- | :--- |
| `cargo build --locked -p fes2-surfaces` | failed: the ONNX download host is blocked here |
| Same, with `--no-default-features` | built |
| `cargo test --locked -p fes2-surfaces -p fes2-model -p fes2-patch --no-default-features` | 595 passed, 7 failed (6 from running as root, 1 the red test on `main`) |
| `python3 -m unittest discover -s scripts/tests` | 63 run, 2 failed (clone without tags) |
| `scripts/run-doc-tests.py` | 12 passed, 3 skipped |
| `scripts/check-code-health` | OK |
| Pyrite conformance L0 at the pinned commit `18b9918` | 196 passed |
| Pyrite conformance L0 at `03f16e5` | 219 passed, 8 failed, all in `rebuild/` |
| About 115 CLI calls, the HTTP API, MCP over HTTP and stdio, daemon start and stop | as described above |

Not checked: semantic search, macOS and Windows behaviour, `brew install`, `cargo binstall` itself, Arm binaries, large KBs, the web inspector in a browser, and the engine, index and protocol test suites. The MCP transport rules are from my knowledge of the specification; I did not test a third-party client.
