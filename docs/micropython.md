# Trying it on real firmware: MicroPython

[The benchmark script](../scripts/micropython.sh) fetches MicroPython v1.29.0
at a pinned commit and builds its `ports/minimal` firmware for Cortex-M4 with
the port's own Makefile. It gives cverif the linked ELF and all 140 C files
the build compiled. Each run writes `report.txt` and `report.json` in its work
directory.

```sh
cargo build --release
JOBS=12 WORK_LIMIT=30000 scripts/micropython.sh /tmp/upy-os
JOBS=12 WORK_LIMIT=30000 OPT=-O2 scripts/micropython.sh /tmp/upy-o2
JOBS=12 TIME_LIMIT=900 CVERIF_CERTIFY=1 scripts/micropython.sh /tmp/upy-default
JOBS=12 TIME_LIMIT=900 OPT=-O2 scripts/micropython.sh /tmp/upy-o2-default
JOBS=12 TIME_LIMIT=1800 WORK_LIMIT=1200000 CVERIF_CERTIFY=1 OPT=-O2 \
  scripts/micropython.sh /tmp/upy-o2-certified
```

The script needs `arm-none-eabi-gcc` with newlib headers. Set `CVERIF` to the
path of the release binary if Cargo uses a custom target directory. The
regular tests in [tests/upy.rs](../tests/upy.rs) use small reproducers and
run offline. The first three end-to-end tests reuse the `-Os` build. The
last two use the `build_O2` directory created by `OPT=-O2`.
The tests and script sort the build's dependency files before reading
the C filenames. This keeps the translation units in the same order,
which can affect the amount of work the solver needs.

```sh
CVERIF_MICROPYTHON=/tmp/upy-os/micropython \
  cargo test --release --test upy micropython_minimal -- --ignored
CVERIF_MICROPYTHON=/tmp/upy-os/micropython \
  cargo test --release --test upy micropython_all_functions -- --ignored
CVERIF_MICROPYTHON=/tmp/upy-os/micropython \
  cargo test --release --test upy micropython_stripped -- --ignored
CVERIF_MICROPYTHON=/tmp/upy-o2/micropython \
  cargo test --release --test upy micropython_optimized -- --ignored
CVERIF_MICROPYTHON=/tmp/upy-o2/micropython \
  cargo test --release --test upy micropython_all_optimized_functions -- --ignored
```

The first test checks the coverage floor at 30,000 work units. The second
uses the default work limit and checks every function and its dependencies
on the pinned GCC `-Os` build. The compiler version and target matter
because they determine the machine code cverif has to match.
Set `CVERIF_CERTIFY=1` on the second, fourth or fifth test to check the solver's
UNSAT answers as well. The [nightly workflow](../.github/workflows/nightly.yml)
runs the certified `-Os` test and prints the number of answers checked.

