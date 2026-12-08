//! Shapes of MicroPython's code that the loop induction could not prove.
//!
//! A source pointer walked one byte at a time where the binary walks a base and a counter
//! (`mp_obj_str_split`'s `while (s < top && !unichar_isspace(*s)) s++;` as clang's `ldrb r0,
//! [r1, r4]`, the base the pointer on the way in and the counter starting at 0).  Where the
//! pointer is not the same function of the inputs on every way into the loop (the outer loop
//! of `split`, or here a byte skipped on one path), no candidate of one location says what the
//! counter or the base holds, and the step read the byte from where the relation did not know.
//! The pair is now guessed to add up to the pointer (`VFact::Sum`), from the explored path's
//! two arrivals or at the arrival that moves the counter off its constant, a guess the base
//! case and the step check like every other.  Proved, as is a binary that moves the base back
//! and the counter on (the sum unchanged); mutants are not: the base moved alone after many
//! iterations, the result moved, the end moved, the byte read signed, the counter starting at
//! 1, the step of 2.
//!
//! An `int` counter from 0 that the source compares, signed, with a `uint16_t` bound, where
//! the binary compares unsigned (`close_over_variables_etc`'s `for (int i = 0; i <
//! comp->scope_cur->id_info_len; i++)` at clang -Os).  The step started from negative
//! counters, which the source's test keeps in the loop and the binary's takes out.  A counter
//! the arrivals show going up from a constant that is not negative is now guessed to stay below
//! 2^31 (`VFact::AtMost`), a guess the base case and the step check like every other.
//! Proved; mutants are not: the bound read signed, one iteration skipped after many, the
//! counter reset at 2^15, one iteration too many, the test the wrong way round.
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

/// A run of bytes skipped, after one byte skipped or not (original code).
const WALK_C: &str = r#"int sp(int c);
const unsigned char *f(const unsigned char *s, const unsigned char *top, int skip)
{
    if (skip)
        s++;
    while (s < top && !sp(*s))
        s++;
    return s;
}
"#;

/// `WALK_C` as clang walks the bytes of `mp_obj_str_split`: a base and a counter, and their
/// sum kept for the test of the end.
const WALK_S: &str = r#"    .syntax unified
    .cpu cortex-m0
    .thumb
    .text
    .global f
    .type f, %function
    .thumb_func
f:
    push {r4, r5, r6, r7, lr}
    mov r5, r1
    cmp r2, #0
    beq .Lgo
    adds r0, r0, #1
.Lgo:
    mov r6, r0
    movs r4, #0
    mov r7, r0
    cmp r0, r5
    bcs .Ldone
.Lloop:
    ldrb r0, [r6, r4]
    bl sp
    cmp r0, #0
    bne .Ldone
    adds r4, r4, #1
    adds r7, r6, r4
    cmp r7, r5
    bcc .Lloop
.Ldone:
    mov r0, r7
    pop {r4, r5, r6, r7, pc}
    .size f, .-f
"#;

/// A change to `WALK_S` that keeps it equal to the source: after many iterations the base
/// moves back by one and the counter on by one, their sum unchanged.
const WALK_SAME: (&str, &str) = (
    "    adds r4, r4, #1\n",
    "    adds r4, r4, #1\n    cmp r4, #200\n    bne .Lk\n    subs r6, r6, #1\n    adds r4, r4, #1\n.Lk:\n",
);

/// Changes to `WALK_S` that make it differ from the source.
const WALK_MUTANTS: &[(&str, &str, &str)] = &[
    (
        "the base moved alone after many iterations",
        "    adds r4, r4, #1\n",
        "    adds r4, r4, #1\n    cmp r4, #200\n    bne .Lk\n    adds r6, r6, #1\n.Lk:\n",
    ),
    (
        "the result moved after many iterations",
        "    mov r0, r7\n",
        "    mov r0, r7\n    cmp r4, #200\n    bne .Lk\n    adds r0, r0, #1\n.Lk:\n",
    ),
    (
        "the end moved after many iterations",
        "    adds r7, r6, r4\n",
        "    adds r7, r6, r4\n    cmp r4, #200\n    bne .Lk\n    adds r7, r7, #1\n.Lk:\n",
    ),
    (
        "the byte read signed",
        "    ldrb r0, [r6, r4]\n",
        "    ldrsb r0, [r6, r4]\n",
    ),
    ("the counter starting at 1", "    movs r4, #0\n", "    movs r4, #1\n"),
    ("a step of 2", "    adds r4, r4, #1\n", "    adds r4, r4, #2\n"),
];

