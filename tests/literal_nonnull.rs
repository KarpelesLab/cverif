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
        // (And with a proof cache, cold and warm: the code is the same bytes at the same
        // places in every link here, so only what the key says of the source's `hook`
        // and `flag` keeps the result of one link from being given for another.)
        let (image, cache) = (build(cc, &asm, flags), scratch("cache"));
        for kept in [None, Some(&cache), Some(&cache)] {
            let r = check_cached(&image, std::slice::from_ref(&src), &[], kept.map(|c| c.as_path()));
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
        let _ = std::fs::remove_dir_all(&cache);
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

/// The functions of `distinct.c`, in the order of their mutants.
const DISTINCT: &[&str] = &[
    "lit_lit",
    "lit_lit_ne",
    "lit_lit_value",
    "lit_lit_integer",
    "lit_lit_kept",
    "lit_inner",
    "lit_not_a_tail",
    "lit_offsets",
    "lit_object",
    "lit_object_ne",
    "lit_element",
    "lit_member",
    "object_object",
    "object_object_ne",
    "member_object",
    "lit_kept_literal",
    "lit_defined",
    "object_defined",
    "lit_local",
];

/// Two different objects are not at the same address (C11 6.5.9p6), also where the image
/// has no copy of them: two string literals whose bytes differ where the two addresses
/// would meet (whole, at an offset, one that is not the tail of the other), a literal and
/// an object the program declares (its start, an element, a member), two such objects, a
/// variable of the function; one of the two in the image, or neither.  The compilers
/// compute these comparisons (GCC those of literals, clang those of objects), and the
/// source's was left open: a `MISMATCH` where it chose a path (`source gives 0x4d, binary
/// gives 0x0`), not judged where it was a value (`the address of a local object escapes`).
/// Mutant `n` makes function `n` behave as if the two addresses had been equal.
#[test]
fn two_different_objects_are_not_at_the_same_address() {
    let mutants: Vec<(u32, &str)> = (DISTINCT.iter().enumerate()).map(|(i, f)| (i as u32 + 1, *f)).collect();
    let unlocated = [
        "lit_object",
        "lit_object_ne",
        "lit_element",
        "lit_member",
        "object_object",
        "object_object_ne",
        "member_object",
        "object_defined",
    ];
    all_proved_and_mutants_rejected("distinct.c", &mutants, &unlocated);
}

/// The same in a linked image, where the objects defined elsewhere have their addresses
/// and the comparisons of the machine code are of those.
#[test]
fn two_different_objects_in_a_linked_image() {
    let srcs = [corpus("distinct.c"), corpus("distinct_defs.c")];
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        for &flags in cc.levels {
            let Some(image) = link(cc, &srcs, flags) else {
                return;
            };
            let r = check_all(&image, &srcs, &[]);
            assert_eq!(r.funcs.len(), DISTINCT.len() + 3);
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
            // (Every mutant at the first level of each compiler; a few at the others.)
            let step = if flags == cc.levels[0] { 1 } else { 5 };
            for (n, victim) in DISTINCT.iter().enumerate().step_by(step) {
                let d = format!("-DMUTANT={}", n + 1);
                let image = link(cc, &srcs, &[flags, &[&d]].concat()).unwrap();
                let r = check_all(&image, &srcs, &[]);
                for f in &r.funcs {
                    assert_eq!(
                        matches!(f.status, Status::Mismatch(_)),
                        f.name == *victim,
                        "{} {flags:?} mutant {}: {}\n{}",
                        cc.name,
                        n + 1,
                        f.name,
                        describe(&r)
                    );
                    assert!(f.name == *victim || f.status == Status::Proved, "{}", describe(&r));
                }
            }
        }
    }
}

/// How many copies of the bytes `lit` the image holds in memory that is not writable.
fn copies(image: &Image, lit: &[u8]) -> usize {
    (image.segments.iter().filter(|s| !s.writable))
        .map(|s| s.data.windows(lit.len()).filter(|w| *w == lit).count())
        .sum()
}

