#!/usr/bin/env python3
"""Check caller coverage and timing diagnostics in trezor-crypto reports (#74)."""

import argparse
import json
from pathlib import Path


def required_calls(chains):
    """Include the independently marked initializers and the shared wipe."""
    calls = {"memzero": set()}
    for chain in chains:
        if chain == "keccak":
            calls["keccak_512"] = set()
            calls["sha3_Update"] = {"keccak_512"}
            calls["keccak_Final"] = {"keccak_512"}
            calls["memzero"].add("keccak_Final")
        else:
            init = f"hmac_{chain}_Init"
            calls[init] = set()
            calls[f"{chain}_Init"] = {init}
            calls[f"{chain}_Update"] = {init}
            calls[f"{chain}_Final"] = {f"{chain}_Raw"}
            calls["memzero"].update([init, f"{chain}_Init", f"{chain}_Final"])
    return calls


def check(report, chains):
    failed = False
    for name, callers in required_calls(chains).items():
        found = [f for f in report["functions"] if f["name"] == name]
        if not found:
            print(f"missing {name}")
            failed = True
        for f in found:
            ct = f.get("constant_time") or {}
            claim = ct.get("claim", "unchecked")
            missing = callers.difference(ct.get("checked_for", []))
            paths = f["paths"]
            print(f"{name}  {paths} paths  timing {claim}  status {f['status']}")
            if missing:
                print("  missing callers", ", ".join(sorted(missing)))
                failed = True
            if not paths or claim not in ("proved", "bounded"):
                print(" ", f["detail"])
                failed = True
    return not failed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path, help="cverif JSON from a marked firmware run")
    parser.add_argument("chains", nargs="+", choices=["sha256", "sha512", "keccak"])
    args = parser.parse_args()
    if not check(json.loads(args.report.read_text()), args.chains):
        raise SystemExit(1)
    print("No timing violation on the paths checked. Bounded results remain incomplete.")


if __name__ == "__main__":
    main()
