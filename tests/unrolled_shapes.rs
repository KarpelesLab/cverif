//! Unrolled loops in the shapes next to the reproducer of issue #239: proved by induction
//! with every work budget, and their mutants with none.
//!
//! The reproducer (`corpus/unrolled_shapes/stripe.c`) clears a border, fills the pixels after
//! it with one of two values (two loops of its own, one per value) and clears what is left.
//! `tests/work_limit_monotone.rs` has it as clang builds it; here it is as GCC 16 builds it
//! with `-O2 -funroll-loops`: every loop unrolled eight times, the remainder of up to seven
//! rounds run first through a chain of copies, and the code of one of the two fills placed
//! after the function's return, from where it jumps backwards on its way out.
//!
//! The cut points that prove it pair eight rounds of each fill with one round of the
//! binary's loop, both fills together, the round of the source the binary's first arrival
//! goes with found by value.  They are read off a path on which the binary arrives twice at
//! the address its loop jumps back to, which takes from nine to seventeen rounds of the
//! source; the path for the fill that the first path does not go through is one steered
//! round that fill alone, to as many arrivals as it takes for the binary to go round.
//!
//! Two fills one after the other (`bands.c`, by clang: each loop unrolled four times with a
//! test after each copy) are proved with both cut, each paired by value.  The path they are
//! read off is one on which the binary goes round both of its loops, and the pairings of one
//! round with one, which rank first where the counts differ little, come after those found by
//! value: the plan made of them took the budget and proved nothing.
//!
//! A copy in one of two modes (`blit.c`: as is, or inverted, a loop for each) is proved from
//! the short path where that shows the period, as it does for clang's loops of four copies:
//! with a small budget the long path was never explored.  As gcc builds it, it is proved as
//! the two fills of the reproducer are.
//!
//! Three fills chosen by a `switch` (`shade.c`) are proved with all three cut.  The path
//! explored goes round one of them; the other two are paired from the paths steered round
//! them, and the plan that proves gcc's code has every loop's first arrival found by value.
//! Where one of the three walks a pointer of its own (`shade-own.c`), that loop's first arrival
//! is found by the value of that pointer and the others' by the parameter's: each cut point by
//! its own variable.  A binary whose pointer is a pixel ahead of what it has stored where the
//! remainder of that fill ends is one the value pairs with a round of the source that has
//! stored one pixel more: not proved.
//!
//! The binaries are the compilers' assembly (`corpus/unrolled_shapes/*.s`), assembled by the
//! GNU assembler, so that the code does not depend on the compilers installed.  Each shape is
//! verified as the issue ran it (merged regions only, five branches per path) and with the
//! defaults, with the budgets of the issue, one above them and the default one.  Not proved
//! with any of them: binaries that store another value in one copy of an unrolled body or of
//! a remainder, that run a remainder or a loop once too often, that start a pixel late, and
//! binaries that are wrong only from the thousandth pixel on, further than any path explored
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