/// Is the result of `name` one that is not given because it depends on `what`?
fn depends_on(r: &Report, name: &str, what: &str) -> bool {
    matches!(status(r, name), Status::Unsupported(why) if why.contains("depends on") && why.contains(what))
}

/// A comparison of two addresses that C leaves to where the objects are is given no answer:
/// two literals with the same bytes, a literal that may be the tail of another (6.4.5p7),
/// the address one past the end of an object and that of another (6.5.9p6).  `shared.c`
/// returns its argument where the two are equal and 77 where they are not; a binary that
/// holds neither object and is built for one of the answers (`-DASSUME=0`, `-DASSUME=1`)
/// is proved for neither, in an object file or linked, since the source may take the other
/// (identical literals used to be one object where the image has no copy, and such a
/// binary was proved for the answer "equal").  A function that returns the same for both
/// answers is proved.
#[test]
fn an_address_comparison_the_layout_decides_is_given_no_answer() {
    let src = corpus("shared.c");
    let defs = corpus("distinct_defs.c");
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        for &flags in cc.levels {
            for assume in ["-DASSUME=0", "-DASSUME=1"] {
                let built = [flags, &[assume]].concat();
                let object = check(&build(cc, &src, &built), &src, &[]);
                let srcs = [src.clone(), defs.clone()];
                let Some(image) = link(cc, &[&srcs[..], &[corpus("places.S")]].concat(), &built) else {
                    return;
                };
                let linked = check_all(&image, &srcs, &[]);
                for (r, how) in [(&object, "object"), (&linked, "linked")] {
                    let what = format!("{} {flags:?} {assume} {how}", cc.name);
                    for (name, on) in [
                        ("same", "share their storage"),
                        ("tail", "share their storage"),
                        ("lit_follows", "immediately follows"),
                    ] {
                        assert!(depends_on(r, name, on), "{what}: {name}\n{}", describe(r));
                    }
                    assert_eq!(*status(r, "either"), Status::Proved, "{what}\n{}", describe(r));
                }
                // (The two objects of `follows` are in the linked image: see
                // `an_address_comparison_as_the_image_has_the_objects`.)
                assert!(
                    depends_on(&object, "follows", "immediately follows"),
                    "{} {flags:?} {assume}\n{}",
                    cc.name,
                    describe(&object)
                );
            }
        }
    }
}

