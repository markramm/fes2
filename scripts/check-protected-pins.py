#!/usr/bin/env python3
"""Verify and enforce FeS2 protected pins manifest and monotonic ratchets."""

from __future__ import annotations

import argparse
from collections import Counter
import json
import os
import pathlib
import re
import subprocess
import sys
from typing import Any

DEFAULT_MANIFEST_REL = "scripts/protected_pins.json"
PIN_KINDS = ("guards", "goldens", "contract_tests")
ALL_POLICY_KINDS = ("guards", "goldens", "contract_tests", "ratchets")
RATCHET_FORMATS = ("json_array", "json_object_keys", "lines")

IDENT_START = set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_")
IDENT_CONT = IDENT_START | set("0123456789")
FN_MODIFIERS = {"pub", "default", "const", "async", "unsafe", "extern"}
IGNORE_CLAUSE_RE = re.compile(r"^(?:[A-Za-z_][A-Za-z0-9_]*::)*ignore\b")


def run_git(repo_root: pathlib.Path, args: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", *args],
        cwd=str(repo_root),
        text=True,
        capture_output=True,
        check=check,
    )


def git_tracked_files(repo_root: pathlib.Path) -> set[str]:
    res = run_git(repo_root, ["ls-files"], check=False)
    if res.returncode != 0:
        return set()
    return {line.strip() for line in res.stdout.splitlines() if line.strip()}


def git_show_file(repo_root: pathlib.Path, rev: str, rel_path: str) -> str | None:
    if rev == "WORKTREE":
        path = repo_root / rel_path
        if not path.is_file():
            return None
        return path.read_text(encoding="utf-8")
    res = run_git(repo_root, ["show", f"{rev}:{rel_path}"], check=False)
    if res.returncode != 0:
        return None
    return res.stdout


def git_files_at_rev(repo_root: pathlib.Path, rev: str) -> set[str]:
    if rev == "WORKTREE":
        tracked = git_tracked_files(repo_root)
        return {p for p in tracked if (repo_root / p).is_file()}
    res = run_git(repo_root, ["ls-tree", "-r", "--name-only", rev], check=False)
    if res.returncode != 0:
        return set()
    return {line.strip() for line in res.stdout.splitlines() if line.strip()}


def has_glob_chars(pattern: str) -> bool:
    return any(ch in pattern for ch in "*?[")


def glob_to_regex(pattern: str) -> re.Pattern[str]:
    """Translate a POSIX glob pattern supporting `**` into a compiled regex."""
    parts: list[str] = []
    i = 0
    n = len(pattern)
    while i < n:
        if pattern[i : i + 3] == "**/":
            parts.append("(?:.*/)?")
            i += 3
        elif pattern[i : i + 2] == "**":
            parts.append(".*")
            i += 2
        elif pattern[i] == "*":
            parts.append("[^/]*")
            i += 1
        elif pattern[i] == "?":
            parts.append("[^/]")
            i += 1
        else:
            parts.append(re.escape(pattern[i]))
            i += 1
    return re.compile("^" + "".join(parts) + "$")


def expand_pattern_in_set(pattern: str, files: set[str]) -> list[str]:
    if not has_glob_chars(pattern):
        return [pattern] if pattern in files else []
    regex = glob_to_regex(pattern)
    return sorted(f for f in files if regex.match(f))


def expand_pattern_on_disk(repo_root: pathlib.Path, pattern: str) -> list[str]:
    if not has_glob_chars(pattern):
        target = repo_root / pattern
        return [pattern] if target.is_file() else []
    matched: list[str] = []
    for path in sorted(repo_root.glob(pattern)):
        if path.is_file():
            matched.append(path.relative_to(repo_root).as_posix())
    return matched


def parse_ratchet_items(content: str, spec: dict[str, Any]) -> set[str]:
    fmt = spec["format"]
    if fmt == "lines":
        items: set[str] = set()
        for raw in content.splitlines():
            stripped = raw.strip()
            if not stripped or stripped.startswith("#"):
                continue
            items.add(stripped)
        return items

    data = json.loads(content)
    key_path = spec.get("key")
    if key_path:
        for segment in key_path.split("."):
            if not isinstance(data, dict) or segment not in data:
                raise ValueError(f"missing key '{key_path}' in ratchet JSON")
            data = data[segment]

    if fmt == "json_array":
        if not isinstance(data, list):
            raise ValueError("ratchet json_array target must be a JSON list")
        return {json.dumps(item, sort_keys=True) if not isinstance(item, str) else item for item in data}
    if fmt == "json_object_keys":
        if not isinstance(data, dict):
            raise ValueError("ratchet json_object_keys target must be a JSON object")
        return {str(k) for k in data.keys()}
    raise ValueError(f"unsupported ratchet format: {fmt}")


