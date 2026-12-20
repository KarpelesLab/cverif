//! What the preprocessor does not know is not guessed: of a compiler the image does not
//! identify, whether `__GNUC__`, `__clang__`... are defined (code that chooses an
//! implementation by compiler); of a header `__has_include` does not find in cverif's
//! include directories, whether the compiler found it elsewhere.  An `#if` whose value
//! depends on either is not_sure: the unit is read both ways, and a function whose source
//! differs between them is proved only if it is proved under each.
//!
//! The binary tests need `arm-none-eabi-gcc` and `arm-none-eabi-objcopy`; skipped without.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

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

/// An unknown escape must leave the lexer on a UTF-8 boundary (#179).
#[test]
fn non_ascii_escape_is_a_source_error() {
    use cverif::c::lex::{Tok, tokenize};

    for literal in [r#""\é""#, r#"u8"\中""#, r#"L"\🦀""#, r"'\é'", r"U'\中'"] {
        let error = tokenize(&format!("\n{literal}"), 7).unwrap_err();
        assert_eq!((error.loc.file, error.loc.line), (7, 2));
        assert!(error.msg.contains("unsupported escape"), "{error:?}");
    }
    // A literal backslash before UTF-8 and a universal character name are both valid.
    let tokens = tokenize(r#""\\é" "\u00e9""#, 0).unwrap();
    assert_eq!(tokens[0].tok, Tok::Str("\\é".as_bytes().into()));
    assert_eq!(tokens[1].tok, Tok::Str("é".as_bytes().into()));
}

#[test]
fn non_ascii_escape_skips_only_its_source_file() {
    let bad = unique("c");
    let good = unique("c");
    std::fs::write(&bad, "const char *word(void)\n{\n    return \"\\é\";\n}\n").unwrap();
    std::fs::write(&good, "int other(void) { return 42; }\n").unwrap();
    let (prog, skipped) = cverif::c::parse_files_lenient(&[bad.clone(), good.clone()], &gcc()).unwrap();
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert_eq!(skipped[0].0, bad);
    assert!(
        skipped[0]
            .1
            .contains(&format!("{}:3: unsupported escape", bad.display())),
        "{skipped:?}"
    );
    assert!(prog.funcs.iter().any(|f| &*f.name == "other"));
    let _ = std::fs::remove_file(bad);
    let _ = std::fs::remove_file(good);
}

/// Of a compiler not identified, an `#ifdef`, `defined()` or `#if` value that depends on a
/// compiler's macro is not_sure: the unit is read both ways (it used to be refused).  One
/// that does not depend on it (`|| 1`), or a name the source or `-D` / `-U` decided, is read
/// once.  An identified compiler's macros are known.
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
        text(src, &o).unwrap_or_else(|e| panic!("an unidentified compiler:\n{src}: {e}"));
        let mut built = gcc();
        built.command_line = Some(vec!["-Os".into()]);
        text(src, &built).unwrap_or_else(|e| panic!("GCC:\n{src}: {e}"));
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
    cverif::c::parse_files(&srcs, &unknown()).expect("gnu.c read both ways");
    // The `--compiler` of the options replaces what the image records (or does not).
    assert_eq!(Compiler::parse("gcc-13.2.1"), Some(Compiler::Gcc(13, 2, 1)));
    assert_eq!(Compiler::parse("clang-18.1.8"), Some(Compiler::Clang(18, 1, 8)));
    for bad in ["gcc", "gcc-13", "gcc-13.2", "icc-1.2.3", "gcc-13.2.1.4", "gcc-a.b.c"] {
        assert_eq!(Compiler::parse(bad), None, "{bad}");
    }
}