/// A function of the corpus as one compiler built it: (the source file, the assembly file,
/// the function).
type Shape = (&'static str, &'static str, &'static str);

const STRIPE_GCC: Shape = ("stripe.c", "stripe-gcc16.s", "paint");
const BANDS_CLANG: Shape = ("bands.c", "bands-clang22.s", "bands");
const SHADE_CLANG: Shape = ("shade.c", "shade-clang22.s", "shade");
const SHADE_GCC: Shape = ("shade.c", "shade-gcc16.s", "shade");
const SHADE_OWN_GCC: Shape = ("shade-own.c", "shade-own-gcc16.s", "shade");
const BLIT_CLANG: Shape = ("blit.c", "blit-clang22.s", "blit");
const BLIT_GCC: Shape = ("blit.c", "blit-gcc16.s", "blit");

/// One change of an assembly text: the label it comes after, which occurrence after the
/// label, the text, what it becomes.
type Change = (&'static str, usize, &'static str, &'static str);

/// (what differs, the changes): a binary that does not do what the source does.
type Mutant = (&'static str, &'static [Change]);

/// Mutants of `STRIPE_GCC`, the first `STRIPE_GCC_FIRST` of them those that are run with the
/// default budget too (the others take minutes with it).  (`r5` is 7 in the fills and `r6` the
/// value stored; `.L7` is the loop of the fill with 5, `.L8` that of the fill with 10, `.L117`
/// to `.L122` the copies its remainder runs through, `.L10` the loop that clears what is
/// left.)
const STRIPE_GCC_MUTANTS: &[Mutant] = &[
    (
        "the third copy of the fill with 5 stores another value",
        &[(".L7:\n", 0, "\tstrb\tr6, [r3, #2]\n", "\tstrb\tr5, [r3, #2]\n")],
    ),
    (
        "a remainder of three of the fill with 10 run as one of four",
        &[(".L6:\n", 0, "\tbeq\t.L125\n", "\tbeq\t.L126\n")],
    ),
    (
        "the fill with 5 goes round once more",
        &[(".L7:\n", 0, "\tbhi\t.L7\n", "\tbhs\t.L7\n")],
    ),
    (
        "what is left is cleared with another value",
        &[(".L2:\n", 0, "\tmovs\tr6, #0\n", "\tmovs\tr6, #1\n")],
    ),
    // (125 rounds of the unrolled loop counted in `r2`, which is free once it is copied to
    // `ip`: no path short enough to be explored gets there, and only the induction can tell)
    (
        "the fill with 5 stores another value from the thousandth pixel on",
        &[
            (".LCB93:\n", 0, "\tmov\tip, r2\n", "\tmov\tip, r2\n\tmovs\tr2, #125\n"),
            (
                ".L7:\n",
                0,
                "\tstrb\tr6, [r3, #7]\n",
                "\tstrb\tr6, [r3, #7]\n\tsubs\tr2, #1\n\tbne\t1f\n\tmovs\tr6, #6\n1:\n",
            ),
        ],
    ),
    (
        "the last copy of the fill with 10 stores another value",
        &[(".L8:\n", 0, "\tstrb\tr6, [r3, #7]\n", "\tstrb\tr5, [r3, #7]\n")],
    ),
    (
        "a copy of the remainder of the fill with 5 stores another value",
        &[(".L120:\n", 0, "\tstrb\tr6, [r3]\n", "\tstrb\tr5, [r3]\n")],
    ),
    (
        "the fill with 5 starts one pixel after the border",
        &[(".LCB93:\n", 0, "\tstrb\tr6, [r3]\n", "\tstrb\tr6, [r3, #1]\n")],
    ),
];

const STRIPE_GCC_FIRST: usize = 5;

/// One more mutant of `STRIPE_GCC`, whose difference no attempt at the induction shows: the
/// paths explored after the induction has had its share find it, which takes minutes with the
/// larger budgets.  It is run with the smallest one.
const STRIPE_GCC_BORDER: &[Mutant] = &[(
    "a border from seven pixels on",
    &[("paint:\n", 0, "\tcmp\tr1, #5\n", "\tcmp\tr1, #6\n")],
)];

/// What a counter added to a loop does when it gets to zero, after a thousand pixels: store
/// in `reg` the value `to`.  (The flags it leaves are set again before they are used.)
macro_rules! late {
    ($count:literal, $reg:literal, $to:literal) => {
        concat!(
            "\tsubs\t",
            $count,
            ", #1\n\tbne\t1f\n\tmovs\t",
            $reg,
            ", #",
            $to,
            "\n1:\n"
        )
    };
}

/// Mutants of `BANDS_CLANG`.  (`.LBB0_2` is the loop of the first fill, whose value is in
/// `r3`, `.LBB0_9` that of the second, whose value is in `r2`; `r1` is where the fill ends;
/// `.LBB0_6` is where the first fill leaves from inside a round.)
const BANDS_CLANG_MUTANTS: &[Mutant] = &[
    (
        "the third copy of the first fill stores another value",
        &[(".LBB0_2:", 0, "\tstrb\tr3, [r0, #2]\n", "\tstrb\tr1, [r0, #2]\n")],
    ),
    (
        "the third copy of the second fill stores another value",
        &[(".LBB0_9:", 2, "\tstrb\tr2, [r0]\n", "\tstrb\tr1, [r0]\n")],
    ),
    (
        "the first fill goes round once more",
        &[(".LBB0_2:", 0, "\tblo\t.LBB0_2\n", "\tbls\t.LBB0_2\n")],
    ),
    (
        "the second fill starts a pixel late where the first ends inside a round",
        &[(".LBB0_6:", 0, "\tmov\tr0, r4\n", "\tadds\tr0, r4, #1\n")],
    ),
    (
        "the second fill stores another value from the thousandth pixel on",
        &[
            (
                ".LBB0_7:",
                0,
                "\tmovs\tr2, #10\n",
                "\tmovs\tr2, #10\n\tmovs\tr3, #250\n",
            ),
            (
                ".LBB0_9:",
                0,
                "\tstrb\tr2, [r0]\n",
                concat!(late!("r3", "r2", "11"), "\tstrb\tr2, [r0]\n"),
            ),
        ],
    ),
];

/// Mutants of `SHADE_CLANG`.  (`.LBB0_4` is the loop of the fill with 10, `.LBB0_9` that of
/// the fill with 5, `.LBB0_14` that of the fill with 20; the value is in `r2`, and `r1` is
/// where the fill ends.)
const SHADE_CLANG_MUTANTS: &[Mutant] = &[
    (
        "the third copy of the fill with 5 stores another value",
        &[(".LBB0_9:", 2, "\tstrb\tr2, [r0]\n", "\tstrb\tr1, [r0]\n")],
    ),
    (
        "the last copy of the fill with 20 stores another value",
        &[(".LBB0_14:", 3, "\tstrb\tr2, [r0]\n", "\tstrb\tr1, [r0]\n")],
    ),
    (
        "the fill with 10 goes round once more",
        &[(".LBB0_4:", 0, "\tblo\t.LBB0_4\n", "\tbls\t.LBB0_4\n")],
    ),
    (
        "the fill with 20 stores another value from the thousandth pixel on",
        &[
            (
                ".LBB0_13:",
                0,
                "\tmovs\tr2, #20\n",
                "\tmovs\tr2, #20\n\tmovs\tr3, #250\n",
            ),
            (
                ".LBB0_14:",
                0,
                "\tstrb\tr2, [r0]\n",
                concat!(late!("r3", "r2", "21"), "\tstrb\tr2, [r0]\n"),
            ),
        ],
    ),
];

/// Mutants of `SHADE_GCC`.  (`.L6` is the loop of the fill with 5, which `.L3` leads to,
/// `.L7` that of the fill with 10, `.L8` that of the fill with 20; `.L89` to `.L100` are the
/// copies their remainders run through; the value is in `r3`, and `r1` is where the fill
/// ends.)
const SHADE_GCC_MUTANTS: &[Mutant] = &[
    (
        "the third copy of the fill with 5 stores another value",
        &[(".L6:\n", 0, "\tstrb\tr3, [r0, #2]\n", "\tstrb\tr1, [r0, #2]\n")],
    ),
    (
        "a copy of the remainder of the fill with 10 stores another value",
        &[(".L92:\n", 0, "\tstrb\tr3, [r0]\n", "\tstrb\tr1, [r0]\n")],
    ),
    (
        "the fill with 20 goes round once more",
        &[(".L8:\n", 0, "\tbhi\t.L8\n", "\tbhs\t.L8\n")],
    ),
    (
        "a remainder of two of the fill with 5 run as one of three",
        &[(".L3:\n", 0, "\tbeq\t.L96\n", "\tbeq\t.L97\n")],
    ),
    (
        "the fill with 5 stores another value from the thousandth pixel on",
        &[
            (".L3:\n", 0, "\tands\tr2, r4\n", "\tands\tr2, r4\n\tmovs\tr4, #125\n"),
            (
                ".L6:\n",
                0,
                "\tstrb\tr3, [r0, #7]\n",
                concat!("\tstrb\tr3, [r0, #7]\n", late!("r4", "r3", "6")),
            ),
        ],
    ),
];

/// Mutants of `SHADE_OWN_GCC` that store another value in one copy: one of the unrolled body
/// and one of the remainder of each fill.  (`.L8` is the loop of the fill with 20, `.L6` that
/// of the fill with 5, which `.L3` leads to, `.L7` that of the fill with 10, which `.L4` leads
/// to and which walks the pointer of its own; `.L83` to `.L100` are the copies their remainders
/// run through; the value is in `r3`, and `r1` is where the fill ends.)
const SHADE_OWN_GCC_VALUES: &[Mutant] = &[
    (
        "the third copy of the fill with 20 stores another value",
        &[(".L8:\n", 0, "\tstrb\tr3, [r0, #2]\n", "\tstrb\tr1, [r0, #2]\n")],
    ),
    (
        "the sixth copy of the fill with 5 stores another value",
        &[(".L6:\n", 0, "\tstrb\tr3, [r0, #5]\n", "\tstrb\tr1, [r0, #5]\n")],
    ),
    (
        "the last copy of the fill with 10 stores another value",
        &[(".L7:\n", 0, "\tstrb\tr3, [r0, #7]\n", "\tstrb\tr1, [r0, #7]\n")],
    ),
    (
        "a copy of the remainder of the fill with 20 stores another value",
        &[(".L85:\n", 0, "\tstrb\tr3, [r0]\n", "\tstrb\tr1, [r0]\n")],
    ),
    (
        "a copy of the remainder of the fill with 5 stores another value",
        &[(".L98:\n", 0, "\tstrb\tr3, [r0]\n", "\tstrb\tr1, [r0]\n")],
    ),
    (
        "a copy of the remainder of the fill with 10 stores another value",
        &[(".L91:\n", 0, "\tstrb\tr3, [r0]\n", "\tstrb\tr1, [r0]\n")],
    ),
];

/// Mutants of `SHADE_OWN_GCC` that go round, or start, otherwise than the source does.  (`r4`
/// is free in the loops.)  The fourth is written for the pairing by value of the fill that
/// walks its own pointer: the binary's pointer is a pixel ahead of what it has stored when it
/// first arrives at its loop, so that the round of the source whose pointer agrees has stored
/// a pixel the binary has not.
const SHADE_OWN_GCC_ROUNDS: &[Mutant] = &[
    (
        "the fill with 10 goes round once more",
        &[(".L7:\n", 0, "\tbhi\t.L7\n", "\tbhs\t.L7\n")],
    ),
    (
        "the fill with 5 leaves a round early",
        &[(
            ".L6:\n",
            0,
            "\tcmp\tr1, r0\n",
            "\tmovs\tr4, r0\n\tadds\tr4, r4, #8\n\tcmp\tr1, r4\n",
        )],
    ),
    (
        "the fill with 10 stores another value from the thousandth pixel on",
        &[
            (".L4:\n", 0, "\tands\tr2, r4\n", "\tands\tr2, r4\n\tmovs\tr4, #125\n"),
            (
                ".L7:\n",
                0,
                "\tstrb\tr3, [r0, #7]\n",
                concat!("\tstrb\tr3, [r0, #7]\n", late!("r4", "r3", "6")),
            ),
        ],
    ),
    (
        "the fill with 10 skips a pixel where its remainder ends",
        &[(".L89:\n", 0, "\tadds\tr0, r0, #1\n", "\tadds\tr0, r0, #2\n")],
    ),
    (
        "a remainder of two of the fill with 10 run as one of three",
        &[(".L4:\n", 0, "\tbeq\t.L90\n", "\tbeq\t.L91\n")],
    ),
];

/// Mutants of `BLIT_CLANG`.  (`.LBB0_2` is the loop that inverts, `.LBB0_6` the one that
/// copies.)
const BLIT_CLANG_MUTANTS: &[Mutant] = &[
    (
        "the third copy of the loop that inverts does not",
        &[(
            ".LBB0_2:",
            0,
            "\tldrb\tr3, [r1, #2]\n\tmvns\tr3, r3\n",
            "\tldrb\tr3, [r1, #2]\n\tnop\n",
        )],
    ),
    (
        "the last copy of the loop that copies reads the byte before",
        &[(".LBB0_6:", 0, "\tldrb\tr3, [r1, #3]\n", "\tldrb\tr3, [r1, #2]\n")],
    ),
    (
        "the loop that copies reads on from three bytes further",
        &[(".LBB0_6:", 0, "\tadds\tr1, r1, #4\n", "\tadds\tr1, r1, #3\n")],
    ),
    (
        "the loop that inverts goes round once more",
        &[(".LBB0_2:", 0, "\tblo\t.LBB0_2\n", "\tbls\t.LBB0_2\n")],
    ),
    // (250 rounds counted in `ip`, which the function does not use)
    (
        "the loop that copies skips a byte after the thousandth",
        &[
            (
                "blit:",
                0,
                "\tcmp\tr2, #0\n",
                "\tpush\t{r4}\n\tmovs\tr4, #250\n\tmov\tip, r4\n\tpop\t{r4}\n\tcmp\tr2, #0\n",
            ),
            (
                ".LBB0_6:",
                0,
                "\tldrb\tr3, [r1]\n",
                "\tmov\tr3, ip\n\tsubs\tr3, #1\n\tmov\tip, r3\n\tbne\t1f\n\tadds\tr1, #1\n1:\n\tldrb\tr3, [r1]\n",
            ),
        ],
    ),
];

/// Mutants of `BLIT_GCC`.  (`.L4` is the loop that copies, `.L5` the one that inverts, `.L62`
/// to `.L67` the copies its remainder runs through.)
const BLIT_GCC_MUTANTS: &[Mutant] = &[
    (
        "the fourth copy of the loop that copies reads the byte before",
        &[(".L4:\n", 0, "\tldrb\tr3, [r1, #3]\n", "\tldrb\tr3, [r1, #2]\n")],
    ),
    (
        "a copy of the remainder of the loop that inverts does not",
        &[(".L64:\n", 0, "\tmvns\tr4, r3\n", "\tmovs\tr4, r3\n")],
    ),
    (
        "the loop that copies goes round once more",
        &[(".L4:\n", 0, "\tbhi\t.L4\n", "\tbhs\t.L4\n")],
    ),
    (
        "the loop that inverts reads on from seven bytes further",
        &[(".L5:\n", 0, "\tadds\tr1, r1, #8\n", "\tadds\tr1, r1, #7\n")],
    ),
    // (125 rounds counted in `ip`, which is free once it is copied to `r4`)
    (
        "the loop that copies skips a byte after the thousandth",
        &[
            (
                "blit:\n",
                0,
                "\tands\tr3, r4\n",
                "\tands\tr3, r4\n\tmovs\tr4, #125\n\tmov\tip, r4\n",
            ),
            (
                ".L4:\n",
                0,
                "\tadds\tr0, r0, #8\n",
                "\tadds\tr0, r0, #8\n\tmov\tr4, ip\n\tsubs\tr4, #1\n\tmov\tip, r4\n\tbne\t1f\n\tadds\tr1, #1\n1:\n",
            ),
        ],
    ),
];

/// The work budgets: those of the issue, one above them, and the default one.
const BUDGETS: [Option<u64>; 4] = [Some(45_000), Some(95_000), Some(200_000), None];

/// The directory of the corpus.
fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/unrolled_shapes")
}

/// `asm` with each of `changes` made: the `nth` occurrence of `from` after `label` replaced
/// by `to`.
fn mutated(asm: &str, changes: &[Change]) -> String {
    let mut s = asm.to_string();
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
        .join("unrolled_shapes")
        .join(test);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Assemble `asm` as `tag` in the directory of `test`; `None` when the toolchain is missing.
fn assemble(test: &str, tag: &str, asm: &str) -> Option<PathBuf> {
    let s = dir(test).join(format!("{tag}-{}.s", std::process::id()));
    let obj = s.with_extension("o");
    std::fs::write(&s, asm).unwrap();
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m0", "-mthumb", "-c", "-o"])
            .arg(&obj)
            .arg(&s),
        "arm-none-eabi-gcc",
    )?;
    Some(obj)
}

/// The verdict on `func` of `obj` against `src` with the work budget `work` (the default one
/// for `None`); with `issue`, as the issue ran it: merged regions only, five branches per
/// path.
fn check(obj: &Path, src: &Path, func: &str, work: Option<u64>, issue: bool) -> Status {
    let image = cverif::inputs::load(&minilib::read(obj), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts).expect("parse C");
    let mut opts = Options::default();
    // A work budget, not a time limit: the outcome must not depend on the machine.
    if let Some(work) = work {
        opts.work_limit = work;
    }
    opts.jobs = 1;
    if issue {
        opts.merge_only = true;
        opts.limits.max_depth = 5;
    }
    let r = verify(&prog, &image, &opts);
    let f = r.funcs.iter().find(|f| f.name == func).expect("function verified");
    f.status.clone()
}

/// How a run of `check` is named in a failure.
fn run_name(work: Option<u64>, issue: bool) -> String {
    format!(
        "{}, {}",
        work.map_or("default work limit".to_string(), |w| format!("work limit {w}")),
        if issue { "merged regions only" } else { "defaults" }
    )
}

/// The assembly `name` of the corpus.  (With the line ends of the repository: a checkout
/// that makes them CR LF, as Git for Windows does, would have no line that ends as the
/// labels and instructions `mutated` looks for do.)
fn fixture(name: &str) -> String {
    std::fs::read_to_string(corpus().join(name))
        .unwrap()
        .replace("\r\n", "\n")
}

/// `shape` is proved with every budget, both ways.
fn proved(test: &str, (c, s, func): Shape) {
    let asm = fixture(s);
    let Some(obj) = assemble(test, "orig", &asm) else {
        return;
    };
    let src = corpus().join(c);
    let mut bad = Vec::new();
    for issue in [true, false] {
        for work in BUDGETS {
            let st = check(&obj, &src, func, work, issue);
            if st != Status::Proved {
                bad.push(format!("{}: {} {}", run_name(work, issue), st.label(), st.detail()));
            }
        }
    }
    assert!(bad.is_empty(), "{s}:\n{}", bad.join("\n"));
}

/// No mutant of `shape` is proved with any of `budgets`, as the issue ran it or (`issue`
/// false) with the defaults.
fn not_proved(test: &str, (c, s, func): Shape, mutants: &[Mutant], budgets: &[Option<u64>], issue: bool) {
    let asm = fixture(s);
    let src = corpus().join(c);
    let mut bad = Vec::new();
    for (k, &(what, changes)) in mutants.iter().enumerate() {
        let Some(obj) = assemble(test, &format!("m{k}"), &mutated(&asm, changes)) else {
            return;
        };
        for &work in budgets {
            if check(&obj, &src, func, work, issue) == Status::Proved {
                bad.push(format!("{what}, {}: proved", run_name(work, issue)));
            }
        }
    }
    assert!(bad.is_empty(), "{s}:\n{}", bad.join("\n"));
}

#[test]
fn two_fills_by_gcc_are_proved_at_every_budget() {
    proved("stripe-gcc", STRIPE_GCC);
}

#[test]
fn mutants_of_two_fills_by_gcc_are_not_proved_at_the_budgets_of_the_issue() {
    not_proved(
        "stripe-gcc-mutants",
        STRIPE_GCC,
        STRIPE_GCC_MUTANTS,
        &BUDGETS[..3],
        true,
    );
}

#[test]
fn a_mutant_border_of_two_fills_by_gcc_is_not_proved() {
    let test = "stripe-gcc-border";
    not_proved(test, STRIPE_GCC, STRIPE_GCC_BORDER, &BUDGETS[..1], true);
    not_proved(test, STRIPE_GCC, STRIPE_GCC_BORDER, &BUDGETS[..1], false);
}

#[test]
fn mutants_of_two_fills_by_gcc_are_not_proved_at_the_default_budget() {
    not_proved(
        "stripe-gcc-mutants-default",
        STRIPE_GCC,
        &STRIPE_GCC_MUTANTS[..STRIPE_GCC_FIRST],
        &BUDGETS[3..],
        true,
    );
}

#[test]
fn mutants_of_two_fills_by_gcc_are_not_proved_with_the_defaults() {
    not_proved(
        "stripe-gcc-mutants-plain",
        STRIPE_GCC,
        STRIPE_GCC_MUTANTS,
        &BUDGETS[1..2],
        false,
    );
}

/// No mutant of `shape` is proved: as the issue ran it with every budget, and with the
/// defaults with one.
fn none_proved(test: &str, shape: Shape, mutants: &[Mutant]) {
    not_proved(test, shape, mutants, &BUDGETS, true);
    not_proved(test, shape, mutants, &BUDGETS[1..2], false);
}

#[test]
fn two_fills_in_a_row_by_clang_are_proved_at_every_budget() {
    proved("bands-clang", BANDS_CLANG);
}

#[test]
fn mutants_of_two_fills_in_a_row_by_clang_are_not_proved() {
    none_proved("bands-clang-mutants", BANDS_CLANG, BANDS_CLANG_MUTANTS);
}

#[test]
fn three_fills_by_clang_are_proved_at_every_budget() {
    proved("shade-clang", SHADE_CLANG);
}

#[test]
fn mutants_of_three_fills_by_clang_are_not_proved() {
    none_proved("shade-clang-mutants", SHADE_CLANG, SHADE_CLANG_MUTANTS);
}

#[test]
fn three_fills_by_gcc_are_proved_at_every_budget() {
    proved("shade-gcc", SHADE_GCC);
}

#[test]
fn mutants_of_three_fills_by_gcc_are_not_proved() {
    none_proved("shade-gcc-mutants", SHADE_GCC, SHADE_GCC_MUTANTS);
}

#[test]
fn three_fills_one_by_its_own_pointer_by_gcc_are_proved_at_every_budget() {
    proved("shade-own-gcc", SHADE_OWN_GCC);
}

#[test]
fn mutant_values_of_three_fills_one_by_its_own_pointer_are_not_proved() {
    none_proved("shade-own-gcc-values", SHADE_OWN_GCC, SHADE_OWN_GCC_VALUES);
}

#[test]
fn mutant_rounds_of_three_fills_one_by_its_own_pointer_are_not_proved() {
    none_proved("shade-own-gcc-rounds", SHADE_OWN_GCC, SHADE_OWN_GCC_ROUNDS);
}

#[test]
fn two_copies_by_clang_are_proved_at_every_budget() {
    proved("blit-clang", BLIT_CLANG);
}

#[test]
fn mutants_of_two_copies_by_clang_are_not_proved() {
    none_proved("blit-clang-mutants", BLIT_CLANG, BLIT_CLANG_MUTANTS);
}

#[test]
fn two_copies_by_gcc_are_proved_at_every_budget() {
    proved("blit-gcc", BLIT_GCC);
}

#[test]
fn mutants_of_two_copies_by_gcc_are_not_proved() {
    none_proved("blit-gcc-mutants", BLIT_GCC, BLIT_GCC_MUTANTS);
}
