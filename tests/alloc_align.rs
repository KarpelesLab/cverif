//! The alignment of what the C library's allocation functions return (issue #261).
//!
//! `malloc`, `calloc` and `realloc` return a null pointer or one aligned for every type with
//! a fundamental alignment that fits in the size asked for, `aligned_alloc` one aligned as
//! asked (C11 7.22.3).  A compiler whose built-ins the functions are relies on it: GCC
//! clears a new block of eight bytes with one doubleword store (`strd`, which faults at an
//! address that is not a multiple of 4) where the source wrote `memset`, which promises
//! nothing of the address.  That was reported as a trap the source does not make.
//!
//! The promise is the library's, and the allocator is code of the image that nothing proves
//! to keep it.  So a comparison that it settles is not a proof: it is INCONCLUSIVE, saying
//! that it relies on an unverified allocation contract (as for what the library promises of
//! the new object, `allocation.rs`) and that no difference is found under it.  That holds
//! where the build makes the promise the compiler's to take: the program is hosted and the
//! options of the calling unit leave the built-in on.  Under `-ffreestanding`,
//! `-fno-builtin` or `-fno-builtin-malloc` it is not, and the same code is a difference;
//! where nothing says how the unit was built, the result names both readings.  Code that
//! needs more than the promise gives (eight bytes of alignment for a block of four, sixteen
//! for any, a store before the test for null), or that stores so through a pointer the
//! source gives no alignment for, is a difference in every build.  An allocation function
//! the program defines is followed first: where its code gives the alignment, the caller is
//! proved, on no promise.
//!
//! Most of the tests compare the source with code written out in assembly
//! (`corpus/alloc_align/*.S`), so that they do not depend on what a compiler makes of the
//! source; the others check for the doubleword store in what the compiler made.  All skip
//! themselves when the cross toolchain is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: [&str; 3] = ["arm-none-eabi-gcc", "-mcpu=cortex-m4", "-mthumb"];

/// The functions of `alloc.c` whose code in `relies.S` needs the block aligned, with the
/// allocation function each calls.
const RELY: [(&str, &str); 5] = [
    ("make", "malloc"),
    ("ones", "calloc"),
    ("grown", "realloc"),
    ("aligned", "aligned_alloc"),
    ("low8", "malloc"),
];

/// What a result says of a comparison that the promise settles, before the names of the
/// functions.
const PROMISE: &str =
    "the comparison relies on unverified C library allocation contracts for the alignment of the result of ";

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/alloc_align")
        .join(name)
}

fn dir(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("alloc_align").join(test);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The object GCC makes of `src` with `flags`, named `name` in the directory of `test`;
/// None (after a `skipping` line) when the compiler is missing.  A C source is compiled
/// with its options recorded (see `support/cc_cache.rs`), an assembly source has none.
fn object(test: &str, name: &str, flags: &[&str], src: &Path) -> Option<PathBuf> {
    let obj = dir(test).join(name);
    toolchain::compile_or_skip(
        Command::new(GCC[0])
            .args(&GCC[1..])
            .args(flags)
            .args(["-w", "-c"])
            .arg(src)
            .arg("-o")
            .arg(&obj),
        "the allocation alignment tests",
    )?;
    Some(obj)
}

fn load(obj: &Path) -> Image {
    Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF")
}

/// A copy of the object `obj` without its debug information, and so without the options
/// GCC records there of each unit.
fn without_records(obj: &Path) -> Option<PathBuf> {
    let out = obj.with_extension("bare.o");
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-objcopy")
            .arg("--strip-debug")
            .arg(obj)
            .arg(&out),
        "the allocation alignment tests",
    )?;
    Some(out)
}

/// Does the code of the function `name` of `obj` store a doubleword?
fn stores_doubleword(obj: &Path, name: &str) -> bool {
    let out = Command::new("arm-none-eabi-objdump")
        .arg("-d")
        .arg(format!("--disassemble={name}"))
        .arg(obj)
        .output()
        .expect("arm-none-eabi-objdump");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).contains("strd")
}

/// What is said of the build besides what the image records.
#[derive(Clone, Copy, Debug)]
enum Said {
    /// Nothing.
    Nothing,
    /// `-fhosted` or `-ffreestanding`.
    Hosted(bool),
    /// `--options`: the command line of the units that record none.
    Line(&'static [&'static str]),
}

/// The results of the functions of `srcs` in `image`.
fn check(image: &Image, srcs: &[&Path], said: Said) -> Report {
    let srcs: Vec<PathBuf> = srcs.iter().map(|s| s.to_path_buf()).collect();
    let mut copts = cverif::c::Options::for_image(image);
    match said {
        Said::Nothing => {}
        Said::Hosted(h) => copts.hosted = Some(h),
        Said::Line(l) => copts.command_line = Some(l.iter().map(|s| s.to_string()).collect()),
    }
    let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    verify(&prog, image, &opts)
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| {
            format!(
                "  {} {}: {} assuming {:?}\n",
                f.status.label(),
                f.name,
                f.status.detail(),
                f.assumes
            )
        })
        .collect()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    (r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} has no result\n{}", describe(r)))
}