/// `__has_include` of a header cverif does not find is not_sure (the unit is read both
/// ways, never as if the header were absent); one it finds is 1.
#[test]
fn has_include_of_a_header_not_found() {
    let srcs = [corpus("include.c")];
    cverif::c::parse_files(&srcs, &gcc()).expect("read both ways");
    let mut with = gcc();
    with.include_dirs = vec![corpus("opt")];
    cverif::c::parse_files(&srcs, &with).expect("found");
    // A header every C implementation has is found; `X || 1` does not depend on the query.
    text("#if !__has_include(<stdint.h>)\n#error\n#endif\nint x;\n", &gcc()).expect("built in");
    text("#if __has_include(<nope.h>) || 1\nint x;\n#endif\n", &gcc()).expect("|| 1");
    text("#if __has_include(\"nope.h\")\nint x;\n#endif\n", &gcc()).expect("not_sure");
    text("#if __has_include_next(<nope.h>)\nint x;\n#endif\n", &gcc()).expect("not_sure");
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
    Image::from_elf(&minilib::read(obj)).expect("load ELF")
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
/// binary) would have compiled the other branches.  Now the source is read both ways, and
/// neither binary is proved; with `--compiler`, GCC's own binary is proved and the mutant
/// is a difference.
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
        let r = check(image, &src, &unknown()).unwrap();
        assert!(
            r.funcs.len() == 3
                && (r.funcs.iter()).all(|f| matches!(&f.status, Status::Inconclusive(w) if w.contains("not_sure"))),
            "{}",
            describe(&r)
        );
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
        stdout.contains("assumptions:     compiler (the units that have no record of their compiler were built by GCC"),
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
/// Now neither binary is proved (the reading where the header is there cannot be read:
/// UNSUPPORTED); given the directory, the binary built with the header is proved and the
/// mutant is a difference.  `--include-paths-complete` no longer says the header is absent.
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
        let r = check(&load(obj), &src, &gcc).unwrap();
        assert!(
            !r.funcs.is_empty()
                && (r.funcs.iter())
                    .all(|f| matches!(&f.status, Status::Unsupported(w) if w.contains("cverif_optional.h"))),
            "{}",
            describe(&r)
        );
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
    // Declared complete: no longer read, the mutant is not proved.
    let mut complete = gcc.clone();
    #[allow(deprecated)]
    {
        complete.include_paths_complete = true;
    }
    let r = check(&load(&mutant), &src, &complete).unwrap();
    assert!(
        r.funcs.iter().all(|f| f.status != Status::Proved) && !r.funcs.is_empty(),
        "{}",
        describe(&r)
    );
    assert!(
        !complete
            .assumptions(&load(&mutant))
            .iter()
            .any(|(n, _)| n.contains("include-paths"))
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

/// An object file built by `cc` (`arm-none-eabi-gcc` or `clang`) from `src` with `flags`,
/// without debug information: `.comment` identifies the compiler, nothing records the options.
fn built(cc: &str, src: &Path, flags: &[&str]) -> PathBuf {
    let obj = unique("o");
    let mut cmd = Command::new(cc);
    if cc == "clang" {
        cmd.args(["--target=arm-none-eabi", "-Wno-unused-command-line-argument"]);
    }
    let out = cc_cache::output(
        cmd.args(["-mthumb", "-g0", "-c"])
            .args(flags)
            .arg(src)
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    obj
}

fn options(o: &str) -> Option<Vec<String>> {
    Some(o.split_whitespace().map(String::from).collect())
}

/// Of an identified compiler whose options the image does not record (no `-g`, clang without
/// `-grecord-command-line`), the macros the options decide are not known: an `#if` that
/// depends on one is not_sure, read both ways (it used to refuse the unit).  Given the
/// options, they are as the compiler defines them; `-D` / `-U` decide them too.
#[test]
fn option_macros_of_a_build_whose_options_are_not_recorded() {
    for src in [
        "#ifdef __OPTIMIZE__\nint x;\n#endif\n",
        "#ifndef __OPTIMIZE_SIZE__\nint x;\n#endif\n",
        "#ifdef __NO_INLINE__\nint x;\n#endif\n",
        "#if __STDC_VERSION__ >= 201112L\nint x;\n#endif\n",
        "#if defined(__STDC_VERSION__)\nint x;\n#endif\n",
        "#ifdef __STRICT_ANSI__\nint x;\n#endif\n",
        "#if __STDC_HOSTED__\nint x;\n#endif\n",
        "#ifdef __GNUC_STDC_INLINE__\nint x;\n#endif\n",
        "#ifdef __FAST_MATH__\nint x;\n#endif\n",
        "#if __FINITE_MATH_ONLY__\nint x;\n#endif\n",
        "#ifdef __SSP_STRONG__\nint x;\n#endif\n",
        "#ifdef __PIC__\nint x;\n#endif\n",
        "#define V __STDC_VERSION__\n#if V < 199901L\nint x;\n#endif\n",
    ] {
        text(src, &gcc()).unwrap_or_else(|e| panic!("without the options:\n{src}: {e}"));
    }
    // Not dependent on them, or decided by the source, -D or -U.
    for src in [
        "#if defined(__OPTIMIZE__) || 1\nint x;\n#endif\n",
        "#define __OPTIMIZE__ 1\n#ifndef __OPTIMIZE__\n#error\n#endif\nint x;\n",
        "#ifdef __GNUC__\nint x;\n#endif\n",
        "#ifdef __CHAR_UNSIGNED__\nint x;\n#endif\n",
    ] {
        text(src, &gcc()).unwrap_or_else(|e| panic!("{src}: {e}"));
    }
    let mut d = gcc();
    d.defines = vec![("__OPTIMIZE__".into(), "1".into())];
    d.undefines = vec!["__STRICT_ANSI__".into()];
    d.std = Some(201112);
    let srcs = [corpus("options.c")];
    cverif::c::parse_files(&srcs, &d).expect("decided by -D, -U and -std");
    cverif::c::parse_files(&srcs, &gcc()).expect("options.c read both ways");
    // An explicit dialect overrides the compiler's default at either boundary.
    for (major, default) in [(7, 201112), (8, 201710), (10, 201710), (14, 201710), (15, 202311)] {
        let mut t = gcc().target;
        t.compiler = Compiler::Gcc(major, 1, 0);
        for (opt, version) in [("-Os", default), ("-std=gnu99", 199901), ("-std=c11", 201112)] {
            let defs = t.with_command_line(&[opt]).predefines();
            assert!(
                defs.contains(&format!("#define __STDC_VERSION__ {version}L\n")),
                "GCC {major} {opt}"
            );
        }
    }
    // Given: as GCC 13 defines them.
    let given = |o: &str| {
        let mut g = gcc();
        g.command_line = options(o);
        g
    };
    for (o, src) in [
        (
            "-Os",
            "#if !defined(__OPTIMIZE__) || !defined(__OPTIMIZE_SIZE__) || defined(__NO_INLINE__)\n#error\n#endif\n",
        ),
        (
            "-O0",
            "#if defined(__OPTIMIZE__) || defined(__OPTIMIZE_SIZE__) || !defined(__NO_INLINE__)\n#error\n#endif\n",
        ),
        (
            "",
            "#if defined(__OPTIMIZE__) || __STDC_VERSION__ != 201710L || defined(__STRICT_ANSI__)\n#error\n#endif\n",
        ),
        (
            "-O2 -fno-inline",
            "#if !defined(__OPTIMIZE__) || !defined(__NO_INLINE__)\n#error\n#endif\n",
        ),
        (
            "-std=c99",
            "#if __STDC_VERSION__ != 199901L || !defined(__STRICT_ANSI__)\n#error\n#endif\n",
        ),
        (
            "-std=gnu11",
            "#if __STDC_VERSION__ != 201112L || defined(__STRICT_ANSI__)\n#error\n#endif\n",
        ),
        (
            "-std=gnu89",
            "#if defined(__STDC_VERSION__) || defined(__GNUC_STDC_INLINE__) || !defined(__GNUC_GNU_INLINE__)\n#error\n#endif\n",
        ),
        (
            "-ansi",
            "#if defined(__STDC_VERSION__) || !defined(__STRICT_ANSI__)\n#error\n#endif\n",
        ),
        ("-ffreestanding", "#if __STDC_HOSTED__ != 0\n#error\n#endif\n"),
        (
            "-ffast-math",
            "#if !defined(__FAST_MATH__) || __FINITE_MATH_ONLY__ != 1 || !defined(__NO_MATH_ERRNO__)\n#error\n#endif\n",
        ),
        (
            "-fstack-protector-strong",
            "#if __SSP_STRONG__ != 3 || defined(__SSP__)\n#error\n#endif\n",
        ),
        ("-fPIE", "#if __PIC__ != 2 || __pie__ != 2\n#error\n#endif\n"),
    ] {
        text(&format!("{src}int x;\n"), &given(o)).unwrap_or_else(|e| panic!("{o}: {e}"));
    }
    // -fsigned-char: plain char is signed (see tests/build_options.rs), the last one wins.
    let signed = "#if defined(__CHAR_UNSIGNED__) || CHAR_MIN != -128 || '\\xff' != -1\n#error\n#endif\n";
    text(
        &format!("#include <limits.h>\n{signed}int x;\n"),
        &given("-Os -fsigned-char"),
    )
    .expect("-fsigned-char");
    let unsigned = "#if !defined(__CHAR_UNSIGNED__) || CHAR_MIN != 0 || '\\xff' != 255\n#error\n#endif\n";
    text(
        &format!("#include <limits.h>\n{unsigned}int x;\n"),
        &given("-fsigned-char -funsigned-char"),
    )
    .expect("the last one wins");
    // Options whose meaning cverif does not model refuse the unit.
    for o in [
        "-ftrapv",
        "-fwrapv-pointer",
        "-fno-strict-overflow",
        "-fno-delete-null-pointer-checks",
    ] {
        let Err(e) = text("int x;\n", &given(&format!("-Os {o}"))) else {
            panic!("{o}")
        };
        assert!(e.contains(o), "{e}");
    }
    // The core: not known without build attributes or --cpu, read both ways.
    for src in [
        "#ifdef __ARM_FEATURE_DSP\nint x;\n#endif\n",
        "#if __ARM_ARCH >= 7\nint x;\n#endif\n",
        "#ifdef __thumb2__\nint x;\n#endif\n",
        "#ifdef __SOFTFP__\nint x;\n#endif\n",
    ] {
        text(src, &given("-Os")).unwrap_or_else(|e| panic!("without the core:\n{src}: {e}"));
    }
}

/// A unit of a linked image may have a smaller core or FPU than the
/// merged attributes say. Use the unit's own options for its macros.
#[test]
fn arm_macros_follow_the_units_options() {
    use cverif::c::target::Target;
    use cverif::thumb::arch::Fpu;

    let mut image = Target::default();
    image.compiler = Compiler::Gcc(10, 3, 1);
    image.arch = Some("v8-M.mainline".into());
    image.dsp = Some(true);
    image.fpu = Some(Fpu::Present { double: true, v8: true });
    image.hard_float = true;
    let m4 = image.for_unit("GNU C99 10.3.1 -mcpu=cortex-m4 -mfpu=fpv4-sp-d16 -mfloat-abi=hard -march=armv7e-m+fp");
    let defs = m4.predefines();
    for d in [
        "__ARM_ARCH 7",
        "__ARM_ARCH_7EM__ 1",
        "__ARM_FEATURE_DSP 1",
        "__ARM_FP 4",
        "__ARM_PCS_VFP 1",
    ] {
        assert!(defs.contains(&format!("#define {d}\n")), "{d}");
    }
    let soft = image.with_command_line(&[
        "-mcpu=cortex-m33+nodsp",
        "-mfpu=fpv5-d16",
        "-mfloat-abi=hard",
        "-msoft-float",
    ]);
    let defs = soft.predefines();
    for n in ["__ARM_FP", "__ARM_PCS_VFP", "__ARM_FEATURE_DSP"] {
        assert!(!defs.contains(&format!("#define {n} ")), "{n}");
        assert!(!soft.undecided().iter().any(|u| u.0 == n), "{n}");
    }
    assert!(defs.contains("#define __SOFTFP__ 1\n"));
    assert!(defs.contains("#define __ARM_FEATURE_FMA 1\n"));
    assert!(defs.contains("#define __ARM_FEATURE_LDREX 7\n"));
    let mut newer = soft.clone();
    newer.compiler = Compiler::Gcc(14, 2, 1);
    assert!(!newer.predefines().contains("#define __ARM_FEATURE_FMA "));
    newer.compiler = Compiler::Clang(18, 1, 0);
    assert!(newer.predefines().contains("#define __ARM_FEATURE_LDREX 0xf\n"));
    newer.compiler = Compiler::Clang(22, 1, 0);
    assert!(newer.predefines().contains("#define __ARM_FEATURE_LDREX 0x7\n"));
    let args = [
        "-mcpu=cortex-m7",
        "-mfpu=fpv5-d16",
        "-mfpu=fpv5-sp-d16",
        "-mfloat-abi=softfp",
    ];
    let mut raw = Target::default().with_command_line(&args);
    // GCC and clang give different values for single precision.
    assert!(raw.undecided().iter().any(|u| u.0 == "__ARM_FP"));
    assert!(!raw.undecided().iter().any(|u| u.0 == "__ARM_PCS_VFP"));
    raw.compiler = Compiler::Clang(18, 1, 0);
    assert!(raw.predefines().contains("#define __ARM_FP 0x6\n"));
    raw.compiler = image.compiler;
    assert!(raw.predefines().contains("#define __ARM_FP 4\n"));
}

/// Issue #212. The same condition chooses a function's return value
/// and an initialised object. Check both and force the other reading.
#[test]
fn arm_fp_selects_code_and_data() {
    if !have_gcc() {
        return;
    }
    let src = unique("c");
    std::fs::write(
        &src,
        "#if defined(__ARM_FP) && (__ARM_FP & 4) == 4\n\
         const int arch = 7;\n#else\nconst int arch = 6;\n#endif\n\
         int f(void) { return arch; }\n",
    )
    .unwrap();
    for abi in ["hard", "softfp", "soft"] {
        let flags = [
            "-mcpu=cortex-m4",
            "-mfpu=fpv4-sp-d16",
            &format!("-mfloat-abi={abi}"),
            "-Os",
            "-g",
        ];
        let obj = built("arm-none-eabi-gcc", &src, &flags);
        let image = load(&obj);
        let mut opts = cverif::c::Options::default();
        let r = check(&image, &src, &opts).unwrap();
        assert_eq!(r.funcs.len(), 1);
        assert_eq!(r.funcs[0].status, Status::Proved, "{abi} {}", describe(&r));
        assert_eq!(r.data_checked, 1, "{abi} {:?}", r.data_unverified);
        assert!(r.data_issues.is_empty(), "{abi} {:?}", r.data_issues);
        if abi == "soft" {
            opts.defines.push(("__ARM_FP".into(), "4".into()));
        } else {
            opts.undefines.push("__ARM_FP".into());
        }
        let r = check(&image, &src, &opts).unwrap();
        assert!(
            matches!(r.funcs[0].status, Status::Mismatch(_)),
            "{abi} {}",
            describe(&r)
        );
        assert_eq!(r.data_issues.len(), 1, "{abi} {:?}", r.data_issues);
        let _ = std::fs::remove_file(obj);
    }
    let _ = std::fs::remove_file(src);
}

/// The macros cverif derives from an image's build attributes and the options of the build
/// are those the compiler defines: compared with `-dM -E` of GCC and clang (where installed)
/// for every M-profile architecture, floating-point ABI and a few options.
#[test]
fn derived_macros_are_the_compilers() {
    if !have_gcc() {
        return;
    }
    let have_clang = Command::new("clang")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    let empty = unique("c");
    std::fs::write(&empty, "int x;\n").unwrap();
    let cores: &[&str] = &[
        "-mcpu=cortex-m0plus",
        "-mcpu=cortex-m3",
        "-mcpu=cortex-m4 -mfloat-abi=soft",
        "-mcpu=cortex-m4 -mfloat-abi=softfp -mfpu=fpv4-sp-d16",
        "-mcpu=cortex-m4 -mfloat-abi=hard -mfpu=fpv4-sp-d16",
        "-mcpu=cortex-m7 -mfloat-abi=hard -mfpu=fpv5-sp-d16",
        "-mcpu=cortex-m7 -mfloat-abi=hard -mfpu=fpv5-d16",
        "-mcpu=cortex-m23",
        "-mcpu=cortex-m33 -mfloat-abi=soft",
        "-mcpu=cortex-m33 -mfloat-abi=hard -mfpu=fpv5-sp-d16",
        "-mcpu=cortex-m4 -mfloat-abi=soft -mno-unaligned-access",
        "-march=armv8-m.main -mfloat-abi=soft",
    ];
    let opts: &[&str] = &[
        "-Os",
        "-O2 -std=c11",
        "-O0 -std=gnu99 -ffreestanding",
        "-Og -ffast-math -fPIC",
        "-O1 -fshort-enums",
    ];
    let mut compared = 0;
    for cc in ["arm-none-eabi-gcc", "clang"] {
        if cc == "clang" && !have_clang {
            eprintln!("no clang: GCC only");
            continue;
        }
        for (k, core) in cores.iter().enumerate() {
            let o = opts[k % opts.len()];
            let flags: Vec<&str> = core.split_whitespace().chain(o.split_whitespace()).collect();
            let obj = built(cc, &empty, &flags);
            let image = load(&obj);
            let target = cverif::c::target::Target::for_image(&image).with_command_line(&flags);
            assert_ne!(target.compiler, Compiler::Unknown, "{cc} {core}");
            // What cverif defines, after the predefined text.
            let mut ours: std::collections::HashMap<String, String> = Default::default();
            for line in target.predefines().lines() {
                let mut w = line.splitn(3, ' ');
                match (w.next(), w.next(), w.next()) {
                    (Some("#define"), Some(n), v) => {
                        ours.insert(n.to_string(), v.unwrap_or("").to_string());
                    }
                    (Some("#undef"), Some(n), _) => {
                        ours.remove(n);
                    }
                    _ => {}
                }
            }
            let undecided: Vec<&str> = target.undecided().iter().map(|u| u.0).collect();
            let mut cmd = Command::new(cc);
            if cc == "clang" {
                cmd.arg("--target=arm-none-eabi");
            }
            let out = cmd
                .args(["-mthumb", "-dM", "-E", "-xc", "/dev/null"])
                .args(&flags)
                .output()
                .unwrap();
            assert!(out.status.success());
            let theirs: std::collections::HashMap<String, String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|l| {
                    let mut w = l.splitn(3, ' ');
                    (w.next() == Some("#define"))
                        .then(|| (w.next().unwrap_or("").to_string(), w.next().unwrap_or("").to_string()))
                })
                .collect();
            // Every macro cverif decides from the options or the core (and so leaves out of
            // the undecided ones): the compiler's.
            let mut names: Vec<&str> = Vec::new();
            let derived = [
                "__OPTIMIZE__",
                "__OPTIMIZE_SIZE__",
                "__NO_INLINE__",
                "__STDC_VERSION__",
                "__STRICT_ANSI__",
                "__STDC_HOSTED__",
                "__GNUC_STDC_INLINE__",
                "__GNUC_GNU_INLINE__",
                "__FAST_MATH__",
                "__FINITE_MATH_ONLY__",
                "__NO_MATH_ERRNO__",
                "__SSP__",
                "__SSP_STRONG__",
                "__PIC__",
                "__pic__",
                "__PIE__",
                "__pie__",
                "__CHAR_UNSIGNED__",
                "__thumb2__",
                "__APCS_32__",
                "__THUMBEL__",
                "__THUMB_INTERWORK__",
                "__VFP_FP__",
                "__ARM_SIZEOF_WCHAR_T",
                "__GCC_ATOMIC_LLONG_LOCK_FREE",
                "__GCC_ATOMIC_TEST_AND_SET_TRUEVAL",
            ];
            names.extend(derived);
            names.extend(theirs.keys().map(String::as_str).filter(|n| {
                n.starts_with("__ARM_")
                    || n.starts_with("__GCC_ATOMIC")
                    || n.starts_with("__GCC_HAVE_SYNC")
                    || n.starts_with("__FP_FAST")
                    || *n == "__SOFTFP__"
                    || *n == "__GCC_ASM_FLAG_OUTPUTS__"
            }));
            names.extend(
                ours.keys()
                    .map(String::as_str)
                    .filter(|n| n.starts_with("__ARM_") || n.starts_with("__FP_FAST")),
            );
            names.sort();
            names.dedup();
            // (cverif's fixed predefined text has these, not the target's.)
            names.retain(|n| !matches!(*n, "__arm__" | "__ARMEL__" | "__ARM_EABI__" | "__thumb__"));
            for n in names {
                if undecided.contains(&n) {
                    continue;
                }
                let norm = |v: Option<&String>| {
                    v.map(|v| {
                        let v = v.trim().trim_end_matches('L');
                        match v.strip_prefix("0x") {
                            Some(h) => u64::from_str_radix(h, 16).map_or(v.to_string(), |n| n.to_string()),
                            None if v == "'M'" => "77".to_string(),
                            None => v.to_string(),
                        }
                    })
                };
                assert_eq!(norm(ours.get(n)), norm(theirs.get(n)), "{n}: {cc} {}", flags.join(" "));
                compared += 1;
            }
            // Of these builds (attributes, options given), only what is the compiler's own
            // choice (GCC and clang define it otherwise, or a release does) is not_sure.
            const COMPILERS_OWN: &[&str] = &[
                "__ARM_ACLE",
                "__ARM_FEATURE_LDREX",
                "__THUMB_INTERWORK__",
                "__ARM_32BIT_STATE",
                "__ARM_ASM_SYNTAX_UNIFIED__",
                "__GCC_ASM_FLAG_OUTPUTS__",
                "__GCC_ATOMIC_CHAR8_T_LOCK_FREE",
                "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_1",
                "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_2",
                "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_4",
                "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_8",
                "__ARM_FP16_ARGS",
                "__ARM_FP16_FORMAT_IEEE",
                "__FP_FAST_FMAF",
                "__FP_FAST_FMAF32",
                "__FP_FAST_FMA",
                "__FP_FAST_FMAL",
                "__FP_FAST_FMAF64",
                "__FP_FAST_FMAF32x",
                "__ARM_VFPV2__",
                "__ARM_VFPV3__",
                "__ARM_VFPV4__",
                "__ARM_FPV5__",
                "__GCC_ATOMIC_LLONG_LOCK_FREE",
                "__GCC_ATOMIC_TEST_AND_SET_TRUEVAL",
                "__GCC_IEC_559",
                "__GCC_IEC_559_COMPLEX",
                "__GXX_ABI_VERSION",
                // (Whether a sanitizer is on: these builds record nothing.)
                "__SANITIZE_ADDRESS__",
                "__SANITIZE_THREAD__",
                "__SANITIZE_HWADDRESS__",
            ];
            for u in &undecided {
                assert!(
                    COMPILERS_OWN.contains(u),
                    "{u} undecided for {cc} {}: {:?}",
                    flags.join(" "),
                    target.undecided()
                );
            }
            let _ = std::fs::remove_file(obj);
        }
    }
    assert!(compared > 100);
    let _ = std::fs::remove_file(empty);
}

/// Mutant: a binary of the branches cverif used to assume where the image records no options
/// (optimising, C17, GNU C) for code that chooses by `__OPTIMIZE__`, `__STDC_VERSION__` and
/// `__STRICT_ANSI__`, in an image GCC built without `-g`.  It was proved, although the build
/// it stands for may have been `-O0 -std=c99`, of which it is not the code.  Now the source
/// is read both ways and neither binary is proved; with `--options`, GCC's own binary of
/// those options is proved and the mutant is a difference.
#[test]
fn unrecorded_options_do_not_prove_the_guessed_branch() {
    if !have_gcc() {
        return;
    }
    let src = corpus("options.c");
    let core = ["-mcpu=cortex-m4"];
    let mutant = built(
        "arm-none-eabi-gcc",
        &corpus("options_guess.c"),
        &[&core[..], &["-O0"]].concat(),
    );
    let real = built("arm-none-eabi-gcc", &src, &[&core[..], &["-O0", "-std=c99"]].concat());
    let (mutant_image, real_image) = (load(&mutant), load(&real));
    assert!(matches!(
        cverif::c::target::Target::for_image(&mutant_image).compiler,
        Compiler::Gcc(..)
    ));
    let none = cverif::c::Options::default();
    for image in [&mutant_image, &real_image] {
        let r = check(image, &src, &none).unwrap();
        assert!(
            r.funcs.len() == 3 && r.funcs.iter().all(|f| f.status != Status::Proved),
            "{}",
            describe(&r)
        );
    }
    // Read as cverif used to read it, the mutant is proved: what was wrong.
    let mut old = none.clone();
    old.defines = vec![
        ("__OPTIMIZE__".into(), "1".into()),
        ("__STDC_VERSION__".into(), "201710L".into()),
    ];
    old.undefines = vec!["__STRICT_ANSI__".into()];
    let r = check(&mutant_image, &src, &old).unwrap();
    assert!(
        r.funcs.len() == 3 && r.funcs.iter().all(|f| f.status == Status::Proved),
        "{}",
        describe(&r)
    );
    let mut given = none.clone();
    given.command_line = options("-O0 -std=c99");
    let r = check(&real_image, &src, &given).unwrap();
    assert!(
        r.funcs.len() == 3 && r.funcs.iter().all(|f| f.status == Status::Proved),
        "GCC's binary\n{}",
        describe(&r)
    );
    let r = check(&mutant_image, &src, &given).unwrap();
    assert_eq!(r.funcs.len(), 3, "{}", describe(&r));
    for f in &r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "mutant\n{}", describe(&r));
    }
    // The command line: --options, and the run names the assumption.
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&real)
        .arg(&src)
        .args(["-j", "2", "--options", "-O0 -std=c99"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("assumptions:     options (every unit whose options the image does not record is read as compiled with -O0 -std=c99"), "{stdout}");
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&real)
        .arg(&src)
        .args(["-j", "2"])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(all.contains("--options"), "{all}");
    for f in [mutant, real] {
        let _ = std::fs::remove_file(f);
    }
}

