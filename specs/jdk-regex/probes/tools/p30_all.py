# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; runs every p30 driver in order (black-box Unicode tables
# for specs/jdk-regex) and records their output in probes/p30_run.txt.
# Usage: python -I p30_all.py <Blocks.txt> <PropertyValueAliases.txt>
# (the two Unicode files are candidate-name lists only).
import os, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
STEPS = [
    ["p30_gc_case.py"], ["p30_sets.py"], ["p30_gc_names.py"], ["p30_scripts.py", sys.argv[2]],
    ["p30_blocks.py", sys.argv[1], sys.argv[2]], ["p30_api_sets.py"], ["p30_questions.py"], ["p30_verify.py"],
]
log = []
t00 = time.time()
for st in STEPS:
    t0 = time.time()
    r = subprocess.run([sys.executable, "-I", os.path.join(HERE, st[0])] + st[1:], capture_output=True)
    out = r.stdout.decode("utf-8")
    if st[0] in ("p30_scripts.py", "p30_blocks.py"):
        out = "\n".join(l for l in out.split("\n") if not l.startswith("rejected: "))
    if st[0] == "p30_questions.py":
        out = "(see p30_questions.txt)\n"
    log.append("### %s  (exit %d, %.1f s)\n%s" % (" ".join(st[:1]), r.returncode, time.time() - t0, out))
    if r.returncode:
        log.append(r.stderr.decode("utf-8"))
        break
log.append("total %.1f s" % (time.time() - t00))
txt = "\n".join(log) + "\n"
with open(os.path.join(os.path.dirname(HERE), "p30_run.txt"), "wb") as f:
    f.write(txt.encode("utf-8"))
print(txt)
