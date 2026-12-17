---
id: adr-0005
adr_number: "0005"
title: "Agents as first-class users: separate Interface Models, personas, agent interviews, and hallway testing"
type: adr
status: accepted
date: "2026-12-16"
deciders:
  - mark
related_adrs:
  - adr-0002
  - adr-0003
  - adr-0006
tags:
  - agent-ux
  - ux
  - testing
  - hallway-testing
---

# ADR-0005: Agents as first-class users — Interface Modeling, Interviews, and Hallway Testing

## Context

Most developer tools treat "agent integration" as exposing raw CRUD wrappers over internal storage structs (`Entry`, `MetaRow`, `LeaseRow`). That repeats the classic database-form UI mistake for a new user class.

AI agents have distinct **perceptual constraints, turn economics, pretraining priors, and failure modes**:
- **Turn latency & context budget are the agent's screen size:** Six sequential CRUD calls to claim a ticket, read its parent, read governing ADRs, find where the body starts past frontmatter, and check prior pass logs wastes 30+ seconds and thousands of repeated prefix tokens.
- **Silent-failure blindness:** Humans notice visual anomalies; agents treat an unadorned `[]`, a silently dropped argument, or a truncated body as complete truth and propagate confident errors downstream.
- **Silent workarounds hide defects:** When a flag or output shape fights an agent's pretrained expectations, the agent scripts around it in bash/Python and finishes the task—hiding the UX defect while paying the detour tax on every future run.

## Decision

### 1. Separate the Domain Model from the Interface Models

`FeS2` explicitly separates **Domain/Storage Primitives** (`fes2-model`, `fes2-patch`, `fes2-index`, `fes2-protocols`) from **Persona-Specific Interface Projections** (`fes2-engine` UX layer and `fes2-surfaces`):

| User Persona | Attention / Turn Constraint | Primary Interface Projections & Affordances |
| :--- | :--- | :--- |
| **1. Bounded Queue Worker Agent** (`dev`, `research-worker`, `reviser`) | Cold start on 1 target; tight context window; must not act without lock | 1-call `orient <profile> <id> --claim` (atomic lease + role-projected fields + 2-hop ADRs/standards + `.kb/meta/` tail + 1-based line offsets + `left_out` ledger); `patch --dry-run` diff; `body_truncated` write guard. |
| **2. Conductor / Triage Agent** (`investigation-conductor`, `pipeline-conductor`) | High fan-out across 100s of items; must never read full prose bodies | `queue_inspect` (`board`, `ready`, `oldest`, `retest_due`, `claims` classification); `query` `group_by` facets; atomic `absorb` (commit SHA + QC receipt + park enforcement). |
| **3. Cold Reviewer / Fact-Checker Agent** | Zero shared context with author; adversarial verification | `orient reviewer <id>` separating current claims/values from `.kb/meta/` verification hashes (`fresh` vs. `stale`), Proviso sweeps, governing ADRs, and structured `review` outcomes. |
| **4. Interactive Assistant Agent** (live chat via MCP or CLI) | Exploratory discovery across unfamiliar KBs | Schema/context `orient` (separating `kb_authored` data from `engine_guidance`), epistemic `query` (`match`, `searched`, `not_searched`, tag/ID rescue `hint`s), self-teaching refusals (`did_you_mean`, `suggestion`), boolean/string input normalization. |
| **5. Human Author in IDE** (VS Code, Zed, Obsidian) | Direct file reading & prose editing | Slim ~15-line `.md` frontmatter (logs kept out in `.kb/meta/`), byte-preserving patches, fast `fes` text tables, and `fes2 lsp` autocomplete/hover/diagnostics (M4). |
| **6. Human Reviewer / Operator** (custom pipeline dashboards) | ~20-minute review/decision windows across KBs | Sub-10ms cross-KB `query` + `group_by` facets, loopback REST + SSE live change stream, `--dry-run` command/diff previews before mutating shared KBs. |

### 2. Agent User Interviews before freezing surfaces

Before freezing CLI flags, MCP tool schemas, or JSON response envelopes in Milestones 1 and 2:
- Run structured **Agent User Interviews** across at least two unprimed model tiers (a fast worker model and a frontier reasoning model).
- Present *only* a realistic task goal (or candidate `--help` / `tools/list` schema) and ask/observe:
  1. What exact command or JSON payload do you try *first* without looking up examples?
  2. Which flag names, key names, or exit codes feel ambiguous or surprising?
  3. Which fields in the response do you actually use vs. ignore?
- Record interview findings in `fes2-kb/notes/` and align flag aliases, parameter names, and `suggestion` hints with observed model priors rather than forcing skills to memorize unnatural spellings.

### 3. Zero-coaching Agent Hallway Usability Testing & built-in `fes2 feedback`

Every milestone requires a **Zero-Coaching Hallway Agent Test** before closing:
- A fresh subagent with zero development context is placed in a scratch workspace with only the compiled `fes2` binary (and `orient` / `--help`) and given an end-to-end user task (e.g., reproducing the `itsdangerous` software-KB workflow or an investigative contract-correlation workflow).
- **Mandatory friction logging (`feedback/YYYY-MM-DD-<slug>.md`):**
  - Stored as **one file per report** under `fes2/feedback/` so parallel branches never conflict on a shared feedback log.
  - Supported directly by `fes2 feedback` (CLI) and `kb_feedback` (MCP) so agents can record friction in flow (`command`, `observed`, `expected`, `worked_around`, `would_have_helped`, `worked_well`, `severity: blocked|slowed|annoyed|cosmetic`), falling back to `$XDG_DATA_HOME/fes2/feedback/` when outside the `fes2` repo.
  - **Subject redaction rule:** Investigative subjects (real individuals, private entities, witnesses) must *always* be replaced with stable placeholders (`<person-a>`, `<vendor-b>`, `<county-c>`) in feedback logs, docstrings, and test fixtures; public technical identifiers (PIIDs, docket formats, schema flags, exact error codes) stay verbatim so reports remain 100% reproducible.
  - **Observation vs. conclusion:** Reports must quote the exact invocation (including pipes/redirects) and separate observed output/exit code from hypothesized root cause.
  - **Visible loop closure:** Original complaint prose is never rewritten; maintainers prepend `[fixed <sha>]`, `[tracked <id>]`, or `[wontfix: <reason>]` so recurring friction patterns stay visible across runs.

## Consequences

- Public surfaces are shaped around measured human and agent workflows rather than internal database tables.
- Silent agent workarounds surface early as tracked usability bugs before calcification in downstream skills.

## Implementation Status

- **Shipped (`M1`–`M3`):** Separation of domain/storage crates from persona-tuned `fes2-engine` + `fes2-surfaces` projections, role-profiled `orient` (`dev`, `reviewer`, `research-worker`, `editorial-reviser`, `editorial-fact-checker`, `--claim`, `--cold-copy`), conductor/worker `queue` verbs, epistemic `query` disclosures, `fes2 feedback` CLI + `kb_feedback` MCP tool, and completed zero-coaching hallway usability runs recorded under `feedback/`.
- **Still planned:** `fes2 lsp` IDE ergonomics (`[[m4-editor-lsp-and-polish]]`), CLI help/discoverability overhaul (`[[m4-cli-help-and-discoverability-overhaul]]`), and executable docs/tutorial verification (`[[m4-executable-docs-runner-and-user-kb-compat-corpus]]`).
