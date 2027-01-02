# Usage

```
cverif [OPTIONS] <BINARY> <SOURCE>...
cverif --discover [OPTIONS] <IMAGE> [<SOURCE>...]
cverif --compare [OPTIONS] <OLD-BINARY> <NEW-BINARY> [<SOURCE>...]
```

The second and third forms are described in [discovery.md](discovery.md) and
[compare.md](compare.md); what the report says is in [output.md](output.md).

## Supported targets

The first
supported target is ARM Thumb (Cortex-M0/M0+/M3/M4/M7/M33/M35P), as produced by GCC
(`arm-none-eabi-gcc -mthumb`) or clang (`--target=arm*-none-eabi`), including
position-independent code built with `-fropi` and `-frwpi`, and floating-point code
for software floating point or for the floating-point units of the Cortex-M4F, M7 and M33
(`-mfpu=fpv4-sp-d16`, `fpv5-d16`, `fpv5-sp-d16`) with either calling convention
(`-mfloat-abi=hard` or `softfp`).

Rust support targets Thumb code compiled by rustc. See
[Checking Rust on ARM Thumb](rust.md) for the supported subset, including Cargo
messages, `--cfg`, `--rust-cfg`, `--crate-name`,
[`--edition`](rust.md#what-else-the-edition-changes), `--rust-overflow-checks`,
[`--rust-panic-abort`](rust.md#checking-panic-paths),
[`--rust-layout`](rust.md#borrowed-struct-layouts),
[`--rust-char-empty`](rust.md#function-names-and-calling-conventions),
[`--rust-enum-empty`](rust.md#function-names-and-calling-conventions) and
[`--rust-src`](rust.md#standard-library-sources).

## Inputs

`<BINARY>` is an ELF file with symbols — a relocatable object or a linked
executable — or a memory image without symbols: a raw binary (placed with
`--base <hex>`), Intel HEX or Motorola S-records (recognised by content;
`--load <file>@<hex>` adds further pieces). An image without symbols needs
`--symbols <file>`, which may be repeated and takes `nm` output (BSD, POSIX or
SysV format, sizes optional) and GNU ld link maps (`-Map`; `--map <file>` is the same
option). A map also works
alongside an ELF file, and gives binary coverage per object file, with
library code that has no source counted as unverified. An `nm` table may also
carry constant-time marks after its names, for an ELF file as well (see
[Marks in the symbol table](constant-time.md#marks-in-the-symbol-table)), and the
mark `caller-frame=N` (see [Functions that run in their caller's
frame](#functions-that-run-in-their-callers-frame---caller-frame)).

For a raw, HEX or S-record image, use the `callback` mark when you know
an external function's Thumb pointer but have no size for its code.
For example, a partial `--symbols` file can contain

```text
00010001 A visit callback
00010008 00000004 T increment
0001000c 00000004 R table
```

For `extern void visit(void);` and `void (*const table[])(void) = {visit};`,
the verifier checks the full four-byte pointer at `0x1000c` against
`0x10001`. The pointer may refer outside the image. The mark provides
no code extent, creates no call target and makes no assumption about
memory read during execution. It applies only to initializer checks for
functions declared with external linkage and without a source definition.
An ordinary `A` entry alone does not supply a callback pointer.

Use an uppercase `A`, omit the size and supply an odd 32-bit value
including the Thumb bit. The name cannot also appear as an ordinary
symbol or have conflicting callback addresses, even across multiple
symbol files. The mark cannot be combined with other marks or used with
an ELF image.

The mapping symbols of an `nm --special-syms` table (`$t`, `$d`, `$a`) are
read past: a symbol table marks no data among the code of a raw image, and
the result is the same with or without them. What is a table or a literal
pool there is what the proved paths read as one (see
[What the two coverage figures count](output.md#what-the-two-coverage-figures-count)).

What an ELF file loads is read from the sections that are allocated
(`SHF_ALLOC`), by their flags and not by their names: code and data are read
from a section the linker typed as relocations because of its name (GNU ld
makes an output section whose name starts with `.rel` an `SHT_REL` one, so
the `.relocate` of some vendors' linker scripts, which holds the RAM functions
and the initialised data) as from any other, and such a section is never read
as relocations; the relocations of an object, or of a link with
`--emit-relocs`, are the sections of that type that are not allocated.
A function in a section that is writable as well as executable is verified
as the image loads it, with the constants of its own literal pool, and its
result says so (see [Code in writable memory](how-it-works.md#code-in-writable-memory-ram-functions)).

In a linked image, `.data` is compared where its initial values are stored
(the load address), the vector table is compared as the array of function
addresses it is in the source, and symbols defined by the linker script are
constants. Static functions and objects with the same name in several source
files are told apart by the file the symbol belongs to (ELF `FILE` symbols, or
the object named in the map; build with `-ffunction-sections -fdata-sections`
for a map to name statics at all). These name files by their base names only, so
two sources with one base name (`board/usb.c`, `lib/usb.c`) are not told apart
by them: a static object is then placed by its size and by the addresses the
code of its own file's functions loads and stores, and stays unplaced
(`UNSUPPORTED`) when those do not single one out. No object of the binary is
taken for two static objects of the sources. A link-time optimised image
(`-flto`) names no file for the statics of its units: its local symbols follow a
`FILE` symbol without a name, and statics of one name in several units are
renamed `name.lto_priv.N`, numbered in no order of the units. There the file is
the unit that the image's debug information records as declaring what is at the
symbol's address (build and link with `-g`); a symbol with no record may be any
unit's, and is placed like a static of two sources with one base name, or, for
an object nothing else places, where an object that is placed points to it (a
`static const` descriptor that only the exported object of its unit refers
to). The numbers compilers add to names
(`name.0`, `name.1` for the members of a structure clang broke up, `name.N` for
statics in functions) decide nothing either: sizes, initial contents and the
addresses each function's code uses do. Where clang's parts of a structure stay
alike under all of these, they are placed in the order of their numbers as a mere
choice: proofs stand under any placement, and a difference found under it is
reported as `UNSUPPORTED`, not `MISMATCH`. A local symbol of a file that is none of
the sources given is never taken for a static of the sources: a static
function the compiler inlined everywhere in its own file is reported as having
no code, not compared with another file's static of the same name. Nor is a
local symbol of one source's file taken for another source's global of that
name: a global that `--gc-sections` discarded, next to a `static` copy a
header gives another file, is reported as having no code while the copy is
compared with the binary's function. With a bare `nm` listing, objects are told
apart by their initial contents and functions by proving which candidate is
which. An unresolved association can leave a function `UNSUPPORTED`.
If several local functions match the same code, the pairing used to
check their bodies does not establish the initial value of a function
pointer. A pointer that could name the right function is reported as
`DATA-UNVERIF`. A pointer outside the possible addresses, or conflicting
pointers to one function, is a difference. Other fields are still checked.
For a callback passed directly to an external function, an unresolved
address leaves the caller `UNSUPPORTED` in either source order. An address
outside the candidates, including one missing the Thumb bit, still gives
`MISMATCH`. An ELF or map that identifies each local function by file
allows the verifier to check the exact address.

A function defined `__attribute__((weak))` in one source (a library's default
callback, or a definition after a weak declaration) and without it in another
is the strong definition, as the linker makes it, whatever the order of the
sources; of two weak definitions the first is kept, and two strong ones are an
error.
(Assembly files follow the same rule for `.weak` and `.global`, see
[assembly.md](assembly.md#assembly-sources).)
String literals are compared by content: a pointer to a literal is correct if
it points to read-only bytes equal to the literal, wherever the linker put
or merged them.

`<SOURCE>` accepts C and [Rust](rust.md) files in any combination, directories
searched recursively for `*.c` and `*.rs`, and explicitly named [assembly](assembly.md)
files. For C, `-I`, `-D`, `-U` and
`-include` work as they do for a compiler. `-v` lists the source lines and binary functions that no
proof covers. For linked or raw code built with `-frwpi`, give the data base address the
firmware loads into r9 with `--static-base <hex>` (relocatable objects need
nothing). `--mmio <start>-<end>` (hex, repeatable) names the address ranges of
memory-mapped peripherals, where the binary may access memory only as the
source does; the default is `40000000-5fffffff` and `e0000000-ffffffff`.
`--assume no-snan` takes signalling-NaN inputs to be outside the contract (see
[floating-point.md](floating-point.md); off by default, and printed on the `assumptions:` line and in the
JSON `assumptions` member when on).
`--assume privileged-msp` declares privileged entry on the main stack
so cverif can check [writes to the inactive process stack pointer](assembly.md#initializing-an-inactive-process-stack).
It is off by default.
Every option is listed in the [option index](#option-index) below and in `cverif --help`.

## Per-file options: `--compile-commands`

**Per-file options: `--compile-commands`.** A build whose files are compiled
with different flags is described by its compilation database
(`compile_commands.json`, as CMake, Meson or Bear write it):
`cverif BINARY --compile-commands compile_commands.json` takes every C file it
lists as a source (and `.s`/`.S` files as assembly sources) and reads each one
with its own command line: `-I`, `-isystem`, `-iquote`, `-idirafter`, `-D` and
`-U` (in order), `-include`, `-imacros`, `-std=`, `-ansi`, `-ffreestanding`,
`-ftrivial-auto-var-init=`, `-ffp-contract=` and `@file` response files, relative names taken from the entry's directory (so
`__FILE__` is the name the compiler was given). All of them are verified in one
run, so a call from one unit to another is a call to code with a source. The
options given to cverif itself apply to every file and come after the
file's own: `-I` directories are searched last (the toolchain's include
directories go there), and `-D`/`-U` override. The database may be combined
with sources on the command line, which are read with cverif's options only.

## The standard and the predefined macros of each unit

**The standard and the predefined macros of each unit.** The compiler's
predefined macros are derived from what the image records about its build (see
[micropython.md](micropython.md#what-the-numbers-say)). GCC's debug information also records, per
compile unit, the options of that unit (`DW_AT_producer`: `GNU C99 ... -std=c99
-O2`): a source file whose compile unit is found there by its name is read with
that unit's `-std` (`__STDC_VERSION__`, `__STRICT_ANSI__`, `__GNUC_STDC_INLINE__`),
optimisation (`__OPTIMIZE__`, `__OPTIMIZE_SIZE__`, `__NO_INLINE__`), `-ffreestanding`
(`__STDC_HOSTED__`), `-ffast-math` (`__FAST_MATH__`, `__FINITE_MATH_ONLY__`,
`__NO_MATH_ERRNO__`), `-fstack-protector*` (`__SSP__`...) and `-fpic`/`-fpie`
(`__PIC__`, `__PIE__`), as the compiler defines them (an option the records do not name
has the compiler's default), so a library built `-std=c99` and the rest built
`-std=gnu11` are each read as they were compiled.
A unit's `-fpack-struct` or `-fpack-struct=N` is read the same way (or from `--options` or
a compilation database, with `--compiler` where the image does not record which compiler
built the unit): its structures are laid out as that compiler lays them out under the
option (see [limits.md](limits.md)).

**Options the image does not record.** Where nothing records a unit's options (no `-g`;
clang, which records them only with `-grecord-command-line`; a source file whose
compile unit is not found by its name, or several units of that name record different
options), those macros are not known: an `#ifdef`, `defined()` or `#if` whose value
depends on one is *not_sure*, read both ways (see [Not sure](#not-sure-what-only-the-compiler-knows)),
as for a compiler the image does not identify (below), unless the source, `-D` or `-U`
decided it first. Reading `#ifdef __OPTIMIZE__` as true or `__STDC_VERSION__` as C17
would verify the binary against a branch the compiler may not have taken (newlib's
headers alone switch on `__STRICT_ANSI__` and `__STDC_VERSION__`). `--options "-Os
-std=gnu11"` gives the options the units whose options the image does not record were
compiled with (a unit's own records come first; so does a compilation database's
command line, which gives each of its units its options): how the source is read, as
`-D` does, which the results name (`assumptions: options`, and in the JSON
`assumptions`). A direct `-std=<std>` also decides `__STRICT_ANSI__`, as the
compiler's own `-std=c..` or `-std=gnu..` does. A compilation database's own
`-std=` still comes first. `-D` overrides the predefined macros.

**Library calls.** Direct `-ffreestanding` and `-fhosted` switches decide both
`__STDC_HOSTED__` and whether calls can rely on hosted C library contracts.
For the program-wide library decision, direct switches take priority over
the image's recorded options, followed by `--options`.
For example, `--options "-Os -ffreestanding"` lets a program supply its own
`memset` when the image records no options. The last hosted-mode switch wins.

Where none of them says (an image built without `-g`, or by a compiler that
records no options, and nothing on cverif's command line), cverif does not
take the build for a hosted one. A function whose result depends on it (it
calls `strlen`, `memcpy` or another library function and the compiler's code
relies on what that function does, or it is the program's own definition of
one) is verified both ways, as a hosted program's and as a freestanding
one's. It is `PROVED` only if it is proved both ways, and a `MISMATCH` only if
both readings find the difference. Otherwise it is INCONCLUSIVE:

```
INCONCLUSIVE shift  not_sure: proved where the C library's functions are the
  compiler's built-ins (a hosted build), but where they are not (-ffreestanding
  or -fno-builtin; say which build it is with -fhosted, -ffreestanding or
  --options): MISMATCH: memory at return ...
```

Give cverif the option the build had: `-fhosted` for an ordinary build,
`-ffreestanding` for one built so, or `--options` with the build's command
line. Functions that call no library function, and those whose calls the
code makes as the source writes them, are verified once and are not affected.
`-fno-builtin` in the build options disables library assumptions without changing
`__STDC_HOSTED__`. None of these changes what a call written `__builtin_memcpy` (or
another `__builtin_NAME`) is: the library's function, not the program's own function
of that name (see [Explicit
built-ins](how-it-works.md#explicit-built-ins-__builtin_memcpy-and-the-like)).

One decision is made per unit and never by default: whether `printf`, `fprintf`,
`fputs` and `puts` are the compiler's built-ins, which lets it call `puts` or
`fwrite` in their place (see [Output calls the compiler
replaces](how-it-works.md#output-calls-the-compiler-replaces)). It is read from
the unit's own recorded options, else from `--options` or the direct switches;
`-fno-builtin-printf` and the like turn single functions off. Where nothing
says, such a call is INCONCLUSIVE (`not_sure`) until `-fhosted`,
`-ffreestanding` or `--options` is given.

The same decides how code is read that relies on the alignment the C library
promises of what `malloc`, `calloc`, `realloc` and `aligned_alloc` return (a
new block cleared with a doubleword store), which a compiler does where they
are its built-ins: see [A new block of `malloc`, `calloc`, `realloc` or
`aligned_alloc`](how-it-works.md#a-new-block-of-malloc-calloc-realloc-or-aligned_alloc).
In a hosted build such a function is INCONCLUSIVE (`the comparison relies on
unverified C library allocation contracts for the alignment of the result of
malloc`): the allocator is not proved to keep the promise. Under
`-ffreestanding`, `-fno-builtin` or `-fno-builtin-malloc` the same code is a
MISMATCH, and where nothing says, the result names both.

And whether a null pointer passed to `memcpy`, `memmove` or `memset` with a
nonzero count leaves the path undefined, as it does for the library's
functions, which a hosted compiler relies on (it drops a later test of the
pointer): see [A null pointer passed to `memcpy`, `memmove` or
`memset`](how-it-works.md#a-null-pointer-passed-to-memcpy-memmove-or-memset).
Under `-ffreestanding`, `-fno-builtin` or `-fno-builtin-memset` it is an
argument like another.

The options also say what the source
means: `-fwrapv` (signed overflow wraps around), `-fno-strict-aliasing`,
`-ffp-contract=` and `-fsigned-char` are read as recorded, and `-ftrapv`,
`-fwrapv-pointer`, `-fno-strict-overflow` and `-fno-delete-null-pointer-checks` refuse
the unit (see [how-it-works.md](how-it-works.md#signed-overflow-and--fwrapv)).
`--options` is the build's whole command line, a fact about the build as the image's
records are, and it also says what the source means where it settles it: signed overflow
is undefined unless it names `-fwrapv`, and unsuffixed floating constants are `double`
unless it names `-fsingle-precision-constant` (taken where the compiler is GCC).
The last explicit `-fstrict-aliasing` or `-fno-strict-aliasing` decides strict aliasing.
GCC enables [its rule](how-it-works.md#strict-aliasing) by default at `-O2`, `-O3`,
`-Os`, `-Oz` and `-Ofast`. The unit's own recorded options take precedence, followed
by its compilation database entry and then `--options`. Floating-point contraction follows
`-ffp-contract=` (or `-ffast-math`) or the [GCC dialect default](floating-point.md)
where the compiler and options are known. `-ffp-contract=` given to cverif alone does the same
for every unit. What neither the image nor the command line settles is not known: a
function whose proof relied on the reading that asks least of the binary is verified
again with all of them read the way that asks most (`-fwrapv`, `-fno-strict-aliasing`,
`-ffp-contract=off`), and is proved only if proved both ways (otherwise INCONCLUSIVE,
`not_sure: proved where ..., but where ...`, followed by what the other reading found).
Wrong options give wrong results, as a wrong `-D` does; the results name them
(`assumptions: options`).

**Without debug records** a GCC driver in `--compile-commands` establishes
GCC's aliasing rule for that unit when its options enable it. If the compiler
is otherwise unknown and the image names only GCC (e.g. in `.comment`), cverif
assumes that GCC built the unit and says so in the results. This also works
with `--options "-O3"` alone. Use `--compiler` to supply the exact version.

For a **raw image** (`--base`, `--symbols`), a memory dump or an ELF stripped
of compiler information, give the compiler and the complete build options.

```
cverif --base 0x100000 --cpu cortex-m0 --symbols fw.nm \
       --compiler gcc-13.2.1 --options "-Os -std=gnu11" fw.bin src/
```

With no evidence of the compiler, `--options "-Os"` leaves strict aliasing
undecided. Name it (`-fstrict-aliasing`) or the compiler. In issue #132,
GCC at `-Os` keeps a count read at a fixed address (`*(unsigned int *)0x200010e4`)
in a register across stores of pointers into a fixed-address array. The source
reads the count again after the stores. Without strict aliasing one of those
stores may land on the count. With nothing given it is
INCONCLUSIVE (`not_sure: proved where accesses through incompatible types do not meet
(strict aliasing), but where they may (-fno-strict-aliasing): ...`); with `--compiler
gcc-... --options "-Os"` it is proved. A source that reads the count once into a local,
as the binary does, means the same under both readings and is proved with nothing given.

**The core.** `__ARM_ARCH`, `__ARM_ARCH_7EM__` and the like, `__thumb2__`, the ACLE
feature macros (`__ARM_FEATURE_DSP`, `__ARM_FEATURE_UNALIGNED`, `__ARM_FEATURE_IDIV`,
`__ARM_FEATURE_CLZ`...), the floating-point ones (`__ARM_FP`, `__SOFTFP__`,
`__ARM_PCS_VFP`, `__ARM_FEATURE_FMA`), `__ARM_SIZEOF_MINIMAL_ENUM` and the atomics'
`__GCC_ATOMIC_*_LOCK_FREE` are those GCC or clang defines for the core, floating-point
unit and ABI the build attributes record (or `--cpu` and `--fpu` name), checked against
GCC 16 and clang 22 for every M-profile architecture. A linked image merges the
attributes of all its units. A unit's own options (`-mcpu`, `-march`, `-mfpu`,
`-mfloat-abi`, `-mno-unaligned-access`) take precedence for its predefined macros.
For instance, with `-mfpu=fpv4-sp-d16` and either `-mfloat-abi=hard` or
`-mfloat-abi=softfp`, GCC defines `__ARM_FP` as 4 and clang as `0x6`. Only
`hard` defines `__ARM_PCS_VFP`. With `-mfloat-abi=soft` both are undefined.
Where the relevant core, FPU or compiler is unknown, an `#if` that depends on
it is not_sure and is read both ways. The deprecated `__ARM_FEATURE_LDREX` mask
requires the unit's own architecture options and a known compiler release
(GCC 10 through 16 or clang 18 through 22). `__ARM_ACLE` remains not_sure.
A unit's `-ftrivial-auto-var-init=zero` or `=pattern` is read the same way (GCC
records it; clang records no options, so give it to cverif or in a compilation
database); what it changes is in
[how-it-works.md](how-it-works.md#locals-the-compiler-fills--ftrivial-auto-var-init).
So is `-ffp-contract=` (whether a floating-point `a * b + c` may be fused, with the
GCC default where the unit's options identify its dialect); see
[floating-point.md](floating-point.md).
`__ARM_FEATURE_CMSE` is 1 on an ARMv8-M core (Baseline, Mainline, v8.1-M, from the
build attributes or `--cpu`), as GCC and clang define it, and 3 for a unit whose
recorded options include `-mcmse` (the secure side of a TrustZone build); without
recorded options (no `-g`) it is 1: give `-mcmse` to cverif (or have it in a
compilation database) to read the sources as built with it.
**The feature queries** `__has_builtin(x)`, `__has_attribute(x)`, `__has_c_attribute(x)`,
`__has_cpp_attribute(x)`, `__has_feature(x)`, `__has_extension(x)`, `__has_warning(x)`,
`__has_embed(...)`, and whether `defined(__has_builtin)` and the like hold, are
not_sure unless the compiler, language or build records settle them. They decide only which
branch of the source is read, never what a built-in means (a function that uses one cverif
does not model is `UNSUPPORTED`).
GCC 10 and later and clang 3 and later define **`__has_builtin`**.
GCC before 10 leaves it undefined, so a header can supply its own fallback.
For `__builtin_add_overflow`, `__builtin_sub_overflow` and `__builtin_mul_overflow`,
the operator returns 1 on GCC 10 and later and clang 3.8 and later.
Clang 3.0 through 3.7 returns 0. Other built-ins and operands that might expand
as macros stay not_sure. The unit's own debug record takes precedence over
`--compiler`. When cverif infers the compiler from the rest of the image,
the result names that assumption.
GCC before 14 leaves **`__has_feature`** and **`__has_extension`** undefined.
Headers such as newlib's `<sys/cdefs.h>` can then supply their own fallback.
GCC 14 and later and clang 3 and later define both operators. In C they answer
0 for `cxx_static_assert`, even when the C11 `_Static_assert` keyword is available
as an extension. An operand that might expand as a macro stays not_sure.
GCC 5 and later and clang 3 and later define **`__has_include`** and
**`__has_include_next`**. C23 also guarantees `__has_include`. An `#ifdef` or
`defined` test of these names follows the unit's compiler and standard, subject to
the source's own definitions and `-D` or `-U`. Where the compiler is inferred from
the rest of the image, the result names that assumption.
`__has_include(<x>)` (and `__has_include_next`) is 1 when cverif finds the header in
the directories it was given (`-I`, a compilation database's, the file's own directory) or
it is one of the headers every C implementation has (`stdint.h`, `stddef.h`, `limits.h`,
`stdbool.h`, `stdarg.h`, `float.h`...): it is there. One not found is not_sure, never
absent: the compiler may have had directories cverif was not given (its own, a `-I` of the
build). Give the directory that holds the header with `-I` to have it read.
For a direct `#include`, cverif has small substitutes for common headers.
These include `<strings.h>` with declarations for `bzero`, `explicit_bzero`,
`bcmp`, `bcopy`, `ffs`, `strcasecmp` and `strncasecmp`. Supplied headers take
precedence. A substitute for an optional header leaves `__has_include`
undecided. An include without a file or substitute is an error.
`--include-paths-complete` is ignored.
One fact about a feature query is taken from the build's own records: a sanitizer is on
only with `-fsanitize=`. Where every unit's recorded options (GCC's `-g`, clang's
`-grecord-command-line`) name no option of the `-fsanitize` family,
`__has_feature(address_sanitizer)`, `__has_feature(memory_sanitizer)` and the other
sanitizer features are 0 and `__SANITIZE_ADDRESS__`, `__SANITIZE_THREAD__`,
`__SANITIZE_HWADDRESS__` are not defined; the results say so (`assumptions: sanitizers`).
Where the options are not recorded, or name one, they are not_sure.
One more is taken from the compiler that built the unit: GCC has no MemorySanitizer, and
no option of GCC turns on a sanitizer it does not have. So in a unit GCC 16 or earlier is
known to have built, `__has_feature` and `__has_extension` of `memory_sanitizer`,
`dataflow_sanitizer`, `safe_stack`, `kcfi`, `memtag_stack`, `memtag_heap`,
`memtag_globals`, `realtime_sanitizer`, `type_sanitizer` and
`numerical_stability_sanitizer` are 0 whatever the unit's options, recorded or not (GCC
14.3, 15.3 and 16.2 were asked, under every `-fsanitize=` they accept; GCC 13 and earlier
have no `__has_feature`); the results say so (`assumptions: sanitizers GCC lacks`).
Known means the unit's own debug record names GCC (`DW_AT_producer`, with `-g`), or
`--compiler gcc-X.Y.Z` says so of the units that have no record. Where a unit has no
record and the image names one compiler alone, that one is assumed to have built it (see
"Which compiler built each unit" below), for these queries as for everything else that
depends on the compiler: `.comment` lists the compilers of the objects that kept theirs,
and an object clang built with `-Qn` or `-fno-ident` and without `-g` leaves no trace
among GCC's, while clang has these sanitizers. So in an image built by GCC without `-g`
the queries are answered, and the result of each function of such a unit says what it
assumes (`assuming GCC ... built its unit, which has no record of its compiler`);
`--compiler`, or building with `-g`, removes the assumption. Where the image names no
compiler or several, they are not_sure, and a function that depends on one is
`INCONCLUSIVE`. A
later GCC, clang, or a compiler not identified is not answered for either. Nor are the
sanitizers GCC has (`address_sanitizer`, `thread_sanitizer`, `hwaddress_sanitizer`,
`undefined_behavior_sanitizer`), which follow the options as above, or any other feature
name.
The type of an unsuffixed floating constant (`1.0`) is likewise taken from a unit's
options (recorded, in a compilation database, or `--options`): `float` where GCC built
it with `-fsingle-precision-constant` (as if it were written `1.0f`; an `L`-suffixed one
is unchanged), `double` where the options are known without it. Where they are not known
(or the option is named and GCC is not known to have built the unit: another compiler is
named, or GCC is only what the image names of a unit without a record, where
`--compiler` says it), whether the build had it is not_sure: a function whose source has such a constant is proved only if it is proved both
ways.

For ARM GCC 12 through 16, `__GCC_ATOMIC_TEST_AND_SET_TRUEVAL` is predefined
as 1. The unit's own producer must identify that compiler, or `--compiler`
must supply it when no compiler was recorded for the unit. Explicit `-D`,
`-U` and source directives still apply. Other compilers leave the value
undecided.

`__FILE_NAME__` is defined where the compiler has it (GCC 12, clang 9). Whether it is,
`defined(__FILE_NAME__)` (and `#ifdef`), is 1 where the unit's own producer records GCC 12
or later (or, where the image records no compiler for the unit, `--compiler` names one),
unless the source or `-U` undefines it; elsewhere (an older GCC, clang, no records) it is
not_sure. The "source read as" line names the units it holds in, and whether that came
from the image's records or cverif's command line. Where it is not_sure, under a header's
fallback to `__FILE__` (Trezor's `ensure`), the reading without it passes the name the build
gave the file where the binary passes the base name: the error handler is not followed for
that difference (all of it, for every caller), and the path is INCONCLUSIVE, so the function
is INCONCLUSIVE naming both readings (a difference elsewhere in it is still a MISMATCH).
**The types behind the standard's type names.** Which type `int32_t`, `intptr_t`,
`int_fast8_t`, `size_t`, `wchar_t`... is (`__INT32_TYPE__` and the like: `long` for GCC,
`int` for clang, of the same size but not compatible types, which decides which accesses
may meet) is what the image's debug information records (a `DW_TAG_typedef` of that name,
newlib's `__int32_t` too, naming a base type of a size and encoding that fit the ABI),
where every unit that records it agrees; only a type no unit records comes from what the
compiler is known to choose. Whatever decided it, where the debug information records a
file-scope type name (`int32_t`, `mp_int_t`...) as an integer type the source as read gives
another type, the source was not read as the compiler read it, and no function is proved
(`UNSUPPORTED`, saying which name).
**Which compiler built each unit.** `__GNUC__`, `__GNUC_MINOR__`, `__clang__`,
`__clang_major__`, `__VERSION__`, the types behind `int32_t`, the default
`__STDC_VERSION__` and everything else that is the compiler's own are decided unit by
unit, by the compiler (family and version) that built that unit:

1. The unit's own debug record (`DW_AT_producer`, with `-g`), where it names GCC's C front
   end or clang. Nothing overrides it: `--compiler` naming another compiler leaves the
   unit read by its record (`assumptions: records taken over the command line` says so).
2. Else `--compiler gcc-X.Y.Z` or `--compiler clang-X.Y.Z` (the version `--version`
   prints): the compiler of the units that have no record of their own. The results name
   the assumption (`assumptions: compiler`, and in the JSON `assumptions`).
3. Else the one compiler the image names: `.comment` (every string in it) and the debug
   records of its other units, where they all name the same compiler and version. That is
   an assumption about the unit, not a fact: `.comment` lists the compilers of the objects
   that kept theirs, and an object clang built with `-Qn` or `-fno-ident` and without
   `-g`, or any object whose `.comment` was stripped, leaves no trace. A unit that names
   nothing the compiler decides (no such macro in its file or in a header it includes)
   reads the same whichever compiler built it, and is not affected. For any other, every
   result that rests on the unit says so: `PROVED ... (assuming GCC 13.2.1 built its unit,
   which has no record of its compiler: the only one the image names)`, the same note on a
   `MISMATCH` line (another compiler may have read the source otherwise: check with
   `--compiler` or build with `-g`), `"assumes"` in the JSON, `assumptions: compiler of
   units without a record` for the run, and the "source read as" line counts the units by
   how their compiler is known. (Reading such a unit under every compiler instead is not
   practical: the toolchain's own `<stdint.h>` and newlib's headers test these macros in a
   dozen places, more than are enumerated, and cannot be parsed without `__GNUC__`.)
4. Else none: the image names no compiler (a raw image, an ELF file without debug
   information or `.comment`) or more than one (GCC and clang, or two versions of GCC: a
   library built by another release, code clang built linked with GCC's libraries), and
   nothing says which unit is whose. Of the macros that say which compiler built the code
   or with which options (`__GNUC__`, `__GNUC_MINOR__`, `__VERSION__`, `__clang__`,
   `__ARMCC_VERSION`, `__CC_ARM`, `__IAR_SYSTEMS_ICC__`, `__ICCARM__`, `__TASKING__`,
   `__OPTIMIZE__`, `__STRICT_ANSI__`...), nothing is assumed: an `#ifdef`, `defined()` or
   `#if` whose value depends on one is not_sure, read both ways, unless the source, `-D`
   or `-U` decided it first. Reading `#ifdef __GNUC__` as false would verify the binary
   (almost certainly GCC's or clang's) against a fallback that was not compiled. A unit
   that includes the toolchain's headers is then usually `UNSUPPORTED` (too many not_sure
   answers) until `--compiler` names the compiler.

A compilation database does not say which compiler built a unit: the name of the
executable in its entry is only a name. One `--compiler` covers every unit without a
record, so an image whose units without records were built by two compilers is verified
in two runs (or built with `-g`).

What else follows the unit's compiler: the value of `__builtin_signbit` for a set sign
bit (GCC's code gives `0x80000000`, clang's 1; in a unit whose compiler is not known a
function that uses it is `UNSUPPORTED`), the type of an enumeration's constants where one
does not fit `int` and another does (GCC before 13 types them one by one; a unit whose
compiler is not known with such an enumeration is not read), the bytes of
`-ftrivial-auto-var-init=pattern` (not read without the compiler either). Two things hold
for the program as a whole and only where they hold for every C unit given: `long` is a
type of its own, distinct from `int` (GCC's and clang's rule; with a unit whose compiler
is not known, `long` is read as `int`, which assumes less), and vectors in calls follow
one compiler's convention (all units GCC's, or all clang's; otherwise a call that passes
a vector is `UNSUPPORTED`). One unit without a record is enough: a source file whose code
the link left out entirely (nothing calls it) has no compile unit in the image, and where
the image names two compilers (a library built elsewhere adds its own to `.comment`)
nothing says which built it. Read with `long` as `int`, a `_Generic` selection or a
`__builtin_types_compatible_p` whose answer is the difference between the two types is
not answered, nor is what depends on the type of a conditional expression of two pointers
to such types (the function is `UNSUPPORTED`).

The other units are verified all the same, and the report's `source read as` line names
the unit that is the reason (`1 not known (pal.c: no record of its own, and the image names
no one compiler: --compiler)`). Reading `long` as `int` is no misreading of their source (a
type name their debug information records as a `long` is not held against it), and it is a
wider reading than that of a unit whose own compiler is identified, which has the two as
two types: every execution that compiler's reading defines is defined in it, with the same
result, and so are those where an `int` and a `long` are one object, which the compiler was
free to ignore. So:

- a function `PROVED` or `BOUNDED` under it is proved as its compiler read it, with
  nothing assumed;
- a difference found under it may be one of those executions only (GCC keeps a `long`
  across a store through an `int *`). It is `INCONCLUSIVE`: ``not_sure: MISMATCH: ...;
  but its unit was read with `long` as `int`, which are two types to its compiler (a
  difference found so may be none with the two apart), because the compiler of pal.c is
  not identified: name it with --compiler``. Nothing of the function counts as proved,
  and a function found not to be constant time is reported the same way. `--compiler
  gcc-15.2.1` settles it: the function is then `PROVED` or a `MISMATCH`;
- a function of the unit whose compiler is not identified is read with `long` as `int`
  whatever the other units are, and a difference in it is a `MISMATCH`.

### C macro expansion

cverif rescans a macro replacement together with the tokens that follow
it. This supports deferred expansion with `EMPTY`, `DEFER` and nested
`EVAL` macros, including repeated expressions and inline assembly.
The `#` operator keeps the spelling of literal arguments. For example,
`STR('A')` and `STR('\x41')` yield different strings when `STR(x)`
expands to `#x`.

For a variadic macro with only an ellipsis parameter, a call with no
arguments can keep or remove a comma before `## __VA_ARGS__`. Supply
the unit's actual dialect, such as `-std=c11` or `-std=gnu11`, if the
build records leave that choice open. When GCC and Clang can give
different whitespace after an empty replacement, cverif checks the GCC
behavior only for a known GCC build and reports an unsupported case
otherwise.

### Not sure: what only the compiler knows

cverif verifies bytes: it does not guess what only the compiler that built the image
knows. An undecided feature query, operator test such as `defined(__has_builtin)`,
predefined macro (above), or `#if` comparing the value of a query (`__has_c_attribute(x) >=
202000L`) is *not_sure*: the unit is read under each value an `#if` depends on (a query is
0 or some nonzero value; an `#if` that no such value decides is read true and false), and a
function is `PROVED` only if it is proved under every reading of its source.

- Readings are chosen per function: the preprocessor tracks which not_sure answers each
  token depends on (through `#if`s, macros defined differently in different readings, text
  skipped in one reading and read in another), and a function depends on those of its
  definition and of the declarations it names (its types, its callees' prototypes, the
  objects it uses), not on the rest of the unit. A function is read under every
  combination of its own answers (at most 6 of them; more, and it is `UNSUPPORTED`).
- A reading that reads a function's source alike (the branches are the same) costs
  nothing; one that stops at `#error` is no reading any compiler made, and is not verified.
- A function is verified again under each reading that changes it, that changes a
  function it calls (cverif may follow a callee's code), a caller of a function of its unit
  with internal linkage (what callers pass it is read off their source), or a function of
  its unit naming an object with internal linkage it names. At most 16 readings of one
  function (the first included); more, and it is `UNSUPPORTED`.
- The result is the weakest: `PROVED` (or `BOUNDED`) only if so under every reading, a
  `MISMATCH` only if a difference under every one, and otherwise `INCONCLUSIVE`
  (`not_sure: proved where __has_builtin(x) is 0, but where __has_builtin(x) is nonzero:
  MISMATCH ...`) or `UNSUPPORTED`, with nothing of it counted as proved. The objects'
  initial values are compared under each reading too. An object counts as different
  only if every reading shows a difference. If the readings disagree or a reading
  cannot be checked, the object is listed as unverified with a `not_sure` explanation.
- Where a fact cverif may be given would decide an answer, the result says which, after
  the reason: the build's options (`--options`) for a macro they decide, the compiler
  (`--compiler`) for one only the compiler defines, and the toolchain's include directories
  (`-I` on the command line, or `-isystem` in a compilation database) where cverif read
  its own stand-in for a standard header such as `<stdint.h>`
  and the answer is whether the real one defines a name reserved for the implementation
  (an include guard such as CMSIS's `__CORE_CMINSTR_H`). A unit whose first reading
  cannot be read at all is skipped with the same words.
- `__building_module(x)` (clang's `<stddef.h>`) is a query like `__has_feature(x)`. Where
  the language may be C23, the compilers' `<stddef.h>` declares `nullptr_t` as
  `typeof(nullptr)`: the unit is read, and a function that names `nullptr_t` or `nullptr`
  is `UNSUPPORTED`.

**Readings the image refutes.** A reading no build of the image could have come from
is not verified. The evidence is the image's own bytes: in that reading, a function whose
code the image has (one with external linkage, not weak, whose symbol the image has) would
call, as the first thing it does, a function the image neither defines nor refers to (an
undefined symbol of an object file), with constant operands, and declared only by the call
itself, in a unit built in a strict ISO mode of a standard before C23 (`-std=c99`, not
`-std=gnu99`, as its debug information records or, where it does not, as `--options` or a
compilation database entry tells cverif), and the name is not one that standard reserves.
The compiler had to emit that call, and the link could not have succeeded.
For example, if a header could turn `_Static_assert` into a call of `static_assert`,
a function beginning with such an assertion can rule out that reading.
The same compiler with the same
options (units whose debug information records the same producer, options included, or
the same producer and, where it records no options, the same command line cverif was told
they were built with) answers the queries alike, so the answers of a refuted reading are refuted in every such
unit. Where the call is not certain (a branch, a call or anything before it, a name the
compiler may know as a built-in, a declaration of the callee, a `#pragma weak`), nothing is
refuted; nothing else refutes a reading.

Code that chooses between a built-in and a fallback that mean the same (`__builtin_add_overflow`
or the hand-written test) is proved; code whose branches mean different things (a fallback
that is not the built-in's equal) is not, whichever the binary is: the result says which
answers it depends on.

`__FILE__`, `__FILE_NAME__` (when the recorded compiler has it: GCC 12, clang 9),
`__BASE_FILE__`, `__INCLUDE_LEVEL__`, `__LINE__` and `__COUNTER__` are what the
compiler gives; `__DATE__`, `__TIME__` and `__TIMESTAMP__` are not known and stay
undefined (a function that uses them is `UNSUPPORTED`).

## File names

**File names.** `__FILE__` and `__BASE_FILE__` are the names the build gave the
compiler, not where cverif finds the files: a build run in `core/` that compiles
`vendor/lib/bn.c` puts that name in its `assert` messages, while cverif may read a
copy of the tree elsewhere. A compilation database's `file` is that name; otherwise
the file's compile unit in the debug information (`DW_AT_name`) names the main file,
and headers in the same tree are named from its root as a build with relative `-I`
directories names them. `-ffile-prefix-map=OLD=NEW` and `-fmacro-prefix-map=OLD=NEW`
rewrite names as GCC does (the last map that applies wins): those of a compilation
database's command lines and of the image's records apply to the names the build
gave; cverif's own apply to the names cverif reads the files under, else to the
names the build gave. GCC records neither its prefix maps nor (with
`-fdebug-prefix-map` alone) the names before the debug information's own rewriting:
a build that used them needs the same maps given to cverif. Without debug
information or a database, the names are those given to cverif.

## Raw images: bytes no symbol covers

A raw image whose only description is a symbol table (no link map) does not
say where its code ends, so nothing in it is taken to be data on trust: every
byte no symbol covers counts as unproved unless something accounts for it — a
proved path executes or reads it, it is the initial value of a source object
that was compared, or it is alignment fill. The summary gives the number of
such bytes and `-v` lists them. `--data <start>-<end>` (hex, repeatable)
declares a range to be data; it is then left out of the total and listed as
*declared*, with the number of its bytes that rest on a declaration alone
(those that nothing else accounts for).
When the table itself is missing or not to be trusted, see
[discovery.md](discovery.md).

## Raw images: memory whose contents may change

The bytes of a raw image are what memory holds when a function is entered only
where they cannot change: code, objects the source defines or declares `const`,
and data no source object claims (string literals, the compiler's tables). An
object the source declares without `const` (defined there or only declared
`extern`), or `volatile`, and an object the symbol table puts in a writable
section (`nm` types `d`, `b`, `c`, `g`, `s`) unless the source defines it
`const`, have unknown contents at function entry, as initialised data of an ELF
file does: a configuration word in flash that the firmware reprograms, or a
calibration value that differs per device, is proved for any value, not only
the image's. Its bytes are still compared with the source's initialiser, and
count as data where a proved path reads them.

`--unknown <start>-<end>` (hex, end exclusive, repeatable) declares any other
range to be such memory: its contents are unknown to every proof, and its bytes
are listed as *declared*, like those of `--data`. On an object the source
defines `const` that is a difference: the source says its value is its
initialiser.

An ELF file and a relocatable object take the option too (for an object the
addresses are those of cverif's layout, which the JSON report gives). Their
binary coverage is that of the code sections, and a byte of a code section
that a range names is code no more: nothing executes it (a function with an
instruction there is `UNSUPPORTED`), and it is listed as *declared* like the
others, never dropped from the total unmentioned. It counts where it is the
initial value of an object the source defines there, and where a proved path
reads it, as on a raw image: a word that a proved function loads is data the
code uses, whatever it holds, and counts as read (in a relocatable object,
where the function reads it in both placements). A byte of the range that
nothing reads, or that only a function that is not proved reads, rests on the
declaration and is listed. Bytes of the other sections (`.rodata`, `.data`,
`.bss`) are not part of the binary coverage, whether a range names them or
not.

What counts is the bytes the ranges name, not how they are divided into
ranges: ranges may touch or overlap, come in any order, and cover part of an
object that is unknown anyway. `--unknown 0x8100-0x8106 --unknown 0x8106-0x8110`
verifies and counts as `--unknown 0x8100-0x8110` does, also a word or an
object that lies across 0x8106. A byte that no range names is what it was
without them. A range may lie across two sections, also those of a relocatable
object, which cverif places twice: it names each section's share of it, as a
range for each section does, and nothing of what lies between them.

The summary lists each range as it was declared, `--data` and `--unknown`
alike, with the bytes of that range that rest on a declaration. A byte that
two ranges name is in the line of both and is left out of the total once: the
totals (the binary coverage, the bytes not accounted for, the score, and
those of the JSON report) are those of the bytes, whatever the ranges, so the
lines of ranges that overlap add up to more than is left out, and a range
given twice has two lines.

## The core

Machine code is verified for the core it runs on: an instruction that core does not
have faults there (UsageFault UNDEFINSTR, NOCP for the floating-point unit, HardFault on
ARMv6-M), so cverif executes it as a trap, like a `udf`. A path through it is then a
`MISMATCH` unless the source traps at the same point, however right the result the
instruction would compute on a larger core. Concretely: Thumb-2 (any 32-bit instruction but
`bl`, `mrs`, `msr` and the barriers) and `cbz`/`cbnz`/`it` on ARMv6-M (Cortex-M0, M0+); all
of Thumb-2 but `b.w`, `movw`/`movt`, `sdiv`/`udiv` and the exclusives on ARMv8-M Baseline
(Cortex-M23); load-acquire / store-release (`lda`, `stl`, `ldaex`, `stlex`) and the
stack limit registers (`msr MSPLIM`, `mrs PSPLIM`) on ARMv6-M and ARMv7-M; the DSP extension (`smulbb`, `smlad`, `sxtah`, `sadd16`, `qadd`, `ssat16`,
`pkhbt`, ...) on ARMv7-M (Cortex-M3) and on ARMv8-M Mainline without DSP
(`cortex-m33+nodsp`); every floating-point instruction without a unit, double precision on
a single-precision unit, and the ARMv8 additions on FPv4. Inside an IT block this happens
only when the condition passes (a failing UNDEFINED instruction is a NOP).

The core comes from the ELF build attributes (`Tag_CPU_arch`, `Tag_CPU_arch_profile`,
`Tag_DSP_extension`, `Tag_FP_arch`, `Tag_ABI_HardFP_use`), as GCC and clang record them:

| compiler options | core |
|---|---|
| `-mcpu=cortex-m0`, `cortex-m0plus`, `--target=armv6m-none-eabi` | ARMv6-M |
| `-mcpu=cortex-m23` | ARMv8-M Baseline |
| `-mcpu=cortex-m3`, `--target=armv7m-none-eabi` | ARMv7-M, no FPU |
| `-mcpu=cortex-m4`, `cortex-m7` (GCC without `-mfpu`, clang with `-mfloat-abi=soft`) | ARMv7E-M, no FPU |
| `-mcpu=cortex-m4 -mfpu=fpv4-sp-d16` (clang: the default) | ARMv7E-M, FPv4-SP |
| `-mcpu=cortex-m7 -mfpu=fpv5-d16` / `fpv5-sp-d16` | ARMv7E-M, FPv5 double / single |
| `-mcpu=cortex-m33` (clang adds FPv5-SP unless `-mfloat-abi=soft`) | ARMv8-M Mainline with DSP |
| `-mcpu=cortex-m33+nodsp`, `cortex-m35p+nodsp`, `-march=armv8-m.main` | ARMv8-M Mainline, no DSP |

The attributes describe what the compiler was told, which is taken to be the core: an
ARMv6-M binary run on a Cortex-M3, or a soft-float binary on a core whose unit startup code
enables, is outside what is verified. A unit that the attributes declare is assumed to be
enabled (CPACR).

An image without attributes (raw binary, Intel HEX, S-records, ELF without
`.ARM.attributes`) says nothing about its core. cverif then executes only the ARMv6-M
instructions, which every Cortex-M core has; any other instruction makes the function
`UNSUPPORTED` with a request to name the core, never `PROVED` or `MISMATCH`. Name it with
`--cpu` in GCC's `-mcpu` or `-march` spelling (`cortex-m0`, `cortex-m0plus`, `cortex-m3`,
`cortex-m4`, `cortex-m7`, `cortex-m23`, `cortex-m33`, `cortex-m35p`, with `+nodsp` or
`+nofp`; `armv6-m`, `armv7-m`, `armv7e-m`, `armv8-m.base`, `armv8-m.main`, with `+dsp`) and
the floating-point unit with `--fpu` (`none`, `fpv4-sp-d16`, `fpv5-sp-d16`, `fpv5-d16`);
until `--fpu` is given, floating-point instructions on a core whose unit is optional are
`UNSUPPORTED`. Given for an ELF file, `--cpu` and `--fpu` replace what its attributes say.
The report names the core it used (`core:` line).

For a raw binary, cverif conservatively allows ordinary unaligned halfword
and word accesses to fault. If the runtime keeps `CCR.UNALIGN_TRP` clear,
declare that setting with a Mainline CPU. For example,

```sh
cverif --cpu cortex-m3 --unalign-trp-clear --base 0x10000 --symbols record.nm record.bin record.c
```

The text and JSON reports list this assumption. It applies to both raw
binaries in `--compare` mode. The flag requires an explicit ARMv7-M,
ARMv7E-M or ARMv8-M Mainline `--cpu`. ELF, Intel HEX and S-record inputs
reject it. Instructions such as `ldm` and `ldrd` still require alignment.
The setting leaves C preprocessor macros unchanged.

## Speed and limits

Functions are verified independently and in parallel (`-j N`, by default up to
one worker per CPU). The command uses a best-effort **8 GiB memory limit**
by default, lowered if Linux reports a smaller process or control group
limit. It watches memory during proofs as well as when scheduling them.
Before starting a job, the pool allows for another 384 MiB of growth per
active worker, including the new one, against an 8 GiB scheduling target.
It also checks how many workers fit below the threshold where a proof may
be stopped for memory (normally ⅞ of the limit, or 7 GiB by default).
For this second check the growth allowance is the smaller of 384 MiB and
one eighth of that threshold, so small proofs can still run together
under a small limit. One worker can always proceed. Workers waiting for
memory recheck the budget every 100 ms, so they can resume when another
proof releases memory partway through a job. Raising `--memory-limit`
leaves the 8 GiB scheduling target in place. `--memory-limit 0` disables
both checks and the process memory limit.

Each function has an effort budget, `--work-limit`, counted in work units
(terms built plus thousands of solver propagations) rather than seconds, so
the same input gives the same statuses on a fast machine, a slow one and a
loaded one. A function that exhausts it is reported `BOUNDED` with the paths
proved so far (default 500000). `--time-limit` (per function, default 300 s) and
`--timeout` (whole run; functions not finished are `BOUNDED`) are wall-clock safety
nets on top. Retries within a function share its time limit, including checks
under different build options and attempts to follow callees.

After `--timeout` the verifier skips building further copies of the program
for alternative compiler settings. A proof, partial coverage or difference
that still needs another reading becomes `INCONCLUSIVE` and contributes no
coverage. Affected initializers are listed as unverified. Work in progress
can take time to stop, and writing the report can take additional time.

The time limit counts a function's own work. What a worker waits for while it
has the function is not taken from it: the wait before the function is let
start while memory is short under a limit on the run's memory (see below), the
turn in which it was given up for memory and the wait for its second one, and
the wait for a division proof that another worker is making. Such a wait can be
long in a large run, and depends on what else the run is doing, not on the
function. `--timeout` stays the wall clock: no wait moves it, and every such
wait ends there. A function that waited for memory until the deadline of the
run was not started, and says so: `time limit; not started: run deadline
reached while the function waited for memory`. The wait for a division proof
lasts at most the time the function has left; a proof that comes within it
costs the function nothing.

Use `--library-work-limit 4000000` to give each library contract attempt
four million work units while keeping the usual budget for callers. This
overrides the routine-specific budgets for reference comparisons and
contract proofs, including aligned retries. All attempts for one routine
still share its time limit. Without the option, an implicit `memcpy`
check gets up to 10000 units for the reference text and 600000 for the
contract proof. A caller still needs the contract to be proved.

A function that the binary only has as a compiler-generated clone (`f.isra.0`,
`f.constprop.0`) first gets a short preliminary check for each interface the
clone may have. These checks run on the `-j` workers before the main queue
starts. Each is limited in work units (100000 per attempt), and each is made
with every other clone still paired, so the pairings do not depend on `-j` or
on the order of the checks. A clone that fits no interface has no result of its
own: its callers follow its code. With `--timeout` and no `--only`, these checks
get a share of the time left: their turns on the workers out of all turns,
counting one turn per `-j` clones or functions. A clone whose check the clock
cut short, or did not start, is not ruled out. It gets a normal attempt in the
main queue, and its result there says what was found.

When several symbol addresses could match a function, `-j` also sets
the worker count for preliminary checks. Each worker tries the addresses
of one function in order. The verifier collects the results in source
order before assigning addresses, starting with the functions that have
the fewest matches. With a shared `--timeout`, these preliminary checks
run serially.

The CLI reserves at least 64 MiB of stack for `cverif-main` and 32 MiB
for each `cverif-worker-N`. To increase either minimum, set
`RUST_MIN_STACK` to a byte count. For example,
`RUST_MIN_STACK=134217728 cverif -j 2 app.elf app.c` requests at least
128 MiB per thread and limits the number of verification workers to two.
Smaller values leave each larger default in place.

Much of the verification goes as deep on the stack as its input is
nested: a value that a hundred thousand instructions compute, each from
the last, is gone through one operation inside the other, and so are the
calls the source makes inside calls and the branches inside branches. A
function that needs more stack than its thread has is given up, and the
run goes on. That function is `INCONCLUSIVE` with `stack limit` in its
detail (`stack limit: the 32 MiB stack of the thread was nearly used up
while evaluating the expressions and following the calls of the source,
one inside the other, ...`), which names what went that deep, says that
the result is a limit of this run (with a larger stack it may end
otherwise; the cache does not keep it) and gives the remedy:
`RUST_MIN_STACK` with more bytes than the thread had. Nothing is claimed
of the function, no path and no byte, and one marked constant time has
no claim about its timing either. The other functions are verified as
usual, those the same worker takes afterwards included, a result that
rests on the function given up names it with its verdict (`modulo f:
INCONCLUSIVE`), and the report is written. The worker does not try the
function another way in that run (with or without merging, with another
reading of the source): each way would be given the same stack. Where a
way tried before had found something of the function (a bound), that
result stands, and says after its own reason what was given up: `loop
bound (40 branches per path); 40 paths proved; ... (part of this
function's verification was given up: stack limit: the 32 MiB stack
...)`.

A function is given up when a sixteenth of the stack of its thread is
left, and at least 1 MiB (2 MiB of the 32 of a worker, 8 of 128): that
much is kept for the work that does not look at the stack. What looks
is what was found to go deep, at each of its levels:

- the evaluation of the source's expressions and of the calls it
  follows, one inside the other;
- the source's conditionals and `switch` arms that join again, where
  they are merged, one inside the other;
- the machine code's branches that join again, one inside the other,
  and the choice among the ways that meet at a join;
- a value gone through operation by operation: to compute it on the
  inputs of a counterexample, and to read it under the condition of one
  side of a join;
- a read of memory through the stores it may be of, one behind the
  other.

Nothing else looks. A part of the verifier that recurses without
looking, and needs more than what is kept, still ends the process as
before: `thread 'cverif-worker-3' has overflowed its stack`, an abort
with no report. The next paragraphs say how to find the function then;
please report it. So does anything that goes that deep outside the
verification of a function (the comparison of initialised data, the
writing of the report).

Source nested deeper than the stack of the thread that reads it holds is
an error, at the place that is nested too deep: `nested too deeply here
for the stack of the thread that reads the source` (expressions in
parentheses, operators applied to operators, blocks, conditionals,
loops, initializers, declarators and types, each inside the other, and
the conditions of `#if`). A function whose body is nested so is
`UNSUPPORTED` with that reason and its line, and the other functions of
the file are read; nesting outside a function is an error of the file,
which is skipped like one with any other error. With the 64 MiB of
`cverif-main` that is some ten thousand parentheses or blocks one inside
the other, and more of what takes less stack to read. An expression
that is one chain of operators with no parentheses (`a + a + a + ...`)
is not nested for the parser, which reads any number of them: its
function is given up for the stack as above when it is verified (one of
forty thousand `^` is, with the usual stacks). But what goes through
the source before any function is verified does not look at the stack,
and a chain of a hundred thousand operators or more may still end the
process there, on `cverif-main` (one of a hundred thousand `->` does,
and one of two hundred thousand `+`).

A stack is address space, which a limit on the memory of the process
(`ulimit -v`, a control group) may not leave for every thread, and the
system gives a process only so many threads (`ulimit -u`). A worker that
cannot be started for that is not started, and the run goes on with those
that were: `cverif-worker-1` to `cverif-worker-M`, each with one function
at a time as always, so the results are those of a run with a lower `-j`.
It says so once on the standard error (`warning: only 2 of 8 verification
threads could be started`). A run that can start no worker has nothing to
verify with: it says that (`no verification thread could be started`),
writes no report and ends with status 2, as does one whose main thread has
no room for its stack.

The message of a stack that overflowed names the thread. The workers that
verify the functions are
`cverif-worker-1` to `cverif-worker-N` for `-j N`, and one thread has a
given name at a time: with `--progress`, the function a worker was
verifying is the one whose `start` line names that worker and has no
`done` line (see [output.md](output.md#progress-log)), and `--only` tries
it again alone. With more than one worker, the program's own definitions
of library routines (`memcpy` and the like) are compared with their
references on threads of their own, `cverif-library-N`, with the same
32 MiB, while the workers verify the first functions; those comparisons
have no lines in the progress log. The sources are preprocessed on
threads `cverif-reader-N`, each with the stack a thread has when none is
asked for (2 MiB, or what `RUST_MIN_STACK` says).

Under `--timeout`, workers start linked runtime routines first, in order of
increasing code size. These include helpers checked against a contract, such
as 64-bit division. With `--only`, the early queue covers named routines
and those reached through direct calls and tail jumps from the selected code.
Other dependencies discovered during verification, such as indirect calls,
are checked after the callers and can still hit the deadline.
With constant-time marks, workers also run the separate
timing checks that callers may need for memory and absolute-value routines.
Only the checks requested by the marks and actual dependencies enter the report.
Callers can then use those proofs even if the deadline cuts the run short.
When there are two queues, these early checks share the first queue's
deadline. If it interrupts a check the report needs, cverif tries that
check again after the application functions, using the remaining time.

Under `--timeout`, application functions start in order of increasing code size
(or of the time the cache recorded for them), so the deadline cuts the most
expensive work. Without `--timeout` the longest start first in each queue.

When both marked and unmarked application functions need verification,
`--timeout` puts marked functions and their copies in the first queue.
Without a deadline, the first queue also includes callers, callees,
functions whose addresses are taken and functions with copies or aliases.
This gives the callee checks the results they need to explain a mismatch.
The number of available slots is the smaller of the requested worker
count and the current memory allowance for concurrent proofs. With at
least two slots and callee checking enabled, cverif fills any empty slots
in the first queue with the longest independent functions. The remaining
functions can run alongside the callee checks. Otherwise all functions
start in the same queue.

Once the first queue finishes, workers begin the rounds of checks for
callees that receive secrets from marked functions.
Checks have priority. Idle workers can take functions from the second queue,
which holds every other function. The same pool of up to `-j` workers
handles the current round and the second queue. A worker can reuse memory
from either kind of job. The pool initially reserves half the available
slots for checks, rounding up. It counts only workers that actually started
and that fit in memory. For example, seven memory slots allow three
ordinary functions and four checks to run together, even with `-j 64`.
Once the planner counts the checks it can make ahead, ordinary functions can
use any slots left over. With one check left in the round and one to make
ahead, five ordinary functions can use the remaining slots. With room for
all 64 workers, the same two checks leave 62 workers free. If planning is
disabled or stops for the rest of a pass, only the current round needs
slots once any checks already running ahead have stopped. The pool still
keeps at least one slot between rounds. When the next round starts or the
planner finds more work, checks get those slots back as ordinary functions
finish.
A worker waiting for memory chooses its job once
memory is available, so a newly queued check takes priority. Jobs already in
progress keep running if the budget shrinks. With just one worker or memory
slot, no other function starts before the checks are over.

Under `--timeout`, this first part gets at most half of the time left when it starts. Each check
of a callee gets at most an eighth of what is left of that half. A check that
the clock cut short gets an eighth of that when a later round makes it again,
so that one slow function does not hold up every round. Late in a long run such
a share can be seconds, where the function has `--time-limit` of its own: so
once the rounds have settled, each check that its share cut short (its result
says so, see below) is made once more with the function's own time limit, and
the rounds go on with what it finds, such as the callees it gives secrets to.
A check given up for memory (see below) is not one the clock cut short: it says
`out of memory`, and a later round that makes it again gives it the time it
had, its share or the function's own limit, not the smaller share of a check
that the clock cut.
The first part's half of the time still bounds all of it. The second queue has
every worker once the first part is over, and all the time that is left. A
function it verified that the checks of callees also settled keeps the result
of those checks. The order of the report does not depend on the queues.

The first part's half can be over before the checks of callees have had the
time they are to have: before they start (the marked functions took it, or one
of them waited through it for memory and is verified in the second queue),
between two of their rounds, while one of them is made, or before a check that
its share cut short is made once more. Callees are then not checked for the
secrets a marked function gives them, in a run that may have most of its time
left. Once the second queue is over, the checks are made with the time the run
has left, after every function. The
checks that the first part made to their end are not made again: their results
are used, and the time goes to the others. A check that the clock cut in the
first part is made again; where it cannot be, or the clock cuts it again before
it has explored as much, the result it had stands. A function that had only
been checked as a callee is verified as a function first, like those of the
second queue, unless a worker of that queue had already done so.

If these checks end before the deadline, the report is the one a run with more
time gives. If the deadline cuts them, the report says what was checked and
what was not, as that of any run whose checks are cut (`constant time not
checked: no time left under --timeout`, see
[constant-time.md](constant-time.md#results)): what they established by then
is in it, a violation included, and the checks that the first part had made
count whenever the deadline comes.

The rounds of checks are a fixed point: each round is given what the checks
before it found (which functions are given which secrets, which of them leave
secrets in memory or return them, which words they write), and makes every
check that this changes; they end when a round changes nothing, and are made
once more from the start when the words that functions write are known. A round
is over when its slowest check is. Two things keep a slow check from holding up
the rest, with or without `--timeout`, and neither changes a result:

- A check is not made twice. A check is one function verified under what its
  round gives it, and it looks at little of that: what its own function is
  given, and what is known of the functions it calls. A later round that gives
  it the same in everything it looked at takes its result, where the check got
  to its end (not one that the clock cut or that was given up for memory).
- Checks are made ahead of their round. While a round waits, the threads it
  leaves idle make the checks that the next rounds will ask for, as far as the
  results so far tell what those rounds will give them. When its round comes, a
  check made ahead is taken under the same rule: only if the round gives it
  what it was started with in everything it looked at. Otherwise the round
  makes the check itself, as it always did; what was made ahead and is not
  asked for is stopped. So what a round waits for is what its results really
  depend on, and the checks of functions that do not call the slow one go on
  beside it. A check made ahead that its time limit cut short is the check of
  its round, cut as the round's own would be, where it had no less time than
  the round gives it: the round takes it as that, once, and does not spend the
  limit a second time to be cut again.

The checks of a round go first: one that finds every thread busy has the place
of a check made ahead, and so does one that finds as many checks in progress as
the memory of the run allows functions at once, where that is fewer than `-j`. A
check made ahead that was stopped counts until its thread has ended it, which
is where it next looks at its clock: nothing is started ahead in its place
meanwhile, and the check of the round does not wait for it. The two can
briefly overlap while the stopped check exits. Nothing is made ahead with
`-j 1` or once the deadline of the run is reached.

The planner accounts for the second queue even between jobs. With eight
workers and six memory slots, for example, the queues initially have three
slots each. If the planner finds just one check to make ahead while one
check is running, four slots are available for other functions. Once those
functions finish, all six slots are available for checks.

A check made ahead is work that nothing may come to need: its round makes the
check itself if it is not there. So memory goes to what the run needs. While
the run is short of memory under a limit (above ¾ L, see `--memory-limit`
below, or once an allocation has failed), nothing is started ahead, and a check
that is being made ahead stops by itself, unless a round waits for it by then:
it is then that round's check. That is before any function is asked to give its
verification up, and no function is asked while such a check has still to stop,
for a fifth of a second at most (a check stops where it looks at its clock, and
one that does not look for longer is not waited for). A check that was being
made ahead when memory ran short is not made ahead again in that pass of
rounds: its round makes it. One that is given up for memory all the same, as a
function is, is not verified a second time. (Up to 0.2.9 a check made ahead
went on while the memory in use rose to ⅞ L and was then asked like any
function, the one holding the most first, or went on while a check of the round
was asked; given up, it had a second turn, during which every other function in
progress was asked before it.)

The report is the same in every case: the rounds
are the same rounds, and only where the result of a check comes from differs.
Past the end of the time of the checks, a round takes nothing: a function whose
check was made ahead of a round that did not get its time is reported as not
checked. (With the environment variable `CVERIF_CT_AHEAD=0`, every round makes
all of its checks itself, as before 0.2.10.)

What this saves depends on the program. The checks of functions that do not
depend on a slow one no longer wait for it. A chain of checks that do depend on
each other is made one after the other, as it must be: a function, then the
callees it gives its secrets to, then the function again once what they do with
them is known.

To size `--timeout` for a program with constant-time marks, measure a run
with the same `-j` and memory limit. Set `CVERIF_TIMING=1` to see the elapsed
time of each round on standard error. With [`--progress`](output.md#progress-log),
the log shows how many checks the round needs and the longest previous check
or verification time among them (`expected_ms`). Subtract the `elapsed_ms`
values on consecutive `round` events to see how far apart their starts were.
Reused results can shorten a round, and waiting for workers can make it longer.
For example, eight checks that each need 10 seconds on two workers take about
40 seconds, even with `expected_ms` of 10000. The number of rounds depends on
what each round finds.

With two queues, allow for setup and then at least twice the time the first
queue and its rounds need. Check that this also covers the remaining functions
and final checks. Count work the queues do together only once. For example,
suppose setup takes 60 seconds, the first part takes 300 seconds and the rest
takes 90 seconds. With `--timeout 720`, the first part gets half of the 660
seconds left after setup, leaving it 30 seconds to spare. Allow extra time for
variation and retries, especially if a check hit its share of the time.
Without `--timeout`, each check has its own `--time-limit`.

A function that `--timeout` left no time to start is `BOUNDED` with
`time limit; not started: run deadline reached`, 0 paths and 0 ms, and the
summary counts these functions (also one that waited for memory until then,
whose detail goes on with `while the function waited for memory`). Nothing is
verified or cached for them. See
[constant-time.md](constant-time.md#results) for what their constant-time
claim says.

For application functions under `--timeout`, the verifier divides the remaining
time by the number of turns needed to finish the queue, counting functions
in progress. It counts the workers the system could start and applies the
current memory budget. If seven workers can run together and sixteen functions are waiting,
the first function gets up to a third of the time left. The verifier
recalculates each share as work finishes or memory becomes available.
Such a share can be much less than `--time-limit`. A result that the
share cut short, and not the function's own limit, names both: `time limit (a share of the
time left under --timeout: 18 s of the 1800 s of --time-limit); 0 paths proved; ...`. When
its queue is over, a function with such a result is verified once more, with its share of
what the run has left by then: its whole time limit, unless there are many of them. The
second result is the one reported, unless the clock cut that one short as well and it
explored less (the progress log has both). So a plain `time limit` means that the function
worked for its own time limit, or that the deadline of the run came; a function that needs
a minute is not reported like one that was tried for half an hour because the run was busy
when its turn came. These are the only decisions that depend on the clock, so the statuses,
paths and work of a run are the same whatever `-j` and however busy the machine,
unless one of them is reached: then every result the clock may have decided says
`time limit` in its detail, wherever the clock struck (a solver query it stopped as much as
the exploration), and the cache does not keep it. Library contract checks, including retries for aligned memory
blocks, also honor these limits, and a caller waits for a shared division proof no longer than the time it has left.
A proof or a difference found stands
however long it took. Discovery (`--discover`) also stops trying further candidates once
`--timeout` has passed; the functions it did not find then say so.
The terms a function's verification builds are capped as well (20 million term nodes,
counted at each one built): a function that reaches the cap is `BOUNDED` with `memory
limit` in its detail. Like the work limit it counts what is built, not the memory the
process has, so where it stops is the same on every machine; it is there so that one
function cannot take the machine's memory between two looks at its work.

When the process itself has no more memory (an allocation fails: the machine's
memory, or a limit such as `ulimit -d` or `ulimit -v`, is reached), the `cverif`
command first frees a reserve of address space it had set aside (48 MiB), and
the functions in progress go on in it: no function is given up for the first
allocation that fails, and they may all end in what the reserve gave. When an
allocation still has no memory, the verification of one function in progress is
given up to go on with the others: the one that holds the most memory, and,
if that was not enough, the one that holds the most of those left. Nothing else
decides which: not how many terms a function has built, not how long memory has
been short, and no function is given up because the reserve could not be set
aside again (a function that has just started holds nothing, and giving it up
would free nothing).
That function is `BOUNDED` with `out of memory` in its detail, which says that the
result is a limit of this run (with more memory, or fewer threads, it may end
otherwise); the cache does not keep it, the summary counts such functions, and
the report is written as usual. The memory a run needs grows with `-j` (each
thread verifies one function at a time), so a lower `-j` is the remedy.

The function that holds the most may be the one whose allocation has no memory,
and where the functions in progress run out of memory together every one of them
is: such a function cannot stop where it is, so its allocations are served from
a second reserve (16 MiB, kept for that alone) until it reaches the next point
where it can, and it is given up there like any other. Where no function can be
given up the process ends as any program out of memory does, with no report;
before that it names the functions it was verifying on the standard error. That
is so while the sources are read or the report is written, and where the only
functions left each wait for a block larger than the second reserve has room
for (the tables of a function grow in one piece: one that holds some hundred MB
may ask for more than that at once). A process that the system kills outright
for its memory (a cgroup limit, the kernel's out-of-memory killer) can say
nothing: there the progress log is what is left.

On Linux an allocation also fails when the process has as many memory mappings as
the kernel gives one (`vm.max_map_count`, 65530 by default on many systems),
whatever memory is free. Each time an allocation fails the `cverif` command looks
at that (the lines of `/proc/self/maps` against the limit), and where it is so,
everything that says `out of memory` says it too: the detail of the function
given up ends with `memory mappings exhausted (65532 of vm.max_map_count
65530), not memory` and the command that raises the limit, a warning at the
end of the run says the same, and so does a line written before the process
ends if it must. More memory or a lower `-j` do not help there; the limit is
raised as root (`sysctl -w vm.max_map_count=1048576`, and a file in
`/etc/sysctl.d/` to keep it across boots).

A run itself holds few mappings: some dozens, a few for each thread, and what
the allocator takes. With the GNU C library that is one for each arena of a thread
and each very large block (119 at 2.4 GB in a measured run). The build for the
`musl` targets (`x86_64-unknown-linux-musl` and the like) does not use its C
library's allocator, which gives every few blocks a mapping of their own (65530
at 15 GB, where such runs of versions up to 0.2.6 ended `out of memory` with
most of the memory free) and has one lock for all threads: there `cverif` takes
memory from the system in pieces of 32 MiB and serves every block of up to
8 MiB from them itself. It then holds one mapping for each 32 MiB in such
blocks at most and one for each larger block (78 at 2.4 GB in the same run), and
runs about as fast as the other build. A version up to 0.2.6 built for
`musl` needs the higher limit for a large image.

`--memory-limit <size>` (bytes, or a number with `K`, `M`, `G` or `T`, for
example `8G`) overrides the default. On Linux the default is the smallest
of 8 GiB, `memory.max` and `memory.high` of the process's control group
and its ancestors (cgroup v2), and the limits on address space and data
(`ulimit -v`, `ulimit -d`). Elsewhere the default is 8 GiB. The command
samples allocated bytes every few milliseconds. On Linux it also measures
anonymous memory, resident and swapped out (`RssAnon` and `VmSwap` in
`/proc/self/status`), and uses the larger measurement. Under
a limit of L (the margin, an eighth of L here, is at least 32 MB and at most a
third of L):

- the source files are read fewer at once: the first alone, and then one more
  starts only where the memory in use and the most a file took so far, counted
  for each file being read and for the new one, stay below ¾ L (without a limit
  up to eight are read at once, each thread holding one file's tokens);
- above ¾ L, no function's verification starts while another is in progress:
  fewer are in progress at once than `-j`, down to one, and the run takes longer
  instead of more memory. A warning says so when the sources as read already
  take that much. The checks of constant time that are being made ahead of
  their round stop there (see above, "The checks of a round go first"): nothing
  needs them yet;
- above ⅞ L, the verification of the function that holds the most memory is
  given up (if it holds an eighth of the margin or more, and less where more
  than eight functions are in progress: giving up a function that holds next to
  nothing frees nothing), then, every tenth of a second for as long as the
  memory in use stays above ⅞ L, the one that holds the most of those not asked
  yet. A function gives up where it looks: as it builds a term, at each step of
  a path, in the solver's search. One whose work does none of these for a while
  goes on that long, and the others are asked without waiting for it (versions
  up to 0.2.8 asked no other function until it had answered, and looked only as
  a term was built: a function that was in the solver when memory ran short
  left the others to take memory for as long as its search lasted, and a run
  went to three times its limit and more). A function given up so is
  verified once more, from the start, by the worker that has it, after the
  functions given up before it; during that second turn every other function in
  progress that holds enough to be asked is asked before it is, and it is
  spared for a second while one of them has still to answer, unless the memory
  in use is above L itself. It has its time limit from the start as
  well: neither the turn it was given up in nor the wait for the second one is
  taken from it. So functions that fit in the limit one at a
  time but not together are all verified, one after the other where they must
  be, and a function ends `BOUNDED` with `out of memory` only when its
  verification did not fit in what the limit left beside what the other
  functions in progress went on holding (those that hold too little to be
  asked, and one that did not answer). Such a result is one of the run, as
  above: the cache does not keep it and the summary counts it. When every
  interrupted attempt returns a result on retry, the command reports
  memory pressure in a note. A retry can still reach a time or work limit.
  If any attempt failed to return a result on retry, the out-of-memory
  warning includes the count of completed retries.
- with the GNU C library, and with the allocator of the build for the `musl`
  targets, memory the allocator holds free is given back to the
  system when the memory in use is above ¾ L and well above what is
  allocated. The parallel scheduler also asks for unused pages back when
  the process exceeds 4 GiB with over 1 GiB beyond its live allocations.

A run whose memory in use passes L all the same says so on the standard error
when it does, and again for each quarter of L it goes further: what is
allocated, what of the process is resident and swapped out, what the
verification of each function in progress holds (and whether it was asked to
give up and has not yet), and what none of them holds. The progress log has
the same on its lines while memory is short, and on each function's `done`
line what its verification held at most (see
[output.md](output.md#progress-log)), so a run that the system ends for its
memory leaves what held it. The warning at the end of a run in which functions
were given up also says so if one of them went on for a second or more after
it was asked.

What this does not promise is in [limits.md](limits.md#general) (the limit is
not a guarantee: the reading of the sources cannot be given up, and only this
process's memory is counted).

`--progress <file>` logs each function's start and completion as JSON lines
(`-` for standard error). Trials of candidate addresses for ambiguous symbols
appear first with `"phase":"resolve"`. Clone interface trials use
`"phase":"clone"` and rechecks of callers to resolve private calling
conventions use `"phase":"caller"`. Count only `done` events without a
`phase` field for function results. The `elapsed_ms` timestamp uses one monotonic clock
across workers and placements. If a run stops early, the log shows which
functions finished and which were still running. See the
[progress log format](output.md#progress-log).
(The symbolic summaries of machine code, those of unproved code with `-v` and
`--dump-binary`, have a short time budget of their own; they affect no status.)

`--max-paths` (default 2000) bounds the paths explored per function. Each
path also has a limit on undetermined branches (`--max-depth`, default 40)
and on executed source blocks and machine instructions (`--max-steps`,
default 20000). A long fixed-size loop can reach the step limit on a
single path. For example, `cverif --max-steps 90000 steps.o steps.c`
allows more steps while keeping the work and time limits in effect.

`--function-limits` changes the search limits for one function while keeping
the dependency analysis and coverage report for the whole run. For example,
this gives `draw` up to 120 steps per path and every other function up to
20000, with a five-second limit for each function.

```sh
cverif --max-steps 20000 --time-limit 5 \
    --function-limits draw:max-steps=120 --json report.json sample.o sample.c
```

Give one or more comma-separated settings after the function name, as in
`--function-limits draw:max-depth=10,work-limit=2400000`. The keys are
`max-steps`, `max-depth`, `max-paths`, `work-limit` and `time-limit` (seconds).
You can repeat the option, setting each key at most once per function.
Omitted limits inherit the global values regardless of argument order.
`--timeout` and `--memory-limit` still apply to the whole run.

Use the exact name of a single source definition selected for verification,
including the crate path for Rust where applicable. Unknown or ambiguous
names, aliases and names excluded by `--only` are errors. The option requires
source inputs and is unavailable with `--compare`. When you use it, the JSON
report includes the effective `limits` for each selected source function.
The cache accounts for these limits when deciding which results to reuse.

`--only <function>` (repeatable) selects the functions to verify. Each name
must match a function with code. Use the name shown in the report, including
the [crate path or exported name for Rust](rust.md#function-names-and-calling-conventions).
A compatible declaration bound to another definition as an alias selects
that definition. Consecutive assembly labels naming the same entry select
the same routine. Use the plain name to select all copies of a routine.
The ` @ address` suffix distinguishes the copies in the report. Inspection
with `--discover` or `--dump-binary` alone performs no verification, so
`--only` requires source inputs or `--compare`.

Selecting a caller together with all its callees can avoid trials of
unrelated duplicate symbols. This works when the selection forms an
isolated group of uniquely named functions and the source and binary
agree on their direct calls. Indirect calls, function addresses and
aliases can require the usual trials, visible in `--progress` as
`"phase":"resolve"`.

An unavailable function or a typo in any `--only` argument makes the selection
[incomplete](output.md#exit-status). For example, `--only next_count --only next_cout`
still verifies `next_count` and identifies the missing `next_cout`. A selected
function counts as a match even if its verification is bounded, inconclusive
or unsupported.

The functions marked constant time that `--only` leaves out are not checked,
unless a selected function gives them secrets. The summary says how many
there are (see [constant-time.md](constant-time.md#marked-functions-that-are-not-checked)).

## Certified answers

`--certify` (or the environment variable `CVERIF_CERTIFY=1`) has every UNSAT
answer of the SAT solver checked by an independent proof checker before a proof
may rely on it (see [Certification](how-it-works.md#certification)). A function whose proof
depends on an answer the checker rejects is reported `INCONCLUSIVE` with the
reason, and a loud message goes to standard error; it is never `PROVED` or
`EQUIVALENT`. The summary gains a line with what was checked and the time the
checker took:

```
certified:       578 UNSAT answers checked (22115 proof steps) in 7 ms (13.2% of 55 ms verifying)
```

Certification can take more CPU time and work units. Some range queries
go to the SAT solver in this mode, so a function that proves in an
ordinary run can reach its work limit with `--certify`. For example, the
[optimized MicroPython build](micropython.md#gcc-on-cortex-m4) proves
at 500,000 units in ordinary mode. The certified run uses 1,200,000.

## Keeping proofs between runs: `--cache`

`--cache DIR` stores each function's result in `DIR` and reuses it when nothing the result
can depend on has changed. The key covers the tool (version and the bytes of the executable),
every option that bears on a result, the program's types, the function's source and
everything it reaches in the source (callees, objects and their initialisers, string
literals; the whole program when it calls through a pointer), where each of these is bound
in the image, and the bytes of the image that the proof can read: all data, and the code of
every function reachable from this one (the whole image when the code computes a jump or
takes a code address). Only `PROVED`, `BOUNDED` and `UNSUPPORTED` results are stored, never a
result cut short by the time limit, a `MISMATCH` or an `INCONCLUSIVE`. A reused result is
marked `(cached)` in the report and `"cached": true` in the JSON. `--explain` and `--dump`
bypass the cache. So do `--certify`, the `no-snan` assumption and constant-time
obligations (functions marked constant time, on the command line or in a symbol table),
whose results the cache does not record: the run then says on standard error that the
cache is not used (`--progress` still keeps a stopped run's results).

An object file that refers to undefined weak symbols is verified once for each way the link
may leave them undefined (see [how it works](how-it-works.md#relocatable-objects-undefined-weak-symbols)).
Which of them a case leaves undefined is part of a key only for the functions and objects
the key reaches, so a function that has nothing to do with them is verified for the first
case and reused for the others, within one run as between runs.

The outcomes of the library contracts (whether the program's own `memcpy`, `memmove`,
`memset` or `strlen` is the library's) are kept as well, under a key that covers the tool,
the options and the whole source; so are those of the proofs that a routine of the image
meets a library contract (newlib's `memcpy`, see [how it works](how-it-works.md#memory-routines-proved-against-their-contracts)),
under a key that covers the tool, the options and the whole image. The cache also records how long each function took
(`DIR/costs`, by name): the next run starts the functions expected to take longest first,
so that one started last does not keep the others waiting. This changes only the order.

On the [MicroPython firmware](micropython.md) (`-Os`, `-j 8`), a second run takes 1.6 s instead of 18 s. The key
errs on the side of proving again: a change to any type, to any data byte of the image, or to
where any line of the source is (a line added anywhere, even a comment) invalidates every entry,
a change to a function invalidates every function that may reach it (on MicroPython, a
one-token change leaves about a fifth of the results reusable, since most functions call
through pointers and so depend on the whole program), and code that moves is proved again. `tests/cache.rs` checks that a
changed code byte, source token, callee, initialiser or option invalidates exactly the entries
it should, and that a damaged entry is not taken for a result.

The cache directory is trusted input. An entry is a plain file: whoever can write to the
directory can plant a `PROVED`, and the key is a fast hash, not a cryptographic one. Keep the
directory where only the verifying user writes, and do not share it with the party whose
binary is being checked.

## Functions that run in their caller's frame: `--caller-frame`

Under `-Os` a compiler may share code between functions so that one of them has no
prologue and runs in a frame its caller set up: its first instruction already loads and
stores at positive offsets from the stack pointer it was entered with
(`str r3, [sp, #100]`). cverif models every function as owning its frame and nothing
above its incoming stack arguments, so such a store is one into the caller's frame and
the function is a `MISMATCH` at 0 paths, whatever the source says.

`--caller-frame NAME:N` (N in decimal, or hex with `0x`; up to `0x10000`; may be
repeated), or the mark `caller-frame=N` after the name in a `--symbols` table, states
a fact cverif cannot see in the code:

> the `N` bytes at and above NAME's entry stack pointer belong to NAME for as long as it
> runs, and its caller does not read back what NAME leaves there.

With that statement those bytes are part of NAME's frame, exactly as its own stack is:

- what NAME reads there before writing it is unknown, a value of its own that equals
  nothing the source computes (C cannot name its caller's frame), so a body that uses
  what the caller left in a slot is a difference;
- what NAME writes there is its scratch, and its locals may be placed there; it is not
  compared at return;
- a store at offset `N` or above is still a store into the caller's frame, a difference.

Every result of NAME names the statement: `assumes: caller frame of N bytes for NAME`.
It is yours to check, for every way NAME is entered (by `bl`, or by a branch from the
function that owns the frame: the entry stack pointer is the one at the first
instruction either way, and is 8-byte aligned as at any call, see
[How it works](how-it-works.md)). NAME must return as a function does, to the link
register with the stack pointer it was entered with.

The other reading, that the region is the caller's memory and every store into it an
effect the result must compare, would need the source to say what the caller keeps
there, which C cannot. So the statement is the one the source can be checked under,
and it is made only where you give it.

A caller does not rest on the statement: a call to NAME is never compared as a call
(as a function verified on its own would be), its code is followed instead and runs in
the caller's own frame under the caller's rules, so its stores must land in the
caller's frame and the caller's result assumes nothing about NAME's frame.

Only the frame is declared for now. Values the frame's owner leaves in registers for
NAME (live-in registers) are not: a body that reads a register the calling convention
does not pass is compared against the source as it is. A later mark will extend the
same line (`caller-frame=0x2d4 live-in=r4,r6`); until then such a word is refused as an
unknown mark rather than ignored.

## Other options

- `-fshort-enums` / `-fno-short-enums`: enumerated types take the smallest type that fits,
  or are at least `int` (default: what the ELF file records).  Either way, an enumeration
  with a value that doesn't fit 32 bits is a 64-bit type, as in GCC, and then its constants
  have its type (GCC 13 and later, clang; with GCC before 13 a constant that fits `int`
  stays `int`).
- `--list-unsupported` summarises why functions are `UNSUPPORTED`, grouped by reason.
- `--explain-flags` shows the evidence behind every compiler flag the report detects.

## Option index

| Option | Where |
|---|---|
| `-I`, `-D`, `-U`, `-include`, `-v` | [Inputs](#inputs) |
| `--base`, `--load`, `--symbols`, `--map`, `--static-base`, `--mmio` | [Inputs](#inputs) |
| `--compile-commands` | [Per-file options](#per-file-options---compile-commands) |
| `-std=`, `-ffreestanding`, `-fhosted`, `-ftrivial-auto-var-init=`, `-ffp-contract=`, `-mcmse`, `--compiler`, `--options` | [The standard and the predefined macros](#the-standard-and-the-predefined-macros-of-each-unit) |
| `-ffile-prefix-map`, `-fmacro-prefix-map` | [File names](#file-names) |
| `--data` | [Raw images](#raw-images-bytes-no-symbol-covers) |
| `--unknown` | [Raw images](#raw-images-memory-whose-contents-may-change) |
| `--cpu`, `--fpu`, `--unalign-trp-clear` | [The core](#the-core) |
| `-j`, `--work-limit`, `--library-work-limit`, `--time-limit`, `--timeout`, `--memory-limit`, `--max-paths`, `--max-depth`, `--max-steps`, `--function-limits`, `--only` | [Speed and limits](#speed-and-limits) |
| `--certify` | [Certified answers](#certified-answers) |
| `--cache` | [`--cache`](#keeping-proofs-between-runs---cache) |
| `-fshort-enums`, `-fno-short-enums`, `--list-unsupported`, `--explain-flags` | [Other options](#other-options) |
| `--lcov`, `--drcov`, `--json` | [output.md: Coverage output](output.md#coverage-output) |
| `--progress` | [output.md: Progress log](output.md#progress-log) |
| `--explain`, `--dump`, `--dump-all`, `--dump-binary`, `--full` | [output.md: symbolic representation](output.md#looking-at-the-symbolic-representation) |
| `--assume`, `--no-assume` | [compare.md](compare.md) (all names), [floating-point.md](floating-point.md) (`no-snan`), [assembly.md](assembly.md#initializing-an-inactive-process-stack) (`privileged-msp`) |
| `--compare`, `--old-*`, `--new-*`, `--old-root`, `--new-root`, `--old-source`, `--new-source` | [compare.md](compare.md) |
| `--discover`, `--vectors`, `--no-vectors`, `--emit-symbols` | [discovery.md](discovery.md) |
| `--constant-time`, `--secret`, `--no-ct-callees` | [constant-time.md](constant-time.md) |
| `--no-modular` | [micropython.md](micropython.md#what-the-numbers-say) |
| `--no-merge`, `--merge-only` | [Conditionals that join again](how-it-works.md#conditionals-that-join-again) |
| `--no-joins` | [Cutting a function](how-it-works.md#cutting-a-function-where-its-paths-join) |
| `--standard-aliasing`, `-fno-strict-aliasing` | [Strict aliasing](how-it-works.md#strict-aliasing) |
| `--strict-stack` | [Hazards](how-it-works.md#hazards-accesses-below-the-stack-pointer) |
| `--caller-frame` | [Functions that run in their caller's frame](#functions-that-run-in-their-callers-frame---caller-frame) |
