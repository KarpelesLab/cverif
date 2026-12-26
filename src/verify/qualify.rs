//! Qualification of a routine of the image as a C library routine, by proof.
//!
//! A call that the compiler made for what a library routine does (`memcpy` for a structure
//! assignment, `__aeabi_memclr` for a cleared array, the program's own `strlen` taken as
//! pure) is only that where the code the call reaches does it.  Nothing here is taken from a
//! name: the routine is the code at the address the binary calls, and the name only says
//! which contract to try.  The code is proved to meet the contract for every argument and
//! every memory content the contract covers, by symbolic execution of its instructions with
//! loops proved by induction; anything that is not proved leaves the routine unqualified.
//!
//! # The contracts
//!
//! Each contract states what a caller observes: the value returned, the bytes of memory
//! after the call, the registers the procedure call standard has the callee keep (r4-r11,
//! the stack pointer, s16-s31 where there is a floating-point unit), the return to the
//! caller, and which memory the routine may read and write at all.  Inputs: the argument
//! registers and memory at entry (`M0`, unknown, `E0` below).
//!
//! * Copy (`memcpy`, `memmove`, `__aeabi_memcpy{,4,8}`, `__aeabi_memmove{,4,8}`) of `n`
//!   bytes from `s` to `d`: afterwards the byte at `x` is `M0[s + (x - d)]` for `x` in `[d,
//!   d + n)` and `M0[x]` elsewhere; `memcpy`, `memmove` return `d`.  Domain: neither block
//!   wraps around the end of the address space (C has no such object), and for the
//!   `memcpy` forms the blocks do not overlap (C11 7.24.2.1).  Stores only to bytes of
//!   `[d, d + n)`; loads only of bytes in an aligned word that holds a byte of `[s, s + n)`.
//! * Fill (`memset`, `__aeabi_memset{,4,8}`, `__aeabi_memclr{,4,8}`) of `n` bytes at `d`
//!   with the low byte of `c` (zero for `memclr`): the byte at `x` is that byte in `[d, d +
//!   n)`, `M0[x]` elsewhere; `memset` returns `d`.  Stores only to `[d, d + n)`, no loads.
//!
//! A copy or a fill may also be proved with a precondition: its blocks (`d`, and `s` for a
//! copy) aligned to 2, 4 or 8 bytes (the field `align`, see `with_align`).  The name never
//! gives it (that the run-time ABI promises the `4` and `8` forms aligned blocks is a promise
//! of their callers, which nothing here can see kept): the precondition is the first one
//! the code is proved under (see `verify::library_routine` for the order of trials), and a
//! result that rests on the routine is PROVED only where every call of it the binary makes
//! is proved to pass blocks aligned so (`verify::unproved_library`); elsewhere the routine
//! may trap, or do anything, and the result is not PROVED.
//! * Strlen of `s`: the value `L` returned has `M0[s + L] == 0` and every byte before it
//!   non-zero (so it is the length, the least such offset); memory is unchanged and nothing
//!   is stored.  Domain: a zero byte at some `Z >= s` (the string ends before the end of the
//!   address space).  Loads only of bytes in an aligned 8-byte block that holds a byte of
//!   the string, its terminator included: the byte `b` is in the aligned block of some
//!   `c >= s` with every byte of `[s, c)` non-zero.  (An aligned 8-byte block never crosses a
//!   protection region: the M-profile MPU's regions are at least 32 bytes, aligned to their
//!   size on ARMv6-M and ARMv7-M (their subregions too) and to 32 bytes on ARMv8-M, as are
//!   the SAU's; nor a region of the memory map, nor the end of a memory, whose sizes and
//!   bases are multiples of far more.  So such a load cannot fault where the string can be
//!   read, as a doubleword load of a string routine (newlib's `strlen` for ARMv7E-M) relies
//!   on; what it reads past the terminator cannot change the result, which is pinned to `L`
//!   above.)
//! * Strncpy (`strncpy(d, s, n)`, C11 7.24.2.4): with `Z` the offset of the source's
//!   terminator or `n`, whichever is less, the byte at `x` is `M0[s + (x - d)]` for `x` in
//!   `[d, d + Z)`, zero in `[d + Z, d + n)`, `M0[x]` elsewhere; it returns `d`.  `Z` is an
//!   unknown with the domain `Z <= n`, `M0[s + Z] == 0` where `Z < n`, and every byte of
//!   `[s, s + Z)` non-zero (a statement about every byte, assumed only as instances: at each
//!   byte a path loads and at the byte the memory goal is about); every argument has one
//!   such `Z`, so what is proved for every `Z` the domain allows is proved for it.  Domain:
//!   neither `[d, d + n)` nor `[s, s + Zc)`, `Zc = min(Z + 1, n)` (what C reads of the
//!   source), wraps, and they do not overlap.  Stores only to `[d, d + n)`; loads only of
//!   bytes in the aligned 8-byte block of a byte of `[s, s + Zc)` (the argument of `strlen`).
//! * Strchr (`strchr(s, c)`, C11 7.24.5.2), `ch` the low byte of `c` (C converts it to
//!   `char`): with `Z` the offset of the string's terminator (an unknown with the domain
//!   `M0[s + Z] == 0` and every byte of `[s, s + Z)` non-zero, the latter assumed only as
//!   instances, as for `strncpy`: every string has one such `Z`, its length), it returns a
//!   null pointer where no byte of `[s, s + Z]` (the terminator included) is `ch`, else
//!   `s + i` with `i <= Z`, `M0[s + i] == ch` and no byte of `[s, s + i)` `ch`: the first.
//!   Domain: `[s, s + Z]` does not wrap, and `s` is not a null pointer (it points to an
//!   object, C11 6.3.2.3p3).  Memory is unchanged and nothing is stored; loads as for
//!   `strlen` (a byte of the string, the terminator included, may be read whatever the
//!   character found: C requires the whole string to be there).
//! * Memchr (`memchr(s, c, n)`, C11 7.24.5.1), `ch` the low byte of `c`: with `W` the
//!   offset of the first byte of `[s, s + n)` that is `ch`, or `n` where none is (an unknown
//!   with the domain `W <= n`, `M0[s + W] == ch` where `W < n`, and no byte of `[s, s + W)`
//!   `ch`, the latter assumed only as instances), it returns `s + W` where `W < n`, else a
//!   null pointer.  C reads `[s, s + Wc)`, `Wc = min(W + 1, n)` (as if byte by byte, stopping
//!   at the first match: `n` may reach past the object where a match comes first).  Domain:
//!   `[s, s + Wc)` does not wrap, and `s` is not a null pointer (C11 7.24.1p2).  Memory is
//!   unchanged and nothing is stored; loads only of bytes in the aligned 8-byte block of a
//!   byte of `[s, s + Wc)` (as for `strncpy`'s source).
//! * Strrchr (`strrchr(s, c)`, C11 7.24.5.5), `ch` the low byte of `c`, `Z` as for `strchr`
//!   (the same domain): it returns a null pointer where no byte of `[s, s + Z]` is `ch`, else
//!   `s + i` with `i <= Z`, `M0[s + i] == ch` and no byte of `(s + i, s + Z]` `ch`: the
//!   last.  Memory is unchanged and nothing is stored; loads as for `strchr`.
//!
//! * Non-secure call (`__gnu_cmse_nonsecure_call`, through which GCC makes a call through a
//!   `cmse_nonsecure_call` pointer, with the target in r4 and the arguments in r0-r3): every
//!   return comes after exactly one call (`BLXNS`, see `thumb::exec`) of the address in r4 at
//!   entry, made with r0-r3 as at entry, and with nothing of the caller's left anywhere else
//!   the non-secure code can read: r5-r12 hold a constant or the target's address, the
//!   condition flags are made of constants and the target's address alone, and where there is
//!   a floating-point unit, s0-s15 hold a constant or their entry value (arguments of the
//!   hard-float standard) and s16-s31 a constant.  The call is a call through a pointer like
//!   any (`Machine::finish_call`: it may change r0-r3, r12, the flags, the caller-saved
//!   floating-point registers and memory, and keeps r4-r11 and the stack pointer, as the
//!   procedure call standard has every callee do); the routine returns the call's r0 and r1,
//!   with r4-r11, the stack pointer and s16-s31 as at entry, and accesses no memory but its
//!   own stack frame.  So a call of the routine is the source's call through the pointer (see
//!   `verify::nonsecure_call`), and leaks nothing the caller does not pass.
//!
//! * Division (`Contract::Divide`, see `euclid` for the contract): proved as steps of long
//!   division (`euclid`), or else, as below, as code that divides by calling such routines.
//!
//! The memory the routine's own stack frame takes (below the entry stack pointer) is not the
//! caller's: as everywhere in cverif (`thumb::exec`), the caller's blocks are not in it.
//!
//! # Division by a call
//!
//! A routine may divide by calling another that divides: a wrapper that refuses a zero
//! divisor and then calls libgcc's `__udivsi3`, and computes the remainder from the quotient
//! (#131).  Such a routine is run as below with the division contract's domain as path
//! condition (`d != 0`, including signed overflow with a wrapping quotient), and its calls (the
//! targets of its BL instructions, read from its code: `direct_calls`) are not followed but
//! taken for what they are proved to be (`Q::div_call`): at a call, the divisor in r1 is
//! proved to be one the contract covers on the path, and the code the call reaches is proved
//! to meet the division contract of the same signedness (`divide`, one level down, at most
//! `DIVIDE_DEPTH` levels).  Then for every input of the domain the callee returns the
//! quotient in r0 (and the remainder in r1 where it is proved to meet that contract too),
//! keeps r4-r11, the stack pointer and s16-s31, and accesses no memory but its own frame
//! below the stack pointer: so the call leaves r0 (r1) as those terms, the other registers
//! the procedure call standard lets a callee change unknown (`Machine::finish_call`, which
//! also forgets the stack below the stack pointer), and memory as it was.  That is a sound
//! account of every execution of the call, and the rest of the proof is the one below, with
//! the contract's quotient (and remainder) required of r0 (r1) at every return.  A call of
//! anything else (a routine not proved to divide, a divisor not shown to be covered, a call
//! through a register) fails the proof.
//!
//! # Searching by a call
//!
//! newlib's `strrchr` calls `strchr` from the byte after each match until it returns a null
//! pointer, and keeps the last match.  Its calls are taken, as a division routine's, for what
//! they are proved to be (`Q::chr_call`): the code the call reaches is proved to meet
//! `strchr`'s contract (one level down), memory is still `M0`, and the string passed is a
//! suffix of the routine's own (`s + j`, `j <= Z`), so in `strchr`'s domain; the call then
//! returns a null pointer with no byte of `[s + j, s + Z]` the character `r1` holds, or `s`
//! plus an unknown offset `I` (`j <= I <= Z`) whose byte is the character, with none of `[s +
//! j, s + I)` (the path forks on which; the statements about every byte are the path's, of
//! offsets from `s`, assumed only as instances), keeps what a callee keeps and stores
//! nothing.  What it loads is in the aligned blocks of bytes of the string, which the
//! contract allows.  The loop around the call is proved by induction as any, with guesses
//! for the registers it sets anew from the call's result: the start `P` of the next search
//! stays in the string and moves on (`k <= P - s <= Z`), and the match kept `L` is null with
//! no byte of `[s, P)` the character, or the byte just before `P`, which is.
//!
//! # The proof
//!
//! The code is run from its entry with every input unknown, the domain as path condition.
//! Every load and store of a path is asked to be allowed, and every return to meet the
//! contract (registers, value, and memory at a fresh address `x`: proved for an unknown
//! `x`, it holds at every address).  Calls into code of the image are followed (their
//! instructions run on the path); anything else (a call or jump out of the image's code, a
//! system instruction, a trap, a path the executor cannot follow) fails the proof.
//!
//! Loops are cut at the targets of the backward edges of the code's control flow
//! (`loop_heads`, read statically; where to cut is only a choice, see below).  A path that
//! arrives at a cut point is a *base* of an instance of the loop, and the run from there is
//! proved by induction over an invariant with an iteration count `k` (a fresh unknown):
//!
//! * every register whose value one iteration changes by a constant (`regs2 - regs1`, from
//!   a probe that runs one iteration from the base) holds its base value plus `k` times
//!   that constant, one that it leaves alone its base value, and the others any value;
//!   the stack frame is as at the base, except that unrolled copies can keep
//!   words at fixed stack offsets under the same rule as registers.
//!   A word first written inside the loop starts unconstrained (see
//!   `Q::spills`). The floating-point registers stay as at the base;
//! * world memory is `M0` with one range overlaid by what the contract puts there (the copy
//!   of the source, the fill byte): `[d, hi(k))` growing upwards, or `[lo(k), d + n)` growing
//!   downwards. The moving end is a register's value plus a fixed offset, which can include
//!   an alignment displacement shared by the iteration's stores. A loop that stores nothing
//!   leaves memory as at the base.
//!   For `strncpy`, `[d, hi(k))` with the source's bytes, or (a second invariant tried) the
//!   source's bytes on `[d, d + Z)` and zeros on `[d + Z, hi(k))`, the padding;
//! * facts guessed from the registers (a counter does not pass zero, a pointer does not pass
//!   an end, nor with room for another iteration, and stays aligned; the overlaid range
//!   stays in `[d, d + n)`; for a string, the bytes before a pointer are non-zero, which at
//!   the terminator `Z` says the pointer does not pass it; a register the iteration loads
//!   holds what memory holds where a moving register points, a word loaded ahead to be
//!   tested in the next iteration, or holds it in the bits a shift by an amount the loop
//!   keeps leaves, the last word of a copy from a misaligned source that the next store
//!   combines with the next word) are kept where they are inductive (Houdini: every fact
//!   that fails at the base or after a step is dropped, and the step is checked again with
//!   the others, until none fails).  A fact about a register the invariant leaves free is
//!   asked of the register's value in the state at hand.
//!
//! Base: at the base arrival the state is the invariant's for `k = 0` (memory compared at a
//! fresh address, each fact proved).  Step: from every state the invariant describes (the
//! base's path condition, which is about values fixed before the loop, and the facts at
//! `k`), every path either arrives at the cut point again in the invariant's state for `k +
//! 1` (registers, memory, frame, facts), or goes on to a return (the contract) or to another
//! cut point (a new base, proved the same way).  Facts that say something of every byte of
//! a range ("every byte of `[s, p)` is non-zero") are kept as formulas over a variable and
//! assumed only as instances: at the fresh address of the goal being proved and at `Z`, which
//! is sound (an instance of a universal statement holds).  By induction every arrival at a
//! cut point of every execution is in the state of its instance's invariant, so the paths
//! explored cover every execution within the domain, and each one's accesses and result are
//! proved as the contract asks.  That is what the routine does where it returns; that it
//! returns is proved too: no path that comes back to the head can be taken from a state of
//! the invariant at the count `0xffffffff` (`k` is 32 bits wide), so no loop iterates for
//! ever (see `induct`).  A cut point that no probe path comes back to is not a loop:
//! the run goes on from the base exactly as it was (no invariant), and a path that does come
//! back there fails the proof.
//!
//! Two refinements change which bases are proved, not what a proof of one is:
//!
//! * The arrivals at a cut point (an aligned and an unaligned start of a word loop, the
//!   exits of an unrolled loop into the next one) are merged into one base where they can
//!   be (`merge`): registers on which they differ are the first arrival's plus or minus a
//!   parameter, an unknown; the base's path condition is what every arrival's has, and that
//!   the state is one of the arrivals' (the rest of each one's condition with the
//!   parameters at its values).  The base check is made for each arrival, with the
//!   parameters at its values (registers equal, memory, every fact), under its own path
//!   condition; the step for every value of the parameters.  So every arrival is in the
//!   invariant's state, as it would be for a base of its own.  Where the merged base is not
//!   proved, each arrival is proved alone.
//! * Where no invariant is found from an arrival, the first iteration is run as it is (every
//!   path from the arrival, as from any base), and the arrivals after it are bases of their
//!   own: a first word read with the bytes before the string masked, a word loaded ahead of
//!   its test.  Some iterations are run as they are before any invariant is tried: those
//!   of a loop counted by constants, of a byte loop that comes back only while a pointer is
//!   not yet aligned (it stops at the word boundary), and, for `strchr`, of a byte loop
//!   from an aligned pointer (the bytes of a word a word loop found the character or the
//!   terminator in), up to a few in a row (see `Q::instance`).
//! * For `strchr` and `memchr`, an arrival whose pointer is the string plus an offset made
//!   of the counts of the loops before it (`s + p + 4k + 4`) is stated with a fresh unknown
//!   `B` for that offset, and only what is proved of it (see `Q::rebase`): the same states
//!   and more, so a base like any, with smaller questions.  A register proved equal to an
//!   argument plus or minus `B` (the bytes left, `n - B`) is stated so; and `B` counts as a
//!   count for the arrivals after it (the bytes after a doubleword loop that starts from
//!   such an arrival: newlib's `memchr` for ARMv7E-M).
//!
//! Where the guesses are wrong (a loop of another shape, a contract the code does not meet,
//! too little budget), nothing is proved: the routine is not qualified, and what rests on it
//! is not PROVED.
//!
//! # Constant time
//!
//! The same proof can also establish that a copy or a fill takes a time that depends only
//! on the addresses of its blocks and on its length (`constant_time`), whatever the blocks
//! hold and whatever the fill value and the other registers are.  The public inputs are
//! the registers of `d`, `n` (and `s`), the stack pointer and the return address.  A term
//! is public when it is made of constants, public inputs, iteration counts and public
//! parameters of merged bases, with no load from memory and no other unknown (`Q::public`).
//! Every path the proof rests on records the condition of each branch it decides, each
//! address it loads from or stores to, the index of each table branch, the target of each
//! computed jump and the operands of each division, long multiplication and floating-point
//! operation (`Ctx::observed`), and each must be a public term (`Q::leaks`).
//!
//! Soundness.  Take two executions within the domain that agree on the public inputs.
//! From the entry they are on the same path while they decide the same branches, and the
//! conditions of a path are public terms, equal in both: so they follow the same path,
//! access the same addresses, and arrive at the same cut point with every public term
//! equal.  At an arrival that starts an instance both are at iteration 0; a parameter of a
//! merged base has, at the arrival they both come by, the value the merge gives it there,
//! which is public only where that value is a public term (`Q::merge`).  From the
//! invariant's state at the same count `k`, where a register is its base value plus a
//! multiple of `k` or a fresh unknown (not public, like the flags and whatever memory
//! holds), the step's paths have public conditions again: both executions take the same
//! one, and arrive with `k + 1` or leave together.  By induction over the arrivals they
//! execute the same instructions and access the same addresses, with equal operands
//! wherever an instruction's time may depend on them.  The paths of a variant or a round
//! the proof gave up say nothing and are not counted.
//!
//! A contract with an alignment precondition (`with_align`) has it in its domain, so the
//! executions above are those of aligned blocks, and the claim is one about them: nothing
//! is said of the time a call with another block takes (see `verify::unproved_library`).
//!
//! What is recorded changes nothing in the proof: where a recorded value is not a public
//! term the contract is proved all the same, and `constant_time` says so apart, so that
//! the contract is not proved a second time.
//!
//! No such proof is made for the other contracts.  A string search, `strncpy` and a
//! division take a time that depends on what they are given, by what they return: a call
//! that gives one a secret is a violation of the caller (`ct::Checker::call`,
//! `library::reads_until`, `library::divides`), and one that gives it public data asks
//! nothing of the routine's time.

use crate::bv::Verdict;
use crate::image::Image;
use crate::sym::{Ctx, Havoc, Limits, Mem, Stop, Write};
use crate::term::T;
use crate::thumb::decode::{Cond, Op, decode};
use crate::thumb::exec::{Callee, Exit, Machine, image_init};
use std::collections::{BTreeSet, HashMap};

/// What a routine is proved to do (see the module's documentation).  The fields name the
/// argument registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Contract {
    Copy {
        d: usize,
        s: usize,
        n: usize,
        /// The blocks may overlap (`memmove`).
        overlap: bool,
        /// Both blocks are given aligned so: a precondition, which a call of the routine
        /// relies on only where it is proved to meet it (see the module's documentation).
        align: u32,
        /// Returns `d`.
        ret: bool,
    },
    Fill {
        d: usize,
        n: usize,
        /// The register of the fill value, or zero.
        c: Option<usize>,
        /// The block is given aligned so (a precondition, as for a copy).
        align: u32,
        ret: bool,
    },
    Strlen,
    /// `strchr(s, c)` (see the module's documentation).
    Strchr,
    /// `memchr(s, c, n)` (see the module's documentation).
    Memchr,
    /// `strrchr(s, c)` (see the module's documentation).
    Strrchr,
    /// `strncpy(d, s, n)` (see the module's documentation).
    Strncpy,
    /// A call into the non-secure state (see the module's documentation).
    NsCall,
    /// Division of r0 by r1 (C's, signed or unsigned), the remainder in r1 if `rem`: proved
    /// step by step (see `euclid`).
    Divide {
        signed: bool,
        rem: bool,
    },
    /// Division of r1:r0 by r3:r2 (C's 64-bit division, signed or unsigned), the quotient in
    /// r1:r0 and the remainder in r3:r2: proved by its code (see `div64`).
    Divide64 {
        signed: bool,
    },
}

/// The contract a routine of that name is tried against.  (The name only chooses what is
/// tried: the proof is of the code.  No precondition of alignment: see `with_align`.)
pub(crate) fn contract(name: &str) -> Option<Contract> {
    let copy = |overlap, ret| Contract::Copy {
        d: 0,
        s: 1,
        n: 2,
        overlap,
        align: 1,
        ret,
    };
    Some(match name {
        "memcpy" => copy(false, true),
        "__aeabi_memcpy" | "__aeabi_memcpy4" | "__aeabi_memcpy8" => copy(false, false),
        "memmove" => copy(true, true),
        "__aeabi_memmove" | "__aeabi_memmove4" | "__aeabi_memmove8" => copy(true, false),
        "memset" => Contract::Fill {
            d: 0,
            n: 2,
            c: Some(1),
            align: 1,
            ret: true,
        },
        "__aeabi_memset" | "__aeabi_memset4" | "__aeabi_memset8" => Contract::Fill {
            d: 0,
            n: 1,
            c: Some(2),
            align: 1,
            ret: false,
        },
        "__aeabi_memclr" | "__aeabi_memclr4" | "__aeabi_memclr8" | "bzero" | "explicit_bzero" => Contract::Fill {
            d: 0,
            n: 1,
            c: None,
            align: 1,
            ret: false,
        },
        "strlen" => Contract::Strlen,
        "strchr" => Contract::Strchr,
        "memchr" => Contract::Memchr,
        "strrchr" => Contract::Strrchr,
        "strncpy" => Contract::Strncpy,
        "__gnu_cmse_nonsecure_call" => Contract::NsCall,
        "__aeabi_uidiv" | "__udivsi3" => Contract::Divide {
            signed: false,
            rem: false,
        },
        "__aeabi_uidivmod" => Contract::Divide {
            signed: false,
            rem: true,
        },
        "__aeabi_idiv" | "__divsi3" => Contract::Divide {
            signed: true,
            rem: false,
        },
        "__aeabi_idivmod" => Contract::Divide {
            signed: true,
            rem: true,
        },
        "__aeabi_uldivmod" => Contract::Divide64 { signed: false },
        "__aeabi_ldivmod" => Contract::Divide64 { signed: true },
        _ => return None,
    })
}

/// The contracts the routine at `addr` is to meet: one for every name the image gives it
/// (and `also`), since a call by any of them relies on it.  Contracts of the same kind are
/// joined into the one that asks most (the least alignment promised, a value returned if any
/// name returns it): proved, it proves each of them.  Empty where no name has a contract.
pub(crate) fn contracts_at(image: &Image, addr: u32, also: Option<&str>) -> Vec<Contract> {
    let names = (image.symbols.iter())
        .filter(|s| s.kind == crate::image::SymKind::Func && s.addr & !1 == addr & !1)
        .map(|s| s.name.as_str())
        .chain(also);
    let mut out: Vec<Contract> = Vec::new();
    for c in names.filter_map(contract) {
        let joined = out.iter_mut().any(|o| match (o, c) {
            (
                Contract::Copy {
                    d,
                    s,
                    n,
                    overlap,
                    align,
                    ret,
                },
                Contract::Copy {
                    d: d2,
                    s: s2,
                    n: n2,
                    overlap: o2,
                    align: a2,
                    ret: r2,
                },
            ) if (*d, *s, *n, *overlap) == (d2, s2, n2, o2) => {
                *align = (*align).min(a2);
                *ret |= r2;
                true
            }
            (
                Contract::Fill {
                    d,
                    n,
                    c: fill,
                    align,
                    ret,
                },
                Contract::Fill {
                    d: d2,
                    n: n2,
                    c: c2,
                    align: a2,
                    ret: r2,
                },
            ) if (*d, *n, *fill) == (d2, n2, c2) => {
                *align = (*align).min(a2);
                *ret |= r2;
                true
            }
            (Contract::Divide { signed, rem }, Contract::Divide { signed: s2, rem: r2 }) if *signed == s2 => {
                *rem |= r2;
                true
            }
            (o, c) => *o == c,
        });
        if !joined {
            out.push(c);
        }
    }
    out
}

