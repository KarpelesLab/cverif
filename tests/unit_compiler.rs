//! Which compiler built a unit is established unit by unit, from the unit's own evidence:
//! its debug record (`DW_AT_producer`), else `--compiler`, which names the compiler of the
//! units that have no record.  What the image names as a whole (`.comment`, the other
//! units' records) is another unit's: an object clang builds with `-Qn` and without `-g`
//! leaves no trace among GCC's.  A unit with neither is read as built by the one compiler
//! the image names, as an assumption its results name, and by none where the image names
//! none or several (`__GNUC__` and the like are then not_sure, read both ways).
//!
//! Needs `arm-none-eabi-gcc`, `arm-none-eabi-ld` and clang for the builds; skipped without.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

use cverif::c::target::Compiler;
use cverif::image::Image;
use cverif::verify::{ASSUMED_COMPILER, FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const GCC: &[&str] = &["-mthumb", "-mcpu=cortex-m3", "-Os"];
const CLANG: &[&str] = &["--target=armv7m-none-eabi", "-mthumb", "-mcpu=cortex-m3", "-Os"];

fn unique(ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("unit_compiler");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!(
        "{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

fn tools() -> bool {
    let has = |cc: &str| Command::new(cc).arg("--version").output().is_ok();
    let all = has("arm-none-eabi-gcc") && has("arm-none-eabi-ld") && has("clang");
    if !all {
        eprintln!("skipping: no arm-none-eabi-gcc, arm-none-eabi-ld or clang");
    }
    all
}

/// A function `name` whose body depends on which compiler reads it: `x + 1` for clang,
/// `x + 2` for GCC 5 and later, `x + 3` for anything else.
fn chosen(name: &str) -> String {
    format!(
        "int {name}(int x) {{\n#if defined(__clang__)\n    return x + 1;\n#elif __GNUC__ >= 5\n    return x + 2;\n\
         #else\n    return x + 3;\n#endif\n}}\n"
    )
}

/// The same function with one answer whoever compiles it: what a build of another branch is.
fn fixed(name: &str, add: u32) -> String {
    format!("int {name}(int x) {{\n    return x + {add};\n}}\n")
}

/// A source file holding `text`.
fn source(text: &str) -> PathBuf {
    let p = unique("c");
    std::fs::write(&p, text).unwrap();
    p
}

/// The object `cc` builds of the file `src` as it would of `text` (the unit keeps the
/// name `src`, under which its records are found), with `flags`.
fn object(cc: &str, flags: &[&str], src: &Path, text: &str) -> PathBuf {
    let kept = std::fs::read(src).unwrap();
    std::fs::write(src, text).unwrap();
    let obj = unique("o");
    let out = cc_cache::output(Command::new(cc).args(flags).arg("-c").arg(src).arg("-o").arg(&obj)).unwrap();
    std::fs::write(src, kept).unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    obj
}

/// The objects linked into one relocatable image, and the file it is in.
fn link(objects: &[PathBuf]) -> (Image, PathBuf) {
    let both = unique("o");
    let out = Command::new("arm-none-eabi-ld")
        .args(["--no-warn-mismatch", "-r", "-o"])
        .arg(&both)
        .args(objects)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    for o in objects {
        let _ = std::fs::remove_file(o);
    }
    (Image::from_elf(&minilib::read(&both)).expect("load ELF"), both)
}

/// What cverif says of the image against the sources, with `--compiler` where given.
fn check(image: &Image, srcs: &[PathBuf], compiler: Option<Compiler>) -> Report {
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

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {:?} {}: {} {:?}\n", f.status, f.name, f.status.detail(), f.assumes))
        .collect()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    r.funcs.iter().find(|f| f.name == name).expect(name)
}

fn assumed(f: &FuncReport) -> bool {
    f.assumes.iter().any(|a| a.ends_with(ASSUMED_COMPILER))
}

/// The compiler an object built by `cc` alone names.
fn version(cc: &str, flags: &[&str]) -> Compiler {
    let src = source("int v(void) { return 0; }\n");
    let obj = object(cc, flags, &src, "int v(void) { return 0; }\n");
    let (image, file) = link(&[obj]);
    for f in [src, file] {
        let _ = std::fs::remove_file(f);
    }
    cverif::c::Options::for_image(&image).target.compiler
}

/// Units that each record their compiler (`-g`) are read by their own record, whatever
/// the image names as a whole (here both compilers) and whatever `--compiler` says: each
/// is proved against its own compiler's branch, and a binary of another branch differs.
#[test]
fn a_unit_is_read_by_its_own_record() {
    if !tools() {
        return;
    }
    let (gcc, clang) = (version("arm-none-eabi-gcc", GCC), version("clang", CLANG));
    assert!(matches!(gcc, Compiler::Gcc(..)), "{gcc:?}");
    assert!(matches!(clang, Compiler::Clang(..)), "{clang:?}");
    let (g, k) = (source(&chosen("gsel")), source(&chosen("ksel")));
    let srcs = [g.clone(), k.clone()];
    let flags = |base: &[&'static str]| [base, &["-g"]].concat();
    let build = |gtext: &str, ktext: &str| {
        link(&[
            object("arm-none-eabi-gcc", &flags(GCC), &g, gtext),
            object("clang", &flags(CLANG), &k, ktext),
        ])
    };
    let (image, file) = build(&chosen("gsel"), &chosen("ksel"));
    // (The image names both: no one compiler.)
    assert_eq!(cverif::c::Options::for_image(&image).target.compiler, Compiler::Unknown);
    for told in [None, Some(gcc), Some(clang)] {
        let r = check(&image, &srcs, told);
        for name in ["gsel", "ksel"] {
            let f = func(&r, name);
            assert_eq!(f.status, Status::Proved, "{told:?}\n{}", describe(&r));
            assert!(!assumed(f), "{told:?}\n{}", describe(&r));
        }
    }
    let _ = std::fs::remove_file(file);
    // Mutants: GCC's unit holding clang's branch, clang's unit holding GCC's.
    let (image, file) = build(&fixed("gsel", 1), &fixed("ksel", 2));
    for told in [None, Some(gcc), Some(clang)] {
        let r = check(&image, &srcs, told);
        for name in ["gsel", "ksel"] {
            assert!(
                matches!(func(&r, name).status, Status::Mismatch(_)),
                "{told:?}\n{}",
                describe(&r)
            );
        }
    }
    for f in [g, k, file] {
        let _ = std::fs::remove_file(f);
    }
}

/// GCC's unit with `-g`, clang's without: the image names both compilers, so nothing says
/// which built the unit without a record.  It is not read as GCC built it (the other
/// unit's record), nor as clang did (`.comment`): its `#if` on the compiler is not_sure,
/// and it is proved once `--compiler` names clang, which leaves GCC's unit read by its own
/// record.
#[test]
fn a_record_is_not_another_units() {
    if !tools() {
        return;
    }
    let (gcc, clang) = (version("arm-none-eabi-gcc", GCC), version("clang", CLANG));
    let (g, k) = (source(&chosen("gsel")), source(&chosen("ksel")));
    let srcs = [g.clone(), k.clone()];
    let build = |ktext: &str| {
        link(&[
            object("arm-none-eabi-gcc", &[GCC, &["-g"]].concat(), &g, &chosen("gsel")),
            object("clang", &[CLANG, &["-g0"]].concat(), &k, ktext),
        ])
    };
    let (image, file) = build(&chosen("ksel"));
    let r = check(&image, &srcs, None);
    assert_eq!(func(&r, "gsel").status, Status::Proved, "{}", describe(&r));
    assert!(
        matches!(&func(&r, "ksel").status, Status::Inconclusive(w) if w.contains("not_sure") && w.contains("__clang__")),
        "{}",
        describe(&r)
    );
    let r = check(&image, &srcs, Some(clang));
    for name in ["gsel", "ksel"] {
        assert_eq!(func(&r, name).status, Status::Proved, "{}", describe(&r));
    }
    // (Told GCC built the units without a record, clang's unit differs from GCC's branch.)
    let r = check(&image, &srcs, Some(gcc));
    assert_eq!(func(&r, "gsel").status, Status::Proved, "{}", describe(&r));
    assert!(
        matches!(func(&r, "ksel").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    let _ = std::fs::remove_file(file);
    // Mutant: clang's unit holding GCC's branch is not proved, with or without --compiler.
    let (image, file) = build(&fixed("ksel", 2));
    let r = check(&image, &srcs, None);
    assert!(
        matches!(func(&r, "ksel").status, Status::Inconclusive(_)),
        "{}",
        describe(&r)
    );
    let r = check(&image, &srcs, Some(clang));
    assert!(
        matches!(func(&r, "ksel").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    for f in [g, k, file] {
        let _ = std::fs::remove_file(f);
    }
}

/// `.comment` names GCC and clang, and no unit has a record: clang used to win for every
/// unit, so GCC's unit was read with `__clang__` defined.  Now neither is taken: the unit
/// that depends on the compiler is not_sure, the one that does not is proved as before, and
/// `--compiler` settles it.
#[test]
fn two_compilers_named_decide_no_unit() {
    if !tools() {
        return;
    }
    let gcc = version("arm-none-eabi-gcc", GCC);
    let (g, k, p) = (
        source(&chosen("gsel")),
        source("int kplain(int x) { return x * 5; }\n"),
        source("int plain(int x) { return x * 7; }\n"),
    );
    let srcs = [g.clone(), k.clone(), p.clone()];
    let build = |gtext: &str| {
        link(&[
            object("arm-none-eabi-gcc", &[GCC, &["-g0"]].concat(), &g, gtext),
            object(
                "clang",
                &[CLANG, &["-g0"]].concat(),
                &k,
                "int kplain(int x) { return x * 5; }\n",
            ),
            object(
                "arm-none-eabi-gcc",
                &[GCC, &["-g0"]].concat(),
                &p,
                "int plain(int x) { return x * 7; }\n",
            ),
        ])
    };
    let (image, file) = build(&chosen("gsel"));
    assert_eq!(cverif::c::Options::for_image(&image).target.compiler, Compiler::Unknown);
    let r = check(&image, &srcs, None);
    assert!(
        matches!(&func(&r, "gsel").status, Status::Inconclusive(w) if w.contains("not_sure")),
        "{}",
        describe(&r)
    );
    for name in ["plain", "kplain"] {
        let f = func(&r, name);
        assert_eq!(f.status, Status::Proved, "{}", describe(&r));
        assert!(f.assumes.is_empty(), "{}", describe(&r));
    }
    let r = check(&image, &srcs, Some(gcc));
    assert_eq!(func(&r, "gsel").status, Status::Proved, "{}", describe(&r));
    let _ = std::fs::remove_file(file);
    // Mutant: GCC's unit holding clang's branch (what it was read as before).
    let (image, file) = build(&fixed("gsel", 1));
    let r = check(&image, &srcs, None);
    assert!(
        matches!(func(&r, "gsel").status, Status::Inconclusive(_)),
        "{}",
        describe(&r)
    );
    let r = check(&image, &srcs, Some(gcc));
    assert!(
        matches!(func(&r, "gsel").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    for f in [g, k, p, file] {
        let _ = std::fs::remove_file(f);
    }
}

/// GCC's units without `-g` and a unit clang built with `-Qn`: all the image names is GCC.
/// A unit that depends on the compiler is read as GCC built it only as an assumption its
/// results name, a proof and a difference alike; a unit that does not is not affected.
/// So clang's unit is never proved without the result saying what it rests on, and
/// `--compiler` reads it as clang's.
#[test]
fn the_one_compiler_named_is_an_assumption() {
    if !tools() {
        return;
    }
    let (gcc, clang) = (version("arm-none-eabi-gcc", GCC), version("clang", CLANG));
    let (g, k, p) = (
        source(&chosen("gsel")),
        source(&chosen("ksel")),
        source("int plain(int x) { return x * 7; }\n"),
    );
    let srcs = [g.clone(), k.clone(), p.clone()];
    let build = |ktext: &str| {
        link(&[
            object("arm-none-eabi-gcc", &[GCC, &["-g0"]].concat(), &g, &chosen("gsel")),
            object("clang", &[CLANG, &["-g0", "-Qn"]].concat(), &k, ktext),
            object(
                "arm-none-eabi-gcc",
                &[GCC, &["-g0"]].concat(),
                &p,
                "int plain(int x) { return x * 7; }\n",
            ),
        ])
    };
    let (image, file) = build(&chosen("ksel"));
    assert_eq!(cverif::c::Options::for_image(&image).target.compiler, gcc);
    let r = check(&image, &srcs, None);
    let f = func(&r, "gsel");
    assert_eq!(f.status, Status::Proved, "{}", describe(&r));
    assert!(assumed(f), "{}", describe(&r));
    let f = func(&r, "plain");
    assert_eq!(f.status, Status::Proved, "{}", describe(&r));
    assert!(f.assumes.is_empty(), "{}", describe(&r));
    // clang's unit, read as GCC's: not proved, and the difference names the assumption.
    let f = func(&r, "ksel");
    assert!(matches!(f.status, Status::Mismatch(_)), "{}", describe(&r));
    assert!(assumed(f), "{}", describe(&r));
    // The command line says so on both lines, for the run, and in the JSON.
    let json = unique("json");
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&file)
        .args(&srcs)
        .args(["-j", "2", "--json"])
        .arg(&json)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = |name: &str| {
        (stdout.lines())
            .find(|l| l.split_whitespace().nth(1) == Some(name))
            .unwrap_or_else(|| panic!("{name}: {stdout}"))
            .to_string()
    };
    let note = format!("(assuming {} {ASSUMED_COMPILER}", gcc.name());
    assert!(
        line("gsel").starts_with("PROVED") && line("gsel").contains(&note),
        "{stdout}"
    );
    assert!(
        line("ksel").starts_with("MISMATCH") && line("ksel").contains(&note),
        "{stdout}"
    );
    assert!(
        line("plain").starts_with("PROVED") && !line("plain").contains("assuming"),
        "{stdout}"
    );
    assert!(
        stdout.contains("assumptions:     compiler of units without a record"),
        "{stdout}"
    );
    let text = std::fs::read_to_string(&json).unwrap();
    assert!(
        text.contains(&format!("\"assumes\":[\"{} {ASSUMED_COMPILER}\"]", gcc.name())),
        "{text}"
    );
    assert!(text.contains("compiler of units without a record"), "{text}");
    let _ = std::fs::remove_file(json);
    // `--compiler clang-X.Y.Z`: clang's unit is proved, with nothing assumed of the image.
    let r = check(&image, &srcs, Some(clang));
    let f = func(&r, "ksel");
    assert_eq!(f.status, Status::Proved, "{}", describe(&r));
    assert!(!assumed(f), "{}", describe(&r));
    let _ = std::fs::remove_file(file);
    // Mutant: clang's unit holding GCC's branch.  Read as GCC's it matches, and the
    // result says what that rests on; told clang built it, it differs.
    let (image, file) = build(&fixed("ksel", 2));
    let r = check(&image, &srcs, None);
    let f = func(&r, "ksel");
    assert!(
        f.status != Status::Proved || assumed(f),
        "proved with nothing said: {}",
        describe(&r)
    );
    let r = check(&image, &srcs, Some(clang));
    assert!(
        matches!(func(&r, "ksel").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    for f in [g, k, p, file] {
        let _ = std::fs::remove_file(f);
    }
}

/// What `__builtin_signbit` gives for a set sign bit is the compiler's choice (GCC's code
/// the bit in place, clang's 1): it follows the compiler of each unit, not one compiler for
/// the image, and is not taken of a unit whose compiler is not known.
#[test]
fn signbit_follows_the_units_compiler() {
    if !tools() {
        return;
    }
    let text = |name: &str| format!("int {name}(double x) {{ return __builtin_signbit(x); }}\n");
    let (g, k) = (source(&text("gbit")), source(&text("kbit")));
    let srcs = [g.clone(), k.clone()];
    let build = |debug: &'static str| {
        link(&[
            object("arm-none-eabi-gcc", &[GCC, &[debug]].concat(), &g, &text("gbit")),
            object("clang", &[CLANG, &[debug]].concat(), &k, &text("kbit")),
        ])
    };
    let (image, file) = build("-g");
    let r = check(&image, &srcs, None);
    for name in ["gbit", "kbit"] {
        assert_eq!(func(&r, name).status, Status::Proved, "{}", describe(&r));
    }
    let _ = std::fs::remove_file(file);
    // Without records the image names both compilers: neither value is taken.
    let (image, file) = build("-g0");
    let r = check(&image, &srcs, None);
    for name in ["gbit", "kbit"] {
        assert!(
            matches!(&func(&r, name).status, Status::Unsupported(w) if w.contains("--compiler")),
            "{}",
            describe(&r)
        );
    }
    for f in [g, k, file] {
        let _ = std::fs::remove_file(f);
    }
}

/// The type of an enumeration's constants, where one fits `int` and another does not, is
/// GCC 12's (each constant that fits is an `int`) or GCC 13's and clang's (all have the
/// enumeration's type): a unit whose compiler is not known is not read one way.
#[test]
fn enumeration_constants_need_the_compiler() {
    let src = "enum e { SMALL = 1, BIG = 0x80000000u };\nint size(void) { return sizeof(SMALL); }\n";
    let mut o = cverif::c::Options::default();
    let Err(e) = cverif::c::parse_text("e.c", src, &o) else {
        panic!("read one way");
    };
    assert!(e.contains("--compiler"), "{e}");
    for c in [
        Compiler::Gcc(12, 2, 0),
        Compiler::Gcc(13, 2, 1),
        Compiler::Clang(18, 1, 8),
    ] {
        o.compiler = Some(c);
        cverif::c::parse_text("e.c", src, &o).unwrap_or_else(|e| panic!("{c:?}: {e}"));
    }
    // An enumeration both rules type alike is read whoever built the unit.
    let o = cverif::c::Options::default();
    cverif::c::parse_text("e.c", "enum e { A = 1, B = 2 };\nint f(void) { return A + B; }\n", &o).expect("alike");
}
