#!/usr/bin/env python3
"""Standalone zero-dependency legacy v1 cleanup utilities for FeS2.

Subcommands:
  pin-ids                 Pin missing `id:` fields and align mixed-case/alias wikilinks
                          to canonical lowercased/pinned IDs.
  qualify-cross-kb-links  Rewrite unambiguous bare `[[slug]]` cross-KB wikilinks to
                          `[[target-kb:slug]]` (skipping code fences and inline code).
  propose-meta-fields     Scan a KB corpus and emit a suggested ADR-0055 `meta_fields:`
                          YAML snippet for `kb.yaml` (excluding the ADR-0055 never-meta keys).
"""

from __future__ import annotations

import argparse
import collections
import difflib
import fnmatch
import json
import os
import pathlib
import re
import shutil
import sys
import tempfile
import tomllib
from typing import Any, Callable

def _load_meta_lists() -> tuple[frozenset[str], frozenset[str], frozenset[str]]:
    """Load ADR-0055 never-meta and closed split lists from Pyrite's single-copy meta-lists.json."""
    fallback_never = frozenset(
        {
            "id",
            "type",
            "title",
            "body",
            "links",
            "tags",
            "date",
            "status",
            "summary",
            "sources",
            "claims",
            "corrections",
            "aliases",
            "assignee",
            "assigned_at",
            "lifecycle",
            "_schema_version",
        }
    )
    fallback_sources = frozenset(
        {"verified", "verified_date", "verified_by", "archive_url", "confidence"}
    )
    fallback_claims = frozenset(
        {"outcome", "checked", "read", "found_by", "verified_by"}
    )
    meta_lists_path = (
        pathlib.Path(__file__).resolve().parent.parent
        / "tests"
        / "conformance"
        / "pyrite"
        / "meta-lists.json"
    )
    if not meta_lists_path.is_file():
        return fallback_never, fallback_sources, fallback_claims
    data = json.loads(meta_lists_path.read_text(encoding="utf-8"))
    splits = data.get("split_lists", {})
    return (
        frozenset(data["never_meta"]),
        frozenset(splits["sources"]),
        frozenset(splits["claims"]),
    )


# Exact ADR-0055 never-meta and closed split lists (loaded from tests/conformance/pyrite/meta-lists.json).
NEVER_META_FIELDS, SOURCES_CLOSED_SPLIT_KEYS, CLAIMS_CLOSED_SPLIT_KEYS = _load_meta_lists()

KNOWN_EDITORIAL_META_KEYS: frozenset[str] = frozenset(
    {
        "work_log",
        "revision_log",
        "pass_log",
        "fact_check_log",
        "drafter_log",
        "manuscript_review",
        "publish_audit",
        "editorial_notes",
        "qa_notes",
        "verification",
        "verification_log",
        "verified",
        "verified_at",
        "last_verified",
        "updates",
        "fact_check",
        "review_notes",
        "proof_documents",
    }
)

MAX_ENTRY_ID_LEN = 180
UTF8_BOM = b"\xef\xbb\xbf"
EMPTY_YAML_SCALARS = frozenset({"", "null", "~", "[]", "{}"})
ASSET_EXTENSIONS: frozenset[str] = frozenset(
    {
        ".png",
        ".jpg",
        ".jpeg",
        ".gif",
        ".webp",
        ".svg",
        ".pdf",
        ".mp4",
        ".mp3",
        ".wav",
        ".mov",
        ".webm",
        ".avif",
        ".ico",
        ".bmp",
        ".tiff",
        ".tif",
        ".csv",
        ".xlsx",
        ".zip",
    }
)
WIKILINK_RE = re.compile(r"(!?)\[\[([^\[\]\r\n]+?)\]\]")
TOP_KEY_RE = re.compile(r"^([A-Za-z0-9_.-]+)\s*:(.*)$")
ID_LINE_RE = re.compile(r"^id\s*:(.*)$")


def fold_key(key: str) -> str:
    folded = key.strip().lower()
    if folded.startswith("metadata."):
        folded = folded[len("metadata.") :]
    return folded.replace("-", "_")


def slugify(raw: str) -> str:
    out: list[str] = []
    prev_dash = False
    for ch in raw.strip():
        low = ch.lower()
        if ("a" <= low <= "z") or ("0" <= low <= "9"):
            out.append(low)
            prev_dash = False
        elif out and not prev_dash:
            out.append("-")
            prev_dash = True
    slug = "".join(out).rstrip("-")[:MAX_ENTRY_ID_LEN].rstrip("-")
    return slug or "entry"


def slugify_path(rel_posix: str) -> str:
    stem_path = rel_posix[:-3] if rel_posix.lower().endswith(".md") else rel_posix
    parts = [slugify(seg) for seg in stem_path.split("/") if seg.strip()]
    joined = "/".join(parts)[:MAX_ENTRY_ID_LEN].rstrip("/")
    return joined or "entry"


def path_id(rel_posix: str) -> str:
    """The id fes gives a file with no `id:`: its path as written, letter case included.

    Only a segment that cannot be an id, such as one with a space, or that a link could not
    name, such as one with `:`, is slugified (`EntryId::from_rel_path`).
    """
    stem_path = rel_posix[:-3] if rel_posix.lower().endswith(".md") else rel_posix
    parts: list[str] = []
    for seg in stem_path.split("/"):
        legal = not seg.startswith(".") and ".." not in seg and "\\" not in seg
        legal = legal and not any(ch in ":#^|[]`" for ch in seg)
        if legal and seg and not any(ch.isspace() or not ch.isprintable() for ch in seg):
            parts.append(seg)
        elif seg.strip():
            parts.append(slugify(seg))
    return "/".join(parts) or "entry"


