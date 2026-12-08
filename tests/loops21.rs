//! Loops one after the other that each count to the same bound (#68): `for (j = n - 1; j >= 0;
//! j--)` several times over, compiled as guarded loops tested at the bottom, some written
//! `for (i = 0; i < n; i++)` and compiled `b test; body; test: cmp; bcc body`.  Every loop goes
//! round as often as the others, so no path goes round each two more times than the one
//! before (which the steered search asked for first), and a path steered to one loop alone left
//! the loops before it at their first test, with `n` zero; the explored path went round three
//! loops at most and the later loops were not paired.  Four and nine loops, checked in as
//! assembly (the issue's binary and its nine-loop variant) and built by clang: proved, and no
//! mutant proved (a loop's stored value wrong, a loop's bound off by one, two loops swapped).
//!
//!
//! gcc -O2 enters each loop but the first straight from the exit of the one before, without
//! testing `n - 1 >= 0` again, and the value it stores there is the register holding the last
//! value the loop before read, which the test that left that loop forced to the constant the
//! source stores (`0` or `0xffffffff`): at the loop head that register is a term of a
//! volatile read on the path the relation was guessed from, the constant on every path.  The
//! loop test the bottom-tested loop makes before the store ranks first among its pairings,
//! though it goes with the source's block after the store; with three loops or more the
//! pairings of the loops' bodies were not among the plans tried.  gcc -Os keeps `m + 4 * n` as
//! the end of a loop counting up, whose bound `n <= 0x3fffffff` the loops before must carry.
//! Built by gcc at -O2 and -Os for Cortex-M4 and M0, and the gcc -O2 shape checked in as
//! assembly with a mutant of its own: a loop storing one more than the constant the test
//! forced.
//!
//! The tests skip themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{Options, Status, verify};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// How the binary differs from the source.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mutant {
    None,
    /// The next-to-last loop stores the other value.
    Store,
    /// The last counting-down loop but the final one stops at `j == 1`.
    Bound,
    /// The two loops before the last one swapped.
    Swap,
    /// The loop before the last one stores one more than the value the test that left the
    /// loop before it forced (the gcc -O2 shape only, see `program_o2`).
    Forced,
}

/// The source of `f` with `n` loops, those of `ups` counting up, as changed by `mutant` (the
/// source of a binary built by a compiler; `Forced` is a mutant of the assembly only).
fn source(n: usize, ups: &[usize], mutant: Mutant) -> String {
    let bound = (0..n - 1).filter(|k| !ups.contains(k)).max();
    let mut loops: Vec<String> = Vec::new();
    for k in 0..n {
        let (exp, mut new) = if k % 2 == 0 {
            ("0u", "0xffffffffu")
        } else {
            ("0xffffffffu", "0u")
        };
        if mutant == Mutant::Store && k == n - 2 {
            new = exp;
        }
        let up = ups.contains(&k);
        let v = if up { "i" } else { "j" };
        let mut c = if up {
            String::from("    for (i = 0; i < n; i++) {\n")
        } else if mutant == Mutant::Bound && Some(k) == bound {
            String::from("    for (j = n - 1; j >= 1; j--) {\n")
        } else {
            String::from("    for (j = n - 1; j >= 0; j--) {\n")
        };
        let _ = write!(
            c,
            "        if (m[{v}] != {exp})\n            return 1;\n        m[{v}] = {new};\n    }}\n"
        );
        loops.push(c);
    }
    if mutant == Mutant::Swap {
        loops.swap(n - 3, n - 2);
    }
    let mut c = String::from(
        "#include <stdint.h>\nint f(volatile uint32_t *m, uint32_t n)\n{\n    uint32_t i;\n    int j;\n\n",
    );
    for l in loops {
        c.push_str(&l);
    }
    c.push_str("    return 0;\n}\n");
    c
}

