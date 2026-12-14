# cverif documentation

Start with the [README](../README.md) for what cverif is and a first run.

| Page | What it covers |
|---|---|
| [usage.md](usage.md) | Supported targets; inputs (ELF, raw, Intel HEX, S-records, `--symbols`, link maps); `--compile-commands`; the C standard and predefined macros; `__FILE__` and prefix maps; raw images and `--data`; the core (`--cpu`, `--fpu`); speed and limits; `--certify`; `--cache`; an index of every option |
| [rust.md](rust.md) | Rust example, export names, calling conventions, arithmetic and limits |
| [output.md](output.md) | A full example; what each status and summary line means; exit status; coverage files (`--lcov`, `--drcov`, `--json`) and what the two coverage figures count; `--explain`, `--dump`, `--dump-binary` and the JSON explanation; the assumptions a result may name |
| [compare.md](compare.md) | `--compare`: two binaries against each other, the assumptions, three-way comparison with the source, reviewing a patch, a source tree per image |
| [discovery.md](discovery.md) | `--discover`: finding and naming functions in an image without a usable symbol table, auditing a given table, discovery at the scale of a firmware |
| [constant-time.md](constant-time.md) | Marking functions and secrets (`include/cverif.h`, flags, marks in the symbol table), what is proved, results, functions given secrets, the timing model per core, what the compilers do |
| [micropython.md](micropython.md) | The real-firmware walkthrough: building MicroPython, results per build, what the numbers say |
| [how-it-works.md](how-it-works.md) | Symbolic execution and the prover, the memory model, certification, how the source is read (aliasing, signed overflow and -fwrapv, plain char, fitted functions, library functions, stack protector, locals the compiler fills, evaluation order), loops and recursion, merged conditionals, cut points, VLAs, hazards, endless loops, several addresses per name, library routines, linker stubs, start-up code, functions that return twice |
| [floating-point.md](floating-point.md) | IEEE semantics, NaNs and `--assume no-snan`, fused multiply-add, FPSCR, the hard-float calling convention |
| [assembly.md](assembly.md) | Assembly sources, naked functions, inline assembly with a meaning, system instructions, the `ASM-LINT` |
| [limits.md](limits.md) | Every known limit, including those of the comparison, discovery, the constant-time claim, VLAs and start-up code |
| [development.md](development.md) | Building, the test suites, CI sharding, the nightly run, `CVERIF_WORKPROF`, the cache `FORMAT` rule, commit conventions |
| [review-breaking-bad.md](review-breaking-bad.md) | A review of "Breaking Bad: How Compilers Break Constant-Time Implementations" against cverif's constant-time checking |
