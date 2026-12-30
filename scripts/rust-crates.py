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
    "memchr-2.8.4": (
        "arch::all::memchr::splat",
        "arch/all/memchr.rs",
        "(b as usize) * (usize::MAX / 255)",
        "(b as usize) * (usize::MAX / 254)",
    ),
}


def build_runtime(work):
    handler = work / "panic.rs"
    handler.write_text("""#![no_std]
#[panic_handler]
fn fatal(_: &core::panic::PanicInfo) -> ! {
    loop { core::hint::spin_loop() }
}
""")
    archive = work / "libruntime.a"
    subprocess.run([
        "rustc", "--edition=2024", "--crate-type=staticlib", "--target", TARGET,
        "-O", "-C", "panic=abort", handler, "-o", archive,
    ], check=True)
    return archive


def link_runtime(obj, runtime):
    # Retain the crate's exports, but only the runtime code they call.
    symbols = subprocess.check_output([
        "arm-none-eabi-nm", "--defined-only", "--extern-only", obj,
    ], text=True)
    names = [line.split()[-1] for line in symbols.splitlines() if line.strip()]
    if not names:
        raise SystemExit(f"no exported symbols in {obj}")
    roots = obj.with_suffix(".keep")
    roots.write_text("".join(f"-u{name}\n" for name in names))
    elf = obj.with_suffix(".elf")
    subprocess.run([
        "arm-none-eabi-ld", "-Ttext=0x8000000", "--gc-sections", f"@{roots}",
        "-e", names[0], obj, runtime, "-o", elf,
    ], check=True)
    return elf


def check_crate(binary, root, work, cfg, panic_abort, runtime):
    package = tomllib.loads((root / "Cargo.toml").read_text())["package"]
    key = f"{package['name']}-{package['version']}"
    if key not in CASES:
        raise SystemExit(f"no test case for {key}")
    name = package["name"].replace("-", "_")
    mutations = [CASES[key]]
    if panic_abort and name == "arrayvec":
        # This #[track_caller] function must always abort, even though
        # the diagnostic location itself is outside the comparison.
        mutations.append((
            "arrayvec::extend_panic", "arrayvec.rs",
            'panic!("ArrayVec: capacity exceeded in extend/from_iter");',
            "return;",
        ))
    if panic_abort and name in ("byteorder", "byteorder_lite"):
        # Make each empty enum inhabited so that default() can return
        # normally instead of panicking. No value crosses the ABI.
        for marker in ("BigEndian", "LittleEndian"):
            definition = (
                f"pub enum {marker} {{}}\n\n"
                f"impl Default for {marker} {{\n"
                f"    fn default() -> {marker} {{\n"
            )
            mutations.append((
                f"<{marker} as core::default::Default>::default", "lib.rs",
                definition + f'        panic!("{marker} default")',
                definition.replace("{}", "{ /** Test value. */ Value }") + f"        {marker}::Value",
            ))

        # Rejecting a four-byte input changes only the panic boundary.
        read = "u32::from_be_bytes(buf[..4].try_into().unwrap())"
        mutations.append((
            "<BigEndian as ByteOrder>::read_u32", "lib.rs", read,
            f"assert!(buf.len() > 4); {read}",
        ))

        if runtime:
            mutations.extend([
                ("<LittleEndian as ByteOrder>::read_u32_into", "lib.rs",
                 "read_slice!(src, dst, u32, from_le_bytes);",
                 "read_slice!(src, dst, u32, from_be_bytes);"),
                ("<BigEndian as ByteOrder>::write_u32_into", "lib.rs",
                 "write_slice!(src, dst, u32, to_be_bytes);",
                 "write_slice!(src, dst, u32, to_le_bytes);"),
            ])

    def run(label, original, edits):
        check_sources(binary, work / label, package, original, edits, cfg, panic_abort, runtime)

    run(key, root / "src", mutations)
    if name == "arrayvec":
        # The published guard uses repr(Rust). Verify a separate build
        # with a specified field order, never guess from the object.
        fixed = work / "guard-layout" / "src"
        shutil.copytree(root / "src", fixed)
        file = fixed / "arrayvec.rs"
        source = file.read_text()
        guard = "struct WritebackGuard<'a> {"
        if source.count(guard) != 1:
            raise SystemExit(f"{key} expected one WritebackGuard declaration")
        file.write_text(source.replace(guard, "#[repr(C)]\n" + guard))
        run(f"{key}-repr-C", fixed, [(
            "<arrayvec::WritebackGuard as core::ops::drop::Drop>::drop",
            "arrayvec.rs",
            "*self.target = self.len as LenUint;",
            "*self.target = (self.len ^ 1) as LenUint;",
        )])


