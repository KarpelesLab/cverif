//! What the preprocessor does not know is not guessed: of a compiler the image does not
//! identify, whether `__GNUC__`, `__clang__`... are defined (code that chooses an
//! implementation by compiler); of a header `__has_include` does not find in cverif's
//! include directories, whether the compiler found it elsewhere.  An `#if` whose value
//! depends on either refuses the unit, unless `--compiler` names the compiler or
//! `--include-paths-complete` says the directories given are all the compiler's.
//!
//! The binary tests need `arm-none-eabi-gcc` and `arm-none-eabi-objcopy`; skipped without.

#[path = "support/cc_cache.rs"]
mod cc_cache;

use cverif::c::target::Compiler;
use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

fn unique(ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("prepro");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!(
        "{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/prepro")
        .join(name)
}

fn text(src: &str, o: &cverif::c::Options) -> Result<cverif::c::ast::Program, String> {
    cverif::c::parse_text("t.c", src, o)
}

fn unknown() -> cverif::c::Options {
    cverif::c::Options::default()
}

fn gcc() -> cverif::c::Options {
    let mut o = cverif::c::Options::default();
    o.target.compiler = Compiler::Gcc(13, 2, 1);
    o
}

/// Of a compiler not identified, an `#ifdef`, `defined()` or `#if` value that depends on a
/// compiler's macro refuses the unit, with a message that says how to name the compiler;
/// one that does not depend on it (`|| 1`), or a name the source or `-D` / `-U` decided, is
/// read.  An identified compiler's macros are known.
#[test]
fn compiler_macros_of_an_unidentified_compiler() {
    let o = unknown();
    for src in [
        "#ifdef __GNUC__\nint x;\n#endif\n",
        "#ifndef __clang__\nint x;\n#endif\n",
        "#if defined(__GNUC__)\nint x;\n#endif\n",
        "#if !defined __ARMCC_VERSION\nint x;\n#endif\n",
        "#if __GNUC__ >= 4\nint x;\n#endif\n",
        "#define GCC_AT_LEAST(a) (__GNUC__ >= (a))\n#if GCC_AT_LEAST(4)\nint x;\n#endif\n",
        "#if defined(__ICCARM__) || defined(__GNUC__)\nint x;\n#endif\n",
        "#ifdef __STRICT_ANSI__\nint x;\n#endif\n",
        "#ifdef __OPTIMIZE__\nint x;\n#endif\n",
        "#ifdef __has_builtin\nint x;\n#endif\n",
        "#if defined(__has_include)\nint x;\n#endif\n",
    ] {
        let Err(e) = text(src, &o) else {
            panic!("read with an unidentified compiler:\n{src}")
        };
        assert!(e.contains("--compiler"), "{src}: {e}");
        text(src, &gcc()).unwrap_or_else(|e| panic!("GCC:\n{src}: {e}"));
    }
    // Not dependent on the unknown value, or decided by the source.
    for src in [
        "#if defined(__GNUC__) || 1\nint x;\n#endif\n",
        "#if 0 && __GNUC__\n#error\n#endif\nint x;\n",
        "#define __GNUC__ 4\n#if __GNUC__ < 4\n#error\n#endif\nint x;\n",
        "#undef __GNUC__\n#ifdef __GNUC__\n#error\n#endif\nint x;\n",
        "#ifdef __cverif__\nint x;\n#endif\n",
        "#ifdef SOME_PROJECT_MACRO\n#error\n#endif\nint x;\n",
    ] {
        text(src, &o).unwrap_or_else(|e| panic!("{src}: {e}"));
    }
    // -D and -U decide them too.
    let srcs = [corpus("gnu.c")];
    let mut d = unknown();
    d.defines = vec![("__GNUC__".into(), "13".into())];
    d.undefines = vec!["__clang__".into()];
    cverif::c::parse_files(&srcs, &d).expect("-D__GNUC__");
    let Err(e) = cverif::c::parse_files(&srcs, &unknown()) else {
        panic!("gnu.c read with an unidentified compiler")
    };
    assert!(e.contains("__GNUC__") && e.contains("--compiler"), "{e}");
    // The `--compiler` of the options replaces what the image records (or does not).
    assert_eq!(Compiler::parse("gcc-13.2.1"), Some(Compiler::Gcc(13, 2, 1)));
    assert_eq!(Compiler::parse("clang-18.1.8"), Some(Compiler::Clang(18, 1, 8)));
    for bad in ["gcc", "gcc-13", "gcc-13.2", "icc-1.2.3", "gcc-13.2.1.4", "gcc-a.b.c"] {
        assert_eq!(Compiler::parse(bad), None, "{bad}");
    }
}

