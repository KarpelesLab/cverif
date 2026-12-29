//! A function marked constant time never ends without a result and a claim.
//!
//! A marked function is checked where it is verified as a function, under its marks.  One
//! that is not verified as a function had no result, and the report said nothing of it:
//! the person who marked it read a report without a violation.  The ways that happens, each
//! of which now gives a result that says so (`INCONCLUSIVE`, `constant time not checked:
//! ...`, counted with the claims that are not established):
//!
//! * its only code is a copy that is the function under no calling interface (GCC builds
//!   one copy for the one table every caller passes, `f.constprop.0`);
//! * it is put inline in every caller, and has no code of its own;
//! * nothing with code calls it (the link left it out);
//! * it is declared and marked, and the sources that were read do not define it;
//! * it is written in assembly, which is compared with its text: its result read `PROVED`
//!   and said nothing of its timing.
//!
//! A result taken from the cache is not one of them: the cache is not used in a run with
//! marks.  Under `--only` the marked functions that are left out are counted, not listed.
//!
//! The images of the first tests are kept as their bytes (GCC 16.2.1, `-mcpu=cortex-m4
//! -mthumb -O2`, linked at 0x8000), so they need no compiler.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn corpus(name: &str) -> PathBuf {
    root().join("tests/corpus/ct_marked").join(name)
}

fn scratch() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct_marked");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `absent.c`: `cmp_marked.constprop.0`, `selftest`, `shorttest`, `top_look`, `other_look`,
/// `mixed_look`, `plain_ct`, then the tables `expect` and `sbox`.
const ABSENT: &[u16] = &[
    0x4b06, 0x1e42, 0xf100, 0x0c1f, 0x7819, 0xf812, 0x0f01, 0x1a40, 0xf103, 0x0301, // cmp_marked.constprop.0
    0xd101, 0x4594, 0xd1f6, 0x4770, 0x8084, 0x0000, 0xb508, 0xf7ff, 0xffed, 0xfab0, // selftest
    0xf080, 0x0940, 0xbd08, 0xbf00, 0xb508, 0x3001, 0xf7ff, 0xffe4, 0xfab0, 0xf080, // shorttest
    0x0940, 0xbd08, 0x4b03, 0xfa53, 0xf080, 0x3101, 0xf890, 0x0020, 0x4408, 0x4770, // top_look
    0x8084, 0x0000, 0x4b03, 0xfa53, 0xf181, 0x3002, 0xf891, 0x3020, 0x4418, 0x4770, // other_look
    0x8084, 0x0000, 0x4b03, 0xfa53, 0xf181, 0x3003, 0xf891, 0x3020, 0x4418, 0x4770, // mixed_look
    0x8084, 0x0000, 0x4048, 0x3001, 0x4770, 0xbf00, // plain_ct
];

const ABSENT_SYMBOLS: &str = "\
00008000 00000020 t cmp_marked.constprop.0
00008020 0000000e T selftest
00008030 00000010 T shorttest
00008040 00000014 T top_look
00008054 00000014 T other_look
00008068 00000014 T mixed_look
0000807c 00000006 T plain_ct
00008084 00000020 r expect
000080a4 00000100 R sbox
";

/// The bytes of the image of `absent.c`: its code, then `expect` and `sbox`.
fn absent_bytes() -> Vec<u8> {
    let mut bytes: Vec<u8> = ABSENT.iter().flat_map(|w| w.to_le_bytes()).collect();
    bytes.extend(1..=32u8);
    let mut sbox = [0u8; 256];
    sbox[..3].copy_from_slice(&[1, 2, 3]);
    bytes.extend_from_slice(&sbox);
    bytes
}

fn raw(bytes: &[u8], symbols: &str) -> Image {
    let mut image = Image::from_raw(bytes, 0x8000, symbols).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    image
}

fn absent_image() -> Image {
    raw(&absent_bytes(), ABSENT_SYMBOLS)
}

/// What a run is made with, beside the image and the sources.
#[derive(Clone, Default)]
struct Run {
    /// With a deadline for the run that is not reached (`--timeout`).
    timeout: bool,
    /// `--only`.
    only: Vec<String>,
    /// `--cache`.
    cache: Option<PathBuf>,
    /// The marks are not read, as by a compiler (`-U __CVERIF__`).
    unmarked: bool,
}

