"""An adapter that is wrong in one chosen way, for testing the graders.

    wrong.py <mode> <stub> list|read|declarations|pin <kb-dir> [<path>]

It asks the suite's stub adapter, which answers from the expected files, and changes one answer.
`parity.rs` says which cases each mode must fail.
"""

import json
import os
import subprocess
import sys
from pathlib import Path

mode, stub, question, kb = sys.argv[1:5]
path = sys.argv[5] if len(sys.argv) > 5 else None
kb_dir = Path(kb)
river = question == "read" and path == "notes/river-survey.md"

has_meta = (kb_dir / ".kb" / "meta").is_dir()

if mode == "cut-short" and river:  # ends inside a string that holds this copy's own path
    print('{"id": "river-survey", "path": "' + kb + " and more" * len(kb), end="")
    sys.exit(0)
if mode == "crash-in-parts" and river:  # only the last five lines may count, not this path
    print(kb, *"abcde", sep="\f", file=sys.stderr)
    sys.exit(3)
if mode == "crash" and river:
    print("the tool broke", file=sys.stderr)
    sys.exit(3)
if mode == "list-crash" and question == "list" and (kb_dir / "notes" / "river-survey.md").is_file():
    sys.exit(3)
if mode == "no-json" and river:
    print("River survey, a source note")
    sys.exit(0)
if mode == "not-an-object" and river:
    print("[]")
    sys.exit(0)

printed = subprocess.run(
    [sys.executable, "-I", "-X", "utf8", stub, *sys.argv[3:]],
    stdout=subprocess.PIPE,
    check=True,
    encoding="utf-8",
).stdout
answer = json.loads(printed)

if mode == "number-kind" and river:
    answer["frontmatter"]["rating"] = float(answer["frontmatter"]["rating"])
elif mode == "true-for-one" and river:
    answer["frontmatter"]["claims"][0]["value"] = True
elif mode == "ledger-key" and river and has_meta:
    answer["frontmatter"]["verified_by_ledger"] = True
elif mode == "non-entry" and question == "list" and (kb_dir / "sub" / "README.md").is_file():
    answer["paths"].append("sub/README.md")
elif mode == "wrong-declaration" and question == "declarations" and answer["declarations"]:
    answer["declarations"][0]["answer"] = {"refused": "never_meta"}
elif mode == "wider-defaults" and "defaults" in answer:
    answer["defaults"]["person"].append("revision_log")
elif mode == "refuses" and river:
    answer = {"refuse": "too hard"}
elif mode == "no-meta":
    answer.pop("meta", None)
elif mode == "pin-other-byte" and question == "pin":
    welcome = kb_dir / "welcome.md"
    if welcome.is_file():
        welcome.write_bytes(welcome.read_bytes() + b"\n")
elif mode == "pin-suffix" and question == "pin":
    note = kb_dir / "Mixed-Case.md"
    if note.is_file():
        note.write_bytes(note.read_bytes().replace(b"id: Mixed-Case", b"id: Mixed-Case-2"))
elif mode == "pin-relinks" and river and b"pinned" in (kb_dir / "kb.yaml").read_bytes():
    answer["links"] = []
elif mode == "pin-relinks" and question == "pin" and (kb_dir / "notes" / "river-survey.md").is_file():
    with (kb_dir / "kb.yaml").open("ab") as config:
        config.write(b"# pinned\n")

elif mode == "text-then-hash" and river:
    if has_meta:
        body = "The river rose in March, as [[ada-example]] recorded."
        answer = {**answer, "body": body}
        del answer["body_sha256"]
elif mode == "bare-link" and river:
    answer["links"] = answer["links"][0]
elif mode == "one-bare-link" and question == "read" and len(answer.get("links", [])) == 1:
    answer["links"] = answer["links"][0]
elif mode == "odd-hash" and river:
    answer["body_sha256"] = 1 if has_meta else 2
elif mode == "odd-body" and river:
    answer["body"] = 1 if has_meta else 2
elif mode == "odd-extras" and river:
    answer["extra"] = ["\ud800"]
    for _ in range(300):
        answer["extra"] = [answer["extra"]]
elif mode == "leaves-a-pipe" and question == "pin" and hasattr(os, "mkfifo"):
    os.mkfifo(kb_dir / ".kb-pipe")

print(json.dumps(answer))
