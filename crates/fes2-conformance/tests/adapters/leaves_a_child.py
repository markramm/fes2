"""The stub adapter, except that `declarations` starts a second process and then ends badly.

    leaves_a_child.py <how> <heartbeat file> <stub> list|read|declarations <kb-dir> [<path>]

The second process adds to the heartbeat file while it lives, for at most a minute.
"""

import json
import os
import runpy
import subprocess
import sys
import time

how, heartbeat, stub, *question = sys.argv[1:]

if how == "beat":
    for _ in range(1200):
        with open(heartbeat, "ab") as file:
            file.write(b".")
        time.sleep(0.05)
    sys.exit(0)

if question[0] != "declarations":
    sys.argv = [stub, *question]
    runpy.run_path(stub, run_name="__main__")  # ends the process

quiet = None if how == "holds-the-pipe" else subprocess.DEVNULL
beat = [sys.executable, "-I", __file__, "beat", heartbeat, stub]
subprocess.Popen(beat, stdin=subprocess.DEVNULL, stdout=quiet, stderr=quiet)
while True:  # so that a test never looks before the first beat
    try:
        with open(heartbeat, "rb") as file:
            if file.read(1):
                break
    except FileNotFoundError:
        pass
    time.sleep(0.01)

if how == "crashes":
    sys.exit(3)
if how == "changes-group":  # out of reach of a signal to the group it was started in
    os.setpgid(0, os.getpgid(os.getppid()))
if how in ("hangs", "changes-group"):
    time.sleep(60)
if how == "prints-no-json":
    print("hello")
else:
    print(json.dumps({"declarations": []}))
