//! A larger work budget must not lose the proof of a loop that a smaller one finds
//! (issues #239 and #311).
//!
//! `paint` clears a border, fills the pixels after it with one of two values (two loops of
//! its own, one per value) and clears what is left; clang 22 at `-O2 -funroll-loops` unrolls
//! every loop four times.  The cut points that prove it pair four iterations of each of the
//! two fill loops with one round of the binary's, both loops together, and are read off a
//! *long* path through the loops: a short one goes round the binary's loop once at most and
//! does not show its period.
//!
//! How far the search for a short path gets depends on its allowance, a share of the work
//! budget.  With `--work-limit 45000` it found no path on which the binary jumps backwards,
//! the long path was the first one explored and its plans cut both loops: `PROVED`.  With
//! 95000 it got as far as a path that takes the binary's backward jump once, whose pairings
//! (one iteration per round) all fail; the long path, being the second, then only gave plans
//! for one loop at a time, each of which unrolls the other loop until the budget is gone:
//! `BOUNDED`, as with the default budget.  The plans that cut several loops together are now
//! made from every path explored.
//!
//! The binary is clang 22.1.8's assembly for the source below (`-mcpu=cortex-m0 -O2
//! -funroll-loops`), assembled by the GNU assembler so that the code does not depend on the
//! clang installed.  Not proved, with the budget that found the proof nor with the one that
//! lost it: a binary that stores another value in one unrolled copy only (of either fill, of
//! the border, of the remainder), one that clears the remainder with another value, one
//! whose fill starts a pixel late, one whose border begins at seven pixels instead of six,
//! and one whose fill is wrong from the thousandth pixel on, further than any path explored
//! goes.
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

/// The reproducer of the issue.
const PAINT_C: &str = "typedef unsigned char pixel;

static inline void clear(pixel *canvas, unsigned len)
{
    if (len) {
        pixel *stop = canvas + len;
        do {
            *canvas++ = 0;
        } while (canvas < stop);
    }
}

void paint(pixel *canvas, unsigned width, unsigned palette)
{
    if (width >= 6) {
        unsigned border = palette & 3;
        clear(canvas, border);
        canvas += border;
        width -= border;
        unsigned area = width & ~1u;
        pixel *limit = canvas + area;
        if ((int)area > 0) {
            if (palette & 4) {
                do {
                    *canvas++ = 5;
                } while (canvas < limit);
            } else {
                do {
                    *canvas++ = 10;
                } while (canvas < limit);
            }
        }
        canvas = limit;
        width &= 1;
    }
    clear(canvas, width);
}
";

/// `PAINT_C` as clang 22.1.8 makes it with `--target=arm-none-eabi -mcpu=cortex-m0 -mthumb
/// -ffreestanding -O2 -funroll-loops` (its labels; comments and unwinding directives left
/// out): the border loop at `.LBB0_3`, the fill with 10 at `.LBB0_10`, the fill with 5 at
/// `.LBB0_15` and the remainder at `.LBB0_22`, four copies of the body each.
const PAINT_S: &str = "\t.syntax unified
\t.cpu cortex-m0
\t.text
\t.globl paint
\t.p2align 1
\t.type paint,%function
\t.thumb_func
paint:
\tpush {r4, r5, r6, lr}
\tcmp r1, #6
\tblo .LBB0_20
\tmovs r3, #3
\tands r3, r2
\tbeq .LBB0_7
\tadds r4, r0, r3
\tmov r6, r0
\tmovs r5, #0
.LBB0_3:
\tstrb r5, [r6]
\tadds r6, r6, #1
\tcmp r6, r4
\tbhs .LBB0_7
\tstrb r5, [r6]
\tadds r6, r6, #1
\tcmp r6, r4
\tbhs .LBB0_7
\tstrb r5, [r6]
\tadds r6, r6, #1
\tcmp r6, r4
\tbhs .LBB0_7
\tstrb r5, [r6]
\tadds r6, r6, #1
\tcmp r6, r4
\tblo .LBB0_3
.LBB0_7:
\tadds r4, r0, r3
\tsubs r1, r1, r3
\tmovs r3, #1
\tmov r0, r1
\tbics r0, r3
\tadds r0, r4, r0
\tcmp r1, #2
\tblt .LBB0_19
\tlsls r2, r2, #29
\tbmi .LBB0_14
\tmovs r2, #10
.LBB0_10:
\tstrb r2, [r4]
\tadds r4, r4, #1
\tcmp r4, r0
\tbhs .LBB0_19
\tstrb r2, [r4]
\tadds r4, r4, #1
\tcmp r4, r0
\tbhs .LBB0_19
\tstrb r2, [r4]
\tadds r4, r4, #1
\tcmp r4, r0
\tbhs .LBB0_19
\tstrb r2, [r4]
\tadds r4, r4, #1
\tcmp r4, r0
\tblo .LBB0_10
\tb .LBB0_19
.LBB0_14:
\tmovs r2, #5
.LBB0_15:
\tstrb r2, [r4]
\tadds r4, r4, #1
\tcmp r4, r0
\tbhs .LBB0_19
\tstrb r2, [r4]
\tadds r4, r4, #1
\tcmp r4, r0
\tbhs .LBB0_19
\tstrb r2, [r4]
\tadds r4, r4, #1
\tcmp r4, r0
\tbhs .LBB0_19
\tstrb r2, [r4]
\tadds r4, r4, #1
\tcmp r4, r0
\tblo .LBB0_15
.LBB0_19:
\tands r1, r3
.LBB0_20:
\tcmp r1, #0
\tbeq .LBB0_26
\tadds r1, r0, r1
\tmovs r2, #0
.LBB0_22:
\tstrb r2, [r0]
\tadds r0, r0, #1
\tcmp r0, r1
\tbhs .LBB0_26
\tstrb r2, [r0]
\tadds r0, r0, #1
\tcmp r0, r1
\tbhs .LBB0_26
\tstrb r2, [r0]
\tadds r0, r0, #1
\tcmp r0, r1
\tbhs .LBB0_26
\tstrb r2, [r0]
\tadds r0, r0, #1
\tcmp r0, r1
\tblo .LBB0_22
.LBB0_26:
\tpop {r4, r5, r6, pc}
.Lfunc_end0:
\t.size paint, .Lfunc_end0-paint
\t.ident \"clang version 22.1.8\"
";