/// Verify `image` against the corpus files `names`.
fn check_with(image: &Image, names: &[&str], run: &Run) -> Report {
    let (image, run) = (image.clone(), run.clone());
    let sources: Vec<PathBuf> = names.iter().map(|n| corpus(n)).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image);
            copts.include_dirs.push(root().join("include"));
            if run.unmarked {
                copts.undefines.push("__CVERIF__".into());
            }
            let prog = cverif::c::parse_files(&sources, &copts).expect("parse C");
            let mut opts = Options::default();
            opts.jobs = 2;
            opts.work_limit = 200_000;
            opts.time_limit = Duration::from_secs(600);
            if run.timeout {
                opts.deadline = Some(Instant::now() + Duration::from_secs(3600));
            }
            opts.only = run.only;
            opts.cache = run.cache;
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn check(image: &Image, name: &str, timeout: bool) -> Report {
    let run = Run {
        timeout,
        ..Run::default()
    };
    check_with(image, &[name], &run)
}

fn claim(f: &FuncReport) -> &str {
    f.constant_time.as_ref().map_or("none", |c| c.claim)
}

fn note(f: &FuncReport) -> &str {
    f.constant_time.as_ref().map_or("", |c| c.note.as_str())
}

/// The results, one line each: what a failed assertion shows.
fn lines(r: &Report) -> String {
    let line = |f: &FuncReport| {
        format!(
            "\n  {} {} ({} bytes): {} [{}: {}]",
            f.status.label(),
            f.name,
            f.size,
            f.status.detail(),
            claim(f),
            note(f)
        )
    };
    r.funcs.iter().map(line).collect()
}

/// The results of `name`: of the function, and of each further copy of it.
fn results<'a>(r: &'a Report, name: &str) -> Vec<&'a FuncReport> {
    let copy = format!("{name} @ 0x");
    (r.funcs.iter())
        .filter(|f| f.name == name || f.name.starts_with(&copy))
        .collect()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    match results(r, name)[..] {
        [f] => f,
        ref all => panic!("{name} has {} results: {}", all.len(), lines(r)),
    }
}

/// How the note of a function that was not checked starts.
const NOT_CHECKED: &str = "constant time not checked: ";

/// `name` is marked and has a result that says it was not checked, and why: `INCONCLUSIVE`,
/// with the reason on the line and in the claim, which is not established.  What follows
/// `constant time not checked: `.
#[track_caller]
fn not_checked<'a>(r: &'a Report, name: &str) -> &'a str {
    let f = func(r, name);
    assert_eq!(claim(f), "inconclusive", "{name}: {}", lines(r));
    let Status::Inconclusive(why) = &f.status else {
        panic!("{name} is not INCONCLUSIVE: {}", lines(r))
    };
    assert_eq!(why, note(f), "{name}: {}", lines(r));
    assert!(!f.unconditional, "{name}: {}", lines(r));
    why.strip_prefix(NOT_CHECKED)
        .unwrap_or_else(|| panic!("{name}: {}", lines(r)))
}

/// Every function of `marked` has a result with a claim, and none that has no code of its
/// own (a result of 0 bytes) reads as constant time.
#[track_caller]
fn every_mark_has_a_claim(r: &Report, marked: &[&str]) {
    for name in marked {
        let all = results(r, name);
        assert!(!all.is_empty(), "{name} has no result: {}", lines(r));
        for f in all {
            assert_ne!(claim(f), "none", "{name}: {}", lines(r));
            if f.size == 0 {
                assert_eq!(claim(f), "inconclusive", "{name}: {}", lines(r));
                assert!(matches!(f.status, Status::Inconclusive(_)), "{name}: {}", lines(r));
            }
        }
    }
}

