//! Front-end conformance: cverif's reading of C (constant evaluation, type layout, the
//! preprocessor) is compared with what real compilers put into object code, and constructs
//! the front end cannot model must cost only the function that uses them.
//!
//! The tests skip themselves when a compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const GCC: &[&str] = &["arm-none-eabi-gcc", "-mcpu=cortex-m3", "-mthumb"];
const CLANG: &[&str] = &["clang", "--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb"];

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("frontend");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// Compile `src`; None when the compiler is missing.
fn compile(cc: &[&str], src: &Path, tag: &str, extra: &[&str]) -> Option<PathBuf> {
    let obj = tmp(&format!(
        "{}-{}-{tag}.o",
        src.file_stem().unwrap().to_string_lossy(),
        cc[0]
    ));
    let out = cc_cache::output(
        Command::new(cc[0])
            .args(&cc[1..])
            .args(["-ffreestanding", "-w", "-c"])
            .args(extra)
            .arg(src)
            .arg("-o")
            .arg(&obj),
    );
    match out {
        Err(_) => {
            eprintln!("skipping: {} not installed", cc[0]);
            None
        }
        Ok(o) => {
            assert!(
                o.status.success(),
                "{} failed: {}",
                cc[0],
                String::from_utf8_lossy(&o.stderr)
            );
            Some(obj)
        }
    }
}

fn check(obj: &Path, srcs: &[PathBuf], copts: cverif::c::Options) -> Report {
    check_image(Image::from_elf(&minilib::read(obj)).expect("load ELF"), srcs, copts)
}

/// `check` of an image already loaded (whose records a test may have changed).
fn check_image(image: Image, srcs: &[PathBuf], copts: cverif::c::Options) -> Report {
    let srcs = srcs.to_vec();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            // The enum ABI comes from the binary's build attributes, and the compiler's
            // predefined macros from its records, as in the CLI.
            let copts = {
                let mut built = copts.with_target(&image);
                built.short_enums = image.short_enums;
                built
            };
            let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
            let opts = {
                let mut built = Options::default();
                built.work_limit = 30_000;
                built.time_limit = Duration::from_secs(900);
                built
            };
            // (The results of the library routines linked in, see `support/minilib.rs`, are what
            // the results that rest on them name, in `modulo`.)
            let mut r = verify(&prog, &image, &opts);
            r.funcs.retain(|f| f.library.is_none());
            r
        })
        .unwrap()
        .join()
        .unwrap()
}

fn describe(r: &Report) -> String {
    let mut s = String::new();
    for f in &r.funcs {
        if f.status != Status::Proved {
            s.push_str(&format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()));
        }
    }
    for d in &r.data_issues {
        s.push_str(&format!("  DATA {d}\n"));
    }
    s
}

fn all_proved(r: &Report, ctx: &str) {
    assert!(!r.funcs.is_empty(), "{ctx}: nothing verified");
    assert!(
        r.funcs.iter().all(|f| f.status == Status::Proved) && r.data_issues.is_empty(),
        "{ctx}: cverif and the compiler disagree\n{}",
        describe(r)
    );
}

/// sizeof, _Alignof, offsetof, bit-field layout, promotions, literal types, enum sizes,
/// wide characters: whatever the compiler folded into the code, cverif computes the same.
#[test]
fn constants_agree_with_compilers() {
    let src = corpus("fe_consts.c");
    for cc in [GCC, CLANG] {
        // Each compiler's default enum ABI and both explicit choices.
        for (tag, extra) in [
            ("default", &[][..]),
            ("short", &["-fshort-enums"][..]),
            ("int", &["-fno-short-enums"][..]),
        ] {
            for level in ["-O0", "-O2"] {
                let mut flags = extra.to_vec();
                flags.push(level);
                let Some(obj) = compile(cc, &src, &format!("{tag}{level}"), &flags) else {
                    return;
                };
                let r = check(&obj, std::slice::from_ref(&src), Default::default());
                all_proved(&r, &format!("fe_consts.c {} {tag} {level}", cc[0]));
            }
        }
    }
}

/// The enum ABI is read from the binary: the same source gives different sizes.
#[test]
fn enum_abi_follows_the_binary() {
    let src = corpus("fe_consts.c");
    let (Some(short), Some(int)) = (
        compile(GCC, &src, "abi-short", &["-fshort-enums", "-O1"]),
        compile(GCC, &src, "abi-int", &["-fno-short-enums", "-O1"]),
    ) else {
        return;
    };
    let img = |p: &Path| Image::from_elf(&minilib::read(p)).unwrap();
    assert_eq!(img(&short).short_enums, Some(true));
    assert_eq!(img(&int).short_enums, Some(false));
    // Reading the source with the wrong ABI must be noticed, not silently accepted.
    let image = img(&int);
    let wrong = {
        let mut built = cverif::c::Options::default();
        built.short_enums = Some(true);
        built
    };
    let prog = cverif::c::parse_files(std::slice::from_ref(&src), &wrong).unwrap();
    let opts = {
        let mut built = Options::default();
        built.only = vec!["en_sizes".into()];
        built
    };
    let mut r = verify(&prog, &image, &opts);
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    r.funcs.retain(|f| f.library.is_none());
    assert!(r.has_mismatch(), "{}", describe(&r));
}

/// #include_next, __has_include, __COUNTER__, _Pragma, variadic macros (GNU and C23 forms),
/// digraphs, #line, -U and -include.  (`__has_include` of a header cverif does not find, and
/// whether the compiler has `__has_include` at all, are not_sure: the function that depends
/// on them is not proved, whichever binary.)
#[test]
fn preprocessor_agrees_with_compilers() {
    let src = corpus("fe_preproc.c");
    let (a, b, forced) = (corpus("fe_inc_a"), corpus("fe_inc_b"), corpus("fe_forced.h"));
    let flags: Vec<String> = vec![
        format!("-I{}", a.display()),
        format!("-I{}", b.display()),
        "-include".into(),
        forced.display().to_string(),
        "-DFE_DROP=1".into(),
        "-UFE_DROP".into(),
        "-DFE_KEEP=5".into(),
        "-O1".into(),
    ];
    let flags: Vec<&str> = flags.iter().map(|s| s.as_str()).collect();
    for cc in [GCC, CLANG] {
        let Some(obj) = compile(cc, &src, "pp", &flags) else {
            return;
        };
        let copts = {
            let mut built = cverif::c::Options::default();
            built.include_dirs = vec![a.clone(), b.clone()];
            built.defines = vec![("FE_DROP".into(), "1".into()), ("FE_KEEP".into(), "5".into())];
            built.undefines = vec!["FE_DROP".into()];
            built.forced_includes = vec![forced.clone()];
            built
        };
        let r = check(&obj, std::slice::from_ref(&src), copts);
        assert!(!r.funcs.is_empty() && r.data_issues.is_empty(), "{}", describe(&r));
        for f in &r.funcs {
            if &*f.name == "has_include" {
                assert!(
                    matches!(&f.status, Status::Inconclusive(w) if w.contains("not_sure")),
                    "fe_preproc.c {}\n{}",
                    cc[0],
                    describe(&r)
                );
            } else {
                assert_eq!(f.status, Status::Proved, "fe_preproc.c {}\n{}", cc[0], describe(&r));
            }
        }
    }
}

