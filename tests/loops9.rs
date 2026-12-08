//! Loops whose cut points were paired with the wrong loops, or whose relation was not found
//! (`tests/corpus/loops9.c`, each function modelled on one of MicroPython's): a worklist loop
//! around two loops, which the path explored leaves at its first test, so that the binary
//! never jumps back to its head there and the outer loop took the address of the first loop
//! inside it, that loop the address of the next; half a length kept in the frame across a
//! loop, computed with shifts where the source divides, whose cell's turn to be asked for a
//! relation came after the frame cells of the saved registers had taken every ask.  Built by
//! gcc and clang for the firmware targets: proved (where the budget allows), and no mutant
//! proved.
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

/// The functions of the corpus, all expected proved but those of `MAY_BE_BOUNDED`.
const FUNCTIONS: &[&str] = &["mark_subtree", "print_padded"];

/// `(function, config)`: not proved there.  (clang's step runs out of budget.)
const MAY_BE_BOUNDED: &[(&str, &str)] = &[("mark_subtree", "clang-m0plus-Os")];

/// `(n, function)`: building with `-DMUTANT=n` changes `function`.
const MUTANTS: &[(u32, &str)] = &[
    (1, "mark_subtree"),
    (2, "mark_subtree"),
    (3, "mark_subtree"),
    (4, "print_padded"),
    (5, "print_padded"),
];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/loops9.c")
}

impl Config {
    fn compile(&self, mutant: u32) -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops9");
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
fn loops_are_proved() {
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile(0) else { return Vec::new() };
        let r = check(&obj, None);
        let mut bad = Vec::new();
        for name in FUNCTIONS {
            if !r.funcs.iter().any(|f| f.name == *name) {
                bad.push(format!("{}: {name} not verified", c.name));
            }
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

/// No mutant is proved, and those of `print_padded` are mismatches.  (A difference of
/// `mark_subtree` shows only on a path that empties the worklist again after a push, longer
/// than the bounded exploration gets within the budget: its mutants are mostly bounded, which
/// is what matters here, the pairing being only where to cut.)
#[test]
fn mutants_are_not_proved() {
    let items: Vec<(Config, u32, &str)> = (CONFIGS.iter())
        .flat_map(|&c| MUTANTS.iter().map(move |&(n, f)| (c, n, f)))
        .collect();
    for_each(&items, |&(c, n, name)| {
        let Some(obj) = c.compile(n) else { return Vec::new() };
        let r = check(&obj, Some(name));
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        match &f.status {
            Status::Mismatch(_) => Vec::new(),
            Status::Proved => vec![format!("mutant {n} ({name}) {}: PROVED", c.name)],
            _ if name == "mark_subtree" => Vec::new(),
            s => vec![format!("mutant {n} ({name}) {}: {} {}", c.name, s.label(), s.detail())],
        }
    });
}