def yaml_id_scalar(entry_id: str) -> str:
    """`entry_id` as a YAML scalar, quoted only when a plain one would not read back as itself."""
    plain = re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._/-]*", entry_id)
    if plain and entry_id.lower() not in ("true", "false", "null", "yes", "no", "on", "off"):
        return entry_id
    return "'" + entry_id.replace("'", "''") + "'"


def unquote_yaml_scalar(raw_rhs: str) -> str:
    val = raw_rhs.strip()
    if not val:
        return ""
    if val[0] in ("'", '"'):
        q = val[0]
        end = 1
        escaped = False
        while end < len(val):
            ch = val[end]
            if q == '"' and ch == "\\" and not escaped:
                escaped = True
                end += 1
                continue
            if ch == q and not escaped:
                return val[1:end].strip()
            escaped = False
            end += 1
        return val[1:].strip()
    # Strip trailing YAML comment ` # ...`
    comment_idx = val.find(" #")
    if comment_idx != -1:
        val = val[:comment_idx].strip()
    elif val.startswith("#"):
        return ""
    return val.strip()


def split_frontmatter(raw: bytes) -> tuple[bool, bytes, str | None, str, str]:
    """Return (has_bom, nl_bytes, fm_text_or_none, close_fence_line, body_text)."""
    has_bom = raw.startswith(UTF8_BOM)
    payload = raw[3:] if has_bom else raw
    text = payload.decode("utf-8")
    nl = "\r\n" if "\r\n" in text else "\n"
    if text.startswith("---\r\n"):
        open_len = 5
        nl = "\r\n"
    elif text.startswith("---\n"):
        open_len = 4
        nl = "\n"
    else:
        return has_bom, nl.encode("ascii"), None, "", text

    rest = text[open_len:]
    if rest.startswith("---\r\n"):
        return has_bom, b"\r\n", "", "---\r\n", rest[5:]
    if rest.startswith("---\n"):
        return has_bom, b"\n", "", "---\n", rest[4:]
    if rest == "---":
        return has_bom, nl.encode("ascii"), "", "---", ""

    pos = 0
    while pos < len(rest):
        nl_idx = rest.find("\n", pos)
        if nl_idx == -1:
            break
        after = rest[nl_idx + 1 :]
        fm_end = nl_idx - 1 if nl_idx > 0 and rest[nl_idx - 1] == "\r" else nl_idx
        if after.startswith("---\r\n"):
            return has_bom, nl.encode("ascii"), rest[:fm_end], "---\r\n", after[5:]
        if after.startswith("---\n"):
            return has_bom, nl.encode("ascii"), rest[:fm_end], "---\n", after[4:]
        if after == "---":
            return has_bom, nl.encode("ascii"), rest[:fm_end], "---", ""
        pos = nl_idx + 1

    return has_bom, nl.encode("ascii"), None, "", text


def parse_frontmatter_summary(fm_text: str | None) -> dict[str, Any]:
    """Zero-dependency frontmatter parser extracting top-level keys, scalar values, and list subkeys."""
    result: dict[str, Any] = {
        "keys": [],
        "scalars": {},
        "list_subkeys": collections.defaultdict(set),
    }
    if not fm_text:
        return result

    current_top: str | None = None
    for line in fm_text.splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        indent = len(line) - len(line.lstrip(" "))
        if indent == 0:
            m = TOP_KEY_RE.match(line)
            if m:
                key = m.group(1)
                rhs = unquote_yaml_scalar(m.group(2))
                current_top = key
                if key not in result["keys"]:
                    result["keys"].append(key)
                if rhs.lower() not in EMPTY_YAML_SCALARS:
                    result["scalars"][key] = rhs
            else:
                current_top = None
        elif current_top is not None:
            stripped = line.lstrip(" ")
            if stripped.startswith("- "):
                stripped = stripped[2:].lstrip(" ")
            sub_m = TOP_KEY_RE.match(stripped)
            if sub_m:
                result["list_subkeys"][current_top].add(sub_m.group(1))
    return result


def parse_kb_yaml_ignore_globs(kb_dir: pathlib.Path) -> list[str]:
    kb_yaml = kb_dir / "kb.yaml"
    if not kb_yaml.is_file():
        return []
    globs: list[str] = []
    in_ignore = False
    for line in kb_yaml.read_text(encoding="utf-8", errors="replace").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        indent = len(line) - len(line.lstrip(" "))
        if indent == 0:
            in_ignore = line.startswith("ignore_globs:")
            if in_ignore:
                rhs = line.split(":", 1)[1].strip()
                if rhs.startswith("[") and rhs.endswith("]"):
                    for part in rhs[1:-1].split(","):
                        pat = unquote_yaml_scalar(part)
                        if pat:
                            globs.append(pat)
                    in_ignore = False
        elif in_ignore:
            stripped = line.strip()
            if stripped.startswith("- "):
                pat = unquote_yaml_scalar(stripped[2:])
                if pat:
                    globs.append(pat)
    return globs


def parse_kb_yaml_name(kb_dir: pathlib.Path) -> str:
    kb_yaml = kb_dir / "kb.yaml"
    if kb_yaml.is_file():
        for line in kb_yaml.read_text(encoding="utf-8", errors="replace").splitlines():
            if not line.startswith(" ") and line.startswith("name:"):
                val = unquote_yaml_scalar(line.split(":", 1)[1])
                if val:
                    return val
    return slugify(kb_dir.resolve().name)