def validate_manifest_structure(data: Any) -> list[str]:
    errors: list[str] = []
    if not isinstance(data, dict):
        return ["manifest root must be a JSON object"]

    if data.get("schema_version") != 1:
        errors.append(f"schema_version must be 1 (got {data.get('schema_version')!r})")

    policies = data.get("policies")
    if not isinstance(policies, dict):
        errors.append("missing or invalid 'policies' object")
    else:
        for kind in ALL_POLICY_KINDS:
            pol = policies.get(kind)
            if not isinstance(pol, dict):
                errors.append(f"policies.{kind} must be an object")
                continue
            for field in ("description", "allowed_edits"):
                if not isinstance(pol.get(field), str) or not pol[field].strip():
                    errors.append(f"policies.{kind}.{field} must be a non-empty string")
            if not isinstance(pol.get("requires_override_to_weaken"), bool):
                errors.append(f"policies.{kind}.requires_override_to_weaken must be a boolean")

    for kind in PIN_KINDS:
        entries = data.get(kind)
        if not isinstance(entries, list) or not all(isinstance(e, str) and e.strip() for e in entries):
            errors.append(f"'{kind}' must be a list of non-empty path/glob strings")

    ratchets = data.get("ratchets")
    if not isinstance(ratchets, list):
        errors.append("'ratchets' must be a list of ratchet specification objects")
    else:
        for idx, spec in enumerate(ratchets):
            if not isinstance(spec, dict):
                errors.append(f"ratchets[{idx}] must be an object")
                continue
            if not isinstance(spec.get("path"), str) or not spec["path"].strip():
                errors.append(f"ratchets[{idx}].path must be a non-empty string")
            if spec.get("format") not in RATCHET_FORMATS:
                errors.append(f"ratchets[{idx}].format must be one of {RATCHET_FORMATS}")
            if not isinstance(spec.get("reason"), str) or not spec["reason"].strip():
                errors.append(f"ratchets[{idx}].reason must be a non-empty string")
            if "key" in spec and (not isinstance(spec["key"], str) or not spec["key"].strip()):
                errors.append(f"ratchets[{idx}].key must be a non-empty string when present")

    return errors


def load_manifest_file(path: pathlib.Path) -> tuple[dict[str, Any] | None, list[str]]:
    if not path.is_file():
        return None, [f"manifest file not found: {path}"]
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        return None, [f"invalid JSON in manifest {path}: {exc}"]
    errors = validate_manifest_structure(data)
    return (data if not errors else None), errors


def verify_manifest(repo_root: pathlib.Path, manifest_path: pathlib.Path) -> dict[str, Any]:
    data, errors = load_manifest_file(manifest_path)
    if data is None:
        return {"ok": False, "errors": errors, "resolved_counts": {}}

    tracked = git_tracked_files(repo_root)
    seen_files: dict[str, str] = {}
    resolved_counts: dict[str, int] = {}

    for kind in PIN_KINDS:
        count = 0
        for pattern in data[kind]:
            disk_matches = expand_pattern_on_disk(repo_root, pattern)
            if not disk_matches:
                errors.append(f"{kind}: pattern '{pattern}' matched no files on disk")
                continue
            for rel in disk_matches:
                if tracked and rel not in tracked:
                    errors.append(f"{kind}: matched file '{rel}' is not tracked by git")
                if rel in seen_files and seen_files[rel] != kind:
                    errors.append(
                        f"duplicate protected pin '{rel}' listed under both '{seen_files[rel]}' and '{kind}'"
                    )
                else:
                    seen_files[rel] = kind
                count += 1
        resolved_counts[kind] = count

    ratchet_count = 0
    for idx, spec in enumerate(data["ratchets"]):
        rel = spec["path"]
        target = repo_root / rel
        if not target.is_file():
            errors.append(f"ratchets[{idx}]: file '{rel}' does not exist on disk")
            continue
        if tracked and rel not in tracked:
            errors.append(f"ratchets[{idx}]: file '{rel}' is not tracked by git")
        try:
            parse_ratchet_items(target.read_text(encoding="utf-8"), spec)
        except Exception as exc:  # noqa: BLE001
            errors.append(f"ratchets[{idx}]: failed to parse '{rel}' as {spec['format']}: {exc}")
        ratchet_count += 1
    resolved_counts["ratchets"] = ratchet_count

    return {
        "ok": len(errors) == 0,
        "errors": errors,
        "resolved_counts": resolved_counts,
        "total_pins": sum(resolved_counts.values()),
    }


def _skip_line_comment(src: str, i: int) -> int:
    nl = src.find("\n", i + 2)
    return len(src) if nl == -1 else nl + 1


