#!/usr/bin/env bash
# Black-box release smoke test for the `fes` binary.
#
# Runs entirely inside an isolated temporary directory with HOME/XDG_*/FES2_CACHE_DIR
# redirected and SEC_*/COURTLISTENER_* unset. Never touches user caches, daemons,
# or network endpoints.
#
# Usage:
#   ./scripts/smoke-release.sh [PATH_TO_FES_BIN]
#   FES_BIN=/path/to/fes ./scripts/smoke-release.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

if [[ $# -ge 1 ]]; then
  FES_BIN="$1"
elif [[ -n "${FES_BIN:-}" ]]; then
  FES_BIN="${FES_BIN}"
elif [[ -x "${REPO_ROOT}/target/release/fes" ]]; then
  FES_BIN="${REPO_ROOT}/target/release/fes"
else
  FES_BIN="${REPO_ROOT}/target/debug/fes"
fi

if [[ ! -x "${FES_BIN}" ]]; then
  echo "ERROR: fes binary not found or not executable: ${FES_BIN}" >&2
  exit 1
fi
FES_BIN="$(cd "$(dirname "${FES_BIN}")" && pwd)/$(basename "${FES_BIN}")"

# Isolate environment: strip sensitive provider keys and redirect HOME/XDG.
for var in $(compgen -e); do
  case "${var}" in
    SEC_*|COURTLISTENER_*) unset "${var}" ;;
  esac
done

TMP_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/fes-smoke-release.XXXXXX")"
cleanup() {
  rm -rf "${TMP_ROOT}"
}
trap cleanup EXIT

export HOME="${TMP_ROOT}/home"
export XDG_CACHE_HOME="${TMP_ROOT}/xdg-cache"
export XDG_CONFIG_HOME="${TMP_ROOT}/xdg-config"
export XDG_DATA_HOME="${TMP_ROOT}/xdg-data"
export XDG_STATE_HOME="${TMP_ROOT}/xdg-state"
export FES2_CACHE_DIR="${TMP_ROOT}/fes2-cache"
export FES2_NO_DAEMON=1
export NO_COLOR=1
export GIT_AUTHOR_NAME="Smoke Test"
export GIT_AUTHOR_EMAIL="smoke@example.invalid"
export GIT_COMMITTER_NAME="Smoke Test"
export GIT_COMMITTER_EMAIL="smoke@example.invalid"

mkdir -p "${HOME}" "${XDG_CACHE_HOME}" "${XDG_CONFIG_HOME}" "${XDG_DATA_HOME}" "${XDG_STATE_HOME}" "${FES2_CACHE_DIR}"

START_NS="$(python3 -c 'import time; print(time.monotonic_ns())')"
PASSED=0

pass() {
  PASSED=$((PASSED + 1))
  echo "PASS [${PASSED}]: $1"
}

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

fes() {
  "${FES_BIN}" --no-daemon "$@"
}

echo "fes version: $(fes --version)"
echo "fes binary:  ${FES_BIN}"

# ---------------------------------------------------------------------------
# 1. W1.1: `fes init kb && fes status` from repo root
# ---------------------------------------------------------------------------
REPO="${TMP_ROOT}/repo"
mkdir -p "${REPO}/src"
printf 'pub fn ping() -> bool { true }\n' > "${REPO}/src/lib.rs"
git -C "${REPO}" init -q -b main

(
  cd "${REPO}"
  fes init kb --template software --format json >/dev/null
  test -f "${REPO}/kb/kb.yaml" || fail "kb/kb.yaml missing after fes init kb"
  STATUS_JSON="$(fes status --format json)"
  python3 -c '
import json, sys
d = json.load(sys.stdin)
assert isinstance(d, dict), f"expected dict, got {type(d)}"
for key in ("library", "source_kind", "kbs"):
    assert key in d, f"missing key in fes status output: {key}: {d}"
source_kind = d["source_kind"]
assert source_kind == "kb_yaml_standalone", f"expected kb_yaml_standalone, got {source_kind}"
assert isinstance(d["kbs"], list) and len(d["kbs"]) >= 1, f"expected non-empty kbs list: {d}"
' <<< "${STATUS_JSON}"
)
git -C "${REPO}" add -A
git -C "${REPO}" commit -q -m "chore: init kb"
pass "W1.1 fes init kb && fes status from repo root"

# ---------------------------------------------------------------------------
# 2. W2.1: `fes schema export --format json`
# ---------------------------------------------------------------------------
SCHEMA_JSON="$(fes schema export --format json)"
python3 -c '
import json, sys
d = json.load(sys.stdin)
for key in ("api_version", "schema_version", "fes_version", "ops", "error_envelope", "sse_events"):
    assert key in d, f"missing key in schema export: {key}"
assert len(d["ops"]) > 0, "schema export ops list is empty"
' <<< "${SCHEMA_JSON}"
pass "W2.1 fes schema export --format json"

# ---------------------------------------------------------------------------
# 3. W1.1: two same-day `fes feedback` calls preserving both files
# ---------------------------------------------------------------------------
FB_DIR="${TMP_ROOT}/feedback"
FB1_JSON="$(fes feedback --dir "${FB_DIR}" --slug smoke-dup --friction "first finding" --worked-well "init ok" --format json)"
FB2_JSON="$(fes feedback --dir "${FB_DIR}" --slug smoke-dup --friction "second finding" --worked-well "status ok" --format json)"

python3 - "${FB_DIR}" "${FB1_JSON}" "${FB2_JSON}" <<'PY'
import glob, json, os, sys

fb_dir = sys.argv[1]
r1 = json.loads(sys.argv[2])
r2 = json.loads(sys.argv[3])
files = sorted(glob.glob(os.path.join(fb_dir, "*.md")))
assert len(files) == 2, f"expected 2 feedback files, got {len(files)}: {files}"
assert files[0] != files[1], f"expected distinct feedback paths: {files}"
contents = "\n---\n".join(open(f, encoding="utf-8").read() for f in files)
assert "first finding" in contents, "first feedback report was overwritten or lost"
assert "second finding" in contents, "second feedback report missing"
PY
pass "W1.1 two same-day fes feedback calls preserve both files"

# ---------------------------------------------------------------------------
# 4. Full create / patch / link / meta verify / challenge / resolve / lint cycle
# ---------------------------------------------------------------------------
(
  cd "${REPO}/kb"

  COMP_JSON="$(fes create -t component --id comp-core --title "Core Engine" \
    -f kind=crate -f repo_path=src/lib.rs --body "Core runtime component." --format json)"
  COMP_HASH="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["content_hash"])' <<< "${COMP_JSON}")"
  test -n "${COMP_HASH}" || fail "create component did not return content_hash"

  ITEM_JSON="$(fes create -t backlog_item --id item-smoke --title "Smoke Claim Item" \
    -f kind=feature -f status=accepted -f priority=high \
    --body $'## Summary\nInitial summary text.\n' --format json)"
  ITEM_HASH="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["content_hash"])' <<< "${ITEM_JSON}")"
  test -n "${ITEM_HASH}" || fail "create backlog_item did not return content_hash"

  # Patch with CAS guard (--expect-hash)
  fes patch item-smoke --expect-hash "${ITEM_HASH}" \
    --replace-section Summary --content "Updated summary text via CAS patch." \
    --format json >/dev/null

  # Link backlog_item -> component
  fes link item-smoke touches comp-core --format json >/dev/null

  # Meta verify (external source, tier 1B)
  fes meta verify item-smoke \
    --source "https://example.invalid/spec/v1" \
    --source-tier 1B \
    --note "Verified against synthetic primary spec" \
    --format json >/dev/null

  # Meta challenge -> contested
  CHAL_JSON="$(fes meta challenge item-smoke \
    --source "https://example.invalid/errata/1" \
    --note "Simulated errata contradiction" \
    --format json)"
  CHAL_ID="$(python3 -c '
import json, sys
d = json.load(sys.stdin)
assert d["epistemic"]["state"] == "contested", f"expected contested state, got: {d}"
chals = [r["record"]["id"] for r in d["records"] if r["record"].get("kind") == "challenge" and not r["record"].get("resolved")]
assert chals, f"no open challenge record in payload: {d}"
print(chals[-1])
' <<< "${CHAL_JSON}")"

  # Meta resolve -> clears contested
  RESOLVE_JSON="$(fes meta resolve item-smoke \
    --challenge "${CHAL_ID}" \
    --note "Errata addressed and resolved" \
    --format json)"
  python3 -c '
import json, sys
d = json.load(sys.stdin)
assert d["epistemic"]["state"] != "contested", f"expected contested cleared, got: {d}"
' <<< "${RESOLVE_JSON}"

  # Lint: zero errors
  LINT_JSON="$(fes lint --severity error --format json)"
  python3 -c '
import json, sys
d = json.load(sys.stdin)
errors = d.get("error_count")
if errors is None:
    findings = d.get("findings", [])
    errors = sum(1 for f in findings if f.get("severity") == "error")
assert errors == 0, f"expected 0 lint errors, got {errors}: {d}"
' <<< "${LINT_JSON}"
)
git -C "${REPO}" add -A
git -C "${REPO}" commit -q -m "chore: add smoke entries"
pass "create/patch/link/meta verify/challenge/resolve/lint cycle"

