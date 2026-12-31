# cverif

[![CI](https://github.com/KarpelesLab/cverif/actions/workflows/ci.yml/badge.svg)](https://github.com/KarpelesLab/cverif/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/cverif.svg)](https://crates.io/crates/cverif)
[![docs.rs](https://img.shields.io/docsrs/cverif)](https://docs.rs/cverif)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

cverif checks the work of a compiler. Given C source, a
[supported subset of Rust](docs/rust.md), or both, and a compiled binary,
it **proves** that the machine code computes exactly what the source
says — for every input, not for a sample of inputs — and reports how much of
the source and of the binary the proofs cover.

It answers two questions at once:

- *Did the compiler do its job?* A miscompilation shows up as a function whose
  machine code provably differs from the source, with a concrete input that
  demonstrates the difference.
- *Is this binary really built from this source?* Code in the binary that no
  proof reaches (a patched function, an added trigger value, a changed table)
  lowers the binary coverage or is reported as a mismatch.

A wrong `PROVED` is the one thing cverif must never say: what it cannot decide is
reported as `BOUNDED`, `INCONCLUSIVE` or `UNSUPPORTED`, never guessed, and a verdict that
rests on an assumption (a callee's own proof, the compilers' aliasing rules, ...) names
it on its line. cverif does not contain or invoke a compiler and does not trust one.
It targets ARM Thumb (Cortex-M0 to M33/M35P). C builds with GCC and clang
include `-fropi`/`-frwpi` and hardware or software floating point
([details](docs/usage.md#supported-targets)). For Rust, start with
[`no_std` integer functions](docs/rust.md) built by rustc.

## Install

```
cargo install cverif
```

or download a prebuilt binary (Linux and Windows on x86_64 and aarch64, macOS universal)
from the [releases page](https://github.com/KarpelesLab/cverif/releases). The crate has no
dependencies and needs Rust 1.95 or later.

## Quick start

Compile as usual, then give cverif the binary and the sources (with the include
directories and macros the build used):

```
$ arm-none-eabi-gcc -mthumb -mcpu=cortex-m3 -O2 -c control.c
$ cverif control.o control.c
PROVED       nested            28 bytes     7 paths       0 ms
PROVED       dense_switch      50 bytes     8 paths       0 ms
...
BOUNDED      sum_n             24 bytes    40 paths      62 ms  loop bound (40 branches per path); 40 paths proved

functions:       10 proved, 2 bounded, 0 mismatched, 0 inconclusive, 0 unsupported
source coverage: 100.0%  (71 of 71 statements and branches proved)
binary coverage:  99.0%  (287 of 290 code bytes proved)
score:           99.5 / 100
verdict:         no difference found (2 functions unproved)
```

A binary built from a source with one extra line, `if (key == 0x5ec2e7u) return 1;`,
is rejected, and the counterexample is the trigger value itself:

```
MISMATCH     m_backdoor     28 bytes     2 paths       0 ms  return value: source gives 0x0, binary gives 0x1 for r0=0x5ec2e7 r1=0xfffff000
```

A whole firmware works the same way, `cverif firmware.elf src/ -I include -D BOARD=2`, or
with the build's own compilation database, `cverif firmware.elf --compile-commands
build/compile_commands.json`. The exit status is 0 when no difference was found, 1 when
the binary provably differs, 2 on usage or input errors. Each `--only` name
must select a function. A missing name makes an otherwise successful run
exit 2, even if another name matched. A score of 100 and exit status 0
can still leave functions unproved. Check the per-function results for
unresolved calls and other gaps.

To verify a Rust object, use `cverif mix.o mix.rs`. C and Rust files can be
checked together, for example `cverif firmware.elf app.c mix.rs`. For Cargo builds,
`--cargo-messages build.jsonl` reads crate roots and build settings.
Standalone files assume `-C overflow-checks=off` unless you supply
`--rust-overflow-checks`. The [Rust guide](docs/rust.md)
includes a runnable example and lists supported syntax and ABI limits.

## Verdicts

| Status | Meaning |
|---|---|
| `PROVED` | every path explored on both sides, every effect proved equal |
| `BOUNDED` | no difference on the paths explored before a limit (typically a loop not proved by induction) |
| `MISMATCH` | the machine code provably behaves differently; a concrete input is given |
| `INCONCLUSIVE` | the verifier could establish neither equivalence nor a mismatch, for example because a library contract remains unproved |
| `UNSUPPORTED` | the function uses something cverif does not model yet |

Functions marked constant time can also be a `CT-VIOLATION`. See
[docs/output.md](docs/output.md) for the full report, the coverage figures and the
assumptions a verdict may name.

## Most-used options

| Option | |
|---|---|
| `-I`, `-D`, `-U`, `-include`, `-std=` | read the sources as the build did |
| `--compile-commands <file>` | take sources and per-file flags from `compile_commands.json` |
| `--symbols <file>`, `--base <hex>` | symbol table (`nm` output or link map) and load address for raw, HEX or S-record images |
| `--cpu <name>`, `--fpu <name>` | the core, when the image does not record it |
| `-v`, `--explain[=fn]` | list what is not proved; explain why, with both sides and the counterexample |
| `--json`, `--lcov`, `--drcov <file>` | machine-readable report and coverage |
| `-j <n>`, `--work-limit <units>` | parallelism and the per-function effort budget |
| `--cache <dir>` | reuse results whose inputs did not change |
| `--compare <old> <new>` | are two binaries observably equivalent? |
| `--discover` | find and name the functions of an image without a usable symbol table |
| `--constant-time <fn>[:params]` | prove the machine code runs in constant time with respect to secrets |

Every option: [docs/usage.md](docs/usage.md#option-index) and `cverif --help`.

## Documentation

- [Usage](docs/usage.md): inputs, per-file flags, the core, limits, `--certify`, `--cache`
- [Rust](docs/rust.md) for ARM Thumb and mixed C/Rust builds
- [Reading the results](docs/output.md): statuses, coverage, `--explain`, `--dump`, JSON
- [Comparing two binaries](docs/compare.md): `--compare`, with or without the source
- [Images without a usable symbol table](docs/discovery.md): `--discover`
- [Constant-time code](docs/constant-time.md): marking secrets, what is proved, timing model
- [Trying it on real firmware: MicroPython](docs/micropython.md)
- [How it works](docs/how-it-works.md), [Floating point](docs/floating-point.md), [Assembly](docs/assembly.md)
- [Current limits](docs/limits.md)
- [Building and testing](docs/development.md)

The full index is [docs/README.md](docs/README.md).

## Building and testing

```
cargo build --release
cargo test --release                      # tests skip themselves without a cross compiler
python3 scripts/ci_shard.py --jobs 4      # the whole suite, faster, as CI runs it
```

The tests need `arm-none-eabi-gcc` and/or clang; see
[docs/development.md](docs/development.md).

## License

MIT
