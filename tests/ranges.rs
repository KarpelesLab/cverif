//! A state variable reflected about a constant (`q = 3 - q`, a scanner's quote state, as
//! MicroPython's `mp_repl_continue_with_input` keeps it) is guessed to stay between the
//! constants it is given or compared with (`tests/corpus/quote_state.c`): the induction then
//! proves the scanner, and every mutant of the binary is a MISMATCH.
//!
//! The tests skip themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

/// (compiler, flags, proved there)
const CONFIGS: &[(&str, &[&str], bool)] = &[
    ("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-Os"], true),
    ("arm-none-eabi-gcc", &["-mcpu=cortex-m0plus", "-O2"], false),
    (
        "clang",
        &["--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-Os"],
        true,
    ),
];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/quote_state.c")
}

/// The object built with `-DMUTANT=mutant`, None if the compiler is not installed.
fn build(cc: &str, flags: &[&str], mutant: u32) -> Option<Image> {
    if Command::new(cc).arg("--version").output().is_err() {
        eprintln!("skipping: {cc} not installed");
        return None;
    }
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ranges");
    std::fs::create_dir_all(&dir).unwrap();
    let n = SERIAL.fetch_add(1, Ordering::Relaxed);
    let obj = dir.join(format!("{}-{n}.o", std::process::id()));
    let out = cc_cache::output(
        Command::new(cc)
            .args(["-mthumb", "-ffreestanding", "-c", &format!("-DMUTANT={mutant}")])
            .args(flags)
            .arg(src())
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    if !out.status.success() {
        eprintln!("skipping: {cc} cannot build: {}", String::from_utf8_lossy(&out.stderr));
        return None;
    }
    let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    Some(image)
}

fn check(image: &Image) -> Status {
    let prog = cverif::c::parse_files(&[src()], &cverif::c::Options::for_image(image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 1;
    let r: Report = verify(&prog, image, &opts);
    let f = (r.funcs.iter().find(|f| f.name == "open_brackets")).expect("open_brackets is verified");
    f.status.clone()
}

#[test]
fn a_reflected_quote_state_is_proved() {
    for &(cc, flags, proved) in CONFIGS {
        let Some(image) = build(cc, flags, 0) else { continue };
        let s = check(&image);
        if proved {
            assert_eq!(s, Status::Proved, "{cc} {flags:?}: {}", s.detail());
        } else {
            assert!(
                matches!(s, Status::Proved | Status::Bounded(_)),
                "{cc} {flags:?}: {}",
                s.detail()
            );
        }
    }
}

#[test]
fn quote_state_mutants_are_mismatches() {
    for &(cc, flags, _) in CONFIGS {
        for mutant in 1..=3 {
            let Some(image) = build(cc, flags, mutant) else {
                continue;
            };
            let s = check(&image);
            assert!(
                matches!(s, Status::Mismatch(_)),
                "{cc} {flags:?} mutant {mutant}: {} {}",
                s.label(),
                s.detail()
            );
        }
    }
}
