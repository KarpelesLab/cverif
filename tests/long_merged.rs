//! `long` read as `int`, and what that reading may and may not say (issue #268).
//!
//! `int` and `long` are two types of the same size on ARM.  Where the compiler of every C
//! unit is identified, `long` is a type of its own; where the compiler of one is not, the
//! type behind `int32_t` in that unit is not known either, and the whole program is read
//! with `long` as `int` (the units share their types).  That reading is cverif's choice:
//!
//! - it is no misreading of the source.  A type name the debug information records as a
//!   `long` used to be reported as "not read as the compiler read it" for every function,
//!   as soon as one unit without a record (one the link left nothing of, for instance) was
//!   read with units that have theirs.  Those functions are still refused (their unit's own
//!   compiler tells `long` from `int`), and the reason given is the unit whose compiler is
//!   missing and the option that names it; where no unit's compiler is identified, the
//!   functions are verified.
//! - it does not answer a question whose answer is the difference between the two types
//!   (`_Generic`, `__builtin_types_compatible_p`).
//!
//! The corpus is `tests/corpus/long_merged`.  The tests need the ARM compiler and are
//! skipped without it.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const CC: &str = "arm-none-eabi-gcc";
const FLAGS: &[&str] = &["-mcpu=cortex-m4", "-mthumb", "-Os", "-std=c11", "-ffunction-sections"];
const WHAT: &str = "the tests of `long` read as `int`";

fn corpus(f: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/long_merged")
        .join(f)
}

/// Compiles each unit with its own flags and links them: the image.  None, after a
/// `skipping` line, where the toolchain is absent.
fn build(units: &[(&str, &[&str])], keep: &[&str]) -> Option<Vec<u8>> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("long_merged");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!("{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
    let mut objs = Vec::new();
    for (file, flags) in units {
        let o = dir.join(format!("{uniq}-{file}.o"));
        let mut cmd = Command::new(CC);
        cmd.args(FLAGS)
            .args(*flags)
            .arg("-c")
            .arg(corpus(file))
            .arg("-o")
            .arg(&o);
        toolchain::compile_or_skip(&mut cmd, WHAT)?;
        objs.push(o);
    }
    let elf = dir.join(format!("{uniq}.elf"));
    let mut cmd = Command::new(CC);
    cmd.args(FLAGS).args(["-nostartfiles", "-nostdlib", "-Wl,-e,main"]);
    for k in keep {
        cmd.arg(format!("-Wl,--undefined={k}"));
    }
    cmd.args(&objs).arg("-o").arg(&elf);
    toolchain::run_or_skip(&mut cmd, WHAT)?;
    let bytes = std::fs::read(&elf).unwrap();
    for f in objs.iter().chain([&elf]) {
        let _ = std::fs::remove_file(f);
    }
    Some(bytes)
}

