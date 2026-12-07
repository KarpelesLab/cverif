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
//! The tests skip themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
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
    let image = cverif::inputs::load(&std::fs::read(obj).unwrap(), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts).expect("parse C");
    let mut opts = Options::default();
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    opts.jobs = 1;
    opts.only = vec!["f".to_string()];
    let r = verify(&prog, &image, &opts);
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
