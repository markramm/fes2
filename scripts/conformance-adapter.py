#!/usr/bin/env python3
"""FeS2 conformance adapter for Pyrite's ADR-0055 format conformance suite (ADAPTER.md).

    conformance-adapter.py list <kb-dir>
    conformance-adapter.py read <kb-dir> <relative-path>
    conformance-adapter.py declarations <kb-dir>
    conformance-adapter.py pin <kb-dir>

Drives the ``fes`` CLI binary in an isolated scratch cache/config directory
(never touching host ``~/.config/fes2``) and translates FeS2's own JSON answers
into the conformance runner's protocol. Only ``pin`` writes to ``<kb-dir>``, and
only through ``fes patch``.

``FES2_CONFORMANCE_CLI`` names the ``fes`` executable (defaults to
``target/release/fes``, then ``target/debug/fes``, then ``fes`` on ``PATH``).
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
# Exact whitespace set defined by ADAPTER.md for `body` edge stripping
# (note: U+200B zero-width space and U+FEFF BOM are intentionally excluded).
ADAPTER_WHITESPACE = (
    "\u0009\u000a\u000b\u000c\u000d"
    "\u001c\u001d\u001e\u001f\u0020"
    "\u0085\u00a0\u1680"
    "\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200a"
    "\u2028\u2029\u202f\u205f\u3000"
)
# Keys FeS2 synthesizes into `fields` when the file itself omits them
# (ADAPTER.md: "Leave out only keys your tool fills in when the file has none").
ADDED_BY_THE_READ = ("id", "type")
FM_KEY_LINE = re.compile(r"^([A-Za-z0-9_.-]+)\s*:")
ID_KEY_LINE = re.compile(r"""^(?:id|'id'|"id")\s*:(.*)$""")


class CliError(Exception):
    pass


def cli_path() -> str:
    named = os.environ.get("FES2_CONFORMANCE_CLI")
    if named:
        return named
    for candidate in (
        REPO_ROOT / "target" / "release" / "fes",
        REPO_ROOT / "target" / "debug" / "fes",
    ):
        if candidate.is_file():
            return str(candidate)
    found = shutil.which("fes") or shutil.which("fes2")
    if not found:
        raise CliError("no `fes` executable found; build target/release/fes or set FES2_CONFORMANCE_CLI")
    return found


def state_dir(kb_dir: str) -> Path:
    base = os.environ.get("CONFORMANCE_SCRATCH") or tempfile.gettempdir()
    key = hashlib.sha256(str(Path(kb_dir).resolve()).encode("utf-8")).hexdigest()[:16]
    out = Path(base) / f"fes2-adapter-{key}"
    out.mkdir(parents=True, exist_ok=True)
    return out


def run_fes(kb_dir: str, *args: str, ok: tuple[int, ...] = (0,)) -> tuple[int, dict]:
    state = state_dir(kb_dir)
    cache_dir = state / "cache"
    xdg_dir = state / "xdg"
    cfg_file = state / "empty-config.toml"
    cache_dir.mkdir(parents=True, exist_ok=True)
    xdg_dir.mkdir(parents=True, exist_ok=True)
    if not cfg_file.exists():
        cfg_file.write_text("", encoding="utf-8")

    env = dict(os.environ)
    env.pop("FES2_LIBRARY", None)
    env.pop("FES2_DAEMON_SOCKET", None)
    env.pop("FES2_URL", None)
    env.update(
        FES2_CACHE_DIR=str(cache_dir),
        FES2_CONFIG=str(cfg_file),
        XDG_CONFIG_HOME=str(xdg_dir),
        FES2_FORMAT="json",
        FES2_DENY_DEFAULT_CACHE="1",
    )
    proc = subprocess.run(
        [cli_path(), "-C", str(Path(kb_dir).resolve()), "--format", "json", *args],
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=120,
    )
    if proc.returncode not in ok:
        tail = (proc.stderr or proc.stdout).strip()[-500:]
        raise CliError(f"fes {' '.join(args)} exited {proc.returncode}: {tail}")
    raw = proc.stdout.strip() or proc.stderr.strip()
    try:
        payload = json.loads(raw)
    except json.JSONDecodeError as exc:
        raise CliError(f"fes {' '.join(args)} returned non-JSON: {exc}: {raw[:200]}") from exc
    if not isinstance(payload, dict):
        raise CliError(f"fes {' '.join(args)} returned {type(payload).__name__}, not object")
    return proc.returncode, payload


def raw_frontmatter_keys(file_path: Path) -> set[str]:
    """Top-level keys physically written in the file's YAML frontmatter block."""
    text = file_path.read_text(encoding="utf-8")
    lines = text.splitlines()
    if not lines or lines[0].strip() != "---":
        return set()
    keys: set[str] = set()
    for line in lines[1:]:
        if line.strip() in ("---", "..."):
            break
        if line and not line[0].isspace():
            m = FM_KEY_LINE.match(line)
            if m:
                keys.add(m.group(1))
    return keys