def _skip_block_comment(src: str, i: int) -> int:
    """Skip balanced/nested Rust /* ... */ block comments."""
    n = len(src)
    i += 2
    depth = 1
    while i < n and depth > 0:
        if src[i : i + 2] == "/*":
            depth += 1
            i += 2
        elif src[i : i + 2] == "*/":
            depth -= 1
            i += 2
        else:
            i += 1
    return i


def _skip_normal_string(src: str, i: int) -> int:
    """Skip normal "..." string literal starting at opening quote."""
    n = len(src)
    i += 1
    while i < n:
        ch = src[i]
        if ch == "\\":
            i += 2
        elif ch == '"':
            return i + 1
        else:
            i += 1
    return n


def _try_skip_raw_string(src: str, i: int) -> int | None:
    """If src[i:] begins a Rust raw string (r/br/cr + #* + "), return index past closing delimiter."""
    n = len(src)
    j = i
    if src[j : j + 2] in ("br", "cr"):
        j += 2
    elif src[j] == "r":
        j += 1
    else:
        return None
    hashes = 0
    while j < n and src[j] == "#":
        hashes += 1
        j += 1
    if j >= n or src[j] != '"':
        return None
    j += 1
    closer = '"' + ("#" * hashes)
    end = src.find(closer, j)
    return n if end == -1 else end + len(closer)


def _try_skip_char_literal(src: str, i: int) -> int | None:
    """Skip Rust char/byte literal ('a', '\\n', '\\u{...}') without mistaking lifetimes ('a)."""
    n = len(src)
    j = i
    if src[j] == "b" and j + 1 < n and src[j + 1] == "'":
        j += 1
    if j >= n or src[j] != "'":
        return None
    if j + 1 >= n:
        return None
    if src[j + 1] == "\\":
        k = j + 2
        while k < n and src[k] != "'" and src[k] != "\n":
            k += 1
        if k < n and src[k] == "'":
            return k + 1
        return None
    if j + 2 < n and src[j + 1] != "'" and src[j + 1] != "\n" and src[j + 2] == "'":
        return j + 3
    return None


def _split_top_level_commas(text: str) -> list[str]:
    parts: list[str] = []
    cur: list[str] = []
    depth = 0
    for ch in text:
        if ch in "([{":
            depth += 1
            cur.append(ch)
        elif ch in ")]}":
            depth = max(0, depth - 1)
            cur.append(ch)
        elif ch == "," and depth == 0:
            parts.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
    tail = "".join(cur).strip()
    if tail:
        parts.append(tail)
    return parts


def _classify_attribute(attr_code: str) -> tuple[bool, bool]:
    """Classify sanitized (comment/string-free) outer attribute content as (is_test, is_ignore)."""
    cleaned = attr_code.strip()
    if not cleaned:
        return False, False
    # Leading attribute path before '(', '=', or whitespace
    path_end = len(cleaned)
    for sep in ("(", "="):
        idx = cleaned.find(sep)
        if idx != -1 and idx < path_end:
            path_end = idx
    path = "".join(cleaned[:path_end].split())

    is_test = path == "test" or path.endswith("::test")
    is_ignore = path == "ignore" or path.endswith("::ignore")

    if path == "cfg_attr" or path.endswith("::cfg_attr"):
        open_idx = cleaned.find("(")
        close_idx = cleaned.rfind(")")
        if open_idx != -1 and close_idx > open_idx:
            args = _split_top_level_commas(cleaned[open_idx + 1 : close_idx])
            # First argument is cfg predicate; remaining args are conditional attributes.
            for clause in args[1:]:
                if IGNORE_CLAUSE_RE.match(clause):
                    is_ignore = True
                clause_path = clause.split("(", 1)[0].split("=", 1)[0].strip()
                if clause_path == "test" or clause_path.endswith("::test"):
                    is_test = True

    return is_test, is_ignore


def _read_balanced_attribute(src: str, open_bracket: int) -> tuple[str, int]:
    """Read Rust attribute body from '[' to matching ']', stripping comments and string contents."""
    n = len(src)
    i = open_bracket + 1
    depth = 1
    out: list[str] = []
    while i < n and depth > 0:
        ch = src[i]
        if src[i : i + 2] == "//":
            i = _skip_line_comment(src, i)
            out.append(" ")
            continue
        if src[i : i + 2] == "/*":
            i = _skip_block_comment(src, i)
            out.append(" ")
            continue
        raw_end = _try_skip_raw_string(src, i)
        if raw_end is not None:
            i = raw_end
            out.append('""')
            continue
        if ch in ("b", "c") and i + 1 < n and src[i + 1] == '"':
            i = _skip_normal_string(src, i + 1)
            out.append('""')
            continue
        if ch == '"':
            i = _skip_normal_string(src, i)
            out.append('""')
            continue
        char_end = _try_skip_char_literal(src, i)
        if char_end is not None:
            i = char_end
            out.append("''")
            continue
        if ch == "[":
            depth += 1
            out.append(ch)
        elif ch == "]":
            depth -= 1
            if depth > 0:
                out.append(ch)
        else:
            out.append(ch)
        i += 1
    return "".join(out), i


