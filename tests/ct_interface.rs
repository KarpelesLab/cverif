//! Constant time under a calling interface the compiler changed (issue #270).
//!
//! A function of internal linkage that is not inlined gets the interface its callers need:
//! a parameter is left out and the others move down a register, a value no caller passes
//! is taken as never passed (the test of a loop's entry goes), a constant one caller
//! passes is built into a copy for that caller.  Such code is the source's function only
//! as its callers call it, and a check of constant time made on it under the source's
//! signature is a check of an interface the binary does not have: it may take the secret
//! for the register the code no longer reads.
//!
//! So such a function is not checked on its own.  The check of each function that calls it
//! follows its code, and its instructions are checked there, with the secrets that caller
//! gives it, where the binary has them.  The tests are the cases that must hold:
//!
//! * given nothing secret but the memory of a caller's key, the callers are constant time
//!   (they were "not established: it rests on ..., which differs as verified alone");
//! * given a secret it branches on, or reads a table at, the leak is a violation that
//!   names the function's instruction, in every caller that gives it, and nothing says
//!   "constant time" of the function;
//! * a leak only through the parameter that moved to another register, only in the copy
//!   built for one caller's constant, only in the parameter another copy does not have;
//! * a function that is marked itself keeps its claim open, and says why;
//! * the same sources built with the interface unchanged give what they gave.
//!
//! Two images are kept as their bytes (GCC 16.2.1, `-mcpu=cortex-m4 -mthumb -Os`, linked
//! at 0x8000), so those tests need no compiler.  The others build the corpus with the
//! compilers that are here, and look at what the compiler did before they ask for the
//! result that goes with it.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::{Image, SymKind};
use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn corpus(name: &str) -> PathBuf {
    root().join("tests/corpus/ct_interface").join(name)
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
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct_interface");
        std::fs::create_dir_all(&dir).unwrap();
        let stem = name.strip_suffix(".c").unwrap();
        let obj = dir.join(format!("{stem}-{}{level}-{}.o", self.name, std::process::id()));
        let mut cmd = Command::new(self.bin);
        cmd.args(self.target)
            .args(["-mthumb", "-mcpu=cortex-m4", level, "-g", "-ffreestanding"])
            .args(["-mfloat-abi=soft", "-Wall", "-Wextra", "-Werror", "-c", "-I"])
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

/// The image of `words` (Thumb code, little-endian halfwords) followed by the bytes `data`
/// at 0x8000, with the symbols `symbols` (`nm` format), for a Cortex-M4.
fn image(words: &[u16], data: &[u8], symbols: &str) -> Image {
    let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    bytes.extend_from_slice(data);
    let mut image = Image::from_raw(&bytes, 0x8000, symbols).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    image
}

/// Verify `image` against the corpus file `name`; `timeout`: with a deadline for the run
/// that is not reached (`--timeout`: the marked functions and their checks go first, and
/// the other functions are verified after them).
fn check(image: &Image, name: &str, timeout: bool) -> Report {
    let image = image.clone();
    let src = corpus(name);
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image);
            copts.include_dirs.push(root().join("include"));
            let prog = cverif::c::parse_files(&[src], &copts).expect("parse C");
            let mut opts = Options::default();
            opts.jobs = 2;
            opts.work_limit = 200_000;
            opts.time_limit = Duration::from_secs(600);
            if timeout {
                opts.deadline = Some(Instant::now() + Duration::from_secs(3600));
            }
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    (r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} has no result: {}", lines(r)))
}

fn claim(f: &FuncReport) -> &str {
    f.constant_time.as_ref().map_or("none", |c| c.claim)
}

/// The results, one line each: what a failed assertion shows.
fn lines(r: &Report) -> String {
    let line = |f: &FuncReport| {
        let ct = f.constant_time.as_ref();
        format!(
            "\n  {} {}: {} [{}: {}] ({})",
            f.status.label(),
            f.name,
            f.status.detail(),
            claim(f),
            ct.map_or("", |c| c.note.as_str()),
            f.given.as_deref().unwrap_or("")
        )
    };
    r.funcs.iter().map(line).collect()
}

