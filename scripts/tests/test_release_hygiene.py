"""Automated tests for protected pins, release rehearsal, and heavy_lock scripts."""

from __future__ import annotations

import json
import os
import pathlib
import signal
import stat
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
CHECK_PINS = REPO_ROOT / "scripts" / "check-protected-pins.py"
RELEASE_SCRIPT = REPO_ROOT / "scripts" / "release"
HEAVY_LOCK = REPO_ROOT / "scripts" / "heavy_lock"


def run_cmd(
    cmd: list[str],
    *,
    cwd: pathlib.Path | None = None,
    env: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        cwd=str(cwd or REPO_ROOT),
        env=env,
        text=True,
        capture_output=True,
        check=False,
    )


def init_temp_git_repo(repo_dir: pathlib.Path) -> None:
    run_cmd(["git", "init", "-q", "-b", "main"], cwd=repo_dir)
    run_cmd(["git", "config", "user.email", "test@example.com"], cwd=repo_dir)
    run_cmd(["git", "config", "user.name", "FeS2 Test"], cwd=repo_dir)


def git_commit_all(repo_dir: pathlib.Path, paths: list[str], msg: str) -> None:
    for p in paths:
        run_cmd(["git", "add", "--", p], cwd=repo_dir)
    res = run_cmd(["git", "commit", "-q", "-m", msg], cwd=repo_dir)
    if res.returncode != 0:
        raise AssertionError(f"git commit failed: {res.stderr}")


def wait_for_file(path: pathlib.Path, timeout: float = 5.0) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if path.is_file() and path.stat().st_size > 0:
            return
        time.sleep(0.02)
    raise AssertionError(f"timed out waiting for ready file {path}")


