# Changelog Fragments (`changelog.d/`)

FeS2 uses one-file-per-change changelog fragments in `changelog.d/` instead of editing `CHANGELOG.md` directly on feature branches. This eliminates `CHANGELOG.md` merge conflicts across parallel branches and agent worktrees.

## Naming Convention

Add a Markdown file named:

```text
changelog.d/<slug>.<category>.md
```

- `<slug>`: short kebab-case identifier (letters, digits, hyphens, underscores), e.g. `protected-pins-manifest` or `fix-unix-socket-perms`.
- `<category>`: one of the six allowed Keep a Changelog categories:
  - `added` — new user-facing features, commands, endpoints, or tooling
  - `changed` — changes to existing behavior, defaults, or ergonomics
  - `fixed` — bug fixes and crash/edge-case resolutions
  - `security` — security hardening, authorization, or containment fixes
  - `docs` — notable documentation or specification updates
  - `removed` — removed features, deprecated options, or dropped formats

## Fragment Content

Write 1–3 concise bullet-ready lines describing the user-facing impact (you may omit a leading `- `; `scripts/release` normalizes each entry into a Markdown bullet):

```markdown
Add `scripts/heavy_lock` kernel-`flock` wrapper to serialize heavy local test runs across git worktrees.
```

## Previewing and Releasing

Preview the assembled changelog section and run all release preconditions without modifying any files:

```bash
scripts/release --dry-run
```

During a release cut, maintainers run `scripts/release --execute --version <semver>` on a clean tree to assemble `CHANGELOG.md`, remove consumed fragments, and create the annotated `v<semver>` tag.
