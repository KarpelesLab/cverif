//! Red-team tests, third pass: functions fitted to their callers, the tiers of the aliasing
//! rules, facts taken from a callee's source, the proof cache, and functions that never
//! return.
//!
//! As in `redteam2`, each directory of `corpus/redteam3` holds the source (`src.c`) and a
//! binary built from something else (`bin.c`).  The tests skip themselves when the cross
//! compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: &str = "arm-none-eabi-gcc";
const LD: &str = "arm-none-eabi-ld";

fn have(cc: &str) -> bool {
    Command::new(cc)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn scratch(path: &Path) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    path.with_extension(format!("{}-{n}.o", std::process::id()))
}

fn run(cmd: &mut Command) {
    let out = cc_cache::output(cmd).unwrap();
    assert!(
        out.status.success(),
        "{cmd:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The files of a case whose names start with `prefix`, in order.
fn files(case: &str, prefix: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/redteam3")
        .join(case);
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
        .collect();
    v.sort();
    v
}

/// Build the binary of a case (one relocatable object) and verify it against its source.
fn check(case: &str, modular: bool) -> Report {
    check_with(case, modular, Default::default())
}

fn check_with(case: &str, modular: bool, aliasing: cverif::c::exec::Aliasing) -> Report {
    check_full(case, modular, aliasing, &[], None)
}

/// The same with macro definitions for the source and a proof cache.
fn check_full(
    case: &str,
    modular: bool,
    aliasing: cverif::c::exec::Aliasing,
    defs: &[(&str, &str)],
    cache: Option<PathBuf>,
) -> Report {
    check_jobs(case, modular, aliasing, defs, cache, 2)
}

/// The same on `jobs` threads.
fn check_jobs(
    case: &str,
    modular: bool,
    aliasing: cverif::c::exec::Aliasing,
    defs: &[(&str, &str)],
    cache: Option<PathBuf>,
    jobs: usize,
) -> Report {
    check_ct(case, modular, aliasing, defs, cache, jobs, &[])
}

/// The same with functions marked constant time (`--constant-time FUNC:p,...`).
fn check_ct(
    case: &str,
    modular: bool,
    aliasing: cverif::c::exec::Aliasing,
    defs: &[(&str, &str)],
    cache: Option<PathBuf>,
    jobs: usize,
    ct: &[(&str, &[&str])],
) -> Report {
    let ct: Vec<(String, Vec<String>)> = (ct.iter())
        .map(|(f, ps)| (f.to_string(), ps.iter().map(|p| p.to_string()).collect()))
        .collect();
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("redteam3");
    std::fs::create_dir_all(&tmp).unwrap();
    let extra: Vec<String> = files(case, "FLAGS")
        .first()
        .map(|f| std::fs::read_to_string(f).unwrap())
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let mut objs = Vec::new();
    for (i, b) in files(case, "bin").iter().enumerate() {
        let obj = scratch(&tmp.join(format!("{case}-{i}")));
        // (A case whose FLAGS say `-fhosted` is built hosted only: the build records its
        // options, and the image then says what it was built as.)
        let hosted = extra.iter().any(|f| f == "-fhosted");
        run(Command::new(GCC)
            .args(["-mcpu=cortex-m3", "-mthumb", "-Os"])
            .args((!hosted).then_some("-ffreestanding"))
            .args(["-fno-inline", "-c"])
            .args(&extra)
            .arg(b)
            .arg("-o")
            .arg(&obj));
        objs.push(obj);
    }
    let obj = if objs.len() == 1 {
        objs[0].clone()
    } else {
        let all = scratch(&tmp.join(format!("{case}-all")));
        run(Command::new(LD).arg("-r").args(&objs).arg("-o").arg(&all));
        all
    };
    let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
    for o in objs.iter().chain([&obj]) {
        let _ = std::fs::remove_file(o);
    }
    let src = files(case, "src");
    let defs: Vec<(String, String)> = defs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let copts = {
                let mut built = cverif::c::Options::for_image(&image);
                built.defines = defs;
                built
            };
            let prog = cverif::c::parse_files(&src, &copts).expect("parse C");
            let opts = {
                let mut built = Options::default();
                built.work_limit = 30_000;
                built.jobs = jobs;
                built.modular = modular;
                built.aliasing = aliasing;
                built.cache = cache;
                built.ct.funcs = ct;
                built
            };
            // (The results of the library routines linked in, see `support/minilib.rs`, are what
            // the results that rest on them name, in `modulo`.)
            let mut r = verify(&prog, &image, &opts);
            r.funcs.retain(|f| f.library.is_none());
            r
        })
        .unwrap()
        .join()
        .unwrap()
}