def extract_rust_test_info(source: str) -> dict[str, Any]:
    """Token/state scanner extracting Rust #[test] functions and #[ignore] annotations.

    Skips comments (// and nested /* ... */), normal/raw string literals, and char literals;
    tracks balanced [...] inside multiline attributes; handles single-line `#[test] fn`,
    `#[cfg_attr(..., ignore)]`, and duplicate test names across distinct `mod` blocks.
    """
    n = len(source)
    i = 0
    test_fn_counts: Counter[str] = Counter()
    ignored_fn_counts: Counter[str] = Counter()
    test_attr_count = 0
    ignore_attr_count = 0

    pending_test = False
    pending_ignore = False
    expect_fn_name = False

    while i < n:
        ch = source[i]

        # Skip whitespace
        if ch.isspace():
            i += 1
            continue

        # Comments
        if source[i : i + 2] == "//":
            i = _skip_line_comment(source, i)
            continue
        if source[i : i + 2] == "/*":
            i = _skip_block_comment(source, i)
            continue

        # Raw strings (r"...", r#"..."#, br"...", cr"...")
        raw_end = _try_skip_raw_string(source, i)
        if raw_end is not None:
            i = raw_end
            continue

        # Byte / C strings (b"...", c"...")
        if ch in ("b", "c") and i + 1 < n and source[i + 1] == '"':
            i = _skip_normal_string(source, i + 1)
            continue

        # Normal string literals
        if ch == '"':
            i = _skip_normal_string(source, i)
            continue

        # Char / byte literals
        char_end = _try_skip_char_literal(source, i)
        if char_end is not None:
            i = char_end
            continue

        # Outer attributes #[ ... ] (ignore inner attributes #![ ... ])
        if ch == "#":
            j = i + 1
            while j < n and source[j].isspace():
                j += 1
            if j < n and source[j] == "!":
                # Inner attribute #![...]: skip it without altering pending item attributes
                k = j + 1
                while k < n and source[k].isspace():
                    k += 1
                if k < n and source[k] == "[":
                    _, i = _read_balanced_attribute(source, k)
                    continue
            if j < n and source[j] == "[":
                attr_code, i = _read_balanced_attribute(source, j)
                is_test, is_ignore = _classify_attribute(attr_code)
                if is_test:
                    test_attr_count += 1
                    pending_test = True
                if is_ignore:
                    ignore_attr_count += 1
                    pending_ignore = True
                expect_fn_name = False
                continue
            i += 1
            continue

        # Identifiers and keywords (including raw identifiers r#name)
        if source[i : i + 2] == "r#" and i + 2 < n and source[i + 2] in IDENT_START:
            j = i + 3
            while j < n and source[j] in IDENT_CONT:
                j += 1
            ident = source[i:j]
            i = j
            if expect_fn_name:
                if pending_test:
                    test_fn_counts[ident] += 1
                    if pending_ignore:
                        ignored_fn_counts[ident] += 1
                pending_test = False
                pending_ignore = False
                expect_fn_name = False
            continue

        if ch in IDENT_START:
            j = i + 1
            while j < n and source[j] in IDENT_CONT:
                j += 1
            ident = source[i:j]
            i = j

            if expect_fn_name:
                if pending_test:
                    test_fn_counts[ident] += 1
                    if pending_ignore:
                        ignored_fn_counts[ident] += 1
                pending_test = False
                pending_ignore = False
                expect_fn_name = False
            elif ident == "fn":
                expect_fn_name = True
            elif ident in FN_MODIFIERS:
                # Skip optional visibility parens in pub(crate) / pub(super)
                if ident == "pub":
                    k = i
                    while k < n and source[k].isspace():
                        k += 1
                    if k < n and source[k] == "(":
                        depth = 1
                        k += 1
                        while k < n and depth > 0:
                            if source[k] == "(":
                                depth += 1
                            elif source[k] == ")":
                                depth -= 1
                            k += 1
                        i = k
                # Keep pending_test/pending_ignore alive across fn modifiers
            else:
                pending_test = False
                pending_ignore = False
            continue

        # Punctuation: braces/semicolons terminate any pending attribute attachment
        if ch in "{};":
            pending_test = False
            pending_ignore = False
            expect_fn_name = False
        i += 1

    return {
        "test_fn_counts": test_fn_counts,
        "ignored_fn_counts": ignored_fn_counts,
        "test_attr_count": test_attr_count,
        "ignore_attr_count": ignore_attr_count,
    }