/// How many claims are not established, and how many of those for want of any check: what
/// the summary of the report counts (`N not established (M not checked)`).
fn not_established(r: &Report) -> (usize, usize) {
    let open = |f: &&FuncReport| matches!(claim(f), "inconclusive" | "unsupported");
    let unchecked = |f: &&FuncReport| claim(f) == "inconclusive" && note(f).starts_with("constant time not checked");
    (
        r.funcs.iter().filter(open).count(),
        r.funcs.iter().filter(unchecked).count(),
    )
}

const MARKED: &[&str] = &[
    "cmp_marked",
    "look",
    "top_look",
    "mixed_look",
    "unused_ct",
    "ext_mix",
    "plain_ct",
];

/// The reproducer: every caller of `cmp_marked` passes the same table and length, so its
/// only code is `cmp_marked.constprop.0`, which no interface of the function fits.  It had
/// no line at all, and it leaks.  Now it has one, which names that code and the callers
/// that enter it, and says that nothing checks it for the function's marks.
#[test]
fn a_marked_function_whose_only_code_fits_no_interface_says_so() {
    let image = absent_image();
    for timeout in [false, true] {
        let r = check(&image, "absent.c", timeout);
        let why = not_checked(&r, "cmp_marked");
        assert!(
            why.starts_with(
                "the function has no code of its own in the image (its code is cmp_marked.constprop.0, which is \
                 the function under no calling interface that was tried, and is followed from its callers: \
                 selftest, shorttest)"
            ),
            "{why}"
        );
        assert!(
            why.contains("; nothing checks its code for its own marks there"),
            "{why}"
        );
        assert_eq!(func(&r, "cmp_marked").size, 0);
        // (Its callers are proved with its code followed, as before, and say nothing of
        // constant time: they are not marked.)
        for caller in ["selftest", "shorttest"] {
            let f = func(&r, caller);
            assert_eq!((&f.status, claim(f)), (&Status::Proved, "none"), "{}", lines(&r));
        }
        every_mark_has_a_claim(&r, MARKED);
    }
}

/// A marked function that is inline in each caller: its result names them, and says in
/// which of them its code is checked for its own marks.  That is where a caller is marked
/// itself and passes its own secret for the parameter the function marks: `top_look`, whose
/// check finds the table read at the secret.  In a caller that is not marked, and in one
/// that passes something else, nothing checks it: the claim of the function is open, and
/// no result reads as if the leak had been looked for there.
#[test]
fn a_marked_function_put_inline_says_where_its_marks_are_applied() {
    let image = absent_image();
    for timeout in [false, true] {
        let r = check(&image, "absent.c", timeout);
        let why = not_checked(&r, "look");
        assert!(
            why.starts_with(
                "the function has no code of its own in the image (inlined into its callers: mixed_look, \
                 other_look, top_look); the checks of top_look are checks of its code for its marks (marked \
                 constant time, each call passing for what it marks secret a parameter of the caller marked so), \
                 and nothing checks its code for them in mixed_look, other_look"
            ),
            "{why}"
        );
        // The check of the caller that applies the mark finds the leak, in its own code.
        let top = func(&r, "top_look");
        let Status::CtViolation(found) = &top.status else {
            panic!("top_look: {}", lines(&r))
        };
        assert!(found.contains("<top_look+0x"), "{found}");
        // (The caller that keeps its secret away from the table is constant time for its
        // own marks, and the one that is not marked has no claim: neither says anything of
        // the marks of `look`, whose own result does.)
        assert_eq!(claim(func(&r, "mixed_look")), "proved", "{}", lines(&r));
        assert_eq!(claim(func(&r, "other_look")), "none", "{}", lines(&r));
    }
}

/// A marked function nothing with code calls, and one that is declared and not defined:
/// each has a result that says what the image has of it.  The function that has code of
/// its own is checked as before, and the summary counts the others as not checked.
#[test]
fn a_marked_function_with_no_code_at_all_says_so() {
    let image = absent_image();
    let r = check(&image, "absent.c", false);
    assert_eq!(
        not_checked(&r, "unused_ct"),
        "the function has no code in the image (no function with code calls it)"
    );
    assert_eq!(
        not_checked(&r, "ext_mix"),
        "the function is declared in the sources that were read, which do not define it, and the image has no \
         code of it"
    );
    let plain = func(&r, "plain_ct");
    assert_eq!(
        (&plain.status, claim(plain)),
        (&Status::Proved, "proved"),
        "{}",
        lines(&r)
    );
    assert_eq!(not_established(&r), (4, 4), "{}", lines(&r));
    assert!(r.constant_time_not_selected.is_empty());
    // (The results of functions without code count for nothing else: no byte, no path.)
    for name in ["cmp_marked", "look", "unused_ct", "ext_mix"] {
        let f = func(&r, name);
        assert_eq!((f.size, f.paths, f.addr), (0, 0, 0), "{name}");
    }
}

