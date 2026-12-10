# Trying it on real firmware: MicroPython

`scripts/micropython.sh` fetches MicroPython v1.29.0 (pinned by commit), builds
its `ports/minimal` (Cortex-M4, 140 C files, 66 KB of code) with the port's
own Makefile and flags, and runs cverif on the ELF with every source file the
build compiled. Nothing of MicroPython is kept in this repository, and the
normal test suite needs neither the checkout nor the network; `tests/upy.rs`
holds reduced, original reproducers of what the exercise turned up, and an
ignored end-to-end test that runs when `CVERIF_MICROPYTHON` names a built
checkout.

    scripts/micropython.sh /somewhere/outside/the/repo
    OPT=-O2 scripts/micropython.sh /somewhere/outside/the/repo

Results with GCC 16.2 and clang 22 (`--work-limit 30000`, 4 jobs; the default
budget of 500000 proves a few percent more in ten times the time):

| build | functions | proved | bounded | unsupported | mismatch | code bytes proved | source proved | time |
|---|---|---|---|---|---|---|---|---|
| GCC `-Os`, Cortex-M4 (the port's own) | 643 | 568 | 75 | 0 | 0 | 82.3% | 79.4% | 63 s at 4 jobs |
| GCC `-O2` | 602 | 467 | 135 | 0 | 0 | 78.1% | 77.6% | 163 s at 4 jobs |
| GCC `-Os`, Cortex-M0+, no `_FORTIFY_SOURCE` (objects joined with `ld -r`, without `main.c` and the port's libc) | 714 | 571 | 132 | 10 | 1 | 66.6% (not measured again since) | | 75 s at 4 jobs |
| clang `-Os`, Cortex-M0+, `-fropi -fno-jump-tables` (objects joined with `ld -r`, without `main.c`) | 721 | 611 | 110 | 0 | 0 | 78.3% | 79.5% | 92 s at 4 jobs |

The clang rows verify objects joined with `ld -r`: they have no code of the run-time
library's routines, and a function whose binary leaves a copy, a clear or a division to an
`__aeabi_*` routine the object only refers to is `UNSUPPORTED` there (a call of an external
function is only compared with the source's call of it).  Linked as a firmware is (`main.c`
built with GCC, whose start-up code clang refuses, newlib's and libgcc's archives for
ARMv6-M, `--gc-sections`), the image has them: the memory routines (newlib's `__aeabi_mem*`
wrappers around the port's own `memcpy`, `memmove` and `memset`) are proved against their
contracts by their code, the division routines are not proved, and the functions that rest
on them say so (`modulo __aeabi_uidiv: BOUNDED`).

The two coverage columns count what
[the coverage section](output.md#what-the-two-coverage-figures-count) says. In the
linked GCC images about 12 KB of the proved bytes are constants in the text
section (the parser's tables, the qstr pool, module dictionaries, string
literals) that equal the source's; an object file keeps those in sections of
their own, which is why the clang row has none. Counted the way earlier
versions did (every copy of a header's inline functions, functions without
code, and data in the text section as unproved code) the first row read 16.5%
of the source and 62.6% of the bytes for the same proofs.

Merging conditionals (see [Conditionals that join again](how-it-works.md#conditionals-that-join-again)) is on in these runs,
except in the Cortex-M0+ GCC row, which was measured before it. It is tried on
the few functions the exploration path by path leaves open and that are mostly
small conditionals, and proves two more functions in the first row and one in
the last, for 3 to 8% more time (`--no-merge`: 564, 465 and 603 proved in 61,
158 and 85 s): what stays `BOUNDED` in MicroPython is conditionals a side of
which returns or calls, loops and one very large `switch`, none of which it
reaches.

No run reports a difference that is one. Every `MISMATCH` met on the way was
looked into and was a false alarm, now fixed with a reduced test, with one
left under GCC for Cortex-M0+ (`closure_call`: a value kept across a `memcpy`
into a local, see [the limits](limits.md)). Two things clang does shaped how the source is
read: [strict aliasing](how-it-works.md#strict-aliasing) and
[internal functions fitted to their callers](how-it-works.md#internal-functions-fitted-to-their-callers).

## What the numbers say

- **Calls are compared as calls.** A callee that the source defines and the
  binary holds under exactly its name is not followed into: the caller is
  proved to call it with the arguments, memory and order the source gives,
  and the callee is proved on its own. Without this (`--no-modular`) each
  function drags its whole call tree along and about a fifth of the
  functions are proved instead of four fifths. The price is that a caller's `PROVED` rests on its
  callees: the report says so on the line (`(modulo g: UNSUPPORTED)`), in the
  JSON (`"modulo"`, `"unconditional"`) and in the summary. On this firmware
  about a third of the proved functions rest only on proved functions.
  Recursion is the usual induction: the function is right if its recursive
  calls are, which says nothing about termination.
- **What is not proved**, for the port's own build (12.5 KB of 66 KB, and
  1884 of 8617 statements): 12.0 KB in the 87 functions that run out of
  budget (the bytecode interpreter alone 3.5 KB, then the lexer's entry
  point, string formatting, the parser, the compiler's entry point); 0.3 KB
  in a function that stops at the path limit; and under 200 bytes of code
  without source, unread jump-table entries and code inside proved functions
  that no path of the source reaches. No function is `UNSUPPORTED` or
  `INCONCLUSIVE`: `nlr_push`, `nlr_jump` and the reset handler are compared
  with their assembly (see [assembly.md](assembly.md)), and the clones GCC made (`.isra`,
  `.constprop`) are verified on their own. On the source side
  the rest is statements of functions inlined into the unproved ones. 237
  definitions (948 statements) have no code in this image and 13 statements
  sit under a constant-false condition; both are listed, not counted.
- **Initialised data**: all 223 objects the source defines are compared with
  the image, and none differs. Constant tables, string literals and the
  compressed error texts are read from the image and proved against the
  source initialisers.
- **Cost**: one to two minutes on four cores and 0.7 to 1.7 GB for the whole
  firmware at this budget, of which about 9 seconds are spent before the first function
  (parsing 140 translation units with their headers).
- The compiler's own headers are used as they are (`-I` to the toolchain's
  include directories); the macros a compiler predefines (`__GNUC__`,
  `__INT32_TYPE__`, `__OPTIMIZE__`, the architecture) are derived from the
  binary. clang records no options in its debug information: its row is run with
  `--options "-Os -std=c99"` (the port's), which decides how the source is read
  (without it, every unit that tests `__OPTIMIZE__`, `__STDC_VERSION__` or
  `__STRICT_ANSI__`, as newlib's headers do, is read both ways, and most functions
  depend on more answers than cverif reads them under). The command line given is
  a fact about the build, as records are: it also says that signed overflow is
  undefined (no `-fwrapv`), and that the units were built in a strict ISO mode, where
  the reading of newlib's `<sys/cdefs.h>` that makes `_Static_assert` a call of
  `static_assert` is refuted by the image (see
  [readings the image refutes](usage.md)), as in the GCC builds whose units record
  `-std=c99`. It does not settle strict aliasing for clang (that
  `-Os` turns it on is a compiler's default, taken for GCC only): a function whose
  proof relied on it is verified again with `-fno-strict-aliasing`, and some twenty
  functions the clang build compiles relying on strict aliasing are not_sure. A distribution's GCC that turns on `_FORTIFY_SOURCE` by itself
  has to be told to cverif with `-D_FORTIFY_SOURCE=2` (the script asks the
  compiler); a fortified copy or fill (`__memcpy_chk`) where the source makes
  the plain call runs the routine's code on the caller's path (its check of
  the size, then the call that does the work, matched with the source's), not
  what its name promises; a length beyond what is left of the source's
  destination object is undefined in the source, and a size that makes the
  routine refuse a call the source defines is a difference.  Without the
  routine's code (an object file) the caller is `UNSUPPORTED`.  The flag of
  the fortified `printf` functions (`__snprintf_chk(s, n, flag, size, ...)`,
  `__sprintf_chk`, `__vsnprintf_chk`, `__vsprintf_chk`) is part of the call:
  it must be a constant the source passes to the fortified form of that
  function, any other value is a `MISMATCH`, and a binary with fortified
  `printf` calls whose source was read without them is `UNSUPPORTED` (pass
  the same `-D_FORTIFY_SOURCE`).  The report
  says what the source was read as (`source read as:`): these records of the
  binary are not authenticated, and a binary that lies about its compiler
  selects other `#ifdef` branches of the source.
- A source file the front end cannot parse is skipped with a warning and
  listed (`SKIPPED`, `"skipped_sources"`); the rest is verified.  What the
  file defines is in no coverage figure on the source side; its code in the
  binary counts as unproved.
