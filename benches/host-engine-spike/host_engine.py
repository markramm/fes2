#!/usr/bin/env python3
"""Drive FeS2 from outside, as a host program would, through four transports.

Evidence for the spike `spike-drive-fes2-as-an-engine-from-outside`. It uses only public
surfaces: the CLI (one process per call), `fes batch` (one process, many calls), `fes serve`
over HTTP, and `fes serve` over its Unix socket. Everything runs in a temporary directory with
its own cache, config and home, so no real KB or daemon is touched. Unix only.

    python3 benches/host-engine-spike/host_engine.py demo  --fes target/release/fes
    python3 benches/host-engine-spike/host_engine.py check --fes target/release/fes
    python3 benches/host-engine-spike/host_engine.py time  --fes target/release/fes --entries 5000

`demo` reads, queries, writes and handles a refusal. `check` runs one probe per operation of
Pyrite's proposed ADR-0058 and ADR-0059 and prints what each transport answered. `time` measures.
"""

from __future__ import annotations

import argparse
import fcntl
import http.client
import json
import math
import os
import re
import shutil
import socket
import statistics
import subprocess
import tempfile
import threading
import time
from pathlib import Path
from typing import Any, Callable

ACTOR = "host-user-7"

KB_YAML = """\
version: 1
strict_fields: true
meta_format_version: 1
name: {name}
relations:
  cites: {{ inverse: cited_by }}
types:
  note:
    default_path: "{{id}}.md"
    enforce_path: false
    meta_fields: [editorial_notes]
    fields:
      code:   {{ type: text }}
      count:  {{ type: number }}
      date:   {{ type: date }}
      status: {{ type: select, options: [open, closed] }}
      cites:  {{ type: ref_list, target_types: [note], inverse: cited_by }}
      editorial_notes: {{ type: text }}
  task:
    default_path: "{{id}}.md"
    enforce_path: false
    protocols:
      claimable: {{ state: status, dispatchable_states: [open], assignee: assignee }}
    state_machine:
      field: status
      initial: open
      settled: [closed]
      states: [open, closed]
      transitions: [{{ from: open, to: [closed] }}]
    fields:
      status:   {{ type: select, options: [open, closed], default: open }}
      assignee: {{ type: text }}
"""


def cli_value(value: Any) -> str:
    """A string as it is, anything else as JSON. The CLI then guesses the type back."""
    return value if isinstance(value, str) else json.dumps(value)


class Reply:
    """One answer, the same shape for every transport."""

    def __init__(self, ok: bool, result: Any = None, error: dict | None = None):
        self.ok, self.result, self.error = ok, result, error or {}

    @property
    def code(self) -> str:
        return "ok" if self.ok else self.error.get("code", "?")


def to_argv(op: str, p: dict) -> list[str]:
    """A `Request` as CLI arguments. HTTP and the socket take the request itself."""
    p = dict(p)
    argv: list[str] = []
    if op == "query":
        argv = ["query"] + ([p.pop("text")] if p.get("text") else [])
        for clause in p.pop("where", []):
            argv += ["--where", clause]
        names = {"kbs": "--kb", "entry_type": "--type", "tags": "--tag"}
    elif op == "patch":
        argv = ["patch", p.pop("id")]
        for item in p.pop("ops"):
            (kind, body), = item.items()
            if kind == "Unset":
                argv += ["--unset", body["field"]]
            elif kind == "ReplaceBody":
                argv += ["--replace-body", "--content", body["content"]]
            else:
                argv += [f"--{kind.lower()}", f"{body['field']}={cli_value(body['value'])}"]
        names = {}
    elif op == "create":
        argv = ["create", "--type", p.pop("entry_type", "note"), "--title", p.pop("title")]
        for key, value in p.pop("fields", {}).items():
            argv += ["--field", f"{key}={cli_value(value)}"]
        names = {"tags": "--tag"}
    elif op == "move":
        argv, names = ["move", p.pop("id"), p.pop("new_rel_path")], {}
    elif op == "meta_append":
        argv = ["meta", "log", p.pop("id"), "--kind", p.pop("kind").replace("_", "-")]
        names = {}
    elif op == "meta_list":
        argv, names = ["meta", "list", p.pop("id")], {}
    elif op == "queue_claim":
        argv, names = ["queue", "claim", p.pop("id"), "--worker", p.pop("worker_id")], {}
    elif op == "get_many":
        argv, names, p = ["get"] + [q["id"] for q in p["items"]], {}, {}
    else:
        argv, names = [op] + ([p.pop("id")] if "id" in p else []), {"relations": "--relation"}
    for key, value in p.items():
        flag = names.get(key, "--" + key.replace("_", "-"))
        if value is True:
            argv.append(flag)
        elif value not in (False, None):
            for item in value if isinstance(value, list) else [value]:
                argv += [flag, str(item)]
    return argv