/// Proved equal to its source and constant time, checked for the callers `by` (none: for
/// its own marks).
#[track_caller]
fn constant_time(r: &Report, name: &str, by: &[&str]) {
    let f = func(r, name);
    assert_eq!(f.status, Status::Proved, "{name}: {}", lines(r));
    assert_eq!(claim(f), "proved", "{name}: {}", lines(r));
    let c = f.constant_time.as_ref().unwrap();
    assert_eq!(c.checked_for, by, "{name}: {}", lines(r));
}

/// Reported as a violation that names an instruction of `inside`, or of a clone of it
/// (`inside.isra.0`).
#[track_caller]
fn violation(r: &Report, name: &str, inside: &str) {
    let f = func(r, name);
    let Status::CtViolation(why) = &f.status else {
        panic!("{name} is not a violation: {}", lines(r))
    };
    assert_eq!(claim(f), "violation", "{name}: {}", lines(r));
    let named = [format!("<{inside}+0x"), format!("<{inside}.")];
    assert!(named.iter().any(|n| why.contains(n)), "{name}: {why}");
}

/// Nothing says "constant time" of `name`: it has no claim, or one that is a violation or
/// is not established.
#[track_caller]
fn no_claim(r: &Report, name: &str) {
    for f in r
        .funcs
        .iter()
        .filter(|f| f.name == name || f.name.starts_with(&format!("{name}.")))
    {
        assert!(!matches!(claim(f), "proved" | "bounded"), "{name}: {}", lines(r));
    }
}

/// Whether the compiler fitted `name` to its callers and kept its name: it is proved equal
/// to its source as they call it.
fn fitted(r: &Report, name: &str) -> bool {
    let given = func(r, name).given.as_deref();
    given.is_some_and(|g| g.starts_with("as called from") && g.contains("the compiler changed how"))
}

/// No result says the binary differs from the source where none is a difference.
#[track_caller]
fn no_difference_said(r: &Report) {
    for f in &r.funcs {
        assert!(!matches!(f.status, Status::Mismatch(_)), "{}", lines(r));
        let note = f.constant_time.as_ref().map_or("", |c| c.note.as_str());
        for said in [f.status.detail(), note] {
            assert!(!said.contains("differs from the source"), "{}: {}", f.name, lines(r));
        }
    }
}

/// `fitted.c`: `cmp_var` without the test of its loop's entry, `selftest`, `nonce`, `sign`,
/// then the tables `expect` and `tag`.
const FITTED: &[u16] = &[
    0xb530, 0x2300, 0x5cc4, 0x5ccd, 0x1b64, 0xd102, 0x3301, 0x429a, 0xd1f8, 0x4620, // cmp_var
    0xbd30, 0xb508, 0x4903, 0x2220, 0xf7ff, 0xfff0, 0xfab0, 0xf080, 0x0940, 0xbd08, // selftest
    0x8060, 0x0000, 0xb538, 0x4605, 0x2a0d, 0x682c, 0x4608, 0xd106, 0x4904, 0xf7ff, // nonce
    0xffe1, 0xb910, 0x6868, 0x4060, 0xbd38, 0x68a8, 0x4420, 0xe7fb, 0x8080, 0x0000, //
    0xb510, 0x4604, 0xf7ff, 0xffea, 0x68e3, 0x4058, 0xbd10, 0xbf00, // sign
];

const FITTED_SYMBOLS: &str = "\
00008000 00000016 t cmp_var
00008016 00000016 T selftest
0000802c 00000024 T nonce
00008050 0000000e T sign
00008060 00000020 r expect
00008080 0000000d r tag
";

fn fitted_image() -> Image {
    let mut data: Vec<u8> = (1..=32).collect();
    data.extend_from_slice(b"BIP0340/nonce");
    image(FITTED, &data, FITTED_SYMBOLS)
}