def resolve_manifest_pins_at_rev(
    manifest: dict[str, Any],
    files_at_rev: set[str],
) -> dict[str, str]:
    """Return mapping of repo-relative path -> kind for a given manifest and file set."""
    resolved: dict[str, str] = {}
    for kind in PIN_KINDS:
        for pattern in manifest.get(kind, []):
            for rel in expand_pattern_in_set(pattern, files_at_rev):
                resolved[rel] = kind
    return resolved


def parse_diff_name_status(output: str) -> list[tuple[str, str, str | None]]:
    """Parse `git diff --name-status` lines into (status, path, new_path_if_rename)."""
    changes: list[tuple[str, str, str | None]] = []
    for raw in output.splitlines():
        if not raw.strip():
            continue
        parts = raw.split("\t")
        status = parts[0]
        if status.startswith(("R", "C")) and len(parts) >= 3:
            changes.append((status[0], parts[1], parts[2]))
        elif len(parts) >= 2:
            changes.append((status[0], parts[1], None))
    return changes


def _ratchet_signature(spec: dict[str, Any]) -> tuple[str, str, str | None]:
    return (spec["path"], spec["format"], spec.get("key"))


def _renamed_paths(repo_root: pathlib.Path, base_ref: str, head_ref: str) -> dict[str, str]:
    """Map each path git reports as renamed between the two refs to its new path."""
    diff_args = ["diff", "--name-status", base_ref]
    if head_ref != "WORKTREE":
        diff_args.append(head_ref)
    res = run_git(repo_root, diff_args, check=False)
    if res.returncode != 0:
        return {}
    return {
        path: new_path
        for status, path, new_path in parse_diff_name_status(res.stdout)
        if status == "R" and new_path
    }