/// Where the image has the objects, the comparison is the one of their addresses, and a
/// binary built for one answer is proved exactly where the image shows that answer:
///
/// - `follows`: `second` right after `first`, or a word further (`places.S`, `-DAPART`);
/// - `tail`: `"tail"` as the tail of `"a tail"`, as the linker merges the two, or apart
///   (`-fno-merge-constants`, where the compiler honours it): the image tells which, by the
///   copies it holds of the bytes;
/// - `same_elsewhere`: two units with the same literal, which the linker makes one, or
///   which stay two, each unit's code forming the address of its own (compared at run time
///   by both compilers: with the literals apart, the source's two were both taken for the
///   first copy, and the function was a `MISMATCH`).
///
/// And where no code refers to the literals, by the copies of their bytes the image holds.
///
/// The binary the compiler makes of the comparison is proved in each layout, and the one
/// that returns the other answer's value (`-DMUTANT`) is a mismatch.
#[test]
fn an_address_comparison_as_the_image_has_the_objects() {
    let srcs = [corpus("shared.c"), corpus("distinct_defs.c")];
    let units = [&srcs[..], &[corpus("places.S")]].concat();
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        for &flags in cc.levels {
            for (merge, apart) in [(false, false), (true, true)] {
                let layout: Vec<&str> = [
                    flags,
                    &["-DKEEP"],
                    if merge { &[][..] } else { &["-fno-merge-constants"] },
                    if apart { &["-DAPART"][..] } else { &[] },
                ]
                .concat();
                let what = format!("{} {layout:?}", cc.name);
                // Built for one answer.
                let mut tails = 0;
                for answer in [false, true] {
                    let d = format!("-DASSUME={}", answer as u32);
                    let Some(image) = link(cc, &units, &[&layout[..], &[&d]].concat()) else {
                        return;
                    };
                    let r = check_all(&image, &srcs, &["KEEP"]);
                    // `second` follows `first` unless they were built apart.
                    for (name, shown) in [("follows", !apart), ("tail", copies(&image, b"tail\0") == 1)] {
                        if shown == answer {
                            assert_eq!(
                                *status(&r, name),
                                Status::Proved,
                                "{what} {d}: {name}\n{}",
                                describe(&r)
                            );
                        } else {
                            assert!(
                                matches!(status(&r, name), Status::Mismatch(_)),
                                "{what} {d}: {name}\n{}",
                                describe(&r)
                            );
                        }
                    }
                    tails = copies(&image, b"tail\0");
                }
                // (Both layouts are among the images: GCC's strings stay apart when it is
                // told not to merge them, and the linker merges those of `-Os`.)
                assert!((1..=2).contains(&tails), "{what}: {tails} copies");
                if cc.name == GCC.name && (!merge || flags[0] == "-Os") {
                    assert_eq!(tails, if merge { 1 } else { 2 }, "{what}");
                }
                // Compared when the code runs, or computed by a compiler that knows the
                // linker cannot merge the two (GCC at `-O2`, whose strings are aligned).
                let image = link(cc, &units, &layout).unwrap();
                let r = check_all(&image, &srcs, &["KEEP"]);
                for name in [
                    "follows",
                    "tail",
                    "same_elsewhere",
                    "either",
                    "whole",
                    "part",
                    "elsewhere",
                ] {
                    assert_eq!(*status(&r, name), Status::Proved, "{what}: {name}\n{}", describe(&r));
                }
                let image = link(cc, &units, &[&layout[..], &["-DMUTANT"]].concat()).unwrap();
                let r = check_all(&image, &srcs, &["KEEP"]);
                for name in ["follows", "tail", "same_elsewhere"] {
                    assert!(
                        matches!(status(&r, name), Status::Mismatch(_)),
                        "{what} mutant: {name}\n{}",
                        describe(&r)
                    );
                }
            }
            // The two literals of `tail` where no code refers to them (`places.S`,
            // `-DSTRINGS`: "a tail", then "tail"): each is the copy of its own bytes, and
            // "tail" is not taken for the end of the longer one, which comes first.
            for answer in [false, true] {
                let d = format!("-DASSUME={}", answer as u32);
                let image = link(cc, &units, &[flags, &["-DSTRINGS", &d]].concat()).unwrap();
                assert_eq!(copies(&image, b"tail\0"), 2, "{} {flags:?}", cc.name);
                let r = check_all(&image, &srcs, &[]);
                assert_eq!(
                    *status(&r, "tail") == Status::Proved,
                    !answer,
                    "{} {flags:?} {d}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
        }
    }
}

/// An object file does not say where the link puts its sections, nor which of the strings
/// of a section it may merge (`SHF_MERGE`) end up as one: `second` may follow `first` or
/// not, and `"tail"` may become the tail of `"a tail"`.  A function whose result depends
/// on it is not verified for both, and is not proved for the way cverif placed the object:
/// `tail` built for the answer "apart" (`-DASSUME=0`) used to be, since the object has the
/// two strings one after the other, and the linked image, which has them merged, returns
/// another value.  Where the strings are in a section the link places as a whole
/// (`-fno-merge-constants` with GCC), the object fixes their distance, and the answer is
/// the one the object shows.
#[test]
fn an_object_file_whose_addresses_the_link_decides() {
    let src = corpus("shared.c");
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        for &flags in cc.levels.iter().filter(|l| l[0] != "-O0") {
            let what = format!("{} {flags:?}", cc.name);
            for built in [&["-DKEEP"][..], &["-DKEEP", "-DASSUME=0"], &["-DKEEP", "-DASSUME=1"]] {
                let r = check(&build(cc, &src, &[flags, built].concat()), &src, &["KEEP"]);
                assert!(
                    depends_on(&r, "tail", "whether the link merges the constants"),
                    "{what} {built:?}\n{}",
                    describe(&r)
                );
                for name in ["whole", "part", "either"] {
                    assert_eq!(
                        *status(&r, name),
                        Status::Proved,
                        "{what} {built:?}: {name}\n{}",
                        describe(&r)
                    );
                }
            }
            let r = check(&build(cc, &src, flags), &src, &[]);
            assert!(
                depends_on(&r, "follows", "whether the link places"),
                "{what}\n{}",
                describe(&r)
            );
        }
    }
    // Strings in a section that is not merged: the object has them apart, and so has
    // every link.
    let cc = &GCC;
    if !have(cc) {
        return;
    }
    for &flags in cc.levels {
        let apart = [flags, &["-DKEEP", "-fno-merge-constants"]].concat();
        let what = format!("{} {apart:?}", cc.name);
        let r = check(
            &build(cc, &src, &[&apart[..], &["-DASSUME=0"]].concat()),
            &src,
            &["KEEP"],
        );
        assert_eq!(*status(&r, "tail"), Status::Proved, "{what}\n{}", describe(&r));
        let r = check(
            &build(cc, &src, &[&apart[..], &["-DASSUME=1"]].concat()),
            &src,
            &["KEEP"],
        );
        assert!(
            matches!(status(&r, "tail"), Status::Mismatch(_)),
            "{what}\n{}",
            describe(&r)
        );
    }
}

