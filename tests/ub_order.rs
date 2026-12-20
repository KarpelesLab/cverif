//! Undefined behaviour does not reach back past a point where the program may stop.
//!
//! A call to a function that may not return (it may exit, loop for ever or jump away) or a
//! volatile access (a write to a register may reset the device) is a point up to which the
//! source's behaviour is defined whatever comes after it: the binary must do what the source
//! does up to there on every input that gets there without undefined behaviour, even one on
//! which the source has undefined behaviour later (an access that is misaligned, out of
//! bounds or through a null pointer, a signed overflow, `__builtin_unreachable`).  A binary
//! that makes an access that may fault before such a point, or leaves the call or the
//! volatile access out on the inputs for which the source is undefined after it, differs.
//! The same code doing those things after the point is proved, as is the compilers' code.
//!
//! The tests skip themselves when the cross compilers are not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/ub_order")
        .join(name)
}

fn unique(ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ub_order");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!(
        "{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

/// The object `cc` with `flags` makes of `src` (C or assembly), or None if it cannot.
fn build(cc: &str, flags: &[&str], src: &Path) -> Option<Image> {
    let obj = unique("o");
    let out = cc_cache::output(
        Command::new(cc)
            .args(flags)
            .args(["-w", "-c"])
            .arg(src)
            .arg("-o")
            .arg(&obj),
    )
    .ok()?;
    if !out.status.success() {
        eprintln!("skipping {cc} {flags:?}: {}", String::from_utf8_lossy(&out.stderr));
        return None;
    }
    let image = Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    Some(image)
}

fn check(image: &Image) -> Report {
    let srcs = [corpus("ub_order.c")];
    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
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

const FUNCS: usize = 9;

/// Hand-written ARMv6-M code that does what the source does before each call or volatile
/// access only where the source is defined after it: every function is a difference, whose
/// message says what the binary does before the point (traps, or goes on without the call or
/// the volatile access).  Each but the last was PROVED before (the last BOUNDED): the
/// conditions of definedness the source records after the call or access were taken to hold
/// before it too.
#[test]
fn undefined_behaviour_later_excuses_nothing_before_a_call_or_volatile_access() {
    let Some(image) = build("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m0"], &corpus("bad.s")) else {
        return;
    };
    let r = check(&image);
    assert_eq!(r.funcs.len(), FUNCS, "{}", describe(&r));
    let want = [
        ("after_call", "traps"),
        ("index_after_call", "without calling note"),
        ("store_after_volatile", "traps"),
        (
            "volatile_then_index",
            "omits the source's 4-byte write to the volatile object",
        ),
        ("stop_then_unreachable", "without calling stop"),
        (
            "read_then_past_end",
            "omits the source's 4-byte read of the volatile object",
        ),
        ("overflow_after_call", "without calling note"),
        ("deref_after_call", "without calling note"),
        ("notes_then_store", "traps"),
    ];
    for f in &r.funcs {
        let (_, says) = want.iter().find(|w| w.0 == f.name).expect("a function of the corpus");
        assert!(
            matches!(&f.status, Status::Mismatch(m) if m.contains(says)),
            "{} should differ ({says})\n{}",
            f.name,
            describe(&r)
        );
    }
}

/// The same code with the access made after the call or volatile access, and the call or
/// volatile access made on every input: proved, including where the source's path is
/// certainly undefined after its last call or volatile access.
#[test]
fn what_follows_the_point_is_excused() {
    let Some(image) = build("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m0"], &corpus("good.s")) else {
        return;
    };
    let r = check(&image);
    assert_eq!(r.funcs.len(), FUNCS, "{}", describe(&r));
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
}