def cmd_list(kb_dir: str) -> dict:
    paths: list[str] = []
    offset = 0
    limit = 1000
    while True:
        code, data = run_fes(
            kb_dir,
            "query",
            "--limit",
            str(limit),
            "--offset",
            str(offset),
            ok=(0, 1, 2, 3, 4, 5),
        )
        if code != 0 or "error" in data:
            # If the KB schema itself was refused, list cannot open it; raise so runner reports failure clearly.
            err = data.get("error", {})
            raise CliError(f"query failed ({err.get('code', code)}): {err.get('message', data)}")
        hits = data.get("hits") or []
        for hit in hits:
            p = hit.get("path")
            if isinstance(p, str):
                paths.append(p)
        total = data.get("total", len(paths))
        if len(hits) < limit or len(paths) >= total:
            break
        offset += limit
    return {"paths": sorted(paths)}


def cmd_read(kb_dir: str, rel_path: str) -> dict:
    # Request `--include all --with-meta-fields` so opt-in frontmatter detail
    # fields (e.g. `claims`) are emitted in `entry["fields"]` and ADR-0055
    # `kb_meta` is emitted separately for opted-in types without ever mixing
    # `.kb/meta/` into `entry["fields"]`.
    code, entry = run_fes(
        kb_dir, "get", "--include", "all", "--with-meta-fields", rel_path, ok=(0, 1, 2, 3, 4, 5)
    )
    if code != 0 or "error" in entry:
        err = entry.get("error", {})
        msg = err.get("message") or str(entry)
        return {"refuse": f"{err.get('code', 'ERROR')}: {msg}"}

    kb_name = entry.get("kb")
    entry_id = entry["id"]
    entry_type = entry.get("entry_type", "note")

    in_file = raw_frontmatter_keys(Path(kb_dir) / rel_path)
    fields = dict(entry.get("fields") or {})
    for key in ADDED_BY_THE_READ:
        if key not in in_file:
            fields.pop(key, None)

    body_raw = entry.get("body")
    body = body_raw.strip(ADAPTER_WHITESPACE) if isinstance(body_raw, str) else ""

    ncode, ndata = run_fes(
        kb_dir,
        "neighbors",
        entry_id,
        "--direction",
        "out",
        "--depth",
        "1",
        ok=(0, 1, 2, 3, 4, 5),
    )
    links: list[dict] = []
    if ncode == 0 and "error" not in ndata:
        for edge in ndata.get("edges") or []:
            dst_kb = edge.get("kb")
            kb_val = None if dst_kb in (None, "", kb_name) else dst_kb
            rel = edge.get("relation")
            if rel == "wikilink":
                links.append({"via": "body", "target": edge["id"], "kb": kb_val, "relation": None})
            else:
                links.append({"via": "links", "target": edge["id"], "kb": kb_val, "relation": rel})

    out: dict = {
        "id": entry_id,
        "type": entry_type,
        "frontmatter": fields,
        "body": body,
        "links": links,
    }
    kb_meta = entry.get("kb_meta")
    if isinstance(kb_meta, dict):
        out["meta"] = kb_meta
    return out


def needs_pin(file_path: Path) -> tuple[bool, str | None]:
    """Whether the file lacks an `id` key, and why `pin` must refuse it if it must.

    Read from the file, because `fes` fills in an id for an empty `id:` and for a file with no
    frontmatter, so its answer does not tell these apart.
    """
    # Not `splitlines`: it also splits at characters that end no line in YAML, such as U+2028.
    # Reading as text has already turned `\r\n` and `\r` into `\n`.
    lines = file_path.read_text(encoding="utf-8-sig").split("\n")
    if lines[0].rstrip() != "---":
        return False, "no_frontmatter"
    for number, line in enumerate(lines[1:], start=2):
        if line.rstrip() == "---":
            break
        found = ID_KEY_LINE.match(line)
        if found:
            value = _without_comment(found.group(1))
            if not value:
                # It may be on a later line, indented, after blank lines and comments.
                below = next(filter(_without_comment, lines[number:]), "")
                value = _without_comment(below) if below[:1] == " " else ""
            empty = value.lower() in ("", "~", "null", "''", '""')
            return False, "empty_id" if empty else None
    return True, None


def _without_comment(text: str) -> str:
    return re.sub(r"(^|\s)#.*", "", text).strip()


