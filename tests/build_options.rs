//! Options that change what the source means, read from the image's records (or given with
//! `--options`): `-fwrapv` (signed overflow wraps around: the binary is held to the wrapped
//! value on the paths where it overflows), `-fno-strict-aliasing` (and GCC below `-O2`, which
//! does not turn strict aliasing on), `-fsigned-char`; and those cverif does not model
//! (`-ftrapv`, `-fwrapv-pointer`, `-fno-strict-overflow`, `-fno-delete-null-pointer-checks`),
//! whose units are refused.  Each mutant is a binary that is right where the source is
//! defined without the option and wrong where the option defines it: it is rejected when the
//! option is recorded, and proved (as it should be) where it is not.
//!
//! The tests skip themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{OVERFLOW_ASSUMPTION, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: &[&str] = &["arm-none-eabi-gcc", "-mcpu=cortex-m4", "-mthumb"];

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("build_options");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn write(name: &str, text: &str) -> PathBuf {
    let p = tmp(name);
    std::fs::write(&p, text).unwrap();
    p
}

/// Compile `src` with `flags`; None when the compiler is missing.
fn compile(src: &Path, tag: &str, flags: &[&str]) -> Option<PathBuf> {
    let obj = tmp(&format!("{}-{tag}.o", src.file_stem().unwrap().to_string_lossy()));
    toolchain::compile_or_skip(
        Command::new(GCC[0])
            .args(&GCC[1..])
            .args(flags)
            .arg("-c")
            .arg(src)
            .arg("-o")
            .arg(&obj),
        tag,
    )?;
    Some(obj)
}

/// The source read as the image's records say (as the CLI reads it), with `--options` when
/// given; the error where the unit is refused.
fn check(obj: &Path, src: &Path, options: Option<&str>) -> Result<Report, String> {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let src = src.to_path_buf();
    let options = options.map(|o| o.split_whitespace().map(String::from).collect::<Vec<_>>());
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image).with_target(&image);
            copts.short_enums = image.short_enums;
            copts.command_line = options;
            let prog = cverif::c::parse_files(std::slice::from_ref(&src), &copts)?;
            let mut opts = Options::default();
            opts.work_limit = 30_000;
            opts.jobs = 1;
            Ok(verify(&prog, &image, &opts))
        })
        .unwrap()
        .join()
        .unwrap()
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| {
            format!(
                "  {} {} {} {:?}",
                f.name,
                f.status.label(),
                f.status.detail(),
                f.assumes
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn func<'a>(r: &'a Report, name: &str) -> &'a cverif::verify::FuncReport {
    (r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} missing\n{}", describe(r)))
}

/// Every function of `names` is INCONCLUSIVE, not_sure: proved under one reading of the
/// build, not under another.
fn expect_not_sure(r: &Report, names: &[&str], what: &str) {
    for n in names {
        let s = &func(r, n).status;
        assert!(
            matches!(s, Status::Inconclusive(why) if why.starts_with("not_sure")),
            "{what}: {n} is {} {}\n{}",
            s.label(),
            s.detail(),
            describe(r)
        );
    }
}

/// Every function of `names` has the verdict `proved` asks (PROVED, or MISMATCH).
fn expect(r: &Report, names: &[&str], proved: bool, what: &str) {
    for n in names {
        let s = &func(r, n).status;
        let ok = if proved {
            matches!(s, Status::Proved)
        } else {
            matches!(s, Status::Mismatch(_))
        };
        assert!(ok, "{what}: {n} is {} {}\n{}", s.label(), s.detail(), describe(r));
    }
}

const OVERFLOW: &str = r#"
#include <limits.h>
#if MUTANT
static int sat(long long v) { return v > INT_MAX ? INT_MAX : v < INT_MIN ? INT_MIN : (int)v; }
int inc_gt(int x) { return 1; }
int add(int a, int b) { return sat((long long)a + b); }
int sub(int a, int b) { return sat((long long)a - b); }
int mul(int a, int b) { return sat((long long)a * b); }
int neg(int a) { return a == INT_MIN ? INT_MAX : -a; }
int quo(int a, int b) { if (b == 0) return 0; if (a == INT_MIN && b == -1) return INT_MAX; return a / b; }
int ab(int a) { return a == INT_MIN ? INT_MAX : __builtin_abs(a); }
#else
int inc_gt(int x) { return x + 1 > x; }
int add(int a, int b) { return a + b; }
int sub(int a, int b) { return a - b; }
int mul(int a, int b) { return a * b; }
int neg(int a) { return -a; }
int quo(int a, int b) { if (b == 0) return 0; return a / b; }
int ab(int a) { return __builtin_abs(a); }
#endif
"#;

