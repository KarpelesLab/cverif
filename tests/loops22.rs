//! Two shapes of MicroPython's code that the loop induction got wrong.
//!
//! A jump backwards that goes round no loop (`mp_binary_op` at gcc -Os): the preheader of the
//! power loop `while (rhs_val > 0)`, which the binary tests once before it is entered (its
//! loop tests only at the bottom), lies before the test that jumps to it, and the tail that
//! boxes every arm's result lies before the arms that jump there.  Taken for the binary going
//! round, the jump to the preheader ended the path prefix the loop's cut point was guessed
//! from before the binary's loop was reached, and every attempt failed: "the binary reaches a
//! loop head where the source leaves the function".  A jump from code on no cycle of the
//! function to code on no cycle no longer ends a path prefix (`verify::loops::flow::acyclic`).
//! The reduced function is
//! gcc -Os's code for Cortex-M4 with its power arm rewritten in that shape: proved, and its
//! mutants are not (the power's start, its value for a zero exponent, where it stops, what
//! it squares).
//!
//! A variable set to one of two constants before a loop (`mp_obj_int_formatted`'s `char sign
//! = '\0'; if (num < 0) sign = '-';`) that the binary stores as the constant it then holds
//! (`if (sign && b > str) *--b = sign;` as a store of `'-'`): the invariant guessed from one
//! path into the loop is refuted by the other, and the relation knew nothing of the variable,
//! so the step after the loop stored an unknown where the binary stores `'-'`.  It is now
//! guessed to be one of the two (`VFact::Either`), a guess the base case and the step check
//! like every other.  Proved without cutting at joins, and the mutants are not: another
//! character stored, the sign set for zero, the flag set by every round of the loop.
//!
//! The tests skip themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{Options, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The reduced `mp_binary_op` (original code).
const POWER_C: &str = r#"#include <stdint.h>
#include <stdbool.h>
typedef int32_t mp_int_t;
extern void *new_int(long long v);
extern void raise_value(const char *m) __attribute__((noreturn));
static inline bool mul_overflow(mp_int_t a, mp_int_t b)
{
    mp_int_t r;
    return __builtin_mul_overflow(a, b, &r);
}
extern bool match(void *a, void *b);
extern void *next(void *it);
void *f(unsigned op, mp_int_t lhs_val, mp_int_t rhs_val, void **items)
{
    if (op == 9) {
        for (mp_int_t i = 0; i < rhs_val; i++) {
            if (match(items, items[i]))
                return (void *)30;
        }
        return (void *)14;
    }
    if (op == 10) {
        void *x;
        while ((x = next(items)) != 0) {
            if (match(x, items))
                return (void *)30;
        }
        return (void *)14;
    }
    if (op == 11) {
        for (mp_int_t i = rhs_val; i > 0; i--) {
            if (match(items[i], items))
                return (void *)30;
        }
        return (void *)14;
    }
    switch (op) {
    case 0: lhs_val |= rhs_val; break;
    case 1: lhs_val ^= rhs_val; break;
    case 2: lhs_val &= rhs_val; break;
    case 3: lhs_val += rhs_val; break;
    case 4: lhs_val -= rhs_val; break;
    case 5:
        if (rhs_val < 0) {
            raise_value("negative power");
        } else {
            mp_int_t ans = 1;
            while (rhs_val > 0) {
                if (rhs_val & 1) {
                    if (mul_overflow(ans, lhs_val))
                        goto power_overflow;
                    ans *= lhs_val;
                }
                if (rhs_val == 1)
                    break;
                rhs_val /= 2;
                if (mul_overflow(lhs_val, lhs_val))
                    goto power_overflow;
                lhs_val *= lhs_val;
            }
            lhs_val = ans;
        }
        break;
    default:
        return 0;
    }
    if ((lhs_val ^ (lhs_val << 1)) >= 0)
        return (void *)(uintptr_t)((uint32_t)lhs_val << 1 | 1);
    return new_int(lhs_val);
power_overflow:
    return new_int(-1);
}
"#;

/// gcc -Os's code for `POWER_C` (Cortex-M4), its power arm in the shape gcc gives
/// `mp_binary_op`: `.Lpre` (the preheader) and `.L22` (the shared tail) on no cycle, each
/// reached by a jump backwards from code on no cycle.
const POWER_S: &str = r#"    .cpu cortex-m4
    .text
    .section .rodata.str1.1,"aMS",%progbits,1
