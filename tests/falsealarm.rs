//! Correct compiler output that used to be reported as a difference: library calls a hosted
//! compiler expands, orders of evaluation the language leaves open, members of one structure
//! type, built-ins.  Each comes with a wrong binary that must still be rejected.
//!
//! Needs `arm-none-eabi-gcc` (and uses clang when it can target ARMv6-M); skipped without.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::c::exec::Aliasing;
use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

fn have(cc: &Cc) -> bool {
    toolchain::available(cc.name, cc.flags, cc.name)
}

struct Cc {
    name: &'static str,
    flags: &'static [&'static str],
}

const GCC: Cc = Cc {
    name: "arm-none-eabi-gcc",
    flags: &["-mthumb", "-mcpu=cortex-m0plus"],
};
const GCC_M3: Cc = Cc {
    name: "arm-none-eabi-gcc",
    flags: &["-mthumb", "-mcpu=cortex-m3"],
};
/// The flags of a production build with clang.
const CLANG: Cc = Cc {
    name: "clang",
    flags: &[
        "--target=armv6m-none-eabi",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-fomit-frame-pointer",
        "-mno-unaligned-access",
        "-fropi",
        "-fno-jump-tables",
    ],
};

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/falsealarm")
        .join(name)
}

/// Compile under a name of its own, so that tests running at the same time share nothing.
fn build(cc: &Cc, src: &Path, flags: &[&str]) -> Image {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("falsealarm");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!(
        "{}-{}.o",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    let out = cc_cache::output(
        Command::new(cc.name)
            .args(cc.flags)
            .args(["-std=gnu11", "-w", "-c"])
            .args(flags)
            .arg(src)
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    image
}

fn check(image: &Image, src: &Path, aliasing: Aliasing) -> Report {
    let srcs = [src.to_path_buf()];
    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.work_limit = 30_000;
        built.jobs = 2;
        built.aliasing = aliasing;
        built
    };
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    let mut r = verify(&prog, image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {:?} {}: {}\n", f.status, f.name, f.status.detail()))
        .collect()
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no {name}"))
        .status
}

/// Functions whose binary is right only under the compilers' aliasing rule beyond ISO C's
/// effective types, which is not assumed: not_sure (proved under that rule, not under ISO C
/// alone), unless the build is known to have that rule on (GCC at `-O2`/`-Os`, as recorded),
/// where it is proved and says so.
/// - `later_member` (`paths.c`): the store to `g_pks.v` may, under ISO C alone, change `p->b`,
///   which the binary reads once (see `members_are_not_apart_by_the_standard_alone`).
/// - `members` (`paths.c`): the store to `g_pks.c` may, under ISO C alone, change `p->v`,
///   which clang reads after it.
const BEYOND_ISO: &[(&str, &str)] = &[("paths.c", "members"), ("paths.c", "later_member")];

const NOT_SURE_BEYOND_ISO: &str = "not_sure: proved where accesses through incompatible types never meet (the \
     compilers' aliasing rule beyond ISO C's effective types), but where only ISO C's effective-type rules hold: ";

/// The verdict of a function proved only under the compilers' aliasing rule beyond ISO C.
fn beyond_iso(status: &Status) -> bool {
    matches!(status, Status::Inconclusive(d) if d.starts_with(NOT_SURE_BEYOND_ISO))
}

/// Every function of `file` is proved for every compiler and level, and each mutant (the
/// binary built with `-DMUTANT=n`, the source read without) is a mismatch of `victim` alone.
fn all_proved_and_mutants_rejected(file: &str, mutants: &[(u32, &str)], extra: &[&str]) {
    let src = corpus(file);
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        for opt in ["-Os", "-O2", "-O0"] {
            let flags = [&[opt][..], extra].concat();
            let r = check(&build(cc, &src, &flags), &src, Aliasing::Compiler);
            for f in &r.funcs {
                if BEYOND_ISO.contains(&(file, f.name.as_str())) && beyond_iso(&f.status) {
                    continue;
                }
                assert_eq!(
                    f.status,
                    Status::Proved,
                    "{} {opt}: {}\n{}",
                    cc.name,
                    f.name,
                    describe(&r)
                );
            }
            for &(n, victim) in mutants {
                let d = format!("-DMUTANT={n}");
                let r = check(
                    &build(cc, &src, &[&flags[..], &[&d]].concat()),
                    &src,
                    Aliasing::Compiler,
                );
                assert!(
                    matches!(status(&r, victim), Status::Mismatch(_)),
                    "{} {opt} mutant {n}: {victim}\n{}",
                    cc.name,
                    describe(&r)
                );
                for f in r.funcs.iter().filter(|f| f.name != victim) {
                    if BEYOND_ISO.contains(&(file, f.name.as_str())) && beyond_iso(&f.status) {
                        continue;
                    }
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{} {opt} mutant {n}: {}\n{}",
                        cc.name,
                        f.name,
                        describe(&r)
                    );
                }
            }
        }
    }
}