const OVERFLOW_FUNCS: &[&str] = &["inc_gt", "add", "sub", "mul", "neg", "quo", "ab"];

/// Built with `-fwrapv` (recorded), the source's signed arithmetic wraps around: the
/// binary is proved, and binaries that saturate or fold where the sum would overflow (right
/// for a source whose overflow is undefined) are rejected.  Without `-fwrapv` those are
/// proved.  With no records, whether the unit was built with `-fwrapv` is not known: a
/// function is proved only if proved both ways (overflow undefined, and wrapping around),
/// and one proved only where overflow is undefined is not_sure (INCONCLUSIVE), never a
/// MISMATCH and never proved.  `--options` without `-fwrapv`, which the image does not back,
/// changes nothing of that; with it, it asks more of the binary than any build, and is taken.
#[test]
fn signed_overflow_wraps_with_fwrapv() {
    let src = write("overflow.c", OVERFLOW);
    let Some(good) = compile(&src, "wrapv-g", &["-Os", "-g", "-fwrapv"]) else {
        return;
    };
    let r = check(&good, &src, None).unwrap();
    expect(&r, OVERFLOW_FUNCS, true, "-fwrapv");
    assert!(
        r.funcs
            .iter()
            .all(|f| f.assumes.iter().all(|a| a != OVERFLOW_ASSUMPTION)),
        "{}",
        describe(&r)
    );
    let bad = compile(&src, "wrapv-g-mutant", &["-Os", "-g", "-fwrapv", "-DMUTANT=1"]).unwrap();
    let r = check(&bad, &src, None).unwrap();
    expect(&r, OVERFLOW_FUNCS, false, "-fwrapv, saturating mutants");

    // The same binaries, the options not recorded: right where overflow is undefined, wrong
    // where it wraps: not_sure.
    let bad = compile(&src, "wrapv-mutant", &["-Os", "-g0", "-fwrapv", "-DMUTANT=1"]).unwrap();
    let r = check(&bad, &src, None).unwrap();
    expect_not_sure(&r, OVERFLOW_FUNCS, "saturating mutants, no records");
    // `--options -fwrapv` asks more of the binary than any build: taken.
    let r = check(&bad, &src, Some("-Os -fwrapv")).unwrap();
    expect(&r, OVERFLOW_FUNCS, false, "--options -fwrapv, saturating mutants");
    let good = compile(&src, "wrapv", &["-Os", "-g0", "-fwrapv"]).unwrap();
    let r = check(&good, &src, Some("-Os -fwrapv")).unwrap();
    expect(&r, OVERFLOW_FUNCS, true, "--options -fwrapv");
    // Code that wraps is the source's whether or not the unit was built with -fwrapv:
    // nothing is assumed of its options.
    let r = check(&good, &src, None).unwrap();
    expect(&r, OVERFLOW_FUNCS, true, "-fwrapv code, no records");
    assert!(
        r.funcs
            .iter()
            .all(|f| f.assumes.iter().all(|a| a != OVERFLOW_ASSUMPTION)),
        "{}",
        describe(&r)
    );
    // Code that relies on overflow being undefined (`x + 1 > x` is 1): not_sure, with or
    // without `--options -Os` (which does not say how the image was built).
    let ub = compile(&src, "ub", &["-Os", "-g0"]).unwrap();
    for given in [None, Some("-Os")] {
        let r = check(&ub, &src, given).unwrap();
        expect_not_sure(&r, &["inc_gt"], "folded x + 1 > x, no records");
        expect(&r, &["add", "sub", "mul", "neg", "quo", "ab"], true, "no records");
    }

    // Built without -fwrapv (recorded): overflow is undefined, the mutants are right, and
    // nothing is assumed of the options.
    let ub = compile(&src, "ub-g-mutant", &["-Os", "-g", "-DMUTANT=1"]).unwrap();
    let r = check(&ub, &src, None).unwrap();
    expect(&r, OVERFLOW_FUNCS, true, "no -fwrapv, mutants");
    assert!(
        r.funcs
            .iter()
            .all(|f| f.assumes.iter().all(|a| a != OVERFLOW_ASSUMPTION)),
        "{}",
        describe(&r)
    );
    // -fno-wrapv after -fwrapv undoes it.
    let ub = compile(
        &src,
        "nowrapv-g-mutant",
        &["-Os", "-g", "-fwrapv", "-fno-wrapv", "-DMUTANT=1"],
    )
    .unwrap();
    let r = check(&ub, &src, None).unwrap();
    expect(&r, OVERFLOW_FUNCS, true, "-fwrapv -fno-wrapv, mutants");
}

