//! Cut points at joins: functions whose paths multiply at conditionals that merging cannot
//! join (a call on a side, a callee the source follows) are proved segment by segment, cut
//! where their paths meet again (`verify::loops::joins`).  `tests/corpus/joins.c` holds the
//! shapes, verified for the firmware profiles with the cuts and without; mutants that differ
//! on one combination of conditionals only must not be proved.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Tc {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const GCC_M0PLUS: Tc = Tc {
    name: "gcc-m0plus",
    cc: "arm-none-eabi-gcc",
    flags: &[
        "-fomit-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mno-unaligned-access",
        "-fno-jump-tables",
    ],
};

const GCC_M4: Tc = Tc {
    name: "gcc-m4",
    cc: "arm-none-eabi-gcc",
    flags: &["-mcpu=cortex-m4", "-mthumb"],
};

const CLANG_M0PLUS_ROPI: Tc = Tc {
    name: "clang-m0plus-ropi",
    cc: "clang",
    flags: &[
        "--target=armv6m-none-eabi",
        "-fomit-frame-pointer",
        "-momit-leaf-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mno-unaligned-access",
        "-fropi",
        "-fno-jump-tables",
    ],
};

const TCS: &[Tc] = &[GCC_M0PLUS, GCC_M4, CLANG_M0PLUS_ROPI];

const LEVELS: &[&str] = &["-Os", "-O2"];

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/joins.c")
}

/// joins.c compiled with `-DMUTANT=n` (built under a name of its own and renamed: tests run
/// in parallel).
fn build(tc: &Tc, level: &str, mutant: u32) -> Option<PathBuf> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("joins");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{}{level}-m{mutant}.o", tc.name));
    let part = dir.join(format!(
        "{}{level}-m{mutant}-{}-{}.part.o",
        tc.name,
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    toolchain::run_or_skip(
        Command::new(tc.cc)
            .args(tc.flags)
            .args(["-ffreestanding", "-c", level])
            .arg(format!("-DMUTANT={mutant}"))
            .arg(source())
            .arg("-o")
            .arg(&part),
        tc.name,
    )?;
    std::fs::rename(&part, &out).unwrap();
    Some(out)
}

/// `only`: the functions to verify (all when empty).
fn check(obj: &Path, joins: bool, only: &[&str]) -> Report {
    let image = cverif::inputs::load(&std::fs::read(obj).unwrap(), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[source()], &copts).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.jobs = 2;
        built.work_limit = 30_000;
        built.joins = joins;
        built.only = only.iter().map(|n| n.to_string()).collect();
        built
    };
    verify(&prog, &image, &opts)
}

fn func<'a>(r: &'a Report, name: &str) -> &'a cverif::verify::FuncReport {
    r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} not verified"))
}

const FUNCS: &[&str] = &["steps", "em_label", "classify", "fmt_loop", "fmt_digits", "fill"];

/// What every profile proves; the loop is proved where the pairing finds a relation at every
/// cut point (not yet for every compiler).
const EVERYWHERE: &[&str] = &["steps", "em_label", "classify"];

/// The build where the loop is proved with the cuts only (the other builds leave it bounded):
/// where it is built (a runner with clang only does not have it), it must be.
const LOOP_PROVED: (&str, &str) = ("gcc-m0plus", "-Os");

/// Functions proved only in some builds, and those builds: the digit loops of `fmt_digits`
/// are only reached by paths that pass a `%`, its flags and a digit, which the pairing
/// drives the source to on purpose; `fill` counts words down where the binary compares an
/// end pointer, which the relation keeps with a bound on the count.
const PROVED_IN: &[(&str, &[(&str, &str)])] = &[
    ("fmt_digits", &[("gcc-m4", "-Os")]),
    (
        "fill",
        &[
            ("gcc-m0plus", "-Os"),
            ("gcc-m0plus", "-O2"),
            ("gcc-m4", "-Os"),
            ("gcc-m4", "-O2"),
            ("clang-m0plus-ropi", "-Os"),
        ],
    ),
];