/// A call for each index below a 16-bit count (original code).
const COUNT_C: &str = r#"struct sc { int pad; unsigned short len; };
void g(int i);
void f(struct sc *s)
{
    for (int i = 0; i < s->len; i++)
        g(i);
}
"#;

/// `COUNT_C` as clang compares the counter of `close_over_variables_etc`: unsigned.
const COUNT_S: &str = r#"    .syntax unified
    .cpu cortex-m0
    .thumb
    .text
    .global f
    .type f, %function
    .thumb_func
f:
    push {r4, r5, r6, lr}
    mov r5, r0
    movs r6, #4
    ldrh r0, [r5, #4]
    cmp r0, #0
    beq .Ldone
    movs r4, #0
.Lloop:
    mov r0, r4
    bl g
    adds r4, r4, #1
    ldrh r0, [r5, #4]
    cmp r4, r0
    bcc .Lloop
.Ldone:
    pop {r4, r5, r6, pc}
    .size f, .-f
"#;

/// Changes to `COUNT_S` that make it differ from the source.
const COUNT_MUTANTS: &[(&str, &str, &str)] = &[
    (
        "the bound read signed",
        "    ldrh r0, [r5, #4]\n    cmp r4, r0\n",
        "    ldrsh r0, [r5, r6]\n    cmp r4, r0\n",
    ),
    (
        "one iteration skipped after many",
        "    adds r4, r4, #1\n",
        "    adds r4, r4, #1\n    cmp r4, #200\n    bne .Lk\n    adds r4, r4, #1\n.Lk:\n",
    ),
    (
        "the counter reset at 2^15",
        "    adds r4, r4, #1\n",
        "    adds r4, r4, #1\n    lsls r6, r4, #17\n    bne .Lk\n    movs r4, #0\n.Lk:\n",
    ),
    ("one iteration too many", "    bcc .Lloop\n", "    bls .Lloop\n"),
    ("the test the wrong way round", "    cmp r4, r0\n", "    cmp r0, r4\n"),
];

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops25");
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
fn a_pointer_walked_as_base_and_counter_is_proved() {
    let Some((src, obj)) = build("walk", WALK_C, WALK_S, "cortex-m0") else {
        return;
    };
    let s = check(&obj, &src, false);
    assert!(matches!(s, Status::Proved), "{} {}", s.label(), s.detail());
    let (from, to) = WALK_SAME;
    assert!(WALK_S.contains(from));
    let Some((src, obj)) = build("walk-same", WALK_C, &WALK_S.replacen(from, to, 1), "cortex-m0") else {
        return;
    };
    let s = check(&obj, &src, false);
    assert!(matches!(s, Status::Proved), "{} {}", s.label(), s.detail());
}

#[test]
fn walk_mutants_are_not_proved() {
    for joins in [false, true] {
        let bad = proved_mutants("walk", WALK_C, WALK_S, "cortex-m0", WALK_MUTANTS, joins);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}

#[test]
fn a_counter_compared_unsigned_is_proved() {
    let Some((src, obj)) = build("count", COUNT_C, COUNT_S, "cortex-m0") else {
        return;
    };
    let s = check(&obj, &src, false);
    assert!(matches!(s, Status::Proved), "{} {}", s.label(), s.detail());
}

#[test]
fn count_mutants_are_not_proved() {
    for joins in [false, true] {
        let bad = proved_mutants("count", COUNT_C, COUNT_S, "cortex-m0", COUNT_MUTANTS, joins);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
