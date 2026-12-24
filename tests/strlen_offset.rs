//! The length of a string whose first bytes the function stored itself (issue #238).
//!
//! The compiler of a hosted program computes `strlen(p)` from the stores before the call: GCC
//! at `-O2` returns 2 for `p[0] = 'f'; p[1] = '0' + v % 10; p[2] = 0; return strlen(p);` and
//! makes no call, and answers `strlen(p) < 2` after two stores of bytes that are not null.
//! The source's call says the same of its result (`CExec::strlen_lead`): greater than `i`
//! exactly when the first `i + 1` bytes are not null, for the bytes that follow ones the
//! path shows not to be.
//!
//! `corpus/strlen/lead.S` is the code GCC 16.2.1 makes of `corpus/strlen/lead.c` (the tests
//! of the wrong binaries must not depend on what the installed compiler folds), with wrong
//! variants of it, and with calls of `strlen(p + k)` written by hand: no compiler tried takes
//! the length after the bytes stored (GCC 16.2.1 calls `strlen(p)` where it does not know
//! the terminator, clang 18, 20 and 22 everywhere), and such a call is not matched with the
//! source's (`docs/limits.md`), so only the wrong ones are asserted here.
//!
//! `strnlen` is computed the same way, the least of the length and its bound: `nlen.c` and
//! `nlen.S`.  A string built in a local array of which the rest is never stored, and handed
//! to a callee after its length is taken: `local.c` and `local.S`.  The length taken again
//! after the function appended to the string, which GCC makes the first length plus what was
//! appended (`CExec::strlen_grown`): `grown.c` and `grown.S`.  And `strcat` to a string the
//! function stored, which GCC makes `strcpy` to the end of that string
//! (`verify::appended_at`): `cat.c` and `cat.S`.  And `strcat` of a string literal to a string
//! of a length the function does not know, which GCC and clang make a call of `strlen` and
//! stores of the characters at the end it found (`CExec::literal_append`): `lit.c`, `lit.S`
//! and `lits.S`.
//!
//! Needs `arm-none-eabi-gcc` (and uses clang when it can target ARMv7-M); skipped without.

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

const GCC: &str = "arm-none-eabi-gcc";
const GCC_M4: &[&str] = &["-mthumb", "-mcpu=cortex-m4"];
const CLANG_M3: &[&str] = &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb"];

/// The functions of `lead.c` whose code in `lead.S` returns the length without a call.
const FOLDED: &[&str] = &["tag", "one", "three", "cut", "copied", "bytes", "constant"];
/// Those whose code calls `strlen`: the stores before the call do not give the length.
const CALLING: &[&str] = &["maybe", "cond", "open", "off1", "off2", "offm"];
/// The one whose code calls `strlen` and leaves out a test of the result that the bytes
/// stored decide: it is the source's only where the routine called is `strlen`.
const BOUND: &str = "bound";

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/strlen")
        .join(name)
}

/// The small C library of the library tests, whose `strlen` counts the terminator with
/// `-DMUTANT=2`.
fn mini() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/lib/mini.c")
}