/// `__has_include` of a header cverif does not find refuses the unit unless the include
/// paths are declared complete (then it is 0); one it finds is 1.
#[test]
fn has_include_of_a_header_not_found() {
    let srcs = [corpus("include.c")];
    let Err(e) = cverif::c::parse_files(&srcs, &gcc()) else {
        panic!("read without the header's directory")
    };
    assert!(
        e.contains("cverif_optional.h") && e.contains("-I") && e.contains("--include-paths-complete"),
        "{e}"
    );
    let mut with = gcc();
    with.include_dirs = vec![corpus("opt")];
    cverif::c::parse_files(&srcs, &with).expect("found");
    let mut complete = gcc();
    complete.include_paths_complete = true;
    cverif::c::parse_files(&srcs, &complete).expect("declared complete");
    // A header cverif has built in is found; `X || 1` does not depend on the query.
    text("#if !__has_include(<stdint.h>)\n#error\n#endif\nint x;\n", &gcc()).expect("built in");
    text("#if __has_include(<nope.h>) || 1\nint x;\n#endif\n", &gcc()).expect("|| 1");
    assert!(text("#if __has_include(\"nope.h\")\nint x;\n#endif\n", &gcc()).is_err());
    assert!(text("#if __has_include_next(<nope.h>)\nint x;\n#endif\n", &gcc()).is_err());
}

fn have_gcc() -> bool {
    let ok = |c: &str| {
        Command::new(c)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if ok("arm-none-eabi-gcc") && ok("arm-none-eabi-objcopy") {
        return true;
    }
    eprintln!("skipping: no arm-none-eabi-gcc or arm-none-eabi-objcopy");
    false
}

/// An object file built by GCC from `src` with `flags`, without what identifies the compiler
/// (no debug information, no `.comment`), as a raw image would be.
fn anonymous(src: &Path, flags: &[&str]) -> PathBuf {
    let obj = unique("o");
    let out = cc_cache::output(
        Command::new("arm-none-eabi-gcc")
            .args(["-mthumb", "-mcpu=cortex-m4", "-Os", "-g0", "-c"])
            .args(flags)
            .arg(src)
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let out = Command::new("arm-none-eabi-objcopy")
        .args(["-R", ".comment"])
        .arg(&obj)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    obj
}

fn load(obj: &Path) -> Image {
    Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF")
}

fn check(image: &Image, src: &Path, copts: &cverif::c::Options) -> Result<Report, String> {
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts.with_target(image))?;
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    Ok(verify(&prog, image, &opts))
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {:?} {}: {}\n", f.status, f.name, f.status.detail()))
        .collect()
}

fn gcc_version() -> Compiler {
    let o = Command::new("arm-none-eabi-gcc")
        .arg("-dumpfullversion")
        .output()
        .unwrap();
    let v = String::from_utf8_lossy(&o.stdout);
    let mut it = v.trim().split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    Compiler::Gcc(it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// Mutant: a binary of the non-GNU branches of `#ifdef __GNUC__` code, in an image that does
/// not identify its compiler.  cverif used to read such an image as built by a compiler
/// without `__GNUC__` and proved it, although GCC or clang (which built nearly every ARM
/// binary) would have compiled the other branches.  Now the unit is refused; with
/// `--compiler`, GCC's own binary is proved and the mutant is a difference.
#[test]
fn unidentified_compiler_does_not_prove_the_non_gnu_branch() {
    if !have_gcc() {
        return;
    }
    let src = corpus("gnu.c");
    let mutant = anonymous(&corpus("nongnu.c"), &[]);
    let real = anonymous(&src, &[]);
    let (mutant_image, real_image) = (load(&mutant), load(&real));
    assert_eq!(
        cverif::c::target::Target::for_image(&mutant_image).compiler,
        Compiler::Unknown,
        "the image still identifies its compiler"
    );
    for image in [&mutant_image, &real_image] {
        let e = check(image, &src, &unknown()).expect_err("gnu.c is refused");
        assert!(e.contains("__GNUC__"), "{e}");
    }
    // Read as cverif used to read it (as if the compiler defined none of them), the mutant
    // is proved: what was wrong.
    let mut old = unknown();
    old.undefines = vec!["__GNUC__".into(), "__clang__".into()];
    let r = check(&mutant_image, &src, &old).unwrap();
    assert!(
        r.funcs.len() == 3 && r.funcs.iter().all(|f| f.status == Status::Proved),
        "{}",
        describe(&r)
    );
    let mut named = unknown();
    named.compiler = Some(gcc_version());
    let r = check(&real_image, &src, &named).unwrap();
    assert_eq!(r.funcs.len(), 3, "{}", describe(&r));
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "GCC's binary\n{}", describe(&r));
    }
    let r = check(&mutant_image, &src, &named).unwrap();
    assert_eq!(r.funcs.len(), 3, "{}", describe(&r));
    for f in &r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "mutant\n{}", describe(&r));
    }
    // The command line: the run names the assumption.
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&real)
        .arg(&src)
        .args(["-j", "2", "--compiler"])
        .arg(match gcc_version() {
            Compiler::Gcc(a, b, c) => format!("gcc-{a}.{b}.{c}"),
            _ => unreachable!(),
        })
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(
        stdout.contains("assumptions:     compiler (the image was built by GCC"),
        "{stdout}"
    );
    assert!(stdout.contains("source read as:  GCC "), "{stdout}");
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&real)
        .arg(&src)
        .args(["--compiler", "gcc-13"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("gcc-X.Y.Z"));
    for f in [mutant, real] {
        let _ = std::fs::remove_file(f);
    }
}

