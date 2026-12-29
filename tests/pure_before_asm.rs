//! A pure library call the binary leaves out, before an assembly statement (issue #265).
//!
//! GCC computes `strlen(s) != 0` as `s[0] != 0` and makes no call.  The source's call is
//! then an event the binary does not make, which is passed over where the binary's next
//! event is found to be the source's next one after it.  That was done where the binary's
//! next event is a call or a return, and not where it is an assembly statement: a function
//! that tests a name's length and then enters a critical section (`mrs primask`, `cpsid i`)
//! was a MISMATCH, "binary executes `mrs primask` where the source is calling strlen".
//! BitBox02's `sd_erase_file_in_subdir` is one where its callees are followed: `_mount`
//! reaches ASF4's `atomic_enter_critical` through code with a source, so that the first
//! thing compared after the test is that function's `mrs primask`.
//!
//! The corpus is `tests/corpus/pure_before_asm`.  The tests need the ARM compiler and are
//! skipped without it.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: &[&str] = &[
    "arm-none-eabi-gcc",
    "-mcpu=cortex-m4",
    "-mthumb",
    "-Os",
    "-g",
    "-std=c11",
];

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/pure_before_asm/crit.c")
}

/// `crit.c` built as the variant `define` names (none: the plain source), linked with the
/// code of `strlen` as a firmware is: the call has the library's meaning where it reaches
/// that code.  None, after a `skipping` line, where the compiler is absent.
fn build(define: Option<&str>) -> Option<Image> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("pure_before_asm");
    std::fs::create_dir_all(&dir).unwrap();
    let tag = define.unwrap_or("plain");
    let obj = dir.join(format!("crit-{tag}.o"));
    let mut cmd = Command::new(GCC[0]);
    cmd.args(&GCC[1..]);
    if let Some(d) = define {
        cmd.arg(format!("-D{d}"));
    }
    cmd.arg("-c").arg(source()).arg("-o").arg(&obj);
    toolchain::compile_or_skip(&mut cmd, tag)?;
    Some(Image::from_elf(&minilib::read(&obj)).expect("load ELF"))
}

/// The image against the plain source: with calls compared as calls where they can be,
/// and with every callee followed (`--no-modular`), which is where a statement in a
/// callee is the first thing the binary does after the test.
fn check(image: &Image) -> [Report; 2] {
    let copts = cverif::c::Options::for_image(image);
    let prog = cverif::c::parse_files(&[source()], &copts).expect("parse C");
    [true, false].map(|modular| {
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.modular = modular;
        verify(&prog, image, &opts)
    })
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no result for {name}"))
}

/// Every function of `names` is proved, either way.
#[track_caller]
fn expect_proved(reports: &[Report; 2], names: &[&str]) {
    for (r, how) in reports.iter().zip(["calls compared", "callees followed"]) {
        for name in names {
            assert_eq!(func(r, name).status, Status::Proved, "{name} ({how})");
        }
    }
}

/// `name` differs, either way: the reasons given.
#[track_caller]
fn expect_differs(reports: &[Report; 2], name: &str) -> [String; 2] {
    [0, 1].map(|i| match &func(&reports[i], name).status {
        Status::Mismatch(why) => why.clone(),
        other => panic!("{name} ({}): {other:?}", ["calls compared", "callees followed"][i]),
    })
}

const ALL: &[&str] = &[
    "taken", "held", "erased", "synced", "raised", "both", "masked", "measured", "sampled", "logged", "counted",
];

/// The binary GCC makes of the plain source does what it says: the length tested without
/// a call, then the critical section (inline, and in a callee), a barrier, an atomic
/// store, a supervisor call, a register written with what the test gave, a volatile read
/// and then a statement.
#[test]
fn a_length_tested_without_a_call_before_a_statement_is_proved() {
    let Some(image) = build(None) else { return };
    expect_proved(&check(&image), ALL);
}

/// A binary that makes no critical section, no barrier, or a plain store for the atomic
/// one, differs.
#[test]
fn a_binary_without_the_statement_differs() {
    let Some(image) = build(Some("NO_SECTION")) else {
        return;
    };
    let r = check(&image);
    for name in ["taken", "erased"] {
        for why in expect_differs(&r, name) {
            assert!(why.contains("mrs primask"), "{name}: {why}");
        }
    }
    for name in ["synced", "raised"] {
        for why in expect_differs(&r, name) {
            assert!(why.contains("dmb"), "{name}: {why}");
        }
    }
    expect_proved(&r, &["both", "masked", "measured", "sampled", "logged", "counted"]);
}

/// A binary that tests another character than the first differs, and what is said to
/// differ is not the call it may leave out but what the source does after it: nothing, on
/// the path where the string is empty.
#[test]
fn a_binary_that_tests_another_character_differs() {
    let Some(image) = build(Some("OTHER_BYTE")) else {
        return;
    };
    let r = check(&image);
    for name in ["taken", "erased", "both"] {
        for why in expect_differs(&r, name) {
            assert!(
                why.contains("which the source does not do at this point (after calling strlen,"),
                "{name}: {why}"
            );
        }
    }
    expect_proved(
        &r,
        &[
            "held", "synced", "raised", "masked", "measured", "sampled", "logged", "counted",
        ],
    );
}

/// A binary that enters the critical section before the test, calls the function that
/// makes it before the test, or turns the interrupts off before the volatile read the
/// source makes first, differs.
#[test]
fn a_binary_that_executes_the_statement_first_differs() {
    let Some(image) = build(Some("SECTION_FIRST")) else {
        return;
    };
    let r = check(&image);
    for name in ["taken", "erased"] {
        expect_differs(&r, name);
    }
    for why in expect_differs(&r, "sampled") {
        assert!(why.contains("volatile"), "{why}");
    }
    expect_proved(
        &r,
        &[
            "held", "synced", "raised", "both", "masked", "measured", "logged", "counted",
        ],
    );
}

/// The call left out has no result in the binary: one that writes or returns what the
/// test of the first character gives, where the source uses the length, differs for a
/// length the standard allows.
#[test]
fn a_binary_that_takes_the_test_for_the_length_differs() {
    let Some(image) = build(Some("WRONG_VALUE")) else {
        return;
    };
    let r = check(&image);
    for why in expect_differs(&r, "masked") {
        assert!(why.contains("value written by `msr basepri`"), "{why}");
    }
    for why in expect_differs(&r, "measured") {
        assert!(why.contains("return value"), "{why}");
    }
}

/// Only a call of a pure library function is left out: a binary without the source's call
/// of another function differs, and the call is what the source is said to be doing.
#[test]
fn a_call_that_is_not_pure_is_not_left_out() {
    let Some(image) = build(Some("NO_CALL")) else {
        return;
    };
    let r = check(&image);
    for why in expect_differs(&r, "logged") {
        assert_eq!(why, "binary executes `cpsid i` where the source is calling other");
    }
}

/// A barrier the source does not ask for is still passed over where the binary makes the
/// call that follows: it is not taken for the source's barrier after the call, the call
/// left out.
#[test]
fn a_barrier_of_the_binary_before_a_call_it_makes_is_passed_over() {
    let Some(image) = build(Some("OWN_BARRIER")) else {
        return;
    };
    expect_proved(&check(&image), ALL);
}
