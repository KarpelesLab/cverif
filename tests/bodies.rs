//! Function bodies that are proved only with more than one simple cut point, with
//! double-word arithmetic done in halves, or with calls through pointers that are not
//! split into recursion (`tests/corpus/bodies.c`): a `void`
//! function's tail calls to itself, which the compiler turns into a loop around the
//! function's own loops, comparisons of double words made with SUBS and SBCS, and a call
//! through a pointer, in a function the binary has inline, that may be recursion.  Built by
//! gcc and clang for the firmware targets: proved, and every mutant rejected (or at least
//! not proved, where it differs only past what the bounded exploration reaches).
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

/// `(function, config)`: not proved there.
const MAY_BE_BOUNDED: &[(&str, &str)] = &[
    // (clang keeps the label of the second loop where the relation does not find it)
    ("b_cond", "clang-m0plus-Os"),
];

/// `(function, config, routine)`: rests on the run-time routine `routine`, whose code no
/// contract is proved against, and so is not PROVED but INCONCLUSIVE naming the routine.
/// `b_neg_div` divides 64-bit values, which every one of these cores does with libgcc's
/// `__aeabi_ldivmod` (clang: `__aeabi_uldivmod` of the magnitudes) and its `__udivmoddi4`, some
/// 220 instructions of normalising loops (or, with a divide instruction, of estimated quotient
/// digits corrected afterwards) that the 64-bit division contract is not proved of yet.  A
/// call gets the meaning of a division only where the routine's code is PROVED to divide (no
/// result may rest on a routine's name: the no-assumption rule), so the function's verdict
/// is not PROVED.  (Its mutant is still a MISMATCH: `body_mutants_are_rejected`.)
const RESTS_ON_UNPROVED: &[(&str, &str, &str)] = &[
    ("b_neg_div", "gcc-m3-Os", "__aeabi_ldivmod"),
    ("b_neg_div", "gcc-m0-O2", "__aeabi_ldivmod"),
    ("b_neg_div", "gcc-m4-O2", "__aeabi_ldivmod"),
    ("b_neg_div", "clang-m0plus-Os", "__aeabi_uldivmod"),
];

/// Mutants that differ only past what the bounded exploration reaches: not proved is all
/// there is.
const BEYOND_BOUNDS: &[u32] = &[];

/// Functions of the file.
const FUNCTIONS: usize = 7;

/// `(n, function)`: building with `-DMUTANT=n` changes `function`.
const MUTANTS: &[(u32, &str)] = &[
    (1, "b_cond"),
    (2, "b_cond"),
    (3, "b_cond"),
    (4, "b_lt"),
    (5, "b_ge"),
    (6, "b_neg_div"),
    (7, "b_call_n"),
    (8, "b_call_1"),
];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/bodies.c")
}

impl Config {
    fn compile(&self, mutant: u32) -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bodies");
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
    // (The results of the library routines linked in, see `support/minilib.rs`, are what the
    // results that rest on them name, in `modulo`.)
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
fn bodies_are_proved() {
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile(0) else { return Vec::new() };
        let r = check(&obj, None);
        let mut bad = Vec::new();
        if r.funcs.len() != FUNCTIONS {
            bad.push(format!("{}: {} functions verified", c.name, r.funcs.len()));
        }
        for f in &r.funcs {
            let ok = match &f.status {
                Status::Proved => true,
                Status::Bounded(_) => MAY_BE_BOUNDED.contains(&(f.name.as_str(), c.name)),
                Status::Inconclusive(why) => (RESTS_ON_UNPROVED.iter()).any(|&(n, conf, routine)| {
                    n == f.name
                        && conf == c.name
                        && (why.contains(&format!("{routine} (no contract its code is proved against)"))
                            || why.contains(&format!("{routine} (INCONCLUSIVE against its contract)")))
                }),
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
fn body_mutants_are_rejected() {
    let items: Vec<(Config, u32, &str)> = (CONFIGS.iter())
        .flat_map(|&c| MUTANTS.iter().map(move |&(n, f)| (c, n, f)))
        .collect();
    for_each(&items, |&(c, n, name)| {
        let Some(obj) = c.compile(n) else { return Vec::new() };
        let r = check(&obj, Some(name));
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        match &f.status {
            Status::Mismatch(_) => Vec::new(),
            Status::Bounded(_) if BEYOND_BOUNDS.contains(&n) => Vec::new(),
            s => vec![format!("mutant {n} ({name}) {}: {} {}", c.name, s.label(), s.detail())],
        }
    });
}