/// `fitted_leak.c`: `cmp_var` and `scan` without the tests of their loops' entries, their
/// callers, then the tables `sbox` and `expect`.
const FITTED_LEAK: &[u16] = &[
    0xb530, 0x2300, 0x5cc4, 0x5ccd, 0x1b64, 0xd102, 0x3301, 0x429a, 0xd1f8, 0x4620, // cmp_var
    0xbd30, 0xb510, 0x4603, 0x4401, 0x2000, 0x781c, 0xb13c, 0x3301, 0x428b, 0x4420, // scan
    0xd1f9, 0x4b02, 0xb2d2, 0x5c9b, 0x4058, 0xbd10, 0x80cc, 0x0000, 0xb508, 0x4904, // selftest
    0x2220, 0xf7ff, 0xffdf, 0xfab0, 0xf080, 0x0940, 0xbd08, 0xbf00, 0x81cc, 0x0000, //
    0xb538, 0x2210, 0x6804, 0x4605, 0xf7ff, 0xffd2, 0xb908, 0x686b, 0x405c, 0x4620, // check_key
    0xbd38, 0xb510, 0x4604, 0xf7ff, 0xfff1, 0x68e3, 0x4058, 0xbd10, 0x2205, 0x2120, // leak_sign
    0xe7cd, 0x2a0d, 0xb510, 0x460b, 0x6804, 0x4611, 0xd104, 0x2209, 0x4618, 0xf7ff, // scan_public
    0xffc4, 0x4044, 0x4620, 0xbd10, 0xb510, 0x4604, 0xf7ff, 0xffef, 0x68e3, 0x4058, // scan_sign
    0xbd10, 0x4603, 0x2a0d, 0xb510, 0x4608, 0x681c, 0x4611, 0xd103, 0x685a, 0xf7ff, // scan_key
    0xffb0, 0x4044, 0x4620, 0xbd10, 0xb510, 0x4604, 0xf7ff, 0xffef, 0x68e3, 0x4058, // scan_leak
    0xbd10, 0xbf00,
];

const FITTED_LEAK_SYMBOLS: &str = "\
00008000 00000016 t cmp_var
00008016 00000022 t scan
00008038 00000018 T selftest
00008050 00000016 T check_key
00008066 0000000e T leak_sign
00008074 00000006 T scantest
0000807a 0000001a T scan_public
00008094 0000000e T scan_sign
000080a2 0000001a T scan_key
000080bc 0000000e T scan_leak
000080cc 00000100 R sbox
000081cc 00000020 r expect
";

fn fitted_leak_image() -> Image {
    let mut data = vec![0u8; 256];
    data[..3].copy_from_slice(&[1, 2, 3]);
    data.extend(1..=32u8);
    image(FITTED_LEAK, &data, FITTED_LEAK_SYMBOLS)
}

/// What `fitted.c` must give where `cmp_var` is fitted to its callers: it is proved as
/// they call it, and the functions that hold the key while it runs are constant time.
#[track_caller]
fn fitted_is_constant_time(r: &Report) {
    assert!(fitted(r, "cmp_var"), "{}", lines(r));
    assert_eq!(func(r, "cmp_var").status, Status::Proved, "{}", lines(r));
    assert_eq!(func(r, "selftest").status, Status::Proved, "{}", lines(r));
    constant_time(r, "nonce", &["sign"]);
    constant_time(r, "sign", &[]);
    // (Its instructions are checked with each caller: no claim of its own.)
    assert_eq!(claim(func(r, "cmp_var")), "none", "{}", lines(r));
    no_difference_said(r);
}

/// What `fitted_leak.c` must give, however its functions were built: each leak is a
/// violation that names the instruction, in the function that gives the secret and in the
/// marked one above it, and nothing says "constant time" of the functions that leak.
#[track_caller]
fn fitted_leaks_are_violations(r: &Report) {
    violation(r, "check_key", "cmp_var");
    violation(r, "leak_sign", "cmp_var");
    violation(r, "scan_key", "scan");
    violation(r, "scan_leak", "scan");
    no_claim(r, "cmp_var");
    no_claim(r, "scan");
    for f in &r.funcs {
        assert!(!matches!(f.status, Status::Mismatch(_)), "{}", lines(r));
    }
}