/// A directory of its own for one test, removed when the test ends: the tests of this file
/// run in parallel, and two that shared one would remove each other's files.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Scratch {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("strlen_offset")
            .join(format!("{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Whether the GNU ARM tools every object here is built or linked with are installed; says
/// why when not.
fn have_gnu() -> bool {
    match toolchain::arm_link_missing() {
        Some(why) => {
            eprintln!("skipping: {why}");
            false
        }
        None => toolchain::available(GCC, GCC_M4, "the strlen tests"),
    }
}

/// The object `cc` makes of `src` with `flags`, as `name` in the test's directory; None,
/// after a `skipping` line, where the compiler cannot build for the target.  (A C file is
/// compiled with its options recorded in the object unless `flags` say `-g0`: see
/// `support/cc_cache.rs`.)
fn compile(dir: &Scratch, name: &str, cc: &str, target: &[&str], flags: &[&str], src: &Path) -> Option<PathBuf> {
    let obj = dir.file(name);
    toolchain::compile_or_skip(
        Command::new(cc)
            .args(target)
            .args(["-w", "-c"])
            .args(flags)
            .arg(src)
            .arg("-o")
            .arg(&obj),
        "the strlen tests",
    )?;
    Some(obj)
}

/// `lead.S` assembled with `defs`.
fn fixture(dir: &Scratch, name: &str, defs: &[&str]) -> PathBuf {
    assembled(dir, name, "lead.S", defs)
}

/// The assembly file `file` of the corpus assembled with `defs`.
fn assembled(dir: &Scratch, name: &str, file: &str, defs: &[&str]) -> PathBuf {
    compile(dir, name, GCC, GCC_M4, defs, &corpus(file)).expect("assemble the fixture")
}

fn load(obj: &Path) -> Image {
    Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF")
}

/// The object `obj`, built for `target` by `cc`, linked with the library routines it calls
/// (see `support/minilib.rs`).
fn linked(dir: &Scratch, cc: &str, target: &[&str], obj: &Path) -> Image {
    let with = dir.file(&format!("{}.linked.o", obj.file_name().unwrap().to_string_lossy()));
    minilib::link(cc, target, obj, &with).unwrap();
    load(&with)
}

/// The object `obj` linked with the small library of `mini()` built with `flags`: a `strlen`
/// the image has the code of, right or wrong.  The library is built freestanding (its
/// loops would else be made calls of the routines themselves); with `-g0` among `flags` the
/// image does not record it, and says nothing of the build: the tests tell cverif which it
/// is (`HOSTED`).
fn with_mini(dir: &Scratch, obj: &Path, flags: &[&str]) -> Image {
    with_routines(dir, obj, &mini(), flags)
}

/// `with_mini`, the routines those of `src`.
fn with_routines(dir: &Scratch, obj: &Path, src: &Path, flags: &[&str]) -> Image {
    let tag = format!("{}{}", src.file_stem().unwrap().to_string_lossy(), flags.concat());
    let lib = compile(
        dir,
        &format!("{tag}.o"),
        GCC,
        GCC_M4,
        &[&["-Os", "-ffreestanding", "-fno-tree-loop-distribute-patterns"], flags].concat(),
        src,
    )
    .expect("compile the routines");
    let with = dir.file(&format!("{}.{tag}.o", obj.file_name().unwrap().to_string_lossy()));
    let out = Command::new("arm-none-eabi-ld")
        .arg("-r")
        .arg("-o")
        .arg(&with)
        .arg(obj)
        .arg(&lib)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    load(&with)
}

/// What cverif is told of the build besides the image.
#[derive(Default)]
struct Given<'a> {
    /// Macros of the sources (`-D`).
    defines: &'a [(&'a str, &'a str)],
    /// `-ffreestanding` (`Some(false)`) or `-fhosted`.
    hosted: Option<bool>,
}

fn check(image: &Image, srcs: &[PathBuf], given: &Given) -> Report {
    let mut copts = cverif::c::Options::for_image(image);
    copts
        .defines
        .extend(given.defines.iter().map(|(n, v)| (n.to_string(), v.to_string())));
    copts.hosted = given.hosted;
    let prog = cverif::c::parse_files(srcs, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    // (The work budget decides, not the clock.)
    opts.time_limit = std::time::Duration::from_secs(3600);
    opts.jobs = 2;
    verify(&prog, image, &opts)
}

/// What the tests tell cverif of the fixture (its `-fhosted`): `lead.S` is what the compiler
/// of a hosted program made, and assembly records no options.  Told nothing, a function
/// whose length the compiler computed is verified as a freestanding program's too, and is
/// not sure (see `folded_length_is_the_sources`).
const HOSTED: Given = Given {
    defines: &[],
    hosted: Some(true),
};

/// `check` of `lead.c` alone, as the hosted build it is.
fn check_lead(image: &Image) -> Report {
    check(image, &[corpus("lead.c")], &HOSTED)
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| {
            format!(
                "  {} {}: {} modulo {:?}\n",
                f.status.label(),
                f.name,
                f.status.detail(),
                f.modulo
            )
        })
        .collect()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    (r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} has no result:\n{}", describe(r)))
}

fn proved(r: &Report, names: &[&str], what: &str) {
    for name in names {
        assert_eq!(func(r, name).status, Status::Proved, "{what}: {name}\n{}", describe(r));
    }
}

fn mismatch(r: &Report, names: &[&str], what: &str) {
    for name in names {
        assert!(
            matches!(func(r, name).status, Status::Mismatch(_)),
            "{what}: {name}\n{}",
            describe(r)
        );
    }
}

/// The result of `name` rests on the routine `on` of the image, which is `how`.
fn rests(r: &Report, name: &str, on: &str, how: &str) -> bool {
    func(r, name).modulo.iter().any(|m| m.0 == on && m.1 == how)
}

/// The result of `name` is not a proof, and says that it rests on the routine `on`.
fn unproved_on(r: &Report, names: &[&str], on: &str, what: &str) {
    for name in names {
        let f = func(r, name);
        assert!(
            matches!(&f.status, Status::Inconclusive(m) if m.contains(on)) && !f.unconditional,
            "{what}: {name}\n{}",
            describe(r)
        );
    }
}

fn not_proved(r: &Report, names: &[&str], what: &str) {
    for name in names {
        assert!(
            !matches!(func(r, name).status, Status::Proved | Status::Bounded(_)),
            "{what}: {name}\n{}",
            describe(r)
        );
    }
}

/// The compilers' code for the functions that take the length of what they stored, with
/// the routines they call: proved at each level, whatever the compiler computed itself.
#[test]
fn compiled_lengths_are_proved() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("compiled");
    for (cc, target) in [(GCC, GCC_M4), ("clang", CLANG_M3)] {
        for opt in ["-O2", "-O3", "-Os"] {
            for file in ["lead.c", "fmt.c"] {
                let src = corpus(file);
                let name = format!("{cc}{opt}-{file}.o");
                let Some(obj) = compile(&dir, &name, cc, target, &["-std=gnu11", opt], &src) else {
                    continue;
                };
                let r = check(&linked(&dir, cc, target, &obj), &[src], &Given::default());
                assert!(!r.funcs.is_empty());
                for f in &r.funcs {
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{cc} {opt} {file}: {}\n{}",
                        f.name,
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// The code that returns the length without a call is the source's: every function of the
/// fixture is proved, those that compute the length themselves resting on no routine, the
/// others on the `strlen` of the image, proved to be one.
#[test]
fn folded_length_is_the_sources() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("folded");
    let obj = fixture(&dir, "lead.o", &[]);
    let image = linked(&dir, GCC, GCC_M4, &obj);
    let r = check_lead(&image);
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
    // Told nothing of a build that records nothing, the code that returns the length
    // without a call is the source's only if the program is hosted: not proved, no
    // difference, and the result says what to tell cverif.
    let unsaid = check(&image, &[corpus("lead.c")], &Given::default());
    assert!(!unsaid.has_mismatch(), "{}", describe(&unsaid));
    not_proved(&unsaid, FOLDED, "told nothing");
    assert!(
        FOLDED.iter().any(|name| {
            let why = func(&unsaid, name).status.detail();
            ["not_sure", "-fhosted", "-ffreestanding", "--options"]
                .iter()
                .all(|w| why.contains(w))
        }),
        "{}",
        describe(&unsaid)
    );
    for name in FOLDED.iter().chain(&["below"]) {
        let on: Vec<&str> = func(&r, name).modulo.iter().map(|m| m.0.as_str()).collect();
        assert!(!on.contains(&"strlen"), "{name}\n{}", describe(&r));
    }
    for name in CALLING.iter().chain(&[BOUND]) {
        let f = func(&r, name);
        assert!(
            f.modulo.iter().any(|m| m.0 == "strlen" && m.1 == "PROVED"),
            "{name}\n{}",
            describe(&r)
        );
        assert!(f.unconditional, "{name}\n{}", describe(&r));
    }
    assert!(func(&r, "strlen").library.is_some(), "{}", describe(&r));
}

/// A length one too many or one too few is a difference, for constant bytes, bytes known
/// by their ranges, a copied string and a constant array alike.  So is a length returned
/// without a call where the bytes do not give it: the second byte may be null (`maybe`), is
/// stored on one path only (`cond`), or no terminator is stored (`open`).
#[test]
fn length_one_off_is_rejected() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("one_off");
    for bad in ["1", "2"] {
        let obj = fixture(&dir, &format!("bad{bad}.o"), &[&format!("-DBAD={bad}")]);
        for link in [true, false] {
            let image = if link {
                linked(&dir, GCC, GCC_M4, &obj)
            } else {
                load(&obj)
            };
            let what = format!("BAD={bad} linked={link}");
            let r = check_lead(&image);
            mismatch(&r, FOLDED, &what);
            mismatch(&r, &["maybe", "cond", "open"], &what);
            if bad == "1" {
                mismatch(&r, &["below"], &what);
            }
            // (The functions the variant leaves alone.)
            proved(&r, &["off1", "off2", "offm"], &what);
        }
    }
}

/// The code is not the code of a source that gives another length: one that compares the
/// length with 3 where two bytes are known (the comparison computed, or left out after the
/// call), and one that moves the terminator back to the third byte and not the second.
#[test]
fn source_of_another_length_is_rejected() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("source");
    let obj = fixture(&dir, "lead.o", &[]);
    let image = linked(&dir, GCC, GCC_M4, &obj);
    for (src, wrong) in [("1", "below"), ("2", "cut"), ("3", BOUND)] {
        let defines = [("SRC", src)];
        let given = Given {
            defines: &defines,
            ..HOSTED
        };
        let r = check(&image, &[corpus("lead.c")], &given);
        let what = format!("SRC={src}");
        mismatch(&r, &[wrong], &what);
        let rest: Vec<&str> = (FOLDED.iter().chain(CALLING).chain(&["below", BOUND]))
            .copied()
            .filter(|n| *n != wrong)
            .collect();
        proved(&r, &rest, &what);
    }
}

/// Code that takes the length after the bytes stored (written by hand, see the head of this
/// file) and adds one too many or one too few, or starts one byte further than the bytes
/// stored, is never proved; nor is `strlen(out + 2) + 2` where the second byte may be null.
#[test]
fn length_after_the_stored_bytes() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("after");
    for off in ["1", "2", "3", "4"] {
        let obj = fixture(&dir, &format!("off{off}.o"), &[&format!("-DOFF={off}")]);
        for link in [true, false] {
            let image = if link {
                linked(&dir, GCC, GCC_M4, &obj)
            } else {
                load(&obj)
            };
            let what = format!("OFF={off} linked={link}");
            let r = check_lead(&image);
            if off == "1" {
                // (`off1` and `off2` compute the source's value here; they are not proved
                // either today, which is not what is wanted of them: `docs/limits.md`.)
                not_proved(&r, &["offm"], &what);
            } else {
                not_proved(&r, &["off1", "off2", "offm"], &what);
            }
        }
    }
}

/// A `strlen` in the image whose code is not one (it counts the terminator) lends its
/// callers nothing: it is a difference from what its name promises, and no function that
/// calls it is proved.  The functions that compute the length themselves do not call it.
#[test]
fn wrong_routine_lends_no_meaning() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("routine");
    let obj = fixture(&dir, "lead.o", &[]);
    let r = check_lead(&with_mini(&dir, &obj, &["-g0", "-DMUTANT=2"]));
    let routine = func(&r, "strlen");
    assert!(routine.library.is_some(), "{}", describe(&r));
    assert!(matches!(routine.status, Status::Mismatch(_)), "{}", describe(&r));
    not_proved(&r, CALLING, "wrong routine");
    for name in CALLING.iter().chain(&[BOUND]) {
        let f = func(&r, name);
        assert!(
            matches!(&f.status, Status::Inconclusive(m) if m.contains("strlen")),
            "{name}\n{}",
            describe(&r)
        );
        assert!(!f.unconditional, "{name}\n{}", describe(&r));
    }
    assert!(r.has_mismatch(), "{}", describe(&r));
    // The same with the routine that is one.
    let r = check_lead(&with_mini(&dir, &obj, &["-g0"]));
    assert_eq!(func(&r, "strlen").status, Status::Proved, "{}", describe(&r));
    proved(&r, CALLING, "right routine");
    proved(&r, FOLDED, "right routine");
    proved(&r, &[BOUND], "right routine");
}

