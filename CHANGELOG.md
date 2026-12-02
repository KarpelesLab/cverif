# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- `--cache DIR`: results kept between runs under a key that covers everything a proof can depend on.
- `--discover` on large stripped images: entry points from function pointers in constant data,
  constant objects located by content, call-graph candidates, `conditional` and `by-calls` matches.
- Coverage by source directory and the objects with most unproved code, in text and JSON.
- `--compare`: read-only objects that differ only in pointers to the same things are the same
  (also when they point to each other in cycles); functions made of the same instructions are equivalent.

### Changed
- Translation units are preprocessed in parallel; startup on a 100-file project went from 4.5 s to 0.7 s.

## [0.0.3](https://github.com/KarpelesLab/cverif/compare/v0.0.2...v0.0.3) - 2026-12-02

### Other

- MicroPython numbers after the merge
- Merge master (VLAs, alloca, inline assembly, returns-twice) into wt-upy
- Merge branch 'wt-vla'
- Merge fixes: formatting, lint, MicroPython floors
- Merge branch 'master' into wt-upy
- trying cverif on MicroPython
- Merge remote-tracking branch 'origin/master'
- Merge master into wt-upy
- Addresses within one local object compare by offset
- walk the new expression kinds (alloca, assembly events)
- Merge master into wt-vla
- Report what each modular result rests on; mutant tests for calls compared as calls and for cross-unit type compatibility
- Structural type compatibility across units, store-against-load aliasing, pointer arithmetic does not wrap, --typed-memory, --no-modular
- 16-bit branch relocations at the end of a section
- system instructions spelled as objdump does; unnamed special registers are not decoded
- Devirtualise only through compatible types; variadic areas die with their activation
- Follow callees the binary runs inline after guessing a pointer; a constant null pointer dereference is undefined; no-store ranges per segment
- tests against the ELF truth, damaged tables and hidden code; README
- Accesses below the stack pointer are refused; registers an assembly routine keeps; tests and README for VLAs and inline assembly
- MicroPython regression tests, script and scoreboard; library entry points, overflow built-ins, inline definition rules
- VLA and asm corpora with mutants; frame checks for a computed stack pointer
- Variable-length arrays and alloca: objects of dynamic size on both sides
- recover functions, data and names from images without a usable symbol table
- Fortified printf builtins, printf length contract, directives in macro arguments, attribute statements, cross-unit struct initialisers
- Compare calls to separately verified functions as events; witness for structural mismatches; fortified calls; declared-type aliasing for exposed locals
- Inline assembly: system instructions as events, functions written in assembly, calls that may return twice
- Front end: lenient per-file parsing, compiler predefines from the image, inline definitions, flexible array initialisers
- Raw images with symbols only: bytes nothing accounts for count as unproved
- Compare mode: stores above the entry stack pointer are compared (assumption caller-stack)

## [0.0.2](https://github.com/KarpelesLab/cverif/compare/v0.0.1...v0.0.2) - 2026-12-02

### Added

- verify soft-float C code against its machine code
- IEEE-754 floating point in the term language and the prover

### Other

