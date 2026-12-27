"""Unit tests for scripts/install.sh CLI flags and release archive URL resolution."""

from __future__ import annotations

import hashlib
import io
import os
import pathlib
import platform
import subprocess
import tarfile
import tempfile
import unittest
from unittest import mock

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
INSTALL_SH = REPO_ROOT / "scripts" / "install.sh"


class TestInstallScript(unittest.TestCase):
    def test_print_url_matches_release_archive_naming(self) -> None:
        system = platform.system()
        if system not in ("Darwin", "Linux"):
            self.skipTest(f"unsupported test OS: {system}")

        res = subprocess.run(
            ["sh", str(INSTALL_SH), "--version", "v0.1.0", "--print-url"],
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(res.returncode, 0, msg=res.stderr)
        url = res.stdout.strip()
        self.assertTrue(
            url.startswith("https://github.com/markramm/fes2/releases/download/v0.1.0/fes2-v0.1.0-"),
            msg=url,
        )
        self.assertTrue(url.endswith("-semantic.tar.gz"), msg=url)

        lex = subprocess.run(
            ["sh", str(INSTALL_SH), "--version", "v0.1.0", "--variant", "lexical", "--print-url"],
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(lex.returncode, 0, msg=lex.stderr)
        self.assertTrue(lex.stdout.strip().endswith("-lexical.tar.gz"), msg=lex.stdout)

    def test_piped_sh_invocation_and_unset_home_handling(self) -> None:
        system = platform.system()
        if system not in ("Darwin", "Linux"):
            self.skipTest(f"unsupported test OS: {system}")

        env = os.environ.copy()
        env.pop("HOME", None)

        # Piped `sh -s -- --variant lexical --prefix /tmp/fes2-test --print-url` works with unset HOME
        piped = subprocess.run(
            ["sh", "-s", "--", "--variant", "lexical", "--prefix", "/tmp/fes2-test", "--print-url"],
            input=INSTALL_SH.read_text(encoding="utf-8"),
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(piped.returncode, 0, msg=piped.stderr)
        self.assertTrue(piped.stdout.strip().endswith("-lexical.tar.gz"), msg=piped.stdout)

        # Live install with unset HOME and no --prefix fails cleanly (exit 2) rather than `set -u` crash
        no_home = subprocess.run(
            ["sh", str(INSTALL_SH), "--version", "v0.1.0"],
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(no_home.returncode, 2, msg=no_home.stderr)
        self.assertIn("HOME is unset", no_home.stderr)

    def run_with_fakes(self, tmp: pathlib.Path, system: str, machine: str, fes: str, *args: str):
        """Run the installer with fake `uname` and `curl`; the archive's `fes` runs the script `fes`."""
        fakes = tmp / "fakes"
        fakes.mkdir(exist_ok=True)
        served = tmp / "served"
        served.mkdir(exist_ok=True)
        (fakes / "uname").write_text(
            f'#!/bin/sh\n[ "$1" = "-s" ] && echo {system} || echo {machine}\n', encoding="utf-8"
        )
        # curl -fsSL -o <file> <url>
        (fakes / "curl").write_text(f'#!/bin/sh\ncp "{served}/${{4##*/}}" "$3"\n', encoding="utf-8")
        for fake in fakes.iterdir():
            fake.chmod(0o755)
        sums = ""
        for variant in ("semantic", "lexical"):
            stem = f"fes2-v0.1.0-x86_64-unknown-linux-gnu-{variant}"
            archive = served / f"{stem}.tar.gz"
            with tarfile.open(archive, "w:gz") as tar:
                data = f"#!/bin/sh\n{fes}\n".encode()
                info = tarfile.TarInfo(f"{stem}/fes")
                info.size, info.mode = len(data), 0o755
                tar.addfile(info, io.BytesIO(data))
                link = tarfile.TarInfo(f"{stem}/fes2")
                link.type, link.linkname = tarfile.SYMTYPE, "fes"
                tar.addfile(link)
            sums += f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n"
        (served / "SHA256SUMS.txt").write_text(sums, encoding="utf-8")
        env = {**os.environ, "PATH": f"{fakes}{os.pathsep}{os.environ['PATH']}"}
        return subprocess.run(
            ["sh", str(INSTALL_SH), "--version", "v0.1.0", "--prefix", str(tmp / "prefix"), *args],
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )

    def test_intel_mac_is_told_to_build_from_source(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            for args in ([], ["--variant", "lexical"]):
                res = self.run_with_fakes(pathlib.Path(tmp), "Darwin", "x86_64", "true", *args)
                self.assertEqual(res.returncode, 1, msg=res.stdout)
                self.assertIn("cargo install --locked --no-default-features", res.stderr)
                self.assertNotIn("Downloading", res.stdout)

            arm = self.run_with_fakes(pathlib.Path(tmp), "Darwin", "arm64", "true", "--print-url")
            self.assertTrue(arm.stdout.strip().endswith("-aarch64-apple-darwin-semantic.tar.gz"), msg=arm.stdout)

    def test_fes2_is_installed_as_a_link_and_replaces_an_old_copy(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            bin_dir = pathlib.Path(tmp) / "prefix" / "bin"
            bin_dir.mkdir(parents=True)
            (bin_dir / "fes2").write_text("an old, separate copy", encoding="utf-8")
            for _again in range(2):
                res = self.run_with_fakes(pathlib.Path(tmp), "Linux", "x86_64", "echo new")
                self.assertEqual(res.returncode, 0, msg=res.stderr)
                self.assertFalse((bin_dir / "fes").is_symlink())
                self.assertEqual(os.readlink(bin_dir / "fes2"), "fes")
                self.assertEqual(subprocess.check_output([bin_dir / "fes2"], text=True), "new\n")

    def test_old_glibc_stops_before_replacing_an_install(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            ok = self.run_with_fakes(tmp_path, "Linux", "x86_64", "echo fes2 0.1.0")
            self.assertEqual(ok.returncode, 0, msg=ok.stderr)
            installed = (tmp_path / "prefix" / "bin" / "fes").read_text(encoding="utf-8")

            too_old = "echo \"fes: version \\`GLIBC_2.39' not found\" >&2; exit 1"
            res = self.run_with_fakes(tmp_path, "Linux", "x86_64", too_old)
            self.assertEqual(res.returncode, 1, msg=res.stdout)
            self.assertIn("--variant lexical", res.stderr)
            self.assertEqual((tmp_path / "prefix" / "bin" / "fes").read_text(encoding="utf-8"), installed)

    def test_rejects_invalid_variant_and_version(self) -> None:
        res = subprocess.run(
            ["sh", str(INSTALL_SH), "--variant", "bogus", "--print-url"],
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(res.returncode, 2)
        self.assertIn("--variant", res.stderr)

        for bad_ver in ("../evil", "v0.1.0/bad", "v0.1.0 bad", "-bad"):
            ver_res = subprocess.run(
                ["sh", str(INSTALL_SH), "--version", bad_ver, "--print-url"],
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(ver_res.returncode, 2, msg=f"bad_ver={bad_ver}: {ver_res.stderr}")
            self.assertIn("invalid --version", ver_res.stderr)

    def test_path_step_prints_a_line_that_works_when_pasted(self) -> None:
        for shell, rc_file in (("/bin/zsh", "~/.zshrc"), ("/usr/bin/bash", "~/.bashrc")):
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as tmp:
                tmp_path = pathlib.Path(tmp)
                with mock.patch.dict(os.environ, {"SHELL": shell}):
                    res = self.run_with_fakes(tmp_path, "Linux", "x86_64", "echo it runs")
                self.assertEqual(res.returncode, 0, msg=res.stderr)
                pasted = [line for line in res.stdout.splitlines() if line.endswith(f">> {rc_file}")]
                self.assertEqual(len(pasted), 1, msg=res.stdout)

                home = tmp_path / "home"
                home.mkdir()
                env = {**os.environ, "HOME": str(home)}
                subprocess.run(["sh", "-c", pasted[0]], env=env, check=True)
                out = subprocess.check_output(["sh", "-c", f". {rc_file}; fes"], env=env, text=True)
                self.assertEqual(out, "it runs\n")

    def test_path_step_for_another_shell_and_when_already_on_path(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            with mock.patch.dict(os.environ, {"SHELL": "/usr/bin/fish"}):
                other = self.run_with_fakes(tmp_path, "Linux", "x86_64", "true")
            self.assertIn("startup file", other.stdout)
            self.assertNotIn(">>", other.stdout)

            on_path = f"{tmp_path / 'prefix' / 'bin'}{os.pathsep}{os.environ['PATH']}"
            with mock.patch.dict(os.environ, {"PATH": on_path, "SHELL": "/bin/zsh"}):
                ready = self.run_with_fakes(tmp_path, "Linux", "x86_64", "true")
            self.assertEqual(ready.returncode, 0, msg=ready.stderr)
            self.assertNotIn("One more step", ready.stdout)
