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
    let options = options.map(|o| o.split_whitespace().map(String::from).collect::<Vec<_>>());
    check_as(load(obj), src, move |c| c.command_line = options).map(|r| r.0)
}

fn load(obj: &Path) -> Image {
    Image::from_elf(&minilib::read(obj)).expect("load ELF")
}

/// An image supplied after parsing still takes precedence over --options.
/// A direct switch overrides both. Library assumptions and the hosted
/// macro can differ when builtins are disabled (#175).
#[test]
fn hosted_library_precedence() {
    use cverif::c::{Options, exec::CEnv, parse_text};
    let mut image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for (flags, direct, library, hosted) in [
        ("-Os", None, true, true),
        ("-ffreestanding", None, false, false),
        ("-fno-hosted", None, false, false),
        ("-ffreestanding -fhosted", None, true, true),
        ("-fhosted -ffreestanding", None, false, false),
        ("-fno-builtin -fhosted", None, false, true),
        ("-ffreestanding", Some(true), true, true),
        ("-fhosted", Some(false), false, false),
    ] {
        let mut opts = Options::default();
        opts.command_line = Some(flags.split_whitespace().map(String::from).collect());
        opts.hosted = direct;
        let read = opts.target_read_as();
        assert_eq!(read.hosted, Some(library), "{flags}");
        assert_eq!(read.stdc_hosted, Some(hosted), "{flags}");
        let prog = parse_text("f.c", "void f(void) {}", &opts).unwrap();
        assert_eq!(CEnv::new(&prog, &image).hosted, library, "{flags}");
    }
    for (recorded, fallback, expect) in [
        ("-Os", "-ffreestanding", true),
        ("-Os -ffreestanding", "-fhosted", false),
        ("-Os -fno-builtin", "-fhosted", false),
    ] {
        let mut opts = Options::default();
        opts.command_line = Some(vec![fallback.into()]);
        image.producer = Some(format!("GNU C11 16.2.1 {recorded}"));
        let program = parse_text("f.c", "void f(void) {}", &opts).unwrap();
        assert_eq!(CEnv::new(&program, &image).hosted, expect, "{recorded}");
        assert_eq!(opts.with_target(&image).target_read_as().hosted, Some(expect));
        opts.hosted = Some(!expect);
        let program = parse_text("f.c", "void f(void) {}", &opts).unwrap();
        assert_eq!(CEnv::new(&program, &image).hosted, !expect, "{recorded}");
    }
    // Even if the per-unit flags disagree, a recorded hosted unit
    // prevents treating the whole image as freestanding.
    image.meta.producers.push("GNU C11 16.2.1 -O0 -fhosted".into());
    let mut opts = Options::for_image(&image);
    opts.command_line = Some(vec!["-ffreestanding".into()]);
    assert!(opts.target.flags.is_none());
    assert_eq!(opts.target_read_as().hosted, Some(true));
    let prog = parse_text("f.c", "void f(void) {}", &opts).unwrap();
    assert!(CEnv::new(&prog, &image).hosted);
}