class Cli:
    name = "cli"

    def __init__(self, fes: str, cwd: Path, env: dict):
        self.fes, self.cwd, self.env = fes, cwd, dict(env, FES2_NO_DAEMON="1", FES2_ACTOR=ACTOR)

    def call(self, op: str, **p: Any) -> Reply:
        done = subprocess.run(
            [self.fes, "-C", str(self.cwd), "--json", *to_argv(op, p)],
            env=self.env, capture_output=True, text=True, stdin=subprocess.DEVNULL,
        )
        if done.returncode in (0, 5):
            return Reply(True, json.loads(done.stdout))
        return Reply(False, error=json.loads(done.stderr)["error"])

    def close(self) -> None:
        pass


class Batch:
    name = "batch"

    def __init__(self, fes: str, cwd: Path, env: dict):
        env = dict(env, FES2_NO_DAEMON="1", FES2_ACTOR=ACTOR)
        self.proc = subprocess.Popen(
            [fes, "-C", str(cwd), "batch"], env=env, text=True,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        )

    def call(self, op: str, **p: Any) -> Reply:
        self.proc.stdin.write(json.dumps(to_argv(op, p)) + "\n")
        self.proc.stdin.flush()
        out = json.loads(self.proc.stdout.readline())
        return Reply(out["ok"], out.get("result"), out.get("error"))

    def close(self) -> None:
        self.proc.stdin.close()
        self.proc.wait(timeout=10)


class Daemon:
    """`fes serve`, started once and shared by the two daemon transports."""

    def __init__(self, fes: str, cwd: Path, env: dict, scratch: Path):
        self.sock = scratch / "s"
        token = scratch / "token"
        self.proc = subprocess.Popen(
            [fes, "-C", str(cwd), "--jsonl", "serve", "--bind", "127.0.0.1:0",
             "--socket", str(self.sock), "--token-file", str(token)],
            env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        )
        line = self.proc.stdout.readline()
        self.port = int(re.search(r"127\.0\.0\.1:(\d+)", line).group(1))
        self.token = token.read_text().strip()
        self.cwd = cwd

    def close(self) -> None:
        self.proc.terminate()
        self.proc.wait(timeout=10)


def rpc_request(op: str, p: dict) -> dict:
    if op == "get_many":
        return {"op": op, "params": p["items"]}
    return {"op": op, "params": p}


class Http:
    name = "http"

    def __init__(self, daemon: Daemon):
        self.daemon = daemon

    def raw(self, method: str, path: str, body: Any = None, headers: dict | None = None):
        conn = http.client.HTTPConnection("127.0.0.1", self.daemon.port, timeout=60)
        head = {"Authorization": f"Bearer {self.daemon.token}", "Content-Type": "application/json"}
        conn.request(method, path, json.dumps(body) if body is not None else None,
                     {**head, **(headers or {})})
        resp = conn.getresponse()
        data = resp.read()
        conn.close()
        return resp.status, data

    def call(self, op: str, **p: Any) -> Reply:
        # The caller cannot be named here; the header shows that it is ignored.
        _, data = self.raw("POST", "/api/v2/rpc", rpc_request(op, p), {"X-Fes2-Actor": ACTOR})
        out = json.loads(data)
        return Reply(out["ok"], out.get("result"), out.get("error"))

    def close(self) -> None:
        pass


class Unix:
    name = "socket"

    def __init__(self, daemon: Daemon):
        self.daemon = daemon
        self.conn = socket.socket(socket.AF_UNIX)
        self.conn.connect(str(daemon.sock))
        self.reader = self.conn.makefile("r")

    def call(self, op: str, **p: Any) -> Reply:
        wire = {"cwd": str(self.daemon.cwd), "request": rpc_request(op, p),
                "principal": {"actor": ACTOR, "auth_mode": "local"}}
        self.conn.sendall((json.dumps(wire) + "\n").encode())
        out = json.loads(self.reader.readline())
        return Reply(out["ok"], out.get("result"), out.get("error"))

    def close(self) -> None:
        self.conn.close()