def cmd_pin(kb_dir: str) -> dict:
    """Write each missing id with `fes patch`, and answer with the paths refused.

    The bytes are the engine's own, so that the suite grades FeS2 and not this script. Do not
    correct them here: where they differ from the format, the case must fail.
    """
    # Which of two files keeps a shared id is the operator's choice. `list` names only one of them.
    _, lint = run_fes(kb_dir, "lint", "--rule", "duplicate_id", ok=(0, 5))
    shared = {finding["path"] for finding in lint["findings"] if finding["rule"] == "duplicate_id"}
    refused: dict[str, dict] = {}
    for rel_path in sorted(shared.union(cmd_list(kb_dir)["paths"])):
        needed, reason = needs_pin(Path(kb_dir) / rel_path)
        if needed and rel_path in shared:
            reason = "collision"
        elif needed:
            _, answer = run_fes(kb_dir, "get", rel_path, ok=(0, 1, 2, 3, 4, 5))
            if "error" not in answer:
                pin = ("--set", f"id={answer['id']}", "--expect-hash", answer["content_hash"])
                _, answer = run_fes(kb_dir, "patch", rel_path, *pin, ok=(0, 1, 2, 3, 4, 5))
            if "error" in answer:
                error = answer["error"]
                reason = f"{error.get('code', 'ERROR')}: {error.get('message', answer)}"
        if reason:
            refused[rel_path] = {"refuse": reason}
    return refused


def _strip_yaml_quotes(raw: str) -> str:
    s = raw.strip()
    if len(s) >= 2 and s[0] == s[-1] and s[0] in ("'", '"'):
        return s[1:-1]
    return s


def parse_kb_yaml_declarations(kb_yaml_path: Path) -> list[tuple[str, str]]:
    """Extract (scope, declaration) pairs from kb.yaml using stdlib only.

    Supports top-level `meta_fields:` and per-type `types.<name>.meta_fields:`
    in both scalar (`defaults`), inline list (`[a, b]`), and block list forms.
    """
    if not kb_yaml_path.is_file():
        return []
    lines = kb_yaml_path.read_text(encoding="utf-8").splitlines()
    out: list[tuple[str, str]] = []
    in_types = False
    types_indent = -1
    cur_type: str | None = None
    cur_type_indent = -1
    in_meta_list = False
    meta_list_indent = -1
    meta_scope = "kb"

    for raw in lines:
        stripped = raw.strip()
        if not stripped or stripped.startswith("#"):
            continue
        indent = len(raw) - len(raw.lstrip(" "))

        if in_meta_list:
            if stripped.startswith("- ") and indent >= meta_list_indent:
                val = stripped[2:].split("#", 1)[0].strip()
                if val:
                    out.append((meta_scope, _strip_yaml_quotes(val)))
                continue
            if indent <= meta_list_indent and not stripped.startswith("- "):
                in_meta_list = False

        if indent == 0:
            in_types = stripped.startswith("types:")
            types_indent = 0 if in_types else -1
            cur_type = None
            cur_type_indent = -1
            if stripped.startswith("meta_fields:"):
                rest = stripped[len("meta_fields:") :].split("#", 1)[0].strip()
                meta_scope = "kb"
                if not rest:
                    in_meta_list = True
                    meta_list_indent = indent
                elif rest.startswith("[") and rest.endswith("]"):
                    inner = rest[1:-1].strip()
                    if inner:
                        for item in inner.split(","):
                            tok = _strip_yaml_quotes(item)
                            if tok:
                                out.append((meta_scope, tok))
                else:
                    out.append((meta_scope, _strip_yaml_quotes(rest)))
            continue

        if in_types:
            if cur_type is None or indent <= cur_type_indent:
                if indent > types_indent and stripped.endswith(":"):
                    cur_type = stripped[:-1].strip().strip("'\"")
                    cur_type_indent = indent
                continue
            if stripped.startswith("meta_fields:"):
                rest = stripped[len("meta_fields:") :].split("#", 1)[0].strip()
                meta_scope = f"types.{cur_type}"
                if not rest:
                    in_meta_list = True
                    meta_list_indent = indent
                elif rest.startswith("[") and rest.endswith("]"):
                    inner = rest[1:-1].strip()
                    if inner:
                        for item in inner.split(","):
                            tok = _strip_yaml_quotes(item)
                            if tok:
                                out.append((meta_scope, tok))
                else:
                    out.append((meta_scope, _strip_yaml_quotes(rest)))
    return out


