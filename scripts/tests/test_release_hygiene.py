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
import threading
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


def make_fake_fes(dir_path: pathlib.Path, version: str) -> pathlib.Path:
    fake_fes = dir_path / "fake-fes"
    fake_fes.write_text(
        textwrap.dedent(
            f"""\
            #!{sys.executable}
            import json, os, sys

            assert os.environ.get("FES2_DENY_DEFAULT_CACHE") == "1", "missing FES2_DENY_DEFAULT_CACHE=1"
            assert os.environ.get("FES2_CACHE_DIR"), "missing FES2_CACHE_DIR"
            assert os.environ.get("FES2_NO_DAEMON") == "1", "missing FES2_NO_DAEMON=1"
            assert os.environ.get("FES2_STATE_DIR"), "missing FES2_STATE_DIR"
            assert os.environ.get("XDG_CONFIG_HOME"), "missing XDG_CONFIG_HOME"
            for leaked in ("FES2_CONFIG", "FES2_LIBRARY", "FES2_DAEMON_SOCKET", "FES2_FORMAT"):
                assert leaked not in os.environ, f"unexpected leaked env var: {{leaked}}"

            args = sys.argv[1:]
            if args == ["--version"]:
                print("fes2 {version} (testsha, api=v2, schema=v2, index=v301)")
            elif args[:1] == ["version"]:
                print(json.dumps({{"binary_version": "{version}", "api_version": "v2"}}))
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
    return fake_fes


class TestProtectedPins(unittest.TestCase):
    def test_verify_manifest_passes_on_real_repo(self) -> None:
        res = run_cmd([sys.executable, str(CHECK_PINS), "--verify-manifest", "--format", "json"])
        self.assertEqual(res.returncode, 0, msg=res.stderr or res.stdout)
        data = json.loads(res.stdout)
        self.assertTrue(data["ok"])
        counts = data["verify_manifest"]["resolved_counts"]
        self.assertGreaterEqual(counts["guards"], 13)
        self.assertGreaterEqual(counts["goldens"], 20)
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
                    "key": "items",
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
            json.dumps({"items": ["legacy_a", "legacy_b"], "other": []}, indent=2) + "\n",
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

            fail_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertNotEqual(fail_res.returncode, 0)
            payload = json.loads(fail_res.stdout)
            self.assertFalse(payload["ok"])
            self.assertTrue(any("deleted" in err for err in payload["diff"]["errors"]))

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

            env = os.environ.copy()
            env["PR_ALLOW_PIN_CHANGE"] = "1"
            ok_env = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD"],
                env=env,
            )
            self.assertEqual(ok_env.returncode, 0, msg=ok_env.stderr)

    def test_diff_three_dot_merge_base_syntax(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))
            # Branch feature off initial commit
            run_cmd(["git", "checkout", "-q", "-b", "feature"], cwd=repo)
            (repo / "notes.txt").write_text("feature work\n", encoding="utf-8")
            git_commit_all(repo, ["notes.txt"], "feature change")

            # Advance main with a new guard test (not on feature)
            run_cmd(["git", "checkout", "-q", "main"], cwd=repo)
            guard = repo / "tests" / "security_guard.rs"
            guard.write_text(
                guard.read_text(encoding="utf-8") + "\n#[test]\nfn added_on_main() {}\n",
                encoding="utf-8",
            )
            git_commit_all(repo, ["tests/security_guard.rs"], "main adds guard test")

            # 2-dot main..feature would look like feature removed `added_on_main`!
            two_dot = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "main..feature"]
            )
            self.assertNotEqual(two_dot.returncode, 0)

            # 3-dot main...feature uses merge-base(main, feature) -> PASS with no pins touched!
            three_dot = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "main...feature", "--format", "json"]
            )
            self.assertEqual(three_dot.returncode, 0, msg=three_dot.stderr or three_dot.stdout)
            data = json.loads(three_dot.stdout)
            self.assertTrue(data["ok"])
            self.assertEqual(data["diff"]["touched_pins"], [])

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

    def test_rust_scanner_multiline_attrs_strings_comments_cfg_attr_and_dups(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))
            guard = repo / "tests" / "security_guard.rs"

            base_src = textwrap.dedent(
                """\
                #[test]
                #[cfg(all(
                    unix,
                    not(target_os = "windows")
                ))]
                fn multiline_attr_test() {
                    let _s = "#[ignore] #[test] fn fake() {}";
                    let _r = r#"
                        #[ignore]
                        #[test]
                        fn raw_fake() {}
                    "#;
                    /* nested /* #[ignore] */ #[test] fn commented_out() {} */
                    assert!(true);
                }

                #[test] fn inline_one_line_test() { assert!(true); }

                mod sub_a {
                    #[test]
                    fn duplicate_name() { assert!(true); }
                }

                mod sub_b {
                    #[test]
                    fn duplicate_name() { assert!(true); }
                }
                """
            )
            guard.write_text(base_src, encoding="utf-8")
            git_commit_all(repo, ["tests/security_guard.rs"], "complex rust tests")

            # 1. Adding string literal containing #[ignore] inside test body must PASS
            guard.write_text(
                base_src.replace('assert!(true);', 'let _x = "#[ignore]"; assert!(true);', 1),
                encoding="utf-8",
            )
            git_commit_all(repo, ["tests/security_guard.rs"], "add string containing ignore")
            str_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD"]
            )
            self.assertEqual(str_res.returncode, 0, msg=str_res.stderr or str_res.stdout)

            # 2. Removing single-line `#[test] fn inline_one_line_test()` must FAIL
            guard.write_text(
                guard.read_text(encoding="utf-8").replace(
                    "#[test] fn inline_one_line_test() { assert!(true); }\n", ""
                ),
                encoding="utf-8",
            )
            git_commit_all(repo, ["tests/security_guard.rs"], "remove single line test")
            one_line_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertNotEqual(one_line_res.returncode, 0)
            self.assertTrue(
                any("inline_one_line_test" in err for err in json.loads(one_line_res.stdout)["diff"]["errors"])
            )

            # 3. Adding #[cfg_attr(unix, ignore)] to multiline_attr_test must FAIL
            guard.write_text(
                base_src.replace(
                    "fn multiline_attr_test()",
                    "#[cfg_attr(all(unix, not(windows)), ignore = \"skip\")]\nfn multiline_attr_test()",
                ),
                encoding="utf-8",
            )
            git_commit_all(repo, ["tests/security_guard.rs"], "add cfg_attr ignore")
            cfg_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~2..HEAD", "--format", "json"]
            )
            self.assertNotEqual(cfg_res.returncode, 0)
            self.assertTrue(
                any("#[ignore]" in err and "multiline_attr_test" in err for err in json.loads(cfg_res.stdout)["diff"]["errors"])
            )

            # 4. Removing ONE of the two `duplicate_name` tests in separate mod blocks must FAIL
            guard.write_text(
                base_src.replace(
                    "mod sub_b {\n    #[test]\n    fn duplicate_name() { assert!(true); }\n}\n",
                    "mod sub_b {}\n",
                ),
                encoding="utf-8",
            )
            git_commit_all(repo, ["tests/security_guard.rs"], "remove one duplicate_name test")
            dup_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~3..HEAD", "--format", "json"]
            )
            self.assertNotEqual(dup_res.returncode, 0)
            self.assertTrue(
                any("duplicate_name" in err for err in json.loads(dup_res.stdout)["diff"]["errors"])
            )

    def test_diff_ratchets_shrink_only_and_spec_tampering_blocked(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))
            ratchet = repo / "tests" / "debt_allowlist.json"

            # Shrinking allowlist -> PASS
            ratchet.write_text(json.dumps({"items": ["legacy_a"], "other": []}, indent=2) + "\n", encoding="utf-8")
            git_commit_all(repo, ["tests/debt_allowlist.json"], "shrink ratchet")
            shrink_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD"]
            )
            self.assertEqual(shrink_res.returncode, 0, msg=shrink_res.stderr or shrink_res.stdout)

            # Swapping/introducing a new item even at equal length -> FAIL
            ratchet.write_text(json.dumps({"items": ["legacy_c"], "other": []}, indent=2) + "\n", encoding="utf-8")
            git_commit_all(repo, ["tests/debt_allowlist.json"], "swap ratchet item")
            grow_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertNotEqual(grow_res.returncode, 0)
            grow_json = json.loads(grow_res.stdout)
            self.assertTrue(any("ratchet" in err and "legacy_c" in err for err in grow_json["diff"]["errors"]))

            # Tampering ratchet key ("items" -> "other") in manifest to disguise growth -> FAIL
            manifest_path = repo / "scripts" / "protected_pins.json"
            mdata = json.loads(manifest_path.read_text(encoding="utf-8"))
            mdata["ratchets"][0]["key"] = "other"
            manifest_path.write_text(json.dumps(mdata, indent=2), encoding="utf-8")
            git_commit_all(repo, ["scripts/protected_pins.json"], "tamper ratchet key")
            tamper_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertNotEqual(tamper_res.returncode, 0)
            self.assertTrue(
                any("changed ratchet spec" in err for err in json.loads(tamper_res.stdout)["diff"]["errors"])
            )

    def test_diff_blocks_policy_weakening_and_symlink_type_change(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))

            # 1. Flipping requires_override_to_weaken from true -> false must FAIL
            manifest_path = repo / "scripts" / "protected_pins.json"
            data = json.loads(manifest_path.read_text(encoding="utf-8"))
            data["policies"]["guards"]["requires_override_to_weaken"] = False
            manifest_path.write_text(json.dumps(data, indent=2), encoding="utf-8")
            git_commit_all(repo, ["scripts/protected_pins.json"], "weaken guard policy")

            pol_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertNotEqual(pol_res.returncode, 0)
            self.assertTrue(
                any("requires_override_to_weaken" in err for err in json.loads(pol_res.stdout)["diff"]["errors"])
            )

            # 2. Replacing a protected pin regular file with a symlink (git status T) must FAIL
            guard = repo / "tests" / "security_guard.rs"
            guard.unlink()
            guard.symlink_to("contract_test.rs")
            git_commit_all(repo, ["tests/security_guard.rs"], "replace guard with symlink")

            sym_res = run_cmd(
                [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
            )
            self.assertNotEqual(sym_res.returncode, 0)
            self.assertTrue(
                any("status T" in err for err in json.loads(sym_res.stdout)["diff"]["errors"])
            )

            sym_override = run_cmd(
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
            self.assertEqual(sym_override.returncode, 0, msg=sym_override.stderr)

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

    def _rename_guard(self, repo: pathlib.Path, *, pin_new_path_as: str | None, drop_test: bool = False) -> None:
        guard = repo / "tests" / "security_guard.rs"
        if drop_test:
            # Enough tests that git still sees a rename after one is dropped.
            extra = "".join(f"\n#[test]\nfn extra_guard_{i}() {{\n    assert!(true);\n}}\n" for i in range(8))
            guard.write_text(guard.read_text(encoding="utf-8") + extra, encoding="utf-8")
            git_commit_all(repo, ["tests/security_guard.rs"], "add guard tests")
        run_cmd(["git", "mv", "tests/security_guard.rs", "tests/path_guard.rs"], cwd=repo)
        if drop_test:
            moved = repo / "tests" / "path_guard.rs"
            src = moved.read_text(encoding="utf-8")
            dropped = "\n#[test]\nfn extra_guard_7() {\n    assert!(true);\n}\n"
            assert dropped in src
            moved.write_text(src.replace(dropped, ""), encoding="utf-8")
        manifest_path = repo / "scripts" / "protected_pins.json"
        data = json.loads(manifest_path.read_text(encoding="utf-8"))
        data["guards"] = []
        if pin_new_path_as is not None:
            data[pin_new_path_as].append("tests/path_guard.rs")
        manifest_path.write_text(json.dumps(data, indent=2), encoding="utf-8")
        git_commit_all(repo, ["scripts/protected_pins.json", "tests/path_guard.rs"], "rename guard")

    def _diff_last_commit(self, repo: pathlib.Path) -> tuple[int, dict]:
        res = run_cmd(
            [sys.executable, str(CHECK_PINS), "--repo-root", str(repo), "--diff", "HEAD~1..HEAD", "--format", "json"]
        )
        return res.returncode, json.loads(res.stdout)

    def test_diff_allows_renaming_a_pin_when_the_manifest_follows_it(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))
            self._rename_guard(repo, pin_new_path_as="guards")
            code, payload = self._diff_last_commit(repo)
            self.assertEqual(code, 0, msg=payload["diff"]["errors"])
            touched = payload["diff"]["touched_pins"]
            self.assertEqual([(t["old_path"], t["path"]) for t in touched], [("tests/security_guard.rs", "tests/path_guard.rs")])

    def test_diff_blocks_a_renamed_pin_that_lost_a_test(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))
            self._rename_guard(repo, pin_new_path_as="guards", drop_test=True)
            code, payload = self._diff_last_commit(repo)
            self.assertNotEqual(code, 0)
            self.assertTrue(any("removed #[test] function" in err for err in payload["diff"]["errors"]))

    def test_diff_blocks_a_renamed_pin_the_manifest_dropped(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))
            self._rename_guard(repo, pin_new_path_as=None)
            code, payload = self._diff_last_commit(repo)
            self.assertNotEqual(code, 0)
            self.assertTrue(any("removed guards pin" in err for err in payload["diff"]["errors"]))

    def test_diff_blocks_a_renamed_pin_moved_to_another_kind(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._make_pins_repo(pathlib.Path(tmp))
            self._rename_guard(repo, pin_new_path_as="contract_tests")
            code, payload = self._diff_last_commit(repo)
            self.assertNotEqual(code, 0)
            self.assertTrue(any("removed guards pin" in err for err in payload["diff"]["errors"]))


class TestReleaseScript(unittest.TestCase):
    def test_dry_run_succeeds_against_real_repo(self) -> None:
        res = run_cmd(
            [
                sys.executable,
                str(RELEASE_SCRIPT),
                "--dry-run",
                "--allow-dirty",
                "--skip-ci-check",
                "--format",
                "json",
            ]
        )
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
        self.assertEqual(check_map["ci_status"], "skip")

    def test_version_mismatch_detected(self) -> None:
        res = run_cmd(
            [
                sys.executable,
                str(RELEASE_SCRIPT),
                "--dry-run",
                "--allow-dirty",
                "--skip-ci-check",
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

    def test_smoke_check_runs_with_isolated_env_and_strips_host_vars(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake_fes = make_fake_fes(pathlib.Path(tmp), "0.1.0")
            env = os.environ.copy()
            env["FES2_CONFIG"] = "/nonexistent/host.toml"
            env["FES2_LIBRARY"] = "/nonexistent/lib"
            env["FES2_DAEMON_SOCKET"] = "/nonexistent/daemon.sock"
            env["FES2_FORMAT"] = "yaml"

            res = run_cmd(
                [
                    sys.executable,
                    str(RELEASE_SCRIPT),
                    "--dry-run",
                    "--allow-dirty",
                    "--skip-ci-check",
                    "--fes-bin",
                    str(fake_fes),
                    "--format",
                    "json",
                ],
                env=env,
            )
            self.assertEqual(res.returncode, 0, msg=res.stderr or res.stdout)
            data = json.loads(res.stdout)
            check_map = {c["name"]: c for c in data["checks"]}
            self.assertEqual(check_map["binary_smoke"]["status"], "pass")

    def test_execute_commits_changelog_and_removals_before_tagging(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            repo = tmp_path / "repo"
            repo.mkdir()
            init_temp_git_repo(repo)

            (repo / "Cargo.toml").write_text('[workspace.package]\nversion = "0.2.0"\n', encoding="utf-8")
            (repo / "CHANGELOG.md").write_text(
                "# Changelog\n\nAll notable changes.\n\n## [0.1.0] - 2026-01-01\n\n### Added\n\n- Initial release.\n",
                encoding="utf-8",
            )
            (repo / "changelog.d").mkdir()
            (repo / "changelog.d" / "README.md").write_text("# Fragments\n", encoding="utf-8")
            (repo / "changelog.d" / "new-lock.added.md").write_text("Add heavy_lock helper.\n", encoding="utf-8")
            (repo / "changelog.d" / "fix-cas.fixed.md").write_text("Fix CAS edge case.\n", encoding="utf-8")
            git_commit_all(
                repo,
                [
                    "Cargo.toml",
                    "CHANGELOG.md",
                    "changelog.d/README.md",
                    "changelog.d/new-lock.added.md",
                    "changelog.d/fix-cas.fixed.md",
                ],
                "prepare 0.2.0",
            )

            fake_fes = make_fake_fes(tmp_path, "0.2.0")
            exec_res = run_cmd(
                [
                    sys.executable,
                    str(RELEASE_SCRIPT),
                    "--repo-root",
                    str(repo),
                    "--execute",
                    "--skip-ci-check",
                    "--fes-bin",
                    str(fake_fes),
                    "--format",
                    "json",
                ]
            )
            self.assertEqual(exec_res.returncode, 0, msg=exec_res.stderr or exec_res.stdout)
            data = json.loads(exec_res.stdout)
            self.assertTrue(data["ok"])
            self.assertEqual(data["mode"], "execute")

            # Working tree must be completely clean after --execute
            st = run_cmd(["git", "status", "--porcelain"], cwd=repo)
            self.assertEqual(st.stdout.strip(), "", msg=f"dirty tree after --execute: {st.stdout}")

            # Tag v0.2.0 must point to the commit containing updated CHANGELOG.md (new section above 0.1.0)
            tagged_cl = run_cmd(["git", "show", "v0.2.0:CHANGELOG.md"], cwd=repo)
            self.assertEqual(tagged_cl.returncode, 0, msg=tagged_cl.stderr)
            self.assertIn("## [0.2.0]", tagged_cl.stdout)
            self.assertIn("Add heavy_lock helper.", tagged_cl.stdout)
            self.assertIn("Fix CAS edge case.", tagged_cl.stdout)
            self.assertLess(tagged_cl.stdout.index("## [0.2.0]"), tagged_cl.stdout.index("## [0.1.0]"))

            # Consumed fragments must be absent at tag v0.2.0, while README.md remains
            absent_frag = run_cmd(["git", "show", "v0.2.0:changelog.d/new-lock.added.md"], cwd=repo)
            self.assertNotEqual(absent_frag.returncode, 0)
            kept_readme = run_cmd(["git", "show", "v0.2.0:changelog.d/README.md"], cwd=repo)
            self.assertEqual(kept_readme.returncode, 0)

            # After the release, CI keeps rehearsing 0.2.0 until the version is raised. That must pass,
            # show what waits for the next version, and still reject an invalid fragment.
            dry_run = [
                sys.executable,
                str(RELEASE_SCRIPT),
                "--repo-root",
                str(repo),
                "--dry-run",
                "--allow-dirty",
                "--skip-ci-check",
                "--format",
                "json",
            ]
            (repo / "changelog.d" / "later.fixed.md").write_text("Fix a later bug.\n", encoding="utf-8")
            later_res = run_cmd(dry_run)
            self.assertEqual(later_res.returncode, 0, msg=later_res.stdout)
            later = json.loads(later_res.stdout)
            later_checks = {c["name"]: c for c in later["checks"]}
            self.assertEqual(later_checks["changelog_fragments"]["status"], "warn")
            self.assertIn("already released; 1 fragment(s)", later_checks["changelog_fragments"]["detail"])
            self.assertIn("## [Unreleased]", later["changelog_preview"])
            self.assertIn("Fix a later bug.", later["changelog_preview"])
            (repo / "changelog.d" / "bad.nope.md").write_text("Oops.\n", encoding="utf-8")
            self.assertNotEqual(run_cmd(dry_run).returncode, 0)
            (repo / "changelog.d" / "bad.nope.md").unlink()
            (repo / "changelog.d" / "later.fixed.md").unlink()

            # Releasing 0.2.0 again must reject duplicate ## [0.2.0] in CHANGELOG.md
            dup_res = run_cmd(
                [
                    sys.executable,
                    str(RELEASE_SCRIPT),
                    "--repo-root",
                    str(repo),
                    "--execute",
                    "--no-tag",
                    "--skip-ci-check",
                    "--fes-bin",
                    str(fake_fes),
                    "--format",
                    "json",
                ]
            )
            self.assertNotEqual(dup_res.returncode, 0)
            dup_checks = {c["name"]: c for c in json.loads(dup_res.stdout)["checks"]}
            self.assertEqual(dup_checks["changelog_fragments"]["status"], "fail")
            self.assertIn("already contains", dup_checks["changelog_fragments"]["detail"])

    def test_execute_no_tag_commits_without_creating_tag(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            repo = tmp_path / "repo"
            repo.mkdir()
            init_temp_git_repo(repo)
            (repo / "Cargo.toml").write_text('[workspace.package]\nversion = "0.3.0"\n', encoding="utf-8")
            (repo / "changelog.d").mkdir()
            (repo / "changelog.d" / "item.added.md").write_text("Add item.\n", encoding="utf-8")
            git_commit_all(repo, ["Cargo.toml", "changelog.d/item.added.md"], "init")

            fake_fes = make_fake_fes(tmp_path, "0.3.0")
            res = run_cmd(
                [
                    sys.executable,
                    str(RELEASE_SCRIPT),
                    "--repo-root",
                    str(repo),
                    "--execute",
                    "--no-tag",
                    "--skip-ci-check",
                    "--fes-bin",
                    str(fake_fes),
                ]
            )
            self.assertEqual(res.returncode, 0, msg=res.stderr or res.stdout)
            tag_check = run_cmd(["git", "rev-parse", "--verify", "--quiet", "refs/tags/v0.3.0"], cwd=repo)
            self.assertNotEqual(tag_check.returncode, 0)
            cl_at_head = run_cmd(["git", "show", "HEAD:CHANGELOG.md"], cwd=repo)
            self.assertEqual(cl_at_head.returncode, 0)
            self.assertIn("## [0.3.0]", cl_at_head.stdout)

            # Between the changelog commit and the tag, the rehearsal in CI must keep passing.
            dry_run = [
                sys.executable,
                str(RELEASE_SCRIPT),
                "--repo-root",
                str(repo),
                "--dry-run",
                "--skip-ci-check",
                "--format",
                "json",
            ]
            checks = {c["name"]: c for c in json.loads(run_cmd(dry_run).stdout)["checks"]}
            self.assertEqual(checks["changelog_fragments"]["status"], "pass")
            self.assertIn("ready to tag", checks["changelog_fragments"]["detail"])

            # A fragment added after that would be left out of the release.
            (repo / "changelog.d").mkdir(exist_ok=True)
            (repo / "changelog.d" / "late.fixed.md").write_text("Late fix.\n", encoding="utf-8")
            git_commit_all(repo, ["changelog.d/late.fixed.md"], "late fix")
            checks = {c["name"]: c for c in json.loads(run_cmd(dry_run).stdout)["checks"]}
            self.assertEqual(checks["changelog_fragments"]["status"], "fail")

    def test_each_bullet_of_a_fragment_becomes_its_own_entry(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = pathlib.Path(tmp) / "repo"
            repo.mkdir()
            init_temp_git_repo(repo)
            (repo / "Cargo.toml").write_text('[workspace.package]\nversion = "0.3.0"\n', encoding="utf-8")
            (repo / "changelog.d").mkdir()
            (repo / "changelog.d" / "two.fixed.md").write_text("- One\n  goes on.\n- Two.\n", encoding="utf-8")
            git_commit_all(repo, ["Cargo.toml", "changelog.d/two.fixed.md"], "init")
            fake_fes = make_fake_fes(pathlib.Path(tmp), "0.3.0")
            res = run_cmd(
                [
                    sys.executable,
                    str(RELEASE_SCRIPT),
                    "--repo-root",
                    str(repo),
                    "--execute",
                    "--no-tag",
                    "--skip-ci-check",
                    "--fes-bin",
                    str(fake_fes),
                ]
            )
            self.assertEqual(res.returncode, 0, msg=res.stderr or res.stdout)
            self.assertIn("- One\n  goes on.\n- Two.\n", (repo / "CHANGELOG.md").read_text(encoding="utf-8"))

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
                [
                    sys.executable,
                    str(RELEASE_SCRIPT),
                    "--repo-root",
                    str(repo),
                    "--dry-run",
                    "--skip-ci-check",
                    "--format",
                    "json",
                ]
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
                stderr_b_lines: list[str] = []
                saw_waiting = threading.Event()

                def _drain_stderr_b() -> None:
                    assert proc_b.stderr is not None
                    for line in proc_b.stderr:
                        stderr_b_lines.append(line)
                        if "[heavy_lock] waiting for" in line:
                            saw_waiting.set()

                reader = threading.Thread(target=_drain_stderr_b, daemon=True)
                reader.start()
                try:
                    self.assertTrue(
                        saw_waiting.wait(timeout=5.0),
                        "timed out waiting for proc_b '[heavy_lock] waiting for' stderr line",
                    )
                    self.assertIsNone(proc_b.poll(), "second process must remain blocked while lock is held")
                    release_a.write_text("go", encoding="utf-8")

                    out_a, err_a = proc_a.communicate(timeout=10)
                    out_b = proc_b.stdout.read() if proc_b.stdout else ""
                    proc_b.wait(timeout=10)
                    reader.join(timeout=5.0)
                    if proc_b.stdout:
                        proc_b.stdout.close()
                    if proc_b.stderr:
                        proc_b.stderr.close()
                finally:
                    if proc_b.poll() is None:
                        proc_b.kill()
            finally:
                if proc_a.poll() is None:
                    proc_a.kill()

            err_b = "".join(stderr_b_lines)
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
                holder.wait(timeout=5)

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

    def test_rejects_non_finite_timeout_and_non_executable_returns_126(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            env = os.environ.copy()
            env["FES2_HEAVY_LOCK_PATH"] = str(tmp_path / "heavy.lock")

            for bad_timeout in ("nan", "inf", "-inf", "-1"):
                res = run_cmd(
                    [sys.executable, str(HEAVY_LOCK), "--timeout", bad_timeout, "--", "true"],
                    env=env,
                )
                self.assertEqual(res.returncode, 2, msg=f"timeout={bad_timeout} should fail with 2")

            non_exec = tmp_path / "not_exec.sh"
            non_exec.write_text("#!/bin/sh\necho hi\n", encoding="utf-8")
            non_exec.chmod(0o644)
            perm_res = run_cmd([sys.executable, str(HEAVY_LOCK), "--", str(non_exec)], env=env)
            self.assertEqual(perm_res.returncode, 126, msg=perm_res.stderr)

            dir_res = run_cmd([sys.executable, str(HEAVY_LOCK), "--", str(tmp_path)], env=env)
            self.assertEqual(dir_res.returncode, 126, msg=dir_res.stderr)


if __name__ == "__main__":
    unittest.main()
