# Assembly

## Assembly sources

A `.s` or `.S` file on the command line (GNU `as`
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
compared nor counted). Where the routine is followed by its section's literal
pool (at a `.ltorg` or `.pool` of the routine, or at the end of the file when
it is the last code of its section), the pool's words are the source's when
each is a literal of this routine or of an earlier routine of the section,
placed there since the last pool, whose `ldr rX, =value` loads it and was
compared with its value: a routine that ends in a `bl` and so runs on into
the pool is proved, but a word no such load of the source has, or anything
between the last instruction and the pool other than alignment padding, is a
`MISMATCH`. The result is `PROVED` with `(assembly: every
instruction is the source's)` and `"assembly": true` in the JSON; a
difference is a `MISMATCH` at the address; an instruction or directive the
front end does not know is `UNSUPPORTED`, never equal. Callers treat the
routine as an external function, as before.

Comments are GNU `as`'s for ARM: `/* ... */`, `//` and `@` to the end of the
line anywhere, and `#` to the end of the line where a statement may start
(at the start of a line, after a `;` or after a label; `adds r0, #1 # text`
is an error for GNU `as` and here). Such a `#` line may also be something
else: when the build preprocesses the file (a `.S` file, or `-x
assembler-with-cpp`), a `#` that is the first thing of a line starts a
preprocessor directive. So what a `#` line means depends on how the file is
built:

- A file of a compilation database (`--compile-commands`) is read as its
  command builds it: the last `-x assembler` or `-x assembler-with-cpp`
  before the file decides, else the suffix as the compiler driver takes it
  (`.s` is not preprocessed, `.S` is), and an assembler run on its own
  (`arm-none-eabi-as`) preprocesses nothing. In a file that is not
  preprocessed every `#` line is a comment, `#if 0` and `#define` included,
  as it is for GNU `as`.
- Of a file named on the command line, or one its command preprocesses, a `#`
  line is taken as a comment where it is one both ways: `# some text` and
  `# 5 "file"` are, because the preprocessor passes on what it does not know
  and GNU `as` then drops it. A line that starts with a directive of the
  preprocessor (`#if`, `# define`, `#include`, ...), and a `#` comment that
  holds `/*` or ends in `\`, is read differently by the two: the file is
  not read, with a warning that names the line, and its routines are not
  verified. Give the build's compilation database, or preprocess the file
  first.

A file that starts with `#NO_APP` (which makes GNU `as` read it without
removing comments or blanks) is not read.

A routine defined by a plain global label (`.global f` and `f:` without
`.type f, %function`) has an untyped symbol (`STT_NOTYPE`) in the image. It is
taken as a function entry all the same when the source declares a function of
that name, the label lies in code, no function symbol is already at its address,
and a Thumb `bl` of the image reaches it: calls to it are compared as calls,
and the routine is verified like a typed one. Its extent runs to the next
symbol that is not a local label, or to the end of its section.

