# Experiment: a slice of `fes2`, rebuilt in Blood from a spec

Status: plan and spec written, nothing built. Written 2026-12-29 against `fes2` at `3e96491` and Blood 0.0.26.

## The question

How clean a program do we get when we rebuild part of `fes2` in Blood from a written spec, how does it compare with
the Rust and Pyrite versions, and what did it cost? The result can be compared fairly. The cost cannot: this build
starts with a spec and cases that the Rust build did not have.

The spec and its write cases are useful even if Blood is not. Nothing before this described byte for byte what a write
does, in a form another program can be tested against.

## The slice

| In | Out |
|---|---|
| reading, ids, hashes | semantic search |
| byte-preserving edits to frontmatter and body, with guards | the daemon, HTTP, MCP |
| create, delete, value and status checks | locations, geometry, graph predicates |
| verification records: verified, stale, unverified | the other epistemic states, claims, sources, migration |
| keyword search with filters | ranking, snippets, facets |
| the task queue: ready, claim, release, move | durable claims, park, review, asks |

## What is here

| Path | What | Who sees it |
|---|---|---|
| `builder/SPEC.md` | 83 rules in 15 areas, and what is left open on purpose | builder |
| `builder/cases/` | 121 cases: 19 `format`, 84 `documented`, 18 `observed` | builder |
| `builder/run_cases.py` | runs the cases against any program with the `fes` command line | builder |
| `holdout/cases/` | 36 cases on the same rules with other inputs | nobody who builds |
| `holdout/change-request/` | a feature none of the programs has, with 7 cases | nobody, until step 6 |

The expected files were written from the rules and then run against `fes`. Where the two differed, the documents and
the Rust decided whether the rule was wrong (then it was corrected and marked `observed`) or the point is open. `fes`
now passes all 121 and all 36, and none of the 7. The runner was checked too: with one wrong expectation put in each
of the 121 cases, every one failed, and four programs that misbehave on purpose passed none.

Four rules have no case of their own. Every case checks **E1** and **L5**, and **W1** is only a definition. **L2**, safety
when killed, needs a test of another kind (step 5).

## Who does what

- **Spec owner**: has read the Rust. Answers questions only by changing `SPEC.md` and adding a case, and logs each
  question in `questions.md`. The number and kind of questions is a result: it measures the spec.
- **Builder**: a fresh session on a new private repository that holds only the kit below. No access to `fes2`, `pyrite`, this folder or
  this conversation. It may read Blood's own documentation, packages and source.
- **Control builder**: the same, in Rust, for `get` and `patch` only.
- **Scorer**: runs the holdout, once, after the builder says it is done.

The builders use the same model, effort setting and instructions. Blood stays at 0.0.26 for the whole build.

The kit, made from the root of `fes2` into an empty folder `$KIT`:

```bash
cp -R experiments/fes2-blood/builder/. "$KIT"/ && mkdir -p "$KIT"/format/vectors && cp docs/meta-format.md "$KIT"/format/ && cp -R tests/conformance/pyrite/meta/filename tests/conformance/pyrite/meta/hash tests/conformance/pyrite/meta/parse "$KIT"/format/vectors/
```

## Why a Rust control

If the Blood program is smaller and cleaner than `fes2`, that could be Blood, or the spec, or doing it a second time. A
small Rust rebuild from the same spec separates them. `get` and `patch` are the right part: they are the hardest to do
well, and 70 cases and 23 holdout cases use nothing else.

## Steps

1. **Try the risky parts first**, one small Blood program each: YAML reading that keeps byte positions; BLAKE3 and
   SHA-256; a file lock between processes; write, sync and rename; keyword search with stemming, from `pkg/bsqlite` or by hand.
   *Stop if one cannot be done and has no way round.*
2. **`get` and `patch`**, in Blood and in the Rust control. Done when
   `run_cases.py --commands get,patch` passes. Compare the two before going on.
   *Stop if Blood has used four times the control's tokens and is not done.*
3. **`create`, `delete` and `meta`** (95 cases so far).
4. **`query` and `queue`** (all 121).
5. **Score**: the holdout; random edits run through `fes` and the new program, comparing the files; killing the program in the middle of
   writes; the measurements below.
6. **Change request**: a fresh session adds the same feature to each of the three programs.
7. **Write up**, with the Blood problems found on the way.

