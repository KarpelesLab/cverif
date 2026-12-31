# Current limits

cverif is at an early stage. Known gaps are reported as `UNSUPPORTED`,
`INCONCLUSIVE` or `BOUNDED` rather than silently accepted, except where noted.
The limits of each mode and feature are gathered here; the pages that describe them
link back.

## Rust

See [Rust semantics and limits](rust.md#semantics-and-limits) for the supported
types, calling conventions, overflow assumptions and source constructs.

## General

- **Memory.** The program of every unit (its types, objects and functions, those of
  its headers included) is held for the whole run: some tens of megabytes for a unit
  that includes a vendor's device headers (33 MB with the SAMD51 headers and register
  accessors of ASF4, which declare 12 862 inline functions). The preprocessed tokens
  are held once for all the units and readings that have the same ones, so units
  built with other macros or other headers share less. The units are read on up to
  eight threads, each with one unit's tokens (a hundred megabytes or more for such
  headers) while it works. When planning checks under alternative compiler
  settings, callers share the text of the declarations they depend on.
  The pool starts only as many proofs together as it estimates will fit
  under both its 8 GiB scheduling target and the threshold where the process
  memory limit can stop a running proof. One proof can always start.
  During verification each thread (`-j`) holds what the
  function it verifies needs, up to the cap on terms (see
  [Speed and limits](usage.md#speed-and-limits), which also says what a run out of
  memory does).
- **The stack of a thread.** What the verification of a function recurses on (a value
  gone through operation by operation, calls followed inside calls, branches inside
  branches) goes as deep as the function makes it. The walks that were found to go
  deep look at the stack of their thread at each level, and a function that nearly uses
  it up is given up (`INCONCLUSIVE`, `stack limit`), the run going on to its report; a
  larger stack (`RUST_MIN_STACK`) may verify it. A walk that does not look still ends
  the process when it overflows the stack (an abort, with no report), and so may a
  single expression of a hundred thousand operators or more in a row, before any
  function is verified. The walks that look are listed in
  [usage.md](usage.md#speed-and-limits).
- **Memory mappings.** Linux gives a process a number of memory mappings
  (`vm.max_map_count`, 65530 by default on many systems) and refuses memory past
  it. A run holds far fewer than that with either C library (see
  [Speed and limits](usage.md#speed-and-limits)); a limit set much lower, or
  other code in the process, can still exhaust them. That is found out only
  when an allocation fails (the count is read then, not watched), and what
  follows is what follows any failed allocation: a function is given up, or the
  run ends; the message names the mappings and the limit to raise. Only an
  allocation of the program is looked at: at that limit a thread may also fail
  to start (the run goes on with the workers it could start and says so, or
  ends if it could start none: see
  [Speed and limits](usage.md#speed-and-limits)), or the Rust library to get
  memory of its own, which ends the run with the system's error (`memory
  allocation of ... bytes failed`), in both cases with no word of mappings.
  Other systems than Linux are not looked at.
- **The allocator of the build for the `musl` targets** is the program's own
  (`src/mem/heap.rs`), not the C library's. It takes memory in pieces of 32 MiB,
  so a limit on the address space or the data of the process (`ulimit -v`,
  `ulimit -d`) is reached up to one piece earlier than the memory in use says.
  Once such a limit lets it take no further piece, a block of some MiB (a
  table of a function that grows) may find no room although much of the
  pieces is free: the small blocks of the threads lie between each other, and
  what one function frees is seldom in one stretch (measured with four
  threads under `ulimit -v`: a block of 4 MiB found no room with 66 of
  128 MiB free). The function that asks for it is then given up as for any
  allocation that fails, also where it is the only one left; with one thread
  the same functions are verified in less memory. It
  rounds a block of up to 128 KiB up to one of 48 sizes (15 bytes or a
  quarter more than asked at most) and a larger one up to a multiple of 64 KiB,
  which the bytes counted as allocated do not show and the resident memory
  does; it keeps up to 64 MiB, and an eighth of what is in use, of freed memory
  before giving it back to the system (all of it when the watch of a memory
  limit asks, or an allocation fails); and it serves at most 2 TiB (an
  allocation past that fails as if memory had run out). A block larger than
  8 MiB is the C library's, and a mapping of its own. On a system whose pages
  are larger than 64 KiB freed memory goes back only with the piece it is in.
- **The limit on memory** defaults to 8 GiB or a lower detected Linux limit.
  It can be overridden with `--memory-limit`. This is a best-effort limit
  (see [Speed and limits](usage.md#speed-and-limits)).
  - What is counted is this process: the bytes it has allocated and, on Linux, its
    anonymous memory, resident and swapped out. A control group's limit also
    counts the other processes
    of the group, the page cache and the kernel's memory for them; none of that is
    seen, so a group shared with other work needs a `--memory-limit` below what the
    group leaves. cgroup v1 limits are not read. Outside Linux only allocated
    bytes are counted. Memory the allocator keeps for itself and thread stacks
    come on top.
  - With the GNU C library, memory that the functions of a thread freed can stay
    resident, and so in use, though no function holds it. The allocator is asked
    to give back what it holds free when memory is short, and gives back the free
    blocks inside each thread's arena, not the free end of one: tens of megabytes
    for each thread that has verified functions (measured after four functions
    ended: 65 MB resident with 1 MB allocated, 89 MB free at the ends of three
    arenas; a piece of an arena is 64 MiB at most).
    Under a limit of a few hundred megabytes with several threads the functions
    that start next are given up for it (`BOUNDED`, `out of memory`), which the
    warning and the progress log show as memory in use that is not allocated; a
    lower `-j` leaves less of it. The build for a `musl` target gives back all it
    holds free.
  - A limit on address space or data (`ulimit -v`, `ulimit -d`) is taken as a limit
    on the memory in use, which is less than the address space: each thread's stack
    (32 MB, 64 MB for the first) and the memory the allocator has freed but keeps
    mapped count against those limits and are not seen. The run backs off earlier
    than without, and an allocation can still fail; then what is said under
    [Speed and limits](usage.md#speed-and-limits) of a failed allocation holds.
  - The memory is looked at every 10 ms, and a function asked to give up does so
    where it next looks: at the next term it builds, at the next step of a path, at
    the next round of the solver's search or the next term it turns into a circuit.
    What is allocated in between is not held back: the
    margins (an eighth of the limit, at least 32 MB) are there for it, and measured
    runs stay under the limit (`tests/memory_budget.rs`, `tests/memory_overrun.rs`),
    but nothing bounds it. A single allocation larger than the margin is not held
    back either. Work of a
    function that does none of these for a while is not stopped while it lasts (a
    single propagation of the solver, one large term turned into a circuit, a wait
    for a proof another thread is making): the function is asked, the others are asked
    after it, a tenth of a second apart, and what it holds stays held until it
    looks. A function that holds less than an eighth of the margin (less with more
    than eight in progress, so that all of those together hold less than the
    margin) is never asked.
  - One function is asked at a time, a tenth of a second apart: where many
    functions grow fast together, the memory in use passes the second mark by what
    they allocate until enough of them have been asked. The run says so when it
    passes the limit itself (see [Speed and limits](usage.md#speed-and-limits)).
  - The reading of the sources cannot be given up. Under the limit fewer source
    files are read at once, down to one, by an estimate (the most a file took so
    far); if reading one file with what the others left in memory does not fit, or
    a file takes much more than those before it, the run goes over the limit, and
    ends as without one (an allocation fails, or the system ends the process). What
    is assembled from the files after they are read is one piece of work and is not
    held back. Measured on 40 units with one device header (`tests/unit_memory.rs`):
    310 MB resident without a limit; under a limit of 200 MB, 125 MB allocated at
    most and 200 MB resident, the difference being memory the allocator keeps.
    Library contract checks, clone trials and discovery are not given up either.
  - A function in its second turn is verified from the start, with the time a
    function has (`--time-limit`, and its share under `--timeout`) once more: it can
    take up to twice that, plus the time it waited for its turn. The wait before a
    function is let start while memory is short is not taken from its time limit
    either. The deadline of `--timeout` itself stands: these waits end there, a
    function that reaches it while waiting for its second turn stays given up, and
    one that reaches it before it was ever let start was not started (`time limit;
    not started: run deadline reached while the function waited for memory`).
  - Which functions are given up depends on what ran at the same time, so on `-j`
    and on the machine: two runs under a limit they reach need not give the same
    functions up. Every result the run did not decide is the one a run without the
    limit gives, the clock aside, and a result it decided says so: `out of memory`
    for a function given up; `the time limit was reached during the analysis` after
    a result that stands from before something was given up (a further attempt at
    the function, or its verification with the sections of a relocatable object
    placed the other way); and a result that rests on a function given up names it
    with its verdict (`modulo f: BOUNDED`). A function marked constant time that
    was given up is `inconclusive` for its timing, and a callee is not checked for
    the secrets that a caller given up would have passed it. The thread that had the
    function goes on with what it had before it: no reading of the build, and
    nothing the attempts had noted, is left for the next function
    (`tests/give_up.rs` gives functions up at many points of a run and compares).
- **Loops.** What is proved by induction, and which loop shapes are explored to a
  bound instead, is in [Loops and recursion](how-it-works.md#loops-and-recursion).
  The loops of inlined calls that are looked at grow with the loops of the binary
  (three calls per loop, at least 24), the cut points with the loops of the
  source (two per loop, at least 96), the rounds of an attempt likewise (one per
  three loops, at least 60), and the branch decisions of a path explored round a
  loop with the branches of the source (one each, 32 more, at least 160).
  A function left `BOUNDED` where one of these limits was reached says
  `induction loop-limit` with the limit and its value. Hundreds of loops in a row
  are proved, in time that grows faster than their number (400 polling loops:
  about 7 s). A loop whose every round runs through more than about a hundred
  tests of a function the binary has inline is not.
- **Pointer arithmetic.** The source is assumed not to step outside an object:
  a pointer plus an unsigned count does not wrap around the address space, a
  count that is a variable (`str + len`) is at most `PTRDIFF_MAX` bytes, since
  GCC and clang create no larger object and compile the sum as a signed
  offset, and a step back by a constant (`--s`) does not pass address zero.
  clang tests the sign of `len` before `for (s = str + len; --s >= str;)`,
  which is the source's loop only under these three. A pointer formed with a
  count of a signed type (an `int`, or a bit-field or `unsigned short`
  promoted to one), as in `&table[used]`, lies above the pointer for a count
  that is not negative and below it for one that is, within `PTRDIFF_MAX`
  bytes: clang drops the test `e < top` at the entry of
  `for (e = table, top = &table[used]; e < top; e++)` for `used != 0`.
  `p + (int)u` with `u` above `INT_MAX` is a step back, as GCC and clang
  convert it.
  Two pointers subtracted (`p - q`) point into one object (C11 6.5.6p9), so
  they are taken to be less than `PTRDIFF_MAX` bytes apart, the higher
  address being the one the sign of the 32-bit difference says: the standard's
  own condition for two pointers to bytes (a difference `ptrdiff_t` does not
  hold is undefined), and for larger elements what follows from no object
  being larger. clang returns `i - j` for `(a + i) - (a + j)`, which is the
  difference of the two addresses divided by the element size only then.
  Nothing of it is taken of two pointers converted to integers and
  subtracted.
  A pointer formed by pointer arithmetic and compared with null is null
  exactly when the pointer it was formed from is (arithmetic on a null pointer
  is defined only for a step of 0, and a pointer into an object or one past it
  is not null), and one formed by a step forward of a constant (`buf + 36`,
  `&p->m`) lies above it: GCC deletes `if ((T *)(buf + 36) == NULL)` and
  clang tests `p + n == NULL` as `p == NULL`. This is assumed only where such
  a pointer is compared, with null or with the pointer it was formed from; an
  integer sum (`(uintptr_t)p + 36`) is not pointer arithmetic and is not
  covered.
  An access a constant number of bytes from a pointer (`t[116]`, `p->m`)
  lies in one object with the pointer, so it does not reach an object of 12
  bytes the program defines unless the pointer points into that object (C11
  6.5.6p8; see [A pointer and what a constant offset reaches from
  it](how-it-works.md#a-pointer-and-what-a-constant-offset-reaches-from-it)).
  That is taken only against an object whose extent the source says. GCC and
  clang also fold `t[116]` across a store to an object the unit only declares
  (`extern struct cmd g;`), to a weak definition and to an object placed in a
  named section, taking the declared type for the object's size; cverif does
  not (such a name may be a place the linker script gives, another
  definition, or the first of several objects walked as one), and a function
  that needs it is a `MISMATCH` that says which read differs. The rule
  covers ordinary bit-fields and direct structure assignments. It gives
  nothing for a variable step or arithmetic on an integer address.
  With `u = t + 115; u[1]` the access is measured from `u`. GCC can fold
  the read using the sum of the two steps, which can leave a `MISMATCH` here.
- **Addresses the image does not give.** The address of an object or function
  that has no place in the image (a string literal or a constant the compiler
  folded away, an object defined elsewhere) is known not to be null, and so is
  the address of each of its bytes and the one past its end (`"abc" + 4`); see
  [String literals](how-it-works.md#string-literals). Nothing else is known of
  it: a pointer moved further out of such a string literal or before it
  (`"abc" + 100`, `"abc" - 1`), or by an amount that may take it out
  (`"abc" + n`), keeps its test for null, which a compiler deletes, and the
  function is then a `MISMATCH`; and a difference in a function that names
  an object or function the image does
  not hold is reported `UNSUPPORTED` (`uses g, which could not be located in
  the binary`). Two such addresses compared with each other (`==`, `!=`) are
  unequal where C makes them so: bytes of two different objects, of which no
  two can share their storage. Where C leaves the answer to the layout (equal
  string literals, a literal that may be the tail of another, the address one
  past an object and that of another) and the image does not show it, a result
  that depends on the answer is `UNSUPPORTED` (`depends on whether the string
  literals "ab" and "ab" share their storage ...`), also where a compiler
  computed `"ab" == "ab"` as 1; and in an object file, where the link decides
  it (sections one after the other, strings it may merge). What is not
  covered: a literal whose address the code of its function does not form is
  taken to be at a copy of its bytes the image holds, so a comparison a
  compiler computed for two literals it kept apart, in an image where the
  linker merged the copies other functions use, is a `MISMATCH`; the end of
  one string of a section the link may merge and the start of the next are
  one address as the object is placed, and are compared as equal though the
  link may part them; the machine code of an object file that itself compares
  two addresses the link may make equal, where its source makes no such
  comparison, is run as the object is placed and nothing notices (verify the
  linked image); and nothing is said of two functions, of a compound
  literal, of a relational comparison (`<`) of two objects, or in a Rust
  body. The address of a weak symbol may be null and keeps its test.
  An object file does not say whether the link defines the weak symbols it
  refers to, so it is verified once for each way the link may leave them: two
  for each symbol (see
  [Relocatable objects](how-it-works.md#relocatable-objects-undefined-weak-symbols)).
  That is the whole object again for each way: sixteen times with four
  symbols. Only with a proof cache (`--cache`) is a function that has nothing
  to do with the symbols verified once for all of them, and only where the
  symbols are functions: an object the link leaves undefined has no place,
  which moves what follows it and makes every function another one to the
  cache.
  One that refers to more than four such symbols is not proved, any function
  of it (`INCONCLUSIVE`, `relocatable object: it refers to 5 undefined weak
  symbols ...`; a symbol counts where a relocation applies its address or
  branches to it, or where the source has a function or object of it, not
  where only an `R_ARM_NONE` or a section that is not loaded names it), nor
  is one with a relocation against such a symbol that is
  neither absolute nor a branch (one relative to the place or to the static
  base): verify the linked image instead. There, in a linked image that
  leaves such a symbol undefined, a function that tests its address is
  `UNSUPPORTED` (the symbol could not be located).
  A function an object file defines under a weak symbol may be replaced by the
  link, and a call by that symbol is compared as a call, never followed (see
  [Relocatable objects: weak definitions](how-it-works.md#relocatable-objects-weak-definitions)):
  code that needs what the definition does (the compiler inlined nothing of
  it, but the binary may return the call's value where the source returns the
  argument the function returns) is not proved before the link. Which call
  is one by a weak symbol is read from the relocation of the branch: a call
  through a pointer formed from a weak symbol (`-mlong-calls`, a table of
  functions) goes to the definition's address as the object is laid out, so a
  call of a weak alias made so is a `MISMATCH` (`binary returns without
  calling copy`), and a binary that calls the weak symbol so where the source
  calls the function by its own name is compared as if it called that; a call
  by an alias that is not weak of a weak definition is compared as a call of
  the weak one, a false `MISMATCH` where the compiler inlined it; and a hosted
  program's ordinary call of a library function the compiler expanded itself
  is `PROVED` with a weak alias of that name in the object, whatever the
  function behind it does (it is the library's function the source calls).
  The comparison of two binaries (`--compare`) does not look at this: it
  follows or compares a call by a weak symbol like any other.
- **Loops made library calls.** Only the `strlen` and `memset` loop shapes of
  [Loops the compiler makes library calls of](how-it-works.md#loops-the-compiler-makes-library-calls-of)
  are matched with a call the binary makes; a copy loop made `memcpy` or `memmove`, a loop
  stepping its pointer down, or one whose test reads memory the loop stores to, still
  differs from the call. Where the binary keeps one such loop and makes a call of another
  in the same function, the function is not proved.
- **A build that does not say whether it is hosted** (no options recorded in the image,
  none given: see
  [how-it-works.md](how-it-works.md#a-build-that-does-not-say-whether-it-is-hosted)) has
  the functions whose result depends on it verified as a hosted program's and as a
  freestanding one's. Code a hosted compiler made from what the library's functions do is
  proved only as a hosted program's, so it is INCONCLUSIVE (`not_sure`) until `-fhosted`
  or `--options` is given: on the reduced programs of `tests/corpus/hww` built without
  `-g`, about one function in eight. Two things are still read by the program as a whole
  where some units say how they were built and others do not: a unit that says nothing
  is read with the rest (except for `memcmp`, `strcmp`, `strcpy`, `strchr` and the output
  functions, which go by the unit); and what a function of the library with no code in
  the input does with a pointer it is given (`borrowed_params`) is read from its name
  whatever the program is.
- **Explicit built-ins** (`__builtin_memcpy` and the like, see
  [how-it-works.md](how-it-works.md#explicit-built-ins-__builtin_memcpy-and-the-like))
  are the library's functions, never the program's functions of those names. Where the
  binary calls the program's own definition for one, the result is a proof only with a
  definition proved to be the library's function: its source against a reference routine
  (`memcpy`, `memmove`, `memset`, `strlen`, `memcmp`, `strcmp`, `strcpy`, `strchr`: plain
  byte loops, so a definition that copies a string from its end is not proved by one,
  one that works a word at a time may not be, and one that tests its arguments for a
  null pointer is only in a program known to be hosted, where a null pointer is no
  argument of the function), or its code against a contract (`memcpy`, `memmove`, `memset`, `strlen`, `memchr`,
  `strchr`, `strrchr`, `strncpy`). There is neither for the others (`strncmp`, `strcat`,
  ...), whose callers are then `INCONCLUSIVE` with a right definition as with a wrong
  one. A function reached under the built-in's name as an alias of another is tried
  against the library's function of that name in the same way. Under a weak symbol of
  an object file (a weak definition, or a weak alias of a function of another name) the
  call is compared as a call and the result rests on the definition for the links that
  keep it; code that relies on what the library's function returns is `INCONCLUSIVE`
  there, right or wrong the definition (see
  [Relocatable objects: weak definitions](how-it-works.md#relocatable-objects-weak-definitions)). In an
  object file that only refers to the routine, one call the binary makes for two calls of
  a pure built-in (`__builtin_strlen(s) + __builtin_strlen(s)`) is `INCONCLUSIVE` (`the
  binary may rely on what the C library promises of strlen, whose code is not in the
  input`): link the routine in.
- **String lengths the compiler computes.** The length of a string is known from
  the bytes stored before the call of `strlen` or `strnlen`
  ([how-it-works.md](how-it-works.md#pure-library-functions-called-again)), within
  the array where its size is known: as far as the bytes are constants (1024 of
  them at most), then for up to 32 bytes from the first that is not, and up to
  the first byte that may be null (the terminator stored after such a byte is
  not looked for).
  A length taken again after the function appended to the string is the first
  one plus what was appended, where every store since is at its end or above.
  `strcat(p, s)` to a string the function stored is compared with a call of
  `strcpy(p + k, s)` where the path shows the string's length `k`, and
  `strcat(p, "xy")` to a string of any length with a call of `strlen(p)` and the
  stores of the characters at the end it found
  ([how-it-works.md](how-it-works.md#pure-library-functions-called-again)).
  What GCC's string-length pass does beyond that is still a `MISMATCH` on
  correct code, each from GCC at `-O2` and `-O3`: `strcpy(p, s)` or
  `strcat(p, s)` whose length is taken afterwards (or that a literal is
  appended to), made a call of `stpcpy` and a subtraction (stores at the
  pointer it returned) where the program declares `stpcpy`; and `strcat(p, s)`
  with a string that is no literal at an end the binary computed,
  `strcat(p, "x"); strcat(p, s);` made `n = strlen(p)`, the store of `'x'` and
  `strcpy(p + n + 1, s)`. A
  binary that calls `strlen(p + k)` and adds `k` for the `k` bytes it stored
  (no compiler tried does) is a `MISMATCH` on the call's argument.
- **An ordinary call of a `memcmp`, `strcmp`, `strcpy` or `strchr` the program defines**
  (see [how-it-works.md](how-it-works.md#an-ordinary-call-of-the-programs-memcmp-strcmp-strcpy-or-strchr))
  is read as the library's function only where the options of the unit it is in are known
  and leave the built-in on (the unit's records, `--options`, `-fhosted`). Where nothing
  says (clang records no options, GCC none without `-g`) the function is verified both
  ways, and a hosted binary whose compiler computed `strcmp("a", "c")` is INCONCLUSIVE
  (`not_sure`) with a `strcmp` that returns another negative value than -1: tell cverif
  `-fhosted`. In a
  program known to be hosted, a caller of a definition that is not proved to be the
  library's function is `INCONCLUSIVE` wherever the call was read as the library's (the
  compiler computed it, or the binary's call was given the library's meaning); it is
  proved only where the source's call was followed into the definition and the binary does
  what that says. In a unit
  built `-ffreestanding` of a program with a hosted unit, a call of the program's `strcmp`
  on two string literals is `UNSUPPORTED` (the source computes it, the binary calls).
- A function proved with its calls compared as calls (the default) is right
  provided its callees behave as their source says; see
  [micropython.md](micropython.md#what-the-numbers-say). Termination is not proved, for loops or for recursion.
- When declarations of an external function disagree on its return type
  and no definition is supplied, calls to it are `UNSUPPORTED`. The
  diagnostic identifies both declarations. With a definition, cverif
  checks the result against the calling convention at each call site.
- A call made through a declaration that differs from the function's
  definition (two units' declarations drifted apart) has no defined
  execution in C. Each side was compiled for its own declaration, so the
  call is given the meaning the calling convention gives it, where it has
  one, and the result names that: `assuming the calling convention's
  meaning for a call to f, declared here with another type than it is
  defined with`. That is the case of a call that passes more arguments
  than the definition takes, and of a narrow result or argument that holds
  the same values in a register. Where the convention gives no meaning the
  caller is `UNSUPPORTED`, and the reason names the definition and the
  call: a call that passes fewer arguments than the definition takes (`f
  is defined with 1 parameter at f.c:1 but this call passes no argument`),
  a result the caller's type cannot hold. An argument of another type than
  the definition's parameter is checked so where the call is followed into
  the definition; where it is compared as a call, the argument is the one
  the caller's declaration describes.
- A `static` function fitted to its callers is only recognised when the
  arguments are constants in the source (also passed on unchanged by another
  such function, up to 16 values); a compiler that derives a range from
  computed arguments still gets a `MISMATCH`, or `INCONCLUSIVE` when the
  function could not be proved through its callers either.
- A function with external linkage is verified for every argument, also where
  a link-time optimised link (`-flto`) compiled it for what its callers pass,
  as GCC does for an external function that only the objects of the link refer
  to: it is then a `MISMATCH`, on an input no caller passes. Where it is proved
  for the argument values that the calls of it in the C sources pass, its line
  says so (`the difference lies outside the arguments of every call of it in
  the C sources read (proved for ...)`, see
  [how it works](how-it-works.md#external-functions-compiled-for-their-callers)),
  and it stays a `MISMATCH`: it is not `PROVED (for ...: all callers)`. That
  verdict would need all of the following established on the image, none of it
  assumed from a name or from the link being a link-time optimised one: the
  image is a final executable and the function is not its entry point; every
  branch to the function that the image holds lies in a function whose source
  was read, at a call that source makes of it; its address, with and without
  the Thumb bit, is in no word the image loads; no source or assembly text
  takes its address or names it otherwise; it is not variadic, a clone, one of
  several of its name, a routine with a library meaning or called from Rust;
  and every executable byte of the image belongs to a function whose source was
  read or to a routine proved against its specification, so that no code that
  was not read can reach the function by an address it computes (relative to
  the program counter or to a base register, a `movw`/`movt` pair, a table of
  offsets). The last of these rarely holds in a firmware, and cverif does not
  check them. The note itself is limited to what the calls say as written: an
  argument that is a parameter of a caller with external linkage is any value
  (GCC follows such a caller's own callers), and known bits of a computed
  argument (`addr & ~0xfff`) are not worked out, so a function specialised on
  those is a `MISMATCH` without the note. The note speaks of the sources that
  were read and of nothing else: a call from an object without source or from a
  source that was skipped is not looked at, and may pass anything. An assembly
  file given as a source withholds the note from the functions it names; what
  a routine of it passes is not worked out, and a name it builds with a macro
  is not seen.
- A function whose proof needs the compilers' aliasing rule beyond ISO C's
  effective types (allocated storage never reused for another type) is
  INCONCLUSIVE (`not_sure`), not proved: the semantics GCC and clang
  implement are stricter on the program than ISO C.  Except in code GCC
  built with strict aliasing, as its recorded options (or cverif's command
  line) say: there the rule is GCC's, and relied on.
- `may_alias` is followed per access: a typedef, the definition of a structure
  or union, and a declaration of an object, a member, a parameter or a type
  name each mark the type GCC or clang gives the attribute to. Where the two
  differ, what either takes to alias counts, except in units GCC is known to
  have built with strict aliasing (a typedef of a structure type, which GCC
  ignores, does not count there). cverif still takes a little more to alias
  than the compilers do (an object of a marked type accessed by its name, the
  elements of an array declared with the attribute, a member whose type is a
  marked structure typedef), and a correct binary that relies on the
  difference is a `MISMATCH`. On an enumeration, and written
  `[[gnu::may_alias]]` outside a typedef or a structure definition, the
  attribute turns the type-based rules off for the whole program, as
  cverif's own `-fno-strict-aliasing` does (a unit built with that option
  loses them for its own code only): see
  [how it works](how-it-works.md#strict-aliasing).
- An access through a member of a union may alias any other access, as clang
  reads it. In units GCC is known to have built with strict aliasing it may
  overlap what GCC's alias set of the union lets it: an object of the type of
  a member the union holds, also for a whole union assigned.
- A structure or union with a member that is an array of `char`,
  `signed char` or `unsigned char` (written so: `uint8_t b[8]` is not one) is
  read as the GCC that built the unit reads it. From GCC 14.3 its type tells
  its members apart from nothing; an earlier GCC reads it as any structure.
  The version comes from the unit's debug records or `--compiler`. A snapshot
  of the 14 branch between the two (`14.2.1`) is told by the date in its
  records, which `--compiler gcc-14.2.1` does not give: a function whose proof
  needs the earlier reading of such a structure is then `INCONCLUSIVE`.
  `typeof(char)` as the element type is not recognised as one.
- Which compiler built a unit is known from the unit's own debug record or
  from `--compiler`, which names the compiler of every unit without a record.
  A unit with neither is read as built by the one compiler the image names
  (`.comment`, the other units' records), an assumption its results name
  where its source depends on the compiler (see
  [usage.md](usage.md#the-standard-and-the-predefined-macros-of-each-unit)).
  The assumption can be wrong: an object clang built with `-Qn` and without
  `-g`, linked among GCC's, is read as GCC's, and a function of it that
  depends on `__clang__` is a `MISMATCH` (the line names the assumption);
  `--compiler clang-X.Y.Z` reads it right but then also reads GCC's units
  without records as clang's. Such an image is verified in two runs, or built
  with `-g`. Where the image names two compilers (or two versions of one) and
  a unit has no record, nothing is assumed: an `#if` on the compiler is
  not_sure there, and with the toolchain's headers the unit is usually
  `UNSUPPORTED` until `--compiler` is given. The name of the compiler in a
  compilation database is not read.
- GCC is known to have built a unit from its debug records or from
  `--compiler gcc-X.Y.Z`, not from `--options`. Without either, a GCC binary
  that keeps a value across a vector or union access of another type is a
  `MISMATCH`: see [how it works](how-it-works.md#strict-aliasing).
- A member access through a pointer is told apart from another access where
  GCC and clang both tell the two apart, and in units GCC is known to have
  built with strict aliasing where GCC does: see
  [how it works](how-it-works.md#what-a-member-access-says). What follows from
  it:
  - a GCC build whose compiler is not known (no `-g`, no `--compiler`) that
    keeps a value where clang would read it again is a `MISMATCH`: an object
    smaller than the structure, an element of an array or a bit-field beside
    another member of the same structure type, a whole structure assigned;
  - a clang build that keeps a member of a structure holding an array of `char`
    across a store to another member through a second pointer is a `MISMATCH`
    (GCC reads it again);
  - a build whose options are not known (clang without
    `-grecord-command-line`, no `--options`) that keeps `p->a` across a store
    to `q->b`, two pointers to one structure type, is INCONCLUSIVE (`not_sure`):
    that two structures of one type are one or apart is a rule of strict
    aliasing, which the build is not known to have had (with
    `-fno-strict-aliasing` such a binary is a `MISMATCH`);
  - all pointer types count as one type, so a correct binary that keeps a
    `long *` object across a store to an `int *` member is a `MISMATCH`;
  - a local structure whose address was given away is not known member by
    member: a clang build that keeps one of its members across a store through
    a pointer to an unrelated structure with a member of the type of one of
    the local's array elements is a `MISMATCH`;
  - a member of a declared structure against a member of a structure it holds
    (`g.k` and `s->a` where `g` holds a structure of the type of `*s`
    elsewhere) is told apart by the compilers' reading only: outside units GCC
    built with strict aliasing the verdict is INCONCLUSIVE (`not_sure`).
- A subscript is taken to stay within its array where another member follows
  the array, in every mode. clang does not assume it: a binary that keeps
  `p->n` across `p->a[i] = 0`, which GCC makes and clang does not, is proved
  for a clang build too. An array at the end of its structure may run on, but
  GCC still takes its elements to lie at or after its start, and so does
  cverif in units GCC built.
- In C code that stores to no memory, two structures of one type read through
  two pointers are taken to be one or apart, which no compiler assumes of two
  loads: a binary that differs from the source only where one lies partly over
  the other (it would have to compare the pointers) is proved.
- A condition between two accesses holds for every later access to the same
  bytes. Where GCC keeps `i->a` apart from a store to `o->k` (`*o` holds a
  structure of the type of `*i` elsewhere), a later store through `&i->a`
  is taken not to change `o->k` either, though GCC reads `o->k` again there.
- Decided, and kept as they are:
  - a `static` function the linker folded with an identical one is verified
    for every argument, not for what the callers of either name pass;
  - comparing the addresses of two functions (`f1 == f2`) is taken to give
    "different", as C says: a binary linked with `--icf=all`, where both
    names are one address, is a `MISMATCH` for the function that compares
    them.
- Variadic function definitions: variable arguments past the first eight
  stack words, and proofs by induction of loops in a variadic function, which
  are explored to a bound instead.
- Volatile bit-fields whose access width the AAPCS leaves open (see [how-it-works.md](how-it-works.md#volatile-bit-fields)), or
  whose container is wider than a word, are `UNSUPPORTED`; so is one in an
  anonymous structure inside a union with other members, which is not told apart
  from a field overlapping them.
- Computed `goto` (GNU labels as values) is `UNSUPPORTED`. The label addresses a
  static table holds are only checked to be in the code of their function (see
  [output.md](output.md#what-the-output-means)) and are listed as not verified.
- Inline assembly that cannot be given a meaning (see [assembly.md](assembly.md): sp/lr/pc
  outside naked functions, other than a write of LR by a statement that names `lr` among
  its clobbers; symbols, exclusive accesses, `asm goto`; a statement or a number GNU as
  does not accept, see [Numbers](assembly.md#numbers) and
  [Loads and stores of several registers](assembly.md#loads-and-stores-of-several-registers)).
  What system
  instructions do is not modelled, only that both sides perform the same ones, and
  interrupts are not modelled at all: an interrupt handler is verified as a function of
  its own.
- A supervisor call that is the first to be given the address of a local object, in a
  statement without a `memory` clobber, is `UNSUPPORTED` (see
  [assembly.md](assembly.md#system-instructions)). With the clobber it is verified.
- Assembly is compared, not understood, where it has no meaning of its own (a routine
  proved "instruction by instruction", the two block forms of [assembly.md](assembly.md)): such a routine does
  what its source does, and nothing is said about what that is. Macros and conditional
  assembly are not read.
- A GCC clone (`f.isra.0`, `f.constprop.0`) is verified on its own only when
  its interface is the source's with at most one parameter left out; other
  clones, and the pieces of a function (`.part`, `.cold`), are verified as
  part of their callers. A wrong clone has no verdict of its own (no
  interface fits) and is a `MISMATCH` in its callers.
- Of two operands that C does not sequence, the two orders of the whole operands
  are tried (see [how it works](how-it-works.md#orders-of-evaluation-the-language-leaves-open)),
  and the order GCC makes of a comma operator in an operand of a binary
  operator, not the other orders in which their evaluations interleave: a
  binary that reads `*q` of `f(n++) + *q` between the store and the call (C
  allows it; GCC and clang have not been seen to), is a `MISMATCH` on the
  inputs where the read and the store share bytes. The read of `a[i++]` is
  made before or after `i` is stored, but the read of a compound assignment
  (`a[i++] += v`), of a structure or of a bit-field after it only, and so is
  any read where finding its place called a function or stored otherwise than
  as such a side effect: a binary that reads first there is a `MISMATCH` on
  the same inputs. The items of an initializer
  list are evaluated in one order only. Of a compound assignment to a
  bit-field (`d->f += (*n)++`) the field is read before or after the other
  operand is evaluated, but where finding the field does something itself
  (`t[(*i)++].f += *q`) it is found first only. Two side effects that two such operands make
  on one scalar object are undefined, and assumed not to happen, only where no
  sequence point follows either of them in its operand: `((*p)++, x) + (*q)++`
  is undefined with `p == q` too, and is compared there.
- Of the store of an assignment and the stores its operands make as side
  effects (`code[n++] = v`), which C does not sequence either, two orders are
  tried where the two may share bytes: the side effects first, or the
  assignment's store first. A binary that makes the store between two of the
  side effects, or that stores a structure or a bit-field before a side effect
  of its operands, is a `MISMATCH` on the inputs where they share bytes (C
  allows it; GCC and clang have not been seen to). Of several such assignments
  on one path, the store is made first in all of them or in the first ones
  only, not in the last ones only.

  The store of a structure, of a bit-field or to a local object is made after
  the side effects only. Each of these limits can make right code a
  `MISMATCH` and cannot prove wrong code: every order that is run is one of
  the source's, the binary must do what one of them does, and nothing is
  assumed of such a store (no `p != q`), so no input is left out. Whether a
  compiler makes such a store first was looked for with GCC 16 (Cortex-M0
  and Cortex-M4) and clang 22 at `-O1`, `-O2`, `-O3` and `-Os`, with and
  without `-fno-strict-aliasing`, on several dozen assignments whose operands
  increment through a pointer that may point into what is stored: a structure
  (`*d = t[(*n)++]`, `d[(*n)++] = *t`, `*(*dd)++ = t[(*n)++]`,
  `*d = *(*tt)++`), a bit-field (`d->f = (*n)++`, `d->f = t[(*n)++].f`,
  `d[(*n)++].f = 5`, `d->f += (*n)++`), a local that a pointer was given the
  address of (`x = (**pp)++`, `x = t[(**pp)++]`). None does: the code of every
  one is the source's with the store made last. So no order was added for
  them.
- A local object used in its own initializer other than by its address or by
  assignments of each element's own value to that element (`int t[2] = { t[0] =
  f(), t[1] = g() };`) is `UNSUPPORTED`: the items are evaluated in an
  unspecified order (C11 6.7.9p23), and a read of the object, or a write of
  another element, could see or leave either order's result.
- Local arrays with more than one variable bound, and local pointers to
  variable-length array types (see [below](#variable-length-arrays-and-alloca)).
- Volatile objects wider than 32 bits other than 64-bit integers (a `double`,
  structures), and atomic accesses to 64-bit objects. A volatile 64-bit
  integer is supported as two word accesses (see
  [how it works](how-it-works.md#volatile-64-bit-integers)).
- A callee compared as a call that receives the address of a local is taken
  to keep that address unless its own source shows that it only reads and
  writes through it (a syntactic analysis that errs towards "kept"); a
  compiler that proves more than that about a callee may release the local
  earlier than the model allows, which shows as a false `MISMATCH`.
- A callee compared as a call is taken to store only where its own source
  shows it (see
  [how it works](how-it-works.md#callees-that-never-return-zero), #266):
  through pointer parameters, each given a pointer into a local of the caller.
  The analysis is syntactic and errs towards "may write anything". It gives
  nothing for a callee that stores to an object with static storage, through a
  pointer it loads from memory or makes of an integer, or by a library routine
  (`memcpy`, `memset`: one without source here, or the program's own that
  callers take for the library's); for a callee defined in another translation
  unit, or written in Rust or in assembly; and where the pointer passed is not
  into a local of the caller (a pointer the caller was given, the address of a
  static object), even where the caller's compiler can tell that the store
  misses the value it keeps. Nor does it say which bytes of the local are
  stored: the whole local is unknown after the call. A compiler that keeps a
  value across such a call shows as a false `MISMATCH` where following the
  callee does not settle it.
- The address of a local stored where a callee can read it places the local
  where the binary's value shows one place for it, also in a cell that a later
  store of the same path may have overwritten (see
  [how it works](how-it-works.md#how-it-works), #257). It is `UNSUPPORTED`
  ("the address of a local object escapes") where the value shows no one
  place: several would do (one byte of the address in a large frame), the
  place is not aligned for the local's type, or the two values differ and the
  source's holds part of the address on the inputs on which it does not hold
  all of it (a later store that may replace one byte of it, in a binary that
  makes that store first). So is a local whose contents at the call
  differ only on the inputs on which the later store did replace the address:
  the source lets a callee reach a local on every input once its address was
  stored, and nothing shows that the callee finds it there.
- Peripheral registers: every access the source makes to a volatile object
  must be reproduced in order, and the binary may make no other access to a
  constant address in a peripheral range (`--mmio`). An extra read through a
  *computed* address that the source never treats as volatile is not detected.
  An access is the source's when its address is proved equal to the source's on
  that path, not only when the two are the same expression: libopencm3 addresses
  USB registers as `MMIO32(x + usbd_dev->driver->base_address)`, and the binary
  uses a constant offset where the branch taken fixes the endpoint number, or
  keeps the pointer `driver` across a store of a `uint32_t` (which cannot change
  a pointer) where the source reads it again. Such an access is matched before
  its address is looked up in the peripheral ranges, so a register whose address
  the source loads from memory and compares with constants (the STM32 HAL's
  `IS_DMA_STREAM_INSTANCE(hdma->Instance)`) may be addressed by the binary with
  the constant on the path where the comparison holds. A result that needed the
  compilers' aliasing rules for it is not_sure (INCONCLUSIVE); a base
  address kept across a store that may change it is a difference.
- A local whose address was given away stays reachable, as far as the binary
  side is concerned, until the next external call even if its scope has ended.
- Calls to `malloc`, `calloc`, `aligned_alloc` and `realloc` are compared
  as ordinary calls first. For hosted C, cverif retries differences under
  the allocator contracts. It checks that accesses through the returned
  pointer fit and that successful allocations are separate from objects
  accessed through input pointers and named globals. It allows a null
  result and allows `realloc` to reuse its argument's storage. An unknown
  call may release memory and ends this tracking. The retry also recognizes
  a direct `calloc(n, 1)` or `calloc(1, n)` in place of `malloc(n)` and a
  zero fill of that whole block, with no intervening call, volatile access
  or access to external memory (on the path where the block is null, a fill
  of it is undefined and asks nothing, whatever stands between: see
  [how-it-works.md](how-it-works.md#a-null-pointer-passed-to-memcpy-memmove-or-memset)).
  A comparison that needs
  these contracts is INCONCLUSIVE because the allocator's implementation
  has no independent proof of freshness.
- **The alignment of what those four functions return** (see
  [how-it-works.md](how-it-works.md#a-new-block-of-malloc-calloc-realloc-or-aligned_alloc))
  is not verified of the allocator's code, so it proves nothing: a function
  that relies on the alignment of an allocator's result (a doubleword store
  into a new block that the source clears with `memset`) is INCONCLUSIVE until
  the image's allocator is proved to keep the promise, which cverif cannot do
  yet. The result says so (`the comparison relies on unverified C library
  allocation contracts for the alignment of the result of malloc (PROVED under
  those contracts)`). That reading is made only in a hosted program, for calls
  in units whose options leave the built-in on; elsewhere the same code is a
  MISMATCH. `-fno-builtin-NAME` for one of the four turns it off for all four
  in that unit. Only the alignment both C11 and C23 promise is read (for the
  types that fit in the size asked for): code relying on 8 bytes of alignment
  for a smaller block, as GCC's does, is a MISMATCH. A function that returns
  what an allocation function returned (a wrapper) and an allocator under
  another name (also one `malloc` is a macro for) promise nothing: an access
  the compiler aligned on their account must have its alignment from the
  source's own access (a store through a pointer to a structure, C11
  6.3.2.3p7), or is a MISMATCH.
- A hosted call to [`free`](how-it-works.md#a-private-static-across-free)
  may leave a private static unchanged when the program never takes its
  address. A result that relies on this unverified library contract is
  INCONCLUSIVE. The retry is disabled by `-ffreestanding`, `-fno-builtin`
  or `-fno-builtin-free`. Turning off `free` alone leaves the four
  allocation functions' alignment rules unchanged.
- **Output calls the compiler replaces** (`puts` for `printf("text\n")`, see
  [how-it-works.md](how-it-works.md#output-calls-the-compiler-replaces)) are
  taken for the forms listed there only, and so are the calls they delete
  because nothing is written (`printf("")`, `fputs("", f)`). The value of a
  deleted call is not known: clang's `return printf("")` compiled as `return 0`
  is reported as a difference. `vfprintf` and the other output functions
  (`fwrite(p, 1, 0, f)`, which clang deletes) are compared as written. A format
  in an array that is not
  `const`, or at an address that is not a constant, is not read. Whether the
  functions are the compiler's built-ins is never guessed: without the unit's
  options the result is INCONCLUSIVE (`not_sure`).
- The 64-bit division proof covers Rust's compiler_builtins (unsigned and
  signed) and libgcc's normalized unsigned long division on ARMv7-M
  (`__aeabi_uldivmod`). Libgcc's signed routine and its ARMv6-M forms
  remain unproved. A caller relying on an unproved routine is `INCONCLUSIVE`.
- Some compiler arithmetic is beyond the prover. 64-bit division and
  remainder by a constant are compared when they go through
  `__aeabi_uldivmod` / `__aeabi_ldivmod` (any divisor), and when expanded
  inline for an unsigned dividend and an odd divisor d with 2^b = 1 (mod d)
  for some b from 17 to 32 (3, 5, 7, 9, 11, 13, 15, 17, 25, ...: the sum of the
  b-bit chunks, then multiplication by the inverse), including clang's
  `(x >> k) / d` for even divisors. GCC's inline forms for an even divisor
  (`(x / d) >> k`, e.g. `x / 10`, `x / 100`, `x % 10` at `-O1` and above on
  Cortex-M3/M4) and for signed 64-bit operands are not, nor are 64-bit
  multiplications by a constant done as shifts and subtractions across the two
  words: these are reported `BOUNDED` or `INCONCLUSIVE`.
- Fully unrolled loops with a data-dependent branch in every iteration (an
  integer square root unrolled sixteen times has 2^16 paths), and loops
  unrolled several times per machine iteration with the branches turned into
  conditional moves, are explored to a bound.
- A loop unrolled with its remainder run first (gcc `-funroll-loops`; clang
  where the count is known before the loop) that comes after another loop
  which needs a cut point of its own, as the second of two fills one after the
  other does, stays `BOUNDED`. Which round of the source the binary's first
  arrival at the unrolled loop goes with depends on the count; it is found by
  value in the base case only: not on the way from the first loop's cut point
  to the second loop, nor where the first loop ends within its remainder. Such
  loops on branches of their own (an `if` or a `switch`) are proved, each by
  the variable of the source it walks: three fills chosen by a `switch`, one
  of which walks a pointer of its own, are proved as gcc builds them with
  `-O2 -funroll-loops` (with `-O3`, which splits each remainder into tests of
  its own, they stay `BOUNDED`). Loops whose remainder comes after them
  (clang's unrolling with a test after each copy) are proved in each of these
  shapes.
- Products whose operands the path pins to a value only through a pair of
  comparisons (a clamp at its exact boundary, where source and binary choose
  different but equal values) can exceed the work budget: proving two
  different multiplier circuits equal is hard for the SAT solver.
- Targets other than Thumb (Cortex-M0, M3, M4, M4F, M7, M33 and M35P are
  tested).
- The core is the one the build attributes (or `--cpu`/`--fpu`) name: code run
  on a larger core, or with a unit the attributes do not declare, may execute
  what cverif reports as a trap; a declared unit is assumed to be enabled.
  Images without attributes need `--cpu` for anything beyond ARMv6-M
  (`UNSUPPORTED` otherwise). ARMv8.1-M (Cortex-M55, M85) is not known: its
  images are treated as having no attributes, and `--cpu` does not accept it.
  A misaligned halfword or word `ldr`/`str` is taken to fault on ARMv6-M and
  ARMv8-M Baseline, and on ARMv7-M and ARMv8-M Mainline unless the build
  attributes declare unaligned accesses (`Tag_CPU_unaligned_access`, which GCC
  and clang record unless `-mno-unaligned-access`) or a raw binary uses
  `--unalign-trp-clear` with a Mainline `--cpu`. If CCR.UNALIGN_TRP is set
  at runtime, an unaligned access can trap despite this declaration
  (see [how-it-works.md](how-it-works.md#accesses-that-must-be-aligned)).
- GNU vectors: `vector_size(8)` and `vector_size(16)` with signed or unsigned
  integer lanes of 8, 16, 32 or 64 bits. Other sizes and lane types
  (floating point, `_Bool`) are refused where the type is declared. Brace initializers, compound literals, copies, casts between
  vectors of one size and subscripts are supported. A subscript `v[i]` reads
  or writes one lane, with a constant or a variable index; an index out of
  range is undefined, as GCC documents. Vector arithmetic, comparisons,
  `__builtin_shuffle` and casts between a vector and a scalar are
  `UNSUPPORTED`, each named in the reason.
- Vectors in calls follow base AAPCS32, as GCC and clang both do without VFP
  registers and with `-mfloat-abi=softfp`: a vector has 8-byte alignment, an
  8-byte one returns in r0–r1 and a 16-byte one in r0–r3 in lane order, and an
  argument travels like an integer of its size (from an even core register,
  split between r2–r3 and the stack, or on the stack). This holds for calls
  to functions of the program, to unknown code and through pointers. A
  structure containing a vector still returns through memory.
- Under `-mfloat-abi=hard` the two compilers differ on cores without Advanced
  SIMD (Cortex-M4, M7, M33 and the like). GCC follows the standard's rule for
  vectors: an 8-byte vector in a D register, a 16-byte one in two (d0–d1 for
  a result). clang uses the core registers, as under the base standard. cverif
  follows the compiler of the program's C units (GCC 16.2 and clang 22.1 were
  checked), where one family built them all. If a unit's compiler is not known
  (it has no debug record, and the image names no compiler, or both: code
  clang built, linked with GCC's libraries), or the units are of both
  families, a function that takes or
  returns a vector, and a call to unknown code that does, is `UNSUPPORTED`:
  "GCC and clang pass vectors differently under the hard-float convention and
  the compiler is not known". `--compiler` then says which built the units
  without a record; it is an assumption the results name. A caller of a function of the program is still
  compared along the callee's code. A structure of vectors (which the
  standard passes in those registers too) and a union holding a vector are
  `UNSUPPORTED` in calls under the hard-float convention.
- clang without Advanced SIMD passes each 8- or 16-bit lane of a vector as a
  word of its own, and returns more than four such lanes through memory. This
  is not modelled: with clang, or with no compiler named, a function that
  takes or returns a vector of 8- or 16-bit lanes, and a call to unknown code
  that does, is `UNSUPPORTED`. With GCC they are compared. Lanes of 32 and
  64 bits travel alike with both.
- An access to a vector or to one of its lanes may alias any other access, as
  clang reads it. In units GCC is known to have built with strict aliasing it
  may overlap only an object of the lane type, as GCC reads it. A copy of a
  whole vector is a byte copy there too, so a binary in which GCC kept a value
  of another type across such a copy can be reported as a `MISMATCH`. The
  other accesses of the program keep the type-based rules.
- Floating point: FPSCR is assumed to hold its reset value (round to nearest,
  no flush-to-zero; see [floating-point.md](floating-point.md)) and is never checked; code that reads or writes
  it is `UNSUPPORTED`, as are half-precision conversions, unions with
  floating-point members passed by value under the hard-float convention, and
  calls to external functions returning a structure of floating-point members
  larger than four bytes under that convention. Floating-point exceptions (the cumulative
  flags, traps) and the `errno` of math functions are not modelled. Lazy
  stacking of the floating-point context and FPCCR are out of scope. A
  product fused with a sum (`a * b + c` as one `VFMA`) is proved where the
  build allows contraction (within an expression with `-ffp-contract=on`,
  across statements with GCC's `fast`) and is a mismatch elsewhere; with `fast`,
  a product that is a constant on the path, or that reaches the sum through a
  merged conditional or round a loop proved by induction, is not fused (see
  [floating-point.md](floating-point.md)).
- `<math.h>` functions other than `fabs`, `copysign`, `sqrt`, `fma`, `fmin`, `fmax`,
  `trunc`, `floor`, `ceil`, `round`, `rint` and `nearbyint` (and the
  classification macros `signbit`, `isinf`, `isnan`, `isfinite`) are ordinary
  external calls.
- An object with internal linkage that the compiler removed after working out
  its contents across functions (a static written only in dead code, or only
  with the value it already holds), or stored in a representation of its own
  (LLVM keeps a static that only ever holds its initial value or one other
  constant as a one-byte flag, and may split a structure into separate objects),
  cannot be
  located in the binary: functions whose results depend on it, or that store to
  it, are `UNSUPPORTED`. A caller that meets it only in a callee it followed
  (after the call compared as a call differed) is `INCONCLUSIVE`, naming it.
- Whole firmware: link-time optimisation removes most of what identifies a
  function (file symbols, names, boundaries), so less is proved for LTO builds
  than for the same sources linked without it. The statics of the `-flto` units
  are found where the image's debug information says which unit declares them
  (compile and link with `-g`); without it, statics of one name in several
  units (`name.lto_priv.N`) are placed only where their contents, the code of
  their unit's functions or an object that points to them single one out, and
  are otherwise not located: the functions that use them are `UNSUPPORTED`,
  and an object that holds their address is compared without that word
  (`DATA-UNVERIF`). Function-local statics of the same name in
  several files (GCC's `name.N`) cannot be told apart from an `nm` listing
  alone. Initialised data is compared object by object; code that reads
  constant data is proved against the image's bytes, so a changed table shows
  up as a `DATA` difference, not in each function reading it.
- The C front end is its own implementation and uses built-in versions of the
  common standard headers; unusual GNU extensions may not parse. When the
  binary names its compiler, `long` is a type distinct from `int` for the
  aliasing rules, as both GCC and clang treat it (and `int32_t` is the
  compiler's: `long` for GCC); when it names none, `int` and `long` are
  assumed to alias. The same holds for every unit as soon as the compiler of
  one is not identified (see
  [usage.md](usage.md#the-standard-and-the-predefined-macros-of-each-unit):
  `--compiler` names it); a `_Generic` or `__builtin_types_compatible_p` that
  asks whether a type is `int` or `long` is then not answered (`UNSUPPORTED`),
  and a difference found in a unit whose own compiler is identified is
  `INCONCLUSIVE` (not_sure) until the missing one is named: that unit's
  compiler may have relied on the two being two types.
- The types of the program keep no `const` and no `restrict`, and read plain
  `char` as the `unsigned char` (or `signed char`) it behaves as, `long
  double` as `double` and an enumerated type as its integer type: an access
  is the same either way. Which types are compatible is not: `const int *`
  is not `int *`, plain `char` is neither of the other two, two enumerated
  types are two types. So `_Generic` and `__builtin_types_compatible_p`
  compare what the declarations say, which is followed from a declaration, a
  typedef, a member, a parameter or a type name through the address and
  dereference operators, subscripts, member accesses, calls, casts,
  assignments, increments, the comma operator, arithmetic, and a conditional
  expression whose second and third operands are arithmetic or of one type.
  Where it was not followed (a conditional expression of a pointer and a
  null pointer constant or of pointers that differ in a qualifier, a
  statement expression, a parameter of an old-style definition or one
  declared as an array with a qualifier between the brackets, a member of an
  anonymous structure, the result of `__builtin_choose_expr`) and the answer
  depends on it, the
  expression is `UNSUPPORTED`; so is every question about which enumerated
  type a type is, and a `_Generic` association whose own type is qualified
  (`const int:`) where it would otherwise be the one selected: it is never
  selected by a compiler that converts the controlling expression to its
  value, and is by one from before that was settled. One association that
  may be compatible, with no other that can be and no `default`, is the one
  selected: the compiler accepted the source.
- A constant has the type the standard's list gives its suffix and form. Two
  types are the compiler's own: a decimal constant above `LLONG_MAX` without
  `u` is a `long long` to GCC and an `unsigned long long` to clang, and
  `char32_t` (`U'a'`, `U"..."`) is `unsigned long` to GCC and `unsigned int`
  to clang, as is the `uint32_t` of `__builtin_bswap32`. They need the
  compiler of the unit (`--compiler` where the image does not name it). A
  character constant with a prefix and more than one code unit (`L'ab'`) is
  not read, nor is an `L"..."` string under `-fshort-wchar` or the `u8'a'`
  of C23. A `u8"..."` string is an array of `char` before C23 and of
  `unsigned char` from C23 on: which of the two is not followed (a `_Generic`
  that tells them apart is `UNSUPPORTED`), and under `-fsigned-char` the
  literal is not read.
- The value of a bit-field narrower than `int` promotes to `int` whatever
  type it is declared with (C11 6.3.1.1p2), and so does the value of an
  assignment to it. What its own type is, the standard leaves open, and the
  compilers differ: to GCC it is an integer type of the bit-field's width
  (`unsigned char` for `unsigned f : 8`, `short` for `long long f : 16`, and
  for a width that no standard type has a type that no name stands for:
  `_Generic` selects `default`, `sizeof(s->f = 1)` is 1 for `unsigned f :
  3`), to clang the declared type; the value before an increment (`s->f++`)
  is an `int` to GCC and has the declared type to clang, and so has a
  statement expression that ends in a bit-field (`({ s->f; })`), which has
  the bit-field's type to GCC (a query of its type is `UNSUPPORTED`); and
  GCC computes
  with a bit-field of 33 to 63 bits in a type of that width (`s->h << 30`
  loses the bits above it), where clang computes in the declared type.
  cverif follows the unit's compiler for the first two and refuses them
  where it is not known; arithmetic on a bit-field of 33 to 63 bits, and
  `typeof` or `_Alignof` of an expression that keeps the type of a bit-field
  whose width no standard type has, are `UNSUPPORTED` in a unit GCC built
  (storing such a bit-field and reading it back are not arithmetic).
- A conditional expression whose second and third operands are pointers to
  two types (neither of them `void`) has no type in C. GCC before 14 (or with
  `-fpermissive`) and clang accept it with a warning and give it the type
  `void *`: `(c ? p : q) + 1` then steps by one byte. With a pointer to
  `void` the type is `void *` as well, unless that operand is a null pointer
  constant, which leaves the type of the other; what counts as one beyond
  `(void *)0` differs between compilers (`(void *)(void *)0` is none to
  GCC). cverif takes a type for the expression where the two point to one
  type, and where a pointer to `void` is written as an integer constant zero
  converted to `void *` (`NULL`). Elsewhere it takes none: the value converts
  to any pointer type as usual, and what depends on the type (pointer
  arithmetic, a dereference, `sizeof`, `_Generic`, a call through it) is
  `UNSUPPORTED`; convert the expression to the type meant. Where `long` is
  read as `int` (above), two pointers to `int`, or to a type made of it, may
  be pointers to two types and are read so, except in a call through the
  expression: no compiler calls through a `void *`, so the two were of one
  type to it.
- A GNU statement expression `({ ... })` may contain any statement. One with
  control flow inside is evaluated, statements first, before the rest of the
  expression it is in (after the operands with calls to its left, as GCC and
  clang order them); a binary that runs it at another point the C standard
  allows is reported as different, not proved. A `break` or `continue` out of
  one in the controlling expression of a loop or `switch` is `UNSUPPORTED`.
- GNU C nested functions (a function defined inside a block) are read when they
  are only called: each call runs the body in place, as a statement expression
  would, on the enclosing function's objects. A nested function whose address is
  taken (GCC builds a trampoline on the stack) or one that calls itself leaves
  the enclosing function `UNSUPPORTED`. Where the binary compiles a nested
  function as a function of its own (`name.N`, `name.N.isra.M`, ...), called with
  the enclosing frame in the static chain register r12, the call is followed: the
  callee's instructions run on the caller's path with the caller's state, so what
  it reads and writes through r12 is checked against the body the source runs in
  place. The name only chooses to follow the call; a callee that does something
  else is a difference like any other.
- C23 attributes (`[[...]]`): the standard ones are read (`noreturn` as
  `_Noreturn`; the others change nothing the program does), `gnu::name` as
  `__attribute__((name))`, a few `clang::` ones that only concern diagnostics or
  inlining; any other attribute makes the function `UNSUPPORTED`.
- GNU attributes (`__attribute__((...))`): those the model represents are read
  (`packed` on a structure or on one member, `aligned` on a structure or member,
  `aligned` on a typedef of a structure, union or array, which gives the type that
  alignment, lower or higher, as GCC documents and clang does: it places the
  objects and members of the type, an argument of it is passed by its natural
  alignment; `may_alias`, `noreturn`, `weak`, `alias` of a function, `naked`, `cleanup`
  on a variable of a block, see below, ...); those that
  change nothing a program does are dropped (diagnostics, inlining, placement,
  instrumentation, and assumptions such as `pure`, `const`, `nonnull`, `malloc`,
  which can only turn a binary that relies on them into a difference); `used`,
  `constructor`, `interrupt` and the like make the function's parameters
  unconstrained (code the source does not show may call it). Any other attribute
  — `mode`, other vector types, `scalar_storage_order`, `transparent_union`,
  `pcs`, `noinit`, `alias` of an object, an `optimize` option other than a level, a
  code-generation choice, the stack protector's or `no-strict-aliasing` / `strict-aliasing`, `aligned` on a typedef of a scalar or pointer type that
  changes its alignment (refused where the typedef is named), and every attribute
  cverif does not know — is refused: in a function body it makes the function
  `UNSUPPORTED`, elsewhere the unit is not read.
- `__attribute__((cleanup(f)))` (also `__cleanup__`, and `[[gnu::cleanup(f)]]` at the
  start of the declaration or right after the variable's name) on a variable of a block
  with automatic storage: `f` is called with the variable's address whenever control
  leaves the variable's scope, as GCC documents and as GCC and clang do — at the end of
  the block, at a `return` (after the value returned is computed), at a `break`, a
  `continue` or a `goto` that leaves the scope (one back to before the declaration
  included); several variables are cleaned in the reverse order of their declarations;
  a variable of the body of a loop at the end of each round, one of the first clause of
  a `for` statement once, when the loop ends; one of a statement expression when the
  expression ends, after its value is taken. The call is an ordinary call of `f`,
  compared like one written there (`f` need not be defined in the sources). Nothing
  is called where a call inside the scope does not return (`longjmp`, a `noreturn`
  function), as the compilers have it. What is not modelled is `UNSUPPORTED`, with the
  form named: a `goto` or a `case` label that enters the scope past the declaration
  (GCC then runs `f` on a variable nothing initialised, clang refuses the program); a
  declaration with the attribute right after a label; two `cleanup` attributes on one
  variable; the attribute on a variable-length array; a `return` of a structure or a
  union inside the scope (GCC copies the value before `f` runs, clang may return the
  variable itself, which `f` then changes); a statement expression with control flow in
  a `for` statement whose first clause declares such a variable; an argument that is
  not a function declared with one parameter, a pointer. Where GCC ignores the
  attribute with a warning (a `static` or `extern` variable, a typedef, a parameter, a
  member, `[[gnu::cleanup(f)]]` after the type or after an array declarator) it is
  refused rather than dropped.
- `#pragma pack` (and `_Pragma("pack(...)")`): the structures and unions defined
  under it are laid out as GCC and clang lay them out, in the forms the two read
  alike: `()`, `(N)`, `(push)`, `(push, N)`, `(push, id)`, `(push, id, N)`,
  `(pop)` and `(pop, id)`, N one of 0, 1, 2, 4, 8, 16 written in decimal. A member
  is aligned to at most N bytes, whatever its type or its own `aligned` asks for
  (a `packed` member stays at one byte, the structure's own `aligned` is not
  limited), and the structure to its most aligned member; bit-fields follow each
  other bit by bit under any limit, but a zero-width one, which the pragma leaves
  alone; the limit is the one where the members are declared, and a structure
  keeps its layout where it is a member later. The forms the two compilers read
  otherwise, or drop with a warning, are refused (the unit is not read), so that
  no layout is guessed: an operand that names a macro (clang expands it, GCC for
  ARM does not), tokens after the `)`, `(push, N, id)`, `(pop, N)`, `(pop, id)`
  with no `push` of that name, a value that is not one of those above or not
  written in decimal, and a pragma among the members of a structure that changes
  the limit (GCC takes the limit at the `}`, clang the one at the `{`). A pragma
  in a group that only an answer the compiler knows decides makes everything
  after it depend on that answer (`not_sure`).
- `-fpack-struct` and `-fpack-struct=N` (N one of 1, 2, 4, 8, 16) are read where the
  unit's options are known (its debug records, a compilation database, `--options`) and
  so is the compiler that built it (its debug records, or `--compiler`), because GCC and
  clang read the option differently (measured, GCC 16.2 and clang 22 for ARM). clang:
  as `#pragma pack(N)` from the first line on (`-fpack-struct` alone is N = 1), N being
  the limit again wherever a pragma would lift it (`()`, `(0)`, a `pop`). GCC with N: the
  same, but `#pragma pack(0)` and `(push, 0)` do lift the limit, and a zero-width
  bit-field, which `#pragma pack` leaves alone, is aligned to at most N bytes. GCC with
  `-fpack-struct` alone: every structure and union is laid out as if declared `packed`,
  and `#pragma pack` is dropped. Enumerations are not changed. Refused (the unit is not
  read): the option in a unit whose compiler is not known, more than one option of the
  family (`-fpack-struct=2 -fpack-struct`, `-fno-pack-struct` after one: the compilers
  combine them differently), and any other N. Where a unit's options are not known,
  its structures are laid out without the option, as the ABI says (the same as for
  `-fshort-wchar`, which the build attributes record, while nothing in the image records
  this one): a build with it then differs from its source as read, and the option is
  given with `--options` (and `--compiler`).
- **Registers a callee keeps** (gcc's `-fipa-ra`). For a straight-line
  leaf that never uses the stack pointer and returns with `bx lr`,
  cverif can check independently that a register is never written.
  This check needs no assumption about the incoming words. In general,
  a caller is proved to keep
  a value in r0-r3 or r12 across a call from the machine code of the callee
  alone, under one assumption about the code that ran before: what the callee
  is handed (its registers, the words of its caller's frame it reads, the
  words of world memory, constant addresses) is no address of the stack below
  its entry stack pointer that it stores through. This is checked of the code
  at hand (a word of unknown stack contents or a frame address handed over by
  a caller, or handed back by a callee, see
  [how-it-works.md](how-it-works.md#loops-and-recursion)), and assumed of the
  rest. Not noticed: a routine that left its own frame address, or a word of
  stack it never wrote, in a global and returned, before a later and unrelated
  call loads that word back and stores through it (the store may land in the
  slot the callee saved a register in; such a word is no pointer a C program
  may use, but the analysis reads machine code, also of assembly routines);
  an address under its own stack pointer that the function under verification
  computes and hands the callee; and a word that function stored under its
  stack pointer before an earlier call and hands over as that call left it.
  On the other side, a callee that keeps no register, or whose code the
  analysis cannot follow, makes every routine that calls it keep nothing: a
  caller written in assembly that saves registers around such a call is not
  found to keep them.
- Constant time: see [below](#limits-of-the-constant-time-claim).

## Limits of the comparison

Limits of the comparison: a pointer constant that is stored, partly overwritten and compared
without a compare instruction is compared by its number (`MAY-DIFFER`); the overlap rule
looks at loads and stores, not at what the language allows for their types;
one loop per function is proved by induction (nested and consecutive loops are explored
up to the usual bounds, `BOUNDED`); the address of a local stored in a global (rather than passed to the callee)
is not followed; an access `a[i - 1]` whose constant part falls outside its object is attributed
to the neighbour; an integer constant that happens to equal an address inside an image is
taken for a pointer; functions are paired by name only, so a renamed function is one
`REMOVED` and one `ADDED`; compiler-generated fragments (`.constprop`, `.isra`, `.part`,
`.cold`, outlined code) have no interface of their own and are followed into, never listed.

## Limits of discovery

Limits of discovery:

- Names are proved up to equivalence: two functions with identical behaviour
  (identical-code folding, or two different sources that compute the same) are
  interchangeable, and the report says which other functions a proof also
  holds for. A function whose proof needs more than the limits allow (here
  `main` and the start-up code) is found as code but stays unnamed unless its
  address is in the source's data.
- A function nothing reaches is only ever a guess until a proof names it. An
  unreachable function without source, or one that cannot be proved, is
  reported as `unknown` bytes that look like code — never as data, never as
  certain code.
- Code reached only through a computed jump that neither the table patterns
  nor the symbolic executor resolve is not found; the jump is reported as
  unresolved. A jump through a register to code that nothing else reaches,
  after the jumping function and with at least two possible targets, is taken
  to be inside that function: a tail call to one of several functions that
  are called from nowhere else looks the same, and is taken in the same way.
- The helper recognition is by test vectors and is not a proof; helpers stay
  unverified code in the coverage, as library code does with a link map.
- Code in writable memory (a RAM function) is verified as the image loads it,
  with the constants of its own literal pool, and the result says so: that
  nothing writes the function before it runs is assumed, not proved (see
  [how-it-works.md](how-it-works.md#code-in-writable-memory-ram-functions)).
  A function that writes its own code or pool is not modelled.
- RAM contents are not known for a raw image: an object in `.data` is located
  by the address the code uses, its initial values (stored somewhere in flash)
  are not compared unless the table names it (ranges of the file made writable
  by `--unknown` or by a modifiable object do not count as RAM). An object no
  part of any image holds is not compared when its initialiser is all zero
  (`.bss`: startup code clears it), whatever the image. In an image that
  describes RAM of its own (the sections of an ELF file, a link map), an object
  no part of it holds whose initialiser is not zero is a difference, and
  `--unknown` does not change that: a range makes bytes of the file writable,
  and the RAM it covers stays the RAM the image describes. With `-frwpi` the
  static base must still be given (`--static-base`).
- Function-local statics and file-local functions of the same name are written
  to the emitted table under their plain name; read back as an ordinary table
  they are told apart as for any `nm` listing.
- Thumb only; an image that mixes in other code or holds a compressed second
  stage shows it as `unknown`.

## Limits of the constant-time claim

* The marks of a function are read by its name.  Several functions of one name (static
  ones of different units, or a static one and the external function of that name) that do
  not carry the same marks are not checked: each marked one is `INCONCLUSIVE`, `constant
  time not checked`, and a call of the name is a call of a function that is not marked (see
  [constant-time.md](constant-time.md#marks-in-the-symbol-table)).  A
  function given secrets is checked for its callers only where its name is that of one
  definition and of no function the sources only declare.
* What is modelled is the core's instruction timing.  Caches and branch predictors (Cortex-M7,
  cores with a flash accelerator) are not, beyond refusing secret-dependent addresses and
  branches, which is what they need; neither are bus contention, wait states and DMA, which
  likewise depend on addresses only.  Power and electromagnetic side channels are out of scope:
  a value that is computed in constant time still leaks through what it is.
* Public pointers are taken not to point into secret memory, and secret objects not to overlap
  public ones; a pointer stored inside a secret object is itself secret, so code that follows it
  is reported.  An index into an image object that cverif cannot attribute to an object counts
  as a read of secret memory when there are secret objects.
* After a call that was given secrets and may leave them in memory (see
  [Functions given secrets](constant-time.md#functions-given-secrets)), all of memory is treated as secret:
  later loads through public pointers then count as secret values, and a helper called later
  is checked with all of memory secret, which may be a false alarm.
* A function whose code is not here is assumed to read secret objects only through its
  arguments (and, with `--no-ct-callees`, so is every callee that is not marked).
* A callee is taken to read its caller's frame only through the addresses it is given, as its
  source does: secrets the caller keeps in locals whose address does not escape (`-O0` spills
  every value) are not counted as memory the callee may read.  The library routines accepted
  with secret contents (`memcpy`, `memmove`, `memset`) are trusted by name not to depend on
  contents.
* A secret object in read-only memory is `UNSUPPORTED`: its contents are constants to the analysis.
* Calls to functions verified on their own are compared as calls (see [micropython.md](micropython.md#what-the-numbers-say)):
  a constant-time caller that gives secrets to such a function rests on that function's own
  constant-time claim, which the report names; secrets given to a function that is not
  constant time for them make the caller a violation.  A helper is checked once for all its
  callers together (see [Functions given secrets](constant-time.md#functions-given-secrets)).
* The claim covers the paths the equivalence proof explores; a `BOUNDED` function has a bounded
  claim, and a function that is not proved equivalent no claim.
  A copy or a fill proved against its contract gets a claim for every path from that proof,
  where it shows that the time depends on the block addresses and the length alone (see
  [constant-time.md](constant-time.md#results)).  For a routine proved only for aligned
  blocks the claim is for such blocks, and a caller whose call is not proved to pass them
  has no claim.
* String routines (`strlen`, `strnlen`, `memchr`, `strchr`, `strcmp`, `strncpy`, ...) and
  division routines take a time that depends on their data.  A caller that gives them a
  secret is a violation; one that gives them public data is constant time, and the routine
  is not checked for timing: that its time depends on nothing but its arguments and the
  memory it may read is taken from what the routine is, not proved from its code.  Marked
  itself, such a routine has the claim of its comparison with the reference text, which
  for a word-at-a-time loop is `[constant time on the explored paths only]`: the proof
  against its contract says nothing of its time.
* `memcmp` has no contract to be proved against.  A `memcmp` written to be constant time
  and marked so is checked by its comparison with the reference text only, on the paths
  that comparison explores.
* A function whose selects on secrets the equivalence proof cannot follow (a stack address
  chosen by a secret) gets its equivalence verdict from a second run without the selects, and no
  constant-time claim unless a violation was found.

## Variable-length arrays and `alloca`

Limits: an array or block is assumed to be at most 64 KiB (a program that
allocates more than its stack holds has no defined behaviour; the bound is
what keeps a frame inside the megabyte the model gives a function), and the
stack is assumed not to lie in the lowest or highest megabytes of the address
space. Only the outermost bound of a local array may be variable, and the
only type name that may have a variable bound is the operand of
`sizeof(T[n])` (the bound is evaluated, the result is `n * sizeof(T)`; this is
also how an assertion written `(void)sizeof(char[1 - 2 * !(cond)])` on a
condition the compiler folds is read). A function parameter can be a pointer
to a row of variable length, written `T a[m][n]`, `T a[][n]` or `T (*a)[n]`.
Local arrays of variable-length arrays, local pointers to variable-length
arrays, typedefs of variable-length array types and casts to them make the
function `UNSUPPORTED` with the construct named. A loop that creates such objects is explored to a bound
(eight per path) and reported `BOUNDED`. A proof by induction with such an
object live at a loop head needs the object to be of the function itself (not
of a function the source follows into), its size to be the same term at every
arrival or held in a variable of the source, and its block in the binary to
lie below the cells of the frame the relation has; a binary that stores into
the block ahead of the source (the separator of the next piece, stored before
the loop's test where the source stores it after) is not proved, since a byte
the source has not written yet is taken to be the same unknown on both sides
at the loop head.

## One name at several addresses

(See [how-it-works.md](how-it-works.md#one-name-at-several-addresses).) A wrong copy whose
own verification is refuted by the trial is not listed as such (its callers are); the copies
of a function are verified for every argument unless the function is fitted to its callers,
in which case the callers of all copies together are what it is fitted to.

## Start-up code

(See [how-it-works.md](how-it-works.md#start-up-code-a-loop-in-the-source-a-library-call-in-the-binary).)
Proving a start-up loop against a library call needs the linked addresses (in an object file
the bounds are relocations and the loop is proved by induction or not at all), sections of at
most 64 KB, and it compares what a later call or return can read: a store the rest of the
program never reads back, before a loop that never ends, is not a difference (the line says
so).