/// `name` is not proved and is no difference: its result says that the comparison relies on
/// the alignment promised of what `allocator` returns, and that it holds with it.
fn open_on_the_promise(r: &Report, name: &str, allocator: &str, what: &str) {
    let says = format!("{PROMISE}{allocator} (PROVED under those contracts)");
    assert!(
        matches!(&func(r, name).status, Status::Inconclusive(m) if *m == says),
        "{what}: {name} should be open on the promise for {allocator}\n{}",
        describe(r)
    );
}

/// `name` is a difference whose message contains `says`.
fn differs(r: &Report, name: &str, says: &str, what: &str) {
    assert!(
        matches!(&func(r, name).status, Status::Mismatch(m) if m.contains(says)),
        "{what}: {name} should differ ({says})\n{}",
        describe(r)
    );
}

/// How the code of `relies.S` differs from `name` of `alloc.c` without the promise.
fn difference(name: &str) -> &'static str {
    if name == "low8" { "return value" } else { "binary traps" }
}

/// A doubleword store into a new block (of `malloc`, `calloc`, `realloc`, `aligned_alloc`)
/// and the low bits of its address computed as 0 are no difference in a hosted program, and
/// no proof: each result says which unverified promise the comparison relies on.  The low
/// three bits of a block of four bytes, which GCC takes for 0 too, are a difference: the
/// library promises an alignment for the types that fit.  So is a doubleword store through
/// a pointer to characters, where the source has `memset`.
#[test]
fn a_comparison_that_needs_the_promise_is_open() {
    let src = corpus("alloc.c");
    let Some(obj) = object("promise", "relies.o", &[], &corpus("relies.S")) else {
        return;
    };
    let image = load(&obj);
    // Disabling free alone leaves every allocator's alignment unchanged.
    for said in [
        Said::Hosted(true),
        Said::Line(&["-Os"]),
        Said::Line(&["-Os", "-fno-builtin-free"]),
    ] {
        let what = format!("{said:?}");
        let r = check(&image, &[&src], said);
        for (name, allocator) in RELY {
            open_on_the_promise(&r, name, allocator, &what);
        }
        differs(&r, "low4", "return value", &what);
        differs(&r, "clear", "binary traps", &what);
    }
}

/// The same code where the functions are not the compiler's built-ins: of a freestanding
/// program, and of a unit whose command line turns them off (all, or `malloc`'s alone,
/// which is read as turning off the four).  Each function is a difference.
#[test]
fn not_where_the_functions_are_not_built_ins() {
    let src = corpus("alloc.c");
    let Some(obj) = object("off", "relies.o", &[], &corpus("relies.S")) else {
        return;
    };
    let image = load(&obj);
    for said in [
        Said::Hosted(false),
        Said::Line(&["-Os", "-ffreestanding"]),
        Said::Line(&["-Os", "-fno-builtin"]),
        Said::Line(&["-Os", "-fno-builtin-malloc"]),
    ] {
        let what = format!("{said:?}");
        let r = check(&image, &[&src], said);
        for (name, _) in RELY {
            differs(&r, name, difference(name), &what);
        }
        differs(&r, "low4", "return value", &what);
        differs(&r, "clear", "binary traps", &what);
    }
}

/// Where nothing says how the unit was built, the result names both readings: open on the
/// promise in a hosted build, a difference in another.
#[test]
fn an_unknown_build_names_both_readings() {
    let src = corpus("alloc.c");
    let Some(obj) = object("unknown", "relies.o", &[], &corpus("relies.S")) else {
        return;
    };
    let image = load(&obj);
    let r = check(&image, &[&src], Said::Nothing);
    for (name, allocator) in RELY {
        let f = func(&r, name);
        assert!(
            matches!(&f.status, Status::Inconclusive(m)
                if m.starts_with("not_sure: ")
                    && m.contains(&format!("{PROMISE}{allocator} (PROVED under those contracts)"))
                    && m.contains("-ffreestanding")
                    && m.contains(&format!("MISMATCH: {}", difference(name)))),
            "{name} should be open in a hosted build and a difference in another\n{}",
            describe(&r)
        );
    }
    differs(&r, "low4", "return value", "nothing said");
    differs(&r, "clear", "binary traps", "nothing said");
}