/// Options whose meaning cverif does not model refuse the unit, recorded or given.
#[test]
fn unmodelled_options_refuse_the_unit() {
    let src = write("refused.c", "int f(int a, int *p) { return a + 1 + *p; }\n");
    for (flags, says) in [
        (&["-ftrapv"][..], "-ftrapv"),
        (&["-ftrapv", "-fwrapv"][..], "-ftrapv"),
        (&["-fwrapv", "-ftrapv"][..], "-ftrapv"),
        (&["-fwrapv-pointer"][..], "-fwrapv-pointer"),
        (&["-fno-strict-overflow"][..], "-fno-strict-overflow"),
        (
            &["-fno-delete-null-pointer-checks"][..],
            "-fno-delete-null-pointer-checks",
        ),
    ] {
        let tag = flags.join("");
        let Some(obj) = compile(&src, &tag, &[&["-Os", "-g"][..], flags].concat()) else {
            return;
        };
        let e = check(&obj, &src, None)
            .err()
            .unwrap_or_else(|| panic!("{tag} not refused"));
        assert!(e.contains(says), "{tag}: {e}");
        let obj = compile(&src, &format!("{tag}-nog"), &[&["-Os", "-g0"][..], flags].concat()).unwrap();
        let e = (check(&obj, &src, Some(&format!("-Os {}", flags.join(" ")))).err())
            .unwrap_or_else(|| panic!("{tag} given with --options not refused"));
        assert!(e.contains(says), "{tag}: {e}");
    }
    // Undone by the later option: modelled.
    for flags in [
        &["-ftrapv", "-fno-trapv"][..],
        &["-fno-strict-overflow", "-fstrict-overflow"][..],
    ] {
        let tag = flags.join("");
        let Some(obj) = compile(&src, &tag, &[&["-Os", "-g"][..], flags].concat()) else {
            return;
        };
        let r = check(&obj, &src, None).unwrap_or_else(|e| panic!("{tag}: {e}"));
        expect(&r, &["f"], true, &tag);
    }
}

const ALIASING: &str = r#"
int pun(int *a, float *b) {
#if MUTANT
    *a = 1; *b = 2.0f; return 1;
#else
    *a = 1; *b = 2.0f; return *a;
#endif
}
"#;

/// A unit built with `-fno-strict-aliasing` is held to no type-based rule (GCC at `-O1`,
/// which does not exploit the rules, still has them: breaking them is undefined there too): a binary that returns the `int` it
/// stored though a `float` was stored in between (right under strict aliasing) is rejected.
#[test]
fn recorded_no_strict_aliasing() {
    let src = write("aliasing.c", ALIASING);
    for (tag, flags, strict) in [
        ("O2", &["-O2"][..], true),
        ("O2-nsa", &["-O2", "-fno-strict-aliasing"][..], false),
        ("O1", &["-O1"][..], true),
        ("O1-sa", &["-O1", "-fstrict-aliasing"][..], true),
    ] {
        let Some(good) = compile(&src, tag, &[&["-g"][..], flags].concat()) else {
            return;
        };
        let r = check(&good, &src, None).unwrap();
        expect(&r, &["pun"], true, tag);
        assert_eq!(r.aliasing, if strict { "compiler" } else { "off" }, "{tag}");
        let bad = compile(
            &src,
            &format!("{tag}-mutant"),
            &[&["-g", "-O2", "-DMUTANT=1"][..], flags].concat(),
        )
        .unwrap();
        let r = check(&bad, &src, None).unwrap();
        expect(&r, &["pun"], strict, &format!("{tag}, mutant"));
    }
}