def check_diff(
    repo_root: pathlib.Path,
    manifest_rel: str,
    base_ref: str,
    head_ref: str,
    allow_pin_change: bool,
) -> dict[str, Any]:
    errors: list[str] = []
    warnings: list[str] = []
    touched_pins: list[dict[str, Any]] = []

    base_manifest_raw = git_show_file(repo_root, base_ref, manifest_rel)
    head_manifest_raw = git_show_file(repo_root, head_ref, manifest_rel)

    base_manifest: dict[str, Any] | None = None
    head_manifest: dict[str, Any] | None = None

    if base_manifest_raw is not None:
        try:
            base_manifest = json.loads(base_manifest_raw)
            base_errs = validate_manifest_structure(base_manifest)
            if base_errs:
                warnings.append(f"base manifest has validation issues: {'; '.join(base_errs)}")
                base_manifest = None
        except json.JSONDecodeError:
            base_manifest = None

    if head_manifest_raw is not None:
        try:
            head_manifest = json.loads(head_manifest_raw)
            head_errs = validate_manifest_structure(head_manifest)
            if head_errs:
                errors.extend(f"head manifest invalid: {e}" for e in head_errs)
                head_manifest = None
        except json.JSONDecodeError as exc:
            errors.append(f"head manifest is invalid JSON: {exc}")
            head_manifest = None
    else:
        errors.append(f"protected pins manifest '{manifest_rel}' was deleted in {head_ref}")

    active_manifest = head_manifest or base_manifest
    if active_manifest is None:
        return {
            "ok": False,
            "base": base_ref,
            "head": head_ref,
            "allow_pin_change": allow_pin_change,
            "touched_pins": [],
            "warnings": warnings,
            "errors": errors or ["no valid manifest found in base or head"],
        }

    base_ratchets_by_path: dict[str, dict[str, Any]] = (
        {r["path"]: r for r in base_manifest.get("ratchets", [])} if base_manifest is not None else {}
    )
    head_ratchets_by_path: dict[str, dict[str, Any]] = (
        {r["path"]: r for r in head_manifest.get("ratchets", [])} if head_manifest is not None else {}
    )

    renamed_paths = _renamed_paths(repo_root, base_ref, head_ref)

    # Check manifest tampering: removed pins, loosened policy flags, or mutated ratchet (format/key) specs
    if base_manifest is not None and head_manifest is not None:
        for kind in ALL_POLICY_KINDS:
            base_req = bool((base_manifest["policies"][kind]).get("requires_override_to_weaken"))
            head_req = bool((head_manifest["policies"][kind]).get("requires_override_to_weaken"))
            if base_req and not head_req:
                msg = (
                    f"manifest '{manifest_rel}' weakened policies.{kind}.requires_override_to_weaken "
                    "(true -> false)"
                )
                if allow_pin_change:
                    warnings.append(f"[override] {msg}")
                else:
                    errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")

        for kind in PIN_KINDS:
            removed_patterns = set(base_manifest.get(kind, [])) - set(head_manifest.get(kind, []))
            # A pin that git reports as renamed to a path the head manifest pins under the same
            # kind has moved, not gone. The per-file checks below still compare its tests.
            removed_patterns -= {
                old_path
                for old_path, new_path in renamed_paths.items()
                if new_path in set(head_manifest.get(kind, []))
            }
            if removed_patterns:
                msg = f"manifest '{manifest_rel}' removed {kind} pin(s): {sorted(removed_patterns)}"
                if allow_pin_change:
                    warnings.append(f"[override] {msg}")
                else:
                    errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")

        head_files_set = git_files_at_rev(repo_root, head_ref)
        for r_path, base_spec in sorted(base_ratchets_by_path.items()):
            head_spec = head_ratchets_by_path.get(r_path)
            if head_spec is None:
                # Removing a ratchet spec is allowed ONLY if the ratchet file itself was deleted (debt reached 0)
                if r_path in head_files_set:
                    msg = f"manifest '{manifest_rel}' dropped ratchet '{r_path}' while file still exists"
                    if allow_pin_change:
                        warnings.append(f"[override] {msg}")
                    else:
                        errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")
            elif _ratchet_signature(base_spec) != _ratchet_signature(head_spec):
                msg = (
                    f"manifest '{manifest_rel}' changed ratchet spec for '{r_path}' "
                    f"({_ratchet_signature(base_spec)} -> {_ratchet_signature(head_spec)})"
                )
                if allow_pin_change:
                    warnings.append(f"[override] {msg}")
                else:
                    errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")

    diff_args = ["diff", "--name-status", base_ref]
    if head_ref != "WORKTREE":
        diff_args.append(head_ref)
    diff_res = run_git(repo_root, diff_args, check=False)
    if diff_res.returncode != 0:
        errors.append(f"git diff failed for {base_ref}..{head_ref}: {diff_res.stderr.strip()}")
        return {
            "ok": False,
            "base": base_ref,
            "head": head_ref,
            "allow_pin_change": allow_pin_change,
            "touched_pins": [],
            "warnings": warnings,
            "errors": errors,
        }

    changes = parse_diff_name_status(diff_res.stdout)
    changed_status_by_path: dict[str, str] = {}
    for st, p, np in changes:
        changed_status_by_path[p] = st
        if np:
            changed_status_by_path[np] = st

    base_files = git_files_at_rev(repo_root, base_ref)
    head_files = git_files_at_rev(repo_root, head_ref)

    base_pins = resolve_manifest_pins_at_rev(base_manifest or active_manifest, base_files)
    head_pins = resolve_manifest_pins_at_rev(head_manifest or active_manifest, head_files)
    policies = active_manifest["policies"]

    for status, path, new_path in changes:
        pin_kind = base_pins.get(path) or (head_pins.get(new_path) if new_path else None) or head_pins.get(path)
        if not pin_kind:
            continue

        policy = policies[pin_kind]
        entry_info = {
            "path": new_path or path,
            "old_path": path if new_path else None,
            "status": status,
            "kind": pin_kind,
            "allowed_edits": policy["allowed_edits"],
        }
        touched_pins.append(entry_info)

        # 1. File type change (e.g., regular file replaced by symlink)
        if status == "T":
            msg = f"protected {pin_kind} pin '{path}' changed file type (status T, e.g. symlink replacement)"
            if allow_pin_change:
                warnings.append(f"[override] {msg}")
            else:
                errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")
            continue

        # 2. Deletion or rename away from protected path
        if status == "D" or (status == "R" and path in base_pins and new_path not in head_pins):
            msg = f"protected {pin_kind} pin '{path}' was deleted or moved away"
            if allow_pin_change:
                warnings.append(f"[override] {msg}")
            else:
                errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")
            continue

        target_path = new_path or path

        # 3. Rust test weakening check
        if target_path.endswith(".rs") and status in ("M", "R"):
            base_src = git_show_file(repo_root, base_ref, path)
            head_src = git_show_file(repo_root, head_ref, target_path)
            if base_src is not None and head_src is not None:
                base_info = extract_rust_test_info(base_src)
                head_info = extract_rust_test_info(head_src)

                removed_fns = sorted(
                    fn
                    for fn, cnt in base_info["test_fn_counts"].items()
                    if head_info["test_fn_counts"].get(fn, 0) < cnt
                )
                if removed_fns:
                    msg = f"protected {pin_kind} pin '{target_path}' removed #[test] function(s): {removed_fns}"
                    if allow_pin_change:
                        warnings.append(f"[override] {msg}")
                    else:
                        errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")

                if head_info["test_attr_count"] < base_info["test_attr_count"] and not removed_fns:
                    msg = (
                        f"protected {pin_kind} pin '{target_path}' reduced #[test] count "
                        f"({base_info['test_attr_count']} -> {head_info['test_attr_count']})"
                    )
                    if allow_pin_change:
                        warnings.append(f"[override] {msg}")
                    else:
                        errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")

                newly_ignored = sorted(
                    fn
                    for fn, cnt in head_info["ignored_fn_counts"].items()
                    if cnt > base_info["ignored_fn_counts"].get(fn, 0)
                )
                if newly_ignored or head_info["ignore_attr_count"] > base_info["ignore_attr_count"]:
                    detail = (
                        f": {newly_ignored}"
                        if newly_ignored
                        else f" (#[ignore] count {base_info['ignore_attr_count']} -> {head_info['ignore_attr_count']})"
                    )
                    msg = f"protected {pin_kind} pin '{target_path}' added #[ignore]{detail}"
                    if allow_pin_change:
                        warnings.append(f"[override] {msg}")
                    else:
                        errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")

        # 4. JSON golden integrity check
        if pin_kind == "goldens" and target_path.endswith(".json") and status in ("A", "M", "R"):
            head_src = git_show_file(repo_root, head_ref, target_path)
            if head_src is not None:
                try:
                    json.loads(head_src)
                except json.JSONDecodeError as exc:
                    errors.append(f"protected golden '{target_path}' is not valid JSON: {exc}")

    # 5. Monotonic shrink-only ratchet verification across base..head
    all_ratchet_paths = sorted(set(base_ratchets_by_path) | set(head_ratchets_by_path))
    for r_path in all_ratchet_paths:
        # Prefer base spec when present so a tampered head spec cannot mask ratchet growth.
        spec = base_ratchets_by_path.get(r_path) or head_ratchets_by_path[r_path]
        r_status = changed_status_by_path.get(r_path)
        if r_status == "T":
            touched_pins.append(
                {
                    "path": r_path,
                    "old_path": None,
                    "status": "T",
                    "kind": "ratchets",
                    "allowed_edits": policies["ratchets"]["allowed_edits"],
                }
            )
            msg = f"protected ratchets pin '{r_path}' changed file type (status T, e.g. symlink replacement)"
            if allow_pin_change:
                warnings.append(f"[override] {msg}")
            else:
                errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")
            continue

        base_content = git_show_file(repo_root, base_ref, r_path)
        head_content = git_show_file(repo_root, head_ref, r_path)
        if base_content == head_content:
            continue
        touched_pins.append(
            {
                "path": r_path,
                "old_path": None,
                "status": "D" if head_content is None else ("A" if base_content is None else "M"),
                "kind": "ratchets",
                "allowed_edits": policies["ratchets"]["allowed_edits"],
            }
        )
        if head_content is None:
            # Eliminating a ratchet allowlist file completely is strictly shrinking (debt = 0).
            continue
        try:
            head_items = parse_ratchet_items(head_content, spec)
        except Exception as exc:  # noqa: BLE001
            errors.append(f"ratchet '{r_path}' failed to parse at {head_ref}: {exc}")
            continue

        if base_content is None:
            if head_items:
                msg = f"new ratchet '{r_path}' introduced {len(head_items)} allowlisted item(s)"
                if allow_pin_change:
                    warnings.append(f"[override] {msg}")
                else:
                    errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")
            continue

        try:
            base_items = parse_ratchet_items(base_content, spec)
        except Exception as exc:  # noqa: BLE001
            errors.append(f"ratchet '{r_path}' failed to parse at {base_ref}: {exc}")
            continue

        added_items = sorted(head_items - base_items)
        if added_items:
            preview = added_items[:5]
            extra = f" (+{len(added_items) - 5} more)" if len(added_items) > 5 else ""
            msg = (
                f"ratchet '{r_path}' grew ({len(base_items)} -> {len(head_items)}); "
                f"new allowlisted item(s): {preview}{extra}"
            )
            if allow_pin_change:
                warnings.append(f"[override] {msg}")
            else:
                errors.append(f"{msg} (requires --allow-pin-change or PR_ALLOW_PIN_CHANGE=1)")

    return {
        "ok": len(errors) == 0,
        "base": base_ref,
        "head": head_ref,
        "allow_pin_change": allow_pin_change,
        "touched_pins": touched_pins,
        "warnings": warnings,
        "errors": errors,
    }


