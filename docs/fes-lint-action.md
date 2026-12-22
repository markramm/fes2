# `fes lint` GitHub Action

A composite action (`.github/actions/fes-lint/action.yml`) that installs `fes` and runs `fes -C <kb-path> lint` on a pull request. It needs no `kb.yaml`: a plain folder of Markdown files is linted as a schema-less KB.

```yaml
on: pull_request
jobs:
  fes-lint:
    runs-on: ubuntu-latest        # Linux and macOS runners are supported
    steps:
      - uses: actions/checkout@v4
      - uses: markramm/fes2/.github/actions/fes-lint@v0.1.0
        with:
          kb-path: kb
          fail-on: warning        # stale verified claims are warnings
```

## What you see

- Inline annotations on the offending file, titled `fes lint: <rule>`: `broken_link`, `schema_validation`, `stale_verification`, `compromised_premise`, and every other `fes lint` rule.
- A job summary table (severity, rule, location, message).
- A failed check when the run has errors (`fail-on: error`, the default), or warnings too (`fail-on: warning`). `fail-on: never` reports without failing.

## Inputs

| Input | Default | Meaning |
| :--- | :--- | :--- |
| `kb-path` | `.` | Directory passed to `fes -C`. |
| `fail-on` | `error` | `error`, `warning`, or `never`. |
| `version` | `v0.1.0` | Release tag to install. |
| `variant` | `lexical` | `lexical` (small, CI default) or `semantic`. |
| `install-method` | `release` | `release` downloads the prebuilt archive and verifies its SHA-256 (`scripts/install.sh`); `source` runs `cargo install --locked` on the action's own checkout. |

## Outputs

`error-count`, `warning-count`, and `report` (path to the raw `fes lint --format json` report).

## Packaging notes (`v0.1.0`)

Release archives are named `fes2-<tag>-<target>-<variant>.tar.gz` by `.github/workflows/release.yml` and consumed by `scripts/install.sh` and this action. In them, `fes2` is a link to `fes`. `cargo binstall` skips links, so it has its own `-semantic-binstall.tar.xz` with two real files (`[package.metadata.binstall]` in `crates/fes2-surfaces/Cargo.toml`). `scripts/tests/test_packaging_consistency.py` keeps those in sync. There is no Intel Mac archive; use `install-method: source` there. At release cut, `scripts/render-homebrew-formula.py --tag v0.1.0 --sums SHA256SUMS.txt > Formula/fes2.rb` rewrites the Homebrew formula to install the prebuilt binaries; `brew install --HEAD fes2` keeps building from source.