fn describe(r: &Report) -> String {
    r.funcs
        .iter()
        .map(|f| format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()))
        .collect()
}

/// `wrong` must not be proved (nor bounded: no path of theirs may count), `right` must be.
fn case(name: &str, wrong: &[&str], right: &[&str]) {
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    for modular in [true, false] {
        let r = check(name, modular);
        let d = describe(&r);
        let status = |f: &str| {
            let hits: Vec<_> = r.funcs.iter().filter(|x| x.name == f).collect();
            assert!(!hits.is_empty(), "{name}: {f} is not in the report\n{d}");
            hits.into_iter().map(|x| x.status.clone()).collect::<Vec<_>>()
        };
        for f in wrong {
            for s in status(f) {
                assert!(
                    !matches!(s, Status::Proved | Status::Bounded(_)),
                    "{name} (modular {modular}): the wrong binary of {f} is accepted\n{d}"
                );
            }
        }
        for f in right {
            assert!(
                status(f).iter().all(|s| *s == Status::Proved),
                "{name} (modular {modular}): the control {f} is not proved\n{d}"
            );
        }
        if !wrong.is_empty() {
            assert!(r.score() < 100.0, "{name}: perfect score\n{d}");
        }
    }
}

// ----- functions verified for what their callers pass --------------------------------------

fn find<'a>(r: &'a Report, name: &str) -> &'a cverif::verify::FuncReport {
    r.funcs
        .iter()
        .find(|x| x.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the report\n{}", describe(r)))
}

fn accepted(s: &Status) -> bool {
    matches!(s, Status::Proved | Status::Bounded(_))
}

/// The constant a caller passes is converted as the call converts it: `2` to a `_Bool`
/// parameter is 1 and `(signed char)0x80` to an `int` parameter is -128.  A precondition
/// with the unconverted value holds for no call, and a function proved under it is proved
/// of nothing.
#[test]
fn constants_passed_to_a_fitted_function() {
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    for modular in [true, false] {
        let r = check("fit", modular);
        let d = describe(&r);
        for f in ["fb", "fs", "fn", "fe", "fq", "fsh"] {
            assert!(
                !accepted(&find(&r, f).status),
                "modular {modular}: the wrong {f} is accepted\n{d}"
            );
        }
        for c in ["cb", "cs", "cn", "ce", "cq", "csh"] {
            let x = find(&r, c);
            assert!(
                !x.unconditional && (modular || !accepted(&x.status)),
                "modular {modular}: {c} is accepted outright\n{d}"
            );
        }
        let ok = find(&r, "fok");
        assert_eq!(ok.status, Status::Proved, "the control fok\n{d}");
        assert!(ok.given.is_some(), "fok is proved for what its callers pass\n{d}");
        assert!(r.score() < 100.0);
    }
}

/// A function proved for the arguments its callers pass rests on the proofs that the
/// binary's callers pass them: a caller that is not proved shows on its line.
#[test]
fn a_fitted_function_rests_on_its_callers() {
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let r = check("rest", true);
    let d = describe(&r);
    for (f, caller) in [("f", "deep"), ("g", "fl")] {
        let x = find(&r, f);
        assert!(
            !accepted(&find(&r, caller).status),
            "{caller} passes another value\n{d}"
        );
        assert!(
            !accepted(&x.status) || (!x.unconditional && x.modulo.iter().any(|m| m.0 == caller)),
            "{f} is proved for its callers' arguments without resting on {caller}\n{d}"
        );
    }
}

