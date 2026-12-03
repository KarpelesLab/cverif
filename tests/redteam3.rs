//! Red-team tests, third pass: functions fitted to their callers, the tiers of the aliasing
//! rules, facts taken from a callee's source, the proof cache, and functions that never
//! return.
//!
//! As in `redteam2`, each directory of `corpus/redteam3` holds the source (`src.c`) and a
//! binary built from something else (`bin.c`).  The tests skip themselves when the cross
//! compiler is not installed.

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
    let out = cmd.output().unwrap();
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
        run(Command::new(GCC)
            .args([
                "-mcpu=cortex-m3",
                "-mthumb",
                "-Os",
                "-ffreestanding",
                "-fno-inline",
                "-c",
            ])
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
    let image = Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF");
    for o in objs.iter().chain([&obj]) {
        let _ = std::fs::remove_file(o);
    }
    let src = files(case, "src");
    let defs: Vec<(String, String)> = defs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let copts = cverif::c::Options {
                defines: defs,
                ..cverif::c::Options::for_image(&image)
            };
            let prog = cverif::c::parse_files(&src, &copts).expect("parse C");
            let opts = Options {
                work_limit: 30_000,
                jobs: 2,
                modular,
                aliasing,
                cache,
                ..Default::default()
            };
            verify(&prog, &image, &opts)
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

// ----- aliasing -------------------------------------------------------------------------------

/// What each tier of the aliasing rules may assume.  Members of one scalar type in two
/// structure types (`t1`) and a store moved before a load of another type (`t5`, `t6`) are
/// the compilers' reading only: named by default, refused under the standard's rules.
/// Types the model does not tell apart, unions and character types are never assumed
/// distinct.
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
            for f in ["t2", "t7", "t8", "t9", "t10", "t12", "t13", "t14"] {
                assert!(!accepted(&find(&r, f).status), "{ctx}: the wrong {f} is accepted\n{d}");
            }
            for f in ["t1", "t5", "t6"] {
                let x = find(&r, f);
                let says = x.assumes.iter().any(|a| a == "strict-aliasing");
                match aliasing {
                    Aliasing::Compiler => assert!(
                        !accepted(&x.status) || says,
                        "{ctx}: {f} accepted without naming the assumption\n{d}"
                    ),
                    _ => assert!(!accepted(&x.status), "{ctx}: the wrong {f} is accepted\n{d}"),
                }
            }
            for f in ["t3", "t11"] {
                let x = find(&r, f);
                match aliasing {
                    Aliasing::Off => assert!(!accepted(&x.status), "{ctx}: {f}\n{d}"),
                    // Reading an `int` where a `float` was stored is undefined by the standard.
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

/// A hosted program that defines `memcpy` or `memset` itself has its calls compiled as the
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
        for f in ["m2", "m3"] {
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
    }
}

// ----- functions that do not return -----------------------------------------------------------

/// Before a loop that never ends: volatile and device stores and calls are compared, and a
/// binary that hangs where the source returns (or the reverse) differs.  (`h1`, a plain
/// store, is not compared: nothing in the program can read it.)
#[test]
fn before_an_endless_loop() {
    case("hang", &["h2", "h3", "h4", "h5", "h6", "h7"], &[]);
}

/// What the binary keeps below its stack pointer is gone after a call, and after an
/// instruction that takes an exception or lets one in (`svc`, `wfi`, `cpsie`): the
/// exception frame is pushed there.  Without either it is a hazard, not a difference.
#[test]
fn below_the_stack_pointer_across_an_exception() {
    case("below", &["g1", "g2", "g3", "g4"], &["g6"]);
}

/// Open, by design: a plain store before a loop that never ends is not compared, so a
/// binary that leaves another value in the variable is accepted.  An interrupt handler or
/// a debugger reading it after the hang sees the difference.
#[test]
#[ignore = "plain stores before an endless loop are not compared (documented)"]
fn plain_store_before_an_endless_loop() {
    case("hang", &["h1"], &[]);
}

// ----- the proof cache --------------------------------------------------------------------------

/// A result is not reused when the source gains a `may_alias` type (no access is then told
/// apart by its type), nor when a caller passes another constant to a fitted function.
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
    assert_eq!(find(&first, "t5").status, Status::Proved, "{}", describe(&first));
    assert_eq!(find(&first, "c").status, Status::Proved, "{}", describe(&first));
    let again = run(&[("ARG", "1")]);
    assert!(
        find(&again, "t5").cached && find(&again, "f").cached,
        "an unchanged run is reused"
    );
    assert!(find(&again, "t5").assumes.iter().any(|a| a == "strict-aliasing"));
    assert!(find(&again, "f").given.is_some());
    let alias = run(&[("ARG", "1"), ("WITH_MAY_ALIAS", "1")]);
    let t5 = find(&alias, "t5");
    assert!(
        !t5.cached && !accepted(&t5.status),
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