def matches_ignore_globs(rel_posix: str, globs: list[str]) -> bool:
    for pat in globs:
        norm = pat.rstrip("/")
        if pat.endswith("/") and (rel_posix == norm or rel_posix.startswith(norm + "/")):
            return True
        if fnmatch.fnmatch(rel_posix, pat):
            return True
        if pat.startswith("**/") and fnmatch.fnmatch(rel_posix, pat[3:]):
            return True
        if pat.endswith("/**"):
            prefix = pat[:-3]
            if rel_posix == prefix or rel_posix.startswith(prefix + "/"):
                return True
    return False


def collect_markdown_files(kb_dir: pathlib.Path, ignore_globs: list[str]) -> list[pathlib.Path]:
    canon_root = kb_dir.resolve()
    out: list[pathlib.Path] = []

    def walk(cur: pathlib.Path) -> None:
        for child in sorted(cur.iterdir(), key=lambda p: p.name):
            if child.name.startswith("."):
                continue
            if child.is_symlink():
                try:
                    resolved = child.resolve(strict=True)
                    resolved.relative_to(canon_root)
                except (OSError, ValueError) as exc:
                    raise ValueError(
                        f"refusing symlink escaping source root: {child}"
                    ) from exc
                continue
            rel = child.relative_to(kb_dir)
            rel_posix = rel.as_posix()
            if child.is_dir():
                if child.name.lower() == "_templates":
                    continue
                if matches_ignore_globs(rel_posix, ignore_globs) or matches_ignore_globs(
                    rel_posix + "/", ignore_globs
                ):
                    continue
                walk(child)
            elif child.is_file() and child.suffix.lower() == ".md":
                if child.name.lower() == "readme.md":
                    continue
                if matches_ignore_globs(rel_posix, ignore_globs):
                    continue
                out.append(rel)

    walk(kb_dir)
    return out


def discover_kbs(source: pathlib.Path) -> list[tuple[str, pathlib.Path, pathlib.Path]]:
    """Return list of (kb_name, rel_dir, kb_abs_dir)."""
    canon_src = source.resolve()
    lib_toml = source / ".fes2-library.toml"
    if lib_toml.is_file():
        data = tomllib.loads(lib_toml.read_text(encoding="utf-8"))
        kbs_tbl = data.get("kbs") or {}
        found: list[tuple[str, pathlib.Path, pathlib.Path]] = []
        for kb_key in sorted(kbs_tbl):
            entry = kbs_tbl[kb_key]
            rel_str = entry if isinstance(entry, str) else entry.get("path", kb_key)
            rel_path = pathlib.Path(rel_str)
            if rel_path.is_absolute() or ".." in rel_path.parts:
                raise ValueError(f"KB '{kb_key}' path '{rel_str}' escapes library root")
            kb_abs = (source / rel_path).resolve()
            kb_abs.relative_to(canon_src)
            if kb_abs.is_dir():
                found.append((kb_key, rel_path, kb_abs))
        return found

    if (source / "kb.yaml").is_file():
        return [(parse_kb_yaml_name(source), pathlib.Path(), source)]

    sub_kbs: list[tuple[str, pathlib.Path, pathlib.Path]] = []
    for child in sorted(source.iterdir(), key=lambda p: p.name):
        if child.name.startswith(".") or not child.is_dir() or child.is_symlink():
            continue
        if (child / "kb.yaml").is_file():
            sub_kbs.append((parse_kb_yaml_name(child), pathlib.Path(child.name), child))
    if sub_kbs:
        return sub_kbs

    return [(parse_kb_yaml_name(source), pathlib.Path(), source)]