class World:
    """One temporary library with KBs `alpha` and `beta`, and one transport to it."""

    def __init__(self, fes: str, transport: str, entries: int = 0):
        # A short path: a Unix socket path is limited to about 100 bytes.
        self.root = Path(tempfile.mkdtemp(prefix="fes2h-", dir="/tmp")).resolve()
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("FES2_", "XDG_"))}
        # The hash embedder needs no model download. It shows the path works, not search quality.
        self.env.update(FES2_EMBEDDER="hash", HOME=str(self.root / "home"), FES2_CACHE_DIR=str(self.root / "cache"),
                        FES2_CONFIG=str(self.root / "config.toml"))
        self.ws = self.root / "ws"
        for name in ("alpha", "beta"):
            (self.ws / name).mkdir(parents=True)
            (self.ws / name / "kb.yaml").write_text(KB_YAML.format(name=name))
        (self.ws / ".fes2-library.toml").write_text(
            'library = "host"\n[kbs]\nalpha = "alpha"\nbeta = "beta"\n')
        (self.root / "home").mkdir()
        self.alpha = self.ws / "alpha"
        for i in range(entries):
            self.file(f"n{i:05}", title=f"Note {i}", extra=f"code: c{i % 50}\ncites: [n{i // 2:05}]\n",
                      body=f"Synthetic paragraph {i} about topic{i % 97}.\n" + "Filler text. " * 60)
        self.fes, self.transport, self.daemon = fes, transport, None

    def file(self, name: str, title: str = "T", extra: str = "", body: str = "Body.") -> Path:
        path = self.alpha / f"{name}.md"
        path.write_text(f"---\nid: {name}\ntitle: {title}\ntype: note\n{extra}---\n\n{body}\n")
        return path

    def connect(self):
        if self.transport in ("cli", "batch"):
            self.t = {"cli": Cli, "batch": Batch}[self.transport](self.fes, self.ws, self.env)
        else:
            self.daemon = Daemon(self.fes, self.ws, self.env, self.root)
            self.t = {"http": Http, "socket": Unix}[self.transport](self.daemon)
        return self.t

    def close(self) -> None:
        self.t.close()
        if self.daemon:
            self.daemon.close()
        shutil.rmtree(self.root)


TRANSPORTS = ("cli", "batch", "http", "socket")


# --- demo ----------------------------------------------------------------------------------------

def demo(fes: str) -> None:
    for name in TRANSPORTS:
        w = World(fes, name)
        w.file("river", title="River", extra="code: a1\n", body="Water levels.")
        t = w.connect()
        try:
            read = t.call("get", id="alpha:river")
            found = t.call("query", text="water", kbs=["alpha"])
            stale = read.result["content_hash"]
            op = [{"Set": {"field": "code", "value": "a2"}}]
            wrote = t.call("patch", id="alpha:river", expect_hash=stale, ops=op)
            op = [{"Set": {"field": "code", "value": "a3"}}]
            refused = t.call("patch", id="alpha:river", expect_hash=stale, ops=op)
            assert refused.code == "CONFLICT" and refused.error["retryable"]
            again = t.call("patch", id="alpha:river", ops=op,
                           expect_hash=refused.error["current_hash"])
            assert again.ok and "code: a3" in (w.alpha / "river.md").read_text()
            print(f"{name:7} read {read.result['title']!r}, found {found.result['total']}, "
                  f"wrote changed={wrote.result['changed']}, stale write {refused.code}, retry ok")
        finally:
            w.close()


# --- check ---------------------------------------------------------------------------------------

CHECKS: list[tuple[str, Callable[[World, Any], str]]] = []


def check(label: str):
    def add(fn: Callable[[World, Any], str]):
        CHECKS.append((label, fn))
        return fn
    return add


def text_of(w: World, name: str) -> str:
    return (w.alpha / f"{name}.md").read_text()


@check("read: parsed entry, body, hashes; raw frontmatter text")
def _read(w, t):
    r = t.call("get", id="alpha:river").result
    raw = any("title: River" in str(v) for v in r.values())
    return f"fields={r['fields'].get('code')!r} body={'body' in r} hash={r['content_hash'][:7]} raw_text={raw}"


@check("read many: one missing id among two")
def _many(w, t):
    r = t.call("get_many", items=[{"id": "alpha:river"}, {"id": "alpha:absent"}])
    return f"{r.code} {type(r.result).__name__}"


@check("read an unreadable entry (broken YAML, id is stated)")
def _unreadable(w, t):
    e = t.call("get", id="alpha:broken")
    return f"{e.code} names_file={'broken' in json.dumps(e.error.get('candidate_paths', []))}"


