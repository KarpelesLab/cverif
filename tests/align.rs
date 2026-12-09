//! Accesses at addresses that are not a multiple of their size.
//!
//! A halfword or word LDR / STR faults at such an address on ARMv6-M and ARMv8-M Baseline,
//! and on ARMv7-M and ARMv8-M Mainline where CCR.UNALIGN_TRP is set (which only the build
//! attributes' `Tag_CPU_unaligned_access` declares clear); LDM, STM, LDRD, STRD fault there on
//! every core.  A binary that makes such an access where the source promises no alignment (a
//! packed member, a structure of alignment 1, a character buffer) may fault where the source
//! does not: a difference.  Where the source's own access promises it (an `int` read through
//! an `int *`), the access is aligned on every path the source defines, and the function is
//! proved.  The compilers' own code is proved: they keep to bytes where they must.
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
        .join("tests/corpus/align")
        .join(name)
}

fn unique(ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("align");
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

/// The hand-written `m0.s` for the core `cpu`.
fn hand_written(cpu: &str) -> Option<Image> {
    let text = std::fs::read_to_string(corpus("m0.s")).unwrap();
    let asm = unique("s");
    std::fs::write(&asm, text.replace(".cpu CPU", &format!(".cpu {cpu}"))).unwrap();
    let image = build("arm-none-eabi-gcc", &["-mthumb", &format!("-mcpu={cpu}")], &asm);
    let _ = std::fs::remove_file(&asm);
    image
}

fn check(image: &Image) -> Report {
    let srcs = [corpus("unaligned.c")];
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

/// Every function of `r` is proved but those of `faulting`, which are differences whose
/// message says which accesses fault and where (`core` in it).
fn expect(r: &Report, what: &str, faulting: &[(&str, &str)]) {
    assert_eq!(r.funcs.len(), 13, "{what}\n{}", describe(r));
    for f in &r.funcs {
        match faulting.iter().find(|x| x.0 == f.name) {
            Some((_, core)) => assert!(
                matches!(&f.status, Status::Mismatch(m) if m.contains("traps") && m.contains("not a multiple of") && m.contains(core)),
                "{what}: {} should fault {core}\n{}",
                f.name,
                describe(r)
            ),
            None => assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(r)),
        }
    }
}

/// Hand-written ARMv6-M code: every word or halfword access the source does not promise
/// aligned is a difference (it faults on the core); `int_get`, `cast_get` and `int_copy`,
/// whose source accesses `int`s, are proved.  Not so before: only constant addresses and
/// offsets from the stack pointer were checked, and the elements of an array member of a
/// packed structure (`pa_get`, `pa_clear`) were taken to be aligned for their type.
#[test]
fn misaligned_accesses_fault_on_armv6m() {
    for cpu in ["cortex-m0plus", "cortex-m0"] {
        let Some(image) = hand_written(cpu) else { return };
        let r = check(&image);
        let v6 = "on ARMv6-M";
        expect(
            &r,
            cpu,
            &[
                ("packed_get", v6),
                ("packed_set", v6),
                ("packed_half", v6),
                ("config_delay", v6),
                ("config_sum", "on every M-profile core"),
                ("buf_word", v6),
                ("pa_get", v6),
                ("pa_clear", v6),
                ("pa_last", v6),
                ("cfg_delay", v6),
            ],
        );
    }
}

/// The same code for ARMv7-M (`cortex-m3`), assembled without `Tag_CPU_unaligned_access`:
/// whether CCR.UNALIGN_TRP is set is not known, so the misaligned LDR may fault.
#[test]
fn misaligned_accesses_without_the_attribute_may_fault_on_armv7m() {
    let Some(image) = hand_written("cortex-m3") else { return };
    let r = check(&image);
    let trp = "on ARMv7-M where CCR.UNALIGN_TRP is set";
    expect(
        &r,
        "cortex-m3",
        &[
            ("packed_get", trp),
            ("packed_set", trp),
            ("packed_half", trp),
            ("config_delay", trp),
            ("config_sum", "on every M-profile core"),
            ("buf_word", trp),
            ("pa_get", trp),
            ("pa_clear", trp),
            ("pa_last", trp),
            ("cfg_delay", trp),
        ],
    );
}

/// ARMv7E-M code whose build attributes declare unaligned accesses: a misaligned LDR, STR or
/// LDRSH is made, a misaligned LDRD or LDM faults (they do on every core).
#[test]
fn declared_unaligned_accesses_on_armv7em() {
    let Some(image) = build("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m4"], &corpus("m4.s")) else {
        return;
    };
    let r = check(&image);
    let every = "on every M-profile core";
    expect(&r, "cortex-m4", &[("config_sum", every), ("buf_word", every)]);
}

/// The compilers' code for every core is proved at every level: where the source promises no
/// alignment they access bytes (ARMv6-M, ARMv8-M Baseline) or declare unaligned accesses.
#[test]
fn compiled_accesses_are_proved() {
    let ccs: [(&str, &[&str]); 6] = [
        ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m0plus"]),
        ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m23"]),
        ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m4"]),
        (
            "arm-none-eabi-gcc",
            &["-mthumb", "-mcpu=cortex-m4", "-mno-unaligned-access"],
        ),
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
            // (The loop of `pa_clear` stays a loop rather than a call of `memset`, whose code
            // the object does not have.)
            let mut all = flags.to_vec();
            all.extend([opt, "-fno-builtin"]);
            let Some(image) = build(cc, &all, &corpus("unaligned.c")) else {
                continue;
            };
            expect(&check(&image), &format!("{cc} {all:?}"), &[]);
        }
    }
}

/// `loop.c`: a loop that reads two members of a structure at every iteration and calls
/// through one, as MicroPython's `mp_vprintf` calls `print->print_strn(print->data, ...)`.
/// At the loop's head the source has not read them yet on the first arrival, so that no
/// fact at the head holds the pointer aligned: each iteration's access forks, and its
/// misaligned way (a trap) is matched against the source's.  Hand-written ARMv6-M code with
/// word loads: proved for the ordinary structure (the source's own reads promise the
/// alignment), a difference for the packed one (they promise none; it was proved before the
/// accesses could fault).  The compilers' code is proved for both.
#[test]
fn loop_accesses_on_armv6m() {
    let check_loop = |image: &Image| {
        let srcs = [corpus("loop.c")];
        let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
        let mut opts = Options::default();
        opts.work_limit = 30_000;
        opts.jobs = 2;
        verify(&prog, image, &opts)
    };
    let status = |r: &Report, name: &str| {
        (r.funcs.iter())
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name} not verified\n{}", describe(r)))
            .status
            .clone()
    };
    if let Some(image) = build(
        "arm-none-eabi-gcc",
        &["-mthumb", "-mcpu=cortex-m0"],
        &corpus("loop_m0.s"),
    ) {
        let r = check_loop(&image);
        assert_eq!(status(&r, "out_each"), Status::Proved, "{}", describe(&r));
        assert!(
            matches!(status(&r, "pout_each"), Status::Mismatch(m) if m.contains("traps") && m.contains("on ARMv6-M")),
            "{}",
            describe(&r)
        );
    }
    for opt in ["-O0", "-Os", "-O2"] {
        let Some(image) = build(
            "arm-none-eabi-gcc",
            &["-mthumb", "-mcpu=cortex-m0", opt],
            &corpus("loop.c"),
        ) else {
            continue;
        };
        let r = check_loop(&image);
        for name in ["out_each", "pout_each"] {
            assert_eq!(status(&r, name), Status::Proved, "gcc {opt}: {name}\n{}", describe(&r));
        }
    }
}