/// Where the unit's options are not recorded, whether it was built with strict aliasing is
/// not known: a binary that relies on it (returns the `int` it stored though a `float` was
/// stored in between) is not_sure, never proved, with or without `--options -O2` (which the
/// image does not back); one that reads the `int` again is proved whichever way it was
/// built, nothing assumed.  (`-fno-strict-aliasing` given to cverif asks more of the
/// binary than any build: the first is then a difference.)
#[test]
fn unrecorded_strict_aliasing_is_not_sure() {
    let src = write("aliasing-nog.c", ALIASING);
    let Some(strict) = compile(&src, "nog-O2", &["-O2", "-g0"]) else {
        return;
    };
    for given in [None, Some("-O2")] {
        let r = check(&strict, &src, given).unwrap();
        expect_not_sure(&r, &["pun"], "strict-aliasing code, no records");
    }
    let off = compile(&src, "nog-O2-nsa", &["-O2", "-g0", "-fno-strict-aliasing"]).unwrap();
    let r = check(&off, &src, None).unwrap();
    expect(&r, &["pun"], true, "reloading code, no records");
    assert!(func(&r, "pun").assumes.is_empty(), "{}", describe(&r));
    let r = check(&strict, &src, Some("-O2 -fno-strict-aliasing")).unwrap();
    expect(
        &r,
        &["pun"],
        false,
        "strict-aliasing code, --options -fno-strict-aliasing",
    );
}

const CHARS: &str = r#"
#include <limits.h>
#if MUTANT
typedef unsigned char C;
int neg(C c) { return 0; }
int widen(const C *s) { return s[0]; }
int lit(void) { return 255; }
int str(int i) { return ((const C *)"\x80\x7f")[i & 1]; }
int lim(void) { return 2; }
int pp(void) { return 2; }
#else
int neg(char c) { return c < 0; }
int widen(const char *s) { return s[0]; }
int lit(void) { return '\xff'; }
int str(int i) { return "\x80\x7f"[i & 1]; }
#if CHAR_MIN < 0
int lim(void) { return 1; }
#else
int lim(void) { return 2; }
#endif
#if '\xff' < 0
int pp(void) { return 1; }
#else
int pp(void) { return 2; }
#endif
#endif
int multi(void) { return '\xff\xff'; }
"#;

/// A unit built with `-fsigned-char`: plain `char` is signed, in conversions, comparisons,
/// character constants (`'\xff'` is -1, `'\xff\xff'` still 65535), string literals, `#if`
/// and `<limits.h>`.  The code of the unsigned reading is rejected, and the other way round.
#[test]
fn signed_plain_char() {
    let src = write("chars.c", CHARS);
    let all = &["neg", "widen", "lit", "str", "lim", "pp", "multi"];
    for (tag, sign) in [("signed", "-fsigned-char"), ("unsigned", "-funsigned-char")] {
        let Some(good) = compile(&src, tag, &["-Os", "-g", sign]) else {
            return;
        };
        let r = check(&good, &src, None).unwrap();
        expect(&r, all, true, tag);
    }
    // The unsigned reading's code, built as signed: wrong for every function but `multi`.
    let bad = compile(&src, "signed-mutant", &["-Os", "-g", "-fsigned-char", "-DMUTANT=1"]).unwrap();
    let r = check(&bad, &src, None).unwrap();
    expect(
        &r,
        &["neg", "widen", "lit", "str", "lim", "pp"],
        false,
        "signed, unsigned code",
    );
    expect(&r, &["multi"], true, "signed, multi-character constant");
    // And given with --options.
    let bad = compile(&src, "signed-nog-mutant", &["-Os", "-fsigned-char", "-DMUTANT=1"]).unwrap();
    let r = check(&bad, &src, Some("-Os -fsigned-char")).unwrap();
    expect(
        &r,
        &["neg", "widen", "lit", "str", "lim", "pp"],
        false,
        "--options -fsigned-char, unsigned code",
    );
    // The unsigned reading's code is right where char is unsigned (the default).
    let ok = compile(&src, "unsigned-mutant", &["-Os", "-g", "-DMUTANT=1"]).unwrap();
    let r = check(&ok, &src, None).unwrap();
    expect(&r, all, true, "unsigned, unsigned code");
}