/// A unit whose debug information records its options is read with them, also where other
/// units of the image record others; one that records `-fsigned-char` is refused.
#[test]
fn recorded_options_decide_the_macros() {
    if !have_gcc() {
        return;
    }
    let src = corpus("options.c");
    for (flags, expect) in [
        (
            &["-O2", "-std=gnu11"][..],
            [Status::Proved, Status::Proved, Status::Proved],
        ),
        (
            &["-O0", "-std=c99"][..],
            [Status::Proved, Status::Proved, Status::Proved],
        ),
    ] {
        let obj = built(
            "arm-none-eabi-gcc",
            &src,
            &[&["-mcpu=cortex-m4", "-g"][..], flags].concat(),
        );
        let r = check(&load(&obj), &src, &cverif::c::Options::default()).unwrap();
        assert_eq!(r.funcs.len(), 3, "{}", describe(&r));
        for (f, e) in r.funcs.iter().zip(expect) {
            assert_eq!(f.status, e, "{flags:?}\n{}", describe(&r));
        }
        let _ = std::fs::remove_file(obj);
    }
    // Recorded options come before --options, which is for units that record none.
    let obj = built(
        "arm-none-eabi-gcc",
        &src,
        &["-mcpu=cortex-m4", "-g", "-O2", "-std=gnu11"],
    );
    let mut other = cverif::c::Options::default();
    other.command_line = options("-O0 -std=c99");
    let r = check(&load(&obj), &src, &other).unwrap();
    assert!(
        r.funcs.len() == 3 && r.funcs.iter().all(|f| f.status == Status::Proved),
        "{}",
        describe(&r)
    );
    let obj = built("arm-none-eabi-gcc", &src, &["-mcpu=cortex-m4", "-g", "-O2", "-ftrapv"]);
    let e = check(&load(&obj), &src, &cverif::c::Options::default()).expect_err("-ftrapv");
    assert!(e.contains("-ftrapv"), "{e}");
    let _ = std::fs::remove_file(obj);
}