#[test]
fn library_calls_a_hosted_compiler_expands() {
    all_proved_and_mutants_rejected(
        "hosted.c",
        &[(1, "digit"), (2, "one_byte"), (3, "in_string"), (4, "in_string_found")],
        &[],
    );
}

#[test]
fn orders_the_language_leaves_open() {
    all_proved_and_mutants_rejected(
        "order.c",
        &[
            (1, "or_call"),
            (2, "sequenced"),
            (3, "both"),
            (4, "comma"),
            (5, "store_call"),
            (6, "store_calls"),
        ],
        &[],
    );
}

#[test]
fn compare_calls_in_operand_order_before_following_them() {
    if !have(&GCC_M3) {
        return;
    }
    let src = corpus("call_pair.c");
    for mutant in 0..=2 {
        let image = build(&GCC_M3, &src, &["-Os", &format!("-DMUTANT={mutant}")]);
        let report = check(&image, &src, Aliasing::Compiler);
        for (name, changed) in [("observe", 1), ("ordered", 2)] {
            let result = status(&report, name);
            if mutant == changed {
                assert!(matches!(result, Status::Mismatch(_)), "{}", describe(&report));
            } else {
                assert_eq!(*result, Status::Proved, "{}", describe(&report));
            }
        }
    }
}

#[test]
fn aligned_copy_needs_a_guarantee_from_all_callers() {
    if !have(&GCC_M3) {
        return;
    }
    let src = corpus("copy_alignment.c");
    for mutant in 0..=2 {
        let image = build(&GCC_M3, &src, &["-Os", &format!("-DMUTANT={mutant}")]);
        let r = check(&image, &src, Aliasing::Compiler);
        let send = r.funcs.iter().find(|f| f.name == "send").unwrap();
        if mutant == 1 {
            assert!(matches!(send.status, Status::Mismatch(_)), "{}", describe(&r));
        } else {
            assert_eq!(send.status, Status::Proved, "{}", describe(&r));
            assert!(
                send.given
                    .as_deref()
                    .is_some_and(|s| s.contains("b aligned to 4 bytes")),
                "{send:?}"
            );
        }
        if mutant == 2 {
            assert!(
                matches!(status(&r, "unknown"), Status::Mismatch(s) if s.contains("binary traps")),
                "{}",
                describe(&r)
            );
        } else {
            assert_eq!(*status(&r, "unknown"), Status::Proved, "{}", describe(&r));
        }
    }
}

#[test]
fn postfix_increment_and_limit_load() {
    all_proved_and_mutants_rejected("postfix.c", &[(1, "advance"), (2, "ordered_advance")], &[]);
}

/// Issue #190, reduced from nanopb's `pb_encode`: a function the source calls in each
/// round of a loop has a local that it lends to callees.  The binary keeps one place for
/// it, which holds what those callees wrote after the function has returned; the local is
/// dead then (C11 6.2.4p2), and the next element of the list, read through a pointer of
/// unknown target, is not in it.  (The binary was reported to call another function than
/// the source, or to call through another pointer.)
///
/// Mutants: a binary that follows another member of the list is a mismatch; and so is one
/// that keeps a member of a local that lives now, in the place a dead one had (GCC and
/// clang give `b` the place of `a`), across a store through a pointer obtained since:
/// what holds of the dead local says nothing of the live one.
#[test]
fn a_dead_local_is_not_where_a_pointer_points() {
    let src = corpus("dead_local.c");
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        for opt in ["-Os", "-O2", "-O0"] {
            let r = check(&build(cc, &src, &[opt]), &src, Aliasing::Compiler);
            for f in &r.funcs {
                assert_eq!(
                    f.status,
                    Status::Proved,
                    "{} {opt}: {}\n{}",
                    cc.name,
                    f.name,
                    describe(&r)
                );
            }
            // (Where the compiler expands `encode_ext` in `encode`, that is the function.)
            let list = if opt == "-O0" { "encode_ext" } else { "encode" };
            for (n, victim) in [(1, list), (2, "reused")] {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src, Aliasing::Compiler);
                assert!(
                    matches!(status(&r, victim), Status::Mismatch(_)),
                    "{} {opt} mutant {n}: {victim}\n{}",
                    cc.name,
                    describe(&r)
                );
                for f in r.funcs.iter().filter(|f| f.name != victim) {
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{} {opt} mutant {n}: {}\n{}",
                        cc.name,
                        f.name,
                        describe(&r)
                    );
                }
            }
        }
    }
}

