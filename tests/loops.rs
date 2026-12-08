//! Loops whose trip count depends on the input, end to end: the loop corpus compiled by gcc
//! and clang at every optimisation level must never be rejected and must be *proved* (by
//! induction, not merely explored to a bound) where the code keeps the shape of the source;
//! loop mutants must be rejected, and mutants that only differ after many iterations — beyond
//! the reach of path exploration — must never be proved.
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
        let out = cc_cache::output(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-ffreestanding", "-c", level, "-I"])
                .arg(corpus("include"))
                .args(extra)
                .arg(src)
                .arg("-o")
                .arg(&obj),
        )
        .map_err(|e| e.to_string())?;
        if out.status.success() {
            // With the library routines it calls, as a firmware has them (see
            // `support/minilib.rs`).
            let linked = obj.with_extension(format!("{}.linked.o", std::process::id()));
            minilib::link(self.cc, self.flags, &obj, &linked)?;
            Ok(linked)
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// Is the compiler installed and able to generate code for this target?
    fn available(&self) -> bool {
        toolchain::available(self.cc, self.flags, self.name)
    }
}

fn check_obj(obj: &Path, src: &Path) -> Report {
    check_with(obj, src, 30_000)
}

/// A work budget, not a time limit: the outcome must not depend on the speed of the machine.
fn check_with(obj: &Path, src: &Path, work_limit: u64) -> Report {
    let image = Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF");
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &cverif::c::Options::for_image(&image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.work_limit = work_limit;
        // The tests already run one configuration per thread.
        built.jobs = 1;
        built
    };
    // (The results of the library routines linked in are what the results that rest on them
    // name, in `modulo`.)
    let mut r = verify(&prog, &image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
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
    configurations_of(TOOLCHAINS)
}

fn configurations_of(tcs: &[Toolchain]) -> Vec<(Toolchain, &'static str)> {
    tcs.iter()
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
    (25, "ml_deep_nested"),
];

fn run_mutants(mutants: &[(u32, &str)], judge: impl Fn(&Status) -> bool + Sync, what: &str) {
    run_mutants_with(TOOLCHAINS, mutants, judge, what);
}

fn run_mutants_with(tcs: &[Toolchain], mutants: &[(u32, &str)], judge: impl Fn(&Status) -> bool + Sync, what: &str) {
    let src = corpus("mutants_l.c");
    let mut items = Vec::new();
    for (tc, level) in configurations_of(tcs) {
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

/// Every mutant is a mismatch.  (One test per toolchain, so that they run in parallel.)
fn loop_mutants_are_rejected(tc: Toolchain) {
    run_mutants_with(&[tc], MUTANTS, |s| matches!(s, Status::Mismatch(_)), "a mismatch");
}

#[test]
fn loop_mutants_are_rejected_gcc_m3() {
    loop_mutants_are_rejected(GCC_M3);
}

#[test]
fn loop_mutants_are_rejected_gcc_m0() {
    loop_mutants_are_rejected(GCC_M0);
}

#[test]
fn loop_mutants_are_rejected_clang_m0plus_ropi() {
    loop_mutants_are_rejected(CLANG_M0PLUS_ROPI);
}

#[test]
fn loop_mutants_are_rejected_clang_m3_rwpi() {
    loop_mutants_are_rejected(CLANG_M3_RWPI);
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

/// GCC 13's `-funroll-loops` code for two loops of the corpus, checked in as assembly (GCC 13
/// is the arm-none-eabi compiler of Ubuntu 24.04, not the one these tests are usually run
/// with).  It differs from later versions in one jump: the remainder of seven iterations is
/// entered through a jump backwards into the chain of remainder iterations.  The search for a
/// pairing first takes that jump's target for a loop head, and the unrolled loop's
/// synchronised base case then has to go by the counter, not by the accumulator, which
/// cannot tell iterations apart (`sync_key`).  The loops must be proved, and mutants of the
/// remainder, of its entry and of the unrolled body rejected.
#[test]
fn gcc13_unrolled_loops_with_a_backward_remainder_entry() {
    if !GCC_M3.available() {
        return;
    }
    let dir = corpus("loops_gcc13");
    let src = dir.join("src.c");
    // (function, text, replacement, MISMATCH required): each mutant changes one function and
    // leaves the other.  A mutant that runs the remainder or the body a wrong number of times
    // misses the exit test (an equality, or the borrow of the counter's decrement) and goes
    // round some 2^29 times before it returns: only a MISMATCH beyond any path's reach, which
    // must not be proved.  The others differ in a value and must be a MISMATCH.
    let mutants: &[(&str, &str, &str, bool)] = &[
        // The first of seven remainder iterations folded with a wrong constant.
        ("l_countdown", "add     r0, r3, #31", "add     r0, r3, #30", true),
        // A remainder of five dispatched as one of seven.
        (
            "l_countdown",
            "cmp     r1, #5\n        beq     .L31",
            "cmp     r1, #4\n        beq     .L31",
            false,
        ),
        // The counter of the unrolled body steps by seven.
        ("l_countdown", "subs    r3, r3, #8", "subs    r3, r3, #7", false),
        // One multiplication of the unrolled body by 17 instead of 31.
        (
            "l_countdown",
            "rsb     r0, r1, r1, lsl #5\n        add     r0, r0, r2\n        sub     ip, r3, #3",
            "rsb     r0, r1, r1, lsl #4\n        add     r0, r0, r2\n        sub     ip, r3, #3",
            true,
        ),
        // The unrolled body skips a byte.
        ("l_sum_bytes", "ldrb    r2, [r3, #8]!", "ldrb    r2, [r3, #9]!", false),
        // The last byte of the unrolled body read twice.
        ("l_sum_bytes", "ldrb    r1, [r3, #7]", "ldrb    r1, [r3, #8]", true),
        // The remainder of seven starts at the second byte.
        ("l_sum_bytes", "ldrb    r0, [r2]", "ldrb    r0, [r2, #1]", true),
        // A remainder of two dispatched as one of three.
        (
            "l_sum_bytes",
            "cmp     r1, #2\n        beq     .L71",
            "cmp     r1, #2\n        beq     .L72",
            false,
        ),
    ];
    let mut items = Vec::new();
    for level in ["O2", "O3"] {
        let text = std::fs::read_to_string(dir.join(format!("unroll-{level}.s"))).unwrap();
        items.push((level, None, text.clone()));
        for (k, &(f, from, to, quick)) in mutants.iter().enumerate() {
            assert_eq!(text.matches(from).count(), 1, "{level}: mutant {k} ({from:?})");
            items.push((level, Some((k, f, quick)), text.replace(from, to)));
        }
    }
    for_each(&items, |(level, mutant, text)| {
        let tag = mutant.map_or("orig".to_string(), |(k, ..)| format!("m{k}"));
        let asm = tmp(&format!("gcc13-unroll-{level}-{tag}.s"));
        let obj = asm.with_extension("o");
        std::fs::write(&asm, text).unwrap();
        let out = cc_cache::output(Command::new(GCC).args(["-c", "-o"]).arg(&obj).arg(&asm)).unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let r = check_obj(&obj, &src);
        let ctx = format!("loops_gcc13 -{level} {tag}");
        let mut bad = Vec::new();
        for f in &r.funcs {
            let ok = match mutant {
                Some((_, m, true)) if *m == f.name => matches!(f.status, Status::Mismatch(..)),
                Some((_, m, false)) if *m == f.name => f.status != Status::Proved,
                _ => f.status == Status::Proved,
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
        if r.funcs.len() != 2 {
            bad.push(format!("{ctx}: {} functions\n{}", r.funcs.len(), describe(&r)));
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
