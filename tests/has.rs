//! The preprocessor's feature queries (`__has_builtin(x)`, `__has_attribute(x)`,
//! `__has_feature(x)`, `defined(__has_builtin)`...) are answered as the compiler named in
//! the image answers them, so code that chooses between a built-in and a fallback is read
//! as the compiler read it; a query cverif cannot answer refuses the unit.
//!
//! Needs `arm-none-eabi-gcc` and uses every clang it finds; skipped without.

#[path = "support/cc_cache.rs"]
mod cc_cache;

use cverif::c::has::{Answer, table};
use cverif::c::target::{Compiler, Target};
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

/// The compilers to ask: (command, flags, family and version), those that run.
fn compilers() -> Vec<(String, Vec<&'static str>, Compiler)> {
    let mut v = Vec::new();
    let version = |out: &str, after: &str| -> Option<(u32, u32, u32)> {
        let rest = &out[out.find(after)? + after.len()..];
        let w = rest.split_whitespace().next()?;
        let mut it = w.split('.').map(|p| p.parse::<u32>().ok());
        Some((it.next()??, it.next()??, it.next().flatten().unwrap_or(0)))
    };
    if let Ok(o) = Command::new("arm-none-eabi-gcc").arg("-dumpfullversion").output()
        && o.status.success()
        && let Some((a, b, c)) = version(&format!(" {}", String::from_utf8_lossy(&o.stdout)), " ")
    {
        v.push((
            "arm-none-eabi-gcc".to_string(),
            vec!["-mthumb", "-mcpu=cortex-m4"],
            Compiler::Gcc(a, b, c),
        ));
    }
    let mut clangs = vec!["clang".to_string()];
    if let Ok(dirs) = std::fs::read_dir("/usr/lib/llvm") {
        let mut found: Vec<String> = (dirs.flatten())
            .map(|d| d.path().join("bin/clang").display().to_string())
            .collect();
        found.sort();
        clangs.extend(found);
    }
    for c in clangs {
        if let Ok(o) = Command::new(&c).arg("--version").output()
            && o.status.success()
            && let Some((a, b, d)) = version(&String::from_utf8_lossy(&o.stdout), "clang version ")
            && !v
                .iter()
                .any(|x: &(String, Vec<&str>, Compiler)| x.2 == Compiler::Clang(a, b, d))
        {
            v.push((
                c,
                vec!["--target=armv7m-none-eabi", "-mthumb"],
                Compiler::Clang(a, b, d),
            ));
        }
    }
    v
}