@check("scan: page through all entries, bodies included; unreadable files listed")
def _scan(w, t):
    first = t.call("query", kbs=["alpha"], limit=2, include_fields=True).result
    ids, offset = [], 0
    while True:
        hits = t.call("query", kbs=["alpha"], limit=2, offset=offset, sort="id").result["hits"]
        if not hits:
            break
        ids += [h["id"] for h in hits]
        offset += 2
    disk = len(list(w.alpha.glob("*.md")))
    return (f"paged={len(set(ids))}/{disk} files, body_in_hit={'body' in first['hits'][0]} "
            f"skipped={first.get('skipped_files')}")


@check("why a file is unreadable (lint)")
def _why(w, t):
    found = t.call("lint", kb="alpha").result["findings"]
    hit = [f for f in found if "broken" in str(f.get("path"))]
    return f"rule={hit[0].get('rule') or hit[0].get('rule_id')}" if hit else "no finding"


@check("create")
def _create(w, t):
    r = t.call("create", kb="alpha", id="made", title="Made", fields={"code": "007", "count": 7})
    text = text_of(w, "made")
    return f"{r.code} code_text={'code: \"007\"' in text} count_number={'count: 7' in text}"


@check("create: id taken")
def _create_dup(w, t):
    return t.call("create", kb="alpha", id="river", title="Again").code


@check("create: id stated by an unreadable file")
def _create_unreadable(w, t):
    r = t.call("create", kb="alpha", id="hidden", title="Hidden")
    return f"{r.code} warnings={bool(r.ok and r.result.get('warnings'))}"


@check("write: set, append, remove and unset in one call; other bytes kept")
def _ops(w, t):
    before = text_of(w, "ops")
    r = t.call("patch", id="alpha:ops", ops=[
        {"Set": {"field": "code", "value": "007"}}, {"Append": {"field": "tags", "value": "new"}},
        {"Remove": {"field": "tags", "value": "old"}}, {"Unset": {"field": "count"}}])
    want = (before.replace("code: x  #", 'code: "007" #').replace("  - old\n", "  - new\n")
            .replace("count: 3\n", ""))
    return f"{r.code} other_lines_kept={text_of(w, 'ops') == want}"


@check("write: the text 1.10 into a text field")
def _text_number(w, t):
    r = t.call("patch", id="alpha:ops", ops=[{"Set": {"field": "code", "value": "1.10"}}])
    return f"{r.code} written={'code: \"1.10\"' in text_of(w, 'ops')}"


@check("write: preview without writing")
def _dry(w, t):
    before = text_of(w, "ops")
    r = t.call("patch", id="alpha:ops", dry_run=True, ops=[{"Set": {"field": "count", "value": 9}}])
    return f"{r.code} diff={'diff' in r.result} untouched={before == text_of(w, 'ops')}"


@check("write: replace the body with its hash")
def _body(w, t):
    h = t.call("get", id="alpha:ops").result["content_hash"]
    r = t.call("patch", id="alpha:ops", expect_hash=h, ops=[{"ReplaceBody": {"content": "New.\n"}}])
    return f"{r.code} kept_comment={'# keep' in text_of(w, 'ops')} new={'New.' in text_of(w, 'ops')}"


@check("write: refused by the schema (undeclared field)")
def _refused(w, t):
    r = t.call("patch", id="alpha:river", ops=[{"Set": {"field": "nope", "value": 1}}])
    return f"{r.code} violations={[v['field'] for v in r.error.get('violations', [])]}"


@check("write: to an unreadable entry")
def _write_unreadable(w, t):
    before = text_of(w, "broken")
    r = t.call("patch", id="alpha:broken", ops=[{"Set": {"field": "code", "value": "z"}}])
    return f"{r.code} untouched={before == text_of(w, 'broken')}"


@check("write: without any expected hash")
def _no_hash(w, t):
    r = t.call("patch", id="alpha:river", ops=[{"Set": {"field": "code", "value": "nohash"}}])
    return r.code


@check("compare-and-swap: stale hash")
def _cas(w, t):
    r = t.call("patch", id="alpha:river", expect_hash="blake3:" + "0" * 64,
               ops=[{"Set": {"field": "code", "value": "z"}}])
    return f"{r.code} current_hash={'current_hash' in r.error} retryable={r.error.get('retryable')}"


@check("move to another path")
def _move(w, t):
    h = t.call("get", id="alpha:moving").result["content_hash"]
    r = t.call("move", id="alpha:moving", new_rel_path="sub/moving.md", expect_hash=h)
    return f"{r.code} moved={(w.alpha / 'sub/moving.md').exists()} id={r.result and r.result['id']}"