/// In a freestanding program `strlen` is a function like another: the code that returns a
/// length without calling it is not proved (the call's result is whatever that function
/// returns), and the code that calls it is, the call being the source's.
#[test]
fn freestanding_gives_no_length() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("freestanding");
    let obj = fixture(&dir, "lead.o", &[]);
    let image = linked(&dir, GCC, GCC_M4, &obj);
    let given = Given {
        hosted: Some(false),
        ..Given::default()
    };
    let r = check(&image, &[corpus("lead.c")], &given);
    not_proved(&r, FOLDED, "freestanding");
    not_proved(&r, &["below", BOUND], "freestanding");
    proved(&r, CALLING, "freestanding");
    // The same where the image says so itself: the one unit that records its options (the
    // library linked in) was built with `-ffreestanding`.
    let r = check(&with_mini(&dir, &obj, &[]), &[corpus("lead.c")], &Given::default());
    not_proved(&r, FOLDED, "recorded freestanding");
    not_proved(&r, &["below", BOUND], "recorded freestanding");
    proved(&r, CALLING, "recorded freestanding");
    // And a wrong length is no more proved there than the right one.
    let obj = fixture(&dir, "bad1.o", &["-DBAD=1"]);
    let r = check(&linked(&dir, GCC, GCC_M4, &obj), &[corpus("lead.c")], &given);
    not_proved(&r, FOLDED, "freestanding BAD=1");
    not_proved(&r, &["maybe", "cond", "open", "below"], "freestanding BAD=1");
}

/// Where the program defines `strlen` itself, its definition decides.  A hosted program's is
/// the library's function (C11 7.1.3: the name is reserved): the lengths are proved where it
/// is one, and nothing that rests on the library's meaning is where it is not.  A
/// freestanding program's is its own: the code that returns 2 where the program's function
/// returns 3 is a difference.
#[test]
fn program_strlen_decides() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("program");
    let obj = fixture(&dir, "lead.o", &[]);
    let srcs = [corpus("lead.c"), mini()];
    let users: Vec<&str> = FOLDED.iter().chain(CALLING).copied().collect();

    // Hosted, a `strlen` that is one: everything is proved.
    let right = with_mini(&dir, &obj, &["-g0"]);
    let r = check(&right, &srcs, &HOSTED);
    proved(&r, &users, "hosted, right");
    proved(&r, &["below", BOUND, "strlen"], "hosted, right");

    // Hosted, a `strlen` that counts the terminator, in the source and in the binary: the
    // function is compiled as written, and no caller is proved on the library's meaning.
    let wrong = with_mini(&dir, &obj, &["-g0", "-DMUTANT=2"]);
    let mutant = [("MUTANT", "2")];
    let given = Given {
        defines: &mutant,
        ..HOSTED
    };
    let r = check(&wrong, &srcs, &given);
    proved(&r, &["strlen"], "hosted, wrong");
    not_proved(&r, &users, "hosted, wrong");
    not_proved(&r, &["below", BOUND], "hosted, wrong");

    // Freestanding, the same wrong `strlen`: the source's calls are of that function, and
    // the code that returns the library's length differs from it.
    let given = Given {
        defines: &mutant,
        hosted: Some(false),
    };
    let r = check(&wrong, &srcs, &given);
    mismatch(
        &r,
        &["tag", "one", "three", "cut", "bytes", "constant"],
        "freestanding, wrong",
    );
    not_proved(&r, &["copied"], "freestanding, wrong");
    proved(&r, CALLING, "freestanding, wrong");

    // Freestanding, a `strlen` that is one: no difference (the source's function is
    // followed where the binary makes no call).
    let given = Given {
        hosted: Some(false),
        ..Given::default()
    };
    let r = check(&right, &srcs, &given);
    assert!(!r.has_mismatch(), "freestanding, right\n{}", describe(&r));
    proved(&r, &["one", "three", "cut", "constant"], "freestanding, right");
    proved(&r, CALLING, "freestanding, right");
}

/// An object file that is not linked: the code that computes the length itself is proved
/// (it calls nothing whose code is missing), and nothing in it is a difference.  The code
/// that leaves out a test of what the routine it calls returns is not proved: the routine
/// is not in the input.
#[test]
fn unlinked_object() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("unlinked");
    let obj = fixture(&dir, "lead.o", &[]);
    let r = check_lead(&load(&obj));
    assert!(!r.has_mismatch(), "{}", describe(&r));
    proved(
        &r,
        &["one", "three", "below", "cut", "copied", "bytes", "constant"],
        "unlinked",
    );
    proved(&r, CALLING, "unlinked");
    assert!(
        matches!(&func(&r, BOUND).status, Status::Inconclusive(m) if m.contains("strlen")),
        "{}",
        describe(&r)
    );
}

// ----- strnlen: the least of the length and a bound ------------------------------------

/// The functions of `nlen.c` whose code in `nlen.S` returns the result without a call.
const N_FOLDED: &[&str] = &["n_below", "n_term", "n_equal", "n_var", "n_above", "n_copied"];
/// Those whose code calls `strnlen`; the last leaves out a test the bytes stored decide.
const N_CALLING: &[&str] = &["n_open", "n_maybe", "n_bound"];