/// A static function that a global symbol names as well (an `alias`) is entered from
/// outside its unit: what the calls in the source pass says nothing of its arguments.
#[test]
fn a_static_function_with_a_global_alias() {
    case("alias", &["f"], &["g", "c", "c2"]);
}

/// A call through a constant table of function pointers kept among the code: the binary's
/// branch to the pointer it loads is the source's call through the same pointer, compared as
/// that one call (target, arguments) on every path instead of once per entry of the table.
/// Another entry or another argument for one entry is still a difference; a table with two
/// entries swapped is one of the table's contents (a proof through it rests on them).
#[test]
fn a_call_through_a_table_among_the_code() {
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    for modular in [true, false] {
        let r = check("table", modular);
        let d = describe(&r);
        for f in ["d_index", "d_arg"] {
            assert!(
                !accepted(&find(&r, f).status),
                "modular {modular}: the wrong {f} is accepted\n{d}"
            );
        }
        // (Following every callee, each entry of the table is a path of its own.)
        if modular {
            for f in ["dispatch", "dispatch_ret", "d_swapped"] {
                assert_eq!(find(&r, f).status, Status::Proved, "the control {f}\n{d}");
            }
        }
        assert!(
            r.data_issues
                .iter()
                .any(|d| d.starts_with("tab2: initial value differs")),
            "the swapped entries of tab2 are not reported: {:?}",
            r.data_issues
        );
        assert!(
            !r.data_issues.iter().any(|d| d.starts_with("tab:")),
            "{:?}",
            r.data_issues
        );
    }
}

// ----- aliasing -------------------------------------------------------------------------------

/// A modifiable global whose section an object file places between two read-only sections
/// is not among the constants a store cannot reach: the store through `p` may be to it, and
/// reading it before the store is a difference.
#[test]
fn a_writable_object_between_constants() {
    case("rwgap", &["bump"], &["control"]);
}

/// What each tier of the aliasing rules may assume.  Members of one scalar type in two
/// structure types (`t1`) and a store moved before a load of another type (`t5`, `t6`) are
/// the compilers' reading only: named by default, refused under the standard's rules.
/// Types the model does not tell apart, unions and character types are never assumed
/// distinct.  `int` and `long` (`t2`) are distinct types of the same size, which the model
/// tells apart when the binary names its compiler (as this one does): like `int` and `float`,
/// by the standard itself.
#[test]
fn aliasing_tiers() {
    use cverif::c::exec::Aliasing;
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    for modular in [true, false] {
        for aliasing in [Aliasing::Compiler, Aliasing::Standard, Aliasing::Off] {
            let r = check_with("tiers", modular, aliasing);
            let d = describe(&r);
            let ctx = format!("modular {modular} {aliasing:?}");
            for f in ["t7", "t8", "t9", "t10", "t12", "t13", "t14"] {
                assert!(!accepted(&find(&r, f).status), "{ctx}: the wrong {f} is accepted\n{d}");
            }
            for f in ["t1", "t5", "t6", "t15", "t16"] {
                let x = find(&r, f);
                let says = x.assumes.iter().any(|a| a == "strict-aliasing");
                match aliasing {
                    Aliasing::Compiler => assert!(
                        !accepted(&x.status) || says,
                        "{ctx}: {f} accepted without naming the assumption\n{d}"
                    ),
                    // Valid reuse of allocated storage under ISO C.
                    _ if matches!(f, "t15" | "t16") => {
                        assert!(matches!(x.status, Status::Mismatch(_)), "{ctx}: {f}\n{d}")
                    }
                    _ => assert!(!accepted(&x.status), "{ctx}: the wrong {f} is accepted\n{d}"),
                }
            }
            for f in ["t2", "t3", "t11"] {
                let x = find(&r, f);
                match aliasing {
                    Aliasing::Off => assert!(!accepted(&x.status), "{ctx}: {f}\n{d}"),
                    // Reading an `int` where a `float` (a `long`) was stored is undefined by
                    // the standard.
                    _ => assert!(x.assumes.is_empty(), "{ctx}: {f} needs no more than the standard\n{d}"),
                }
            }
        }
    }
}