@check("change an id (rename)")
def _rename(w, t):
    r = t.call("patch", id="alpha:renameme", ops=[{"Set": {"field": "id", "value": "renamed"}}])
    link = "[[renamed]]" in text_of(w, "linker")
    return f"{r.code} id_changed={'id: renamed' in text_of(w, 'renameme')} links_follow={link}"


@check("delete, without and with a hash")
def _delete(w, t):
    bare = t.call("delete", id="alpha:doomed").code
    h = t.call("get", id="alpha:doomed").result["content_hash"]
    r = t.call("delete", id="alpha:doomed", expect_hash=h)
    return f"no_hash={bare} hash={r.code} gone={not (w.alpha / 'doomed.md').exists()}"


@check("index: text, field and tag filters; count; types")
def _query(w, t):
    text = t.call("query", text="unusualword", kbs=["alpha"]).result["total"]
    field = t.call("query", kbs=["alpha"], where=["status=open"]).result["total"]
    tag = t.call("query", kbs=["alpha"], tags=["water"]).result["total"]
    types = t.call("query", group_by="type", facets_only=True).result.get("facets")
    return f"text={text} field={field} tag={tag} facets={types}"


@check("index: tag counts")
def _tags(w, t):
    r = t.call("query", group_by="tags", facets_only=True)
    return f"{r.code} {'water' in json.dumps(r.result.get('facets')) if r.ok else ''}"


@check("index: read scope as an argument (query limited to alpha)")
def _scope(w, t):
    r = t.call("query", text="secretword", kbs=["alpha"]).result
    both = t.call("query", text="secretword").result
    return f"scoped={r['total']} unscoped={both['total']}"


@check("index: backlinks and outlinks; may the graph be limited to some KBs?")
def _links(w, t):
    edges = t.call("neighbors", id="alpha:river", direction="in").result["edges"]
    kbs = sorted({e["kb"] for e in edges})
    out = [e["id"] for e in t.call("neighbors", id="alpha:linker", direction="out").result["edges"]]
    limited = t.call("neighbors", id="alpha:river", direction="in", kbs=["alpha"]).code
    return f"in={len(edges)} from={kbs} out_has_river={'river' in out} kbs_argument={limited}"


@check("index: entries with no `cites` link (orphans, one relation at a time)")
def _orphans(w, t):
    r = t.call("query", kbs=["alpha"], where=["graph.orphan(cites)=true"])
    return f"{r.code} {[h['id'] for h in r.result['hits']] if r.ok else r.error['message'][:90]}"


@check("index: list a folder")
def _folder(w, t):
    # A prefix is a range: "0" is the character after "/".
    same, below = (t.call("query", kbs=["alpha"], where=c) for c in
                   (["path=sub/moving.md"], ["path>=sub/", "path<sub0"]))
    return " ".join(f"{n}={r.code}/{r.result['total'] if r.ok else ''}" for n, r in
                    (("exact", same), ("prefix_as_range", below)))


@check("index: list a folder whose name is a number (2024/), as a range")
def _year_folder(w, t):
    (w.alpha / "2024").mkdir()
    w.file("2024/year")
    time.sleep(1 if w.daemon else 0)
    out = [t.call("query", kbs=["alpha"], where=["path>=2024/", f"path<{end}"]).result["total"]
           for end in ("20240", "2024/\U0010ffff")]
    return f"found with 20240: {out[0]}, with U+10FFFF: {out[1]}"


@check("index: date range")
def _dates(w, t):
    r = t.call("query", kbs=["alpha"], since="2020-01-01", until="2020-12-31")
    return f"{r.code} {[h['id'] for h in r.result['hits']] if r.ok else r.error['message'][:80]}"


@check("index: in which KBs is an id; an id in another letter case")
def _holding(w, t):
    r = t.call("query", where=["id=river"])
    kbs = [h["kb"] for h in r.result["hits"]] if r.ok else r.error["message"][:60]
    other = t.call("get", id="alpha:RIVER")
    return f"holding={kbs} RIVER={other.code} did_you_mean={other.error.get('did_you_mean')}"


@check("index: semantic search over vectors FeS2 computes")
def _semantic(w, t):
    s = t.call("sync", kb="alpha", embed=True)
    r = t.call("query", text="unusualword", kbs=["alpha"], mode="semantic", min_score=-1.0)
    return f"sync={s.code} query={r.code} hits={bool(r.ok and r.result['hits'])}"


