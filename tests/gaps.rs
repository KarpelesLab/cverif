//! Functions that used to end without a verdict: goals the prover gave up on at any budget,
//! and source shapes the model refused.  Own reproducers of what MicroPython has.
//!
//! Needs `arm-none-eabi-gcc`; skipped without it.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const GCC: &str = "arm-none-eabi-gcc";

fn have_gcc() -> bool {
    Command::new(GCC)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/gaps")
        .join(name)
}

/// Compile under a name of its own, so that tests running at the same time share nothing.
fn build(src: &Path, flags: &[&str]) -> Image {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gaps");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!(
        "{}-{}.o",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    let out = cc_cache::output(
        Command::new(GCC)
            .args(["-mthumb", "-ffreestanding", "-c"])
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

fn check(image: &Image, src: &Path) -> Report {
    check_limit(image, src, 30_000)
}

fn check_limit(image: &Image, src: &Path, work_limit: u64) -> Report {
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &cverif::c::Options::for_image(image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.work_limit = work_limit;
        built.jobs = 2;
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

#[test]
fn sign_masks_and_complements_in_sums() {
    if !have_gcc() {
        return;
    }
    let src = corpus("arith.c");
    for flags in [
        ["-mcpu=cortex-m3", "-Os"],
        ["-mcpu=cortex-m3", "-O2"],
        ["-mcpu=cortex-m0plus", "-Os"],
    ] {
        let r = check(&build(&src, &flags), &src);
        for f in ["floor_div", "not_in_sum", "gather"] {
            assert_eq!(*status(&r, f), Status::Proved, "{flags:?}: {f}\n{}", describe(&r));
        }
        for (mutant, f) in [(1, "floor_div"), (2, "floor_div"), (3, "not_in_sum"), (4, "gather")] {
            let m = format!("-DMUTANT={mutant}");
            let r = check(&build(&src, &[flags[0], flags[1], &m]), &src);
            assert!(
                matches!(status(&r, f), Status::Mismatch(_)),
                "{flags:?} mutant {mutant}: {f}\n{}",
                describe(&r)
            );
        }
    }
}

/// A static function the binary only has as `f.isra.0` or `f.constprop.0` is verified
/// against that clone, with the parameter the clone is not handed left out.
#[test]
fn clones_with_a_parameter_removed() {
    if !have_gcc() {
        return;
    }
    let src = corpus("clones.c");
    let flags = ["-mcpu=cortex-m3", "-O2"];
    let image = build(&src, &flags);
    let r = check(&image, &src);
    let mut seen = 0;
    for f in ["walk", "scale"] {
        // (Whether a clone is made is the compiler's choice: nothing to check without one.)
        let cloned = image.symbols.iter().any(|s| s.name.starts_with(&format!("{f}.")));
        if !cloned {
            continue;
        }
        seen += 1;
        assert_eq!(*status(&r, f), Status::Proved, "{f}\n{}", describe(&r));
        let given = r
            .funcs
            .iter()
            .find(|x| x.name == f)
            .unwrap()
            .given
            .clone()
            .unwrap_or_default();
        assert!(given.contains(&format!("as {f}.")), "{f}: {given}");
    }
    for f in ["use_a", "use_b", "through"] {
        assert_eq!(*status(&r, f), Status::Proved, "{f}\n{}", describe(&r));
    }
    let m3 = check(&build(&src, &[flags[0], flags[1], "-DMUTANT=3"]), &src);
    // (Not a mismatch: a difference in code that involves a function without an address is
    // reported as that.)
    assert!(
        matches!(status(&m3, "through"), Status::Mismatch(_) | Status::Unsupported(_)),
        "{}",
        describe(&m3)
    );
    // A clone that is not the function is the function under no interface.
    for (mutant, f) in [(1, "walk"), (2, "scale")] {
        let m = format!("-DMUTANT={mutant}");
        let image = build(&src, &[flags[0], flags[1], &m]);
        let r = check(&image, &src);
        // (It has no verdict of its own then.)
        assert!(
            r.funcs.iter().all(|x| x.name != f),
            "mutant {mutant}: {f}\n{}",
            describe(&r)
        );
        // Their callers follow the clone's code, and see the difference.
        assert!(
            ["use_a", "use_b"]
                .iter()
                .all(|c| matches!(status(&r, c), Status::Mismatch(_))),
            "mutant {mutant}\n{}",
            describe(&r)
        );
    }
    eprintln!("clones.c: {seen} clones verified");
}

/// The trials that settle which clones are the function under some interface run on the
/// worker threads, each with every clone still bound: what they find, and with it every
/// verdict, is the same on one thread and on several, and with a run deadline that is far
/// away.  A run deadline that leaves the trials no time rules no clone out: each is kept
/// for the main queue, which has no time to start it either, and says so.
#[test]
fn clone_trials_do_not_depend_on_threads_or_on_a_far_deadline() {
    if !have_gcc() {
        return;
    }
    let src = corpus("clones.c");
    let prog_of = |image: &Image| {
        cverif::c::parse_files(std::slice::from_ref(&src), &cverif::c::Options::for_image(image)).expect("parse C")
    };
    let run = |image: &Image, jobs: usize, deadline: Option<std::time::Instant>| {
        let mut opts = Options::default();
        opts.work_limit = 30_000;
        opts.jobs = jobs;
        opts.deadline = deadline;
        let mut r = verify(&prog_of(image), image, &opts);
        r.funcs.retain(|f| f.library.is_none());
        r
    };
    let text = |r: &Report| -> String {
        (r.funcs.iter())
            .map(|f| {
                format!(
                    "{:?} {} {} paths given {:?} modulo {:?}\n",
                    f.status, f.name, f.paths, f.given, f.modulo
                )
            })
            .collect()
    };
    let mut clones = 0;
    for mutant in 0..3 {
        let m = format!("-DMUTANT={mutant}");
        let image = build(&src, &["-mcpu=cortex-m3", "-O2", &m]);
        let cloned = |f: &str| image.symbols.iter().any(|s| s.name.starts_with(&format!("{f}.")));
        let one = run(&image, 1, None);
        for jobs in [2, 8] {
            assert_eq!(
                text(&run(&image, jobs, None)),
                text(&one),
                "mutant {mutant}, {jobs} threads"
            );
        }
        let far = std::time::Instant::now() + std::time::Duration::from_secs(36_000);
        for jobs in [1, 8] {
            let r = run(&image, jobs, Some(far));
            assert_eq!(text(&r), text(&one), "mutant {mutant}, {jobs} threads, far deadline");
        }
        // No time at all: nothing is ruled out, and nothing is claimed.
        let none = run(&image, 8, Some(std::time::Instant::now()));
        for f in ["walk", "scale"].into_iter().filter(|f| cloned(f)) {
            clones += 1;
            let kept = none.funcs.iter().find(|x| x.name == f);
            assert!(
                kept.is_some_and(|x| x.not_started()),
                "mutant {mutant}: {f}\n{}",
                describe(&none)
            );
        }
        assert!(
            none.funcs.iter().all(|x| x.status != Status::Proved),
            "mutant {mutant}\n{}",
            describe(&none)
        );
    }
    eprintln!("clones.c: {clones} clones kept without a trial");
}

/// GCC names `acc.N` in an order of its own: each is the object its function's code is seen
/// to use, as long as no two of them are one object.
#[test]
fn local_statics_of_one_name_and_size() {
    if !have_gcc() {
        return;
    }
    let src = corpus("statics.c");
    for flags in [
        ["-mcpu=cortex-m3", "-Os"],
        ["-mcpu=cortex-m3", "-O2"],
        ["-mcpu=cortex-m0plus", "-Os"],
        ["-mcpu=cortex-m0plus", "-O2"],
    ] {
        // The source itself, and the binaries whose objects are the source's under some names.
        for mutant in [0, 1, 2] {
            let m = format!("-DMUTANT={mutant}");
            let r = check(&build(&src, &[flags[0], flags[1], &m]), &src);
            for f in ["g", "h", "k", "ring", "b1", "b2"] {
                assert_eq!(
                    *status(&r, f),
                    Status::Proved,
                    "{flags:?} {mutant}: {f}\n{}",
                    describe(&r)
                );
            }
            assert!(r.data_issues.is_empty(), "{flags:?} {mutant}: {:?}", r.data_issues);
        }
        // One object for both, or one function using both: neither is proved.
        for (mutant, funcs) in [(3, &["g", "h"][..]), (5, &["g"][..])] {
            let m = format!("-DMUTANT={mutant}");
            let r = check(&build(&src, &[flags[0], flags[1], &m]), &src);
            for f in funcs {
                assert!(
                    !matches!(status(&r, f), Status::Proved | Status::Bounded(_)),
                    "{flags:?} mutant {mutant}: {f}\n{}",
                    describe(&r)
                );
            }
        }
        // An object chosen this way has its initial contents compared.
        let r = check(&build(&src, &[flags[0], flags[1], "-DMUTANT=4"]), &src);
        assert!(r.has_mismatch(), "{flags:?} mutant 4\n{}", describe(&r));
    }
}

/// Local statics of one name and size whose functions only take their address (issue #99:
/// `static char version[16]` passed to a reader and returned, `version.0` and `version.1`
/// in the binary): each is the object whose address its function's code forms, as long as
/// no two of them are one object.
#[test]
fn local_statics_whose_address_is_taken() {
    if !have_gcc() {
        return;
    }
    let src = corpus("statics_addr.c");
    let funcs = ["se1_get_version", "se2_get_version"];
    for flags in [
        ["-mcpu=cortex-m4", "-Os"],
        ["-mcpu=cortex-m4", "-O2"],
        ["-mcpu=cortex-m4", "-O0"],
        ["-mcpu=cortex-m0plus", "-Os"],
        ["-mcpu=cortex-m0plus", "-O2"],
    ] {
        // (GCC does not assemble the mutants' named objects at -O0: the source only.)
        if flags[1] == "-O0" {
            let r = check(&build(&src, &flags), &src);
            for f in funcs {
                assert_eq!(*status(&r, f), Status::Proved, "{flags:?}: {f}\n{}", describe(&r));
            }
            for (only, f) in [("-DONLY=1", funcs[0]), ("-DONLY=2", funcs[1])] {
                let r = check(&build(&src, &[flags[0], flags[1], only]), &src);
                assert_eq!(*status(&r, f), Status::Proved, "{flags:?} {only}\n{}", describe(&r));
            }
            continue;
        }
        for mutant in [0, 1, 2] {
            let m = format!("-DMUTANT={mutant}");
            let r = check(&build(&src, &[flags[0], flags[1], &m]), &src);
            for f in funcs {
                assert_eq!(
                    *status(&r, f),
                    Status::Proved,
                    "{flags:?} {mutant}: {f}\n{}",
                    describe(&r)
                );
            }
            assert!(r.data_issues.is_empty(), "{flags:?} {mutant}: {:?}", r.data_issues);
        }
        // One object for both, or one function using both: neither is proved.
        for (mutant, funcs) in [(3, &funcs[..]), (5, &funcs[..1])] {
            let m = format!("-DMUTANT={mutant}");
            let r = check(&build(&src, &[flags[0], flags[1], &m]), &src);
            for f in funcs {
                assert!(
                    !matches!(status(&r, f), Status::Proved | Status::Bounded(_)),
                    "{flags:?} mutant {mutant}: {f}\n{}",
                    describe(&r)
                );
            }
        }
        // An object chosen this way has its initial contents compared.
        let r = check(&build(&src, &[flags[0], flags[1], "-DMUTANT=4"]), &src);
        assert!(r.has_mismatch(), "{flags:?} mutant 4\n{}", describe(&r));
        // Filling another object than the one read and returned is a difference.
        let r = check(&build(&src, &[flags[0], flags[1], "-DMUTANT=6"]), &src);
        assert!(
            matches!(status(&r, funcs[1]), Status::Mismatch(_)),
            "{flags:?} mutant 6\n{}",
            describe(&r)
        );
        // One function alone in the image with its static, the other and its static
        // discarded (`--gc-sections`, issue #122): the one left is its function's.
        for (only, f) in [(1, funcs[0]), (2, funcs[1])] {
            let o = format!("-DONLY={only}");
            for mutant in [0, 1, 3] {
                let m = format!("-DMUTANT={mutant}");
                let r = check(&build(&src, &[flags[0], flags[1], &m, &o]), &src);
                assert_eq!(
                    *status(&r, f),
                    Status::Proved,
                    "{flags:?} only {only} mutant {mutant}\n{}",
                    describe(&r)
                );
                assert!(
                    r.data_issues.is_empty(),
                    "{flags:?} {only} {mutant}: {:?}",
                    r.data_issues
                );
            }
        }
        let r = check(&build(&src, &[flags[0], flags[1], "-DMUTANT=4", "-DONLY=2"]), &src);
        assert!(r.has_mismatch(), "{flags:?} only 2 mutant 4\n{}", describe(&r));
        let r = check(&build(&src, &[flags[0], flags[1], "-DMUTANT=5", "-DONLY=1"]), &src);
        assert!(
            !matches!(status(&r, funcs[0]), Status::Proved | Status::Bounded(_)),
            "{flags:?} only 1 mutant 5\n{}",
            describe(&r)
        );
        let r = check(&build(&src, &[flags[0], flags[1], "-DMUTANT=6", "-DONLY=2"]), &src);
        assert!(
            matches!(status(&r, funcs[1]), Status::Mismatch(_)),
            "{flags:?} only 2 mutant 6\n{}",
            describe(&r)
        );
    }
}

/// GNU C nested functions whose address is never taken (issue #101): each call runs the
/// body in place on the enclosing function's objects.  Compiled apart (`-O0`), reached
/// through the static chain: the calls are followed (#125).  With their address taken, or
/// recursive: not modelled.
#[test]
fn nested_functions() {
    if !have_gcc() {
        return;
    }
    let src = corpus("nested_fn.c");
    let funcs = ["copy_bounded", "sum_sq", "twice", "scan2", "retry"];
    // The function each mutant breaks.
    let broken = [(1, "copy_bounded"), (2, "sum_sq"), (3, "twice"), (4, "scan2")];
    for flags in [
        ["-mcpu=cortex-m4", "-Os"],
        ["-mcpu=cortex-m4", "-O2"],
        ["-mcpu=cortex-m4", "-O1"],
        ["-mcpu=cortex-m0plus", "-Os"],
        ["-mcpu=cortex-m0plus", "-O2"],
    ] {
        let r = check(&build(&src, &flags), &src);
        for f in funcs {
            assert_eq!(*status(&r, f), Status::Proved, "{flags:?}: {f}\n{}", describe(&r));
        }
        for (mutant, f) in broken {
            let m = format!("-DMUTANT={mutant}");
            let r = check(&build(&src, &[flags[0], flags[1], &m]), &src);
            assert!(
                matches!(status(&r, f), Status::Mismatch(_)),
                "{flags:?} mutant {mutant}: {f}\n{}",
                describe(&r)
            );
        }
    }
    // At -O0 GCC calls them through the static chain: the calls are followed (#125).
    let r = check(&build(&src, &["-mcpu=cortex-m4", "-O0"]), &src);
    for f in funcs {
        let s = status(&r, f);
        assert!(
            *s == Status::Proved || (f == "scan2" && matches!(s, Status::Bounded(_))),
            "-O0: {f}\n{}",
            describe(&r)
        );
    }
    let src = corpus("nested_fn_unsup.c");
    let r = check(&build(&src, &["-mcpu=cortex-m4", "-Os"]), &src);
    for (f, why) in [("by_pointer", "trampoline"), ("recursive", "calls itself")] {
        assert!(
            matches!(status(&r, f), Status::Unsupported(w) if w.contains(why)),
            "{f}\n{}",
            describe(&r)
        );
    }
}

/// GNU C nested functions that GCC keeps out of line (issue #125): `put.0.isra.0` (`put.0` at
/// -O1), called with the enclosing function's frame in the static chain register r12.  The
/// call is followed, so its reads and writes through r12 are checked against the body the
/// source runs in place: proved at -Os, -O2 (inlined, and kept apart with `APART`) and -O1,
/// on Cortex-M3 and M0.  A callee that moves the wrong object of the enclosing frame, moves
/// it twice, ignores the bound, or is off by one at the bound makes the caller a difference,
/// and so does one kept apart that passes another one kept apart a wrong value.
#[test]
fn nested_functions_out_of_line() {
    if !have_gcc() {
        return;
    }
    let src = corpus("nested_fn_apart.c");
    let apart = |r: &Image| r.symbols.iter().any(|s| s.name.starts_with("put.0"));
    for cpu in ["-mcpu=cortex-m3", "-mcpu=cortex-m0"] {
        for (opt, def) in [
            ("-Os", "-DPLAIN"),
            ("-O2", "-DPLAIN"),
            ("-O2", "-DAPART"),
            ("-O1", "-DPLAIN"),
        ] {
            let image = build(&src, &[cpu, opt, def]);
            assert_eq!(
                apart(&image),
                opt != "-O2" || def == "-DAPART",
                "{cpu} {opt} {def}: put.0 kept apart"
            );
            let r = check(&image, &src);
            for f in ["fill", "fill_nl"] {
                assert_eq!(
                    *status(&r, f),
                    Status::Proved,
                    "{cpu} {opt} {def}: {f}\n{}",
                    describe(&r)
                );
            }
        }
        for (opt, def) in [("-Os", "-DPLAIN"), ("-O2", "-DAPART")] {
            for (mutant, f) in [(1, "fill"), (2, "fill"), (3, "fill"), (4, "fill_nl")] {
                let m = format!("-DMUTANT={mutant}");
                let image = build(&src, &[cpu, opt, def, &m]);
                assert!(apart(&image), "{cpu} {opt} {def} mutant {mutant}: put.0 kept apart");
                // (Without the bound the paths that differ are the ones that reach the end
                // of the string: more work than the others.)
                let r = check_limit(&image, &src, if mutant == 3 { 150_000 } else { 30_000 });
                assert!(
                    matches!(status(&r, f), Status::Mismatch(_)),
                    "{cpu} {opt} {def} mutant {mutant}: {f}\n{}",
                    describe(&r)
                );
            }
        }
        // Two kept apart, one calling the other: the inner call is followed too.  (A loop
        // in a nested function called in a loop is proved as far as the paths go, as when
        // it is inlined at -O2.)
        let src = corpus("nested_fn_apart2.c");
        let image = build(&src, &[cpu, "-Os"]);
        assert!(
            image.symbols.iter().any(|s| s.name.starts_with("_puts.0")),
            "{cpu}: _puts kept apart"
        );
        let r = check(&image, &src);
        assert!(
            matches!(status(&r, "fill2"), Status::Proved | Status::Bounded(_)),
            "{cpu}: fill2\n{}",
            describe(&r)
        );
        let r = check(&build(&src, &[cpu, "-Os", "-DMUTANT=5"]), &src);
        assert!(
            matches!(status(&r, "fill2"), Status::Mismatch(_)),
            "{cpu} mutant 5: fill2\n{}",
            describe(&r)
        );
    }
}

/// `fill` as GCC 14 builds it for Cortex-M0 at -Os, whatever compiler is installed: the
/// nested function kept apart saves the frame address below the loop head's stack pointer,
/// and leaves it there.  The loop is proved (the frame cell is never read before the callee
/// writes it again); a binary that reads that address back from there and stores through it
/// is a difference.
#[test]
fn nested_function_leaves_the_frame_address_below_the_stack() {
    if !have_gcc() {
        return;
    }
    let src = corpus("nested_fn_apart.c");
    let asm = corpus("nested_fn_stale.S");
    let r = check(&build(&asm, &["-mcpu=cortex-m0"]), &src);
    assert_eq!(*status(&r, "fill"), Status::Proved, "{}", describe(&r));
    let r = check(&build(&asm, &["-mcpu=cortex-m0", "-DMUTANT=1"]), &src);
    assert!(
        matches!(status(&r, "fill"), Status::Mismatch(_)),
        "mutant 1: fill\n{}",
        describe(&r)
    );
}