#[test]
fn members_of_one_structure_type_and_builtins() {
    all_proved_and_mutants_rejected("paths.c", &[(1, "members"), (2, "parity"), (3, "sign_bits")], &[]);
}

/// The members are told apart by the compilers' rule only: without it the binary, which
/// reads the member once, is not what the source says.  The build records GCC at `-Os`
/// (the test builds record their options, see `support/cc_cache.rs`), where GCC's strict
/// aliasing is on: under that rule, a fact of the build, it is proved and says so.  Never
/// by the standard alone, nor where the build turns the rule off or records nothing.
///
/// (`later_member` reads `p->b` around a store to `g_pks.v`, which a `*p` that begins one
/// byte into `g_pks` overlaps.  `members` reads `p->v` around a store to `g_pks.b`: the
/// member lies five bytes past `p`, so that it is past `g_pks.b` wherever in `g_pks` the
/// pointer points, and pointer arithmetic alone tells the two apart.)
#[test]
fn members_are_not_apart_by_the_standard_alone() {
    use cverif::verify::GCC_ALIASING;
    let src = corpus("paths.c");
    if !have(&GCC) {
        return;
    }
    let image = build(&GCC, &src, &["-Os"]);
    for aliasing in [Aliasing::Standard, Aliasing::Off] {
        let r = check(&image, &src, aliasing);
        assert!(
            matches!(status(&r, "later_member"), Status::Mismatch(_)),
            "{}",
            describe(&r)
        );
        assert_eq!(*status(&r, "members"), Status::Proved, "{}", describe(&r));
    }
    let r = check(&image, &src, Aliasing::Compiler);
    let f = r.funcs.iter().find(|f| f.name == "later_member").unwrap();
    assert_eq!(f.status, Status::Proved, "{}", describe(&r));
    assert!(f.assumes.iter().any(|a| a == GCC_ALIASING), "{:?}", f.assumes);
    // GCC built it with -fno-strict-aliasing (recorded): the standard's rules alone.
    let r = check(
        &build(&GCC, &src, &["-Os", "-fno-strict-aliasing"]),
        &src,
        Aliasing::Compiler,
    );
    assert_eq!(*status(&r, "later_member"), Status::Proved, "{}", describe(&r));
    // The options not recorded (`-g0`): the compilers' rule is not assumed, so the verdict
    // is not_sure (proved under it, not under ISO C's effective types alone), never proved.
    let r = check(&build(&GCC, &src, &["-Os", "-g0"]), &src, Aliasing::Compiler);
    let f = r.funcs.iter().find(|f| f.name == "later_member").unwrap();
    assert!(
        matches!(&f.status, Status::Inconclusive(d) if d.starts_with("not_sure: ")),
        "{:?}",
        f.status
    );
    assert!(!f.assumes.iter().any(|a| a.contains("aliasing")), "{:?}", f.assumes);
}

#[test]
fn undeclared_functions() {
    all_proved_and_mutants_rejected("misc.c", &[(1, "implicit")], &["-std=gnu89"]);
}

/// Where GCC makes `through_again` a call of `through`, that function's code is followed.
/// (The path on which the pointer is `through` itself recurses without end, so that the
/// verdict is "no difference up to the call depth limit" rather than a proof.)
#[test]
fn a_function_folded_into_a_call_of_its_twin() {
    let src = corpus("folded.c");
    if !have(&GCC) {
        return;
    }
    for opt in ["-Os", "-O2"] {
        let r = check(&build(&GCC, &src, &[opt]), &src, Aliasing::Compiler);
        assert_eq!(*status(&r, "through"), Status::Proved, "{opt}\n{}", describe(&r));
        let s = status(&r, "through_again");
        assert!(
            *s == Status::Proved || matches!(s, Status::Bounded(w) if w.contains("call depth")),
            "{opt}\n{}",
            describe(&r)
        );
        let r = check(&build(&GCC, &src, &[opt, "-DMUTANT=1"]), &src, Aliasing::Compiler);
        assert!(
            matches!(status(&r, "through_again"), Status::Mismatch(_)),
            "{opt}\n{}",
            describe(&r)
        );
    }
}