/// `strnlen(p, n)` computed from the stores before the call, as `strlen(p)` is: the bound
/// where the bytes below it are not null, the length where the terminator is below the
/// bound, the least of the two for a bound that is not a constant.  The compilers' code
/// and the fixture's are proved, the code that makes no call resting on no routine.
#[test]
fn bounded_lengths_are_proved() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("bounded");
    let src = corpus("nlen.c");
    for (cc, target) in [(GCC, GCC_M4), ("clang", CLANG_M3)] {
        for opt in ["-O2", "-O3", "-Os"] {
            let name = format!("{cc}{opt}.o");
            let Some(obj) = compile(&dir, &name, cc, target, &["-std=gnu11", opt], &src) else {
                continue;
            };
            let r = check(&linked(&dir, cc, target, &obj), std::slice::from_ref(&src), &HOSTED);
            assert!(!r.funcs.is_empty());
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{cc} {opt}: {}\n{}", f.name, describe(&r));
            }
        }
    }
    let obj = assembled(&dir, "nlen.o", "nlen.S", &[]);
    let r = check(&linked(&dir, GCC, GCC_M4, &obj), std::slice::from_ref(&src), &HOSTED);
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
    for name in N_FOLDED.iter().chain(&["n_cmp"]) {
        assert!(
            func(&r, name).modulo.iter().all(|m| m.0 != "strnlen"),
            "{name}\n{}",
            describe(&r)
        );
    }
    for name in N_CALLING {
        assert!(rests(&r, name, "strnlen", "PROVED"), "{name}\n{}", describe(&r));
        assert!(func(&r, name).unconditional, "{name}\n{}", describe(&r));
    }
    // Not linked: the code that makes no call is proved all the same, and the code that
    // leaves out a test of what the routine it calls returns is not, without the routine.
    let r = check(&load(&obj), std::slice::from_ref(&src), &HOSTED);
    assert!(!r.has_mismatch(), "{}", describe(&r));
    proved(&r, N_FOLDED, "unlinked");
    proved(&r, &["n_cmp", "n_open", "n_maybe"], "unlinked");
    unproved_on(&r, &["n_bound"], "strnlen", "unlinked");
}

/// A result one too many or one too few is a difference, with a constant bound and with
/// another (the least of the bound and 3, or 1, where the length is 2).  So is a result
/// returned without a call where the bytes do not give it: the bound is above the bytes
/// stored and no terminator is (`n_open`), or the second byte may be null (`n_maybe`).  And
/// the code is not the code of a source with another bound, or that compares the result
/// with another one.
#[test]
fn bounded_length_one_off_is_rejected() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("bounded_one_off");
    let src = corpus("nlen.c");
    for bad in ["1", "2"] {
        let obj = assembled(&dir, &format!("bad{bad}.o"), "nlen.S", &[&format!("-DBAD={bad}")]);
        for link in [true, false] {
            let image = if link {
                linked(&dir, GCC, GCC_M4, &obj)
            } else {
                load(&obj)
            };
            let what = format!("BAD={bad} linked={link}");
            let r = check(&image, std::slice::from_ref(&src), &HOSTED);
            mismatch(&r, N_FOLDED, &what);
            mismatch(&r, &["n_open", "n_maybe"], &what);
            if bad == "1" {
                mismatch(&r, &["n_cmp"], &what);
            }
        }
    }
    let obj = assembled(&dir, "nlen.o", "nlen.S", &[]);
    let image = linked(&dir, GCC, GCC_M4, &obj);
    for (variant, wrong) in [("1", "n_below"), ("2", "n_cmp"), ("3", "n_bound")] {
        let defines = [("SRC", variant)];
        let given = Given {
            defines: &defines,
            ..HOSTED
        };
        let r = check(&image, std::slice::from_ref(&src), &given);
        let what = format!("SRC={variant}");
        mismatch(&r, &[wrong], &what);
        let rest: Vec<&str> = (N_FOLDED.iter().chain(N_CALLING).chain(&["n_cmp"]))
            .copied()
            .filter(|n| *n != wrong)
            .collect();
        proved(&r, &rest, &what);
    }
}

/// These results are those of the library's `strnlen`.  A routine of that name in the image
/// that is not one (it counts the terminator) is a difference from what its name promises,
/// and no function that calls it is proved; in a freestanding program the code that returns
/// a result without calling the function is not proved, right or wrong.
#[test]
fn bounded_length_is_the_librarys() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("bounded_library");
    let src = corpus("nlen.c");
    let obj = assembled(&dir, "nlen.o", "nlen.S", &[]);
    let r = check(
        &with_routines(&dir, &obj, &corpus("routines.c"), &["-g0", "-DWRONG=1"]),
        std::slice::from_ref(&src),
        &HOSTED,
    );
    let routine = func(&r, "strnlen");
    assert!(routine.library.is_some(), "{}", describe(&r));
    assert!(matches!(routine.status, Status::Mismatch(_)), "{}", describe(&r));
    unproved_on(&r, N_CALLING, "strnlen", "wrong routine");
    // The same with a routine that is one.
    let r = check(
        &with_routines(&dir, &obj, &corpus("routines.c"), &["-g0"]),
        std::slice::from_ref(&src),
        &HOSTED,
    );
    assert_eq!(func(&r, "strnlen").status, Status::Proved, "{}", describe(&r));
    proved(&r, N_FOLDED, "right routine");
    proved(&r, N_CALLING, "right routine");

    let freestanding = Given {
        hosted: Some(false),
        ..Given::default()
    };
    let r = check(
        &linked(&dir, GCC, GCC_M4, &obj),
        std::slice::from_ref(&src),
        &freestanding,
    );
    not_proved(&r, N_FOLDED, "freestanding");
    not_proved(&r, &["n_cmp", "n_bound"], "freestanding");
    proved(&r, &["n_open", "n_maybe"], "freestanding");
    let bad = assembled(&dir, "bad1.o", "nlen.S", &["-DBAD=1"]);
    let r = check(
        &linked(&dir, GCC, GCC_M4, &bad),
        std::slice::from_ref(&src),
        &freestanding,
    );
    not_proved(&r, N_FOLDED, "freestanding BAD=1");
    not_proved(&r, &["n_open", "n_maybe", "n_cmp"], "freestanding BAD=1");
}

// ----- a local array of which the bytes after the string are never stored -----------------

/// The functions of `local.c` whose code in `local.S` makes no call of `strlen`.
const L_FOLDED: &[&str] = &["l_len", "l_pass", "l_two", "l_later"];

fn check_local(image: &Image, given: &Given) -> Report {
    check(image, &[corpus("local.c")], given)
}

/// The string is built in the first bytes of a local array, its length taken, and the array
/// handed to a callee: the bytes after the terminator are indeterminate, before the call of
/// `strlen` and after it, whether the code makes that call or not, and the callee is given
/// the same on both sides.  The compilers' code and the fixture's are proved; so is code
/// that stores into those bytes before the first callee is given the array.
#[test]
fn local_array_lengths_are_proved() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("local");
    let src = corpus("local.c");
    for (cc, target) in [(GCC, GCC_M4), ("clang", CLANG_M3)] {
        for opt in ["-O2", "-O3", "-Os"] {
            let name = format!("{cc}{opt}.o");
            let Some(obj) = compile(&dir, &name, cc, target, &["-std=gnu11", opt], &src) else {
                continue;
            };
            let r = check_local(&linked(&dir, cc, target, &obj), &HOSTED);
            assert!(!r.funcs.is_empty());
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{cc} {opt}: {}\n{}", f.name, describe(&r));
            }
        }
    }
    for defs in [&[][..], &["-DSTRAY=1"]] {
        let obj = assembled(&dir, &format!("local{}.o", defs.concat()), "local.S", defs);
        let r = check_local(&linked(&dir, GCC, GCC_M4, &obj), &HOSTED);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{defs:?}: {}\n{}", f.name, describe(&r));
        }
        for name in L_FOLDED {
            assert!(
                func(&r, name).modulo.iter().all(|m| m.0 != "strlen"),
                "{defs:?}: {name}\n{}",
                describe(&r)
            );
        }
        assert!(rests(&r, "l_kept", "strlen", "PROVED"), "{defs:?}\n{}", describe(&r));
        // Not linked: nothing is a difference (what calls a function the object only names
        // is not proved where the source's `strlen` had to be read as the library's).
        let r = check_local(&load(&obj), &HOSTED);
        assert!(!r.has_mismatch(), "{defs:?} unlinked\n{}", describe(&r));
        proved(&r, &["l_cmp", "l_kept"], "unlinked");
    }
}