@check("index: sync and health")
def _sync(w, t):
    s, h = t.call("sync", kb="alpha"), t.call("health")
    return f"sync={s.code} health={h.code}"


@check("index: an outside edit is seen by the next query")
def _outside(w, t):
    w.file("outside", body="freshlyeditedword")
    start = time.perf_counter()
    if t.call("query", text="freshlyeditedword").result["total"]:
        return "first query"
    while t.call("query", text="freshlyeditedword").result["total"] == 0:
        if time.perf_counter() - start > 10:
            return "not seen in 10 s"
        time.sleep(0.02)
    return "not the first query, but within " + ("1 s" if time.perf_counter() - start < 1 else "10 s")


@check("meta: append a record; who is its author")
def _meta(w, t):
    r = t.call("meta_append", id="alpha:river", kind="comment", note="seen")
    recs = t.call("meta_list", id="alpha:river").result["records"]
    return f"{r.code} records={len(recs)} author={recs[-1]['record']['author']}"


@check("meta: record a declared field's value, then read it rebuilt")
def _rebuild(w, t):
    if t.name in ("cli", "batch"):
        r = t.call("meta_append", id="alpha:rebuilt", kind="comment", note="n", data="{}")
        return f"{r.code} {r.error.get('message', '')[:40]}"
    r = t.call("meta_append", id="alpha:rebuilt", kind="work_log", note="n",
               data={"source_key": "editorial_notes", "shape": "value",
                     "value": "from the ledger"})
    got = t.call("get", id="alpha:rebuilt", with_meta_fields=True).result
    return f"{r.code} meta_fields={got.get('meta_fields')} in_file={'from the' in text_of(w, 'rebuilt')}"


@check("meta: a check is reported stale once its value changes")
def _stale(w, t):
    # `fes meta verify` is the CLI's own command for this record, so the argument form differs.
    if t.name in ("cli", "batch"):
        argv = ["meta", "verify", "alpha:stale", "--target", "field:code", "--source", "doc-1",
                "--note", "n"]
        subprocess.run([w.fes, "-C", str(w.ws), *argv], env=w.env, check=True, capture_output=True)
    else:
        assert t.call("meta_append", id="alpha:stale", kind="verification", target="field:code",
                      source_ref="doc-1", note="n").ok
    fresh = t.call("meta_list", id="alpha:stale").result["epistemic"]["stale_anchors"]
    t.call("patch", id="alpha:stale", ops=[{"Set": {"field": "code", "value": "changed"}}])
    after = t.call("meta_list", id="alpha:stale").result["epistemic"]["stale_anchors"]
    return f"stale_before={fresh} stale_after={after}"


@check("claim: take an entry; a second worker is refused")
def _claim(w, t):
    one = t.call("queue_claim", id="alpha:job", worker_id="w1")
    two = t.call("queue_claim", id="alpha:job", worker_id="w2")
    return f"{one.code} second={two.code} in_file={'w1' in text_of(w, 'job')}"


@check("events: a host is told about a change (change log with a cursor)")
def _changes(w, t):
    cursor = t.call("changes", kb="alpha").result["next"]
    t.call("patch", id="alpha:ops", ops=[{"Set": {"field": "count", "value": 41}}])
    r = t.call("changes", since=cursor).result
    return f"after_cursor={[(c['op'], c['id']) for c in r['changes']]}"


@check("lock: does a FeS2 write wait for a holder of .kb/.write.lock?")
def _lock(w, t):
    path = w.alpha / ".kb/.write.lock"
    with open(path, "a") as held:
        fcntl.flock(held, fcntl.LOCK_EX)
        done: list[Reply] = []
        op = [{"Set": {"field": "code", "value": "locked"}}]
        th = threading.Thread(target=lambda: done.append(t.call("patch", id="alpha:river", ops=op)))
        th.start()
        th.join(1.0)
        waited = not done
        fcntl.flock(held, fcntl.LOCK_UN)
    th.join(30)
    return f"waited={waited} then={done[0].code if done else 'no answer'}"


@check("caller: who the change log names")
def _actor(w, t):
    rows = t.call("changes", kb="alpha").result["changes"]
    return f"actors={sorted({r['actor'] for r in rows if r['op'] == 'entry.patched'})}"