def atomic_write_bytes(path: pathlib.Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(dir=str(path.parent), prefix=".fes2-legacy-")
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(tmp_name, path)
    except Exception:
        try:
            os.unlink(tmp_name)
        except OSError:
            pass
        raise


def is_transient_kb_file(rel_root: pathlib.Path, filename: str) -> bool:
    if filename.startswith(".fes2-legacy-"):
        return True
    parts = rel_root.parts
    if parts and parts[0] == ".kb":
        if filename == ".write.lock" or filename.startswith(".tmp") or filename.endswith(".tmp"):
            return True
    return False


def copy_tree_safe(src: pathlib.Path, dst: pathlib.Path) -> None:
    if dst.is_symlink():
        raise ValueError(f"refusing symlink destination '{dst}'")
    canon_src = src.resolve()
    canon_dst = dst.resolve()
    try:
        canon_dst.relative_to(canon_src)
        raise ValueError(f"--out directory '{dst}' cannot be nested inside source '{src}'")
    except ValueError as exc:
        if "cannot be nested" in str(exc):
            raise
    if dst.exists() and any(dst.iterdir()):
        raise ValueError(f"destination directory '{dst}' already exists and is non-empty")
    dst.mkdir(parents=True, exist_ok=True)
    for root, dirs, files in os.walk(src):
        root_path = pathlib.Path(root)
        rel_root = root_path.relative_to(src)
        kept_dirs: list[str] = []
        for d in sorted(dirs):
            if d == ".git":
                continue
            p = root_path / d
            if p.is_symlink():
                try:
                    resolved = p.resolve(strict=True)
                    resolved.relative_to(canon_src)
                except (OSError, ValueError) as exc:
                    raise ValueError(
                        f"refusing symlink escaping source root: {p}"
                    ) from exc
                continue
            (dst / rel_root / d).mkdir(parents=True, exist_ok=True)
            kept_dirs.append(d)
        dirs[:] = kept_dirs
        for f in sorted(files):
            if is_transient_kb_file(rel_root, f):
                continue
            p = root_path / f
            if p.is_symlink():
                try:
                    resolved = p.resolve(strict=True)
                    resolved.relative_to(canon_src)
                except (OSError, ValueError) as exc:
                    raise ValueError(
                        f"refusing symlink escaping source root: {p}"
                    ) from exc
                continue
            target = dst / rel_root / f
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(p, target)


def rewrite_line_outside_code_spans(
    line: str, rewrite_fn: Callable[[str], str]
) -> str:
    """Apply `rewrite_fn` outside CommonMark inline backtick code spans (exact run length)."""
    out: list[str] = []
    i = 0
    n = len(line)
    plain_start = 0
    while i < n:
        if line[i] == "`":
            run_end = i
            while run_end < n and line[run_end] == "`":
                run_end += 1
            run_len = run_end - i
            j = run_end
            matched_end = -1
            while j < n:
                if line[j] == "`":
                    k = j
                    while k < n and line[k] == "`":
                        k += 1
                    if (k - j) == run_len:
                        matched_end = k
                        break
                    j = k
                else:
                    j += 1
            if matched_end != -1:
                if plain_start < i:
                    out.append(rewrite_fn(line[plain_start:i]))
                out.append(line[i:matched_end])
                i = matched_end
                plain_start = i
                continue
            i = run_end
        else:
            i += 1
    if plain_start < n:
        out.append(rewrite_fn(line[plain_start:]))
    return "".join(out)


def is_asset_embed_target(inner: str) -> bool:
    _, bare_target, _ = split_wikilink_inner(inner)
    clean = bare_target.strip()
    if not clean:
        return False
    return pathlib.Path(clean).suffix.lower() in ASSET_EXTENSIONS


def rewrite_body_wikilinks(
    body: str, link_rewriter: Callable[[str], str]
) -> str:
    """Rewrite `[[...]]` and entry transclusions `![[...]]` outside code and escapes."""
    lines = body.splitlines(keepends=True)
    out: list[str] = []
    fence_char: str | None = None
    fence_len = 0

    for line in lines:
        stripped = line.lstrip(" ")
        leading_spaces = len(line) - len(stripped)
        if fence_char is None:
            if leading_spaces <= 3 and (
                stripped.startswith("```") or stripped.startswith("~~~")
            ):
                ch = stripped[0]
                run = 0
                while run < len(stripped) and stripped[run] == ch:
                    run += 1
                fence_char = ch
                fence_len = run
                out.append(line)
                continue
        else:
            if leading_spaces <= 3 and stripped.startswith(fence_char * fence_len):
                rest = stripped.lstrip(fence_char).strip()
                if not rest:
                    fence_char = None
                    fence_len = 0
            out.append(line)
            continue

        def replace_in_segment(seg: str) -> str:
            def _sub(m: re.Match[str]) -> str:
                # Skip backslash-escaped `\[[...]]` or `\![[...]]` (odd run of preceding `\`)
                pos = m.start() - 1
                bs = 0
                while pos >= 0 and seg[pos] == "\\":
                    bs += 1
                    pos -= 1
                if bs % 2 == 1:
                    return m.group(0)
                bang, inner = m.group(1), m.group(2)
                if bang and is_asset_embed_target(inner):
                    return m.group(0)
                return f"{bang}[[{link_rewriter(inner)}]]"

            return WIKILINK_RE.sub(_sub, seg)

        out.append(rewrite_line_outside_code_spans(line, replace_in_segment))
    return "".join(out)


def split_wikilink_inner(inner: str) -> tuple[str | None, str, str]:
    """Split `kb:target#heading^blk|alias` into (opt_kb, bare_target, suffix)."""
    alias_idx = inner.find("|")
    before_alias = inner if alias_idx == -1 else inner[:alias_idx]
    alias_part = "" if alias_idx == -1 else inner[alias_idx:]

    anchor_idx = -1
    for sep in ("#", "^"):
        idx = before_alias.find(sep)
        if idx != -1 and (anchor_idx == -1 or idx < anchor_idx):
            anchor_idx = idx
    if anchor_idx == -1:
        raw_ref = before_alias
        anchor_part = ""
    else:
        raw_ref = before_alias[:anchor_idx]
        anchor_part = before_alias[anchor_idx:]

    suffix = anchor_part + alias_part
    raw_ref_stripped = raw_ref.strip()
    if ":" in raw_ref_stripped:
        kb_part, target_part = raw_ref_stripped.split(":", 1)
        if kb_part and not ("/" in kb_part or " " in kb_part):
            return kb_part, target_part, suffix
    return None, raw_ref_stripped, suffix


def extract_first_h1(body: str) -> str | None:
    for line in body.splitlines():
        s = line.strip()
        if s.startswith("# ") and len(s) > 2:
            return s[2:].strip()
    return None


def allocate_unique_id(base: str, used_lower: set[str]) -> str:
    cand = base
    if cand.lower() not in used_lower:
        used_lower.add(cand.lower())
        return cand
    idx = 2
    while True:
        tag = f"-{idx}"
        prefix = base[: max(1, MAX_ENTRY_ID_LEN - len(tag))].rstrip("/")
        numbered = f"{prefix}{tag}"
        if numbered.lower() not in used_lower:
            used_lower.add(numbered.lower())
            return numbered
        idx += 1


def derive_pin_id(
    rel: pathlib.Path,
    strategy: str,
    fm_scalars: dict[str, str],
    body: str,
    used_lower: set[str],
) -> str:
    rel_posix = rel.as_posix()
    stem = rel.stem
    if strategy == "path":
        base = path_id(rel_posix)
        return allocate_unique_id(base, used_lower)
    if strategy == "title-slug":
        title = fm_scalars.get("title") or extract_first_h1(body) or stem
        return allocate_unique_id(slugify(title), used_lower)
    # Default: stem (fallback to path on collision, then numeric suffix)
    stem_cand = slugify(stem)
    if stem_cand.lower() not in used_lower:
        used_lower.add(stem_cand.lower())
        return stem_cand
    path_cand = slugify_path(rel_posix)
    return allocate_unique_id(path_cand, used_lower)


def pin_id_in_bytes(raw: bytes, assigned_id: str) -> bytes:
    """Insert or replace missing/empty `id:` while preserving BOM, CRLF, comments, and body."""
    has_bom, nl_bytes, fm_text, close_fence, body = split_frontmatter(raw)
    nl = nl_bytes.decode("ascii")
    bom = UTF8_BOM if has_bom else b""
    if fm_text is None:
        new_text = f"---{nl}id: {yaml_id_scalar(assigned_id)}{nl}---{nl}{nl}{body}"
        return bom + new_text.encode("utf-8")

    lines = fm_text.splitlines()
    replaced = False
    new_lines: list[str] = []
    for line in lines:
        if not replaced and not line.startswith(" ") and ID_LINE_RE.match(line):
            new_lines.append(f"id: {yaml_id_scalar(assigned_id)}")
            replaced = True
        else:
            new_lines.append(line)
    if not replaced:
        new_lines.insert(0, f"id: {yaml_id_scalar(assigned_id)}")

    joined_fm = nl.join(new_lines)
    new_text = f"---{nl}{joined_fm}{nl}{close_fence}{body}"
    return bom + new_text.encode("utf-8")


def reassemble_with_new_body(raw: bytes, new_body: str) -> bytes:
    has_bom, nl_bytes, fm_text, close_fence, _ = split_frontmatter(raw)
    nl = nl_bytes.decode("ascii")
    bom = UTF8_BOM if has_bom else b""
    if fm_text is None:
        return bom + new_body.encode("utf-8")
    if fm_text == "":
        return bom + f"---{nl}{close_fence}{new_body}".encode("utf-8")
    return bom + f"---{nl}{fm_text}{nl}{close_fence}{new_body}".encode("utf-8")


def cmd_pin_ids(args: argparse.Namespace) -> dict[str, Any]:
    source = pathlib.Path(args.source)
    if not source.is_dir():
        raise ValueError(f"source directory does not exist: {source}")
    if args.in_place and args.out:
        raise ValueError("--in-place and --out cannot be used together")
    if not args.dry_run and not args.in_place and not args.out:
        raise ValueError("pin-ids requires --dry-run, --out <dir>, or --in-place")

    kbs = discover_kbs(source)
    multi_kb = len(kbs) > 1 or (source / ".fes2-library.toml").is_file()

    # Pass 1: discover files, collect existing IDs, pin missing IDs, build alias -> canonical map.
    kb_files: dict[str, list[dict[str, Any]]] = {}
    kb_exact_map: dict[str, dict[str, str]] = {}
    kb_alias_map: dict[str, dict[str, str | None]] = {}
    ids_pinned = 0
    ids_preserved = 0
    id_changes: list[dict[str, str]] = []

    for kb_name, rel_dir, kb_abs in kbs:
        ignore_globs = parse_kb_yaml_ignore_globs(kb_abs)
        md_files = collect_markdown_files(kb_abs, ignore_globs)
        used_lower: set[str] = set()
        scanned: list[dict[str, Any]] = []

        for rel in md_files:
            raw = (kb_abs / rel).read_bytes()
            _, _, fm_text, _, body = split_frontmatter(raw)
            summary = parse_frontmatter_summary(fm_text)
            existing_id = summary["scalars"].get("id")
            if existing_id:
                used_lower.add(existing_id.lower())
            scanned.append(
                {
                    "rel": rel,
                    "raw": raw,
                    "current": raw,
                    "summary": summary,
                    "body": body,
                    "existing_id": existing_id,
                }
            )

        exact_map: dict[str, str] = {}
        alias_map: dict[str, str | None] = {}

        def register_alias(key: str, canonical: str) -> None:
            if key not in alias_map:
                alias_map[key] = canonical
            elif alias_map[key] != canonical:
                alias_map[key] = None  # Ambiguous across multiple entries

        for item in scanned:
            rel: pathlib.Path = item["rel"]
            rel_posix = rel.as_posix()
            rel_no_ext = rel_posix[:-3] if rel_posix.lower().endswith(".md") else rel_posix
            if item["existing_id"]:
                canonical_id = item["existing_id"]
                ids_preserved += 1
            else:
                canonical_id = derive_pin_id(
                    rel,
                    args.id_strategy,
                    item["summary"]["scalars"],
                    item["body"],
                    used_lower,
                )
                item["current"] = pin_id_in_bytes(item["raw"], canonical_id)
                ids_pinned += 1
                derived = slugify_path(rel_posix)
                if canonical_id != derived:
                    id_changes.append(
                        {
                            "kb": kb_name,
                            "path": rel_posix,
                            "derived_id": derived,
                            "pinned_id": canonical_id,
                        }
                    )
            item["id"] = canonical_id
            exact_map[canonical_id.lower()] = canonical_id
            register_alias(rel_no_ext.lower(), canonical_id)
            register_alias(rel.stem.lower(), canonical_id)

        kb_files[kb_name] = scanned
        kb_exact_map[kb_name] = exact_map
        kb_alias_map[kb_name] = alias_map

    # Pass 2: rewrite mixed-case / pre-pinning wikilinks to match canonical lowercased/pinned IDs.
    links_rewritten = 0
    rewritten_links: list[dict[str, str]] = []
    diffs: list[str] = []
    files_changed = 0

    for kb_name, rel_dir, kb_abs in kbs:
        for item in kb_files[kb_name]:
            _, _, _, _, body = split_frontmatter(item["current"])

            def rewrite_one(inner: str) -> str:
                nonlocal links_rewritten
                opt_kb, bare_target, suffix = split_wikilink_inner(inner)
                target_kb = opt_kb if opt_kb is not None else kb_name
                exact = kb_exact_map.get(target_kb)
                aliases = kb_alias_map.get(target_kb)
                if not exact and not aliases:
                    return inner
                clean = (
                    bare_target[:-3]
                    if bare_target.lower().endswith(".md")
                    else bare_target
                ).strip()
                if not clean:
                    return inner
                key = clean.lower()
                canonical = exact.get(key) if exact else None
                if canonical is None and aliases is not None:
                    canonical = aliases.get(key)
                if canonical is None and "/" in clean:
                    base_key = clean.rsplit("/", 1)[1].lower()
                    canonical = exact.get(base_key) if exact else None
                    if canonical is None and aliases is not None:
                        canonical = aliases.get(base_key)
                if canonical is None or clean == canonical:
                    return inner
                new_inner = (
                    f"{opt_kb}:{canonical}{suffix}"
                    if opt_kb is not None
                    else f"{canonical}{suffix}"
                )
                if new_inner != inner:
                    links_rewritten += 1
                    rewritten_links.append(
                        {
                            "kb": kb_name,
                            "path": item["rel"].as_posix(),
                            "from": inner,
                            "to": new_inner,
                        }
                    )
                return new_inner

            new_body = rewrite_body_wikilinks(body, rewrite_one)
            if new_body != body:
                item["current"] = reassemble_with_new_body(item["current"], new_body)

            if item["current"] != item["raw"]:
                files_changed += 1
                if args.dry_run:
                    label = (
                        f"{kb_name}/{item['rel'].as_posix()}"
                        if multi_kb
                        else item["rel"].as_posix()
                    )
                    diff = "".join(
                        difflib.unified_diff(
                            item["raw"].decode("utf-8").splitlines(keepends=True),
                            item["current"].decode("utf-8").splitlines(keepends=True),
                            fromfile=f"a/{label}",
                            tofile=f"b/{label}",
                        )
                    )
                    diffs.append(diff)

    if not args.dry_run:
        if args.out:
            out_root = pathlib.Path(args.out)
            copy_tree_safe(source, out_root)
            for kb_name, rel_dir, _ in kbs:
                dest_kb = out_root / rel_dir if str(rel_dir) != "." else out_root
                for item in kb_files[kb_name]:
                    if item["current"] != item["raw"]:
                        atomic_write_bytes(dest_kb / item["rel"], item["current"])
        else:
            for kb_name, _, kb_abs in kbs:
                for item in kb_files[kb_name]:
                    if item["current"] != item["raw"]:
                        atomic_write_bytes(kb_abs / item["rel"], item["current"])

    return {
        "command": "pin-ids",
        "source": str(source),
        "output_dir": args.out,
        "dry_run": args.dry_run,
        "in_place": args.in_place,
        "id_strategy": args.id_strategy,
        "ids_pinned": ids_pinned,
        "ids_preserved": ids_preserved,
        "links_rewritten": links_rewritten,
        "files_changed": files_changed,
        "id_changes": id_changes,
        "rewritten_links": rewritten_links,
        "diffs": diffs,
    }


def cmd_qualify_cross_kb_links(args: argparse.Namespace) -> dict[str, Any]:
    source = pathlib.Path(args.library_root)
    if not source.is_dir():
        raise ValueError(f"library root does not exist: {source}")
    if args.in_place and args.out:
        raise ValueError("--in-place and --out cannot be used together")
    if not args.dry_run and not args.in_place and not args.out:
        raise ValueError(
            "qualify-cross-kb-links requires --dry-run, --out <dir>, or --in-place"
        )

    kbs = discover_kbs(source)
    multi_kb = len(kbs) > 1 or (source / ".fes2-library.toml").is_file()

    kb_entries: dict[str, list[dict[str, Any]]] = {}
    kb_lookup: dict[str, dict[str, str]] = {}

    for kb_name, rel_dir, kb_abs in kbs:
        ignore_globs = parse_kb_yaml_ignore_globs(kb_abs)
        md_files = collect_markdown_files(kb_abs, ignore_globs)
        lookup: dict[str, str] = {}
        entries: list[dict[str, Any]] = []
        for rel in md_files:
            raw = (kb_abs / rel).read_bytes()
            _, _, fm_text, _, body = split_frontmatter(raw)
            summary = parse_frontmatter_summary(fm_text)
            rel_posix = rel.as_posix()
            rel_no_ext = rel_posix[:-3] if rel_posix.lower().endswith(".md") else rel_posix
            eid = summary["scalars"].get("id") or slugify_path(rel_posix)
            lookup[eid] = eid
            lookup.setdefault(eid.lower(), eid)
            lookup.setdefault(rel_no_ext, eid)
            lookup.setdefault(rel_no_ext.lower(), eid)
            entries.append({"rel": rel, "raw": raw, "current": raw, "body": body})
        kb_entries[kb_name] = entries
        kb_lookup[kb_name] = lookup

    def resolve_in_kb(kb_name: str, raw_target: str) -> str | None:
        clean = (
            raw_target[:-3] if raw_target.lower().endswith(".md") else raw_target
        ).strip()
        if not clean:
            return None
        tbl = kb_lookup[kb_name]
        found = tbl.get(clean) or tbl.get(clean.lower())
        if found:
            return found
        if "/" in clean:
            base = clean.rsplit("/", 1)[1]
            return tbl.get(base) or tbl.get(base.lower())
        return None

    links_qualified = 0
    links_ambiguous_skipped = 0
    links_missing_skipped = 0
    qualified_links: list[dict[str, str]] = []
    diffs: list[str] = []
    files_changed = 0

    for kb_name, rel_dir, kb_abs in kbs:
        for item in kb_entries[kb_name]:
            body = item["body"]

            def qualify_one(inner: str) -> str:
                nonlocal links_qualified, links_ambiguous_skipped, links_missing_skipped
                opt_kb, bare_target, suffix = split_wikilink_inner(inner)
                if opt_kb is not None:
                    return inner
                if resolve_in_kb(kb_name, bare_target) is not None:
                    return inner
                matches: list[tuple[str, str]] = []
                for other_kb in sorted(kb_lookup):
                    if other_kb == kb_name:
                        continue
                    resolved = resolve_in_kb(other_kb, bare_target)
                    if resolved is not None:
                        matches.append((other_kb, resolved))
                if len(matches) == 1:
                    target_kb, target_id = matches[0]
                    new_inner = f"{target_kb}:{target_id}{suffix}"
                    links_qualified += 1
                    qualified_links.append(
                        {
                            "kb": kb_name,
                            "path": item["rel"].as_posix(),
                            "from": inner,
                            "to": new_inner,
                        }
                    )
                    return new_inner
                if len(matches) > 1:
                    links_ambiguous_skipped += 1
                else:
                    links_missing_skipped += 1
                return inner

            new_body = rewrite_body_wikilinks(body, qualify_one)
            if new_body != body:
                item["current"] = reassemble_with_new_body(item["raw"], new_body)
                files_changed += 1
                if args.dry_run:
                    label = (
                        f"{kb_name}/{item['rel'].as_posix()}"
                        if multi_kb
                        else item["rel"].as_posix()
                    )
                    diffs.append(
                        "".join(
                            difflib.unified_diff(
                                item["raw"].decode("utf-8").splitlines(keepends=True),
                                item["current"].decode("utf-8").splitlines(keepends=True),
                                fromfile=f"a/{label}",
                                tofile=f"b/{label}",
                            )
                        )
                    )

    if not args.dry_run:
        if args.out:
            out_root = pathlib.Path(args.out)
            copy_tree_safe(source, out_root)
            for kb_name, rel_dir, _ in kbs:
                dest_kb = out_root / rel_dir if str(rel_dir) != "." else out_root
                for item in kb_entries[kb_name]:
                    if item["current"] != item["raw"]:
                        atomic_write_bytes(dest_kb / item["rel"], item["current"])
        else:
            for kb_name, _, kb_abs in kbs:
                for item in kb_entries[kb_name]:
                    if item["current"] != item["raw"]:
                        atomic_write_bytes(kb_abs / item["rel"], item["current"])

    return {
        "command": "qualify-cross-kb-links",
        "source": str(source),
        "output_dir": args.out,
        "dry_run": args.dry_run,
        "in_place": args.in_place,
        "links_qualified": links_qualified,
        "links_ambiguous_skipped": links_ambiguous_skipped,
        "links_missing_skipped": links_missing_skipped,
        "files_changed": files_changed,
        "qualified_links": qualified_links,
        "diffs": diffs,
    }


def cmd_propose_meta_fields(args: argparse.Namespace) -> dict[str, Any]:
    kb_dir = pathlib.Path(args.kb_dir)
    if not kb_dir.is_dir():
        raise ValueError(f"KB directory does not exist: {kb_dir}")

    ignore_globs = parse_kb_yaml_ignore_globs(kb_dir)
    md_files = collect_markdown_files(kb_dir, ignore_globs)
    per_type_total: collections.Counter[str] = collections.Counter()
    per_type_counts: dict[str, collections.Counter[str]] = collections.defaultdict(
        collections.Counter
    )
    overall_counts: collections.Counter[str] = collections.Counter()

    for rel in md_files:
        raw = (kb_dir / rel).read_bytes()
        _, _, fm_text, _, _ = split_frontmatter(raw)
        summary = parse_frontmatter_summary(fm_text)
        etype = summary["scalars"].get("type", "note")
        per_type_total[etype] += 1

        seen_candidates: set[str] = set()
        for key in summary["keys"]:
            folded = fold_key(key)
            if folded not in NEVER_META_FIELDS:
                seen_candidates.add(key)
        for top_key, subkeys in summary["list_subkeys"].items():
            folded_top = fold_key(top_key)
            if folded_top == "sources":
                for sk in subkeys:
                    if fold_key(sk) in SOURCES_CLOSED_SPLIT_KEYS:
                        seen_candidates.add(f"sources[].{sk}")
            elif folded_top == "claims":
                for sk in subkeys:
                    if fold_key(sk) in CLAIMS_CLOSED_SPLIT_KEYS:
                        seen_candidates.add(f"claims[].{sk}")

        for cand in seen_candidates:
            per_type_counts[etype][cand] += 1
            overall_counts[cand] += 1

    def select_candidates(
        counts: collections.Counter[str], total_docs: int
    ) -> list[dict[str, Any]]:
        selected: list[dict[str, Any]] = []
        for field, count in sorted(counts.items(), key=lambda kv: (-kv[1], kv[0])):
            is_editorial = (
                "[]" in field or fold_key(field) in KNOWN_EDITORIAL_META_KEYS
            )
            ratio = (count / total_docs) if total_docs else 0.0
            if is_editorial or (
                count >= args.min_count and ratio >= args.min_ratio
            ):
                selected.append(
                    {
                        "field": field,
                        "count": count,
                        "ratio": round(ratio, 3),
                        "editorial_hint": is_editorial,
                    }
                )
        return selected

    total_entries = len(md_files)
    kb_level = select_candidates(overall_counts, total_entries)
    by_type = {
        etype: select_candidates(per_type_counts[etype], per_type_total[etype])
        for etype in sorted(per_type_total)
    }

    kb_label = kb_dir.resolve().name
    yaml_lines = [
        "# Suggested ADR-0055 meta_fields snippet for kb.yaml",
        f"# Scanned {total_entries} entries in {kb_label} (excluding 16 never-meta keys)",
        "meta_format_version: 1",
    ]
    if kb_level:
        yaml_lines.append("meta_fields:")
        for item in kb_level:
            yaml_lines.append(
                f"  - {item['field']}  # seen in {item['count']}/{total_entries} entries"
            )
    else:
        yaml_lines.append("meta_fields: []")

    if by_type:
        yaml_lines.append("")
        yaml_lines.append("# Per-type breakdown (optional override under types.<type>.meta_fields):")
        yaml_lines.append("# types:")
        for etype, items in by_type.items():
            yaml_lines.append(f"#   {etype}:")
            if items:
                yaml_lines.append("#     meta_fields:")
                for item in items:
                    yaml_lines.append(
                        f"#       - {item['field']}  # {item['count']}/{per_type_total[etype]}"
                    )
            else:
                yaml_lines.append("#     meta_fields: []")

    return {
        "command": "propose-meta-fields",
        "kb_dir": str(kb_dir),
        "entries_scanned": total_entries,
        "excluded_never_meta_count": len(NEVER_META_FIELDS),
        "suggested_meta_fields": [item["field"] for item in kb_level],
        "candidates": kb_level,
        "by_type": by_type,
        "yaml_snippet": "\n".join(yaml_lines) + "\n",
    }


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="fes2-legacy-tools.py",
        description="Standalone zero-dependency legacy v1 KB cleanup utilities for FeS2.",
    )
    sub = parser.add_subparsers(dest="subcommand", required=True)

    p_pin = sub.add_parser(
        "pin-ids",
        help="Pin missing `id:` fields and rewrite mixed-case/alias wikilinks to canonical IDs.",
    )
    p_pin.add_argument("source", help="KB directory or multi-KB library root")
    p_pin.add_argument("--in-place", action="store_true", help="Modify files in place")
    p_pin.add_argument("--out", help="Write updated copy to a new output directory")
    p_pin.add_argument(
        "--id-strategy",
        choices=("stem", "path", "title-slug"),
        default="stem",
        help="Strategy for deriving missing IDs (default: stem)",
    )
    p_pin.add_argument("--dry-run", action="store_true", help="Preview diffs without writing")
    p_pin.add_argument("--json", action="store_true", help="Emit JSON output")

    p_qual = sub.add_parser(
        "qualify-cross-kb-links",
        help="Rewrite unambiguous bare `[[slug]]` cross-KB wikilinks to `[[target-kb:slug]]`.",
    )
    p_qual.add_argument("library_root", help="Multi-KB library root directory")
    p_qual.add_argument("--in-place", action="store_true", help="Modify files in place")
    p_qual.add_argument("--out", help="Write updated copy to a new output directory")
    p_qual.add_argument("--dry-run", action="store_true", help="Preview diffs without writing")
    p_qual.add_argument("--json", action="store_true", help="Emit JSON output")

    p_prop = sub.add_parser(
        "propose-meta-fields",
        help="Scan a KB corpus and emit a suggested ADR-0055 `meta_fields:` YAML snippet.",
    )
    p_prop.add_argument("kb_dir", help="KB directory to scan")
    p_prop.add_argument(
        "--min-count",
        type=int,
        default=2,
        help="Minimum entry frequency for non-editorial candidate keys (default: 2)",
    )
    p_prop.add_argument(
        "--min-ratio",
        type=float,
        default=0.25,
        help="Minimum entry fraction (0.0-1.0) for non-editorial candidate keys (default: 0.25)",
    )
    p_prop.add_argument("--json", action="store_true", help="Emit JSON output")
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        if args.subcommand == "pin-ids":
            res = cmd_pin_ids(args)
        elif args.subcommand == "qualify-cross-kb-links":
            res = cmd_qualify_cross_kb_links(args)
        elif args.subcommand == "propose-meta-fields":
            res = cmd_propose_meta_fields(args)
        else:
            parser.error(f"unknown subcommand: {args.subcommand}")
    except Exception as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    if getattr(args, "json", False):
        print(json.dumps(res, indent=2))
        return 0

    if args.subcommand == "propose-meta-fields":
        sys.stdout.write(res["yaml_snippet"])
        return 0

    if args.subcommand == "pin-ids":
        print(
            f"pin-ids {res['source']} (dry_run={res['dry_run']}, in_place={res['in_place']}, "
            f"ids_pinned={res['ids_pinned']}, ids_preserved={res['ids_preserved']}, "
            f"links_rewritten={res['links_rewritten']}, files_changed={res['files_changed']})"
        )
        for diff in res["diffs"]:
            sys.stdout.write(diff)
        return 0

    print(
        f"qualify-cross-kb-links {res['source']} (dry_run={res['dry_run']}, "
        f"in_place={res['in_place']}, links_qualified={res['links_qualified']}, "
        f"ambiguous_skipped={res['links_ambiguous_skipped']}, "
        f"missing_skipped={res['links_missing_skipped']})"
    )
    for diff in res["diffs"]:
        sys.stdout.write(diff)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