/// A source file whose compile unit the debug information does not name (built without `-g`,
/// or one the link left out) is not read with the options other units record: an `#if` that
/// depends on them is not_sure, read both ways, unless `--options` gives them.
#[test]
fn unit_the_debug_information_does_not_name() {
    if !have_gcc() {
        return;
    }
    let dir = unique("d");
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.c");
    std::fs::write(&a, "int a(int x) { return x + 2; }\n").unwrap();
    let b = dir.join("b.c");
    std::fs::write(&b, std::fs::read_to_string(corpus("options.c")).unwrap()).unwrap();
    let left_out = dir.join("left_out.c");
    std::fs::write(
        &left_out,
        "#ifdef __OPTIMIZE__\nint unused(int x) { return x; }\n#else\nint unused(int x) { return -x; }\n#endif\n",
    )
    .unwrap();
    let oa = built("arm-none-eabi-gcc", &a, &["-mcpu=cortex-m4", "-g", "-O2", "-std=gnu11"]);
    // b.c without debug information, at -O0: the image records nothing of its options.
    let ob = built("arm-none-eabi-gcc", &b, &["-mcpu=cortex-m4", "-O0", "-std=c99"]);
    let both = unique("o");
    let out = Command::new("arm-none-eabi-ld")
        .arg("-r")
        .arg("-o")
        .arg(&both)
        .arg(&oa)
        .arg(&ob)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = load(&both);
    let copts = cverif::c::Options::default().with_target(&image);
    for src in [&b, &left_out] {
        cverif::c::parse_files(&[a.clone(), src.clone()], &copts).unwrap_or_else(|e| panic!("{}: {e}", src.display()));
    }
    let (prog, skipped) = cverif::c::parse_files_lenient(&[a.clone(), b.clone(), left_out.clone()], &copts).unwrap();
    assert!(skipped.is_empty(), "{skipped:?}");
    assert!(prog.funcs.iter().any(|f| &*f.name == "a"));
    // Given: b.c's code is what -O0 -std=c99 makes of it, a.c is read with its records.
    let mut given = cverif::c::Options::default();
    given.command_line = options("-O0 -std=c99");
    let prog = cverif::c::parse_files(&[a.clone(), b.clone(), left_out.clone()], &given.with_target(&image)).unwrap();
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    let mut r = verify(&prog, &image, &opts);
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    r.funcs.retain(|f| f.library.is_none());
    assert!(
        r.funcs.len() == 4 && r.funcs.iter().all(|f| f.status == Status::Proved),
        "{}",
        describe(&r)
    );
    let _ = std::fs::remove_dir_all(&dir);
    for f in [oa, ob, both] {
        let _ = std::fs::remove_file(f);
    }
}