def resolve_diff_spec(repo_root: pathlib.Path, spec: str) -> tuple[str, str]:
    """Resolve `BASE..HEAD` or `BASE...HEAD` (merge-base) into `(base_ref, head_ref)`."""
    if "..." in spec:
        left_raw, right_raw = spec.split("...", 1)
        left_ref = left_raw or "HEAD"
        right_ref = right_raw or "HEAD"
        mb_res = run_git(repo_root, ["merge-base", left_ref, right_ref], check=False)
        if mb_res.returncode != 0 or not mb_res.stdout.strip():
            raise ValueError(
                f"git merge-base failed for '{spec}': {mb_res.stderr.strip() or 'no common ancestor'}"
            )
        return mb_res.stdout.strip(), right_ref
    if ".." in spec:
        left_raw, right_raw = spec.split("..", 1)
        if not left_raw:
            raise ValueError("--diff requires a non-empty base ref before '..'")
        return left_raw, right_raw or "HEAD"
    raise ValueError("--diff must have the form <base>..<head> or <base>...<head>")


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Verify and enforce FeS2 protected pins manifest and monotonic shrink-only ratchets."
    )
    parser.add_argument(
        "--repo-root",
        type=pathlib.Path,
        default=pathlib.Path(__file__).resolve().parent.parent,
        help="Repository root directory (default: parent of scripts/).",
    )
    parser.add_argument(
        "--manifest",
        default=DEFAULT_MANIFEST_REL,
        help=f"Manifest path relative to repo root (default: {DEFAULT_MANIFEST_REL}).",
    )
    parser.add_argument(
        "--verify-manifest",
        action="store_true",
        help="Verify manifest JSON structure, policies, and that every entry/glob resolves to tracked files.",
    )
    parser.add_argument(
        "--diff",
        metavar="BASE..HEAD|BASE...HEAD",
        help="Check a git range (2-dot or 3-dot merge-base syntax) for touched/weakened pins and ratchet growth.",
    )
    parser.add_argument("--base", help="Base git ref for range diff (alternative to --diff).")
    parser.add_argument("--head", default="HEAD", help="Head git ref for range diff (default: HEAD).")
    parser.add_argument(
        "--allow-pin-change",
        action="store_true",
        help="Maintainer override allowing pin removals/weakening (also enabled by PR_ALLOW_PIN_CHANGE=1).",
    )
    parser.add_argument(
        "--format",
        choices=("text", "json"),
        default="text",
        help="Output format (default: text).",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv if argv is not None else sys.argv[1:])
    repo_root = args.repo_root.resolve()
    manifest_rel = pathlib.PurePosixPath(args.manifest).as_posix()
    manifest_path = repo_root / manifest_rel

    do_verify = args.verify_manifest
    diff_range: tuple[str, str] | None = None
    if args.diff:
        try:
            diff_range = resolve_diff_spec(repo_root, args.diff)
        except ValueError as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 2
    elif args.base:
        diff_range = (args.base, args.head)

    if not do_verify and diff_range is None:
        do_verify = True

    allow_override = args.allow_pin_change or os.environ.get("PR_ALLOW_PIN_CHANGE", "").strip() == "1"

    report: dict[str, Any] = {"ok": True}
    if do_verify:
        v_res = verify_manifest(repo_root, manifest_path)
        report["verify_manifest"] = v_res
        if not v_res["ok"]:
            report["ok"] = False

    if diff_range is not None:
        d_res = check_diff(repo_root, manifest_rel, diff_range[0], diff_range[1], allow_override)
        report["diff"] = d_res
        if not d_res["ok"]:
            report["ok"] = False

    if args.format == "json":
        print(json.dumps(report, indent=2))
    else:
        if "verify_manifest" in report:
            v_res = report["verify_manifest"]
            if v_res["ok"]:
                counts = ", ".join(f"{k}={v}" for k, v in v_res["resolved_counts"].items())
                print(f"check-protected-pins: manifest OK ({counts}, total={v_res['total_pins']})")
            else:
                for err in v_res["errors"]:
                    print(f"ERROR: {err}", file=sys.stderr)
        if "diff" in report:
            d_res = report["diff"]
            if d_res["touched_pins"]:
                print(f"check-protected-pins: touched protected pins in {d_res['base']}..{d_res['head']}:")
                for item in d_res["touched_pins"]:
                    print(f"  - [{item['kind']}] ({item['status']}) {item['path']}")
                    print(f"    policy: {item['allowed_edits']}")
            else:
                print(f"check-protected-pins: no protected pins touched in {d_res['base']}..{d_res['head']}")
            for warn in d_res["warnings"]:
                print(f"WARNING: {warn}", file=sys.stderr)
            for err in d_res["errors"]:
                print(f"ERROR: {err}", file=sys.stderr)
            if d_res["ok"]:
                print(f"check-protected-pins: diff OK ({d_res['base']}..{d_res['head']})")

    return 0 if report["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