/// The reduction of the issue, from its bytes: `nonce` gives `cmp_var` public bytes while
/// `sign` holds a secret key.  It was "constant time not checked: the binary differs from
/// the source as verified alone" for `cmp_var`, and "not established: it rests on ..." for
/// the two above it; with a deadline, `nonce` was a violation on what `cmp_var` returns.
#[test]
fn a_function_fitted_to_its_callers_is_checked_with_them() {
    let image = fitted_image();
    for timeout in [false, true] {
        let r = check(&image, "fitted.c", timeout);
        fitted_is_constant_time(&r);
    }
}

/// The same function given the key itself, and one that reads a table at a word of the
/// key after a loop over public bytes, from their bytes.  The second differs from its
/// source when verified alone before the read is reached: the leak is found in the check
/// of the function that gives it the secret, with its code followed, and only there.
#[test]
fn a_leak_in_a_function_fitted_to_its_callers_is_a_violation() {
    let image = fitted_leak_image();
    for timeout in [false, true] {
        let r = check(&image, "fitted_leak.c", timeout);
        fitted_leaks_are_violations(&r);
        // `scan` is fitted, and the caller that gives it nothing secret is not held to
        // what another caller gives it.
        assert!(fitted(&r, "scan"), "{}", lines(&r));
        constant_time(&r, "scan_public", &["scan_sign"]);
        constant_time(&r, "scan_sign", &[]);
    }
}

/// The same two sources through the compilers that are here, at the levels where they fit
/// internal functions to their callers and at `-O0`, where they do not: the leaks are
/// violations in every build, and the clean callers are constant time in every build.
#[test]
fn fitted_or_not_the_results_are_those_of_the_code() {
    for cc in [GCC, CLANG] {
        for level in ["-O0", "-O1", "-Os", "-O2"] {
            let Some(image) = cc.build("fitted.c", level) else {
                break;
            };
            let r = check(&image, "fitted.c", false);
            let what = format!("{} {level}: {}", cc.name, lines(&r));
            if fitted(&r, "cmp_var") {
                fitted_is_constant_time(&r);
            } else {
                // (Not fitted: checked on its own where `nonce` gives it something
                // secret, a register that holds a word of the key, as before.  Its loop
                // may be explored up to a limit only.)
                assert!(
                    matches!(claim(func(&r, "cmp_var")), "none" | "proved" | "bounded"),
                    "{what}"
                );
                assert!(matches!(claim(func(&r, "nonce")), "proved" | "bounded"), "{what}");
                assert!(matches!(claim(func(&r, "sign")), "proved" | "bounded"), "{what}");
                no_difference_said(&r);
            }
            let Some(image) = cc.build("fitted_leak.c", level) else {
                break;
            };
            let r = check(&image, "fitted_leak.c", false);
            fitted_leaks_are_violations(&r);
            if fitted(&r, "scan") {
                constant_time(&r, "scan_public", &["scan_sign"]);
                constant_time(&r, "scan_sign", &[]);
            }
        }
    }
}