/// Where cverif reads its own stand-in for a standard header (the toolchain's was not
/// given), what the real one defines beyond the standard is not known: `__NEWLIB__`, which
/// newlib's `<string.h>` defines, is not_sure, and a function whose source depends on it is
/// not proved (the binary is newlib's branch here), nor a difference.  Given the toolchain's
/// headers (`-I`), the real `<string.h>` says, and the function is proved.
#[test]
fn library_macros_of_a_header_not_given_are_not_sure() {
    if !have_gcc() {
        return;
    }
    let src = unique("c");
    std::fs::write(
        &src,
        "#include <string.h>\nint lib(void) {\n#ifdef __NEWLIB__\n  return 1;\n#else\n  return 2;\n#endif\n}\n",
    )
    .unwrap();
    let image = load(&built(
        "arm-none-eabi-gcc",
        &src,
        &["-mcpu=cortex-m3", "-Os", "-g", "-std=gnu11"],
    ));
    let r = check(&image, &src, &cverif::c::Options::default()).unwrap();
    assert!(
        matches!(&r.funcs[0].status, Status::Inconclusive(w) if w.contains("__NEWLIB__")),
        "{}",
        describe(&r)
    );
    let include = PathBuf::from("/usr/arm-none-eabi/include");
    if include.join("newlib.h").exists() {
        let gcc_include = Command::new("arm-none-eabi-gcc")
            .arg("-print-file-name=include")
            .output()
            .unwrap();
        let gcc_include = PathBuf::from(String::from_utf8_lossy(&gcc_include.stdout).trim());
        let mut given = cverif::c::Options::default();
        given.include_dirs = vec![gcc_include, include];
        let r = check(&image, &src, &given).unwrap();
        assert_eq!(r.funcs[0].status, Status::Proved, "{}", describe(&r));
    }
    let _ = std::fs::remove_file(src);
}

