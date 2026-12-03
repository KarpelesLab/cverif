//! Loops whose trip count depends on the input, end to end: the loop corpus compiled by gcc
//! and clang at every optimisation level must never be rejected and must be *proved* (by
//! induction, not merely explored to a bound) where the code keeps the shape of the source;
//! loop mutants must be rejected, and mutants that only differ after many iterations — beyond
//! the reach of path exploration — must never be proved.
//!
//! The tests skip themselves when a cross compiler is not installed.

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const GCC: &str = "arm-none-eabi-gcc";
const CLANG: &str = "clang";
const ALL_LEVELS: &[&str] = &["-Oz", "-Os", "-O0", "-O1", "-O2", "-O3"];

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
    flags: &["-mthumb", "-mcpu=cortex-m0"],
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
const CLANG_M3_RWPI: Toolchain = Toolchain {
    name: "clang-m3-rwpi",
    cc: CLANG,
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb", "-frwpi"],
};
const TOOLCHAINS: &[Toolchain] = &[GCC_M3, GCC_M0, CLANG_M0PLUS_ROPI, CLANG_M3_RWPI];

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops");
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
        let out = Command::new(self.cc)
            .args(self.flags)
            .args(["-ffreestanding", "-c", level, "-I"])
            .arg(corpus("include"))
            .args(extra)
            .arg(src)
            .arg("-o")
            .arg(&obj)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(obj)
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// Is the compiler installed and able to generate code for this target?
    fn available(&self) -> bool {
        let ok = self.try_compile(&corpus("loops.c"), "-Os", &["-DCVERIF_PROBE"]).is_ok();
        if !ok {
            eprintln!("skipping: {} cannot build for {}", self.cc, self.name);
        }
        ok
    }
}

fn check_obj(obj: &Path, src: &Path) -> Report {
    check_with(obj, src, 30_000)
}

/// A work budget, not a time limit: the outcome must not depend on the speed of the machine.
fn check_with(obj: &Path, src: &Path, work_limit: u64) -> Report {
    let image = Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF");
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &Default::default()).expect("parse C");
    let opts = Options {
        work_limit,
        // The tests already run one configuration per thread.
        jobs: 1,
        ..Default::default()
    };
    verify(&prog, &image, &opts)
}

fn describe(r: &Report) -> String {
    let mut s = String::new();
    for f in &r.funcs {
        if f.status != Status::Proved {
            s.push_str(&format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()));
        }
    }
    s
}

/// Run `job` for every item on a pool of threads with stacks deep enough for the term
/// construction, collecting the complaints of all of them.
fn for_each<I: Send + Sync>(items: &[I], job: impl Fn(&I) -> Vec<String> + Sync) {
    let next = Mutex::new(0usize);
    let complaints = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(6);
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
        .flat_map(|&t| ALL_LEVELS.iter().map(move |&l| (t, l)))
        .collect()
}

fn acceptable(s: &Status) -> bool {
    matches!(s, Status::Proved | Status::Bounded(_))
}

/// Loops proved at every level by every compiler tried: the code always loops the way the
/// source does.
const ALWAYS_PROVED: &[&str] = &["l_popcount", "l_do_while", "l_call_each"];

/// Loops whose unoptimised code is not always proved: gcc for Cortex-M0 keeps the address of a
/// local in a scratch register across the nested loop heads.
const BOUNDED_AT_O0: &[&str] = &["l_crc8"];

#[test]
fn loops_are_proved_or_bounded() {
    let src = corpus("loops.c");
    for_each(&configurations(), |&(tc, level)| {
        let obj = tc.try_compile(&src, level, &[]).expect("compile");
        let r = check_obj(&obj, &src);
        let ctx = format!("loops.c {} {level}", tc.name);
        let mut bad = Vec::new();
        if r.funcs.is_empty() {
            bad.push(format!("{ctx}: nothing verified"));
        }
        for f in &r.funcs {
            let name = f.name.as_str();
            let must = ALWAYS_PROVED.contains(&name) || (level == "-O0" && !BOUNDED_AT_O0.contains(&name));
            let ok = if must {
                f.status == Status::Proved
            } else {
                acceptable(&f.status)
            };
            if !ok {
                bad.push(format!("{ctx}: {name} is {} {}", f.status.label(), f.status.detail()));
            }
        }
        bad
    });
}

