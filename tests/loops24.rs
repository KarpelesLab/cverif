//! Two shapes of clang's code for MicroPython that the loop induction got wrong.
//!
//! A variable set to one of two constants before a loop by a test of the inputs
//! (`mp_obj_int_formatted`'s `char sign = '\0'; if (num < 0) sign = '-';`) where the binary
//! keeps the input and tests it again after the loop (clang keeps `num` as it was entered in
//! the frame and tests `num < 0` where the source tests `sign`).  The relation knew the
//! variable was one of the two (`VFact::Either`) but not which, and the step stored the sign
//! where the binary did not.  The condition on the inputs that chose it is now guessed as
//! well (`VFact::EitherIf`), and shared with the other cut points that carry the variable.
//! Proved, and the mutants are not: the test the other way, zero taken as negative, another
//! character stored.
//!
//! A `bool` the source sets from the low bit of a word (`mp_map_lookup`'s `bool
//! compare_only_ptrs = map->all_keys_are_qstrs;`, cleared on some paths) where the binary
//! keeps the word itself when the bit is clear and 0 or 1 otherwise, and tests only the low
//! bit in the loop.  No relation of the whole location held at every arrival; the bool is now
//! guessed to be the location's low bit (`View::Flag`), a guess the base case and the step
//! check like every other.  Proved, and the mutants are not: another bit tested, the flag set
//! the other way, the call made where it is not.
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

/// `SIGN_C` as clang gives `mp_obj_int_formatted` the sign: the number kept, tested again
/// after the loop, and the constant `'-'` stored.
const SIGN_S: &str = r#"    .syntax unified
    .cpu cortex-m0
    .thumb
    .text
    .global f
    .type f, %function
    .thumb_func
f:
    push {r4, lr}
    mov r4, r2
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
    bge .Lret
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
    ("the test the other way", "    bge .Lret\n", "    blt .Lret\n"),
    ("zero taken as negative", "    bge .Lret\n", "    bgt .Lret\n"),
    ("a plus stored", "    movs r2, #45\n", "    movs r2, #43\n"),
];

/// A search that compares by identity alone when a flag says so (original code).
const FLAG_C: &str = r#"struct map { unsigned flags; unsigned used; int *table; };
int eq(int a, int b);
int *f(struct map *m, int k)
{
    _Bool only = m->flags & 1;
    if (only && !(k & 1))
        only = 0;
    for (int *e = m->table, *top = e + m->used; e < top; e++)
        if (*e == k || (!only && eq(*e, k)))
            return e;
    return 0;
}
"#;

/// `FLAG_C` as clang gives `mp_map_lookup` its flag: the word kept as it was where its low
/// bit is clear, 0 or 1 where it is set, and only the low bit tested in the loop.
const FLAG_S: &str = r#"    .syntax unified
    .cpu cortex-m0
    .thumb
    .text
    .global f
    .type f, %function
    .thumb_func
f:
    push {r4, r5, r6, r7, lr}
    mov r6, r1
    ldr r7, [r0]
    lsls r2, r7, #31
    beq .Lscan
    movs r7, #1
    lsls r2, r6, #31
    bne .Lscan
    movs r7, #0
.Lscan:
    ldr r4, [r0, #8]
    ldr r5, [r0, #4]
    lsls r5, r5, #2
    adds r5, r4, r5
    cmp r4, r5
    bcs .Lnone
.Lloop:
    ldr r0, [r4]
    cmp r0, r6
    beq .Lfound
    lsls r1, r7, #31
    bne .Lnext
    mov r1, r6
    bl eq
    cmp r0, #0
    bne .Lfound
.Lnext:
    adds r4, r4, #4
    cmp r4, r5
    bcc .Lloop
.Lnone:
    movs r0, #0
    pop {r4, r5, r6, r7, pc}
.Lfound:
    mov r0, r4
    pop {r4, r5, r6, r7, pc}
    .size f, .-f
"#;

/// Changes to `FLAG_S` that make it differ from the source.
const FLAG_MUTANTS: &[(&str, &str, &str)] = &[
    ("another bit tested", "    lsls r1, r7, #31\n", "    lsls r1, r7, #30\n"),
    ("the flag kept for even keys", "    bne .Lscan\n", "    beq .Lscan\n"),
    (
        "the word's flag read the other way",
        "    beq .Lscan\n",
        "    bne .Lscan\n",
    ),
    (
        "the call made where the flag is set",
        "    bne .Lnext\n",
        "    beq .Lnext\n",
    ),
];

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops24");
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
fn a_sign_tested_again_on_the_input_is_proved() {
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

#[test]
fn a_bool_kept_as_the_low_bit_of_a_word_is_proved() {
    let Some((src, obj)) = build("flag", FLAG_C, FLAG_S, "cortex-m0") else {
        return;
    };
    let s = check(&obj, &src, false);
    assert!(matches!(s, Status::Proved), "{} {}", s.label(), s.detail());
}

#[test]
fn flag_mutants_are_not_proved() {
    for joins in [false, true] {
        let bad = proved_mutants("flag", FLAG_C, FLAG_S, "cortex-m0", FLAG_MUTANTS, joins);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