/// `c` with its blocks given aligned to `align` bytes (a precondition, see the module's
/// documentation), for a copy or a fill; None for any other contract.
pub(crate) fn with_align(c: Contract, align: u32) -> Option<Contract> {
    match c {
        Contract::Copy {
            d, s, n, overlap, ret, ..
        } => Some(Contract::Copy {
            d,
            s,
            n,
            overlap,
            align,
            ret,
        }),
        Contract::Fill { d, n, c, ret, .. } => Some(Contract::Fill { d, n, c, align, ret }),
        Contract::Strlen
        | Contract::Strchr
        | Contract::Memchr
        | Contract::Strrchr
        | Contract::Strncpy
        | Contract::NsCall
        | Contract::Divide { .. }
        | Contract::Divide64 { .. } => None,
    }
}

/// The argument registers that hold the blocks of a copy or a fill (those an alignment
/// precondition is about); none for any other contract.
pub(crate) fn block_args(c: Contract) -> Vec<usize> {
    match c {
        Contract::Copy { d, s, .. } => vec![d, s],
        Contract::Fill { d, .. } => vec![d],
        Contract::Strlen
        | Contract::Strchr
        | Contract::Memchr
        | Contract::Strrchr
        | Contract::Strncpy
        | Contract::NsCall
        | Contract::Divide { .. }
        | Contract::Divide64 { .. } => Vec::new(),
    }
}

/// How a proof that failed on an access taken misaligned says so (see `with_align`).
pub(crate) const MISALIGNED: &str = "the code may access an address that is not aligned";

/// The memory at entry.
const E0: u32 = 0x3000_0000;

/// The aligned blocks a string routine may read a whole of where it may read a byte (see
/// the module's documentation): 8 bytes, what a doubleword load (LDRD) reads.
const BLOCK: u64 = 8;

/// Most paths, instances of loops, and rounds of guessing per instance.
const MAX_PATHS: usize = 256;
const MAX_INSTANCES: usize = 32;
const MAX_ROUNDS: usize = 8;

/// Most bases that are arrivals after an iteration run as it is (see `Q::instance`), besides
/// the `MAX_INSTANCES` others.
const MAX_PEELED: usize = 64;

/// Most iterations that decide nothing run as they are in a row at one cut point (see
/// `Q::instance`).
const MAX_CONCRETE: u32 = 8;

/// The solver's conflicts for a question whether a guessed fact holds (see `fact_holds`).
const FACT_CONFLICTS: u64 = 10_000;

/// Most instructions of the code read to find its loops.
const MAX_INSNS: usize = 4096;

#[derive(Default)]
enum DividerState {
    #[default]
    Vacant,
    Proving,
    Complete(Result<(), String>),
}

#[derive(Default)]
pub(crate) struct DividerProof {
    state: std::sync::Mutex<DividerState>,
    changed: std::sync::Condvar,
}

impl DividerProof {
    pub(crate) fn get_or_prove(
        &self,
        deadline: Option<std::time::Instant>,
        prove: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        loop {
            if let DividerState::Complete(result) = &*state {
                return result.clone();
            }
            if crate::timing::deadline_reached(deadline) {
                return Err("time limit".into());
            }
            match *state {
                DividerState::Vacant => {
                    *state = DividerState::Proving;
                    break;
                }
                // Another thread is making the proof.  The wait for it is not this caller's
                // own work: the time limit of the function it verifies does not count it
                // (`timing::waiting`).  It lasts no longer than the time that function has
                // left, and not past the deadline of the run (`timing::wait_end`): a proof
                // that does not come by then is not waited for any longer.
                _ => {
                    let (held, late) = crate::timing::waiting(|| match crate::timing::wait_end(deadline) {
                        Some(at) => {
                            let left = at.saturating_duration_since(std::time::Instant::now());
                            // (Until then by the clock the deadlines are read by: a timed
                            // wait may return a little before its time, on Windows by a
                            // fraction of a millisecond, and a time limit is not reached
                            // before it is.)
                            let proving = |s: &mut DividerState| matches!(*s, DividerState::Proving);
                            let (held, wait) = self.changed.wait_timeout_while(state, left, proving).unwrap();
                            (held, wait.timed_out())
                        }
                        None => (self.changed.wait(state).unwrap(), false),
                    });
                    state = held;
                    if late && matches!(*state, DividerState::Proving) {
                        crate::timing::clock_struck();
                        return Err("time limit".into());
                    }
                }
            }
        }
        drop(state);

        // A proof that timed out or unwound leaves another caller free to try again.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(prove));
        let mut state = self.state.lock().unwrap();
        *state = match &result {
            Ok(r) if !r.as_ref().is_err_and(|why| why.contains("time limit")) => DividerState::Complete(r.clone()),
            _ => DividerState::Vacant,
        };
        self.changed.notify_all();
        drop(state);
        result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }
}

#[cfg(test)]
#[test]
fn divider_proof_allows_retry_and_bounds_waiting() {
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    let proof = DividerProof::default();
    assert_eq!(
        proof.get_or_prove(None, || Err("time limit".into())),
        Err("time limit".into())
    );
    let (started, running) = channel();
    let (finish, finishing) = channel();
    std::thread::scope(|scope| {
        let proof = &proof;
        let worker = scope.spawn(move || {
            proof.get_or_prove(None, || {
                started.send(()).unwrap();
                finishing
                    .recv_timeout(Duration::from_secs(5))
                    .map_err(|e| e.to_string())
            })
        });
        running.recv().unwrap();
        let deadline = Some(Instant::now() + Duration::from_millis(10));
        let waiting = proof.get_or_prove(deadline, || panic!("the proof is already running"));
        finish.send(()).unwrap();
        assert_eq!(waiting, Err("time limit".into()));
        assert_eq!(worker.join().unwrap(), Ok(()));
        assert_eq!(proof.get_or_prove(None, || panic!("the proof was kept")), Ok(()));
    });
}

/// A caller that verifies a function waits for the proof another thread is making without
/// that wait counting as its function's work (issue #237): once it has the proof, it has
/// the time it had before the wait, past its deadline of then.  The wait itself lasts no
/// longer than the time the function has left, and not past the deadline of the run: a
/// proof that does not come is not waited for again and again.
/// (The margins are those of a thread that is not held up for half a second.)
#[cfg(test)]
#[test]
fn divider_proof_wait_is_not_taken_from_the_waiting_function_s_time() {
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};
    let ms = Duration::from_millis;

    // `comes`: the proof is made while the caller waits; else the caller's time (`wall`:
    // which is also the run's) ends first.
    for (comes, wall) in [(true, false), (false, false), (false, true)] {
        let proof = DividerProof::default();
        let (started, running) = channel();
        let (calling, called) = channel();
        let (finish, finishing) = channel::<()>();
        std::thread::scope(|scope| {
            let proof = &proof;
            let prover = scope.spawn(move || {
                proof.get_or_prove(None, || {
                    started.send(()).unwrap();
                    let _ = finishing.recv_timeout(Duration::from_secs(120));
                    Ok(())
                })
            });
            running.recv().unwrap();
            let waiter = scope.spawn(move || {
                let start = Instant::now();
                let own = start + if comes { ms(2000) } else { ms(300) };
                let _clock = crate::timing::function_clock(wall.then_some(own));
                calling.send(()).unwrap();
                let got = proof.get_or_prove(Some(own), || panic!("the proof is already running"));
                if comes {
                    // The function's own work, until its deadline of before the wait.
                    std::thread::sleep((own + ms(500)).saturating_duration_since(Instant::now()));
                }
                (got, crate::timing::deadline_reached(Some(own)), start.elapsed())
            });
            called.recv().unwrap();
            if comes {
                std::thread::sleep(ms(1000));
                finish.send(()).unwrap();
            }
            let (got, reached, took) = waiter.join().unwrap();
            if comes {
                assert_eq!(got, Ok(()));
                assert!(!reached, "the wait was not the function's work");
            } else {
                assert_eq!(got, Err("time limit".into()), "wall: {wall}");
                assert!(took >= ms(300) && took < Duration::from_secs(60), "{took:?}");
                finish.send(()).unwrap();
            }
            assert_eq!(prover.join().unwrap(), Ok(()));
        });
    }
}

/// Is the code at `addr` proved to meet `contract`? `Err` says why not. The work budget
/// counts terms and solver work (see `Ctx::work`), with the deadline as a safety net.
pub(crate) fn qualify(
    image: &Image,
    addr: u32,
    contract: Contract,
    work: u64,
    deadline: Option<std::time::Instant>,
) -> Result<(), String> {
    if let Contract::Divide { signed, rem } = contract {
        return divide(image, addr, signed, rem, work, 0, deadline);
    }
    if let Contract::Divide64 { signed } = contract {
        return super::div64::prove(image, addr, signed, work, deadline);
    }
    by_execution(image, addr, contract, work, 0, deadline)
}

/// The argument registers a proof of constant time takes as public (see `constant_time`):
/// the addresses of the blocks and the length of a copy or a fill.  None for another contract.
pub(crate) fn public_args(c: Contract) -> Vec<usize> {
    match c {
        Contract::Copy { d, s, n, .. } => vec![d, s, n],
        Contract::Fill { d, n, .. } => vec![d, n],
        _ => Vec::new(),
    }
}

/// Is the routine at `addr` proved to meet `contract`, a copy or a fill, for every argument
/// the contract covers?  `Err` says why not.  `Ok` is that proof, the one `qualify` makes
/// (what the proof records of the time changes nothing in it), and says whether it also
/// shows that the time depends only on the addresses of the blocks and on the length (see
/// the module's documentation): `Ok(false)` where a path of the proof met a value the time
/// depends on that may be made of more.
pub(crate) fn constant_time(
    image: &Image,
    addr: u32,
    contract: Contract,
    work: u64,
    deadline: Option<std::time::Instant>,
) -> Result<bool, String> {
    if !matches!(contract, Contract::Copy { .. } | Contract::Fill { .. }) {
        return Err("no timing proof for this contract".into());
    }
    by_execution_with(image, addr, contract, work, 0, deadline, true).map(|leak| leak.is_none())
}

/// Levels of calls from a division routine into another that `divide` follows (a wrapper,
/// a wrapper of a wrapper).
const DIVIDE_DEPTH: u32 = 2;

/// Is the code at `addr` proved to meet the division contract, either as steps of long
/// division (`euclid`) or as code that divides by calling routines proved to (see "Division
/// by a call" in the module's documentation)?  `depth`: levels of such calls already made.
fn divide(
    image: &Image,
    addr: u32,
    signed: bool,
    rem: bool,
    work: u64,
    depth: u32,
    deadline: Option<std::time::Instant>,
) -> Result<(), String> {
    let Err(steps) = super::euclid::prove(image, addr, signed, rem, work, deadline) else {
        return Ok(());
    };
    if depth >= DIVIDE_DEPTH {
        return Err(steps);
    }
    by_execution(image, addr, Contract::Divide { signed, rem }, work, depth, deadline)
        .map_err(|call| format!("{steps}; nor does it divide by a call: {call}"))
}

/// Is the code at `addr` shown to compute something other than C's division (signed or not)
/// of r0 by r1?  By running it on a few dividends and divisors where the source's division is
/// defined (divisor not zero, and not `INT_MIN / -1`), with every other register zero: a run
/// that returns, every value of which is known (no decision on an unknown was made), with r0
/// other than the quotient or a store to a known address of memory (outside every stack
/// frame: observable), is an input on which the routine does not do what the source's
/// division does; it is said which.  Anything else (a run that does not return, an unknown
/// value read, a store into the stack or at an unknown address, a budget) shows nothing:
/// None, and the caller is not shown to differ.
pub(crate) fn refuted_division(image: &Image, addr: u32, signed: bool) -> Option<String> {
    let entry = addr & !1;
    let samples: &[(u32, u32)] = if signed {
        &[
            (100, 7),
            (-100i32 as u32, 7),
            (100, -7i32 as u32),
            (-7i32 as u32, -3i32 as u32),
            (0x8000_0000, 3),
        ]
    } else {
        &[
            (100, 7),
            (0xffff_ffff, 3),
            (0x8000_0000, 0x7fff_ffff),
            (5, 9),
            (0xdead_beef, 0x1_0001),
        ]
    };
    let image_ref = image;
    let classify = |a: u32| {
        if image_ref.segment_at(a & !1).is_some_and(|s| s.exec) {
            Callee::Internal
        } else {
            Callee::External(format!("{a:#x}"))
        }
    };
    for &(n, d) in samples {
        let mut ctx = Ctx::new(Limits {
            max_depth: 64,
            max_steps: 20_000,
            ..Limits::default()
        });
        ctx.merge = false;
        ctx.set_budget(200_000, ctx.max_terms, None);
        let mut regs = [0 as T; 16];
        for r in regs.iter_mut().take(13) {
            *r = ctx.tm.konst(32, 0);
        }
        regs[0] = ctx.tm.konst(32, n as u64);
        regs[1] = ctx.tm.konst(32, d as u64);
        regs[13] = ctx.private_base("SP0");
        regs[14] = ctx.named_sym("q.lr", 32);
        regs[15] = ctx.tm.konst(32, 0);
        let lr0 = regs[14];
        let mut m = Machine::new(&mut ctx, entry, regs);
        m.set_profile(image);
        m.mem.epoch = E0;
        m.accesses = Some(Vec::new());
        let pc0 = ctx.pc.len();
        let Ok(Exit::Return) = m.run(&mut ctx, image, lr0, &classify) else {
            continue;
        };
        if ctx.pc.len() != pc0 {
            continue;
        }
        let Some(got) = ctx.tm.as_const(m.regs[0]) else {
            continue;
        };
        // (A store counts only at a known address: memory of the program, outside every
        // stack frame, so observable.  A store into the stack, the routine's own frame below
        // the caller's stack pointer or above it, or at an address not known, shows nothing.)
        let stored = (m.accesses.take().unwrap_or_default().iter())
            .any(|&(a, _, w)| w && ctx.region(a).is_none() && ctx.tm.as_const(a).is_some());
        let want = if signed {
            ((n as i32).wrapping_div(d as i32)) as u32
        } else {
            n / d
        };
        let shown = |v: u32| {
            if signed {
                format!("{}", v as i32)
            } else {
                format!("{v}")
            }
        };
        if stored {
            return Some(format!("it stores to memory for {} / {}", shown(n), shown(d)));
        }
        if got as u32 != want {
            return Some(format!(
                "it returns {} for {} / {}, not {}",
                shown(got as u32),
                shown(n),
                shown(d),
                shown(want)
            ));
        }
    }
    None
}

/// `qualify` by symbolic execution and induction (see the module's documentation), for a
/// division routine with calls of division routines `depth` levels down.
fn by_execution(
    image: &Image,
    addr: u32,
    contract: Contract,
    work: u64,
    depth: u32,
    deadline: Option<std::time::Instant>,
) -> Result<(), String> {
    by_execution_with(image, addr, contract, work, depth, deadline, false).map(|_| ())
}

/// `by_execution`; with `timing`, the proof also records what the time taken depends on
/// (see `constant_time`): `Ok(Some(_))` is a contract proved by paths of which one's time
/// may depend on more than the public inputs, as it says.
fn by_execution_with(
    image: &Image,
    addr: u32,
    contract: Contract,
    work: u64,
    depth: u32,
    deadline: Option<std::time::Instant>,
    timing: bool,
) -> Result<Option<String>, String> {
    if crate::timing::deadline_reached(deadline) {
        return Err("time limit".into());
    }
    let entry = addr & !1;
    if !image.segment_at(entry).is_some_and(|s| s.exec) {
        return Err("no code at the address".into());
    }
    // (A weak definition of an object file not linked may be replaced by the link.)
    if image.relocatable
        && image
            .func_at(entry)
            .is_some_and(|s| image.meta.weak_funcs.contains(&s.name))
    {
        return Err("a weak definition the link may replace".into());
    }
    let (heads, reach) = loop_heads(image, entry).ok_or("code whose control flow cannot be read")?;
    // (`CVERIF_WORKPROF`: a run of its own, not the work of the function under way.)
    let _prof = crate::workprof::begin();
    let mut ctx = Ctx::new(Limits {
        max_depth: 64,
        max_steps: 20_000,
        ..Limits::default()
    });
    ctx.merge = false;
    ctx.set_budget(work, ctx.max_terms, deadline);
    let t0 = std::time::Instant::now();
    let mut q = Q::new(ctx, image, entry, heads, contract);
    q.reach = reach;
    q.depth = depth;
    q.work = work;
    if let Contract::Divide { .. } | Contract::Strrchr = contract {
        q.calls = direct_calls(image, entry).ok_or("code whose control flow cannot be read")?;
    }
    if timing {
        q.watch_timing();
    }
    let r = q.run().map(|()| q.leak.take());
    if std::env::var_os("CVERIF_DEBUG_QUALIFY").is_some() {
        eprintln!(
            "qualify {addr:#x} {contract:?}{}: {r:?} ({} ms, {} questions {} ms, work {}, {} paths, {} instances)",
            if timing { " in constant time" } else { "" },
            t0.elapsed().as_millis(),
            q.asked.0,
            q.asked.1.as_millis(),
            q.ctx.work(),
            q.paths,
            q.instances
        );
    }
    r
}

/// The targets of the backward edges of the control flow of the code from `entry` (calls
/// followed into their callees): where a loop is cut.  None where the flow cannot be read
/// (a table branch, a jump through a register other than a return, too much code).  Only a
/// choice of cut points: soundness does not depend on it (see the module's documentation).
/// With them, the cut points each one reaches (the order instances are proved in, see
/// `Q::run`: also only a choice).
type Reach = HashMap<u32, BTreeSet<u32>>;

fn loop_heads(image: &Image, entry: u32) -> Option<(Vec<u32>, Reach)> {
    // Successors of each instruction, read once.
    let mut succ: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut todo = vec![(entry, 0u8)];
    while let Some((a, it)) = todo.pop() {
        if succ.contains_key(&a) {
            continue;
        }
        if succ.len() >= MAX_INSNS || !image.segment_at(a).is_some_and(|s| s.exec) || image.is_data_in_code(a) {
            return None;
        }
        let bytes = image.read(a, 4).or_else(|| image.read(a, 2))?;
        let insn = decode(bytes, a, it != 0)?;
        let next = a.wrapping_add(insn.len as u32);
        // The IT state after this instruction (the number of instructions of the block left).
        let it_next = match insn.op {
            Op::It { mask, .. } => 4 - mask.trailing_zeros().min(3) as u8,
            _ => it.saturating_sub(1),
        };
        let conditional = it != 0;
        let mut out = Vec::new();
        match insn.op {
            // (The next instruction first: the search below then enters a loop where the
            // code falls into it, and cuts it at its top.)
            Op::B { cond, target } => {
                if cond != Cond::Al || conditional {
                    out.push(next);
                }
                out.push(target);
            }
            Op::Cbz { target, .. } => out.extend([next, target]),
            Op::Bl { target } => {
                // The callee, which returns to the next instruction.
                out.extend([target & !1, next]);
            }
            Op::Bx { rm: 14 } => {
                if conditional {
                    out.push(next);
                }
            }
            Op::LoadMulti { regs, .. } if regs >> 15 & 1 == 1 => {
                if conditional {
                    out.push(next);
                }
            }
            Op::Bx { .. } | Op::Blx { .. } | Op::TableBranch { .. } => return None,
            Op::Load { rt: 15, .. } => return None,
            Op::Dp { rd: Some(15), .. } => return None,
            _ => out.push(next),
        }
        for &s in &out {
            // (An instruction after an IT instruction is in its block.)
            let s_it = if s == next { it_next } else { 0 };
            todo.push((s, s_it));
        }
        succ.insert(a, out);
    }
    // Depth-first from the entry: an edge to an instruction on the current stack goes back.
    let mut heads = BTreeSet::new();
    let mut state: HashMap<u32, u8> = HashMap::new(); // 1 on the stack, 2 done
    let mut stack: Vec<(u32, usize)> = vec![(entry, 0)];
    state.insert(entry, 1);
    while let Some(&mut (a, ref mut i)) = stack.last_mut() {
        let next = succ.get(&a).and_then(|s| s.get(*i)).copied();
        *i += 1;
        match next {
            Some(b) => match state.get(&b) {
                Some(1) => {
                    heads.insert(b);
                }
                Some(_) => {}
                None => {
                    state.insert(b, 1);
                    stack.push((b, 0));
                }
            },
            None => {
                state.insert(a, 2);
                stack.pop();
            }
        }
    }
    let mut reach = Reach::new();
    for &h in &heads {
        let mut seen = BTreeSet::new();
        let mut todo: Vec<u32> = succ.get(&h).cloned().unwrap_or_default();
        let mut found = BTreeSet::new();
        while let Some(a) = todo.pop() {
            if !seen.insert(a) {
                continue;
            }
            if heads.contains(&a) {
                found.insert(a);
            }
            todo.extend(succ.get(&a).into_iter().flatten().copied());
        }
        reach.insert(h, found);
    }
    Some((heads.into_iter().collect(), reach))
}

/// The targets of the calls (BL) of the code from `entry`, read without following them:
/// what a division routine calls (see `Q::div_call`).  None where the flow cannot be read.
/// (Only says which branches are taken for calls: a branch to code that is not one is run as
/// the routine's own code, and a call that is not a division fails the proof.)
fn direct_calls(image: &Image, entry: u32) -> Option<BTreeSet<u32>> {
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    let mut calls = BTreeSet::new();
    let mut todo = vec![(entry, 0u8)];
    while let Some((a, it)) = todo.pop() {
        if !seen.insert(a) {
            continue;
        }
        if seen.len() >= MAX_INSNS || !image.segment_at(a).is_some_and(|s| s.exec) || image.is_data_in_code(a) {
            return None;
        }
        let bytes = image.read(a, 4).or_else(|| image.read(a, 2))?;
        let insn = decode(bytes, a, it != 0)?;
        let next = a.wrapping_add(insn.len as u32);
        let it_next = match insn.op {
            Op::It { mask, .. } => 4 - mask.trailing_zeros().min(3) as u8,
            _ => it.saturating_sub(1),
        };
        let conditional = it != 0;
        let mut out = Vec::new();
        match insn.op {
            Op::B { cond, target } => {
                if cond != Cond::Al || conditional {
                    out.push(next);
                }
                out.push(target);
            }
            Op::Cbz { target, .. } => out.extend([next, target]),
            Op::Bl { target } => {
                calls.insert(target & !1);
                out.push(next);
            }
            Op::Bx { rm: 14 } | Op::LoadMulti { .. } if conditional => out.push(next),
            Op::Bx { rm: 14 } => {}
            Op::LoadMulti { regs, .. } if regs >> 15 & 1 == 1 => {}
            Op::Bx { .. } | Op::Blx { .. } | Op::TableBranch { .. } => return None,
            Op::Load { rt: 15, .. } => return None,
            Op::Dp { rd: Some(15), .. } => return None,
            _ => out.push(next),
        }
        for &s in &out {
            todo.push((s, if s == next { it_next } else { 0 }));
        }
    }
    Some(calls)
}

/// Where the run of an exploration starts.
#[derive(Clone)]
struct Start {
    /// None: the entry.
    head: Option<u32>,
    regs: [T; 16],
    fregs: [T; 32],
    mem: Mem,
    tag: String,
}

/// How a path ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Event {
    Return,
    Cut(u32),
}

/// The state at the end of one path.
#[derive(Clone)]
struct End {
    event: Event,
    /// r0 and r1 as the non-secure call left them (see `Contract::NsCall`).
    ns_result: Option<(T, T)>,
    regs: [T; 16],
    fregs: [T; 32],
    mem: Mem,
    accesses: Vec<(T, u8, bool)>,
    pc: Vec<T>,
    /// What the path's calls established of every byte of a range (see `Q::chr_call`).
    foralls: Vec<Forall>,
}

