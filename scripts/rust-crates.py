#!/usr/bin/env python3
"""Exercise cverif on retained no_std code from local, published Rust crates.

Requires Python 3.11+, rustc with thumbv7em-none-eabi, and a cverif binary.
No Cargo invocation, network access or build scripts. Each mutation and
all generated files live in a temporary directory.
"""

import argparse
from collections import Counter
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib

TARGET = "thumbv7em-none-eabi"

# Each case names a specific published version, a function that must
# prove, and a change to its code that must give a definite mismatch.
CASES = {
    "arrayvec-0.7.9": (
        "char::encode_utf8",
        "char.rs",
        "const TAG_CONT: u8    = 0b1000_0000;",
        "const TAG_CONT: u8    = 0b1000_0001;",
    ),
    "byteorder-1.5.0": (
        "pack_size",
        "lib.rs",
        "fn pack_size(n: u64) -> usize {\n    if n < 1 << 8 {",
        "fn pack_size(n: u64) -> usize {\n    if n < 1 << 7 {",
    ),
    "byteorder-lite-0.1.0": (
        "pack_size128",
        "lib.rs",
        "(16 - ((n | 1).leading_zeros() >> 3)) as usize",
        "(16 - ((n | 1).leading_zeros() >> 2)) as usize",
    ),
}


def check_crate(binary, root, work, cfg):
    package = tomllib.loads((root / "Cargo.toml").read_text())["package"]
    key = f"{package['name']}-{package['version']}"
    if key not in CASES:
        raise SystemExit(f"no test case for {key}")
    name = package["name"].replace("-", "_")
    function, file, before, after = CASES[key]
    selected = f"{name}::{function}"
    original = root / "src"
    changed = work / key / "src"
    shutil.copytree(original, changed)
    source = (changed / file).read_text()
    if source.count(before) != 1:
        raise SystemExit(f"{key} expected one mutation site in {file}")
    (changed / file).write_text(source.replace(before, after))

    for src, expected in [(original, "proved"), (changed, "mismatch")]:
        obj = work / key / f"{expected}.o"
        subprocess.run(
            [
                "rustc", f"--edition={package['edition']}", "--crate-name", name,
                "--crate-type=lib", "--target", TARGET, "-O", "--emit=obj",
                "-C", "link-dead-code=yes", "-C", "symbol-mangling-version=v0",
                src / "lib.rs", "-o", obj,
            ],
            check=True,
        )
        output = obj.with_suffix(".json")
        args = [
            binary, obj, original / "lib.rs", "--crate-name", name,
            "--rust-cfg", cfg, "--json", output,
        ]
        if expected == "mismatch":
            args.extend(["--only", selected])
        run = subprocess.run(args, stdout=subprocess.PIPE, text=True)
        if run.returncode != int(expected == "mismatch") or not output.exists():
            raise SystemExit(f"unexpected cverif result for {obj.name}\n{run.stdout}")
        report = json.loads(output.read_text())
        functions = report["functions"]
        found = [f["status"] for f in functions if f["name"] == selected]
        if found != [expected]:
            raise SystemExit(f"{selected} expected {expected}, got {found}\n{run.stdout}")
        if expected == "proved":
            counts = Counter(f["status"] for f in functions)
            coverage = report["binary_coverage"]
            print(f"{key}  {len(functions)} matched  {dict(counts)}")
            print(f"  {coverage['proved']} of {coverage['total']} code bytes proved")
        else:
            print(f"  changed {selected} rejected")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cverif", default="cverif", help="path to cverif")
    parser.add_argument("crates", type=Path, nargs="+", help=f"source roots for {', '.join(CASES)}")
    args = parser.parse_args()
    print(subprocess.check_output(["rustc", "--version"], text=True).strip())
    with tempfile.TemporaryDirectory(prefix="cverif-rust-") as directory:
        work = Path(directory)
        cfg = work / "target.cfg"
        cfg.write_bytes(subprocess.check_output(["rustc", "--target", TARGET, "-O", "--print", "cfg"]))
        for root in args.crates:
            check_crate(args.cverif, root, work, cfg)


if __name__ == "__main__":
    main()
