# Org-Transfer Checklist (`markramm/fes2` → `pyrite-wiki/fes2`)

Single-switch checklist for updating repository metadata, package manifests, release URLs, and docs once GitHub transfers `markramm/fes2` to `pyrite-wiki/fes2`.

## Pre-Transfer Audit

List every remaining reference:

```bash
git grep -n "markramm/fes2"
```

## Files to Update at Transfer Time

### Package & Release Manifests
- `Cargo.toml` — `workspace.package.repository`
- `package.json` — `repository` / `homepage` URLs
- `Formula/fes2.rb` — `homepage`, `head`, and release archive `url` values (regenerate with `scripts/render-homebrew-formula.py` after updating the renderer)

### Installer, Scripts & Tests
- `scripts/install.sh` — default GitHub release download repo
- `scripts/render-homebrew-formula.py` — Homebrew formula repo constant
- `scripts/tests/test_install_sh.py` — expected URLs in unit tests

### Agent Skill
- `skills/fes2/SKILL.md` and `crates/fes2-surfaces/src/setup_skill_templates.rs` — install link; the two must stay the same text

### GitHub Templates & Community Files
- `.github/ISSUE_TEMPLATE/bug_report.yml`
- `.github/ISSUE_TEMPLATE/config.yml`
- `.github/ISSUE_TEMPLATE/feature_request.yml`
- `.github/ISSUE_TEMPLATE/hallway_friction.yml`
- `CODE_OF_CONDUCT.md`
- `SECURITY.md`

### Public Docs
- `README.md` — install commands (`curl`, `cargo binstall`, `brew tap`, `cargo install`), badges, and links
- `docs/README.md`
- `docs/agent-integrations.md`
- `docs/api-versioning.md`
- `docs/fes-lint-action.md` — `uses:` example pointing at `pyrite-wiki/fes2/.github/actions/fes-lint@<tag>`

### Leave As Historical (Optional Review)
- `changelog.d/*.md`
- `kb/backlog/*.md`

## Single-Switch Update Command (Run on a Transfer Branch)

```bash
git grep -l "markramm/fes2" \
  -- ':!changelog.d/' ':!kb/backlog/' ':!docs/org-transfer-checklist.md' \
  | xargs perl -pi -e 's{markramm/fes2}{pyrite-wiki/fes2}g'
```

Inspect the diff before committing:

```bash
git diff --stat
git grep -n "markramm/fes2" -- ':!changelog.d/' ':!kb/backlog/' ':!docs/org-transfer-checklist.md'
```

## Post-Transfer Verification

1. Run script & packaging consistency tests: `python3 -m unittest discover -s scripts/tests -v`.
2. Cut the next release tag (or re-run `scripts/render-homebrew-formula.py --tag <tag> --sums SHA256SUMS.txt > Formula/fes2.rb`).
3. Verify GitHub redirects from `https://github.com/markramm/fes2` to `https://github.com/pyrite-wiki/fes2` for existing `v0.1.0` installers.
4. Smoke-test `scripts/install.sh`, `cargo binstall --git https://github.com/pyrite-wiki/fes2 fes2-surfaces`, and `brew tap pyrite-wiki/fes2 https://github.com/pyrite-wiki/fes2`.
5. Update any external repos referencing `markramm/fes2/.github/actions/fes-lint`.