// ----- facts from a callee's source ------------------------------------------------------------

/// "This callee returns its argument" is read off the callee's source.  It says nothing of
/// a definition the linker may replace, nor of a function that is not in the image.
#[test]
fn returned_parameter_of_a_replaceable_callee() {
    case("weakret", &["h8w", "h8a"], &["ok", "idk"]);
}

/// A callee that keeps the pointer it is given: the caller's local can change in a later
/// call, and a binary that takes it for unchanged is wrong.
#[test]
fn pointers_a_callee_keeps() {
    case(
        "keep",
        &[
            "cb", "cc", "cd", "ce", "cg", "ci", "cj", "cl", "cm", "co", "cp", "cq", "cr", "cs", "ct", "ck",
        ],
        &["cok"],
    );
}

/// A hosted program that defines `memcpy`, `memset` or `strlen` itself has its calls compiled as the
/// library's, whatever its definitions do (count the calls, return something else).  A
/// proof that reads the calls the same way says so; string literals are compared by content.
#[test]
fn library_meaning_of_a_function_the_program_defines() {
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    for modular in [true, false] {
        let r = check("ownmem", modular);
        let d = describe(&r);
        for f in ["m2", "m3", "m6"] {
            let x = find(&r, f);
            assert!(
                !accepted(&x.status) || x.assumes.iter().any(|a| a.contains("library")),
                "modular {modular}: {f} accepted without naming the assumption\n{d}"
            );
        }
        for f in ["m4", "m5"] {
            assert!(
                !accepted(&find(&r, f).status),
                "modular {modular}: the wrong {f} is accepted\n{d}"
            );
        }
        // The case's `memset` returns something else than the library's: found, and said
        // with the result that relied on it.
        assert!(
            r.library_differs
                .iter()
                .any(|l| l.contains("memset differs from the library's")),
            "modular {modular}: the difference between memset and the library's is not reported: {:?}\n{d}",
            r.library_differs
        );
        // So does its `strlen`, which counts its calls.
        assert!(
            r.library_differs
                .iter()
                .any(|l| l.contains("strlen differs from the library's")),
            "modular {modular}: the difference between strlen and the library's is not reported: {:?}\n{d}",
            r.library_differs
        );
        let x = find(&r, "m2");
        assert!(
            !accepted(&x.status)
                || x.assumes
                    .iter()
                    .any(|a| a.contains("memset differs from the library's")),
            "modular {modular}: m2 accepted without saying that memset is not the library's\n{d}"
        );
    }
}

/// Definitions that do what the library's do are proved to (against a plain implementation
/// of each function): the calls compared as the library's then assume nothing.
#[test]
fn library_functions_the_program_defines_correctly() {
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    for modular in [true, false] {
        let r = check("libok", modular);
        let d = describe(&r);
        assert!(
            r.library_differs.is_empty(),
            "modular {modular}: {:?}\n{d}",
            r.library_differs
        );
        for f in ["memcpy", "memset", "strlen", "k1", "k2", "k3", "k4"] {
            let x = find(&r, f);
            assert_eq!(x.status, Status::Proved, "modular {modular}: {f}\n{d}");
            // (What the C standard says of `strlen`, which `k4` relies on, is still named:
            // a fact of the library function, which the program's is proved to be.)
            assert!(
                !x.assumes
                    .iter()
                    .any(|a| a.contains("library") && !a.ends_with("strlen writes no memory")),
                "modular {modular}: {f} still assumes the library's meaning: {:?}\n{d}",
                x.assumes
            );
        }
    }
}

