//! Loops that no path explored before the induction goes round (`tests/corpus/loops4.c`):
//! inner loops of the arms of a dispatch loop, which get their cut points while the
//! induction runs.  Built by gcc and clang for the firmware targets: proved, and every
//! mutant rejected or at least not proved (mutant 7 differs only past what the bounded
//! exploration reaches, so only the step from the added cut point can see it).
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

#[derive(Clone, Copy)]
struct Config {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const CONFIGS: &[Config] = &[
    Config {
        name: "gcc-m3-Os",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m3", "-Os"],
    },
    Config {
        name: "gcc-m0-O2",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m0plus", "-O2"],
    },
    Config {
        name: "gcc-m4-O2",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m4", "-O2"],
    },
    Config {
        name: "clang-m0plus-Os",
        cc: "clang",
        flags: &["--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-mthumb", "-Os"],
    },
];

/// `(function, config)`: not proved there (gcc -O2 makes two copies of the head of
/// `d_sum`'s loop, entered on different paths).
// e_pad on clang: clang keeps a flag instead of the pad size, so the relation would need an
// if-then-else candidate (proved on every gcc build).
const MAY_BE_BOUNDED: &[(&str, &str)] = &[
    ("d_sum", "gcc-m0-O2"),
    ("d_sum", "gcc-m4-O2"),
    ("e_pad", "clang-m0plus-Os"),
];

/// `(n, function)`: building with `-DMUTANT=n` changes `function`.
const MUTANTS: &[(u32, &str)] = &[
    (1, "d_stack"),
    (2, "d_stack"),
    (3, "d_sum"),
    (4, "d_sum"),
    (5, "d_pairs"),
    (6, "d_pairs"),
    (7, "d_pairs"),
    (8, "d_words"),
];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/loops4.c")
}

impl Config {
    fn compile(&self, mutant: u32) -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops4");
        std::fs::create_dir_all(&dir).unwrap();
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let obj = dir.join(format!("{}-{mutant}-{}-{n}.o", self.name, std::process::id()));
        toolchain::compile_or_skip(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-ffreestanding", "-c"])
                .arg(format!("-DMUTANT={mutant}"))
                .arg(src())
                .arg("-o")
                .arg(&obj),
            self.name,
        )?;
        Some(obj)
    }
}

fn check(obj: &Path, only: Option<&str>) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let prog = cverif::c::parse_files(&[src()], &cverif::c::Options::for_image(&image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        // A work budget, not a time limit: the outcome must not depend on the machine.
        built.work_limit = 30_000;
        built.jobs = 1;
        built.only = only.map(|n| vec![n.to_string()]).unwrap_or_default();
        built
    };
    let mut r = verify(&prog, &image, &opts);
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    r.funcs.retain(|f| f.library.is_none());
    let _ = std::fs::remove_file(obj);
    r
}

/// Run `job` for every item on a few threads with deep stacks, collecting the complaints.
fn for_each<I: Send + Sync>(items: &[I], job: impl Fn(&I) -> Vec<String> + Sync) {
    let next = Mutex::new(0usize);
    let complaints = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(4);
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

#[test]
fn inner_loops_get_cut_points() {
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile(0) else { return Vec::new() };
        let r = check(&obj, None);
        let mut bad = Vec::new();
        if r.funcs.len() != 5 {
            bad.push(format!("{}: {} functions verified", c.name, r.funcs.len()));
        }
        for f in &r.funcs {
            let ok = match &f.status {
                Status::Proved => true,
                Status::Bounded(_) => MAY_BE_BOUNDED.contains(&(f.name.as_str(), c.name)),
                _ => false,
            };
            if !ok {
                bad.push(format!(
                    "{}: {} is {} {}",
                    c.name,
                    f.name,
                    f.status.label(),
                    f.status.detail()
                ));
            }
        }
        bad
    });
}

#[test]
fn inner_loop_mutants_are_not_proved() {
    let items: Vec<(Config, u32, &str)> = (CONFIGS.iter())
        .flat_map(|&c| MUTANTS.iter().map(move |&(n, f)| (c, n, f)))
        .collect();
    for_each(&items, |&(c, n, name)| {
        let Some(obj) = c.compile(n) else { return Vec::new() };
        let r = check(&obj, Some(name));
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        match &f.status {
            // (Mutant 7 is beyond the bounded exploration: not proved is all there is.)
            Status::Mismatch(_) => Vec::new(),
            Status::Bounded(_) if n == 7 => Vec::new(),
            s => vec![format!("mutant {n} ({name}) {}: {} {}", c.name, s.label(), s.detail())],
        }
    });
}

/// A short whole path explores too few arms of a large dispatch. A prefix
/// around the outer loop lets the induction add each operand loop as it goes.
#[test]
fn dispatch_with_many_operand_loops() {
    let src = src().with_file_name("loops_dispatch.c");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops4");
    std::fs::create_dir_all(&dir).unwrap();
    // With 24 cases a prefix that took the decoder's back edge can
    // mistake its head for the outer one. Keep the whole path fallback.
    for (cases, mutant) in [(16, 0), (24, 0), (16, 1), (16, 2)] {
        let obj = dir.join(format!("dispatch-{cases}-{mutant}-{}.o", std::process::id()));
        let Some(_) = toolchain::compile_or_skip(
            Command::new("arm-none-eabi-gcc")
                .args(["-mthumb", "-mcpu=cortex-m3", "-Os", "-ffreestanding", "-c"])
                .arg(format!("-DCASES={cases}"))
                .arg(format!("-DMUTANT={mutant}"))
                .arg(&src)
                .arg("-o")
                .arg(&obj),
            "gcc-m3-Os",
        ) else {
            return;
        };
        let image = Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap();
        let _ = std::fs::remove_file(obj);
        let mut copts = cverif::c::Options::for_image(&image);
        copts.defines.push(("CASES".into(), cases.to_string()));
        let prog = cverif::c::parse_files(std::slice::from_ref(&src), &copts).unwrap();
        let mut opts = Options::default();
        opts.joins = false;
        if cases == 16 && mutant == 0 {
            // Exhaust the budget while searching for the dispatch prefix,
            // before there is a cut point for an induction attempt.
            opts.work_limit = 500;
            let r = verify(&prog, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == "dispatch").unwrap();
            assert!(
                matches!(&f.status, Status::Bounded(s) if s.contains("induction budget: work limit")),
                "{:?}",
                f.status
            );
        }
        opts.work_limit = 10_000;
        let r = verify(&prog, &image, &opts);
        let f = r.funcs.iter().find(|f| f.name == "dispatch").unwrap();
        if mutant == 0 {
            assert_eq!(f.status, Status::Proved, "{cases} cases");
        } else {
            assert!(
                matches!(f.status, Status::Mismatch(_) | Status::Bounded(_)),
                "{:?}",
                f.status
            );
        }
    }
}
