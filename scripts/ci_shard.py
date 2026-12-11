#!/usr/bin/env python3
"""Run one share of the test suite, for CI jobs that split it between them.

    python3 scripts/ci_shard.py --shard K --of N [--times FILE]
    python3 scripts/ci_shard.py --measure [--jobs J] > FILE

Every test of every test binary (`cargo test --release --no-run`) goes to exactly one of the
N shares: the longest first, each to the share with the least work so far, by the times in
FILE (default scripts/test-times.tsv; a test it does not list counts as DEFAULT seconds).
A share runs its tests each in a process of its own, --jobs at a time (default: one per
processor), the longest first.
The assignment depends only on the list of tests and the file, so the N jobs agree on it
without talking to each other, and a test added later is run by some job without anyone
having to place it.  Ignored tests stay ignored.  Share 0 also runs the documentation tests.

--measure runs every test on its own and prints its time (binary, test, seconds), the
format of FILE; --record writes the times of the share's tests in that format (CI keeps them
as an artifact: concatenated, the files of all shares are a new FILE).

Exit status: 0 when every test of the share passed.
"""

import argparse
import json
import os
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor, as_completed

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT = 5.0


def test_binaries():
    """(name, path) of each test executable: `lib`, `bin:<name>` or the test target's name."""
    out = subprocess.run(
        ["cargo", "test", "--release", "--no-run", "--message-format=json-render-diagnostics"],
        cwd=ROOT,
        check=True,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    ).stdout
    bins = []
    for line in out.splitlines():
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        if msg.get("reason") != "compiler-artifact" or not msg.get("executable"):
            continue
        if not msg.get("profile", {}).get("test"):
            continue
        t = msg["target"]
        kind = t["kind"][0]
        name = "lib" if kind == "lib" else f"bin:{t['name']}" if kind == "bin" else t["name"]
        bins.append((name, msg["executable"]))
    return sorted(set(bins))


def tests_of(path):
    """The tests of a binary that run by default (not the ignored ones)."""

    def listed(*extra):
        out = subprocess.run(
            [path, "--list", "--format", "terse", *extra],
            cwd=ROOT,
            check=True,
            stdout=subprocess.PIPE,
            text=True,
            encoding="utf-8",
        )
        return [line[: -len(": test")] for line in out.stdout.splitlines() if line.endswith(": test")]

    ignored = set(listed("--ignored"))
    return [t for t in listed() if t not in ignored]


def read_times(path):
    times = {}
    if os.path.exists(path):
        for line in open(path, encoding="utf-8"):
            parts = line.rstrip("\n").split("\t")
            if len(parts) == 3 and not line.startswith("#"):
                times[(parts[0], parts[1])] = float(parts[2])
    return times


def plan(bins, times, n):
    """The tests of each share, longest first: n lists of (seconds, binary, test), and the
    seconds of each share."""
    work = []
    for name, path in bins:
        for t in tests_of(path):
            work.append((times.get((name, t), DEFAULT), name, t))
    # Longest first; ties in a fixed order.
    work.sort(key=lambda w: (-w[0], w[1], w[2]))
    load = [0.0] * n
    shares = [[] for _ in range(n)]
    for w in work:
        k = min(range(n), key=lambda i: (load[i], i))
        load[k] += w[0]
        shares[k].append(w)
    return shares, load


def run_one(item):
    """Run one test alone: (binary, test, seconds, exit status, output)."""
    name, path, t = item
    t0 = time.time()
    r = subprocess.run(
        [path, "--exact", t, "--test-threads=1"],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    return name, t, time.time() - t0, r.returncode, r.stdout


def run_share(bins, share, jobs, doc, record):
    """Run the tests of a share, each in a process of its own, `jobs` at a time, the longest
    first; print a line per test and the output of those that failed.  With `record`, the
    time of each test is written there in the format of the times file."""
    paths = dict(bins)
    items = [(name, paths[name], t) for _, name, t in share]
    failed = []
    rec = open(record, "w", encoding="utf-8") if record else None
    with ThreadPoolExecutor(max_workers=jobs) as ex:
        pending = [ex.submit(run_one, item) for item in items]
        for result in as_completed(pending):
            name, t, secs, rc, out = result.result()
            print(f"{'ok    ' if rc == 0 else 'FAILED'} {secs:7.1f} s  {name} {t}", flush=True)
            if rec:
                rec.write(f"{name}\t{t}\t{secs:.1f}\n")
            if rc != 0:
                failed.append(f"{name} {t}")
                print(f"::group::output of {name} {t}\n{out}\n::endgroup::", flush=True)
    if rec:
        rec.close()
    if doc:
        r = subprocess.run(["cargo", "test", "--release", "--doc"], cwd=ROOT)
        if r.returncode != 0:
            failed.append("documentation tests")
    return sorted(failed)


def measure(bins, jobs):
    items = [(name, path, t) for name, path in bins for t in tests_of(path)]
    print("# binary\ttest\tseconds, each test run alone (scripts/ci_shard.py --measure)")
    failed = False
    with ThreadPoolExecutor(max_workers=jobs) as ex:
        for name, t, secs, rc, out in ex.map(run_one, items):
            print(f"{name}\t{t}\t{secs:.1f}", flush=True)
            if rc != 0:
                print(f"{name} {t}: FAILED", file=sys.stderr)
                print(out, file=sys.stderr, end="")
                failed = True
    return int(failed)


def main():
    # (Test output printed on a console that cannot show every character.)
    sys.stdout.reconfigure(errors="replace")
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--shard", type=int, default=0)
    ap.add_argument("--of", type=int, default=1)
    ap.add_argument("--times", default=os.path.join(ROOT, "scripts", "test-times.tsv"))
    ap.add_argument("--measure", action="store_true")
    ap.add_argument("--record", help="write the time of each test of the share to this file")
    ap.add_argument("--dry-run", action="store_true", help="print the share's tests instead of running them")
    ap.add_argument("--jobs", type=int, default=os.cpu_count() or 4, help="tests run at a time")
    a = ap.parse_args()
    if a.jobs < 1:
        ap.error("--jobs must be positive")
    if not a.measure and not 0 <= a.shard < a.of:
        ap.error("--shard must be in [0, --of)")
    bins = test_binaries()
    if a.measure:
        return measure(bins, a.jobs)
    shares, load = plan(bins, read_times(a.times), a.of)
    mine = shares[a.shard]
    print(
        f"share {a.shard} of {a.of}: {len(mine)} tests, about {load[a.shard]:.0f} s of one thread "
        f"by {os.path.relpath(a.times, ROOT)} (shares: {', '.join(f'{x:.0f}' for x in load)})",
        flush=True,
    )
    if a.dry_run:
        for secs, name, t in mine:
            print(f"{secs:8.1f}  {name} {t}")
        return 0
    failed = run_share(bins, mine, a.jobs, a.shard == 0, a.record)
    if failed:
        print(f"failed: {', '.join(failed)}", flush=True)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