const TYPES: &str = r#"
#include <stdint.h>
int pick(int32_t x) { return _Generic(x, long: 1, int: 2, default: 3); }
#ifdef LONGY
typedef long my_t;
#else
typedef int my_t;
#endif
my_t same(my_t x) { return x; }
"#;

/// The types behind the standard's type names (`int32_t` is `long` for GCC, `int` for
/// clang) are what the image's debug information records, not what the compiler is believed
/// to choose: told the image was built by clang (whose choice is `int`), the GCC build is
/// still read with `int32_t` a `long`, as its records say.  And where the records name a type
/// the source as read gives another (here a header built with `-DLONGY`, read without), no
/// function is proved.
#[test]
fn recorded_types_decide() {
    let src = write("types.c", TYPES);
    let Some(obj) = compile(&src, "types-g", &["-Os", "-g", "-std=c11", "-DLONGY"]) else {
        return;
    };
    let image = Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF");
    let run = |defines: &[(&str, &str)]| {
        let (image, src) = (image.clone(), src.clone());
        let defines: Vec<(String, String)> = defines.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        std::thread::Builder::new()
            .stack_size(32 << 20)
            .spawn(move || {
                let mut copts = cverif::c::Options::for_image(&image).with_target(&image);
                copts.compiler = cverif::c::target::Compiler::parse("clang-22.1.8");
                copts = copts.with_target(&image);
                copts.defines = defines;
                let prog = cverif::c::parse_files(&[src], &copts).unwrap();
                let mut opts = Options::default();
                opts.work_limit = 30_000;
                opts.jobs = 1;
                verify(&prog, &image, &opts)
            })
            .unwrap()
            .join()
            .unwrap()
    };
    let r = run(&[("LONGY", "1")]);
    expect(&r, &["pick", "same"], true, "int32_t as recorded");
    let r = run(&[]);
    for n in ["pick", "same"] {
        let f = func(&r, n);
        assert!(
            matches!(&f.status, Status::Unsupported(why) if why.contains("debug information says `my_t`")),
            "{n}: {}",
            describe(&r)
        );
    }
}

/// `wchar_t` is as wide as the build attributes record (`-fshort-wchar`: 2 bytes), not the
/// usual 4.
#[test]
fn recorded_wchar_size() {
    let src = write(
        "wchar.c",
        "#include <stddef.h>\nint size(void) { return sizeof(wchar_t); }\nint wide(void) { return (wchar_t)-1 > 0xffff; }\n",
    );
    for (tag, flags, ok) in [
        ("short", &["-Os", "-fshort-wchar"][..], true),
        ("long", &["-Os"][..], true),
    ] {
        let Some(obj) = compile(&src, &format!("wchar-{tag}"), flags) else {
            return;
        };
        let r = check(&obj, &src, None).unwrap();
        expect(&r, &["size", "wide"], ok, tag);
    }
}

const PLACES: &str = r#"
#include <stdint.h>
struct s { uint32_t *p; uint32_t pad; };
struct s g;
uint32_t f(uint32_t *q) {
#if MUTANT
    uint32_t v = g.pad; *q = 1; return v;
#else
    *q = 1; return g.pad;
#endif
}
void h(const uint32_t *src, uint32_t n) {
    if (n == 0) return;
    do { *g.p = *src++; g.p++; } while (--n);
}
"#;

/// A store of a `uint32_t` through a pointer may reach a declared object only at a member
/// it may be read with (C11 6.5p6-7): `g.pad`, never the pointer `g.p`.  So `h`, whose
/// loop GCC runs with `g.p` in a register (stored once, after it), is proved by ISO C's
/// rules alone; and a binary of `f` that reads
/// `g.pad` before the store (wrong where `q` is `&g.pad`) is a difference.
#[test]
fn a_store_reaches_a_declared_object_at_its_members_only() {
    let src = write("places.c", PLACES);
    let Some(good) = compile(&src, "places", &["-O2"]) else {
        return;
    };
    let r = check(&good, &src, None).unwrap();
    expect(&r, &["f", "h"], true, "places");
    let bad = compile(&src, "places-mutant", &["-O2", "-DMUTANT=1"]).unwrap();
    let r = check(&bad, &src, None).unwrap();
    expect(&r, &["f"], false, "places, mutant");
}