/// Every byte the source stored is what the callee must be given: a digit one too many, a
/// terminator that is not stored, a byte stored after the length is taken that the code
/// leaves out or stores elsewhere, and a store between two callees, of which the first may
/// have left there what the second reads, are differences.  So is a length one too many
/// passed or returned.  And the code is not the code of a source that stores one more byte,
/// or another value.
#[test]
fn local_array_bytes_are_compared() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("local_bytes");
    for (bad, wrong, right) in [
        (
            "1",
            &["l_len", "l_pass", "l_two", "l_later", "l_cmp", "l_kept"][..],
            &[][..],
        ),
        ("2", &["l_len", "l_pass", "l_two", "l_later"], &["l_cmp", "l_kept"]),
    ] {
        let obj = assembled(&dir, &format!("bad{bad}.o"), "local.S", &[&format!("-DBAD={bad}")]);
        for link in [true, false] {
            let image = if link {
                linked(&dir, GCC, GCC_M4, &obj)
            } else {
                load(&obj)
            };
            let what = format!("BAD={bad} linked={link}");
            let r = check_local(&image, &HOSTED);
            mismatch(&r, wrong, &what);
            proved(&r, right, &what);
        }
    }
    let obj = assembled(&dir, "stray2.o", "local.S", &["-DSTRAY=2"]);
    let r = check_local(&linked(&dir, GCC, GCC_M4, &obj), &HOSTED);
    mismatch(&r, &["l_two"], "STRAY=2");
    proved(&r, &["l_len", "l_pass", "l_later", "l_cmp", "l_kept"], "STRAY=2");

    let obj = assembled(&dir, "local.o", "local.S", &[]);
    let image = linked(&dir, GCC, GCC_M4, &obj);
    for (variant, wrong) in [("1", "l_len"), ("2", "l_later")] {
        let defines = [("SRC", variant)];
        let given = Given {
            defines: &defines,
            ..HOSTED
        };
        let r = check_local(&image, &given);
        let what = format!("SRC={variant}");
        mismatch(&r, &[wrong], &what);
        let rest: Vec<&str> = (L_FOLDED.iter().chain(&["l_cmp", "l_kept"]))
            .copied()
            .filter(|n| *n != wrong)
            .collect();
        proved(&r, &rest, &what);
    }
}

/// The length the code computes is that of the library's `strlen`: where the image's routine
/// of that name is not one, the function that calls it is not proved; and in a freestanding
/// program the code that makes no call of the function the source calls is not proved,
/// right or wrong.
#[test]
fn local_array_length_is_the_librarys() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("local_library");
    let obj = assembled(&dir, "local.o", "local.S", &[]);
    let r = check_local(&with_mini(&dir, &obj, &["-g0", "-DMUTANT=2"]), &HOSTED);
    assert!(
        matches!(func(&r, "strlen").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    unproved_on(&r, &["l_kept"], "strlen", "wrong routine");
    proved(&r, L_FOLDED, "wrong routine");
    let r = check_local(&with_mini(&dir, &obj, &["-g0"]), &HOSTED);
    proved(&r, L_FOLDED, "right routine");
    proved(&r, &["l_cmp", "l_kept", "strlen"], "right routine");

    let freestanding = Given {
        hosted: Some(false),
        ..Given::default()
    };
    let r = check_local(&linked(&dir, GCC, GCC_M4, &obj), &freestanding);
    not_proved(&r, L_FOLDED, "freestanding");
    proved(&r, &["l_kept"], "freestanding");
    let bad = assembled(&dir, "bad1.o", "local.S", &["-DBAD=1"]);
    let r = check_local(&linked(&dir, GCC, GCC_M4, &bad), &freestanding);
    not_proved(&r, L_FOLDED, "freestanding BAD=1");
    not_proved(&r, &["l_cmp", "l_kept"], "freestanding BAD=1");
}

// ----- the length taken again after the function appended to the string -------------------

/// The functions of `grown.c` whose code in `grown.S` calls `strlen` once and returns its
/// value plus what they appended.
const G_FOLDED: &[&str] = &[
    "a_one", "a_ptr", "a_cut", "a_cond", "a_twice", "a_cpy", "a_str", "a_beside", "a_within",
];
/// Those whose code calls `strlen` again: the first length does not give the second.
const G_CALLING: &[&str] = &[
    "a_two", "a_var", "a_open", "a_alias", "a_after", "a_call", "a_below", "a_reach", "a_vol", "a_other",
];
/// The one with its string in a local array, which calls again as well.
const G_LOCAL: &str = "a_local";

fn check_grown(image: &Image, given: &Given) -> Report {
    check(image, &[corpus("grown.c")], given)
}

/// `n = strlen(p); p[n] = 'x'; p[n + 1] = 0; return strlen(p);` returned as `n + 1` after one
/// call: the bytes the first call counted are not null and nothing stored to them since, so
/// the second length is the first plus that of what was appended.  So it is next to a local
/// a callee was given, and for a string that may be in such a local, where nothing else
/// stores to the local.  The compilers' code and the fixture's are proved, and so is code
/// that adds two after two characters, which GCC does not write; each proof rests on the
/// image's `strlen`, which the code calls.
#[test]
fn appended_lengths_are_proved() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("grown");
    let src = corpus("grown.c");
    for (cc, target) in [(GCC, GCC_M4), ("clang", CLANG_M3)] {
        for opt in ["-O1", "-O2", "-O3", "-Os"] {
            let name = format!("{cc}{opt}.o");
            let Some(obj) = compile(&dir, &name, cc, target, &["-std=gnu11", opt], &src) else {
                continue;
            };
            let r = check_grown(&linked(&dir, cc, target, &obj), &HOSTED);
            assert!(!r.funcs.is_empty());
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{cc} {opt}: {}\n{}", f.name, describe(&r));
            }
        }
    }
    for defs in [&[][..], &["-DFOLD=1"]] {
        let obj = assembled(&dir, &format!("grown{}.o", defs.concat()), "grown.S", defs);
        let r = check_grown(&linked(&dir, GCC, GCC_M4, &obj), &HOSTED);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{defs:?}: {}\n{}", f.name, describe(&r));
        }
        for name in G_FOLDED.iter().chain(G_CALLING) {
            assert!(
                rests(&r, name, "strlen", "PROVED"),
                "{defs:?}: {name}\n{}",
                describe(&r)
            );
        }
        // Not linked: the code that calls `strlen` as often as the source is proved, and the
        // code that calls it once is not (the routine's code is not there to be the
        // library's), without being a difference.
        let r = check_grown(&load(&obj), &HOSTED);
        assert!(!r.has_mismatch(), "{defs:?} unlinked\n{}", describe(&r));
        not_proved(&r, G_FOLDED, "unlinked");
        // (`a_two` calls once with FOLD=1.)
        let calling: Vec<&str> = (G_CALLING.iter().copied())
            .filter(|n| *n != "a_two" || defs.is_empty())
            .collect();
        proved(&r, &calling, "unlinked");
        proved(&r, &[G_LOCAL], "unlinked");
    }
}

