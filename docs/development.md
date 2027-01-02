# Building and testing

```
cargo build --release
cargo test --release
```

CI splits the suite into shares that run side by side:
`python3 scripts/ci_shard.py --shard K --of N` runs share K, every test in a
process of its own; each test belongs to exactly one share, balanced by the
times in `scripts/test-times.tsv` (refreshed from the `test-times-*` artifacts
of a CI run). A nightly workflow runs the sweeps at full size
(`CVERIF_SWEEP=full`) and the MicroPython tests of `tests/upy.rs`.

Locally, `python3 scripts/ci_shard.py --jobs 4` runs the whole suite as one
share, four tests at a time, longest first across all test binaries. It
finishes well before `cargo test --release -- --test-threads=4`, which runs the
binaries one after another and waits for the longest test of each, and each
test process holds only its own test in memory.

The crate has no dependencies. The end-to-end tests compile the corpus in
`tests/corpus` at every optimisation level, require every function to be
proved, and require deliberately altered builds to be rejected. They cover:

- GCC for Cortex-M3, M0 and M4 at `-O0 -O1 -O2 -O3 -Os -Og`;
- the floating-point corpora (`float.c`, `hardfp.c`, mutants in `mutants_f.c`
  and `mutants_hf.c`) with GCC for `-mcpu=cortex-m4 -mfpu=fpv4-sp-d16` and
  `-mcpu=cortex-m7 -mfpu=fpv5-d16` with `-mfloat-abi=hard` and `softfp`,
  `-mcpu=cortex-m33 -mfpu=fpv5-sp-d16 -mfloat-abi=hard`, and the same three
  hard-float targets with clang, at every level (`-ffp-contract=off`); the
  floating-point decoder is cross-checked against `arm-none-eabi-objdump`;
- inline assembly (`tests/asm.rs`): GCC for Cortex-M0, M3 and M4 at every level and
  clang for ARMv6-M, ARMv7-M and ARMv7E-M, with mutants (a missing `cpsie`, a store
  moved out of a critical section, a wrong or reordered barrier, a changed naked
  handler, a supervisor call given the address of a local whose contents differ or
  are not read again); `tests/asm_roundtrip.rs` checks the assembler against GNU as, and
  `CMSIS_INCLUDE=<dir>` adds a test with a real `cmsis_gcc.h`;
- clang and GCC with a size-optimised Cortex-M0+ firmware command line
  (`-mcpu=cortex-m0plus -fropi -fno-jump-tables -mno-unaligned-access ...`),
  clang for `-mcpu=cortex-m3 -frwpi` and
  `-mcpu=cortex-m35p+nodsp -msoft-float -frwpi`, and GCC for
  `cortex-m35p+nodsp`, each at `-Oz -Os -O0 -O1 -O2 -O3`.

`tests/asm_src.rs` compares assembly files, naked functions and assembly
blocks with what GCC assembles from them (Cortex-M3 and M0+), with a mutant
of every kind of line; `tests/gaps.rs` holds reproducers of goals the prover
used to give up on and of GCC's function clones.

`tests/vla_asm.rs` covers variable-length arrays, `alloca` and inline
assembly with GCC and clang for Cortex-M0+ and M3 at `-O0 -Os -O2`, with
mutants of both and with hand-written frames that misplace the stack pointer.

`tests/ct.rs` builds the constant-time corpus with GCC and clang for Cortex-M0, M3 and M4 at
every level (with `-Wall -Wextra -Werror`, so the annotations of `include/cverif.h` cost a
compiler nothing) and expects each function's verdict, including where the compilers leak.