/// Every answer in cverif's tables that it gives for an installed compiler is the one the
/// compiler gives (in C99 and C11 mode, where `__has_feature(c_atomic)` differs), and so is
/// whether it defines each query operator.
#[test]
fn tables_agree_with_the_compilers() {
    let ops = [
        "__has_builtin",
        "__has_attribute",
        "__has_c_attribute",
        "__has_cpp_attribute",
        "__has_feature",
        "__has_extension",
        "__has_include",
        "__has_embed",
    ];
    let mut queries = table();
    let attrs: Vec<String> = (queries.iter())
        .filter(|q| q.0 == "__has_attribute")
        .map(|q| format!("__{}__", q.1))
        .collect();
    queries.extend(attrs.iter().map(|a| ("__has_attribute", a.as_str())));
    let found = compilers();
    if found.is_empty() {
        eprintln!("skipping: no compiler");
        return;
    }
    for (cc, flags, compiler) in found {
        for (std, value) in [("c99", 199901), ("c11", 201112)] {
            let mut t = Target::default();
            t.compiler = compiler;
            t.stdc_version = Some(value);
            t.sanitize = Some(false);
            let mut text = String::new();
            let mut checked = 0;
            for (i, op) in ops.iter().enumerate() {
                if let Some(d) = t.has_defined(op) {
                    let not = if d { "" } else { "!" };
                    text.push_str(&format!("#if {not}defined({op})\nOK d{i}\n#else\nBAD d{i}\n#endif\n"));
                    checked += 1;
                }
            }
            for (i, (op, name)) in queries.iter().enumerate() {
                let test = match t.has_query(op, Some(name)) {
                    Answer::Value(v) => format!("{op}({name}) == {v}"),
                    Answer::NonZero => format!("{op}({name})"),
                    Answer::Unknown(_) => continue,
                };
                text.push_str(&format!("#if {test}\nOK q{i}\n#else\nBAD q{i}\n#endif\n"));
                checked += 1;
            }
            let src = unique("c");
            std::fs::write(&src, &text).unwrap();
            let out = Command::new(&cc)
                .args(&flags)
                .arg(format!("-std={std}"))
                .args(["-E", "-P"])
                .arg(&src)
                .output()
                .unwrap();
            let _ = std::fs::remove_file(&src);
            let out = String::from_utf8_lossy(&out.stdout);
            let lines: Vec<&str> = out
                .lines()
                .filter(|l| l.starts_with("OK") || l.starts_with("BAD"))
                .collect();
            assert_eq!(lines.len(), checked, "{cc} -std={std}: {out}");
            let bad: Vec<String> = (lines.iter())
                .filter_map(|l| l.strip_prefix("BAD "))
                .map(|w| match w.split_at(1) {
                    ("d", i) => format!("defined({})", ops[i.parse::<usize>().unwrap()]),
                    (_, i) => {
                        let (op, name) = queries[i.parse::<usize>().unwrap()];
                        format!("{op}({name}): cverif says {:?}", t.has_query(op, Some(name)))
                    }
                })
                .collect();
            assert!(bad.is_empty(), "{cc} ({compiler:?}) -std={std}:\n{}", bad.join("\n"));
            eprintln!("{cc} ({compiler:?}) -std={std}: {checked} answers agree");
        }
    }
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
    let image = Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    image
}

fn check(image: &Image, src: &Path) -> Report {
    let srcs = [src.to_path_buf()];
    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    verify(&prog, image, &opts)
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
    verify(&prog, image, &opts)
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {:?} {}: {}\n", f.status, f.name, f.status.detail()))
        .collect()
}

/// A function that uses a built-in where the compiler has it and a fallback that means
/// something else where it does not (`#if __has_builtin(__builtin_popcount)`, a query from
/// a macro, `__has_attribute`, `__has_extension`, a query whose value does not matter):
/// the binary of the built-in path is proved, and the binary of the fallback is a
/// difference.  (cverif used to read every query as 0: the fallback binary was proved and
/// the compiler's own a difference.)
#[test]
fn built_in_or_fallback() {
    let src = corpus("builtin.c");
    let fallback = corpus("fallback.c");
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
        let r = check(&build(cc, flags, &src), &src);
        assert_eq!(r.funcs.len(), 4, "{cc} {flags:?}\n{}", describe(&r));
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{cc} {flags:?}\n{}", describe(&r));
        }
        let r = check(&build(cc, flags, &fallback), &src);
        assert_eq!(r.funcs.len(), 4, "{cc} {flags:?}\n{}", describe(&r));
        for f in &r.funcs {
            assert!(
                matches!(f.status, Status::Mismatch(_)),
                "{cc} {flags:?} fallback\n{}",
                describe(&r)
            );
        }
    }
}