/// The binary loads the register pointer after the store into slots
/// (#230). On entry the index is bounded by a prior store in select_slot.
/// No bound from an operation after the volatile access can justify it.
#[test]
fn indexed_static_before_a_volatile_access() {
    let source = r#"
        struct Handle { volatile unsigned *reg; };
        struct Slot { unsigned char state; unsigned value; };
        static signed char current;
        static struct Slot slots[2];
        void select_slot(signed char i) {
            slots[i].state = 1;
            current = i;
        }
        void update(struct Handle *h) {
            *h->reg &= ~1u;
            slots[current].state = 2;
        }
    "#;
    // mov.w ip,#2 / ldr r3,=slots / ldrsb r1,[r3,#16] / strb ip,[r3,r1,lsl #3]
    // ldr r2,[r0] / ldr r3,[r2] / bic r3,r3,#1 / str r3,[r2] / bx lr / nop
    let code = [
        0xf04f, 0x0c02, 0x4b05, 0xf993, 0x1010, 0xf803, 0xc031, 0x6802, 0x6813, 0xf023, 0x0301, 0x6013, 0x4770, 0xbf00,
        0x9000, 0x0000,
    ];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    let nm = "8000 20 T update\n9000 10 b slots\n9010 01 b current\n";
    let mut image = Image::from_raw(&bytes, 0x8000, nm).unwrap();
    image.profile = image.profile.declared(Some("cortex-m33"), None).unwrap();
    let check = |text: &str| {
        let p = cverif::c::parse_text("slots.c", text, &cverif::c::Options::for_image(&image)).unwrap();
        let mut opts = Options::default();
        opts.only = vec!["update".into()];
        opts.aliasing = cverif::c::exec::Aliasing::Off;
        let r = verify(&p, &image, &opts);
        assert_eq!(r.funcs.len(), 1, "{}", describe(&r));
        r.funcs.into_iter().next().unwrap().status
    };
    assert_eq!(check(source), Status::Proved);
    for changed in [
        format!("{source} struct Slot *publish(int i) {{ return &slots[i]; }}"),
        format!("{source} void reset(void) {{ current = -1; }}"),
        source.replace("slots[i]", "slots[i & 1]"),
        source.replace("current = i", "current = i + 1"),
        source.replace("state = 2", "state = 3"),
    ] {
        assert!(matches!(check(&changed), Status::Mismatch(_)), "{changed}");
    }
}

/// The compilers' code is proved.
#[test]
fn compiled_code_is_proved() {
    let ccs: [(&str, &[&str]); 4] = [
        ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m0"]),
        ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m4"]),
        (
            "clang",
            &["--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-mthumb"],
        ),
        (
            "clang",
            &[
                "--target=armv7em-none-eabi",
                "-mcpu=cortex-m4",
                "-mthumb",
                "-mfloat-abi=soft",
            ],
        ),
    ];
    for (cc, flags) in ccs {
        for opt in ["-O0", "-Os", "-O2"] {
            let mut all = flags.to_vec();
            all.push(opt);
            let Some(image) = build(cc, &all, &corpus("ub_order.c")) else {
                continue;
            };
            let r = check(&image);
            assert_eq!(r.funcs.len(), FUNCS, "{cc} {all:?}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{cc} {all:?}: {}\n{}", f.name, describe(&r));
            }
        }
    }
}

/// `pure.c` read as a hosted program (`strlen` is the C library's), against hand-written
/// ARMv6-M code.
fn check_pure(image: &Image) -> Report {
    let srcs = [corpus("pure.c")];
    let mut copts = cverif::c::Options::for_image(image);
    copts.hosted = Some(true);
    let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    verify(&prog, image, &opts)
}

/// A call of a pure function of the C library, which the binary may leave out, is no point
/// where the program may stop: an access after it may be made where the call was, or before
/// it, and the binary that leaves the call out is proved (it was a difference: the access
/// was compared as if the source's conditions after the call did not hold).  A call before
/// it that may stop still is one: the access made before that call differs.
#[test]
fn a_pure_library_call_is_no_point_of_stopping() {
    let (cc, flags): (&str, &[&str]) = ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m0"]);
    let Some(good) = build(cc, flags, &corpus("pure_good.s")) else {
        return;
    };
    let r = check_pure(&good);
    for name in ["stop_then_strlen", "strlen_then_load"] {
        let f = (r.funcs.iter())
            .find(|f| f.name == name)
            .expect("a function of the corpus");
        assert_eq!(f.status, Status::Proved, "{name}\n{}", describe(&r));
    }
    let Some(bad) = build(cc, flags, &corpus("pure_bad.s")) else {
        return;
    };
    let r = check_pure(&bad);
    let f = (r.funcs.iter())
        .find(|f| f.name == "stop_then_strlen")
        .expect("a function of the corpus");
    assert!(
        matches!(&f.status, Status::Mismatch(m) if m.contains("traps")),
        "stop_then_strlen should differ (traps)\n{}",
        describe(&r)
    );
}