/// A construct the front end cannot model makes that function unsupported, with a reason
/// naming the construct and its place.  Everything else is still verified, its callers
/// included as long as the binary really calls it.
#[test]
fn unsupported_constructs_are_local() {
    let src = corpus("fe_unsupported.c");
    let Some(obj) = compile(GCC, &src, "u", &["-Os"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    let expect: &[(&str, Option<&str>)] = &[
        ("before_unsupported", None),
        ("vla_sum", Some("more than one variable bound is not modelled")),
        ("asm_nop", None),
        ("asm_sp", Some("uses sp, lr or pc")),
        ("asm_after", None),
        ("computed_goto", Some("computed goto")),
        // (A statement expression with a loop inside is modelled since issue #92.)
        ("stmt_expr_loop", None),
        ("use_alloca", Some("alloca: an alignment above 8 bytes is not modelled")),
        // The call is compared as a call: the callee's body does not matter to the caller.
        ("calls_vla", None),
        ("after_unsupported", None),
    ];
    assert_eq!(r.funcs.len(), expect.len(), "{}", describe(&r));
    for (name, why) in expect {
        let f = r
            .funcs
            .iter()
            .find(|f| f.name == *name)
            .unwrap_or_else(|| panic!("{name} missing"));
        match why {
            None => assert_eq!(f.status, Status::Proved, "{name}"),
            Some(w) => {
                let Status::Unsupported(detail) = &f.status else {
                    panic!("{name}: {:?}", f.status);
                };
                assert!(detail.contains(w), "{name}: {detail}");
                assert!(detail.contains("fe_unsupported.c:"), "{name}: no location in {detail}");
            }
        }
    }
    assert!(!r.has_mismatch());
}

/// Parse errors outside function bodies name the file, the line and the offending token.
#[test]
fn parse_errors_are_located() {
    let cases: &[(&str, u32, &str)] = &[
        (
            "int ok(void) { return 1; }\nint bad(int x) { return x; }\nint 5x;\n",
            3,
            "5x",
        ),
        ("typedef int t;\nstruct s { int a; ]; };\n", 2, "]"),
        ("int a;\n\n#include \"no_such_file_here.h\"\n", 3, "no_such_file_here.h"),
        (
            "#if 1\nint a;\n#else\n#error unreachable\n#endif\n#error reached on purpose\n",
            6,
            "reached on purpose",
        ),
        ("int f(void);\nint g(void) = 3;\n", 2, "="),
    ];
    for (i, (text, line, token)) in cases.iter().enumerate() {
        let path = tmp(&format!("err{i}.c"));
        std::fs::write(&path, text).unwrap();
        let Err(e) = cverif::c::parse_files(std::slice::from_ref(&path), &Default::default()) else {
            panic!("accepted: {text}");
        };
        assert!(e.contains(&format!("err{i}.c:{line}:")), "case {i}: {e}");
        assert!(e.contains(token), "case {i}: {e} does not name {token}");
    }
    // An error inside a body does not stop the file: the function is marked instead.
    let path = tmp("err_body.c");
    std::fs::write(
        &path,
        "int a(void) { return 1; }\nint b(void) { return 1 +; }\nint c(void) { return 3; }\n",
    )
    .unwrap();
    let prog = cverif::c::parse_files(std::slice::from_ref(&path), &Default::default()).unwrap();
    let f = |n: &str| prog.funcs.iter().find(|f| &*f.name == n).unwrap();
    assert!(f("a").unsupported.is_none() && f("c").unsupported.is_none());
    let why = f("b").unsupported.as_ref().unwrap();
    assert!(why.contains("err_body.c:2") && why.contains("';'"), "{why}");
}

/// Source files are separate translation units: file-scope statics, typedefs, tags and
/// macros of one do not leak into the next, and same-named statics are told apart.
#[test]
fn translation_units_are_independent() {
    let a = tmp("tu_a.c");
    let b = tmp("tu_b.c");
    std::fs::write(
        &a,
        "#define SCALE 3\ntypedef unsigned short width_t;\nstruct item { int v; };\nstatic int table[] = {1, 2, 3};\n\
         void set_a(int v) { table[1] = v; }\nstatic int helper(int x) { return x * SCALE + table[1]; }\nint from_a(int x) { return helper(x) + (int)sizeof(width_t) + (int)sizeof(struct item); }\n",
    )
    .unwrap();
    std::fs::write(
        &b,
        "#ifdef SCALE\n#error macro leaked between files\n#endif\ntypedef unsigned char width_t;\nstruct item { char v[9]; };\n\
         static int table[] = {7, 8, 9, 10};\nvoid set_b(int v) { table[3] = v; }\nstatic int helper(int x) { return x - table[3]; }\n\
         int from_b(int x) { return helper(x) + (int)sizeof(width_t) + (int)sizeof(struct item); }\n",
    )
    .unwrap();
    let prog = cverif::c::parse_files(&[a.clone(), b.clone()], &Default::default()).expect("both files parse");
    assert_eq!(prog.funcs.iter().filter(|f| &*f.name == "helper").count(), 2);
    // Both objects combined into one relocatable file, as a static library member would be.
    let (Some(oa), Some(ob)) = (
        compile(GCC, &a, "tu", &["-O1", "-fno-inline"]),
        compile(GCC, &b, "tu", &["-O1", "-fno-inline"]),
    ) else {
        return;
    };
    let both = tmp("tu_both.o");
    let out = Command::new(GCC[0])
        .args(["-r", "-nostdlib", "-o"])
        .arg(&both)
        .arg(&oa)
        .arg(&ob)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let r = check(&both, &[a.clone(), b.clone()], Default::default());
    for func in ["from_a", "from_b"] {
        let f = r
            .funcs
            .iter()
            .find(|f| f.name == func)
            .unwrap_or_else(|| panic!("{func} missing\n{}", describe(&r)));
        assert_eq!(f.status, Status::Proved, "{}", describe(&r));
    }
    assert!(!r.has_mismatch(), "{}", describe(&r));
}

// ----- what vendor firmware needed (Trezor One and Trezor core) -----------------------------

/// Write `text` to a fresh file under the test directory.
fn write(name: &str, text: &str) -> PathBuf {
    let p = tmp(name);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(&p, text).unwrap();
    p
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} missing\n{}", describe(r)))
        .status
}

/// Explicit memory built-ins have their own prototypes in freestanding C (#167).
#[test]
fn freestanding_memory_builtins() {
    let text = r#"
        void copy_word(unsigned *dst, const unsigned *src) {
            __builtin_memcpy(dst, src, sizeof *dst);
        }
        void clear_word(unsigned *dst) {
            __builtin_memset(dst, 0, sizeof *dst);
        }
        void *move_word(unsigned *dst, const unsigned *memmove) {
            return __builtin_memmove(dst, memmove, sizeof *dst);
        }
    "#;
    let src = write("fw_memory_builtins.c", text);
    let changed = write(
        "fw_memory_builtins_changed.c",
        &text.replace("src, sizeof *dst", "src, 3").replace("dst, 0,", "dst, 1,"),
    );
    for cc in [GCC, CLANG] {
        let Some(obj) = compile(cc, &src, "os", &["-Os"]) else {
            continue;
        };
        for hosted in [None, Some(false)] {
            let mut opts = cverif::c::Options::default();
            opts.hosted = hosted;
            let r = check(&obj, std::slice::from_ref(&src), opts.clone());
            all_proved(&r, cc[0]);
            let r = check(&obj, std::slice::from_ref(&changed), opts);
            for f in ["copy_word", "clear_word"] {
                assert!(
                    matches!(status(&r, f), Status::Mismatch(_)),
                    "{f} {}\n{}",
                    cc[0],
                    describe(&r)
                );
            }
            assert_eq!(status(&r, "move_word"), &Status::Proved, "{}", describe(&r));
        }
    }
}

/// An empty declaration inside a structure (`;;`, a macro ending in `;` used as `M(x);`),
/// as in Trezor One's `config.h`: GCC accepts it, and so the layout must be GCC's.
#[test]
fn empty_declarations_in_structures() {
    let src = write(
        "fw_empty_decl.c",
        "#define BYTES(name, n) unsigned char name[n];\n\
         struct cfg { int a;; BYTES(key, 3); BYTES(pin, 5); ; short tail; };\n;\n\
         int cfg_size(void) { return (int)sizeof(struct cfg) * 100 + (int)__builtin_offsetof(struct cfg, tail); }\n\
         int cfg_pin(struct cfg *c) { return c->pin[4] + c->tail; }\n",
    );
    let Some(obj) = compile(GCC, &src, "e", &["-O1"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    all_proved(&r, "fw_empty_decl.c");
}

/// A character that is no C token (`@`) or a lone quote in a skipped conditional group, as
/// in CMSIS's `cmsis_compiler.h` (`#define __PACKED @packed` for another compiler): skipped
/// groups are only scanned for directives.  One that is not skipped is still an error.
#[test]
fn stray_characters_in_skipped_groups() {
    let src = write(
        "fw_stray.c",
        "#if defined(__CSMC__)\n#define __PACKED @packed\n#define __ASM _asm\n#else\n#define __PACKED __attribute__((packed))\n#endif\n\
         #if 0\nThis isn't C: `quotes' and \\ and @ and $ are fine here.\n#endif\n\
         #define UNUSED_MACRO @far\n\
         struct __PACKED p { char c; int i; };\n\
         int psize(void) { return sizeof(struct p); }\n",
    );
    let Some(obj) = compile(GCC, &src, "s", &["-O1"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    all_proved(&r, "fw_stray.c");
    let bad = write("fw_stray_bad.c", "int f(void) { return 1 @ 2; }\n");
    let Err(e) = cverif::c::parse_files(std::slice::from_ref(&bad), &Default::default()) else {
        panic!("a stray '@' in the program was accepted");
    };
    assert!(e.contains("fw_stray_bad.c:1") && e.contains("stray '@'"), "{e}");
}

/// An enumeration with a fixed underlying type (C23, a GNU extension before), as in Trezor
/// core's `error_handling.h`: the enumeration and its constants have that type.
#[test]
fn enumerations_with_a_fixed_underlying_type() {
    let src = write(
        "fw_enum_fixed.c",
        "#include <stdint.h>\n\
         typedef enum : int32_t { E_OK = 0, E_FAIL = -1, E_BIG = 0x7fffffff } err_t;\n\
         enum small : uint8_t { S_A = 200, S_B };\n\
         enum wide : uint32_t { W_TOP = 0xffffffffu };\n\
         enum huge : unsigned long long { H = 0x100000000ULL };\n\
         enum opaque : uint16_t;\n\
         struct bits { enum small s : 8; enum opaque o; };\n\
         int sizes(void) { return sizeof(err_t) * 1000 + sizeof(enum small) * 100 + sizeof(struct bits) * 10 + sizeof(enum opaque); }\n\
         int is_fail(err_t e) { return e == E_FAIL; }\n\
         int below_top(int x) { return x < W_TOP; }\n\
         unsigned long long huge(void) { return H + S_B; }\n\
         enum small next(enum small s) { return (enum small)(s + 1); }\n",
    );
    let Some(obj) = compile(GCC, &src, "f", &["-O1", "-std=gnu11"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    all_proved(&r, "fw_enum_fixed.c");
}

/// An enumeration with a value that doesn't fit 32 bits is a 64-bit type in GCC (Trezor
/// core's `bootargs.h`: `BOOT_COMMAND_POWER_OFF = 0x24EEE8828`): stored with `strd`, passed
/// in `r0:r1`.  Once complete, its constants all have the enumeration's type (C23's rule,
/// which GCC 13 and later and clang apply in every mode).  A binary that
/// keeps only the low word is a mismatch.
#[test]
fn enumerations_wider_than_int() {
    let text = "typedef enum { BOOT_NONE = 0, BOOT_STOP = 0x0FC35A96, BOOT_OFF = 0x24EEE8828 } boot_command_t;\n\
         boot_command_t g_cmd;\n\
         void set_cmd(boot_command_t c) { g_cmd = c; }\n\
         boot_command_t get_cmd(void) { return g_cmd; }\n\
         int is_off(void) { return g_cmd == BOOT_OFF; }\n\
         int sizes(void) { return sizeof(boot_command_t) * 100 + sizeof(BOOT_OFF) * 10 + sizeof(BOOT_STOP); }\n\
         enum neg { N_LO = -1, N_HI = 0x100000000 };\n\
         long long neg_lo(void) { return N_LO * 10 + (sizeof(enum neg) == 8); }\n\
         long long neg_hi(void) { return N_HI; }\n\
         enum top { T_ONE = 1, T_TOP = 0x80000000, T_IN = (T_ONE - 2 < 0) + sizeof(T_TOP) * 2 };\n\
         int top_positive(void) { return (T_TOP > 0) + (T_ONE - 2 < 0) * 2 + T_IN * 4; }\n\
         long long top(void) { return T_TOP; }\n";
    let src = write("fw_enum_wide.c", text);
    for (tag, extra) in [("i", &["-O1"][..]), ("s", &["-O1", "-fshort-enums"][..])] {
        let Some(obj) = compile(GCC, &src, tag, extra) else {
            return;
        };
        let r = check(&obj, std::slice::from_ref(&src), Default::default());
        all_proved(&r, &format!("fw_enum_wide.c {tag}"));
    }
    // A 32-bit reading of the command: noticed.
    let low = write(
        "fw_enum_wide_low.c",
        "unsigned long long g_cmd;\n\
         void set_cmd(unsigned long long c) { g_cmd = (unsigned)c; }\n\
         unsigned long long get_cmd(void) { return (unsigned)g_cmd; }\n\
         int top_positive(void) { return 0; }\n",
    );
    let Some(obj) = compile(GCC, &low, "l", &["-O1"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    for f in ["set_cmd", "get_cmd", "top_positive"] {
        assert!(matches!(status(&r, f), Status::Mismatch(_)), "{f}\n{}", describe(&r));
    }
}

/// Initializers GCC folds as constants (OneKey's `mipi_lcd.c`, `usbd_msc_storage.c`, issue
/// #27): a member of a `const` object with a constant initializer (also one declared `extern`
/// first, read in a writable object's initializer) and a subscripted string literal.  The
/// values are compared with the binary's data: other values are differences.  A read of an
/// object that is not `const` is still no constant.
#[test]
fn initializers_folded_from_const_objects() {
    let text = "#ifndef MUTANT\n#define MUTANT 0\n#endif\n\
         typedef struct { unsigned short hres, vres; } lcd_params_t;\n\
         static const lcd_params_t lcd_params = { 480, 800 };\n\
         struct win { unsigned short start_x, end_x, end_y; };\n\
         const struct win full = { .start_x = 0, .end_x = lcd_params.hres - 1 + MUTANT, .end_y = lcd_params.vres - 1 };\n\
         #define STR_(x) #x\n#define TO_STR(x) STR_(x)\n#define VER 7\n\
         const char ver_char[2] = { (TO_STR(VER))[MUTANT], 0 };\n\
         const unsigned char second = \"xyz\"[1];\n\
         static const int tbl[] = { 10, 20, 30 };\n\
         const int pick = tbl[2 - MUTANT] * 2;\n\
         static const double scale = 1.5;\n\
         const float half = scale / 3;\n\
         int width(void) { return full.end_x; }\n\
         typedef struct { unsigned hres, vres; } dp_t;\n\
         extern const dp_t dp;\n\
         const dp_t dp = { .hres = 320, .vres = 240 };\n\
         static struct win win2 = { .end_x = dp.hres - 1, .end_y = dp.vres - 1 + MUTANT };\n\
         struct win *win2_at(void) { return &win2; }\n\
         #define TO_CHAR(x) (TO_STR(x))[0]\n\
         signed char inquiry[] = { 0x02, (36 - 5), 'O', TO_CHAR(VER), '.', TO_CHAR(MUTANT) };\n";
    let src = write("fw_const_fold.c", text);
    let Some(obj) = compile(GCC, &src, "c", &["-O1"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    all_proved(&r, "fw_const_fold.c");
    let Some(obj) = compile(GCC, &src, "m", &["-O1", "-DMUTANT=1"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    for name in ["full", "ver_char", "pick", "win2", "inquiry"] {
        assert!(
            r.data_issues.iter().any(|d| d.contains(name)),
            "{name}\n{}",
            describe(&r)
        );
    }
    let bad = write("fw_const_fold_bad.c", "static int n = 5;\nint m = n;\n");
    let Err(e) = cverif::c::parse_files(std::slice::from_ref(&bad), &Default::default()) else {
        panic!("a read of a variable was taken as a constant");
    };
    assert!(e.contains("not a compile-time constant"), "{e}");
}

/// Link `srcs` with GCC into an image (no start files, no library); None when GCC is missing.
fn link(srcs: &[PathBuf], tag: &str, extra: &[&str]) -> Option<PathBuf> {
    let out = tmp(&format!("{tag}.elf"));
    let o = cc_cache::output(
        Command::new(GCC[0])
            .args(&GCC[1..])
            .args([
                "-ffreestanding",
                "-nostdlib",
                "-nostartfiles",
                "-Wl,--entry=0",
                "-Wl,-Ttext=0x8000",
            ])
            .args(extra)
            .args(srcs)
            .arg("-o")
            .arg(&out),
    )
    .ok()?;
    assert!(
        o.status.success(),
        "link failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    Some(out)
}

/// A function defined weak (the STM32 HAL's default callbacks, or a definition after a weak
/// declaration in the unit) and strong in another unit (the program's): the strong one is the
/// function, as the linker makes it, in whichever order the units come; the unit holding it
/// is not rejected.  The binary's function is compared with the strong definition: a binary
/// that keeps the weak one, or a strong one that differs, is a difference.  Two strong
/// definitions are still an error.
#[test]
fn weak_definitions_yield_to_strong_ones() {
    let hal = write(
        "fw_weak/hal.c",
        "void USBD_LL_StallEP(int ep);\n\
         __attribute__((weak)) void HAL_PCD_SetupStageCallback(int *h) { (void)h; }\n\
         void HAL_PCD_SOFCallback(int *h) __attribute__((weak));\n\
         void HAL_PCD_SOFCallback(int *h) { h[1] = 0; }\n\
         __attribute__((weak)) int HAL_Default(void) { return 7; }\n\
         void HAL_PCD_IRQHandler(int *h) { HAL_PCD_SetupStageCallback(h); HAL_PCD_SOFCallback(h); }\n",
    );
    let app_text = |delta: u32| {
        format!(
            "void USBD_LL_StallEP(int ep);\n\
             void HAL_PCD_SetupStageCallback(int *h) {{ USBD_LL_StallEP(h[0] + {delta}); }}\n\
             void HAL_PCD_SOFCallback(int *h) {{ h[1] += 1; }}\n\
             int app_main(void) {{ return 1; }}\n"
        )
    };
    let app = write("fw_weak/app.c", &app_text(0));
    // (A function without source, linked in.)
    let stub = write("fw_weak/stub.c", "void USBD_LL_StallEP(int ep) { (void)ep; }\n");
    let Some(elf) = link(&[hal.clone(), app.clone(), stub.clone()], "fw_weak", &["-O1"]) else {
        return;
    };
    for order in [[hal.clone(), app.clone()], [app.clone(), hal.clone()]] {
        let r = check(&elf, &order, Default::default());
        all_proved(&r, &format!("weak and strong, {:?}", order[0].file_name()));
        for f in [
            "HAL_PCD_SetupStageCallback",
            "HAL_PCD_SOFCallback",
            "HAL_PCD_IRQHandler",
            "HAL_Default",
            "app_main",
        ] {
            assert_eq!(status(&r, f), &Status::Proved, "{f}\n{}", describe(&r));
        }
    }
    // The binary keeps the weak definitions (the strong unit not linked), or its strong one
    // differs: noticed.
    let lone = write("fw_weak/lone.c", "int app_main(void) { return 1; }\n");
    let other = write("fw_weak/other.c", &app_text(1));
    for (srcs, tag) in [
        ([hal.clone(), lone, stub.clone()], "fw_weak_lone"),
        ([hal.clone(), other, stub.clone()], "fw_weak_other"),
    ] {
        let Some(elf) = link(&srcs, tag, &["-O1"]) else {
            return;
        };
        let r = check(&elf, &[hal.clone(), app.clone()], Default::default());
        assert!(
            matches!(status(&r, "HAL_PCD_SetupStageCallback"), Status::Mismatch(_)),
            "{tag}\n{}",
            describe(&r)
        );
    }
    // Two strong definitions.
    let again = write("fw_weak/again.c", &app_text(2));
    let Err(e) = cverif::c::parse_files(&[app, again], &Default::default()) else {
        panic!("two strong definitions were accepted");
    };
    assert!(e.contains("redefinition of HAL_PCD_SetupStageCallback"), "{e}");
}

/// KeepKey's `eos.h` (issue #19): enumerations whose constants are written with an `L` suffix
/// and don't fit 32 bits, some above 2^63, so the enumeration is `unsigned long long`
/// (compared with `uint64_t` fields, converted back, its signedness observable).  A binary
/// built from the constants cut to 32 bits is a mismatch.
#[test]
fn enumerations_of_64_bit_long_constants() {
    let text = |cut: bool| {
        let w = if cut { "(unsigned)" } else { "" };
        format!(
            "#include <stdint.h>\n#include <stdbool.h>\n\
             typedef enum _EosActionName {{ EOS_Transfer = {w}0xcdcd3c2d57000000L, EOS_Owner = {w}0xa726ab8000000000L,\n\
               EOS_Active = 0x3232eda800000000L }} EosActionName;\n\
             typedef enum _EosContractName {{ EOS_eosio = 0x5530ea0000000000L, EOS_eosio_token = {w}0x5530ea033482a600L }} EosContractName;\n\
             typedef struct {{ uint64_t account; uint64_t name; }} EosActionCommon;\n\
             bool is_transfer(const EosActionCommon *c) {{ return c->account == EOS_eosio_token && c->name == EOS_Transfer; }}\n\
             const char *action_name(uint64_t n) {{ switch ((EosActionName)n) {{ case EOS_Transfer: return \"transfer\";\n\
               case EOS_Owner: return \"owner\"; case EOS_Active: return \"active\"; }} return 0; }}\n\
             EosContractName contract(int i) {{ return i ? EOS_eosio : EOS_eosio_token; }}\n\
             int sizes(void) {{ return sizeof(EosActionName) * 100 + sizeof(EOS_Transfer) * 10 + ((EosActionName)-1 > 0)\n\
               + ((EosContractName)-1 > 0) * 2 + (EOS_Transfer > 0) * 4; }}\n"
        )
    };
    let src = write("fw_enum_long.c", &text(false));
    for (tag, extra) in [("Os", &["-Os"][..]), ("O2", &["-O2", "-fshort-enums"][..])] {
        let Some(obj) = compile(GCC, &src, tag, extra) else {
            return;
        };
        let r = check(&obj, std::slice::from_ref(&src), Default::default());
        all_proved(&r, &format!("fw_enum_long.c {tag}"));
    }
    let cut = write("fw_enum_long_cut.c", &text(true));
    let Some(obj) = compile(GCC, &cut, "cut", &["-Os"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    for f in ["is_transfer", "action_name", "contract"] {
        assert!(matches!(status(&r, f), Status::Mismatch(_)), "{f}\n{}", describe(&r));
    }
}

/// An anonymous structure or union member is one member of the structure holding it
/// (OneKey's `menu_list.c`, issue #36): without designators it takes one initializer, braced
/// or by brace elision (one per member of a structure, one for the first of a union), and
/// after a designated member of an anonymous union the next initializer goes to what follows
/// the union, as GCC does.  A binary built with the values shifted by one (the reading that
/// gives every member of the union an initializer) is a data difference.
#[test]
fn anonymous_members_in_positional_initializers() {
    let text = |shifted: bool| {
        let items = if shifted {
            "{ .name = \"Enable\", .is_function = 1, .func = f, .sub_menu = 0, .para = (void *)1, .go_prev = 0 }"
        } else {
            "{\"Enable\", 0, 1, f, 0, 1, 0}"
        };
        format!(
            "#include <stdbool.h>\n#include <stddef.h>\n\
             struct menu;\n\
             struct menu_item {{ const char *name; const char *name2; bool is_function;\n\
               union {{ void (*func)(void *); const struct menu *sub_menu; }};\n\
               void *para; bool go_prev; const char *(*para_func)(void); }};\n\
             static void f(void *p) {{ (void)p; }}\n\
             struct menu_item items[] = {{ {items}, {{\"Disable\", \"x\", false, NULL, (void *)4, false, NULL}} }};\n\
             void set_items(void) {{ struct menu_item l = {{\"A\", NULL, true, f, NULL, true, NULL}}; items[1] = l; }}\n\
             struct m {{ int a; union {{ int u1; short u2; }}; int b; int c; }};\n\
             struct m x1 = {{ .u1 = 5, 6, 7 }}, x2 = {{ 1, {{2}}, 3, 4 }}, x3 = {{ .u2 = 5, 6 }}, x4 = {{ 1, 2, 3, 4 }};\n\
             struct n {{ int a; struct {{ int s1, s2; }}; int b; }};\n\
             struct n y1 = {{ 1, {{2, 3}}, 4 }}, y2 = {{ .s1 = 1, 2, 3 }}, y3 = {{ 1, 2, 3, 4 }};\n\
             struct z {{ int a; struct {{ int s; union {{ int u1; short u2; }}; int t; }}; int b; }};\n\
             struct z z1 = {{ 1, 2, 3, 4, 5 }}, z2 = {{ .u2 = 7, 8, 9 }}, z3 = {{ 1, {{ 2, {{ 3 }}, 4 }}, 5 }}, z4 = {{ .s = 1, 2, 3, 4 }};\n\
             struct w {{ union {{ struct {{ short p, q; }}; int all; }}; int e; }};\n\
             struct w w1 = {{ 1, 2, 3 }}, w2 = {{ .all = 5, 6 }}, w3 = {{ .p = 1, 2, 3 }}, w4 = {{ .q = 1, 2 }};\n\
             struct w wa[] = {{ 1, 2, 3, 4, 5, 6 }};\n\
             int locals(struct z *p) {{ struct z l = {{ 1, 2, 3, 4, 5 }}; struct w k = {{ .p = 1, 2, 3 }}; *p = l; return k.e + k.q; }}\n"
        )
    };
    let src = write("fw_anon_init.c", &text(false));
    for (tag, extra) in [("Os", &["-Os"][..]), ("O2", &["-O2"][..])] {
        let Some(obj) = compile(GCC, &src, tag, extra) else {
            return;
        };
        let r = check(&obj, std::slice::from_ref(&src), Default::default());
        all_proved(&r, &format!("fw_anon_init.c {tag}"));
    }
    let shifted = write("fw_anon_init_shifted.c", &text(true));
    let Some(obj) = compile(GCC, &shifted, "shifted", &["-Os"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    assert!(r.data_issues.iter().any(|d| d.contains("items")), "{}", describe(&r));
}

/// Two definitions of one name among the sources (OneKey Classic 1S, issue #22): a global of
/// one unit that `--gc-sections` discards, and a `static` copy a header gives another unit,
/// which the binary has (a local symbol of that unit's file).  The static copy is compared
/// with the binary's function and the global is reported without code, whatever the order of
/// the units; with the global kept, both are compared with their own code.  A static copy
/// that differs is a difference, and neither it nor its caller counts as resting only on
/// proved functions.
#[test]
fn a_global_discarded_and_a_static_copy_of_the_same_name() {
    let header = |delta: u32| {
        format!(
            "#include <stdbool.h>\n#include <stdint.h>\n\
             static bool is_ethereum_slip44(uint32_t slip44) {{ switch (slip44) {{ case 60: case 61: case 1: return true; }} return false; }}\n\
             __attribute__((noipa)) static int32_t ethereum_slip44_by_chain_id(uint32_t chain_id) {{\n\
               switch (chain_id) {{ case 1: return 60 + {delta}; case 61: return 61; case 3: return 1; }} return -1; }}\n"
        )
    };
    let _ = write("fw_nets/nets_onekey.h", &header(0));
    let global = write(
        "fw_nets/ethereum_networks.c",
        "#include <stdbool.h>\n#include <stdint.h>\n\
         bool is_ethereum_slip44(uint32_t slip44) { switch (slip44) { case 60: case 2: return true; } return false; }\n\
         int32_t ethereum_slip44_by_chain_id(uint32_t chain_id) { switch (chain_id) { case 1: return 60; case 2: return 2; } return -1; }\n",
    );
    let user = |hdr: &str| {
        format!(
            "#include \"{hdr}\"\n\
             volatile uint32_t sink;\n\
             __attribute__((noinline)) int user(uint32_t c, uint32_t s) {{ sink = is_ethereum_slip44(s);\n\
               return ethereum_slip44_by_chain_id(c) + is_ethereum_slip44(c + s); }}\n\
             int main(void) {{ return user(sink, sink + 1); }}\n"
        )
    };
    let user_c = write("fw_nets/user.c", &user("nets_onekey.h"));
    let flags = ["-Os", "-fno-inline", "-ffunction-sections", "-Wl,--entry=main"];
    let gc = [&flags[..], &["-Wl,--gc-sections"]].concat();
    let Some(elf) = link(&[global.clone(), user_c.clone()], "fw_nets", &gc) else {
        return;
    };
    for order in [[global.clone(), user_c.clone()], [user_c.clone(), global.clone()]] {
        let r = check(&elf, &order, Default::default());
        all_proved(&r, &format!("discarded global, {:?}", order[0].file_name()));
        for f in ["is_ethereum_slip44", "ethereum_slip44_by_chain_id"] {
            assert_eq!(
                r.funcs.iter().filter(|g| g.name == f).count(),
                1,
                "{f}\n{}",
                describe(&r)
            );
        }
    }
    // The global kept: each definition with its own code.
    let Some(elf) = link(&[global.clone(), user_c.clone()], "fw_nets_kept", &flags) else {
        return;
    };
    let r = check(&elf, &[global.clone(), user_c.clone()], Default::default());
    all_proved(&r, "kept global");
    assert_eq!(
        r.funcs.iter().filter(|g| g.name == "is_ethereum_slip44").count(),
        2,
        "{}",
        describe(&r)
    );
    // The binary's static copy differs from the source's.
    // (A file of the same name, as the image records statics by their file.)
    let _ = write("fw_nets_other/nets_onekey.h", &header(1));
    let other = write("fw_nets_other/user.c", &user("nets_onekey.h"));
    // (Kept, the global of that name is proved: the name is not one that rests on proved
    // functions only.)
    for (tag, fl) in [("fw_nets_other", &gc), ("fw_nets_other_kept", &flags.to_vec())] {
        let Some(elf) = link(&[global.clone(), other.clone()], tag, fl) else {
            return;
        };
        let r = check(&elf, &[global.clone(), user_c.clone()], Default::default());
        let fs: Vec<_> = (r.funcs.iter())
            .filter(|f| f.name == "ethereum_slip44_by_chain_id")
            .collect();
        assert!(
            fs.iter().any(|f| matches!(f.status, Status::Mismatch(_))),
            "{tag}\n{}",
            describe(&r)
        );
        assert!(fs.iter().all(|f| !f.unconditional), "{tag}\n{}", describe(&r));
        let u = r.funcs.iter().find(|f| f.name == "user").unwrap();
        assert!(!u.unconditional, "{tag}\n{}", describe(&r));
    }
}

/// `__FILE_NAME__` (GCC 12, clang 9) is the base name of the file the token is in, a header
/// included; `__BASE_FILE__` the main file; `__INCLUDE_LEVEL__` the depth of inclusion.  A
/// binary built from other names is a mismatch: the strings are compared.
#[test]
fn file_name_macros() {
    write(
        "fw_names/inc/fw_names.h",
        "static inline const char *hdr_file_name(void) { return __FILE_NAME__; }\n\
         static inline const char *hdr_base(void) { return __BASE_FILE__; }\n\
         static inline int hdr_level(void) { return __INCLUDE_LEVEL__; }\n",
    );
    let text = "#include \"inc/fw_names.h\"\n\
         const char *main_name(void) { return __FILE_NAME__; }\n\
         const char *from_header(void) { return hdr_file_name(); }\n\
         const char *base(void) { return hdr_base(); }\n\
         int levels(void) { return hdr_level() * 10 + __INCLUDE_LEVEL__; }\n\
         #ifdef __FILE_NAME__\nint have_file_name(void) { return 1; }\n#endif\n";
    let src = write("fw_names/fw_names.c", text);
    let Some(obj) = compile(GCC, &src, "n", &["-O1", "-fno-inline"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    all_proved(&r, "fw_names.c");
    // The names in the binary are other names: noticed.
    let other = write(
        "fw_names/fw_names_other.c",
        "const char *main_name(void) { return \"fw_other.c\"; }\nint levels(void) { return 11; }\n",
    );
    let Some(obj) = compile(GCC, &other, "n", &["-O1"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    assert!(
        matches!(status(&r, "main_name"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    assert!(matches!(status(&r, "levels"), Status::Mismatch(_)), "{}", describe(&r));
}

/// `__STDC_HOSTED__` is 1 unless the build was freestanding, as the records say; where the
/// image records nothing about its build (no debug information, a raw image) it is not known:
/// not_sure, read both ways (neither binary is proved), unless `-ffreestanding` / `-fhosted`
/// (or `--options`) says.
#[test]
fn hosted_unless_recorded_freestanding() {
    let src = write(
        "fw_hosted.c",
        "#if __STDC_HOSTED__\nint hosted(void) { return 1; }\n#else\nint hosted(void) { return 0; }\n#endif\n",
    );
    let build = |tag: &str, flags: &[&str]| -> Option<PathBuf> {
        let obj = tmp(&format!("fw_hosted-{tag}.o"));
        let out = cc_cache::output(
            Command::new(GCC[0])
                .args(&GCC[1..])
                .args(["-O1", "-c"])
                .args(flags)
                .arg(&src)
                .arg("-o")
                .arg(&obj),
        )
        .ok()?;
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        Some(obj)
    };
    for (tag, flags) in [("free-g", &["-g", "-ffreestanding"][..]), ("hosted-g", &["-g"][..])] {
        let Some(obj) = build(tag, flags) else {
            return;
        };
        let image = Image::from_elf(&minilib::read(&obj)).unwrap();
        let copts = cverif::c::Options::for_image(&image);
        let r = check(&obj, std::slice::from_ref(&src), copts);
        all_proved(&r, &format!("fw_hosted.c {tag}"));
    }
    // Builds that record nothing: the user says which.
    for (tag, flags, hosted) in [
        ("plain", &["-g0"][..], true),
        ("free", &["-g0", "-ffreestanding"][..], false),
    ] {
        let Some(obj) = build(tag, flags) else {
            return;
        };
        let image = Image::from_elf(&minilib::read(&obj)).unwrap();
        let mut copts = cverif::c::Options::for_image(&image);
        let r = check(&obj, std::slice::from_ref(&src), copts.clone());
        assert!(
            (r.funcs.iter()).all(|f| matches!(&f.status, Status::Inconclusive(w) if w.contains("__STDC_HOSTED__"))),
            "{tag} without the options\n{}",
            describe(&r)
        );
        copts.hosted = Some(!hosted);
        let r = check(&obj, std::slice::from_ref(&src), copts.clone());
        assert!(r.has_mismatch(), "{tag} read as the other\n{}", describe(&r));
        copts.hosted = Some(hosted);
        let r = check(&obj, std::slice::from_ref(&src), copts);
        all_proved(&r, &format!("fw_hosted.c {tag}, told"));
    }
}

/// Units of one image built with different standards (libopencm3 with `-std=c99`, the rest
/// with `-std=gnu11`): each is read with the standard its own compile unit records, found by
/// its name in the debug information.  `-D` still overrides.
#[test]
fn standard_per_translation_unit() {
    let a = write(
        "fw_std/a99.c",
        "long std_a(void) { return __STDC_VERSION__; }\n\
         #ifdef __STRICT_ANSI__\nint strict_a(void) { return 1; }\n#else\nint strict_a(void) { return 0; }\n#endif\n",
    );
    let b = write(
        "fw_std/b11.c",
        "#include <stddef.h>\nlong std_b(void) { return __STDC_VERSION__ + (long)_Alignof(max_align_t); }\n\
         #ifdef __STRICT_ANSI__\nint strict_b(void) { return 1; }\n#else\nint strict_b(void) { return 0; }\n#endif\n",
    );
    let (Some(oa), Some(ob)) = (
        compile(GCC, &a, "std", &["-O1", "-g", "-std=c99"]),
        compile(GCC, &b, "std", &["-O1", "-g", "-std=gnu11"]),
    ) else {
        return;
    };
    let both = tmp("fw_std/both.o");
    let out = Command::new(GCC[0])
        .args(["-r", "-nostdlib", "-o"])
        .arg(&both)
        .arg(&oa)
        .arg(&ob)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&minilib::read(&both)).unwrap();
    assert!(
        image
            .units
            .iter()
            .any(|u| u.name.ends_with("a99.c") && u.producer.contains("-std=c99")),
        "{:?}",
        image.units
    );
    let copts = cverif::c::Options::for_image(&image);
    let r = check(&both, &[a.clone(), b.clone()], copts.clone());
    all_proved(&r, "fw_std");
    // -D overrides the records, for every unit.
    let mut over = copts;
    over.defines = vec![("__STDC_VERSION__".into(), "201112L".into())];
    let r = check(&both, &[a.clone(), b.clone()], over);
    assert!(matches!(status(&r, "std_a"), Status::Mismatch(_)), "{}", describe(&r));
    assert_eq!(*status(&r, "std_b"), Status::Proved, "{}", describe(&r));
}

/// A compilation database: every unit is read with its own include directories, macros and
/// standard, relative to its own directory (`__FILE__` is the name the compiler was given),
/// and one run sees all of them, a call from one unit to another included.
#[test]
fn compilation_database() {
    let root = tmp("fw_ccdb");
    let _ = std::fs::remove_dir_all(&root);
    write("fw_ccdb/inc1/cfg.h", "#define LEVEL 1\n");
    write("fw_ccdb/inc2/cfg.h", "#define LEVEL 2\n");
    write("fw_ccdb/quote/q.h", "#define QUOTED 7\n");
    write("fw_ccdb/pre.h", "#define PRE 40\n");
    write(
        "fw_ccdb/src/a.c",
        "#include <cfg.h>\n#include \"q.h\"\n\
         int level_a(void) { return LEVEL * 100 + EXTRA + QUOTED + PRE; }\n\
         const char *name_a(void) { return __FILE__; }\n\
         long std_a(void) { return __STDC_VERSION__; }\n",
    );
    write(
        "fw_ccdb/build/b.c",
        "#include <cfg.h>\nint level_a(void);\n\
         #ifdef GONE\n#error -U is applied\n#endif\n\
         int level_b(void) { return LEVEL * 100 + level_a() + sizeof(TEXT); }\n\
         long std_b(void) { return __STDC_VERSION__; }\n",
    );
    let a_args = [
        "-Iinc1",
        "-iquote",
        "quote",
        "-DEXTRA=3",
        "-include",
        "pre.h",
        "-std=c99",
    ];
    let b_args = ["-I", "../inc2", "-DGONE", "-UGONE", "-DTEXT=\"a b\"", "-std=gnu11"];
    // Built as the database says, each from its own directory.
    let obj = |dir: &str, file: &str, args: &[&str]| -> Option<PathBuf> {
        let o = root.join(format!("{file}.o"));
        let out = Command::new(GCC[0])
            .current_dir(root.join(dir))
            .args(&GCC[1..])
            .args(["-O1", "-fno-inline", "-c"])
            .args(args)
            .arg(file)
            .arg("-o")
            .arg(&o)
            .output()
            .ok()?;
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        Some(o)
    };
    let (Some(oa), Some(ob)) = (obj(".", "src/a.c", &a_args), obj("build", "b.c", &b_args)) else {
        return;
    };
    let both = root.join("both.o");
    let out = Command::new(GCC[0])
        .args(["-r", "-nostdlib", "-o"])
        .arg(&both)
        .arg(&oa)
        .arg(&ob)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let quote = |args: &[&str]| args.iter().map(|a| format!("{a:?}")).collect::<Vec<_>>().join(", ");
    let db = format!(
        "[\n {{ \"directory\": {dir:?}, \"arguments\": [\"arm-none-eabi-gcc\", \"-O1\", \"-c\", {a}, \"-o\", \"a.o\", \"src/a.c\"], \"file\": \"src/a.c\" }},\n \
         {{ \"directory\": \"build\", \"command\": \"arm-none-eabi-gcc -O1 -c -I ../inc2 -DGONE -UGONE '-DTEXT=\\\"a b\\\"' -std=gnu11 b.c -o b.o\", \"file\": \"b.c\" }}\n]\n",
        dir = root.display().to_string(),
        a = quote(&a_args),
    );
    let db_path = write("fw_ccdb/compile_commands.json", &db);
    let entries = cverif::c::ccdb::parse(&db, &root).expect("database");
    assert_eq!(entries.len(), 2);
    let mut copts = cverif::c::Options::default();
    let mut files = Vec::new();
    for e in entries {
        files.push(e.path.clone());
        copts.per_file.push((e.path, e.unit));
    }
    let r = check(&both, &files, copts);
    all_proved(&r, "compile_commands.json");
    // The same from the command line, the database as the only source.
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg("--work-limit")
        .arg("30000")
        .arg(&both)
        .arg("--compile-commands")
        .arg(&db_path)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
    for f in ["level_a", "level_b", "name_a", "std_a", "std_b"] {
        assert!(
            text.lines().any(|l| l.contains("PROVED") && l.contains(f)),
            "{f} not proved:\n{text}"
        );
    }
}

/// Trezor One's and OneKey Classic 1S's `config.h`: `STORAGE_BYTES(private_key, 32);`, a
/// macro that declares two members and ends in `;`, inside a structure; also in anonymous
/// structures and unions and in packed ones.  The layout is GCC's, and a binary built from
/// another layout is a mismatch.
#[test]
fn storage_macros_ending_in_semicolons() {
    let text = |public_key: u32| {
        format!(
            "#include <stdint.h>\n#include <stdbool.h>\n\
             #define STORAGE_FIELD(TYPE, NAME) \\\n  bool has_##NAME;                \\\n  TYPE NAME;\n\
             #define STORAGE_BYTES(NAME, SIZE) \\\n  bool has_##NAME;                \\\n  struct {{                       \\\n    uint32_t size;                \\\n    uint8_t bytes[SIZE];          \\\n  }} NAME;\n\
             #define STORAGE_BOOL(NAME) STORAGE_FIELD(bool, NAME)\n\
             typedef struct {{\n  uint32_t depth;\n  uint32_t fingerprint;\n  uint32_t child_num;\n\
               struct {{\n    uint32_t size;\n    uint8_t bytes[32];\n  }} chain_code;\n\n\
               STORAGE_BYTES(private_key, 32);\n  STORAGE_BYTES(public_key, {public_key});\n}} StorageHDNode;\n\
             typedef struct __attribute__((packed)) _Storage {{\n  uint32_t version;\n\
               STORAGE_FIELD(StorageHDNode, node)\n  STORAGE_BOOL(imported);\n  STORAGE_BYTES(homescreen, 10);\n\
               union {{ STORAGE_BYTES(a, 3); struct {{ STORAGE_FIELD(uint16_t, b); ; }}; }};\n\
               struct {{ STORAGE_BYTES(c, 5); }} __attribute__((packed)) inner;;\n}} Storage;\n\
             int sizes(void) {{ return sizeof(StorageHDNode) * 10000 + sizeof(Storage); }}\n\
             int offsets(void) {{ return __builtin_offsetof(Storage, homescreen.bytes[3]) * 1000\n\
               + __builtin_offsetof(Storage, b) * 10 + __builtin_offsetof(Storage, inner.c.bytes[1]); }}\n\
             int public_key(const StorageHDNode *n) {{ return n->public_key.bytes[32] + n->has_private_key + n->has_public_key; }}\n\
             int imported(const Storage *s) {{ return s->has_imported && s->imported ? s->a.bytes[2] : s->b; }}\n"
        )
    };
    let src = write("fw_storage.c", &text(33));
    let Some(obj) = compile(GCC, &src, "s", &["-O1"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    all_proved(&r, "fw_storage.c");
    if let Some(obj) = compile(CLANG, &src, "s", &["-O1"]) {
        let r = check(&obj, std::slice::from_ref(&src), Default::default());
        all_proved(&r, "fw_storage.c (clang)");
    }
    // A public key four bytes longer moves everything after it.
    let other = write("fw_storage_other.c", &text(37));
    let Some(obj) = compile(GCC, &other, "s", &["-O1"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    assert!(matches!(status(&r, "sizes"), Status::Mismatch(_)), "{}", describe(&r));
    assert!(matches!(status(&r, "offsets"), Status::Mismatch(_)), "{}", describe(&r));
}

/// GNU attributes wherever GCC takes them: after the declarator of a function-pointer
/// typedef (tinycbor's `CborStreamFunction`, OneKey Classic 1S), after any declarator, among
/// pointer qualifiers, opening a parenthesised declarator, on parameters and members, in
/// type names, on labels and as statements; and the old spelling `__attribute`.
#[test]
fn attributes_wherever_gcc_takes_them() {
    let src = write(
        "fw_attrs.c",
        "#define A __attribute__((unused))\n\
         typedef int CborError;\n\
         typedef CborError (*CborStreamFunction)(void *, const char *, ...) __attribute__((__format__(printf, 2, 3)));\n\
         typedef int (*fp2)(int) A, (*fp3)(int) A;\n\
         typedef void (A *fp4)(void);\n\
         int (*gfp)(int) A = 0;\n\
         void (*__attribute__((unused)) fpa)(void);\n\
         int ext_fn2(int x) A __attribute__((noinline));\n\
         A int pre_attr(int);\n\
         int A mid_attr(int);\n\
         int * A ptr_attr;\n\
         int * A const cptr_attr = 0;\n\
         int * const A cptr_attr2 = 0;\n\
         int A * ptr_attr3;\n\
         int arr_attr[4] A;\n\
         int (arr_paren)[2] A;\n\
         int params(int a A, int A b, A int c, int (*cb)(int) A, int (A *cb2)(int), int d[2] A);\n\
         int params2(int, int) A;\n\
         void (*signal2(int sig, void (*func)(int) A))(int) A;\n\
         struct s { int a A, b A; int (*m)(int) A; int (*m2)(int) __attribute__((aligned(8)));\n\
           A int c; int A d; int bits : 3 A; int e[2] A; struct { int x; } A inner; struct A { int y; } inner2; } A;\n\
         enum A e { E1 A, E2 A = 3 };\n\
         typedef struct { char c; int i; } __attribute__((packed)) P;\n\
         __extension__ typedef long long ll_t;\n\
         int call(CborStreamFunction f, void *p) { return f(p, \"%d\", 3); }\n\
         int layout(void) { return sizeof(struct s) * 100 + __builtin_offsetof(struct s, m2) + sizeof(P) * 1000 + E2; }\n\
         int casts(void *p) { return *(int __attribute__((aligned(1))) *)p + sizeof(int __attribute__((aligned(8)))); }\n\
         int forinit(int n) { int s = 0; for (int i __attribute__((unused)) = 0, j = 0; j < n; j++) s += j; return s; }\n\
         int sw(int x) {\n  int r A = 0;\n  int (*lf)(int) A = 0;\n  switch (x) {\n  case 1: r = 5; __attribute__((fallthrough));\n\
           case 2: __attribute__((__fallthrough__));\n  case 3: r++; break;\n  }\n\
         lbl: A;\n  if (x > 10) goto lbl2;\n  x++;\nlbl2: __attribute__((unused)) r++;\n  (void)lf;\n  return r + x;\n}\n\
         __attribute((unused)) static int old_spelling(int x) { return x; }\n\
         int use_old(int x) { return old_spelling(x) + (int)(ll_t)x; }\n\
         int (__attribute__((unused)) paren_name)(int a) { return a + 1; }\n\
         int (plain_paren)(int a, int b) { return a - b; }\n\
         int vla_attr(int n) { char buf[n] __attribute__((aligned(4))); buf[0] = 1; return buf[0]; }\n\
         int compound(void) { return ((struct { int a; } __attribute__((aligned(4)))){ 7 }).a; }\n\
         int __attribute__((noinline)) A def_attr(int x) A;\n\
         int def_attr(int x) { return x * 3; }\n\
         int kr(a) int a A; { return a + 2; }\n",
    );
    let Some(obj) = compile(GCC, &src, "a", &["-O1"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    all_proved(&r, "fw_attrs.c");
    for f in ["call", "layout", "sw", "paren_name", "plain_paren", "kr", "def_attr"] {
        assert_eq!(*status(&r, f), Status::Proved, "{f}\n{}", describe(&r));
    }
}

/// An asm label names the symbol a function or object is defined and referred to as: a call
/// to `ext_fn` declared `__asm__("ext_renamed")` is a call to `ext_renamed`, and calling
/// anything else is a mismatch.
#[test]
fn asm_labels_name_symbols() {
    let text = |label: &str| {
        format!(
            "int ext_fn(int) __asm__(\"{label}\");\n\
             int counter __asm__(\"counter_sym\") = 3;\n\
             extern int ro __asm__(\"ro_sym\");\n\
             int (*hook)(int) __asm__(\"hook_sym\") __attribute__((unused));\n\
             int def(int x) __asm__(\"def_sym\");\n\
             int def(int x) {{ return x * 3 + counter; }}\n\
             int caller(int y) {{ return ext_fn(y) + def(y) + ro + hook(y); }}\n"
        )
    };
    let src = write("fw_asm_label.c", &text("ext_renamed"));
    let Some(obj) = compile(GCC, &src, "l", &["-O1"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    all_proved(&r, "fw_asm_label.c");
    assert_eq!(*status(&r, "def_sym"), Status::Proved, "{}", describe(&r));
    // The source calls another symbol: a mismatch, and so is one without the label.
    let other = write("fw_asm_label_other.c", &text("ext_other"));
    let r = check(&obj, std::slice::from_ref(&other), Default::default());
    assert!(matches!(status(&r, "caller"), Status::Mismatch(_)), "{}", describe(&r));
    let plain = write(
        "fw_asm_label_plain.c",
        &text("ext_renamed").replace(" __asm__(\"ext_renamed\")", ""),
    );
    let r = check(&obj, std::slice::from_ref(&plain), Default::default());
    assert!(matches!(status(&r, "caller"), Status::Mismatch(_)), "{}", describe(&r));
}

/// `__FILE__` is the name the build gave the compiler, not where cverif reads the file: a
/// build run in `core/` with `vendor/lib/bn.c` and `-Iinc` (Trezor's SCons build) puts
/// `vendor/lib/bn.c`, `vendor/lib/bn.h` and `inc/cfg.h` in its messages, and cverif reads a
/// copy of the tree elsewhere.  The compile unit in the debug information names the main
/// file, and headers under the same tree are named from its root.  Prefix maps
/// (`-fmacro-prefix-map`, of the build's command line or cverif's own) rewrite the names
/// as GCC does; a binary whose names are other names is a mismatch.
#[test]
fn file_names_as_the_build_gave_them() {
    let root = tmp("fw_file");
    let _ = std::fs::remove_dir_all(&root);
    let build = root.join("build/core");
    write(
        "fw_file/build/core/vendor/lib/bn.h",
        "void fail(const char *msg, const char *file, int line);\n\
         #define ensure(x, m) ((x) ? (void)0 : fail(m, __FILE__, __LINE__))\n\
         static inline void hdr_check(int x) { ensure(x > 1, \"hdr\"); }\n",
    );
    write(
        "fw_file/build/core/inc/cfg.h",
        "static inline void cfg_check(int x) { ensure(x != 7, \"cfg\"); }\n",
    );
    write(
        "fw_file/build/core/vendor/lib/bn.c",
        "#include \"bn.h\"\n#include <cfg.h>\n\
         int bn_add(int a, int b) { ensure(a >= 0, \"neg\"); hdr_check(b); cfg_check(a); return a + b; }\n\
         const char *base(void) { return __BASE_FILE__; }\n\
         const char *name(void) { return __FILE_NAME__; }\n",
    );
    let cc = |tag: &str, flags: &[&str]| -> Option<PathBuf> {
        let o = root.join(format!("{tag}.o"));
        let out = cc_cache::output(
            Command::new(GCC[0])
                .current_dir(&build)
                .args(&GCC[1..])
                .args(["-O1", "-Iinc", "-c", "vendor/lib/bn.c", "-o"])
                .arg(&o)
                .args(flags),
        )
        .ok()?;
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        Some(o)
    };
    let (Some(plain), Some(nodebug), Some(mapped)) = (
        cc("plain", &["-g"]),
        cc("nodebug", &["-g0"]),
        cc("mapped", &["-g", "-fmacro-prefix-map=vendor/=v/"]),
    ) else {
        return;
    };
    // The copy cverif reads.
    let copy = root.join("bundle/core");
    for f in ["vendor/lib/bn.h", "vendor/lib/bn.c", "inc/cfg.h"] {
        std::fs::create_dir_all(copy.join(f).parent().unwrap()).unwrap();
        std::fs::copy(build.join(f), copy.join(f)).unwrap();
    }
    let src = copy.join("vendor/lib/bn.c");
    let run = |obj: &Path, maps: &[(&str, &str)], per_file: Option<cverif::c::UnitOptions>| -> Report {
        let image = Image::from_elf(&minilib::read(obj)).unwrap();
        let mut copts = cverif::c::Options::for_image(&image);
        copts.include_dirs = vec![copy.join("inc")];
        copts.prefix_maps = maps.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        if let Some(u) = per_file {
            copts.per_file.push((src.clone(), u));
        }
        check(obj, std::slice::from_ref(&src), copts)
    };
    // Named from the debug information.
    all_proved(&run(&plain, &[], None), "relative build, read from a copy");
    // No debug information: the names are cverif's, and they are not the binary's ...
    let r = run(&nodebug, &[], None);
    assert!(matches!(status(&r, "bn_add"), Status::Mismatch(_)), "{}", describe(&r));
    assert!(matches!(status(&r, "base"), Status::Mismatch(_)), "{}", describe(&r));
    assert_eq!(*status(&r, "name"), Status::Proved, "{}", describe(&r));
    // ... unless cverif is told how the build named them.
    let copy_root = format!("{}/", copy.display());
    all_proved(&run(&nodebug, &[(&copy_root, "")], None), "-fmacro-prefix-map=COPY/=");
    // A build that rewrote its names: other names than the debug information's, ...
    let r = run(&mapped, &[], None);
    assert!(matches!(status(&r, "bn_add"), Status::Mismatch(_)), "{}", describe(&r));
    // ... the same once the map is known: cverif's own, or the build's command line.
    all_proved(
        &run(&mapped, &[("vendor/", "v/")], None),
        "-fmacro-prefix-map=vendor/=v/",
    );
    let db = format!(
        "[{{ \"directory\": {dir:?}, \"arguments\": [\"gcc\", \"-c\", \"-Iinc\", \"-fmacro-prefix-map=vendor/=v/\", \"vendor/lib/bn.c\"], \"file\": \"vendor/lib/bn.c\" }}]",
        dir = copy.display().to_string()
    );
    let entry = cverif::c::ccdb::parse(&db, &copy).expect("database").remove(0);
    assert_eq!(entry.unit.prefix_maps, [("vendor/".to_string(), "v/".to_string())]);
    let mut unit = cverif::c::UnitOptions::default();
    unit.prefix_maps = entry.unit.prefix_maps.clone();
    all_proved(&run(&mapped, &[], Some(unit)), "the build's -fmacro-prefix-map");
    // The database itself: the file is read under the name the compiler was given.
    let mut copts = cverif::c::Options::default();
    copts.per_file.push((entry.path.clone(), entry.unit));
    all_proved(
        &check(&mapped, &[entry.path], copts),
        "compilation database with -fmacro-prefix-map",
    );
}

/// A compilation database as a reproducible-build bundle writes it (Trezor's kernel through
/// cverif-hww): the build ran in `embed/proj` on the absolute name of a file under a tree that
/// `-ffile-prefix-map=ROOT/=/` renames, with relative `-I` directories, and a header that falls
/// back to `__FILE__` where the compiler has no `__FILE_NAME__`.  `__FILE__` is the mapped
/// absolute name, as GCC gives it.  The unit's own records (-g) say GCC 12 or later built it,
/// which defines `__FILE_NAME__` (issue #136): the fallback is not read, and the base name the
/// binary holds is proved.  A binary built under another map holds another `__FILE__`
/// (MISMATCH), and its compile unit, named under that map, is not this file's: nothing
/// records which compiler built it, and `__FILE_NAME__` is not_sure (never PROVED).  One
/// built from a file of another name holds other names: MISMATCH.  (See also
/// `file_name_follows_the_recorded_gcc`.)
#[test]
fn file_names_through_an_absolute_file_prefix_map() {
    let root = tmp("fw_fmap");
    let _ = std::fs::remove_dir_all(&root);
    write(
        "fw_fmap/root/rb/core/embed/inc/eh.h",
        "#ifndef __FILE_NAME__\n#define __FILE_NAME__ __FILE__\n#endif\n",
    );
    let text = "#include \"eh.h\"\n\
         void sink(const char *a, const char *f, int line);\n\
         void by_name(void) { sink(\"x\", __FILE_NAME__, __LINE__); }\n\
         void by_file(void) { sink(\"y\", __FILE__, __LINE__); }\n";
    let src = write("fw_fmap/root/rb/core/embed/sys/disp.c", text);
    let other = write("fw_fmap/root/rb/core/embed/sys/disq.c", text);
    let dir = root.join("root/rb/core/embed/proj");
    std::fs::create_dir_all(&dir).unwrap();
    let map = |to: &str| format!("-ffile-prefix-map={}/={to}", root.join("root").display());
    let cc = |tag: &str, file: &Path, to: &str| -> Option<PathBuf> {
        let o = root.join(format!("{tag}.o"));
        let out = cc_cache::output(
            Command::new(GCC[0])
                .current_dir(&dir)
                .args(&GCC[1..])
                .arg(map(to))
                .args(["-I", "../inc", "-Os", "-g", "-c", "-o"])
                .arg(&o)
                .arg(file),
        )
        .ok()?;
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        Some(o)
    };
    let (Some(good), Some(moved), Some(renamed)) = (
        cc("good", &src, "/"),
        cc("moved", &src, "/zz/"),
        cc("renamed", &other, "/"),
    ) else {
        return;
    };
    let db = format!(
        "[{{ \"directory\": {dir:?}, \"arguments\": [\"arm-none-eabi-gcc\", {map:?}, \"-I\", \"../inc\", \"-Os\", \"-g\", \"-c\", \"-o\", \"/x/disp.o\", {file:?}], \"file\": {file:?} }}]",
        dir = dir.display().to_string(),
        map = map("/"),
        file = src.display().to_string(),
    );
    let run = |obj: &Path| {
        let entry = cverif::c::ccdb::parse(&db, &dir).expect("database").remove(0);
        let mut copts = cverif::c::Options::default();
        copts.per_file.push((entry.path.clone(), entry.unit));
        check(obj, &[entry.path], copts)
    };
    let r = run(&good);
    assert_eq!(*status(&r, "by_file"), Status::Proved, "{}", describe(&r));
    assert_eq!(*status(&r, "by_name"), Status::Proved, "{}", describe(&r));
    let r = run(&moved);
    assert!(matches!(status(&r, "by_file"), Status::Mismatch(_)), "{}", describe(&r));
    assert_ne!(*status(&r, "by_name"), Status::Proved, "{}", describe(&r));
    let r = run(&renamed);
    assert!(matches!(status(&r, "by_file"), Status::Mismatch(_)), "{}", describe(&r));
    assert!(matches!(status(&r, "by_name"), Status::Mismatch(_)), "{}", describe(&r));
}

/// Every producer string the image holds (the image-wide ones and each compile unit's),
/// changed by `f`: a record of another build.
fn with_producers(mut image: Image, f: impl Fn(&str) -> String) -> Image {
    image.producer = image.producer.as_deref().map(&f);
    image.meta.producers = image.meta.producers.iter().map(|p| f(p)).collect();
    for u in &mut image.units {
        u.producer = f(&u.producer);
    }
    image
}

/// Issue #136: GCC 12 and later define `__FILE_NAME__`, the base name of the file being
/// preprocessed.  Where the unit's own records say GCC 12 or later built it, a header's
/// `#ifndef __FILE_NAME__` fallback to `__FILE__` is not read: the binary that holds the base
/// name is proved.  Mutants: the same image recording GCC 11 (which has no `__FILE_NAME__`):
/// not_sure (read both ways), never proved; a binary that holds another name (built with
/// `-U__FILE_NAME__`, which GCC does not record: it holds the full name): MISMATCH; the
/// source undefining it itself: the fallback is read, and its binary (the full name) is
/// proved.  Where the
/// records name no compiler, `--compiler gcc-13.3.1` decides it as they would, and
/// `--compiler gcc-11.4.0` leaves it not_sure; a clang record (not taken) leaves it not_sure.
#[test]
fn file_name_follows_the_recorded_gcc() {
    let text = "#ifndef __FILE_NAME__\n#define __FILE_NAME__ __FILE__\n#endif\n\
         void sink(const char *a, const char *f, int line);\n\
         void by_name(void) { sink(\"x\", __FILE_NAME__, __LINE__); }\n";
    let src = write("fn136/fn136.c", text);
    let undef = write("fn136/fn136u.c", &format!("#undef __FILE_NAME__\n{text}"));
    let srcs = std::slice::from_ref(&src);
    let (Some(good), Some(full), Some(bare)) = (
        compile(GCC, &src, "g", &["-Os", "-g"]),
        compile(GCC, &src, "u", &["-Os", "-g", "-U__FILE_NAME__"]),
        compile(GCC, &src, "g0", &["-Os", "-g0"]),
    ) else {
        return;
    };
    let load = |o: &Path| Image::from_elf(&minilib::read(o)).expect("load ELF");
    let not_sure = |r: &Report| {
        matches!(status(r, "by_name"), Status::Inconclusive(w)
            if w.starts_with("not_sure") && w.contains("__FILE_NAME__"))
    };
    let r = check(&good, srcs, Default::default());
    assert_eq!(*status(&r, "by_name"), Status::Proved, "{}", describe(&r));
    // The record of an older GCC: whether it defines it is not taken.
    // ("GNU C17 16.2.1 20260926 -mcpu=... " -> "GNU C17 11.4.0 20260926 -mcpu=...")
    let gcc11 = |p: &str| match p.splitn(4, ' ').collect::<Vec<_>>()[..] {
        ["GNU", lang, _, rest] => format!("GNU {lang} 11.4.0 {rest}"),
        _ => p.to_string(),
    };
    let r = check_image(with_producers(load(&good), gcc11), srcs, Default::default());
    assert!(not_sure(&r), "GCC 11 recorded\n{}", describe(&r));
    // A clang record: not taken either.
    let clang = |p: &str| match p.split_once(" -") {
        Some((_, rest)) if p.starts_with("GNU C") => format!("clang version 18.1.8 -{rest}"),
        _ => p.to_string(),
    };
    let r = check_image(with_producers(load(&good), clang), srcs, Default::default());
    assert_ne!(
        *status(&r, "by_name"),
        Status::Proved,
        "clang recorded\n{}",
        describe(&r)
    );
    // The binary holds the full name: another string.
    let r = check(&full, srcs, Default::default());
    assert!(matches!(status(&r, "by_name"), Status::Mismatch(_)), "{}", describe(&r));
    // The source undefines it: the fallback is read, as GCC read it (the base name,
    // "fn136u.c", would be another string than the full name the binary holds).
    let Some(undef_bin) = compile(GCC, &undef, "g", &["-Os", "-g"]) else {
        return;
    };
    let r = check(&undef_bin, std::slice::from_ref(&undef), Default::default());
    assert_eq!(
        *status(&r, "by_name"),
        Status::Proved,
        "#undef __FILE_NAME__\n{}",
        describe(&r)
    );
    // No records: what cverif's command line says.
    let given = |c: &str| {
        let mut copts = cverif::c::Options::default();
        copts.compiler = cverif::c::target::Compiler::parse(c);
        copts
    };
    let r = check(&bare, srcs, given("gcc-13.3.1"));
    assert_eq!(
        *status(&r, "by_name"),
        Status::Proved,
        "--compiler gcc-13.3.1\n{}",
        describe(&r)
    );
    let r = check(&bare, srcs, given("gcc-11.4.0"));
    assert!(not_sure(&r), "--compiler gcc-11.4.0\n{}", describe(&r));
    let r = check(&bare, srcs, Default::default());
    assert!(not_sure(&r), "nothing recorded\n{}", describe(&r));
}

/// Arrays initialised from wide string literals (`u"..."`, `U"..."`, `L"..."`), as in USB
/// descriptors (Trezor's `legacy/winusb.c`): designated, braced, concatenated, sized by the
/// literal.  The data is compared with the image, and a binary holding another string differs.
#[test]
fn arrays_initialised_from_wide_strings() {
    let text = |name: &str| {
        format!(
            "#include <stdint.h>\n\
             #define NAME u\"{name}\"\n\
             #define DATA u\"{{0263b512-88cb-4136-9613-5c8e109d8ef5}}\\x00\"\n\
             struct feat {{\n  uint32_t dwLength;\n  uint16_t wNameLength;\n  uint16_t name[sizeof(NAME) / 2];\n\
               uint32_t dwPropertyDataLength;\n  uint16_t propertyData[sizeof(DATA) / 2];\n}} __attribute__((packed));\n\
             struct props {{ uint32_t n; struct feat features[1]; }} __attribute__((packed));\n\
             static const struct props desc = {{ .n = 1, .features = {{ {{\n\
               .dwLength = sizeof(struct feat), .wNameLength = sizeof(NAME), .name = NAME,\n\
               .dwPropertyDataLength = sizeof(DATA), .propertyData = DATA, }}, }} }};\n\
             static const uint16_t braced[] = {{ u\"ab\" u\"cd\" }};\n\
             static const uint32_t wide32[8] = U\"\\u00e9t\\u00e9\";\n\
             static const uint16_t pair[] = u\"x\\U0001F600\";\n\
             static const char utf8[] = \"\\u00e9\";\n\
             const void *get(int i) {{ return i == 0 ? (const void *)&desc : i == 1 ? (const void *)braced : i == 2 ? (const void *)pair : i == 3 ? (const void *)utf8 : (const void *)wide32; }}\n\
             unsigned sizes(void) {{ return sizeof(desc) * 100000 + sizeof(braced) * 1000 + sizeof(wide32) * 100 + sizeof(pair) * 10 + sizeof(utf8); }}\n"
        )
    };
    let src = write("winusb_like.c", &text("DeviceInterfaceGUIDs"));
    let Some(obj) = compile(GCC, &src, "w", &["-Os"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    all_proved(&r, "winusb_like.c");
    if let Some(obj) = compile(CLANG, &src, "w", &["-Os"]) {
        let r = check(&obj, std::slice::from_ref(&src), Default::default());
        all_proved(&r, "winusb_like.c (clang)");
    }
    // The same layout holding another name of the same length: the data differs.
    let other = write("winusb_like_other.c", &text("DeviceInterfaceGUIDx"));
    let Some(obj) = compile(GCC, &other, "w", &["-Os"]) else {
        return;
    };
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    assert!(
        !r.data_issues.is_empty(),
        "a different wide string was not noticed\n{}",
        describe(&r)
    );
}

/// `assert` is a no-op where `NDEBUG` is defined when `<assert.h>` is included (C11 7.2), with
/// cverif's own header as with the C library's: a build with `-DNDEBUG` (Trezor's) has no
/// assertion calls, and its functions are proved; read without `NDEBUG`, the source's
/// assertion call is still a difference.
#[test]
fn assertions_under_ndebug() {
    let src = write(
        "fw_ndebug.c",
        "#include <assert.h>\n\
         int pick(int c, int a, int b) { assert(c == 0 || c == 1); return c ? a : b; }\n",
    );
    let Some(obj) = compile(GCC, &src, "n", &["-O2", "-DNDEBUG"]) else {
        return;
    };
    let mut copts = cverif::c::Options::default();
    copts.defines = vec![("NDEBUG".into(), "1".into())];
    let r = check(&obj, std::slice::from_ref(&src), copts);
    all_proved(&r, "fw_ndebug.c with NDEBUG");
    let r = check(&obj, std::slice::from_ref(&src), Default::default());
    assert!(
        matches!(status(&r, "pick"), Status::Mismatch(_)),
        "an assertion the binary does not make was accepted\n{}",
        describe(&r)
    );
}

const COLOR: &str = r#"
    typedef unsigned int lanes __attribute__((vector_size(16)));
    lanes rgba(unsigned gray, unsigned opacity) {
        return (lanes){gray, gray, gray, opacity};
    }
    unsigned first(unsigned gray) { return gray; }
"#;

/// A 128-bit containerized vector comes back in r0-r3 (#169). Change one
/// register at a time in GCC's Thumb-1 sequence, including the untouched r0.
#[test]
fn vector_return_lanes() {
    let src = [write("color.c", COLOR)];
    // movs r3,r1 / movs r1,r0 / movs r2,r0 / bx lr / bx lr
    let code = [11, 0, 1, 0, 2, 0, 0x70, 0x47, 0x70, 0x47];
    let image = || Image::from_raw(&code, 0x1000, "00001000 T rgba\n00001008 T first\n").unwrap();
    let r = check_image(image(), &src, Default::default());
    for name in ["rgba", "first"] {
        assert_eq!(status(&r, name), &Status::Proved, "{}", describe(&r));
    }
    for i in 0..4 {
        let mut changed = code.to_vec();
        changed.splice(6..6, [1, 0x30 + i]); // adds ri, #1
        let img = Image::from_raw(&changed, 0x1000, "00001000 T rgba\n0000100a T first\n").unwrap();
        let r = check_image(img, &src, Default::default());
        assert!(
            matches!(status(&r, "rgba"), Status::Mismatch(why) if why.contains(&format!("lane {i} (r{i})"))),
            "{}",
            describe(&r)
        );
        assert_eq!(status(&r, "first"), &Status::Proved);
    }
    let c23 = COLOR.replace("__attribute__((vector_size(16)))", "[[gnu::vector_size(16)]]");
    let r = check_image(image(), &[write("color_c23.c", &c23)], Default::default());
    assert_eq!(status(&r, "rgba"), &Status::Proved);
    let mut hard = image();
    hard.hard_float = true;
    let r = check_image(hard, &src, Default::default());
    assert!(matches!(status(&r, "rgba"), Status::Unsupported(why) if why.contains("hard-float")));
    assert_eq!(status(&r, "first"), &Status::Proved);
}

/// Check the layout, a parameter split between r2-r3 and the stack, and the
/// different convention for structures, even one containing only a vector.
#[test]
fn vector_base_aapcs() {
    let rest = r#"
        typedef int __attribute__((__vector_size__(4*sizeof(int)))) signed_lanes;
        unsigned layout(void) { return sizeof(lanes) + 100 * _Alignof(lanes); }
        signed_lanes partial(int a, int b) {
            signed_lanes s = {a, b};
            return s;
        }
        lanes split(unsigned x, lanes a) { return a; }
        struct plain { unsigned r,g,b,a; };
        struct plain record(unsigned x, unsigned y) { return (struct plain){x,x,x,y}; }
        struct wrap { lanes v; };
        struct wrap wrapped(unsigned x, unsigned y) { return (struct wrap){{x,x,x,y}}; }
        lanes sum(lanes a, lanes b) { return a + b; }
        extern lanes opaque(void);
        lanes caller(void) { return opaque(); }
    "#;
    let src = [write("vector_base_aapcs.c", &format!("{COLOR}{rest}"))];
    for cc in [&["arm-none-eabi-gcc"][..], &["clang", "--target=arm-none-eabi"][..]] {
        let flags = ["-mcpu=cortex-m0", "-mthumb", "-mfloat-abi=soft", "-Os"];
        let Some(obj) = compile(cc, &src[0], "os", &flags) else {
            continue;
        };
        let r = check(&obj, &src, Default::default());
        for name in [
            "rgba", "first", "layout", "partial", "split", "record", "wrapped", "caller",
        ] {
            assert_eq!(status(&r, name), &Status::Proved, "{}\n{}", cc[0], describe(&r));
        }
        assert!(matches!(status(&r, "sum"), Status::Unsupported(_)), "{}", describe(&r));
    }
}

/// The base procedure call standard, and the three floating-point targets with
/// the hard-float variant: neither has Advanced SIMD.
const BASE: [&[&str]; 3] = [
    &["-mcpu=cortex-m0", "-mfloat-abi=soft"],
    &["-mcpu=cortex-m3", "-mfloat-abi=soft"],
    &["-mcpu=cortex-m4", "-mfloat-abi=soft"],
];
const HARD: [&[&str]; 3] = [
    &["-mcpu=cortex-m4", "-mfpu=fpv4-sp-d16", "-mfloat-abi=hard"],
    &["-mcpu=cortex-m7", "-mfpu=fpv5-d16", "-mfloat-abi=hard"],
    &["-mcpu=cortex-m33", "-mfpu=fpv5-sp-d16", "-mfloat-abi=hard"],
];

/// Every build of `text` for the vector tests: GCC and clang, Cortex-M0, M3 and
/// M4 under the base procedure call standard, at each of `levels`.
fn vector_builds(name: &str, text: &str, levels: &[&str]) -> Vec<(String, PathBuf)> {
    vector_builds_for(name, text, levels, &BASE)
}

/// GCC's and clang's builds of `text` for each of `targets` at each of `levels`.
fn vector_builds_for(name: &str, text: &str, levels: &[&str], targets: &[&[&str]]) -> Vec<(String, PathBuf)> {
    let src = write(name, text);
    let mut out = Vec::new();
    for cc in [
        &["arm-none-eabi-gcc", "-mthumb"][..],
        &["clang", "--target=arm-none-eabi"][..],
    ] {
        for target in targets {
            for level in levels {
                let tag = format!("{}{level}", target.concat());
                let flags: Vec<&str> = target.iter().chain([level]).copied().collect();
                if let Some(obj) = compile(cc, &src, &tag, &flags) {
                    out.push((format!("{} {} {level}", cc[0], target.join(" ")), obj));
                }
            }
        }
    }
    out
}

const LEVELS: [&str; 6] = ["-O0", "-O1", "-O2", "-O3", "-Os", "-Og"];

/// Build `text` with `from` replaced by `to` and check it against `text`
/// itself: `wrong` must be a mismatch, every other function proved.
fn vector_mutant(name: &str, text: &str, change: (&str, &str), wrong: &str) {
    vector_mutant_for(name, text, change, wrong, &BASE);
}

fn vector_mutant_for(name: &str, text: &str, (from, to): (&str, &str), wrong: &str, targets: &[&[&str]]) {
    assert_eq!(text.matches(from).count(), 1, "{from}");
    let src = [write(&format!("{name}.c"), text)];
    for (build, obj) in vector_builds_for(
        &format!("{name}_not_{wrong}.c"),
        &text.replace(from, to),
        &["-O0", "-Os", "-O2"],
        targets,
    ) {
        let r = check(&obj, &src, Default::default());
        for f in &r.funcs {
            if f.name == wrong {
                assert!(
                    matches!(f.status, Status::Mismatch(_)),
                    "{build}: {to}\n{}",
                    describe(&r)
                );
            } else {
                assert_eq!(f.status, Status::Proved, "{build}: {to}: {}\n{}", f.name, describe(&r));
            }
        }
    }
}

const LANES: &str = r#"
    typedef unsigned int lanes __attribute__((vector_size(16)));
    typedef int pair __attribute__((vector_size(8)));
    struct box { int tag; lanes v; unsigned after; };
    lanes shared;
    unsigned pick3(lanes v) { return v[3]; }
    unsigned pick(lanes v, unsigned i) { return v[i]; }
    unsigned pick_masked(lanes v, unsigned i) { return v[i & 3]; }
    int pick_signed(pair v, int i) { return v[i] - v[1]; }
    lanes put2(lanes v, unsigned x) { v[2] = x; return v; }
    lanes put(lanes v, unsigned x, unsigned i) { v[i] = x; return v; }
    pair bump(pair v) { v[1] += 5; return v; }
    void store_shared(unsigned x) { shared[1] = x; }
    unsigned load_shared(unsigned i) { return shared[i]; }
    unsigned boxed(struct box *b, unsigned i) { return b->v[i] + b->after; }
    void set_boxed(struct box *b, unsigned x) { b->v[3] = x; }
    unsigned total(lanes v) { unsigned s = 0; for (unsigned i = 0; i < 4; i++) s += v[i]; return s; }
    unsigned through(lanes *p) { return (*p)[2]; }
    unsigned layout(void) { return sizeof(pair) + 100 * _Alignof(pair) + 10000 * sizeof(struct box); }
"#;

/// A subscript on a GNU vector reads or writes one lane, with a constant or a
/// variable index (#182). A binary that uses another lane is a mismatch.
#[test]
fn vector_lane_subscripts() {
    let src = [write("lanes.c", LANES)];
    for (build, obj) in vector_builds("lanes.c", LANES, &LEVELS) {
        all_proved(&check(&obj, &src, Default::default()), &build);
    }
    let mutants = [
        ("return v[3]", "return v[2]", "pick3"),
        ("return v[i];", "return v[i ^ 1];", "pick"),
        ("v[i & 3]", "v[i & 1]", "pick_masked"),
        ("v[i] - v[1]", "v[i] - v[0]", "pick_signed"),
        ("v[2] = x", "v[1] = x", "put2"),
        ("v[i] = x", "v[3 - i] = x", "put"),
        ("v[1] += 5", "v[0] += 5", "bump"),
        ("shared[1] = x", "shared[2] = x", "store_shared"),
        ("return shared[i]", "return shared[i ^ 2]", "load_shared"),
        ("b->v[i] + b->after", "b->v[i ^ 3] + b->after", "boxed"),
        ("b->v[3] = x", "b->after = x", "set_boxed"),
        ("s += v[i]", "s += v[i | 1]", "total"),
        ("(*p)[2]", "(*p)[1]", "through"),
    ];
    for (from, to, wrong) in mutants {
        vector_mutant("lanes", LANES, (from, to), wrong);
    }
}

/// GCC lets an access to a vector, or to one of its lanes, overlap any object of
/// the lane type: it reloads `q` after the store here. A binary that keeps the
/// value it stored is wrong, also in a member of another structure.
#[test]
fn vector_aliases_lane_type() {
    let text = r#"
        typedef unsigned int lanes __attribute__((vector_size(16)));
        struct words { unsigned a[4]; };
        unsigned whole(lanes *p, struct words *q) { q->a[0] = 1; *p = (lanes){0, 0, 0, 0}; return q->a[0]; }
        unsigned lane(lanes *p, struct words *q) { q->a[0] = 1; (*p)[0] = 0; return q->a[0]; }
        unsigned plain(lanes *p, unsigned *q) { *q = 1; (*p)[1] = 0; return *q; }
    "#;
    let src = [write("vector_alias.c", text)];
    let kept = text
        .replace("return q->a[0]", "return 1")
        .replace("return *q", "return 1");
    let wrong = write("vector_alias_kept.c", &kept);
    for cc in [GCC, CLANG] {
        for level in ["-O2", "-Os"] {
            let Some(obj) = compile(cc, &src[0], level, &[level]) else {
                continue;
            };
            all_proved(&check(&obj, &src, Default::default()), cc[0]);
            let Some(obj) = compile(cc, &wrong, level, &[level]) else {
                continue;
            };
            let r = check(&obj, &src, Default::default());
            for name in ["whole", "lane", "plain"] {
                assert!(
                    matches!(status(&r, name), Status::Mismatch(_)),
                    "{} {level}: {name}\n{}",
                    cc[0],
                    describe(&r)
                );
            }
        }
    }
}

/// A subscript out of range is undefined: the binary may do anything there
/// (clang reduces the index modulo the number of lanes).
#[test]
fn vector_subscript_out_of_range() {
    let src = [write("lanes_in_range.c", LANES)];
    let masked = LANES.replace("return v[i];", "return v[i & 3];");
    for (build, obj) in vector_builds("lanes_masked.c", &masked, &["-O0", "-Os", "-O2"]) {
        all_proved(&check(&obj, &src, Default::default()), &build);
    }
}

const CALLS: &str = r#"
    typedef unsigned int lanes __attribute__((vector_size(16)));
    typedef unsigned int pair __attribute__((vector_size(8)));
    #define OUT __attribute__((noinline, noclone, noipa))
    OUT lanes rgba(unsigned gray, unsigned opacity) { return (lanes){gray, gray, gray, opacity}; }
    OUT pair swap(unsigned a, unsigned b) { return (pair){b, a}; }
    extern lanes ext4(unsigned a);
    extern pair ext2(unsigned a);
    extern unsigned take4(lanes v);
    extern unsigned take_split(unsigned a, lanes v);
    extern unsigned take_stack(unsigned a, unsigned b, unsigned c, lanes v);
    extern unsigned take2(unsigned a, pair v);
    unsigned alpha(unsigned gray, unsigned opacity) {
        lanes pixel = rgba(gray, opacity);
        return pixel[3];
    }
    unsigned alpha_bytes(unsigned gray, unsigned opacity) {
        lanes pixel = rgba(gray, opacity);
        unsigned words[4];
        __builtin_memcpy(words, &pixel, sizeof words);
        return words[3] + words[0];
    }
    unsigned weighted(unsigned gray, unsigned opacity) {
        lanes p = rgba(gray, opacity);
        return p[0] + 2 * p[1] + 3 * p[2] + 4 * p[3];
    }
    unsigned lane_of(unsigned a, unsigned i) { lanes p = ext4(a); return p[i]; }
    unsigned second(unsigned a, unsigned b) { pair p = swap(a, b); return p[1] - 2 * p[0]; }
    unsigned high_word(unsigned a) { return ext2(a)[1]; }
    lanes forward(unsigned a) { return ext4(a + 1); }
    lanes merge(unsigned a) { lanes x = ext4(a); lanes y = ext4(a + 1); x[1] = y[2]; return x; }
    unsigned pass4(unsigned a) { return take4((lanes){a, 2, 3, 4}); }
    unsigned pass_split(unsigned a) { return take_split(9, (lanes){a, 2, 3, 4}); }
    unsigned pass_stack(unsigned a) { return take_stack(9, 8, 7, (lanes){a, 5, 6, 4}); }
    unsigned pass2(unsigned a) { return take2(9, (pair){a, 2}); }
    unsigned chain(unsigned a) { return take4(ext4(a)); }
    unsigned param_split(unsigned a, lanes v) { return v[3] - a; }
    unsigned param_stack(unsigned a, unsigned b, unsigned c, lanes v, unsigned i) { return v[i] + a; }
"#;

/// Base AAPCS32 returns a 64-bit vector in r0-r1 and a 128-bit one in r0-r3,
/// and passes them like 8-byte aligned integers of that size: in core
/// registers from an even one, split with the stack, or on the stack (#182).
/// A caller is checked against the callee's source, whatever the callee's code.
#[test]
fn vector_calls_base_aapcs() {
    let src = [write("vcalls.c", CALLS)];
    for (build, obj) in vector_builds("vcalls.c", CALLS, &LEVELS) {
        all_proved(&check(&obj, &src, Default::default()), &build);
    }
    let mutants = [
        // The caller reads another lane.
        ("return pixel[3]", "return pixel[2]", "alpha"),
        ("return words[3]", "return words[2]", "alpha_bytes"),
        ("4 * p[3]", "4 * p[1]", "weighted"),
        ("p[1] - 2 * p[0]", "p[0] - 2 * p[1]", "second"),
        ("ext2(a)[1]", "ext2(a)[0]", "high_word"),
        ("x[1] = y[2]", "x[1] = y[3]", "merge"),
        // The callee puts a value in another lane: its callers still match its source.
        ("{gray, gray, gray, opacity}", "{gray, gray, opacity, gray}", "rgba"),
        ("return (pair){b, a}", "return (pair){a, b}", "swap"),
        // An argument's lanes in another order.
        ("take4((lanes){a, 2, 3, 4})", "take4((lanes){a, 2, 4, 3})", "pass4"),
        (
            "take_split(9, (lanes){a, 2, 3, 4})",
            "take_split(9, (lanes){2, a, 3, 4})",
            "pass_split",
        ),
        ("(lanes){a, 5, 6, 4}", "(lanes){a, 5, 4, 6}", "pass_stack"),
        ("(pair){a, 2}", "(pair){2, a}", "pass2"),
        ("v[3] - a", "v[2] - a", "param_split"),
        ("v[i] + a", "v[i ^ 1] + a", "param_stack"),
    ];
    for (from, to, wrong) in mutants {
        vector_mutant("vcalls", CALLS, (from, to), wrong);
    }
}

const HARD_CALLS: &str = r#"
    extern unsigned take_mixed(float f, lanes v, float g, pair w, double d, unsigned i);
    extern unsigned take_many(lanes a, lanes b, lanes c, float f, lanes d, lanes e, pair p, unsigned i);
    extern lanes var4(unsigned a, ...);
    unsigned pass_mixed(unsigned a, float f) {
        return take_mixed(f, (lanes){a, 5, 6, 4}, 2.5f, (pair){7, a}, 1.5, a + 1);
    }
    unsigned pass_many(unsigned a, lanes v) {
        return take_many(v, (lanes){a, 1, 2, 3}, v, 1.5f, (lanes){4, a, 5, 6}, (lanes){7, 8, a, 9}, (pair){a, 10}, a);
    }
    unsigned pass_var(unsigned a) { return var4(a, (pair){a, 3}, (lanes){1, 2, 3, a})[2]; }
    unsigned param_mixed(float f, lanes v, float g, pair w, double d, unsigned i) {
        return v[i & 3] + w[1] + (unsigned)(f + g);
    }
    unsigned param_many(lanes a, lanes b, lanes c, float f, lanes d, lanes e, pair p, unsigned i) {
        return a[0] + b[1] + c[2] + d[3] + e[i & 3] + p[1] + (unsigned)f;
    }
"#;

/// The image `obj` without what names its compiler.
fn anonymous(obj: &Path) -> Image {
    let mut image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    image.comment = None;
    image.producer = None;
    image.meta.producers.clear();
    image.units.clear();
    image
}

/// Under the hard-float variant GCC treats a vector as the procedure call
/// standard's containerized vector: 8 bytes in a D register, 16 in a Q register
/// (d0-d1 for a result), with floats back-filling and the stack once the
/// registers are used up. Without Advanced SIMD clang keeps to core registers,
/// as under the base standard. Each is followed where the image names its
/// compiler; a variadic callee uses the base standard with both.
#[test]
fn vector_calls_hard_float() {
    let text = format!("{CALLS}{HARD_CALLS}");
    let src = [write("vcalls_hard.c", &text)];
    for (build, obj) in vector_builds_for("vcalls_hard.c", &text, &LEVELS, &HARD) {
        all_proved(&check(&obj, &src, Default::default()), &build);
    }
    let mutants = [
        ("return pixel[3]", "return pixel[2]", "alpha"),
        ("return words[3]", "return words[2]", "alpha_bytes"),
        ("4 * p[3]", "4 * p[1]", "weighted"),
        ("p[1] - 2 * p[0]", "p[0] - 2 * p[1]", "second"),
        ("ext2(a)[1]", "ext2(a)[0]", "high_word"),
        ("x[1] = y[2]", "x[1] = y[3]", "merge"),
        ("{gray, gray, gray, opacity}", "{gray, gray, opacity, gray}", "rgba"),
        ("return (pair){b, a}", "return (pair){a, b}", "swap"),
        ("take4((lanes){a, 2, 3, 4})", "take4((lanes){a, 2, 4, 3})", "pass4"),
        (
            "take_split(9, (lanes){a, 2, 3, 4})",
            "take_split(9, (lanes){2, a, 3, 4})",
            "pass_split",
        ),
        ("(lanes){a, 5, 6, 4})", "(lanes){a, 5, 4, 6})", "pass_stack"),
        ("(pair){a, 2}", "(pair){2, a}", "pass2"),
        ("v[3] - a", "v[2] - a", "param_split"),
        ("v[i] + a", "v[i ^ 1] + a", "param_stack"),
        ("(pair){7, a}", "(pair){a, 7}", "pass_mixed"),
        ("2.5f, (pair)", "2.0f, (pair)", "pass_mixed"),
        ("(lanes){7, 8, a, 9}", "(lanes){7, a, 8, 9}", "pass_many"),
        ("(pair){a, 10}", "(pair){10, a}", "pass_many"),
        ("(lanes){1, 2, 3, a})[2]", "(lanes){1, 2, 3, a})[3]", "pass_var"),
        ("(pair){a, 3}", "(pair){3, a}", "pass_var"),
        ("v[i & 3] + w[1]", "v[i & 3] + w[0]", "param_mixed"),
        ("d[3] + e[i & 3]", "d[2] + e[i & 3]", "param_many"),
        ("e[i & 3] + p[1]", "e[i & 3] + p[0]", "param_many"),
    ];
    for (from, to, wrong) in mutants {
        vector_mutant_for("vcalls_hard", &text, (from, to), wrong, &HARD);
    }
}

/// GCC and clang pass vectors differently under the hard-float variant, so an
/// image that does not name its compiler is not judged, unless cverif is told
/// (`--compiler`). Told the wrong one, nothing that reads a vector is proved.
/// An aggregate of vectors is a co-processor register candidate too, which is
/// not modelled.
#[test]
fn vector_calls_hard_float_compiler() {
    let more = r#"
        struct two { pair a, b; };
        unsigned both(unsigned x, struct two t) { return t.a[0] + t.b[1] + x; }
        struct two make_two(unsigned x) { return (struct two){{x, 1}, {2, x}}; }
    "#;
    let text = format!("{CALLS}{more}");
    let src = [write("vcalls_whose.c", &text)];
    let with_vectors = [
        "rgba",
        "swap",
        "lane_of",
        "high_word",
        "forward",
        "merge",
        "pass4",
        "pass_split",
        "pass_stack",
        "pass2",
        "chain",
        "param_split",
        "param_stack",
    ];
    let gcc = cverif::c::target::Compiler::Gcc(16, 2, 1);
    let clang = cverif::c::target::Compiler::Clang(22, 1, 8);
    for (build, obj) in vector_builds_for("vcalls_whose.c", &text, &["-O0", "-O2"], &HARD[..1]) {
        let (own, other) = if build.starts_with("clang") {
            (clang, gcc)
        } else {
            (gcc, clang)
        };
        let r = check(&obj, &src, Default::default());
        for name in ["both", "make_two"] {
            assert!(
                matches!(status(&r, name), Status::Unsupported(why) if why.contains("or vector under the hard-float calling convention")),
                "{build}: {name}\n{}",
                describe(&r)
            );
        }
        let r = check_image(anonymous(&obj), &src, Default::default());
        for f in &r.funcs {
            if with_vectors.contains(&&*f.name) {
                assert!(
                    matches!(&f.status, Status::Unsupported(why) if why.contains(
                        "GCC and clang pass vectors differently under the hard-float convention and the compiler is not known"
                    )),
                    "{build}: {}\n{}",
                    f.name,
                    describe(&r)
                );
            } else if !["both", "make_two"].contains(&&*f.name) {
                // (The callee's code is followed where the call cannot be compared.)
                assert_eq!(f.status, Status::Proved, "{build}: {}\n{}", f.name, describe(&r));
            }
        }
        let told = |compiler| {
            let mut copts = cverif::c::Options::default();
            copts.compiler = Some(compiler);
            check_image(anonymous(&obj), &src, copts)
        };
        let r = told(own);
        for name in with_vectors {
            assert_eq!(status(&r, name), &Status::Proved, "{build}: {name}\n{}", describe(&r));
        }
        // (A result handed on untouched is right under both, and GCC builds a vector in
        // r0-r3 before it moves it to d0-d1: only what reads one tells them apart.)
        let r = told(other);
        for name in ["lane_of", "high_word", "param_split", "param_stack"] {
            assert!(
                !matches!(status(&r, name), Status::Proved),
                "{build} read as the other compiler's: {name}"
            );
        }
        // (What the image itself says is not replaced by what cverif is told.)
        let mut copts = cverif::c::Options::default();
        copts.compiler = Some(other);
        let r = check(&obj, &src, copts);
        for name in with_vectors {
            assert_eq!(status(&r, name), &Status::Proved, "{build}: {name}\n{}", describe(&r));
        }
    }
}

const LANE_TYPES: &str = r#"
    typedef unsigned char b16 __attribute__((vector_size(16)));
    typedef signed char b8 __attribute__((vector_size(8)));
    typedef unsigned short h8 __attribute__((vector_size(16)));
    typedef short h4 __attribute__((vector_size(8)));
    typedef unsigned long long q2 __attribute__((vector_size(16)));
    typedef long long q1 __attribute__((vector_size(8)));
    typedef unsigned int lanes __attribute__((vector_size(16)));
    struct box { char tag; h4 v; unsigned char after; b16 w; q2 x; };
    h8 shared;
    unsigned layout(void) {
        return sizeof(b16) + 100 * _Alignof(b16) + 10000 * _Alignof(h4) + 1000000 * _Alignof(q1)
            + 10000000 * sizeof(struct box) + sizeof(b8) + sizeof(h8) + sizeof(q2);
    }
    void store_shared(unsigned short x) { shared[5] = x; }
    unsigned load_shared(unsigned i) { return shared[i]; }
    unsigned boxed(struct box *b, unsigned i) { return b->v[i & 3] + b->after + (unsigned)b->x[1]; }
    unsigned boxed_bytes(struct box *b, unsigned i) { return b->w[i & 15]; }
    void set_boxed(struct box *b, short x, unsigned i) { b->v[i] = x; b->w[15] = (unsigned char)x; b->x[0] = i; }
    unsigned through(b16 *p) { return (*p)[9]; }
    int signed_through(b8 *p, h4 *q, unsigned i) { return (*p)[i] + (*q)[1]; }
    void copy(h8 *to, const h8 *from) { *to = *from; }
    void recast(h8 *to, const b16 *from) { *to = (h8)*from; }
    unsigned bytes(unsigned x, unsigned i) { b16 v = {x, x >> 8, x >> 16, x >> 24}; return v[i & 15]; }
    unsigned long long pickq(q2 v, unsigned i) { return v[i]; }
    long long pickq1(unsigned a, q1 v) { return v[0] + a; }
    q2 putq(q2 v, unsigned long long x) { v[1] = x; return v; }
    q1 makeq1(long long x) { return (q1){x}; }
    extern unsigned long long takeq(unsigned a, q2 v, q1 w);
    extern q2 extq(unsigned a);
    unsigned long long callq(unsigned long long a) { return takeq(1, (q2){a, 5}, (q1){a + 1}); }
    unsigned long long highq(unsigned a) { return extq(a)[1]; }
    lanes halves(q2 v) { return (lanes)v; }
    unsigned pickb(b16 v, unsigned i) { return v[i]; }
    int pickb8(unsigned a, b8 v) { return v[5] - v[0]; }
    unsigned pickh(h8 v, unsigned i) { return v[i] + v[7]; }
    int pickh4(h4 v, unsigned i) { return v[i]; }
    b16 putb(b16 v, unsigned char x, unsigned i) { v[i] = x; return v; }
    h4 puth(h4 v, short x) { v[2] = x; return v; }
    h8 makeh(unsigned short a, unsigned short b) { return (h8){a, b, a, a, a, b, b, b}; }
    b8 makeb(signed char a, signed char b) { return (b8){a, b, a, a, a, b, b, b}; }
    extern h8 exth(unsigned a);
    extern unsigned takeb(unsigned a, b16 v, unsigned c);
    unsigned callh(unsigned a) { return exth(a)[6]; }
    unsigned callb(unsigned char a) { return takeb(1, (b16){a, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, a}, 7); }
    h8 cast(b16 v) { return (h8)v; }
"#;

/// The functions of `LANE_TYPES` that take, return or pass a vector of 8- or
/// 16-bit lanes.
const NARROW_CALLS: [&str; 11] = [
    "pickb", "pickb8", "pickh", "pickh4", "putb", "puth", "makeh", "makeb", "callh", "callb", "cast",
];

/// The verdicts on `obj`, a build of `LANE_TYPES` (or of it with `wrong`
/// changed): everything is proved, but that clang passes each 8- or 16-bit lane
/// as a word of its own, which is not followed.
fn lane_types_verdicts(build: &str, obj: &Path, src: &[PathBuf], wrong: Option<&str>) {
    let r = check(obj, src, Default::default());
    for f in &r.funcs {
        if build.starts_with("clang") && NARROW_CALLS.contains(&&*f.name) {
            assert!(
                matches!(&f.status, Status::Unsupported(why) if why.contains("clang passes each lane as a word of its own")),
                "{build}: {}\n{}",
                f.name,
                describe(&r)
            );
        } else if Some(&*f.name) == wrong {
            assert!(
                matches!(f.status, Status::Mismatch(_)),
                "{build}: {}\n{}",
                f.name,
                describe(&r)
            );
        } else {
            assert_eq!(f.status, Status::Proved, "{build}: {}\n{}", f.name, describe(&r));
        }
    }
}

/// Lanes of 8, 16 and 64 bits: the layout (8-byte alignment whatever the lane),
/// subscripts, copies and casts with both compilers. In calls GCC packs the
/// lanes into the words of the vector, in core registers or, with hard float,
/// in d0-d7; clang does so for 64-bit lanes only. A binary that uses another
/// lane is a mismatch.
#[test]
fn vector_lane_types() {
    let src = [write("lane_types.c", LANE_TYPES)];
    let targets = [BASE[0], BASE[1], HARD[0], HARD[1]];
    for (build, obj) in vector_builds_for("lane_types.c", LANE_TYPES, &LEVELS, &targets) {
        lane_types_verdicts(&build, &obj, &src, None);
    }
    let mutants = [
        ("shared[5] = x", "shared[4] = x", "store_shared"),
        ("return shared[i]", "return shared[i ^ 1]", "load_shared"),
        ("b->w[i & 15]", "b->w[i & 7]", "boxed_bytes"),
        ("b->v[i & 3] + b->after", "b->v[i & 1] + b->after", "boxed"),
        ("(unsigned)b->x[1]", "(unsigned)b->x[0]", "boxed"),
        (
            "b->w[15] = (unsigned char)x",
            "b->w[14] = (unsigned char)x",
            "set_boxed",
        ),
        ("b->v[i] = x", "b->v[i ^ 2] = x", "set_boxed"),
        ("(*p)[9]", "(*p)[8]", "through"),
        ("(*p)[i] + (*q)[1]", "(*p)[i] + (*q)[2]", "signed_through"),
        (
            "{x, x >> 8, x >> 16, x >> 24}",
            "{x, x >> 16, x >> 8, x >> 24}",
            "bytes",
        ),
        (
            "pickq(q2 v, unsigned i) { return v[i]; }",
            "pickq(q2 v, unsigned i) { return v[i ^ 1]; }",
            "pickq",
        ),
        ("return v[0] + a", "return v[0] - a", "pickq1"),
        ("v[1] = x; return v", "v[0] = x; return v", "putq"),
        ("(q2){a, 5}", "(q2){5, a}", "callq"),
        ("(q1){a + 1}", "(q1){a + 2}", "callq"),
        ("extq(a)[1]", "extq(a)[0]", "highq"),
        (
            "pickb(b16 v, unsigned i) { return v[i]; }",
            "pickb(b16 v, unsigned i) { return v[i ^ 4]; }",
            "pickb",
        ),
        ("v[5] - v[0]", "v[4] - v[0]", "pickb8"),
        ("v[i] + v[7]", "v[i] + v[6]", "pickh"),
        (
            "pickh4(h4 v, unsigned i) { return v[i]; }",
            "pickh4(h4 v, unsigned i) { return v[i ^ 1]; }",
            "pickh4",
        ),
        ("v[i] = x; return v", "v[i ^ 8] = x; return v", "putb"),
        ("v[2] = x; return v", "v[3] = x; return v", "puth"),
        ("(h8){a, b, a, a, a, b, b, b}", "(h8){a, b, a, a, b, a, b, b}", "makeh"),
        ("(b8){a, b, a, a, a, b, b, b}", "(b8){a, b, a, a, a, b, b, a}", "makeb"),
        ("exth(a)[6]", "exth(a)[5]", "callh"),
        ("12, 13, 14, a}", "12, 13, a, 14}", "callb"),
    ];
    for (from, to, wrong) in mutants {
        assert_eq!(LANE_TYPES.matches(from).count(), 1, "{from}");
        let changed = LANE_TYPES.replace(from, to);
        let name = format!("lane_types_not_{wrong}.c");
        for (build, obj) in vector_builds_for(&name, &changed, &["-O0", "-Os", "-O2"], &[BASE[0], HARD[0]]) {
            lane_types_verdicts(&format!("{build}: {to}"), &obj, &src, Some(wrong));
        }
    }
}

/// What is not modelled of a vector is named for what it is.
#[test]
fn vector_diagnostics() {
    let text = r#"
        typedef unsigned int lanes __attribute__((vector_size(16)));
        typedef unsigned int pair __attribute__((vector_size(8)));
        lanes add(lanes a, lanes b) { return a + b; }
        lanes negate(lanes a) { return -a; }
        lanes invert(lanes a) { return ~a; }
        lanes scale(lanes a, unsigned b) { return a * b; }
        unsigned long long bits(unsigned a) { return (unsigned long long)(pair){a, 1}; }
        unsigned lane(lanes a) { return a[1]; }
    "#;
    let src = [write("vector_diagnostics.c", text)];
    // (Neither compiler accepts this one.)
    let more = format!("{text}unsigned by_vector(lanes a, lanes i) {{ return a[i]; }}\n");
    let all = [write("vector_diagnostics_all.c", &more)];
    let prog = cverif::c::parse_files(&all, &Default::default()).unwrap();
    let why = |name: &str| {
        let f = prog.funcs.iter().find(|f| &*f.name == name).unwrap();
        f.unsupported.clone().unwrap_or_default()
    };
    assert!(
        why("add").contains("vector operator + is not modelled"),
        "{}",
        why("add")
    );
    assert!(
        why("negate").contains("vector operator - is not modelled"),
        "{}",
        why("negate")
    );
    assert!(
        why("invert").contains("vector operator ~ is not modelled"),
        "{}",
        why("invert")
    );
    assert!(
        why("scale").contains("vector operator * is not modelled"),
        "{}",
        why("scale")
    );
    assert!(
        why("by_vector").contains("subscript with a vector as the index"),
        "{}",
        why("by_vector")
    );
    assert_eq!(why("lane"), "");
    let Some(obj) = compile(
        &["arm-none-eabi-gcc", "-mthumb", "-mcpu=cortex-m0"],
        &src[0],
        "os",
        &["-Os"],
    ) else {
        return;
    };
    let r = check(&obj, &src, Default::default());
    assert!(
        matches!(status(&r, "bits"), Status::Unsupported(why) if why.contains("cast between a vector and another type")),
        "{}",
        describe(&r)
    );
    assert_eq!(status(&r, "lane"), &Status::Proved, "{}", describe(&r));
}

/// GNU attributes that change what a declaration means where the model does not represent
/// that meaning are refused, by name, and so is an attribute the front end does not know: a
/// unit declaring an object or a type with one is not read (a function with one in its body
/// is unsupported, see `hww::gnu_attributes`).  Those that change nothing the program does
/// are read and dropped.
#[test]
fn gnu_attributes_refused() {
    let refused = [
        ("typedef int i64 __attribute__((mode(DI)));\n", "mode"),
        ("typedef unsigned char u8 __attribute__((__mode__(__QI__)));\n", "mode"),
        ("typedef int v1 __attribute__((vector_size(4)));\n", "vector_size"),
        ("typedef int v8 __attribute__((vector_size(32)));\n", "vector_size"),
        ("typedef _Bool v8 __attribute__((vector_size(8)));\n", "vector_size"),
        ("typedef double v2 __attribute__((vector_size(16)));\n", "vector_size"),
        ("typedef float v4 __attribute__((vector_size(16)));\n", "vector_size"),
        (
            "struct __attribute__((scalar_storage_order(\"big-endian\"))) be { unsigned v; };\n",
            "scalar_storage_order",
        ),
        (
            "typedef union __attribute__((transparent_union)) { int *i; long *l; } u;\n",
            "transparent_union",
        ),
        ("int f(int) __attribute__((pcs(\"aapcs\")));\n", "pcs"),
        ("int f(int a) __attribute__((optimize(\"wrapv\")));\n", "wrapv"),
        (
            "int f(int a) __attribute__((optimize(\"-ffast-math\")));\n",
            "fast-math",
        ),
        ("int f(int a) __attribute__((optimize(\"Ofast\")));\n", "Ofast"),
        ("int b;\nextern int a __attribute__((alias(\"b\")));\n", "alias"),
        ("int x __attribute__((noinit));\n", "noinit"),
        ("int x __attribute__((frobnicate));\n", "frobnicate"),
        // (The alignment of a scalar typedef: refused where it is named, issue #113.)
        ("typedef int T __attribute__((aligned(8)));\nT x;\n", "aligned(8)"),
        ("[[gnu::vector_size(32)]] typedef int v8;\n", "gnu::vector_size"),
        ("int f(int a) __attribute__((overloadable));\n", "overloadable"),
    ];
    for (i, (text, name)) in refused.iter().enumerate() {
        let path = tmp(&format!("gnu_attr_refused{i}.c"));
        std::fs::write(&path, text).unwrap();
        let Err(e) = cverif::c::parse_files(std::slice::from_ref(&path), &Default::default()) else {
            panic!("accepted: {text}");
        };
        assert!(e.contains("is not modelled") && e.contains(name), "case {i}: {e}");
    }
    let accepted = "\
        typedef int T8 __attribute__((aligned(4)));\n\
        typedef struct { long long v; } W __attribute__((aligned(8)));\n\
        typedef struct { char c; } T4 __attribute__((aligned(4)));\n\
        typedef struct { int v; } T1 __attribute__((aligned(1)));\n\
        typedef int unused_int __attribute__((aligned(1)));\n\
        struct __attribute__((packed, aligned(2))) p { char c; int x; };\n\
        int f(int) __attribute__((pure, const, nonnull, leaf, nothrow, cold, hot, noinline, noclone, noipa));\n\
        void *m(unsigned) __attribute__((malloc, alloc_size(1), assume_aligned(8), returns_nonnull, warn_unused_result));\n\
        int pr(const char *, ...) __attribute__((format(printf, 1, 2), access(read_only, 1)));\n\
        int g(int) __attribute__((weak, alias(\"h\")));\n\
        int h(int a) __attribute__((section(\".text.h\"), used, visibility(\"hidden\"), optimize(\"Os\", \"-fno-omit-frame-pointer\")));\n\
        int h(int a) { __attribute__((unused)) int t = a; switch (a) { case 1: a++; __attribute__((fallthrough)); default: break; } return a; }\n\
        __attribute__((constructor(101), no_instrument_function, no_sanitize(\"address\"))) static void init(void) {}\n\
        int x __attribute__((used, section(\".data.x\"), aligned(16), deprecated(\"no\")));\n\
        [[gnu::always_inline]] static inline int sq(int a) { return a * a; }\n\
        enum __attribute__((packed)) e { E1, E2 };\n";
    let path = tmp("gnu_attr_accepted.c");
    std::fs::write(&path, accepted).unwrap();
    let prog = cverif::c::parse_files(std::slice::from_ref(&path), &Default::default()).unwrap();
    assert!(prog.funcs.iter().all(|f| f.unsupported.is_none()));
}

/// GCC's ARM target predefines the value used in stdatomic.h (#136).
/// An image-wide compiler string cannot establish it for a particular unit.
#[test]
fn atomic_trueval_follows_the_recorded_gcc() {
    const NAME: &str = "__GCC_ATOMIC_TEST_AND_SET_TRUEVAL";
    let src = write(
        "atomic136/trueval.c",
        "#if __GCC_ATOMIC_TEST_AND_SET_TRUEVAL == 1\n\
         int trueval(void) { return __GCC_ATOMIC_TEST_AND_SET_TRUEVAL; }\n\
         #else\nint trueval(void) { return 0; }\n#endif\n",
    );
    let Some(obj) = compile(GCC, &src, "g", &["-Os", "-g"]) else {
        return;
    };
    let srcs = std::slice::from_ref(&src);
    let load = || Image::from_elf(&minilib::read(&obj)).expect("load ELF");
    for version in ["12.2.1", "13.3.1"] {
        let image = with_producers(load(), |_| format!("GNU C11 {version} -mthumb -Os"));
        let r = check_image(image, srcs, Default::default());
        assert_eq!(*status(&r, "trueval"), Status::Proved, "{}", describe(&r));
    }
    for producer in ["clang version 18.1.1", "GNU GIMPLE 13.3.1", ""] {
        let mut image = load();
        for unit in &mut image.units {
            unit.producer = producer.to_owned();
        }
        let r = check_image(image, srcs, Default::default());
        assert!(
            matches!(status(&r, "trueval"), Status::Inconclusive(s) if s.contains(NAME)),
            "{}",
            describe(&r)
        );
    }
    let mut undef = cverif::c::Options::default();
    undef.undefines.push(NAME.to_owned());
    let mut redefine = cverif::c::Options::default();
    redefine.defines.push((NAME.to_owned(), "2".to_owned()));
    for opts in [undef, redefine] {
        let image = with_producers(load(), |_| "GNU C11 13.3.1 -mthumb -Os".into());
        let r = check_image(image, srcs, opts);
        assert!(matches!(status(&r, "trueval"), Status::Mismatch(_)), "{}", describe(&r));
    }
}
