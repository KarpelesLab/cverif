# Comparing two binaries

`cverif --compare old new` answers a different question: are two pieces of machine code
observably equivalent?  Unlike a binary diff it tells a change in how the code was compiled
(another optimisation level, compiler, CPU, data layout) from a change in what the code does.

```
cverif --compare old.elf new.elf                  # machine code against machine code
cverif --compare old.elf new.elf src/ -I include  # three-way, with the source
cverif --compare --old-symbols old.map --old-base 8000000 \
                 --new-symbols new.nm  --new-base 8000000 old.bin new.hex
```

Both inputs can be anything the normal mode accepts.  `--symbols`, `--map`, `--base`, `--load`,
`--static-base`, `--cpu` and `--fpu` apply to both images; with the prefix `--old-` or
`--new-` they apply to one.  Each image runs on its own core (see [The core](usage.md#the-core)): the same code
declared for a smaller core traps where it uses what that core lacks.  `--only`, `--json`,
the limits and `-j` work as usual; the JSON document has `"type": "compare"`.

Every function the two images define under the same name is run symbolically on both sides
from the same machine state (r0-r12, s0-s31, the stack and all of memory are unknown inputs):
the paths of the old code are explored and the new code runs under the same path condition.
At every call to code outside the images, at a trap and at the return, the two must agree on
the memory the caller can reach, the calls made and their arguments, the accesses to
peripheral registers (order, size and values written), r0, r4-r11, s0, s16-s31 and sp.

| status | meaning |
|---|---|
| `EQUIVALENT` | proved for every machine state, under the conditions printed on the line (`IDENTICAL`: same bytes too; `MOVED`: same bytes at another address) |
| `DIFFERENT` | an input is given for which the two behave differently |
| `MAY-DIFFER` | the same, except in a place that may be dead (see below), with the input that shows it |
| `BOUNDED`, `INCONCLUSIVE`, `UNSUPPORTED` | as in the normal mode |
| `ADDED`, `REMOVED` | only one image has the function |
| `DATA` | an object both define whose initial contents differ (pointers compare by what they point to); objects only one image has are listed |

The exit status is 0 when nothing differs, 1 when something is `DIFFERENT` or `MAY-DIFFER` or
initialised data differs, 2 on errors. Each `--only` name must match a
reported function, including those listed as `ADDED` or `REMOVED`. The
report names missing selections, also listed in the JSON `unmatched_only`
array. They make an otherwise successful comparison `INCOMPLETE` with
exit status 2.

**Two address spaces.**  The images lay their data out differently.  The new code runs in the
address space of the old: the address of each of its data accesses is translated by symbol
(`g + 4` there is `g + 4` here; statics of the same name are told apart by their file, or
paired in address order), read-only data only it has (literal pools, strings, tables whose
contents changed) is read from a window of its own, and pointers it reads from its constant
tables are followed one value at a time.  Pointer *values* (results, arguments, stored words)
are equal when they designate the same symbol and offset, the same function, or constant
strings with the same contents.

**Object files.**  A relocatable object (`.o`) says neither where its sections will be nor
whether the link defines the symbols it refers to weakly, and two objects are equivalent
only if they are in every link.  So a comparison with an object in it is made more than
once, and each verdict is the worst of them (it says which one it comes from).  Once more
with the sections of each object placed elsewhere, as for
[verification](how-it-works.md#relocatable-objects-two-placements): a constant that no
relocation computes may equal a symbol's address in one placement, and an object that holds
it where the other has a relocation would pass for the same.  And once more for each way a
link may leave the undefined weak symbols of the two undefined, at address zero (see
[undefined weak symbols](how-it-works.md#relocatable-objects-undefined-weak-symbols)), both
objects in the same link: a function that returns another value where `if (hook)` finds no
hook is not equivalent.  A symbol that only one of the objects refers to weakly (the other
defines it, or needs it defined) is left undefined in that one alone, the other compared as
it is: a function that behaves otherwise for the null address differs, since the two objects
are not interchangeable in that link.  With more than four undefined weak symbols between
them, or a relocation against one that is neither absolute nor a branch, no function is
reported equivalent (`INCONCLUSIVE`).

**Calls.**  A call to a function both images define is one shared event: the callee is
assumed to behave alike (`EQUIVALENT  modulo g (DIFFERENT)` says when that assumption is not
proved), and a function is compared again with its callees followed on both sides when the
calls do not line up (one side inlined) or an argument the callee reads differs.  Compiler
run-time helpers (division, 64-bit arithmetic, soft float, `memcpy`/`memset` of known size,
switch dispatchers) are modelled on both sides, so `udiv` against `__aeabi_uidiv` is no
difference.

**No signatures.**  Machine code does not say what a function takes or returns, so:

* r0 differing at return, with everything else the same, is `MAY-DIFFER`: a difference
  unless the function returns nothing.  It becomes `DIFFERENT` when a caller in the images
  reads the result.  r1 differing is a printed condition (*if it does not return a 64-bit
  value*), or `DIFFERENT` when a caller reads r1.
* Under the hard-float calling convention a floating-point result is in s0 (s0-s7 for a
  `double` or a structure of floating-point members): s0 differing at return is `MAY-DIFFER`
  (*unless it returns a floating-point value*), s1-s7 differing a printed condition like r1
  (`ret32`), and s0-s15 differing at a call is `MAY-DIFFER` (*if the callee takes no
  floating-point argument there*) unless either side passes garbage in that register.  Both
  sides continue after a call with the same s0-s7.  Comparing a soft-float build with a
  hard-float one needs the source: without it, every floating-point argument and result
  travels in different registers.
* Values that differ only in which NaN they are, read as `float` or `double` (a stored
  word, an argument, the result), are at most `MAY-DIFFER`, with that explanation: machine
  code has no types.  With the source, a result the source declares floating-point is no
  difference at all.
* An argument register or stack word that differs at a call is no difference if the callee
  is shown not to read it: a function of the images whose behaviour does not depend on it, or
  any function that some call site calls with garbage there (a register an earlier call
  clobbered, a stack word never written).  Otherwise it is `MAY-DIFFER`.
* The address of a stack object passed to a callee is followed only when the two frames
  hold the same values at the same places (an unchanged or lightly changed function);
  frames laid out differently are `UNSUPPORTED`, because the extent of the object is unknown.

A difference seen on an explored path is reported even when other paths hit a bound.
`--explain` prints, under each difference, the two values as expressions over the inputs,
where they part, and the disassembly of both versions.

`--assume NAME` / `--no-assume NAME` select what is taken for granted; the report always
prints the set in force:

| name | default | assumption |
|---|---|---|
| `sp-aligned` | on | the stack pointer is 8-byte aligned at function entry |
| `ret32` | on | a function whose r1 differs at return does not return a 64-bit value, unless a caller in the images reads r1 (off: `MAY-DIFFER`).  Turn it off when reviewing a patch to code that returns `long long` or `double`: a change confined to the high word is otherwise only a condition printed on an `EQUIVALENT` line |
| `caller-stack` | on | the stack at and above the entry stack pointer belongs to the caller: machine code does not say how many stack arguments a function owns, so a store there is a difference unless both versions leave the same value (off: such stores are not compared) |
| `void-r0` | off | a function whose r0 alone differs returns nothing, unless a caller in the images reads r0 (on: `EQUIVALENT` with the condition printed) |
| `ext-arity` | off | an argument word passed with different values to a function outside the images is not one of its arguments (on: `EQUIVALENT` with the condition printed) |
| `no-snan` | off | floating-point inputs exclude [signalling NaNs](floating-point.md). Applies to both images and to source checks, including outside `--compare` |
| `privileged-msp` | off | both images enter each function with privilege and MSP active, permitting [writes to the inactive PSP](assembly.md#initializing-an-inactive-process-stack). Also applies to source checks, including outside `--compare` |

The model itself assumes, always: results in r0/r1 (or s0-s7) and nothing observable in r2,
r3, r12, s8-s15 and the flags; floating-point code runs with the default FPSCR (see [floating-point.md](floating-point.md)); pointers received from the caller do not point into the callee's own frame;
behaviour does not depend on the numeric value of addresses; only constant addresses in the
`--mmio` ranges are volatile (other memory is compared by content at each call and at
return, so a dropped duplicate store to RAM is not a difference); a call that is the last
instruction of a function does not return.

**With the source** (three-way) each image is first verified against it.  Two images that
both match the source are equivalent wherever the source has defined behaviour, whatever
their machine code does elsewhere; if exactly one matches, the function is `DIFFERENT`,
unless its own code is equivalent and the difference lies in a function it calls.  Where the
source check is not conclusive the machine-code comparison decides, except that a difference
it finds is not reported as `DIFFERENT` while neither image is shown to differ from the
source (it may only exist where the source is undefined).  The source also says which
functions return `void`.  This is the mode to use across optimisation levels and compilers:
without the source, code that relies on what the C standard or the calling convention leaves
open legitimately differs.  Typical examples: gcc at `-O2` does not re-extend a `char` or
`short` argument that the caller is supposed to have extended while `-O0` does, and a `void`
function leaves different garbage in r0.

What to expect (the six corpus files of `tests/corpus`, gcc 16 and clang 22;
`cargo test --test bindiff source_free_rates -- --nocapture` prints the table):

| pair (233 functions) | no source: equivalent / may-differ / different / bounded / unsupported | `--assume ext-arity --assume void-r0` | with source |
|---|---|---|---|
| gcc `-O0` / `-O2` | 182 / 24 / 1 / 3 / 23 | 206 / 0 / 1 / 3 / 23 | 232, 1 bounded |
| gcc `-Os` / `-O3` | 206 / 16 / 0 / 4 / 7 | 210 / 12 / 0 / 4 / 7 | 232, 1 bounded |
| gcc / clang, `-Os` | 179 / 34 / 0 / 4 / 16 | 208 / 5 / 0 / 4 / 16 | 231, 2 bounded |
| Cortex-M0 / Cortex-M3, gcc `-O2` | 197 / 27 / 0 / 4 / 5 | 224 / 0 / 0 / 4 / 5 | 232, 1 bounded |
| absolute / `-fropi`, clang M0+ | 230 / 0 / 0 / 3 / 0 | 230 / 0 / 0 / 3 / 0 | 232, 1 bounded |
| absolute / `-frwpi`, clang M3 | 229 / 1 / 0 / 3 / 0 | 230 / 0 / 0 / 3 / 0 | 232, 1 bounded |

The one `DIFFERENT` is real at machine level and allowed by C: `vol_putc(char)` at `-O2`
writes the whole argument register to a peripheral register, at `-O0` only its low byte; the
two differ when the caller passes a register whose upper bits are not the extension of the
character, which the calling convention forbids and the tool cannot know.  The unsupported
functions pass the address of a local to a function outside the image from frames laid out
differently.

Changed code (every `-DMUTANT=n` build of the mutant corpora against the unmutated build,
gcc `-Os`, `--no-assume ret32`): of 95 mutants 15 are `DIFFERENT`, 75 `MAY-DIFFER` (a changed
result of a function nothing in the file calls), 1 a data difference, 4 undecided (3
unsupported, 1 bounded); none is called equivalent and nothing is reported in any other
function.  With the source all of them are `DIFFERENT`.

## Reviewing a patch, and a source per image

A release that differs from the last one by a patch moves code and constant data, and
nothing else should change. Measured on MicroPython v1.29.0 (`ports/minimal`, 640 functions)
against a build with one condition of `list_pop` changed (`-j 4`, 16 s, no source): 628
`EQUIVALENT`, 10 `BOUNDED`, and

    DIFFERENT    list_pop    120 -> 124 bytes  after 0 matching call(s): old calls mp_get_index, new calls mp_raise_msg for r0=0x80000001 ...
    MAY-DIFFER   pyexec_friendly_repl          r0 at the call to mp_hal_stdout_tx_str: old gives 0x800e54b, new gives 0x800e54f, which do not designate the same thing ...

The second is real as well: the version banner of the patched tree differs (two data objects
are reported for it). What it takes to get there, each with a test reduced from it in
`tests/bindiff.rs`: a pointer of the new image is the old image's pointer to the same thing
wherever it is compared, stored and read back, one of several values or an entry of a table;
nothing follows a call to a function that cannot return (found from the code: no path
returns, or some call to it is the last instruction of its caller), and code that decides on
a register such a call clobbers is dead; where one image calls a function and the other has
its code in place, that function alone is followed on both sides.

Each pair is decided by the cheapest means that decides it, and the summary says how many by
each (`decided by:`). A pair that consists of the same instructions, with call targets and
address constants that designate the same things, is equivalent without being explored: 614
of the 640 here. Such a pair is analysed only when a function that differs needs to know
what it does (which argument words it reads, whether its callers read its result); the other
26 are compared path by path. That is where the time went: 90 s before, 16 s now, the same
verdicts. `CVERIF_COMPARE_FULL=1` explores every pair.

A `DIFFERENT` verdict comes with an input, and that input is run: both functions are
executed on it by an interpreter that shares nothing with the symbolic executor (the
reference of the red-team tests), calls returning what the counterexample says they return.
If the two runs do not show the difference, the verdict is `INCONCLUSIVE` and says so: the
prover's model and the machine disagree, and nothing is established. `CVERIF_REPLAY=1` prints
what each run did (`{run on that input: after 0 matching call(s) the old code calls ...}`), or
why an input was not run (the replay gives up after 50000 instructions, and does not model
what a followed callee does to a peripheral).

Two builds may order a load and a store made through different pointers differently (the
language lets them when the types differ). Such a pair differs only when the two overlap:
`MAY-DIFFER ..., only when a load overlaps a store made through another address`, and the
callers that call the function are not reported for it. MicroPython `-Os` against `-O2`
without sources (159 s): of 595 paired functions 274 `EQUIVALENT`, 155 `MAY-DIFFER`, 21
`DIFFERENT`, 63 `BOUNDED`, 10 `INCONCLUSIVE`, 72 `UNSUPPORTED` (frames laid out differently
around an escaping local). The prover gave 31 counterexamples. Run on the two functions, 14
show the difference, 10 do not (these are the `INCONCLUSIVE` ones: `strictly_equal`, the two
`emit_write_bytecode_byte` functions, five string methods and two more; the prover's model
and the machine disagree on them, which is a defect of the comparison and not a difference
of the images), and 7 are not run to their end by the replay (they stay `DIFFERENT`,
unconfirmed). Of the 14 that are confirmed, 8 are a difference in which calls are made: the
old code calls `plat_print_strn` (in seven printing functions) or
`instance_count_native_bases` where the new code does not make that call. That is what a
callee copied into its caller looks like, and the comparison, which follows such a callee
only where it can tell which one it is, still reports it as `DIFFERENT`. With the sources
none of the 31 is a difference:

The same pair with the sources (three-way, 343 s) has no difference: 451 `EQUIVALENT` (360
through the source, both images proved against it; 54 the same instructions; the rest by
machine code), 137 `BOUNDED`, 4 `INCONCLUSIVE`, 3 `UNSUPPORTED`, no `DIFFERENT` and no
`MAY-DIFFER`. Equivalence through the source is transitive (old = source = new) and holds
under what both proofs assume: the inputs for which the source is defined, the aliasing
rules it was held to, and for a function fitted to its callers the argument values they
pass; a function that is `BOUNDED` against the source on either side is `BOUNDED` here.

With the sources, `--old-root DIR --new-root DIR` (or `--old-source`/`--new-source`) gives
each image its own tree; relative sources and `-I` paths are taken from it:

    cverif --compare old/firmware.elf new/firmware.elf --old-root old/ports/minimal \
        --new-root new/ports/minimal ../../py ... -I. -I../.. -Ibuild

What the instructions do not settle is verified against the source, each image against its
own. Definitions are compared exactly, as parsed after preprocessing with the types and
macros they use: white space, comments and the place of a definition in its file are no
change; a function written in assembly is compared as text; a definition whose only change
is a line number or file name that `__LINE__` or `__FILE__` put there is
`CHANGED IN SOURCE (line numbers and file names only)`. A function that is the same in both
sources and proved in both images is equivalent through the source, and so is one that
*calls* a changed function, when both proofs compared that call as a call: a caller depends
on its callee through the interface only (signature, `noreturn`, parameters that are only
borrowed or returned unchanged, the argument values its callers pass, a result nobody uses),
and the verdict lists the callee (`EQUIVALENT ... modulo list_pop (DIFFERENT)`). A function
that has changed code in place (an inlined callee, with or without a symbol of its own), uses
an object whose definition changed, or calls a function whose interface changed is decided by
its machine code and says why. On the patched MicroPython (62 s, 184 s before) the summary
reads `2 function(s) changed between the two sources: list_pop, pyexec_friendly_repl`; one
more (`mp_execute_bytecode`) depends on the changed version object; 614 pairs are the same
instructions, 6 are equivalent through the source and 20 are compared as machine code (11
that are not proved against the source, 9 for what a differing function needs to know of
them); 630 are `EQUIVALENT`, 8 `BOUNDED`, and the two verdicts are those above. Pairs with
the same instructions are not verified against the source in this mode (`--cache` keeps the
proofs of each image between runs, as it does for plain verification).

Names that are one piece of code in one image (aliases, identical functions folded by the
linker, a division routine under two ABI names) are one callee: functions folded in one
image and separate in the other are paired by name and reported `EQUIVALENT` with
`folded: one piece of code with ...`.

Loops are proved by induction as in the normal mode, with the old code in the place of the
source: a loop head of each image is paired, and a relation between the two machine states
(core and floating-point registers and frame slots of the old code that keep their value or
move with another, registers and slots of the new code that hold a location of the old code
or a linear function of it, facts about the counters) is proved to hold on entry and to be preserved; one round of
one loop may be several of the other (rolled against unrolled), and a remainder loop is
followed to the return.  Loops that write memory are only proved when the two images start
with the same data, and a difference in a register that may be dead seen only from such a
relation is not reported (the function stays `BOUNDED`).
