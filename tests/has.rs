//! The preprocessor's feature queries (`__has_builtin(x)`, `__has_attribute(x)`,
//! `__has_feature(x)`, `__has_include(<x.h>)` of a header not found, `defined(__has_builtin)`
//! ...) are not_sure unless the compiler, language or build records settle them.
//! The source is read under each answer an `#if` depends
//! on, and a function is proved only if it is proved under every reading of its source.
//!
//! Needs `arm-none-eabi-gcc` and clang for the builds; skipped without.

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
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("has");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!(
        "{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/has")
        .join(name)
}

fn build(cc: &str, flags: &[&str], src: &Path) -> Image {
    let obj = unique("o");
    let out = cc_cache::output(
        Command::new(cc)
            .args(flags)
            .args(["-Os", "-c"])
            .arg(src)
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    image
}

fn check(image: &Image, src: &Path) -> Report {
    let srcs = [src.to_path_buf()];
    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    let mut r = verify(&prog, image, &opts);
    // (Nor are their bytes counted as the program's: libgcc's `__popcountsi2`, proved
    // against its contract, is proved code whichever way `bits` was read.)
    let library: usize = (r.funcs.iter())
        .filter(|f| f.library.is_some() && f.status == Status::Proved)
        .map(|f| f.size as usize)
        .sum();
    r.bin.0 = r.bin.0.saturating_sub(library);
    r.funcs.retain(|f| f.library.is_none());
    r
}

/// Like `check`, with `--options` (the command line every unit was built with, where the
/// image does not record it), and (`told`) with `--compiler` naming the compiler the image
/// names: the compiler of the units that have no record of their own.
fn check_given(image: &Image, src: &Path, options: &[&str], told: bool) -> Report {
    let srcs = [src.to_path_buf()];
    let mut copts = cverif::c::Options::for_image(image);
    copts.command_line = Some(options.iter().map(|o| o.to_string()).collect());
    if told {
        copts.compiler = Some(copts.target.compiler);
    }
    let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    let mut r = verify(&prog, image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

/// Like `check`, the source read as `compiler` built it (`--compiler`).
fn check_as(image: &Image, src: &Path, compiler: Compiler) -> Report {
    let srcs = [src.to_path_buf()];
    let mut copts = cverif::c::Options::for_image(image);
    copts.target.compiler = compiler;
    let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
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

/// A Thumb function returning `value`, with no record of its compiler.
fn constant(value: u8) -> Image {
    Image::from_raw(&[value, 0x20, 0x70, 0x47], 0x8000, "00008000 T f\n").unwrap()
}

/// A direct include can use the stand-in. It says nothing about whether
/// the build actually had this nonstandard header (#281).
#[test]
fn strings_header_falls_back_only_without_a_target_header() {
    let dir = unique("dir");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("a.c");
    let srcs = std::slice::from_ref(&src);
    std::fs::write(&src, "#include <strings.h>\nint f(void) { return 7; }\n").unwrap();
    let mut opts = cverif::c::Options::default();
    let prog = cverif::c::parse_files(srcs, &opts).unwrap();
    for name in ["bzero", "explicit_bzero"] {
        let f = prog.funcs.iter().find(|f| &*f.name == name).unwrap();
        assert!(f.ty.proto && f.ty.params.len() == 2);
    }
    let r = verify(&prog, &constant(7), &Options::default());
    assert_eq!(r.funcs[0].status, Status::Proved, "{}", describe(&r));

    std::fs::write(
        &src,
        "#include <strings.h>\nint f(void) {\n#if __has_include(<strings.h>)\nreturn 7;\n#else\nreturn 8;\n#endif\n}\n",
    )
    .unwrap();
    let r = check(&constant(7), &src);
    assert!(matches!(r.funcs[0].status, Status::Inconclusive(_)), "{}", describe(&r));

    std::fs::write(dir.join("strings.h"), "#define TARGET_VALUE 9\n").unwrap();
    std::fs::write(&src, "#include <strings.h>\nint f(void) { return TARGET_VALUE; }\n").unwrap();
    opts.include_dirs.push(dir.clone());
    let prog = cverif::c::parse_files(srcs, &opts).unwrap();
    assert!(!prog.funcs.iter().any(|f| &*f.name == "bzero"));
    let r = verify(&prog, &constant(9), &Options::default());
    assert_eq!(r.funcs[0].status, Status::Proved, "{}", describe(&r));
    let _ = std::fs::remove_dir_all(dir);
}

/// The second reading must use the same GCC enum typing rule as the first
/// even when __NEWLIB__ is unknown because stddef.h is a stand-in (#283).
#[test]
fn alternate_readings_keep_the_enum_rule() {
    let src = unique("c");
    let body = "#include <stddef.h>
enum step { one = 1, large = 0x80000000u };
unsigned add_one(unsigned x) {
#ifdef __NEWLIB__
    return x + one;
#else
    return one + x;
#endif
}
";
    let image = Image::from_raw(&[1, 0x30, 0x70, 0x47], 0x8000, "00008000 T add_one\n").unwrap();
    let check = |body: &str| {
        std::fs::write(&src, body).unwrap();
        check_told(&image, std::slice::from_ref(&src), Some(Compiler::Gcc(16, 2, 1)))
    };
    let r = check(body);
    assert_eq!(r.funcs[0].status, Status::Proved, "{}", describe(&r));
    let r = check(&body.replace("x + one", "x + 2"));
    assert!(matches!(r.funcs[0].status, Status::Inconclusive(_)), "{}", describe(&r));
    let _ = std::fs::remove_file(src);
}

/// LVGL checks the operator before asking about a header (#207). The fallback
/// path to the header need not exist in a build that took the first path.
#[test]
fn guarded_include_uses_the_units_compiler() {
    let dir = unique("dir");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("a.c");
    std::fs::write(dir.join("conf.h"), "#define CONF_VALUE 7\n").unwrap();
    std::fs::write(
        &src,
        r#"#ifdef __has_include
#if __has_include("conf.h")
#define SIMPLE
#endif
#endif
#if defined(__has_include) && defined(SIMPLE)
#include "conf.h"
#else
#include "missing/conf.h"
#endif
int f(void) { return CONF_VALUE; }
"#,
    )
    .unwrap();
    let srcs = std::slice::from_ref(&src);
    let (good, wrong) = (constant(7), constant(8));
    for c in [
        Compiler::Gcc(10, 3, 1),
        Compiler::Gcc(12, 2, 0),
        Compiler::Clang(18, 1, 8),
    ] {
        let r = check_told(&good, srcs, Some(c));
        assert_eq!(r.funcs[0].status, Status::Proved, "{c:?} {}", describe(&r));
        let r = check_told(&wrong, srcs, Some(c));
        assert!(
            matches!(r.funcs[0].status, Status::Mismatch(_)),
            "{c:?} {}",
            describe(&r)
        );
    }
    let r = check_told(&good, srcs, None);
    assert!(matches!(&r.funcs[0].status, Status::Unsupported(w) if w.contains("defined(__has_include)")));
    let r = check_given(&good, &src, &["-std=c23"], false);
    assert_eq!(r.funcs[0].status, Status::Proved, "{}", describe(&r));
    std::fs::write(
        &src,
        "#undef __has_include\n#ifdef __has_include\n#define V 8\n#else\n#define V 7\n#endif\nint f(void){return V;}\n",
    )
    .unwrap();
    let r = check_told(&good, srcs, Some(Compiler::Gcc(12, 2, 0)));
    assert_eq!(r.funcs[0].status, Status::Proved, "{}", describe(&r));
    let _ = std::fs::remove_dir_all(dir);
}

/// GCC added both operators in version 14. Before that, newlib's alias and
/// zero fallback decide the feature checks. Neither case can turn a file-scope
/// _Static_assert into the C++ spelling in a C translation unit (#214).
#[test]
fn newlib_static_assert_in_c() {
    let src = unique("c");
    let h = r#"#ifndef __has_extension
#define __has_extension __has_feature
#endif
#ifndef __has_feature
#define __has_feature(x) 0
#endif
#if !__has_extension(c_static_assert)
#if (defined(__cplusplus) && __cplusplus >= 201103L) || __has_extension(cxx_static_assert)
#define _Static_assert(x, y) static_assert(x, y)
#endif
#endif
#define MSG_IN(id) _Static_assert((id) > 0, "id")
MSG_IN(1);
int f(void) { MSG_IN(2); return 7; }
"#;
    std::fs::write(&src, h).unwrap();
    let (good, wrong) = (constant(7), constant(8));
    let srcs = std::slice::from_ref(&src);
    let run = |image: &Image, compiler| {
        let mut copts = cverif::c::Options::for_image(image);
        copts.compiler = Some(compiler);
        copts.command_line = Some(vec!["-Os".into(), "-std=gnu99".into()]);
        let prog = cverif::c::parse_files(srcs, &copts).expect("parse C");
        verify(&prog, image, &Options::default()).funcs.remove(0).status
    };
    let old = Compiler::Gcc(10, 2, 1);
    let new = Compiler::Gcc(14, 2, 1);
    for c in [
        old,
        Compiler::Gcc(13, 3, 1),
        new,
        Compiler::Gcc(16, 2, 1),
        Compiler::Clang(18, 1, 8),
    ] {
        assert_eq!(run(&good, c), Status::Proved, "{c:?}");
        assert!(matches!(run(&wrong, c), Status::Mismatch(_)), "{c:?}");
    }
    assert!(matches!(
        check_told(&good, srcs, None).funcs[0].status,
        Status::Unsupported(_)
    ));
    // Distinguish when the header supplies its own fallback, including an
    // arbitrary feature operand which the compiler does not settle.
    std::fs::write(
        &src,
        "#ifndef __has_extension\n#define __has_extension __has_feature\n#endif\n\
         #ifndef __has_feature\n#define __has_feature(x) 0\n#endif\n\
         #if __has_extension(c_atomic)\nint f(void){return 8;}\n#else\nint f(void){return 7;}\n#endif\n",
    )
    .unwrap();
    assert_eq!(run(&good, old), Status::Proved);
    assert!(matches!(run(&good, new), Status::Inconclusive(_)));
    // GCC expands an object-like macro used as the operand. The name alone
    // cannot decide a query whose operand might mean another feature.
    std::fs::write(
        &src,
        "#define cxx_static_assert address_sanitizer\n\
         #if __has_feature(cxx_static_assert)\nint f(void){return 8;}\n#else\nint f(void){return 7;}\n#endif\n",
    )
    .unwrap();
    assert!(matches!(run(&good, new), Status::Inconclusive(_)));
    let _ = std::fs::remove_file(src);
}

/// A function that uses a built-in where the compiler has it and a fallback that means
/// something else where it does not (`#if __has_builtin(__builtin_popcount)`, a query from
/// a macro, `__has_attribute`, `__has_extension`, a query whose value does not matter):
/// which branch the compiler took is not_sure, so neither the binary of the built-in path
/// nor the binary of the fallback is proved (INCONCLUSIVE, naming both readings, nothing of
/// it counted), and a binary of neither is a difference.  (cverif used to answer from tables
/// of what GCC and clang answer: beliefs about the compiler, not what the image shows.)
#[test]
fn built_in_or_fallback() {
    let src = corpus("builtin.c");
    let fallback = corpus("fallback.c");
    let neither = unique("c");
    std::fs::write(
        &neither,
        "unsigned bits(unsigned x) { return x + 1; }
unsigned swap(unsigned x) { return x + 1; }
         unsigned clamp(unsigned x) { return x + 1; }
int known(void) { return 3; }
",
    )
    .unwrap();
    let builds: [(&str, &[&str]); 4] = [
        ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m4"]),
        ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m0plus"]),
        ("clang", &["--target=armv7em-none-eabi", "-mthumb", "-mcpu=cortex-m4"]),
        (
            "clang",
            &["--target=armv6m-none-eabi", "-mthumb", "-mcpu=cortex-m0plus"],
        ),
    ];
    for (cc, flags) in builds {
        if Command::new(cc).arg("--version").output().is_err() {
            eprintln!("skipping {cc}: not available");
            continue;
        }
        for (binary, what) in [(&src, "built-in"), (&fallback, "fallback")] {
            let image = build(cc, flags, binary);
            let compiler = cverif::c::Options::for_image(&image).target.compiler;
            let r = check(&image, &src);
            assert_eq!(r.funcs.len(), 4, "{cc} {flags:?}\n{}", describe(&r));
            let mut proved = 0;
            for f in &r.funcs {
                // The header's zero fallback decides __has_extension before
                // GCC 14 and __has_builtin before GCC 10.
                if matches!(compiler, Compiler::Gcc(..=9, ..))
                    || (matches!(compiler, Compiler::Gcc(..=13, ..)) && f.name == "clamp")
                {
                    assert_eq!(f.status, Status::Proved, "{}", describe(&r));
                    proved += f.size as usize;
                    continue;
                }
                assert!(
                    matches!(&f.status, Status::Inconclusive(why) if why.contains("not_sure") && why.contains("__has_")),
                    "{cc} {flags:?} {what}\n{}",
                    describe(&r)
                );
            }
            assert_eq!(r.bin.0, proved, "{cc} {flags:?} {what}\n{}", describe(&r));
        }
        let r = check(&build(cc, flags, &neither), &src);
        for f in &r.funcs {
            assert!(
                matches!(f.status, Status::Mismatch(_)),
                "{cc} {flags:?} neither\n{}",
                describe(&r)
            );
        }
    }
    let _ = std::fs::remove_file(&neither);
}

/// Nothing about a query refuses a unit any more: of a compiler identified or not, guarded
/// or not, a value compared (`== 1`), an operand that is a macro: the unit is read under
/// each answer the `#if`s depend on.  A reading that stops at `#error` is not one a compiler
/// made, and is not verified.
#[test]
fn queries_are_not_sure() {
    let mut gcc = cverif::c::Options::default();
    gcc.target.compiler = Compiler::Gcc(16, 1, 0);
    let unknown = cverif::c::Options::default();
    for o in [&gcc, &unknown] {
        cverif::c::parse_files(&[corpus("unguarded.c")], o).expect("read");
        cverif::c::parse_files(&[corpus("builtin.c")], o).expect("read");
    }
    let text = |s: &str, o: &cverif::c::Options| cverif::c::parse_text("t.c", s, o);
    for o in [&gcc, &unknown] {
        text(
            "#if __has_builtin(__builtin_nope) || 1\nint x;\n#else\n#error\n#endif\n",
            o,
        )
        .expect("X || 1");
        text("#if __has_builtin(__builtin_nope) && 1\nint y;\n#endif\nint x;\n", o).expect("two readings");
        text("#if __has_builtin(__builtin_nope + 1)\nint x;\n#endif\n", o).expect("not a name");
        text("#if __has_builtin(__builtin_popcount) == 1\nint x;\n#endif\n", o).expect("a value compared");
        text(
            "#define P __builtin_popcount\n#if __has_builtin(P)\nint x;\n#endif\n",
            o,
        )
        .expect("a macro operand");
        // newlib's guard: the reading where `__has_feature(c_atomic)` is nonzero stops at
        // `#error`, and is not one to verify.
        text(
            "#ifndef __has_feature\n#define __has_feature(x) 0\n#endif\n#if __has_feature(c_atomic)\n#error\n#endif\nint x;\n",
            o,
        )
        .expect("guarded");
        // An `#error` under every reading is an error.
        assert!(
            text(
                "#if __has_builtin(__builtin_x) || !__has_builtin(__builtin_x)\n#error\n#endif\n",
                o
            )
            .is_err()
        );
    }
}

/// The C library's and the compiler's own headers (newlib's `<sys/cdefs.h>` asks
/// `__has_extension(c_atomic)`, `__has_attribute(__argument_with_type_tag__)`,
/// `__has_builtin(__builtin_is_aligned)`...) are read for every compiler, identified or not,
/// with or without the build's options: what is not known (the queries, `__GNUC__` of a
/// compiler not identified, `__STDC_VERSION__` without options) is read both ways.
#[test]
fn library_headers_are_read() {
    let newlib = Path::new("/usr/arm-none-eabi/include");
    let Some(gcc_inc) = std::fs::read_dir("/usr/lib/gcc/arm-none-eabi").ok().and_then(|d| {
        d.flatten()
            .map(|e| e.path().join("include"))
            .find(|p| p.join("stddef.h").exists())
    }) else {
        eprintln!("skipping: no arm-none-eabi GCC headers");
        return;
    };
    if !newlib.join("sys/cdefs.h").exists() {
        eprintln!("skipping: no newlib headers");
        return;
    }
    let src = unique("c");
    std::fs::write(
        &src,
        "#include <stddef.h>\n#include <stdint.h>\n#include <stdbool.h>\n#include <string.h>\n\
         #include <stdlib.h>\n#include <stdio.h>\n#include <stdatomic.h>\n#include <math.h>\n\
         #include <limits.h>\n#include <sys/cdefs.h>\nint f(int x) { return x; }\n",
    )
    .unwrap();
    for compiler in [
        Compiler::Unknown,
        Compiler::Gcc(16, 2, 1),
        Compiler::Gcc(15, 1, 0),
        Compiler::Gcc(14, 2, 0),
        Compiler::Gcc(13, 3, 1),
        Compiler::Gcc(12, 2, 0),
        Compiler::Clang(22, 1, 0),
        Compiler::Clang(18, 1, 8),
        Compiler::Clang(15, 0, 7),
    ] {
        for (options, fortify) in [
            ("-O0 -std=gnu17", None),
            ("-Os -std=gnu99", Some("2")),
            ("-O2 -std=c17", Some("3")),
            ("-Os -std=c99", None),
        ] {
            let mut o = cverif::c::Options::default();
            o.target.compiler = compiler;
            // A Cortex-M4 without floating-point unit, as its build attributes say.
            o.target.arch = Some("v7E-M".into());
            o.target.dsp = Some(true);
            o.target.fpu = Some(cverif::thumb::arch::Fpu::Absent);
            o.target.unaligned_access = Some(true);
            o.target.short_enums = Some(true);
            o.include_dirs = vec![gcc_inc.clone(), newlib.to_path_buf()];
            if let Some(f) = fortify {
                o.defines.push(("_FORTIFY_SOURCE".into(), f.into()));
            }
            // (Without the options of the build, newlib's tests of __STRICT_ANSI__ and
            // __STDC_VERSION__ are read both ways.)
            if let Err(e) = cverif::c::parse_files(std::slice::from_ref(&src), &o) {
                panic!("{compiler:?} {options} fortify {fortify:?}, no options: {e}");
            }
            o.command_line = Some(options.split_whitespace().map(String::from).collect());
            if let Err(e) = cverif::c::parse_files(std::slice::from_ref(&src), &o) {
                panic!("{compiler:?} {options} fortify {fortify:?}: {e}");
            }
        }
    }
    let _ = std::fs::remove_file(&src);
}

/// The operator and the generic overflow built-ins arrived in different
/// releases. Distinguish the header fallback, a native zero and a native one (#298).
#[test]
fn generic_overflow_queries_follow_the_unit_compiler() {
    let src = unique("c");
    let srcs = std::slice::from_ref(&src);
    std::fs::write(
        &src,
        r#"#ifndef __has_builtin
#define __has_builtin(x) 2
#endif
#define SUB __has_builtin(__builtin_sub_overflow)
#define HAS(x) __has_builtin(x)
int f(void) {
#if __has_builtin(__builtin_add_overflow) == 1 && SUB == 1 && HAS(__builtin_mul_overflow) == 1
    return 7;
#elif __has_builtin(__builtin_add_overflow) == 0 && SUB == 0 && HAS(__builtin_mul_overflow) == 0
    return 8;
#else
    return 9;
#endif
}
"#,
    )
    .unwrap();
    let old = Compiler::Gcc(9, 5, 0);
    for (compiler, value) in [
        (old, 9),
        (Compiler::Gcc(10, 1, 0), 7),
        (Compiler::Gcc(10, 2, 1), 7),
        (Compiler::Clang(3, 7, 1), 8),
        (Compiler::Clang(3, 8, 0), 7),
        (Compiler::Clang(18, 1, 8), 7),
    ] {
        let good = check_told(&constant(value), srcs, Some(compiler));
        assert_eq!(good.funcs[0].status, Status::Proved, "{compiler:?} {}", describe(&good));
        let wrong = check_told(&constant(if value == 7 { 8 } else { 7 }), srcs, Some(compiler));
        assert!(
            matches!(wrong.funcs[0].status, Status::Mismatch(_)),
            "{compiler:?} {}",
            describe(&wrong)
        );
    }

    // A unit's own DW_AT_producer wins over --compiler. The compiler
    // named elsewhere in an image is only an assumption.
    let mut image = constant(7);
    image.comment = Some("GCC: (GNU) 10.2.1".into());
    let assumed = |r: &Report| {
        r.funcs[0]
            .assumes
            .iter()
            .any(|a| a.ends_with(cverif::verify::ASSUMED_COMPILER))
    };
    let inferred = check_told(&image, srcs, None);
    assert_eq!(inferred.funcs[0].status, Status::Proved, "{}", describe(&inferred));
    assert!(assumed(&inferred));
    let mut unit = cverif::lines::CompUnit::default();
    unit.name = src.to_string_lossy().into_owned();
    unit.producer = "GNU C11 10.2.1 -Os".into();
    image.units.push(unit);
    let recorded = check_told(&image, srcs, Some(old));
    assert_eq!(recorded.funcs[0].status, Status::Proved, "{}", describe(&recorded));
    assert!(!assumed(&recorded));
    let _ = std::fs::remove_file(src);
}

#[test]
fn generic_overflow_queries_respect_macros_and_unknowns() {
    let src = unique("c");
    let run = |compiler, pre: &str, query: &str| {
        let text = format!("{pre}\nint f(void) {{\n#if {query}\nreturn 7;\n#else\nreturn 8;\n#endif\n}}\n");
        std::fs::write(&src, text).unwrap();
        check_told(&constant(7), std::slice::from_ref(&src), compiler)
            .funcs
            .remove(0)
            .status
    };
    let gcc = Some(Compiler::Gcc(10, 2, 1));
    let add = "__has_builtin(__builtin_add_overflow)";
    for (compiler, pre, query) in [
        (None, "", add),
        (Some(Compiler::Gcc(9, 5, 0)), "", add),
        (gcc, "", "__has_builtin(__builtin_add_overflow_p)"),
        (gcc, "", "__has_builtin(__builtin_uadd_overflow)"),
        (gcc, "#define __builtin_add_overflow unrelated", add),
        (
            gcc,
            "#if __has_attribute(x)\n#define __builtin_add_overflow unrelated\n#endif",
            add,
        ),
        (
            Some(Compiler::Clang(18, 1, 8)),
            "#define OTHER __builtin_add_overflow\n#define TEST __has_builtin(OTHER)",
            "TEST",
        ),
    ] {
        let status = run(compiler, pre, query);
        assert!(
            matches!(status, Status::Inconclusive(_)),
            "{compiler:?} {pre} {query} {status:?}"
        );
    }
    let fallback = "#undef __has_builtin\n#ifndef __has_builtin\n#define __has_builtin(x) 0\n#endif";
    assert!(matches!(run(gcc, fallback, add), Status::Mismatch(_)));
    let _ = std::fs::remove_file(src);
}

/// Issue #106: `__has_builtin(__builtin_add_overflow)` asks of a built-in that cverif models
/// with a macro of its own.  The built-in and the hand-written fallback mean
/// the same, so either reading proves the binary and rejects the mutant.
#[test]
fn a_built_in_cverif_models_with_a_macro_is_answered() {
    let src = corpus("overflow.c");
    let wrong = unique("c");
    std::fs::write(&wrong, "int f(unsigned a, unsigned b) { return a + b <= a; }\n").unwrap();
    let builds: [(&str, &[&str]); 2] = [
        ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m4"]),
        ("clang", &["--target=armv7em-none-eabi", "-mthumb", "-mcpu=cortex-m4"]),
    ];
    for (cc, flags) in builds {
        if Command::new(cc).arg("--version").output().is_err() {
            eprintln!("skipping {cc}: not available");
            continue;
        }
        let image = build(cc, flags, &src);
        let bad = build(cc, flags, &wrong);
        let mut as_recorded = vec![None];
        if cc.contains("gcc") {
            // KeepKey's GCC 10.2.1 and the GCC 16 of the issue, named with --compiler.
            as_recorded.extend([Some(Compiler::Gcc(10, 2, 1)), Some(Compiler::Gcc(16, 2, 1))]);
        }
        for compiler in as_recorded {
            let (good, mutant) = match compiler {
                None => (check(&image, &src), check(&bad, &src)),
                Some(c) => (check_as(&image, &src, c), check_as(&bad, &src, c)),
            };
            assert_eq!(good.funcs.len(), 1, "{cc} {compiler:?}\n{}", describe(&good));
            assert_eq!(
                good.funcs[0].status,
                Status::Proved,
                "{cc} {compiler:?}\n{}",
                describe(&good)
            );
            assert!(
                matches!(mutant.funcs[0].status, Status::Mismatch(_)),
                "{cc} {compiler:?} wrong binary\n{}",
                describe(&mutant)
            );
        }
    }
    let _ = std::fs::remove_file(&wrong);
}

/// Issue #107: CMSIS 5's `cmsis_gcc.h` asks `__has_builtin(__builtin_arm_get_fpscr)` in
/// every STM32 unit.  The unit is read under both answers, whatever the compiler and float
/// ABI.  `__builtin_arm_get_fpscr` itself is not modelled (nor is the `vmrs` of the other
/// branch): a function that uses it is UNSUPPORTED; the rest of the unit is proved.
#[test]
fn cmsis_fpscr() {
    let src = corpus("cmsis.c");
    let read = |compiler: Compiler, hard: bool, opts: Option<&str>| {
        let mut o = cverif::c::Options::default();
        o.target.compiler = compiler;
        o.target.hard_float = hard;
        o.command_line = opts.map(|s| s.split_whitespace().map(String::from).collect());
        cverif::c::parse_files(std::slice::from_ref(&src), &o).map(|_| ())
    };
    for c in [
        Compiler::Gcc(16, 2, 1),
        Compiler::Gcc(13, 3, 1),
        Compiler::Gcc(10, 3, 1),
        Compiler::Clang(22, 1, 0),
    ] {
        assert_eq!(read(c, true, None), Ok(()), "{c:?}");
        assert_eq!(read(c, false, None), Ok(()), "{c:?}");
    }
    assert_eq!(
        read(
            Compiler::Gcc(13, 3, 1),
            false,
            Some("-Os -std=gnu11 -mfloat-abi=softfp")
        ),
        Ok(())
    );
    if Command::new("arm-none-eabi-gcc").arg("--version").output().is_err() {
        return;
    }
    let image = build(
        "arm-none-eabi-gcc",
        &["-mthumb", "-mcpu=cortex-m33", "-mfpu=fpv5-sp-d16", "-mfloat-abi=hard"],
        &src,
    );
    // As recorded (GCC 16, hard float), and as a GCC 13.
    for r in [check(&image, &src), check_as(&image, &src, Compiler::Gcc(13, 3, 1))] {
        let status = |n: &str| &r.funcs.iter().find(|f| f.name == n).expect("verified").status;
        assert_eq!(*status("add"), Status::Proved, "{}", describe(&r));
        assert!(
            matches!(status("read_fpscr"), Status::Unsupported(_)),
            "{}",
            describe(&r)
        );
    }
}

/// A query: the unit is read under both answers, and a function whose source differs
/// between them is proved only if it is proved under both.  Where the branches mean the
/// same, it is (and so is its caller); where they do not, the binary of either branch is
/// INCONCLUSIVE (it is the source's under one reading only), and a binary of neither is a
/// difference.
#[test]
fn a_query_is_read_both_ways() {
    if Command::new("arm-none-eabi-gcc").arg("--version").output().is_err() {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    }
    let flags = ["-mthumb", "-mcpu=cortex-m4"];
    let compiled = |text: &str| {
        let f = unique("c");
        std::fs::write(&f, text).unwrap();
        let image = build("arm-none-eabi-gcc", &flags, &f);
        let _ = std::fs::remove_file(&f);
        image
    };
    let src = corpus("unguarded.c");
    for (binary, what) in [("return -x;", "absent"), ("return x;", "present")] {
        let r = check(&compiled(&format!("int f(int x) {{ {binary} }}\n")), &src);
        assert!(
            matches!(&r.funcs[0].status, Status::Inconclusive(why) if why.contains("is nonzero")),
            "{what}\n{}",
            describe(&r)
        );
        assert_eq!(r.bin.0, 0, "{what}: nothing proved\n{}", describe(&r));
    }
    let r = check(&compiled("int f(int x) { return x + 1; }\n"), &src);
    assert!(matches!(r.funcs[0].status, Status::Mismatch(_)), "{}", describe(&r));
    // A difference under one reading where the other is not decided (here a built-in
    // cverif does not model: UNSUPPORTED) is no difference: it does not stand under every
    // reading.
    let half = unique("c");
    std::fs::write(
        &half,
        "int f(int x) {\n#if __has_builtin(__builtin_not_in_any_table)\n  return x + (int)__builtin_arm_get_fpscr();\n\
         #else\n  return x;\n#endif\n}\n",
    )
    .unwrap();
    let r = check(&compiled("int f(int x) { return -x; }\n"), &half);
    let _ = std::fs::remove_file(&half);
    assert!(
        matches!(&r.funcs[0].status, Status::Inconclusive(why) if why.contains("MISMATCH")),
        "{}",
        describe(&r)
    );
    let same = corpus("same.c");
    let r = check(&build("arm-none-eabi-gcc", &flags, &same), &same);
    assert_eq!(r.funcs.len(), 3, "{}", describe(&r));
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}", describe(&r));
    }
    // A caller of a function whose source differs (here inlined into it) is verified under
    // both readings too, though its own definition is outside the `#if`.
    let callee = unique("c");
    std::fs::write(
        &callee,
        "static inline int k(int x) {\n#if __has_builtin(__builtin_not_in_any_table)\n  return x;\n\
         #else\n  return -x;\n#endif\n}\nint caller(int x) { return k(x) + 1; }\n",
    )
    .unwrap();
    let r = check(&build("arm-none-eabi-gcc", &flags, &callee), &callee);
    let _ = std::fs::remove_file(&callee);
    let c = r.funcs.iter().find(|f| f.name == "caller").expect("caller");
    assert!(matches!(c.status, Status::Inconclusive(_)), "{}", describe(&r));
}

/// Which branch of the source is read gives no built-in a meaning.  A function that uses
/// one cverif does not model (GCC's ARM built-ins among them) is UNSUPPORTED, never proved
/// by its name.
#[test]
fn answered_built_ins_are_not_given_a_meaning() {
    if Command::new("arm-none-eabi-gcc").arg("--version").output().is_err() {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    }
    let src = corpus("uses.c");
    let flags = ["-mthumb", "-mcpu=cortex-m33", "-mcmse", "-mfloat-abi=hard"];
    let r = check(&build("arm-none-eabi-gcc", &flags, &src), &src);
    assert_eq!(r.funcs.len(), 14, "{}", describe(&r));
    for f in &r.funcs {
        assert!(matches!(f.status, Status::Unsupported(_)), "{}", describe(&r));
    }
}

/// A reading the image's bytes refute: where a newlib-style `_Static_assert` fallback makes a call
/// of `static_assert`, a function whose code the image has would call it first thing, and
/// the image neither defines nor refers to `static_assert`: no build of that reading was
/// linked.  The reading is not verified, and the function is proved under the others.
/// What refutes it in one unit refutes it in every unit the same compiler built with the
/// same recorded options (it answers the queries alike): a unit where only an inlined
/// function shows the reading is proved too, linked with the other, not alone.  Where the
/// call is not certain (not the first thing the function does), where the image does
/// define `static_assert` (the mutant), or where the unit's records do not say it was built
/// in a strict ISO mode (`-std=gnu99`: the compiler may know names the standard does not
/// reserve), nothing is refuted.
#[test]
fn readings_the_image_refutes() {
    if Command::new("arm-none-eabi-gcc").arg("--version").output().is_err() {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    }
    let flags = ["-mthumb", "-mcpu=cortex-m4", "-g"];
    let object_std = |src: &Path, std: &str| {
        let obj = unique("o");
        let out = cc_cache::output(
            Command::new("arm-none-eabi-gcc")
                .args(flags)
                .arg(std)
                .args(["-Os", "-c"])
                .arg(src)
                .arg("-o")
                .arg(&obj),
        )
        .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        obj
    };
    let object = |src: &Path| object_std(src, "-std=c99");
    let link = |objs: &[&PathBuf]| {
        let out = unique("o");
        let r = Command::new("arm-none-eabi-ld")
            .arg("-r")
            .arg("-o")
            .arg(&out)
            .args(objs)
            .output()
            .unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        out
    };
    let run = |obj: &Path, srcs: &[PathBuf]| {
        let image = Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF");
        let prog = cverif::c::parse_files(srcs, &cverif::c::Options::for_image(&image)).expect("parse C");
        let mut opts = Options::default();
        opts.work_limit = 30_000;
        opts.jobs = 2;
        verify(&prog, &image, &opts)
    };
    let status = |r: &Report, n: &str| r.funcs.iter().find(|f| f.name == n).map(|f| f.status.clone());
    let (a, b, c) = (corpus("refute_a.c"), corpus("refute_b.c"), corpus("refute_c.c"));
    let (oa, ob, oc) = (object(&a), object(&b), object(&c));
    let r = run(&oa, std::slice::from_ref(&a));
    assert_eq!(status(&r, "a"), Some(Status::Proved), "{}", describe(&r));
    let og = object_std(&a, "-std=gnu99");
    let r = run(&og, std::slice::from_ref(&a));
    assert!(
        matches!(status(&r, "a"), Some(Status::Inconclusive(w) | Status::Unsupported(w)) if w.contains("not_sure")),
        "gnu99: {}",
        describe(&r)
    );
    let _ = std::fs::remove_file(og);
    let r = run(&oc, std::slice::from_ref(&c));
    assert!(
        matches!(status(&r, "maybe"), Some(Status::Inconclusive(w)) if w.contains("cxx_static_assert")),
        "{}",
        describe(&r)
    );
    let r = run(&ob, std::slice::from_ref(&b));
    assert!(
        matches!(status(&r, "b"), Some(Status::Inconclusive(_))),
        "{}",
        describe(&r)
    );
    let both = link(&[&oa, &ob]);
    let r = run(&both, &[a.clone(), b.clone()]);
    assert_eq!(status(&r, "b"), Some(Status::Proved), "{}", describe(&r));
    assert_eq!(status(&r, "a"), Some(Status::Proved), "{}", describe(&r));
    // Mutant: an image that defines static_assert (with an effect).  The reading is not
    // refuted, and the binary, which does not call it, is not proved.
    let def = unique("c");
    std::fs::write(
        &def,
        "int hits;\nint static_assert(int c, const char *m) { hits += c + (m != 0); return c; }\n",
    )
    .unwrap();
    let od = object(&def);
    let with = link(&[&oa, &od]);
    let r = run(&with, &[a.clone(), def.clone()]);
    assert!(
        matches!(status(&r, "a"), Some(Status::Inconclusive(w) | Status::Unsupported(w)) if w.contains("not_sure")),
        "{}",
        describe(&r)
    );
    for f in [oa, ob, oc, od, both, with, def] {
        let _ = std::fs::remove_file(f);
    }
}

/// The same refutation where the image does not record the units' options (clang records
/// its version only) and cverif's command line says how they were built (`--options
/// -std=c99`: a fact about the build, as the records are): a strict ISO mode, so the
/// reading where `_Static_assert` is a call of `static_assert` is refuted by `a`, whose code
/// would make that call first thing, and, the same compiler with the same options
/// answering alike, in `refute_b.c`'s unit too, where only an inlined function shows it.
/// Where nothing says the mode (no `--options`), or where it is a GNU one (`-std=gnu99`:
/// the compiler may know names the standard does not reserve), nothing is refuted.  Mutants:
/// an image that defines `static_assert` (the reading is not refuted, and the binary, which
/// does not call it, is not proved), and a binary that adds 2 where the source adds 1.
#[test]
fn readings_the_command_line_refutes() {
    if Command::new("clang").arg("--version").output().is_err()
        || Command::new("arm-none-eabi-ld").arg("--version").output().is_err()
    {
        eprintln!("skipping: no clang or arm-none-eabi-ld");
        return;
    }
    let object = |src: &Path| {
        let obj = unique("o");
        let out = cc_cache::output(
            Command::new("clang")
                .args([
                    "--target=armv6m-none-eabi",
                    "-mthumb",
                    "-mcpu=cortex-m0plus",
                    "-g",
                    "-std=c99",
                ])
                .args(["-Os", "-c"])
                .arg(src)
                .arg("-o")
                .arg(&obj),
        )
        .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        obj
    };
    let link = |objs: &[&PathBuf]| {
        let out = unique("o");
        let r = Command::new("arm-none-eabi-ld")
            .arg("-r")
            .arg("-o")
            .arg(&out)
            .args(objs)
            .output()
            .unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        out
    };
    let run = |obj: &Path, srcs: &[PathBuf], options: Option<&[&str]>| {
        let image = Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF");
        let mut copts = cverif::c::Options::for_image(&image);
        copts.command_line = options.map(|o| o.iter().map(|o| o.to_string()).collect());
        let prog = cverif::c::parse_files(srcs, &copts).expect("parse C");
        let mut opts = Options::default();
        opts.work_limit = 30_000;
        opts.jobs = 2;
        verify(&prog, &image, &opts)
    };
    let status = |r: &Report, n: &str| r.funcs.iter().find(|f| f.name == n).map(|f| f.status.clone());
    let not_sure = |s: Option<Status>| matches!(s, Some(Status::Inconclusive(w) | Status::Unsupported(w)) if w.contains("not_sure"));
    let c99: &[&str] = &["-Os", "-std=c99"];
    let (a, b) = (corpus("refute_a.c"), corpus("refute_b.c"));
    let (oa, ob) = (object(&a), object(&b));
    let both = link(&[&oa, &ob]);
    let srcs = [a.clone(), b.clone()];
    // Nothing says how the units were built: not refuted.
    let r = run(&both, &srcs, None);
    assert!(not_sure(status(&r, "a")), "no options: {}", describe(&r));
    // A GNU mode: not refuted.
    let r = run(&both, &srcs, Some(&["-Os", "-std=gnu99"]));
    assert!(not_sure(status(&r, "a")), "gnu99: {}", describe(&r));
    // Strict C99, as cverif is told: refuted in both units.
    let r = run(&both, &srcs, Some(c99));
    assert_eq!(status(&r, "a"), Some(Status::Proved), "c99: {}", describe(&r));
    assert_eq!(status(&r, "b"), Some(Status::Proved), "c99: {}", describe(&r));
    // (Alone, b's unit shows no call: nothing refutes the reading there.)
    let r = run(&ob, std::slice::from_ref(&b), Some(c99));
    assert!(not_sure(status(&r, "b")), "b alone: {}", describe(&r));
    // Mutant: an image that defines static_assert.
    let def = unique("c");
    std::fs::write(
        &def,
        "int hits;\nint static_assert(int c, const char *m) { hits += c + (m != 0); return c; }\n",
    )
    .unwrap();
    let od = object(&def);
    let with = link(&[&oa, &od]);
    let r = run(&with, &[a.clone(), def.clone()], Some(c99));
    assert!(not_sure(status(&r, "a")), "static_assert defined: {}", describe(&r));
    // Mutant: a binary that computes something else.
    let wrong = unique("c");
    std::fs::write(&wrong, "int a(int x) { return x + 2; }\n").unwrap();
    let ow = object(&wrong);
    let r = run(&ow, std::slice::from_ref(&a), Some(c99));
    assert!(
        matches!(status(&r, "a"), Some(Status::Mismatch(_))),
        "x + 2: {}",
        describe(&r)
    );
    for f in [oa, ob, od, ow, both, with, def, wrong] {
        let _ = std::fs::remove_file(f);
    }
}

/// Issue #119: a sanitizer is on only where the unit was built with `-fsanitize=`, which a
/// unit's recorded options show.  Where they are recorded and name none,
/// `__has_feature(memory_sanitizer)` is 0 (trezor-crypto's memzero is PROVED, and the
/// results name what was answered so); where they are not recorded, it is not_sure as any
/// query (INCONCLUSIVE; of a sanitizer GCC has, see `sanitizers_gcc_lacks_are_off` for the
/// others); where they name one (`-fsanitize=address`), it is not answered.
#[test]
fn sanitizer_queries_follow_the_recorded_options() {
    if Command::new("arm-none-eabi-gcc").arg("--version").output().is_err() {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    }
    let src = corpus("sanitizer.c");
    let status = |flags: &[&str]| {
        let image = build("arm-none-eabi-gcc", flags, &src);
        let r = check(&image, &src);
        let f = r.funcs.iter().find(|f| f.name == "memzero").expect("memzero");
        (
            f.status.clone(),
            describe(&r),
            cverif::c::Options::for_image(&image).assumptions(&image),
        )
    };
    let (s, d, named) = status(&["-mthumb", "-mcpu=cortex-m3", "-Os", "-g"]);
    assert_eq!(s, Status::Proved, "{d}");
    assert!(named.iter().any(|(n, _)| n == "sanitizers"), "{named:?}");
    // (A sanitizer GCC has: only the options say whether it is on.)
    let address = unique("c");
    let text = std::fs::read_to_string(&src).unwrap();
    std::fs::write(&address, text.replace("memory_sanitizer", "address_sanitizer")).unwrap();
    let image = build(
        "arm-none-eabi-gcc",
        &["-mthumb", "-mcpu=cortex-m3", "-Os", "-g0"],
        &address,
    );
    let r = check(&image, &address);
    let f = r.funcs.iter().find(|f| f.name == "memzero").expect("memzero");
    if matches!(
        cverif::c::Options::for_image(&image).target.compiler,
        Compiler::Gcc(..=13, ..)
    ) {
        assert_eq!(f.status, Status::Proved, "{}", describe(&r));
    } else {
        assert!(
            matches!(&f.status, Status::Inconclusive(w) if w.contains("address_sanitizer")),
            "{}",
            describe(&r)
        );
    }
    let _ = std::fs::remove_file(&address);
    let (s, d, named) = status(&["-mthumb", "-mcpu=cortex-m3", "-Os", "-g", "-fsanitize=address"]);
    assert!(
        s != Status::Proved || !named.iter().any(|(n, _)| n == "sanitizers"),
        "{d}"
    );
    assert!(!named.iter().any(|(n, _)| n == "sanitizers"), "{named:?}");
}

/// Like `check`, with `--compiler`: what cverif is told built the units that record no
/// compiler of their own.
fn check_told(image: &Image, srcs: &[PathBuf], compiler: Option<Compiler>) -> Report {
    let mut copts = cverif::c::Options::for_image(image);
    copts.compiler = compiler;
    let copts = copts.with_target(image);
    let prog = cverif::c::parse_files(srcs, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    let mut r = verify(&prog, image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

/// Issue #188: GCC has no MemorySanitizer (nor clang's other sanitizers it lacks): no option
/// of GCC turns one on, and GCC 14 to 16 answer 0 to `__has_feature(memory_sanitizer)`
/// whatever their options (GCC 13 and earlier have no `__has_feature`).  So in a unit GCC
/// is known to have built (its own debug records name it, or `--compiler` does where the
/// unit has none) the query is 0 without the unit's options, and trezor-crypto's memzero is
/// PROVED.  Not by what the image names as a whole (`.comment`, another unit's records): an
/// object clang built without `-g` among GCC's is read as the image says, and clang has the
/// sanitizer.  Nor of a later GCC, or clang: not_sure as before.  And a binary that does
/// what the source does only with the sanitizer on is a difference.
#[test]
fn sanitizers_gcc_lacks_are_off() {
    if Command::new("arm-none-eabi-gcc").arg("--version").output().is_err() {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    }
    let src = corpus("sanitizer.c");
    let srcs = [src.clone()];
    let flags = ["-mthumb", "-mcpu=cortex-m3", "-g0"];
    let memzero = |r: &Report| {
        let f = r.funcs.iter().find(|f| f.name == "memzero").expect("memzero");
        f.status.clone()
    };
    let not_sure = |s: &Status| matches!(s, Status::Inconclusive(w) if w.contains("memory_sanitizer"));
    let lacks = |named: &[(String, String)]| named.iter().any(|(n, _)| n == "sanitizers GCC lacks");
    let image = build("arm-none-eabi-gcc", &flags, &src);
    let recorded = cverif::c::Options::for_image(&image).target.compiler;
    assert!(matches!(recorded, Compiler::Gcc(..)), "{recorded:?}");
    let known = matches!(recorded, Compiler::Gcc(major, ..) if major <= 16);
    // Whether the result of `memzero` says it rests on the compiler the image names.
    let assumed = |r: &Report| {
        let f = r.funcs.iter().find(|f| f.name == "memzero").expect("memzero");
        f.assumes.iter().any(|a| a.ends_with(cverif::verify::ASSUMED_COMPILER))
    };
    // `.comment` names GCC and nothing else, and the unit has no record of its own: that
    // does not say GCC built it (an object built with `-fno-ident` or clang's `-Qn` leaves
    // no `.comment`).  Answered as the one compiler the image names would, which the result
    // says it assumes, as every reading of such a unit that rests on its compiler does.
    let r = check(&image, &src);
    if known {
        assert_eq!(memzero(&r), Status::Proved, "{}", describe(&r));
        assert!(assumed(&r), "{}", describe(&r));
    } else {
        assert!(not_sure(&memzero(&r)), "{}", describe(&r));
    }
    let named = cverif::c::Options::for_image(&image).assumptions(&image);
    assert!(!lacks(&named), "{named:?}");
    // The unit's own record of its compiler, without its options: answered.
    let own = build(
        "arm-none-eabi-gcc",
        &["-mthumb", "-mcpu=cortex-m3", "-g", "-gno-record-gcc-switches"],
        &src,
    );
    let r = check(&own, &src);
    let named = cverif::c::Options::for_image(&own).assumptions(&own);
    if known {
        assert_eq!(memzero(&r), Status::Proved, "{}", describe(&r));
        assert!(lacks(&named), "{named:?}");
        assert!(!named.iter().any(|(n, _)| n == "sanitizers"), "{named:?}");
    } else {
        assert!(not_sure(&memzero(&r)), "{}", describe(&r));
    }
    // The binary without records, with `--compiler`: the releases measured, and GCC 13.
    for c in [
        Compiler::Gcc(13, 2, 1),
        Compiler::Gcc(14, 3, 0),
        Compiler::Gcc(15, 2, 1),
        Compiler::Gcc(16, 2, 1),
    ] {
        let r = check_told(&image, &srcs, Some(c));
        assert_eq!(memzero(&r), Status::Proved, "{c:?}: {}", describe(&r));
        let mut copts = cverif::c::Options::for_image(&image);
        copts.compiler = Some(c);
        assert!(lacks(&copts.assumptions(&image)), "{c:?}");
    }
    // Not as built by a GCC not measured, or clang.
    for c in [Compiler::Gcc(17, 0, 0), Compiler::Clang(22, 1, 8)] {
        let r = check_told(&image, &srcs, Some(c));
        assert!(not_sure(&memzero(&r)), "{c:?}: {}", describe(&r));
    }
    let gcc = Some(Compiler::Gcc(16, 2, 1));
    // A sanitizer GCC has is not answered from the compiler's name.
    let address = unique("c");
    let text = std::fs::read_to_string(&src).unwrap();
    std::fs::write(&address, text.replace("memory_sanitizer", "address_sanitizer")).unwrap();
    let r = check_told(&image, std::slice::from_ref(&address), gcc);
    assert!(
        matches!(memzero(&r), Status::Inconclusive(w) if w.contains("address_sanitizer")),
        "{}",
        describe(&r)
    );
    // Nor a query whose operand is a macro (GCC asks of what it expands to).
    let renamed = unique("c");
    std::fs::write(
        &renamed,
        text.replace(
            "#if defined(__has_feature)",
            "#define memory_sanitizer address_sanitizer\n#if defined(__has_feature)",
        ),
    )
    .unwrap();
    let r = check_told(&image, std::slice::from_ref(&renamed), gcc);
    assert!(matches!(memzero(&r), Status::Inconclusive(_)), "{}", describe(&r));
    // Mutant: a binary that also clears the memory with memset, as the source says only
    // where the sanitizer is on.
    let on = unique("c");
    std::fs::write(
        &on,
        text.replace("defined(__has_feature)", "1")
            .replace("__has_feature(memory_sanitizer)", "1"),
    )
    .unwrap();
    let wrong = build("arm-none-eabi-gcc", &flags, &on);
    let r = check_told(&wrong, &srcs, gcc);
    assert!(matches!(memzero(&r), Status::Mismatch(_)), "{}", describe(&r));
    let wrong = build(
        "arm-none-eabi-gcc",
        &["-mthumb", "-mcpu=cortex-m3", "-g", "-gno-record-gcc-switches"],
        &on,
    );
    // (Its records name `on`'s file: read as the unit of `src`, it has none.)
    let r = check_told(&wrong, &srcs, gcc);
    assert!(matches!(memzero(&r), Status::Mismatch(_)), "{}", describe(&r));
    // clang has the sanitizer: its build is not_sure, as the image records it.
    let clang = ["--target=armv7m-none-eabi", "-mthumb", "-mcpu=cortex-m3"];
    if Command::new("clang").arg("--version").output().is_ok() {
        let image = build("clang", &[&clang[..], &["-g0"]].concat(), &src);
        let r = check(&image, &src);
        assert!(not_sure(&memzero(&r)), "{}", describe(&r));
        // A mixed image: this unit built by clang without `-g`, among units GCC built.
        // With `-Qn` the clang object leaves no trace of clang at all, and all the image
        // names is GCC (`.comment`); without it the image names both, so no one compiler.
        // Either way nothing says GCC built this unit: where the image names both, its
        // query is not answered; where it names GCC alone, it is answered as GCC would only
        // under the assumption its result names.
        let other = unique("c");
        std::fs::write(&other, "int other(int x) { return x + 1; }\n").unwrap();
        let compile = |cc: &str, flags: &[&str], src: &Path| {
            let obj = unique("o");
            let out = cc_cache::output(
                Command::new(cc)
                    .args(flags)
                    .args(["-Os", "-c"])
                    .arg(src)
                    .arg("-o")
                    .arg(&obj),
            )
            .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            obj
        };
        for (gcc_flags, clang_flags) in [(&["-g"][..], &["-g0"][..]), (&["-g0"][..], &["-g0", "-Qn"][..])] {
            let a = compile(
                "arm-none-eabi-gcc",
                &[&["-mthumb", "-mcpu=cortex-m3"], gcc_flags].concat(),
                &other,
            );
            let b = compile("clang", &[&clang[..], clang_flags].concat(), &src);
            let both = unique("o");
            let out = Command::new("arm-none-eabi-ld")
                .args(["--no-warn-mismatch", "-r", "-o"])
                .arg(&both)
                .arg(&a)
                .arg(&b)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let mixed = Image::from_elf(&minilib::read(&both)).expect("load ELF");
            let named = cverif::c::Options::for_image(&mixed).target.compiler;
            if clang_flags.contains(&"-Qn") {
                assert!(matches!(named, Compiler::Gcc(..)), "{clang_flags:?}: {named:?}");
            } else {
                assert_eq!(named, Compiler::Unknown, "{clang_flags:?}");
            }
            let r = check_told(&mixed, &[other.clone(), src.clone()], None);
            if clang_flags.contains(&"-Qn") && known {
                assert!(assumed(&r), "{clang_flags:?}: {}", describe(&r));
            } else {
                assert!(not_sure(&memzero(&r)), "{clang_flags:?}: {}", describe(&r));
            }
            let f = r.funcs.iter().find(|f| f.name == "other").expect("other");
            assert_eq!(f.status, Status::Proved, "{}", describe(&r));
            for f in [a, b, both] {
                let _ = std::fs::remove_file(f);
            }
        }
        let _ = std::fs::remove_file(other);
    }
    for f in [address, renamed, on] {
        let _ = std::fs::remove_file(f);
    }
}

/// Issue #126: with GCC's `-fsingle-precision-constant` an unsuffixed floating constant is a
/// `float`, and `1024.0 / adc - 1` is computed in single precision.  Where the image records
/// the option the source is read so (PROVED); where it records the options without it, as
/// C says (`double`: PROVED against the build without it, and a binary computing in single
/// precision is a MISMATCH); where it records none, whether the build had it is not_sure
/// (INCONCLUSIVE, naming it).  An `L`-suffixed constant stays `long double` under it.
#[test]
fn single_precision_constants_follow_the_recorded_options() {
    if Command::new("arm-none-eabi-gcc").arg("--version").output().is_err() {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    }
    let base = ["-mthumb", "-mcpu=cortex-m33", "-mfloat-abi=hard", "-mfpu=fpv5-d16"];
    // (The source read is put where the one built was: a unit's records are found by the
    // name it was built under.)
    let status = |built: &str, flags: &[&str], read: &str| {
        let flags: Vec<&str> = base.iter().chain(flags).copied().collect();
        let p = unique("c");
        std::fs::copy(corpus(built), &p).unwrap();
        let image = build("arm-none-eabi-gcc", &flags, &p);
        std::fs::copy(corpus(read), &p).unwrap();
        let r = check(&image, &p);
        let _ = std::fs::remove_file(&p);
        let f = r.funcs.iter().find(|f| f.name == "ntc").expect("ntc");
        (f.status.clone(), describe(&r))
    };
    let src = "single_constant.c";
    let (s, d) = status(src, &["-g", "-fsingle-precision-constant"], src);
    assert_eq!(s, Status::Proved, "{d}");
    let (s, d) = status(src, &["-g"], src);
    assert_eq!(s, Status::Proved, "{d}");
    // (The last of the option and its negation: GCC records only that one.)
    let (s, d) = status(
        src,
        &["-g", "-fsingle-precision-constant", "-fno-single-precision-constant"],
        src,
    );
    assert_eq!(s, Status::Proved, "{d}");
    for flags in [&["-g0", "-fsingle-precision-constant"][..], &["-g0"]] {
        let (s, d) = status(src, flags, src);
        assert!(
            matches!(&s, Status::Inconclusive(w) if w.contains("-fsingle-precision-constant")),
            "{flags:?}: {d}"
        );
    }
    // Where the image records nothing, the command line given to cverif (`--options`) is
    // what the build was (issue #132): with the option, or without it, each proved, and a
    // binary built with the option where the command line given does not name it differs.
    // What the option means is GCC's: taken where GCC is known to have built the unit
    // (`--compiler`, the unit having no record), not where GCC is only what the image names
    // (an object another compiler built may have left no trace): not_sure there.  Without
    // the option the constant is a `double` whichever compiler it was.
    let given = |built: &str, flags: &[&str], options: &[&str], told: bool| {
        let flags: Vec<&str> = base.iter().chain(flags).copied().collect();
        let p = unique("c");
        std::fs::copy(corpus(built), &p).unwrap();
        let image = build("arm-none-eabi-gcc", &flags, &p);
        let r = check_given(&image, &p, options, told);
        let _ = std::fs::remove_file(&p);
        let f = r.funcs.iter().find(|f| f.name == "ntc").expect("ntc");
        (f.status.clone(), describe(&r))
    };
    let single = ["-Os", "-fsingle-precision-constant"];
    let (s, d) = given(src, &["-g0", "-Os", "-fsingle-precision-constant"], &single, true);
    assert_eq!(s, Status::Proved, "{d}");
    let (s, d) = given(src, &["-g0", "-Os", "-fsingle-precision-constant"], &single, false);
    assert!(
        matches!(&s, Status::Inconclusive(w) if w.contains("-fsingle-precision-constant")),
        "{d}"
    );
    for told in [false, true] {
        let (s, d) = given(src, &["-g0", "-Os"], &["-Os"], told);
        assert_eq!(s, Status::Proved, "{told}: {d}");
        let (s, d) = given(src, &["-g0", "-Os", "-fsingle-precision-constant"], &["-Os"], told);
        assert!(matches!(s, Status::Mismatch(_)), "{told}: {d}");
    }
    // Mutants: a binary computing in single precision where the records say the constant
    // is a double, and one where the source's constant is `long double`.
    let (s, d) = status("single_constant_f.c", &["-g"], src);
    assert!(matches!(s, Status::Mismatch(_)), "{d}");
    let (s, d) = status(src, &["-g", "-fsingle-precision-constant"], "single_constant_l.c");
    assert!(matches!(s, Status::Mismatch(_)), "{d}");
}