/// Induction must actually be at work: most of the corpus is proved outright somewhere it
/// could previously only be explored to a bound.
#[test]
fn most_loops_are_proved_at_o1() {
    if !GCC_M3.available() {
        return;
    }
    let src = corpus("loops.c");
    let r = std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || check_obj(&GCC_M3.try_compile(&src, "-O1", &[]).expect("compile"), &src))
        .unwrap()
        .join()
        .unwrap();
    let proved = r.funcs.iter().filter(|f| f.status == Status::Proved).count();
    assert!(
        proved * 2 > r.funcs.len(),
        "only {proved} of {} proved\n{}",
        r.funcs.len(),
        describe(&r)
    );
}

/// `(n, function)`: building with `-DMUTANT=n` changes `function` within the first iterations.
const MUTANTS: &[(u32, &str)] = &[
    (1, "ml_sum_bytes"),
    (2, "ml_sum_n"),
    (3, "ml_xor_ints"),
    (4, "ml_split"),
    (5, "ml_fill"),
    (6, "ml_gcd"),
    (7, "ml_find"),
    (8, "ml_call_each"),
    (9, "ml_send"),
    (10, "ml_strlen"),
    (11, "ml_copy"),
    (12, "ml_digits"),
];

/// Mutants that differ from the source only after hundreds of iterations.
const DEEP_MUTANTS: &[(u32, &str)] = &[
    (20, "ml_deep_sum"),
    (21, "ml_deep_fill"),
    (22, "ml_deep_strlen"),
    (23, "ml_deep_calls"),
    (24, "ml_deep_count"),
];