class TestProtectedPins(unittest.TestCase):
    def test_verify_manifest_passes_on_real_repo(self) -> None:
        res = run_cmd([sys.executable, str(CHECK_PINS), "--verify-manifest", "--format", "json"])
        self.assertEqual(res.returncode, 0, msg=res.stderr or res.stdout)
        data = json.loads(res.stdout)
        self.assertTrue(data["ok"])
        counts = data["verify_manifest"]["resolved_counts"]
        self.assertGreaterEqual(counts["guards"], 9)
        self.assertGreaterEqual(counts["goldens"], 15)
        self.assertGreaterEqual(counts["contract_tests"], 5)

    def _make_pins_repo(self, tmp_dir: pathlib.Path) -> pathlib.Path:
        repo = tmp_dir / "repo"
        repo.mkdir()
        init_temp_git_repo(repo)
        (repo / "scripts").mkdir(parents=True)
        (repo / "tests").mkdir(parents=True)

        manifest = {
            "schema_version": 1,
            "policies": {
                "guards": {
                    "description": "Security guard tests",
                    "allowed_edits": "Additive only without override",
                    "requires_override_to_weaken": True,
                },
                "goldens": {
                    "description": "Conformance goldens",
                    "allowed_edits": "Additive only without override",
                    "requires_override_to_weaken": True,
                },
                "contract_tests": {
                    "description": "Contract tests",
                    "allowed_edits": "Additive only without override",
                    "requires_override_to_weaken": True,
                },
                "ratchets": {
                    "description": "Shrink-only allowlists",
                    "allowed_edits": "Shrink or stay equal only",
                    "requires_override_to_weaken": True,
                },
            },
            "guards": ["tests/security_guard.rs"],
            "goldens": ["tests/golden.json"],
            "contract_tests": ["tests/contract_test.rs"],
            "ratchets": [
                {
                    "path": "tests/debt_allowlist.json",
                    "format": "json_array",
                    "reason": "Shrink-only legacy exemptions",
                }
            ],
        }
        (repo / "scripts" / "protected_pins.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
        (repo / "tests" / "security_guard.rs").write_text(
            textwrap.dedent(
                """\
                #[test]
                fn rejects_traversal() {
                    assert!(true);
                }

                #[test]
                fn enforces_socket_perms() {
                    assert!(true);
                }
                """
            ),
            encoding="utf-8",
        )
        (repo / "tests" / "golden.json").write_text('{"version": 1}\n', encoding="utf-8")
        (repo / "tests" / "contract_test.rs").write_text("#[test]\nfn contract_ok() {}\n", encoding="utf-8")
        (repo / "tests" / "debt_allowlist.json").write_text(
            json.dumps(["legacy_a", "legacy_b"], indent=2) + "\n",
            encoding="utf-8",
        )
        git_commit_all(
            repo,
            [
                "scripts/protected_pins.json",
                "tests/security_guard.rs",
                "tests/golden.json",
                "tests/contract_test.rs",
                "tests/debt_allowlist.json",
            ],
            "initial pins",
        )
        return repo

    def test_diff_detects_deleted_guard_and_supports_override(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))
            res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--verify-manifest"]
            )
            self.assertEqual(res.returncode, 0, msg=res.stderr)

            run_cmd(["git", "rm", "-q", "tests/security_guard.rs"], cwd=repo)
            run_cmd(["git", "commit", "-q", "-m", "delete guard"], cwd=repo)

            # Fails without override
            fail_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertNotEqual(fail_res.returncode, 0)
            payload = json.loads(fail_res.stdout)
            self.assertFalse(payload["ok"])
            self.assertTrue(any("deleted" in err for err in payload["diff"]["errors"]))

            # Passes with --allow-pin-change
            ok_cli = run_cmd(
                [
                    sys.executable,
                    str(CHECK_PINS),
                    "--repo-root",
                    str(repo),
                    "--diff",
                    "HEAD~1..HEAD",
                    "--allow-pin-change",
                ]
            )
            self.assertEqual(ok_cli.returncode, 0, msg=ok_cli.stderr)

            # Passes with PR_ALLOW_PIN_CHANGE=1
            env = os.environ.copy()
            env["PR_ALLOW_PIN_CHANGE"] = "1"
            ok_env = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD"],
                env=env,
            )
            self.assertEqual(ok_env.returncode, 0, msg=ok_env.stderr)

    def test_diff_detects_removed_test_and_added_ignore_but_passes_additive_edit(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))
            guard = repo / "tests" / "security_guard.rs"

            # 1. Normal additive strengthening edit -> PASS
            guard.write_text(
                guard.read_text(encoding="utf-8")
                + "\n#[test]\nfn rejects_symlink_escape() {\n    assert!(true);\n}\n",
                encoding="utf-8",
            )
            git_commit_all(repo, ["tests/security_guard.rs"], "add new guard test")
            add_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertEqual(add_res.returncode, 0, msg=add_res.stderr or add_res.stdout)
            add_json = json.loads(add_res.stdout)
            self.assertEqual(len(add_json["diff"]["touched_pins"]), 1)
            self.assertEqual(add_json["diff"]["touched_pins"][0]["kind"], "guards")

            # 2. Adding #[ignore] to an existing test -> FAIL
            guard.write_text(
                guard.read_text(encoding="utf-8").replace(
                    "#[test]\nfn enforces_socket_perms()",
                    "#[test]\n#[ignore = \"flaky\"]\nfn enforces_socket_perms()",
                ),
                encoding="utf-8",
            )
            git_commit_all(repo, ["tests/security_guard.rs"], "ignore guard test")
            ign_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertNotEqual(ign_res.returncode, 0)
            ign_json = json.loads(ign_res.stdout)
            self.assertTrue(any("#[ignore]" in err for err in ign_json["diff"]["errors"]))

            # 3. Removing a #[test] function -> FAIL
            guard.write_text("#[test]\nfn rejects_traversal() {\n    assert!(true);\n}\n", encoding="utf-8")
            git_commit_all(repo, ["tests/security_guard.rs"], "drop guard test")
            rm_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertNotEqual(rm_res.returncode, 0)
            rm_json = json.loads(rm_res.stdout)
            self.assertTrue(any("removed #[test]" in err for err in rm_json["diff"]["errors"]))

    def test_diff_ratchets_shrink_only_monotonicity(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))
            ratchet = repo / "tests" / "debt_allowlist.json"

            # Shrinking allowlist -> PASS
            ratchet.write_text(json.dumps(["legacy_a"], indent=2) + "\n", encoding="utf-8")
            git_commit_all(repo, ["tests/debt_allowlist.json"], "shrink ratchet")
            shrink_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD"]
            )
            self.assertEqual(shrink_res.returncode, 0, msg=shrink_res.stderr or shrink_res.stdout)

            # Swapping/introducing a new item even at equal length -> FAIL
            ratchet.write_text(json.dumps(["legacy_c"], indent=2) + "\n", encoding="utf-8")
            git_commit_all(repo, ["tests/debt_allowlist.json"], "swap ratchet item")
            grow_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertNotEqual(grow_res.returncode, 0)
            grow_json = json.loads(grow_res.stdout)
            self.assertTrue(any("ratchet" in err and "legacy_c" in err for err in grow_json["diff"]["errors"]))

    def test_diff_blocks_removing_pin_from_manifest(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))
            manifest_path = repo / "scripts" / "protected_pins.json"
            data = json.loads(manifest_path.read_text(encoding="utf-8"))
            data["guards"] = []
            manifest_path.write_text(json.dumps(data, indent=2), encoding="utf-8")
            git_commit_all(repo, ["scripts/protected_pins.json"], "remove guard from manifest")

            res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertNotEqual(res.returncode, 0)
            payload = json.loads(res.stdout)
            self.assertTrue(any("removed guards pin" in err for err in payload["diff"]["errors"]))