/// One change of `PAINT_S`: the label it comes after, which occurrence after the label, the
/// text, what it becomes.
type Change = (&'static str, usize, &'static str, &'static str);

/// (what differs, the changes): binaries that do not do what the source does.
const MUTANTS: &[(&str, &[Change])] = &[
    // (`r3` is 1 in the fills; reached from four pixels to fill on)
    (
        "the third copy of the fill with 5 stores another value",
        &[(".LBB0_15:\n", 2, "\tstrb r2, [r4]\n", "\tstrb r3, [r4]\n")],
    ),
    (
        "the fourth copy of the fill with 10 stores another value",
        &[(".LBB0_10:\n", 3, "\tstrb r2, [r4]\n", "\tstrb r3, [r4]\n")],
    ),
    // (`r3` is the width of the border there, two or three)
    (
        "the second copy of the border stores another value",
        &[(".LBB0_3:\n", 1, "\tstrb r5, [r6]\n", "\tstrb r3, [r6]\n")],
    ),
    (
        "the remainder is cleared with another value",
        &[(".LBB0_20:\n", 0, "\tmovs r2, #0\n", "\tmovs r2, #1\n")],
    ),
    // (`r1` is where the remainder ends; reached with four or five pixels and no border)
    (
        "the fourth copy of the remainder stores another value",
        &[(".LBB0_22:\n", 3, "\tstrb r2, [r0]\n", "\tstrb r1, [r0]\n")],
    ),
    (
        "the fill starts one pixel after the border",
        &[(
            ".LBB0_7:\n",
            0,
            "\tadds r4, r0, r3\n",
            "\tadds r4, r0, r3\n\tadds r4, #1\n",
        )],
    ),
    (
        "a border from seven pixels on",
        &[("paint:\n", 0, "\tcmp r1, #6\n", "\tcmp r1, #7\n")],
    ),
    // (250 rounds of the unrolled loop counted in `r5`, which the function saves: no path
    // short enough to be explored gets there, and only the induction can tell)
    (
        "the fill with 5 stores another value from the thousandth pixel on",
        &[
            (".LBB0_14:\n", 0, "\tmovs r2, #5\n", "\tmovs r2, #5\n\tmovs r5, #250\n"),
            (
                ".LBB0_15:\n",
                3,
                "\tstrb r2, [r4]\n\tadds r4, r4, #1\n",
                "\tstrb r2, [r4]\n\tadds r4, r4, #1\n\tsubs r5, #1\n\tbne 1f\n\tmovs r2, #6\n1:\n",
            ),
        ],
    ),
];

/// The budget the proof was found with before, the one it was lost with, and others around
/// them up to the default.
const BUDGETS: [u64; 6] = [20_000, 45_000, 60_000, 95_000, 200_000, 500_000];

/// `PAINT_S` with each of `changes` made: the `nth` occurrence of `from` after `label`
/// replaced by `to`.
fn mutated(changes: &[Change]) -> String {
    let mut s = PAINT_S.to_string();
    for &(label, nth, from, to) in changes {
        let mut at = s.find(label).expect("label") + label.len();
        for _ in 0..nth {
            at += s[at..].find(from).expect("occurrence") + from.len();
        }
        at += s[at..].find(from).expect("occurrence");
        s.replace_range(at..at + from.len(), to);
    }
    s
}

/// The scratch directory of the test `test`: each test has its own, so that no two tests
/// running at the same time write a file of the same name.
fn dir(test: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("work_limit_monotone")
        .join(test);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The source, written in the directory of `test`.
fn source(test: &str) -> PathBuf {
    let src = dir(test).join(format!("paint-{}.c", std::process::id()));
    std::fs::write(&src, PAINT_C).unwrap();
    src
}

/// Assemble `asm` as `tag` in the directory of `test`; `None` when the toolchain is missing.
fn assemble(test: &str, tag: &str, cpu: &str, asm: &str) -> Option<PathBuf> {
    let s = dir(test).join(format!("{tag}-{}.s", std::process::id()));
    let obj = s.with_extension("o");
    std::fs::write(&s, asm).unwrap();
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .arg(format!("-mcpu={cpu}"))
            .args(["-mthumb", "-c", "-o"])
            .arg(&obj)
            .arg(&s),
        "arm-none-eabi-gcc",
    )?;
    Some(obj)
}

/// The verdict on `paint` of `obj` against `src` with the work budget `work`.
fn check(obj: &Path, src: &Path, work: u64) -> Status {
    let image = cverif::inputs::load(&minilib::read(obj), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts).expect("parse C");
    let mut opts = Options::default();
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = work;
    opts.jobs = 1;
    let r = verify(&prog, &image, &opts);
    let f = r.funcs.iter().find(|f| f.name == "paint").expect("paint verified");
    f.status.clone()
}

#[test]
fn the_unrolled_fill_is_proved_at_every_budget() {
    let Some(obj) = assemble("proved", "paint", "cortex-m0", PAINT_S) else {
        return;
    };
    let src = source("proved");
    let mut bad = Vec::new();
    for work in BUDGETS {
        let s = check(&obj, &src, work);
        if s != Status::Proved {
            bad.push(format!("work limit {work}: {} {}", s.label(), s.detail()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn mutants_of_the_unrolled_fill_are_not_proved_at_either_budget() {
    let src = source("mutants");
    let mut bad = Vec::new();
    for (k, &(what, changes)) in MUTANTS.iter().enumerate() {
        let Some(obj) = assemble("mutants", &format!("paint-m{k}"), "cortex-m0", &mutated(changes)) else {
            return;
        };
        // (the budget the proof was found with and the one it was lost with)
        for work in [45_000, 95_000] {
            let s = check(&obj, &src, work);
            if s == Status::Proved {
                bad.push(format!("{what}, work limit {work}: proved"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// In #311 a sample took just one arm of the last loop's branch. Pairing
/// that arm with the machine loop head left another cycle uncut. Plans
/// for a single loop then spent the larger budget unrolling the others.
/// The assembly is GCC 16.2.1's for Cortex-M3 with -mthumb -Os -ffreestanding.
#[test]
fn draw_cuts_all_three_loops_at_both_work_limits() {
    let asm = include_str!("corpus/draw/draw.s");
    let Some(obj) = assemble("draw", "draw", "cortex-m3", asm) else {
        return;
    };
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/draw/draw.c");
    let image = cverif::inputs::load(&std::fs::read(obj).unwrap(), 0, &[], &[], None).unwrap();
    let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).unwrap();
    let mut opts = Options::default();
    opts.jobs = 1;
    opts.merge_only = true;
    opts.joins = false;
    opts.limits.max_depth = 10;
    for (work, steps) in [(24_000, 20_000), (2_400_000, 20_000), (2_400_000, 120)] {
        opts.work_limit = work;
        opts.limits.max_steps = steps;
        let r = verify(&prog, &image, &opts);
        let f = r.funcs.iter().find(|f| f.name == "draw").unwrap();
        assert_eq!(f.status, Status::Proved, "work {work}, steps {steps}");
        assert!(f.unconditional && f.assumes.is_empty() && f.modulo.is_empty());
        assert_eq!((f.paths, f.undefined_paths), (13, 0));
        assert_eq!(r.bin, (140, 140));
        // A deterministic cost bound in place of the reporter's five-second timeout.
        assert!(f.work < 24_000, "work {work}, steps {steps}: spent {}", f.work);
    }

    // Break the wraparound in the last loop, on the arm the sample missed.
    let mutant = asm.replace("moveq\tr4, r7", "moveq\tr4, r8");
    let obj = assemble("draw", "mutant", "cortex-m3", &mutant).unwrap();
    let image = cverif::inputs::load(&std::fs::read(obj).unwrap(), 0, &[], &[], None).unwrap();
    opts.work_limit = 24_000;
    opts.limits.max_steps = 20_000;
    let r = verify(&prog, &image, &opts);
    let f = r.funcs.iter().find(|f| f.name == "draw").unwrap();
    assert!(
        matches!(&f.status, Status::Mismatch(s) if s.contains("render")),
        "{:?}",
        f.status
    );
}