/// The report as printed, and its JSON: the lines of the functions, and the summary.
#[test]
fn the_report_counts_the_marked_functions_that_were_not_checked() {
    let dir = scratch();
    let (bin, syms, json) = (dir.join("absent.bin"), dir.join("absent.syms"), dir.join("absent.json"));
    std::fs::write(&bin, absent_bytes()).unwrap();
    std::fs::write(&syms, ABSENT_SYMBOLS).unwrap();
    let run = |more: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .args(["--base", "0x8000", "--cpu", "cortex-m4", "-j", "2", "--symbols"])
            .arg(&syms)
            .arg("-I")
            .arg(root().join("include"))
            .args(more)
            .arg(&bin)
            .arg(corpus("absent.c"))
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let out = run(&["--json", json.to_str().unwrap()]);
    let line = |name: &str| {
        out.lines()
            .find(|l| l.split_whitespace().nth(1) == Some(name))
            .unwrap_or_else(|| panic!("no line for {name} in\n{out}"))
    };
    for name in ["cmp_marked", "look", "unused_ct", "ext_mix"] {
        assert!(line(name).starts_with("INCONCLUSIVE"), "{out}");
        assert!(line(name).contains("constant time not checked: the function "), "{out}");
    }
    assert!(line("top_look").starts_with("CT-VIOLATION"), "{out}");
    assert!(
        out.contains("constant time:   2 proved, 0 bounded, 1 violations, 4 not established (4 not checked)"),
        "{out}"
    );
    let text = std::fs::read_to_string(&json).unwrap();
    let entry = text
        .lines()
        .find(|l| l.contains("\"name\":\"cmp_marked\""))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(entry.contains("\"status\":\"inconclusive\""), "{entry}");
    assert!(
        entry.contains("\"constant_time\":{\"claim\":\"inconclusive\",\"note\":\"constant time not checked: "),
        "{entry}"
    );
    assert!(!text.contains("constant_time_not_selected"), "{text}");

    // A run of some functions only: the marked functions it leaves out are no results, and
    // the summary says how many marks the run did not look at.
    let out = run(&["--only", "plain_ct", "--json", json.to_str().unwrap()]);
    assert_eq!(
        out.lines()
            .filter(|l| l.contains(" bytes ") && l.contains(" paths "))
            .count(),
        1,
        "{out}"
    );
    assert!(
        out.contains("constant time:   1 proved, 0 bounded, 0 violations, 0 not established\n"),
        "{out}"
    );
    assert!(
        out.contains(
            "6 more functions marked constant time not checked: not among those --only selects, and given no \
             secret by them"
        ),
        "{out}"
    );
    let text = std::fs::read_to_string(&json).unwrap();
    assert!(
        text.contains("\"constant_time_not_selected\": [\"cmp_marked\", "),
        "{text}"
    );
    // (Also where the run has no claim at all.)
    let out = run(&["--only", "selftest"]);
    assert!(
        out.contains("constant time:   0 proved, 0 bounded, 0 violations, 0 not established\n"),
        "{out}"
    );
    assert!(
        out.contains("7 more functions marked constant time not checked"),
        "{out}"
    );
}