- Unknown helper results are a function of the helper's arguments
- compare-mode pairs; object files written under unique names
- Merge master into wt-redteam
- build objects atomically (parallel tests raced on the same file)
- keep the l_crc8 mutant as a regression object
- Loop-step paths measure the frame from the entry stack pointer
- explanations, nested stack escapes, return garbage, tests and README
- Merge master (a5bdeeb) into wt-bin2bin
- Merge master into wt-redteam
- step budget, README section
- Merge branch 'master' into wt-redteam
- Merge branch 'master' into wt-bin2bin
- Binary-to-binary comparison: tests, pairing of statics, table pointers, three-way callers
- parameter names for narrow arguments
- Merge master (35932aa) into wt-explain
- Binary-to-binary comparison: cverif --compare old new [sources]
- no trailing padding after terms without a value
- Fuzzing of bounded products and their ranges
- Expose the symbolic representation: --explain, --dump, --dump-binary
- Merge branch 'master' into wt-arith
- Product ranges, range-decided comparisons, magic division of bounded products, narrowed signed division; realworld gaps shrunk
- loops that go wrong late, in an unrolled copy or one step past the exit must not be proved by induction
- Merge master (86e9855) into wt-bin2bin
- Merge master into wt-redteam
- Machine hooks for binary-to-binary comparison: address remapping and peripheral access log
- parse with the ABI variant the binary records
- Shrink verification thread stacks from 512 MB to 32 MB; README: loops by induction
- Cap the prover's circuit size; mutation campaigns limited to 8 threads and tight budgets
- Merge master (front end) into wt-loops; one activation path for functions and proof segments
- Merge master into wt-arith
- Fix overflow in the signed range of wide sums (found by the fuzzer); regression test
- binaries that are right only under over-broad aliasing / non-null / frozen-static assumptions; far-sp stores; realistic corpus in the campaign
- Merge branch 'master' into wt-redteam
- A store a megabyte or more below the entry stack pointer is not in the frame
- Merge master (memory model) into wt-loops; induction respects exposure, guards, restrict and stack clobbers
- Merge master (8ccbd69) into wt-front
- Merge branch 'master' into wt-redteam
- Loop induction under work budgets: half of the remaining work and time, forget solver give-ups afterwards
- Merge master into wt-arith
- Targeted fuzzing of the arithmetic normal forms; pointer differences divided whole
- Realistic corpus regression test; #if unsigned arithmetic, variadic macro arguments, offsetof subscripts
- Merge master into wt-alias
- lint, callee result shaping in the concrete comparison
- Firmware inputs: .bss has no load image; refuse HEX/S-record files that give an address two values
- Merge master into wt-front; --list-unsupported, quiet EPIPE, conformance tests
- Helper models: keep the defined result where the path excludes the undefined case; work limits in red-team tests
- Merge master into wt-alias; memory corpus moved to tests/corpus/memory
- Arithmetic corpus test matrix and arithmetic mutants
- Merge branch 'master' into wt-arith
- Double-word division by divisors of 2^32-1, clz zero tests, linear forms for arithmetic done in halves
- Merge branch 'master' into wt-redteam
- Runtime helpers return an unknown value where their result is undefined
- Exact pointer differences; structures do not overlap unrelated objects; Clang local statics
- Merge branch 'master' into wt-loops
- Merge performance work: parallel verification, work budgets, solver shortcuts
- Front end: per-function unsupported, variadic definitions, statement expressions, typeof, _Generic, K&R, wide strings, aligned, preprocessor extensions
- Merge branch 'master' into wt-redteam
- relocation retargeting; pointer arguments, structure padding and undefined conversions in the concrete comparison
- Merge branch 'master' into wt-loops
- Loop induction: peeled and unrolled loops, refined linear facts, branch-condition facts, tests
- describe the memory model and --mmio
- Red-team tests: adversarial binaries, coverage arithmetic, sampled mutation campaign
- Linked ELF: the section view must match what the program headers load
- Report stores outside the structure-result object as a mismatch
- Memory model: stack ownership, peripheral accesses, padded structure arguments
- Merge master into wt-link; firmware tests (gcc and clang, every input form, mutants, byte patches)
- Merge master into wt-loops
- Merge branch 'master' into wt-perf
- Merge branch 'master' into wt-redteam
- Report stores into the caller's stack frame as a mismatch
- Refuse architecturally unpredictable encodings and interworking branches to even addresses
- Machine-code mutation campaign tool (examples/mutate)
- build-configuration report (compiler, target, flags, contradictions)
- Probe only arithmetic-heavy queries, with throttling; document limits
- Merge master into wt-arith
- fix multiplier operand roles by significant bits
- Merge master into wt-alias
- Merge master into wt-perf
- Merge master into wt-detect; share one .ARM.attributes parser
- identify compiler, target and build flags with evidence (work in progress)
- Merge master into wt-front
- Prove input-dependent loops by induction over a cut-point simulation relation
- C-side aliasing guarantees: TBAA, restrict, frozen statics, non-null dereference, distinct objects
- Const objects are not stored to; more realistic corpus modules (wip)
- Merge branch 'master' into wt-link
- state precisely what proofs and counterexamples rest on
- Parallel verification, deterministic work budgets, counterexample candidates
- Merge master into wt-link
- String literals located through data pointers and compared by content; unlocated objects never give a mismatch
- Remainder tests, widening multiplies, narrow arguments, disjoint-or and extract/concat merges
- Whole-firmware inputs: per-unit symbol binding, linked ELF details, HEX/S-record/map
- Signed division normal forms: negative divisors, signed ranges, sign-extension of non-overflowing sums
- lint
- Differential test of the Thumb executor against an independent interpreter
- Memory model: exposed locals alias pointers obtained after the escape
- Follow the binary's enum-size ABI; range and nested designators; driver and state-machine corpus
- Bit-counting builtins, bswap fix, alignment and same-type non-overlap assumptions; first realistic corpus
- Arithmetic corpus; bit-count builtins, exact pointer differences, removed const tables

## [0.0.1](https://github.com/KarpelesLab/cverif/compare/v0.0.0...v0.0.1) - 2026-12-02

### Other

- Coverage output: --lcov (source), --drcov (binary), --json (full report)
- add badges
- Firmware profiles: clang and gcc, ROPI/RWPI, Cortex-M0+/M35P, all -O levels
- Bump actions/upload-artifact from 4 to 7 in the actions group
- update limits and test description
- Merge external-call work: escaping locals, runtime helpers, Cortex-M0/M4
- Merge master; structures returned through memory by external functions
- formatting and lint
- Core fuzzing: memory shapes, seeds; fix mixed-width load addresses
- Fuzz the term normaliser and the prover against a reference semantics; fix two unsound rewrites
- External calls: escaping locals, runtime helpers, string literals, Cortex-M0/M4
- Structures by value, bit-fields, case ranges, compound literals, volatile objects
- Resolve computed jumps by enumerating their feasible targets
- Calls through function pointers
- use real tool output in the examples
- Model memory helpers, flatten sums, document the tool
- Shallow-first loop exploration, ROM refinement, polynomial normal form; more corpus
- Prove division-by-constant sequences; add flag detection tests
- Add symbolic executors and the equivalence driver; first end-to-end proofs