/// The volatile counter makes this a program-defined operation whose
/// caller cannot rely on the hosted memset contract.
#[test]
fn freestanding_options_prove_calls_to_the_programs_memset() {
    let src = write(
        "user_fill.c",
        r#"
        #if __STDC_HOSTED__
        #error "freestanding only"
        #endif
        volatile unsigned calls;
        __attribute__((noinline))
        void *memset(void *dst, int value, unsigned size) {
            ++calls;
            for (unsigned i = 0; i < size; ++i)
                ((unsigned char *)dst)[i] = value;
            return dst;
        }
        void clear_four(void *p) { memset(p, 0, 4); }
    "#,
    );
    let obj = tmp("user_fill.o");
    let mut gcc = Command::new(GCC[0]);
    gcc.args([
        "-mcpu=cortex-m0",
        "-mthumb",
        "-Os",
        "-std=gnu11",
        "-ffreestanding",
        "-c",
    ])
    .arg(&src)
    .arg("-o")
    .arg(&obj);
    if toolchain::compile_or_skip(&mut gcc, "user fill").is_none() {
        return;
    };
    let options = "-Os -std=gnu11 -ffreestanding";
    for direct in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
        cmd.args(["-j", "1", "--options", options]);
        if direct {
            cmd.arg("-ffreestanding");
        }
        let out = cmd.arg(&obj).arg(&src).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        for name in ["memset", "clear_four"] {
            assert!(
                stdout
                    .lines()
                    .any(|l| l.split_whitespace().take(2).eq(["PROVED", name])),
                "{stdout}"
            );
        }
        assert!(
            stdout
                .lines()
                .any(|l| l.starts_with("source read as:") && l.contains("freestanding")),
            "{stdout}"
        );
    }
    let r = check(&obj, &src, Some(options)).unwrap();
    assert!(func(&r, "clear_four").unconditional, "{}", describe(&r));
    let changed = std::fs::read_to_string(&src).unwrap().replace("p, 0, 4", "p, 1, 4");
    let wrong = write("user_fill_changed.c", &changed);
    let r = check(&obj, &wrong, Some(options)).unwrap();
    assert!(
        matches!(func(&r, "clear_four").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

const OWN_FILL: &str = r#"
#include <stddef.h>
void *memset(void *p, int v, size_t n) {
    unsigned char *d = p;
    while (n--) *d++ = v;
    return p;
}
"#;

fn link_freestanding(src: &Path, entry: &str) -> Option<PathBuf> {
    let elf = src.with_extension("elf");
    toolchain::run_or_skip(
        Command::new(GCC[0])
            .args(["-mcpu=cortex-m3", "-mthumb", "-Os", "-ffreestanding", "-nostdlib"])
            // Align .text to 64 KiB so linkers with 64 KiB pages keep the
            // ELF headers out of the executable segment we check for coverage.
            .arg(format!("-Wl,-e,{entry},-Ttext=0x10000"))
            .arg(src)
            .arg("-o")
            .arg(&elf),
        entry,
    )?;
    Some(elf)
}

fn check_freestanding(binary: &Path, src: &Path) -> Report {
    // Keep an unresolved memset unresolved, without tests/support/minilib.
    let image = Image::from_elf(&std::fs::read(binary).unwrap()).unwrap();
    check_as(image, src, |c| c.hosted = Some(false)).unwrap().0
}

/// GCC can turn a zero initializer into a call to the program's memset.
/// The caller needs the actual effect of that call, even if the callee
/// is proved against its own source (#176).
#[test]
fn freestanding_initializer_uses_the_linked_memset() {
    let sample = r#"
int sample(unsigned index, int value) {
    int data[8] = {0};
    data[3] = value;
    return data[index & 7u];
}
"#;
    let src = write("init.c", &format!("{OWN_FILL}{sample}"));
    let Some(elf) = link_freestanding(&src, "sample") else {
        return;
    };
    let r = check_freestanding(&elf, &src);
    expect(&r, &["memset", "sample"], true, "zero initializer");
    assert!(func(&r, "sample").unconditional, "{}", describe(&r));
    assert_eq!(r.bin.0, r.bin.1, "{}", describe(&r));

    // Force the binary call for these checks even where GCC would use stores.
    let call = sample.replace("int data[8] = {0};", "int data[8]; memset(data, 0, sizeof data);");
    let counted = format!(
        "volatile unsigned calls;\n{}",
        OWN_FILL.replace("while (n--)", "++calls; while (n--)")
    );
    let binary = write("counted.c", &format!("{counted}{call}"));
    let src = write("counted_init.c", &format!("{counted}{sample}"));
    let elf = link_freestanding(&binary, "sample").unwrap();
    let r = check_freestanding(&elf, &src);
    expect(&r, &["memset"], true, "counted fill");
    expect(&r, &["sample"], false, "extra store in generated fill");

    let decl = "void *memset(void *, int, unsigned);\n";
    let unlinked = write("unlinked.c", &format!("{decl}{call}"));
    let Some(obj) = compile(&unlinked, "init", &["-Os", "-ffreestanding"]) else {
        return;
    };
    let src = write("unlinked_init.c", sample);
    let r = check_freestanding(&obj, &src);
    assert!(
        matches!(&func(&r, "sample").status, Status::Unsupported(why) if why.contains("memset")),
        "{}",
        describe(&r)
    );
}

/// The explicit two-byte memset targets buf, outside r. An aggregate
/// initializer of r must not consume the call as a partial fill (#176).
#[test]
fn freestanding_explicit_memset_beside_another_initializer() {
    let caller = r#"
struct record { char *buf; unsigned n, offset; };
__attribute__((noinline))
unsigned use_buffer(struct record *r, const char *b) {
    return b[r->offset] + r->n + *r->buf;
}
unsigned example(char *p, unsigned n, int v) {
    if (n != 2) return 0;
    char buf[32];
    struct record r = {p, n, 0};
    memset(buf, v, n);
    return use_buffer(&r, buf);
}
"#;
    let text = format!("{OWN_FILL}{caller}");
    let src = write("two.c", &text);
    let Some(elf) = link_freestanding(&src, "example") else {
        return;
    };
    let fields = text.replace(
        "struct record r = {p, n, 0};",
        "struct record r; r.buf = p; r.n = n; r.offset = 0;",
    );
    for src in [src, write("two_fields.c", &fields)] {
        let r = check_freestanding(&elf, &src);
        expect(&r, &["memset", "use_buffer", "example"], true, "explicit fill");
        assert!(func(&r, "example").unconditional, "{}", describe(&r));
    }
    let wrong = write(
        "two_wrong.c",
        &text.replace("memset(buf, v, n)", "memset(buf, v ^ 1, n)"),
    );
    let r = check_freestanding(&elf, &wrong);
    expect(&r, &["example"], false, "changed fill value");
}

/// A structure assignment can introduce a call to the program's memcpy
/// in the same way as a zero initializer introduces a memset (#176).
#[test]
fn freestanding_assignment_uses_the_linked_memcpy() {
    let src = write(
        "own_copy.c",
        r#"
#include <stddef.h>
void *memcpy(void *p, const void *q, size_t n) {
    unsigned char *d = p;
    const unsigned char *s = q;
    while (n--) *d++ = *s++;
    return p;
}
struct item { unsigned v[32]; };
void copy(struct item *a, const struct item *b) { *a = *b; }
"#,
    );
    let Some(elf) = link_freestanding(&src, "copy") else {
        return;
    };
    let r = check_freestanding(&elf, &src);
    expect(&r, &["memcpy", "copy"], true, "structure assignment");
    assert!(func(&r, "copy").unconditional, "{}", describe(&r));
}

/// `check` of an image already loaded (whose records a test may have changed), with what
/// `given` sets of cverif's options (`--options`, `--compiler`, a compilation database);
/// with the notes of where they say otherwise than the records.
fn check_as(
    image: Image,
    src: &Path,
    given: impl FnOnce(&mut cverif::c::Options) + Send + 'static,
) -> Result<(Report, Vec<String>), String> {
    let src = src.to_path_buf();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image);
            given(&mut copts);
            let mut copts = copts.with_target(&image);
            copts.short_enums = image.short_enums;
            let prog = cverif::c::parse_files(std::slice::from_ref(&src), &copts)?;
            let mut opts = Options::default();
            opts.work_limit = 30_000;
            opts.jobs = 1;
            Ok((verify(&prog, &image, &opts), prog.build_fact_notes()))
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
/// MISMATCH and never proved.  `--options`, the command line the build was made with, is
/// a fact about the build as the records are: with `-fwrapv` or without it.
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
    // Code that relies on overflow being undefined (`x + 1 > x` is 1): not_sure where
    // nothing says how the image was built.  `--options -Os` is the build's whole command
    // line, a fact as the records are (issue #132): no -fwrapv, proved; with it, the
    // folded comparison is a difference.
    let ub = compile(&src, "ub", &["-Os", "-g0"]).unwrap();
    let r = check(&ub, &src, None).unwrap();
    expect_not_sure(&r, &["inc_gt"], "folded x + 1 > x, no records");
    expect(&r, &["add", "sub", "mul", "neg", "quo", "ab"], true, "no records");
    let r = check(&ub, &src, Some("-Os")).unwrap();
    expect(&r, OVERFLOW_FUNCS, true, "folded x + 1 > x, --options -Os");
    let r = check(&ub, &src, Some("-Os -fwrapv")).unwrap();
    expect(&r, &["inc_gt"], false, "folded x + 1 > x, --options -Os -fwrapv");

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
/// stored in between) is not_sure, never proved, also with `--options -O2` where no compiler
/// is known (that `-O2` turns strict aliasing on is GCC's default, not the language's); a
/// command line that names `-fstrict-aliasing` settles it for any compiler (issue #132:
/// the command line given is a fact about the build).  One that reads the `int` again is
/// proved whichever way it was built, nothing assumed.  (`-fno-strict-aliasing` given to
/// cverif settles it the other way: the first is then a difference.)
#[test]
fn unrecorded_strict_aliasing_is_not_sure() {
    let src = write("aliasing-nog.c", ALIASING);
    let Some(strict) = compile(&src, "nog-O2", &["-O2", "-g0", "-fno-ident"]) else {
        return;
    };
    for given in [None, Some("-O2")] {
        let r = check(&strict, &src, given).unwrap();
        expect_not_sure(
            &r,
            &["pun"],
            &format!("strict-aliasing code, {given:?}, no compiler known"),
        );
    }
    let r = check(&strict, &src, Some("-O2 -fstrict-aliasing")).unwrap();
    expect(
        &r,
        &["pun"],
        true,
        "strict-aliasing code, --options -O2 -fstrict-aliasing",
    );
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

/// Issue #170.  When the compiler is unknown, the retry under ISO aliasing can reach
/// fewer paths within the bound, or more when both passes finish.  Its path count,
/// explanation, and coverage must all describe the same run.
#[test]
fn aliasing_retry_reports_the_paths_and_coverage_it_proved() {
    use cverif::c::exec::Aliasing;
    use cverif::verify::GCC_ALIASING;

    let src = r#"
struct A { unsigned char a; };
struct B { unsigned char b; };
unsigned f(struct A *p, struct B *q, unsigned n)
{
    p->a = 1;
    q->b = 2;
    if (p->a != 1)
        return n ? 41 : 42;
    if (n == 1)
        return 4;
    if (n == 2)
        return 5;
    return n + 3;
}
"#;
    // .text from arm-none-eabi-gcc 16.2.1 -mcpu=cortex-m3 -mthumb -ffreestanding
    // -O0 -fstrict-aliasing. Keep the instruction layout independent of the local compiler.
    let words: [u16; 40] = [
        0xb480, 0xb085, 0xaf00, 0x60f8, 0x60b9, 0x607a, 0x68fb, 0x2201, 0x701a, 0x68bb, 0x2202, 0x701a, 0x68fb, 0x781b,
        0x2b01, 0xd006, 0x687b, 0x2b00, 0xd001, 0x2329, 0xe00d, 0x232a, 0xe00b, 0x687b, 0x2b01, 0xd101, 0x2304, 0xe006,
        0x687b, 0x2b02, 0xd101, 0x2305, 0xe001, 0x687b, 0x3303, 0x4618, 0x3714, 0x46bd, 0xbc80, 0x4770,
    ];
    let binary: Vec<u8> = words.into_iter().flat_map(u16::to_le_bytes).collect();
    let mut image = Image::from_raw(&binary, 0, "00000000 00000050 T f\n").unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
    let run = |depth, limit, aliasing, gcc| {
        let mut copts = cverif::c::Options::for_image(&image);
        copts.command_line = Some(vec!["-O0".into(), "-fstrict-aliasing".into()]);
        if gcc {
            copts.compiler = cverif::c::target::Compiler::parse("gcc-16.2.1");
        }
        let prog = cverif::c::parse_text("alias.c", src, &copts.with_target(&image)).unwrap();
        let mut opts = Options::default();
        opts.jobs = 1;
        opts.merge = false;
        opts.joins = false;
        opts.limits.max_depth = depth;
        opts.limits.max_paths = limit;
        opts.aliasing = aliasing;
        opts.dump = 10;
        verify(&prog, &image, &opts)
    };

    // At --max-paths 4 both runs even have the same detail ("2 paths proved"),
    // but prove different paths through the function.
    for (depth, limit, paths, points, bytes) in [(1, 2000, 0, 0, 0), (3, 4, 2, 4, 56), (3, 2000, 5, 9, 80)] {
        let iso = run(depth, limit, Aliasing::Standard, false);
        let auto = run(depth, limit, Aliasing::Compiler, false);
        let f = func(&auto, "f");
        let expected = func(&iso, "f");
        assert_eq!(f.status, expected.status);
        if bytes < 80 {
            assert!(matches!(&f.status, Status::Bounded(why) if why.contains(&format!("{paths} paths proved"))));
        } else {
            assert_eq!(f.status, Status::Proved);
        }
        assert_eq!((f.paths, f.undefined_paths), (paths, 0));
        assert!(f.assumes.is_empty());
        assert_eq!(
            f.detail.as_ref().unwrap().paths.len(),
            expected.detail.as_ref().unwrap().paths.len()
        );
        assert_eq!(auto.src, (points, 9));
        assert_eq!(auto.bin, (bytes, 80));
        assert_eq!(auto.src_points, iso.src_points);
        assert_eq!(auto.bin_ranges, iso.bin_ranges);
        assert_eq!(auto.score(), iso.score());
    }

    let gcc = run(1, 2000, Aliasing::Compiler, true);
    assert_eq!(func(&gcc, "f").assumes, [GCC_ALIASING]);
    assert_eq!(func(&gcc, "f").paths, 1);
    assert_eq!(gcc.src, (5, 9));
    assert_eq!(gcc.bin, (52, 80));

    // Issue #132 still applies when the first run proves the function and the retry cannot.
    let r = run(2, 2000, Aliasing::Compiler, false);
    expect_not_sure(&r, &["f"], "only proved with strict aliasing");
    assert_eq!((r.src.0, r.bin.0), (0, 0));
}

/// Issue #137's reproduction: two structures of unrelated types.  GCC with strict aliasing
/// returns the 1 it stored through `s` though `t->b` was stored in between: right under
/// GCC's rule (a `struct T` never overlaps a `struct S`), not under ISO C's effective types
/// alone (with `s` and `t` at the same place of allocated storage, the store through `t`
/// gives it another type and the read through `s` sees 2... or is undefined).
const STRUCTS: &str = r#"
struct S { int a; };
struct T { int b; };
int f(struct S *s, struct T *t) {
  s->a = 1;
  t->b = 2;
  return s->a;
}
"#;

/// Every producer string the image holds (the image-wide ones and each compile unit's),
/// changed by `f`: a record of another build of the same code.
fn with_producers(mut image: Image, f: impl Fn(&str) -> String) -> Image {
    image.producer = image.producer.as_deref().map(&f);
    image.meta.producers = image.meta.producers.iter().map(|p| f(p)).collect();
    for u in &mut image.units {
        u.producer = f(&u.producer);
    }
    image
}

/// Issue #137: GCC's strict aliasing, its rule beyond ISO C's effective types included,
/// holds in a unit GCC built with `-O2`, `-O3`, `-Os` or `-fstrict-aliasing` (and no later
/// `-fno-strict-aliasing`), as the unit's own producer records: the code that relies on it is
/// proved, the result naming GCC's rule.  Mutants, the same code with other records: `-O1`
/// (GCC's rule not on) is not_sure, as before; `-fno-strict-aliasing` recorded is never
/// proved; a clang record (not taken) is not_sure.  Without records, `--compiler gcc-...`
/// with `--options -Os` decide it as the records would, `--options -O1` leaves it not_sure,
/// and `--options -Os` alone (no compiler known) too.  A compilation database entry that
/// says `-O1` where the unit records `-Os`: the record is taken, and the difference noted.
#[test]
fn gcc_strict_aliasing_follows_the_records() {
    use cverif::verify::GCC_ALIASING;
    let src = write("structs.c", STRUCTS);
    for flags in [&["-Os"][..], &["-O2"], &["-O3"], &["-O1", "-fstrict-aliasing"]] {
        let Some(obj) = compile(&src, &flags.concat(), &[&["-g"][..], flags].concat()) else {
            return;
        };
        let r = check(&obj, &src, None).unwrap();
        expect(&r, &["f"], true, &format!("{flags:?}"));
        assert!(
            func(&r, "f").assumes.iter().any(|a| a == GCC_ALIASING),
            "{flags:?}\n{}",
            describe(&r)
        );
    }
    let obj = compile(&src, "Os-g", &["-Os", "-g"]).unwrap();
    let recorded = |f: &dyn Fn(&str) -> String| check_as(with_producers(load(&obj), f), &src, |_| {}).unwrap().0;
    // (GCC's producer: "GNU C17 16.2.1 20260926 -mcpu=cortex-m4 -mthumb ... -g -Os".)
    let r = recorded(&|p| p.replace(" -Os", " -O1"));
    expect_not_sure(&r, &["f"], "-O1 recorded");
    let r = recorded(&|p| p.replace(" -Os", " -Og"));
    expect_not_sure(&r, &["f"], "-Og recorded");
    let r = recorded(&|p| p.replace(" -Os", ""));
    expect_not_sure(&r, &["f"], "no -O recorded");
    let r = recorded(&|p| {
        if p.starts_with("GNU C") {
            format!("{p} -fno-strict-aliasing")
        } else {
            p.to_string()
        }
    });
    expect(&r, &["f"], false, "-fno-strict-aliasing recorded");
    let r = recorded(&|p| {
        if p.starts_with("GNU C") {
            format!("{p} -fstrict-aliasing -fno-strict-aliasing")
        } else {
            p.to_string()
        }
    });
    expect(
        &r,
        &["f"],
        false,
        "-fstrict-aliasing then -fno-strict-aliasing recorded",
    );
    let r = recorded(&|p| match p.split_once(" -") {
        Some((_, rest)) if p.starts_with("GNU C") => format!("clang version 18.1.8 -{rest}"),
        _ => p.to_string(),
    });
    assert_ne!(func(&r, "f").status, Status::Proved, "clang recorded\n{}", describe(&r));
    // No records: cverif's command line.
    let bare = compile(&src, "Os-g0", &["-Os", "-g0", "-fno-ident"]).unwrap();
    let given = |options: &str, compiler: Option<&str>| {
        let options: Vec<String> = options.split_whitespace().map(String::from).collect();
        let compiler = compiler.and_then(cverif::c::target::Compiler::parse);
        check_as(load(&bare), &src, move |c| {
            c.command_line = Some(options);
            c.compiler = compiler;
        })
        .unwrap()
        .0
    };
    let r = given("-Os", Some("gcc-13.3.1"));
    expect(&r, &["f"], true, "--compiler gcc --options -Os");
    assert!(
        func(&r, "f").assumes.iter().any(|a| a == GCC_ALIASING),
        "{}",
        describe(&r)
    );
    expect_not_sure(
        &given("-O1", Some("gcc-13.3.1")),
        &["f"],
        "--compiler gcc --options -O1",
    );
    expect_not_sure(&given("-Os", None), &["f"], "--options -Os, no compiler");
    expect_not_sure(
        &given("-Os", Some("clang-18.1.8")),
        &["f"],
        "--compiler clang --options -Os",
    );
    // A compilation database entry that says otherwise than the records.
    let (r, notes) = check_as(load(&obj), &src, {
        let src = src.clone();
        move |c| {
            let mut unit = cverif::c::UnitOptions::default();
            unit.command_line = Some(vec!["arm-none-eabi-gcc".into(), "-O1".into(), "-c".into()]);
            c.per_file.push((src, unit));
        }
    })
    .unwrap();
    expect(&r, &["f"], true, "the records over a compilation database");
    assert!(
        notes
            .iter()
            .any(|n| n.contains("compilation database") && n.contains("the record is taken")),
        "{notes:?}"
    );
}

/// Issue #224. GCC loads the second element of p before storing the first
/// element of x. Its rule permits x == p and excludes a partial overlap.
/// Without debug records the unit's own GCC command establishes the rule,
/// or a sole GCC in the image supplies a named assumption.
#[test]
fn gcc_strict_aliasing_without_debug_records() {
    use cverif::c::ccdb;
    use cverif::verify::{ASSUMED_COMPILER, GCC_ALIASING};

    let src = write(
        "sub2.c",
        r#"
typedef struct { unsigned val[3]; } bn;
void sub2(bn *x, const bn *p, unsigned c) {
    x->val[0] -= p->val[0] * c;
    x->val[1] -= p->val[1] * c;
}
"#,
    );
    // arm-none-eabi-gcc 10.2.1 -mcpu=cortex-m4 -mthumb -O3
    let image = |mutant: bool, comment: Option<&str>| {
        let mut words: [u16; 13] = [
            0xb410, 0xe9d1, 0x3400, 0x6801, 0xfb03, 0x1312, 0x6841, 0x6003, 0xfb04, 0x1212, 0x6042, 0xbc10, 0x4770,
        ];
        if mutant {
            words[10] = 0x6002; // store the second result over the first
        }
        let binary: Vec<u8> = words.into_iter().flat_map(u16::to_le_bytes).collect();
        let mut image = Image::from_raw(&binary, 0x8000, "00008000 0000001a T sub2\n").unwrap();
        image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
        image.comment = comment.map(String::from);
        image
    };
    let run = |image: Image, options: &str, command: Option<&str>| {
        let options = (!options.is_empty()).then(|| ccdb::split_command(options));
        let file = src.clone();
        let unit = command.map(|cl| ccdb::unit_options(&ccdb::split_command(cl), src.parent().unwrap()).unwrap());
        check_as(image, &src, move |c| {
            c.command_line = options;
            if let Some(unit) = unit {
                c.per_file.push((file, unit));
            }
        })
        .unwrap()
        .0
    };
    let gcc = Some("GCC: (GNU Arm Embedded Toolchain 10-2020-q4-major) 10.2.1 20201103 (release)");
    let db = Some("arm-none-eabi-gcc -O3 -c sub2.c");
    for (comment, options, command) in [
        (gcc, "-O3", None),
        (gcc, "", db),
        (None, "-O1", db),
        (None, "", Some("ccache arm-none-eabi-gcc -O3 -c sub2.c")),
        (
            None,
            "-O1",
            Some("/bin/arm-none-eabi-gcc-10 -O1 -fstrict-aliasing -c sub2.c"),
        ),
    ] {
        let r = run(image(false, comment), options, command);
        expect(&r, &["sub2"], true, "GCC with strict aliasing");
        let a = &func(&r, "sub2").assumes;
        assert!(a.iter().any(|s| s == GCC_ALIASING), "{}", describe(&r));
        assert_eq!(
            a.iter().any(|s| s.ends_with(ASSUMED_COMPILER)),
            comment.is_some(),
            "{a:?}"
        );
        let bad = run(image(true, comment), options, command);
        expect(&bad, &["sub2"], false, "wrong destination");
    }
    for (options, command) in [
        ("-O3 -fno-strict-aliasing", None),
        ("-O3", Some("gcc -O3 -fstrict-aliasing -fno-strict-aliasing -c sub2.c")),
    ] {
        let r = run(image(false, gcc), options, command);
        assert_eq!(r.aliasing, "off");
        expect(&r, &["sub2"], false, "explicit -fno-strict-aliasing");
    }
    for (comment, command) in [
        (gcc, Some("arm-none-eabi-gcc -O3 -O1 -c sub2.c")),
        (gcc, Some("clang-18 -O3 -c sub2.c")),
        (None, Some("cc -O3 -c sub2.c")),
        (None, Some("cc -I/tools/gcc -O3 -c sub2.c")),
        (None, None),
        (Some("GCC: (GNU) 10.2.1; clang version 18.1.8"), None),
    ] {
        let r = run(image(false, comment), "-O3", command);
        assert_ne!(
            func(&r, "sub2").status,
            Status::Proved,
            "{comment:?} {command:?}\n{}",
            describe(&r)
        );
    }
}

/// A function may have options of its own, which GCC records nowhere: `optimize("O1")`
/// builds it without strict aliasing whatever the unit's `-Os`, and so may `#pragma GCC
/// optimize` or its `_Pragma` form.  In a unit whose source has one, the unit's options are
/// not taken to be each function's: the code GCC's rule would allow (built from the same
/// file without it, `-DBUILT`, which GCC does not record) is not_sure there, never proved.
#[test]
fn function_options_keep_gcc_strict_aliasing_out() {
    for (tag, own) in [
        ("attr", "#ifndef BUILT\n__attribute__((optimize(\"O1\")))\n#endif\n"),
        ("pragma", "#ifndef BUILT\n#pragma GCC optimize (\"O1\")\n#endif\n"),
        (
            "_pragma",
            "#ifndef BUILT\n_Pragma(\"GCC optimize (\\\"O1\\\")\")\n#endif\n",
        ),
    ] {
        let text = STRUCTS.replace("int f(", &format!("{own}int f("));
        let src = write(&format!("structs-{tag}.c"), &text);
        let Some(obj) = compile(&src, tag, &["-Os", "-g", "-DBUILT"]) else {
            return;
        };
        let r = check(&obj, &src, None).unwrap();
        expect_not_sure(&r, &["f"], tag);
    }
}

/// Issue #190: `#pragma GCC optimize("no-stack-protector")` (Trezor's `systask.c` has it
/// above its exception handlers) names the stack protector only, which GCC changes for the
/// functions that follow and nothing else: they keep the unit's `-Os`, strict aliasing
/// included (GCC folds the load of `f` with the pragma as without).  The unit's options
/// are then each function's, and GCC's rule proves `f`, the result naming it.  Mutants: a
/// binary that returns another value is a mismatch; and a pragma with an operand that sets
/// a level beside it, in the same list or the same string, still keeps
/// GCC's rule out (the code built without the pragma, `-DBUILT`, is not_sure, never proved).
/// `push_options` before the pragma and `pop_options` after it change neither (#262).
/// One that names `no-strict-aliasing` beside it has GCC build the functions after it
/// without the rule, and they are held to none: the code built without the pragma, which
/// folds the load, is then a difference.
#[test]
fn a_stack_protector_pragma_leaves_the_units_options_each_functions() {
    use cverif::verify::GCC_ALIASING;
    let wrong = "#ifdef WRONG\n  return s->a + 1;\n#else\n  return s->a;\n#endif\n";
    let body = STRUCTS.replace("  return s->a;\n", wrong);
    assert_ne!(body, STRUCTS);
    for (tag, own) in [
        ("pragma", "#pragma GCC optimize (\"no-stack-protector\")\n"),
        ("bare", "#pragma GCC optimize \"no-stack-protector\"\n"),
        ("_pragma", "_Pragma(\"GCC optimize (\\\"no-stack-protector\\\")\")\n"),
        (
            "list",
            "#pragma GCC optimize (\"stack-protector-strong\", \"-fno-stack-protector\")\n",
        ),
        (
            "string",
            "#pragma GCC optimize (\"stack-protector-all,no-stack-protector\")\n",
        ),
        // (Saved before and restored after: neither sets an option, #262.)
        (
            "pop",
            "#pragma GCC push_options\n#pragma GCC optimize (\"no-stack-protector\")\n#pragma GCC pop_options\n",
        ),
    ] {
        let src = write(&format!("structs-ssp-{tag}.c"), &format!("{own}{body}"));
        let Some(obj) = compile(&src, &format!("ssp-{tag}"), &["-Os", "-g"]) else {
            return;
        };
        let r = check(&obj, &src, None).unwrap();
        expect(&r, &["f"], true, tag);
        assert!(
            func(&r, "f").assumes.iter().any(|a| a == GCC_ALIASING),
            "{tag}\n{}",
            describe(&r)
        );
        let obj = compile(&src, &format!("ssp-{tag}-wrong"), &["-Os", "-g", "-DWRONG"]).unwrap();
        expect(&check(&obj, &src, None).unwrap(), &["f"], false, tag);
    }
    for (tag, own) in [
        ("list", "#pragma GCC optimize (\"no-stack-protector\", \"O1\")\n"),
        ("string", "#pragma GCC optimize (\"no-stack-protector,O1\")\n"),
        ("number", "#pragma GCC optimize (\"no-stack-protector\", 1)\n"),
        (
            "_pragma",
            "_Pragma(\"GCC optimize (\\\"no-stack-protector\\\", \\\"O1\\\")\")\n",
        ),
        (
            "pop",
            "#pragma GCC push_options\n#pragma GCC optimize (\"no-stack-protector\", \"O1\")\n#pragma GCC pop_options\n",
        ),
    ] {
        let own = format!("#ifndef BUILT\n{own}#endif\n");
        let src = write(&format!("structs-ssp-mixed-{tag}.c"), &format!("{own}{body}"));
        let obj = compile(&src, &format!("ssp-mixed-{tag}"), &["-Os", "-g", "-DBUILT"]).unwrap();
        let r = check(&obj, &src, None).unwrap();
        expect_not_sure(&r, &["f"], &format!("mixed {tag}"));
    }
    for (tag, own) in [
        (
            "list",
            "#pragma GCC optimize (\"no-stack-protector\", \"no-strict-aliasing\")\n",
        ),
        (
            "string",
            "#pragma GCC optimize (\"no-stack-protector,-fno-strict-aliasing\")\n",
        ),
    ] {
        let own = format!("#ifndef BUILT\n{own}#endif\n");
        let src = write(&format!("structs-ssp-untyped-{tag}.c"), &format!("{own}{body}"));
        let obj = compile(&src, &format!("ssp-untyped-{tag}"), &["-Os", "-g", "-DBUILT"]).unwrap();
        let r = check(&obj, &src, None).unwrap();
        expect(&r, &["f"], false, &format!("untyped {tag}"));
    }
}

/// Issue #190's follow-up: the attribute form, `__attribute__((optimize("no-stack-protector")))`
/// on a function, was refused by the parser.  Like the pragma it names the stack protector
/// only: GCC builds the function with the unit's other options (it folds the load of `f`
/// with the attribute as without), and clang ignores the attribute.  With operands that
/// are string literals naming the stack protector the unit's options stay each function's,
/// and GCC's rule proves `f`.  Mutants: a binary that returns another value is a mismatch;
/// a level or a number beside the operand keeps GCC's rule out (the code built without the
/// attribute, `-DBUILT`, is not_sure, never proved); `no-strict-aliasing` beside it has GCC
/// build the function without the rule, and it is held to none (that code, which folds
/// the load, is then a difference); another option, in the list or in the same string, is
/// refused as before.
#[test]
fn a_stack_protector_attribute_leaves_the_units_options_each_functions() {
    use cverif::verify::GCC_ALIASING;
    let wrong = "#ifdef WRONG\n  return s->a + 1;\n#else\n  return s->a;\n#endif\n";
    let body = STRUCTS.replace("  return s->a;\n", wrong);
    assert_ne!(body, STRUCTS);
    let on = |own: &str| body.replace("int f(", &format!("{own}int f("));
    for (tag, own) in [
        ("attr", "__attribute__((optimize(\"no-stack-protector\")))\n"),
        ("f", "__attribute__((optimize(\"-fno-stack-protector\")))\n"),
        ("spelled", "__attribute__((__optimize__(\"no-stack-protector\")))\n"),
        ("c23", "[[gnu::optimize(\"no-stack-protector\")]]\n"),
        (
            "among",
            "__attribute__((noinline, optimize(\"stack-protector-strong\", \"no-stack-protector\")))\n",
        ),
        (
            "string",
            "__attribute__((optimize(\"stack-protector-all,no-stack-protector\")))\n",
        ),
        (
            "macro",
            "#define QUIET __attribute__((optimize(\"no-stack-protector\")))\nQUIET\n",
        ),
        (
            "two",
            "__attribute__((optimize(\"no-stack-protector\"))) __attribute__((optimize(\"stack-protector\")))\n",
        ),
    ] {
        let src = write(&format!("structs-ssp-attr-{tag}.c"), &on(own));
        let Some(obj) = compile(&src, &format!("ssp-attr-{tag}"), &["-Os", "-g"]) else {
            return;
        };
        let r = check(&obj, &src, None).unwrap();
        expect(&r, &["f"], true, tag);
        assert!(
            func(&r, "f").assumes.iter().any(|a| a == GCC_ALIASING),
            "{tag}\n{}",
            describe(&r)
        );
        let obj = compile(&src, &format!("ssp-attr-{tag}-wrong"), &["-Os", "-g", "-DWRONG"]).unwrap();
        expect(&check(&obj, &src, None).unwrap(), &["f"], false, tag);
    }
    for (tag, own) in [
        ("list", "__attribute__((optimize(\"no-stack-protector\", \"O1\")))\n"),
        ("number", "__attribute__((optimize(\"no-stack-protector\", 1)))\n"),
        (
            "two",
            "__attribute__((optimize(\"no-stack-protector\"))) __attribute__((optimize(\"O1\")))\n",
        ),
        (
            "other",
            "__attribute__((optimize(\"no-stack-protector\")))\n#endif\nint g(void);\n\
             #ifndef BUILT\n__attribute__((optimize(\"O1\")))\n",
        ),
    ] {
        let src = write(
            &format!("structs-ssp-attr-mixed-{tag}.c"),
            &on(&format!("#ifndef BUILT\n{own}#endif\n")),
        );
        let obj = compile(&src, &format!("ssp-attr-mixed-{tag}"), &["-Os", "-g", "-DBUILT"]).unwrap();
        let r = check(&obj, &src, None).unwrap();
        expect_not_sure(&r, &["f"], &format!("mixed {tag}"));
    }
    let own = "__attribute__((optimize(\"no-stack-protector\", \"no-strict-aliasing\")))\n";
    let src = write(
        "structs-ssp-attr-untyped.c",
        &on(&format!("#ifndef BUILT\n{own}#endif\n")),
    );
    let obj = compile(&src, "ssp-attr-untyped", &["-Os", "-g", "-DBUILT"]).unwrap();
    expect(&check(&obj, &src, None).unwrap(), &["f"], false, "untyped");
    for (tag, own) in [
        (
            "option",
            "__attribute__((optimize(\"no-stack-protector\", \"wrapv\")))\n",
        ),
        ("string", "__attribute__((optimize(\"no-stack-protector,O1\")))\n"),
        ("joined", "__attribute__((optimize(\"no-stack-protector\" \"-all\")))\n"),
        ("spaced", "__attribute__((optimize(\"no-stack-protector \")))\n"),
        ("prefix", "__attribute__((optimize(\"fno-stack-protector\")))\n"),
    ] {
        let src = write(
            &format!("structs-ssp-attr-refused-{tag}.c"),
            &on(&format!("#ifndef BUILT\n{own}#endif\n")),
        );
        let obj = compile(&src, &format!("ssp-attr-refused-{tag}"), &["-Os", "-g", "-DBUILT"]).unwrap();
        match check(&obj, &src, None) {
            Err(e) => assert!(e.contains("may change what the program means"), "refused {tag}: {e}"),
            Ok(r) => panic!("refused {tag}: the unit was read\n{}", describe(&r)),
        }
    }
}

/// Only an attribute gives a function options of its own: a variable, a parameter or a
/// member called `optimize` (MicroPython's compile.c has a local one) leaves the unit's
/// options each function's, and GCC's rule proves `f`.  Mutants: the attribute reached
/// through a macro, among other attributes, spelled `__optimize__`, or as C23's
/// `[[gnu::optimize]]`, in a unit that also has the identifier, still keep GCC's rule out
/// (the code built without them, `-DBUILT`, is not_sure, never proved).
#[test]
fn an_identifier_called_optimize_is_no_function_option() {
    const PLAIN: &str = "struct O { int optimize; };\n\
        int g(int optimize, struct O *o) { int r = optimize + o->optimize; return r; }\n";
    let text = format!("{PLAIN}{STRUCTS}");
    let src = write("structs-ident.c", &text);
    let Some(obj) = compile(&src, "ident", &["-Os", "-g"]) else {
        return;
    };
    let r = check(&obj, &src, None).unwrap();
    expect(&r, &["f", "g"], true, "an identifier called optimize");
    for (tag, own) in [
        (
            "macro",
            "#define OPT __attribute__((optimize(\"O1\")))\n#ifndef BUILT\nOPT\n#endif\n",
        ),
        (
            "among",
            "#ifndef BUILT\n__attribute__((noinline, __optimize__(\"O1\")))\n#endif\n",
        ),
        ("c23", "#ifndef BUILT\n[[gnu::optimize(\"O1\")]]\n#endif\n"),
    ] {
        let text = format!("{PLAIN}{}", STRUCTS.replace("int f(", &format!("{own}int f(")));
        let src = write(&format!("structs-ident-{tag}.c"), &text);
        let Some(obj) = compile(&src, &format!("ident-{tag}"), &["-Os", "-g", "-DBUILT"]) else {
            return;
        };
        let r = check(&obj, &src, None).unwrap();
        expect_not_sure(&r, &["f"], tag);
    }
}

/// Issue #136: every C unit records its options, two producer strings that differ by one
/// option that decides no predefined macro, and the image also has rustc's units ("clang LLVM
/// (rustc version ...)", DW_LANG_Rust) and the assembler's: the source is read as optimising
/// for size, not as "options not recorded".  C units whose options differ are read each with
/// its own, and the report says so rather than that they are not recorded.
#[test]
fn the_c_units_records_describe_the_build() {
    use cverif::c::target::Target;
    let src = write("structs-units.c", STRUCTS);
    let Some(obj) = compile(&src, "units", &["-Os", "-g"]) else {
        return;
    };
    let mut image = load(&obj);
    let c = image
        .units
        .iter()
        .find(|u| u.producer.starts_with("GNU C"))
        .unwrap()
        .clone();
    let unit = |name: &str, producer: String, language: Option<u16>| {
        let mut u = c.clone();
        (u.name, u.producer, u.language) = (name.to_string(), producer, language);
        u
    };
    image.units.push(unit(
        "lib.rs/@/lib.0",
        "clang LLVM (rustc version 1.96.0-nightly (0123456789 2026-03-01))".into(),
        Some(0x1c),
    ));
    image.units.push(unit("start.S", "GNU AS 2.42".into(), Some(0x8001)));
    image.units.push(unit(
        "zeroed.c",
        format!("{} -ftrivial-auto-var-init=zero", c.producer),
        c.language,
    ));
    let d = Target::for_image(&image).describe();
    assert!(d.contains("optimising for size") && !d.contains("not recorded"), "{d}");
    image
        .units
        .push(unit("fast.c", c.producer.replace(" -Os", " -O2"), c.language));
    let d = Target::for_image(&image).describe();
    assert!(d.contains("options recorded by every unit, not all alike"), "{d}");
    let bare = c.producer.split(" -").next().unwrap().to_string();
    image.units.push(unit("bare.c", bare, c.language));
    let d = Target::for_image(&image).describe();
    assert!(d.contains("options recorded by 3 of 4 units"), "{d}");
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

/// Two anonymous records can have identical names and offsets for every
/// field. Even if they are compatible, a pointer into the nested record
/// cannot be one field off (#137). Force the load order so the test also
/// exercises this rule on compilers that do not reorder these loads.
#[test]
fn gcc_nested_record_access_requires_matching_offsets() {
    let src = write(
        "nested137.c",
        r#"
typedef struct { float x, y, z; } Output;
typedef struct { float x, y, z; } State;
struct Driver { _Bool active; State state; State spare; int n; } g;
int get_state(Output *out) {
    if (!g.active || !out) return 1;
    out->x = g.state.x;
#ifdef PRELOAD
    float z = g.state.z;
    out->y = g.state.y;
    out->z = z;
#else
    out->y = g.state.y;
    out->z = g.state.z;
#endif
    return 0;
}
float replace(State *out) {
    float y = g.spare.y;
    out->y = 1;
#ifdef PRELOAD
    return y;
#else
    return g.spare.y;
#endif
}
"#,
    );
    let Some(obj) = compile(&src, "strict", &["-g", "-Os", "-DPRELOAD"]) else {
        return;
    };
    let r = check(&obj, &src, None).unwrap();
    expect(&r, &["get_state"], true, "GCC strict aliasing");
    assert!(
        func(&r, "get_state")
            .assumes
            .iter()
            .any(|a| a == cverif::verify::GCC_ALIASING)
    );
    // The second compatible member, &g.spare, still exposes the stale read.
    expect(&r, &["replace"], false, "exact overlap");
    let off = with_producers(load(&obj), |p| format!("{p} -fno-strict-aliasing"));
    let r = check_as(off, &src, |_| {}).unwrap().0;
    expect(&r, &["get_state"], false, "strict aliasing disabled");
}

/// A whole structure assigned through a pointer can replace any suitable
/// member, but it cannot straddle the final scalar of the enclosing object.
#[test]
fn record_assignment_and_sibling_scalar_aliases() {
    let src = write(
        "record_copy137.c",
        r#"
typedef struct { unsigned first, second, third; } Part;
typedef struct { Part a, b, c; unsigned count; } Whole;
unsigned copy(Whole *s, Part *out) {
    if (s->count) return 1;
    *out = s->b;
#ifdef PRELOAD
    return 0;
#else
    return s->count;
#endif
}
unsigned replace(Whole *s, Part *out) {
    unsigned saved = s->c.first;
    *out = s->b;
#ifdef PRELOAD
    return saved;
#else
    return s->c.first;
#endif
}
"#,
    );
    let Some(obj) = compile(&src, "copy", &["-g", "-Os", "-DPRELOAD"]) else {
        return;
    };
    let r = check(&obj, &src, None).unwrap();
    expect(&r, &["copy"], true, "GCC strict aliasing");
    // out == &s->c must still be possible.
    expect(&r, &["replace"], false, "overlapping member");
    let off = with_producers(load(&obj), |p| format!("{p} -fno-strict-aliasing"));
    let r = check_as(off, &src, |_| {}).unwrap().0;
    expect(&r, &["copy"], false, "strict aliasing disabled");
}

/// The report says where the reading of the source is from, and says it of the part it is
/// true of (issue #250).  The line ended "(taken from the image's records; -D and -U
/// override)" whatever the reading was: also of a raw image, which records nothing, right
/// after saying that the compiler was `--compiler`'s.  The description names it itself now,
/// in the JSON report as in the text: the image's records, cverif's command line (with the
/// options that said it), or both.
#[test]
fn the_report_says_where_the_reading_is_from() {
    const REMINDER: &str = " (-D and -U override the macros this predefines)";
    let src = write("read_from.c", "unsigned increment(unsigned x) { return x + 1; }\n");
    let json = tmp("read_from.json");
    // (The line of the text report, checked to be the JSON report's description with the
    // reminder of -D and -U after it.)
    let read_as = |image: &Path, args: &[&str]| -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .args(["-j", "1", "--json"])
            .arg(&json)
            .args(args)
            .arg(image)
            .arg(&src)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        assert!(
            stdout
                .lines()
                .any(|l| l.split_whitespace().take(2).eq(["PROVED", "increment"])),
            "{stdout}"
        );
        let line = stdout.lines().find(|l| l.starts_with("source read as:  ")).unwrap();
        let said = line["source read as:  ".len()..].strip_suffix(REMINDER).expect(line);
        let report = std::fs::read_to_string(&json).unwrap();
        // (As the JSON report writes it: the line may name a file, and a path of Windows
        // has backslashes.)
        let quoted = said.replace('\\', "\\\\").replace('"', "\\\"");
        assert!(
            report.contains(&format!("\"source_read_as\": \"{quoted}\"")),
            "{line}\n{report}"
        );
        said.to_string()
    };
    // A raw image: adds r0, #1; bx lr.  Nothing of the reading is the image's.
    let bin = tmp("read_from.bin");
    std::fs::write(&bin, [1u8, 0x30, 0x70, 0x47]).unwrap();
    let symbols = write("read_from.nm", "00000000 00000004 T increment\n");
    let raw = [
        "--cpu",
        "cortex-m3",
        "--base",
        "0",
        "--symbols",
        symbols.to_str().unwrap(),
    ];
    let told = [
        &raw[..],
        &["--compiler", "gcc-16.2.1", "--options", "-Os -ffreestanding"],
    ]
    .concat();
    let said = read_as(&bin, &told);
    assert!(!said.contains("image's records"), "{said}");
    assert!(
        said.starts_with("GCC 16.2.1, v7, optimising for size, ")
            && said.contains(", freestanding (from cverif's command line: --cpu, --compiler, --options), ")
            && said.ends_with(", the compiler of 1 C units: 1 by --compiler"),
        "{said}"
    );
    let said = read_as(&bin, &raw);
    assert!(
        said.starts_with("an unidentified compiler ")
            && said.contains(" (from cverif's command line: --cpu), the compiler of 1 C units: 1 not known ")
            && !said.contains("image's records"),
        "{said}"
    );
    // An object file: its records, and what the command line says besides them.
    let Some(obj) = compile(&src, "read-from", &["-g", "-Os", "-ffreestanding"]) else {
        return;
    };
    let said = read_as(&obj, &[]);
    assert!(
        said.contains(", freestanding (from the image's records), ") && !said.contains("command line"),
        "{said}"
    );
    let said = read_as(&obj, &["--compiler", "gcc-9.2.1", "-std=gnu99"]);
    assert!(
        said.contains(" (from the image's records, and from cverif's command line: --compiler, -std=), "),
        "{said}"
    );
}