For the caller propagation regression in [#74](https://github.com/KarpelesLab/cverif/issues/74),
keep the original compilation database and constant-time marks together.
Check the JSON reports from Trezor 2.13.1 with the chains present in each image.

```sh
python3 scripts/check-ct-hmac.py secmon.json sha256
python3 scripts/check-ct-hmac.py firmware.json sha256 sha512 keccak ed25519 callback
```

The script checks that the initializers, update and finalization routines and
shared wipe were reached with the relevant callers. Missing edges, zero paths,
unchecked timing and timing violations fail the check. It accepts bounded
timing results for reproducing diagnostics and prints the status of each
function. The `ed25519` check requires the Keccak calls made by
`ed25519_sign_ext_keccak`. Its other operations are outside this check.
The `callback` check requires both public key callers and the signing caller
to reach the getter, their serialization routines and the shared callback.
Always inspect the report for incomplete proofs and other findings.

`tests/discover.rs` strips the symbols from linked images and measures what
`--discover` finds against the ELF file (function starts and `$t`/`$d` bytes),
damages symbol tables (entries deleted, sizes removed, addresses shifted, names
swapped) and requires each defect to be flagged and the repaired table to give
the original result, and checks that appended or hidden code is reported and
that data blobs are not called code.

`tests/loops.rs` requires loops (also unrolled with a remainder: clang `-O2`/`-O3`,
gcc `-funroll-loops`), recursion and callers of functions with loops to be proved by
induction, and `tests/redteam.rs` that loops wrong only late, in one unrolled copy, in
the remainder, or recursion wrong only below the first level are never `PROVED` (nor
`EQUIVALENT` in `--compare` mode).

`tests/randprog.rs` is random-program differential testing in the manner of
Csmith and YARPGen: `tests/support/randprog.rs` generates C programs without
undefined behaviour by construction (integer arithmetic of every width with
implicit promotions, guarded division, masked shifts, bounded loops, `switch`
and `goto`, structures, unions, bit-fields, arrays and pointers, static and
external functions, peripheral registers), which are built with GCC and clang
for Cortex-M0, M3 and M4 at `-O0 -O1 -O2 -O3 -Os -Oz`. No mismatch,
unsupported construct or data difference is allowed; bounded and inconclusive
results are counted. A fixed set of seeds runs with the other tests, and the
reduced programs of the bugs it found are in `tests/corpus/randprog`. A longer
campaign runs with
`CVERIF_RANDPROG=<seeds> cargo test --release --test randprog campaign -- --nocapture`
and saves each failing program, with a line-by-line reduction, to
`target/tmp/randprog-fail` (the variables it reads are listed at the top of
`tests/randprog.rs`).

Tests skip themselves when the compiler they need is not installed. A cross
compiler without C library headers (an `arm-none-eabi-gcc` without newlib)
needs the minimal ones in `tests/corpus/include` on its include path:
`CPATH=$PWD/tests/corpus/include cargo test --release`.
The tests keep the objects they compile in `target/tmp/cc-cache`
(`tests/support/cc_cache.rs`), keyed on the compiler, its arguments, its sources
and every header it read, and shared by all test binaries across runs;
`cargo clean` empties it and `CVERIF_TEST_CC_CACHE=0` turns it off.
The build for the `musl` targets has an allocator of its own (`src/mem/heap.rs`,
see [limits.md](limits.md#general)), which CI does not build into an executable:
its unit tests run on every target (`cargo test --release --lib mem::`; one of
them checks every block of threads that allocate, resize and free in no order
against a model of the blocks held, `tests/support/alloc_model.rs`), the same
sequence runs on the allocator of a whole process in `tests/alloc_model.rs`
(which is that allocator when the test itself is built for such a target:
`cargo test --release --target x86_64-unknown-linux-musl --test alloc_model`),
and `tests/map_count.rs` measures the memory mappings of a run of a second
executable too where `CVERIF_TEST_MUSL` names one (`cargo build --release --bin
cverif --target x86_64-unknown-linux-musl`, then
`CVERIF_TEST_MUSL=$PWD/target/x86_64-unknown-linux-musl/release/cverif cargo
test --release --test map_count --test out_of_memory`; `tests/out_of_memory.rs`
runs that executable under a limit on its address space, where a function is
given up and the ones after it must still be verified).
`tests/core_fuzz.rs` checks the term normaliser and the prover against an
independent reference evaluator. `tests/certify.rs` verifies part of the corpus
with `--certify`; `CVERIF_CERTIFY=1 cargo test --release` certifies every proof
of the whole suite.
The SAT solver checks both sides of the trail cut before backtracking.
As it removes each decision level, it checks every assignment against
that level and requires a reason after the first assignment. Conflict
analysis stops if a clause uses a level above the current one or if it would
resolve past the start of that level. These checks run in release builds too.
The function becomes INCONCLUSIVE with a description of the broken state.
With `CVERIF_SAT_RECORD=<dir>` each solver records its calls, including the one
that triggers a failed state check. It saves them in `<dir>` when a check fails
or when the solver is dropped during panic unwinding. If the caller catches
a panic in a search or unit propagation, dropping the solver later also saves
the record. With `CVERIF_SAT_RECORD_ALL` as well, every solver saves its
record on drop. The first save creates the directory and any missing parents.
When two focused solves use the same list of variables in the same order,
the second records a reference to that list. Use the current replay code for
these records. It also reads older records with a full list per call.
If saving fails, cverif reports the directory and the error on standard error
and keeps the original solver diagnostic.
`CVERIF_SAT_REPLAY=<file> cargo test --release --lib replay_a_record -- --nocapture`
reads one call at a time and checks the solver's whole state at every step.
For a large record, set `CVERIF_SAT_REPLAY_FAST=1` as well to try the ordinary
release checks first. Both modes report counts of solves, conflicts, decisions
and propagations. The solver is deterministic given its calls. If the failure
recurs, replay with the full checks to locate the first inconsistent state.
At every compaction of the clause arena the solver checks that each clause is
watched by exactly its first two literals and that each watcher refers to a
retained clause. Each blocker's literal must belong to that clause and
differ from the watched literal. A blocker can remain valid after the
other watch moves. Before a binary watch propagates a literal or reports
a conflict, the solver checks both literals against the live clause.
If propagation detects an invalid watch, the solver saves the
record before raising the internal error. The diagnostic identifies the
clause, the lists watching it and the number of compactions. The solver
refuses further calls after a panic. With `CVERIF_SAT_CHECK`
set, every solver checks its whole state before and after each solve and reports the
first solve around which it is broken: a walk over every clause and watch list each
time, for finding where a state breaks and not for ordinary runs.
`CVERIF_SAT_STRESS=<rounds> cargo test --release --lib large_circuits_solved_in_pieces --
--nocapture` drives solvers of the sizes the prover's reach as the prover drives them
(clauses added between solves, assumptions, focused solves, budgets, facts, models
excluded), the whole state checked at every step and every answer compared with what
the circuits compute, `<rounds>` times over with other seeds (`CVERIF_SAT_STRESS_SEED`).
`tests/qemu_diff.rs` runs random Thumb
instructions, IT blocks and short sequences on QEMU's Cortex-M0, M3, M4 and M33
boards (`qemu-system-arm`) and compares registers, flags, memory and faults with
the symbolic executor, which is given each board's core (instructions the core
lacks must trap on both sides; the M4 and M33 harnesses enable the floating-point
unit, so floating-point instructions are compared there too);
`CVERIF_QEMU_CASES=<n>` sets the cases per core (default 10000).
`tests/redteam.rs` (`instructions_the_core_lacks_are_not_proved`) patches
instructions a core lacks into otherwise correct functions (Thumb-2 on Cortex-M0,
DSP on Cortex-M3 and `cortex-m33+nodsp`, floating point on Cortex-M3 and soft-float
Cortex-M4, double precision on FPv4-SP): none may be proved.

## Where a function's work goes: `CVERIF_WORKPROF`

The work limit (`--work-limit`, see [usage.md](usage.md#speed-and-limits)) counts terms
built and solver propagations. With `CVERIF_WORKPROF` set, the work done is attributed to
the innermost open scope (the phases such as `induction` and `joins`, C expression
evaluation `c-eval`, machine instructions `thumb-exec`, memory reads `read@` and solver
questions `q@` with their callers) and a table is printed on stderr at the end of each
function, with the new terms by scope and kind of node, each question that took more than a
million propagations and each read that built more than 200 terms. `CVERIF_WORKPROF_FACTS`
adds the assumptions of those questions, `CVERIF_WORKPROF_FULL` their goals in full,
`CVERIF_WORKPROF_DAG` the goals as a list of shared nodes, and `CVERIF_WORKPROF_BT` (a build
with debug information) samples where terms are made. Nothing it does changes a result; see
`src/workprof.rs`.

Each attempt at a function (a modular attempt, one that follows a callee, the exploration
with merged regions, another order of evaluation) also prints one `workphases` line: its
outcome (with `by-induction` where the induction proved it), then the work done when each
phase began, e.g. `paths@0 d1:0:2@165 … induction@402 after-induction@22800 d4:5:24@23100
joins@30010 end@51200`. `dD:P:E` closes the round of depth D (P paths proved, E explored so
far); `culprit` marks where a callee to follow was found (the attempt ends there and the
next one follows it), `by-joins` where the cut at joins proved the function. The work of a
phase is the difference to the next mark. A line per attempt is what tells whether a
function left bounded ran out in the induction, in the deeper rounds after it, or in the
cut at joins (each of which has an allowance of its own: see `verify_attempt`).

Inside the induction, the scopes `explore0`/`explore1` (the short and the long whole path
round the loops, each with its `blind` and `steered` search and a `blind2` that goes on with
what is left), `explore-copy`, `build-cut`, `attempt` and `prefix-stage` (with its `prefix`
searches) split the table further, and the `workphases` line ends, after ` | `, with notes on
how they went: `x0:b4217!+s0=B3/h7285` (short path: the blind search used 4217, `!` found a
path that is all that is wanted, `~` one that goes round a loop; the steered search used 0;
the path kept came from the blind (`B`) or the steered (`S`) search, with its score, or
`none`; `h` the blind search's allowance), `alt7@9200` where the plans of the other
search's path were added (how many), `cuts-full96` where an attempt wanted more cut points
than it may have (the limit), `a[48d2]events@8900` per plan attempted (the cut
addresses, low 16 bits; the failure code or `ok`; the work when it ended) and
`P@15507 Pevents@22899` for the stage that cuts at path prefixes.

## Rust source tests

Run `cargo test --release --test 'rust*'` for raw Thumb fixtures, mixed C
and Rust files, Cargo configuration and compiler-generated objects.
Install the targets with `rustup target add thumbv6m-none-eabi
thumbv7em-none-eabi thumbv7em-none-eabihf` for the object tests.
CI installs all three. The slice and iterator tests include
size-optimized builds for Cortex-M0 and Cortex-M4.
The remaining Rust tests run without them.

## The cache format

`src/cache.rs` holds a `FORMAT` number that is part of every cache key and of every stored
entry. Bump it in the commit that changes the stored format, the meaning of a key, or
anything that can change a verdict (a new proof rule, a changed model): an old entry must
never be taken for a result of the new code.

## Commits

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/)
(`<type>(<scope>): <what is now true>`); release-plz builds the changelog from them, and
`!` after the type marks a breaking change to the public API or the command line. History is
kept linear (rebase, no merge commits).

### Rust crate checks

`scripts/rust-crates.py` compares published `no_std` crate sources with
optimized Thumb objects. It needs Python 3.11 or later, a built cverif,
the `thumbv7em-none-eabi` Rust target and local source directories.
Pass one or more of the versions below. The script does not fetch
packages or run Cargo or build scripts.

```sh
python3 scripts/rust-crates.py --cverif target/release/cverif \
    "$sources/arrayvec-0.7.9" "$sources/byteorder-1.5.0" \
    "$sources/byteorder-lite-0.1.0" "$sources/memchr-2.8.4"
```

The script enables `-C link-dead-code=yes` to retain unused inline
functions and uses v0 symbol names. For each crate it reports the
number of functions matched, each verdict count and proved code bytes.
It requires a proof for a selected function, changes its implementation
in a temporary copy, recompiles and requires a mismatch against the
original source. Other functions can be unsupported, bounded or
unmatched. The totals depend on rustc and the code it emits.

For arrayvec, the script also builds a separate temporary variant marked
`-repr-C`. It gives `WritebackGuard` an explicit field order with
`#[repr(C)]` and checks that flipping the low bit of the length written
on drop produces a mismatch. The published guard has no layout attribute,
so the verifier cannot use these offsets for the original build.

Add `--panic-abort` to check the same objects with the
[`--rust-panic-abort` assumptions](rust.md). The script explicitly
compiles with `panic=abort` in both runs. In this mode it also adds a
stricter length check to the big-endian `read_u32` in each byteorder
crate. A four-byte buffer then panics even though the original function
returns normally. The script gives the empty enums `BigEndian` and
`LittleEndian` one variant each and changes their `Default` methods to
return that variant. In arrayvec it changes the `#[track_caller]` helper
`extend_panic` to return normally. Each change must produce a mismatch.

Use `--linked --panic-abort` to check the final ELF for each original
crate and each mutation. This mode needs `arm-none-eabi-nm` and
`arm-none-eabi-ld`. The script retains every exported symbol in the
crate object and links the required parts of `core` and
`compiler_builtins` with a panic handler that loops on
`core::hint::spin_loop()`. This exercises both the linked memory
helpers and the terminal panic path. The ELF coverage includes the
linked runtime code.

For both byteorder crates the linked check also reverses the byte order
in `LittleEndian::read_u32_into` and `BigEndian::write_u32_into`. Each
original must prove and each change must give a mismatch. These exercise a
slice copy that rustc can lower to a runtime call and a loop that swaps
bytes in each word.
