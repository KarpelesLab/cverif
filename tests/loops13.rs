//! Loops whose source stores a cell of memory at every iteration where the binary keeps it
//! in a register and stores it after the loop (`tests/corpus/loops13.c`): at the loop head the
//! two sides' memory differs, the binary's register holding what the source's cell does (see
//! `Cells the binary stores late` in `src/verify/loops.rs`).  Built by gcc and clang for the
//! firmware targets: proved, and no mutant proved: the cell never stored, stored one off,
//! stored after a call that may read it or after a read through a pointer that may point to
//! it, each also only after a thousand iterations, where exploration path by path does not
//! reach and only the induction could be wrong.  The shallow mutants are found different.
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
const FUNCTIONS: &[&str] = &["sum_into", "sum_note", "sum_copy", "pop_into"];

/// `(function, config)`: not proved there.  (On ARMv6-M gcc -O2 keeps the address of the top
/// of the stack less the index scaled, which no relation describes yet.)
const MAY_BE_BOUNDED: &[(&str, &str)] = &[("pop_into", "gcc-m0-O2")];

/// `(n, function)`: building with `-DMUTANT=n` changes `function`.
const MUTANTS: &[(u32, &str)] = &[
    (1, "sum_into"),
    (2, "sum_into"),
    (3, "sum_note"),
    (4, "sum_copy"),
    (5, "pop_into"),
    (6, "sum_into"),
    (7, "sum_into"),
    (8, "sum_note"),
    (9, "sum_copy"),
    (10, "pop_into"),
];

/// The mutants that differ on short paths: found different, not only left unproved.
const SHALLOW: u32 = 5;

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/loops13.c")
}

impl Config {
    fn compile(&self, mutant: u32, extra: &[&str]) -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops13");
        std::fs::create_dir_all(&dir).unwrap();
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let obj = dir.join(format!("{}-{mutant}-{}-{n}.o", self.name, std::process::id()));
        toolchain::compile_or_skip(
            Command::new(self.cc)
                .args(self.flags)
                .args(extra)
                .args(["-c"])
                .arg(format!("-DMUTANT={mutant}"))
                .arg(src())
                .arg("-o")
                .arg(&obj),
            self.name,
        )?;
        Some(obj)
    }
}

fn check(obj: &Path, only: Option<&str>, extra: &[&str]) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let mut copts = cverif::c::Options::for_image(&image);
    if !extra.is_empty() {
        copts.command_line = Some(extra.iter().map(|s| s.to_string()).collect());
    }
    let prog = cverif::c::parse_files(&[src()], &copts).expect("parse C");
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
    // Proved before only under an assumption no longer made (the compilers' aliasing rule
    // beyond ISO C's effective types, or GCC's object size limit PTRDIFF_MAX): the correct
    // builds of these (build, function) are explored to a bound now, and stay unproved.
    // (Never a mutant: those complaints say so and are kept.)
    const NO_LONGER_ASSUMED: &[(&str, &str)] = &[
        ("clang-m0plus-Os", "sum_copy"),
        ("gcc-m4-O2", "sum_copy"),
        ("gcc-m0-O2", "sum_copy"),
        ("clang-m0plus-Os", "pop_into"),
        ("gcc-m4-O2", "pop_into"),
    ];
    let complaints: Vec<String> = (complaints.into_iter())
        .filter(|c| c.contains("mutant") || !NO_LONGER_ASSUMED.iter().any(|(b, n)| bounded_only(c, b, n)))
        .collect();
    assert!(complaints.is_empty(), "\n{}", complaints.join("\n"));
}

/// `complaint` says that `name` of build `build` is not proved only for being explored to a
/// bound: BOUNDED, or (where the build does not record an option a proof relied on) proved
/// under one reading of it and BOUNDED under the other, which names both (INCONCLUSIVE
/// "not_sure: proved where ..., but where ...: BOUNDED: ...").  Never a difference.
fn bounded_only(complaint: &str, build: &str, name: &str) -> bool {
    if complaint.contains(&format!("{build}: {name} is BOUNDED ")) {
        return true;
    }
    complaint
        .split_once(&format!("{build}: {name} is INCONCLUSIVE not_sure: proved where "))
        .and_then(|(_, rest)| rest.split_once(", but where "))
        .and_then(|(_, other)| other.split_once(": "))
        .is_some_and(|(_, verdict)| verdict.starts_with("BOUNDED: "))
}

#[test]
fn loops_are_proved() {
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile(0, &[]) else {
            return Vec::new();
        };
        let r = check(&obj, None, &[]);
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
                // Clang can keep total in a register across the loads of
                // int16_t items. Require the proof under the compiler's
                // aliasing rule and only a bound under the ISO C reading.
                Status::Inconclusive(reason) if c.name == "clang-m0plus-Os" && f.name == "sum_into" => {
                    reason.starts_with("not_sure: proved where accesses through incompatible types never meet (the \
                        compilers' aliasing rule beyond ISO C's effective types), but where only ISO C's effective-type rules hold: BOUNDED: ")
                }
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
        // Without the aliasing optimisation the same loop must prove
        // outright, even when items and total can overlap.
        if c.name == "clang-m0plus-Os" {
            let flags = &["-fno-strict-aliasing"];
            let obj = c.compile(0, flags).expect("Clang was available above");
            let r = check(&obj, Some("sum_into"), flags);
            let f = r.funcs.iter().find(|f| f.name == "sum_into").expect("sum_into");
            assert_eq!(f.status, Status::Proved, "-fno-strict-aliasing: {}", f.status.detail());
        }
        bad
    });
}

/// No mutant is proved: the total never stored, stored one off, stored after a call that may
/// read it, after a read that may be of it, the top stored one off; and the same past a
/// thousand iterations (the total not stored, or one off, stored after the call or after the
/// read, the top one off).  Those of the first kind are found different.
#[test]
fn mutants_are_not_proved() {
    let items: Vec<(Config, u32, &str)> = (CONFIGS.iter())
        .flat_map(|&c| MUTANTS.iter().map(move |&(n, f)| (c, n, f)))
        .collect();
    for_each(&items, |&(c, n, name)| {
        let Some(obj) = c.compile(n, &[]) else {
            return Vec::new();
        };
        let r = check(&obj, Some(name), &[]);
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        match &f.status {
            Status::Proved => vec![format!("mutant {n} ({name}) {}: PROVED", c.name)],
            Status::Mismatch(_) => Vec::new(),
            s if n <= SHALLOW => vec![format!("mutant {n} ({name}) {}: {} {}", c.name, s.label(), s.detail())],
            _ => Vec::new(),
        }
    });
}