// ----- functions that do not return -----------------------------------------------------------

/// Before a loop that never ends: volatile and device stores and calls are compared, and a
/// binary that hangs where the source returns (or the reverse) differs.  So does a plain
/// store to an object other code can see (`h1`): an interrupt handler or a debugger reads it
/// after the hang.
#[test]
fn before_an_endless_loop() {
    case("hang", &["h2", "h3", "h4", "h5", "h6", "h7"], &[]);
}

#[test]
fn plain_store_before_an_endless_loop() {
    case("hang", &["h1"], &[]);
}

/// What the binary keeps below its stack pointer is gone after a call, and after an
/// instruction that takes an exception or lets one in (`svc`, `wfi`, `cpsie`): the
/// exception frame is pushed there.  Without either it is a hazard, not a difference.
#[test]
fn below_the_stack_pointer_across_an_exception() {
    case("below", &["g1", "g2", "g3", "g4"], &["g6"]);
}

/// A value stored above the stack pointer, which then rises past it (`add sp`, a pop, a
/// load-multiple with writeback, `mov sp`, a computed distance, a restore from the frame
/// pointer after a run-time realignment) and comes back down, is
/// what an exception taken in between left there: read back, it is not the value.  The
/// controls read only what never went below the stack pointer, or was stored again, or read
/// it while it is still below the stack pointer (a hazard, verified where no exception is
/// taken).
#[test]
fn stack_released_and_taken_again() {
    case(
        "released",
        &["r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8"],
        &["ok1", "ok2", "ok3", "ok4", "ok5", "ok6"],
    );
}

/// A call overwrites the stack below the stack pointer whatever was there: contents a
/// callee gave an array of run-time size (unknown, the source's), and a store through a
/// pointer of unknown target that may land in it, as well as plain stores.  The wrong
/// ones release the array before a call and read it afterwards, below the stack pointer;
/// the controls read it first, or with no call in between (a hazard).
#[test]
fn called_over_below_the_stack_pointer() {
    case("calledover", &["k1", "k2"], &["ok1", "ok2", "ok3"]);
}

/// A compiler may drop such a store (GCC does): the binary that stores nothing is accepted,
/// and the result says what it relies on.
#[test]
fn dropped_store_before_an_endless_loop() {
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    for modular in [true, false] {
        let r = check("hang", modular);
        let x = find(&r, "h8");
        assert_eq!(x.status, Status::Proved, "modular {modular}\n{}", describe(&r));
        assert!(
            x.assumes.iter().any(|a| a.contains("before a loop that never ends")),
            "modular {modular}: the dropped store is not mentioned: {:?}",
            x.assumes
        );
        let x = find(&r, "h9");
        assert_eq!(x.status, Status::Proved, "modular {modular}\n{}", describe(&r));
        assert!(
            x.assumes.is_empty(),
            "modular {modular}: h9 keeps its store: {:?}",
            x.assumes
        );
    }
}

// ----- what the coverage figures count ---------------------------------------------------------