## What gets measured

| Question | Measure | Take care |
|---|---|---|
| Does it work? | builder and holdout cases passed; differences found by random edits; files damaged by kills | `fes2` passes the cases by construction, because they describe it. That is not a score for `fes2` |
| Is it clean? | lines in the slice; largest function; number of dependencies; a review by a reader who is given the code without being told what is being compared | `fes2` does more than the slice. Count only functions that the cases run, found with a coverage build, and give the whole size beside it |
| Is it fast? | start-up, `get`, `patch` and `query` on 100, 1,000 and 10,000 entries, first run and repeated; memory; size of the program | same machine, `fes2` without its daemon |
| What does change cost? | step 6: tokens, files and lines touched, old tests broken, cases passed at the first try | one try each is an anecdote; do three |
| What did it cost to build? | tokens, sessions, human interventions, spec questions, time lost to Blood problems | see below |

**Cost of the Rust version.** From git, `fes2` has 625 commits since 2026-12-16 and about 214,000 lines of Rust, half of
it tests. That is the whole program, with no token count and without the design work before it. Report it as background
and compare cost only between Blood and the control.

**Pyrite.** It needs a small adapter from these commands to its own, since its options and error shape differ. Three
frontmatter files edited with it by hand gave the bytes the cases expect, except that in one it kept the old value's
quotes. So Pyrite can take part, scored on the 19 `format` cases and 7 more in the holdout, with an adapter that accepts
either quoting. The other cases describe `fes2` and would not be fair to it.

## Risks

- **Blood changes fast.** Hence one pinned version. If a compiler bug blocks the build, find a way round and log it.
- **The spec leans towards `fes2`.** 23 cases rest only on what `fes2` does. The Blood program may be right where they are wrong, so a
  question about an `observed` rule may change the rule.
- **The holdout comes from the same author as the spec.** A misreading would be in both. Random edits against `fes` cover part of that.
- **A good result does not mean "move to Blood".** It is an early language with one main sponsor. This measures what it is like
  to build with, not whether to depend on it.

## The Seam pack

During the build, log each Blood problem when it happens: the smallest program that shows it, the version, what was expected and the
way round. Make a pack at the end only if some of these would have saved real time. Tie every entry to 0.0.26 and give it a
short expiry, because many will be fixed soon.

## Found in `fes2` while writing the spec

Each was reproduced on a build of `3e96491`. None is filed or fixed. The spec leaves these open or follows
the behaviour, so no case depends on the outcome.

Bugs, in my reading:

1. **`patch ID --set id=OTHER` is accepted.** It can give two files the same id, after which both answer `AMBIGUOUS`, and the entry's
   records stay under the old id. It also accepts an invalid id such as `Bad ID!`. *Suggest: refuse.*
2. **A required reason is thrown away.** `patch --set status=… --reason …` insists on a reason when the schema does, then stores it
   nowhere. `queue transition` does record it. *Suggest: record it the same way.*
3. **A comment is lost.** Setting a key whose value is a list or mapping over several lines drops the comment on the key's own line
   (`refs: # why`). With a one-line value the comment is kept. *Suggest: keep it.*
4. **A file with unsafe YAML looks as if it does not exist.** ADR-0001 says such a file can be read and that `patch` refuses it with
   `UNSAFE_YAML_CONSTRUCT`. In fact `get` and `patch` say `NOT_FOUND`, with no hint that the file was skipped. *Suggest: at least name the file and
   the reason.*

One case no document covers: when `^marker` stands alone after a blank line below a quote, `--replace-block` replaces only the marker's
line and leaves the old quote above the new text.

ADR-0001 is out of date in four places: ids may have 200 characters (the limit is 180); a link that leaves the KB is refused with
`OUTSIDE_KB_ROOT` (it is skipped silently); a patch that changes nothing replies `outcome: "noop"` (it replies `changed: false`); the
temporary file is beside the target (it is in `.kb/.tmp/`).

## To decide before step 1

1. **Where the build lives.** Suggest a new private repository, `fes2-blood`, so that the builder cannot see the Rust.
2. **The stop rule in step 2.** Suggest four times the control's tokens. The number is a judgement.
3. **The four bugs.** Suggest fixing them in `fes2` first, each with a case, so that Blood is not built to match a bug.
