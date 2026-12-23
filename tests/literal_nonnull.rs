//! The address of an object or of a function is not a null pointer (C11 6.3.2.3p3), also
//! where the image has no copy of the object: a string literal whose only use was a test
//! the compiler deleted (issue #238), a constant folded into the code, an object defined
//! elsewhere.  The source then has a symbol of its own for the address, and a test of it
//! for null is decided as C decides it.  A weak symbol's address may be null, and nothing
//! is said of a pointer that left the object.  Each case comes with a wrong binary that
//! must still be rejected.
//!
//! Needs `arm-none-eabi-gcc` (and uses clang when it can target ARMv7-M); skipped without.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

struct Cc {
    name: &'static str,
    flags: &'static [&'static str],
    /// The optimisation levels the tests build at, each with the options it needs.
    levels: &'static [&'static [&'static str]],
}

/// (A core that divides: the reproducer's `v % 10` is then no call of a libgcc routine,
/// whose verification would take most of the time.  `-fno-optimize-strlen`: at `-O2` GCC
/// works out the `strlen` of the bytes `fmt` has just stored, which is another matter than
/// the one tested here.)
const GCC: Cc = Cc {
    name: "arm-none-eabi-gcc",
    flags: &["-mthumb", "-mcpu=cortex-m3"],
    levels: &[&["-Os"], &["-O2", "-fno-optimize-strlen"], &["-O1"], &["-O0"]],
};
const CLANG: Cc = Cc {
    name: "clang",
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb"],
    levels: &[&["-Os"], &["-O2"], &["-O0"]],
};

fn have(cc: &Cc) -> bool {
    toolchain::available(cc.name, cc.flags, cc.name)
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/literal_nonnull")
        .join(name)
}

