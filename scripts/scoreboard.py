#!/usr/bin/env python3
"""Scoreboard from a cverif --json report: status counts, coverage, top reasons."""
import bisect, json, re, sys, collections
r = json.load(open(sys.argv[1]))
top = int(sys.argv[2]) if len(sys.argv) > 2 else 12
fs = r["functions"]
by = collections.Counter(f["status"] for f in fs)
size = collections.Counter()
for f in fs: size[f["status"]] += f["size"]
print("functions: %d  " % len(fs) + "  ".join("%s=%d (%dB)" % (k, v, size[k]) for k, v in by.most_common()))
s, b = r["source"], r.get("binary_coverage", {})
print("source coverage: %d/%d = %.1f%%" % (s["proved"], s["total"], 100.0 * s["proved"] / max(1, s["total"])))
if b: print("binary coverage: %d/%d = %.1f%%" % (b.get("proved", 0), b.get("total", 0), 100.0 * b.get("proved", 0) / max(1, b.get("total", 1))))
print("skipped sources: %d" % len(r.get("skipped_sources", [])))
# Outside the totals, and why.
print("not counted: %d source functions without code (%d points), %d statements under a constant-false condition; %d proved bytes are constants among the code"
      % (len(r.get("source_functions_not_in_binary", [])), r.get("source_points_not_in_binary", 0),
         len(r.get("source_no_code", [])), b.get("constants", 0)))
# The ledger: every unproved byte by what stands in the way.
#
# A range of the report is a run of bytes in one state, and its "symbol" is the function of
# its first byte only: the range runs on through the functions that follow while their bytes
# are in that state.  So a byte is booked under the verified function that holds it, by the
# function's own address and size, and never under the range's symbol for being in the range.
# The report gives no address for what it did not verify: the bytes of a range that no
# verified function holds are booked by the range's symbol, as what that symbol is, unless it
# is a verified function, whose bytes they are not.
byname = {f["name"]: f for f in fs}
trusted = {t["name"] for t in r.get("library_trusted", [])}
unreached = {t["name"] for t in r.get("unreached_binary_functions", [])}
# The verified functions as address ranges that do not overlap, in order (a byte that two of
# them hold is the first one's; the Thumb bit, were one left in an address, is not part of it).
held = []
for lo, hi, i in sorted(((f["address"] & ~1), (f["address"] & ~1) + f["size"], i) for i, f in enumerate(fs)):
    lo = max(lo, held[-1][1]) if held else lo
    if lo < hi: held.append((lo, hi, fs[i]))
starts = [h[0] for h in held]
def owners(lo, hi):
    """The bytes lo..hi as pieces (size, function): the verified function that holds them, or None."""
    i = max(bisect.bisect_right(starts, lo) - 1, 0)
    while lo < hi:
        while i < len(held) and held[i][1] <= lo: i += 1
        if i == len(held) or held[i][0] >= hi:
            yield hi - lo, None
            return
        if held[i][0] > lo: yield held[i][0] - lo, None
        end = min(held[i][1], hi)
        yield end - max(held[i][0], lo), held[i][2]
        lo = end
def cause(f, symbol):
    """What stands in the way of bytes of the verified function `f`, or (None) of bytes that
    none holds, in a range whose first byte is in `symbol`."""
    if f is None:
        if symbol is None: return "no function symbol (data not located, vector table)"
        if symbol in trusted: return "library routine relied on, no contract to verify it against (trusted)"
        if symbol in byname: return "outside the verified functions (after one of them, or in another of its name)"
        if symbol in unreached: return "unreached binary function"
        # GCC can give part of a function its own symbol, such as f.part.0.
        # Its instructions are checked as part of the enclosing function.
        return "symbol without a separate function verdict"
    if f["name"] in trusted: return "library routine relied on, no contract to verify it against (trusted)"
    if f["status"] == "proved": return "inside a proved function (no path of the source reaches it)"
    if f.get("library"): return "library routine, " + f["status"] + " (" + f["library"] + ")"
    return f["status"] + ": " + re.sub(r"[;(:].*", "", f["detail"]).strip()[:60]
led = collections.Counter(); worst = collections.Counter()
for g in b.get("ranges", []):
    if g["state"] != "unproved": continue
    for size, f in owners(g["start"], g["end"]):
        led[cause(f, g.get("symbol"))] += size
        if f is not None and f["status"] != "proved": worst[f["name"]] += size
print("\n== unproved bytes by cause ==")
for k, v in led.most_common(): print("%7d  %s" % (v, k))
print("largest: " + ", ".join("%s %d" % kv for kv in worst.most_common(10)))
def norm(d):
    d = re.sub(r" \([^()]*:\d+\)$", "", d)
    d = re.sub(r"^calls [A-Za-z0-9_.]+: ", "calls X: ", d)
    d = re.sub(r"\b\d+ paths? proved", "N paths proved", d)
    d = re.sub(r"0x[0-9a-f]+", "0xN", d)
    d = re.sub(r"\b\d+\b", "N", d)
    return d[:150]
for st in ("unsupported", "inconclusive", "bounded"):
    c = collections.Counter(); sz = collections.Counter(); ex = {}
    for f in fs:
        if f["status"] == st:
            k = norm(f["detail"]); c[k] += 1; sz[k] += f["size"]; ex.setdefault(k, f["name"])
    print("\n== %s: top reasons (count, bytes, example) ==" % st)
    for k, v in sorted(c.items(), key=lambda kv: -sz[kv[0]])[:top]:
        print("%4d %6dB  %-28s %s" % (v, sz[k], ex[k], k))
print("\n== mismatches ==")
for f in fs:
    if f["status"] == "mismatch": print("  %-36s %5dB  %s" % (f["name"], f["size"], f["detail"][:200]))
slow = sorted(fs, key=lambda f: -f["ms"])[:5]
print("\nslowest: " + ", ".join("%s %dms" % (f["name"], f["ms"]) for f in slow))