/// A statement about every value of `var`: `body` holds whatever `var` is.  Assumed only as
/// instances (see the module's documentation).
#[derive(Clone, Copy)]
struct Forall {
    var: T,
    body: T,
}

/// An arrival at a cut point that starts an instance of a loop.
struct Base {
    head: u32,
    regs: [T; 16],
    fregs: [T; 32],
    mem: Mem,
    pc: Vec<T>,
    /// The accesses of the path to the arrival.
    accesses: Vec<(T, u8, bool)>,
    /// What the enclosing instances established of every byte of a range.
    foralls: Vec<Forall>,
    /// For a base that stands for several arrivals at its cut point (see `Q::merge`): each
    /// arrival, and the values of the base's parameters that make the base that arrival.
    /// Empty for a base that is an arrival.
    arrivals: Vec<(Base, HashMap<T, T>)>,
    /// To be proved on its own, not merged with other arrivals.
    alone: bool,
    /// An arrival after one iteration run from an earlier one (see `Q::instance`).
    peeled: bool,
    /// How many iterations that decided nothing were run as they are before this arrival, in
    /// a row (see `Q::instance`).
    concrete: u32,
}

/// The range of memory a loop's iterations have given their final contents so far, at
/// iteration `k`: `[lo, hi)`.
#[derive(Clone, Copy)]
struct Overlay {
    lo: T,
    hi: T,
    /// For `strncpy`: the range is past the end of what is copied (the padding, `[d, d + Z)`
    /// copied and `[d + Z, hi)` zero), else within it (`[d, hi)` copied).  See `overlay_mem`.
    pad: bool,
}

/// Variants to try at one loop head. Each must discharge the same
/// obligations for every arrival, iteration, and exit.
#[derive(Clone, Copy)]
enum Invariant {
    General,
    UnrolledCopy,
    Padding,
}

/// A loop's private stack word, either affine in the iteration count
/// or a fresh unknown like a scratch register.
struct Spill {
    addr: T,
    value: T,
    kind: SpillKind,
}

enum SpillKind {
    Affine,
    Scratch,
    /// A free word whose value after the probe might be a load ahead.
    Candidate(T),
}

/// A fact of an invariant, guessed and kept while inductive.
#[derive(Clone, Copy)]
enum Fact {
    Plain(T),
    Every(Forall),
}

struct Q<'a> {
    ctx: Ctx,
    image: &'a Image,
    entry: u32,
    heads: Vec<u32>,
    /// The cut points each cut point reaches (see `loop_heads`).
    reach: Reach,
    contract: Contract,
    regs0: [T; 16],
    fregs0: [T; 32],
    lr0: T,
    sp0: T,
    /// The domain: the path condition every run starts from.
    pre: Vec<T>,
    /// For a string: the offset from `s` of a zero byte (see the domain).
    zero: Option<T>,
    /// For `strncpy`: `Z`, the offset of the string's terminator or `n`, whichever is less,
    /// and what the domain says of every offset below it (see `domain`).
    upto: Option<(T, Forall)>,
    /// For `strchr`: what the domain says of every offset below the terminator `zero`: the
    /// byte there is not zero (see `domain`).  For `memchr`, of every offset below `W`
    /// (`zero`): the byte there is not the character.
    first: Option<Forall>,
    /// The floating-point registers are not the routine's to keep (no unit).
    fp_absent: bool,
    /// For a non-secure call: r0 and r1 as the call left them, on the path being explored
    /// (None before the call).
    ns_result: Option<(T, T)>,
    fresh: u32,
    /// (Questions asked, and the time they took, for the debugging output.)
    asked: (u32, std::time::Duration),
    paths: usize,
    instances: usize,
    /// For a division routine: the levels of calls of division routines above this one, the
    /// budget of each proof, and the outcomes of the routines its calls reach, by (address,
    /// signed, remainder) (see `div_call`).
    depth: u32,
    work: u64,
    callees: HashMap<(u32, bool, bool), Result<(), String>>,
    /// For a division routine: the targets of its calls (`direct_calls`).
    calls: BTreeSet<u32>,
    /// The unknowns that stand for iteration counts and merged bases' parameters (see
    /// `rebase`).
    counts: std::collections::HashSet<T>,
    /// For `strrchr`: what the calls of the path being explored established of every byte
    /// (see `chr_call`), and the outcomes of the routines its calls reach, by address.
    call_foralls: Vec<Forall>,
    chr_callees: HashMap<u32, Result<(), String>>,
    /// The proof is also one of constant time (see `watch_timing`).
    timing: bool,
    /// The unknowns whose values two executions with the same public inputs share: the
    /// public inputs, the iteration counts and the public parameters of merged bases (see
    /// the module's documentation).
    public: std::collections::HashSet<T>,
    public_memo: HashMap<T, bool>,
    /// The first value a path's time depends on that is not a public term.
    leak: Option<String>,
}