/// Every shape is proved with the cuts; without them the budget runs out on some.
#[test]
fn joined_paths_are_proved() {
    let mut ran = 0;
    let mut bounded_without = 0;
    let mut loop_build = false;
    let mut loop_only_with_cuts = 0;
    for tc in TCS {
        for level in LEVELS {
            let Some(obj) = build(tc, level, 0) else {
                eprintln!("skipping: {} {level} cannot build", tc.name);
                continue;
            };
            ran += 1;
            loop_build |= (tc.name, *level) == LOOP_PROVED;
            let with = check(&obj, true, &[]);
            let without = check(&obj, false, &[]);
            eprintln!("{} {level}:", tc.name);
            for name in FUNCS {
                let (a, b) = (func(&with, name), func(&without, name));
                eprintln!(
                    "  {:10} {:8} {:4} paths {:6} work | without cuts {:8} {:5} paths {:6} work",
                    name,
                    a.status.label(),
                    a.paths,
                    a.work,
                    b.status.label(),
                    b.paths,
                    b.work
                );
                assert!(
                    matches!(a.status, Status::Proved)
                        || (!EVERYWHERE.contains(name) && matches!(a.status, Status::Bounded(_))),
                    "{} {level}: {name} is {:?}",
                    tc.name,
                    a.status
                );
                let must = PROVED_IN
                    .iter()
                    .any(|(f, builds)| f == name && builds.contains(&(tc.name, *level)));
                assert!(
                    !must || matches!(a.status, Status::Proved),
                    "{} {level}: {name} is {:?}",
                    tc.name,
                    a.status
                );
                if *name == "fmt_loop" && matches!((&a.status, &b.status), (Status::Proved, Status::Bounded(_))) {
                    loop_only_with_cuts += 1;
                }
                assert!(
                    matches!(b.status, Status::Proved | Status::Bounded(_)),
                    "{} {level}: {name} without cuts is {:?}",
                    tc.name,
                    b.status
                );
                bounded_without += usize::from(matches!(b.status, Status::Bounded(_)));
            }
        }
    }
    if ran == 0 {
        eprintln!("skipping: no ARM toolchain");
        return;
    }
    assert!(bounded_without >= ran, "the shapes are within the budget path by path");
    assert!(!loop_build || loop_only_with_cuts > 0, "the loop is proved nowhere");
}

/// A binary that differs from the source on one combination of conditionals is not proved:
/// the segment the difference is in fails, and the difference itself is reported only where
/// the exploration path by path reaches it.  (One test per build, so that they run in parallel.)
fn cuts_do_not_hide_differences(tc: &Tc, level: &str) {
    let changed = [
        (1, "steps"),
        (2, "em_label"),
        (3, "classify"),
        (4, "fmt_loop"),
        (5, "steps"),
        (6, "fmt_digits"),
        (7, "fill"),
        (8, "fill"),
    ];
    for (mutant, name) in changed {
        let Some(obj) = build(tc, level, mutant) else {
            eprintln!("skipping: {} {level} cannot build", tc.name);
            continue;
        };
        // (The functions looked at below only: the changed one and those proved everywhere.)
        let mut only = EVERYWHERE.to_vec();
        if !only.contains(&name) {
            only.push(name);
        }
        let r = check(&obj, true, &only);
        for f in &r.funcs {
            if f.name == name {
                eprintln!("{} {level} mutant {mutant}: {name} is {:?}", tc.name, f.status);
                assert!(
                    matches!(f.status, Status::Mismatch(_) | Status::Bounded(_)),
                    "{} {level} mutant {mutant}: {name} is {:?}",
                    tc.name,
                    f.status
                );
            } else if EVERYWHERE.contains(&f.name.as_str()) {
                assert!(
                    matches!(f.status, Status::Proved),
                    "{} {level} mutant {mutant}: {} is {:?}",
                    tc.name,
                    f.name,
                    f.status
                );
            }
        }
    }
}

#[test]
fn cuts_do_not_hide_differences_gcc_m0plus_os() {
    cuts_do_not_hide_differences(&GCC_M0PLUS, "-Os");
}

#[test]
fn cuts_do_not_hide_differences_gcc_m0plus_o2() {
    cuts_do_not_hide_differences(&GCC_M0PLUS, "-O2");
}

#[test]
fn cuts_do_not_hide_differences_gcc_m4_os() {
    cuts_do_not_hide_differences(&GCC_M4, "-Os");
}

#[test]
fn cuts_do_not_hide_differences_gcc_m4_o2() {
    cuts_do_not_hide_differences(&GCC_M4, "-O2");
}

#[test]
fn cuts_do_not_hide_differences_clang_m0plus_ropi_os() {
    cuts_do_not_hide_differences(&CLANG_M0PLUS_ROPI, "-Os");
}

#[test]
fn cuts_do_not_hide_differences_clang_m0plus_ropi_o2() {
    cuts_do_not_hide_differences(&CLANG_M0PLUS_ROPI, "-O2");
}