/// Under `--only`: a marked function the run is asked for and that has no code of its own
/// has its result (and is a name that selected no function, as before); those the run is
/// not asked for are counted.
#[test]
fn a_run_of_some_functions_counts_the_marks_it_leaves_out() {
    let image = absent_image();
    let only = |names: &[&str]| {
        let run = Run {
            only: names.iter().map(|n| n.to_string()).collect(),
            ..Run::default()
        };
        check_with(&image, &["absent.c"], &run)
    };
    let r = only(&["plain_ct"]);
    assert_eq!(r.funcs.len(), 1, "{}", lines(&r));
    let mut apart = r.constant_time_not_selected.clone();
    apart.sort();
    let mut rest: Vec<&str> = MARKED.iter().copied().filter(|n| *n != "plain_ct").collect();
    rest.sort();
    assert_eq!(apart, rest);

    let r = only(&["look", "top_look"]);
    assert!(not_checked(&r, "look").starts_with("the function has no code of its own in the image"));
    assert!(
        matches!(func(&r, "top_look").status, Status::CtViolation(_)),
        "{}",
        lines(&r)
    );
    assert_eq!(r.unmatched_only, ["look"]);
    assert_eq!(r.constant_time_not_selected.len(), 5, "{}", lines(&r));
}

/// A marked function written in assembly is compared with its text, instruction for
/// instruction, and nothing checks its timing: its result read `PROVED` with no claim.  It
/// says so now, and is not proved; the function beside it is checked as before.
#[test]
fn a_marked_function_written_in_assembly_is_not_proved() {
    // adds r0, #1; bx lr; adds r0, #3; bx lr
    let bytes: Vec<u8> = [0x3001u16, 0x4770, 0x3003, 0x4770]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    let image = raw(&bytes, "00008000 00000004 T naked_mix\n00008004 00000004 T plain_mix\n");
    let r = check(&image, "assembly.c", false);
    assert_eq!(
        not_checked(&r, "naked_mix"),
        "the function is written in assembly (its instructions are compared with that text, and their timing is \
         not checked)"
    );
    assert!(func(&r, "naked_mix").assembly);
    let plain = func(&r, "plain_mix");
    assert_eq!(
        (&plain.status, claim(plain)),
        (&Status::Proved, "proved"),
        "{}",
        lines(&r)
    );
    assert_eq!(not_established(&r), (1, 1), "{}", lines(&r));
    // (Not marked, it is proved as before.)
    let unmarked = Run {
        unmarked: true,
        ..Run::default()
    };
    let plain = check_with(&image, &["assembly.c"], &unmarked);
    let f = func(&plain, "naked_mix");
    assert_eq!((&f.status, claim(f)), (&Status::Proved, "none"), "{}", lines(&plain));
}

/// A result taken from the cache is that of a verification without the checks of constant
/// time.  A run with marks does not use the cache: a function that an earlier run without
/// marks proved, and kept, is verified again and has its claim.
#[test]
fn a_marked_function_is_not_taken_from_the_cache() {
    let image = absent_image();
    let dir = scratch().join(format!("cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cached = |marked: bool| {
        let run = Run {
            cache: Some(dir.clone()),
            unmarked: !marked,
            ..Run::default()
        };
        check_with(&image, &["absent.c"], &run)
    };
    let first = cached(false);
    assert!(!func(&first, "plain_ct").cached, "{}", lines(&first));
    assert!(results(&first, "look").is_empty(), "{}", lines(&first));
    let again = cached(false);
    assert!(
        func(&again, "plain_ct").cached,
        "the cache is in use: {}",
        lines(&again)
    );
    let marked = cached(true);
    let plain = func(&marked, "plain_ct");
    assert!(!plain.cached, "{}", lines(&marked));
    assert_eq!(
        (&plain.status, claim(plain)),
        (&Status::Proved, "proved"),
        "{}",
        lines(&marked)
    );
    every_mark_has_a_claim(&marked, MARKED);
    let _ = std::fs::remove_dir_all(&dir);
}

#[derive(Clone, Copy)]
struct Cc {
    name: &'static str,
    bin: &'static str,
    target: &'static [&'static str],
}

const GCC: Cc = Cc {
    name: "gcc",
    bin: "arm-none-eabi-gcc",
    target: &[],
};

const CLANG: Cc = Cc {
    name: "clang",
    bin: "clang",
    target: &["--target=arm-none-eabi"],
};

