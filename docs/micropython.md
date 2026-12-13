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
```

The script needs `arm-none-eabi-gcc` with newlib headers. Set `CVERIF` to the
path of the release binary if Cargo uses a custom target directory. The
regular tests in [tests/upy.rs](../tests/upy.rs) use small reproducers and
run offline. The ignored end-to-end test can reuse the first build.

```sh
CVERIF_MICROPYTHON=/tmp/upy-os/micropython \
  cargo test --release --test upy micropython_minimal -- --ignored
```

## GCC on Cortex-M4

These runs used cverif `29fe3377`, GCC 16.2.1 and four verification jobs.
The port builds with `-Os` by default. The work limit applies to each
function. Times cover cverif alone and vary with system load.

| Build | Work limit | Functions | Proved | Bounded | Binary coverage | Source coverage | Time | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `-Os` | 30,000 | 643 | 636 | 7 | 90.0% | 87.8% | 22 s | 1.2 GiB |
| `-O2` | 30,000 | 602 | 580 | 22 | 84.1% | 83.1% | 82 s | 1.5 GiB |
| `-Os` | 500,000 (default) | 643 | 641 | 2 | 97.3% | 96.5% | 120 s | 2.8 GiB |

All runs parsed every source file, compared 223 initialised objects without
a difference, and reported zero `MISMATCH`, `INCONCLUSIVE` or `UNSUPPORTED`
functions. [Binary coverage](output.md#what-the-two-coverage-figures-count)
includes about 12 KB of constants in the text section that match the source,
including the parser's tables, the qstr pool, module dictionaries and string
literals.

## What the numbers say

### How the work limit affects coverage

At `-Os` and 30,000 work units, 59,643 of 66,261 bytes are proved. Of the
6,618 remaining bytes, 6,186 are in six functions that reach the work limit.
The bytecode interpreter (`mp_execute_bytecode`) accounts for 3,212 of those
bytes, the parser (`mp_parse`) for 1,066 and the compiler (`mp_compile`) for
834. The lexer (`mp_lexer_to_next`) reaches the path limit with 384 bytes
unproved. The last 48 bytes lie inside three proved functions,
`mp_convert_member_lookup`, `mp_unary_op` and `Reset_Handler`.

The same run proves 7,866 of 8,954 source statements and branches. The
report lists another 229 definitions (921 statements and branches) without
code in the image and 134 statements ruled out by constant conditions. Both
groups are excluded from source coverage. The proofs cover the
[assembly](assembly.md) in `nlr_push`, `nlr_jump` and the reset handler,
as well as GCC's individual `.isra` and `.constprop` clones.

With the default work limit, cverif also proves `mp_execute_bytecode`,
`mp_setup_code_state`, `mp_lexer_to_next`, `mp_call_method_n_kw_var` and
`mp_obj_str_format_helper`. Two functions remain `BOUNDED`. The compiler
(`mp_compile`) reaches the path limit after proving 154 paths. The parser
(`mp_parse`) exhausts its work budget after proving two paths.

At `-O2` and 30,000 units, the revised loop search proves 18 paths in
`mp_setup_code_state` before reaching the work limit, down from 23 in
`2fe681f9`. This leaves 19 fewer source points covered in `py/bc.c`,
reducing overall source coverage from 83.3% to 83.1%. Both runs prove the
same 580 functions.

### How callee proofs affect the result

When a function has its own definition in both the source and the binary,
cverif checks the caller's arguments, memory and order of calls and proves
the callee separately. With `--no-modular`, the verifier follows calls on
both sides. For recursion, the proof assumes the recursive calls are correct
and makes no claim about termination.

The report names dependencies on unproved functions on the caller's line
and in the JSON (`modulo`, `unconditional`). At `-Os` and 30,000 work units,
581 of the 636 proofs depend only on proved functions. The other 55 rely on
at least one bounded function.

At the default budget, 594 of the 641 proofs depend only on proved
functions. These include `mp_setup_code_state` (48 paths) and all ten of
its direct callees. Of the other 47 proofs, 44 depend on `mp_compile`
and 27 on `mp_parse`, with some depending on both.

The interpreter (`mp_execute_bytecode`) illustrates this overlap. Its proof
covers 418 paths and all 45 direct callees are proved. The JSON still
reports `"unconditional": false` because the import path through
`mp_import_name` and `mp_parse_compile_execute` depends on both `mp_parse`
and `mp_compile`. The proofs of the interpreter and `mp_setup_code_state`
both rely on GCC's strict aliasing rule.

The interpreter proof covers all 566 source points in `py/vm.c` and all
3,518 bytes after excluding six bytes of padding. These include 19
jump-table entries that select the default arm. Even when a path fixes
only the target, cverif checks which individual indices the path can take.

A separate run at the default work limit with `--certify`,
`--only mp_execute_bytecode` and `--only mp_setup_code_state` proved
the same 418 and 48 paths. The
[independent checker](usage.md#certified-answers) validated 3,833 UNSAT
answers. Certification increased the work from 388,404 to 493,794 units
for the interpreter and from 206,953 to 217,554 for `mp_setup_code_state`.
The callee results above come from the full firmware run.

[Cutting proofs where paths join](how-it-works.md#cutting-a-function-where-its-paths-join)
makes a large difference to callers. At `-Os` and 30,000 work units,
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