fn run_mutants(mutants: &[(u32, &str)], judge: impl Fn(&Status) -> bool + Sync, what: &str) {
    let src = corpus("mutants_l.c");
    let mut items = Vec::new();
    for (tc, level) in configurations() {
        for &(n, func) in mutants {
            items.push((tc, level, n, func));
        }
    }
    for_each(&items, |&(tc, level, n, func)| {
        let obj = tc
            .try_compile(&src, level, &[&format!("-DMUTANT={n}")])
            .expect("compile");
        // Differences show on short paths: a small budget keeps the unaffected loops cheap.
        // (Not smaller: the division of the gcd mutant is refuted with 6 000 units.)
        let r = check_with(&obj, &src, 10_000);
        let ctx = format!("mutants_l.c mutant {n} {} {level}", tc.name);
        let mut bad = Vec::new();
        if !r.funcs.iter().any(|f| f.name == func) {
            bad.push(format!("{ctx}: {func} was not verified"));
        }
        for f in &r.funcs {
            if f.name == func {
                if !judge(&f.status) {
                    bad.push(format!(
                        "{ctx}: {func} is {} {}, expected {what}",
                        f.status.label(),
                        f.status.detail()
                    ));
                }
            } else if !acceptable(&f.status) {
                bad.push(format!(
                    "{ctx}: {} should be unaffected but is {} {}",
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
fn unmodified_loop_mutant_source_is_accepted() {
    run_mutants(&[(0, "ml_gcd")], acceptable, "proved or bounded");
}

#[test]
fn loop_mutants_are_rejected() {
    run_mutants(MUTANTS, |s| matches!(s, Status::Mismatch(_)), "a mismatch");
}

/// The acid test of the induction: a difference that no explored path reaches must leave the
/// function unproved (bounded, or rejected when the solver finds the iteration).
#[test]
fn late_differences_are_never_proved() {
    run_mutants(
        DEEP_MUTANTS,
        |s| matches!(s, Status::Bounded(_) | Status::Mismatch(_)),
        "bounded or a mismatch",
    );
}

/// Loops unrolled with a remainder: clang's unroll-by-four with the remainder after the loop
/// (`-O2`, `-O3`), gcc `-funroll-loops` with the remainder first, entered Duff-style.  These
/// must be proved, not just explored; nothing may be rejected.
const UNROLLED: &[(&str, &[&str], &[&str])] = &[
    (
        "clang -O2/-O3",
        &[],
        &[
            "l_sum_n",
            "l_countdown",
            "l_isqrt",
            "l_sum_bytes",
            "l_fill",
            "l_incr_all",
        ],
    ),
    (
        "gcc -funroll-loops",
        &["-funroll-loops"],
        &["l_countdown", "l_sum_bytes", "l_call_each"],
    ),
];

#[test]
fn loops_unrolled_with_a_remainder_are_proved() {
    let src = corpus("loops.c");
    let mut items = Vec::new();
    for (what, extra, must) in UNROLLED {
        let tcs: &[Toolchain] = if extra.is_empty() {
            &[CLANG_M3_RWPI, CLANG_M0PLUS_ROPI]
        } else {
            &[GCC_M3]
        };
        for &tc in tcs.iter().filter(|t| t.available()) {
            for level in ["-O2", "-O3"] {
                items.push((what, tc, level, *extra, *must));
            }
        }
    }
    for_each(&items, |&(what, tc, level, extra, must)| {
        let obj = tc.try_compile(&src, level, extra).expect("compile");
        let r = check_obj(&obj, &src);
        let ctx = format!("loops.c {what} {} {level}", tc.name);
        let mut bad = Vec::new();
        for f in &r.funcs {
            let ok = if must.contains(&f.name.as_str()) {
                f.status == Status::Proved
            } else {
                acceptable(&f.status)
            };
            if !ok {
                bad.push(format!(
                    "{ctx}: {} is {} {}",
                    f.name,
                    f.status.label(),
                    f.status.detail()
                ));
            }
        }
        bad
    });
}

/// `--compare` without a source: loops proved by induction machine code against machine code,
/// unoptimised against optimised.
#[test]
fn compare_mode_proves_loops() {
    use cverif::bindiff::{Options as CompareOptions, Verdict, compare};
    if !GCC_M3.available() {
        return;
    }
    let src = corpus("loops.c");
    let load = |level: &str| {
        let obj = GCC_M3.try_compile(&src, level, &[]).expect("compile");
        Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF")
    };
    let (old, new) = (load("-O0"), load("-O2"));
    let r = std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut opts = CompareOptions::default();
            opts.verify.work_limit = 30_000;
            opts.verify.jobs = 4;
            compare(&old, &new, None, &opts)
        })
        .unwrap()
        .join()
        .unwrap();
    let mut bad = Vec::new();
    for f in &r.funcs {
        let must = ["l_sum_bytes", "l_strlen", "l_strlen_ptr", "l_popcount"].contains(&f.name.as_str());
        if matches!(f.verdict, Verdict::Different(_)) || (must && f.verdict != Verdict::Equivalent) {
            bad.push(format!("{}: {:?}", f.name, f.verdict));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Recursion and calls to functions with loops (corpus/recursion.c), proved at every level
/// whatever the compiler made of them: kept as recursion, turned into a loop (with an
/// accumulator), or a loop in a callee that is called rather than inlined.
const RECURSION_ALWAYS_PROVED: &[&str] = &["r_count", "r_use_count", "r_last_bit", "r_fact"];

#[test]
fn recursion_is_proved_or_bounded() {
    let src = corpus("recursion.c");
    for_each(&configurations(), |&(tc, level)| {
        let obj = tc.try_compile(&src, level, &[]).expect("compile");
        let r = check_obj(&obj, &src);
        let ctx = format!("recursion.c {} {level}", tc.name);
        let mut bad = Vec::new();
        if r.funcs.is_empty() {
            bad.push(format!("{ctx}: nothing verified"));
        }
        for f in &r.funcs {
            let must = level == "-O0" || RECURSION_ALWAYS_PROVED.contains(&f.name.as_str());
            let ok = if must {
                f.status == Status::Proved
            } else {
                acceptable(&f.status)
            };
            if !ok {
                bad.push(format!(
                    "{ctx}: {} is {} {}",
                    f.name,
                    f.status.label(),
                    f.status.detail()
                ));
            }
        }
        bad
    });
}