impl Cc {
    /// The object of the corpus file `name` for a Cortex-M4 at `level`, or None (after a
    /// line that says so) where the compiler is not here or does not build for the target.
    fn build(&self, name: &str, level: &str) -> Option<Image> {
        let dir = scratch();
        let stem = name.strip_suffix(".c").unwrap();
        let obj = dir.join(format!("{stem}-{}{level}-{}.o", self.name, std::process::id()));
        let mut cmd = Command::new(self.bin);
        cmd.args(self.target)
            .args(["-mthumb", "-mcpu=cortex-m4", level, "-g", "-ffreestanding"])
            .args([
                "-mfloat-abi=soft",
                "-Wall",
                "-Wextra",
                "-Wno-unused-function",
                "-c",
                "-I",
            ])
            .arg(root().join("include"))
            .arg(corpus(name))
            .arg("-o")
            .arg(&obj);
        toolchain::compile_or_skip(&mut cmd, self.name)?;
        let mut image = Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF");
        let _ = std::fs::remove_file(&obj);
        image.profile = image.profile.declared(Some("cortex-m4"), None).expect("a known core");
        Some(image)
    }
}

/// The same source through the compilers that are here, at the levels where they put
/// functions inline and build copies, and at `-O0`, where every function has its code:
/// whatever they build, every marked function has a result with a claim, the functions
/// that leak are never constant time, and one that has its code is checked for its marks
/// (the table read of `look` and the early exit of `cmp_marked` are violations there,
/// unless that code is fitted to its callers, which keeps the claim open).
#[test]
fn whatever_the_compiler_builds_every_mark_has_a_claim() {
    for cc in [GCC, CLANG] {
        for level in ["-O0", "-O1", "-Os", "-O2", "-O3"] {
            let Some(image) = cc.build("absent.c", level) else {
                break;
            };
            for timeout in [false, true] {
                let r = check(&image, "absent.c", timeout);
                let what = format!("{} {level}: {}", cc.name, lines(&r));
                every_mark_has_a_claim(&r, MARKED);
                for leaks in ["cmp_marked", "look", "top_look"] {
                    for f in results(&r, leaks) {
                        assert!(!matches!(claim(f), "proved" | "bounded"), "{leaks}: {what}");
                        // (With code of its own it is checked, and the leak found, unless
                        // the compiler fitted that code to its callers: issue #270.)
                        let fitted = note(f).starts_with("constant time not checked under a changed calling interface");
                        if f.size > 0 && !fitted {
                            assert!(matches!(f.status, Status::CtViolation(_)), "{leaks}: {what}");
                        }
                    }
                }
                // (The object calls it as an external function, or does not call it.)
                assert!(
                    not_checked(&r, "ext_mix").starts_with("the function is declared"),
                    "{what}"
                );
                let plain = func(&r, "plain_ct");
                assert_eq!((&plain.status, claim(plain)), (&Status::Proved, "proved"), "{what}");
                for f in &r.funcs {
                    assert!(!matches!(f.status, Status::Mismatch(_)), "{what}");
                }
            }
        }
    }
}

/// A marked function that the object calls and does not hold (`external.c`): its result
/// says that its code is not here, and its caller's claim rests on it as before.
#[test]
fn a_marked_function_the_image_only_calls_says_so() {
    for cc in [GCC, CLANG] {
        let Some(image) = cc.build("external.c", "-O2") else {
            continue;
        };
        let r = check_with(&image, &["external.c", "external_far.c"], &Run::default());
        let what = format!("{}: {}", cc.name, lines(&r));
        assert_eq!(
            not_checked(&r, "ext_mix"),
            "the function is declared in the sources that were read, which do not define it, and the image has \
             no code of it",
            "{what}"
        );
        let caller = func(&r, "calls_ext");
        assert_eq!(claim(caller), "inconclusive", "{what}");
        assert_eq!(
            caller.status,
            Status::Inconclusive("constant time not established: it rests on ext_mix: not verified".into()),
            "{what}"
        );
        // Defined in a source that was read, with its code in another object.
        assert_eq!(
            not_checked(&r, "far_mix"),
            "the code of the function is not in this image, which calls it as an external function",
            "{what}"
        );
        assert_eq!(not_established(&r), (4, 2), "{what}");
    }
}