The third test starts from `firmware.bin` without a symbol table. It
checks [recovered names](discovery.md#stripped-micropython) against the
ELF and measures how many functions verify with that table at 30,000
work units. The fourth test checks eleven `-O2` functions and every callee
they rely on. It uses 30,000 units in ordinary mode and 40,000 with
certification, which sends more queries to the SAT solver.
The fifth checks every function and its callees at `-O2`. It uses the default
work limit in ordinary mode and 1,200,000 units with certification. The
two full checks also reject unmatched functions, unverified library
routines and partially checked initial data.
The results below use the linked ELF and its own symbols.

## GCC on Cortex-M4

These runs used GCC 16.2.1 and twelve verification jobs. The first four
rows used cverif `1d12b6ab` and the last used `2e76ea1c`. Runs at 500,000
work units or more used `--time-limit 900`. The two shorter runs used
the default wall-clock limit of 300 seconds per function.
The 500,000-unit `-Os` run and 1,200,000-unit `-O2` run used `--certify`.
The port builds with `-Os` by default. The work limit applies to each
function. A retry that follows a callee starts a new attempt, so the
total work reported for a function can exceed that limit. The column
headed **All callees proved** counts proofs with `unconditional` set in
the report. These still depend on the build and language assumptions.

| Build | Work limit | Functions | Proved | All callees proved | Bounded | Binary coverage | Source coverage |
|---|---:|---:|---:|---:|---:|---:|---:|
| `-Os` | 30,000 | 643 | 638 | 591 | 5 | 91.6% | 89.7% |
| `-O2` | 30,000 | 602 | 592 | 561 | 10 | 88.4% | 88.2% |
| `-Os` | 500,000 (default) | 643 | 643 | 643 | 0 | 99.98% | 99.5% |
| `-O2` | 500,000 (default) | 602 | 602 | 602 | 0 | 99.7% | 99.5% |
| `-O2` | 1,200,000 | 602 | 602 | 602 | 0 | 99.7% | 99.5% |

On a busy host a repeat of the certified `-O2` run on `1d12b6ab`
reached the 900-second limit in `mp_emit_bc_load_const_small_int`,
with 601 functions proved. The command above and the certified
`micropython_all_optimized_functions` test allow 1,800 seconds per
attempt so that the solver can finish its work.

All runs parsed every source file, compared 223 initialised objects without
a difference, and reported zero `MISMATCH`, `INCONCLUSIVE` or `UNSUPPORTED`
functions. [Binary coverage](output.md#what-the-two-coverage-figures-count)
includes about 12 KB of constants in the text section that match the source,
including the parser's tables, the qstr pool, module dictionaries and string
literals.

The compiler version can change the number of linked functions. With
GCC 14.2.1, the version used by the Ubuntu Nightly runner, the same
`-Os` build has 642 functions. All 642 and their callees proved with
certification at the default work limit. In this build the lexer uses a
shared loop guard, and `mp_setup_code_state` reconstructs a cursor from
the previous loop's base and length.

## What the numbers say

### How the work limit affects coverage

At `-Os` and 30,000 work units, 60,675 of 66,255 bytes are proved.
Five functions account for 5,566 of the 5,580 remaining bytes.

| Bounded function | Unproved bytes |
|---|---:|
| `mp_execute_bytecode` | 3,212 |
| `mp_parse` | 1,066 |
| `mp_setup_code_state` | 588 |
| `mp_compile` | 524 |
| `mp_call_method_n_kw_var` | 176 |

The lexer (`mp_lexer_to_next`) and formatter (`mp_obj_str_format_helper`)
now prove at this budget. The lexer uses cut points inside inlined
functions. The formatter reuses paths found during loop induction to
choose joins where it can split the proof into smaller segments.

The same run proves 8,006 of 8,924 source statements and branches. The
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
covers 254 paths, all 278 source points in `py/parse.c` and all 1,342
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

### Optimised loops and inlined calls

Between `d3fbb423` and `4d5f6ecb`, nine functions gained proofs at `-O2`
and 30,000 units, together with every callee they rely on. This also
resolved the last outstanding dependencies for 346 existing proofs,
bringing the total with all callees proved from 199 to 554.
For example, `gc_alloc` was the only bounded dependency for 78 proofs.
Proving all the allocator's callees also required a proof of the formatter.
The allocator calls `gc_collect`, which can reach `gc_dump_info`. That calls
`gc_info` and uses `mp_vprintf` through `mp_printf`.

| Function | Paths | What the verifier checks |
|---|---:|---|
| `gc_alloc` | 95 | The scan, the common exit shared by four successful tests and the marking loop. The scan can restart after collection. |
| `gc_realloc` | 55 | GCC performs the first byte update before the loop header. The proof accounts for it on entry from the preceding loop. |
| `gc_info` | 80 | The used and free counters stay equal to their respective fields even when a sampled branch changes only one. |
| `mp_map_lookup` | 98 | GCC tests the first slot separately. The proof starts the repeating step after that test. |
| `mp_decompress_rom_string` | 26 | A shared path in the caller leads into two nested loops of the inlined dictionary search. |
| `mp_vprintf` | 167 | The shared parsing loops precede the format switch. The inlined digit conversion starts before its first test. |
| `str_uni_strip` | 103 | The search can follow different paths after a match, a first miss and a later miss. |
| `compile_decorated` | 184 | The inlined list walk preserves the decorator count, the number of built-ins and their difference. |
| `compile_for_stmt` | 118 | GCC expands one call to `compile_node` and keeps an earlier one. The verifier can follow just the expanded call. |

The proofs of `gc_info`, `mp_map_lookup`, `compile_decorated` and
`compile_for_stmt` use GCC's strict aliasing rule.
For `str_uni_strip`, the verifier also proves that every caller passes
a `type` between 0 and 2.

At 30,000 units, proving `mp_repl_autocomplete` also resolves the last
dependency for `readline` and `readline_process_char`. Proving
`mp_lexer_to_next` does the same for `mp_lexer_new`,
`mp_lexer_new_from_str_len` and `skip_whitespace`, bringing the total
with all callees proved to 561. The `micropython_optimized` test checks
the nine functions above, `mp_repl_autocomplete` and `mp_lexer_to_next`.

At `-O2` and 30,000 units, GCC sometimes puts a conditional arm before
the common loop body. In `compile_import_from` both addresses look equally
good on the first path. Choosing the one every cycle passes lets the
verifier cover the paths that skip the arm too.

In `mp_unpack_ex`, the two ways of unpacking a sequence have separate
loops. Sampling paths through successive loops lets the verifier use
the state left by one loop to propose a relation for the next. This
proves the function at 30,000 units. At 500,000, cverif also proves
`mp_obj_int_formatted` and `str_rsplit`.

### Proving the complete `-O2` image

At the default work limit the verifier proves all 602 functions and
their dependencies. It samples paths to choose where to split each
loop proof, then checks the proposed relations on entry and on every
iteration. The path counts below are from the ordinary run.

| Function | Paths | What the verifier checks |
|---|---:|---|
| `mp_execute_bytecode` | 790 | GCC duplicates a call to `nlr_push` in the bytecode dispatch loop. The proof checks both ways the call can return. |
| `mp_parse` | 1,814 | GCC runs the first dispatch separately. In the nested loops the count and the number of items left cannot overflow when added. |
| `compile_scope` | 1,380 | Every caller supplies a pass number from 1 to 4. The proof checks how each pass processes the scope. |
| `mp_repl_autocomplete` | 426 | Two copies of a call enter the same scan. The two byte pointers advance together with the source index. |
| `type_make_new` | 33 | A proposed loop boundary can stop the source before a call. Trying another boundary keeps the argument loads in the order the binary uses. |
| `mp_lexer_to_next` | 981 | The lexer can enter either arm of an inlined loop. When GCC delays two field updates, the verifier checks that the difference between the fields is preserved. |
| `mp_call_method_n_kw_var` | 168 | The first load of an inlined scan can follow a separate check for zero iterations. The verifier checks both the empty and nonempty cases. |
| `mp_setup_code_state` | 110 | The verifier relates the original buffer address to the moving pointer and the remaining count, and checks the caller's values across inlined loops. |
| `mp_obj_str_format_helper` | 5,360 | The verifier splits long chains of format decisions after calls. A returned pointer can alias a live local, but dereferencing it cannot access a temporary whose lifetime has ended. |
| `mp_compile` | 371 | The verifier checks the count used by the table scan and carries evidence of earlier typed accesses through the nested scope passes. |

The ordinary run covers 84,331 of 84,554 bytes and 8,876 of 8,924 source
points. It covers every source point in `py/vm.c` and `py/parse.c`.
A proof of every linked function can still leave code outside the proved
paths. For example, four of the 223 uncovered bytes are two `nop`
instructions before literal pools. GCC places them in
`qstr_find_strn.part.0` and `mp_load_method.part.0`. The scoreboard lists
these bytes under symbols without a separate function verdict because
cverif checks each part together with the function it belongs to.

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

At the shorter limit, 35 proofs in the `-Os` image depend on
`mp_compile`. For 20 it is the only bounded dependency. At `-O2` and
30,000 units, 17 proofs depend on `mp_parse` and 15 on `mp_compile`.
These counts follow `modulo` through proved callees, stopping at the
first bounded function on each route. Several routes to one bounded
dependency count once per starting function.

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

For the default-budget `-Os` run in the table, the
[independent checker](usage.md#certified-answers) validated 11,436
UNSAT answers in 24,190,296 proof steps. These include the value of the
table byte used as a divisor in `mp_int_format_size` when the path fixes
the base at 10. For the certified `-O2` run it validated 67,100 answers
in 129,075,177 steps. The parser and compiler each needed more than the
default work limit in that run.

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
