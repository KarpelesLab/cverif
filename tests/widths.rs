//! Values narrower than a register where a word is expected: byte loads, call results and
//! arguments, and declarations of one function that differ between translation units (which
//! used to end in "ill-formed term: bits 0..32 taken from an 8-bit value").
//!
//! Compiler-based tests skip when `arm-none-eabi-gcc` is absent.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const GCC: &str = "arm-none-eabi-gcc";

fn have_gcc() -> bool {
    Command::new(GCC)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/widths")
        .join(name)
}

/// Compile (and for several sources link into one relocatable object) under a name of its
/// own, so that tests running at the same time share nothing.
fn build(srcs: &[PathBuf], flags: &[&str]) -> Image {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("widths");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!(
        "{}-{}.o",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    let out = cc_cache::output(
        Command::new(GCC)
            .args(["-mthumb", "-mcpu=cortex-m0plus", "-ffreestanding", "-nostdlib", "-w"])
            .arg(if srcs.len() == 1 { "-c" } else { "-r" })
            .args(flags)
            .args(srcs)
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    image
}

fn check(image: &Image, srcs: &[PathBuf], modular: bool) -> Report {
    let prog = cverif::c::parse_files(srcs, &cverif::c::Options::for_image(image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.work_limit = 30_000;
        built.jobs = 2;
        built.modular = modular;
        built
    };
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

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no {name}"))
        .status
}

fn no_internal_error(r: &Report, what: &str) {
    assert!(
        r.funcs.iter().all(|f| !f.status.detail().contains("internal error")),
        "{what}\n{}",
        describe(r)
    );
}

#[test]
fn bytes_widen_as_their_type_says() {
    if !have_gcc() {
        return;
    }
    let src = [corpus("widths.c")];
    for opt in ["-Os", "-O2", "-O0"] {
        for modular in [true, false] {
            let r = check(&build(&src, &[opt]), &src, modular);
            no_internal_error(&r, opt);
            for f in [
                "widen_s",
                "widen_u",
                "call_s",
                "call_b",
                "pass_s",
                "bool_shr",
                "bool_word",
                "pun",
                "packed",
                "text",
                "abs",
                "use_abs",
                "use_labs",
            ] {
                assert_eq!(
                    *status(&r, f),
                    Status::Proved,
                    "{opt} modular={modular}: {f}\n{}",
                    describe(&r)
                );
            }
        }
        // The wrong extension of the byte in the binary.
        for (mutant, f) in [(1, "widen_s"), (2, "widen_u"), (3, "call_s"), (4, "pass_s")] {
            let m = format!("-DMUTANT={mutant}");
            let r = check(&build(&src, &[opt, &m]), &src, true);
            no_internal_error(&r, opt);
            assert!(
                matches!(status(&r, f), Status::Mismatch(_)),
                "{opt} mutant {mutant}: {f}\n{}",
                describe(&r)
            );
        }
    }
}

/// A function called through a declaration of another type than its definition's: each side
/// was compiled for its own, so the call means what the calling convention makes of it, or
/// nothing the source can say.
#[test]
fn declarations_that_differ_between_units() {
    if !have_gcc() {
        return;
    }
    for srcs in [
        [corpus("callers.c"), corpus("defs.c")],
        [corpus("defs.c"), corpus("callers.c")],
    ] {
        for opt in ["-Os", "-O2", "-O0"] {
            let image = build(&srcs, &[opt]);
            for modular in [true, false] {
                let what = format!("{opt} modular={modular} {:?}", srcs[0].file_name().unwrap());
                let r = check(&image, &srcs, modular);
                no_internal_error(&r, &what);
                for f in ["use_get", "use_get2", "use_s", "use_b"] {
                    let fr = r.funcs.iter().find(|x| x.name == f).unwrap();
                    assert_eq!(fr.status, Status::Proved, "{what}: {f}\n{}", describe(&r));
                    assert!(
                        fr.assumes.iter().any(|a| a.contains("calling convention")),
                        "{what}: {f}: {:?}",
                        fr.assumes
                    );
                }
                // A result wider than the caller expects, or of the other signedness: what
                // the caller sees is no value of its type.
                for f in ["use_wide", "use_h"] {
                    assert!(
                        matches!(status(&r, f), Status::Unsupported(_)),
                        "{what}: {f}\n{}",
                        describe(&r)
                    );
                }
                // Compared as a call, the argument is the one the caller's declaration
                // describes; followed, the callee would be handed a value outside its type.
                assert!(
                    matches!(
                        (modular, status(&r, "use_inc")),
                        (true, Status::Proved) | (false, Status::Unsupported(_))
                    ),
                    "{what}: use_inc\n{}",
                    describe(&r)
                );
                // Objects are accessed as the unit that accesses them declares them.
                for f in ["use_g", "rd_sg", "wr_sg", "get", "inc", "sget", "bget", "wide", "hget"] {
                    assert_eq!(*status(&r, f), Status::Proved, "{what}: {f}\n{}", describe(&r));
                }
            }
            let m = build(&srcs, &[opt, "-DMUTANT=1"]);
            let r = check(&m, &srcs, true);
            no_internal_error(&r, opt);
            assert!(
                matches!(status(&r, "use_s"), Status::Mismatch(_)),
                "{opt}\n{}",
                describe(&r)
            );
        }
    }
}

/// A call that does not pass the arguments the function is defined with, made through
/// another unit's declaration (issue #251).  With fewer, the definition reads an argument
/// nothing passed: no execution of the call is defined, and the calling convention makes
/// nothing of it that the source says.  It was proved, the call for the arguments it has and
/// the definition for every value of its parameter; the caller is not verified now, and the
/// reason names both.  With more, the call means what it does without them by the calling
/// convention, which the result names.  A raw image: no compiler is needed.
#[test]
fn a_call_without_the_arguments_of_the_definition() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("widths-count-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let unit = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let none = unit(
        "none.c",
        "unsigned value(void);\nunsigned read_value(void) { return value(); }\n",
    );
    let one = unit(
        "one.c",
        "unsigned value(unsigned);\nunsigned read_six(void) { return value(6u); }\n",
    );
    let two = unit(
        "two.c",
        "unsigned value(unsigned, unsigned);\nunsigned read_more(void) { return value(6u, 7u); }\n",
    );
    let def = unit("value.c", "unsigned value(unsigned x) { return x + 1u; }\n");
    // read_value: b value / read_six: movs r0, #6; b value / read_more: movs r1, #7;
    // movs r0, #6; b value / value: adds r0, #1; bx lr
    let code = |six: u8| {
        [
            [0x04, 0xe0],
            [six, 0x20],
            [0x02, 0xe0],
            [0x07, 0x21],
            [0x06, 0x20],
            [0xff, 0xe7],
            [0x01, 0x30],
            [0x70, 0x47],
        ]
        .concat()
    };
    let symbols = "00001000 00000002 T read_value\n00001002 00000004 T read_six\n\
                   00001006 00000006 T read_more\n0000100c 00000004 T value\n";
    let image = Image::from_raw(&code(6), 0x1000, symbols).unwrap();
    for srcs in [
        [none.clone(), one.clone(), two.clone(), def.clone()],
        [def.clone(), two.clone(), one.clone(), none.clone()],
    ] {
        for modular in [true, false] {
            let what = format!("modular={modular} {:?}", srcs[0].file_name().unwrap());
            let r = check(&image, &srcs, modular);
            no_internal_error(&r, &what);
            let func = |name: &str| r.funcs.iter().find(|f| f.name == name).unwrap();
            for name in ["value", "read_six", "read_more"] {
                assert_eq!(func(name).status, Status::Proved, "{what}: {name}\n{}", describe(&r));
            }
            assert!(
                func("read_six").assumes.is_empty(),
                "{what}: {:?}",
                func("read_six").assumes
            );
            assert!(
                (func("read_more").assumes.iter()).any(|a| a.contains("calling convention") && a.contains("value")),
                "{what}: {:?}",
                func("read_more").assumes
            );
            let why = match &func("read_value").status {
                Status::Unsupported(why) => why,
                other => panic!("{what}: read_value is {other:?}\n{}", describe(&r)),
            };
            for part in [
                "value is defined with 1 parameter at ",
                "value.c:1 but this call passes no argument",
                "none.c:2",
            ] {
                assert!(why.contains(part), "{what}: {why}");
            }
        }
    }
    // (The calls are compared: another constant in the binary's is a difference.)
    let wrong = Image::from_raw(&code(5), 0x1000, symbols).unwrap();
    let srcs = [none, one, two, def];
    let r = check(&wrong, &srcs, true);
    assert!(
        matches!(status(&r, "read_six"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The array declaration decays to the address of a pointer. The
/// definition supplies writable storage for that pointer (#231).
#[test]
fn external_array_views_are_local_to_the_accessing_unit() {
    use std::fs;
    if !have_gcc() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("external-array-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let def = dir.join("table.c");
    let user = dir.join("display.c");
    let header = dir.join("table.h");
    fs::write(
        &def,
        r#"
        const char *const *table;
        void set(const char *const *p) { table = p; }
        unsigned values[] = { 3, 4, 5 };
    "#,
    )
    .unwrap();
    fs::write(
        &user,
        r#"
        #include "table.h"
        extern unsigned values[];
        unsigned value(void) { return values[1]; }
        const char *title(void) { return GET(66); }
        const char *slot;
        void show(void) { slot = GET(66); }
    "#,
    )
    .unwrap();
    let array = "extern const char **const table[];\n#define GET(i) (*table)[i]\n";
    let pointer = "extern const char *const *table;\n#define GET(i) table[i]\n";
    fs::write(&header, array).unwrap();
    let mut sources = [def.clone(), user.clone()];
    let image = build(&sources, &["-O2", "-fno-strict-aliasing"]);
    for _ in 0..2 {
        for view in [array, pointer] {
            fs::write(&header, view).unwrap();
            let r = check(&image, &sources, true);
            for name in ["title", "show", "set", "value"] {
                let f = r.funcs.iter().find(|f| f.name == name).unwrap();
                assert_eq!(f.status, Status::Proved, "{}", describe(&r));
                assert!(f.paths > 0, "{name} has no defined path");
                let note = f.assumes.iter().find(|s| s.contains("incompatible declaration"));
                if view == array && matches!(name, "title" | "show") {
                    let note = note.expect("an incompatible external object view");
                    for part in ["table as uint8_t**[]", "display.c", "as uint8_t** at", "table.c:"] {
                        assert!(note.contains(part), "{note}");
                    }
                } else {
                    assert!(note.is_none(), "{name}: {note:?}");
                }
            }
        }
        fs::write(&header, array.replace("[i]", "[(i) + 1]")).unwrap();
        let changed = check(&image, &sources, true);
        for name in ["title", "show"] {
            assert!(
                matches!(status(&changed, name), Status::Mismatch(_)),
                "{}",
                describe(&changed)
            );
        }
        sources.reverse();
    }
    fs::remove_dir_all(dir).unwrap();
}

/// Issue #173. The same binary and the same caller must get the same
/// diagnostic regardless of the order of the two external prototypes.
#[test]
fn conflicting_external_returns_are_local_to_the_callers() {
    use std::fs;

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("external-returns-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    // count adds the two words returned by next_pair. discard ignores
    // them, and unrelated returns without calling anything.
    let code: Vec<_> = [
        0xb510u16, 0xf000, 0xf807, 0x1808, 0xbd10, // count
        0xb510, 0xf000, 0xf802, 0xbd10, // discard
        0x4770, // unrelated
        0x2001, 0x2100, 0x4770, // next_pair returns 1 in r1:r0
    ]
    .into_iter()
    .flat_map(u16::to_le_bytes)
    .collect();
    let names = "1000 T count\n100a T discard\n1012 T unrelated\n1014 T next_pair\n";
    let image = Image::from_raw(&code, 0x1000, names).unwrap();
    fs::write(dir.join("code.bin"), code).unwrap();
    fs::write(dir.join("symbols.txt"), names).unwrap();
    let write = |name: &str, src: &str| {
        let file = dir.join(name);
        fs::write(&file, src).unwrap();
        file
    };
    let count = write(
        "count.c",
        "extern unsigned long long next_pair(void);
        unsigned count(void) { unsigned long long v = next_pair(); return (unsigned)v + (unsigned)(v >> 32); }
        void unrelated(void) {}",
    );
    let discard = "\nextern void next_pair(void);\nvoid discard(void) { next_pair(); }";
    let other = write("discard.c", discard);
    let mut reasons = Vec::new();
    for sources in [[count.clone(), other.clone()], [other.clone(), count.clone()]] {
        let r = check(&image, &sources, true);
        assert_eq!(status(&r, "unrelated"), &Status::Proved, "{}", describe(&r));
        for name in ["count", "discard"] {
            let Status::Unsupported(why) = status(&r, name) else {
                panic!("{}", describe(&r));
            };
            for part in [
                "conflicting return types for next_pair",
                "count.c:1 returns uint64_t",
                "discard.c:2 returns void",
            ] {
                assert!(why.contains(part), "{why}");
            }
            reasons.push(why.clone());
        }
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .current_dir(&dir)
            .args([
                "--cpu",
                "cortex-m0",
                "--base",
                "1000",
                "--symbols",
                "symbols.txt",
                "--only",
                "count",
                "code.bin",
            ])
            .args(&sources)
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&out.stdout);
        assert!(
            output.contains("UNSUPPORTED") && output.contains(&reasons[0]),
            "{out:?}"
        );
    }
    assert!(reasons.iter().all(|r| r == &reasons[0]));

    let aligned = write(
        "aligned.c",
        &discard.replace("extern void", "extern unsigned long long"),
    );
    let local = write("local.c", "static void next_pair(void) {}");
    let defined = write("def.c", "unsigned long long next_pair(void) { return 1; }");
    let rust = write("pair.rs", r#"unsafe extern "C" { fn next_pair() -> u64; }"#);
    for mut sources in [
        vec![count.clone(), aligned],
        vec![count.clone(), local],
        vec![count.clone(), rust.clone()],
        vec![count.clone(), other.clone(), defined],
    ] {
        for _ in 0..2 {
            let r = check(&image, &sources, true);
            assert_eq!(status(&r, "count"), &Status::Proved, "{}", describe(&r));
            sources.reverse();
        }
    }
    for sources in [[other.clone(), rust.clone()], [rust, other]] {
        let r = check(&image, &sources, true);
        assert!(
            matches!(status(&r, "discard"), Status::Unsupported(s) if s.contains("pair.rs:1")),
            "{}",
            describe(&r)
        );
    }
    let void = write("void.c", "void next_pair(void) {}");
    for modular in [true, false] {
        let r = check(&image, &[count.clone(), void.clone()], modular);
        assert!(
            matches!(status(&r, "count"), Status::Unsupported(s) if s.contains("returns void")),
            "{}",
            describe(&r)
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