/// Mutant: a binary of the branch for a header that is missing, where the source chooses
/// with `__has_include`.  cverif used to read a header it did not find as absent and proved
/// it, although the compiler may have found the header in a directory cverif was not given.
/// Now the unit is refused; given the directory, the binary built with the header is proved
/// and the mutant is a difference; with `--include-paths-complete` the header is absent.
#[test]
fn has_include_does_not_prove_the_branch_for_a_missing_header() {
    if !have_gcc() {
        return;
    }
    let src = corpus("include.c");
    let opt = corpus("opt");
    let real = anonymous(&src, &["-I", opt.to_str().unwrap()]);
    let mutant = anonymous(&src, &[]);
    let mut gcc = unknown();
    gcc.compiler = Some(gcc_version());
    for obj in [&real, &mutant] {
        let e = check(&load(obj), &src, &gcc).expect_err("include.c is refused");
        assert!(e.contains("cverif_optional.h"), "{e}");
    }
    let mut with = gcc.clone();
    with.include_dirs = vec![opt];
    let r = check(&load(&real), &src, &with).unwrap();
    assert!(
        r.funcs.iter().all(|f| f.status == Status::Proved) && !r.funcs.is_empty(),
        "{}",
        describe(&r)
    );
    let r = check(&load(&mutant), &src, &with).unwrap();
    assert!(
        r.funcs.iter().all(|f| matches!(f.status, Status::Mismatch(_))) && !r.funcs.is_empty(),
        "mutant\n{}",
        describe(&r)
    );
    // Declared complete: the header is taken not to exist.
    let mut complete = gcc.clone();
    complete.include_paths_complete = true;
    let r = check(&load(&mutant), &src, &complete).unwrap();
    assert!(
        r.funcs.iter().all(|f| f.status == Status::Proved) && !r.funcs.is_empty(),
        "{}",
        describe(&r)
    );
    assert!(
        complete
            .assumptions(&load(&mutant))
            .iter()
            .any(|(n, _)| n == "include-paths-complete")
    );
    for f in [real, mutant] {
        let _ = std::fs::remove_file(f);
    }
}

/// Issue #100: conditional directives among the arguments of a function-like macro belong to
/// the conditionals around the call, as GCC and clang process them: an `#if` opened there may
/// close after the call.  The unit used to be skipped (`#endif without #if`).  Each branch,
/// chosen with `-D`, is the one GCC compiled: its binary is proved and the other branch's
/// is a difference.
#[test]
fn conditionals_among_macro_arguments() {
    let src = corpus("args_cond.c");
    let mut with_b = gcc();
    with_b.defines = vec![("WITH_B".into(), "1".into())];
    for o in [&gcc(), &with_b] {
        cverif::c::parse_files(std::slice::from_ref(&src), o).expect("read");
    }
    // Unbalanced among the arguments: still an error, not a guess.
    assert!(text("#define F(x) x\nint v = F(1\n#endif\n);\n", &gcc()).is_err());
    assert!(text("#define F(x) x\n#if 1\nint v = F(1\n#else\n2);\n", &gcc()).is_err());
    if !have_gcc() {
        return;
    }
    let build = |flags: &[&str]| {
        let obj = unique("o");
        let out = cc_cache::output(
            Command::new("arm-none-eabi-gcc")
                .args(["-mthumb", "-mcpu=cortex-m4", "-Os", "-c"])
                .args(flags)
                .arg(&src)
                .arg("-o")
                .arg(&obj),
        )
        .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        obj
    };
    let (plain, b) = (build(&[]), build(&["-DWITH_B"]));
    for (obj, read, same) in [
        (&plain, gcc(), true),
        (&b, with_b.clone(), true),
        (&plain, with_b.clone(), false),
        (&b, gcc(), false),
    ] {
        let r = check(&load(obj), &src, &read).unwrap();
        for name in ["set", "set2"] {
            let f = (r.funcs.iter().find(|f| f.name == name)).unwrap_or_else(|| panic!("{}", describe(&r)));
            if same {
                assert_eq!(f.status, Status::Proved, "{}", describe(&r));
            } else {
                assert!(matches!(f.status, Status::Mismatch(_)), "{}", describe(&r));
            }
        }
    }
    for f in [plain, b] {
        let _ = std::fs::remove_file(f);
    }
}
