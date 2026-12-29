# Constant-time code

Cryptographic code is written so that its running time does not depend on its secrets: no
branch on a key byte, no table indexed by one, no division of one.  A compiler is free to undo
that, since C says nothing about time: a mask computed from a comparison can come back as a
branch.  cverif proves, for the functions a project marks, that the *binary* is constant time
with respect to the marked secrets.

## Marking functions and secrets

`include/cverif.h` defines two macros.  cverif predefines `__CVERIF__`, compilers do not, so
for a compiler they expand to nothing (no warning, not even with `-Wall -Wextra -Werror`):

```c
#include "cverif.h"

SECRET uint8_t device_key[16];                       /* the contents of an object */

CT int ct_compare(const uint8_t *SECRET a,           /* the bytes a points to */
                  const uint8_t *SECRET b, size_t n) /* n: public */
{
    uint32_t d = 0;
    for (size_t i = 0; i < n; i++)
        d |= a[i] ^ b[i];
    return (int)((1 & ((d - 1) >> 8)) - 1);
}

CT uint32_t ct_select(SECRET uint32_t bit, SECRET uint32_t a, SECRET uint32_t b);
```

`CT` marks a function, on its definition or on any declaration.  `SECRET` on a pointer parameter
makes the memory it points to secret (the pointer value stays public); on any other parameter,
its value; on an object, its contents.  Marks on any declaration of a function count.
Everything not marked is public (`PUBLIC` states it of memory the analysis would otherwise take
as secret: see [Memory declared public](#memory-declared-public)).  For code that cannot be
edited:

```
cverif fw.elf src/ --constant-time aes_encrypt:*key,*state --secret round_keys
cverif fw.elf src/ --constant-time mix:k            # the value of parameter k
cverif fw.elf src/ --constant-time mix:0            # parameters by position, from 0
```

Some code reveals a value computed from its secrets on purpose: the verdict of a MAC check, or
BoringSSL's point addition, which computes in constant time whether the case is a doubling and
then branches on that (`constant_time_declassify_w`).  `DECLASSIFY(e)` (an expression, `(e)` for
a compiler) states that the value of `e` there may be revealed:

```c
CT int mac_check(const uint8_t *SECRET a, const uint8_t *SECRET b)
{
    uint32_t d = 0;
    for (int i = 0; i < 16; i++)
        d |= a[i] ^ b[i];
    return DECLASSIFY(d) == 0 ? 0 : -1;    /* whether they differ, not where */
}
```

The machine code may then depend on that value, and on nothing more of the secrets: a branch on
the declassified condition is accepted, but not one on a part of it (a compiler that tests
`a & b & c` with three branches reveals which part failed), nor a loop that stops at the first
difference.  The claim becomes: two runs with the same public inputs that release the same
values take the same time.  The release is not tied to a moment (code that depends on the value
before the source releases it is accepted); a value released only on some paths of the source is
taken to be the same in the two runs only when both reach the release along the same path of the
source, so after a branch of the source on a secret the release may not suffice and the
function be reported.  A function whose callees declassify does not get their releases (they are
verified on their own).

The timing model is that of the core the binary is for: the core clang records in the build
attributes, or `--cpu` (and `--fpu`).  GCC records only the architecture; an ARMv7E-M build
without `--cpu` is checked under the rules of the Cortex-M4 and the M7 together, the stricter
of each.
Constant-time checking is part of the normal mode only, not of `--compare` (where the marks of a
table are checked against each image but not used).  `-U __CVERIF__` makes cverif
ignore the annotations, as a compiler does.

## Marks in the symbol table

A verification script can ship the marks with the symbol table instead: a line of an `nm`
listing may carry them after the name, so neither the source nor the command line changes.

```
08001234 00000120 T aes_encrypt ct=*key,*state    # --constant-time aes_encrypt:*key,*state
08001400 T mix ct=k                               # --constant-time mix:k
08001480 T mix2 ct=0                              # parameters by position, from 0
08001500 T zeroize ct                             # --constant-time zeroize (no secret parameter)
20000100 00000010 D round_keys secret             # --secret round_keys
20000200 00000004 D SystemCoreClock public         # --public SystemCoreClock
```

`ct`, `ct=<params>`, `secret` and `public` mean exactly what `--constant-time NAME`,
`--constant-time NAME:<params>`, `--secret NAME` and `--public NAME` mean; the parameter list
is the same (names, positions, `*` for the memory a pointer points to) and has no spaces.  In the POSIX format
(`nm -P`) the marks follow the value and size, in the System V format (`nm -f sysv`) they are an
eighth `|`-separated field, and in a table written by `--emit-symbols` they come before the
provenance column (`  # ...`).  Other words after a name are left alone as before (`nm -l` puts
`file:line` there), so a marked table is still read by tools that take the first columns; a word
`key=value` with an unknown lower-case key is refused as a misspelt mark (the other
mark is `caller-frame=N`, see [usage.md](usage.md#functions-that-run-in-their-callers-frame---caller-frame)).  A link map carries no
marks.

Marks are checked, not trusted to fit: `ct` is accepted only on a function line (`T`, `t`, `W`,
`w`, `i`), `secret` and `public` only on a data object (`D`, `d`, `B`, `b`, `R`, `r`, ...), and every marked name
must be a function or object of the image.  For a raw, HEX or S-record image the table is the
symbol table; for an ELF file the table may be given alongside it as well (its other lines are
not used, as before), and a marked name must then be one of the ELF file's symbols of the same
kind at the address the line gives (in a relocatable object, whose addresses cverif chooses, the
name and kind are enough).  A mark on a name the image does not have, at another address, or
naming a parameter the source function does not have, is an error (exit status 2), not ignored.
The marks of a function add up, wherever they come from: source annotations, `--constant-time`
flags and any number of marked lines, each naming more secret parameters (the union: declaring
more secrets only makes the claim stronger).  `--emit-symbols` writes the marks of the table it
was given back after the names, one `ct=` list per function.

A mark in the source is said of the function, or the object, whose declaration carries it,
never of its name.  Two units may each have a static function of one name, and a static
function may have the name of the external function of another unit: those are different
functions, and `PUBLIC` on a parameter of one is no assumption about the other, nor is
`SECRET` on an object of one unit a mark of a static object of that name in another.  A
name on the command line or in a symbol table tells no unit, and names every function, or
every object, of the sources so called: what it says has to be sayable of each (a parameter
that one of them does not have is an error that names the one, exit status 2), and
`--public F:*p` is then an assumption about each, which the claims name.

The checks read the marks of a function by its name.  Where several functions of one name
do not carry the same marks (one is marked constant time and another is not, or their
secret parameters differ), nothing is read under the name: a call of it is a call of a
function that is not marked, so secrets given to it are a violation, and each marked
function of the name has a result that says it was not checked:

```
INCONCLUSIVE mix   4 bytes   1 paths   0 ms  constant time not checked: the sources have 2 functions named mix whose constant-time marks are not the same (declared at mark_c.c:13, mark_d.c:5), and the marks of a function are read by its name: none of them is checked, and a call of the name is a call of a function that is not marked
```

Giving one of them another name, or marking them the same way, has them checked.  The
static functions of a header, which every unit that includes it has, carry the same marks
and are checked as before.

## What is proved

On every path of the machine code of a marked function explored by the equivalence proof,
under the source's defined-behaviour preconditions:

1. every branch condition is independent of the secrets: conditional branches, compare and
   branch, the conditions of instructions in IT blocks, table branches, computed jumps and calls,
   loop exits and returns.  The one exception is an IT block whose condition depends on secrets
   and whose conditional instructions are all single-cycle data processing on the core: an
   instruction that fails its condition takes one cycle, so the time is the same, and the block
   is executed as a select (the path does not fork on a secret).  A conditional load (one cycle
   when it fails, two when it executes), store, branch, return or multi-cycle instruction there
   is a violation;
2. every load and store address is independent of the secrets;
3. instructions whose time depends on their operands get no operand that depends on the secrets
   (see the timing model below);
4. a call passes nothing that depends on the secrets, as an argument or as the target, and no
   pointer into secret memory, and leaves no secret in memory where the callee can read it,
   unless the callee's code is in the image: it is then checked as constant time for what the
   call gives it (see [Functions given secrets](#functions-given-secrets); the caller's claim
   rests on the callee's, as the report says).  A function whose code is not here may be given
   secrets if it is marked constant time and the parameters receiving them are secret there;
   `memcpy`, `memmove`, `memset`, their `__aeabi_` forms and the wiping functions
   (`explicit_bzero`, `bzero`, `explicit_memset`, `memset_s`: `memset` under another name, as in
   newlib, where `explicit_bzero` calls `bzero`, which calls `memset`) may copy or fill secret
   bytes but must get public addresses and lengths.  The C library's `abs`, `labs`, `llabs`
   and `imaxabs`, which a freestanding compiler calls where a hosted one computes the value
   (#88), may be given secrets where their code is in the image: that code is checked as
   constant time with its argument secret, along with its verification against what the name
   promises (see [Library routines without source](how-it-works.md#library-routines-without-source)),
   and the caller's claim rests on it (newlib's `cmp r0, #0; it lt; neglt r0, r0` is constant
   time on the cores where an IT block under a secret condition is, a version that branches is
   a violation).  Every other run-time routine of the compiler
   (division, 64-bit arithmetic, soft float, bit counts) is taken to be variable time: libgcc's
   are.  So are the C library's routines that read a string or a block up to a byte they
   look for (`strlen`, `strnlen`, `strchr`, `strrchr`, `memchr`, `strcmp`, `strncmp`,
   `strcpy`, `strncpy`, `strcat`, `strncat`): what they return says how far they read, so
   their time depends on the bytes.  Giving one of these a secret operand or a pointer to
   secret bytes is a violation of the caller, which says what the routine's time depends
   on.  Giving it public data is no obligation at all: the caller is constant time
   whatever else it holds secret, and the routine gets no timing claim (see
   [Library routines whose time depends on their data](#library-routines-whose-time-depends-on-their-data)).

"Independent" is decided exactly, by self-composition: a second copy of the secret inputs is
made (secret symbols renamed, secret memory read from a memory of its own) and the term is
proved equal to its copy, with the same public inputs, under the path condition; every earlier
branch having been proved independent, both copies follow the path.  The prover is the one of
the equivalence proof, so masking idioms are accepted however they are written: `x ^ x`,
`-(c) & m`, `(a & m) | (b & ~m)`, a borrow computed with shifts.  A term that mentions no
secret is accepted without asking the prover.

What is secret: the value of a secret parameter that is not a pointer; every byte loaded
through an address computed from a secret pointer (the whole object is unknown, so any load
based on the pointer reads secret memory); the contents of a secret object; anything computed
from these, including values stored to memory and loaded back; after a call that was given
secrets, its results (but the value it returns, when the callee's own check finds that value
independent of its secrets), and all of memory unless the callee is checked here and stores
nothing that depends on its secrets outside its own frame (see below).

**Error paths.**  Firmware checks its secrets and stops on a failure: `ensure(ok)` calls a
handler declared `_Noreturn` / `__attribute__((noreturn))` (`__fatal_error`, which then drives
a display).  A run that calls such a function never returns and has no time to compare, so the
claim is made for the runs that return: a conditional branch (or a conditional return ending an
IT block) one of whose arms only leads to a call to a function the source declares not to
return (straight-line code, unconditional branches followed, no other call) need not have a
condition independent of the secrets, and nothing on that arm or in the handler is checked.
Two runs that both return take the branch the same way.  What the failure reveals is that it
happened, which the run shows anyway; when the condition may depend on the secrets, the result
says so: `[constant time, for the runs that do not end in __fatal_error (whether they do may
depend on the secrets)]` (`"unless_ends_in"` in the JSON), and callers whose claims rest on such
a function say it too.  An arm that does anything observable before failing (logs a value,
calls another function) and a handler that is not declared noreturn are checked as before.
That a handler does not return is a fact of the function, not of its name: a static function
that returns is called like any other function, and what follows its call is checked, though
a static function of another unit has its name and is declared `noreturn`; a static function
of a header that is declared so is a handler in every unit that includes it.  Where the same
code fits two static functions of one name, only one of which is declared `noreturn`, the
code is no handler (which of the two a call reaches is not told).  A path that was taken to
end in a handler and comes back to the caller is not a proof: `UNSUPPORTED`, `constant time:
a path taken to end in a function that does not return comes back to the caller`.
The stack protector's `__stack_chk_fail`, which code built with `-fstack-protector` calls when
the canary of its frame was overwritten, is such a handler (the compilers declare it not to
return, and it takes no arguments, so what the registers hold at the call is given to nobody),
unless the source defines one that returns; a run calls it only where the guard changed while
the function ran (see [how-it-works.md](how-it-works.md#stack-protector)).

## Results

```
PROVED       ct_min             24 bytes     1 paths       0 ms  [constant time]
PROVED       ct_memcmp          50 bytes     7 paths       9 ms  [constant time (every loop iteration, by induction)]
CT-VIOLATION leak_sbox          16 bytes     1 paths       0 ms  the address of a 1-byte load depends on secrets at 0x1019a <leak_sbox+0x6> (source ct.c:151): 0x102dd with secret x = 0x1; 0x102dc with secret x = 0x0
CT-VIOLATION leak_mod           10 bytes     1 paths       0 ms  `udiv r3, r0, r1` gets an operand that depends on secrets; on the Cortex-M3 it takes 2 to 12 cycles: the divide finishes early when dividend and divisor are close in size at 0x101a4 <leak_mod+0x0> (source ct.c:156): 0x80000000 with secret x = 0x80000000; 0x7fffffff with secret x = 0x7fffffff
...
constant time:   23 proved, 2 bounded, 10 violations, 0 not established
verdict:         CT-VIOLATION - a function marked constant time is not
```

* `CT-VIOLATION` (`"ct-violation"` in the JSON) gives the reason, the instruction, the source
  line and a witness: two assignments of the secrets, with the same public inputs, under which
  the branch goes the other way, or the address or operand differs.  The source line is that of
  the instruction when the binary has debug information (`-g`; DWARF line tables, relocatable
  objects included), else that of the source branch on the same condition if there is one.  A
  violation sets the score to 0 and the exit status to 1, as a mismatch does.  A MISMATCH takes
  precedence: constant time is not checked on code that differs from its source.
* Every violation of a function is reported, not only the first: the first found is on the
  function's line, and each further one on a line of its own below it (`also: ...`, the same
  form), followed by each callee given secrets that is not constant time.  So a first violation
  that is harmless (a branch on a round count the marks do not yet declare public, a callee's
  false alarm) does not hide a real leak after it, and the marks can be refined one violation at
  a time.  An instruction is reported once for each reason, whatever the number of paths or loop
  iterations that reach it, and at most 1024 per function.  Past a violation the checks take the
  value that failed (the branch condition, the address, the operand) as revealed at that point
  on that path, so that each further violation is one of its own, not a consequence of the
  first: two runs that branch apart differ in everything after the branch.  A further
  obligation is first tried on pairs of runs made from a counterexample found before (the
  second run the first with one bit of one secret input changed, each pair checked by exact
  evaluation against everything the solver would assume), which finds most further violations
  at once, however long the function (every table load of an unrolled AES); the others get a
  short try of the solver each.  When the checks do not all settle (the solver gives up on a
  few, after which they stop, or the list reaches its most), the list is cut short and the
  report says so, on a last line of its own: `also: further violations not checked: <why> (N
  instructions not checked)`, and the count of violations says how many functions' lists are
  incomplete (`1 violations (1 not all listed)`).  The verdict is the first violation's, as
  before.  What a callee is given past a violation is decided for two runs that both reach the
  call, on the same path: the conditions of the branches that depend on secrets are taken as
  the same in both runs (not the other values revealed, an address or an operand), so a value
  the path fixes is public there.  After `cmp r5, #0; bne` taken on a secret, `r5` passed as a
  NULL argument on the arm where it is 0 (GCC reuses the register instead of loading `#0`) is
  given as public, and the callee is checked for that; a value the path does not fix (`r5`
  where only `r5 != 0` is known) is still secret.
* A marked function whose equivalence is PROVED and whose obligations all hold is `PROVED` with
  the note `[constant time]`.
* A bounded path check with at least one completed path reports
  `[constant time on the explored paths only]`. With zero completed paths
  and no independent timing proof, the timing claim is inconclusive. A
  caller that depends on this claim also reports that constant time has
  not been established. The same rules apply to a library routine proved
  against its functional contract, unless its contract proof also
  establishes timing (see below).
* A violation does not need a completed path.  Where the source's path is cut by the branch
  depth limit (a function that branches on every bit of a secret has no path that ends within
  any limit), the binary is still run on as far as the source went, its values not compared,
  and a branch, address or operand that depends on secrets there is reported: such a function
  is `CT-VIOLATION`, not `BOUNDED` with no completed path.
* A function whose timing was not checked says so, and its claim is `"inconclusive"`:
  `[constant time not checked: no time left under --timeout]` for a function that was not
  started, and `[constant time not checked: time limit reached before any path was
  explored]` for one that the clock stopped with 0 paths. A function proved on its own
  whose check for the secrets of its callers could not start is `INCONCLUSIVE`
  (`constant time not checked: no time left under --timeout for the check with the secrets
  its callers give it`). A violation found before the deadline stays. The summary line
  counts these functions: `5 not established (3 not checked)`; the count also includes
  the functions whose binary differs from the source, those marked functions that are
  only proved as their callers call them (see [below](#internal-functions-the-compiler-fitted-to-their-callers)),
  and those that have no code of their own or are not checked for another reason (see
  [Marked functions that are not checked](#marked-functions-that-are-not-checked)).
* A function whose check did not run gave the functions it calls nothing, so they are not
  checked for the secrets it gives them. Those that no check gave secrets cannot say so on
  their own lines: they are `PROVED`, which says nothing of constant time. The function's
  result names them: `[constant time not checked: ...; not checked either, for the secrets
  it may give them: f, g]` (the first eight, and how many more), `"callees_not_checked":
  [names]` in its `"constant_time"` entry in the JSON (all of them), and a line of the
  summary (`2 of the not checked call functions that are not checked for the secrets they
  may give them`).
  They are the functions with code in the image that the source of the function calls,
  and those that these call: through functions that have no code of their own, and through
  those whose own results say nothing of constant time, so that a helper several calls
  down is named too; not through a function whose result names its callees itself. The
  nearest come first. Which of them the function gives secrets, only its check could
  tell. A check of a callee that did not run names the caller that asked for it
  (`[constant time not checked: ..., for the secrets of caller f]`), and does not read
  `checked for caller f`.
* A check that `--timeout` left unmade, or cut short, leaves more than its own function
  open. A run with the time makes it, and what it then gives the functions it may call is
  not known: so none of them is constant time for all it is given, whatever the checks
  that were made found, and each that had a claim reads `INCONCLUSIVE` (`constant time not
  checked: no time left under --timeout for the check with the secrets its callers give
  it`). A helper that two marked functions give secrets to is not `[constant time, checked
  for caller f]` while the check of the other, or of a function between the two, was not
  made: the run with the time may find it a violation for the secret of that one, and `f`
  with it. Nor is a function whose own check was made and took something of such a
  function (that it leaves no secret in memory, what it returns or writes): it reads
  `constant time not established: no time left under --timeout to settle the checks of
  its callers and callees (not settled: g)`, naming the functions in question. So a claim
  of constant time in a run that the deadline cut is one that the run with the time makes
  too, and `checked for caller` lists every caller that may give the function secrets. A
  check that its share of the time cut short keeps what it says of the paths it explored.
  A violation stands, and its line of further violations says that the function was not
  checked again (see below).
* Under `--timeout` a check has a share of the time left. A result that this share cut
  short, and not the function's own `--time-limit`, says so (`time limit (a share of the
  time left under --timeout: ...)`), and the check is made once more with the function's
  own time limit once the other checks have settled, if the run has the time (see
  [Speed and limits](usage.md#speed-and-limits)). A check given up for memory says `out of
  memory`, like any function given up, and is not taken for one that the clock cut: a
  later round that makes it again gives it the time it had.
* Where the marked functions' part of the run was over before the checks of callees had
  the time they are to have (before they started: a marked function that waited through it
  for memory is verified with the other functions; or between two of their rounds, or on
  one of them), the checks are made after the other functions, with the time the run has
  left, and those that were made to their end before are not made again. A check that the
  clock had cut is made again, and keeps the result it had where it cannot be, or where the
  clock cuts it again before it has explored as much. If the deadline cuts them there, the
  results are those of checks that any deadline cuts: a check that was made counts (a
  violation it found is reported as the point below on checks that do not settle says, a
  function is constant time where every check that may give it secrets was made), and a
  check that was not made says so, as above.
* Under `--timeout`, the marked functions and the functions they give secrets to are
  checked before the other functions (see [Speed and limits](usage.md#speed-and-limits)).
* The checks of callers and callees are made in rounds, each given what the checks before
  it found. A check that a later round gives the same as an earlier one, in everything it
  looked at, is not made again, and the threads that a round leaves idle make the checks
  of the next rounds ahead; a result is taken only where the check was given what its
  round gives it, so the report does not depend on this (see
  [Speed and limits](usage.md#speed-and-limits), and
  [the progress log](output.md#progress-log) for what a run says of its checks).
* The checks of callers and callees are repeated until they settle, and a violation found
  on the way can be taken back: a caller's first check may take the address of a local
  buffer as secret until the words its callee writes are known. When `--timeout` stops the
  checks before they settle, a violation is reported only for a marked function whose
  check for its own marks found it and no word a callee writes could take it back, and for
  a marked caller whose own check gives secrets to such a function. Such a violation is
  established before any of these checks, and is reported wherever they stop: it is a fact
  about the code, and `not checked` is for what was not established. Where the caller's
  own check was to be made again (one of its callees had been checked meanwhile) and was
  not, its line is still the violation, in the same words, and the line of its further
  violations says what was not checked: `also: further violations not checked: no time
  left under --timeout to check the function again; not checked either, for the secrets
  it may give them: g` (`"violations_cut_short"` in the JSON, and `1 not all listed` in
  the summary). Every violation of a function that a run with the time checks again, or
  for more, has that line: what else such a check finds in it is not known. So the
  violations a run reports are those of the same run with less time, and more. Every
  other violation
  found so far is `INCONCLUSIVE` with `constant time not established: no time left under
  --timeout to settle the checks of its callers and callees (not confirmed: ...)`, and a
  caller resting on it says `it rests on f: violation, not confirmed for this caller`. A
  function that is not marked keeps a claim only for the callers it names (`checked for
  caller ...`), and only where no check that may give it secrets is missing (see above).
* The JSON entry of a function checked as constant time has `"constant_time": {"claim": "proved" | "bounded" |
  "violation" | "inconclusive" | "unsupported", "note", "rests_on": [{"name", "claim"}],
  "checked_for": [callers], "callees_not_checked": [callees], "public_return_of": [callees],
  "violation": {"reason", "address",
  "symbol", "symbol_offset", "file", "line", "witness"}, "violations": [{...}],
  "callee_violations": [{"name", "reason"}]}` (`"checked_for"` only for a function checked for
  the secrets its callers give it, `"callees_not_checked"` only for a function whose check
  did not run, or was not made again or to its end under `--timeout`, and that may give
  secrets to functions with code in the image, see above: every one of them, where the
  note or the line of further violations has the first eight,
  `"public_return_of"` only for one that took the value a
  callee returns as public, see below; `"violations"`, every violation of the function's own
  code in the form of `"violation"`, the first being it, and `"callee_violations"`, every
  callee given secrets that is not constant time, only when there are some; and
  `"violations_cut_short"`, the line that says why the list is incomplete, only when it is).

A function given secrets by a marked caller that is itself a violation makes the caller one
("gives secrets to f, which is not constant time"); one that is only bounded or not established
makes the caller's verdict as weak (`BOUNDED ... timing depends on bounded callees`,
`INCONCLUSIVE`), repeated along chains of calls.  So does a callee marked constant time whose
code is not in the image, or was not checked: nothing is established of its time, and the
caller's claim is `INCONCLUSIVE` (`it rests on f: not verified`).  The C library's memory
routines (`memcpy`, `memset`, ...) given secret bytes are such callees: their code in the image
is checked as constant time with the bytes behind their pointers secret, and a call that
reaches no code (an object file) is one of an unknown function.

### Marked functions that are not checked

A marked function is checked where it is verified as a function: its own code, under its
own marks. Every function that carries a mark, in the source, by `--constant-time` or in
a symbol table, has a result with a claim all the same. One that is not checked is
`INCONCLUSIVE`, with `constant time not checked: ...` and what kept it from being checked,
and counts in the summary (`4 not established (4 not checked)`): a report without a
violation never leaves a mark out.

```
INCONCLUSIVE cmp_marked   0 bytes   0 paths   0 ms  constant time not checked: the function has no code of its own in the image (its code is cmp_marked.constprop.0, which is the function under no calling interface that was tried, and is followed from its callers: selftest, shorttest); nothing checks its code for its own marks there (a function is checked for its own marks: marking its callers constant time, with the same secrets, checks its code for them)
INCONCLUSIVE look         0 bytes   0 paths   0 ms  constant time not checked: the function has no code of its own in the image (inlined into its callers: mixed_look, other_look, top_look); the checks of top_look are checks of its code for its marks (marked constant time, each call passing for what it marks secret a parameter of the caller marked so), and nothing checks its code for them in mixed_look, other_look
INCONCLUSIVE unused_ct    0 bytes   0 paths   0 ms  constant time not checked: the function has no code in the image (no function with code calls it)
INCONCLUSIVE ext_mix      0 bytes   0 paths   0 ms  constant time not checked: the function is declared in the sources that were read, which do not define it, and the image has no code of it
```

* **No code of its own.** The compiler put the function inline in every caller, or built
  one copy of it for a value every caller passes (`f.constprop.0`, a table and a length
  built into the code), which is the source's function under no calling interface: such a
  copy has no verdict of its own and is followed from the callers. The result has 0 bytes
  and names the functions that hold the code: those with code that call it, directly or
  through functions that have none either.
* **Where its marks are applied.** A function is checked for its own marks, so code that
  is inside a caller is checked for the caller's. The result says in which callers that
  is a check for the function's marks too: a caller that is marked constant time itself
  and at every call passes, for each parameter the function marks secret, a parameter of
  its own marked the same way (the value for a value, the memory for a pointer's memory)
  that it only reads. What those checks find is on the results of the callers: a leak in
  the function's code is a violation of the caller, at the instruction. In every other
  caller (not marked, passing another value, reached through a function without code)
  nothing checks the code for the function's marks, the claim is open, and the result
  says so. Marking those callers, with the same secrets, checks it.
* **A function that has code of its own and is also put inline** in some callers is checked
  on its own code; its copies inside callers are part of the callers, checked where they
  are marked.
* **No code at all**: nothing with code calls it (the link left it out), or the sources
  that were read declare it and do not define it, or define it while the image only calls
  it as an external function (`the code of the function is not in this image, which calls
  it as an external function`). Where the image has code under its name and no source was
  read for it, the result has that code's address and size (`the sources that were read
  do not define the function ...`). A caller that gives such a function secrets says, as
  before, that its claim rests on it (`it rests on ext_mix: not verified`).
* **Written in assembly** (a `naked` function, a routine of an assembly file that a C
  declaration marks): its instructions are compared with that text, and nothing checks
  their timing. It is not `PROVED`: `constant time not checked: the function is written
  in assembly (its instructions are compared with that text, and their timing is not
  checked)`. So is a routine of the library that is proved against its contract only
  (`the library contract does not establish constant time`).
* **Fitted to its callers** with its code kept under its name: see below.
* **The cache** is not one of the ways: a run with marks does not use it (it says so once),
  so no result of a marked function is one that an earlier run without marks kept.
* **Under `--only`** the run is of the functions asked for. A marked function that it
  leaves out, and that no selected function gives secrets to, has no result; the summary
  counts them (`6 more functions marked constant time not checked: not among those --only
  selects, and given no secret by them`) and the JSON names them
  (`"constant_time_not_selected"`). One that `--only` names and that has no code of its
  own has its result, and is still a name that selected no function.

A name given to `--constant-time` that no function of the sources has is an error, as
before.

### Internal functions the compiler fitted to their callers

A function of internal linkage that is not inlined gets the interface its callers need, not
the one its source has: a parameter nothing reads is left out and the ones after it are
passed a register down, a value no caller passes is taken as never passed (the test of a
loop's entry goes where every caller gives a length that is not zero), a constant one caller
passes is built into a copy for that caller. Such code is the source's function only as its
callers call it, and that is how it is proved (`PROVED ... (as called from f, g: the compiler
changed how this internal function is called)`, or `(as f.isra.0, which is not passed x)`
where the name of the code tells the interface and the proof confirms it; see
[how-it-works.md](how-it-works.md)).

A check of constant time is held to the same interface. Where the interface is known (the
source's own, or the one a clone's name tells), the function is checked on its own, like
any other. Where it is not, the function is not checked on its own at all: a check made
under the source's signature would be a check of an interface the binary does not have, and
could take the secret for the register the code no longer reads. Instead the check of each
function that calls it follows its code, and its instructions are checked there, with the
secrets that caller gives it, in the registers and the memory the caller's own code leaves
them in:

```
PROVED       cmp_var      22 bytes    48 paths       0 ms  (as called from selftest, nonce: the compiler changed how this internal function is called)
PROVED       nonce        36 bytes    15 paths      17 ms  [constant time, checked for caller sign]
PROVED       sign         14 bytes     1 paths       0 ms  [constant time]
```

* Such a function has no claim of its own: its line says nothing of constant time, and the
  claim of each function that gives it secrets is a claim about its instructions too, for
  the calls that function makes. So "constant time" is said for every call the image makes
  with secrets, each in the check of the function that makes it.
* A leak in it is a violation of the function that gives it the secret, at the instruction
  of the internal function (`CT-VIOLATION scan_key ... at 0x1002e <scan+0x18>`), and of
  the marked functions above that one (`gives secrets to scan_key, which is not constant
  time ...`). A caller that gives it nothing secret is not held to what another caller
  gives it. Its own line names the callers that are violations (`(modulo scan_key:
  CT-VIOLATION)`).
* A function that is *marked* constant time itself and is only proved as its callers call
  it keeps its claim open: its marks name parameters of the source, and where the binary's
  function takes them is not known. It is `INCONCLUSIVE`, with `constant time not checked
  under a changed calling interface: equal to the source as called from f, g, but where
  the binary's function takes what is marked secret is not known`, and counts as not
  checked in the summary. Marking the functions that call it, with the same secrets,
  checks its code for them.
* Where a check with the function's code followed still gave it secrets by a call (a call
  the binary makes that is not one of the source's calls of it), the claim of that check
  is not established: `constant time not established: it rests on f: not checked under a
  changed calling interface`. Where the check with the code followed does not find the
  binary equal to the source, it is `constant time not checked under a changed calling
  interface: the code of f, followed from this function, is not shown to be the source's`,
  and the line of `f` says what was found.

Following a function's code is never less than comparing its call as a call: it is what is
done for a function the compiler put inline, and for a clone no interface fits.

#### Why a marked function that was fitted keeps its claim open

The checks of its callers follow its code, and none of them is a check of its own marks.
Its claim is not taken from them, for three reasons, each of which would let a function
that is not constant time pass:

1. A caller's check runs the code twice with what that caller computes, the two runs
   differing in the *caller's* secrets. What the function's own marks call secret can be
   the same in both runs (the caller passes something public for it), and then nothing of
   the function is tested for it. Making the argument differ at the followed call needs
   the place the binary takes it from there, and that is the interface that is not known:
   the registers of the source's signature are the ones the code may no longer read.
2. On one path of one caller an argument takes that path's values only. After
   `t = y ? x & 1 : x | 2; f(t)` one bit of the argument is fixed on each path. A
   function that branches on those two bits passes the check of every path of the caller,
   and is not constant time in its parameter.
3. Code fitted to its callers may read what is no parameter of the source at all: a
   register every caller leaves a related value in. Within one caller's two runs it holds
   the same; between callers, and between paths, it does not.

What would establish the claim is a check of the function's instructions on their own, as
machine code, in which everything the code reads counts as secret (every register, every
byte it loads) except what is *proved* to carry an argument its marks leave public: a
register or a stack slot shown, at every call of the function the image makes, on every
path of every caller, to hold that argument of the source's call, and for a pointer whose
pointee is public the bytes it points to. Three things are missing for it:

- the place of each argument at the calls of a function whose code is followed. The
  verifier compares what the caller and the code do together and never determines the
  interface between them: that is why the function is `as called from`;
- the proof that the image enters the code nowhere else. Internal linkage, an address that
  is not taken and every `bl` to it lying in a function that was followed are part of
  what `as called from` rests on today; an entry by a tail call from code that is not
  compared, or by a computed branch, would have to be excluded as well;
- a timing check of arbitrary code whose only public inputs are machine places. It exists
  for the copy and fill routines of a library (below), which have one shape of loop, and
  not for code with calls and loops of its own.

None of this is done, and nothing weaker is sound, so the function stays `INCONCLUSIVE`
with `constant time not checked under a changed calling interface`, and is counted as not
checked. The ways to have its instructions checked today: mark the functions that call
it, with the same secrets (each of their checks is then a check of its code for those
secrets, in the calls that function makes); or keep the compiler from fitting it, after
which it has the interface of its source and is checked on its own (`PROVED cmp_marked ...
[constant time (every loop iteration, by induction)]` for the function of
`tests/corpus/ct_interface/fitted_marked.c` once it is `__attribute__((noipa))` for GCC
16, or has external linkage for clang 22, which fit it otherwise).

Marking an unrelated function leaves library proofs unchanged. A library contract can
establish what a routine returns or writes, including any alignment requirements that
callers must meet. It gives no timing guarantee. A direct mark on the routine or a caller
passing it secrets still needs a separate timing proof. If that check is inconclusive,
callers that rely only on the functional contract can still be proved.

A copy or a fill whose loops no induction pairs with the reference text (bytes up to a word
boundary, then words, then the tail: Rust's `compiler_builtins`, also reached through
newlib's `explicit_bzero` and `bzero`) is compared with the text on some paths only, and
proved against its contract on all of them. That second proof is then made again as the
timing proof: every branch condition, every address loaded from or stored to and every
operand of a division, a long multiplication or a floating-point operation must be computed
from the block addresses, the length, the stack pointer and the return address alone, in
the paths from the entry and in an arbitrary iteration of each loop. The fill value, every
other register and all of memory count as secret. Where it succeeds the routine is
`[constant time]` for every argument its contract covers, and its callers no longer depend
on a bounded callee. Where it does not (a branch on the fill value, a contract the code does
not meet), the claim stays `[constant time on the explored paths only]`. A violation found
on the explored paths stays a violation. When the timing part fails, the contract part of
the same proof is kept: the contract is not proved a second time.

A routine that stores words and would trap on a misaligned block (`__aeabi_memcpy4`,
`__aeabi_memclr4` of Rust's `compiler_builtins`) is proved against its contract for blocks
aligned to 2, 4 or 8 bytes only. Its timing proof is made under the same precondition, and
its claim says so: `[constant time for blocks aligned to 4 bytes]`. A caller that gives it
secrets rests on that claim only where its calls are proved to pass such blocks. A call
that is not leaves the caller unproved (`INCONCLUSIVE` where it was `PROVED`), with the
claim `constant time not established: it rests on __aeabi_memcpy4, constant time for
blocks aligned to 4 bytes, which a call here is not proved to pass`.

A mark on a memory routine itself is settled the same way when it asks no more than a
caller may give (`memset ct=*0,1`: the block and the fill value secret). A mark that makes
an address or a length secret (`memset ct=2`) asks for more than the timing proof shows.
The proof is not used for it: the routine is checked on the paths its comparison explores,
where a fill or a copy branches on its length and stores at its address, which are
violations. Where that comparison explored no path at all (a very small work limit), the
claim stays `[constant time on the explored paths only]`.

### Library routines whose time depends on their data

The length of a string, a search, a comparison that stops at the first difference and a
software division take a time that depends on what they are given. They are never claimed
constant time in their data. What is reported:

* A constant-time function that calls one with public data (a public string, public
  operands), whatever else it holds secret, is `[constant time]`. The call gives the
  routine no secret, so nothing is asked of the routine's timing and its line has no
  constant-time note.
* A constant-time function that gives one a pointer to secret bytes, or a secret operand,
  is a `CT-VIOLATION` of the caller that names the reason: `argument 1 of the call to
  strlen points to secret memory, and strlen reads the string up to its terminator: its
  time depends on the bytes there`, or `argument 1 of the call to __aeabi_uidiv depends on
  secrets, and a division routine is taken to take a time that depends on its operands`.
  `memcmp` may read both blocks whole, so nothing is known of its time from its name: the
  message says `memcmp is not known to be constant time`.
* A mark on such a routine itself (`strlen ct=*0`, possible where the sources declare the
  routine) checks its code like any marked function: the branch on a secret byte is a
  violation of the routine, and of the callers that give it secrets. With a mark that
  makes nothing secret that its time depends on, its claim is the one of its comparison
  with the reference text: `[constant time (every loop iteration, by induction)]` where its
  loop is proved by induction, `[constant time on the explored paths only]` where it is not
  (a word-at-a-time `strlen` or `memchr`). No proof against a contract settles the timing of
  these routines.

## Functions given secrets

Constant-time code calls helpers that are not marked: masks, comparisons, field arithmetic.
Where the binary keeps such a call (`-O0`, `-Os`, a function too large to inline) and the call
gives the helper secrets, cverif checks the helper as constant time itself, for what that call
gives it: the parameters whose values depend on the secrets there, the pointers into secret
memory, and every byte of memory when the caller left secrets where the helper can read them (a
public object, a local object whose address the helper can know) or an earlier call may have.
Even then, a pointer argument is a public value when the caller computes it from public values,
and the bytes it points to (as many as the parameter's type covers, up to 512) that hold public
values in the caller's memory at the call stay public for the helper, word by word: a pointer to
a hash context beside a padded key, or to a buffer next to secret bytes, gives the helper secret
only the words the caller holds as secret.  Those words stay public for the helper after its
own calls and across its loops, unless a call or an iteration may store a secret there.

Even with a caller marked `*context`, writing a public count to `context->count` can
establish that word as public at the next helper's entry. The helper can use it
to choose where to start a wipe and how many bytes to clear. An overlapping
secret store or a path that skips the write can leave the count secret. Marking
the helper itself `*context` still asks for a check with the entire context secret.

Where every secret the caller left in memory is at a fixed address (a global object written at
a constant index, or at an index the path bounds), the helper is not checked with all of
memory secret but with those words secret (up to 256 of them), every other global public: a
helper that reads a UI language or a busy flag after its caller stored a secret into a buffer
is not reported for it, and one that reads the buffer's secret word (directly, through a
pointer, or through an index it cannot bound) still is. If the helper receives
a pointer into a global structure, it can use the fields that every caller
showed to be public, even when other fields at fixed addresses hold secrets.
The caller also tracks which words of static objects the helper may write secrets to.
For example, an HMAC initializer can write a secret to a static key pad and to part
of a hash context. The count in a separate field stays public when the caller passes
that context on. Reading the pad or an address that may overlap it still reads a
secret. The same limit of 256 words applies across nested calls and copies.
When the only secret stores are in private stack objects, a helper can
borrow a pointer to an object or to a field at a fixed offset. The
checker follows addresses derived from that pointer, including addresses
of earlier fields. An unrelated global stays public. This also works
through a wrapper whose only operation is the call. The checker requires
a single route to each object and checks the actual stack contents before
treating any word as public. An escaped address, an extra alias or a
secret-dependent store address keeps the conservative check with all
memory secret.

A call passes the helper every register, not only those its parameters take: where one that
carries no parameter may hold a secret (what an earlier call given secrets left in r1, a
secret the caller keeps in r5), the helper is checked with that register secret at its entry.
A compiled C function only saves and restores such a register, and is constant time; one
whose time depends on it is not.  A register that carries no parameter is not an argument of
the call: it is never reported as one.
The helper's own calls are checked the same way, to any depth; a recursive helper rests on
itself, by induction on the depth of the calls.  A marked function given more than its marks
name is checked for that too.  When the program has secret objects, a helper may read them
wherever it is called from: every helper a constant-time function calls is then checked, and
its results are secret.

```
PROVED       h_mix                     16 bytes     1 paths       0 ms  [constant time, checked for caller ct_calls_mix, ct_then_ext]
PROVED       ct_calls_mix              10 bytes     1 paths       0 ms  [constant time]
CT-VIOLATION h_lookup                  14 bytes     1 paths       0 ms  the address of a 1-byte load depends on secrets at 0x10020 <h_lookup+0x6> (source ct_callees.c:45): 0x10265 with secret i = 0x1; 0x10264 with secret i = 0x0
CT-VIOLATION leak_calls_lookup         12 bytes     1 paths       0 ms  gives secrets to h_lookup, which is not constant time for the secrets its callers give it: the address of a 1-byte load depends on secrets at 0x10020 <h_lookup+0x6> (source ct_callees.c:45): 0x10265 with secret i = 0x1; 0x10264 with secret i = 0x0
```

The JSON entry of such a helper names its callers (`"checked_for"` in `"constant_time"`).
The helper's verdict covers the union of the secrets its callers give it. This can
produce false alarms when only one caller supplies a particular secret.

For example, a wiping helper may receive a secret-dependent pointer in one call
and a public pointer to secret bytes in another. If the combined check fails,
cverif can check the helper separately for the callers that always pass public
argument values. Where callers supply secrets in different fields of the
same structure, cverif can also check up to eight groups with distinct
memory marks. For example, one caller may write secret data to a state
array and another to a count used in a branch. A separate proof can
establish the first caller's claim while the second retains its violation.
Each separate check covers
the group's secret bytes and registers. It applies to helpers with a single body that leave no new secrets
in memory and depend only on checked library routines. The caller's timing note
records the separate check. The helper keeps its combined verdict, as do callers
that may pass a secret argument value.

An unchecked indirect call that can read secrets is a violation. Its
memory effects are unknown. For example, a callback might change a
global pointer before a retry. cverif keeps checking the caller with
secret memory and checks the subsequent calls together in a separate
pass. The failing caller lists these conditional findings under
`after_indirect` in JSON. They include any witnesses, incomplete checks
and work limits. The findings establish no timing guarantee for the
continuation. The ordinary checks for this caller cover calls before
the unchecked indirect call, including paths that never reach it.

A shared getter may return a public pointer for one caller even when
another has stored a secret pointer. For this distinction the machine
code must return the same 32-bit word from entry memory on every
returning path. Each caller must show the word public at the call, and
the getter must read a non-escaping internal pointer. The JSON field
`public_return_word` maps each getter used this way to the address of
its pointer word. The bytes the pointer designates are checked separately.

A helper can borrow a temporary that only its caller can reach. For
example, the helper might fill a fresh output with secret bytes and
then check a public control word through a different pointer. If every
checked caller supplies a private output or a null pointer, cverif
can show that a subsequent call cannot read those secret bytes. All
secret writes from earlier calls must fit within private outputs whose
addresses do not reach the next call. The checker still tracks these
writes and checks how the caller uses the result.
This requires a direct pointer to the whole temporary, no other route
to it, and a body that cannot save or return its address. Passing an
external output or an alias to the same helper drops that assumption.
A wrapper can forward the unchanged pointer to its first call when
neither another argument nor an earlier store can expose the temporary.
The check uses the smallest buffer size guaranteed by all non-null calls.

What memory holds after such a call: a callee that stores no value that depends on its secrets
outside its own frame, and calls nothing given secrets that may, leaves memory as it found it;
its results are secret.  So does a callee that stores such values only into a secret object or
through its pointer parameters (a field routine writing its result into a big number, a hash
updating its context), for a call that passes for each of those parameters memory it marks
secret or a local object of the caller: the bytes it changed are in memory the caller already
treats as secret, or in the local object, and a public global read after the call (a clock, a
round count) stays public.  Where behind each such parameter the callee stores secrets is part
of its check (its extent: the 4-byte words from the address the parameter holds, up to 512
bytes, that some store of a secret may meet, the offsets bounded on each path).  After the
call, only those words are secret: in a local object (the rest of it holds what it held, or
what the callee stored there, public), behind a pointer parameter of the caller (which counts
as the caller's own store there, at the same words), or in a static object (`sha256_Raw`
writing its digest into the padded key buffer of `hmac_sha256_Init`); a callee with no bound
on where it stores makes the whole local object secret, all of memory secret after a call
passing a pointer parameter, and storing secrets anywhere otherwise.  The secrets the caller
itself stored before such a call stay where they were, and only there: a later read is secret
where its address may meet one of them (the same pointer at an overlapping offset, or any
address the analysis cannot tell apart from them), public elsewhere; a loop that stores
secrets, or calls such a callee, makes secret in every iteration the places where it may
(widened to a range from a parameter that covers every iteration), not all of memory.  Bytes at a fixed address in a part of the
image that is not writable (constants in flash) are never secret.  A memory routine stores
nothing but the bytes from its destination on: zeros, a public fill byte or bytes copied from
public memory leave memory as it was (and what `memcpy` or `memset` returns is the
destination, a public pointer); secret bytes stored into secret memory or a local object leave
the rest public, and into the memory of a pointer parameter, or of a static object, as many as
the length can be on the path, make only those bytes secret (in the memory of a pointer
parameter, as the function's own store there). For a freestanding call with no
source-side range, a checked library copy or fill still bounds the bytes that
may become secret by the length passed to the machine routine. This bound
alone cannot show that a byte was initialized.

When C code calls the library's `memcpy` or `memmove` directly on a
non-trailing array member, a defined copy must stay within that array.
For example, a variable-length copy into `state->message` can make the
whole array secret while leaving the following count public. A copy
through a byte pointer to the enclosing structure can reach the count.
The checks on the actual addresses and length apply in both cases.

An induction attempt can explore a hypothetical iteration that writes
outside the range of the real loop. If that proof fails, only stores on
the paths actually explored contribute to the caller's result. Violations
and callee obligations still apply. An incomplete exploration bounds
the caller's timing claim as well.

When an unchecked assembly routine receives secrets, its caller still
reports the timing violation. For a straight-line integer routine in the
image, a separate check can bound all its stores outside its own stack
frame to a range within the first argument's object. It checks the
machine instructions with arbitrary input registers and verifies that
the routine restores the stack and preserved registers. All bytes in
that range can become secret. Earlier secrets elsewhere remain secret.
The check establishes neither initialization nor constant time.

A helper's check also records the words behind
each pointer parameter that it writes on every path that returns (by its own stores, a
memory routine of a constant length, or helpers that write them in turn; where a path
returns without writing for a null pointer, only for an argument the path condition shows is
not null). A wrapper can pass on a conditional write through a nested pointer.
For example, a separately marked `hmac_sha256_Init` calls `sha256_Init(&hctx->ctx)`.
If the latter always sets the count for a non-null argument, the wrapper records
that condition at the offset of `ctx`. Its caller can use the write when it
proves that the nested address is non-null, as it can for a local context.
Any secret writes that can overlap the count still make it secret.

A wrapper that forwards its pointer and byte count unchanged to a checked
wipe on every returning path can pass that guarantee on to its caller.
For example, a call to `memzero(ctx, 400)` in a Keccak initializer covers
the count at offset 392. A call with length 395 leaves one byte of that
word unchecked. When a finalizer uses the count to address another wipe,
the checker can retry with the earlier initialization result. It checks
the wipe and its callers again and revisits dependent checks if the
guarantee changes.

For an unmarked helper called only directly in the source cverif read, each
checked call that gives it secrets contributes what it can show about its pointer arguments.
The helper assumes only what all such calls show. If the helper is named in a body cverif
skipped or in assembly text, cverif discards these facts. An unrelated skipped body leaves
them intact. One such fact says that none of a run of addresses from a pointer argument is 0.
A call passing the address of a
local object (plus a constant) shows it for the object's bytes, one passing a nonzero constant
for every address that does not wrap round to 0, one passing a value the path shows is not 0
for that address, and one passing a parameter of a helper checked assuming such a run passes
the same run on.  So `hmac_sha256_Final`, given `&hctx` by `hmac_sha256`, knows that
`&hctx->ctx`, 64 bytes into the same object, is not null, and the byte count `sha256_Init` sets
there is public again after `sha256_Final` stored the digest through a pointer that may point
into `*hctx`.  Calls that give it nothing secret (from a function that is not checked, say)
take none of its results and impose nothing; a call that gives it secrets and shows nothing of
an argument (a pointer that may be null), or a call the binary makes that is not the source's,
leaves nothing to assume.  After a call, those words hold what the helper wrote, public outside its extent,
whatever they held before: the bytes of a local object the source left uninitialised
(`hmac_sha256`'s context, given to `hmac_sha256_Init`, whose `sha256_Init` sets the byte count
that `sha256_Update` then branches on), or words of memory that held a secret.  Bytes it does
not write on every path keep what they held, and are secret where that may be a secret or
the stack's old contents.  When a check made before those words were known took bytes as
secret that they make public, the checks of the helpers given secrets are made once more from
the start with them known.  Bytes copied from memory that may hold secrets (secret memory, or memory this function
or a call it gave secrets to stored secrets in, its local objects included) count as secret.
Any other call given secrets (a callee that stores one in a public object or through a pointer
it loaded, a function whose code is not here, `memcpy` copying secret bytes with no bound on
the length) makes all of memory secret from then on.  Which callees store secrets, and where, is
what their own checks say; a caller verified on the assumption that a callee does not is
verified again if it does.

**What a helper returns.**  The value a call given secrets returns is secret, unless the
callee's own check finds it independent of the secrets it is given: on every path that
returns, two runs with the same public inputs return the same value (a status code, a
comparison of public bytes such as the algorithm tag `nonce_function_bip340` compares with
`secp256k1_memcmp_var`, given `PUBLIC` on what it compares).  The caller may then use that
value as public; its claim rests on the callee's, as for any call given secrets (a callee
that is only bounded makes the caller bounded), and the JSON names such callees
(`"public_return_of"`).  The registers the call clobbers and what it leaves in memory are
as before.  Each callee is first taken to return a public value; one whose check finds
otherwise makes every caller that relied on it be checked again, so a helper whose return
value depends on a secret, directly or through a helper of its own, still makes the
caller's use of it a violation.  The values a callee declassifies are not taken as released
for this (they are released in the callee's runs, not the caller's), a structure returned
counts as secret, and so does a value none of the callers uses.

Not checked: functions whose code is not in the image (external functions, the C library, the
compiler's run-time routines such as `__aeabi_lmul`), routines written in assembly, functions
the linker may replace (weak), and a name several functions share (several definitions, or
a definition and the external function of that name, which the sources only declare; and a
call that does not reach the code of the definition is a call of a function without code
here).  Secrets given to
them, as arguments or in memory they may read, are violations unless the function is marked
constant time for them or is one of the memory routines above.

`--no-ct-callees` turns the checking of callees off: a call that gives secrets to a function
that is not marked is a violation (as is a call made while memory may hold secrets, unless the
callee is `memcpy` or the like), and every call given secrets makes all of memory secret.

**Loops.**  Loops explored to a bound give a bounded claim.  A loop proved by induction
(see [Loops and recursion](how-it-works.md#loops-and-recursion)) is constant time for every iteration only if the induction
says so.  The induction state is extended with a fact per location of the loop state, "the same
in both copies": in the step, which starts from any state the loop relation allows, the
locations without it are renamed in the second copy like secrets (as are the condition flags,
and world memory when the loop changes it and stores a secret value there).  What was secret
before the loop stays secret in the step: what a call given secrets returned, memory such a
call may have left secrets in, and the places the function stored secrets to before a call,
joined over every arrival at the loop head (a step whose arrival takes more as secret makes
the steps run again from the larger join).  The facts are
weakened to a fixed point: each must hold on the first arrival at the loop head and be
preserved by every iteration, or it is dropped and everything is checked again.  The same
applies to the segments of a function cut at the points where its paths join.  The
obligations of the last round's step then hold in every iteration.  If one fails there, the
loop's state may not be reachable, so it is not reported as a violation: the function is
`BOUNDED` ("equivalence proved by induction; constant time only for the loop iterations
explored", with the obligation).

## Memory declared public

Some public data is out of the analysis's reach: a member of a structure that a pointer marked
secret points to (the length of a hash, the state of which is secret), an object read after a
call that may have left secrets anywhere in memory (a clock, a handle), or the memory a pointer
parameter points to when a helper is checked with all of memory secret (a curve's constants, a
public key under validation).  Taken as secret, a branch on it is reported.  `PUBLIC` (from
`cverif.h`) states that such memory never holds a value that depends on the secrets:

```c
typedef struct {
    uint32_t state[8];
    PUBLIC uint64_t bitcount;            /* a member */
    uint8_t buffer[64];
} SHA256_CTX;

PUBLIC uint32_t SystemCoreClock;         /* an object */

int point_add(const ecdsa_curve *PUBLIC curve, const curve_point *x, curve_point *y);
                                         /* the memory a pointer parameter points to */
typedef struct {
    const ecdsa_curve *PUBLIC params;    /* the memory a pointer member points to */
    const char *bip32_name;
} curve_info;

const curve_info *PUBLIC current;        /* the memory a pointer object points to */
```

`PUBLIC` after the `*` of a member or an object is about the memory it points to; before the
type, about the member or object itself (both may be given: `PUBLIC const T *PUBLIC p`).  On
a parameter it is about the memory it points to wherever it is written, as before.

For code that cannot be edited, `--public NAME` says the same: `--public SHA256_CTX.bitcount`
(a member, by structure tag or type name), `--public SystemCoreClock` (an object; `public`
after its name in a symbol table, see above), `--public point_add:*curve` (the memory a pointer
parameter points to, by name or position), `--public ecdsa_curve` (a structure or union as a
whole: the memory any pointer of that type points to), `--public '*curve_info.params'` (the
memory a pointer member points to), `--public '*current'` (the memory a pointer object, or
each pointer of an array of them, points to).

This is an assumption, and the claim is made for the programs of which it is true: a function
that relies on it says so, `[constant time, assuming public: SHA256_CTX.bitcount]`
(`"assuming_public"` in the JSON), and so do the functions whose claims rest on it.  Where
the code shows it false it is a violation: a value that depends on the secrets stored into
memory declared public, a call that gives secret memory for a parameter whose memory is
declared public, or a call to a helper that stores such values through a pointer parameter
given memory declared public.  What is recognised as declared public is told by the address
of an access: a fixed address within an object, or within a member declared public of an
object of a structure type; an address computed from a pointer parameter declared public (or
of a type declared public as a whole) and from no other pointer parameter; a fixed offset
from a pointer parameter to a structure, which is the member at that offset (or in that
element of an array of them); the same from a pointer loaded from memory instead of the
parameter, where the declarations tell what it points to: a pointer member at a fixed offset
from such a pointer (`inf->curve->a`, followed to a depth of 8) or a pointer object, the
memory it points to being public if the member or object is declared so, a structure of its
type otherwise (the rest of the address then holds no load and no pointer parameter); and the
parts declared public of a local object a call was given (a hash context on the stack), which
keep a public value after the call (a value that depends on the secrets there when the call
is made is a violation).  Members of a union and bit-fields are not (their bytes are shared),
nor is what a pointer held in a union points to, and nor is an access through a pointer
loaded from memory that the declarations say nothing of (a local variable, an element
indexed by a variable).  An object, member or parameter declared both secret and public is
an error.

## Timing model

What each core's documentation says, and what cverif takes from it.  Anything that no Arm
document gives as a fixed cycle count is treated as depending on its operands.

| Core | Variable time (operands must be public) | IT blocks under a secret condition may hold | Source, and what was checked |
|---|---|---|---|
| Cortex-M0, M0+, M1 (ARMv6-M) | nothing: no divide, long multiply or FPU (the `__aeabi_` helpers are refused instead); `MULS` takes 1 or 32 cycles according to how the core was built, not according to its operands | no IT blocks | M0 TRM (DDI 0432) table 3-1, as quoted in Arm's and NXP's material for `MULS`; the M0+ TRM (DDI 0484) was not read |
| Cortex-M3 (ARMv7-M) | `SDIV`/`UDIV` (finish early when dividend and divisor are close in size, 2–12 cycles); `UMULL`/`SMULL`/`UMLAL`/`SMLAL` (operands below 64K in magnitude finish early, 3–7 cycles) | data processing, `MUL` (1 cycle); not `MLA`/`MLS` (2) | M3 TRM DDI 0337B, table 17-1 (checked: `MUL` 1, `MLA`/`MLS` 2, the early-termination notes); the 2–12 range from the r2p1 summary table |
| Cortex-M4 (ARMv7E-M) | `SDIV`/`UDIV` (2–12 cycles "dependent on the values of the input operands"); nothing else: every multiply, `MLA`/`MLS`, long multiplies and the DSP multiplies take 1 cycle; every FPv4-SP instruction has a fixed count (`VDIV`/`VSQRT` 14), subnormal operands are processed in hardware | data processing and every multiply | M4 TRM 100166_0001_00 (r0p1): tables 3-1 and 3-2, table 7-1 and sections 7.2.2–7.2.4 (checked) |
| Cortex-M7 (ARMv7E-M) | `SDIV`/`UDIV`, long multiplies, every FPU instruction that computes (no published cycle table) | data processing only | M7 TRM gives no instruction timings |
| ARMv7E-M, core not recorded | the M7's | data processing only | — |
| Cortex-M23 (ARMv8-M Baseline) | `SDIV`/`UDIV`: 17 or 34 cycles as a build option, not documented as independent of the operands | no IT blocks | Arm's Cortex-M23 product page |
| Cortex-M33, M35P (ARMv8-M Mainline) | `SDIV`/`UDIV`, long multiplies, every FPU instruction that computes | data processing only | the M33 TRM gives no instruction timings |
| unknown | all of the above | data processing only | — |

"Data processing" is: arithmetic and logic with immediate or shifted-register operands, shifts
by a register, `MOVW`/`MOVT`, `ADR`, the extends, bit-field instructions, `CLZ`, `RBIT`, `REV*`,
`SSAT`/`USAT`, `NOP`, none of them writing the PC (all 1 cycle in the M3 and M4 tables).  The
rule for IT blocks also rests on an instruction that fails its condition taking one cycle: the
M3 and M4 tables say so of branches and conditional loads only; for the others it is an
assumption.  Floating-point instructions in such a block are refused.  Loads and stores
(including `VLDR`/`VSTR`/`VLDM`/`VSTM`/`VPUSH`/`VPOP`), branches and calls take a time that
depends on their addresses, register lists and targets, which are public by (1) and (2).  The
floating-point registers s0–s31 and the FPU flags are part of the self-composition like the
core registers: a secret in an FPU register is a secret, a `VCMP` of a secret copied to the
flags by `VMRS APSR_nzcv` makes the branch on it a violation, and in a loop proved by induction
each FPU register is a location with its own fact.  Moves, `VABS`, `VNEG` and `VSEL` only move
bits and are never variable.

## What the compilers do

`tests/corpus/ct.c` holds constant-time idioms, leaky functions and candidates for leaks
introduced by the compiler; `tests/ct.rs` builds it with GCC 16.2 and Apple clang 21 for the
Cortex-M0, M3 and M4 (soft float) and the M4 and M7 with hard float at `-O0 -O1 -O2 -O3 -Os`
(clang also `-Oz`) and expects every result.  The
compilers turn constant-time C into secret-dependent code in these builds:

| function (C idiom) | where | machine code |
|---|---|---|
| `ct_min`, `ct_max` (borrow computed with shifts, Hacker's Delight 2-12) | clang, M0, `-O1` and up | `bmi`: the comparison is recognised and the select made a branch |
| `ct_lookup` (scan of a whole table with an equality mask) | clang, M0, `-O1` and up | `cmp; beq` around a conditional load of the entry: a branch on the index |
| `ct_calls_ct` (calls `ct_select`, a masked select) | clang, M0, `-O1` and up | once inlined, the mask of a 0/1 value becomes `beq` |
| `cand_bool_acc` (`ok &= a[i] == b[i]` over 16 bytes) | clang, M0, `-O1 -Os -Oz` | an early exit at the first difference |
| `cand_mask_lt64` (mask from a 64-bit `a < b` selects between two arguments) | GCC M3/M4 `-O2 -O3 -Os`, M7 `-O1` and up; clang M3/M4/M7 `-O1` and up; every M0 build | GCC: `cmp; sbcs; bcs` choosing the stack argument to load, or with hard float `it`-conditional `ldrd`; clang: the address of the argument to load chosen by `it cc; movcc`, then loaded |
| `cand_abs` (`(x ^ m) - m`, `m = x >> 31`) | clang, M3/M4/M7, `-Os -Oz` | `it pl; bxpl lr` (a conditional return) or `bpl` |
| `cand_mask_lt`, `cand_select_nz`, `cand_min_lt`, `cand_max_s`, `cand_eq_mask`, `cand_lookup_eq` (masks from `<`, `!= 0`, `==`) | M0: GCC `-O1` and up (`cand_max_s` also at `-O0`; never `cand_eq_mask`; `cand_lookup_eq` not at `-O3`), clang at every level | a branch on the comparison (ARMv6-M has no IT blocks) |
| `cand_ternary` (`c ? a : b`) | `-O0` everywhere; M0 at every level | a branch (not constant-time C to begin with) |

`tests/ct_paper.rs` does the same for the examples of Schneider et al., "Breaking Bad: How
Compilers Break Constant-Time Implementations" (ASIA CCS 2025): HACL\*'s `cmovznz`, Botan's
GHASH and 128-bit carry, BearSSL's scalar check, conditional copy and `MUX`, BoringSSL's
declassified point-addition test, and a division a secret makes useless.  clang (18 to 22) makes
the masked selects loads from an address chosen by the secret on the M3/M4/M7 (`it ne; movne;
ldr`), the skipped division `it eq; udiveq`, and the declassified conjunction three branches;
on the M0 both compilers branch on 64-bit carries.  The test also runs the paper's machine code,
transliterated to Thumb-2, against the C.  See `docs/review-breaking-bad.md`.

The hard-float builds leak where the soft-float builds of the same core do.  On the M3, M4 and
M7 every other idiom of the corpus (masks from comparisons and from `!= 0`,
equality masks, table scans, conditional swaps, a Montgomery-ladder step, rotations) is
constant time at every level with both compilers.