/// Where neither C nor the declarations say that two objects are two, the comparison of
/// their addresses is given no value (`unsaid.c`): two arrays of unknown size (the bounds
/// of a section that may be empty), an object in a section its declaration names or under
/// an asm label (the linker is told where it goes, or what it is), two functions (identical
/// code folding), a compound literal of a const-qualified type and a string literal (C11
/// 6.5.2.5p7).  Nor is `<`
/// between two objects, which is undefined (6.5.8p5).  A binary built for either answer is
/// proved for neither.  Two declarations of one symbol (an asm label) are one object, whose
/// address equals itself.
#[test]
fn nothing_is_said_of_objects_that_may_be_one() {
    let src = corpus("unsaid.c");
    for cc in [&GCC, &CLANG] {
        if !have(cc) {
            eprintln!("skipping {}: not available", cc.name);
            continue;
        }
        for &flags in cc.levels {
            for answer in [false, true] {
                let assume = format!("-DASSUME={}", answer as u32);
                let r = check(&build(cc, &src, &[flags, &[&assume]].concat()), &src, &["SOURCE"]);
                assert_eq!(r.funcs.len(), 8, "{}", describe(&r));
                for f in &r.funcs {
                    assert_eq!(
                        matches!(f.status, Status::Proved | Status::Bounded(_)),
                        f.name == "renamed" && answer,
                        "{} {flags:?} {assume}: {}\n{}",
                        cc.name,
                        f.name,
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// How many results the proof cache `dir` keeps.
fn kept(dir: &Path) -> usize {
    let results = |d: std::fs::ReadDir| {
        d.filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x| x == "result"))
            .count()
    };
    std::fs::read_dir(dir).map_or(0, results)
}

/// An object that refers to undefined weak symbols is verified for each way the link may
/// leave them undefined, and a function that has nothing to do with the symbols a link
/// leaves undefined is the same function in that link: with a proof cache its result is
/// established once and taken from there for the others.  `weak_cases.S` refers to two
/// symbols (four links, each in two placements): the three functions that name neither are
/// kept once a placement, those that test one of them, call a function that does, or call
/// one of them, twice, and the function that tests both four times, like the one that calls
/// through a pointer (which may reach anything).  The results are those of a run without a
/// cache.
///
/// What a result is taken for is still exact.  A function that differs from the source only
/// where a link leaves a symbol undefined is a mismatch with the cache cold, warm, or filled
/// by the right binary: `uses_one` returning another value there (the bytes of that link
/// differ), and `runs_one` calling `second` without testing its address, whose bytes are
/// the same in every link, so that only what the key says of the source's `second` keeps
/// the result of the link that defines it from being given for the one that does not.
#[test]
fn a_function_is_verified_once_for_the_links_that_differ_in_nothing_of_it() {
    let cc = &GCC;
    if !have(cc) {
        eprintln!("skipping {}: not available", cc.name);
        return;
    }
    let (asm, srcs) = (corpus("weak_cases.S"), [corpus("weak_cases.c")]);
    let image = build(cc, &asm, &["-DMUTANT=0"]);
    let statuses = |r: &Report| -> Vec<(String, Status)> {
        let mut all: Vec<_> = r.funcs.iter().map(|f| (f.name.clone(), f.status.clone())).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    };
    let plain = check_all(&image, &srcs, &[]);
    assert_eq!(plain.funcs.len(), 8, "{}", describe(&plain));
    assert!(
        plain.funcs.iter().all(|f| f.status == Status::Proved),
        "{}",
        describe(&plain)
    );
    let cache = scratch("cache");
    let cold = check_cached(&image, &srcs, &[], Some(&cache));
    assert_eq!(statuses(&cold), statuses(&plain), "{}", describe(&cold));
    assert_eq!(cold.bin, plain.bin);
    // (In each of the two placements: `plain_sum`, `plain_max` and `plain_mix` once;
    // `uses_one`, `calls_one` and `runs_one` for a symbol defined or not; `uses_both` and
    // `via` for each of the four links.  Without the sharing: 8 functions, 4 links.)
    assert_eq!(kept(&cache), 2 * (3 + 3 * 2 + 2 * 4), "{}", describe(&cold));
    let warm = check_cached(&image, &srcs, &[], Some(&cache));
    assert_eq!(statuses(&warm), statuses(&plain), "{}", describe(&warm));
    assert!(warm.funcs.iter().all(|f| f.cached), "{}", describe(&warm));
    assert_eq!(kept(&cache), 2 * (3 + 3 * 2 + 2 * 4));
    for (n, victim, left) in [
        (1, "uses_one", Some("first")),
        (2, "runs_one", Some("second")),
        (3, "plain_max", None),
    ] {
        let image = build(cc, &asm, &[&format!("-DMUTANT={n}")]);
        let reference = check_all(&image, &srcs, &[]);
        let own = scratch("cache");
        for (which, dir) in [("its own cache", &own), ("the cache of the right binary", &cache)] {
            for state in ["cold", "warm"] {
                let r = check_cached(&image, &srcs, &[], Some(dir));
                let ctx = format!("mutant {n}, {which}, {state}");
                assert!(
                    matches!(status(&r, victim), Status::Mismatch(_)),
                    "{ctx}: {victim}\n{}",
                    describe(&r)
                );
                assert!(
                    left.is_none_or(|sym| left_undefined(&r, victim, sym)),
                    "{ctx}: {victim} does not say in which link\n{}",
                    describe(&r)
                );
                assert_eq!(statuses(&r), statuses(&reference), "{ctx}\n{}", describe(&r));
                for f in r.funcs.iter().filter(|f| f.name != victim) {
                    assert_eq!(f.status, Status::Proved, "{ctx}: {}\n{}", f.name, describe(&r));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&own);
    }
    let _ = std::fs::remove_dir_all(&cache);
}