@check("caller: grants sent with the call (read only), then a write")
def _narrow(w, t):
    patch = rpc_request("patch", {"id": "alpha:river", "ops": [
        {"Set": {"field": "code", "value": "ungranted"}}]})
    who = {"actor": ACTOR, "auth_mode": "local", "grants": ["read"]}
    if t.name == "http":
        out = json.loads(t.raw("POST", "/api/v2/rpc", {**patch, "principal": who})[1])
    elif t.name == "socket":
        t.conn.sendall((json.dumps({"cwd": str(w.ws), "request": patch, "principal": who}) + "\n").encode())
        out = json.loads(t.reader.readline())
    else:
        return "no argument for it"
    wrote = "ungranted" in text_of(w, "river")
    return f"{'ok' if out['ok'] else out['error']['code']} grants_ignored_and_written={wrote}"


@check("caller: a second library that lists only alpha, read-only")
def _narrow_library(w, t):
    # Today's way to limit a caller: one library file per set of rights, trusted once.
    ws = w.root / "narrow"
    ws.mkdir()
    toml = ws / ".fes2-library.toml"
    toml.write_text(f'library = "narrow"\n[kbs]\nalpha = {{ path = "{w.alpha}", read_only = true }}\n')
    subprocess.run([w.fes, "library", "trust", str(toml)], cwd=ws, env=w.env, check=True,
                   capture_output=True)
    side = World.__new__(World)
    side.root, side.env, side.ws, side.fes, side.transport = w.root, w.env, ws, w.fes, w.transport
    side.daemon = None
    if w.daemon:
        w.daemon.sock.rename(w.root / "s-main")  # the second daemon uses the same socket name
    t2 = side.connect()
    try:
        kbs = sorted({e["kb"] for e in
                      t2.call("neighbors", id="alpha:river", direction="in").result["edges"]})
        other = t2.call("get", id="beta:b1").code
        write = t2.call("patch", id="alpha:river",
                        ops=[{"Set": {"field": "code", "value": "z"}}]).code
    finally:
        t2.close()
        if side.daemon:
            side.daemon.close()
    return f"backlinks_from={kbs} get_beta={other} write={write}"


@check("HTTP only: raw file text; a ledger author named by the host; reads one by one in a batch")
def _http_only(w, t):
    if t.name != "http":
        return "not tried"
    raw = [t.raw("GET", f"/api/v2/assets/alpha/{n}.md")[1].decode() == text_of(w, n)
           for n in ("river", "broken")]
    t.call("meta_append", id="alpha:linker", kind="comment", note="n", author="user-9")
    author = t.call("meta_list", id="alpha:linker").result["records"][-1]["record"]["author"]
    items = [rpc_request("get", {"id": f"alpha:{n}"}) for n in ("river", "absent")]
    many = json.loads(t.raw("POST", "/api/v2/rpc/batch", items)[1])
    return f"raw_equal={raw} author={author} batch={[m['ok'] for m in many]}"


@check("caller: reach. May a call that says it came over a network do host-level work (init)?")
def _reach(w, t):
    req = {"op": "init", "params": {"dir": str(w.root / "made-by-init"), "name": "x"}}
    if t.name == "http":
        out = json.loads(t.raw("POST", "/api/v2/rpc", req)[1])
    elif t.name == "socket":
        who = {"actor": ACTOR, "auth_mode": "remote"}
        t.conn.sendall((json.dumps({"cwd": str(w.ws), "request": req, "principal": who}) + "\n").encode())
        out = json.loads(t.reader.readline())
    else:
        return "always local"
    return f"{'ok' if out['ok'] else out['error']['code']} created={(w.root / 'made-by-init').exists()}"


@check("values: does an absolute path cross? (health)")
def _paths(w, t):
    return f"absolute_path={str(w.root) in json.dumps(t.call('health').result)}"


@check("values: JSON Schema of requests and answers")
def _schema(w, t):
    if t.name == "http":
        return f"GET schema.json {t.raw('GET', '/api/v2/schema.json')[0]}"
    done = subprocess.run([w.fes, "schema", "export"], env=w.env, capture_output=True, text=True)
    return f"fes schema export ops={len(json.loads(done.stdout)['http_rpc_ops'])}"


@check("read-only KB: a write is refused whoever calls")
def _read_only(w, t):
    return t.call("create", kb="beta", id="nope", title="Nope").code