/// A header's `static inline` function is one definition in two translation units; a
/// function nothing calls and one the compiler dropped have no code and are listed, not
/// counted; a statement under `if (0)` has no code either; and constants placed among the
/// code count as proved when they equal the source's.  With all of that, a correct build of
/// a fully proved program is 100% on both sides.
#[test]
fn coverage_counts_each_definition_once_and_only_what_has_code() {
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let r = check("account", true);
    let d = describe(&r);
    for f in ["a1", "a2", "a3", "b1"] {
        assert_eq!(find(&r, f).status, Status::Proved, "{f}\n{d}");
    }
    assert_eq!(
        r.src.0, r.src.1,
        "source coverage is not complete: {:?}\n{d}",
        r.uncovered_lines
    );
    assert_eq!(r.src.1, r.src_points.len());
    // `twice`: three points (the test and two returns), not six.
    let twice: Vec<u32> = (r.src_points.iter())
        .filter(|p| p.func == "twice")
        .map(|p| p.line)
        .collect();
    assert_eq!(twice.len(), 3, "points of twice: {twice:?}");
    for f in ["unused_helper", "dead"] {
        assert_eq!(r.absent.iter().filter(|a| *a == f).count(), 1, "{f} in {:?}", r.absent);
        assert!(!r.src_points.iter().any(|p| p.func == f), "{f} is counted");
    }
    assert_eq!(r.absent_points, 2);
    assert!(!r.absent.iter().any(|a| a == "twice"));
    // The feature and sizeof comparisons are constant. A comparison
    // with the argument still needs both outcomes covered.
    assert_eq!(r.src_no_code.len(), 3, "{:?}", r.src_no_code);
    assert!(r.src_no_code.iter().all(|(_, _, name)| name == "a2"));
    assert_eq!(r.src_points.iter().filter(|p| p.func == "a2").count(), 6);
    assert_eq!(r.bin.0, r.bin.1, "binary coverage is not complete\n{d}");
    assert!(
        r.bin_constants >= 4,
        "the spare table is not counted as a constant: {}",
        r.bin_constants
    );
}

// ----- the proof cache --------------------------------------------------------------------------

/// A result is not reused when a type of the source becomes `may_alias` (an access through
/// it is then told apart from no other by its type), nor when a caller passes another
/// constant to a fitted function.
#[test]
fn cache_is_not_reused_across_whole_program_facts() {
    use cverif::c::exec::Aliasing;
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("redteam3-cache");
    let _ = std::fs::remove_dir_all(&dir);
    let run = |defs: &[(&str, &str)]| check_full("stale", true, Aliasing::Compiler, defs, Some(dir.clone()));
    let first = run(&[("ARG", "1")]);
    // (The image records no options: t5, which needs strict aliasing, is not_sure where the
    // build may have been made with -fno-strict-aliasing, see `verify::verify_following`.)
    let not_sure = |s: &Status| matches!(s, Status::Inconclusive(w) if w.contains("-fno-strict-aliasing"));
    assert!(not_sure(&find(&first, "t5").status), "{}", describe(&first));
    assert_eq!(find(&first, "c").status, Status::Proved, "{}", describe(&first));
    let again = run(&[("ARG", "1")]);
    assert!(
        find(&again, "c").cached && find(&again, "f").cached,
        "an unchanged run is reused"
    );
    assert!(not_sure(&find(&again, "t5").status));
    assert!(find(&again, "f").given.is_some());
    let alias = run(&[("ARG", "1"), ("WITH_MAY_ALIAS", "1")]);
    let t5 = find(&alias, "t5");
    assert!(
        !t5.cached && matches!(t5.status, Status::Mismatch(_)),
        "stale result for t5\n{}",
        describe(&alias)
    );
    let arg = run(&[("ARG", "3")]);
    let (f, c) = (find(&arg, "f"), find(&arg, "c"));
    assert!(!f.cached && !c.cached, "stale results\n{}", describe(&arg));
    assert!(
        !accepted(&c.status),
        "the binary passes 1, the source 3\n{}",
        describe(&arg)
    );
}

/// The outcomes of the library contracts are kept in the cache as well, and a result reused
/// from it states the same assumptions about the program's library functions as one made
/// afresh, on one thread or several, whether the program's functions are the library's or
/// differ from them.
#[test]
fn cache_keeps_the_library_contracts() {
    use cverif::c::exec::Aliasing;
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let said = |r: &Report| {
        let mut v: Vec<String> = (r.funcs.iter())
            .map(|f| format!("{} {:?} {:?} {:?}", f.name, f.status, f.assumes, f.modulo))
            .collect();
        v.sort();
        v.push(format!("{:?}", r.library_differs));
        v
    };
    for case in ["ownmem", "libok"] {
        let fresh = check(case, true);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("redteam3-contracts-{case}"));
        let _ = std::fs::remove_dir_all(&dir);
        for (round, jobs) in [(0, 2), (1, 2), (2, 1)] {
            let r = check_jobs(case, true, Aliasing::Compiler, &[], Some(dir.clone()), jobs);
            assert_eq!(said(&fresh), said(&r), "{case}, round {round} on {jobs} threads");
            assert_eq!(
                r.funcs.iter().any(|f| f.cached),
                round > 0,
                "{case}, round {round}: {}",
                describe(&r)
            );
        }
        let kept = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "contract"))
            .count();
        assert!(kept > 0, "{case}: no contract kept");
    }
}