/// Mutant: an image that does not identify its compiler, of the branch for any compiler but
/// TI's in code that tells TI's old ARM compiler by `__TMS470__` (as CMSIS 3's core headers
/// do).  cverif used to read `__TMS470__` as not defined there, and proved the binary,
/// although TI's compiler would have compiled the other branch.  Now the source is read both
/// ways and it is not proved; with `--compiler`, it is.
#[test]
fn unidentified_compiler_may_be_tis() {
    if !have_gcc() {
        return;
    }
    let src = unique("c");
    std::fs::write(
        &src,
        "#if defined(__TMS470__)\nint which(void) { return 1; }\n#else\nint which(void) { return 2; }\n#endif\n",
    )
    .unwrap();
    let image = load(&anonymous(&src, &[]));
    let r = check(&image, &src, &unknown()).unwrap();
    assert!(
        matches!(&r.funcs[0].status, Status::Inconclusive(w) if w.contains("__TMS470__")),
        "{}",
        describe(&r)
    );
    let mut named = unknown();
    named.compiler = Some(gcc_version());
    let r = check(&image, &src, &named).unwrap();
    assert_eq!(r.funcs[0].status, Status::Proved, "{}", describe(&r));
    let _ = std::fs::remove_file(src);
}

/// clang's own `<stddef.h>` asks `__building_module(_Builtin_stddef)` in an `#if`: an operator
/// whose answer is not_sure (the unit is read both ways), not an identifier followed by a
/// parenthesis.  The `<stddef.h>` of GCC 15 and clang declare C23's `nullptr_t` as
/// `typeof(nullptr)` where the language is C23 (which a build whose options are not recorded
/// may be): the unit reads on, and what names `nullptr_t` or `nullptr` is not verified.
#[test]
fn compilers_own_stddef() {
    for o in [gcc(), unknown()] {
        text(
            "#if !defined(_PTRDIFF_T) || (__has_feature(modules) && !__building_module(_Builtin_stddef))\n\
             #define _PTRDIFF_T\ntypedef int ptrdiff_t;\n#endif\nint x;\n",
            &o,
        )
        .expect("__building_module");
    }
    let src = "typedef __typeof__(nullptr) nullptr_t;\ntypedef typeof(nullptr) nullptr2_t;\n\
               int plain(int a) { return a + 1; }\n\
               int names_type(void) { nullptr_t p; (void)p; return 0; }\n\
               int names_value(void) { return nullptr == 0; }\n";
    let prog = text(src, &gcc()).expect("nullptr_t");
    let refused = |name: &str| {
        let f = prog.funcs.iter().find(|f| &*f.name == name).expect(name);
        f.unsupported.clone()
    };
    assert_eq!(refused("plain"), None);
    let w = refused("names_type");
    assert!(
        w.as_deref().is_some_and(|w| w.contains("nullptr_t is not modelled")),
        "{w:?}"
    );
    let w = refused("names_value");
    assert!(w.as_deref().is_some_and(|w| w.contains("nullptr")), "{w:?}");
    // (Where the source declares `nullptr` itself, as C17 lets it, and outside a typedef, it
    // is read as any expression.)
    text("int nullptr;\ntypedef typeof(nullptr) t;\nt y;\n", &gcc()).expect("declared nullptr");
    assert!(text("typeof(nullptr) z;\n", &gcc()).is_err());
}