/// A file name of its own, so that tests running at the same time share nothing.
fn scratch(ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("literal_nonnull");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!(
        "{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

fn compile(cc: &Cc, src: &Path, flags: &[&str]) -> PathBuf {
    let obj = scratch("o");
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
    obj
}

/// The object file of `src`, with the library routines it calls (`support/minilib.rs`).
fn build(cc: &Cc, src: &Path, flags: &[&str]) -> Image {
    let obj = compile(cc, src, flags);
    let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    image
}

/// The units `srcs` linked into an executable: a weak symbol none of them defines is left
/// undefined, at address zero.  None (after a `skipping` line) without the GNU linker.
fn link(cc: &Cc, srcs: &[PathBuf], flags: &[&str]) -> Option<Image> {
    let objs: Vec<PathBuf> = srcs.iter().map(|s| compile(cc, s, flags)).collect();
    let elf = scratch("elf");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/lib/link.ld");
    let linked = toolchain::run_or_skip(
        Command::new("arm-none-eabi-ld")
            .arg("-T")
            .arg(script)
            .args(&objs)
            .arg("-o")
            .arg(&elf),
        "the linked image",
    )
    .is_some();
    let image = linked.then(|| Image::from_elf(&std::fs::read(&elf).unwrap()).expect("load ELF"));
    for f in objs.iter().chain([&elf]) {
        let _ = std::fs::remove_file(f);
    }
    image
}

/// Verify `image` against `src` read with the macros `defines`.
fn check(image: &Image, src: &Path, defines: &[&str]) -> Report {
    check_all(image, &[src.to_path_buf()], defines)
}

fn check_all(image: &Image, srcs: &[PathBuf], defines: &[&str]) -> Report {
    check_cached(image, srcs, defines, None)
}

/// [`check_all`], with the results kept in and taken from the proof cache `cache`.
fn check_cached(image: &Image, srcs: &[PathBuf], defines: &[&str], cache: Option<&Path>) -> Report {
    let mut copts = cverif::c::Options::for_image(image);
    for d in defines {
        copts.defines.push((d.to_string(), "1".into()));
    }
    let prog = cverif::c::parse_files(srcs, &copts).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.work_limit = 30_000;
        built.jobs = 2;
        built.cache = cache.map(Path::to_path_buf);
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

/// Does the result of `name` say that it is the one of a link that leaves `sym` undefined?
fn left_undefined(r: &Report, name: &str, sym: &str) -> bool {
    let f = r.funcs.iter().find(|f| f.name == name).unwrap();
    let there = format!("where the link leaves `{sym}` undefined");
    f.note.as_deref().is_some_and(|n| n.contains(&there))
}

/// Every function of `file` is proved for every compiler and level, and each mutant (the
/// binary built with `-DMUTANT=n`, the source read without) is a mismatch of `victim` alone.
///
/// `unlocated`: the functions that name an object or function defined elsewhere, of which
/// the object file says nothing where the compiler deleted the function's only use of it,
/// or a static the compiler removed.  A difference in such a function is reported as one
/// that cannot be judged (`uses `g`, which could not be located in the binary`), as every
/// difference that involves such an object is.
fn all_proved_and_mutants_rejected(file: &str, mutants: &[(u32, &str)], unlocated: &[&str]) {
    let src = corpus(file);
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        for &flags in cc.levels {
            let r = check(&build(cc, &src, flags), &src, &[]);
            assert!(!r.funcs.is_empty());
            for f in &r.funcs {
                assert_eq!(
                    f.status,
                    Status::Proved,
                    "{} {flags:?}: {}\n{}",
                    cc.name,
                    f.name,
                    describe(&r)
                );
            }
            for &(n, victim) in mutants {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[flags, &[&d]].concat()), &src, &[]);
                let rejected = match status(&r, victim) {
                    Status::Mismatch(_) => true,
                    Status::Unsupported(why) => {
                        unlocated.contains(&victim) && why.contains("which could not be located in the binary")
                    }
                    _ => false,
                };
                assert!(rejected, "{} {flags:?} mutant {n}: {victim}\n{}", cc.name, describe(&r));
                for f in r.funcs.iter().filter(|f| f.name != victim) {
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{} {flags:?} mutant {n}: {}\n{}",
                        cc.name,
                        f.name,
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// Issue #238: `to_str` returns `"Buffer too small"` or a null pointer, and `fmt`, which has
/// it inline, returns 0 where the result is not null.  The compiler knows which it is on
/// each path and keeps neither the test nor the literal; the source's path where the
/// literal's address would be null (`"Buffer too small" == 0`) was left open, and went on to
/// `strlen` where the binary returns 0.  A binary that returns another value where the
/// literal is returned (mutants 1, 3) or where the null pointer is (2, 4) is still a
/// mismatch: both of the caller's paths are compared.  The same where the result is kept
/// in a variable and tested later, as a choice between the two (5, 6).
#[test]
fn a_literal_or_null_tested_by_the_caller() {
    all_proved_and_mutants_rejected(
        "fmt.c",
        &[
            (1, "fmt"),
            (2, "fmt"),
            (3, "fmt_plain"),
            (4, "fmt_plain"),
            (5, "kept"),
            (6, "chosen"),
        ],
        &[],
    );
}

/// The same of every kind of object and of functions: a string literal (tested with `!`,
/// `==`, `!=`, `?:`, converted to `_Bool` or to an integer; a byte inside it), an object
/// defined elsewhere, a member, an array that decays, an element, a function, a constant
/// the compiler folded away, a static nothing reads, a local, a compound literal.  Mutant
/// `n` makes function `n` behave as if the address had been null.
#[test]
fn the_address_of_an_object_or_function_is_not_null() {
    const FUNCS: &[&str] = &[
        "lit_not",
        "lit_eq",
        "lit_eq_reversed",
        "lit_ne",
        "lit_choice",
        "lit_bool",
        "lit_value",
        "lit_integer",
        "lit_second",
        "lit_terminator",
        "global",
        "member",
        "member_element",
        "decays",
        "element",
        "function",
        "function_not",
        "constant",
        "constant_element",
        "unread_static",
        "local",
        "compound",
    ];
    let mutants: Vec<(u32, &str)> = (FUNCS.iter().enumerate()).map(|(i, f)| (i as u32 + 1, *f)).collect();
    let unlocated = [
        "global",
        "member",
        "member_element",
        "decays",
        "element",
        "function",
        "function_not",
        "unread_static",
    ];
    all_proved_and_mutants_rejected("addresses.c", &mutants, &unlocated);
}

/// The address of a weak symbol is null where the link leaves the symbol undefined, so its
/// test stays: against a binary built from ordinary declarations (`-DSTRONG`), where the
/// compiler deleted the test, the source with the weak declarations (the attribute in each
/// place and spelling, on a later declaration, `weakref`, `#pragma weak`, `_Pragma`, an asm
/// label) is not proved, since it returns 77 where the symbol is undefined.  Read with the
/// same ordinary declarations, it is.  `weak_macro.c`: where the pragma names a macro, the
/// compilers differ on the symbol it makes weak, and no address of the unit is taken for
/// one that cannot be null.
#[test]
fn the_address_of_a_weak_symbol_may_be_null() {
    for (file, count) in [("weak.c", 17), ("weak_macro.c", 2)] {
        let src = corpus(file);
        for cc in [&GCC, &CLANG] {
            if !have(cc) {
                eprintln!("skipping {}: not available", cc.name);
                continue;
            }
            for &flags in cc.levels.iter().filter(|l| l[0] != "-O0") {
                let image = build(cc, &src, &[flags, &["-DSTRONG"]].concat());
                let r = check(&image, &src, &["STRONG"]);
                assert_eq!(r.funcs.len(), count);
                for f in &r.funcs {
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{} {flags:?}: {}\n{}",
                        cc.name,
                        f.name,
                        describe(&r)
                    );
                }
                let r = check(&image, &src, &[]);
                assert_eq!(r.funcs.len(), count);
                for f in &r.funcs {
                    assert!(
                        !matches!(f.status, Status::Proved | Status::Bounded(_)),
                        "{} {flags:?}: {}\n{}",
                        cc.name,
                        f.name,
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// Whether a symbol may be weak is part of what a result rests on: a result proved for the
/// ordinary declarations and kept in the proof cache is not the result of the same
/// functions read with weak ones (the attribute and the pragma change no token of a
/// function, nor the type of an object).
#[test]
fn a_cached_result_is_not_reused_for_weak_declarations() {
    let src = corpus("weak.c");
    let cc = &GCC;
    if !have(cc) {
        eprintln!("skipping {}: not available", cc.name);
        return;
    }
    let cache = scratch("cache");
    let image = build(cc, &src, &["-Os", "-DSTRONG"]);
    let srcs = [src];
    let r = check_cached(&image, &srcs, &["STRONG"], Some(&cache));
    assert!(
        r.funcs.iter().all(|f| f.status == Status::Proved && !f.cached),
        "{}",
        describe(&r)
    );
    // (The same again comes from the cache: results were kept.)
    let r = check_cached(&image, &srcs, &["STRONG"], Some(&cache));
    assert!(
        r.funcs.iter().all(|f| f.status == Status::Proved && f.cached),
        "{}",
        describe(&r)
    );
    let r = check_cached(&image, &srcs, &[], Some(&cache));
    for f in &r.funcs {
        assert!(
            !f.cached && !matches!(f.status, Status::Proved | Status::Bounded(_)),
            "{}: cached {}\n{}",
            f.name,
            f.cached,
            describe(&r)
        );
    }
    let _ = std::fs::remove_dir_all(&cache);
}

/// An object file says which of the symbols it refers to are weak, not whether the link
/// defines them: where nothing does, their address is zero.  The object's code is compared
/// with the source for each way the link may leave them (`weak_object.c`: four symbols,
/// tested, called, read, two in one function, used without a test, kept as a value and in
/// the initial contents of objects).  A binary that differs from the source where a symbol is left undefined
/// (it returns 78 for 77: mutants 1, 3, 5, 7, 9, 14, 16) was proved, because the loader gave
/// every undefined symbol an address that is not zero; one that differs where the symbol
/// is defined is rejected as before, and so is one that differs only where the link
/// defines one symbol and not another (12, 13).  Mutant 20 has other addresses in a
/// constant table: a difference in the object's initial contents.
#[test]
fn an_object_file_is_verified_with_its_weak_symbols_left_undefined() {
    const MUTANTS: &[(u32, &str)] = &[
        (1, "weak_obj"),
        (2, "weak_obj"),
        (3, "weak_fn"),
        (4, "weak_fn"),
        (5, "weak_fn_reversed"),
        (6, "weak_fn_reversed"),
        (7, "pragma_obj"),
        (8, "pragma_obj"),
        (9, "pragma_fn"),
        (10, "pragma_fn"),
        (11, "two_symbols"),
        (12, "two_symbols"),
        (13, "two_symbols"),
        (14, "two_symbols"),
        (15, "address"),
        (16, "kept"),
        (17, "kept"),
        (18, "untested_call"),
        (19, "untested_read"),
    ];
    let src = corpus("weak_object.c");
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        for &flags in cc.levels {
            let r = check(&build(cc, &src, flags), &src, &[]);
            assert_eq!(r.funcs.len(), 10);
            assert!(r.data_issues.is_empty(), "{} {flags:?}: {:?}", cc.name, r.data_issues);
            for f in &r.funcs {
                assert_eq!(
                    f.status,
                    Status::Proved,
                    "{} {flags:?}: {}\n{}",
                    cc.name,
                    f.name,
                    describe(&r)
                );
            }
            // (Every path of each function is one some link takes: all of the code is proved.)
            assert_eq!(r.bin.0, r.bin.1, "{} {flags:?}: {:?}\n{}", cc.name, r.bin, describe(&r));
            // (The mutants at one level: each is verified sixteen times in two placements.)
            if flags != cc.levels[0] {
                continue;
            }
            for &(n, victim) in MUTANTS {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[flags, &[&d]].concat()), &src, &[]);
                assert!(
                    matches!(status(&r, victim), Status::Mismatch(_)),
                    "{} {flags:?} mutant {n}: {victim}\n{}",
                    cc.name,
                    describe(&r)
                );
                for f in r.funcs.iter().filter(|f| f.name != victim) {
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{} {flags:?} mutant {n}: {}\n{}",
                        cc.name,
                        f.name,
                        describe(&r)
                    );
                }
            }
            let r = check(&build(cc, &src, &[flags, &["-DMUTANT=20"]].concat()), &src, &[]);
            assert!(
                r.data_issues.iter().any(|d| d.contains("kept_table")),
                "{} {flags:?} mutant 20: {:?}\n{}",
                cc.name,
                r.data_issues,
                describe(&r)
            );
        }
    }
}

/// A call of a weak function is left a call where the link leaves the function undefined
/// (what the linker makes of the instruction is its own choice): machine code that makes it
/// where the source does not (`weak_call.c` built with `-DDROPPED`, which calls without
/// testing the address) differs from the source there.  Its bytes are the same for both
/// links, so only what the source says tells them apart, and which symbols the link leaves
/// undefined is part of what a cached result rests on: with the proof cache cold or warm,
/// the result for one link is not given for the other.
#[test]
fn a_call_the_source_does_not_make_where_the_link_leaves_the_function_undefined() {
    let src = corpus("weak_call.c");
    let srcs = [src.clone()];
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        let (good, bad) = (scratch("cache"), scratch("cache"));
        let image = build(cc, &src, cc.levels[0]);
        let dropped = build(cc, &src, &[cc.levels[0], &["-DDROPPED"]].concat());
        for round in 0..2 {
            let r = check_cached(&image, &srcs, &[], Some(&good));
            assert!(
                r.funcs.len() == 1 && r.funcs[0].status == Status::Proved && r.funcs[0].cached == (round == 1),
                "{} round {round}\n{}",
                cc.name,
                describe(&r)
            );
            let r = check_cached(&dropped, &srcs, &[], Some(&bad));
            assert!(
                matches!(status(&r, "call"), Status::Mismatch(_)),
                "{} round {round}\n{}",
                cc.name,
                describe(&r)
            );
        }
        let _ = std::fs::remove_dir_all(&good);
        let _ = std::fs::remove_dir_all(&bad);
    }
}

/// The cases are two for each symbol: an object file that refers to more undefined weak
/// symbols than it is verified for is not proved, any function of it, and says why.
#[test]
fn an_object_file_with_many_undefined_weak_symbols_is_not_proved() {
    let src = corpus("weak_many.c");
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        let r = check(&build(cc, &src, cc.levels[0]), &src, &[]);
        assert_eq!(r.funcs.len(), 3);
        for f in &r.funcs {
            assert!(
                matches!(&f.status, Status::Inconclusive(why) if why.contains("undefined weak symbols")),
                "{}: {}\n{}",
                cc.name,
                f.name,
                describe(&r)
            );
        }
        assert_eq!(r.bin.0, 0, "{}: {:?}", cc.name, r.bin);
    }
}

/// So is an object with a relocation against an undefined weak symbol that is neither
/// absolute nor a branch: what the link makes of it where it leaves the symbol undefined
/// is not modelled.
#[test]
fn an_object_file_with_a_relative_weak_reference_is_not_proved() {
    let cc = &GCC;
    if !have(cc) {
        eprintln!("skipping {}: not available", cc.name);
        return;
    }
    let image = build(cc, &corpus("weak_relative.S"), cc.levels[0]);
    let r = check(&image, &corpus("weak_relative.c"), &[]);
    assert_eq!(r.funcs.len(), 1);
    assert!(
        matches!(&r.funcs[0].status, Status::Inconclusive(why)
            if why.contains("relocation of type 3 against the undefined weak symbol `elsewhere`")),
        "{}",
        describe(&r)
    );
    assert_eq!(r.bin.0, 0, "{:?}", r.bin);
}

/// The cases are of the symbols something depends on.  `weak_none.S` refers to five
/// undefined weak symbols, two of them by `R_ARM_NONE` only, which applies nothing: the
/// object's bytes are the same wherever the link puts those two, so it is verified for the
/// three its code tests (it was refused for five).  A binary wrong where one of the three
/// is left undefined is still a mismatch there; with words that hold the addresses of the
/// other two (`-DAPPLIED`), or a source that has objects of those symbols (`NAMED`, whose
/// addresses are the symbol table's), the five all count, and nothing is proved.
#[test]
fn a_weak_symbol_only_named_by_a_relocation_that_applies_nothing() {
    let cc = &GCC;
    if !have(cc) {
        eprintln!("skipping {}: not available", cc.name);
        return;
    }
    let (asm, src) = (corpus("weak_none.S"), corpus("weak_none.c"));
    let r = check(&build(cc, &asm, &[]), &src, &[]);
    assert_eq!(r.funcs.len(), 3);
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
    assert_eq!(r.bin.0, r.bin.1, "{:?}\n{}", r.bin, describe(&r));
    let r = check(&build(cc, &asm, &["-DMUTANT"]), &src, &[]);
    assert!(
        matches!(status(&r, "third"), Status::Mismatch(_)) && left_undefined(&r, "third", "c"),
        "{}",
        describe(&r)
    );
    for f in r.funcs.iter().filter(|f| f.name != "third") {
        assert_eq!(f.status, Status::Proved, "mutant: {}\n{}", f.name, describe(&r));
    }
    let refused = |r: &Report, what: &str| {
        assert_eq!(r.funcs.len(), 3);
        for f in &r.funcs {
            assert!(
                matches!(&f.status, Status::Inconclusive(why) if why.contains("5 undefined weak symbols")),
                "{what}: {}\n{}",
                f.name,
                describe(r)
            );
        }
        assert_eq!(r.bin.0, 0, "{what}: {:?}", r.bin);
    };
    refused(&check(&build(cc, &asm, &["-DAPPLIED"]), &src, &[]), "applied");
    refused(&check(&build(cc, &asm, &[]), &src, &["NAMED"]), "named");
}

/// A symbol no relocation applies still counts where the source takes its address from the
/// symbol table: `weak_named.S` has `hook` and `flag` in its table (for an `R_ARM_NONE`, or
/// for a word of a section that is not loaded), and code that returns its argument whatever
/// the link does, where the source returns 81 and 82 once the link leaves them undefined.
/// With the reference in a section that is not loaded, the object was verified only as a
/// link that defines them has it, and both functions were proved.
#[test]
fn a_weak_symbol_the_source_takes_from_the_symbol_table() {
    let cc = &GCC;
    if !have(cc) {
        eprintln!("skipping {}: not available", cc.name);
        return;
    }
    let (asm, src) = (corpus("weak_named.S"), corpus("weak_named.c"));
    for flags in [&[][..], &["-DUNLOADED"]] {
        let r = check(&build(cc, &asm, flags), &src, &[]);
        assert_eq!(r.funcs.len(), 3);
        for (name, sym) in [("called", "hook"), ("tested", "flag")] {
            assert!(
                matches!(status(&r, name), Status::Mismatch(_)) && left_undefined(&r, name, sym),
                "{flags:?}: {name}\n{}",
                describe(&r)
            );
        }
        assert_eq!(*status(&r, "plain"), Status::Proved, "{flags:?}\n{}", describe(&r));
    }
}

/// A function with internal linkage is verified for what its callers pass, and the address
/// of an object is not null (`for p != 0 (an object's address)`); that of a weak symbol may
/// be, so a callee that one caller gives such an address is verified for a null pointer
/// too.  In a linked image that leaves the symbol undefined the pointer is null, and a
/// binary that returns another value there (mutant 1) is not proved.
#[test]
fn a_callee_given_the_address_of_a_weak_symbol() {
    let srcs = [corpus("weak_callers.c"), corpus("weak_defs.c")];
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        for &flags in cc.levels.iter().filter(|l| l[0] != "-O0") {
            let callee = |r: &Report| {
                (r.funcs.iter().find(|f| f.name == "callee"))
                    .map(|f| (f.status.clone(), f.given.clone()))
                    .unwrap_or_else(|| panic!("no callee\n{}", describe(r)))
            };
            // An ordinary symbol: its address is not null, and the callee is verified so.
            let Some(image) = link(cc, &srcs, &[flags, &["-DSTRONG"]].concat()) else {
                return;
            };
            let r = check_all(&image, &srcs, &["STRONG"]);
            let (status, given) = callee(&r);
            assert_eq!(status, Status::Proved, "{} {flags:?}\n{}", cc.name, describe(&r));
            assert!(
                given
                    .as_deref()
                    .is_some_and(|g| g.contains("p != 0 (an object's address)")),
                "{} {flags:?}: {given:?}",
                cc.name
            );
            // A weak one, which the link leaves undefined.
            let image = link(cc, &srcs, flags).unwrap();
            let r = check_all(&image, &srcs, &[]);
            let (status, given) = callee(&r);
            assert_eq!(status, Status::Proved, "{} {flags:?}\n{}", cc.name, describe(&r));
            assert!(
                !given.as_deref().is_some_and(|g| g.contains("p != 0")),
                "{} {flags:?}: {given:?}",
                cc.name
            );
            let image = link(cc, &srcs, &[flags, &["-DMUTANT=1"]].concat()).unwrap();
            let r = check_all(&image, &srcs, &[]);
            let (status, _) = callee(&r);
            assert!(
                !matches!(status, Status::Proved | Status::Bounded(_)),
                "{} {flags:?} mutant\n{}",
                cc.name,
                describe(&r)
            );
        }
    }
}

/// The address one past the end of an object is not null either, as that of an array's end
/// reached by pointer arithmetic is taken to be: of a string literal (compared, tested with
/// `!`, as the address of its element, converted to `_Bool` or to an integer; a wide one),
/// of a constant the compiler folded away, of an array and an object defined elsewhere.
/// Mutant `n` makes function `n` behave as if that address had been null.
#[test]
fn the_address_one_past_the_end_is_not_null() {
    const FUNCS: &[&str] = &[
        "lit_end",
        "lit_end_not",
        "lit_end_element",
        "lit_end_bool",
        "lit_end_integer",
        "wide_end",
        "constant_end",
        "array_end",
        "object_end",
    ];
    let mutants: Vec<(u32, &str)> = (FUNCS.iter().enumerate()).map(|(i, f)| (i as u32 + 1, *f)).collect();
    all_proved_and_mutants_rejected("end.c", &mutants, &["array_end", "object_end"]);
}

/// Nothing is said of an address further out, or before the object: arithmetic that leaves
/// the literal by more than its end is undefined, and no rule says where it lands.  The
/// test of such a pointer stays open, so the function is not proved against a binary whose
/// compiler deleted the test.
#[test]
fn nothing_is_said_outside_the_object() {
    let src = corpus("outside.c");
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        for &flags in cc.levels.iter().filter(|l| l[0] != "-O0") {
            let r = check(&build(cc, &src, flags), &src, &[]);
            assert_eq!(r.funcs.len(), 3);
            for f in &r.funcs {
                assert!(
                    !matches!(f.status, Status::Proved | Status::Bounded(_)),
                    "{} {flags:?}: {}\n{}",
                    cc.name,
                    f.name,
                    describe(&r)
                );
            }
        }
    }
}
