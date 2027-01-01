# Images without a usable symbol table

```
cverif --discover [--base <hex>] [--symbols partial.txt] [--map f] <IMAGE> [<SOURCE>...]
```

`--discover` is for a memory image with no symbol table, or with one that is
incomplete or wrong. It finds the functions and the data itself, says how sure
it is of each, checks the table it was given, and — with sources — names the
functions it found by proving them against the source before the usual
verification runs with the recovered table. `--emit-symbols <file>` writes that
table in `nm` format, each line with its provenance; `-v` adds the list of
functions and a map-like listing of every classified range; `--json` gains a
`"discovery"` object with the same content.

What is certain and what is a guess are kept apart everywhere:

| Level | What it rests on |
|---|---|
| **certain** code | reached by following control flow from an entry point that is one for a reason: the Cortex-M vector table (at the start of the image, or `--vectors <hex>`; `--no-vectors` for an image without one), a symbol the user gave, a function address stored in data the source defines |
| **proved** name | the function is equivalent to the source function of that name (the same proof as in ordinary verification); `bounded match` when the proof is by exploration up to the usual bounds with at least one path |
| named **by the source's data** | the source stores the function's address in a constant object (the vector table, a table of handlers) that was located in the image; not proved |
| **recognised** helper | an unnamed function agrees with a run-time helper of the compiler (`__aeabi_uidivmod`, `__aeabi_lmul`, ...) on a set of test vectors; not proved, and a function that computes more than the helper (`__udivsi3` also leaves the remainder) gets the helper's name |
| **speculative** function | bytes that nothing reaches but that decode as a well-formed function ending in a return and calling only known code. A guess: written as a comment in the emitted table, counted as unproved code, promoted only by a proof against a source function |
| data **with evidence** | a literal pool or jump table that reached code reads, the vector table, bytes whose address reached code loads; set aside from the coverage total with the reason |
| **guessed from the contents** | pointer tables, strings, fill bytes, and everything else as `unknown` with a score between 0 and 1 for "looks like Thumb code". Never set aside: such bytes count as unproved unless a proof accounts for them |

Following control flow means decoding with the strict decoder (an
UNPREDICTABLE encoding ends a path and is reported), following calls, tail
calls and conditional branches, resolving computed jumps (`tbb`/`tbh`, clang's
`add pc` tables, tables of absolute addresses, libgcc's
`__gnu_thumb1_case_*` helpers and ARM Compiler 5's `__ARM_common_switch8` (a count
byte after the call, then the case entries and the default entry), which are
recognised by what they do, jumps
through a register whose possible values, formed from the pc, all lie inside
the function, as compiler-rt's ARMv6-M `__udivsi3` jumps into its unrolled
blocks, and the symbolic executor for whatever is left), treating literal
pools as data and an odd in-image word in a pool as the address of a function
that is taken, and finding functions that do not return by the absence of any
path to a return, not from a list of names.

A table that was given is audited against this: functions without a symbol
(`missing`), sizes that disagree with the extent of the code (`wrong-size`),
symbols in the middle of an instruction (`mid-instruction`), data symbols over
code (`data-covers-code`), overlapping symbols (`overlap`), and — with sources —
names at the wrong place: when the proof of a function fails where the table
puts it and succeeds two or four bytes away (`wrong-address`) or at the address
of another symbol (`swapped`), the table is corrected and says so. A table that
is merely consistent is never trusted for more than its entry points.

Matching to source is by cheap signatures first (constants, calls, peripheral
addresses, size) and by proof always: a function gets a source name only when
the equivalence proof succeeds. Objects are located the same way, as the
addresses under which the proofs of the functions using them succeed.
A match needs at least one verified path with defined behavior. For example,
if a proposed address makes a pointer null and the source always dereferences
it, that trial identifies neither the function nor the pointer.
The report lists source functions that were matched, those not found (`-v`: with
the result of the best attempt) and functions of the binary without source.

