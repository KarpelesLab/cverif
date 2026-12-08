//! Dispatch loops (`tests/corpus/dispatch.c`: a stack machine with twelve opcodes, the same
//! with its state in a structure, a scanner driven by a state variable, an interpreter loop
//! inside a region guarded by a call that may return twice), compiled by gcc and clang for
//! the firmware targets: never rejected, proved by induction where listed, and every mutant
//! rejected or at least not proved.
//!
//! The tests skip themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const GCC: &str = "arm-none-eabi-gcc";
const CLANG: &str = "clang";
const LEVELS: &[&str] = &["-Os", "-O2"];

#[derive(Clone, Copy)]
struct Toolchain {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const GCC_M3: Toolchain = Toolchain {
    name: "gcc-m3",
    cc: GCC,
    flags: &["-mthumb", "-mcpu=cortex-m3"],
};
const GCC_M0: Toolchain = Toolchain {
    name: "gcc-m0",
    cc: GCC,
    flags: &["-mthumb", "-mcpu=cortex-m0plus"],
};
/// The command line typical firmware for small Cortex-M0+ parts is built with.
const CLANG_M0PLUS_ROPI: Toolchain = Toolchain {
    name: "clang-m0plus-ropi",
    cc: CLANG,
    flags: &[
        "-fomit-frame-pointer",
        "-momit-leaf-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mtune=cortex-m0plus",
        "-mlittle-endian",
        "-mno-unaligned-access",
        "--target=armv6m-none-eabi",
        "-fropi",
        "-fno-jump-tables",
    ],
};
const TOOLCHAINS: &[Toolchain] = &[GCC_M3, GCC_M0, CLANG_M0PLUS_ROPI];

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("dispatch");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

impl Toolchain {
    fn try_compile(&self, src: &Path, level: &str, extra: &[&str]) -> Result<PathBuf, String> {
        let stem = src.file_stem().unwrap().to_string_lossy();
        let tag: String = extra
            .iter()
            .flat_map(|e| e.chars())
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let obj = tmp(&format!("{stem}-{}{level}{tag}.o", self.name));
        // Tests run in parallel and may build the same object: write it under a unique name
        // and rename, so that nobody reads a half-written file.
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let part = obj.with_extension(format!("{}-{n}.part.o", std::process::id()));
        let out = cc_cache::output(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-ffreestanding", "-c", level, "-I"])
                .arg(corpus("include"))
                .args(extra)
                .arg(src)
                .arg("-o")
                .arg(&part),
        )
        .map_err(|e| e.to_string())?;
        if out.status.success() {
            std::fs::rename(&part, &obj).map_err(|e| e.to_string())?;
            Ok(obj)
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// Is the compiler installed and able to generate code for this target?
    fn available(&self) -> bool {
        toolchain::available(self.cc, self.flags, self.name)
    }
}

/// A work budget, not a time limit: the outcome must not depend on the speed of the machine.
/// `only`: the functions to verify (all when empty).
fn check(obj: &Path, src: &Path, only: &[&str]) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &cverif::c::Options::for_image(&image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.work_limit = 30_000;
        built.jobs = 2;
        built.only = only.iter().map(|n| n.to_string()).collect();
        built
    };
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    let mut r = verify(&prog, &image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

/// Run `job` for every item on a pool of threads with stacks deep enough for the term
/// construction, collecting the complaints of all of them.
fn for_each<I: Send + Sync>(items: &[I], job: impl Fn(&I) -> Vec<String> + Sync) {
    let next = Mutex::new(0usize);
    let complaints = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(2);
    std::thread::scope(|s| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(32 << 20)
                .spawn_scoped(s, || {
                    loop {
                        let i = {
                            let mut n = next.lock().unwrap();
                            *n += 1;
                            *n - 1
                        };
                        let Some(item) = items.get(i) else { break };
                        let found = job(item);
                        complaints.lock().unwrap().extend(found);
                    }
                })
                .unwrap();
        }
    });
    let complaints = complaints.into_inner().unwrap();
    assert!(complaints.is_empty(), "\n{}", complaints.join("\n"));
}

fn configurations() -> Vec<(Toolchain, &'static str)> {
    TOOLCHAINS
        .iter()
        .filter(|t| t.available())
        .flat_map(|&t| LEVELS.iter().map(move |&l| (t, l)))
        .collect()
}

fn acceptable(s: &Status) -> bool {
    matches!(s, Status::Proved | Status::Bounded(_))
}

/// `(n, function)`: building with `-DMUTANT=n` changes `function`.
const MUTANTS: &[(u32, &str)] = &[
    (1, "vm_run"),
    (2, "vm_run"),
    (3, "vm_run"),
    (4, "vm_run"),
    (5, "vm_run"),
    (6, "vm_state"),
    (7, "vm_state"),
    (8, "scan"),
    (9, "scan"),
    (10, "vm_exc"),
    (11, "vm_exc"),
    (12, "vm_exc"),
];

/// What must be proved, and with which compilers (a prefix of the toolchain's name) at which
/// levels.  The rest is bounded: see the list of what is missing in `src/verify/loops.rs`.
const PROVED: &[(&str, &str, &[&str])] = &[
    ("vm_run", "", &["-Os", "-O2"]),
    ("vm_state", "gcc", &["-Os"]),
    ("scan", "gcc", &["-Os"]),
    ("scan", "clang", &["-Os", "-O2"]),
    ("vm_exc", "gcc-m3", &["-Os"]),
    ("vm_exc", "clang", &["-Os"]),
];

#[test]
fn dispatch_loops_are_proved_or_bounded() {
    let cfgs = configurations();
    for_each(&cfgs, |&(tc, level)| {
        let src = corpus("dispatch.c");
        let obj = tc.try_compile(&src, level, &[]).expect("compile");
        let r = check(&obj, &src, &[]);
        let mut bad = Vec::new();
        for f in &r.funcs {
            if !acceptable(&f.status) {
                bad.push(format!(
                    "{} {level}: {} is {}: {}",
                    tc.name,
                    f.name,
                    f.status.label(),
                    f.status.detail()
                ));
            }
            let must = PROVED
                .iter()
                .any(|(n, cc, levels)| *n == f.name && tc.name.starts_with(cc) && levels.contains(&level));
            if must && f.status != Status::Proved {
                bad.push(format!(
                    "{} {level}: {} is not proved: {}",
                    tc.name,
                    f.name,
                    f.status.detail()
                ));
            }
        }
        bad
    });
}

/// No mutant is proved.  (One test per toolchain, so that they run in parallel.)
fn dispatch_mutants_are_never_proved(tc: Toolchain) {
    if !tc.available() {
        return;
    }
    let mut items = Vec::new();
    for &level in LEVELS {
        for &(n, name) in MUTANTS {
            items.push((tc, level, n, name));
        }
    }
    for_each(&items, |&(tc, level, n, name)| {
        let src = corpus("dispatch.c");
        let flag = format!("-DMUTANT={n}");
        let obj = tc.try_compile(&src, level, &[&flag]).expect("compile");
        // (Only the function the mutant changes is looked at: the others, `vm_exc` above all,
        // are not verified again for every mutant.)
        let r = check(&obj, &src, &[name]);
        let mut bad = Vec::new();
        match r.funcs.iter().find(|f| f.name == name) {
            Some(f) if f.status == Status::Proved => {
                bad.push(format!("{} {level}: mutant {n} of {name} is PROVED", tc.name));
            }
            Some(_) => {}
            None => bad.push(format!("{} {level}: mutant {n}: {name} not reported", tc.name)),
        }
        bad
    });
}

#[test]
fn dispatch_mutants_are_never_proved_gcc_m3() {
    dispatch_mutants_are_never_proved(GCC_M3);
}

#[test]
fn dispatch_mutants_are_never_proved_gcc_m0() {
    dispatch_mutants_are_never_proved(GCC_M0);
}

#[test]
fn dispatch_mutants_are_never_proved_clang_m0plus_ropi() {
    dispatch_mutants_are_never_proved(CLANG_M0PLUS_ROPI);
}