When several assembly files define a routine of one name, the linker kept one
of the definitions, and the binary must be that one. Where one of them is
`.global` and every other is `.weak` (a startup file's default
`Reset_Handler` next to the firmware's own), the linker keeps the global one
whatever the order of the objects, so the binary is compared with it alone,
whatever the order of the files: a binary that has the code of the weak
definition is then a `MISMATCH`, which says so. (`.weak` makes a symbol weak
whether or not `.global` names it too, as for GNU `as`.) In any other case
the sources do not say which definition the link kept (of two weak ones it is
that of the first object linked; of two global ones only one can have been
linked): the result is `PROVED` when the binary is one of them, instruction
for instruction, and a `MISMATCH` when it is none. With more than one
definition the result names the file of the one compared (`the definition of
FILE`). This is between assembly files: a name a C source defines is compared
with the C definition, as before.

When a routine occurs at several addresses under one name, the verifier
checks each address independently. The lowest address uses the plain name
and later entries appear as `name @ address`. Selecting `--only name`
includes every copy. For replicated routines in the same assembly source,
the verifier pairs copies by increasing address for branch targets and
shared literal pools. Aliases at one address get a single verdict.

Supported: labels, numeric local labels, `.` (the location counter: `b .`,
`bne . + 4`, `ldr r0, =.`, `.word . - start` for labels of the routine),
`.equ`/`.set` (a name may be used before the statement that gives it its value,
as in KeepKey's `teq r3, svc_firmware_unpriv` followed by `.set
svc_firmware_unpriv, 9`, when the file gives it exactly one value, a constant of
numbers and names defined before it: GNU as resolves such a use once the file is
read; a name used before two definitions, or before one that is not a
constant, is an error), absolute expressions as GNU as evaluates them (`#~7`,
`#(1 << 4) | 3`: numbers and `.equ` names with unary `- + ~`, parentheses and
`* / % << >> | & ^ ! + -` by GNU as's precedence, on 64 bits; numbers as GNU
as reads them, see [Numbers](#numbers); an immediate the written
instruction cannot encode is the opposite instruction's, as GNU as makes it:
`and r0, r0, #~7` is `bic r0, r0, #7`, `add r0, r0, #-4` is `sub r0, r0, #4`,
likewise `orr`/`orn`, `mov`/`mvn`, `adc`/`sbc` and `cmp`/`cmn`), `movw rX,
#:lower16:value` and `movt rX, #:upper16:value` (the halves of an address are
compared with the binary's immediates once the routine is placed; a name that
may stand for two places is not compared), the data
directives (`.word .long .4byte .short .hword .2byte .byte .space .skip .ascii
.asciz .string`, and `. = . + n`, n zero bytes), `.align .balign .p2align`, `.pool .ltorg`, the directives that
emit nothing (`.thumb_set` among them), GNU macros (`.macro name params` /
`.endm` with `p:req`, `p:vararg` and `p=default` parameters, positional and
keyword arguments, arguments in parentheses as GNU as splits them (`m r3, 0,
(((8) + (16*16)) + (4))` passes `(((8)+(16*16))+(4))`: a blank next to a
parenthesis is dropped, one inside parentheses does not end the argument, a
comma always does), `\p`, `\()` and `\@` in the body, `.exitm`, `.purgem`,
invocations inside macros), `.rept n` and `.irp p, values` up to `.endr`,
and the instructions of the Thumb decoder: data processing with
immediate, register and shifted-register operands, `movw movt mul mla mls udiv
sdiv umull umlal umaal smull smlal ubfx sbfx bfi bfc`, loads and stores,
`push pop ldm ldmdb stm stmdb` under every name GNU as has for them (see
[Loads and stores of several registers](#loads-and-stores-of-several-registers)),
branches, `cbz cbnz tbb tbh`, `it` blocks, `adr`, extends, `rev*`, `clz`, `rbit`, and
the system instructions of the table below.

For `uxtb uxth sxtb sxth` and the corresponding extend-and-add forms
(`uxtab uxtah sxtab sxtah`), the reader compares the optional right
rotation of the source register. The allowed amounts are 0, 8, 16 and
24 bits. For example, `uxtb r1, r0, ror #8` extracts the second byte of
`r0`. The same rotation applies to `uxtb16 sxtb16 uxtab16 sxtab16`.

For `ldrd` and `strd`, the reader checks both registers, the immediate
offset and any writeback. GNU spelling can omit the second register
when it follows the first, as in `ldrd r0, [r1]`. For `tbb` and `tbh`,
the reader checks the base and index registers and compares each table
entry in the source with the corresponding byte or halfword. Expressions
like `.byte (target - table)/2` require both labels in the same routine.

### Numbers

A number is read as GNU as reads it, in an assembly file and in the text of
an `asm` statement alike (one reader, compared with GNU as 2.47 spelling by
spelling):

- `0x` or `0X` and hexadecimal digits, `0b` or `0B` and binary digits, a
  leading `0` and octal digits (`010` is 8; `08` is not a number), decimal
  digits otherwise, and a character `'a'`.
- A C suffix may follow: `u`, `l`, `ll`, `ul`, `ull`, `lu` or `llu`, each
  letter in either case (`0x12345678u`, `0x12345678UL`: what a macro shared
  with a C header expands to). The suffix changes nothing: the value, the
  size of the datum and the arithmetic of the expression (64 bits, `/` and
  `%` signed, `>>` logical) are those of the number without it.
- Anything else is not a number and the statement is `UNSUPPORTED`, as it is
  an error for GNU as: `5uu`, `5lul`, `5z`, `5h`, `08`, `1B`. `1b` and `1f`
  are references to the local label `1`, in lower case only.
- A statement written in capitals (`MOVS R0, #0X1FU`) is read in lower case
  but for what the case of a letter says: a character (`'A'` is 65), the
  name of a symbol or of a value (`.equ MASK, 3` does not define `mask`),
  and `1B`.

Not read, though GNU as takes them (each with a warning or silently): a
number of more than 64 bits (GNU as truncates it), one of more than 32 bits
written out in an assembly file, `0x` without a digit (0 for GNU as), a
character written with a backslash (`'\''`) or without its closing quote, a
division by zero (GNU as warns and goes on), comparisons and `&& ||`.

### Loads and stores of several registers

`ldm ldmia ldmfd`, `ldmdb ldmea`, `stm stmia stmea`, `stmdb stmfd`, `push`
and `pop` are the instructions GNU as makes of them, in each syntax and with
`.n` or `.w`, and what GNU as refuses is `UNSUPPORTED` (the inline assembler
is compared with GNU as 2.47 on every combination of name, width, base,
write-back and list):

- LR and PC are registers of a list like any other in the 32-bit
  instructions: `ldmia r0, {r4, lr}` is `e890 4010`. A load may not have
  both, a store may not have PC, no list has SP, and the base may not be in
  the list of a transfer that writes it back.
- With one register in the list the instruction is the `ldr` or `str` that
  does the same, never an `ldm` or `stm` of one register (which is
  UNPREDICTABLE in 32 bits): `ldmia r0, {r4}` is `ldr r4, [r0]`, `push {r8}`
  is `str r8, [sp, #-4]!`. A binary that has the UNPREDICTABLE instruction
  there is a difference. In compiled code, whose instructions are executed
  and not compared one by one, an UNPREDICTABLE transfer of several
  registers (one register, LR with PC, the base written back while it is in
  the list) is not an instruction either: the function is `UNSUPPORTED`.
- The 16-bit `ldmia` / `stmia` are chosen as GNU as chooses them: a store
  with `!`, a load with `!` exactly when the base is not loaded. In the
  older syntax they are the only ones, and write the base back whatever the
  statement says.
- Inside an IT block, an instruction that loads PC must be the last (the
  rule for any branch; GNU as lets the 16-bit `pop {..., pc}` through, cverif
  does not).

Stricter than GNU as, which only warns or errs silently: a 16-bit `stmia`
whose base is in the list without being its lowest register (the value
stored is UNKNOWN), and `ldmia sp, {rt}` / `stmia sp, {rt}` of a register
above r7 (GNU as 2.47 assembles `stmia sp, {r8}` to `ldr r0, [sp]`).

In the older divided syntax
(`.syntax divided`, GCC's default for ARMv6-M) a 16-bit instruction written
without `s` is the flag-setting one, and a width suffix (`.n`, `.w`) is an
error. Not supported: `.irpc`, `.altmacro`,
macro arguments whose meaning depends on GNU's blank and quote stripping
otherwise (an error, not a guess), conditional assembly, expressions with symbols beyond
symbol ± constant and the label differences above, comparisons and `&& ||` in
expressions, ARM state, floating point.

## Assembly statements inside a C function

Assembly statements inside a C function are compared as a block in two
cases. A statement that never falls through (it ends in `b`, `bx`,
`pop {..., pc}` or another load of several registers with PC among them:
MicroPython's `nlr_jump` restores the registers from a buffer and returns
through the saved link register) ends the path like a call to a function
that does not return: the binary must reach these instructions, with the
statement's input operand in a register and with the memory the source has
at that point. A last instruction that an `it` of the statement makes
conditional (`it ne` / `bxne r0`) falls through when the condition does not
hold: such a statement is not one of these, and the binary may not have the
statement's instructions in an IT block of its own. Nor is a statement that
branches to the function's own code outside itself (`b label`, with the
label in a later statement): it comes back to C. `ldr sp, =symbol` as the first statement of a naked
function (a reset handler) is a stack switch, after which the C body is
verified for any stack. In both cases the instructions must be in the
function's code exactly once, nothing may jump into their middle, and such a
function is never followed into from a caller. A naked function whose C body
runs off its end stops there, with everything it did compared.

A naked `void` function declared `noreturn` can also be checked as C when
its body is a straight line of direct calls ending in a call declared
`noreturn`. The binary must pass the entry stack pointer unchanged at each
call. The proof compares calls, arguments and memory under the usual calling
convention, up to the last call. It depends on that callee never returning.
This check applies only to the supplied binary.

A body made of assembly statements in a function that is *not* naked is given the
meaning its instructions have (see below) where every statement has one; otherwise it
remains `UNSUPPORTED` ("assembly: ..."), its code counts as unverified, and its callers
treat it like any external function. A compiler that sees such a routine in the same
translation unit may rely on the registers its clobber lists leave out; cverif grants a
caller exactly the caller-saved registers the routine's code leaves unchanged on every
path from entry to return (round its loops too, and through the routines it calls), and
none if it jumps out of its code or cannot be followed.

## Inline assembly with a meaning

Firmware cannot do without some assembly — masking interrupts, barriers, special registers,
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
the floating-point registers `t`, `w`, `x` (below),
`=`, `+`, `&`, matching digits, `[name]` operands, the `%c`, `%n`, `%a`, `%P` modifiers and `%=`;
local register variables `register int r0 asm("r0")`), as are `__attribute__((naked))`
functions and file-scope `asm` (accepted and ignored: the code it defines has no C source and
counts as unproved binary). The real CMSIS `cmsis_gcc.h` parses and its intrinsics are proved:
the compiler predefines that cverif derives from the binary (see [micropython.md](micropython.md#what-the-numbers-say))
include the target's `__ARM_ARCH_*` macros, so that the header selects the same intrinsics as
the compiler did. The CMSIS 3 core headers that SDKs vendor (`core_cm0.h`, `core_sc000.h`
with `core_cmInstr.h` and `core_cmFunc.h`: compiler detection with armcc's embedded
assembler functions in the branches not taken, include guards on names reserved for the
implementation, bit-field register unions) are read too, and what an application does with
them is proved (`tests/corpus/cmsis_core`), given what the build was: the toolchain's
include directories (without them cverif reads its own `<stdint.h>`, and which reserved
names the real one defines is not known, so the guards are not_sure), the compiler where the
image does not name it (`--compiler`: the header has no branch for no compiler) and the
options where it does not record them (`--options`, as for clang). The results name what is
missing (see [usage.md](usage.md#not-sure-what-only-the-compiler-knows)). The fence builtins (`__sync_synchronize`, `__atomic_thread_fence`,
`__atomic_signal_fence`) and `__builtin_bswap16/32/64`, `clz`, `ctz`, `popcount`, `parity`,
`ffs` are modelled.

### GNU file-scope register variables

A function can read a 32-bit integer declared at file scope with
`register unsigned offset __asm__("r8");`. The source and the machine
use the same entry value of the named register, which must be one of
`r4` through `r11`. The verifier still checks preservation at return.
An ordinary declaration with an assembler label and no `register`
continues to name a linker symbol.

A function that reads the variable makes no call and has no inline
assembly. Register writes, volatile or atomic declarations and taking
the variable's address remain unsupported.

A function defined after the declaration does not change the register:
the register is the variable, and no source that is read assigns it. The
code a call reaches may read the variable (a function defined elsewhere
as well as one of the program), so each call such a function makes is
compared with the register as well as with its arguments: the binary
must leave in it what it found there. A binary that keeps something else
in the register around a call is a `MISMATCH`, even if it puts the old
value back before it returns.

A function that calls one that reads the variable passes it on, also
where the read is several calls down. The source says what the variable
holds at such a call only where nothing the calling function runs can
have changed it since that function was entered: it is then the value
the register had on entry. That is so where every function the caller
can reach is defined in the sources given, in C that is read in full
(no source that is read writes the variable), and where each function
on the way down to the read is defined after the declaration, so that
the compiler keeps the register for the variable there. The callee's
read is then compared with that value, also where the binary has the
callee inline. Otherwise the call is `UNSUPPORTED` ("call with implicit
file-scope register inputs ..."), with the reason: the caller also
reaches a function defined elsewhere or one the linker may replace (GNU
C lets such code assign the variable), a call through a pointer, or
assembly, or a function on the way is defined without the declaration.
The compiler's own operations (`__builtin_bswap32`, a bit count, a
barrier) are no such code.

## Meaning of an `asm` statement

cverif contains a small Thumb assembler. The template, with
each operand replaced by a register cverif chooses, is assembled and executed by the same
symbolic executor that runs the binary, on a machine whose operand registers hold the C values
and whose other registers and flags hold unknowns; outputs are read back from it. The binary
is compared on what it computes, so the registers the compiler picked, and the moves it placed
around the statement, do not matter. The text may load the address of one of its own labels
(`ldr r1, =table`), branch through a table of its own (`tbb` / `tbh`: a target outside the
text, known only as it runs, makes the path `UNSUPPORTED`) and hold data given by an
expression over its labels (`.byte (wait_1 - base)/2`, whose value must not depend on where
the text is placed, as GNU as requires). A static function whose body is such a statement is
executed where the compiler inlined it, like any other; a loop in the text whose count
nothing bounds makes the function `BOUNDED`. A template that relies on a register it was not given
shows up as a difference. The text is assembled the way the compiler had it assembled: GCC
writes inline assembly for Thumb-1 targets (Cortex-M0) in the old *divided* syntax, where
`add r0, r1` sets the flags; clang, and GCC for Thumb-2, use unified syntax; `.syntax`
directives in the text are honoured. The assembler is tested against GNU as in both syntaxes.

One direct register read has an explicit meaning at function entry. For example,

```c
unsigned read_base(void) {
    unsigned out;
    __asm__ volatile("mov %0, r9" : "=r"(out));
    return out;
}
```

Here cverif compares the result with the incoming value of `r9` and checks
that the binary preserves the register. The move must be the first operation
in a non-naked function with no calls or other assembly. It can read `r4`
through `r11` into a single ordinary 32-bit integer local with constraint
`=r`, `=l` or `=h`, with no inputs or clobbers. A named output works too.
The move itself does not reserve a register in callers. A call to the reader
requires the same register guarantees as a [file-scope register
variable](#gnu-file-scope-register-variables), including when inlined.

For a Thumb `mov Rd, pc` into `r0` through `r12`, cverif pairs the read
with the instruction reached on that path in the binary. The result is the
instruction address plus four, even at a halfword offset. An assertion
handler can also record `__builtin_return_address(0)`, the entry value of
the function's link register. Higher levels and reads inside a call whose
body the verifier follows remain unsupported.

An operand can live in a register of the floating-point unit, with GCC's ARM constraints
`t` (s0-s31), `w` (the same registers; d0-d15 for a `double`) and `x` (s0-s15, d0-d7), alone
or tied to such an output by a matching digit:

```c
static inline float fast_fabsf(float x) { float r; __asm__("vabs.f32 %0, %1" : "=t"(r) : "t"(x)); return r; }
static inline int fast_roundf(float x) { int i; __asm__("vcvtr.s32.f32 %0, %1" : "=t"(i) : "t"(x)); return i; }
```

A `float`, or another scalar of 32 bits (GCC keeps an integer there, the result of a
conversion for instance), is in a single-precision register, written `%0`; a `double` is in
a double-precision one, written `%P0`. The text may hold the unit's instructions on
registers: `vabs`, `vneg`, `vsqrt`, `vmov` (between two registers of the unit, or a
single-precision one and a core register), `vadd`, `vsub`, `vmul`, `vdiv`, `vnmul`, the
multiply-accumulate and fused forms (`vmla` ... `vfnms`), `vcvt` and `vcvtr` between the
formats and to and from 32-bit integers, `vcvta/n/p/m`, the `vrint` forms, `vmaxnm`,
`vminnm`, `vcmp`, `vcmpe` and `vmrs APSR_nzcv, fpscr`, with a condition inside an IT block.
They mean what the same instructions mean in the binary (see
[floating-point.md](floating-point.md)); one the core's unit lacks traps on both sides. The
registers of the unit that are not operands hold unknowns, and a register named as a clobber
(`"s0"`, `"d8"`) is not given to an operand. Not given a meaning (`UNSUPPORTED`): a `double`
written without `%P` (GCC then names the single-precision register that is its low half,
clang the double-precision one), a 64-bit integer in such a register, a constraint that
leaves the compiler the choice between such a register and another place (`"tr"`), a local
register variable bound to one, the loads and stores of the unit (`vldr`, `vpush`, ...) and
the FPSCR other than to copy the flags of a comparison.

## System instructions

System instructions are events, ordered with calls and volatile accesses, that the binary
must execute in the same order, with the same operands:

| instruction | event |
|---|---|
| `cpsid i`, `cpsie i`, `cpsid f`, `cpsie f`, `cpsid if`, `cpsie if` | by name |
| `wfi`, `wfe`, `sev`, `yield` | by name |
| `dsb`, `dmb`, `isb`, with any option | by name (the M profile executes every option as `sy`) |
| `bkpt #n` | name and number |
| `svc #n` | name and number; the registers the statement sets for the handler (local register variables, registers its text writes) must hold the same values, and those it declares as outputs or clobbers come back as unknowns, the same on both sides |
| `mrs rX, PRIMASK \| BASEPRI \| BASEPRI_MAX \| FAULTMASK \| CONTROL \| IPSR \| MSP \| PSP \| MSPLIM \| PSPLIM` | name; the value read is unknown, the same on both sides |
| `msr PRIMASK \| BASEPRI \| BASEPRI_MAX \| FAULTMASK \| MSPLIM \| PSPLIM, rX` | name; the value written must be equal |
| `msr PSP, rX` | compare the destination and operand under [privileged MSP entry](#initializing-an-inactive-process-stack) |

`nop` is no event (and nothing is said about timing), and an `asm` without instructions (a
compiler barrier) has no effect. Without a `memory` clobber an event is ordered like an access
to a volatile object: the compiler may move ordinary stores across the statement, and so may
the binary. With one it is ordered like a call to an external function: memory must agree at
the instruction and is unknown after it, so a store moved out of a critical section is a
`MISMATCH`. The binary is held to this wherever the instructions appear, including those the
compiler emits for the fence builtins. In `--compare` mode, where no source says which
registers a supervisor call uses, an `svc` is compared like a call to an external function.

For a supervisor call with a memory clobber, an input in `r0`–`r3` or
`r12` can point into a local object, as a system call wrapper passes a
buffer. The verifier matches the address to a live stack slot and
checks the initialized bytes of the whole object at the call, also for
a pointer to one element or member; padding and bytes the source never
wrote are not compared. The handler can change those bytes, so a later
read must account for the new contents. For instance, if the input
points to a two-word array initialized with `{x, 7}`, returning `7`
after the call can differ from returning the second word. The local
stays reachable: every later call and every later statement with a
memory clobber is checked the same way, whether or not it is given the
pointer.

Without a memory clobber the statement declares that the handler reads
and writes no memory, and the compilers take it at its word: GCC does
not store the local before the instruction and uses its old value after
it. Nothing then ties the local to a stack slot, and the function is
`UNSUPPORTED` with a message that names the local and the missing
clobber. Add `"memory"` to the clobbers of a statement whose handler
uses the pointer. A local that an earlier call or statement was given
is already matched with its slot; the statement is then compared as
declared, as it is for a pointer to a static object: the binary may
keep the object's value in a register across it.

### Initializing an inactive process stack

Startup code running with privilege on the main stack can call CMSIS
`__set_PSP(top)` without changing its current frame. If the calling
environment guarantees this entry state, select the affected functions
and supply `--assume privileged-msp`. This example checks only the
startup routine.

```sh
cverif --cpu cortex-m3 --strict-stack --only init_process_stack \
  --assume privileged-msp init.o expanded.c
```

The option applies to each function entry in the run. The text and JSON
reports list the precondition, and each function that uses it names it
in `assumes`. The write is an ordered event. The binary must write the
same register with the same 32-bit operand. The active stack pointer
(r13) still refers to MSP, so the usual stack checks apply. A later
`mrs` remains a separate read of an unknown value.

By default, or after `--no-assume privileged-msp`, the active stack is
unknown and a PSP write stays `UNSUPPORTED`. The verifier also stops at
a PSP write when it has lost track of the entry state, for example after
an opaque call, `svc`, `bkpt`, an assembly block compared by identity,
or a proof resumed at a loop cut. Writes to MSP and CONTROL remain
`UNSUPPORTED` under either setting.

## Functions written in assembly

For a naked function (`__attribute__((naked))`) written entirely in `asm`, cverif
compares the statements in source order. Immediate operands can include the linked
address of a global symbol, an unsigned byte offset added to that address, or a member
address at a fixed base. The literal must match the exact address, including its low bit.
An unresolved address leaves the function `UNSUPPORTED`.

The function is proved when its bytes are the assembled text — each instruction may be any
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
caller exactly the caller-saved registers the routine's code leaves unchanged on every
path from entry to return (round its loops too, and through the routines it calls), and
none if it jumps out of its code or cannot be followed.

## The lint

An `asm` statement of a verified function (or of a function it calls) whose
instructions are all ordinary data processing, loads and stores is reported as `ASM-LINT`,
with the C or builtin to use instead when the statement is a known idiom (`rev` →
`__builtin_bswap32`, `clz`, `rbit`, `ssat`/`usat` → a clamp, `ubfx` → shifts and masks, ...).
The lint skips statements that depend on implicit register inputs. For example,
`mov %0, r9` reads a value that plain C arithmetic cannot supply. A scratch
register written by the statement before it is read still allows a suggestion.
The summary line counts them and the JSON report lists them under `"asm_lints"` (`file`,
`line`, `function`, `instructions`, `suggestion`). The lint does not change the score.

## Not modelled

Not modelled (`UNSUPPORTED`, with the text of the statement and the reason): an
instruction that reads or writes sp, lr or pc other than `mov Rd, pc`, a branch inside the text or a
write of LR by a statement that names `lr` among its clobbers (below) (in a
function that is not naked), an `msr` to `MSP`, `CONTROL`, `PSP` without
[privileged MSP entry](#initializing-an-inactive-process-stack), or the flags, an `mrs` of `APSR` or `xPSR` (CMSIS
`__get_APSR`: the flags the compiler's code left, which the source does not say), special
registers other than those listed, a
reference to a symbol, an access to a peripheral register from the text, exclusive accesses
(`ldrex`/`strex`), operands wider than 32 bits in core registers (and in floating-point
registers, what the section on the meaning of a statement lists), `asm goto`,
and naked functions with C statements outside the two cases above.

A statement that names `lr` (or `r14`) among its clobbers may write LR: the
compiler then keeps nothing there across the statement, the return address
included, and no C reads what the statement leaves in it. `ldmia %0, {r4,
lr}` with the clobbers `"r4", "lr"` is a load of two words like `ldmia %0,
{r4, r8}`. Without the clobber the statement stays `UNSUPPORTED`, as does an
instruction that reads LR, and one that also reads or writes SP or PC: `bl`,
`pop {r4, lr}`, and `ldmia %0, {r4, pc}`, which is a branch.