A raw image records no core: name it with `--cpu` (see [The core](usage.md#the-core))
when its code goes beyond ARMv6-M. Discovery finds such code without it, but
the proofs that name functions and the verification that follows leave every
function that uses Thumb-2 `UNSUPPORTED`.

On the firmware corpus without any symbols (`tests/discover.rs`, six builds,
gcc and clang, `-Os` and `-O2`) every byte called code is code, 95–96% of the
functions and 98% of the instruction bytes are found from the vector table
alone, and 13–16 of the 28 source functions are named by a full proof, 2–3 more
as bounded matches and 2 by the vector table (several of the rest are inlined
everywhere and have no code of their own).

## Discovery at the scale of a firmware

On a stripped image of some hundreds of functions, naming by proof alone would try every
source function at every address. `--discover` narrows the candidates first, and says for
each name how it was obtained:

- function pointers in constant tables reached from code are entry points.
  As each candidate is accepted, the scanner checks later candidates
  against its instructions and literal pools. A forward branch after
  restoring the link register can also identify a tail call when the
  target immediately saves the link register in a new frame.
- constant objects of the source are located in the image by their contents; a function
  pointer in a located object names the function it points to (`by-data`, not a proof);
- a function already named tells where its callees are (`by-calls`, not a proof);
- each candidate is then compared with the source. `proved` means proved equivalent with
  every callee it relies on proved as well; `conditional` means proved given the names of
  its callees, some of which are not proved; `bounded` means no difference on the paths
  explored within the budget.

For images with more than 400 functions, discovery can compare a call with
an unnamed target and record the target's identity as a hypothesis. It uses
constants and globals from the caller and its callees to rank candidates.
Only the caller's own globals need candidate addresses before the trial.
For example, proving a call to the allocator can locate the allocator even
before discovery finds the garbage collector's state. If a longer trial
reaches more calls, its result includes those dependencies too.

Two otherwise identical callback tables can have different users. If a
located function references just one candidate address for a table and
no other candidate table claims that reference, discovery can narrow the
search to that address. The contents and pointer targets must still match.

Once the call graph stops growing, discovery can use the last of its
four attempts on a function whose candidates or known callees changed.
It checks tentative bounded matches again when more information arrives.
For example, a later callback table can identify a different function at
the address. A direct call to a proved function outside the source's
possible callees can also rule out a tentative match when no caller
confirms it.

Only `proved` is a proof, and a proof says what code does, not what it was called. Three
kinds of match are therefore not given as names by proof: `weak`, a source function that
returns nothing, calls nothing and assigns nothing (any code without effects fits it; no
address is named after it); `ambiguous`, a function proved at an address where another one
is proved too, or at several addresses (functions that behave alike, or folded by the
linker: all the names are listed); and an unproved match at an address where another
function is proved, which is dropped.

When a wrapper and its only callee have the same signature, the compiler
can inline the wrapper everywhere and leave just the callee. If another
function also uses that callee and its address is still unknown, discovery
can try the wrapper's address for it. Two independent proofs at that
address leave both names ambiguous.

Several source functions can agree with the same code on the first few
paths and disagree on the next. If a bounded match shares its address
with another candidate, discovery leaves it out of the recovered table
unless the supplied symbols, constant data or callers independently
place it there. The report explains the conflict under the missing name.

The verification that follows uses the recovered table as a hypothesis. A `MISMATCH` under a
name that discovery chose takes that name back (or the unproved name of the callee the
mismatch is about), and verification runs again until no such mismatch is left; the names
taken back are listed. `--emit-symbols` is written (atomically) when matching ends and again
after names were taken back, so an interrupted run leaves a whole table; progress is
reported on stderr round by round, and `--timeout` ends matching with the names found so far.
The search for each source function is bounded by effort, not by time: the work units of its
trials (as for `--work-limit`) plus one per thousand entries of the memory logs they looked
at (start-up code that clears memory word by word builds few terms but walks long logs). The
names found are therefore the same on a fast machine, a slow one and a loaded one.
When proofs place functions that nothing reached, discovery runs again with
them as entry points, and matching runs a second time over the extended table; a trial
that failed in the first run is not made again in the second when it is the same trial (the
same placement of everything, the same code at the address tried). Only failures are taken
over: every name comes from a trial that succeeded in the run that gives it.

A table written by `--emit-symbols` records after each name where it comes from, and a later
run that reads it with `--symbols` says how many of its proved functions rest on names the
user did not give and how many on names that are not proved either; this goes by the
column, not by the header of the file. A table without that column cannot be told from one
the build produced: it is the user's own statement and is trusted as any `--symbols` file
is. The same run counts the binary coverage a second time without the code that is proved
under a name that is not (`Binary coverage without the code under such names: ...`).

A name that is `conditional` is proved given the names of the functions it calls; when those
become proved, it is proved, and this is repeated until nothing changes. What remains is
listed with the reason: `conditional on: mp_map_lookup (bounded; 18), ...` gives each name
that conditional ones rest on, how that name stands, and how many rest on it.

A symbol that the source only declares and the linker script defines (`_estack`, `_sdata`)
has no content to find it by. It is reported as `inferred   _estack = 0x20002000 (...)`, and
written to the table with that provenance, when the image holds an address where the
initialised data of the source holds the symbol (the first word of a vector table), or
when a function that uses it is proved with that address among the constants of its code.
The second needs the proof: start-up code that is only bounded (see below) gives none.

On the small firmware of the tests `_estack` is inferred from the
vector table; `_sdata`, `_edata`, `_sbss`, `_ebss` and `_sidata` are not, because the
start-up function that uses them is only bounded on a raw image ("path limit; 0 paths
proved"), also when the five are given with `--symbols`, while it is proved with the ELF
file. That difference is not understood yet.

## Stripped MicroPython

The [MicroPython benchmark](micropython.md) builds the minimal Cortex-M4
port with GCC 16.2.1 at `-Os`. The stripped test gives discovery the raw
image, source files and build options. It uses the linked ELF to check
the names afterwards. Both runs below used a work limit of 30,000.

| Matcher | Names after verification | Correct names | Accuracy | Functions proved | Mismatches |
|---|---:|---:|---:|---:|---:|
| `a5656ad1` | 520 | 510 | 98.1% | 421 | 0 |
| `2f1a46b4` | 534 | 531 | 99.4% | 450 | 0 |

The first run used four jobs. The second used the proof engine from
`ac7e7d76` and a copy of the stripped test with 16 jobs. Verification
withdrew two proposed names and checked the revised table again. None
of the three remaining wrong names was marked `proved`. Name recovery
and verification measure different things. A correct name locates the
code to check, even when the proof runs out of work.

For example, this build disables floating-point support, so
`arg_looks_numeric` forwards to `arg_looks_integer`. Both source functions
match the five paths in the same code. The ELF names it
`arg_looks_integer`, but discovery reports both names as ambiguous.
