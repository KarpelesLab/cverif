# Trying it on real firmware: MicroPython

[The benchmark script](../scripts/micropython.sh) fetches MicroPython v1.29.0
at a pinned commit and builds its `ports/minimal` firmware for Cortex-M4 with
the port's own Makefile. It gives cverif the linked ELF and all 140 C files
the build compiled. Each run writes `report.txt` and `report.json` in its work
directory.

```sh
cargo build --release
JOBS=4 WORK_LIMIT=30000 scripts/micropython.sh /tmp/upy-os
JOBS=4 WORK_LIMIT=30000 OPT=-O2 scripts/micropython.sh /tmp/upy-o2
JOBS=4 scripts/micropython.sh /tmp/upy-default
JOBS=4 OPT=-O2 scripts/micropython.sh /tmp/upy-o2-default
```

The script needs `arm-none-eabi-gcc` with newlib headers. Set `CVERIF` to the
path of the release binary if Cargo uses a custom target directory. The
regular tests in [tests/upy.rs](../tests/upy.rs) use small reproducers and
run offline. All three end-to-end tests can reuse the first build.

```sh
CVERIF_MICROPYTHON=/tmp/upy-os/micropython \
  cargo test --release --test upy micropython_minimal -- --ignored
CVERIF_MICROPYTHON=/tmp/upy-os/micropython \
  cargo test --release --test upy micropython_all_functions -- --ignored
CVERIF_MICROPYTHON=/tmp/upy-os/micropython \
  cargo test --release --test upy micropython_stripped -- --ignored
```

The first test checks the coverage floor at 30,000 work units. The second
uses the default work limit and checks every function and its dependencies
on the pinned GCC `-Os` build. The compiler version and target matter
because they determine the machine code cverif has to match.
Set `CVERIF_CERTIFY=1` on the second test to check the solver's UNSAT
answers as well. The [nightly workflow](../.github/workflows/nightly.yml)
runs this certified check and prints the number of answers checked.