# ---------------------------------------------------------------------------
# 5. W2.1: two git worktrees attempting `fes queue claim` -> 2nd fails with LEASE_HELD
# ---------------------------------------------------------------------------
WT2="${TMP_ROOT}/repo-wt2"
git -C "${REPO}" worktree add -q -b wt-agent-b "${WT2}" HEAD

CLAIM1_JSON="$(fes -C "${REPO}/kb" queue claim item-smoke --worker agent-a --ttl 300 --format json)"
python3 -c '
import json, sys
d = json.load(sys.stdin)
assert d.get("action") == "claimed" and "lease" in d, d
' <<< "${CLAIM1_JSON}"

CLAIM2_RC=0
CLAIM2_OUT="$(fes -C "${WT2}/kb" queue claim item-smoke --worker agent-b --ttl 300 --format json 2>&1)" || CLAIM2_RC=$?
if [[ "${CLAIM2_RC}" -eq 0 ]]; then
  fail "expected second worktree queue claim to fail with LEASE_HELD, got exit 0: ${CLAIM2_OUT}"
fi
if ! grep -q "LEASE_HELD" <<< "${CLAIM2_OUT}"; then
  fail "expected LEASE_HELD in second worktree claim error, got: ${CLAIM2_OUT}"
fi
git -C "${REPO}" worktree remove -f "${WT2}" >/dev/null
pass "W2.1 cross-worktree queue claim rejects 2nd worker with LEASE_HELD"

