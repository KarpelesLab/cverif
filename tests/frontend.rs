//! Front-end conformance: cverif's reading of C (constant evaluation, type layout, the
//! preprocessor) is compared with what real compilers put into object code, and constructs
//! the front end cannot model must cost only the function that uses them.
//!
//! The tests skip themselves when a compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;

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
    let image = Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF");
    let srcs = srcs.to_vec();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            // The enum ABI comes from the binary's build attributes, as in the CLI.
            let copts = {
                let mut built = copts;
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
            verify(&prog, &image, &opts)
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
    let img = |p: &Path| Image::from_elf(&std::fs::read(p).unwrap()).unwrap();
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
    let r = verify(&prog, &image, &opts);
    assert!(r.has_mismatch(), "{}", describe(&r));
}

/// #include_next, __has_include, __COUNTER__, _Pragma, variadic macros (GNU and C23 forms),
/// digraphs, #line, -U and -include.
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
        all_proved(&r, &format!("fe_preproc.c {}", cc[0]));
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
        ("stmt_expr_loop", Some("control flow inside a statement expression")),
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