def seed(w: World) -> None:
    w.file("river", title="River", extra="code: a1\nstatus: open\ntags: [water]\n",
           body="An unusualword here.")
    w.file("ops", extra="code: x  # keep\ntags:\n  - old\ncount: 3\n")
    w.file("moving", extra="date: 2020-06-01\n")
    w.file("renameme")
    w.file("linker", extra="cites: [river]\n", body="See [[renameme]] and [[moving]].")
    w.file("doomed")
    w.file("rebuilt")
    w.file("stale", extra="code: a\n")
    (w.alpha / "job.md").write_text("---\nid: job\ntitle: J\ntype: task\nstatus: open\n---\n\nx\n")
    w.file("broken", extra='code: "unclosed\n')
    (w.alpha / "other-name.md").write_text('---\nid: hidden\ntitle: "unclosed\n---\n\nx\n')
    beta = w.ws / "beta"
    (beta / "kb.yaml").write_text("read_only: true\n" + (beta / "kb.yaml").read_text())
    (beta / "b1.md").write_text("---\nid: b1\ntitle: B\ntype: note\n---\n\nsecretword [[alpha:river]]\n")


def run_checks(fes: str) -> None:
    table: dict[str, dict[str, str]] = {label: {} for label, _ in CHECKS}
    for name in TRANSPORTS:
        w = World(fes, name)
        seed(w)
        t = w.connect()
        try:
            for label, fn in CHECKS:
                try:
                    table[label][name] = fn(w, t)
                except Exception as exc:  # noqa: BLE001 - a probe that breaks is a finding
                    table[label][name] = f"PROBE FAILED {type(exc).__name__}: {str(exc)[:120]}"
        finally:
            w.close()
    for label, answers in table.items():
        print(f"\n{label}")
        by_answer: dict[str, list[str]] = {}
        for name, answer in answers.items():
            by_answer.setdefault(answer, []).append(name)
        for answer, names in by_answer.items():
            print(f"  [{'all' if len(names) == 4 else ', '.join(names)}] {answer}")


# --- time ----------------------------------------------------------------------------------------

def ms(fn: Callable[[], Any]) -> float:
    start = time.perf_counter()
    reply = fn()
    took = (time.perf_counter() - start) * 1000
    assert not isinstance(reply, Reply) or reply.ok, reply.error
    return took


def show(samples: list[float]) -> str:
    ordered = sorted(samples)
    return f"{statistics.median(ordered):8.1f} ({ordered[math.ceil(len(ordered) * 0.95) - 1]:.1f})"


def full_scan(t, entries: int) -> None:
    """Every entry with its body: a page of ids, then those entries."""
    seen = 0
    for offset in range(0, entries, 500):
        hits = t.call("query", kbs=["alpha"], sort="id", limit=500, offset=offset).result["hits"]
        items = [{"id": h["entry_ref"]} for h in hits]
        got = t.call("get_many", items=items).result
        got = got if isinstance(got, list) else got.get("entries", [])
        seen += sum(1 for e in got if e["body"])
    assert seen == entries, seen


def run_times(fes: str, entries: int, runs: int) -> None:
    print(f"{entries} entries, {runs} runs; ms, median (p95); 'start' and 'first call' are one run")
    print(f"{'':8}{'start':>9}{'first call':>12}{'get':>18}{'query':>18}{'patch':>18}{'scan':>9}")
    for name in TRANSPORTS:
        w = World(fes, name, entries)
        try:
            start = ms(w.connect)
            t = w.t
            first = ms(lambda: t.call("query", text="topic5", kbs=["alpha"]))
            pick = lambda i: f"alpha:n{(i * 37) % entries:05}"  # noqa: E731
            gets = [ms(lambda i=i: t.call("get", id=pick(i))) for i in range(runs)]
            queries = [ms(lambda i=i: t.call("query", text=f"topic{i % 97}", kbs=["alpha"]))
                       for i in range(runs)]
            scan_ms = ms(lambda: full_scan(t, entries))
            patches = [ms(lambda i=i: t.call("patch", id=pick(i), ops=[
                {"Set": {"field": "code", "value": f"w{i}"}}])) for i in range(runs)]
            print(f"{name:8}{start:9.0f}{first:12.0f}{show(gets):>18}{show(queries):>18}"
                  f"{show(patches):>18}{scan_ms:9.0f}", flush=True)
        finally:
            w.close()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("mode", choices=["demo", "check", "time"])
    parser.add_argument("--fes", required=True, help="path to the fes binary")
    parser.add_argument("--entries", type=int, default=5000)
    parser.add_argument("--runs", type=int, default=30)
    args = parser.parse_args()
    fes = str(Path(args.fes).resolve())
    if args.mode == "demo":
        demo(fes)
    elif args.mode == "check":
        run_checks(fes)
    else:
        run_times(fes, args.entries, args.runs)


if __name__ == "__main__":
    main()