/// A parameter left out, the one after it passed a register down (`moved.c`).  The secret
/// in the parameter that moved is a leak; the secret in the parameter that is gone is
/// none.  Under the source's signature the two would be taken for each other.
#[test]
fn a_secret_in_the_parameter_that_moved_is_found_where_the_binary_has_it() {
    for cc in [GCC, CLANG] {
        for level in ["-O0", "-Os", "-O2"] {
            let Some(image) = cc.build("moved.c", level) else { break };
            for timeout in [false, true] {
                let r = check(&image, "moved.c", timeout);
                let what = format!("{} {level}: {}", cc.name, lines(&r));
                violation(&r, "leak_top", "look_unused");
                no_claim(&r, "look_unused");
                assert_eq!(claim(func(&r, "ct_top")), "proved", "{what}");
                assert_eq!(claim(func(&r, "help_mix")), "proved", "{what}");
                let moved =
                    image.symbols.iter().any(|s| s.name.starts_with("look_unused.")) || fitted(&r, "look_unused");
                if moved {
                    // The code reads the table at the register the secret is passed in.
                    violation(&r, "help_look", "look_unused");
                    // Nothing reads the parameter that is gone.
                    constant_time(&r, "help_drop", &["drop_top"]);
                    constant_time(&r, "drop_top", &[]);
                } else {
                    // (One function for every caller: the table read is its own.)
                    assert!(
                        matches!(func(&r, "look_unused").status, Status::CtViolation(_)),
                        "{what}"
                    );
                    assert!(matches!(func(&r, "help_look").status, Status::CtViolation(_)), "{what}");
                }
            }
        }
    }
}

/// A function built twice, one copy for the calls that pass a constant (`copies.c`, GCC
/// `-O3`): the copy for `mode == 0` has no table and the other reads it at the secret;
/// the copy for a constant index takes the secret in the parameter it has, the other in
/// the one that copy does not have.  Each caller has the result of the copy it calls.
#[test]
fn each_copy_of_a_function_is_checked_for_the_callers_that_call_it() {
    let Some(image) = GCC.build("copies.c", "-O3") else {
        return;
    };
    let copy = |f: &str| {
        (image.symbols.iter()).any(|s| s.kind == SymKind::Func && s.name.starts_with(&format!("{f}.constprop.")))
    };
    let r = check(&image, "copies.c", false);
    let what = lines(&r);
    // (Whatever was built: the callers that leak are violations, the functions that hold
    // the table read have no claim.)
    violation(&r, "sel_table", "sel");
    violation(&r, "pick_secret", "pick");
    no_claim(&r, "sel");
    no_claim(&r, "pick");
    if !copy("sel") || !copy("pick") {
        println!("skipping: this GCC builds one copy of sel or of pick at -O3");
        return;
    }
    constant_time(&r, "sel_plain", &[]);
    constant_time(&r, "pick_fixed", &[]);
    assert!(!what.contains("differs from the source"), "{what}");
}

/// A function that is marked constant time itself and that the compiler fitted to its
/// callers (`fitted_marked.c`): its marks name the source's parameters, and where the
/// binary's function takes them is not known.  The claim stays open and says so, it does
/// not say the binary differs, and the function is not proved.
#[test]
fn a_marked_function_fitted_to_its_callers_keeps_its_claim_open() {
    for cc in [GCC, CLANG] {
        for level in ["-O0", "-Os", "-O2"] {
            let Some(image) = cc.build("fitted_marked.c", level) else {
                break;
            };
            for timeout in [false, true] {
                let r = check(&image, "fitted_marked.c", timeout);
                let what = format!("{} {level}: {}", cc.name, lines(&r));
                for name in ["cmp_marked", "mix_marked"] {
                    let f = func(&r, name);
                    if !fitted(&r, name) {
                        // (Checked under an interface that is known: the source's, or
                        // the one a clone's name tells and its proof confirmed.)
                        assert!(matches!(claim(f), "proved" | "bounded"), "{name}: {what}");
                        continue;
                    }
                    let open = "constant time not checked under a changed calling interface: equal to the source as \
                                called from ";
                    assert_eq!(claim(f), "inconclusive", "{name}: {what}");
                    let Status::Inconclusive(why) = &f.status else {
                        panic!("{name} is not open: {what}")
                    };
                    assert!(why.starts_with(open), "{name}: {what}");
                    assert!(
                        f.constant_time.as_ref().unwrap().note.starts_with(open),
                        "{name}: {what}"
                    );
                }
                no_difference_said(&r);
                for caller in ["selftest", "shorttest", "use_mix"] {
                    assert_eq!(func(&r, caller).status, Status::Proved, "{caller}: {what}");
                }
            }
        }
    }
}