def expanded_defaults(decls: list[tuple[str, str]], data: dict) -> dict[str, list[str]]:
    """What FeS2 expands `types.<name>.meta_fields: defaults` to, from its own `schema` answer."""
    types: dict[str, dict] = {}
    for kb in data.get("kbs") or []:
        types.update(kb.get("types") or {})
    names = [scope.split(".", 1)[1] for scope, decl in decls if decl == "defaults" and scope != "kb"]
    return {name: list(types.get(name, {}).get("meta_fields") or []) for name in names}


def _refused_map_from_schema(data: dict) -> dict[tuple[str, str], str]:
    refused: dict[tuple[str, str], str] = {}
    for kb in data.get("kbs") or []:
        for item in kb.get("refused_meta_fields") or []:
            scope = item.get("scope")
            decl = item.get("declaration")
            reason = item.get("reason") or "refused"
            if isinstance(scope, str) and isinstance(decl, str):
                refused[(scope, decl)] = reason
    return refused


def check_single_declaration(kb_dir: str, scope: str, decl: str) -> str | dict:
    """Ask `fes schema` whether FeS2 accepts or refuses one (scope, decl) pair."""
    state = state_dir(kb_dir)
    probe = state / "decl-probe"
    if probe.exists():
        shutil.rmtree(probe)
    probe.mkdir(parents=True, exist_ok=True)
    decl_yaml = json.dumps(decl)
    if scope == "kb":
        if decl == "defaults":
            yaml_text = "name: decl-probe\nmeta_fields: defaults\ntypes:\n  note:\n    fields: {}\n"
        else:
            yaml_text = f"name: decl-probe\nmeta_fields:\n  - {decl_yaml}\ntypes:\n  note:\n    fields: {{}}\n"
    else:
        tname = scope.split(".", 1)[1]
        if decl == "defaults":
            yaml_text = f"name: decl-probe\ntypes:\n  {tname}:\n    fields: {{}}\n    meta_fields: defaults\n"
        else:
            yaml_text = f"name: decl-probe\ntypes:\n  {tname}:\n    fields: {{}}\n    meta_fields:\n      - {decl_yaml}\n"
    (probe / "kb.yaml").write_text(yaml_text, encoding="utf-8")
    code, data = run_fes(str(probe), "schema", ok=(0, 1, 2, 3, 4, 5))
    if code == 0 and "error" not in data:
        refused = _refused_map_from_schema(data)
        if (scope, decl) in refused:
            return {"refused": refused[(scope, decl)]}
        if refused:
            return {"refused": next(iter(refused.values()))}
        return "accepted"
    err = data.get("error", {})
    return {"refused": err.get("message") or str(data)}


def cmd_declarations(kb_dir: str) -> dict:
    kb_yaml = Path(kb_dir) / "kb.yaml"
    decls = parse_kb_yaml_declarations(kb_yaml)
    if not decls:
        return {"declarations": []}
    # Fast path: `fes schema` tolerates refused `meta_fields` declarations and reports them
    # in `kbs[].refused_meta_fields`, so a single call answers both accepted and refused items.
    code, data = run_fes(kb_dir, "schema", ok=(0, 1, 2, 3, 4, 5))
    out: list[dict] = []
    if code == 0 and "error" not in data:
        refused = _refused_map_from_schema(data)
        for scope, decl in decls:
            if (scope, decl) in refused:
                out.append({"scope": scope, "declaration": decl, "answer": {"refused": refused[(scope, decl)]}})
            else:
                out.append({"scope": scope, "declaration": decl, "answer": "accepted"})
        answer: dict = {"declarations": out}
        defaults = expanded_defaults(decls, data)
        if defaults:
            answer["defaults"] = defaults
        return answer
    # Otherwise ask FeS2 about each declaration individually so accepted vs refused stays exact.
    for scope, decl in decls:
        answer = check_single_declaration(kb_dir, scope, decl)
        out.append({"scope": scope, "declaration": decl, "answer": answer})
    return {"declarations": out}


def main(argv: list[str]) -> int:
    if len(argv) < 2 or argv[0] not in ("list", "read", "declarations", "pin"):
        print(
            "usage: conformance-adapter.py list|declarations|pin <kb-dir> | read <kb-dir> <path>",
            file=sys.stderr,
        )
        return 2
    cmd = argv[0]
    try:
        if cmd == "list":
            result = cmd_list(argv[1])
        elif cmd == "declarations":
            result = cmd_declarations(argv[1])
        elif cmd == "pin":
            result = cmd_pin(argv[1])
        else:
            if len(argv) < 3:
                print("usage: conformance-adapter.py read <kb-dir> <path>", file=sys.stderr)
                return 2
            result = cmd_read(argv[1], argv[2])
    except CliError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    print(json.dumps(result, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