/// The binary (Thumb-2 assembly, Cortex-M4) of `f` with `n` loops counting down, in the shape
/// gcc -O2 gives it: `n - 1 >= 0` tested once, each loop after the first entered straight
/// from the exit of the one before, storing the register that holds the last value the loop
/// before read, which its test forced to the value this one stores.
fn program_o2(n: usize, mutant: Mutant) -> String {
    let mut s = String::from(
        "    .syntax unified\n    .cpu cortex-m4\n    .thumb\n    .text\n    .global f\n    .type f, %function\n    .thumb_func\nf:\n    push {r4, r5, r6, lr}\n    subs r6, r1, #1\n    bmi .Lzero\n    mov.w r5, #-1\n",
    );
    let mut chunks: Vec<String> = Vec::new();
    for k in 0..n {
        // (the register this loop reads into, and the one it stores: the loop before's)
        let (read, kept) = if k % 2 == 0 { ("r4", "r5") } else { ("r5", "r4") };
        let test = if k % 2 == 0 { "cmp" } else { "cmn" };
        let test = format!("{test} {read}, #{}", if k % 2 == 0 { 0 } else { 1 });
        let mut stored = kept;
        if mutant == Mutant::Store && k == n - 2 {
            stored = read;
        }
        let back = if mutant == Mutant::Bound && k == n - 2 {
            "bgt"
        } else {
            "bpl"
        };
        let mut a = String::new();
        if mutant == Mutant::Forced && k == n - 2 {
            let _ = writeln!(a, "    adds {kept}, {kept}, #1");
        }
        let _ = write!(
            a,
            "    mov r2, r6\n.Lb{k}:\n    ldr.w {read}, [r0, r2, lsl #2]\n    {test}\n    bne .Lfail\n    str.w {stored}, [r0, r2, lsl #2]\n    subs r2, r2, #1\n    {back} .Lb{k}\n"
        );
        chunks.push(a);
    }
    if mutant == Mutant::Swap {
        chunks.swap(n - 3, n - 2);
    }
    for a in chunks {
        s.push_str(&a);
    }
    s.push_str(".Lzero:\n    movs r0, #0\n    pop {r4, r5, r6, pc}\n.Lfail:\n    movs r0, #1\n    pop {r4, r5, r6, pc}\n    .size f, .-f\n");
    s
}

/// The source and the binary (Thumb assembly) of `f`, of `n` loops, those of `ups` counting up.
fn program(n: usize, ups: &[usize], mutant: Mutant) -> (String, String) {
    let mut c = String::from(
        "#include <stdint.h>\nint f(volatile uint32_t *m, uint32_t n)\n{\n    uint32_t i;\n    int j;\n\n",
    );
    let mut head = String::from(
        "    .syntax unified\n    .cpu cortex-m0\n    .thumb\n    .text\n    .global f\n    .type f, %function\n    .thumb_func\nf:\n    push {r4, r5, r6, lr}\n    movs r3, #0\n    subs r5, r3, #1\n",
    );
    let bound = (0..n - 1).filter(|k| !ups.contains(k)).max();
    let mut chunks: Vec<String> = Vec::new();
    for k in 0..n {
        let (exp, new) = if k % 2 == 0 {
            ("0u", "0xffffffffu")
        } else {
            ("0xffffffffu", "0u")
        };
        let (rexp, mut rnew) = if k % 2 == 0 { ("r3", "r5") } else { ("r5", "r3") };
        if mutant == Mutant::Store && k == n - 2 {
            rnew = if rnew == "r3" { "r5" } else { "r3" };
        }
        let up = ups.contains(&k);
        let v = if up { "i" } else { "j" };
        if up {
            c.push_str("    for (i = 0; i < n; i++) {\n");
        } else {
            c.push_str("    for (j = n - 1; j >= 0; j--) {\n");
        }
        let _ = write!(
            c,
            "        if (m[{v}] != {exp})\n            return 1;\n        m[{v}] = {new};\n    }}\n"
        );
        let body = format!(
            ".Lb{k}:\n    lsls r4, r2, #2\n    ldr r6, [r0, r4]\n    cmp r6, {rexp}\n    bne .Lfail\n    str {rnew}, [r0, r4]\n"
        );
        let a = if up {
            format!(
                "    movs r2, #0\n    b .Lt{k}\n{body}    adds r2, r2, #1\n.Lt{k}:\n    cmp r2, r1\n    bcc .Lb{k}\n"
            )
        } else {
            let back = if mutant == Mutant::Bound && Some(k) == bound {
                "bgt"
            } else {
                "bpl"
            };
            format!("    subs r2, r1, #1\n    bmi .Le{k}\n{body}    subs r2, r2, #1\n    {back} .Lb{k}\n.Le{k}:\n")
        };
        chunks.push(a);
    }
    if mutant == Mutant::Swap {
        chunks.swap(n - 3, n - 2);
    }
    c.push_str("    return 0;\n}\n");
    for a in chunks {
        head.push_str(&a);
    }
    head.push_str("    movs r0, #0\n    pop {r4, r5, r6, pc}\n.Lfail:\n    movs r0, #1\n    pop {r4, r5, r6, pc}\n    .size f, .-f\n");
    (c, head)
}

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops21");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The verdict on `f` of `obj` against `src`.
fn check(obj: &Path, src: &Path) -> Status {
    let image = cverif::inputs::load(&minilib::read(obj), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts).expect("parse C");
    let mut opts = Options::default();
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    opts.jobs = 1;
    opts.only = vec!["f".to_string()];
    let mut r = verify(&prog, &image, &opts);
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    r.funcs.retain(|f| f.library.is_none());
    let f = r.funcs.iter().find(|f| f.name == "f").expect("f verified");
    f.status.clone()
}

