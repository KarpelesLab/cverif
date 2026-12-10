//! A counted loop whose exit test the compiler made a comparison of pointers, where the
//! loop reads the element it indexes (MicroPython's `compile_import_from` at gcc -Os).
//!
//! `for (i = 0; i < n; i++) ... p[i] ...` with `n` from the caller: gcc walks `p` up to `p +
//! 4 * n`, which is the source's test only if `4 * n` does not wrap.  The pointer `p + (n -
//! 1)` alone allows `n = 2^30` (an object of `2^32 - 4` bytes, its end one byte below the top
//! of the address space), and with it the binary leaves at once where the source goes round;
//! the element read at that pointer allows one fewer, `n * 4 <= 2^32 - 1`, under which the
//! two tests agree.  Proved; not proved: the same loop where the source only computes `p + i`
//! (the bound is the pointer's, and `n = 2^30` tells the two apart), and mutants of the
//! binary: one element too many, a stride of two elements, the count of the other
//! elements, and the exit test made on a pointer that moves by two elements (the same
//! while `8 * n` does not wrap).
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

const COUNT_C: &str = r#"unsigned count(const unsigned *p, unsigned n)
{
    unsigned s = 0;
    for (unsigned i = 0; i < n; i++) {
        if (p[i] == 0x59a) {
            s++;
        } else {
            s += 3;
        }
    }
    return s;
}

unsigned hits(const unsigned *p, unsigned n, const unsigned *q)
{
    unsigned s = 0;
    for (unsigned i = 0; i < n; i++) {
        if (p + i == q) {
            s++;
        } else {
            s += 3;
        }
    }
    return s;
}
"#;

/// `COUNT_C` as gcc 16 -Os makes it for a Cortex-M4: both loops end where the walking
/// pointer meets `p + 4 * n`.
const COUNT_S: &str = "\t.cpu cortex-m4
\t.text
\t.align\t1
\t.global\tcount
\t.syntax unified
\t.thumb
\t.thumb_func
\t.type\tcount, %function
count:
\tpush\t{r4, lr}
\tmov\tr3, r0
\tadd\tr1, r0, r1, lsl #2
\tmovw\tr2, #1434
\tmovs\tr0, #0
.L2:
\tcmp\tr3, r1
\tbne\t.L5
\tpop\t{r4, pc}
.L5:
\tldr\tr4, [r3], #4
\tcmp\tr4, r2
\tite\teq
\taddeq\tr0, r0, #1
\taddne\tr0, r0, #3
\tb\t.L2
\t.size\tcount, .-count
\t.align\t1
\t.global\thits
\t.syntax unified
\t.thumb
\t.thumb_func
\t.type\thits, %function
hits:
\tmov\tr3, r0
\tadd\tr1, r0, r1, lsl #2
\tmovs\tr0, #0
.L7:
\tcmp\tr3, r1
\tbne\t.L10
\tbx\tlr
.L10:
\tcmp\tr2, r3
\tite\teq
\taddeq\tr0, r0, #1
\taddne\tr0, r0, #3
\tadds\tr3, r3, #4
\tb\t.L7
\t.size\thits, .-hits
";

/// Changes to the code of `count` in `COUNT_S` that make it differ from the source (each a
/// list of replacements made in turn).
const COUNT_MUTANTS: &[(&str, &[(&str, &str)])] = &[
    (
        "one element too many",
        &[(
            "\tmov\tr3, r0\n\tadd\tr1, r0, r1, lsl #2\n\tmovw",
            "\tmov\tr3, r0\n\tadd\tr1, r0, r1, lsl #2\n\tadd\tr1, r1, #4\n\tmovw",
        )],
    ),
    (
        "a stride of two elements",
        &[("\tldr\tr4, [r3], #4\n", "\tldr\tr4, [r3], #8\n")],
    ),
    (
        "the count of the other elements",
        &[("\taddne\tr0, r0, #3\n\tb\t.L2\n", "\taddne\tr0, r0, #2\n\tb\t.L2\n")],
    ),
    (
        // (the same as the source while `8 * n` does not wrap: `n = 2^29` is within what the
        // element read allows, and there it leaves at once)
        "the exit test on a pointer that moves by two elements",
        &[
            (
                "\tmov\tr3, r0\n\tadd\tr1, r0, r1, lsl #2\n\tmovw",
                "\tmov\tr3, r0\n\tmov\tip, r0\n\tadd\tr1, r0, r1, lsl #3\n\tmovw",
            ),
            (".L2:\n\tcmp\tr3, r1\n", ".L2:\n\tcmp\tip, r1\n"),
            ("\tldr\tr4, [r3], #4\n", "\tldr\tr4, [r3], #4\n\tadd\tip, ip, #8\n"),
        ],
    ),
];

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops28");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Assemble `asm` with its source `c`; `None` when the toolchain is missing.
fn build(tag: &str, c: &str, asm: &str) -> Option<(PathBuf, PathBuf)> {
    let tag = format!("{tag}-{}", std::process::id());
    let src = dir().join(format!("{tag}.c"));
    let s = dir().join(format!("{tag}.s"));
    let obj = s.with_extension("o");
    std::fs::write(&src, c).unwrap();
    std::fs::write(&s, asm).unwrap();
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m4", "-mthumb", "-c", "-o"])
            .arg(&obj)
            .arg(&s),
        "arm-none-eabi-gcc",
    )?;
    Some((src, obj))
}

/// The verdicts on `count` and `hits` of `obj` against `src`.
fn check(obj: &Path, src: &Path) -> (Status, Status) {
    let image = cverif::inputs::load(&minilib::read(obj), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts).expect("parse C");
    let mut opts = Options::default();
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    opts.jobs = 1;
    let mut r = verify(&prog, &image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    let get = |n: &str| r.funcs.iter().find(|f| f.name == n).expect("verified").status.clone();
    (get("count"), get("hits"))
}

#[test]
fn a_counted_loop_that_reads_its_element_is_proved() {
    let Some((src, obj)) = build("count", COUNT_C, COUNT_S) else {
        return;
    };
    let (count, hits) = check(&obj, &src);
    assert!(
        matches!(count, Status::Proved),
        "count: {} {}",
        count.label(),
        count.detail()
    );
    // (Where the source only computes `p + i`, `n = 2^30` is defined and the binary leaves
    // the loop at once: not proved.)
    assert!(
        !matches!(hits, Status::Proved),
        "hits: {} {}",
        hits.label(),
        hits.detail()
    );
}

#[test]
fn count_mutants_are_not_proved() {
    let mut bad = Vec::new();
    for (k, &(what, edits)) in COUNT_MUTANTS.iter().enumerate() {
        let mut asm = COUNT_S.to_string();
        for &(from, to) in edits {
            assert_eq!(asm.matches(from).count(), 1, "{what}: not once in the code");
            asm = asm.replacen(from, to, 1);
        }
        let Some((src, obj)) = build(&format!("count-m{k}"), COUNT_C, &asm) else {
            return;
        };
        let (s, _) = check(&obj, &src);
        if matches!(s, Status::Proved) {
            bad.push(format!("{what}: {} {}", s.label(), s.detail()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
