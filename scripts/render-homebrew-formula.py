#!/usr/bin/env python3
"""Render Formula/fes2.rb for a tagged release from that release's SHA256SUMS.txt.

Used at release-cut time (after the release workflow has published archives) so the Homebrew
formula installs the prebuilt `fes` / `fes2` binaries instead of compiling Rust:

    scripts/render-homebrew-formula.py --tag v0.1.0 --sums dist/SHA256SUMS.txt > Formula/fes2.rb

The `head` build from source is kept for `brew install --HEAD fes2`. Archive names must match
`.github/workflows/release.yml` (`fes2-<tag>-<target>-<variant>.tar.gz`) and `scripts/install.sh`.
This script only reads files and prints; it never tags, pushes, or edits the repository.
"""

from __future__ import annotations

import argparse
import pathlib
import re
import sys

REPO = "markramm/fes2"
# No Intel Macs: they have no prebuilt archive, so there `brew` offers only the `--HEAD` build.
TARGETS = {
    ("macos", "arm"): "aarch64-apple-darwin",
    ("linux", "arm"): "aarch64-unknown-linux-gnu",
    ("linux", "intel"): "x86_64-unknown-linux-gnu",
}
TAG_RE = re.compile(r"^v[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$")
SUM_LINE_RE = re.compile(r"^([0-9a-f]{64})\s+\*?(\S+)$")


def parse_sums(text: str) -> dict[str, str]:
    sums: dict[str, str] = {}
    for line in text.splitlines():
        m = SUM_LINE_RE.match(line.strip())
        if m:
            sums[m.group(2)] = m.group(1)
    return sums


def archive_name(tag: str, target: str, variant: str) -> str:
    return f"fes2-{tag}-{target}-{variant}.tar.gz"


def render(tag: str, variant: str, sums: dict[str, str]) -> str:
    if not TAG_RE.match(tag):
        raise ValueError(f"invalid release tag '{tag}' (expected vMAJOR.MINOR.PATCH)")
    blocks: dict[str, list[str]] = {"macos": [], "linux": []}
    for (os_name, arch), target in TARGETS.items():
        name = archive_name(tag, target, variant)
        if name not in sums:
            raise ValueError(f"SHA256SUMS.txt has no entry for '{name}'")
        blocks[os_name].append(
            f'    on_{arch} do\n'
            f'      url "https://github.com/{REPO}/releases/download/{tag}/{name}"\n'
            f'      sha256 "{sums[name]}"\n'
            f"    end"
        )
    stanzas = "\n".join(
        f"  on_{os_name} do\n" + "\n".join(parts) + "\n  end\n" for os_name, parts in blocks.items()
    )
    return f'''class Fes2 < Formula
  desc "Git-native typed Markdown memory and multi-agent coordination engine"
  homepage "https://github.com/{REPO}"
  version "{tag.removeprefix("v")}"
  license any_of: ["MIT", "Apache-2.0"]
  head "https://github.com/{REPO}.git", branch: "main"

{stanzas}
  head do
    depends_on "rust" => :build
  end

  def install
    if build.head?
      args = std_cargo_args(path: "crates/fes2-surfaces")
      args << "--no-default-features" if OS.mac? && Hardware::CPU.intel?
      system "cargo", "install", *args
    else
      bin.install "fes"
      bin.install_symlink "fes" => "fes2"
    end
  end

  test do
    assert_match "fes ", shell_output("#{{bin}}/fes --version")
    assert_match "fes2 ", shell_output("#{{bin}}/fes2 --version")
  end
end
'''


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--tag", required=True, help="release tag, e.g. v0.1.0")
    parser.add_argument("--sums", required=True, type=pathlib.Path, help="path to SHA256SUMS.txt")
    parser.add_argument("--variant", default="semantic", choices=("semantic", "lexical"))
    args = parser.parse_args()
    try:
        sums = parse_sums(args.sums.read_text(encoding="utf-8"))
        sys.stdout.write(render(args.tag, args.variant, sums))
    except (OSError, ValueError) as err:
        print(f"error: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