# ---------------------------------------------------------------------------
# 6. W2.1: `fes meta merge-driver` clean union merge
# ---------------------------------------------------------------------------
MD_DIR="${TMP_ROOT}/merge-driver"
mkdir -p "${MD_DIR}"
cat > "${MD_DIR}/base.jsonl" <<'EOF'
{"id":"m-0001","kind":"work_log","ts":"2026-12-23T00:00:01Z","author":"a","note":"base"}
EOF
cat > "${MD_DIR}/ours.jsonl" <<'EOF'
{"id":"m-0001","kind":"work_log","ts":"2026-12-23T00:00:01Z","author":"a","note":"base"}
{"id":"m-0002","kind":"work_log","ts":"2026-12-23T00:00:02Z","author":"a","note":"ours"}
EOF
cat > "${MD_DIR}/theirs.jsonl" <<'EOF'
{"id":"m-0001","kind":"work_log","ts":"2026-12-23T00:00:01Z","author":"a","note":"base"}
{"id":"m-0003","kind":"work_log","ts":"2026-12-23T00:00:03Z","author":"b","note":"theirs"}
EOF

fes meta merge-driver "${MD_DIR}/base.jsonl" "${MD_DIR}/ours.jsonl" "${MD_DIR}/theirs.jsonl"
python3 - "${MD_DIR}/ours.jsonl" <<'PY'
import json, sys
lines = [l.strip() for l in open(sys.argv[1], encoding="utf-8") if l.strip()]
records = [json.loads(l) for l in lines]
ids = [r["id"] for r in records]
assert ids == ["m-0001", "m-0002", "m-0003"], f"unexpected merged ids: {ids}"
assert len(records) == 3, f"expected 3 deduplicated records, got {len(records)}"
PY
pass "W2.1 fes meta merge-driver clean union merge"

END_NS="$(python3 -c 'import time; print(time.monotonic_ns())')"
ELAPSED_MS="$(( (END_NS - START_NS) / 1000000 ))"
echo "RESULT smoke-release: passed=${PASSED} failed=0 elapsed_ms=${ELAPSED_MS}"
