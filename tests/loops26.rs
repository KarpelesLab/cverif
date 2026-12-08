//! One loop of the source, several of the binary (MicroPython's `mp_obj_int_formatted` at
//! gcc -O2).
//!
//! A digit loop with a separator test in it: gcc makes one loop for the digits without
//! separators and one for those with, the code of a digit above 9 shared by both and
//! branching back on the separator into either.  No address of the binary is passed by every
//! cycle, so a cut point at any one of them leaves a loop of the binary that never arrives.
//! The source's block where the arms of the body join is now paired with a cut point per
//! place where an iteration of the binary ends, found where the binary has made the source's
//! decisions, on code its loops come back to; each has a relation of its own, checked by the
//! base case and the step like every other.  Proved; mutants are not: the letter offset, a
//! digit of either loop, the separator's interval, place and character, the digit after a
//! separator, the end of either loop, the loop a letter goes back to, the test of the number
//! dropped, and, after more digits than paths are explored, the 21st digit and the 8th
//! letter of the loop without separators.
//!
//! The work limit is a little higher than MicroPython's: the proof by induction has half of
//! it, and the proof of the copies takes about 15000 once the paths are explored.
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

/// The digit loop of `mp_obj_int_formatted` (original code, cut down).
const DIGITS_C: &str = r#"char *f(char *str, char *end, int num, int base, char base_char, char comma)
{
    int n_comma = (base == 10) ? 3 : 4;
    char *b = end;
    char *last_comma = b;
    do {
        int c = (unsigned)num % base;
        num = (unsigned)num / base;
        if (c >= 10) {
            c += base_char - 10;
        } else {
            c += '0';
        }
        *(--b) = c;
        if (comma && num != 0 && b > str && (last_comma - b) == n_comma) {
            *(--b) = comma;
            last_comma = b;
        }
    } while (b > str && num != 0);
    return b;
}
"#;

