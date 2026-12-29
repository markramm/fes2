#!/usr/bin/env python3
"""Runs the case files against any program that accepts the `fes` command line.

    python3 run_cases.py --bin path/to/fes [--cases DIR]... [--only TEXT] [--commands get,patch]
                         [--jobs N] [--json]

Exit code: 0 when every case passed, 1 when one failed, 2 when the runner could not start.
Standard library only. The case format is in SPEC.md, "Reading a case".

Beyond what a case states, the runner checks after every step that:
  - every file outside `.kb/` holds exactly the bytes the case says it should, and no file has
    appeared or gone that the case does not mention;
  - every record file under `.kb/meta/` still begins with the bytes it had, and gained only the
    records the case lists;
  - a step that fails (exit code not 0) prints nothing on stdout and one JSON error on stderr.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
TIMEOUT_SECONDS = 30
CASE_KEYS = {"name", "rule", "basis", "why", "kb", "files", "records", "steps"}
STEP_KEYS = {
    "run", "stdin", "write", "chmod", "wait_seconds", "parallel", "exits",
    "exit", "out", "err", "files", "records", "any_bytes", "any_records", "save", "mode",
}


class Mismatch(Exception):
    """The program did something the case does not allow."""


class BadCase(Exception):
    """The case file itself is wrong."""


def text_of(value):
    """A file as the case writes it: a string verbatim, or a list of lines each ended by LF."""
    if isinstance(value, str):
        return value.encode("utf-8")
    if isinstance(value, list) and all(isinstance(line, str) for line in value):
        return "".join(line + "\n" for line in value).encode("utf-8")
    raise BadCase(f"a file must be a string or a list of lines, not {value!r}")


def fill(value, saved):
    """Replaces `${name}` with the value an earlier step saved."""
    if isinstance(value, str):
        def one(match):
            if match.group(1) not in saved:
                raise BadCase(f"nothing saved under {match.group(0)}")
            return saved[match.group(1)]
        return re.sub(r"\$\{(\w+)\}", one, value)
    if isinstance(value, list):
        return [fill(item, saved) for item in value]
    if isinstance(value, dict):
        return {key: fill(item, saved) for key, item in value.items()}
    return value


def same_scalar(want, got):
    if isinstance(want, bool) or isinstance(got, bool):
        return want is got
    return want == got


def check(want, got, where):
    """Checks `got` against `want`: objects may hold more keys, lists must match in length."""
    if isinstance(want, dict) and len(want) == 1 and next(iter(want)).startswith("$"):
        check_matcher(*next(iter(want.items())), got, where)
    elif isinstance(want, dict):
        if not isinstance(got, dict):
            raise Mismatch(f"{where}: expected an object, got {got!r}")
        for key, item in want.items():
            if item == {"$absent": True}:
                if key in got:
                    raise Mismatch(f"{where}.{key}: expected no such key, got {got[key]!r}")
            elif key not in got:
                raise Mismatch(f"{where}.{key}: missing")
            else:
                check(item, got[key], f"{where}.{key}")
    elif isinstance(want, list):
        if not isinstance(got, list) or len(got) != len(want):
            raise Mismatch(f"{where}: expected {len(want)} items, got {got!r}")
        for index, (item, actual) in enumerate(zip(want, got)):
            check(item, actual, f"{where}[{index}]")
    elif not same_scalar(want, got):
        raise Mismatch(f"{where}: expected {want!r}, got {got!r}")


def check_matcher(name, arg, got, where):
    if name == "$re":
        ok = isinstance(got, str) and re.search(arg, got) is not None
    elif name == "$exact":
        ok = json.dumps(got, sort_keys=True) == json.dumps(arg, sort_keys=True)
    elif name == "$set":
        ok = isinstance(got, list) and sorted(map(json.dumps, got)) == sorted(map(json.dumps, arg))
    elif name == "$ids":
        ok = isinstance(got, list) and sorted(str(item.get("id")) for item in got) == sorted(arg)
    elif name == "$contains":
        ok = isinstance(got, list) and all(item in got for item in arg)
    else:
        raise BadCase(f"{where}: unknown matcher {name}")
    if not ok:
        raise Mismatch(f"{where}: expected {name} {arg!r}, got {got!r}")


def parse_json(raw, where):
    try:
        return json.loads(raw)
    except ValueError as err:
        raise Mismatch(f"{where} is not one JSON document ({err}): {raw[:200]!r}") from err


class Run:
    """One case in its own folder, with its own cache and its own home."""

    def __init__(self, case, binary, scratch):
        self.binary = binary
        self.root = scratch / "kb"
        self.root.mkdir()
        self.saved = {}
        self.expected = {}
        self.records = {}
        cache = scratch / "cache"
        home = scratch / "home"
        cache.mkdir()
        home.mkdir()
        config = scratch / "config.toml"
        config.write_text("", encoding="utf-8")
        self.env = {
            "PATH": os.environ.get("PATH", ""),
            "HOME": str(home),
            "XDG_CONFIG_HOME": str(home / "config"),
            "FES2_CONFIG": str(config),
            "FES2_CACHE_DIR": str(cache),
            "FES2_NO_DAEMON": "1",
            "FES2_ACTOR": "tester",
        }
        files = {"kb.yaml": (HERE / "kb" / f"{case.get('kb', 'basic')}.yaml").read_text("utf-8")}
        files.update(case.get("files", {}))
        self.write(files)
        for name, lines in case.get("records", {}).items():
            path = self.root / ".kb" / "meta" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(text_of(lines))
            self.records[name] = path.read_bytes()

    def write(self, files):
        for rel, value in files.items():
            path = self.root / rel
            if value is None:
                path.unlink()
                del self.expected[rel]
                continue
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(text_of(value))
            self.expected[rel] = path.read_bytes()

    def start(self, argv, stdin=None):
        return subprocess.run(
            [self.binary, "-C", str(self.root), "--json", *argv],
            input=(stdin or "").encode("utf-8"),
            capture_output=True,
            env=self.env,
            timeout=TIMEOUT_SECONDS,
            check=False,
        )

    def step(self, step):
        unknown = set(step) - STEP_KEYS
        if unknown:
            raise BadCase(f"unknown step keys {sorted(unknown)}")
        if "write" in step:
            self.write(step["write"])
            return
        if "wait_seconds" in step:
            time.sleep(step["wait_seconds"])
            return
        if "chmod" in step:
            for rel, mode in step["chmod"].items():
                (self.root / rel).chmod(int(mode, 8))
            return
        if "parallel" in step:
            self.parallel(step)
        else:
            self.single(step)
        for rel in step.get("any_bytes", []):
            self.expected[rel] = (self.root / rel).read_bytes()
        for rel, value in fill(step.get("files", {}), self.saved).items():
            if value is None:
                self.expected.pop(rel)
            else:
                self.expected[rel] = text_of(value)
        self.check_files()
        for name in step.get("any_records", []):
            path = self.root / ".kb" / "meta" / name
            self.records[name] = path.read_bytes() if path.is_file() else b""
        self.check_records(fill(step.get("records", {}), self.saved))
        for rel, mode in step.get("mode", {}).items():
            got = oct((self.root / rel).stat().st_mode & 0o777)[2:]
            if got != mode:
                raise Mismatch(f"mode of {rel}: expected {mode}, got {got}")

    def single(self, step):
        done = self.start(fill(step["run"], self.saved), step.get("stdin"))
        out = done.stdout.decode("utf-8", "replace")
        err = done.stderr.decode("utf-8", "replace")
        want = step.get("exit", 0)
        if done.returncode != want:
            raise Mismatch(f"exit code: expected {want}, got {done.returncode}\n{out}{err}".rstrip())
        if want == 0:
            reply = parse_json(out, "stdout")
            check(fill(step.get("out", {}), self.saved), reply, "out")
            for name, key in step.get("save", {}).items():
                value = reply.get(key)
                if not isinstance(value, str):
                    raise Mismatch(f"out.{key}: expected a string to save, got {value!r}")
                self.saved[name] = value
            return
        if out.strip():
            raise Mismatch(f"a failed command printed on stdout: {out[:200]!r}")
        error = parse_json(err, "stderr").get("error")
        check({"code": {"$re": "^[A-Z_]+$"}, "message": {"$re": "."}}, error, "err")
        if not isinstance(error.get("retryable"), bool):
            raise Mismatch("err.retryable: expected true or false")
        check(fill(step.get("err", {}), self.saved), error, "err")

    def parallel(self, step):
        with ThreadPoolExecutor(len(step["parallel"])) as pool:
            done = list(pool.map(self.start, fill(step["parallel"], self.saved)))
        counts = {}
        for one in done:
            counts[str(one.returncode)] = counts.get(str(one.returncode), 0) + 1
        want = step["exits"]
        if isinstance(want, list):
            if not set(counts) <= set(want):
                raise Mismatch(f"exit codes: expected only {want}, got {counts}")
        elif counts != want:
            raise Mismatch(f"exit codes: expected {step['exits']}, got {counts}")

    def check_files(self):
        found = {}
        for path in self.root.rglob("*"):
            rel = path.relative_to(self.root).as_posix()
            if path.is_file() and not rel.startswith(".kb/"):
                found[rel] = path.read_bytes()
        for rel in sorted(set(found) | set(self.expected)):
            if rel not in self.expected:
                raise Mismatch(f"{rel}: a file the case does not expect: {found[rel][:200]!r}")
            if rel not in found:
                raise Mismatch(f"{rel}: gone")
            if found[rel] != self.expected[rel]:
                raise Mismatch(
                    f"{rel}: wrong bytes\n  expected {self.expected[rel]!r}\n  got      {found[rel]!r}"
                )

    def check_records(self, added):
        folder = self.root / ".kb" / "meta"
        names = {path.name for path in folder.glob("*.jsonl")} if folder.is_dir() else set()
        for name in sorted(names | set(self.records) | set(added)):
            before = self.records.get(name, b"")
            path = folder / name
            now = path.read_bytes() if path.is_file() else b""
            if not now.startswith(before):
                raise Mismatch(f"record file {name}: earlier records changed")
            lines = now[len(before):].decode("utf-8").splitlines()
            got = [parse_json(line, f"record in {name}") for line in lines]
            check(added.get(name, []), got, f"new records in {name}")
            self.records[name] = now


def commands_in(path):
    """The commands a case uses, so that a program that has only some of them can be tested."""
    steps = json.loads(path.read_text(encoding="utf-8")).get("steps", [])
    lines = [line for step in steps for line in step.get("parallel", [step.get("run")]) if line]
    return {line[0] for line in lines}


def run_case(path, binary):
    try:
        case = json.loads(path.read_text(encoding="utf-8"))
        unknown = set(case) - CASE_KEYS
        if unknown or not case.get("steps") or not case.get("rule"):
            raise BadCase(f"unknown keys {sorted(unknown)}, or no steps, or no rule")
        with tempfile.TemporaryDirectory(prefix="fes-case-") as scratch:
            run = Run(case, binary, Path(scratch))
            for number, step in enumerate(case["steps"], 1):
                try:
                    run.step(step)
                except Mismatch as err:
                    raise Mismatch(f"step {number} {step.get('run', '')}: {err}") from err
    except Mismatch as err:
        return "failed", str(err)
    except subprocess.TimeoutExpired:
        return "failed", f"no answer within {TIMEOUT_SECONDS} seconds"
    except (BadCase, KeyError, OSError, ValueError) as err:
        return "bad case", f"{type(err).__name__}: {err}"
    return "passed", ""


def main():
    parser = argparse.ArgumentParser(description="Run the case files against a fes-compatible program.")
    parser.add_argument("--bin", required=True, help="the program to test")
    parser.add_argument("--cases", action="append", help="folder of cases (default: cases/ here)")
    parser.add_argument("--only", default="", help="run only cases whose path contains this text")
    parser.add_argument("--commands", help="run only cases that use no command but these, as get,patch")
    parser.add_argument("--jobs", type=int, default=min(4, os.cpu_count() or 1))
    parser.add_argument("--json", action="store_true", help="print the results as one JSON document")
    args = parser.parse_args()

    binary = Path(args.bin).resolve()
    if not os.access(binary, os.X_OK):
        parser.error(f"{args.bin} is not an executable file")
    paths = []
    for folder in args.cases or [HERE / "cases"]:
        paths += [(Path(folder), path) for path in sorted(Path(folder).rglob("*.json"))]
    named = [(path.relative_to(folder).as_posix()[:-5], path) for folder, path in paths]
    named = [(name, path) for name, path in named if args.only in name]
    if args.commands:
        allowed = set(args.commands.split(","))
        named = [(name, path) for name, path in named if commands_in(path) <= allowed]
    if not named:
        parser.error("no case files found")

    with ThreadPoolExecutor(args.jobs) as pool:
        results = list(pool.map(lambda item: run_case(item[1], str(binary)), named))
    bad = [(name, state, why) for (name, _), (state, why) in zip(named, results) if state != "passed"]
    if args.json:
        rows = [
            {"case": name, "result": state, "why": why}
            for (name, _), (state, why) in zip(named, results)
        ]
        print(json.dumps({"passed": len(named) - len(bad), "total": len(named), "cases": rows}, indent=2))
    else:
        for name, state, why in bad:
            print(f"{state.upper()} {name}\n  " + why.replace("\n", "\n  "))
        print(f"{len(named) - len(bad)} of {len(named)} cases passed")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