/// The second length is the first plus what was appended only where the first call's bytes
/// are still there and the bytes appended say so.  One too many is a difference, on the path
/// that appended nothing as well.  Code that leaves the second call out and adds one is not
/// the source's where the character appended may be null, where no terminator is stored,
/// where a store through another pointer (a volatile one too) or below the end may have cut
/// the string, where a function is called in between, where the first length is that of
/// another string, and where two characters were appended; nor is code that takes the
/// second length to be no less than the first where a local the string may be in was stored
/// to.  And the code is not the code of a source that appends another character, or adds
/// one to the length.
#[test]
fn appended_lengths_are_compared() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("grown_bad");
    for (bad, wrong, right) in [("1", G_FOLDED, G_CALLING), ("2", G_CALLING, G_FOLDED)] {
        let obj = assembled(&dir, &format!("bad{bad}.o"), "grown.S", &[&format!("-DBAD={bad}")]);
        for link in [true, false] {
            let image = if link {
                linked(&dir, GCC, GCC_M4, &obj)
            } else {
                load(&obj)
            };
            let what = format!("BAD={bad} linked={link}");
            let r = check_grown(&image, &HOSTED);
            mismatch(&r, wrong, &what);
            proved(&r, &[G_LOCAL], &what);
            if link {
                proved(&r, right, &what);
            }
        }
    }
    let obj = assembled(&dir, "grown.o", "grown.S", &[]);
    let image = linked(&dir, GCC, GCC_M4, &obj);
    for (variant, wrong) in [("1", "a_one"), ("2", "a_cond")] {
        let defines = [("SRC", variant)];
        let given = Given {
            defines: &defines,
            ..HOSTED
        };
        let r = check_grown(&image, &given);
        let what = format!("SRC={variant}");
        mismatch(&r, &[wrong], &what);
        let rest: Vec<&str> = (G_FOLDED.iter().chain(G_CALLING).chain(&[G_LOCAL]))
            .copied()
            .filter(|n| *n != wrong)
            .collect();
        proved(&r, &rest, &what);
    }
}

/// The first length is the library's `strlen`'s: where the image's routine of that name is
/// not one, nothing that calls it is proved.  And in a freestanding program, where a call of
/// `strlen` is a call of some function, the code that makes one call where the source makes
/// two is not proved, right or wrong; the code that makes both is.
#[test]
fn appended_length_is_the_librarys() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("grown_library");
    let obj = assembled(&dir, "grown.o", "grown.S", &[]);
    let r = check_grown(&with_mini(&dir, &obj, &["-g0", "-DMUTANT=2"]), &HOSTED);
    assert!(
        matches!(func(&r, "strlen").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    unproved_on(&r, G_FOLDED, "strlen", "wrong routine");
    unproved_on(&r, G_CALLING, "strlen", "wrong routine");
    let r = check_grown(&with_mini(&dir, &obj, &["-g0"]), &HOSTED);
    proved(&r, G_FOLDED, "right routine");
    proved(&r, G_CALLING, "right routine");
    proved(&r, &[G_LOCAL, "strlen"], "right routine");

    let freestanding = Given {
        hosted: Some(false),
        ..Given::default()
    };
    let r = check_grown(&linked(&dir, GCC, GCC_M4, &obj), &freestanding);
    not_proved(&r, G_FOLDED, "freestanding");
    proved(&r, G_CALLING, "freestanding");
    let bad = assembled(&dir, "bad1.o", "grown.S", &["-DBAD=1"]);
    let r = check_grown(&linked(&dir, GCC, GCC_M4, &bad), &freestanding);
    not_proved(&r, G_FOLDED, "freestanding BAD=1");
}

// ----- `strcat` to a string the function stored, made `strcpy` to its end ------------------

/// The functions of `cat.c` whose code in `cat.S` calls `strcpy` with the end of the string
/// they stored for a destination, where the source calls `strcat`.
const C_COPIED: &[&str] = &[
    "c_plain", "c_stores", "c_digit", "c_empty", "c_beyond", "c_local", "c_glob", "c_twice", "c_len", "c_long",
];
/// Those whose code calls `strcat` as the source does.
const C_CALLING: &[&str] = &[
    "c_ret",
    "c_unknown",
    "c_maybe",
    "c_kept",
    "c_alias",
    "c_call",
    "c_way",
    "c_other",
];

fn check_cat(image: &Image, given: &Given) -> Report {
    check(image, &[corpus("cat.c")], given)
}

/// `strcpy(p, "ab"); strcat(p, s);` compiled as the stores of the two characters and
/// `strcpy(p + 2, s)`: the source knows where the string `strcat` appends to ends (after
/// constants, or a digit that cannot be null), so the call writes what `strcpy` to that end
/// writes, and the terminator that call overwrites need not have been stored.  The
/// compilers' code and the fixture's are proved, each on the image's
/// `strcpy` where the code calls it; so is code that copies the literal with a call of
/// `strcpy` and then calls `strcat`, and code that calls `strcpy` and returns the
/// destination where the source returns what `strcat` returns.
#[test]
fn strcat_to_a_known_end_is_proved() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("cat");
    let src = corpus("cat.c");
    for (cc, target) in [(GCC, GCC_M4), ("clang", CLANG_M3)] {
        for opt in ["-O1", "-O2", "-O3", "-Os"] {
            let name = format!("{cc}{opt}.o");
            let Some(obj) = compile(&dir, &name, cc, target, &["-std=gnu11", opt], &src) else {
                continue;
            };
            let r = check_cat(&linked(&dir, cc, target, &obj), &HOSTED);
            assert!(!r.funcs.is_empty());
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{cc} {opt}: {}\n{}", f.name, describe(&r));
            }
        }
    }
    for defs in [&[][..], &["-DFOLD=1"]] {
        let obj = assembled(&dir, &format!("cat{}.o", defs.concat()), "cat.S", defs);
        let r = check_cat(&linked(&dir, GCC, GCC_M4, &obj), &HOSTED);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{defs:?}: {}\n{}", f.name, describe(&r));
        }
        for name in C_COPIED {
            assert!(
                rests(&r, name, "strcpy", "PROVED"),
                "{defs:?}: {name}\n{}",
                describe(&r)
            );
        }
        // Not linked: the code that calls `strcpy` for the source's `strcat` is not proved
        // (there is no code of `strcpy` to be the library's), without being a difference.
        let r = check_cat(&load(&obj), &HOSTED);
        assert!(!r.has_mismatch(), "{defs:?} unlinked\n{}", describe(&r));
        not_proved(&r, C_COPIED, "unlinked");
        proved(&r, &["c_unknown", "c_maybe"], "unlinked");
    }
}

