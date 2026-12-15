#!/usr/bin/env python3
"""Check caller coverage and timing diagnostics in trezor-crypto reports (#74)."""

import argparse
import json
from pathlib import Path


def required_calls(chains):
    """Include the independently marked initializers and the shared wipe."""
    calls = {}
    for chain in chains:
        if chain == "callback":
            getter = "zkp_context_get_read_only"
            pubkey = "secp256k1_ec_pubkey_serialize"
            signature = "secp256k1_ecdsa_recoverable_signature_serialize_compact"
            calls[pubkey] = {"zkp_ecdsa_get_public_key33", "zkp_ecdsa_get_public_key65"}
            calls[signature] = {"zkp_ecdsa_sign_digest"}
            calls[getter] = calls[pubkey] | calls[signature]
            calls["secp256k1_callback_call"] = {pubkey, signature}
            continue
        calls.setdefault("memzero", set())
        if chain in ("keccak", "ed25519"):
            if chain == "ed25519":
                # This caller reuses its context and can invalidate the
                # wipe's timing verdict even when keccak_512 alone passes.
                caller = "ed25519_sign_ext_keccak"
                calls["sha3_512_Init"] = {caller}
                calls["memzero"].add("sha3_512_Init")
            else:
                caller = "keccak_512"
                calls[caller] = set()
            calls.setdefault("sha3_Update", set()).add(caller)
            calls.setdefault("keccak_Final", set()).add(caller)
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
            if not paths or claim not in ("proved", "bounded") or f["status"] in ("mismatch", "ct-violation"):
                print(" ", f["detail"])
                failed = True
    return not failed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path, help="cverif JSON from a marked firmware run")
    parser.add_argument("chains", nargs="+", choices=["sha256", "sha512", "keccak", "ed25519", "callback"])
    args = parser.parse_args()
    if not check(json.loads(args.report.read_text()), args.chains):
        raise SystemExit(1)
    print("No timing violation on the paths checked. Bounded results remain incomplete.")


if __name__ == "__main__":
    main()
