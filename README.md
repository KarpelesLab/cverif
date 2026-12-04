# cverif

[![CI](https://github.com/KarpelesLab/cverif/actions/workflows/ci.yml/badge.svg)](https://github.com/KarpelesLab/cverif/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/cverif.svg)](https://crates.io/crates/cverif)
[![docs.rs](https://img.shields.io/docsrs/cverif)](https://docs.rs/cverif)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

cverif checks the work of a C compiler. Given a C source tree and a compiled
binary, it **proves** that the machine code computes exactly what the source
says — for every input, not for a sample of inputs — and reports how much of
the source and of the binary the proofs cover.

It answers two questions at once:

- *Did the compiler do its job?* A miscompilation shows up as a function whose
  machine code provably differs from the source, with a concrete input that
  demonstrates the difference.
- *Is this binary really built from this source?* Code in the binary that no
  proof reaches (a patched function, an added trigger value, a changed table)
  lowers the binary coverage or is reported as a mismatch.

cverif does not contain or invoke a compiler and does not trust one. The first
supported target is ARM Thumb (Cortex-M0/M0+/M3/M4/M7/M33/M35P), as produced by GCC
(`arm-none-eabi-gcc -mthumb`) or clang (`--target=arm*-none-eabi`), including
position-independent code built with `-fropi` and `-frwpi`, and floating-point code
for software floating point or for the floating-point units of the Cortex-M4F, M7 and M33
(`-mfpu=fpv4-sp-d16`, `fpv5-d16`, `fpv5-sp-d16`) with either calling convention
(`-mfloat-abi=hard` or `softfp`).

```
$ arm-none-eabi-gcc -mthumb -mcpu=cortex-m3 -O2 -c control.c
$ cverif control.o control.c
PROVED       nested            28 bytes     7 paths       0 ms
PROVED       ternary_chain     28 bytes     4 paths       0 ms
PROVED       goto_cleanup      18 bytes     3 paths       0 ms
PROVED       classify          20 bytes     7 paths       0 ms
PROVED       dense_switch      50 bytes     8 paths       0 ms
PROVED       sum_to_10          4 bytes     1 paths       0 ms
PROVED       sum_squares_8     12 bytes     1 paths       0 ms
PROVED       popcount8         20 bytes     9 paths       1 ms
PROVED       first_set         30 bytes    33 paths       8 ms
PROVED       digits            32 bytes    10 paths      23 ms
BOUNDED      sum_n             24 bytes    40 paths      62 ms  loop bound (40 branches per path); 40 paths proved
BOUNDED      gcd               24 bytes     6 paths    7466 ms  time limit; 6 paths proved

functions:       10 proved, 2 bounded, 0 mismatched, 0 inconclusive, 0 unsupported
source coverage: 100.0%  (71 of 71 statements and branches proved)
binary coverage:  99.0%  (287 of 290 code bytes proved)
initialised data: 0 objects compared, 0 differ
compiler:        GCC: (Gentoo 16.2.1_p20260926 p1) 16.2.1 20260926
optimisation:    -O2 (70%)
score:           99.5 / 100
verdict:         no difference found
```

A binary built from a source with one extra line — `if (key == 0x5ec2e7u) return 1;` —
is rejected, and the counterexample is the trigger value itself:

```
MISMATCH     m_backdoor     28 bytes     2 paths       0 ms  return value: source gives 0x0, binary gives 0x1 for r0=0x5ec2e7 r1=0xfffff000
...
score:           0.0 / 100
verdict:         MISMATCH - the binary does not match the source
```

## Usage

```
cverif [OPTIONS] <BINARY> <SOURCE>...
```

`<BINARY>` is an ELF file with symbols — a relocatable object or a linked
executable — or a memory image without symbols: a raw binary (placed with
`--base <hex>`), Intel HEX or Motorola S-records (recognised by content;
`--load <file>@<hex>` adds further pieces). An image without symbols needs
`--symbols <file>`, which may be repeated and takes `nm` output (BSD, POSIX or
SysV format, sizes optional) and GNU ld link maps (`-Map`). A map also works
alongside an ELF file, and gives binary coverage per object file, with
library code that has no source counted as unverified. An `nm` table may also
carry constant-time marks after its names, for an ELF file as well (see
[Constant-time code](#constant-time-code)).

In a linked image, `.data` is compared where its initial values are stored
(the load address), the vector table is compared as the array of function
addresses it is in the source, and symbols defined by the linker script are
constants. Static functions and objects with the same name in several source
files are told apart by the file the symbol belongs to (ELF `FILE` symbols, or
the object named in the map; build with `-ffunction-sections -fdata-sections`
for a map to name statics at all). With a bare `nm` listing, objects are told
apart by their initial contents and functions by proving which candidate is
which; what stays ambiguous is reported as `UNSUPPORTED`, never guessed.
String literals are compared by content: a pointer to a literal is correct if
it points to read-only bytes equal to the literal, wherever the linker put
or merged them.
`<SOURCE>` is any number of C files or directories. `-I`, `-D`, `-U` and
`-include` work as they do for a compiler. `-v` lists the source lines and binary functions that no
proof covers. For linked or raw code built with `-frwpi`, give the data base address the
firmware loads into r9 with `--static-base <hex>` (relocatable objects need
nothing). `--mmio <start>-<end>` (hex, repeatable) names the address ranges of
memory-mapped peripherals, where the binary may access memory only as the
source does; the default is `40000000-5fffffff` and `e0000000-ffffffff`.
`--assume no-snan` takes signalling-NaN inputs to be outside the contract (see the
floating-point section; off by default, and printed on the `assumptions:` line and in the
JSON `assumptions` member when on).
`cverif --help` shows the remaining options.

**Per-file options: `--compile-commands`.** A build whose files are compiled
with different flags is described by its compilation database
(`compile_commands.json`, as CMake, Meson or Bear write it):
`cverif BINARY --compile-commands compile_commands.json` takes every C file it
lists as a source (and `.s`/`.S` files as assembly sources) and reads each one
with its own command line: `-I`, `-isystem`, `-iquote`, `-idirafter`, `-D` and
`-U` (in order), `-include`, `-imacros`, `-std=`, `-ansi`, `-ffreestanding` and
`@file` response files, relative names taken from the entry's directory (so
`__FILE__` is the name the compiler was given). All of them are verified in one
run, so a call from one unit to another is a call to code with a source. The
options given to cverif itself apply to every file and come after the
file's own: `-I` directories are searched last (the toolchain's include
directories go there), and `-D`/`-U` override. The database may be combined
with sources on the command line, which are read with cverif's options only.

**The standard and the predefined macros of each unit.** The compiler's
predefined macros are derived from what the image records about its build (see
the MicroPython section below). GCC's debug information also records, per
compile unit, the options of that unit (`DW_AT_producer`: `GNU C99 ... -std=c99
-O2`): a source file whose compile unit is found there by its name is read with
that unit's `-std` (`__STDC_VERSION__`, `__STRICT_ANSI__`), optimisation
(`__OPTIMIZE__`) and `-ffreestanding`, so a library built `-std=c99` and the rest
built `-std=gnu11` are each read as they were compiled. A file whose unit is not
found (or several units of that name record different options) is read with the
image-wide values. `__STDC_HOSTED__` is 1 unless the records say
`-ffreestanding`, as GCC's default; an image that records nothing (no debug
information, a raw image) is read as hosted. `-std=<std>`, `-ffreestanding` and
`-fhosted` given to cverif replace what the image records, for every file (a
compilation database's own `-std=` still comes first); `-D` overrides everything.
`__FILE__`, `__FILE_NAME__` (when the recorded compiler has it: GCC 12, clang 9),
`__BASE_FILE__`, `__INCLUDE_LEVEL__`, `__LINE__` and `__COUNTER__` are what the
compiler gives; `__DATE__`, `__TIME__` and `__TIMESTAMP__` are not known and stay
undefined (a function that uses them is `UNSUPPORTED`).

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

A raw image whose only description is a symbol table (no link map) does not
say where its code ends, so nothing in it is taken to be data on trust: every
byte no symbol covers counts as unproved unless something accounts for it — a
proved path executes or reads it, it is the initial value of a source object
that was compared, or it is alignment fill. The summary gives the number of
such bytes and `-v` lists them. `--data <start>-<end>` (hex, repeatable)
declares a range to be data; it is then left out of the total and listed as
*declared*, with the number of bytes that rest on that declaration alone.
When the table itself is missing or not to be trusted, see
[Images without a usable symbol table](#images-without-a-usable-symbol-table).
### The core

Machine code is verified for the core it runs on: an instruction that core does not
have faults there (UsageFault UNDEFINSTR, NOCP for the floating-point unit, HardFault on
ARMv6-M), so cverif executes it as a trap, like a `udf`. A path through it is then a
`MISMATCH` unless the source traps at the same point, however right the result the
instruction would compute on a larger core. Concretely: Thumb-2 (any 32-bit instruction but
`bl`, `mrs`, `msr` and the barriers) and `cbz`/`cbnz`/`it` on ARMv6-M (Cortex-M0, M0+); all
of Thumb-2 but `b.w`, `movw`/`movt`, `sdiv`/`udiv` and the exclusives on ARMv8-M Baseline
(Cortex-M23); the DSP extension (`smulbb`, `smlad`, `sxtah`, `sadd16`, `qadd`, `ssat16`,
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

### Coverage output

Three optional files describe exactly what the proofs cover:

| Option | Format | Contents |
|---|---|---|
| `--lcov <file>` | LCOV tracefile | Source side, for `genhtml`, CI coverage services and editor plugins. A line is hit only when every statement and branch condition on it lies on a proved path; lines with several coverage points also get one branch record per point. |
| `--drcov <file>` | drcov (version 2) | Binary side, for disassembler coverage plugins: one block per proved address range. |
| `--json <file>` | cverif's own | Everything: per-function status and counterexample, source line ranges (`proved` / `partial` / `unproved`), binary address ranges (`proved` / `unproved` / `padding`) with section, enclosing function and offsets, and the data comparison. |

For a relocatable object, addresses are positions in cverif's own layout of the
sections; use the section and symbol offsets in the JSON instead. For a linked
ELF or a raw binary they are the real addresses.

#### What the two coverage figures count

*Source coverage* is the share of statements and branch conditions that lie on
a proved path, with each **definition counted once**: a `static inline`
function in a header is one function, however many translation units include
it, and is proved where any copy of it is. A definition is in the total when
it has code in the image: under its own symbol, or inlined into a function
that has (found through the calls in the source, also across several inlined
levels; its statements are then proved through its callers). Left out, and
listed instead:

- functions with **no code in the image** (no symbol, nothing with code calls
  them: unused header helpers, functions the linker discarded). The summary
  gives their number and their statements (`not in binary:`), `-v` and the
  JSON (`"source_functions_not_in_binary"`, `"source_points_not_in_binary"`)
  the names;
- statements that **a constant condition rules out** inside functions that do
  have code (`if (FEATURE) ...` with the feature configured to 0, the other
  arm of `if (1)`): no code exists for them. The summary counts them, `-v`
  and `"source_no_code"` list them. A statement that is unreachable for any
  other reason stays in the total as unproved.

*Binary coverage* is the share of the bytes of the executable sections that
are accounted for: instructions on a proved path, literal pools and tables a
proved path reads, and **constants among the code** that equal what the source
says (the initial value of a `const` object or a string literal, where the
linker script puts read-only data in the text section; the summary says how
many, `"constants"` in the JSON). Not counted at all: fill between functions,
the halfword of fill that aligns a literal pool inside a proved function (any
other fill inside a function is code, proved or not), a lone zero byte that aligns a constant, and
ranges set aside as data on somebody's word. Everything else is unproved and
appears in the JSON with its section, function and offset. 100% on both sides
therefore means: every statement that has code is on a proved path, and every
byte of the code sections is proved code, a proved constant, or padding.

The exit status is 0 when no difference was found, 1 when the binary provably
differs from the source, and 2 for usage or input errors.

### Looking at the symbolic representation

cverif compares *terms*: for every path, what the source computes and what the machine
code computes, as expressions over the function's inputs. Three options show them.

`--explain` (every function that is not PROVED) or `--explain=<function>` says what was
compared, on which path, what each side is and where the two differ, and gives the
counterexample with the value of each side:

```
== MISMATCH m_add: return value: source gives 0x1, binary gives 0xffffffff for r1=0x1 ==
  compared:  return value
  at:        source mutants.c:27, binary 0x10002 <m_add+0x2>
  path:      every input (no branch decision)
  assuming:  the source has no undefined behaviour, that is
    - !((bit31(a) != t1) && (t1 != bit31(b)))
  where:
    t1 = bit31(a + b)  = false
  source:    a + b  = 1
  binary:    a - b  = 0xffffffff (-1)
  differ in: a + ⟦1⟧
    ⟦1⟧ source: b   = 1
        binary: -b  = 0xffffffff (-1)
  counterexample:
    a = 0  (r0)
    b = 1  (r1)
```

For INCONCLUSIVE and BOUNDED results the same block names the goal that was left
undecided, both terms, and the limit that stopped the proof (and whether a proof by
induction over the loop was attempted, with the obstacle it met). `--explain` and `-v` also print the text of
every unproved source line and a disassembly of every unproved range of machine code,
with its symbolic summary when the range is a whole function.

`--dump <function>` (verifies only that function) and `--dump-all` print, for every
path, its condition (with the source line or the instruction that decided each branch)
and what each side does: stores to memory, external calls with their arguments,
accesses to volatile objects, the value returned.

```
== m_call at 0x1003c: PROVED ==
  path 1 of 1: proved
    when:   always
    source: mutants.c:70
      call #1 ext_a(x + 1) → ret(ext_a #1)
      return  ret(ext_a #1)
    binary: 0x1003c-0x10046
      call #1 ext_a(r0 = x + 1)
      return  r0 = ret(ext_a #1)
```

`--dump-binary <symbol | address | start-end>` needs no source: it disassembles the
code and executes it symbolically with every register and all of memory unknown. Calls
that leave the range are events whose results are fresh unknowns; a summary that does
not cover every path says so.

```
$ cverif firmware.elf --dump-binary m_cmp
m_cmp: 0x10004-0x10010 (12 bytes)
  <m_cmp>:
     10004:  2302       movs r3, #2
     10006:  4288       cmp r0, r1
     10008:  dc00       bgt 0x1000c  ; <m_cmp+0x8>
     ...
  symbolic summary: 2 paths (inputs: r0-r12, sp0, lr0 and memory at entry)
  path 1 of 2: returns
    when:   r1 <s r0  [binary 0x10008 <m_cmp+0x4>]
    binary: 0x10004-0x1000a 0x1000c-0x10010
      return  r0 = 2
  ...
```

How to read the terms: C operators, with `<s`, `>=s`, `/s`, `%s`, `>>s` for the signed
variants; `(u8)x` / `(s32)(s8)x` for truncation and extension; `bit31(x)`,
`bits15_8(x)` for bit ranges. Parameters appear under their names (the register is
shown in the counterexample), addresses through the symbol table (`table[i & 7]`,
`&g_counter`, `"hello"[i % 5]`, `sp0[-8]` for the stack slot 8 bytes below the entry
stack pointer), other memory as `*(u32 *)(p + 4)`. `ret(f #2)` is the result of the
second external call, `x{after call #2 to f}` memory as that call left it,
`uninit(...)` memory nothing has written. A sub-term used more than once is named
(`t1 = ...`) and shown once; large terms are cut with `…` unless `--full` is given.

The JSON report carries the same explanation for every function that is not proved, as
an `"explanation"` member of its entry in `"functions"` (absent for proved and
unsupported functions; the report's `"version"` is unchanged since nothing else moved):

| Member | Contents |
|---|---|
| `outcome` | `mismatch`, `inconclusive` or `bounded` |
| `goal` | what kind of thing was compared: `return_value`, `memory`, `argument`, `call_target`, `register`, `volatile`, `call_sequence`, `limit` (bounded), `other` |
| `what`, `reason` | the goal and the result in words (`reason` is the limit's name when bounded) |
| `induction_attempted` | bounded only: whether a proof by induction was tried |
| `induction`, `induction_detail` | bounded only: why no proof by induction was found. `induction` is one of `not-attempted`, `no-source-loop` (there is no loop in the function or in what it calls), `callee-loop` (the function has none of its own and no loop of a callee could be cut: the binary calls it, or the call cannot be resumed), `no-looping-path`, `no-cut-pair`, `base-failed`, `step-failed`, `no-relation`, `body-too-large`, `budget`, `exposed-local`, `dynamic-object`, `events` (the two sides do not reach the loop head with the same calls made), `unsupported-shape`; the detail names the phase and the cut address of the attempt that got furthest |
| `location` | `file`, `line` of the last source statement and `address` of the last instruction executed |
| `address` | for `memory`: the address compared, as a term (see below) |
| `path` | the path condition: one object per entry with `side` (`precondition`, `source`, `binary`, `comparison`), `condition` (text), `node`, and `file`/`line` or `address` of the branch that decided it |
| `assumptions` | terms the proof may assume because the source would otherwise have undefined behaviour |
| `source`, `binary` | the two terms compared (absent when the difference is not between two values, e.g. a different call) |
| `diff` | `skeleton` (the common structure with numbered holes) and `holes`: `label`, `source`, `binary` text and, under a counterexample, `source_value`, `binary_value` |
| `lets` | shared sub-terms: `name`, `text`, `node`, `value` |
| `counterexample` | mismatch only: `inputs` (`name`, `symbol` — the register or internal symbol —, `value`, `width`) and `memory` (`snapshot`, `address`, `bytes`, `symbol`) |
| `nodes` | the terms as a graph, each node once |

A term is `{"text": ..., "node": id, "value": ...}`. `nodes` lists every node with its
`id`, `op`, `width` and `value`; operands are `args` (ids of earlier nodes). `op` is one
of `const` (`const`), `sym` (`name`, `label`), `sum` (`terms`: `coef`/`node` pairs, and
`const`: the linear form Σ coef·node + const), `mul`, `udiv`, `sdiv`, `and`, `or`,
`xor`, `not`, `shl`, `lshr`, `ashr`, `eq`, `ult`, `slt`, `ite`, `extract` (`low_bit`),
`zext`, `sext`, `concat` (high, low), `load` (`snapshot`; the argument is the address),
`clz`, and the floating-point operations (`fadd`, `fmul`, ...). All bit-vector values
are hexadecimal strings (`"0x1f"`), since they may exceed what a JSON number holds.
Explanations keep at most 4000 nodes; what is cut off is a `sym` named `…`.

### Speed and limits

Functions are verified independently and in parallel (`-j N`, default one per
CPU). Each function has an effort budget, `--work-limit`, counted in work units
(terms built plus thousands of solver propagations) rather than seconds, so
the same input gives the same statuses on a fast machine, a slow one and a
loaded one. A function that exhausts it is reported `BOUNDED` with the paths
proved so far. `--time-limit` (per function) and `--timeout` (whole run) are
wall-clock safety nets on top.

### Certified answers

`--certify` (or the environment variable `CVERIF_CERTIFY=1`) has every UNSAT
answer of the SAT solver checked by an independent proof checker before a proof
may rely on it (see [How it works](#how-it-works)). A function whose proof
depends on an answer the checker rejects is reported `INCONCLUSIVE` with the
reason, and a loud message goes to standard error; it is never `PROVED` or
`EQUIVALENT`. The summary gains a line with what was checked and the time the
checker took:

```
certified:       578 UNSAT answers checked (22115 proof steps) in 7 ms (13.2% of 55 ms verifying)
```

The cost is CPU time, not the outcome: the work budget counts the same units with
and without certification, so the statuses are the same. Over the test suites
`e2e`, `realworld`, `loops`, `bindiff` and `float`, certification adds about 12%
CPU time (2% to 19% per suite), split between writing the proof in the solver
and checking it; the worst single function seen, a path-heavy loop whose queries
are decided in throw-away solvers, takes about 20% more.

### Keeping proofs between runs: `--cache`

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
bypass the cache.

On the MicroPython firmware below, a second run takes 8 s instead of 57 s (`-j 4`). The key
errs on the side of proving again: a change to any type, or to any data byte of the image,
invalidates every entry, and code that moves is proved again. `tests/cache.rs` checks that a
changed code byte, source token, callee, initialiser or option invalidates exactly the entries
it should, and that a damaged entry is not taken for a result.

The cache directory is trusted input. An entry is a plain file: whoever can write to the
directory can plant a `PROVED`, and the key is a fast hash, not a cryptographic one. Keep the
directory where only the verifying user writes, and do not share it with the party whose
binary is being checked.

## Comparing two binaries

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
`--new-` they apply to one.  Each image runs on its own core (see *The core*): the same code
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
initialised data differs, 2 on errors.

**Two address spaces.**  The images lay their data out differently.  The new code runs in the
address space of the old: the address of each of its data accesses is translated by symbol
(`g + 4` there is `g + 4` here; statics of the same name are told apart by their file, or
paired in address order), read-only data only it has (literal pools, strings, tables whose
contents changed) is read from a window of its own, and pointers it reads from its constant
tables are followed one value at a time.  Pointer *values* (results, arguments, stored words)
are equal when they designate the same symbol and offset, the same function, or constant
strings with the same contents.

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
| `no-snan` | off | floating-point values that enter from outside are not signalling NaNs (see the floating-point section); applies to both images and to their source checks, and is the one assumption that also works outside `--compare` |

The model itself assumes, always: results in r0/r1 (or s0-s7) and nothing observable in r2,
r3, r12, s8-s15 and the flags; floating-point code runs with the default FPSCR (see below); pointers received from the caller do not point into the callee's own frame;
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

#### Reviewing a patch, and a source per image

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

## Images without a usable symbol table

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
`__gnu_thumb1_case_*` helpers, which are recognised by what they do, jumps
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
addresses under which the proofs of the functions using them succeed. The
report lists source functions that were matched, those not found (`-v`: with
the result of the best attempt) and functions of the binary without source.

A raw image records no core: name it with `--cpu` (see [The core](#the-core))
when its code goes beyond ARMv6-M. Discovery finds such code without it, but
the proofs that name functions and the verification that follows leave every
function that uses Thumb-2 `UNSUPPORTED`.

On the firmware corpus without any symbols (`tests/discover.rs`, six builds,
gcc and clang, `-Os` and `-O2`) every byte called code is code, 95–96% of the
functions and 98% of the instruction bytes are found from the vector table
alone, and 13–16 of the 28 source functions are named by a full proof, 2–3 more
as bounded matches and 2 by the vector table (several of the rest are inlined
everywhere and have no code of their own).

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
- RAM contents are not known for a raw image: an object in `.data` is located
  by the address the code uses, its initial values (stored somewhere in flash)
  are not compared unless the table names it. With `-frwpi` the static base
  must still be given (`--static-base`).
- Function-local statics and file-local functions of the same name are written
  to the emitted table under their plain name; read back as an ordinary table
  they are told apart as for any `nm` listing.
- Thumb only; an image that mixes in other code or holds a compressed second
  stage shows it as `unknown`.

### Discovery at the scale of a firmware

On a stripped image of some hundreds of functions, naming by proof alone would try every
source function at every address. `--discover` narrows the candidates first, and says for
each name how it was obtained:

- function pointers in constant tables reached from code are entry points (the MicroPython
  image: 642 of 643 function starts found, 2 of them not functions, in 0.2 s);
- constant objects of the source are located in the image by their contents; a function
  pointer in a located object names the function it points to (`by-data`, not a proof);
- a function already named tells where its callees are (`by-calls`, not a proof);
- each candidate is then compared with the source. `proved` means proved equivalent with
  every callee it relies on proved as well; `conditional` means proved given the names of
  its callees, some of which are not proved; `bounded` means no difference on the paths
  explored within the budget.

Only `proved` is a proof, and a proof says what code does, not what it was called. Three
kinds of match are therefore not given as names by proof: `weak`, a source function that
returns nothing, calls nothing and assigns nothing (any code without effects fits it; no
address is named after it); `ambiguous`, a function proved at an address where another one
is proved too, or at several addresses (functions that behave alike, or folded by the
linker: all the names are listed); and an unproved match at an address where another
function is proved, which is dropped.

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

Measured on the stripped MicroPython image (`-j 4`, about 280 s): 412 functions named, 408
of them correctly; about 60 `proved` (none wrong), 150 `conditional`, 100 `bounded`, 65
`by-data`, 30 `by-calls`, 5 `ambiguous`. Two names were taken back; verification with the
table then gives 311 proved and no mismatch. The conditional names rest on 109 others, most
often `mp_map_lookup` (bounded; 18 rest on it) and `mp_printf` (conditional; 13). The wrong
names that remain are `bounded` or `ambiguous` ones (`arg_looks_numeric` is the same code as
`arg_looks_integer` in this configuration). No linker symbol is inferred on this image: its
start-up code is assembly. On the small firmware of the tests `_estack` is inferred from the
vector table; `_sdata`, `_edata`, `_sbss`, `_ebss` and `_sidata` are not, because the
start-up function that uses them is only bounded on a raw image ("path limit; 0 paths
proved"), also when the five are given with `--symbols`, while it is proved with the ELF
file. That difference is not understood yet.

## Trying it on real firmware: MicroPython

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

The two coverage columns count what
[the coverage section](#what-the-two-coverage-figures-count) says. In the
linked GCC images about 12 KB of the proved bytes are constants in the text
section (the parser's tables, the qstr pool, module dictionaries, string
literals) that equal the source's; an object file keeps those in sections of
their own, which is why the clang row has none. Counted the way earlier
versions did (every copy of a header's inline functions, functions without
code, and data in the text section as unproved code) the first row read 16.5%
of the source and 62.6% of the bytes for the same proofs.

Merging conditionals (see "Conditionals that join again") is on in these runs,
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
into a local, see the limits). Two things clang does shaped how the source is
read:

- **Strict aliasing.** clang moves a store past a load or another store when
  the two go through incompatible types (a counter and a pointer; members of
  unrelated structure types). By the letter of C that is not always allowed:
  allocated storage takes the type of the last store, so storing a `float`
  where an `int` was just read is defined, and the two may be the same
  memory. GCC and clang do not track that; under `-fstrict-aliasing` (the
  default from `-O2` and `-Os`) *accesses through incompatible types, one of
  them a store, never overlap*. cverif reads the source the same way by
  default, in two tiers:
  1. what C11 6.5p6-7 states (a declared object has its declared type; memory
     is not read with a type incompatible with the one it was last stored
     with; character types, unions and compatible types excepted) is assumed
     like any other "no undefined behaviour" condition;
  2. the rest of the compilers' model (store after load, store after store,
     structures of unrelated types are distinct objects, and members of two
     structure types are told apart by the structure types even when the
     members themselves have the same type or a character type; a load and a
     store of two members of *one* structure type that share no byte, one of
     them of a character type, are apart too, since two
     structures of a type coincide or do not overlap, which is why
     `g.b = p->v; g.c = p->v;` reads `p->v` once) is tried last, never
     on a path where the source provably accesses one object with both
     types, and every result that needed it says `(assuming strict-aliasing)`
     (`"assumes"` in the JSON, and a count in the summary).

  A binary that exchanges accesses of the *same* type, of a character type,
  or of members of one union differs in every mode. `--standard-aliasing`
  keeps tier 1 only (a correct clang build may then be reported as different),
  and `-fno-strict-aliasing`, for code built with that option, assumes nothing
  about types. A program that declares any type `may_alias` gets no
  type-based assumption about distinct lvalue types.
- **Internal functions fitted to their callers.** A `static` function whose
  address is never taken can only be entered from the calls in its translation
  unit, and clang compiles it for those: `flags & 2` becomes `flags >= 2` when
  every caller passes 0 to 3, an argument the function ignores is not passed,
  a result no caller uses is not computed. Such a function is verified for
  the values its callers pass (constants, the length of an array
  `sizeof a / sizeof a[0]` among them, also handed on through other such
  functions), reported as `PROVED (for flags in 0..3: all callers)`; where the
  values are too many to list but every call passes a constant or a value of a
  narrower unsigned type (a `uint8_t` member, a `bool`), for the bound that
  gives, `PROVED (for n < 256: all callers)`: GCC tests such a parameter with
  `n != 0` where the source says `n > 0`; its
  result is not compared when every call is an expression statement (the
  binary's callers then get an unknown value where the result would be); and
  when it still differs on its own it is verified again through its callers
  with its code followed on both sides (`as called from ...`). This is sound
  because each caller is itself verified to pass what the source passes, and
  nothing else can reach the function: the function's line therefore lists its
  callers among what it rests on (`modulo c: MISMATCH` when a caller is not
  proved). Nothing of the kind is done for a
  function with external linkage, one whose address is taken, or one in a
  unit with a function the front end could not read.

**Library functions a hosted compiler computes itself.** Without
`-ffreestanding` the compiler knows what some C library functions return and
emits code for it, or calls another function: `isdigit`, `isascii` and
`toascii` become a comparison or a mask, `ffs` a bit count, `memcmp` of one
byte the difference of the two bytes, `strchr` in a string constant with a
known character its result, and `strchr(s, c)` for a string constant `s`
becomes `memchr(s, c, strlen(s) + 1)`. The source is read with the same
meaning, for a hosted program only and only where the program does not define
the function itself; a binary that calls the function is compared with that
value, and the result then says what it rests on (`the library's isdigit`
among the assumptions). An expansion that computes something else (`x - '0' <
9`, the wrong byte, a `memchr` over less than the whole string) is a
`MISMATCH`.

**Stack protector.** Code built with `-fstack-protector`, `-strong` or `-all` (GCC or
clang) copies `__stack_chk_guard` into its frame on entry and, before each return, reads
the guard again and calls `__stack_chk_fail` if it differs from the copy. The copy lies
outside every object of the source, so a callee given a local cannot change it without
writing out of bounds (undefined); the guard itself is an ordinary object that a callee
could change. In an image that calls `__stack_chk_fail`, cverif takes the guard to keep
the value it had when the function was entered, for both sides, across calls: then the
check never fails, which is what the protector is for in a correct program. A result that
relied on it says `(assuming stack-protector: nothing changes __stack_chk_guard while the
function runs)`. A function that stores to the guard itself is not proved that way
(`INCONCLUSIVE`, or a `MISMATCH` where its own check fails), and a canary kept or read
back where a callee may write, another object checked in place of the guard, or
something else stored as the canary, are differences.

**Orders of evaluation the language leaves open.** The operands of a binary
operator, the two sides of an assignment, the old value and the right-hand
side of `a op= b`, and the arguments of a call are evaluated in no order C
fixes; GCC and clang choose differently (`MMIO |= f()` reads the register
before the call with one and after it with the other). The source is run in
one order first; if the binary differs from that and the order could have been
observed (a call or volatile access on one side, anything the other side reads
or does), the other orders are tried, and the function is a `MISMATCH` only if
it differs in every one of them (and not proved, but not a difference either,
if one of them could not be decided). What is sequenced stays sequenced:
statements, `&&`, `||`, `?:`, the comma operator, and a call's arguments
before the call. Initialiser lists and the operands of subscripts are run
left to right only.

A program that defines `memcpy`, `memmove` or `memset` itself and is not built
`-ffreestanding` still has its calls to them compiled as C library calls
(`__aeabi_memcpy`, `__aeabi_memclr`, loads and stores): calls to these three
are compared as library calls first and as calls to the program's code second.
Whether the program's definition is the library function is settled once per
program: each of the three is verified, like any function against its code,
against a plain implementation of the library function that cverif carries
(a byte loop; for `memcpy` a forward copy or a `memmove`).

- Proved: the calls rest on nothing more.
- Neither proved nor refuted (a word-at-a-time implementation whose loops do
  not pair with the byte loop): a result that took the library's meaning
  says `(assuming the library's meaning for a function the program
  defines)`.
- Refuted (`memset` or `memmove` return or store something else for some
  arguments): the summary says `library: the program's memset differs from
  the library's (...)`, and every result that relied on it carries the same
  sentence. No difference is ever claimed for `memcpy`, which may do what it
  likes with overlapping blocks.

What the numbers say:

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
  with their assembly (see "Assembly"), and the clones GCC made (`.isra`,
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
  binary. A distribution's GCC that turns on `_FORTIFY_SOURCE` by itself
  has to be told to cverif with `-D_FORTIFY_SOURCE=2` (the script asks the
  compiler); fortified calls (`__memcpy_chk`, `__snprintf_chk`) are matched
  with their plain counterparts when the size the binary passes cannot stop
  a call the source defines: it is "unknown", provably at least the length,
  or at least what is left of the static or local object the destination
  points into.  Any other size makes the function `UNSUPPORTED`.  The flag of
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

## Constant-time code

Cryptographic code is written so that its running time does not depend on its secrets: no
branch on a key byte, no table indexed by one, no division of one.  A compiler is free to undo
that, since C says nothing about time: a mask computed from a comparison can come back as a
branch.  cverif proves, for the functions a project marks, that the *binary* is constant time
with respect to the marked secrets.

### Marking functions and secrets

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
Everything not marked is public.  For code that cannot be edited:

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

### Marks in the symbol table

A verification script can ship the marks with the symbol table instead: a line of an `nm`
listing may carry them after the name, so neither the source nor the command line changes.

```
08001234 00000120 T aes_encrypt ct=*key,*state    # --constant-time aes_encrypt:*key,*state
08001400 T mix ct=k                               # --constant-time mix:k
08001480 T mix2 ct=0                              # parameters by position, from 0
08001500 T zeroize ct                             # --constant-time zeroize (no secret parameter)
20000100 00000010 D round_keys secret             # --secret round_keys
```

`ct`, `ct=<params>` and `secret` mean exactly what `--constant-time NAME`,
`--constant-time NAME:<params>` and `--secret NAME` mean; the parameter list is the same (names,
positions, `*` for the memory a pointer points to) and has no spaces.  In the POSIX format
(`nm -P`) the marks follow the value and size, in the System V format (`nm -f sysv`) they are an
eighth `|`-separated field, and in a table written by `--emit-symbols` they come before the
provenance column (`  # ...`).  Other words after a name are left alone as before (`nm -l` puts
`file:line` there), so a marked table is still read by tools that take the first columns; a word
`key=value` with an unknown lower-case key is refused as a misspelt mark.  A link map carries no
marks.

Marks are checked, not trusted to fit: `ct` is accepted only on a function line (`T`, `t`, `W`,
`w`, `i`), `secret` only on a data object (`D`, `d`, `B`, `b`, `R`, `r`, ...), and every marked name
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

### What is proved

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
   `memcpy`, `memmove`, `memset` and their `__aeabi_` forms may copy or fill secret bytes but
   must get public addresses and lengths.  Every other run-time routine of the compiler
   (division, 64-bit arithmetic, soft float, bit counts) is taken to be variable time: libgcc's
   are.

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
secrets, its results, and all of memory unless the callee is checked here and stores nothing
that depends on its secrets outside its own frame (see below).

### Results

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
* A marked function whose equivalence is PROVED and whose obligations all hold is `PROVED` with
  the note `[constant time]`.
* `BOUNDED` functions have a bounded claim, `[constant time on the explored paths only]`.
* The JSON entry of a function checked as constant time has `"constant_time": {"claim": "proved" | "bounded" |
  "violation" | "inconclusive" | "unsupported", "note", "rests_on": [{"name", "claim"}],
  "checked_for": [callers], "violation": {"reason", "address", "symbol", "symbol_offset",
  "file", "line", "witness"}}` (`"checked_for"` only for a function checked for the secrets
  its callers give it, see below).

A function given secrets by a marked caller that is itself a violation makes the caller one
("gives secrets to f, which is not constant time"); one that is only bounded or not established
makes the caller's verdict as weak (`BOUNDED ... constant time provided f: bounded is`,
`INCONCLUSIVE`), repeated along chains of calls.  A callee marked constant time whose code is
not in the image is named on the caller's line (`[constant time, provided f: not verified is]`).

### Functions given secrets

Constant-time code calls helpers that are not marked: masks, comparisons, field arithmetic.
Where the binary keeps such a call (`-O0`, `-Os`, a function too large to inline) and the call
gives the helper secrets, cverif checks the helper as constant time itself, for what that call
gives it: the parameters whose values depend on the secrets there, the pointers into secret
memory, and every byte of memory when the caller left secrets where the helper can read them (a
public object, a local object whose address the helper can know) or an earlier call may have.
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

The JSON entry of such a helper names its callers (`"checked_for"` in `"constant_time"`).  A
helper called from several places is checked once, for everything its callers give it together
(the union): one that leaks only for a secret one caller gives it makes every caller that gives
it secrets a violation, a false alarm for the others but never a wrong proof.

What memory holds after such a call: a callee that stores no value that depends on its secrets
outside its own frame, and calls nothing given secrets that may, leaves memory as it found it;
its results are secret.  Any other call given secrets (a callee that stores one in a public
object or through a pointer it is given, a function whose code is not here, `memcpy` given
secret bytes) makes all of memory secret from then on.  Which callees store secrets is what
their own checks say; a caller verified on the assumption that a callee does not is verified
again if it does.

Not checked: functions whose code is not in the image (external functions, the C library, the
compiler's run-time routines such as `__aeabi_lmul`), routines written in assembly, functions
the linker may replace (weak), and a name several static functions share.  Secrets given to
them, as arguments or in memory they may read, are violations unless the function is marked
constant time for them or is one of the memory routines above.

`--no-ct-callees` turns the checking of callees off: a call that gives secrets to a function
that is not marked is a violation (as is a call made while memory may hold secrets, unless the
callee is `memcpy` or the like), and every call given secrets makes all of memory secret.

**Loops.**  Loops explored to a bound give a bounded claim.  A loop proved by induction
(see [How it works](#how-it-works)) is constant time for every iteration only if the induction
says so.  The induction state is extended with a fact per location of the loop state, "the same
in both copies": in the step, which starts from any state the loop relation allows, the
locations without it are renamed in the second copy like secrets (as are the condition flags,
and world memory when the loop changes it and stores a secret value there).  The facts are
weakened to a fixed point: each must hold on the first arrival at the loop head and be
preserved by every iteration, or it is dropped and everything is checked again.  The
obligations of the last round's step then hold in every iteration.  If one fails there, the
loop's state may not be reachable, so it is not reported as a violation: the function is
`BOUNDED` ("equivalence proved by induction; constant time only for the loop iterations
explored", with the obligation).

### Timing model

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

### Limits of the constant-time claim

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
  [Functions given secrets](#functions-given-secrets)), all of memory is treated as secret:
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
* Calls to functions verified on their own are compared as calls (see the MicroPython section):
  a constant-time caller that gives secrets to such a function rests on that function's own
  constant-time claim, which the report names; secrets given to a function that is not
  constant time for them make the caller a violation.  A helper is checked once for all its
  callers together (see above).
* The claim covers the paths the equivalence proof explores; a `BOUNDED` function has a bounded
  claim, and a function that is not proved equivalent no claim.
* A function whose selects on secrets the equivalence proof cannot follow (a stack address
  chosen by a secret) gets its equivalence verdict from a second run without the selects, and no
  constant-time claim unless a violation was found.

### What the compilers do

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

## What the output means

Per function:

| Status | Meaning |
|---|---|
| `PROVED` | Every path through the function was explored on both sides and every effect was proved equal. |
| `BOUNDED` | No difference exists on the explored paths, but exploration stopped at a limit — typically a loop that could not be proved by induction. The proof covers the explored trip counts only. |
| `MISMATCH` | The machine code provably behaves differently. The message gives a concrete input. |
| `INCONCLUSIVE` | The prover ran out of budget on some obligation. Nothing is claimed either way. |
| `UNSUPPORTED` | The function uses something cverif does not model yet. |
| `CT-VIOLATION` | A function marked constant time whose machine code is not: the message gives the instruction, the source line and two secret inputs that show it (see [Constant-time code](#constant-time-code)). |

Overall:

- **Source coverage** — the share of statements and branch conditions that lie
  on a proved path.
- **Binary coverage** — the share of code bytes (instructions and literal
  pools, excluding alignment padding) that lie on a proved path. Bytes that no
  proof reaches are exactly the bytes nothing vouches for.
- **Initialised data** — the initial contents of every object the source
  defines are compared with the image.
- **Score** — the mean of the two coverages, or 0 as soon as anything provably
  differs or a function marked constant time is not.
- **Optimisation** — a best guess at the `-O` level from the shape of the
  code, with ties shown when levels produce indistinguishable code. Flags
  recorded in debug info are reported separately as *declared*, because they
  are a claim made by the binary, not evidence.

## How it works

Both the C function and the machine code are executed *symbolically* over the
same symbolic inputs: the argument registers and stack slots defined by the
AAPCS, the initial contents of memory, and the results of calls to functions
defined elsewhere. Every value either side computes is a term in one shared,
hash-consed bit-vector language whose constructors normalise aggressively, so
the two sides usually arrive at the *same* term. What normalisation cannot
settle goes to a built-in prover: terms are bit-blasted into an incremental
CDCL SAT solver.

For each path through the C function, the machine code is executed under that
path's condition; where the machine code branches on something the condition
does not determine, both directions are explored. At the end of every path —
and at every call to an external function — cverif proves that:

- the return value is the same;
- every memory location either side wrote holds the same value;
- external calls happen in the same order with the same arguments;
- callee-saved registers and the stack pointer are restored;
- the machine code stores nothing outside what the source writes: not into
  its caller's frame and not into other objects. An access to the stack
  *below* the stack pointer is reported as a hazard (see "Hazards").

The stack the function runs on is 8-byte aligned at entry, more than a
megabyte away from both ends of the address space, and not in read-only
memory of the image (code and constants).

Memory is modelled with the guarantees a compiler may use and no others. A
local whose address has not been given away aliases nothing; once it has been
passed to an external function or stored where one can find it, any pointer
obtained afterwards may point into it. On top of that the source side assumes
what the C standard makes undefined otherwise: lvalues of incompatible types
do not overlap (the character types excepted), an object modified while a
`restrict` pointer to it is live is accessed only through that pointer, a
dereferenced pointer is not null, an access through a pointer lies entirely
inside one object and has a type that the object's declared type allows (an
access `p->m` implies an object of `p`'s structure type there, even for a
character member), a pointer of unknown origin (a parameter, a value read from
memory or returned by an external function) does not point into an object with
internal linkage whose address does not escape (it is taken at most into local
pointers used to access the object), and an object with internal linkage that
the program never writes and whose address it never takes keeps its initial
value.

A function with internal linkage that the program only ever calls directly may
be specialised by the compiler to its callers: argument ranges propagated into
it, its result left undefined when no caller uses it. Its code is verified
through its callers, which follow calls into it; on its own, a difference is
reported as `INCONCLUSIVE`, not as a mismatch. An object with internal linkage
that a relocatable object does not contain at all (the compiler deleted it, for
example a static that is only ever written) is kept by the source side alone:
its stores are not compared, and a result that depends on its contents is
`UNSUPPORTED`.

The C side records the conditions under which the program has defined
behaviour (no signed overflow, no division by zero, in-range shifts, in-bounds
accesses to known objects). The machine code only has to match on inputs that
satisfy them, which is precisely the freedom the C standard gives a compiler.

A proof never rests on sampled inputs or on running the code. A reported
counterexample is a concrete input on which the two sides evaluate differently;
for floating-point code the search for one also tries inputs near the solver's
candidate, and each is checked with exact arithmetic before it is reported.

**Certification.** "UNSAT, therefore proved" normally rests on cverif's own
solver. With `--certify` the solver also writes a clausal proof: every clause
the encoding adds, and every clause it learns together with LRAT-style hints —
the earlier clauses which, once the learnt clause is assumed false, each become
unit in turn until one is falsified. Incremental use is covered: assumptions,
clauses added between calls and learnt clauses kept across calls. An UNSAT
answer names a derived clause made only of negated assumptions (or the empty
clause). The checker in `src/certify.rs` is a separate module of under 300
lines that shares nothing with the solver but the literal encoding: it accepts
input clauses as given, checks each derived clause by unit propagation along its
hints (identifiers are consecutive, so a hint always names an earlier clause),
and accepts the answer only if the named clause was checked and consists of
negated assumptions. `tests/certify_fuzz.rs` feeds it real and corrupted proofs
and checks everything it accepts against brute-force enumeration.

What certification does not cover: the bit-blasting of terms into clauses
(`src/bv.rs`: the circuits must mean what the terms mean), the normaliser's
rewrites (`src/term.rs`: most obligations are settled there without reaching the
solver), the C and Thumb semantics (`src/c`, `src/thumb`), and the reasoning that
turns individual obligations into a verdict (`src/verify.rs`). Nor does it cover
SAT answers: a counterexample is a claim of difference, not of equivalence, and is
reported with the concrete values of both sides.

Some arithmetic that compilers produce is out of reach for a SAT solver. For
those the normaliser carries rewrite rules that are theorems checked on each
use — for example, division by a constant compiled into a multiplication by a
reciprocal is recognised and turned back into a division only when the exact
Granlund–Montgomery condition holds, and a constant divided by a value of either
sign (`INT_MIN / x`, which code without a signed divide computes as
`-(0x80000000 / x)` where it knows x positive) is the unsigned quotient of the
magnitudes, negated where the signs differ.

Floating point is supported for code built for software floating point (the
default for Cortex-M0/M3, `-msoft-float` elsewhere) and for the floating-point
units of the Cortex-M4F (FPv4-SP), M7 (FPv5 with double precision) and M33
(FPv5-SP). Values are IEEE bit patterns; comparisons, negation and `fabs` are
exact bit-level formulas, as are `fmin`/`fmax` (maxNum/minNum), while
addition, multiplication, division, square root, fused multiply-add, rounding
to an integral value and the conversions are functions the prover knows nothing about except that equal
operands give equal results. The runtime routines a soft-float binary calls
(`__aeabi_fadd`, `__aeabi_dcmplt`, `__aeabi_f2iz`, … and their libgcc names) and
the instructions of the floating-point unit (`VADD`, `VCMP` + `VMRS`, `VCVT`,
`VSQRT`, `VFMA`, `VRINTZ`, `VMAXNM`, `VSEL`, …) denote the same functions, so a
soft-float build, a hard-float build and the source meet on the same terms. A
proof therefore never relies on reassociation, on a reciprocal, or on any other
"fast-math" identity, and a counterexample is confirmed with exact IEEE
arithmetic before it is reported. Converting an out-of-range value to an
integer is undefined behaviour.

Which NaN (sign, payload) an operation returns is left open, as in C, and
compilers rely on it: GCC turns `x * 1.0f` into `x`, which keeps a signalling
NaN that the multiplication would have quieted. So values of a floating-point
type are compared modulo NaN wherever the program observes them as that type:
two values are the same when their bits are equal or both are NaNs (an exact
bit-level test; whether a value is a NaN is never left open). This applies to
the result of a `float` or `double` function (in r0, r1:r0, s0 or d0), to
floating-point members of a returned structure, to `float` and `double`
arguments of external calls (in core or floating-point registers or on the
stack), to the last value stored through a floating-point lvalue at a location
compared in memory, and to values written to volatile floating-point objects.
Everywhere else the comparison is bit-exact. The prover knows, of every
operation, that a NaN operand gives a NaN, that multiplying by ±1, dividing by 1
and adding -0 give the other operand up to which NaN, and that signs factor out
of products and quotients; these hold of the exact arithmetic counterexamples
are checked against, and a counterexample is one for which the relaxed equality
is false. The limit: a program that reads the bits of a floating-point value as
an integer (through a union, `memcpy` or a pointer cast) observes the payload,
and there the comparison is bit-exact, so a compiler that applied one of these
identities on one side only shows up as a mismatch for a NaN input.

Signalling NaNs are modelled exactly by default: a signalling NaN in, a quieted
NaN out, as the hardware does. C leaves their behaviour undefined (Annex F does
not specify it) and compilers assume they do not occur: clang compiles
`x > 0.0f ? x : 0.0f` to `VMAXNM` with zero, which returns a NaN for a
signalling NaN where the source returns 0, and that is reported as a mismatch.
`--assume no-snan` takes such inputs to be outside the contract: every
floating-point value that enters from outside — a parameter, memory the
function did not compute itself, the result of an external call, a volatile
read — is assumed not to be a signalling NaN, a precondition recorded with the
conditions for defined behaviour. Quiet NaNs remain possible inputs, so code
that differs for a quiet NaN is still a mismatch. The report prints the
assumption and the functions it was applied in. `fmin`/`fmax` and VMAXNM/VMINNM
are exact bit-level formulas (a quiet NaN loses against a number, a signalling
NaN gives a NaN, +0 > -0), so such code is proved, not merely left unrefuted.

A fused multiply-add (`VFMA`, `fma()`) rounds once and is a function of its own,
never a multiplication followed by an addition; the non-fused `VMLA`/`VMLS`/
`VNMLA`/`VNMLS` are exactly those two operations, each rounded. A source
`a * b + c` is therefore two roundings, and code that the compiler contracted
into a fused multiply-add is reported as a mismatch (with an input whose result
differs): build with `-ffp-contract=off`, which GCC needs explicitly (its
default for GNU C is `fast`, which fuses even across statements) and clang too
(its default fuses within an expression). `sqrt`, `fma`, `fmin`, `fmax`,
`trunc`, `floor`, `ceil`, `round`, `rint`, `nearbyint` (and their `float`
versions and `__builtin_` forms) are the correctly rounded IEEE operations on
both sides, whether the binary computes them with an instruction or calls the
library; the `errno` they may set with `-fmath-errno` is not modelled.

The floating-point status register is assumed to hold its reset value, the
environment C programs run in: round to nearest, and in particular no
flush-to-zero (`FZ`), which would make the unit's arithmetic differ from IEEE on
subnormal numbers, and no default-NaN mode (which only changes NaN payloads).
An instruction that writes FPSCR (`VMSR`) or reads it other than to copy the
comparison flags (`VMRS APSR_nzcv, FPSCR`) makes the function `UNSUPPORTED`,
since it may change the rounding of all that follows. Start-up code that sets
`FZ` in FPDSCR changes what every proof is about: it is outside what cverif
sees. Half-precision conversions (`VCVTB`, `VCVTT`) are not modelled. The
build attributes (or `--fpu`) say whether the unit has double precision and the ARMv8
additions; an instruction the declared unit lacks traps (see *The core*).

Under the hard-float calling convention (`-mfloat-abi=hard`, recognised from
the build attribute `Tag_ABI_VFP_args`) floating-point arguments, results and
homogeneous aggregates (structures and arrays of one to four `float`s or
`double`s) travel in s0-s15 / d0-d7, with single-precision arguments
back-filling the registers left free by doubles and the rest going to the
stack; s16-s31 must be preserved; variadic functions use the base convention.
This holds for the functions verified and for their calls to external
functions. Calls to the run-time helpers use the base convention as the ABI
requires.

Volatile bit-fields are accessed as the AAPCS requires ("Volatile bit-fields –
preserving number and width of container accesses"): the container is the
naturally aligned unit of the field's declared type that holds it; reading the
field is one read of the container, writing it is one read and one write of the
whole container (even when the field fills it), so `r->f++` is two reads and a
write, and accesses to several fields of one container are never merged. Where
the ABI leaves the access width to the compiler — the container overlaps a
non-bit-field member or a zero-length bit-field — and where no aligned container
exists (packed structures, fields straddling two units), the function is
`UNSUPPORTED`. The rule is not relaxed for compilers that deviate from it:
GCC (always) and Clang (unless built with `-faapcs-bitfield-load`) write a
field that fills its container without reading it first, and
`-fno-strict-volatile-bitfields` makes GCC use other widths; the binary does not
record such options, so these accesses are reported as `MISMATCH`.

Variadic functions follow the base procedure call standard: the variable
arguments continue the argument word sequence after the named parameters (the
rest of r0-r3, then the stack), and a `va_list` points into it. `va_arg` rounds
up to an even word for types of 8-byte alignment (`long long`, `double`,
structures containing them) and steps over whole words, structures included.
A `va_list` passed to another function, defined or external (`vsnprintf`), is a
pointer to the saved arguments. The first eight stack words of variable
arguments are modelled; reading further is `BOUNDED`.

### Conditionals that join again

Exploring one path per way through a function makes the number of paths the
product of its conditionals: eight independent `if (flags & X) n += …;` are
256 paths of a few instructions each. Where a conditional is small, has no
calls and its sides meet again, both executors run the two sides once from the
same state and continue with one state in which every value the sides left
different is an if-then-else term on the condition:

- in the source, `&&`, `||` and `?:` whose operands have no side effects other
  than plain reads and writes, and `if`/`else` regions of up to 12 basic blocks
  without calls, loops, `switch`, variable-length arrays or inline assembly
  (nested conditionals inside are merged the same way);
- in the machine code, the instructions under an `IT` block and forward
  conditional branches (`B<cond>`, `CBZ`/`CBNZ`) over at most 40 instructions
  that come back together, without calls or changes of the stack pointer.

Registers, flags and the memory either side wrote (at most 24 stores) are
joined; a store made on one side only keeps the old value on the other. What
the source must not do on one side (a division by zero, an out-of-range
shift, an access outside an object) is assumed only where that side is taken:
the condition recorded is "not taken, or defined". A side that is undefined
outright leaves the other side and the assumption that it is the one taken. A
merged value that ends up in an address is decided by an ordinary branch at
that point, and a later branch on the same condition removes the choice from
what is still to be proved.

Nothing is assumed about a merged region that would not hold on each path
through it; the two executors need not merge the same regions. Coverage stays
per side taken: the statements and instructions of a side count only if the
merged path was proved *and* some defined execution of that path takes the
side (a side nothing can take is reported as not covered, as before).

Merging trades paths for larger terms, and one large question can be harder
for the prover than many small ones; some things are also only recognised on a
path that pins a value down. So every function is first explored path by path
with its whole budget, and that verdict stands whenever it is one. Only where
that exploration runs out of budget, and at least two thirds of the paths it
opened were opened at conditionals of the kinds above, is the function explored
once more with those merged, with a quarter of the budget on top. That second
result counts if it is a proof, or if neither is complete and it covers more; a
difference is only ever reported from the exploration path by path, whose
counterexample names one way through the function. (Trying the merged
exploration first, or on every function left open, cost a fifth of the run
time on MicroPython for the same proofs.) `--no-merge` turns merging off, and
so does `--dump`, which shows what each path computes; `--merge-only` explores
with merging alone, for measurements. A length or a fill value that a merged
region chose is settled by a branch where `memcpy`, `memset` or `memmove` is
modelled, which copies one length at a time.

What it does not reach, counted on the 78 functions of the gcc -Os build that
stay `BOUNDED` (paths opened at a source conditional, by the reason it is not
joined): 62% at conditionals whose sides do not meet again within a dozen
blocks (a side returns or leaves a loop, the test is a loop's own, a `switch`
or a loop lies inside), 22% at ones merging does join, 15% at ones that would
join but for a call on a side (the test-then-call shape), under 1% at another
construct. A call on a side is not
merged: calls are compared one by one in the order each side makes them, and
a call that happens on one side only would have to be a call under a condition
on both, with what it may have changed in memory under that condition too. A
side that ends in a call that does not return (`if (bad) raise();`) costs one
short path per check, not a doubling: the path that takes it ends there.

### Cutting a function where its paths join

Conditionals that merging cannot join (a call on a side, a callee the source
follows, a region too large) still meet again at the next statement. Where the
exploration path by path runs out of budget without finding a difference, the
function is tried once more cut into segments at such points, each a statement
of the source paired with an address of the binary, and every segment between
consecutive cut points is proved separately: the cost is the sum of the
segments instead of their product. It is the proof of loops (see "Current
limits") with cut points that need not be loop heads:

- the source stops at its first arrival at any cut statement and the binary at
  its first arrival at any cut address; the two must be the two halves of one
  pair, after the same calls;
- at every arrival a relation between the two states must hold: a machine
  location holds a source variable, a variable plus a constant, the value of
  an expression of the source, or a value it keeps on every arrival; a local
  set once from other locals keeps that definition; memory either side wrote
  is compared;
- each segment from a cut point starts from an arbitrary state satisfying its
  relation.

The relation is guessed from paths sampled through the function and checked,
never assumed: a candidate that some arrival does not prove is dropped, and
the segments that started from a state the dropped candidate constrained are
explored again. A few sampled paths are random; then each join that fewer than
two paths reach, and each way into a join that no path came by yet, is gone to
on purpose: at every conditional branch the source takes the side from which
the join is nearer in its control-flow graph (inside `&&` and `||` too), and
the binary's branches follow from the path condition, since they test the same
values. A path that does not get there (the way is ruled out by what the path
did before, such as a format string that ends where a digit was wanted) is
tried again from its last branch where either side led there, taken the other
way, with the decisions before it replayed. A sampled path decides its
branches by an input that takes it where it can and asks a solver of its own
only for the other side, so that sampling a large function does not cost what
its proof does. A count the binary keeps as the distance between two pointers
(`end - p` for a loop the source counts down) is related to it together with
the guess that the count times the element size does not wrap round, checked
like the rest. Which statement pairs with which address is a guess too (the
two are reached on the same sampled paths after the same calls, and the
binary keeps every variable the source still needs there); where the compiler
duplicated the code after a join, one statement pairs with several addresses,
each reached from its own way into the join. A wrong guess shows as a
segment in which the two sides stop at different cut points: that pair is
dropped and the attempt starts again. A segment that cannot be related, or
fails from its relation, leaves the function `BOUNDED`; a difference is only
ever reported from a whole path explored from the entry. `--no-joins` turns
this off.

### Variable-length arrays and `alloca`

`T a[n]`, `alloca(n)`, `__builtin_alloca(n)` and
`__builtin_alloca_with_align(n, a)` create a stack object whose size is a
term. In the source it is a fresh private object: uninitialised, unknown to
every pointer that existed before it, private until its address is handed
out. A variable-length array lives until its scope is left (by falling out,
`break`, `goto`, or by reaching the declaration again); an `alloca` block
lives until the function returns. `sizeof` of a variable-length array is the
value computed at its declaration. A parameter declared `int a[n]`,
`int a[static n]` or `int a[*]` is a pointer, as in C. Indexing inside the
array, a bound of at least one element and a size that fits the stack are
assumptions of defined behaviour, like any other.

In the binary the stack pointer moves by a computed amount and the function
continues through a frame pointer. Nothing is assumed about that frame:

- every store and every load relative to the frame is proved to lie at or
  above the *current* stack pointer and below the caller's frame;
- at a call, the stack pointer is proved to be inside the megabyte below its
  value at entry, and what the binary keeps on the stack survives the call only
  where its address is proved to be at or above the stack pointer;
- the first time the binary passes the address of such an object, its block
  is proved to lie inside the function's own frame and not to overlap another
  local the callee can reach; from then on the source's object and that block
  are the same memory, and at every call the two sides must hold the same
  contents wherever either stored something (bytes the source never wrote are
  indeterminate and not compared). After the call the whole block is unknown,
  the same unknown on both sides;
- at return, the stack pointer and the callee-saved registers must be those of
  entry, whatever the size was.

When the path fixes the size (a bound the compiler folded, an inlined helper
called with a constant) the object is an ordinary local.

Limits: an array or block is assumed to be at most 64 KiB (a program that
allocates more than its stack holds has no defined behaviour; the bound is
what keeps a frame inside the megabyte the model gives a function), and the
stack is assumed not to lie in the lowest or highest megabytes of the address
space. Only the outermost bound of a local array may be variable, and the
only type name that may have a variable bound is the operand of
`sizeof(T[n])` (the bound is evaluated, the result is `n * sizeof(T)`; this is
also how an assertion written `(void)sizeof(char[1 - 2 * !(cond)])` on a
condition the compiler folds is read). Arrays of variable-length arrays,
pointers to and typedefs of variable-length array types and casts to them
make the function `UNSUPPORTED` with the construct named. A loop that creates such objects is explored to a bound
(eight per path) and reported `BOUNDED`; proofs by induction are not attempted
while one is live. Code that fills an array in a loop whose trip count is the
array's length is `BOUNDED` for the same reason as any such loop.

### Hazards: accesses below the stack pointer

The procedure call standard gives a function nothing below its stack pointer,
and an exception taken at any instruction pushes its frame there. GCC
generating Thumb-1 code (Cortex-M0/M0+) at `-Os`/`-O2` has been seen to
restore the stack pointer *before* its last access to a variable-length array
(`mov sp, r7` followed by a load from the array).

Such code computes what the source says as long as no exception is taken
between the two instructions, which is the model every other result here is
stated in. So the function is verified as usual, with the access allowed, and
keeps the status the proof gives it; the access is reported next to it:

    PROVED  vl_buf  32 bytes  1 paths  (hazard: read below the stack pointer)

`-v` lists each instruction, the summary counts the functions, and the JSON
report gives `"hazards": [{"kind": "below-sp read", "address": ..., "size": ...}]`
per function. `--strict-stack` turns every such access into a `MISMATCH`
(and so into a failing exit status). Whatever the option, nothing below the
stack pointer survives a call, and an object whose address the function
passes to a callee must lie above it.

### Endless loops and functions that do not return

A loop that never ends and does nothing (`for (;;) {}`, the usual body of a
default interrupt handler or a fatal-error routine) ends the path on both
sides: the binary must reach a branch to itself having made the same calls and
the same accesses to volatile objects. Plain stores made on the way in to
memory other code can see (globals, statics, anything reached through a
pointer the function was given) are compared as well: what the binary stores
there must be what the source stores. The program itself never reads that
memory again, so a compiler may drop such a store, and GCC does: a binary
that stores *nothing* where the source stores is accepted, and the result
says `(assuming nothing reads what the source stores before a loop that never
ends)`, since an interrupt handler or a debugger would see the old value.
Stores to the function's own local objects are not compared, even when their
address was given away earlier. A
call to a function declared `noreturn` ends the path in the same way.

### One name at several addresses

Function symbols that share an *address* are one piece of code and a call is
compared by the code it reaches, whatever the name at the call site. The
opposite also happens: one *name* at several addresses. The image may hold the
code of a function more than once (a copy per translation unit, a copy the
linker did not fold), and a symbol table written for a stripped image may call
several addresses by the one name. Within one function the source's
`foo(); bar(); foo();` can then be `bl 0xAAAA; bl bar; bl 0xBBBB`, and no
single address for `foo` fits both calls. Nothing has to be chosen:

- **The source defines `foo`.** Every address named `foo` that a short trial
  does not refute as the function is verified against the source on its own.
  The first is listed as `foo`, the others as `foo @ 0xBBBB`, each with its own
  verdict and its bytes in the binary coverage. A call the binary makes to any
  of them is the call the source makes to `foo`, compared as a call (arguments,
  memory, result). The caller's proof then rests on the copy its call
  *reaches*, exactly as it rests on any callee compared as a call: the report
  says `modulo foo @ 0xBBBB: MISMATCH` for the callers whose calls go to a copy
  that is wrong, and not for those that only reach the others.
- **An address named `foo` that is not `foo`** for every argument (code
  specialised for some callers, or simply wrong code) is refuted by the trial
  and is no copy. It gets no verdict of its own; a call to it is followed, on
  both sides, like a call to an inlined function, and the caller is proved or
  not with the code that is really there. A version that only fits the
  constant 5 is fine for the caller that passes 5 and a `MISMATCH` for one
  that reaches it with 3.
- **The source only declares `foo`.** Calls are compared by name, so several
  addresses under the name are taken for one function. Where they hold the
  same instructions (equal bytes, branches to the same places, literals within
  the code) they are one function, and nothing is assumed. Otherwise the names
  are the only evidence, and every result that compares a call under the name
  says `(assuming the 2 addresses named foo are one function)`, also as
  `"assumes"` in the JSON.
- **Pointers.** The source's `&foo` is one value; the binary may hold the
  address of any copy. Where a comparison comes down to exactly that (the
  source gives one address of `foo`, the binary another), the function is
  `UNSUPPORTED` with that reason: neither proved, since the program could
  compare the two pointers, nor a difference.

Symbol tables (`--symbols`, a link map, an ELF symbol table, the table
`--discover` writes) may list a name any number of times; the sizes are per
address. Limits: a wrong copy whose own verification is refuted by the trial is
not listed as such (its callers are); the copies of a function are verified for
every argument unless the function is fitted to its callers, in which case the
callers of all copies together are what it is fitted to.  (A linker veneer,
`__foo_veneer`, is not a copy: a call to it is a call to `foo`, see "Linker
stubs".)

### Library routines without source

A division on a core without a divide instruction is a call to `__aeabi_uidiv`; a struct
assignment may be a call to `memcpy`.  The compiler knows what those routines do, and so
does cverif: both sides are held to the meaning of the name (the quotient, the copied
bytes), not to a call the source never wrote.  A result obtained that way rests on the code
the image has under that name really doing that, and that code usually comes from libgcc,
compiler-rt or the C library, with no source at hand.

So each such routine of the image gets a verdict of its own, against what its name promises.
`src/library.rs` states the contracts as a few lines of C each (`n / d`, a loop over bytes
for `memset`), and the routine's machine code is verified against that text like any
function against its source, following whatever other code it calls:

```
PROVED       __aeabi_llsl         24 bytes   1 paths  (library: 64-bit shift left)
PROVED       memset               14 bytes   3 paths  (library: memset)
INCONCLUSIVE __aeabi_uidiv       268 bytes   8 paths  return value: prover gave up  (library: unsigned 32-bit division)
PROVED       shl64                 8 bytes   1 paths
PROVED       udiv                  8 bytes   1 paths  (modulo __aeabi_uidiv: INCONCLUSIVE)
PROVED       fadd                  8 bytes   1 paths  (modulo __aeabi_fadd: NOT VERIFIED)
library trusted: __aeabi_fadd (1052 bytes) (results that rest on these names rest on code that was not verified)
```

* **PROVED**: for every argument the contract covers, the code returns and stores what the
  contract says.  Callers rest on it as on any proved callee, and its bytes count as proved.
* **MISMATCH**: the code does something else, with the arguments that show it.  Every result
  that rests on the name says `modulo NAME: MISMATCH`, and the run fails.
* **anything else**: not verified.  The callers stay `PROVED` for what they do themselves,
  list the routine under `modulo`, and are not counted among the functions that rest only
  on proved ones (`"unconditional": false` in the JSON).
* A routine cverif models at call sites but has no contract text for (soft-float
  arithmetic, 64-bit division) is listed as trusted, with its size.

What is proved today: the straight-line routines (64-bit shifts, comparisons, bit counts)
and library functions written as loops over bytes (the size-optimised C libraries).  Not
proved: the division routines (libgcc's and compiler-rt's unrolled shift-and-subtract code
against the quotient is beyond the solver), 64-bit multiplication on cores without a long
multiply, and the word-at-a-time `memcpy`/`memset`/`strlen` of speed-optimised C libraries,
whose loops do not pair with a loop over bytes.  `strcmp`, `strncmp` and `memcmp` promise
only the sign of their result: they are compared with one conforming implementation, so they
can be proved but are never reported as different on the returned value alone.

A routine the program defines itself (its own `memcpy`) is verified against its own source
like any function; whether that source does what the library function does is a separate
question, answered the same way (see the `library:` line of the summary).

### Linker stubs

Where a call instruction cannot reach its target the linker puts a stub in between
(`__f_veneer`: load the address, jump).  A call to a stub is a call to its target.  What
makes a piece of code a stub is what it does, not what it is called: run with every
register unknown, it reaches without a choice a jump to one fixed address, having changed
nothing but `ip` (which the procedure call standard reserves for exactly this) and a
scratch slot below the stack pointer.  Stubs proved to be that are followed through at
every call, counted (`linker stubs: 3`), and their bytes are proved bytes.

Code of the same shape is also a function of its own when the symbol at its address has
external linkage: in an image linked with Rust, `memcpy` and `memset` are weak wrappers
that jump to compiler_builtins' `_RNv...3mem6memcpy` and `...6memset`, and newlib's
`explicit_bzero` jumps to `bzero`. A call to one is the call of that symbol, the one the
source names, as well as a call to where it goes; with no call of either name in the source
at that point, a library function's name is taken (the `memset` a compiler calls for
`T x[1] = {0}`). The library function is then verified under its name, its code followed
through the wrapper. A linker's own stubs are local symbols and keep their target's name. A
call to another function than the source's, through a wrapper or not, is still a
difference, and a wrapper that goes to a routine doing something else makes the library
function under its name a `MISMATCH`.

### Start-up code: a loop in the source, a library call in the binary

The reset handler copies `.data` from flash and clears `.bss`, as two loops over symbols of
the linker script.  At `-O2` the compiler replaces the loops by calls to `memcpy` and
`memset`; other start-up code is written with the calls and compiled to loops.  Both are the
same stores, and in a linked image the bounds are numbers: a `memset` or `memcpy` on a block
whose address and length are constants of the image (and whose source address is, for a
copy) is carried out as its stores on either side, up to 64 KB, where a block at an unknown
address stops at 1 KB.  The loop on the other side runs its iterations, each with a constant
condition, and the two memories are compared where they are next observed (the call to
`main`).  MicroPython's `Reset_Handler` at `-O2` is proved that way, in 55 ms.

Limits: this needs the linked addresses (in an object file the bounds are relocations and
the loop is proved by induction or not at all), sections of at most 64 KB, and it compares
what a later call or return can read: a store the rest of the program never reads back,
before a loop that never ends, is not a difference (the line says so).

### Assembly

**Assembly sources.** A `.s` or `.S` file on the command line (GNU `as`
syntax, Thumb; preprocessor directives are not interpreted, so a `.S` file
that uses them must be preprocessed first), and an `__attribute__((naked))`
C function whose body is nothing but assembly statements, is verified without
semantics:
no assembler runs and nothing is executed, the binary is decoded and compared
with what the source says, instruction by instruction. Every instruction of
the binary must be the source's (the same operation on the same operands,
whatever encoding the assembler chose), every branch must go where the
source's label is, every `ldr rX, =value` must load that value, data
directives must be the bytes of the image, and the routine must end where the
source ends (bytes after an instruction that never falls through are neither
compared nor counted). The result is `PROVED` with `(assembly: every
instruction is the source's)` and `"assembly": true` in the JSON; a
difference is a `MISMATCH` at the address; an instruction or directive the
front end does not know is `UNSUPPORTED`, never equal. Callers treat the
routine as an external function, as before.

Supported: labels, numeric local labels, `.` (the location counter: `b .`,
`bne . + 4`, `ldr r0, =.`, `.word . - start` for labels of the routine),
`.equ`/`.set`, the data directives
(`.word .long .4byte .short .hword .2byte .byte .space .skip .ascii .asciz
.string`), `.align .balign .p2align`, `.pool .ltorg`, the directives that
emit nothing (`.thumb_set` among them), GNU macros (`.macro name params` /
`.endm` with `p:req`, `p:vararg` and `p=default` parameters, positional and
keyword arguments, `\p`, `\()` and `\@` in the body, `.exitm`, `.purgem`,
invocations inside macros), `.rept n` and `.irp p, values` up to `.endr`,
and the instructions of the Thumb decoder: data processing with
immediate, register and shifted-register operands, `movw movt mul mla mls udiv
sdiv`, loads and stores in every addressing mode, `push pop ldm stm`,
branches, `cbz cbnz`, `it` blocks, `adr`, extends, `rev*`, `clz`, `rbit`, and
the system instructions of the table below. In the older divided syntax
(`.syntax divided`, GCC's default for ARMv6-M) a 16-bit instruction written
without `s` is the flag-setting one. Not supported: `.irpc`, `.altmacro`,
macro arguments whose meaning depends on GNU's blank and quote stripping (an
error, not a guess), conditional assembly, expressions beyond symbol ±
constant, ARM state, floating point.

**Assembly statements inside a C function** are compared as a block in two
cases. A statement that never falls through (it ends in `b`, `bx` or
`pop {..., pc}`: MicroPython's `nlr_jump` restores the registers from a buffer
and returns through the saved link register) ends the path like a call to a
function that does not return: the binary must reach these instructions, with
the statement's input operand in a register and with the memory the source
has at that point. `ldr sp, =symbol` as the first statement of a naked
function (a reset handler) is a stack switch, after which the C body is
verified for any stack. In both cases the instructions must be in the
function's code exactly once, nothing may jump into their middle, and such a
function is never followed into from a caller. A naked function whose C body
runs off its end stops there, with everything it did compared.

A body made of assembly statements in a function that is *not* naked is given the
meaning its instructions have (see below) where every statement has one; otherwise it
remains `UNSUPPORTED` ("assembly: ..."), its code counts as unverified, and its callers
treat it like any external function. A compiler that sees such a routine in the same
translation unit may rely on the registers its clobber lists leave out; cverif grants a
caller exactly the caller-saved registers the routine's code leaves unchanged on its single
path from entry to return, and none if the routine branches or calls out.

**Inline assembly with a meaning.** Firmware cannot do without some assembly — masking interrupts, barriers, special registers,
sleeping, supervisor calls, context switches — so cverif verifies it; and since assembly
should be used for nothing else, it says when an `asm` statement could have been C.

```
PROVED       crit_increment        20 bytes     1 paths       1 ms
PROVED       svc_add                4 bytes     1 paths       1 ms
PROVED       HardFault_Handler     24 bytes     1 paths       0 ms  (by identity with the asm text)
ASM-LINT     asm_inline.c:143 in add_carry: inline asm could be written in C (`add`): use plain C arithmetic
ASM-LINT     asm_cmsis.h:74 in __REV16: inline asm could be written in C (`rev16`): use __builtin_bswap32(x) rotated by 16, or ((x >> 8) & 0x00ff00ff) | ((x & 0x00ff00ff) << 8)

functions:       24 proved, 0 bounded, 0 mismatched, 0 inconclusive, 0 unsupported
inline asm:      4 statements could be written in C (not counted in the score)
```

GNU basic and extended `asm` are accepted (`asm`, `__asm`, `__asm__`, `volatile`, `inline`;
outputs, inputs and clobbers; constraints `r`, `l`, `h`, `g`, the immediate letters, `m`/`Q`,
`=`, `+`, `&`, matching digits, `[name]` operands, the `%c`, `%n`, `%a` modifiers and `%=`;
local register variables `register int r0 asm("r0")`), as are `__attribute__((naked))`
functions and file-scope `asm` (accepted and ignored: the code it defines has no C source and
counts as unproved binary). The real CMSIS `cmsis_gcc.h` parses and its intrinsics are proved:
the compiler predefines that cverif derives from the binary (see the MicroPython section)
include the target's `__ARM_ARCH_*` macros, so that the header selects the same intrinsics as
the compiler did. The fence builtins (`__sync_synchronize`, `__atomic_thread_fence`,
`__atomic_signal_fence`) and `__builtin_bswap16/32/64`, `clz`, `ctz`, `popcount`, `parity`,
`ffs` are modelled.

**Meaning of an `asm` statement.** cverif contains a small Thumb assembler. The template, with
each operand replaced by a register cverif chooses, is assembled and executed by the same
symbolic executor that runs the binary, on a machine whose operand registers hold the C values
and whose other registers and flags hold unknowns; outputs are read back from it. The binary
is compared on what it computes, so the registers the compiler picked, and the moves it placed
around the statement, do not matter. A template that relies on a register it was not given
shows up as a difference. The text is assembled the way the compiler had it assembled: GCC
writes inline assembly for Thumb-1 targets (Cortex-M0) in the old *divided* syntax, where
`add r0, r1` sets the flags; clang, and GCC for Thumb-2, use unified syntax; `.syntax`
directives in the text are honoured. The assembler is tested against GNU as in both syntaxes.

**System instructions are events**, ordered with calls and volatile accesses, that the binary
must execute in the same order, with the same operands:

| instruction | event |
|---|---|
| `cpsid i`, `cpsie i`, `cpsid f`, `cpsie f`, `cpsid if`, `cpsie if` | by name |
| `wfi`, `wfe`, `sev`, `yield` | by name |
| `dsb`, `dmb`, `isb`, with any option | by name (the M profile executes every option as `sy`) |
| `bkpt #n` | name and number |
| `svc #n` | name and number; the registers the statement sets for the handler (local register variables, registers its text writes) must hold the same values, and those it declares as outputs or clobbers come back as unknowns, the same on both sides |
| `mrs rX, PRIMASK \| BASEPRI \| BASEPRI_MAX \| FAULTMASK \| CONTROL \| IPSR \| MSP \| PSP` | name; the value read is unknown, the same on both sides |
| `msr PRIMASK \| BASEPRI \| BASEPRI_MAX \| FAULTMASK, rX` | name; the value written must be equal |

`nop` is no event (and nothing is said about timing), and an `asm` without instructions (a
compiler barrier) has no effect. Without a `memory` clobber an event is ordered like an access
to a volatile object: the compiler may move ordinary stores across the statement, and so may
the binary. With one it is ordered like a call to an external function: memory must agree at
the instruction and is unknown after it, so a store moved out of a critical section is a
`MISMATCH`. The binary is held to this wherever the instructions appear, including those the
compiler emits for the fence builtins. In `--compare` mode, where no source says which
registers a supervisor call uses, an `svc` is compared like a call to an external function.

**Functions written in assembly.** A naked function (`__attribute__((naked))`) has no C
semantics: its body must be `asm` statements only (operands may be constants), and the
function is proved when its bytes are the assembled text — each instruction may be any
encoding of it, a branch or a literal load that names a symbol must reach that symbol, labels
and `.word`s must line up, and what follows the text must be padding (or, after a final
unconditional jump, is never executed and stays unverified, like the return value GCC appends
at `-O0`). It is reported `PROVED` with the note *by identity with the asm text* (the `"note"`
member of the function in the JSON report) and counts in both coverages. This is how a context
switch (`PendSV_Handler` saving r4-r11 on the process stack and returning with `bx lr`) is
verified. A function whose body is nothing but assembly statements that have no meaning (see
below) is `UNSUPPORTED` ("assembly: ..."), and its code counts as unverified. The callers of
either kind treat it like any external function. A compiler that sees such a routine in the
same translation unit may rely on the registers its clobber lists leave out; cverif grants a
caller exactly the caller-saved registers the routine's code leaves unchanged on its single
path from entry to return, and none if the routine branches or calls out.

**The lint.** An `asm` statement of a verified function (or of a function it calls) whose
instructions are all ordinary data processing, loads and stores is reported as `ASM-LINT`,
with the C or builtin to use instead when the statement is a known idiom (`rev` →
`__builtin_bswap32`, `clz`, `rbit`, `ssat`/`usat` → a clamp, `ubfx` → shifts and masks, ...).
The summary line counts them and the JSON report lists them under `"asm_lints"` (`file`,
`line`, `function`, `instructions`, `suggestion`). The lint does not change the score.

**Not modelled** (`UNSUPPORTED`, with the text of the statement and the reason): an
instruction that reads or writes sp, lr or pc other than a branch inside the text (in a
function that is not naked), an `msr` to `MSP`, `PSP` or `CONTROL` (which change the stack
under the running function) or to the flags, special registers other than those listed, a
reference to a symbol, an access to a peripheral register from the text, exclusive accesses
(`ldrex`/`strex`), operands wider than 32 bits or in floating-point registers, `asm goto`,
and naked functions with C statements.

**Functions that return twice.** A call to `setjmp`, `_setjmp`, `sigsetjmp`,
`vfork`, MicroPython's `nlr_push`, or any function declared
`__attribute__((returns_twice))` is proved as an ordinary call, which covers
its first return. The second return resumes the same code with the same
callee-saved registers and stack pointer (the contract of the routine), with
memory that the proofs of the intervening code show to be equal on both sides,
and with non-volatile locals that C leaves indeterminate if they were modified
in between. What is *not* the same is the binary's stack frame, which the jump
back does not restore. The proof therefore carries over to the second return
only if no path of the function stores, after the call, to a frame slot that
the code following a possibly non-zero return reads before writing it, nor
releases that slot (raises the stack pointer above it) before a later call,
which may then use it; cverif checks that over all paths and reports the
function `INCONCLUSIVE` otherwise, with none of its paths counted as coverage
(typically a `volatile` local updated before the jump and read after it).
The same verdict is given from the source's side, whatever the binary does:
a function that reads a `volatile` local after such a call and stores to one
before a later call is `INCONCLUSIVE`, since after the jump back the local
holds the value stored, not the one of the first return that the comparison
is about (a binary that kept the first value in a register reads no frame
slot, and is wrong).

When the call is in a function the compiler inlined (`nlr_push` called from a
small wrapper), the same argument is made for the function under verification,
whose frame it is, with one more condition from C11 7.13.2.1p2: the second
return is only defined while the activation that made the call is alive. Once
the source's inlined callee has returned, a jump back is undefined behaviour
and nothing is required of the binary; until then the frame slots read after
a non-zero return are checked as above. Such a call inside a loop proved by
induction is `UNSUPPORTED`.

## Current limits

cverif is at an early stage. Known gaps are reported as `UNSUPPORTED`,
`INCONCLUSIVE` or `BOUNDED` rather than silently accepted, except where noted:

- **Loops.** A loop whose trip count depends on the input is proved by
  induction when the binary loops the way the source does: cverif pairs a
  point in the source loop with one in the machine loop, finds a relation
  between the two states and proves that it holds on entry and is preserved by
  every iteration. Peeled, rotated and plainly unrolled loops are handled,
  as are loops around calls, loops made with `goto`, and loops the compiler
  tests at another point than the source does. The relation is a conjunction
  of guesses, each of which the base case and the step must prove: a machine
  location equals a source variable or expression, or is a linear function of
  one or two of them (an array walked by a pointer, an index kept as the
  distance between two pointers, an end pointer, a count running down), or a
  fact the binary relies on: the tag a rotated loop tested before its head
  where the source tests it after (`x & 3 == 0` of a pointer it follows), a
  signed bound that is not negative where the binary halves it by a shift.
  A local the loop's callees can see (a buffer handed to an iterator, an
  out-parameter filled on every iteration) is carried across the loop head
  as the same memory on both sides, at the place of the frame where the
  binary keeps it. A loop whose memory accesses the prover cannot tell apart
  within the budget is not proved, nor is one whose exit test the compiler
  replaced by a comparison of pointers that is only equivalent because no
  object is larger than half the address space.
  A dispatch loop (an interpreter's `switch` over opcodes, a scanner driven by
  a state variable) is the same proof with one path of the step per arm; every
  arm must be proved for the function to be `PROVED`, and a function with
  some arms unproved stays `BOUNDED` with no part of it counted as proved.
  A loop that calls a function that may return twice (an interpreter inside its
  exception region, re-armed by an outer loop) is proved the same way: a second
  return may come back to a call made in an earlier iteration, so no iteration
  may overwrite a frame cell read after the call, and a volatile local kept
  across the jump (or a local the binary updates in its frame cell) is given its
  value at the jump on both sides, with the cell checked to hold the local at
  every call that may jump back.
  A loop of a function the source is followed into (the binary has the callee
  inline) is cut inside the callee: the cut point names the calls that lead
  there, the relation covers the callers' locals too, and a step that leaves
  the callee goes on in the caller with the operation of the call (a call
  whose value is stored in a local, tested or returned). A loop head the
  compiler copied (one copy per way into the loop, a test duplicated by jump
  threading) has a cut point per copy, the relation at the source's loop head
  being the one of whichever copy the binary is at.
  A function with loops of its own is tried with those alone first, then with
  the loops of its callees too (a comparison loop inlined into a search loop).
  Loops unrolled with a remainder are proved too
  (clang's unroll-by-N with the remainder after the loop, gcc
  `-funroll-loops` entering a chain of copies Duff-style before it): N source
  iterations are paired with one round of the machine loop, the source runs on
  to the return when the binary leaves for its remainder, the source iteration
  a machine loop head corresponds to is found by value when the remainder runs
  first, and facts about the counters (a multiple of N, at least N from the
  bound) make the unrolled exit test provable.
  A function that calls functions with loops relies on their own proofs: the
  calls are compared as calls (see below) when the binary makes them rather
  than inlining the callee. Recursion is proved by
  assuming that the recursive calls compute what the source function computes
  (induction over the depth of recursion); a tail-recursive function, also one
  accumulating with `+`, `*` or a bitwise operation on an unsigned value, is
  first rewritten as a loop when the binary made it one, and a recursion the
  binary replaced by a closed form is proved by showing that the binary's
  value satisfies the recurrence (each recursive call is given the value the
  binary's code computes on its arguments) — as far as the prover can show it:
  linear forms are proved, products such as clang's `n * (n - 1) / 2` are
  beyond it. Vectorised loops (gcc `-O3` sums bytes a word at a time), loops
  replaced by a closed form or a library call, callees whose callers rely on
  registers the callee happens not to clobber (gcc's `-fipa-ra`), and mutual
  recursion are explored to a bound and
  reported `BOUNDED`; the text after the limit says what stopped the proof by
  induction (`induction exposed-local`, `step-failed`, `budget`,
  `no-source-loop`, ..., with the detail of the attempt that got furthest). A
  proof by induction shows that the binary computes what the source computes
  whenever the source terminates (the loop exits, the recursion ends); it does
  not show termination.
- **Pointer arithmetic.** The source is assumed not to step outside an object:
  a pointer plus an unsigned count does not wrap around the address space, a
  count that is a variable (`str + len`) is at most `PTRDIFF_MAX` bytes, since
  GCC and clang create no larger object and compile the sum as a signed
  offset, and a step back by a constant (`--s`) does not pass address zero.
  clang tests the sign of `len` before `for (s = str + len; --s >= str;)`,
  which is the source's loop only under these three.
- A function proved with its calls compared as calls (the default) is right
  provided its callees behave as their source says; see the MicroPython
  section. Termination is not proved, for loops or for recursion.
- A `static` function fitted to its callers is only recognised when the
  arguments are constants in the source (also passed on unchanged by another
  such function, up to 16 values); a compiler that derives a range from
  computed arguments still gets a `MISMATCH`, or `INCONCLUSIVE` when the
  function could not be proved through its callers either.
- Results marked `(assuming strict-aliasing)` hold for the semantics GCC and
  clang implement, which is stricter on the program than ISO C for allocated
  storage; `--standard-aliasing` shows what remains without it.
- Decided, and kept as they are:
  - the aliasing rules a source is held to by default are the compilers'
    (both tiers above), not ISO C's alone;
  - a `static` function the linker folded with an identical one is verified
    for every argument, not for what the callers of either name pass;
  - comparing the addresses of two functions (`f1 == f2`) is taken to give
    "different", as C says: a binary linked with `--icf=all`, where both
    names are one address, is a `MISMATCH` for the function that compares
    them.
- Variadic function definitions: variable arguments past the first eight
  stack words, and proofs by induction of loops in a variadic function, which
  are explored to a bound instead.
- Volatile bit-fields whose access width the AAPCS leaves open (see above), or
  whose container is wider than a word, are `UNSUPPORTED`; so is one in an
  anonymous structure inside a union with other members, which is not told apart
  from a field overlapping them.
- Inline assembly that cannot be given a meaning (see *Inline assembly*: sp/lr/pc
  outside naked functions, symbols, exclusive accesses, `asm goto`). What system
  instructions do is not modelled, only that both sides perform the same ones, and
  interrupts are not modelled at all: an interrupt handler is verified as a function of
  its own.
- Assembly is compared, not understood, where it has no meaning of its own (a routine
  proved "instruction by instruction", the two block forms above): such a routine does
  what its source does, and nothing is said about what that is. Macros and conditional
  assembly are not read.
- A GCC clone (`f.isra.0`, `f.constprop.0`) is verified on its own only when
  its interface is the source's with at most one parameter left out; other
  clones, and the pieces of a function (`.part`, `.cold`), are verified as
  part of their callers. A wrong clone has no verdict of its own (no
  interface fits) and is a `MISMATCH` in its callers.
- Variable-length arrays with more than one variable bound, and pointers to
  variable-length array types (see above).
- Volatile objects wider than 32 bits (an access to one is not a single access
  on this target).
- A callee compared as a call that receives the address of a local is taken
  to keep that address unless its own source shows that it only reads and
  writes through it (a syntactic analysis that errs towards "kept"); a
  compiler that proves more than that about a callee may release the local
  earlier than the model allows, which shows as a false `MISMATCH`.
- A library `memcpy`/`memset` into a local is taken to be able to change any
  global memory, so a value the compiler keeps across it instead of loading
  it again is a false `MISMATCH` (seen once, GCC for Cortex-M0+).
- Peripheral registers: every access the source makes to a volatile object
  must be reproduced in order, and the binary may make no other access to a
  constant address in a peripheral range (`--mmio`). An extra read through a
  *computed* address that the source never treats as volatile is not detected.
  An access is the source's when its address is proved equal to the source's on
  that path, not only when the two are the same expression: libopencm3 addresses
  USB registers as `MMIO32(x + usbd_dev->driver->base_address)`, and the binary
  uses a constant offset where the branch taken fixes the endpoint number, or
  keeps the pointer `driver` across a store of a `uint32_t` (which cannot change
  a pointer) where the source reads it again. A result that needed the
  compilers' aliasing rules for it says `(assuming strict-aliasing)`; a base
  address kept across a store that may change it is a difference.
- A local whose address was given away stays reachable, as far as the binary
  side is concerned, until the next external call even if its scope has ended.
- `malloc` and friends are ordinary external functions: the freshness of the
  memory they return is not known.
- Some compiler arithmetic is beyond the prover. 64-bit division and
  remainder by a constant are proved when they go through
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
  Misaligned halfword and word accesses, which fault on ARMv6-M, are not
  detected (only those of `ldm`/`stm`/`ldrd`/`strd` at constant addresses).
- Floating point: FPSCR is assumed to hold its reset value (round to nearest,
  no flush-to-zero; see above) and is never checked; code that reads or writes
  it is `UNSUPPORTED`, as are half-precision conversions, unions with
  floating-point members passed by value under the hard-float convention, and
  calls to external functions returning a structure of floating-point members
  larger than four bytes under that convention. Floating-point exceptions (the cumulative
  flags, traps) and the `errno` of math functions are not modelled. Lazy
  stacking of the floating-point context and FPCCR are out of scope. Contracted
  `a * b + c` is a mismatch (build with `-ffp-contract=off`).
- `<math.h>` functions other than `fabs`, `sqrt`, `fma`, `fmin`, `fmax`,
  `trunc`, `floor`, `ceil`, `round`, `rint` and `nearbyint` are ordinary
  external calls.
- An object with internal linkage that the compiler removed after working out
  its contents across functions (a static written only in dead code, or only
  with the value it already holds), or stored in a representation of its own
  (LLVM keeps a static that only ever holds its initial value or one other
  constant as a one-byte flag, and may split a structure into separate objects),
  cannot be
  located in the binary: functions whose results depend on it, or that store to
  it, are `UNSUPPORTED`.
- Whole firmware: link-time optimisation removes most of what identifies a
  function (file symbols, names, boundaries), so little beyond exported entry
  points is proved for LTO builds. Function-local statics of the same name in
  several files (GCC's `name.N`) cannot be told apart from an `nm` listing
  alone. Initialised data is compared object by object; code that reads
  constant data is proved against the image's bytes, so a changed table shows
  up as a `DATA` difference, not in each function reading it.
- The C front end is its own implementation and uses built-in versions of the
  common standard headers; unusual GNU extensions may not parse. When the
  binary names its compiler, `long` is a type distinct from `int` for the
  aliasing rules, as both GCC and clang treat it (and `int32_t` is the
  compiler's: `long` for GCC); when it names none, `int` and `long` are
  assumed to alias.
- Constant time: instruction timing only (no caches, predictors, bus or power and EM side
  channels); public pointers are assumed not to point into secret memory; all of memory counts
  as secret after a call given secrets; `memcpy`/`memmove`/`memset` are trusted by name; not
  checked in `--compare`.  See [Constant-time code](#limits-of-the-constant-time-claim).

## Building and testing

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
  handler); `tests/asm_roundtrip.rs` checks the assembler against GNU as, and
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
`tests/core_fuzz.rs` checks the term normaliser and the prover against an
independent reference evaluator. `tests/certify.rs` verifies part of the corpus
with `--certify`; `CVERIF_CERTIFY=1 cargo test --release` certifies every proof
of the whole suite.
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

## License

MIT
