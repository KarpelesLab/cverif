//! `#pragma pack` (issue #186): the structures defined under it are laid out as GCC and
//! clang lay them out, which agree on every form taken here (measured, GCC 16.2 and clang 22
//! for ARM); the forms they read otherwise are refused.
//!
//! Needs `arm-none-eabi-gcc` for the builds (and clang, where there is one); skipped without.

#[path = "support/cc_cache.rs"]
mod cc_cache;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

fn unique(ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("pack");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!(
        "{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/pack")
        .join(name)
}

const GCC: (&str, &[&str]) = ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m4"]);
const GCC_M0: (&str, &[&str]) = ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m0plus"]);
const CLANG: (&str, &[&str]) = ("clang", &["--target=armv7em-none-eabi", "-mthumb", "-mcpu=cortex-m4"]);

fn have(cc: &str) -> bool {
    let there = Command::new(cc).arg("--version").output().is_ok();
    if !there {
        eprintln!("skipping {cc}: not available");
    }
    there
}

fn build((cc, flags): (&str, &[&str]), more: &[&str], src: &Path) -> Image {
    let obj = unique("o");
    let out = cc_cache::output(
        Command::new(cc)
            .args(flags)
            .args(more)
            .args(["-w", "-c"])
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

fn parse(image: &Image, src: &Path) -> Result<cverif::c::ast::Program, String> {
    let srcs = [src.to_path_buf()];
    cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).map_err(|e| format!("{e:?}"))
}

fn check(image: &Image, src: &Path) -> Report {
    let prog = parse(image, src).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    verify(&prog, image, &opts)
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .filter(|f| f.status != Status::Proved)
        .map(|f| format!("  {:?} {}: {}\n", f.status, f.name, f.status.detail()))
        .collect()
}

fn status(r: &Report, name: &str) -> Status {
    let f = r.funcs.iter().find(|f| f.name == name);
    f.unwrap_or_else(|| panic!("no {name}")).status.clone()
}

/// The source `text` in a file of its own.
fn source(text: &str) -> PathBuf {
    let p = unique("c");
    std::fs::write(&p, text).unwrap();
    p
}

/// The sizes, alignments and member offsets of structures under every limit, with members
/// and structures that have `packed` and `aligned` of their own, nested structures,
/// unions, bit-fields, the `push` / `pop` stack and its names, a pragma in a function and
/// one from `_Pragma`: each as the compiler computed it.  And the same binary against the
/// source without its pragmas, or with another limit: every structure whose layout the
/// pragma changes is a difference.
#[test]
fn layouts_are_the_compilers() {
    let src = corpus("layout.c");
    // (A checkout may have given the file CR LF line ends.)
    let text = std::fs::read_to_string(&src).unwrap().replace("\r\n", "\n");
    let other = text.replace("#pragma pack(1)\nALL(1)", "#pragma pack(2)\nALL(1)");
    assert_ne!(other, text, "the mutant must differ from the source");
    let without = source(
        &(text.lines())
            .filter(|l| !l.starts_with("#pragma pack"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let other = source(&other);
    for cc in [GCC, GCC_M0, CLANG] {
        if !have(cc.0) {
            continue;
        }
        let image = build(cc, &["-Os"], &src);
        let r = check(&image, &src);
        assert!(r.funcs.len() > 130, "{}: {} functions", cc.0, r.funcs.len());
        assert!(
            r.funcs.iter().all(|f| f.status == Status::Proved),
            "{}:\n{}",
            cc.0,
            describe(&r)
        );
        // Mutant: the source without the pragmas (what cverif read before).
        let r = check(&image, &without);
        for name in [
            "lay_a1",
            "lay_b1",
            "lay_c1",
            "lay_d1",
            "lay_g1",
            "lay_p1",
            "lay_s1",
            "lay_w1",
            "lay_x1",
            "lay_z1",
            "lay_a2",
            "lay_c2",
            "lay_k2",
            "lay_t2",
            "lay_x2",
            "lay_a4",
            "lay_b4",
            "lay_x4",
            "lay_x8",
            "lay_outer",
            "lay_fwd",
            "lay_stack1",
            "lay_stack2",
            "local",
        ] {
            assert!(
                matches!(status(&r, name), Status::Mismatch(_)),
                "{}: {name} without the pragmas\n{}",
                cc.0,
                describe(&r)
            );
        }
        // (No limit and a limit of 16 lay out alike.)
        assert_eq!(status(&r, "lay_a0"), Status::Proved, "{}", describe(&r));
        assert_eq!(status(&r, "lay_a16"), Status::Proved, "{}", describe(&r));
        // Mutant: a limit of 2 where the build had 1.
        let r = check(&image, &other);
        for name in ["lay_a1", "lay_b1", "lay_c1", "lay_g1", "lay_p1", "lay_w1", "lay_z1"] {
            assert!(
                matches!(status(&r, name), Status::Mismatch(_)),
                "{}: {name} under another limit\n{}",
                cc.0,
                describe(&r)
            );
        }
        assert_eq!(status(&r, "lay_a2"), Status::Proved, "{}", describe(&r));
    }
    for f in [without, other] {
        let _ = std::fs::remove_file(f);
    }
}

/// Issue #186: members read and written at their packed offsets (the structures of the
/// issue, a packed structure in another, bit-fields under each limit).  And a binary built
/// under another limit than the source says (`-DWRONG`) differs in every function that
/// touches such a structure.
#[test]
fn members_are_where_the_pragma_puts_them() {
    let src = corpus("access.c");
    for cc in [GCC, GCC_M0, CLANG] {
        if !have(cc.0) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let image = build(cc, &[opt], &src);
            let r = check(&image, &src);
            assert!(r.funcs.len() > 200, "{}: {} functions", cc.0, r.funcs.len());
            assert!(
                r.funcs.iter().all(|f| f.status == Status::Proved),
                "{} {opt}:\n{}",
                cc.0,
                describe(&r)
            );
        }
        let wrong = build(cc, &["-Os", "-DWRONG"], &src);
        let r = check(&wrong, &src);
        for name in [
            "get_t", "get_p", "get_n", "set_n", "set_b", "size_p", "in_l", "out_d", "out_q", "out_s",
        ] {
            assert!(
                matches!(status(&r, name), Status::Mismatch(_)),
                "{}: {name} of a build under another limit\n{}",
                cc.0,
                describe(&r)
            );
        }
        assert_ne!(status(&r, "out_copy"), Status::Proved, "{}", describe(&r));
        // (The structures after them are laid out alike in both builds.)
        assert_eq!(status(&r, "A1_b"), Status::Proved, "{}", describe(&r));
    }
}

/// A pragma in a group that only an answer the compiler knows decides: the layout of the
/// structures after it is not_sure, and a function that reads one is not proved against
/// either build (it would be, were the pragma not counted among what the function's source
/// depends on).  A function that touches no structure is proved.
#[test]
fn a_pragma_that_may_not_be_read_is_not_sure() {
    if !have(GCC.0) {
        return;
    }
    let text = "#if __has_builtin(__builtin_cverif_no_such)\n#pragma pack(1)\n#endif\n\
                struct S { char c; int i; };\n\
                int get(const struct S *s) { return s->i; }\n\
                int next(int x) { return x + 1; }\n";
    let src = source(text);
    let packed = source(&text.replace("__has_builtin(__builtin_cverif_no_such)", "1"));
    for built in [&src, &packed] {
        let image = build(GCC, &["-Os"], built);
        let r = check(&image, &src);
        assert!(
            matches!(status(&r, "get"), Status::Inconclusive(w) if w.contains("__has_builtin")),
            "{}",
            describe(&r)
        );
        assert_eq!(status(&r, "next"), Status::Proved, "{}", describe(&r));
    }
    for f in [src, packed] {
        let _ = std::fs::remove_file(f);
    }
}

/// The forms GCC and clang read otherwise, or drop with a warning, are refused: no layout
/// is guessed for them.  (Measured: clang expands a macro among the operands, GCC for ARM
/// does not; GCC obeys a pragma with tokens after its `)`, clang drops it; `pop` with a
/// name no `push` gave pops one entry with GCC and none with clang, and with a number sets
/// it with clang only; a pragma among the members of a structure counts from its `}` with
/// GCC and from the next structure's `{` with clang.)
#[test]
fn forms_the_compilers_read_otherwise_are_refused() {
    if !have(GCC.0) {
        return;
    }
    let tail = "struct S { char c; int i; };\nint get(const struct S *s) { return s->i; }\n";
    let image = build(GCC, &["-Os"], &source(tail));
    for (pragma, why) in [
        ("#define ONE 1\n#pragma pack(ONE)\n", "is a macro"),
        ("#pragma pack(1) junk\n", "read alike"),
        ("#pragma pack(push, 1, x)\n", "read alike"),
        ("#pragma pack(push, 1)\n#pragma pack(pop, 2)\n", "read alike"),
        ("#pragma pack(3)\n", "read alike"),
        ("#pragma pack(0x1)\n", "read alike"),
        ("#pragma pack 1\n", "read alike"),
        ("#pragma pack(1\n", "read alike"),
        ("#pragma pack(show)\n", "read alike"),
        ("_Pragma(\"pack(1) junk\")\n", "read alike"),
        (
            "#pragma pack(push, 1)\n#pragma pack(pop, other)\n",
            "without a #pragma pack(push, other)",
        ),
    ] {
        let src = source(&format!("{pragma}{tail}"));
        let e = parse(&image, &src).err().unwrap_or_else(|| panic!("{pragma}: read"));
        assert!(e.contains(why), "{pragma}: {e}");
        let _ = std::fs::remove_file(src);
    }
    let src = source("struct S { char c;\n#pragma pack(1)\n int i; };\nint get(const struct S *s) { return s->i; }\n");
    let e = parse(&image, &src).err().expect("a pragma among the members");
    assert!(e.contains("among the members"), "{e}");
    let _ = std::fs::remove_file(src);
    // (One among the members that changes nothing is read: the limit is the same at both ends.)
    let src = source(&format!(
        "#pragma pack(1)\nstruct T {{ char c;\n#pragma pack(1)\n int i; }};\n#pragma pack()\n{tail}"
    ));
    let r = check(&image, &src);
    assert_eq!(status(&r, "get"), Status::Proved, "{}", describe(&r));
    let _ = std::fs::remove_file(src);
}