impl<'a> Q<'a> {
    fn new(mut ctx: Ctx, image: &'a Image, entry: u32, heads: Vec<u32>, contract: Contract) -> Q<'a> {
        let mut regs0 = [0 as T; 16];
        for (i, r) in regs0.iter_mut().enumerate().take(13) {
            *r = ctx.named_sym(&format!("q.r{i}"), 32);
        }
        regs0[13] = ctx.private_base("SP0");
        regs0[14] = ctx.named_sym("q.lr", 32);
        regs0[15] = ctx.tm.konst(32, 0);
        let fregs0 = std::array::from_fn(|i| ctx.named_sym(&format!("s{i}"), 32));
        let (lr0, sp0) = (regs0[14], regs0[13]);
        let mut q = Q {
            ctx,
            image,
            entry,
            heads,
            reach: Reach::new(),
            contract,
            regs0,
            fregs0,
            lr0,
            sp0,
            pre: Vec::new(),
            zero: None,
            upto: None,
            first: None,
            fp_absent: crate::thumb::exec::fp_absent(image),
            ns_result: None,
            fresh: 0,
            asked: (0, std::time::Duration::ZERO),
            paths: 0,
            instances: 0,
            depth: 0,
            work: 0,
            callees: HashMap::new(),
            calls: BTreeSet::new(),
            counts: std::collections::HashSet::new(),
            call_foralls: Vec::new(),
            chr_callees: HashMap::new(),
            timing: false,
            public: std::collections::HashSet::new(),
            public_memo: HashMap::new(),
            leak: None,
        };
        q.domain();
        q
    }

    /// Make the proof one of constant time as well: the registers of the blocks' addresses
    /// and of the length, the stack pointer and the return address are the public inputs
    /// (see the module's documentation).
    fn watch_timing(&mut self) {
        let args = public_args(self.contract);
        if args.is_empty() {
            return;
        }
        self.timing = true;
        self.public.extend(args.into_iter().map(|i| self.regs0[i]));
        self.public.extend([self.sp0, self.lr0]);
    }

    /// Is `t` a public term: made of constants and public unknowns, with no load?
    fn is_public(&mut self, t: T) -> bool {
        use crate::term::Node;
        if let Some(&p) = self.public_memo.get(&t) {
            return p;
        }
        let p = match self.ctx.tm.node(t) {
            Node::Const(_) => true,
            Node::Sym(_) => self.public.contains(&t),
            Node::Load(..) => false,
            _ => children(&self.ctx.tm, t).into_iter().all(|c| self.is_public(c)),
        };
        self.public_memo.insert(t, p);
        p
    }

    /// Constant time: every value the path just run observed (`Ctx::observed`) must be a
    /// public term.  The first that is not is kept in `leak`.
    fn leaks(&mut self) {
        let Some(seen) = self.ctx.observed.take() else { return };
        if self.leak.is_some() {
            return;
        }
        for t in seen {
            if !self.is_public(t) {
                let shown: String = self.ctx.tm.show(t).chars().take(200).collect();
                self.leak = Some(format!(
                    "the time may depend on more than the blocks' addresses and the length: {shown}"
                ));
                return;
            }
        }
    }

    fn sym(&mut self, what: &str, w: u8) -> T {
        self.fresh += 1;
        let n = format!("q.{what}#{}", self.fresh);
        self.ctx.named_sym(&n, w)
    }

    fn k32(&mut self, v: u64) -> T {
        self.ctx.tm.konst(32, v)
    }

    fn z64(&mut self, t: T) -> T {
        self.ctx.tm.zext(t, 64)
    }

    /// `[a, a + n)` does not wrap around the end of the address space (nor end at it).
    fn no_wrap(&mut self, a: T, n: T) -> T {
        let (a, n) = (self.z64(a), self.z64(n));
        let end = self.ctx.tm.add(a, n);
        let top = self.ctx.tm.konst(64, 0xffff_ffff);
        self.ctx.tm.ule(end, top)
    }

    fn aligned(&mut self, a: T, align: u32) -> T {
        let m = self.k32(align as u64 - 1);
        let low = self.ctx.tm.and(a, m);
        let z = self.k32(0);
        self.ctx.tm.eq(low, z)
    }

    /// The path condition of every run: the contract's domain.
    fn domain(&mut self) {
        let r = self.regs0;
        // The stack pointer is a multiple of 4 on every M-profile core, whoever calls the
        // routine (see `Machine::new`); not 8, which is the procedure call standard's promise
        // at a public interface, and which a routine the compiler calls on its own need not
        // be given.
        let word = self.aligned(r[13], 4);
        self.pre.push(word);
        match self.contract {
            Contract::Copy {
                d,
                s,
                n,
                overlap,
                align,
                ..
            } => {
                let f = self.no_wrap(r[d], r[n]);
                self.pre.push(f);
                let f = self.no_wrap(r[s], r[n]);
                self.pre.push(f);
                if !overlap {
                    // d + n <= s or s + n <= d (no wrap, above)
                    let dn = self.ctx.tm.add(r[d], r[n]);
                    let sn = self.ctx.tm.add(r[s], r[n]);
                    let a = self.ctx.tm.ule(dn, r[s]);
                    let b = self.ctx.tm.ule(sn, r[d]);
                    let f = self.ctx.tm.or(a, b);
                    self.pre.push(f);
                    // The same in 32 bits, as distances: `s - d >= n` and `d - s >= n`
                    // (modulo 2^32).  Implied by the above: where `d + n <= s`, `s - d >= n`,
                    // and `d - s` is `2^32 - (s - d)`, at least `n` as `s + n <= 2^32 + d`
                    // (no wrap); where `s + n <= d`, the same with the roles exchanged.  (Only
                    // a form the solver relates the addresses of the two blocks in with less
                    // work: an access of one block apart from the other, at an offset below
                    // `n`.)
                    let sd = self.ctx.tm.sub(r[s], r[d]);
                    let ds = self.ctx.tm.sub(r[d], r[s]);
                    let a = self.ctx.tm.ule(r[n], sd);
                    let b = self.ctx.tm.ule(r[n], ds);
                    self.pre.push(a);
                    self.pre.push(b);
                }
                if align > 1 {
                    let f = self.aligned(r[d], align);
                    self.pre.push(f);
                    let f = self.aligned(r[s], align);
                    self.pre.push(f);
                }
            }
            Contract::Fill { d, n, align, .. } => {
                let f = self.no_wrap(r[d], r[n]);
                self.pre.push(f);
                if align > 1 {
                    let f = self.aligned(r[d], align);
                    self.pre.push(f);
                }
            }
            Contract::Strlen => {
                let z = self.ctx.named_sym("q.zero", 32);
                // s + z does not wrap, and holds a zero.
                let f = self.no_wrap(r[0], z);
                self.pre.push(f);
                let at = self.ctx.tm.add(r[0], z);
                let b = self.ctx.tm.load(E0, at, 1);
                let zb = self.ctx.tm.konst(8, 0);
                let f = self.ctx.tm.eq(b, zb);
                self.pre.push(f);
                self.zero = Some(z);
            }
            Contract::Strchr | Contract::Strrchr => {
                // `Z` stands for the offset of the string's terminator: the byte at `Z` is
                // zero and every byte before it is not (a statement about every byte, assumed
                // only as instances, see `dom_instances`).  Every string has one such `Z`,
                // its length, and what is proved for every `Z` the domain allows is proved for
                // it.  `s + Z` does not wrap (a string is an object, and ends before the end
                // of the address space), and `s` is not a null pointer (it points to an
                // object: C11 6.3.2.3p3), so no byte of the string is at address zero.
                let z = self.ctx.named_sym("q.zero", 32);
                let f = self.no_wrap(r[0], z);
                self.pre.push(f);
                let at = self.ctx.tm.add(r[0], z);
                let b = self.ctx.tm.load(E0, at, 1);
                let zb = self.ctx.tm.konst(8, 0);
                let f = self.ctx.tm.eq(b, zb);
                self.pre.push(f);
                let zero = self.k32(0);
                let f = self.ctx.tm.ne(r[0], zero);
                self.pre.push(f);
                self.zero = Some(z);
                let o = self.ctx.named_sym("q.zero.o", 32);
                let body = self.nonzero_before(o, z);
                self.first = Some(Forall { var: o, body });
            }
            Contract::Memchr => {
                // `W` (in `zero`) stands for the offset of the first byte of `[s, s + n)` that
                // is the character `ch` (the low byte of `c`), or `n` where none is: `W <=
                // n`, the byte at `W` is `ch` where `W < n`, and no byte before `W` is (a
                // statement about every byte, assumed only as instances, see
                // `dom_instances`).  Every argument has one such `W`, and what is proved for
                // every `W` the domain allows is proved for it.  What C reads is `[s, s +
                // Wc)`, `Wc = min(W + 1, n)` (C11 7.24.5.1: as if byte by byte, stopping at
                // the first match, so `n` may reach past the object where a match comes
                // first): it does not wrap, and `s` is not a null pointer (C11 7.24.1p2).
                let (s0, n) = (r[0], r[2]);
                let w = self.ctx.named_sym("q.found", 32);
                let f = self.ctx.tm.ule(w, n);
                self.pre.push(f);
                let below = self.ctx.tm.ult(w, n);
                let at = self.ctx.tm.add(s0, w);
                let b = self.ctx.tm.load(E0, at, 1);
                let ch = self.ctx.tm.trunc(r[1], 8);
                let hit = self.ctx.tm.eq(b, ch);
                let f = self.ctx.tm.implies(below, hit);
                self.pre.push(f);
                let wc = self.found_extent(w);
                let f = self.no_wrap(s0, wc);
                self.pre.push(f);
                let zero = self.k32(0);
                let f = self.ctx.tm.ne(s0, zero);
                self.pre.push(f);
                self.zero = Some(w);
                let o = self.ctx.named_sym("q.found.o", 32);
                let body = self.not_ch_before(o, w);
                self.first = Some(Forall { var: o, body });
            }
            Contract::Strncpy => {
                // `Z` stands for the number of bytes of the source before its terminator, or
                // `n` where the first `n` bytes hold none: `Z <= n`, the byte at `Z` is zero
                // where `Z < n`, and every byte before `Z` is not (the universal statement is
                // assumed only as instances, see `dom_instances`).  For every argument there
                // is such a `Z` (the least of the terminator's offset and `n`), and what is
                // proved for every `Z` the domain allows is proved for that one.  The source
                // C reads is `[s, s + Zc)`, `Zc = min(Z + 1, n)`: the bytes before the
                // terminator and the terminator, but no more than `n`.  Neither block wraps,
                // and the blocks do not overlap (C11 7.24.2.4: undefined otherwise), which
                // is also stated as distances (see the copy's domain): `s - d >= n` and
                // `d - s >= Zc`.
                let z = self.ctx.named_sym("q.upto", 32);
                let (d, s, n) = (r[0], r[1], r[2]);
                let f = self.ctx.tm.ule(z, n);
                self.pre.push(f);
                let below = self.ctx.tm.ult(z, n);
                let at = self.ctx.tm.add(s, z);
                let b = self.ctx.tm.load(E0, at, 1);
                let zb = self.ctx.tm.konst(8, 0);
                let is0 = self.ctx.tm.eq(b, zb);
                let f = self.ctx.tm.implies(below, is0);
                self.pre.push(f);
                let zc = self.read_extent(z);
                let f = self.no_wrap(d, n);
                self.pre.push(f);
                let f = self.no_wrap(s, zc);
                self.pre.push(f);
                let dn = self.ctx.tm.add(d, n);
                let sn = self.ctx.tm.add(s, zc);
                let a = self.ctx.tm.ule(dn, s);
                let b = self.ctx.tm.ule(sn, d);
                let f = self.ctx.tm.or(a, b);
                self.pre.push(f);
                let sd = self.ctx.tm.sub(s, d);
                let ds = self.ctx.tm.sub(d, s);
                let a = self.ctx.tm.ule(n, sd);
                let b = self.ctx.tm.ule(zc, ds);
                self.pre.push(a);
                self.pre.push(b);
                let o = self.ctx.named_sym("q.upto.o", 32);
                let body = self.nonzero_before(o, z);
                self.upto = Some((z, Forall { var: o, body }));
            }
            Contract::Divide64 { .. } => {}
            Contract::Divide { .. } => {
                let f = self.divisible(r[1]);
                self.pre.push(f);
            }
            Contract::NsCall => {}
        }
    }

    /// As in `euclid`, a signed quotient must wrap for INT_MIN / -1.
    fn divisible(&mut self, d: T) -> T {
        let z = self.k32(0);
        self.ctx.tm.ne(d, z)
    }

    /// The quotient (and remainder) the division contract asks of `n` by `d`.
    fn quotient(&mut self, n: T, d: T, signed: bool) -> (T, T) {
        if signed {
            (self.ctx.tm.sdiv(n, d), self.ctx.tm.srem(n, d))
        } else {
            (self.ctx.tm.udiv(n, d), self.ctx.tm.urem(n, d))
        }
    }

    /// For `strncpy`: `Zc = min(Z + 1, n)`, the number of bytes of the source C reads (see
    /// `domain`), from `Z <= n`.
    fn read_extent(&mut self, z: T) -> T {
        let n = self.regs0[2];
        let below = self.ctx.tm.ult(z, n);
        let z1 = self.ctx.tm.add_const(z, 1);
        self.ctx.tm.ite(below, z1, n)
    }

    /// For `memchr`: `Wc = min(W + 1, n)`, the number of bytes C reads (see `domain`), from
    /// `W <= n`.
    fn found_extent(&mut self, w: T) -> T {
        let n = self.regs0[2];
        let below = self.ctx.tm.ult(w, n);
        let w1 = self.ctx.tm.add_const(w, 1);
        self.ctx.tm.ite(below, w1, n)
    }

    /// For `memchr`: "no byte of the block before offset `upto` is the character searched
    /// for (the low byte of `c`)", as a statement about a variable offset `o`.
    fn not_ch_before(&mut self, o: T, upto: T) -> T {
        let inside = self.ctx.tm.ult(o, upto);
        let at = self.ctx.tm.add(self.regs0[0], o);
        let b = self.ctx.tm.load(E0, at, 1);
        let c = self.ctx.tm.trunc(self.regs0[1], 8);
        let nc = self.ctx.tm.ne(b, c);
        self.ctx.tm.implies(inside, nc)
    }

    /// `prove`, and for `memchr` asked as two cases, which cover every value of `W` the
    /// domain allows (`W <= n`, part of every path condition): `W < n`, the terms `Wc` and the result the contract makes of `W` (`found_extent`, `post`)
    /// replaced by what they are then (`W + 1`, `s + W`), and split further on `W` equal to
    /// each of `points` or none (see `prove_every`), and `W = n`, `W` replaced by `n`.
    /// (The same question: in each case the terms replaced are equal to what replaces them.
    /// It is asked so because the solver does badly with the choices in those terms.)
    fn prove_found(&mut self, assumptions: &[T], goal: T, points: &[T]) -> bool {
        let (Contract::Memchr, Some(w)) = (self.contract, self.zero) else {
            return self.prove(assumptions, goal);
        };
        let (s0, n) = (self.regs0[0], self.regs0[2]);
        let below = self.ctx.tm.ult(w, n);
        let wc = self.found_extent(w);
        let at = self.ctx.tm.add(s0, w);
        let zero = self.k32(0);
        let want = self.ctx.tm.ite(below, at, zero);
        let w1 = self.ctx.tm.add_const(w, 1);
        let tru = self.ctx.tm.tru();
        let mut map = HashMap::new();
        map.insert(below, tru);
        map.insert(wc, w1);
        map.insert(want, at);
        let mut memo = HashMap::new();
        let mut a: Vec<T> = (assumptions.iter())
            .map(|&t| self.ctx.tm.subst_deep(t, &map, &mut memo))
            .collect();
        a.push(below);
        let g = self.ctx.tm.subst_deep(goal, &map, &mut memo);
        if !self.prove_every(&a, w, g, points) {
            return false;
        }
        let mut map = HashMap::new();
        map.insert(w, n);
        let mut memo = HashMap::new();
        let a: Vec<T> = (assumptions.iter())
            .map(|&t| self.ctx.tm.subst_deep(t, &map, &mut memo))
            .collect();
        let g = self.ctx.tm.subst_deep(goal, &map, &mut memo);
        self.prove(&a, g)
    }

    /// The register of the string a string routine reads.
    fn string(&self) -> T {
        match self.contract {
            Contract::Strncpy => self.regs0[1],
            _ => self.regs0[0],
        }
    }

    /// For `strncpy` and `strchr`: the instances of the domain's statement about every byte
    /// before `Z` (see `domain`) at the offsets of the bytes the accesses `accesses` load and
    /// at `more`.  (An instance of a statement about every value holds.)  Empty for any other
    /// contract.
    fn dom_instances(&mut self, accesses: &[(T, u8, bool)], more: &[T]) -> Vec<T> {
        let Some(fa) = self.upto.map(|u| u.1).or(self.first) else {
            return Vec::new();
        };
        let mut points = self.load_points(accesses);
        points.extend_from_slice(more);
        points.sort_unstable();
        points.dedup();
        let mut out = Vec::new();
        for p in points {
            out.extend(self.instances_at(&[fa], p));
        }
        out
    }

    fn prove(&mut self, assumptions: &[T], goal: T) -> bool {
        self.check(assumptions, goal).is_ok()
    }

    /// `prove`, with a model of the assumptions where the goal is false, if the solver found one.
    fn check(&mut self, assumptions: &[T], goal: T) -> Result<(), Option<Box<crate::term::Env>>> {
        if self.ctx.tm.is_true(goal) {
            return Ok(());
        }
        let t0 = std::time::Instant::now();
        let r = self.check_asked(assumptions, goal);
        self.asked.0 += 1;
        self.asked.1 += t0.elapsed();
        if std::env::var_os("CVERIF_DEBUG_QUALIFY_SLOW").is_some() && t0.elapsed().as_millis() > 30 {
            eprintln!(
                "qualify: slow question ({} ms, {:?}): {}",
                t0.elapsed().as_millis(),
                r.as_ref().map_err(|e| e.is_some()),
                self.ctx.tm.show(goal).chars().take(400).collect::<String>()
            );
        }
        r
    }

    fn check_asked(&mut self, assumptions: &[T], goal: T) -> Result<(), Option<Box<crate::term::Env>>> {
        // (One solver serves every question of the proof, and its circuit only grows: the
        // bytes of the entry memory each question loads are all made consistent with every
        // other.  Where it is full, `Prover::prove` asks again of a fresh one.)
        match self.ctx.prove_in("qualify", assumptions, goal) {
            Verdict::Proved => Ok(()),
            v => {
                if std::env::var_os("CVERIF_DEBUG_QUALIFY").is_some() {
                    eprintln!(
                        "qualify: not proved ({}): {}",
                        if matches!(v, Verdict::Unknown) {
                            format!("unknown {}", self.ctx.prover.stats())
                        } else {
                            "refuted".into()
                        },
                        self.ctx.tm.show(goal).chars().take(3000).collect::<String>()
                    );
                    if std::env::var_os("CVERIF_DEBUG_QUALIFY_PC").is_some() {
                        for a in assumptions {
                            eprintln!("  given {}", self.ctx.tm.show(*a).chars().take(300).collect::<String>());
                        }
                    }
                    if let Verdict::Refuted(env) = &v {
                        let mut memo = HashMap::new();
                        let mut seen = BTreeSet::new();
                        let mut stack = vec![goal];
                        while let Some(t) = stack.pop() {
                            if !seen.insert(t) || seen.len() > 60 {
                                continue;
                            }
                            if let crate::term::Node::Load(..) | crate::term::Node::Sym(_) = self.ctx.tm.node(t) {
                                let v = self.ctx.tm.eval(t, env, &mut memo);
                                eprintln!(
                                    "  {} = {v:#x}",
                                    self.ctx.tm.show(t).chars().take(200).collect::<String>()
                                );
                            }
                            stack.extend(children(&self.ctx.tm, t));
                        }
                    }
                }
                Err(match v {
                    Verdict::Refuted(env) => Some(env),
                    _ => None,
                })
            }
        }
    }

    fn budget(&self) -> Result<(), String> {
        self.ctx.check_deadline().map_err(|e| format!("{e:?}"))
    }

    /// The byte at `x` of `mem`, read as the executor reads it under the path condition `pc`.
    fn read_byte(&mut self, pc: &[T], mem: &Mem, x: T) -> T {
        // (The read may ask whether accesses are apart: under this path's condition.)
        self.ctx.restart(pc);
        let mut init = image_init(self.image, E0, None);
        self.ctx.mem_read(mem, x, 1, &mut init)
    }

    /// The `size` bytes at `a` of `mem`, read as the executor reads them under `pc`.
    fn read_at(&mut self, pc: &[T], mem: &Mem, a: T, size: u8) -> T {
        self.ctx.restart(pc);
        let mut init = image_init(self.image, E0, None);
        self.ctx.mem_read(mem, a, size, &mut init)
    }

    /// The contents the contract gives the byte at `x` when the routine returns.
    fn final_byte(&mut self, x: T) -> T {
        let r = self.regs0;
        let old = self.ctx.tm.load(E0, x, 1);
        match self.contract {
            Contract::Copy { d, s, n, .. } => {
                let off = self.ctx.tm.sub(x, r[d]);
                let inside = self.ctx.tm.ult(off, r[n]);
                let from = self.ctx.tm.add(r[s], off);
                let v = self.ctx.tm.load(E0, from, 1);
                self.ctx.tm.ite(inside, v, old)
            }
            Contract::Fill { d, n, c, .. } => {
                let off = self.ctx.tm.sub(x, r[d]);
                let inside = self.ctx.tm.ult(off, r[n]);
                let v = match c {
                    Some(c) => self.ctx.tm.trunc(r[c], 8),
                    None => self.ctx.tm.konst(8, 0),
                };
                self.ctx.tm.ite(inside, v, old)
            }
            Contract::Strncpy => {
                // `M0[s + off]` before `Z`, zero from there to `n`.
                let (z, _) = self.upto.expect("the domain of strncpy");
                let off = self.ctx.tm.sub(x, r[0]);
                let inside = self.ctx.tm.ult(off, r[2]);
                let copied = self.ctx.tm.ult(off, z);
                let from = self.ctx.tm.add(r[1], off);
                let v = self.ctx.tm.load(E0, from, 1);
                let zb = self.ctx.tm.konst(8, 0);
                let v = self.ctx.tm.ite(copied, v, zb);
                self.ctx.tm.ite(inside, v, old)
            }
            Contract::Strlen
            | Contract::Strchr
            | Contract::Memchr
            | Contract::Strrchr
            | Contract::NsCall
            | Contract::Divide { .. }
            | Contract::Divide64 { .. } => old,
        }
    }

    /// Instances of `facts` at `at` (each universal one's variable replaced).
    fn instances_at(&mut self, facts: &[Forall], at: T) -> Vec<T> {
        let mut out = Vec::new();
        for f in facts {
            let mut map = HashMap::new();
            map.insert(f.var, at);
            let mut memo = HashMap::new();
            out.push(self.ctx.tm.subst_deep(f.body, &map, &mut memo));
        }
        out
    }

    /// The instances of `facts` every question may use: at the string's terminator.
    fn instances_at_zero(&mut self, facts: &[Forall]) -> Vec<T> {
        match self.zero {
            Some(z) => self.instances_at(facts, z),
            None => Vec::new(),
        }
    }

    /// "Every byte of the string before offset `upto` is non-zero", as a statement about a
    /// variable offset `o`: `o <u upto -> M0[s + o] != 0`.
    fn nonzero_before(&mut self, o: T, upto: T) -> T {
        let inside = self.ctx.tm.ult(o, upto);
        let at = self.ctx.tm.add(self.string(), o);
        let b = self.ctx.tm.load(E0, at, 1);
        let zb = self.ctx.tm.konst(8, 0);
        let nz = self.ctx.tm.ne(b, zb);
        self.ctx.tm.implies(inside, nz)
    }

    /// For `strchr`: "every byte of the string before offset `upto` is neither zero nor the
    /// character searched for (the low byte of `c`)", as a statement about a variable offset
    /// `o`.
    fn none_before(&mut self, o: T, upto: T) -> T {
        let inside = self.ctx.tm.ult(o, upto);
        let at = self.ctx.tm.add(self.string(), o);
        let b = self.ctx.tm.load(E0, at, 1);
        let zb = self.ctx.tm.konst(8, 0);
        let nz = self.ctx.tm.ne(b, zb);
        let c = self.ctx.tm.trunc(self.regs0[1], 8);
        let nc = self.ctx.tm.ne(b, c);
        let both = self.ctx.tm.and(nz, nc);
        self.ctx.tm.implies(inside, both)
    }

    /// `t` with `var` replaced by `by`.
    fn put(&mut self, t: T, var: T, by: T) -> T {
        let mut map = HashMap::new();
        map.insert(var, by);
        let mut memo = HashMap::new();
        self.ctx.tm.subst_deep(t, &map, &mut memo)
    }

    /// Does `goal` hold for every value of the unknown `var` (which only `goal` and
    /// `assumptions` mention), under `assumptions`?
    ///
    /// Proved case by case: `var` equal to each of `points`, and `var` none of them.  The
    /// cases cover every value, so this is the same question.  It is asked so because the
    /// solver relates bytes loaded at two addresses only through the circuits of the
    /// addresses, where it does arithmetic badly (`s + (x - d)` and `s + 4k + 3` when `x`
    /// is `d + 4k + 3`): with `var` replaced by the address of a store or a load, both are
    /// the same term, and with `var` none of them, the bytes compared are loaded at the same
    /// terms on both sides.
    fn prove_every(&mut self, assumptions: &[T], var: T, goal: T, points: &[T]) -> bool {
        // (For the searches, not a point made of `var` itself, as the offset of a load of an
        // instance at `var` among the assumptions: the case `var = var` is the question
        // unsplit.  The cases left, with `var` none of them, still cover every value.  The
        // other contracts' questions are asked as they were.)
        let search = matches!(self.contract, Contract::Strchr | Contract::Memchr);
        let of: std::collections::HashSet<T> = [var].into_iter().collect();
        let mut memo = HashMap::new();
        let points: Vec<T> = (points.iter().copied())
            .filter(|&p| !search || !self.mentions(p, &of, &mut memo))
            .collect();
        let points = &points[..];
        for &p in points {
            let a: Vec<T> = assumptions.iter().map(|&a| self.put(a, var, p)).collect();
            let g = self.put(goal, var, p);
            if !self.prove(&a, g) {
                return false;
            }
        }
        let mut a = assumptions.to_vec();
        for &p in points {
            let e = self.ctx.tm.eq(var, p);
            a.push(self.ctx.tm.not(e));
        }
        // (For searches and word copies, the same said of each run of points `[p, p + m)` at
        // once, `var - p >= m` (modulo 2^32, the same values): a comparison the solver reasons
        // with more easily than with `m` disequalities, as where the bytes of a doubleword
        // tested whole meet what a loop's invariant says of the bytes before them.)
        let set: std::collections::HashSet<T> = points.iter().copied().collect();
        let runs = (search || (matches!(self.contract, Contract::Copy { .. }) && points.len() >= 4))
            && self.ctx.tm.width(var) == 32;
        for &p in points.iter().filter(|_| runs) {
            let back = self.ctx.tm.add_const(p, 0xffff_ffff);
            if set.contains(&back) {
                continue;
            }
            let mut m = 1u64;
            while m < 64 {
                let next = self.ctx.tm.add_const(p, m);
                if !set.contains(&next) {
                    break;
                }
                m += 1;
            }
            if m >= 2 {
                let d = self.ctx.tm.sub(var, p);
                let km = self.k32(m);
                let inside = self.ctx.tm.ult(d, km);
                a.push(self.ctx.tm.not(inside));
                if let Some(bound) = self.copy_run_bound(assumptions, &a, var, points, p, m) {
                    a.push(bound);
                }
            }
        }
        self.prove(&a, goal)
    }

    /// In the case outside every store (`outside`), is the byte at
    /// `var` either before this run or beyond the copy? Express the
    /// result as the very guards of the old range and the final byte.
    fn copy_run_bound(&mut self, assumptions: &[T], outside: &[T], var: T, points: &[T], p: T, m: u64) -> Option<T> {
        let Contract::Copy { d, n, .. } = self.contract else {
            return None;
        };
        let end = self.ctx.tm.add_const(p, m);
        let len = self.regs0[n];
        let base = self.regs0[d];
        let cursor = self.ctx.tm.add(base, end);
        let past = self.ctx.tm.ule(len, var);
        // A word copy can have a separate tail of up to three bytes
        // whose addresses use a rounded pointer. Try each as a boundary
        // if the run does not itself reach the end of the copy.
        let mut limits = vec![len];
        if m >= 4 && points.len() as u64 <= m + 3 {
            for &t in points {
                if self.ctx.tm.const_diff(t, p).is_none_or(|x| x >= m) {
                    limits.push(t);
                }
            }
        }
        for limit in limits {
            // base <= base + limit <= base + end rules out wrap of
            // both sums and establishes limit <= end. Compare the
            // pointers here, as the machine code does.
            let at = self.ctx.tm.add(base, limit);
            let no_wrap = self.ctx.tm.ule(base, at);
            let reached = self.ctx.tm.ule(at, cursor);
            let covers = self.ctx.tm.and(no_wrap, reached);
            if !self.prove(assumptions, covers) {
                continue;
            }
            if limit != len {
                let below = self.ctx.tm.ult(var, limit);
                let tail_excluded = self.ctx.tm.or(below, past);
                if !self.prove(outside, tail_excluded) {
                    continue;
                }
            }
            // Thus var < len implies var < limit <= end. Outside
            // [p, p+m) this implies var < p, even if p+m wraps.
            let one = self.k32(1);
            let nonempty = self.ctx.tm.ule(one, p);
            let room = self.ctx.tm.sub(p, one);
            let low = self.ctx.tm.ule(var, room);
            let before = self.ctx.tm.and(nonempty, low);
            return Some(self.ctx.tm.or(before, past));
        }
        None
    }

    /// The bytes the stores of the world logs of `mems` write (havocked ranges apart): the
    /// points a comparison of memory at an unknown address is split on (see `prove_every`).
    fn store_points(&mut self, mems: &[&Mem]) -> Vec<T> {
        let mut out = Vec::new();
        for m in mems {
            for w in &m.world {
                if w.havoc.is_some() {
                    continue;
                }
                for i in 0..w.size as u64 {
                    out.push(self.ctx.tm.add_const(w.addr, i));
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The offsets from the string's start of the bytes a path loaded from world memory:
    /// the points a statement about every byte of the string is split on.
    fn load_points(&mut self, accesses: &[(T, u8, bool)]) -> Vec<T> {
        let mut out = Vec::new();
        for &(a, size, write) in accesses {
            if write || self.ctx.region(a).is_some() {
                continue;
            }
            // (For the searches, not the constants of the code: no byte of the string.)
            if matches!(self.contract, Contract::Strchr | Contract::Memchr) && self.ctx.tm.as_const(a).is_some() {
                continue;
            }
            for i in 0..size as u64 {
                let b = self.ctx.tm.add_const(a, i);
                let s0 = self.string();
                out.push(self.ctx.tm.sub(b, s0));
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The points a statement about every byte of the string is split on: the bytes the
    /// path `accesses` loaded (`load_points`), and for `strchr` also those the assumptions
    /// `terms` load (`word_points`, of more than a byte, or of any size with `bytes`): a word
    /// loaded ahead and tested for the character in the
    /// iteration, whose bytes the iteration itself does not load, a byte tested before the
    /// base.
    fn string_points(&mut self, accesses: &[(T, u8, bool)], terms: &[T], bytes: bool) -> Vec<T> {
        let mut points = self.load_points(accesses);
        if matches!(self.contract, Contract::Strchr | Contract::Memchr) {
            points.extend(self.word_points(terms, bytes));
            points.sort_unstable();
            points.dedup();
        }
        points
    }

    /// The offsets from the string's start of the bytes of the loads of the entry memory
    /// that `terms` make: more points to split a statement about every byte on (see
    /// `prove_every`; only a choice of cases, which cover every value whichever they are).
    /// The bytes a path tested before the base it starts from, and those of a word loaded
    /// whole and tested in an earlier iteration, are among them, which `load_points` (the
    /// path's own loads) are not.
    fn word_points(&mut self, terms: &[T], bytes: bool) -> Vec<T> {
        use crate::term::Node;
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut stack: Vec<T> = terms.to_vec();
        while let Some(x) = stack.pop() {
            if !seen.insert(x) || seen.len() > 4096 {
                continue;
            }
            if let Node::Load(E0, a) = *self.ctx.tm.node(x)
                && (bytes || self.ctx.tm.width(x) > 8)
            {
                for i in 0..(self.ctx.tm.width(x) / 8) as u64 {
                    let b = self.ctx.tm.add_const(a, i);
                    let s0 = self.string();
                    out.push(self.ctx.tm.sub(b, s0));
                }
                continue;
            }
            stack.extend(children(&self.ctx.tm, x));
        }
        out
    }

    /// Is world memory `got` the same as `want` (a memory, or the contract's at the return
    /// for None) at every address, under the path condition `pc` and `extra`?
    fn same_memory(&mut self, pc: &[T], extra: &[T], got: &Mem, want: Option<&Mem>) -> bool {
        // (The address as an unknown offset `y` from the destination: the ranges the bytes
        // are read in are then ranges of `y`, which the solver compares with less work.)
        let base = match self.contract {
            Contract::Copy { d, .. } | Contract::Fill { d, .. } => self.regs0[d],
            Contract::Strlen
            | Contract::Strchr
            | Contract::Memchr
            | Contract::Strrchr
            | Contract::Strncpy
            | Contract::NsCall
            | Contract::Divide { .. }
            | Contract::Divide64 { .. } => self.regs0[0],
        };
        let y = self.sym("y", 32);
        let x = self.ctx.tm.add(base, y);
        let mut g = self.read_byte(pc, got, x);
        let mut w = match want {
            Some(m) => self.read_byte(pc, m, x),
            None => self.final_byte(x),
        };
        // (For `strncpy`, `Z` replaced by an offset the path condition makes it equal to,
        // where there is one: the terms compared then line up.  The same question under
        // `pc`, where both are the same value.)
        let mut known_z = None;
        if let Some((z, _)) = self.upto
            && let Some(c) = self.terminator_at(pc)
        {
            g = self.put(g, z, c);
            w = self.put(w, z, c);
            known_z = Some(self.ctx.tm.eq(z, c));
        }
        if g == w {
            return true;
        }
        let goal = self.ctx.tm.eq(g, w);
        let mut mems = vec![got];
        mems.extend(want);
        let points: Vec<T> = (self.store_points(&mems).into_iter())
            .map(|p| self.ctx.tm.sub(p, base))
            .collect();
        if std::env::var_os("CVERIF_DEBUG_QUALIFY").is_some() {
            let show = |q: &Self, t: T| q.ctx.tm.show(t).chars().take(600).collect::<String>();
            eprintln!(
                "qualify: memory at {}: got {} want {}",
                show(self, x),
                show(self, g),
                show(self, w)
            );
            for &p in &points {
                eprintln!("  point {}", show(self, p));
            }
        }
        let mut a = pc.to_vec();
        a.extend_from_slice(extra);
        // (For `strncpy`, the domain's statement about the bytes before `Z` at the byte the
        // contract copies there, `y` bytes into the source.)
        a.extend(self.dom_instances(&[], &[y]));
        a.extend(known_z);
        self.prove_every(&a, y, goal, &points)
    }

    /// For `strncpy`: an offset `c` that `pc` proves `Z` equal to, found among the bytes of
    /// the source `pc` holds zero (a terminator the code found).  None where there is none
    /// (or for any other contract).
    fn terminator_at(&mut self, pc: &[T]) -> Option<T> {
        use crate::term::Node;
        let (z, _) = self.upto?;
        let s0 = self.regs0[1];
        let mut offsets = Vec::new();
        for &t in pc {
            let Node::Eq(a, b) = *self.ctx.tm.node(t) else { continue };
            let side = match (self.ctx.tm.as_const(a), self.ctx.tm.as_const(b)) {
                (_, Some(0)) => a,
                (Some(0), _) => b,
                _ => continue,
            };
            let side = match *self.ctx.tm.node(side) {
                Node::ZExt(x) => x,
                _ => side,
            };
            if let Node::Load(E0, at) = *self.ctx.tm.node(side)
                && self.ctx.tm.width(side) == 8
            {
                offsets.push(self.ctx.tm.sub(at, s0));
            }
        }
        offsets.sort_unstable();
        offsets.dedup();
        for o in offsets {
            let mut a = pc.to_vec();
            a.extend(self.dom_instances(&[], &[o]));
            let g = self.ctx.tm.eq(z, o);
            if self.prove(&a, g) {
                return Some(o);
            }
        }
        None
    }

    /// Run every path from `start` under `pre` to its end.  With `probe`, stop at the first
    /// arrival at that cut point, and skip paths that fail.
    fn explore(&mut self, start: &Start, pre: &[T], probe: Option<u32>) -> Result<Vec<End>, String> {
        let mut out = Vec::new();
        self.ctx.decisions.clear();
        // (The questions of earlier explorations are done with: see `prove`.)
        self.ctx.prover.renew();
        let image = self.image;
        // (A division routine's calls are calls: of routines proved to divide, see `div_call`.)
        let calls = self.calls.clone();
        let classify = move |a: u32| {
            if !calls.contains(&(a & !1)) && image.segment_at(a & !1).is_some_and(|s| s.exec) {
                Callee::Internal
            } else {
                Callee::External(format!("{a:#x}"))
            }
        };
        loop {
            self.budget()?;
            self.paths += 1;
            if self.paths > MAX_PATHS * MAX_INSTANCES {
                return Err("too many paths".into());
            }
            self.ctx.restart(pre);
            self.ctx.hazards.clear();
            let at = start.head.unwrap_or(self.entry);
            let mut m = Machine::new(&mut self.ctx, at, self.regs0);
            m.set_profile(image);
            m.cuts = self.heads.clone();
            m.cut_stop = 1;
            m.accesses = Some(Vec::new());
            self.ctx.observed = (self.timing && probe.is_none()).then(Vec::new);
            match start.head {
                None => {
                    m.mem.epoch = E0;
                    m.fregs = self.fregs0;
                }
                Some(h) => {
                    m.enter_generalised(&mut self.ctx, h, start.regs, start.mem.clone(), &start.tag);
                    m.fregs = start.fregs;
                    m.at_start = true;
                }
            }
            self.ns_result = None;
            self.call_foralls.clear();
            let r = self.run_through(&mut m, &classify);
            self.leaks();
            let event = match r {
                Ok(Exit::Return) => Ok(Event::Return),
                Ok(Exit::Cut(t)) => Ok(Event::Cut(t)),
                // (An access whose alignment the path does not fix, taken misaligned: a
                // precondition of alignment may be what the code needs, see `with_align`.)
                Ok(Exit::Trap) if m.align_trap.is_some() => {
                    Err(format!("{MISALIGNED} ({})", m.trap_why.as_deref().unwrap_or("a trap")))
                }
                Ok(Exit::Trap) => Err("the code traps".to_string()),
                Ok(Exit::Hang) => Err("the code stays in a loop for ever".to_string()),
                Ok(Exit::Call { name }) => Err(format!("the code calls {name}, which is not code of the image")),
                Ok(Exit::Asm { name, .. }) => Err(format!("the code executes {name}")),
                Err(Stop::Undefined) | Err(Stop::Halt) => Err("the path stops".to_string()),
                Err(Stop::Unsupported(why) | Stop::Mismatch(why, _)) => Err(why),
                Err(e) => Err(format!("{e:?}")),
            }
            .and_then(|ev| {
                if !self.ctx.hazards.is_empty() {
                    Err("the code accesses its stack below the stack pointer".to_string())
                } else if !m.mem.exposed.is_empty() || !m.plain_state() {
                    Err("a state the proof does not follow".to_string())
                } else {
                    Ok(ev)
                }
            });
            match (event, probe) {
                (Ok(ev), _) => {
                    let hit = probe.is_some_and(|h| ev == Event::Cut(h));
                    let accesses = m.accesses.take().unwrap_or_default();
                    // (For `strncpy`, with the domain's statement about the bytes before `Z`
                    // at each byte the path loaded: what the path learnt of a byte it tested
                    // is then known of `Z`, on this path and from the cut point it arrives
                    // at, whose base keeps the path condition.)
                    let mut pc = self.ctx.pc.clone();
                    pc.extend(self.dom_instances(&accesses, &[]));
                    out.push(End {
                        event: ev,
                        ns_result: self.ns_result,
                        regs: m.regs,
                        fregs: m.fregs,
                        mem: m.mem.clone(),
                        accesses,
                        pc,
                        foralls: std::mem::take(&mut self.call_foralls),
                    });
                    if hit {
                        self.ctx.decisions.clear();
                        return Ok(out);
                    }
                }
                (Err(_), Some(_)) => {}
                (Err(e), None) => return Err(e),
            }
            if !self.ctx.next_path() {
                break;
            }
        }
        Ok(out)
    }

    /// Run the machine to its next exit, through what the contract lets the code do on
    /// the way: for a non-secure call, the call itself (`ns_call`) and a read of `CONTROL`
    /// (which changes nothing: an unknown value).
    fn run_through(&mut self, m: &mut Machine, classify: &dyn Fn(u32) -> Callee) -> Result<Exit, Stop> {
        loop {
            let r = m.run(&mut self.ctx, self.image, self.lr0, classify)?;
            match (&r, self.contract) {
                (Exit::Call { name }, Contract::NsCall) if name == crate::c::exec::NONSECURE => {
                    if self.ns_result.is_some() {
                        return Err(Stop::Unsupported("a second call into the non-secure state".into()));
                    }
                    if let Err(why) = self.ns_call(m) {
                        return Err(Stop::Unsupported(why));
                    }
                }
                (Exit::Call { .. }, Contract::Divide { signed, .. }) => {
                    if let Err(why) = self.div_call(m, signed) {
                        return Err(Stop::Unsupported(why));
                    }
                }
                (Exit::Call { .. }, Contract::Strrchr) => self.chr_call(m)?,
                (
                    Exit::Asm {
                        name, out: Some(rd), ..
                    },
                    Contract::NsCall,
                ) if name == "mrs control" => {
                    self.fresh += 1;
                    let mut v = self.ctx.named_sym(&format!("q.control#{}", self.fresh), 32);
                    // (Without a floating-point unit, which is what the executor models where
                    // the core's records deny one, FPCA and SFPA, bits 2 and 3, are RES0.)
                    if self.image.profile.allows(crate::thumb::arch::Need::Fp) == Some(false) {
                        let k = self.k32(!0xcu64 & 0xffff_ffff);
                        v = self.ctx.tm.and(v, k);
                    }
                    m.regs[*rd as usize] = v;
                }
                _ => return Ok(r),
            }
        }
    }

    /// The call of a non-secure call (see `Contract::NsCall`), on the path so far: its target
    /// and what the non-secure code finds in the registers, then the call itself.
    fn ns_call(&mut self, m: &mut Machine) -> Result<(), String> {
        let pc = self.ctx.pc.clone();
        let r4 = self.regs0[4];
        let target = m.indirect.take().ok_or("a call with no target")?;
        let g = self.ctx.tm.eq(target, r4);
        if !self.prove(&pc, g) {
            return Err("the call is not of the address in r4".into());
        }
        for i in 0..4 {
            let g = self.ctx.tm.eq(m.regs[i], self.regs0[i]);
            if !self.prove(&pc, g) {
                return Err(format!("r{i} at the call is not the caller's argument"));
            }
        }
        // (What the non-secure code may know: constants and the address it is called at.)
        for (i, &v) in m.regs.iter().enumerate().take(13).skip(5) {
            if self.ctx.tm.as_const(v).is_none() && v != r4 {
                let g = self.ctx.tm.eq(v, r4);
                if !self.prove(&pc, g) {
                    return Err(format!(
                        "r{i} at the call into the non-secure state holds the caller's data"
                    ));
                }
            }
        }
        for (f, name) in m.flag_terms(&mut self.ctx).into_iter().zip(["N", "Z", "C", "V"]) {
            if !only_of(&self.ctx.tm, f, r4) {
                return Err(format!(
                    "the {name} flag at the call into the non-secure state holds the caller's data"
                ));
            }
        }
        // (Where the core's records deny a floating-point unit there are no such registers,
        // and the executor makes every instruction of the unit trap.)
        if self.image.profile.allows(crate::thumb::arch::Need::Fp) != Some(false) {
            for i in 0..32 {
                let v = m.fregs[i];
                if self.ctx.tm.as_const(v).is_none() && !(i < 16 && v == self.fregs0[i]) {
                    return Err(format!(
                        "s{i} at the call into the non-secure state holds the caller's data"
                    ));
                }
            }
        }
        self.fresh += 1;
        m.finish_call(&mut self.ctx, 7000 + self.fresh as usize, None, None);
        // (Memory the non-secure code writes: the routine reads none, see `accesses`.)
        m.mem.world.clear();
        m.mem.epoch = E0 + self.fresh;
        self.ns_result = Some((m.regs[0], m.regs[1]));
        Ok(())
    }

    /// A call made by a division routine, on the path so far: of a routine proved to divide
    /// (of the same signedness), given a divisor its contract covers.  Its result is the
    /// quotient in r0 and, where the routine is also proved to return it, the remainder in
    /// r1; the rest as any callee leaves it (`Machine::finish_call`), and memory as it was
    /// (the contract lets the routine access none but its own frame, below the stack
    /// pointer, which the call forgets).
    fn div_call(&mut self, m: &mut Machine, signed: bool) -> Result<(), String> {
        let at = m.call_addr.take().ok_or("a call with no target")?;
        let pc = self.ctx.pc.clone();
        let (n, d) = (m.regs[0], m.regs[1]);
        let g = self.divisible(d);
        if !self.prove(&pc, g) {
            return Err(format!(
                "the code calls {at:#x} with a divisor no division contract covers"
            ));
        }
        self.callee(at, signed, false)
            .map_err(|why| format!("the code calls {at:#x}, which is not proved to divide: {why}"))?;
        let rem = self.callee(at, signed, true).is_ok();
        let (q, r) = self.quotient(n, d, signed);
        self.fresh += 1;
        m.finish_call(&mut self.ctx, 7000 + self.fresh as usize, Some(q), rem.then_some(r));
        Ok(())
    }

    /// A call made by `strrchr`, on the path so far: of a routine proved to meet `strchr`'s
    /// contract (`by_execution`, one level down: such a routine calls nothing), with memory
    /// as at entry (the routine has stored nothing to it) and a string `p` that is a suffix of
    /// the routine's own, `p = s + j` with `j <= Z`.  Then `p` is not a null pointer (`[s, s +
    /// Z]` does not wrap and `s` is not null), and its terminator is at `Z' = Z - j` with every
    /// byte before it non-zero (the domain's, from `j` on): the call is in `strchr`'s domain.
    /// For every such argument the callee returns, keeps r4-r11, the stack pointer and
    /// s16-s31, stores nothing and loads only bytes of the aligned blocks of `[p, p + Z']`, a
    /// part of the string (which `strrchr`'s contract lets it load); its result `R` is a null
    /// pointer where no byte of `[p, p + Z']` is `c'`, the low byte of r1 at the call, and
    /// else `p + i` with `i <= Z'`, the byte there `c'` and none before it.  So the call
    /// leaves r0 one of those results: the path forks on whether it is null (both may be),
    /// and where it is not, it is `s` plus an unknown offset with those facts (the statement
    /// about every byte as a `Forall` of the path, of an offset `o` from `s`: assumed only as
    /// instances).  The other registers the procedure call standard lets a callee change are
    /// unknown (`Machine::finish_call`), and memory is as it was.  A sound account of every
    /// execution of the call.
    fn chr_call(&mut self, m: &mut Machine) -> Result<(), Stop> {
        let no = |why: String| Stop::Unsupported(why);
        let at = (m.call_addr.take()).ok_or_else(|| no("a call with no target".into()))?;
        if !m.mem.world.is_empty() || m.mem.epoch != E0 || m.mem.fill.is_some() || !m.mem.exposed.is_empty() {
            return Err(no(format!("the code calls {at:#x} after changing memory")));
        }
        let pc = self.ctx.pc.clone();
        let s0 = self.regs0[0];
        let z = self.zero.expect("the domain of strrchr");
        let (p, c) = (m.regs[0], m.regs[1]);
        let j = self.ctx.tm.sub(p, s0);
        let within = self.ctx.tm.ule(j, z);
        if !self.prove(&pc, within) {
            return Err(no(format!("the code calls {at:#x} with a pointer not into the string")));
        }
        let r = match self.chr_callees.get(&at) {
            Some(r) => r.clone(),
            None => {
                let r = if self.depth > 0 {
                    Err("a call within a call".to_string())
                } else {
                    by_execution(
                        self.image,
                        at,
                        Contract::Strchr,
                        self.work,
                        self.depth + 1,
                        self.ctx.deadline,
                    )
                };
                self.chr_callees.insert(at, r.clone());
                r
            }
        };
        r.map_err(|why| {
            no(format!(
                "the code calls {at:#x}, which is not proved to be strchr: {why}"
            ))
        })?;
        let c = self.ctx.tm.trunc(c, 8);
        // (The two outcomes as two paths, the result as an offset `I` from `s`, `R = s + I`
        // where it is not null: `i = I - j`, and with `j <= Z`, `i <= Z - j` is `j <= I <=
        // Z`, and an offset `o - j` of `p` below `i` (up to `Z - j`) is `j <= o < I` (`j <= o
        // <= Z`).  The same facts, said in terms the solver relates with less work.)
        let pick = self.sym("chr.null", 1);
        let one = self.ctx.tm.konst(1, 1);
        let null = self.ctx.tm.eq(pick, one);
        let null = self.ctx.branch(null)?;
        let o = self.sym("o", 32);
        let from = self.ctx.tm.ule(j, o);
        let found = if null {
            // No byte of `[p, s + Z]` is `c'`.
            let upto = self.ctx.tm.ule(o, z);
            let range = self.ctx.tm.and(from, upto);
            self.forall_not(o, range, c);
            self.k32(0)
        } else {
            // `R = s + I`, `j <= I <= Z`, the byte there `c'` and none of `[p, R)`.
            let i = self.sym("chr.at", 32);
            let lo = self.ctx.tm.ule(j, i);
            let hi = self.ctx.tm.ule(i, z);
            let r = self.ctx.tm.add(s0, i);
            let b = self.ctx.tm.load(E0, r, 1);
            let hit = self.ctx.tm.eq(b, c);
            for f in [lo, hi, hit] {
                self.ctx.pc.push(f);
            }
            let before = self.ctx.tm.ult(o, i);
            let range = self.ctx.tm.and(from, before);
            self.forall_not(o, range, c);
            r
        };
        self.fresh += 1;
        m.finish_call(&mut self.ctx, 7000 + self.fresh as usize, Some(found), None);
        Ok(())
    }

    /// For `chr_call`: no byte `s + o` of the string with `range` (of `o`) is `c`, a statement
    /// of the path about every `o`.
    fn forall_not(&mut self, o: T, range: T, c: T) {
        let at = self.ctx.tm.add(self.regs0[0], o);
        let b = self.ctx.tm.load(E0, at, 1);
        let not_c = self.ctx.tm.ne(b, c);
        let body = self.ctx.tm.implies(range, not_c);
        self.call_foralls.push(Forall { var: o, body });
    }

    /// Is the routine at `at` proved to meet the division contract (`divide`, one level down)?
    fn callee(&mut self, at: u32, signed: bool, rem: bool) -> Result<(), String> {
        if let Some(r) = self.callees.get(&(at, signed, rem)) {
            return r.clone();
        }
        let r = divide(
            self.image,
            at,
            signed,
            rem,
            self.work,
            self.depth + 1,
            self.ctx.deadline,
        );
        self.callees.insert((at, signed, rem), r.clone());
        r
    }

    fn run(&mut self) -> Result<(), String> {
        let start = Start {
            head: None,
            regs: self.regs0,
            fregs: self.fregs0,
            mem: Mem::default(),
            tag: String::new(),
        };
        let pre = self.pre.clone();
        let ends = self.explore(&start, &pre, None)?;
        let mut bases = Vec::new();
        for e in ends {
            self.ends(e, &[], &mut bases)?;
        }
        let mut peeled = 0;
        while !bases.is_empty() {
            self.instances += 1;
            let b = self.next_base(&mut bases);
            if b.concrete > 0 {
                peeled += 1;
            }
            if self.instances - peeled > MAX_INSTANCES || peeled > MAX_PEELED {
                return Err("too many loop instances".into());
            }
            self.instance(b, &mut bases)?;
        }
        Ok(())
    }

    /// The base to prove next: the arrivals at a cut point that no cut point of another
    /// pending arrival reaches (so that every arrival there that the pending ones lead to is
    /// known), merged into one where they can be (see `merge`).  Where every cut point is
    /// reached by another (loops within loops), those at the first.  (Only an order and a
    /// grouping: every arrival is proved, alone or as an instance of the merged base.)
    fn next_base(&mut self, bases: &mut Vec<Base>) -> Base {
        let pending: BTreeSet<u32> = bases.iter().map(|b| b.head).collect();
        let first = (pending.iter().copied())
            .find(|&h| (pending.iter()).all(|&o| o == h || !self.reach.get(&o).is_some_and(|r| r.contains(&h))))
            .unwrap_or_else(|| *pending.iter().next().expect("a base"));
        if let Some(i) = bases.iter().position(|b| b.head == first && b.alone) {
            return bases.remove(i);
        }
        let mut group = Vec::new();
        let mut i = 0;
        while i < bases.len() {
            if bases[i].head == first && group.first().is_none_or(|b: &Base| Self::compatible(b, &bases[i])) {
                group.push(bases.remove(i));
            } else {
                i += 1;
            }
        }
        if group.len() == 1 {
            return group.pop().expect("a base");
        }
        let (mut g, maps) = self.merge(&group);
        g.arrivals = group.into_iter().zip(maps).collect();
        g
    }

    fn same_frame(a: &Mem, b: &Mem) -> bool {
        let same_writes = |x: &[Write], y: &[Write]| {
            x.len() == y.len()
                && x.iter().zip(y).all(|(p, q)| {
                    (p.addr, p.size, p.val, p.guard, p.havoc, p.float)
                        == (q.addr, q.size, q.val, q.guard, q.havoc, q.float)
                })
        };
        a.private.len() == b.private.len()
            && (a.private.iter()).all(|(k, v)| b.private.get(k).is_some_and(|w| same_writes(v, w)))
    }

    /// Each merged base needs one frame and one set of facts about the
    /// entry memory. Group compatible arrivals even when others at the
    /// same head have different spills. An unaligned copy builds a partial
    /// word on its stack in three ways, each with several arrival paths.
    fn compatible(b1: &Base, b: &Base) -> bool {
        let same_mem = |a: &Mem, b: &Mem| {
            a.epoch == b.epoch
                && a.exposed.is_empty()
                && b.exposed.is_empty()
                && a.fill.is_none()
                && b.fill.is_none()
                && a.private_stores == b.private_stores
                && Self::same_frame(a, b)
        };
        b.regs[13] == b1.regs[13]
            && b.fregs == b1.fregs
            && same_mem(&b.mem, &b1.mem)
            && b.foralls.len() == b1.foralls.len()
            && (b.foralls.iter().zip(&b1.foralls)).all(|(x, y)| (x.var, x.body) == (y.var, y.body))
    }

    /// One base that every arrival of `group` (at the same cut point) is an instance of:
    /// registers on which the arrivals differ are a value of the first arrival plus or
    /// minus a parameter (a fresh unknown, one per group of registers that differ by the
    /// same terms, as terms or proved under each arrival's path condition: a pointer into
    /// each block and a count of what is left move together), the path condition the
    /// conditions every arrival has and the disjunction, over the arrivals, of the rest of
    /// its condition with the parameters at its values, the memory the first's.  With it,
    /// the parameters' values for each arrival.
    ///
    /// Nothing is assumed of it: the induction from a merged base proves, for each arrival,
    /// that the arrival is the base's state at iteration zero with the parameters given
    /// those values (registers equal, memory as the invariant's, every fact), under the
    /// arrival's own path condition (which implies the base's: its conjuncts are the common
    /// ones and its own disjunct); and the step is proved for every value of the parameters
    /// (they are unknowns) the base's path condition allows.  So every arrival is in the
    /// invariant's state, as for a base of its own (see `induct`).
    fn merge(&mut self, group: &[Base]) -> (Base, Vec<HashMap<T, T>>) {
        let b1 = &group[0];
        let mut regs = b1.regs;
        // (Per group of registers: the parameter and its value for each arrival.)
        let mut params: Vec<(T, Vec<T>)> = Vec::new();
        for i in 0..15 {
            if i == 13 {
                continue;
            }
            let diffs: Vec<T> = (group[1..].iter())
                .map(|b| self.ctx.tm.sub(b.regs[i], b1.regs[i]))
                .collect();
            if diffs.iter().all(|&t| self.ctx.tm.as_const(t) == Some(0)) {
                continue;
            }
            // (The same differences, or their negations, for every arrival: as terms, or
            // proved under the arrival's path condition.)
            let mut found = None;
            'groups: for (g, (_, d)) in params.iter().enumerate() {
                for plus in [true, false] {
                    let mut all = true;
                    for (j, b) in group[1..].iter().enumerate() {
                        let want = if plus { d[j] } else { self.ctx.tm.neg(d[j]) };
                        if want != diffs[j] {
                            let e = self.ctx.tm.eq(want, diffs[j]);
                            if self.ctx.tm.as_const(e) == Some(0) || !self.prove(&b.pc, e) {
                                all = false;
                                break;
                            }
                        }
                    }
                    if all {
                        found = Some((g, plus));
                        break 'groups;
                    }
                }
            }
            if let Some((g, plus)) = found {
                let p = params[g].0;
                regs[i] = if plus {
                    self.ctx.tm.add(b1.regs[i], p)
                } else {
                    self.ctx.tm.sub(b1.regs[i], p)
                };
            } else {
                let p = self.sym("p", 32);
                self.counts.insert(p);
                // (Constant time: the parameter is the same in two executions that come by
                // the same arrival where its value at each arrival is a public term.)
                if self.timing && diffs.iter().all(|&d| self.is_public(d)) {
                    self.public.insert(p);
                }
                regs[i] = self.ctx.tm.add(b1.regs[i], p);
                params.push((p, diffs));
            }
        }
        // (The first arrival: every parameter zero.)
        let zero = self.k32(0);
        let mut maps = vec![params.iter().map(|(p, _)| (*p, zero)).collect::<HashMap<T, T>>()];
        for j in 0..group.len() - 1 {
            maps.push(params.iter().map(|(p, d)| (*p, d[j])).collect());
        }
        let common: std::collections::HashSet<T> = (group[1..].iter()).fold(
            b1.pc.iter().copied().collect(),
            |acc: std::collections::HashSet<T>, b| {
                let other: std::collections::HashSet<T> = b.pc.iter().copied().collect();
                acc.intersection(&other).copied().collect()
            },
        );
        let mut pc: Vec<T> = b1.pc.iter().copied().filter(|t| common.contains(t)).collect();
        // (And that the state is one of the arrivals': the rest of its path condition, with
        // the parameters at their values for it.)
        let mut any = self.ctx.tm.fals();
        for (b, map) in group.iter().zip(&maps) {
            let mut one = self.ctx.tm.tru();
            for &t in b.pc.iter().filter(|t| !common.contains(t)) {
                one = self.ctx.tm.and(one, t);
            }
            let mut kv: Vec<(T, T)> = map.iter().map(|(&p, &v)| (p, v)).collect();
            kv.sort_unstable();
            for (p, v) in kv {
                let e = self.ctx.tm.eq(p, v);
                one = self.ctx.tm.and(one, e);
            }
            any = self.ctx.tm.or(any, one);
        }
        pc.push(any);
        let g = Base {
            head: b1.head,
            regs,
            fregs: b1.fregs,
            mem: b1.mem.clone(),
            pc,
            accesses: Vec::new(),
            foralls: b1.foralls.clone(),
            arrivals: Vec::new(),
            alone: false,
            peeled: group.iter().any(|b| b.peeled),
            concrete: 0,
        };
        (g, maps)
    }

    /// The obligations of a path's end that is not an arrival at its own instance's cut
    /// point: its accesses, and the contract at a return; an arrival at a cut point is a base.
    fn ends(&mut self, e: End, foralls: &[Forall], bases: &mut Vec<Base>) -> Result<(), String> {
        // (With what the path's calls established: see `chr_call`.)
        let mut all = foralls.to_vec();
        all.extend(e.foralls.iter().copied());
        let foralls = &all[..];
        self.accesses(&e, foralls)?;
        match e.event {
            Event::Return => self.post(&e, foralls),
            Event::Cut(t) => {
                let b = Base {
                    head: t,
                    regs: e.regs,
                    fregs: e.fregs,
                    mem: e.mem,
                    pc: e.pc,
                    accesses: e.accesses,
                    foralls: foralls.to_vec(),
                    arrivals: Vec::new(),
                    alone: false,
                    peeled: false,
                    concrete: 0,
                };
                let b = if matches!(self.contract, Contract::Strchr | Contract::Memchr) {
                    self.rebase(b)
                } else {
                    b
                };
                bases.push(b);
                Ok(())
            }
        }
    }

    /// Does `t` mention one of the unknowns `of`?
    fn mentions(&self, t: T, of: &std::collections::HashSet<T>, memo: &mut HashMap<T, bool>) -> bool {
        if let Some(&m) = memo.get(&t) {
            return m;
        }
        let m = of.contains(&t)
            || children(&self.ctx.tm, t)
                .into_iter()
                .any(|c| self.mentions(c, of, memo));
        memo.insert(t, m);
        m
    }

    /// An arrival at a cut point `b` whose pointer into the string is an offset made of
    /// iteration counts (or parameters) of the loops before it, `s + p + 4k + 4`, stated
    /// with a fresh unknown `B` for that offset, `s + B`, and only what is known of `B`.
    ///
    /// Soundness.  First a change of unknowns: one count `x` of the offset (coefficient 1)
    /// is replaced everywhere (registers, path condition, the statements about every byte,
    /// the accesses) by `B - rest`, `rest` the offset's other terms.  `x = B - rest` and
    /// `B = x + rest` are inverse maps between the values of `x` and of `B` (the other
    /// unknowns fixed), so the states the base describes are the same states.  Then facts
    /// proved of them are added (the pointer aligned to 4 or 8, `B < 8`, `B <= Z`, `B <= n`
    /// for `memchr`, every byte before it not the character), and a register proved equal in
    /// them to an argument plus or minus `B` is given that value (the same value in every
    /// state).  Then what still mentions a count is let go: a conjunct of the path condition
    /// or a statement about every byte is dropped, a register is given a fresh unknown value.
    /// That only lets the base stand for more states: every execution through the arrival is
    /// one through the new base, whose every path is then explored and proved as from any
    /// base.  (Where memory mentions a count, or no register is such a pointer, the arrival is
    /// kept as it is.)  `B` is then a count like the others: it is an unknown of this base
    /// alone (and of the bases after it), so the same change of unknowns may be made of it.
    fn rebase(&mut self, b: Base) -> Base {
        let s0 = self.string();
        let mut memo = HashMap::new();
        let counts = self.counts.clone();
        if counts.is_empty() {
            return b;
        }
        let mem_free = (b.mem.world.iter().chain(b.mem.private.values().flatten()))
            .all(|w| !self.mentions(w.addr, &counts, &mut memo) && !self.mentions(w.val, &counts, &mut memo))
            && b.mem.fill.is_none()
            && b.mem.exposed.is_empty();
        if !mem_free {
            return b;
        }
        let mut pick = None;
        for i in (0..13).filter(|&i| i != 13) {
            let off = self.ctx.tm.sub(b.regs[i], s0);
            let (ts, _) = self.ctx.tm.linear(off);
            if ts.iter().any(|&(t, _)| !counts.contains(&t)) {
                continue;
            }
            if let Some(&(x, _)) = ts.iter().find(|&&(t, c)| c == 1 && counts.contains(&t)) {
                pick = Some((i, off, x));
                break;
            }
        }
        let Some((i, off, x)) = pick else { return b };
        let bsym = self.sym("b", 32);
        let rest = self.ctx.tm.sub(off, x);
        let xv = self.ctx.tm.sub(bsym, rest);
        let mut map = HashMap::new();
        map.insert(x, xv);
        let mut sm = HashMap::new();
        let mut sub = |q: &mut Self, t: T| q.ctx.tm.subst_deep(t, &map, &mut sm);
        let regs: [T; 16] = std::array::from_fn(|j| sub(self, b.regs[j]));
        let fregs: [T; 32] = std::array::from_fn(|j| sub(self, b.fregs[j]));
        let pc: Vec<T> = b.pc.iter().map(|&t| sub(self, t)).collect();
        let foralls: Vec<Forall> = (b.foralls.iter())
            .map(|f| Forall {
                var: f.var,
                body: sub(self, f.body),
            })
            .collect();
        let accesses: Vec<(T, u8, bool)> = b.accesses.iter().map(|&(a, n, w)| (sub(self, a), n, w)).collect();
        if self.ctx.tm.sub(regs[i], s0) != bsym {
            return b;
        }
        // (The facts, proved of the same states before anything is let go.)
        let mut added = Vec::new();
        let mut a = pc.clone();
        a.extend(self.instances_at_zero(&foralls));
        // (The pointer aligned to 4 or 8; not past the terminator, `B <= Z`; not wrapping,
        // `B <= -s`.)
        let mut candidates = Vec::new();
        for align in [4u32, 8] {
            candidates.push(self.aligned(regs[i], align));
        }
        // (Less than an aligned block on, `B < 8`: after a byte loop up to the doubleword
        // boundary.)
        let blk = self.k32(BLOCK);
        candidates.push(self.ctx.tm.ult(bsym, blk));
        if let Some(z) = self.zero {
            candidates.push(self.ctx.tm.ule(bsym, z));
        }
        // (For `memchr`, not past the end of the block, `B <= n`.)
        if self.contract == Contract::Memchr {
            candidates.push(self.ctx.tm.ule(bsym, self.regs0[2]));
        }
        let zero = self.k32(0);
        let top = self.ctx.tm.sub(zero, s0);
        candidates.push(self.ctx.tm.ule(bsym, top));
        for g in candidates {
            let full = self.ctx.prover.budget;
            self.ctx.prover.budget = full.min(FACT_CONFLICTS);
            let ok = self.prove(&a, g);
            self.ctx.prover.budget = full;
            if ok {
                added.push(g);
            }
        }
        // (And what the search says of every byte before the pointer: a word the path tested
        // whole is then known byte by byte.)
        let mut every = Vec::new();
        let kinds: &[u8] = match self.contract {
            Contract::Strchr => &[0, 1],
            Contract::Memchr => &[2],
            _ => &[],
        };
        for &kind in kinds {
            let o = self.sym("o", 32);
            let body = match kind {
                0 => self.nonzero_before(o, bsym),
                1 => self.none_before(o, bsym),
                _ => self.not_ch_before(o, bsym),
            };
            let mut a = a.clone();
            a.extend(self.instances_at(&foralls, o));
            a.extend(self.dom_instances(&accesses, &[o]));
            let points = self.string_points(&accesses, &a, true);
            if self.prove_every(&a, o, body, &points) {
                every.push(Forall { var: o, body });
            }
        }
        let mut memo = HashMap::new();
        let mut pc: Vec<T> = pc
            .into_iter()
            .filter(|&t| !self.mentions(t, &counts, &mut memo))
            .collect();
        pc.extend(added);
        let mut foralls: Vec<Forall> = (foralls.into_iter())
            .filter(|f| !self.mentions(f.body, &counts, &mut memo))
            .collect();
        foralls.extend(every);
        let accesses: Vec<(T, u8, bool)> = (accesses.into_iter())
            .filter(|a| !self.mentions(a.0, &counts, &mut memo))
            .collect();
        // (A register that mentions a count or `B` (other than the pointer) is restated as
        // an argument plus or minus `B` where that is proved of the same states, `a` (a
        // count of bytes left, `n - B`, which the code may hold as `(n - B) & 7`: newlib's
        // `memchr` for ARMv7E-M), an equal value; else one that mentions a count is given a
        // fresh unknown value.)
        let mut regs = regs;
        let only_b: std::collections::HashSet<T> = [bsym].into_iter().collect();
        let mut memo_b = HashMap::new();
        for (j, r) in regs.iter_mut().enumerate() {
            let counted = self.mentions(*r, &counts, &mut memo);
            if j == i || j == 13 || j == 15 || !(counted || self.mentions(*r, &only_b, &mut memo_b)) {
                continue;
            }
            let args: [T; 4] = std::array::from_fn(|v| self.regs0[v]);
            let mut restated = None;
            'find: for arg in args {
                for minus in [true, false] {
                    let t = if minus {
                        self.ctx.tm.sub(arg, bsym)
                    } else {
                        self.ctx.tm.add(arg, bsym)
                    };
                    let g = self.ctx.tm.eq(*r, t);
                    let full = self.ctx.prover.budget;
                    self.ctx.prover.budget = full.min(FACT_CONFLICTS);
                    let ok = self.prove(&a, g);
                    self.ctx.prover.budget = full;
                    if ok {
                        restated = Some(t);
                        break 'find;
                    }
                }
            }
            match restated {
                Some(t) => *r = t,
                None if counted => *r = self.sym(&format!("r{j}"), 32),
                None => {}
            }
        }
        let mut fregs = fregs;
        for (j, r) in fregs.iter_mut().enumerate() {
            if self.mentions(*r, &counts, &mut memo) {
                *r = self.sym(&format!("s{j}"), 32);
            }
        }
        if std::env::var_os("CVERIF_DEBUG_QUALIFY").is_some() {
            eprintln!(
                "qualify: rebased arrival at {:#x}: r{i} = {}, {} of {} conditions kept, {} of {} statements",
                b.head,
                self.ctx.tm.show(regs[i]),
                pc.len(),
                b.pc.len(),
                foralls.len(),
                b.foralls.len()
            );
        }
        // (`B` is an unknown of this base alone, like a count: an arrival after it whose
        // pointer is `s + B` plus counts may be restated in turn.)
        self.counts.insert(bsym);
        Base {
            regs,
            fregs,
            pc,
            foralls,
            accesses,
            ..b
        }
    }

    /// Every load and store of the path is one the contract allows.
    fn accesses(&mut self, e: &End, foralls: &[Forall]) -> Result<(), String> {
        let r = self.regs0;
        for &(a, size, write) in &e.accesses {
            if self.ctx.region(a).is_some() {
                continue; // the routine's own stack frame
            }
            if !write
                && self
                    .ctx
                    .tm
                    .as_const(a)
                    .is_some_and(|c| self.image.read_const(c as u32, size as u32).is_some())
            {
                continue; // constants of the code
            }
            let mut assumptions = e.pc.clone();
            assumptions.extend(self.instances_at_zero(foralls));
            // (For a string: every byte before the one the load is allowed by is non-zero,
            // for an unknown offset `o` of the string.)
            let o = self.sym("o", 32);
            let mut every = false;
            // (A load of a block's own bytes is asked about first, as such: the question is
            // smaller than that of the aligned words around them.)
            let mut proved = false;
            // (A load of a string within one aligned block, from a byte every byte before
            // which is non-zero: the per-byte rule above with the load's first byte for `c`,
            // asked in this form first, which spares the solver the arithmetic of `max`.)
            if !proved && !write && matches!(self.contract, Contract::Strlen | Contract::Strchr) {
                let s0 = r[0];
                let m = self.k32(!(BLOCK - 1) & 0xffff_ffff);
                let last = self.ctx.tm.add_const(a, size as u64 - 1);
                let (wa, wl) = (self.ctx.tm.and(a, m), self.ctx.tm.and(last, m));
                let same = self.ctx.tm.eq(wa, wl);
                let upto = self.ctx.tm.sub(a, s0);
                let nz = self.nonzero_before(o, upto);
                let mut asm = assumptions.clone();
                asm.extend(self.instances_at(foralls, o));
                let points = self.string_points(&e.accesses, &asm, true);
                proved = self.prove(&assumptions, same) && self.prove_every(&asm, o, nz, &points);
            }
            // (For `strncpy`, likewise: a load within one aligned block whose first byte is
            // one of `[s, s + Zc)`, the rule below with that byte for `c`; for `memchr`, of
            // `[s, s + Wc)`.)
            if !proved && !write && matches!(self.contract, Contract::Strncpy | Contract::Memchr) {
                let (s0, zc) = if self.contract == Contract::Memchr {
                    let w = self.zero.expect("the domain of memchr");
                    (r[0], self.found_extent(w))
                } else {
                    let (z, _) = self.upto.expect("the domain of strncpy");
                    (r[1], self.read_extent(z))
                };
                let m = self.k32(!(BLOCK - 1) & 0xffff_ffff);
                let last = self.ctx.tm.add_const(a, size as u64 - 1);
                let (wa, wl) = (self.ctx.tm.and(a, m), self.ctx.tm.and(last, m));
                let same = self.ctx.tm.eq(wa, wl);
                let off = self.ctx.tm.sub(a, s0);
                let within = self.ctx.tm.ult(off, zc);
                let g = self.ctx.tm.and(same, within);
                let mut asm = assumptions.clone();
                if self.contract == Contract::Memchr {
                    asm.extend(self.instances_at(foralls, off));
                    asm.extend(self.dom_instances(&e.accesses, &[off]));
                }
                let points = self.load_points(&e.accesses);
                proved = self.prove_found(&asm, g, &points);
                // (Or with the block's first byte for `c`: the load within one aligned block
                // whose first byte is one of `[s, s + Zc)` (`[s, s + Wc)`), as where a
                // doubleword loop reads the word after the one the search stops in.  `c` is
                // then a byte of the range, and every byte loaded is in its aligned block.)
                if !proved {
                    let off = self.ctx.tm.sub(wa, s0);
                    let within = self.ctx.tm.ult(off, zc);
                    let g = self.ctx.tm.and(same, within);
                    let mut asm = assumptions.clone();
                    if self.contract == Contract::Memchr {
                        asm.extend(self.instances_at(foralls, off));
                        asm.extend(self.dom_instances(&e.accesses, &[off]));
                    }
                    proved = self.prove_found(&asm, g, &points);
                }
            }
            for wide in [false, true] {
                if proved
                    || (wide
                        && !matches!(
                            (self.contract, write),
                            (Contract::Copy { .. } | Contract::Strncpy | Contract::Memchr, false)
                        ))
                {
                    continue;
                }
                let mut goal = self.ctx.tm.tru();
                for i in 0..size as u64 {
                    let b = self.ctx.tm.add_const(a, i);
                    let ok = match (self.contract, write) {
                        (Contract::Copy { d, n, .. }, true) | (Contract::Fill { d, n, .. }, true) => {
                            let off = self.ctx.tm.sub(b, r[d]);
                            self.ctx.tm.ult(off, r[n])
                        }
                        (Contract::Copy { s, n, .. }, false) if !wide => {
                            // A byte of [s, s + n).
                            let off = self.ctx.tm.sub(b, r[s]);
                            self.ctx.tm.ult(off, r[n])
                        }
                        (Contract::Copy { s, n, .. }, false) => {
                            // An aligned word that holds a byte of [s, s + n): w < s + n and
                            // s < w + 4 (64 bits: no wrap).
                            let m = self.k32(!3u64 & 0xffff_ffff);
                            let w = self.ctx.tm.and(b, m);
                            let (w, s6, n6) = (self.z64(w), self.z64(r[s]), self.z64(r[n]));
                            let end = self.ctx.tm.add(s6, n6);
                            let below = self.ctx.tm.ult(w, end);
                            let w4 = self.ctx.tm.add_const(w, 4);
                            let above = self.ctx.tm.ult(s6, w4);
                            self.ctx.tm.and(below, above)
                        }
                        (Contract::Strncpy, true) => {
                            // A byte of [d, d + n).
                            let off = self.ctx.tm.sub(b, r[0]);
                            self.ctx.tm.ult(off, r[2])
                        }
                        (Contract::Strncpy, false) => {
                            // A byte of [s, s + Zc), or (wide) a byte in the aligned block
                            // of one: `c = max(s, w)` is in `b`'s aligned block and below
                            // `s + Zc`.  (The same argument as for `strlen`: such a block
                            // never crosses a protection region.)
                            let (z, _) = self.upto.expect("the domain of strncpy");
                            let zc = self.read_extent(z);
                            if wide {
                                let m = self.k32(!(BLOCK - 1) & 0xffff_ffff);
                                let w = self.ctx.tm.and(b, m);
                                let before = self.ctx.tm.ult(w, r[1]);
                                let c = self.ctx.tm.ite(before, r[1], w);
                                let cw = self.ctx.tm.and(c, m);
                                let same = self.ctx.tm.eq(cw, w);
                                let off = self.ctx.tm.sub(c, r[1]);
                                let within = self.ctx.tm.ult(off, zc);
                                self.ctx.tm.and(same, within)
                            } else {
                                let off = self.ctx.tm.sub(b, r[1]);
                                self.ctx.tm.ult(off, zc)
                            }
                        }
                        (Contract::Memchr, false) => {
                            // A byte of [s, s + Wc), or (wide) a byte in the aligned block of
                            // one (see `strncpy`'s).
                            let w = self.zero.expect("the domain of memchr");
                            let wc = self.found_extent(w);
                            if wide {
                                let m = self.k32(!(BLOCK - 1) & 0xffff_ffff);
                                let bw = self.ctx.tm.and(b, m);
                                let before = self.ctx.tm.ult(bw, r[0]);
                                let c = self.ctx.tm.ite(before, r[0], bw);
                                let cw = self.ctx.tm.and(c, m);
                                let same = self.ctx.tm.eq(cw, bw);
                                let off = self.ctx.tm.sub(c, r[0]);
                                let within = self.ctx.tm.ult(off, wc);
                                self.ctx.tm.and(same, within)
                            } else {
                                let off = self.ctx.tm.sub(b, r[0]);
                                self.ctx.tm.ult(off, wc)
                            }
                        }
                        (Contract::Fill { .. }, false)
                        | (Contract::Strlen | Contract::Strchr | Contract::Memchr | Contract::Strrchr, true)
                        | (Contract::NsCall | Contract::Divide { .. } | Contract::Divide64 { .. }, _) => {
                            self.ctx.tm.fals()
                        }
                        (Contract::Strlen | Contract::Strchr | Contract::Strrchr, false) => {
                            // c = max(s, w) is in b's aligned block, and every byte of [s, c)
                            // is non-zero.
                            every = true;
                            let s0 = r[0];
                            let m = self.k32(!(BLOCK - 1) & 0xffff_ffff);
                            let w = self.ctx.tm.and(b, m);
                            let before = self.ctx.tm.ult(w, s0);
                            let c = self.ctx.tm.ite(before, s0, w);
                            let cw = self.ctx.tm.and(c, m);
                            let same = self.ctx.tm.eq(cw, w);
                            let upto = self.ctx.tm.sub(c, s0);
                            let nz = self.nonzero_before(o, upto);
                            self.ctx.tm.and(same, nz)
                        }
                    };
                    goal = self.ctx.tm.and(goal, ok);
                }
                proved = if every {
                    let mut a = assumptions.clone();
                    a.extend(self.instances_at(foralls, o));
                    let points = self.string_points(&e.accesses, &a, true);
                    self.prove_every(&a, o, goal, &points)
                } else if self.contract == Contract::Memchr {
                    // (With what the domain and the loops say of every byte at the one loaded.)
                    let off = self.ctx.tm.sub(a, r[0]);
                    let mut asm = assumptions.clone();
                    asm.extend(self.instances_at(foralls, off));
                    asm.extend(self.dom_instances(&e.accesses, &[off]));
                    let points = self.load_points(&e.accesses);
                    self.prove_found(&asm, goal, &points)
                } else {
                    self.prove(&assumptions, goal)
                };
            }
            if !proved {
                let what = if write { "stores" } else { "loads" };
                return Err(format!(
                    "the code {what} {size} byte(s) at {} where the contract does not allow it",
                    self.ctx.tm.show(a).chars().take(200).collect::<String>()
                ));
            }
        }
        Ok(())
    }

    /// The contract at a return.
    fn post(&mut self, e: &End, foralls: &[Forall]) -> Result<(), String> {
        let r = self.regs0;
        let mut assumptions = e.pc.clone();
        assumptions.extend(self.instances_at_zero(foralls));
        // Registers the callee keeps.
        let mut keep: Vec<(T, T, String)> = Vec::new();
        keep.push((e.regs[13], self.sp0, "the stack pointer".into()));
        for i in 4..12 {
            keep.push((e.regs[i], r[i], format!("r{i}")));
        }
        if !self.fp_absent {
            for i in 16..32 {
                keep.push((e.fregs[i], self.fregs0[i], format!("s{i}")));
            }
        }
        for (got, want, what) in keep {
            if got != want {
                let g = self.ctx.tm.eq(got, want);
                if !self.prove(&assumptions, g) {
                    return Err(format!("{what} is not kept"));
                }
            }
        }
        // The value returned.
        match self.contract {
            Contract::Copy { d, ret: true, .. } | Contract::Fill { d, ret: true, .. } => {
                let g = self.ctx.tm.eq(e.regs[0], r[d]);
                if !self.prove(&assumptions, g) {
                    return Err("the value returned is not the destination".into());
                }
            }
            Contract::Strncpy => {
                let g = self.ctx.tm.eq(e.regs[0], r[0]);
                if !self.prove(&assumptions, g) {
                    return Err("the value returned is not the destination".into());
                }
            }
            Contract::Strlen => {
                let l = e.regs[0];
                let at = self.ctx.tm.add(r[0], l);
                let b = self.ctx.tm.load(E0, at, 1);
                let zb = self.ctx.tm.konst(8, 0);
                let ends = self.ctx.tm.eq(b, zb);
                let o = self.sym("o", 32);
                let nz = self.nonzero_before(o, l);
                let mut a = assumptions.clone();
                a.extend(self.instances_at(foralls, o));
                let points = self.load_points(&e.accesses);
                if !self.prove(&assumptions, ends) || !self.prove_every(&a, o, nz, &points) {
                    return Err("the value returned is not the length of the string".into());
                }
            }
            Contract::Strchr => {
                // A null pointer where no byte of the string, its terminator included, is the
                // character; else a pointer to the first byte that is (at most the
                // terminator's offset, so in the string).  Asked of an unknown offset `o` of
                // the string: none of the bytes up to the terminator, or before the one
                // returned, is the character.
                let (s, ret) = (r[0], e.regs[0]);
                let z = self.zero.expect("the domain of strchr");
                let c = self.ctx.tm.trunc(r[1], 8);
                let zero = self.k32(0);
                let null = self.ctx.tm.eq(ret, zero);
                let o = self.sym("o", 32);
                let at = self.ctx.tm.add(s, o);
                let b = self.ctx.tm.load(E0, at, 1);
                let not_c = self.ctx.tm.ne(b, c);
                let mut a = assumptions.clone();
                a.extend(self.instances_at(foralls, o));
                a.extend(self.dom_instances(&[], &[o]));
                // (Split on the bytes the path loaded, and on those of the words the
                // assumptions hold loaded whole: see `word_points`.)
                let points = self.string_points(&e.accesses, &a, false);
                // Null: every byte of [s, s + Z] is not the character.
                let upto = self.ctx.tm.ule(o, z);
                let g = self.ctx.tm.implies(upto, not_c);
                let mut an = a.clone();
                an.push(null);
                let none = self.ctx.tm.as_const(null) == Some(0) || self.prove_every(&an, o, g, &points);
                // Not null: `ret = s + i` with `i <= Z`, the byte at `i` the character, and
                // every byte before it not.
                let i = self.ctx.tm.sub(ret, s);
                let within = self.ctx.tm.ule(i, z);
                let bi = self.ctx.tm.load(E0, ret, 1);
                let hit = self.ctx.tm.eq(bi, c);
                let at_i = self.ctx.tm.and(within, hit);
                let before = self.ctx.tm.ult(o, i);
                let g = self.ctx.tm.implies(before, not_c);
                let mut af = a;
                af.push(self.ctx.tm.not(null));
                let mut assumed = assumptions.clone();
                assumed.push(self.ctx.tm.not(null));
                let first = self.ctx.tm.as_const(null) == Some(1)
                    || (self.prove(&assumed, at_i) && self.prove_every(&af, o, g, &points));
                if !none || !first {
                    return Err("the value returned is not where the character is first found in the string".into());
                }
            }
            Contract::Strrchr => {
                // A null pointer where no byte of the string, its terminator included, is the
                // character; else a pointer to the last byte that is (at most the
                // terminator's offset).  Asked of an unknown offset `o` of the string, as for
                // `strchr`: none of the bytes up to the terminator, or after the one returned
                // up to the terminator, is the character.
                let (s, ret) = (r[0], e.regs[0]);
                let z = self.zero.expect("the domain of strrchr");
                let c = self.ctx.tm.trunc(r[1], 8);
                let zero = self.k32(0);
                let null = self.ctx.tm.eq(ret, zero);
                let o = self.sym("o", 32);
                let at = self.ctx.tm.add(s, o);
                let b = self.ctx.tm.load(E0, at, 1);
                let not_c = self.ctx.tm.ne(b, c);
                let i = self.ctx.tm.sub(ret, s);
                let mut a = assumptions.clone();
                a.extend(self.instances_at(foralls, o));
                a.extend(self.instances_at(foralls, i));
                a.extend(self.dom_instances(&[], &[o, i]));
                let points = self.string_points(&e.accesses, &a, false);
                let upto = self.ctx.tm.ule(o, z);
                // Null: every byte of [s, s + Z] is not the character.
                let g = self.ctx.tm.implies(upto, not_c);
                let mut an = a.clone();
                an.push(null);
                let none = self.ctx.tm.as_const(null) == Some(0) || self.prove_every(&an, o, g, &points);
                // Not null: `ret = s + i` with `i <= Z`, the byte at `i` the character, and
                // every byte after it up to the terminator not.
                let within = self.ctx.tm.ule(i, z);
                let bi = self.ctx.tm.load(E0, ret, 1);
                let hit = self.ctx.tm.eq(bi, c);
                let at_i = self.ctx.tm.and(within, hit);
                let after = self.ctx.tm.ult(i, o);
                let after = self.ctx.tm.and(after, upto);
                let g = self.ctx.tm.implies(after, not_c);
                let mut af = a.clone();
                af.push(self.ctx.tm.not(null));
                let mut assumed = assumptions.clone();
                assumed.extend(self.instances_at(foralls, i));
                assumed.extend(self.dom_instances(&[], &[i]));
                assumed.push(self.ctx.tm.not(null));
                let last = self.ctx.tm.as_const(null) == Some(1)
                    || (self.prove(&assumed, at_i) && self.prove_every(&af, o, g, &points));
                if !none || !last {
                    return Err("the value returned is not where the character is last found in the string".into());
                }
            }
            Contract::Memchr => {
                // `s + W` where `W < n`, else a null pointer: the first byte that is the
                // character, or none.  (`W` is that byte's offset, see `domain`; asked with
                // what the domain and the loops say of every byte at the offset returned.)
                let (s, ret) = (r[0], e.regs[0]);
                let w = self.zero.expect("the domain of memchr");
                let below = self.ctx.tm.ult(w, r[2]);
                let at = self.ctx.tm.add(s, w);
                let zero = self.k32(0);
                let want = self.ctx.tm.ite(below, at, zero);
                let g = self.ctx.tm.eq(ret, want);
                let i = self.ctx.tm.sub(ret, s);
                let mut a = assumptions.clone();
                a.extend(self.instances_at(foralls, i));
                a.extend(self.dom_instances(&e.accesses, &[i]));
                let points = self.load_points(&e.accesses);
                if !self.prove_found(&a, g, &points) {
                    return Err("the value returned is not where the character is first found in the block".into());
                }
            }
            Contract::NsCall => {
                // Exactly one call, and its results returned.  (Memory is what the call left:
                // the routine accesses none of it, see `accesses`.)
                let Some((a, b)) = e.ns_result else {
                    return Err("a return without the call into the non-secure state".into());
                };
                for (got, want, what) in [(e.regs[0], a, "r0"), (e.regs[1], b, "r1")] {
                    let g = self.ctx.tm.eq(got, want);
                    if !self.prove(&assumptions, g) {
                        return Err(format!("{what} at the return is not the call's"));
                    }
                }
                return Ok(());
            }
            Contract::Divide { signed, rem } => {
                let (q, m) = self.quotient(r[0], r[1], signed);
                let mut want = vec![(e.regs[0], q, "the quotient")];
                if rem {
                    want.push((e.regs[1], m, "the remainder"));
                }
                for (got, want, what) in want {
                    let g = self.ctx.tm.eq(got, want);
                    if !self.prove(&assumptions, g) {
                        return Err(format!("the value returned is not {what}"));
                    }
                }
            }
            _ => {}
        }
        // Memory, at an unknown address.
        let extra = self.instances_at_zero(foralls);
        if !self.same_memory(&e.pc, &extra, &e.mem, None) {
            return Err("memory after the return is not what the contract says".into());
        }
        Ok(())
    }

    /// Prove the run from a base: an instance of a loop, or the plain continuation.
    fn instance(&mut self, b: Base, bases: &mut Vec<Base>) -> Result<(), String> {
        let tag = format!("q.i{}", self.instances);
        let start = Start {
            head: Some(b.head),
            regs: b.regs,
            fregs: b.fregs,
            mem: b.mem.clone(),
            tag: tag.clone(),
        };
        let probe = self.explore(&start, &b.pc, Some(b.head))?;
        let second = probe.into_iter().find(|e| e.event == Event::Cut(b.head));
        if !b.arrivals.is_empty() && second.is_none() {
            // Not a loop: each arrival goes on as it was.
            bases.extend(b.arrivals.into_iter().map(|(a, _)| Base { alone: true, ..a }));
            return Ok(());
        }
        let Some(second) = second else {
            // Not a loop on any path: the run goes on from the base as it was.
            let ends = self.explore(&start, &b.pc, None)?;
            for e in ends {
                if e.event == Event::Cut(b.head) {
                    return Err(format!("a loop at {:#x} the probe did not find", b.head));
                }
                self.ends(e, &b.foralls, bases)?;
            }
            return Ok(());
        };
        // An iteration that decides nothing about the inputs on its way back to the head (no
        // branch of it forks, and the registers it moves by constants are constants: a loop
        // counted by constants, as compiler_builtins' `memset` widening its fill byte to a
        // word, 8 bits then 16, in a loop): run as it is,
        // and the arrival after it a base of its own, up to `MAX_CONCRETE` times in a row.
        // An invariant would keep only what changes by constants, and lose the rest (the
        // widened byte).  Only a choice of how the run from the base is proved: every path
        // from it is explored and its end proved, as from any base.
        //
        // Likewise an iteration that comes back only where a pointer it moves is not yet
        // aligned (a string routine's byte loop up to a word boundary, see `aligning`): it
        // comes back at most a few times, and the arrivals after it, with the pointer the
        // base's plus a constant, are what the word loop after it starts from.  (An invariant
        // would put the pointer an unknown count of bytes on, and the questions of the word
        // loop that offset is part of are hard for the solver.)
        let deltas = self.deltas(&b, &second);
        let moving: Vec<usize> = (0..15)
            .filter(|&i| i != 13 && deltas[i].is_some_and(|d| d != 0))
            .collect();
        let counted = second.pc.len() == b.pc.len()
            && !moving.is_empty()
            && moving.iter().all(|&i| self.ctx.tm.as_const(b.regs[i]).is_some());
        if b.arrivals.is_empty()
            && b.concrete < MAX_CONCRETE
            && self.budget().is_ok()
            && (counted
                || self.aligning(&b.pc, &b.regs, &second, &deltas, &moving)
                || self.within_word(&b, &deltas, &moving))
        {
            let before = bases.len();
            let ends = self.explore(&start, &b.pc, None)?;
            for e in ends {
                self.ends(e, &b.foralls, bases)?;
            }
            for n in bases[before..].iter_mut() {
                if n.head == b.head {
                    n.concrete = b.concrete + 1;
                    n.peeled |= b.peeled;
                }
            }
            return Ok(());
        }
        let mut last = String::from("no invariant found");
        for ov in self.overlays(&b, &second) {
            // Try a small set of facts for an unrolled copy with several
            // alignments, stack spills or a word-aligned move in either direction.
            // Keep the general invariant available:
            // e.g. newlib uses an end pointer to stop after full blocks.
            let variants: &[Invariant] = match self.contract {
                Contract::Strncpy if ov.is_some() => &[Invariant::General, Invariant::Padding],
                Contract::Copy { overlap, align, .. }
                    if ov.is_some_and(|(reg, _, up)| {
                        let candidate = if overlap {
                            align >= 4
                        } else {
                            up && (!b.arrivals.is_empty() || second.mem.private_stores != b.mem.private_stores)
                        };
                        candidate && deltas[reg].is_some_and(|n| (n as i32).unsigned_abs() >= 8)
                    }) && second.mem.world[b.mem.world.len()..].iter().all(|w| w.size == 4) =>
                {
                    &[Invariant::UnrolledCopy, Invariant::General]
                }
                _ => &[Invariant::General],
            };
            for &variant in variants {
                let before = bases.len();
                let leak = self.leak.clone();
                match self.induct(&b, &second, ov, variant, bases) {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        // (The paths of an attempt given up are not the proof's.)
                        bases.truncate(before);
                        self.leak = leak;
                        last = e
                    }
                }
            }
        }
        if !b.arrivals.is_empty() && self.budget().is_ok() {
            if std::env::var_os("CVERIF_DEBUG_QUALIFY").is_some() {
                eprintln!(
                    "qualify: merged base at {:#x} ({} arrivals) not proved: {last}",
                    b.head,
                    b.arrivals.len()
                );
            }
            // No invariant for the arrivals together: each on its own.
            bases.extend(b.arrivals.into_iter().map(|(a, _)| Base { alone: true, ..a }));
            return Ok(());
        }
        if !b.peeled && self.budget().is_ok() {
            // No invariant from this arrival (the first iteration is not as the others: a
            // first word read with the bytes before the string masked, a value the loop
            // loads ahead not yet loaded): the first iteration run as it is, every path to
            // its end, and the arrivals after it proved as bases of their own.  (Every path
            // from the base is explored as from any base.)
            let before = bases.len();
            let ends = self.explore(&start, &b.pc, None)?;
            for e in ends {
                self.ends(e, &b.foralls, bases)?;
            }
            for n in bases[before..].iter_mut() {
                n.peeled |= n.head == b.head;
            }
            return Ok(());
        }
        Err(format!("loop at {:#x}: {last}", b.head))
    }

    /// Does the path `second` come back to the head only where a register it moves by a
    /// constant `d` (`deltas`, `moving`) is not aligned to `A = 4` bytes, `d < A`, at the
    /// base (`base`) or after the iteration, which the base's path condition `pc` does not
    /// already say?  The loop then iterates fewer than `A` times (see `instance`).  (Only a
    /// choice of how a base is proved: asked with a short search.)
    fn aligning(
        &mut self,
        pc: &[T],
        base: &[T; 16],
        second: &End,
        deltas: &[Option<u64>; 16],
        moving: &[usize],
    ) -> bool {
        // (For the searches of a string alone: the others are proved as they were.)
        if !matches!(self.contract, Contract::Strchr | Contract::Memchr) {
            return false;
        }
        for &i in moving {
            let Some(d) = deltas[i] else { continue };
            // (Not 8: a loop of up to seven bytes, run as it is, leaves as many arrivals at the
            // loop after it, whose questions together cost more than an invariant's.)
            for a in [4u64] {
                if d >= a {
                    continue;
                }
                // (The pointer the iteration starts from, tested at the loop's top, or the
                // one it leaves, tested at its bottom.)
                for reg in [base[i], second.regs[i]] {
                    let m = self.k32(a - 1);
                    let low = self.ctx.tm.and(reg, m);
                    let z = self.k32(0);
                    let is0 = self.ctx.tm.eq(low, z);
                    let g = self.ctx.tm.not(is0);
                    let full = self.ctx.prover.budget;
                    self.ctx.prover.budget = full.min(FACT_CONFLICTS);
                    let r = self.prove(&second.pc, g) && !self.prove(pc, g);
                    self.ctx.prover.budget = full;
                    if r {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// For a search of a string: does the iteration from `b` move a register by one byte
    /// (`deltas`, `moving`) that is, or was `b.concrete` iterations ago, aligned to 4 by the
    /// base's path condition, and is still in that word?  A byte loop that finishes, a byte
    /// at a time, the word a word loop found the character or the terminator in: it ends
    /// within the word (see `instance`).  (Only a choice of how a base is proved.)
    fn within_word(&mut self, b: &Base, deltas: &[Option<u64>; 16], moving: &[usize]) -> bool {
        if !matches!(self.contract, Contract::Strchr | Contract::Memchr) || b.concrete >= 3 {
            return false;
        }
        for &i in moving {
            if deltas[i] != Some(1) {
                continue;
            }
            let at = self
                .ctx
                .tm
                .add_const(b.regs[i], (b.concrete as u64).wrapping_neg() & 0xffff_ffff);
            let g = self.aligned(at, 4);
            let full = self.ctx.prover.budget;
            self.ctx.prover.budget = full.min(FACT_CONFLICTS);
            let r = self.prove(&b.pc, g);
            self.ctx.prover.budget = full;
            if r {
                return true;
            }
        }
        false
    }

    /// The constant each register changes by from `b` to `second` (one iteration).
    fn deltas(&mut self, b: &Base, second: &End) -> [Option<u64>; 16] {
        std::array::from_fn(|i| {
            if i == 15 {
                return None;
            }
            self.ctx.tm.const_diff(second.regs[i], b.regs[i])
        })
    }

    /// The candidate ranges of memory the loop gives its final contents (see `Overlay`), as
    /// functions of the iteration count to be built in `induct`: (register, offset, upwards).
    /// `[None]` where the iteration stores nothing to world memory.
    fn overlays(&mut self, b: &Base, second: &End) -> Vec<Option<(usize, T, bool)>> {
        if matches!(
            self.contract,
            Contract::Strlen | Contract::Strchr | Contract::Memchr | Contract::NsCall | Contract::Divide { .. }
        ) {
            return vec![None];
        }
        let before = b.mem.world.len();
        if second.mem.world.len() < before {
            return Vec::new();
        }
        let writes: Vec<Write> = second.mem.world[before..].to_vec();
        if writes.is_empty() {
            return vec![None];
        }
        if writes.iter().any(|w| w.havoc.is_some() || w.guard.is_some()) {
            return Vec::new();
        }
        let bytes: u64 = writes.iter().map(|w| w.size as u64).sum();
        let deltas = self.deltas(b, second);
        let mut out = Vec::new();
        for (r, dl) in deltas.iter().enumerate().take(15).filter(|(r, _)| *r != 13) {
            let Some(dl) = *dl else { continue };
            let signed = dl as u32 as i32 as i64;
            if signed == 0 || signed.unsigned_abs() != bytes {
                continue;
            }
            let up = signed > 0;
            // The moving end relative to the register after the iteration: where the stores
            // end (upwards) or start (downwards).
            let ends: Vec<T> = (writes.iter())
                .map(|w| {
                    let edge = if up {
                        self.ctx.tm.add_const(w.addr, w.size as u64)
                    } else {
                        w.addr
                    };
                    self.ctx.tm.sub(edge, second.regs[r])
                })
                .collect();
            let consts: Option<Vec<i64>> = (ends.iter())
                .map(|&t| self.ctx.tm.as_const(t).map(|c| c as u32 as i32 as i64))
                .collect();
            let off = match consts {
                Some(cs) => {
                    let c = if up { cs.iter().max() } else { cs.iter().min() };
                    let c = *c.expect("a store");
                    self.ctx.tm.konst(32, c as u64)
                }
                None if ends.len() == 1 => ends[0],
                None => {
                    // A single alignment displacement can be shared by
                    // each store of an unrolled loop. Only their relative
                    // positions need to be constant to find the endpoint.
                    let origin = ends[0];
                    let offsets: Option<Vec<_>> = ends
                        .iter()
                        .map(|&t| self.ctx.tm.const_diff(t, origin).map(|n| n as u32 as i32))
                        .collect();
                    let Some(offsets) = offsets else { continue };
                    let n = if up { offsets.iter().max() } else { offsets.iter().min() };
                    let off = self.ctx.tm.add_const(origin, *n.expect("a store") as u64);
                    // A backward copy can keep the end pointer in a
                    // register and subtract the bytes up to word alignment.
                    let word_move = matches!(self.contract, Contract::Copy { overlap: true, align, .. } if align >= 4);
                    let mut distance = self.ctx.tm.ubound(off, 0);
                    if !up && word_move {
                        let back = self.ctx.tm.neg(off);
                        distance = distance.min(self.ctx.tm.ubound(back, 0));
                    }
                    if distance >= bytes {
                        continue;
                    }
                    off
                }
            };
            // (For `strncpy`, the range from `d` up only: see `overlay_mem`.)
            if up || self.contract != Contract::Strncpy {
                out.push(Some((r, off, up)));
            }
        }
        out
    }

    /// The world memory of the invariant at iteration count `k`.
    fn overlay_mem(&mut self, base: &Mem, ov: Option<Overlay>) -> Mem {
        let Some(ov) = ov else {
            return base.clone();
        };
        let r = self.regs0;
        let mut mem = Mem {
            epoch: E0,
            private: base.private.clone(),
            private_stores: base.private_stores.clone(),
            stores: base.stores,
            ..Mem::default()
        };
        let size = self.ctx.tm.sub(ov.hi, ov.lo);
        match self.contract {
            Contract::Copy { d, s, .. } => {
                let off = self.ctx.tm.sub(ov.lo, r[d]);
                let canon = self.ctx.tm.add(r[s], off);
                mem.world.push(Write {
                    addr: ov.lo,
                    size: 0,
                    val: size,
                    guard: None,
                    havoc: Some(Havoc { size, mem: E0, canon }),
                    float: false,
                });
            }
            Contract::Fill { c, .. } => {
                let byte = match c {
                    Some(c) => r[c],
                    None => self.k32(0),
                };
                mem.fill = Some((E0, ov.lo, size, byte));
            }
            Contract::Strncpy => {
                // `[d, hi)` (`lo` is `d`, see `overlays`) as the contract leaves it: the
                // source's bytes on `[d, hi)` where it is within what is copied (`hi - d <=
                // Z`), and on `[d, d + Z)` with zeros on `[d + Z, hi)` where it reaches into
                // the padding (`pad`).  (Which one holds is part of the invariant, and proved
                // with it: the base and every step compare memory with the range so.)
                let (z, _) = self.upto.expect("the domain of strncpy");
                let span = self.ctx.tm.sub(ov.hi, ov.lo);
                let copied = if ov.pad { z } else { span };
                mem.world.push(Write {
                    addr: ov.lo,
                    size: 0,
                    val: copied,
                    guard: None,
                    havoc: Some(Havoc {
                        size: copied,
                        mem: E0,
                        canon: r[1],
                    }),
                    float: false,
                });
                if ov.pad {
                    let zeros_at = self.ctx.tm.add(ov.lo, copied);
                    let zeros = self.ctx.tm.sub(span, copied);
                    let zero = self.k32(0);
                    mem.fill = Some((E0, zeros_at, zeros, zero));
                }
            }
            Contract::Strlen
            | Contract::Strchr
            | Contract::Memchr
            | Contract::Strrchr
            | Contract::NsCall
            | Contract::Divide { .. }
            | Contract::Divide64 { .. } => {
                return base.clone();
            }
        }
        mem
    }

    /// `t` with the iteration count `k` replaced by `by`.
    /// `t` with the substitution `sub`.
    fn subst(&mut self, t: T, sub: &HashMap<T, T>) -> T {
        let mut memo = HashMap::new();
        self.ctx.tm.subst_deep(t, sub, &mut memo)
    }

    fn at_k(&mut self, t: T, k: T, by: T) -> T {
        let mut map = HashMap::new();
        map.insert(k, by);
        let mut memo = HashMap::new();
        self.ctx.tm.subst_deep(t, &map, &mut memo)
    }

    /// A copy loop may keep its moving source pointer and a temporary
    /// word on the stack. Only consider disjoint, aligned words at fixed
    /// offsets in the private frame. The base case and each path back to
    /// the head must establish any proposed affine values.
    fn spills(&mut self, b: &Base, second: &End, k: T, memk: &mut Mem) -> Result<Vec<Spill>, String> {
        let mut slots = Vec::<Spill>::new();
        let sp0 = self.regs0[13];
        let bad = || "not a fixed word of the private frame".to_string();
        let low = self.ctx.tm.const_diff(b.regs[13], sp0).ok_or_else(bad)? as u32 as i32;
        let log = b.mem.private.get(&sp0).map(Vec::as_slice).unwrap_or_default();
        for &(addr, size, write) in &second.accesses {
            if !write || self.ctx.region(addr).is_none() {
                continue;
            }
            let offset = self.ctx.tm.const_diff(addr, sp0).ok_or_else(bad)? as u32 as i32;
            if size != 4 || !(low..=-4).contains(&offset) || offset % 4 != 0 {
                return Err(bad());
            }
            let addr = self.ctx.tm.add_const(sp0, offset as u64);
            if slots.iter().any(|s| s.addr == addr) {
                continue;
            }
            // A slot first written inside the loop has no initial value
            // to extrapolate. Give it a fresh, independent value at the
            // head, so even a read before its first store must work for
            // every possible stack word.
            let initialized = log
                .iter()
                .any(|w| w.addr == addr && w.size == 4 && w.havoc.is_none() && w.guard.is_none());
            let (value, kind) = if initialized {
                let init = self.read_at(&b.pc, &b.mem, addr, 4);
                let next = self.read_at(&second.pc, &second.mem, addr, 4);
                if let Some(n) = self.ctx.tm.const_diff(next, init) {
                    let step = self.ctx.tm.scale(k, n);
                    (self.ctx.tm.add(init, step), SpillKind::Affine)
                } else {
                    (self.sym("spill", 32), SpillKind::Candidate(next))
                }
            } else {
                (self.sym("spill", 32), SpillKind::Scratch)
            };
            self.ctx.mem_write(memk, addr, 4, value);
            slots.push(Spill { addr, value, kind });
        }
        Ok(slots)
    }

    /// After checking the fixed words at k + 1, put back the words at k.
    /// The whole frame must now match the one at k, including every
    /// other write in order. The free words are checked separately
    /// against any retained load-ahead facts.
    fn check_spills(&mut self, slots: &[Spill], memk: &Mem, e: &End, k: T, k1: T) -> Result<(), String> {
        if slots.is_empty() {
            if e.mem.private_stores != memk.private_stores || e.mem.private.len() != memk.private.len() {
                return Err("the loop stores to its stack frame".into());
            }
            return Ok(());
        }
        let mut frame = e.mem.clone();
        for slot in slots {
            if matches!(slot.kind, SpillKind::Affine) {
                let want = self.at_k(slot.value, k, k1);
                let got = self.read_at(&e.pc, &e.mem, slot.addr, 4);
                let g = self.ctx.tm.eq(want, got);
                if !self.prove(&e.pc, g) {
                    return Err("a stack word after the iteration is not the invariant's".into());
                }
            }
            self.ctx.mem_write(&mut frame, slot.addr, 4, slot.value);
        }
        if !Self::same_frame(&frame, memk) {
            return Err("the loop changes other bytes of its stack frame".into());
        }
        Ok(())
    }

    /// Prove the loop from base `b` by induction, the memory the loop writes given by `ov`
    /// (see `overlays`), and then the runs that leave it.
    fn induct(
        &mut self,
        b: &Base,
        second: &End,
        ov: Option<(usize, T, bool)>,
        variant: Invariant,
        bases: &mut Vec<Base>,
    ) -> Result<(), String> {
        let pad = matches!(variant, Invariant::Padding);
        let unrolled_copy = matches!(variant, Invariant::UnrolledCopy);
        let r0 = self.regs0;
        let deltas = self.deltas(b, second);
        if deltas[13] != Some(0) {
            return Err("the stack pointer moves in the loop".into());
        }
        let k = self.sym("k", 32);
        self.counts.insert(k);
        // (Constant time: two executions in step are at the same iteration.)
        if self.timing {
            self.public.insert(k);
        }
        let one = self.k32(1);
        let k1 = self.ctx.tm.add(k, one);
        let zero = self.k32(0);
        // The registers at iteration k.
        let mut regs = b.regs;
        let mut fixed = [false; 16];
        for i in 0..15 {
            match deltas[i] {
                Some(0) => fixed[i] = true,
                Some(dl) => {
                    let step = self.ctx.tm.scale(k, dl);
                    regs[i] = self.ctx.tm.add(b.regs[i], step);
                    fixed[i] = true;
                }
                None => regs[i] = self.sym(&format!("r{i}"), 32),
            }
        }
        // The overlaid range at iteration k.
        let overlay = ov.map(|(reg, off, up)| {
            let moving = self.ctx.tm.add(regs[reg], off);
            match self.contract {
                Contract::Copy { d, n, .. } | Contract::Fill { d, n, .. } => {
                    if up {
                        Overlay {
                            lo: r0[d],
                            hi: moving,
                            pad,
                        }
                    } else {
                        let end = self.ctx.tm.add(r0[d], r0[n]);
                        Overlay {
                            lo: moving,
                            hi: end,
                            pad,
                        }
                    }
                }
                Contract::Strncpy => Overlay {
                    lo: r0[0],
                    hi: moving,
                    pad,
                },
                Contract::Strlen
                | Contract::Strchr
                | Contract::Memchr
                | Contract::Strrchr
                | Contract::NsCall
                | Contract::Divide { .. }
                | Contract::Divide64 { .. } => {
                    unreachable!("no stores to world memory")
                }
            }
        });
        // Candidate facts.
        let mut facts: Vec<Fact> = Vec::new();
        let mut no_wrap: Vec<u64> = Vec::new();
        for i in (0..15).filter(|&i| i != 13) {
            let Some(dl) = deltas[i] else { continue };
            let sd = dl as u32 as i32 as i64;
            if sd == 0 {
                continue;
            }
            // A counter does not pass zero, a pointer does not pass an end: the distance
            // covered, `|dl| k`, is at most the distance from `r(0)` to `e` (`e - r(0)` going
            // up, `r(0) - e` going down), for `e` zero, a value the loop keeps or an end of a
            // block of the contract; or less, where the test is at the loop's bottom (the
            // head is entered with another iteration to make).  In 32 bits, with `|dl| k`
            // not wrapping (below): the distances are offsets, which the solver compares with
            // less work than the 64-bit sums they stand for.
            let m = sd.unsigned_abs();
            // A pointer stays aligned as it was: the low bits the step keeps are zero.
            for align in [4u32, 8] {
                if m.is_multiple_of(align as u64) {
                    let f = self.aligned(regs[i], align);
                    facts.push(Fact::Plain(f));
                }
            }
            // For a search of a string, a pointer moved up by less than an aligned block
            // (8 bytes) stays in the aligned block it started in: a byte loop that comes back
            // only while the pointer is not yet aligned (up to the doubleword boundary of
            // newlib's `memchr` for ARMv7E-M).  A guess like the others, kept only where it is
            // proved at the base and after every step.
            if matches!(self.contract, Contract::Strchr | Contract::Memchr) && sd > 0 && m < BLOCK {
                let mask = self.k32(!(BLOCK - 1) & 0xffff_ffff);
                let now = self.ctx.tm.and(regs[i], mask);
                let then = self.ctx.tm.and(b.regs[i], mask);
                facts.push(Fact::Plain(self.ctx.tm.eq(now, then)));
            }
            if m > 1 && !no_wrap.contains(&m) {
                no_wrap.push(m);
                let most = self.k32(0xffff_ffff / m);
                facts.push(Fact::Plain(self.ctx.tm.ule(k, most)));
            }
            // For an unrolled word copy the overlaid range directly
            // measures progress. Use its remaining length below instead
            // of comparing every pointer with all the saved shift counts
            // and partially assembled words.
            if unrolled_copy {
                continue;
            }
            // (Not the registers the routine has not touched, whose values have nothing to do
            // with its arguments: each candidate costs questions.)
            let mut ends: Vec<T> = (0..15)
                .filter(|&j| j != 13 && deltas[j] == Some(0) && !r0[4..15].contains(&b.regs[j]))
                .map(|j| b.regs[j])
                .collect();
            ends.push(zero);
            // (For `strncpy`, where a pointer into each block meets the end of what is
            // copied: `s + Z`, `d + Z`.)
            if let Some((z, _)) = self.upto {
                for blk in [r0[0], r0[1]] {
                    ends.push(self.ctx.tm.add(blk, z));
                }
            }
            ends.sort_unstable();
            ends.dedup();
            // The distance is from the register's value at the base; for a merged base (see
            // `merge`), from its value at each arrival (the parameters at their values for
            // it): the arrival where the loop has least done is the one whose facts hold at
            // every other.
            let mut from: Vec<T> = vec![b.regs[i]];
            for (_, map) in &b.arrivals {
                let mut memo = HashMap::new();
                from.push(self.ctx.tm.subst_deep(b.regs[i], map, &mut memo));
            }
            from.sort_unstable();
            from.dedup();
            for f in from {
                let gone = if sd > 0 {
                    self.ctx.tm.sub(regs[i], f)
                } else {
                    self.ctx.tm.sub(f, regs[i])
                };
                for &e in &ends {
                    if e == f {
                        continue;
                    }
                    let room = if sd > 0 {
                        self.ctx.tm.sub(e, f)
                    } else {
                        self.ctx.tm.sub(f, e)
                    };
                    facts.push(Fact::Plain(self.ctx.tm.ule(gone, room)));
                    facts.push(Fact::Plain(self.ctx.tm.ult(gone, room)));
                    // (Room for another iteration: where the test at the loop's bottom leaves
                    // a margin, a count of bytes left that is not a multiple of the step.)
                    let next = self.ctx.tm.add_const(gone, m);
                    let fits = self.ctx.tm.ule(next, room);
                    let no_wrap = self.ctx.tm.ule(gone, next);
                    facts.push(Fact::Plain(self.ctx.tm.and(no_wrap, fits)));
                }
            }
        }
        if let Some(o) = overlay {
            // The range stays within the block: hi - lo <= n.
            if let Contract::Copy { n, .. } | Contract::Fill { n, .. } = self.contract {
                let size = self.ctx.tm.sub(o.hi, o.lo);
                facts.push(Fact::Plain(self.ctx.tm.ule(size, r0[n])));
                if unrolled_copy {
                    // A peeled iteration can leave a full block already
                    // copied at k = 0. Keep the total from wrapping below
                    // the progress made since this arrival. Like the
                    // bound on k, check this at the base and every step.
                    if let Some((reg, _, _)) = ov
                        && let Some(delta) = deltas[reg]
                    {
                        let progress = self.ctx.tm.scale(k, (delta as i32).unsigned_abs() as u64);
                        facts.push(Fact::Plain(self.ctx.tm.ule(progress, size)));
                    }
                    // The next word is copied normally. A shifted copy
                    // also needs a second word for its look-ahead load.
                    let left = self.ctx.tm.sub(r0[n], size);
                    for bytes in [4, 8] {
                        let need = self.k32(bytes);
                        facts.push(Fact::Plain(self.ctx.tm.ule(need, left)));
                    }
                    let endpoint = if ov.is_some_and(|(_, _, up)| up) { o.hi } else { o.lo };
                    facts.push(Fact::Plain(self.aligned(endpoint, 4)));
                }
            }
            if let Some((z, _)) = self.upto {
                // (And within what is copied, or past it: see `Overlay::pad`.)
                let size = self.ctx.tm.sub(o.hi, o.lo);
                facts.push(Fact::Plain(self.ctx.tm.ule(size, r0[2])));
                let f = if o.pad {
                    self.ctx.tm.ule(z, size)
                } else {
                    self.ctx.tm.ule(size, z)
                };
                facts.push(Fact::Plain(f));
            }
        }
        if matches!(self.contract, Contract::Strlen | Contract::Strchr | Contract::Memchr) {
            // The bytes before a moving end are non-zero (and so the end does not pass the
            // terminator), and for `strchr` not the character either (for `memchr`, only not
            // the character); the end where the iteration's loads end, relative to a
            // register.
            let loads: Vec<(T, u8)> = (second.accesses.iter())
                .filter(|a| !a.2 && self.ctx.region(a.0).is_none())
                .map(|a| (a.0, a.1))
                .collect();
            // (The registers the loads are at constant offsets from, where there are some:
            // a count moving with the pointer says the same things, at the cost of more
            // questions.)
            let moving: Vec<usize> = ((0..15).filter(|&i| i != 13))
                .filter(|&i| matches!(deltas[i], Some(dl) if dl != 0 && (dl as u32 as i32) > 0))
                .collect();
            let pointers: Vec<usize> = (moving.iter().copied())
                .filter(|&i| {
                    !loads.is_empty()
                        && (loads.iter()).all(|&(a, _)| self.ctx.tm.const_diff(a, second.regs[i]).is_some())
                })
                .collect();
            let regs_used = if pointers.is_empty() { moving } else { pointers };
            for i in regs_used {
                let mut offs: Vec<T> = Vec::new();
                for &(a, size) in &loads {
                    let end = self.ctx.tm.add_const(a, size as u64);
                    offs.push(self.ctx.tm.sub(end, second.regs[i]));
                    offs.push(self.ctx.tm.sub(a, second.regs[i]));
                }
                // (Of constant offsets, the greatest end and the greatest start: every byte
                // the iteration loaded, or all but the last load, which the code may test in
                // the next iteration.  The others say less, and each costs questions.)
                let consts: Vec<i64> = (offs.iter())
                    .filter_map(|&t| self.ctx.tm.as_const(t).map(|c| c as u32 as i32 as i64))
                    .collect();
                if consts.len() == offs.len() && !consts.is_empty() {
                    let mut ends = Vec::new();
                    let mut starts = Vec::new();
                    for &(a, size) in &loads {
                        let e = self.ctx.tm.add_const(a, size as u64);
                        let e = self.ctx.tm.sub(e, second.regs[i]);
                        let st = self.ctx.tm.sub(a, second.regs[i]);
                        ends.extend(self.ctx.tm.as_const(e).map(|c| c as u32 as i32 as i64));
                        starts.extend(self.ctx.tm.as_const(st).map(|c| c as u32 as i32 as i64));
                    }
                    offs = [ends.iter().max(), starts.iter().max()]
                        .into_iter()
                        .flatten()
                        .map(|&c| self.ctx.tm.konst(32, c as u64))
                        .collect();
                }
                offs.sort_unstable();
                offs.dedup();
                for off in offs {
                    let hi = self.ctx.tm.add(regs[i], off);
                    let upto = self.ctx.tm.sub(hi, r0[0]);
                    let o = self.sym("o", 32);
                    if self.contract == Contract::Memchr {
                        let body = self.not_ch_before(o, upto);
                        facts.push(Fact::Every(Forall { var: o, body }));
                        continue;
                    }
                    let body = self.nonzero_before(o, upto);
                    // (That the end does not pass the terminator is this one's instance at
                    // the terminator, which every question is given: see `instances_at_zero`.)
                    facts.push(Fact::Every(Forall { var: o, body }));
                    // (For `strchr`, also that none is the character: a word the loop tested
                    // for a zero byte only is not yet tested for the character.)
                    if self.contract == Contract::Strchr {
                        let o = self.sym("o", 32);
                        let body = self.none_before(o, upto);
                        facts.push(Fact::Every(Forall { var: o, body }));
                    }
                }
            }
        }
        if self.contract == Contract::Strrchr {
            // For `strrchr` searching with `strchr` from a pointer `P` and keeping the last
            // match `L` (registers the iteration sets anew: after it, `P` is one past `L`, the
            // match the call returned): `P` stays in the string and moves on by at least one
            // byte an iteration (`k <= P - s <= Z`), `L` is null with no byte before `P` the
            // character, or the byte just before `P`, which is the character.  Guesses like
            // the others, kept only where proved at the base and after every step.
            let s0 = r0[0];
            let z = self.zero.expect("the domain of strrchr");
            let ch = self.ctx.tm.trunc(r0[1], 8);
            for i in (0..15).filter(|&i| i != 13 && deltas[i].is_none()) {
                for j in (0..15).filter(|&j| j != 13 && j != i && deltas[j].is_none()) {
                    if self.ctx.tm.const_diff(second.regs[i], second.regs[j]) != Some(1) {
                        continue;
                    }
                    let (p, l) = (regs[i], regs[j]);
                    let off = self.ctx.tm.sub(p, s0);
                    facts.push(Fact::Plain(self.ctx.tm.ule(off, z)));
                    facts.push(Fact::Plain(self.ctx.tm.ule(k, off)));
                    let zero = self.k32(0);
                    let null = self.ctx.tm.eq(l, zero);
                    let l1 = self.ctx.tm.add_const(l, 1);
                    let next = self.ctx.tm.eq(l1, p);
                    let lo = self.ctx.tm.sub(l, s0);
                    let inside = self.ctx.tm.ult(lo, off);
                    let b = self.ctx.tm.load(E0, l, 1);
                    let hit = self.ctx.tm.eq(b, ch);
                    let x = self.ctx.tm.and(next, inside);
                    let x = self.ctx.tm.and(x, hit);
                    facts.push(Fact::Plain(self.ctx.tm.or(null, x)));
                    let o = self.sym("o", 32);
                    let before = self.ctx.tm.ult(o, off);
                    let cond = self.ctx.tm.and(null, before);
                    let at = self.ctx.tm.add(s0, o);
                    let bo = self.ctx.tm.load(E0, at, 1);
                    let not_c = self.ctx.tm.ne(bo, ch);
                    let body = self.ctx.tm.implies(cond, not_c);
                    facts.push(Fact::Every(Forall { var: o, body }));
                }
            }
        }
        // A register the iteration sets anew from memory (a word loaded ahead, to be tested
        // in the next iteration): it holds what memory holds where a register the loop moves
        // points, as the probe's iteration left it.  (A statement about the free register's
        // value, checked as every fact is, with that value substituted: see `fact_holds`.)
        //
        // Where the iteration uses only some of the register's bits, shifted by an amount it
        // keeps (compiler_builtins' `memcpy` for a misaligned source: each word stored is the
        // last word loaded shifted right by 8, 16 or 24 bits ORed with the next one shifted
        // left by the rest, and the first "last word" is built in a buffer from the source's
        // bytes, its low bytes zero), the same with both sides shifted so: the bits the
        // iteration uses are those memory holds there.  The point is where the probe's load
        // was relative to a moving register: a constant, or a term of values the loop keeps
        // (an offset the routine computed before the loop).  (Guesses: each is checked at the
        // base and after every step as every fact is, so a wrong one is only dropped.)
        let mut memk = self.overlay_mem(&b.mem, overlay);
        let spills = if unrolled_copy && second.mem.private_stores != b.mem.private_stores {
            self.spills(b, second, k, &mut memk)?
        } else {
            Vec::new()
        };
        // (And each amount's complement, `-x mod 32`, the other way: a word put together from
        // two, `(a >> x) | (b << (32 - x))`, shows only one of them where `a` is bytes put
        // together, the shift folded into them.)
        let mut shifts = shifts_in(&self.ctx.tm, second);
        for (x, right) in shifts.clone() {
            let z = self.k32(0);
            let neg = self.ctx.tm.sub(z, x);
            let m = self.k32(31);
            let c = self.ctx.tm.and(neg, m);
            if !shifts.contains(&(c, !right)) {
                shifts.push((c, !right));
            }
        }
        // Thumbv6-M can carry the previous source word in a stack
        // slot instead of a register. Try exactly the same facts for
        // both, substituting the real values at each arrival and step.
        let free_regs = (0..15)
            .filter(|&i| i != 13 && deltas[i].is_none())
            .map(|i| (regs[i], second.regs[i]));
        let free_slots = spills.iter().filter_map(|slot| match slot.kind {
            SpillKind::Candidate(next) => Some((slot.value, next)),
            _ => None,
        });
        for (value, next) in free_regs.chain(free_slots) {
            for &(a, size, write) in &second.accesses {
                if write || self.ctx.region(a).is_some() || size > 4 {
                    continue;
                }
                let v = self.read_at(&second.pc, &second.mem, a, size);
                let v = self.ctx.tm.zext(v, 32);
                if v != next {
                    continue;
                }
                for j in (0..15).filter(|&i| i != 13) {
                    if !matches!(deltas[j], Some(dl) if dl != 0) {
                        continue;
                    }
                    let at = match self.ctx.tm.const_diff(a, second.regs[j]) {
                        Some(c) => self.ctx.tm.add_const(regs[j], c),
                        None if !shifts.is_empty() => {
                            let c = self.ctx.tm.sub(a, second.regs[j]);
                            self.ctx.tm.add(regs[j], c)
                        }
                        None => continue,
                    };
                    // For an unrolled copy try the original source bytes.
                    // Even for overlapping blocks this is only a candidate
                    // equality, checked at each arrival and after each step.
                    let w = if unrolled_copy {
                        self.ctx.tm.load(E0, at, size)
                    } else {
                        self.read_at(&b.pc, &memk, at, size)
                    };
                    let w = self.ctx.tm.zext(w, 32);
                    facts.push(Fact::Plain(self.ctx.tm.eq(value, w)));
                    for &(sh, right) in &shifts {
                        let (x, y) = if right {
                            (self.ctx.tm.lshr(value, sh), self.ctx.tm.lshr(w, sh))
                        } else {
                            (self.ctx.tm.shl(value, sh), self.ctx.tm.shl(w, sh))
                        };
                        facts.push(Fact::Plain(self.ctx.tm.eq(x, y)));
                    }
                }
            }
        }
        let forall_of = |facts: &[Fact]| -> Vec<Forall> {
            (facts.iter())
                .filter_map(|f| match f {
                    Fact::Every(a) => Some(*a),
                    Fact::Plain(_) => None,
                })
                .collect()
        };
        // Base: the arrival is the invariant's state at k = 0 (each arrival, for a merged
        // base, with the parameters at their values for it: see `merge`).
        let mut alive = facts;
        let single = [(b, HashMap::new())];
        let arrivals: Vec<(&Base, &HashMap<T, T>)> = if b.arrivals.is_empty() {
            single.iter().map(|(a, m)| (*a, m)).collect()
        } else {
            b.arrivals.iter().map(|(a, m)| (a, m)).collect()
        };
        for (a, map) in arrivals {
            let mut sub = map.clone();
            sub.insert(k, zero);
            let mut memo = HashMap::new();
            let mut subst = |q: &mut Self, t: T| q.ctx.tm.subst_deep(t, &sub, &mut memo);
            if !map.is_empty() {
                for i in 0..15 {
                    let want = subst(self, b.regs[i]);
                    if want != a.regs[i] {
                        let g = self.ctx.tm.eq(want, a.regs[i]);
                        if !self.prove(&a.pc, g) {
                            return Err(format!("r{i} at an arrival is not the merged base's"));
                        }
                    }
                }
            }
            for slot in spills.iter().filter(|s| matches!(s.kind, SpillKind::Affine)) {
                let want = subst(self, slot.value);
                let got = self.read_at(&a.pc, &a.mem, slot.addr, 4);
                let g = self.ctx.tm.eq(want, got);
                if !self.prove(&a.pc, g) {
                    return Err("a stack word at an arrival is not the invariant's".into());
                }
            }
            let ov0 = overlay.map(|o| Overlay {
                lo: subst(self, o.lo),
                hi: subst(self, o.hi),
                pad: o.pad,
            });
            let mem0 = self.overlay_mem(&b.mem, ov0);
            let extra = self.instances_at_zero(&a.foralls);
            if !self.same_memory(&a.pc, &extra, &a.mem, Some(&mem0)) {
                return Err("memory at the loop's first arrival is not the invariant's".into());
            }
            // (Each fact with the parameters at their values for the arrival, kept where it
            // holds there.)
            let at_arrival: Vec<Fact> = (alive.iter())
                .map(|f| match *f {
                    Fact::Plain(t) => Fact::Plain(subst(self, t)),
                    Fact::Every(fa) => Fact::Every(Forall {
                        var: fa.var,
                        body: subst(self, fa.body),
                    }),
                })
                .collect();
            // Substitute the free registers and stack words at this arrival.
            let mut free = HashMap::new();
            for i in 0..15 {
                if !fixed[i] {
                    free.insert(regs[i], a.regs[i]);
                }
            }
            for slot in &spills {
                if matches!(slot.kind, SpillKind::Candidate(_)) {
                    free.insert(slot.value, self.read_at(&a.pc, &a.mem, slot.addr, 4));
                }
            }
            let holds = self.facts_mask(&a.pc, &a.accesses, &a.foralls, &at_arrival, &free);
            alive = alive.into_iter().zip(holds).filter(|p| p.1).map(|p| p.0).collect();
        }
        if std::env::var_os("CVERIF_DEBUG_QUALIFY").is_some() {
            eprintln!(
                "qualify: base at {:#x} ({} arrivals): {} facts hold",
                b.head,
                b.arrivals.len(),
                alive.len()
            );
            for (i, r) in regs.iter().enumerate() {
                eprintln!(
                    "  r{i} = {}",
                    self.ctx.tm.show(*r).chars().take(200).collect::<String>()
                );
            }
            for f in &alive {
                let t = match f {
                    Fact::Plain(t) => *t,
                    Fact::Every(a) => a.body,
                };
                eprintln!("  fact {}", self.ctx.tm.show(t).chars().take(300).collect::<String>());
            }
        }
        // The state at iteration k.
        let ov1 = overlay.map(|o| Overlay {
            lo: self.at_k(o.lo, k, k1),
            hi: self.at_k(o.hi, k, k1),
            pad: o.pad,
        });
        let mem1 = self.overlay_mem(&b.mem, ov1);
        // (For `strrchr`, a floating-point register its call leaves unknown, s0-s15 where
        // there is a unit, is any value in the invariant: see `chr_call`.)
        let fregs: [T; 32] = std::array::from_fn(|i| {
            if self.contract == Contract::Strrchr && second.fregs[i] != b.fregs[i] {
                self.sym(&format!("s{i}"), 32)
            } else {
                b.fregs[i]
            }
        });
        for _ in 0..MAX_ROUNDS {
            let leak = self.leak.clone();
            let mut regs1 = regs;
            for i in 0..15 {
                if fixed[i] {
                    regs1[i] = self.at_k(regs[i], k, k1);
                }
            }
            let start = Start {
                head: Some(b.head),
                regs,
                fregs,
                mem: memk.clone(),
                tag: format!("q.k{}", self.instances),
            };
            let mut pre = b.pc.clone();
            pre.extend(alive.iter().filter_map(|f| match f {
                Fact::Plain(t) => Some(*t),
                Fact::Every(_) => None,
            }));
            let mut known = b.foralls.clone();
            known.extend(forall_of(&alive));
            let ends = self.explore(&start, &pre, None)?;
            let mut dropped = false;
            for e in ends.iter().filter(|e| e.event == Event::Cut(b.head)) {
                // (With what the path's calls established: see `chr_call`.)
                let mut known = known.clone();
                known.extend(e.foralls.iter().copied());
                // Registers, frame, floating-point registers and memory as the invariant says.
                let mut a = e.pc.clone();
                a.extend(self.instances_at_zero(&known));
                for i in 0..15 {
                    if fixed[i] && e.regs[i] != regs1[i] {
                        let g = self.ctx.tm.eq(e.regs[i], regs1[i]);
                        if !self.prove(&a, g) {
                            // A register the guess got wrong (one the loop sets before it
                            // reads it, a value the first arrival does not show): any value,
                            // and the round again.  (The stack pointer is not let go: the
                            // frame is placed by it.)
                            if i == 13 {
                                return Err("the stack pointer after an iteration is not the invariant's".into());
                            }
                            fixed[i] = false;
                            regs[i] = self.sym(&format!("r{i}"), 32);
                            dropped = true;
                        }
                    }
                }
                if (0..32).any(|i| fregs[i] == b.fregs[i] && e.fregs[i] != b.fregs[i]) {
                    return Err("the loop changes floating-point registers".into());
                }
                self.check_spills(&spills, &memk, e, k, k1)?;
                let extra = self.instances_at_zero(&known);
                if !self.same_memory(&e.pc, &extra, &e.mem, Some(&mem1)) {
                    return Err("memory after an iteration is not the invariant's".into());
                }
                // Substitute the free registers and stack words after the iteration.
                let mut sub = HashMap::new();
                sub.insert(k, k1);
                for i in 0..15 {
                    if !fixed[i] {
                        sub.insert(regs[i], e.regs[i]);
                    }
                }
                for slot in &spills {
                    if matches!(slot.kind, SpillKind::Candidate(_)) {
                        sub.insert(slot.value, self.read_at(&e.pc, &e.mem, slot.addr, 4));
                    }
                }
                let before = alive.len();
                alive = self.facts_holding(&e.pc, &e.accesses, &known, alive, &sub);
                dropped |= alive.len() != before;
            }
            if dropped {
                // (Constant time: the paths of a round made again are not the proof's.)
                self.leak = leak;
                continue;
            }
            if std::env::var_os("CVERIF_DEBUG_QUALIFY").is_some() {
                eprintln!("qualify: instance at {:#x}: {} facts hold", b.head, alive.len());
                for f in &alive {
                    let t = match f {
                        Fact::Plain(t) => *t,
                        Fact::Every(a) => a.body,
                    };
                    eprintln!("  fact {}", self.ctx.tm.show(t).chars().take(300).collect::<String>());
                }
            }
            // The loop ends.  The invariant describes the arrival at the head after `k`
            // iterations, `k` counted in 32 bits from 0 at the base: an execution that
            // iterates for ever arrives with every count, `0xffffffff` included, and goes on
            // from there.  Where no path that comes back to the head can be taken from a state
            // the invariant describes with that count (its facts rule the count out, or rule
            // out going on with it: a pointer at the end it is compared with), no execution
            // iterates more than `0xffffffff` times; each iteration is a path of finitely many
            // instructions, so the loop is left.  Without this the proof is of what the
            // routine does if it returns: a `memset` whose pointer does not move stays in its
            // loop where the contract has it return, and was proved.  (The other cut points a
            // run goes on to are bases of their own, each with its own loop proved to end,
            // and a run passes each base once: the routine returns.)
            let last = self.k32(0xffff_ffff);
            let not_last = self.ctx.tm.ne(k, last);
            for e in ends.iter().filter(|e| e.event == Event::Cut(b.head)) {
                let mut known = known.clone();
                known.extend(e.foralls.iter().copied());
                let mut a = e.pc.clone();
                a.extend(self.instances_at_zero(&known));
                if !self.prove(&a, not_last) {
                    return Err("the loop is not proved to end".into());
                }
            }
            // The invariant is inductive: the runs that leave the loop.
            for e in ends {
                if e.event == Event::Cut(b.head) {
                    let mut known = known.clone();
                    known.extend(e.foralls.iter().copied());
                    self.accesses(&e, &known)?;
                } else {
                    self.ends(e, &known, bases)?;
                }
            }
            return Ok(());
        }
        Err("no inductive invariant within the rounds".into())
    }

    /// Those of `facts` that hold (see `fact_holds`).  A model the solver gives where one
    /// fails is a model of the same assumptions: a plain fact false in it fails as well, and
    /// is dropped without a question.  (Dropping a fact only weakens the invariant.)
    fn facts_holding(
        &mut self,
        pc: &[T],
        accesses: &[(T, u8, bool)],
        known: &[Forall],
        facts: Vec<Fact>,
        sub: &HashMap<T, T>,
    ) -> Vec<Fact> {
        let holds = self.facts_mask(pc, accesses, known, &facts, sub);
        facts.into_iter().zip(holds).filter(|p| p.1).map(|p| p.0).collect()
    }

    /// Which of `facts` hold (see `facts_holding`).
    fn facts_mask(
        &mut self,
        pc: &[T],
        accesses: &[(T, u8, bool)],
        known: &[Forall],
        facts: &[Fact],
        sub: &HashMap<T, T>,
    ) -> Vec<bool> {
        let mut out = Vec::new();
        let mut models: Vec<Box<crate::term::Env>> = Vec::new();
        'facts: for &f in facts {
            if let Fact::Plain(t) = f {
                let g = self.subst(t, sub);
                for m in &models {
                    let mut memo = HashMap::new();
                    if self.ctx.tm.eval(g, m, &mut memo) & 1 == 0 {
                        out.push(false);
                        continue 'facts;
                    }
                }
            }
            match self.fact_holds(pc, accesses, known, f, sub) {
                Ok(()) => out.push(true),
                Err(Some(m)) if matches!(f, Fact::Plain(_)) => {
                    models.push(m);
                    out.push(false)
                }
                Err(_) => out.push(false),
            }
        }
        out
    }

    /// Does fact `f` hold with the substitution `sub` (of the iteration count, and of the
    /// registers the invariant leaves free, by their values in the state the fact is asked
    /// of), under `pc` and the instances of `known` at the terminator and at the goal's
    /// variable?
    fn fact_holds(
        &mut self,
        pc: &[T],
        accesses: &[(T, u8, bool)],
        known: &[Forall],
        f: Fact,
        sub: &HashMap<T, T>,
    ) -> Result<(), Option<Box<crate::term::Env>>> {
        let mut a = pc.to_vec();
        a.extend(self.instances_at_zero(known));
        match f {
            Fact::Plain(t) => {
                let g = self.subst(t, sub);
                // (A guess the solver does not settle with a short search is dropped: a
                // fact only helps where it is cheap to keep.)
                let full = self.ctx.prover.budget;
                self.ctx.prover.budget = full.min(FACT_CONFLICTS);
                let r = self.check(&a, g);
                self.ctx.prover.budget = full;
                r
            }
            Fact::Every(fa) => {
                let o = self.sym("o", 32);
                let body = self.subst(fa.body, sub);
                let mut map = HashMap::new();
                map.insert(fa.var, o);
                let mut memo = HashMap::new();
                let g = self.ctx.tm.subst_deep(body, &map, &mut memo);
                a.extend(self.instances_at(known, o));
                let points = self.string_points(accesses, &a, false);
                if self.prove_every(&a, o, g, &points) {
                    Ok(())
                } else {
                    Err(None)
                }
            }
        }
    }
}

/// The amounts by which what the iteration `second` left in registers and stored shifts
/// some value, when they are not constants, with true for a shift right.  (Candidates for
/// facts only, see `Q::induct`: an amount that changes from one iteration to the next only
/// makes a fact that does not hold.  Not the shifts of a register's own value at the base
/// alone: where that value is bytes put together, the shift of it is folded into them.)
fn shifts_in(tm: &crate::term::Terms, second: &End) -> Vec<(T, bool)> {
    use crate::term::Node;
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut stack: Vec<T> = second.regs.to_vec();
    stack.extend(second.mem.world.iter().map(|w| w.val));
    while let Some(x) = stack.pop() {
        if !seen.insert(x) || seen.len() > 4096 {
            continue;
        }
        if let Node::LShr(_, s) | Node::Shl(_, s) = tm.node(x) {
            let right = matches!(tm.node(x), Node::LShr(..));
            if tm.as_const(*s).is_none() && !out.contains(&(*s, right)) {
                out.push((*s, right));
            }
        }
        stack.extend(children(tm, x));
    }
    out
}

/// Is `t` made of constants and `of` alone (no other unknown, no load)?
fn only_of(tm: &crate::term::Terms, t: T, of: T) -> bool {
    use crate::term::Node;
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![t];
    while let Some(x) = stack.pop() {
        if x == of || !seen.insert(x) {
            continue;
        }
        match tm.node(x) {
            Node::Const(_) => {}
            Node::Sym(_) | Node::Load(..) => return false,
            _ => stack.extend(children(tm, x)),
        }
    }
    true
}

/// The operands of a term (for the debugging output of `Q::prove`).
fn children(tm: &crate::term::Terms, t: T) -> Vec<T> {
    use crate::term::Node;
    match tm.node(t) {
        Node::Const(_) | Node::Sym(_) => Vec::new(),
        Node::Load(_, a) | Node::Not(a) | Node::Extract(a, _) | Node::ZExt(a) | Node::SExt(a) | Node::Clz(a) => {
            vec![*a]
        }
        Node::Sum(ts, _) => ts.iter().map(|p| p.0).collect(),
        Node::Mul(a, b)
        | Node::UDiv(a, b)
        | Node::SDiv(a, b)
        | Node::And(a, b)
        | Node::Or(a, b)
        | Node::Xor(a, b)
        | Node::Shl(a, b)
        | Node::LShr(a, b)
        | Node::AShr(a, b)
        | Node::Eq(a, b)
        | Node::Ult(a, b)
        | Node::Slt(a, b)
        | Node::Concat(a, b)
        | Node::Fp(_, a, b) => vec![*a, *b],
        Node::Ite(c, a, b) | Node::Fma(c, a, b) => vec![*c, *a, *b],
    }
}