/// The reproducer of the issue as GCC builds it: `make` linked with a `malloc` of the
/// program's own, the options of both units recorded.  Where GCC stored a doubleword, the
/// function is no longer a difference: it is open on the promise, the result saying that
/// the program defines the function (whose code, followed first, does not show the
/// alignment: the next block is a state of the program).  The same object without its
/// records, said to be built `-ffreestanding` or `-fno-builtin-malloc`, is a difference.
/// Built so, GCC does not store a doubleword, and the function is proved.
#[test]
fn the_reported_function_is_open_on_the_promise() {
    let (src, heap) = (corpus("alloc.c"), corpus("heap.c"));
    let test = "reported";
    let Some(own) = object(test, "heap.o", &["-Os", "-fno-builtin"], &heap) else {
        return;
    };
    for (tag, flags, on) in [
        ("hosted", &["-Os"][..], true),
        ("freestanding", &["-Os", "-ffreestanding"][..], false),
        ("off", &["-Os", "-fno-builtin-malloc"][..], false),
    ] {
        let Some(obj) = object(test, &format!("alloc-{tag}.o"), flags, &src) else {
            return;
        };
        let linked = dir(test).join(format!("linked-{tag}.o"));
        if toolchain::run_or_skip(
            Command::new("arm-none-eabi-ld")
                .args(["--no-warn-mismatch", "-r", "-o"])
                .arg(&linked)
                .arg(&obj)
                .arg(&own),
            "the allocation alignment tests",
        )
        .is_none()
        {
            return;
        }
        let stores = stores_doubleword(&linked, "make");
        let r = check(&load(&linked), &[&src, &heap], Said::Nothing);
        let what = format!("{flags:?}");
        assert_eq!(func(&r, "malloc").status, Status::Proved, "{what}\n{}", describe(&r));
        if stores && on {
            open_on_the_promise(&r, "make", "malloc, which the program defines", &what);
        } else if stores {
            differs(&r, "make", "binary traps", &what);
        } else {
            if on {
                eprintln!("skipping the check of the promise: {GCC:?} {what} stores no doubleword in make");
            }
            assert_eq!(func(&r, "make").status, Status::Proved, "{what}\n{}", describe(&r));
        }
        if !(stores && on) {
            continue;
        }
        // (What the image no longer says of the unit of `make`, said otherwise.)
        let Some(bare) = without_records(&obj) else {
            return;
        };
        let image = load(&bare);
        for said in [
            Said::Hosted(false),
            Said::Line(&["-Os", "-ffreestanding"]),
            Said::Line(&["-Os", "-fno-builtin-malloc"]),
        ] {
            let r = check(&image, &[&src], said);
            differs(&r, "make", "binary traps", &format!("{said:?}"));
        }
        let r = check(&image, &[&src], Said::Nothing);
        assert!(
            matches!(&func(&r, "make").status, Status::Inconclusive(m)
                if m.starts_with("not_sure: ") && m.contains("-ffreestanding") && m.contains("MISMATCH: binary traps")),
            "nothing said\n{}",
            describe(&r)
        );
    }
}

/// An allocation function the program defines is what its code does: where that gives the
/// alignment (a `calloc` that returns one aligned block), a doubleword store into what it
/// returned is proved, on no promise; so is a caller that needs no alignment, of a `malloc`
/// whose code does not show any.
#[test]
fn an_allocator_whose_code_gives_the_alignment_is_proved() {
    let src = corpus("own.c");
    for level in ["-Os", "-O2"] {
        let Some(obj) = object("own", &format!("own{level}.o"), &[level], &src) else {
            return;
        };
        let r = check(&load(&obj), &[&src], Said::Nothing);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{level}: {}\n{}", f.name, describe(&r));
        }
        for name in ["malloc", "get", "calloc", "fixed"] {
            func(&r, name);
        }
    }
}

/// A binary built from stores through a pointer to a structure, where the source clears
/// eight bytes through a pointer to characters: the doubleword store has no alignment the
/// source gives, in a hosted program either.
#[test]
fn a_store_the_source_gives_no_alignment_for_is_a_difference() {
    let src = corpus("alloc.c");
    let Some(obj) = object("unaligned", "mutant.o", &["-Os", "-DMUTANT=1"], &src) else {
        return;
    };
    if !stores_doubleword(&obj, "clear") {
        eprintln!("skipping: {GCC:?} -Os stores no doubleword in clear");
        return;
    }
    let r = check(&load(&obj), &[&src], Said::Nothing);
    differs(&r, "clear", "binary traps", "-Os");
}

/// Code that relies on more than the promise gives is a difference in a hosted program: a
/// doubleword store two bytes into the block, a store made before the test for null, the
/// low three bits of a block aligned on 4 as asked, the low four bits of any block, the low
/// two bits of a block of two bytes (of `calloc`, of `realloc`), a store into what another
/// function returned.  A block of a size not known is open on more than the alignment (the
/// size of the new object too).  One of a size tested to be at least 8 is open on the
/// alignment alone.
#[test]
fn more_than_the_promise_is_a_difference() {
    let src = corpus("more.c");
    let Some(obj) = object("more", "more.o", &[], &corpus("more.S")) else {
        return;
    };
    let r = check(&load(&obj), &[&src], Said::Hosted(true));
    for (name, says) in [
        ("odd", "binary traps"),
        ("early", "memory at return"),
        ("a4", "return value"),
        ("foreign", "binary traps"),
        ("a16", "return value"),
        ("c2", "return value"),
        ("r2", "return value"),
    ] {
        differs(&r, name, says, "hosted");
    }
    assert!(
        matches!(&func(&r, "sized").status, Status::Inconclusive(m)
            if m.contains("unverified C library allocation contracts for malloc, and for the alignment of the result of malloc")),
        "{}",
        describe(&r)
    );
    open_on_the_promise(&r, "atleast", "malloc", "hosted");
}