/// Write the program out; `None` when the toolchain is missing.
fn build(n: usize, ups: &[usize], mutant: Mutant) -> Option<(PathBuf, PathBuf)> {
    let (c, s) = program(n, ups, mutant);
    let tag = format!("{n}-{mutant:?}-{}", std::process::id());
    let src = dir().join(format!("f-{tag}.c"));
    let asm = dir().join(format!("f-{tag}.s"));
    let obj = asm.with_extension("o");
    std::fs::write(&src, c).unwrap();
    std::fs::write(&asm, s).unwrap();
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m0", "-mthumb", "-c", "-o"])
            .arg(&obj)
            .arg(&asm),
        "arm-none-eabi-gcc",
    )?;
    Some((src, obj))
}

const SHAPES: &[(usize, &[usize])] = &[(4, &[]), (9, &[1, 4, 7])];

#[test]
fn sequential_counting_loops_are_proved() {
    let mut bad = Vec::new();
    for &(n, ups) in SHAPES {
        let Some((src, obj)) = build(n, ups, Mutant::None) else {
            return;
        };
        let s = check(&obj, &src);
        if !matches!(s, Status::Proved) {
            bad.push(format!("{n} loops: {} {}", s.label(), s.detail()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn sequential_counting_loops_built_by_clang_are_proved() {
    let mut bad = Vec::new();
    for &(n, ups) in SHAPES {
        let (c, _) = program(n, ups, Mutant::None);
        let src = dir().join(format!("clang-{n}-{}.c", std::process::id()));
        let obj = src.with_extension("o");
        std::fs::write(&src, c).unwrap();
        let built = toolchain::compile_or_skip(
            Command::new("clang")
                .args(["--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-mthumb", "-Os"])
                .args(["-ffreestanding", "-c"])
                .arg(&src)
                .arg("-o")
                .arg(&obj),
            "clang-m0plus-Os",
        );
        if built.is_none() {
            return;
        }
        let s = check(&obj, &src);
        if !matches!(s, Status::Proved) {
            bad.push(format!("{n} loops: {} {}", s.label(), s.detail()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn sequential_counting_loop_mutants_are_not_proved() {
    let mut bad = Vec::new();
    for &(n, ups) in SHAPES {
        for mutant in [Mutant::Store, Mutant::Bound, Mutant::Swap] {
            let Some((src, obj)) = build(n, ups, mutant) else {
                return;
            };
            let s = check(&obj, &src);
            if !matches!(s, Status::Mismatch(..)) {
                bad.push(format!("{n} loops, {mutant:?}: {} {}", s.label(), s.detail()));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The gcc -O2 shape (`program_o2`) of `n` loops, changed by `mutant`, assembled with its
/// source; `None` when the toolchain is missing.
fn build_o2(n: usize, mutant: Mutant) -> Option<(PathBuf, PathBuf)> {
    let tag = format!("o2-{n}-{mutant:?}-{}", std::process::id());
    let src = dir().join(format!("f-{tag}.c"));
    let asm = dir().join(format!("f-{tag}.s"));
    let obj = asm.with_extension("o");
    std::fs::write(&src, source(n, &[], Mutant::None)).unwrap();
    std::fs::write(&asm, program_o2(n, mutant)).unwrap();
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m4", "-mthumb", "-c", "-o"])
            .arg(&obj)
            .arg(&asm),
        "arm-none-eabi-gcc",
    )?;
    Some((src, obj))
}

/// `f` of `n` loops (those of `ups` counting up) changed by `mutant`, built by gcc for
/// `cpu` with `opt`, with the source unchanged; `None` when the compiler is missing.
fn build_gcc(n: usize, ups: &[usize], mutant: Mutant, cpu: &str, opt: &str) -> Option<(PathBuf, PathBuf)> {
    let tag = format!("gcc-{n}-{mutant:?}-{cpu}{opt}-{}", std::process::id());
    let src = dir().join(format!("{tag}.c"));
    let built = dir().join(format!("{tag}-built.c"));
    let obj = built.with_extension("o");
    std::fs::write(&src, source(n, ups, Mutant::None)).unwrap();
    std::fs::write(&built, source(n, ups, mutant)).unwrap();
    toolchain::compile_or_skip(
        Command::new("arm-none-eabi-gcc")
            .arg(format!("-mcpu=cortex-{cpu}"))
            .args(["-mthumb", opt, "-ffreestanding", "-c"])
            .arg(&built)
            .arg("-o")
            .arg(&obj),
        &format!("arm-none-eabi-gcc-{cpu}{opt}"),
    )?;
    Some((src, obj))
}

/// The builds by gcc checked.
const GCC: &[(&str, &str)] = &[("m4", "-O2"), ("m4", "-Os"), ("m0", "-O2"), ("m0", "-Os")];

#[test]
fn sequential_counting_loops_built_by_gcc_are_proved() {
    let mut bad = Vec::new();
    for &(n, ups) in [(2, &[][..])].iter().chain(SHAPES) {
        for &(cpu, opt) in GCC {
            let Some((src, obj)) = build_gcc(n, ups, Mutant::None, cpu, opt) else {
                return;
            };
            let s = check(&obj, &src);
            if !matches!(s, Status::Proved) {
                bad.push(format!("{n} loops, {cpu} {opt}: {} {}", s.label(), s.detail()));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn sequential_counting_loop_mutants_built_by_gcc_are_not_proved() {
    let mut bad = Vec::new();
    for &(n, ups) in SHAPES {
        for &(cpu, opt) in GCC {
            for mutant in [Mutant::Store, Mutant::Bound, Mutant::Swap] {
                let Some((src, obj)) = build_gcc(n, ups, mutant, cpu, opt) else {
                    return;
                };
                let s = check(&obj, &src);
                if !matches!(s, Status::Mismatch(..)) {
                    bad.push(format!(
                        "{n} loops, {cpu} {opt}, {mutant:?}: {} {}",
                        s.label(),
                        s.detail()
                    ));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn sequential_counting_loops_in_the_gcc_o2_shape_are_proved() {
    let mut bad = Vec::new();
    for n in [2, 4, 9] {
        let Some((src, obj)) = build_o2(n, Mutant::None) else {
            return;
        };
        let s = check(&obj, &src);
        if !matches!(s, Status::Proved) {
            bad.push(format!("{n} loops: {} {}", s.label(), s.detail()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn sequential_counting_loop_mutants_in_the_gcc_o2_shape_are_not_proved() {
    let mut bad = Vec::new();
    for n in [2, 4, 9] {
        for mutant in [Mutant::Store, Mutant::Bound, Mutant::Swap, Mutant::Forced] {
            if mutant == Mutant::Swap && n < 3 {
                continue;
            }
            let Some((src, obj)) = build_o2(n, mutant) else {
                return;
            };
            let s = check(&obj, &src);
            if !matches!(s, Status::Mismatch(..)) {
                bad.push(format!("{n} loops, {mutant:?}: {} {}", s.label(), s.detail()));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