/// What the callee is given is compared as for any call: a destination one byte beyond the
/// end of the string, a character of the string that is another or is not stored, a byte
/// stored beyond the terminator that is left out, and another string to copy are
/// differences.  `strcpy` beyond the destination is not `strcat` where the source does not
/// know the string there (nothing stored, a byte that may be null, the string stored
/// through another pointer, a store through another pointer or a call since, the string
/// stored on one way only), nor is its result the result of `strcat`.  And the code is not
/// the code of a source that stores a longer string, appends to the string it stored, or
/// stores a character that may be null where the code's cannot.
#[test]
fn strcat_to_a_known_end_is_compared() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("cat_bad");
    let all: Vec<&str> = C_COPIED.iter().chain(C_CALLING).copied().collect();
    for (bad, wrong) in [
        ("1", C_COPIED),
        (
            "2",
            &[
                "c_plain", "c_stores", "c_digit", "c_beyond", "c_local", "c_glob", "c_twice", "c_len", "c_long",
                "c_ret", "c_alias", "c_call", "c_other",
            ][..],
        ),
        ("3", &["c_local", "c_twice"]),
        ("4", &["c_unknown", "c_maybe", "c_alias", "c_call", "c_way", "c_other"]),
        ("5", &["c_ret"]),
    ] {
        let obj = assembled(&dir, &format!("bad{bad}.o"), "cat.S", &[&format!("-DBAD={bad}")]);
        let r = check_cat(&linked(&dir, GCC, GCC_M4, &obj), &HOSTED);
        let what = format!("BAD={bad}");
        mismatch(&r, wrong, &what);
        let right: Vec<&str> = all.iter().copied().filter(|n| !wrong.contains(n)).collect();
        proved(&r, &right, &what);
        // Not linked: a difference all the same, or at least no proof.
        let r = check_cat(&load(&obj), &HOSTED);
        not_proved(&r, wrong, &format!("{what} unlinked"));
    }
    let obj = assembled(&dir, "cat.o", "cat.S", &[]);
    let image = linked(&dir, GCC, GCC_M4, &obj);
    for (variant, wrong) in [("1", "c_plain"), ("2", "c_other"), ("3", "c_digit")] {
        let defines = [("SRC", variant)];
        let given = Given {
            defines: &defines,
            ..HOSTED
        };
        let r = check_cat(&image, &given);
        let what = format!("SRC={variant}");
        mismatch(&r, &[wrong], &what);
        let rest: Vec<&str> = all.iter().copied().filter(|n| *n != wrong).collect();
        proved(&r, &rest, &what);
    }
}

/// The routine the code calls for `strcat` is the library's `strcpy` only where its code is
/// proved to be: with a routine of that name that leaves the terminator out, nothing that
/// calls it is proved.  And in a freestanding program, where `strcat` is a function like
/// another, code that calls `strcpy` for it is not proved.
#[test]
fn strcat_to_a_known_end_is_the_librarys() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("cat_library");
    let obj = assembled(&dir, "cat.o", "cat.S", &[]);
    let r = check_cat(
        &with_routines(&dir, &obj, &corpus("routines.c"), &["-g0", "-DWRONG=2"]),
        &HOSTED,
    );
    let routine = func(&r, "strcpy");
    assert!(routine.library.is_some(), "{}", describe(&r));
    assert!(matches!(routine.status, Status::Mismatch(_)), "{}", describe(&r));
    unproved_on(&r, C_COPIED, "strcpy", "wrong routine");
    unproved_on(&r, &["c_kept"], "strcpy", "wrong routine");
    proved(&r, &["c_ret", "c_unknown", "c_maybe", "c_other"], "wrong routine");
    let r = check_cat(&with_routines(&dir, &obj, &corpus("routines.c"), &["-g0"]), &HOSTED);
    proved(&r, C_COPIED, "right routine");
    proved(&r, C_CALLING, "right routine");
    proved(&r, &["strcpy", "strcat"], "right routine");

    let freestanding = Given {
        hosted: Some(false),
        ..Given::default()
    };
    let r = check_cat(&linked(&dir, GCC, GCC_M4, &obj), &freestanding);
    not_proved(&r, C_COPIED, "freestanding");
    // (Nor is `c_kept`, which passes `strcat` what `strcpy` returned.)
    not_proved(&r, &["c_kept"], "freestanding");
    proved(&r, &["c_unknown", "c_maybe"], "freestanding");
    let bad = assembled(&dir, "bad1.o", "cat.S", &["-DBAD=1"]);
    let r = check_cat(&linked(&dir, GCC, GCC_M4, &bad), &freestanding);
    not_proved(&r, C_COPIED, "freestanding BAD=1");
}

// ----- `strcat` of a literal to a string of unknown length, made `strlen` and stores -------

/// The functions of `lit.c` whose code in `lit.S` calls `strlen` for the end of the string
/// the source's `strcat` appends a literal to, and stores the characters there.
const T_READING: &[&str] = &[
    "t_one", "t_two", "t_ret", "t_long", "t_len", "t_twice", "t_after", "t_both", "t_local", "t_loclen", "t_store",
    "t_call", "t_glob", "t_cond", "t_arr", "t_other", "t_cut", "t_cuts",
];
/// Those whose code makes no call for it: the end of the string is where the function
/// stored it, or the literal is empty.
const T_FOLDED: &[&str] = &["t_digit", "t_empty"];
/// The one that appends a string that is no literal, and calls `strcat`.
const T_CALLING: &str = "t_var";

fn check_lit(image: &Image, given: &Given) -> Report {
    check(image, &[corpus("lit.c")], given)
}

/// The functions of `lit.c` but `but`.
fn lit_but(but: &[&str]) -> Vec<&'static str> {
    (T_READING.iter().chain(T_FOLDED).chain(&[T_CALLING]))
        .copied()
        .filter(|n| !but.contains(n))
        .collect()
}

/// `strcat(d, "xy")` compiled as `n = strlen(d)` and the stores of `'x'`, `'y'` and the
/// terminator at `d + n`: the source's call reads the string at `d` to its terminator as
/// that call of `strlen` does, and stores those three bytes at its end, which the call
/// names for the binary's value to be compared with.  A later `strlen(d)` is that length
/// plus two, a second literal goes two bytes further, and the length taken before is the
/// one the call found.  An empty literal is nothing appended, which is what the compilers
/// make of it.  The compilers' code is proved at each level (GCC's `-Os` calls `strcat`),
/// and the fixtures of GCC's `-O2` and `-Os`, each on the image's `strlen` or `strcat`
/// where the code calls it.
#[test]
fn literal_appended_is_proved() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("lit");
    let src = corpus("lit.c");
    for (cc, target) in [(GCC, GCC_M4), ("clang", CLANG_M3)] {
        for opt in ["-O1", "-O2", "-O3", "-Os"] {
            let name = format!("{cc}{opt}.o");
            let Some(obj) = compile(&dir, &name, cc, target, &["-std=gnu11", opt], &src) else {
                continue;
            };
            let r = check_lit(&linked(&dir, cc, target, &obj), &Given::default());
            assert!(!r.funcs.is_empty());
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{cc} {opt}: {}\n{}", f.name, describe(&r));
            }
        }
    }
    for defs in [&[][..], &["-DAGAIN=1"]] {
        let obj = assembled(&dir, &format!("lit{}.o", defs.concat()), "lit.S", defs);
        let r = check_lit(&linked(&dir, GCC, GCC_M4, &obj), &Given::default());
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{defs:?}: {}\n{}", f.name, describe(&r));
        }
        for name in T_READING {
            assert!(
                rests(&r, name, "strlen", "PROVED"),
                "{defs:?}: {name}\n{}",
                describe(&r)
            );
        }
        assert!(rests(&r, "t_long", "memcpy", "PROVED"), "{}", describe(&r));
        // Not linked: the code that calls `strlen` for the source's `strcat` is not proved
        // (there is no code of `strlen` to be the library's), without being a difference.
        let r = check_lit(&load(&obj), &Given::default());
        assert!(!r.has_mismatch(), "{defs:?} unlinked\n{}", describe(&r));
        not_proved(&r, T_READING, "unlinked");
        proved(&r, T_FOLDED, "unlinked");
        proved(&r, &[T_CALLING], "unlinked");
    }
    // The code that calls `strcat`, and code that calls `strcpy` to the end of the string
    // it stored where the source appends a literal to it.
    for defs in [&[][..], &["-DCPY=1"]] {
        let obj = assembled(&dir, &format!("lits{}.o", defs.concat()), "lits.S", defs);
        let r = check_lit(&linked(&dir, GCC, GCC_M4, &obj), &Given::default());
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{defs:?}: {}\n{}", f.name, describe(&r));
        }
        for name in lit_but(if defs.is_empty() {
            &["t_empty"]
        } else {
            &["t_empty", "t_digit"]
        }) {
            assert!(
                rests(&r, name, "strcat", "PROVED"),
                "{defs:?}: {name}\n{}",
                describe(&r)
            );
        }
        if !defs.is_empty() {
            assert!(rests(&r, "t_digit", "strcpy", "PROVED"), "{}", describe(&r));
        }
    }
}