/// `DIGITS_C` as gcc 16 -O2 makes it for a Cortex-M4: the loop without separators at `.L27`,
/// the one with them at `.L26`, the letters at `.L13` for both, branching back on the
/// separator (`cbz r4, .L25`).
const DIGITS_S: &str = "\t.cpu cortex-m4
\t.text
\t.align\t1
\t.global\tf
\t.syntax unified
\t.thumb
\t.thumb_func
\t.type\tf, %function
f:
\tpush\t{r4, r5, r6, r7, lr}
\tudiv\tip, r2, r3
\tcmp\tr3, #10
\tmls\tr2, r3, ip, r2
\tite\tne
\tmovne\tr6, #4
\tmoveq\tr6, #3
\tcmp\tr2, #9
\tmov\tlr, r1
\tldrb\tr5, [sp, #20]
\tldrb\tr4, [sp, #24]
\tmov\tr1, ip
\tble\t.L3
\tmov\tr7, lr
.L13:
\tsub\tip, r5, #10
\tadd\tr2, r2, ip
.L4:
\tadd\tip, lr, #-1
\tstrb\tr2, [lr, #-1]
\tcbz\tr4, .L25
.L5:
\tcbnz\tr1, .L26
.L1:
\tmov\tr0, ip
\tpop\t{r4, r5, r6, r7, pc}
.L25:
\tmov\tlr, ip
\tcmp\tlr, r0
\tbls\t.L11
.L27:
\tcbz\tr1, .L11
\tudiv\tip, r1, r3
\tmls\tr2, r3, ip, r1
\tcmp\tr2, #9
\tmov\tr1, ip
\tadd\tip, r2, #48
\tbgt\t.L13
\tstrb\tip, [lr, #-1]
\tadd\tlr, lr, #-1
\tcmp\tlr, r0
\tbhi\t.L27
.L11:
\tmov\tip, lr
\tb\t.L1
.L26:
\tcmp\tr0, ip
\tsub\tr2, r7, ip
\tbcs\t.L1
\tcmp\tr6, r2
\tbeq\t.L28
\tudiv\tlr, r1, r3
\tmls\tr2, r3, lr, r1
\tcmp\tr2, #9
\tmov\tr1, lr
\tadd\tlr, r2, #48
\tble\t.L29
\tmov\tlr, ip
\tb\t.L13
.L3:
\tadds\tr2, r2, #48
\tmov\tr7, lr
\tb\t.L4
.L29:
\tstrb\tlr, [ip, #-1]
\tmov\tlr, ip
\tadd\tip, ip, #-1
\tb\t.L5
.L28:
\tsub\tr7, lr, #2
\tcmp\tr0, r7
\tstrb\tr4, [lr, #-2]
\tbcs\t.L30
\tudiv\tip, r1, r3
\tmls\tr2, r3, ip, r1
\tcmp\tr2, #9
\tmov\tr1, ip
\tadd\tip, r2, #48
\tbgt\t.L16
\tstrb\tip, [lr, #-3]
\tsub\tip, lr, #3
\tmov\tlr, r7
\tb\t.L5
.L16:
\tmov\tlr, r7
\tb\t.L13
.L30:
\tmov\tip, r7
\tb\t.L1
\t.size\tf, .-f
";

/// Changes to `DIGITS_S` that make it differ from the source.
const DIGITS_MUTANTS: &[(&str, &str, &str)] = &[
    ("the letter offset", "\tsub\tip, r5, #10\n", "\tsub\tip, r5, #9\n"),
    (
        "a digit of the loop without separators",
        "\tadd\tip, r2, #48\n\tbgt\t.L13\n",
        "\tadd\tip, r2, #49\n\tbgt\t.L13\n",
    ),
    (
        "a digit of the loop with separators",
        "\tadd\tlr, r2, #48\n",
        "\tadd\tlr, r2, #49\n",
    ),
    (
        "a separator every fourth digit in base 10",
        "\tmoveq\tr6, #3\n",
        "\tmoveq\tr6, #4\n",
    ),
    (
        "the separator one place off",
        "\tstrb\tr4, [lr, #-2]\n",
        "\tstrb\tr4, [lr, #-1]\n",
    ),
    (
        "the separator's character",
        "\tstrb\tr4, [lr, #-2]\n",
        "\tstrb\tr5, [lr, #-2]\n",
    ),
    (
        "the digit after a separator over it",
        "\tstrb\tip, [lr, #-3]\n",
        "\tstrb\tip, [lr, #-2]\n",
    ),
    (
        "one digit too many at the start of the buffer",
        "\tbhi\t.L27\n",
        "\tbcs\t.L27\n",
    ),
    (
        "the loop with separators ends late",
        "\tsub\tr2, r7, ip\n\tbcs\t.L1\n",
        "\tsub\tr2, r7, ip\n\tbhi\t.L1\n",
    ),
    ("the test of the number dropped", "\tcbz\tr1, .L11\n", "\tnop\n"),
    (
        "a letter back into the other loop",
        "\tcbz\tr4, .L25\n",
        "\tcbnz\tr4, .L25\n",
    ),
    (
        "the 21st digit without separators",
        "\tstrb\tip, [lr, #-1]\n\tadd\tlr, lr, #-1\n",
        "\tsub\tr2, r7, lr\n\tcmp\tr2, #20\n\tbne\t.Lm\n\tadd\tip, ip, #1\n.Lm:\n\tstrb\tip, [lr, #-1]\n\tadd\tlr, lr, #-1\n",
    ),
    (
        "the 8th letter without separators",
        ".L13:\n\tsub\tip, r5, #10\n",
        ".L13:\n\tsub\tip, r7, lr\n\tcmp\tip, #7\n\tsub\tip, r5, #10\n\tbne\t.Lm\n\tadd\tip, ip, #1\n.Lm:\n",
    ),
];

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops26");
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

/// The verdict on `f` of `obj` against `src`, cutting at joins or not.
fn check(obj: &Path, src: &Path, joins: bool) -> Status {
    let image = cverif::inputs::load(&minilib::read(obj), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts).expect("parse C");
    let mut opts = Options::default();
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 40_000;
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

#[test]
fn a_digit_loop_split_in_two_is_proved() {
    let Some((src, obj)) = build("digits", DIGITS_C, DIGITS_S) else {
        return;
    };
    let s = check(&obj, &src, false);
    assert!(matches!(s, Status::Proved), "{} {}", s.label(), s.detail());
}

/// The mutants `range` of `DIGITS_MUTANTS`, with the default options (the proof by induction
/// first, then segment by segment): none is proved.
fn digit_mutants(range: std::ops::Range<usize>) {
    let mut bad = Vec::new();
    for (k, &(what, from, to)) in DIGITS_MUTANTS.iter().enumerate().take(range.end).skip(range.start) {
        assert_eq!(DIGITS_S.matches(from).count(), 1, "{what}: not once in the code");
        let Some((src, obj)) = build(&format!("digits-m{k}"), DIGITS_C, &DIGITS_S.replacen(from, to, 1)) else {
            return;
        };
        let s = check(&obj, &src, true);
        if matches!(s, Status::Proved) {
            bad.push(format!("{what}: {} {}", s.label(), s.detail()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// (In two halves, which the harness runs side by side.)
#[test]
fn digit_mutants_are_not_proved() {
    digit_mutants(0..7);
}

#[test]
fn more_digit_mutants_are_not_proved() {
    digit_mutants(7..DIGITS_MUTANTS.len());
}