class TestReleaseScript(unittest.TestCase):
    def test_dry_run_succeeds_against_real_repo(self) -> None:
        res = run_cmd([sys.executable, str(RELEASE_SCRIPT), "--dry-run", "--allow-dirty", "--format", "json"])
        self.assertEqual(res.returncode, 0, msg=res.stderr or res.stdout)
        data = json.loads(res.stdout)
        self.assertTrue(data["ok"])
        self.assertEqual(data["mode"], "dry-run")
        self.assertIn("## [", data["changelog_preview"])
        check_map = {c["name"]: c["status"] for c in data["checks"]}
        self.assertEqual(check_map["semver"], "pass")
        self.assertEqual(check_map["version_alignment"], "pass")
        self.assertEqual(check_map["code_health"], "pass")
        self.assertEqual(check_map["protected_pins"], "pass")

    def test_version_mismatch_detected(self) -> None:
        res = run_cmd(
            [
                sys.executable,
                str(RELEASE_SCRIPT),
                "--dry-run",
                "--allow-dirty",
                "--version",
                "9.9.9",
                "--format",
                "json",
            ]
        )
        self.assertNotEqual(res.returncode, 0)
        data = json.loads(res.stdout)
        self.assertFalse(data["ok"])
        check_map = {c["name"]: c for c in data["checks"]}
        self.assertEqual(check_map["version_alignment"]["status"], "fail")
        self.assertIn("9.9.9", check_map["version_alignment"]["detail"])

    def test_smoke_check_runs_with_isolated_cache_env(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake_fes = pathlib.Path(tmp) / "fake-fes"
            fake_fes.write_text(
                textwrap.dedent(
                    f"""\
                    #!{sys.executable}
                    import json, os, sys

                    assert os.environ.get("FES2_DENY_DEFAULT_CACHE") == "1", "missing FES2_DENY_DEFAULT_CACHE=1"
                    assert os.environ.get("FES2_CACHE_DIR"), "missing FES2_CACHE_DIR"

                    args = sys.argv[1:]
                    if args == ["--version"]:
                        print("fes2 0.1.0 (testsha, api=v2, schema=v2, index=v301)")
                    elif args[:1] == ["version"]:
                        print(json.dumps({{"binary_version": "0.1.0", "api_version": "v2"}}))
                    elif args[:1] == ["init"]:
                        os.makedirs(args[1], exist_ok=True)
                    elif "get" in args:
                        print(json.dumps({{"id": "smoke-1", "title": "Release Smoke"}}))
                    elif "create" in args or "lint" in args:
                        print("ok")
                    else:
                        sys.exit(1)
                    """
                ),
                encoding="utf-8",
            )
            fake_fes.chmod(fake_fes.stat().st_mode | stat.S_IXUSR)

            res = run_cmd(
                [
                    sys.executable,
                    str(RELEASE_SCRIPT),
                    "--dry-run",
                    "--allow-dirty",
                    "--fes-bin",
                    str(fake_fes),
                    "--format",
                    "json",
                ]
            )
            self.assertEqual(res.returncode, 0, msg=res.stderr or res.stdout)
            data = json.loads(res.stdout)
            check_map = {c["name"]: c for c in data["checks"]}
            self.assertEqual(check_map["binary_smoke"]["status"], "pass")

    def test_invalid_changelog_fragment_fails_dry_run(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = pathlib.Path(tmp) / "repo"
            repo.mkdir()
            init_temp_git_repo(repo)
            (repo / "Cargo.toml").write_text('[workspace.package]\nversion = "0.2.0"\n', encoding="utf-8")
            (repo / "changelog.d").mkdir()
            (repo / "changelog.d" / "bad-entry.invalidcat.md").write_text("Oops.\n", encoding="utf-8")
            git_commit_all(repo, ["Cargo.toml", "changelog.d/bad-entry.invalidcat.md"], "init")

            res = run_cmd(
                [sys.executable, str(RELEASE_SCRIPT), "--repo-root", str(repo), "--dry-run", "--format", "json"]
            )
            self.assertNotEqual(res.returncode, 0)
            data = json.loads(res.stdout)
            check_map = {c["name"]: c for c in data["checks"]}
            self.assertEqual(check_map["changelog_fragments"]["status"], "fail")
            self.assertIn("invalid category", check_map["changelog_fragments"]["detail"])


class TestHeavyLock(unittest.TestCase):
    def test_serializes_concurrent_subprocesses(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            lock_path = tmp_path / "heavy.lock"
            log_file = tmp_path / "events.log"
            ready_a = tmp_path / "a.ready"
            release_a = tmp_path / "a.release"

            env = os.environ.copy()
            env["FES2_HEAVY_LOCK_PATH"] = str(lock_path)

            script_a = textwrap.dedent(
                f"""\
                import pathlib, time
                pathlib.Path({str(log_file)!r}).open("a").write("START A\\n")
                pathlib.Path({str(ready_a)!r}).write_text("ready")
                deadline = time.monotonic() + 5.0
                while not pathlib.Path({str(release_a)!r}).exists() and time.monotonic() < deadline:
                    time.sleep(0.02)
                pathlib.Path({str(log_file)!r}).open("a").write("END A\\n")
                """
            )
            script_b = textwrap.dedent(
                f"""\
                import pathlib
                pathlib.Path({str(log_file)!r}).open("a").write("START B\\n")
                pathlib.Path({str(log_file)!r}).open("a").write("END B\\n")
                """
            )

            proc_a = subprocess.Popen(
                [sys.executable, str(HEAVY_LOCK), "--", sys.executable, "-c", script_a],
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            )
            try:
                wait_for_file(ready_a)

                proc_b = subprocess.Popen(
                    [sys.executable, str(HEAVY_LOCK), "--", sys.executable, "-c", script_b],
                    env=env,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                )
                try:
                    # Wait briefly until B prints its waiting notice or stays blocked
                    time.sleep(0.15)
                    self.assertIsNone(proc_b.poll(), "second process must wait while lock is held")
                    release_a.write_text("go", encoding="utf-8")

                    out_a, err_a = proc_a.communicate(timeout=10)
                    out_b, err_b = proc_b.communicate(timeout=10)
                finally:
                    if proc_b.poll() is None:
                        proc_b.kill()
            finally:
                if proc_a.poll() is None:
                    proc_a.kill()

            self.assertEqual(proc_a.returncode, 0, msg=err_a or out_a)
            self.assertEqual(proc_b.returncode, 0, msg=err_b or out_b)
            self.assertIn("[heavy_lock] waiting for", err_b)
            events = log_file.read_text(encoding="utf-8").splitlines()
            self.assertEqual(events, ["START A", "END A", "START B", "END B"])

    def test_non_blocking_and_timeout_when_held(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            lock_path = tmp_path / "heavy.lock"
            ready_file = tmp_path / "holder.ready"
            release_file = tmp_path / "holder.release"

            env = os.environ.copy()
            env["FES2_HEAVY_LOCK_PATH"] = str(lock_path)

            holder_code = textwrap.dedent(
                f"""\
                import pathlib, time
                pathlib.Path({str(ready_file)!r}).write_text("held")
                deadline = time.monotonic() + 10.0
                while not pathlib.Path({str(release_file)!r}).exists() and time.monotonic() < deadline:
                    time.sleep(0.02)
                """
            )
            holder = subprocess.Popen(
                [sys.executable, str(HEAVY_LOCK), "--", sys.executable, "-c", holder_code],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            try:
                wait_for_file(ready_file)

                nb_res = run_cmd(
                    [sys.executable, str(HEAVY_LOCK), "--non-blocking", "--", sys.executable, "-c", "print('no')"],
                    env=env,
                )
                self.assertNotEqual(nb_res.returncode, 0)
                self.assertIn("lock busy", nb_res.stderr)

                to_res = run_cmd(
                    [sys.executable, str(HEAVY_LOCK), "--timeout", "0.15", "--", sys.executable, "-c", "print('no')"],
                    env=env,
                )
                self.assertEqual(to_res.returncode, 124)
                self.assertIn("timed out", to_res.stderr)
            finally:
                release_file.write_text("stop", encoding="utf-8")
                holder.communicate(timeout=5)

    def test_sigkill_auto_releases_kernel_flock(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            lock_path = tmp_path / "heavy.lock"
            ready_file = tmp_path / "kill.ready"

            env = os.environ.copy()
            env["FES2_HEAVY_LOCK_PATH"] = str(lock_path)

            holder_code = textwrap.dedent(
                f"""\
                import os, pathlib, time
                pathlib.Path({str(ready_file)!r}).write_text(str(os.getpid()))
                time.sleep(30)
                """
            )
            holder = subprocess.Popen(
                [sys.executable, str(HEAVY_LOCK), "--", sys.executable, "-c", holder_code],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            child_pid: int | None = None
            try:
                wait_for_file(ready_file)
                child_pid = int(ready_file.read_text(encoding="utf-8").strip())
                os.kill(holder.pid, signal.SIGKILL)
                holder.wait(timeout=5)
                # Kernel must have released the flock immediately upon SIGKILL of heavy_lock
                # even while the reparented child process is still alive (close_fds=True).
                after_res = run_cmd(
                    [sys.executable, str(HEAVY_LOCK), "--non-blocking", "--", sys.executable, "-c", "print('recovered')"],
                    env=env,
                )
                self.assertEqual(after_res.returncode, 0, msg=after_res.stderr)
                self.assertEqual(after_res.stdout.strip(), "recovered")
            finally:
                if holder.poll() is None:
                    holder.kill()
                if child_pid is not None:
                    try:
                        os.kill(child_pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass

    def test_forwards_child_exit_code(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            env = os.environ.copy()
            env["FES2_HEAVY_LOCK_PATH"] = str(pathlib.Path(tmp) / "heavy.lock")
            res = run_cmd(
                [sys.executable, str(HEAVY_LOCK), "--", sys.executable, "-c", "import sys; sys.exit(42)"],
                env=env,
            )
            self.assertEqual(res.returncode, 42)


if __name__ == "__main__":
    unittest.main()