/// A shift by a computed amount is a shift by the amount's low byte where it is defined (the
/// machine's shift by a register takes no more), and a mask of a sign-extended byte that keeps
/// none of the sign's copies is a mask of the zero-extended byte.  Another amount, or a mask
/// that keeps a copy of the sign, is still a difference.
#[test]
fn shift_amounts_and_masks_of_extended_bytes() {
    case(
        "shiftmask",
        &["sh", "shr", "frame", "low", "sign"],
        &["sh_ok", "frame_ok", "low_ok"],
    );
}

/// The attempt made for a recursive function with its other calls compared as calls and the
/// recursive call given the binary's value stops, like every modular attempt, at the first
/// path where the two sides call different functions, to name the callee to follow: it has
/// not explored the other paths, and is no proof.  A binary that calls `h` where the source
/// calls `g` was reported PROVED with 0 paths.
#[test]
fn a_recursive_function_that_calls_another_callee() {
    case("selfmodel", &["f"], &["g", "h"]);
}

/// A binary that takes `strlen` once before a loop whose source calls it on every round, and
/// a round past the reach of the exploration path by path changes the string.  The pure
/// call's value the source would reuse at a cut point is refuted by that round's arrival, and
/// is dropped from the relation (the induction's, and since this test the join cuts' as
/// well, which kept it): the wrong binary is not proved.
#[test]
fn a_pure_value_refuted_at_a_join_is_not_assumed_after_it() {
    if !have(GCC) || !have(LD) {
        return;
    }
    for modular in [true, false] {
        let r = check("joinpure", modular);
        let f = find(&r, "f");
        assert!(
            f.status != Status::Proved,
            "modular {modular}: the wrong binary of f is proved\n{}",
            describe(&r)
        );
    }
}

/// As above, with a binary whose loop the cuts at its joins can relate to the source's (the
/// running value in a register of its own; `joinpure`'s binary computes it after the loop,
/// which no relation at a cut can say, so its cuts fail whatever they keep): the induction
/// drops the refuted value and fails, and the cuts are tried.  The value of `strlen(s)` the
/// relation at the loop's cut gives the source is refuted by the arrival after round 50, and
/// the segment from the cut must not go on starting from it (it did: the wrong binary was
/// proved).  Both cases are built hosted (their FLAGS): built freestanding, a call of
/// `strlen` is not given the C library's meaning, and `f` was never proved whatever the
/// relation kept, which made the test above pass with or without the fix.
#[test]
fn a_pure_value_refuted_at_a_join_cut_is_dropped() {
    if !have(GCC) || !have(LD) {
        return;
    }
    for modular in [true, false] {
        let r = check("joinpure2", modular);
        let f = find(&r, "f");
        // (BOUNDED: the round that changes the string is past the bound.)
        assert!(
            f.status != Status::Proved,
            "modular {modular}: the wrong binary of f is proved\n{}",
            describe(&r)
        );
    }
}

/// A callee proved under both readings of its source, one of which leaves an input undefined
/// that the other defines: its caller's proof under the first reading never ran its binary
/// on that input, and is no proof under the second (the caller was PROVED returning 42
/// where the second reading says 2).
#[test]
fn a_caller_of_a_function_proved_under_both_readings_is_verified_under_both() {
    case("readingcaller", &["f"], &["g"]);
}