.LC0:
    .ascii "negative power\000"
    .text
    .align 1
    .global f
    .syntax unified
    .thumb
    .thumb_func
    .type f, %function
f:
    cmp r0, #9
    push {r4, r5, r6, lr}
    mov r4, r2
    mov r5, r3
    bne .L50
    movs r6, #0
    b .L2
.L6:
    ldr r1, [r5, r6, lsl #2]
    mov r0, r5
    bl match
    cbz r0, .L4
.L9:
    movs r0, #30
.L1:
    pop {r4, r5, r6, pc}
.L4:
    adds r6, r6, #1
.L2:
    cmp r6, r4
    blt .L6
.L11:
    movs r0, #14
    b .L1
.L50:
    cmp r0, #10
    bne .L51
.L7:
    mov r0, r5
    bl next
    cmp r0, #0
    beq .L11
    mov r1, r5
    bl match
    cmp r0, #0
    beq .L7
    b .L9
.L51:
    cmp r0, #11
    bne .L52
.L12:
    cmp r4, #0
    ble .L11
    ldr r0, [r5, r4, lsl #2]
    mov r1, r5
    bl match
    cmp r0, #0
    bne .L9
    subs r4, r4, #1
    b .L12
.L52:
    cmp r0, #5
    bhi .L33
    tbb [pc, r0]
.L16:
    .byte (.L21-.L16)/2
    .byte (.L20-.L16)/2
    .byte (.L19-.L16)/2
    .byte (.L18-.L16)/2
    .byte (.L17-.L16)/2
    .byte (.L15-.L16)/2
    .p2align 1
.L21:
    orr r0, r2, r1
.L22:
    eors r2, r0, r0, lsl #1
    lsl r3, r0, #1
    bmi .L31
    orr r0, r3, #1
    b .L1
.L20:
    eor r0, r2, r1
    b .L22
.L19:
    and r0, r2, r1
    b .L22
.L18:
    adds r0, r2, r1
    b .L22
.L17:
    subs r0, r1, r2
    b .L22
.L15:
    cmp r2, #0
    bge .L34
    ldr r0, .L54
    bl raise_value
.Lpre:
    mov r3, r1
    movs r0, #1
.L30:
    lsls r2, r4, #31
    bpl .L24
    smull r0, r2, r0, r3
    cmp r2, r0, asr #31
    bne .L27
    cmp r4, #1
    beq .L22
.L24:
    smull r3, r2, r3, r3
    cmp r2, r3, asr #31
    asr r4, r4, #1
    beq .L30
    b .L27
.L34:
    bne .Lpre
    movs r0, #1
    b .L22
.L31:
    asrs r1, r0, #31
.L53:
    pop {r4, r5, r6, lr}
    b new_int
.L27:
    mov r0, #-1
    mov r1, #-1
    b .L53
.L33:
    movs r0, #0
    b .L1
.L55:
    .align 2
.L54:
    .word .LC0
    .size f, .-f
"#;

/// Changes to `POWER_S` that make it differ from the source.
const POWER_MUTANTS: &[(&str, &str, &str)] = &[
    (
        "the power starts at 2",
        "    mov r3, r1\n    movs r0, #1\n",
        "    mov r3, r1\n    movs r0, #2\n",
    ),
    (
        "a zero exponent gives 0",
        "    bne .Lpre\n    movs r0, #1\n",
        "    bne .Lpre\n    movs r0, #0\n",
    ),
    (
        "the loop stops at 3",
        "    cmp r4, #1\n    beq .L22\n",
        "    cmp r4, #3\n    beq .L22\n",
    ),
    (
        "the base is not squared",
        "    smull r3, r2, r3, r3\n",
        "    smull r3, r2, r3, r1\n",
    ),
];

/// A prefix copied in front of a number and its sign (original code).
const SIGN_C: &str = r#"char *f(char *b, const char *str, int num, const char *prefix)
{
    char sign = '\0';
    if (num < 0)
        sign = '-';
    while (*prefix && b > str)
        *--b = *prefix++;
    if (sign && b > str)
        *--b = sign;
    return b;
}
"#;

/// `SIGN_C` as gcc -Os gives `mp_obj_int_formatted` the sign: a register holding `'-'` or 0,
/// tested after the loop, and the constant `'-'` stored.
const SIGN_S: &str = r#"    .syntax unified
    .cpu cortex-m0
    .thumb
    .text
    .global f
    .type f, %function
    .thumb_func
f:
    push {r4, lr}
    movs r4, #0
    cmp r2, #0
    bge .Lloop
    movs r4, #45
.Lloop:
    ldrb r2, [r3]
    cmp r2, #0
    beq .Ldone
    cmp r0, r1
    bls .Ldone
    adds r3, r3, #1
    subs r0, r0, #1
    strb r2, [r0]
    b .Lloop
.Ldone:
    cmp r4, #0
    beq .Lret
    cmp r0, r1
    bls .Lret
    subs r0, r0, #1
    movs r2, #45
    strb r2, [r0]
.Lret:
    pop {r4, pc}
    .size f, .-f
"#;

/// Changes to `SIGN_S` that make it differ from the source.
const SIGN_MUTANTS: &[(&str, &str, &str)] = &[
    ("a plus stored", "    movs r2, #45\n", "    movs r2, #43\n"),
    ("the sign set for zero", "    bge .Lloop\n", "    bgt .Lloop\n"),
    (
        "the flag set in the loop",
        "    strb r2, [r0]\n    b .Lloop\n",
        "    strb r2, [r0]\n    movs r4, #45\n    b .Lloop\n",
    ),
];

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops22");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Assemble `asm` for `cpu` with its source `c`; `None` when the toolchain is missing.
fn build(tag: &str, c: &str, asm: &str, cpu: &str) -> Option<(PathBuf, PathBuf)> {
    let tag = format!("{tag}-{}", std::process::id());
    let src = dir().join(format!("{tag}.c"));
    let s = dir().join(format!("{tag}.s"));
    let obj = s.with_extension("o");
    std::fs::write(&src, c).unwrap();
    std::fs::write(&s, asm).unwrap();
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .arg(format!("-mcpu={cpu}"))
            .args(["-mthumb", "-c", "-o"])
            .arg(&obj)
            .arg(&s),
        "arm-none-eabi-gcc",
    )?;
    Some((src, obj))
}

/// The verdict on `f` of `obj` against `src`, cutting at joins or not.
fn check(obj: &Path, src: &Path, joins: bool) -> Status {
    let image = cverif::inputs::load(&minilib::read(obj), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts).expect("parse C");
    let mut opts = Options::default();
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    opts.jobs = 1;
    opts.joins = joins;
    opts.only = vec!["f".to_string()];
    let mut r = verify(&prog, &image, &opts);
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    r.funcs.retain(|f| f.library.is_none());
    let f = r.funcs.iter().find(|f| f.name == "f").expect("f verified");
    f.status.clone()
}

/// The verdicts on the mutants of `asm` that are proved.
fn proved_mutants(
    tag: &str,
    c: &str,
    asm: &str,
    cpu: &str,
    mutants: &[(&str, &str, &str)],
    joins: bool,
) -> Vec<String> {
    let mut bad = Vec::new();
    for (k, &(what, from, to)) in mutants.iter().enumerate() {
        assert!(asm.contains(from), "{what}: not in the code");
        let Some((src, obj)) = build(&format!("{tag}-m{k}"), c, &asm.replacen(from, to, 1), cpu) else {
            return bad;
        };
        let s = check(&obj, &src, joins);
        if matches!(s, Status::Proved) {
            bad.push(format!("{what}: {} {}", s.label(), s.detail()));
        }
    }
    bad
}

#[test]
fn a_power_loop_entered_by_a_jump_back_is_proved() {
    let Some((src, obj)) = build("power", POWER_C, POWER_S, "cortex-m4") else {
        return;
    };
    let s = check(&obj, &src, true);
    assert!(matches!(s, Status::Proved), "{} {}", s.label(), s.detail());
}

#[test]
fn power_loop_mutants_are_not_proved() {
    let bad = proved_mutants("power", POWER_C, POWER_S, "cortex-m4", POWER_MUTANTS, true);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn a_sign_stored_as_the_constant_it_holds_is_proved() {
    let Some((src, obj)) = build("sign", SIGN_C, SIGN_S, "cortex-m0") else {
        return;
    };
    let s = check(&obj, &src, false);
    assert!(matches!(s, Status::Proved), "{} {}", s.label(), s.detail());
}

#[test]
fn sign_mutants_are_not_proved() {
    for joins in [false, true] {
        let bad = proved_mutants("sign", SIGN_C, SIGN_S, "cortex-m0", SIGN_MUTANTS, joins);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