/// What the code stores is compared with what `strcat` writes, byte by byte, at the end the
/// binary's `strlen` found: the characters one byte beyond it, no terminator, another
/// character, the second literal over the first and the literal of the other way are
/// differences.  So are a length returned that is one more, a length taken before the
/// store or the call that may change the string, a call of `strlen` and nothing stored
/// where the source appends a string that is no literal, the length of the string
/// appended to where the source's is another string's or the string was cut since, and a
/// null character stored where the source appends an empty literal.  Code
/// that calls `strcat` is compared as a call: another destination, another literal, a
/// literal in memory that can be written, and a constant array of other characters.  And
/// neither code is the code of a source that appends another literal or returns another
/// length.
#[test]
fn literal_appended_is_compared() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("lit_bad");
    let stored = lit_but(&["t_empty", T_CALLING]);
    let kept = lit_but(&["t_loclen", "t_empty", T_CALLING]);
    let lengths = &["t_len", "t_after", "t_both", "t_loclen"][..];
    for (defs, wrong) in [
        (&["-DBAD=1"][..], &stored[..]),
        (&["-DBAD=2"], &kept[..]),
        (&["-DBAD=3"], &kept[..]),
        (&["-DBAD=4"], lengths),
        (&["-DBAD=4", "-DAGAIN=1"], lengths),
        (&["-DBAD=5"], &["t_store", "t_call"]),
        (&["-DBAD=6"], &["t_twice", "t_cond"]),
        (&["-DBAD=7"], &[T_CALLING]),
        (&["-DBAD=8"], &["t_other", "t_cut", "t_cuts"]),
        (&["-DBAD=9"], &["t_empty"]),
    ] {
        let obj = assembled(&dir, &format!("lit{}.o", defs.concat()), "lit.S", defs);
        let r = check_lit(&linked(&dir, GCC, GCC_M4, &obj), &Given::default());
        let what = format!("lit.S {defs:?}");
        mismatch(&r, wrong, &what);
        proved(&r, &lit_but(wrong), &what);
        // Not linked: a difference all the same, or at least no proof.
        let r = check_lit(&load(&obj), &Given::default());
        not_proved(&r, wrong, &format!("{what} unlinked"));
    }
    let literal = lit_but(&["t_one", "t_long", "t_twice", "t_cond", "t_arr", "t_empty", T_CALLING]);
    let writable = lit_but(&["t_arr", "t_empty", T_CALLING]);
    for (defs, wrong) in [
        (&["-DBAD=1"][..], &["t_two", "t_len"][..]),
        (&["-DBAD=2"], &literal[..]),
        (&["-DBAD=3"], &writable[..]),
        (&["-DBAD=4"], &["t_after"]),
        (&["-DBAD=1", "-DCPY=1"], &["t_two", "t_len", "t_digit"]),
    ] {
        let obj = assembled(&dir, &format!("lits{}.o", defs.concat()), "lits.S", defs);
        let r = check_lit(&linked(&dir, GCC, GCC_M4, &obj), &Given::default());
        let what = format!("lits.S {defs:?}");
        mismatch(&r, wrong, &what);
        proved(&r, &lit_but(wrong), &what);
    }
    // The constant array of the image holds other characters than the source's: what the
    // routine appends is not what the source's call does (and the array is a difference of
    // the data).
    let obj = assembled(&dir, "lits-DBAD=5.o", "lits.S", &["-DBAD=5"]);
    let r = check_lit(&linked(&dir, GCC, GCC_M4, &obj), &Given::default());
    not_proved(&r, &["t_arr"], "lits.S BAD=5");
    proved(&r, &lit_but(&["t_arr"]), "lits.S BAD=5");

    for file in ["lit.S", "lits.S"] {
        let obj = assembled(&dir, &format!("{file}.o"), file, &[]);
        let image = linked(&dir, GCC, GCC_M4, &obj);
        for (variant, wrong) in [("1", "t_two"), ("2", "t_len"), ("3", "t_twice")] {
            let defines = [("SRC", variant)];
            let given = Given {
                defines: &defines,
                ..Given::default()
            };
            let r = check_lit(&image, &given);
            let what = format!("{file} SRC={variant}");
            mismatch(&r, &[wrong], &what);
            proved(&r, &lit_but(&[wrong]), &what);
        }
    }
}

/// The routine the code calls for the end of the string is the library's `strlen` only
/// where its code is proved to be: with a routine of that name that counts the terminator,
/// nothing that calls it is proved; nor is anything that calls a `strcat` that leaves the
/// terminator out.  And in a freestanding program, where `strcat` is a function like
/// another, code that calls `strlen` and stores the characters for it is not proved.
#[test]
fn literal_appended_is_the_librarys() {
    if !have_gnu() {
        return;
    }
    let dir = Scratch::new("lit_library");
    let obj = assembled(&dir, "lit.o", "lit.S", &[]);
    let calls = assembled(&dir, "lits.o", "lits.S", &[]);
    let routines = corpus("routines.c");
    let r = check_lit(
        &with_routines(&dir, &obj, &routines, &["-g0", "-DWRONG=3"]),
        &Given::default(),
    );
    let routine = func(&r, "strlen");
    assert!(routine.library.is_some(), "{}", describe(&r));
    assert!(matches!(routine.status, Status::Mismatch(_)), "{}", describe(&r));
    unproved_on(&r, T_READING, "strlen", "wrong strlen");
    proved(&r, T_FOLDED, "wrong strlen");
    proved(&r, &[T_CALLING], "wrong strlen");
    let r = check_lit(
        &with_routines(&dir, &calls, &routines, &["-g0", "-DWRONG=4"]),
        &Given::default(),
    );
    let routine = func(&r, "strcat");
    assert!(routine.library.is_some(), "{}", describe(&r));
    assert!(matches!(routine.status, Status::Mismatch(_)), "{}", describe(&r));
    unproved_on(&r, &lit_but(&["t_empty"]), "strcat", "wrong strcat");
    proved(&r, &["t_empty"], "wrong strcat");
    for (what, obj) in [("lit.S", &obj), ("lits.S", &calls)] {
        let r = check_lit(&with_routines(&dir, obj, &routines, &["-g0"]), &Given::default());
        proved(&r, &lit_but(&[]), what);
        proved(&r, &["strlen", "strcat"], what);
    }

    let freestanding = Given {
        hosted: Some(false),
        ..Given::default()
    };
    let r = check_lit(&linked(&dir, GCC, GCC_M4, &obj), &freestanding);
    not_proved(&r, T_READING, "freestanding");
    not_proved(&r, T_FOLDED, "freestanding");
    proved(&r, &[T_CALLING], "freestanding");
    let bad = assembled(&dir, "bad1.o", "lit.S", &["-DBAD=1"]);
    let r = check_lit(&linked(&dir, GCC, GCC_M4, &bad), &freestanding);
    not_proved(&r, T_READING, "freestanding BAD=1");
    not_proved(&r, T_FOLDED, "freestanding BAD=1");
}