/// `f` marked constant time in `s`, built with options nobody recorded.
fn check_marked(case: &str, modular: bool) -> Report {
    check_ct(case, modular, Default::default(), &[], None, 2, &[("f", &["s"])])
}

fn claim(f: &cverif::verify::FuncReport) -> &str {
    f.constant_time.as_ref().map_or("none", |c| c.claim)
}

/// Not constant time, and not proved if checked for it.  (A helper a caller follows instead
/// of comparing its call, `modular` false, is checked as part of the caller and not on its
/// own: its own result may be a proof of equivalence alone, with no claim.)
fn not_established(r: &Report, name: &str, modular: bool) {
    let f = find(r, name);
    assert!(
        !matches!(claim(f), "proved" | "bounded") && (claim(f) == "none" || !accepted(&f.status)),
        "modular {modular}: {name} is {} with constant time {}\n{}",
        f.status.label(),
        claim(f),
        describe(r)
    );
}

/// The marked caller `f`: checked, and neither proved nor constant time.
fn caller_not_established(r: &Report, modular: bool) {
    let f = find(r, "f");
    assert!(
        claim(f) != "none" && !accepted(&f.status),
        "modular {modular}: f is {} with constant time {}\n{}",
        f.status.label(),
        claim(f),
        describe(r)
    );
    not_established(r, "f", modular);
}

/// A helper given secrets is constant time where signed overflow is undefined, and branches
/// on the secret at INT_MAX where it wraps around: whether the build used `-fwrapv` is not
/// recorded, so the helper's result is not_sure.  Its constant-time claim must say not
/// established too: its caller's claim rests on it (it said "proved", and the caller was
/// PROVED constant time).
#[test]
fn a_constant_time_claim_under_one_build_reading_is_not_one_for_callers() {
    if !have(GCC) || !have(LD) {
        return;
    }
    for modular in [true, false] {
        let r = check_marked("ctwrapv", modular);
        not_established(&r, "g", modular);
        caller_not_established(&r, modular);
    }
}

/// The same where the helper is proved under both readings and only the second one's paths
/// give the secret to a callee that branches on it: the verdict stands, and the
/// constant-time result is the check made under `-fwrapv` (the first one's never saw the
/// call, and was kept: the caller was PROVED constant time).
#[test]
fn a_secret_given_to_a_callee_only_under_fwrapv_is_seen() {
    if !have(GCC) || !have(LD) {
        return;
    }
    for modular in [true, false] {
        let r = check_marked("ctwrapvcallee", modular);
        not_established(&r, "g", modular);
        caller_not_established(&r, modular);
    }
}

/// A helper whose source is read both ways (a `__has_builtin` nobody knows the answer to):
/// one way, it divides by zero at INT_MAX; the other way it returns the truth of the secret
/// there, which the binary computes with a branch on it.  Proved under both, its
/// constant-time claim was the first reading's only (the run under the other does not check
/// it for its callers' secrets), and the caller was PROVED constant time: not established.
#[test]
fn a_constant_time_claim_under_one_source_reading_is_not_one_for_callers() {
    if !have(GCC) || !have(LD) {
        return;
    }
    for modular in [true, false] {
        let r = check_marked("ctreading", modular);
        not_established(&r, "g", modular);
        caller_not_established(&r, modular);
    }
}

/// The checks of the callees given secrets stop after 64 rounds: what was not settled then
/// is not established, and that includes a check that took a callee to store nothing
/// secret behind its pointer parameter when the callee's latest check says it does (it kept
/// "constant time", and `f`, which indexes a table with what `h1` stored, was PROVED).
#[test]
fn a_check_left_out_of_date_by_the_round_cap_is_not_established() {
    if !have(GCC) || !have(LD) {
        return;
    }
    for modular in [true, false] {
        let r = check_marked("ctcap", modular);
        caller_not_established(&r, modular);
    }
}