def check_sources(binary, work, package, original, mutations, cfg, panic_abort, runtime):
    key = work.name
    name = package["name"].replace("-", "_")
    changed = work / "src"
    shutil.copytree(original, changed)
    selected = []
    for function, file, before, after in mutations:
        selected.append(f"{name}::{function}")
        source = (changed / file).read_text()
        if source.count(before) != 1:
            raise SystemExit(f"{key} expected one mutation site for {function} in {file}")
        (changed / file).write_text(source.replace(before, after))

    for src, expected in [(original, "proved"), (changed, "mismatch")]:
        obj = work / f"{expected}.o"
        subprocess.run(
            [
                "rustc", f"--edition={package['edition']}", "--crate-name", name,
                "--crate-type=lib", "--target", TARGET, "-O", "--emit=obj",
                "-C", "panic=abort",
                "-C", "link-dead-code=yes", "-C", "symbol-mangling-version=v0",
                src / "lib.rs", "-o", obj,
            ],
            check=True,
        )
        image = link_runtime(obj, runtime) if runtime else obj
        output = image.with_suffix(".json")
        args = [
            binary, image, original / "lib.rs", "--crate-name", name,
            "--rust-cfg", cfg, "--json", output,
        ]
        if panic_abort:
            args.append("--rust-panic-abort")
        if expected == "mismatch":
            for function in selected:
                args.extend(["--only", function])
        run = subprocess.run(args, stdout=subprocess.PIPE, text=True)
        if run.returncode != int(expected == "mismatch") or not output.exists():
            raise SystemExit(f"unexpected cverif result for {image.name}\n{run.stdout}")
        report = json.loads(output.read_text())
        functions = report["functions"]
        for function in selected:
            found = [f["status"] for f in functions if f["name"] == function]
            if found != [expected]:
                raise SystemExit(f"{function} expected {expected}, got {found}\n{run.stdout}")
        if expected == "proved":
            counts = Counter(f["status"] for f in functions)
            coverage = report["binary_coverage"]
            print(f"{key}  {len(functions)} matched  {dict(counts)}")
            print(f"  {coverage['proved']} of {coverage['total']} code bytes proved")
        else:
            for function in selected:
                print(f"  changed {function} rejected")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cverif", default="cverif", help="path to cverif")
    parser.add_argument("--panic-abort", action="store_true",
                        help="compare terminal panic paths and test stricter buffer checks")
    parser.add_argument("--linked", action="store_true",
                        help="link core and compiler_builtins with a spinning panic handler "
                             "(requires arm-none-eabi-nm and arm-none-eabi-ld)")
    parser.add_argument("crates", type=Path, nargs="+", help=f"source roots for {', '.join(CASES)}")
    args = parser.parse_args()
    print(subprocess.check_output(["rustc", "--version"], text=True).strip())
    with tempfile.TemporaryDirectory(prefix="cverif-rust-") as directory:
        work = Path(directory)
        cfg = work / "target.cfg"
        cfg.write_bytes(subprocess.check_output(
            ["rustc", "--target", TARGET, "-O", "-C", "panic=abort", "--print", "cfg"]
        ))
        runtime = build_runtime(work) if args.linked else None
        for root in args.crates:
            check_crate(args.cverif, root, work, cfg, args.panic_abort, runtime)


if __name__ == "__main__":
    main()