/// Verifies the image against these sources of the corpus, read with these macros defined
/// and, where given, the compiler of the units that have no record (`--compiler`).
fn check(elf: &[u8], sources: &[&str], defines: &[&str], compiler: Option<&str>) -> Report {
    let image = cverif::inputs::load(elf, 0, &[], &[], None).expect("load the image");
    let mut copts = cverif::c::Options::for_image(&image);
    copts.compiler = compiler.map(|c| cverif::c::target::Compiler::parse(c).expect("a compiler"));
    for d in defines {
        copts.defines.push((d.to_string(), "1".to_string()));
    }
    let paths: Vec<PathBuf> = sources.iter().map(|s| corpus(s)).collect();
    let prog = cverif::c::parse_files(&paths, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 2;
    verify(&prog, &image, &opts)
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    let all: Vec<&FuncReport> = r.funcs.iter().filter(|f| f.name == name).collect();
    match all[..] {
        [f] => f,
        _ => panic!("{name}: {} results", all.len()),
    }
}

#[track_caller]
fn expect_proved(r: &Report, names: &[&str], what: &str) {
    for name in names {
        assert_eq!(func(r, name).status, Status::Proved, "{what}: {name}");
    }
}

/// Every one of these functions is refused, for a reason that has all of `has` and none of
/// `lacks`.
#[track_caller]
fn expect_refused(r: &Report, names: &[&str], has: &[&str], lacks: &[&str], what: &str) {
    for name in names {
        let Status::Unsupported(why) = &func(r, name).status else {
            panic!("{what}: {name}: {:?}", func(r, name).status);
        };
        for h in has {
            assert!(why.contains(h), "{what}: {name}: {why}");
        }
        for l in lacks {
            assert!(!why.contains(l), "{what}: {name}: {why}");
        }
    }
}

const MISREAD: &str = "it was not read as the compiler read it";
const MERGED: &str = "`long` is read as `int` in every unit";
const WORDS: &[&str] = &["twice", "keeps", "main"];

/// `words.c` with its debug information, `spare.c` without any, and an object that names a
/// second compiler: the image does not say which compiler built `spare.c`.
fn two_compilers(defines: &[&str]) -> Option<Vec<u8>> {
    let mut words = vec!["-g"];
    let defines: Vec<String> = defines.iter().map(|d| format!("-D{d}")).collect();
    words.extend(defines.iter().map(String::as_str));
    build(
        &[("words.c", &words), ("spare.c", &["-g0"]), ("mark.c", &["-g0"])],
        &["twice", "keeps", "spare", "marked"],
    )
}

/// The issue: a unit without a record, read with a unit whose record says `word_t` is a
/// `long`.  The second is not said to be misread: what is missing is the compiler of the
/// first, and naming it is all it takes.  Without the first unit there is nothing to name.
#[test]
fn a_unit_without_a_record_is_named_and_not_called_a_misreading() {
    let Some(elf) = two_compilers(&[]) else { return };
    let r = check(&elf, &["words.c", "spare.c"], &[], None);
    expect_refused(
        &r,
        WORDS,
        &["debug information says `word_t`", MERGED, "spare.c", "--compiler"],
        &[MISREAD],
        "both units",
    );
    let r = check(&elf, &["words.c", "spare.c"], &[], Some("gcc-13.2.1"));
    expect_proved(&r, WORDS, "both units, the compiler named");
    expect_proved(&r, &["spare"], "both units, the compiler named");
    let r = check(&elf, &["words.c"], &[], None);
    expect_proved(&r, WORDS, "the unit with a record alone");
}

/// A source that gives the name another type than the unit's own record is still a
/// misreading, in so many words: `int` for `long` where `long` is a type of its own, another
/// size whether it is or not.
#[test]
fn another_type_than_the_record_is_still_a_misreading() {
    let Some(elf) = two_compilers(&[]) else { return };
    let r = check(&elf, &["words.c", "spare.c"], &["AS_INT"], Some("gcc-13.2.1"));
    expect_refused(
        &r,
        WORDS,
        &["debug information says `word_t`", MISREAD],
        &[],
        "int for long",
    );
    for compiler in [None, Some("gcc-13.2.1")] {
        let r = check(&elf, &["words.c", "spare.c"], &["AS_SHORT"], compiler);
        let what = format!("short for long, {compiler:?}");
        expect_refused(
            &r,
            WORDS,
            &["debug information says `word_t`", MISREAD],
            &[MERGED],
            &what,
        );
    }
}

/// A binary built with another width for the type is not proved against the source that
/// has it a `long`, with or without the compiler of the other unit.
#[test]
fn a_binary_of_another_width_is_not_proved() {
    let Some(elf) = two_compilers(&["AS_SHORT"]) else {
        return;
    };
    for compiler in [None, Some("gcc-13.2.1")] {
        let r = check(&elf, &["words.c", "spare.c"], &[], compiler);
        let f = func(&r, "twice");
        assert_ne!(f.status, Status::Proved, "{compiler:?}");
        expect_refused(&r, &["twice"], &[MISREAD], &[MERGED], &format!("{compiler:?}"));
    }
}

/// The image with every compiler's name made another's: the records are there, and none
/// names a compiler cverif identifies.
fn unnamed(mut elf: Vec<u8>) -> Vec<u8> {
    for (from, to) in [(&b"GNU C"[..], &b"GNV C"[..]), (b"GCC: ", b"GCD: ")] {
        let mut at = 0;
        while let Some(p) = elf[at..].windows(from.len()).position(|w| w == from) {
            elf[at + p..at + p + to.len()].copy_from_slice(to);
            at += p + to.len();
        }
    }
    elf
}

/// Where no unit's compiler is identified, `long` read as `int` is the only reading there
/// is: a name the records give a `long` is no reason to refuse the functions.  Another size
/// still is.
#[test]
fn no_compiler_identified_is_no_misreading() {
    let Some(elf) = build(&[("words.c", &["-g"])], &["twice", "keeps"]) else {
        return;
    };
    let named = check(&elf, &["words.c"], &[], None);
    expect_proved(&named, WORDS, "as built");
    let elf = unnamed(elf);
    let r = check(&elf, &["words.c"], &[], None);
    expect_proved(&r, &["twice", "main"], "no compiler identified");
    let r = check(&elf, &["words.c"], &["AS_SHORT"], None);
    expect_refused(
        &r,
        WORDS,
        &[MISREAD],
        &[MERGED],
        "no compiler identified, short for long",
    );
}

/// Whether two types are one, where they read alike only because `long` is read as `int`,
/// is not answered: the compiler's answer is the difference between them.  (Answered, it
/// made a binary that takes `long` for `int` proved, and the right one a difference.)  What
/// does not depend on it is answered as before.
#[test]
fn type_identity_is_not_answered_between_int_and_long() {
    const ASKED: &[&str] = &["pick", "same"];
    const REST: &[&str] = &["only", "none", "apart", "main"];
    let keep = ["pick", "same", "only", "none", "apart"];
    for (wrong, flags) in [
        (false, &["-g0", "-fno-ident"][..]),
        (true, &["-g0", "-fno-ident", "-DWRONG"]),
    ] {
        let Some(elf) = build(&[("generic.c", flags)], &keep) else {
            return;
        };
        let r = check(&elf, &["generic.c"], &[], None);
        let what = format!("no compiler identified, wrong {wrong}");
        expect_refused(
            &r,
            ASKED,
            &["`int` and `long` are read as one type", "--compiler"],
            &[],
            &what,
        );
        expect_proved(&r, REST, &what);
    }
    // With the compiler identified, the two are two types: the question has its answer.
    let Some(elf) = build(&[("generic.c", &["-g"])], &keep) else {
        return;
    };
    let r = check(&elf, &["generic.c"], &[], None);
    expect_proved(&r, ASKED, "GCC");
    expect_proved(&r, REST, "GCC");
    let Some(elf) = build(&[("generic.c", &["-g", "-DWRONG"])], &keep) else {
        return;
    };
    let r = check(&elf, &["generic.c"], &[], None);
    for name in ASKED {
        let f = func(&r, name);
        assert!(
            matches!(f.status, Status::Mismatch(_)),
            "GCC, wrong: {name}: {:?}",
            f.status
        );
    }
}

const UNTOLD: &str = "the type of a conditional expression of two pointers is not known";

#[track_caller]
fn expect_mismatch(r: &Report, names: &[&str], what: &str) {
    for name in names {
        let f = func(r, name);
        assert!(
            matches!(f.status, Status::Mismatch(_)),
            "{what}: {name}: {:?}",
            f.status
        );
    }
}

/// A conditional expression of a pointer to `long` and a pointer to `int`: C gives it no
/// type, and a compiler that accepts it gives it the type `void *` (one byte to the next,
/// a size of 1).  cverif took the type of the second operand: the right binary was a
/// difference, and the binary of a compiler that took the two for one type was proved,
/// with `long` a type of its own and with `long` read as `int` alike.  What depends on the
/// type is refused; the value, converted to a type, is what it is under any.  Two pointers
/// to `int` are of one type where `long` is a type of its own; read as `int`, either may
/// be a pointer to `long`, but for a call through them: no compiler calls through a `void
/// *`.  With a pointer to `void` the type is the other operand's only where that pointer
/// is written as a null pointer constant; else it is `void *` to C, and not taken for the
/// other's either.
#[test]
fn the_type_of_a_conditional_of_two_pointers_is_not_taken_for_granted() {
    const TYPED: &[&str] = &["size", "step", "which", "plain", "mixed"];
    const VALUE: &[&str] = &["either", "first", "main"];
    let keep = [
        "size", "step", "which", "plain", "call", "mixed", "null", "either", "first", "next",
    ];
    for wrong in [false, true] {
        let mut flags = vec!["-fpermissive", "-w"];
        if wrong {
            flags.push("-DWRONG");
        }
        // The unit alone: its compiler is identified, and `long` is a type of its own.
        let mut alone = vec!["-g"];
        alone.extend(&flags);
        let Some(elf) = build(&[("cond.c", &alone)], &keep) else {
            return;
        };
        let r = check(&elf, &["cond.c"], &[], None);
        let what = format!("the unit alone, wrong {wrong}");
        expect_refused(&r, TYPED, &[UNTOLD], &[], &what);
        expect_proved(&r, VALUE, &what);
        expect_proved(&r, &["next", "null"], &what);
        if wrong {
            expect_mismatch(&r, &["call"], &what);
        } else {
            expect_proved(&r, &["call"], &what);
        }
        // No compiler identified: `long` is read as `int`, and two pointers to `int` may be
        // pointers to two types.
        let mut bare = vec!["-g0", "-fno-ident"];
        bare.extend(&flags);
        let Some(elf) = build(&[("cond.c", &bare)], &keep) else {
            return;
        };
        let r = check(&elf, &["cond.c"], &[], None);
        let what = format!("no compiler identified, wrong {wrong}");
        expect_refused(&r, TYPED, &[UNTOLD], &[], &what);
        expect_refused(&r, &["next"], &[UNTOLD, "--compiler"], &[], &what);
        expect_proved(&r, VALUE, &what);
        expect_proved(&r, &["null"], &what);
        // (A call through two pointers that read alike is one through the type read.)
        if wrong {
            expect_mismatch(&r, &["call"], &what);
        } else {
            expect_proved(&r, &["call"], &what);
        }
    }
}

/// The built-ins that pass a value on with a hint convert it as their prototype says and
/// have its result type: `__builtin_expect` is a `long` (of an `unsigned` it may be
/// negative, of a `long long` it is the low half), `__builtin_assume_aligned` a `void *`.
/// They had the type of their argument, and the binary of a compiler that had computed so
/// was proved, with `long` a type of its own and with `long` read as `int` alike.
#[test]
fn a_hint_has_the_type_of_its_prototype() {
    const TYPED: &[&str] = &["negative", "nonzero", "probably", "after", "size"];
    let keep = ["negative", "nonzero", "probably", "after", "size", "type", "usual"];
    for wrong in [false, true] {
        let flags: &[&str] = if wrong { &["-DWRONG"] } else { &[] };
        // The unit alone: its compiler is identified, and `long` is a type of its own.
        let mut alone = vec!["-g"];
        alone.extend(flags);
        let Some(elf) = build(&[("hint.c", &alone)], &keep) else {
            return;
        };
        let r = check(&elf, &["hint.c"], &[], None);
        let what = format!("the unit alone, wrong {wrong}");
        expect_proved(&r, &["type", "usual", "main"], &what);
        if wrong {
            expect_mismatch(&r, TYPED, &what);
        } else {
            expect_proved(&r, TYPED, &what);
        }
        // No compiler identified: `long` is read as `int`, which has the width and the sign
        // of `long`.
        let mut bare = vec!["-g0", "-fno-ident"];
        bare.extend(flags);
        let Some(elf) = build(&[("hint.c", &bare)], &keep) else {
            return;
        };
        let r = check(&elf, &["hint.c"], &[], None);
        let what = format!("no compiler identified, wrong {wrong}");
        expect_proved(&r, &["usual", "main"], &what);
        expect_refused(&r, &["type"], &["`int` and `long` are read as one type"], &[], &what);
        if wrong {
            expect_mismatch(&r, TYPED, &what);
        } else {
            expect_proved(&r, TYPED, &what);
        }
    }
}