The third test starts from `firmware.bin` without a symbol table. It
checks [recovered names](discovery.md#stripped-micropython) against the
ELF and measures how many functions verify with that table at 30,000
work units. The results below use the linked ELF and its own symbols.

## GCC on Cortex-M4

These runs used cverif `96ac00f7` and GCC 16.2.1. They used eight
verification jobs, except for the default-budget `-O2` run, which used
ten. The default-budget `-Os` run allowed 900 seconds per function.
The port builds with `-Os` by default. The work limit applies to each
function. A retry that follows a callee starts a new attempt, so the
total work reported for a function can exceed that limit. The column
headed **All callees proved** counts proofs with `unconditional` set in
the report. These still depend on the build and language assumptions.

| Build | Work limit | Functions | Proved | All callees proved | Bounded | Binary coverage | Source coverage |
|---|---:|---:|---:|---:|---:|---:|---:|
| `-Os` | 30,000 | 643 | 638 | 591 | 5 | 91.7% | 89.9% |
| `-O2` | 30,000 | 602 | 581 | 199 | 21 | 84.7% | 84.3% |
| `-Os` | 500,000 (default) | 643 | 643 | 643 | 0 | 99.98% | 99.5% |
| `-O2` | 500,000 (default) | 602 | 583 | 199 | 19 | 88.2% | 88.4% |

All runs parsed every source file, compared 223 initialised objects without
a difference, and reported zero `MISMATCH`, `INCONCLUSIVE` or `UNSUPPORTED`
functions. [Binary coverage](output.md#what-the-two-coverage-figures-count)
includes about 12 KB of constants in the text section that match the source,
including the parser's tables, the qstr pool, module dictionaries and string
literals.

## What the numbers say

### How the work limit affects coverage

At `-Os` and 30,000 work units, 60,755 of 66,255 bytes are proved.
Five functions account for 5,486 of the 5,500 remaining bytes.

| Bounded function | Unproved bytes |
|---|---:|
| `mp_execute_bytecode` | 3,212 |
| `mp_parse` | 1,066 |
| `mp_compile` | 556 |
| `mp_setup_code_state` | 476 |
| `mp_call_method_n_kw_var` | 176 |

The lexer (`mp_lexer_to_next`) and formatter (`mp_obj_str_format_helper`)
now prove at this budget. The lexer uses cut points inside inlined
functions. The formatter reuses paths found during loop induction to
choose joins where it can split the proof into smaller segments.

The same run proves 8,021 of 8,924 source statements and branches. The
report lists another 229 definitions (921 statements and branches) without
code in the image and 164 statements ruled out by constant conditions. The
latter include 30 newly recognised cases where both sides of an integer
comparison are constant. Both groups are excluded from source coverage.
Seven additional source points and 34 bytes in `mp_convert_member_lookup`
are now reached because the verifier recognises compatible records declared
in different translation units. The proofs cover the
[assembly](assembly.md) in `nlr_push`, `nlr_jump` and the reset handler,
as well as GCC's individual `.isra` and `.constprop` clones.

With the default work limit, cverif proves all five. The parser proof
covers 257 paths, all 278 source points in `py/parse.c` and all 1,342
non-padding bytes of `mp_parse`. It follows a helper that could change
a field visible at the next call. The compiler proof covers 96 paths
across the passes GCC inlined into `mp_compile`. It checks that the
pointers and lengths retained by inner loops agree with the source, even
when other code can reach a local through a pointer.

The default run covers 66,229 of 66,243 bytes. The one-decimal summary
rounds this to 100.0%. Ten bytes in `Reset_Handler` copy initialised
data, but the `.data` section is empty. The other four bytes are the
jump-table entry for `MP_UNARY_OP_NOT` in `mp_unary_op`. The function
handles that operation before the switch. Neither lies on a proved path.
Of 8,924 source statements and branches, 8,877 are covered. The 47
uncovered points include the empty copy loop, unreachable cases in the
lexer and returns after calls that never return. The verifier keeps them
in the denominator.

At `-O2` and 30,000 units, GCC sometimes puts a conditional arm before
the common loop body. In `compile_import_from` both addresses look equally
good on the first path. Choosing the one every cycle passes lets the
verifier cover the paths that skip the arm too.

In `mp_unpack_ex`, the two ways of unpacking a sequence have separate
loops. Sampling paths through successive loops lets the verifier use
the state left by one loop to propose a relation for the next. This
proves the function at 30,000 units. At 500,000, cverif also proves
`mp_obj_int_formatted` and `str_rsplit`.

The 19 bounded functions at `-O2` include `mp_repl_autocomplete`.
Its completion search calls `strncmp` between calls that receive
addresses of locals. Counting calls separately from changes to world
memory keeps a pointer returned earlier from aliasing a later local.
The search now verifies 354 paths before reaching the path limit.
The `-O2` parser also hit the wall-clock limit on this machine. The
other 18 functions stopped at work, path or step limits.

### How callee proofs affect the result

When a function has its own definition in both the source and the binary,
cverif checks the caller's arguments, memory and order of calls and proves
the callee separately. With `--no-modular`, the verifier follows calls on
both sides. For recursion, the proof assumes the recursive calls are correct
and makes no claim about termination.

The report names dependencies on unproved functions on the caller's line
and in the JSON (`modulo`, `unconditional`). At `-Os` and 30,000 work units,
591 of the 638 proofs depend only on proved functions. The other 47 rely on
at least one bounded function.

The largest gaps by caller count are different on the two builds. To
count them, follow `modulo` from each proved function through proved
callees, stopping at the first bounded function on each route. Count
each starting function once per bounded dependency, even when several
routes reach it.

- At `-Os` and 30,000 units, 35 proofs depend on `mp_compile`. For 20
  of them it is the only bounded dependency reached this way.
- At `-O2` and 500,000 units, 343 proofs depend on `gc_alloc`. For 78
  of them it is the only bounded dependency reached this way. The
  allocator's loop proof pairs different loops on the two sides during
  the base case.

At `-Os` and the default work limit all 643 proofs have `"unconditional": true`.
Every callee the report lists as a dependency has a proof. For example,
the interpreter (`mp_execute_bytecode`) has 45 direct callees, and the
import path through `mp_import_name` and `mp_parse_compile_execute`
also depends on `mp_parse` and `mp_compile`. Both now have proofs.
The build and language assumptions still apply. The proofs of the
interpreter, `mp_setup_code_state`, `mp_parse` and `mp_compile` all
rely on GCC's strict aliasing rule.

The interpreter proof covers all 566 source points in `py/vm.c` and all
3,518 bytes after excluding six bytes of padding. These include 19
jump-table entries that select the default arm. Even when a path fixes
only the target, cverif checks which individual indices the path can take.

The certified `micropython_all_functions` test also proved all 643
functions. It used the default work limit and a 900-second wall-clock
limit per function. The [independent checker](usage.md#certified-answers)
validated 58,414 UNSAT answers in 38,840,812 proof steps. Certification
includes checking the value of the table byte used as a divisor in
`mp_int_format_size` when the path fixes the base at 10.

[Cutting proofs where paths join](how-it-works.md#cutting-a-function-where-its-paths-join)
makes a large difference to callers. In the earlier comparison on
`91d2a42c` at `-Os` and 30,000 work units,
`--no-joins` leaves 631 functions proved, of which only 235 depend
exclusively on proved functions.
The five extra proofs with joins include `gc_alloc`, which many callers rely
on through `m_malloc`. Separately, turning off
[conditional merging](how-it-works.md#conditionals-that-join-again) with
`--no-merge` leaves the function counts and coverage unchanged on this build.

### Reading the build options

The script uses the compiler's own include directories. cverif derives
macros such as `__GNUC__`, `__INT32_TYPE__`, `__OPTIMIZE__` and the target
architecture from the binary. For units whose options the image omits,
the script passes the port's flags via `--options`. Check the report's
`source read as:` line. The build records are unauthenticated, and a
different compiler choice can select different `#ifdef` branches.

The earlier clang image recorded no compilation options, so the run used
`--options "-Os -std=c99"`. This settles how newlib's headers test
`__OPTIMIZE__`, `__STDC_VERSION__` and `__STRICT_ANSI__`. It also makes
signed overflow undefined and lets cverif
[rule out a reading](usage.md#not-sure-what-only-the-compiler-knows) where
`<sys/cdefs.h>` turns `_Static_assert` into a call to a missing `static_assert`.
For clang, `-Os` alone leaves [strict aliasing](how-it-works.md#strict-aliasing)
undecided. A proof that relies on it is checked again with
`-fno-strict-aliasing`. The clang build also exercises
[internal functions fitted to their callers](how-it-works.md#internal-functions-fitted-to-their-callers).

The GCC used here enables `_FORTIFY_SOURCE` automatically, so the script
queries the compiler and passes `-D_FORTIFY_SOURCE=2`. When the source makes
a plain copy or fill and the binary calls a fortified routine such as
`__memcpy_chk`, cverif follows the routine's code, including its size check.
Exceeding the destination's capacity is undefined in the source. Refusing
a call that the source defines is a difference. If the routine's code is
absent, the caller is `UNSUPPORTED`.

The flag of a fortified `printf` call such as
`__snprintf_chk(s, n, flag, size, ...)` must match a constant the source
passes to that fortified function. A different flag is a `MISMATCH`. If
the binary uses fortified `printf` calls and cverif reads the source without
them, the result is `UNSUPPORTED`. Supply the build's `_FORTIFY_SOURCE` value
in that case.

If a source file fails to parse, the report lists it as `SKIPPED` (JSON
`skipped_sources`) and omits its definitions from source coverage. Its
machine code still counts as unproved in binary coverage.

## Mixed Clang and GCC on Cortex-M4

Set `MIXED_CLANG` to a Clang executable with the ARM target. The script
keeps this build under `ports/minimal/build-clang` and writes its reports
under `WORKDIR/clang`, so it can share a checkout with the GCC build.
Set `NEWLIB_INCLUDE` if the target headers are outside the GCC sysroot's
`include` directory.

```sh
MIXED_CLANG=clang JOBS=4 WORK_LIMIT=30000 scripts/micropython.sh /tmp/upy-os
```

Clang builds 139 units. GCC builds `main.c` because Clang rejects C
statements in the naked `Reset_Handler`. The link uses the target's
newlib archive for ARM EABI memory helpers. Each driver preprocesses its
own units for cverif, preserving the compiler's header and feature choices.
This run checks those preprocessed files and relies on that preprocessing.

With cverif `96ac00f7`, Clang 22.1.8 and GCC 16.2.1, the run proved
594 of 628 functions. Another 24 were bounded and 10 were inconclusive
when rechecked under ISO C's effective-type rules. There were no reported
mismatches, unsupported functions or skipped sources. Binary coverage was
61,563 of 74,182 bytes (83.0%) and source coverage was 7,175 of 9,001
statements and branches (79.7%).

## Earlier Cortex-M0+ measurements

These older runs used `-Os`, four jobs and a work limit of 30,000. They
checked objects joined with `ld -r` and omitted `main.c`. The GCC build also
omitted the port's libc and disabled `_FORTIFY_SOURCE`.

| Build | Functions | Proved | Bounded | Unsupported | Mismatch | Binary coverage | Source coverage | Time |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| GCC 16.2 | 714 | 571 | 132 | 10 | 1 | 66.6% | — | 75 s |
| clang 22 `-fropi -fno-jump-tables` | 721 | 611 | 110 | 0 | 0 | 78.3% | 79.5% | 92 s |

The GCC run predated conditional merging. Its `MISMATCH` was a false alarm
in `closure_call`, involving a value kept across a `memcpy` into a local.
These two configurations have not been remeasured.

A relocatable object keeps constants in separate sections and lacks the
code of run-time library routines. A compiler-generated copy, clear or
division that needs an absent `__aeabi_*` routine can yield `UNSUPPORTED`.
Linking the firmware with GCC's `main.c`, newlib and libgcc for ARMv6-M
and `--gc-sections` supplies those routines. In the earlier linked build,
cverif proved newlib's memory wrappers against their contracts and reported
the division routines as dependencies where they remained bounded
(`modulo __aeabi_uidiv: BOUNDED`).