/// A query cverif cannot answer (a name its tables do not have; any query of a compiler not
/// identified) refuses the unit rather than read as 0; so does a guarded one (`#ifndef
/// __has_builtin`) of a compiler not identified, as `#ifdef __GNUC__` does: whether the
/// compiler has the operator is not known either.
#[test]
fn unknown_queries_refuse_the_unit() {
    let mut gcc = cverif::c::Options::default();
    gcc.target.compiler = Compiler::Gcc(16, 1, 0);
    let unguarded = corpus("unguarded.c");
    let Err(e) = cverif::c::parse_files(std::slice::from_ref(&unguarded), &gcc) else {
        panic!("read")
    };
    assert!(e.contains("not in cverif's tables"), "{e}");
    let unknown = cverif::c::Options::default();
    let Err(e) = cverif::c::parse_files(std::slice::from_ref(&unguarded), &unknown) else {
        panic!("read")
    };
    assert!(e.contains("__has_builtin"), "{e}");
    let Err(e) = cverif::c::parse_files(&[corpus("builtin.c")], &unknown) else {
        panic!("guarded queries of an unidentified compiler")
    };
    assert!(e.contains("--compiler"), "{e}");
    // `X || 1` does not depend on X; `X && 1` does; a nonzero value of a version whose
    // exact value is not known decides `#if X` but not `#if X == 1`.
    let text = |s: &str, o: &cverif::c::Options| cverif::c::parse_text("t.c", s, o);
    let ok = "#if __has_builtin(__builtin_nope) || 1\nint x;\n#else\n#error\n#endif\n";
    text(ok, &gcc).expect("short-circuited");
    let bad = "#if __has_builtin(__builtin_nope) && 1\nint x;\n#endif\n";
    assert!(text(bad, &gcc).is_err());
    let mut gcc13 = cverif::c::Options::default();
    gcc13.target.compiler = Compiler::Gcc(13, 2, 0);
    text(
        "#if __has_builtin(__builtin_popcount)\nint x;\n#else\n#error\n#endif\n",
        &gcc13,
    )
    .expect("nonzero");
    assert!(text("#if __has_builtin(__builtin_popcount) == 1\nint x;\n#endif\n", &gcc13).is_err());
    // GCC 13 has no `__has_feature`: newlib's guard defines its own, which says 0.
    text(
        "#ifndef __has_feature\n#define __has_feature(x) 0\n#endif\n#if __has_feature(c_atomic)\n#error\n#endif\nint x;\n",
        &gcc13,
    )
    .expect("guarded");
    // An operand that is a macro: GCC expands it, clang does not.
    assert!(
        text(
            "#define P __builtin_popcount\n#if __has_builtin(P)\nint x;\n#endif\n",
            &gcc
        )
        .is_err()
    );
}

/// The C library's and the compiler's own headers (newlib's `<sys/cdefs.h>` asks
/// `__has_extension(c_atomic)`, `__has_attribute(__argument_with_type_tag__)`,
/// `__has_builtin(__builtin_is_aligned)`...) are read for every compiler cverif knows the
/// answers of; for one not identified they are refused (newlib tests `__GNUC__`).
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
            // Without the options of the build, newlib's headers are refused (they test
            // __STRICT_ANSI__ and __STDC_VERSION__).
            assert!(cverif::c::parse_files(std::slice::from_ref(&src), &o).is_err());
            o.command_line = Some(options.split_whitespace().map(String::from).collect());
            match cverif::c::parse_files(std::slice::from_ref(&src), &o) {
                Err(e) if compiler == Compiler::Unknown => assert!(e.contains("--compiler"), "{e}"),
                Err(e) => panic!("{compiler:?} {options} fortify {fortify:?}: {e}"),
                Ok(_) => assert_ne!(compiler, Compiler::Unknown, "read with an unidentified compiler"),
            }
        }
    }
    let _ = std::fs::remove_file(&src);
}

/// Issue #106: `__has_builtin(__builtin_add_overflow)` asks of a built-in that cverif models
/// with a macro of its own; the compiler has no such macro, and answers 1 (GCC from 10,
/// clang).  The unit is read with the built-in (it was refused, "the operand is a
/// macro"), its binary is proved, and a binary that computes something else is not.  So is
/// `__has_attribute(__const__)` (`__const__` is a macro of cverif's, a keyword of the
/// compilers').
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
    let mut gcc = cverif::c::Options::default();
    gcc.target.compiler = Compiler::Gcc(16, 1, 0);
    let text = |s: &str| cverif::c::parse_text("t.c", s, &gcc);
    text("#if __has_attribute(__const__) && __has_builtin(__builtin_mul_overflow)\nint x;\n#else\n#error\n#endif\n")
        .expect("cverif's own macros are no operands' macros");
    // A function-like macro of the source is not expanded where no `(` follows: the query
    // asks of the name (GCC and clang say 1 here).
    text("#define __builtin_popcount(x) 0\n#if __has_builtin(__builtin_popcount)\nint x;\n#else\n#error\n#endif\n")
        .expect("a function-like macro is not expanded");
}
