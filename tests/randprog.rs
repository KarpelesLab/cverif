//! Random-program differential testing: random C programs without undefined behaviour
//! (`support/randprog.rs`) are compiled with GCC and clang for Cortex-M0/M3/M4 at every
//! optimisation level, and cverif must never report a mismatch, an unsupported construct, a data
//! difference or a front-end error for them.  `BOUNDED` and `INCONCLUSIVE` are allowed (the
//! programs are not written to be easy to prove) but counted.
//!
//! `fixed_seeds` runs a small fixed set in CI.  A campaign runs with
//!
//! ```text
//! CVERIF_RANDPROG=200 cargo test --release --test randprog campaign -- --nocapture
//! ```
//!
//! and these optional variables: `CVERIF_RANDPROG_START` (first seed, default 1000),
//! `CVERIF_RANDPROG_SEEDS` (a comma-separated list instead), `CVERIF_RANDPROG_JOBS` (worker
//! threads, default 4), `CVERIF_RANDPROG_TARGETS` (substrings of target names, e.g. `gcc-m3`),
//! `CVERIF_RANDPROG_LEVELS` (`-O2,-Os`), `CVERIF_RANDPROG_NO` (generator features to switch
//! off), `CVERIF_RANDPROG_WORK` (work limit per function), `CVERIF_RANDPROG_OUT` (where failing
//! programs are saved, default `<target tmp>/randprog-fail`) and `CVERIF_RANDPROG_SHRINK=0`
//! (do not reduce failing programs).  Each failure is saved as `seed-N.c` with a reduced
//! `seed-N-<target><level>-<function>.min.c` and the command line that shows it.
//!
//! Tests skip a compiler that is not installed.

#[path = "support/randprog.rs"]
mod randprog;

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
struct Target {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const TARGETS: &[Target] = &[
    Target {
        name: "gcc-m0",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m0"],
    },
    Target {
        name: "gcc-m3",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m3"],
    },
    Target {
        name: "gcc-m4",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m4", "-mfloat-abi=soft"],
    },
    Target {
        name: "clang-m0",
        cc: "clang",
        flags: &["--target=armv6m-none-eabi", "-mcpu=cortex-m0", "-mthumb"],
    },
    Target {
        name: "clang-m3",
        cc: "clang",
        flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb"],
    },
    Target {
        name: "clang-m4",
        cc: "clang",
        flags: &[
            "--target=armv7em-none-eabi",
            "-mcpu=cortex-m4",
            "-mthumb",
            "-mfloat-abi=soft",
        ],
    },
];

const LEVELS: &[&str] = &["-O0", "-O1", "-O2", "-O3", "-Os", "-Oz"];

/// A build configuration: target and optimisation level.
#[derive(Clone, Copy, Debug)]
struct Build {
    target: Target,
    level: &'static str,
}

impl Build {
    fn tag(&self) -> String {
        format!("{}{}", self.target.name, self.level)
    }
}

fn tmpdir(sub: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(sub);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn have(target: &Target) -> bool {
    toolchain::available(target.cc, target.flags, target.name)
}

/// Compile `src` to `obj`.  `strict` turns the warnings that would mean undefined behaviour in a
/// reduced program into errors.
fn compile(t: Target, level: &str, src: &Path, obj: &Path, strict: bool) -> Result<(), String> {
    let mut cmd = Command::new(t.cc);
    cmd.args(t.flags).args(["-ffreestanding", "-c", level]);
    if strict {
        cmd.args([
            "-Werror=return-type",
            "-Werror=uninitialized",
            "-Werror=implicit-function-declaration",
            "-Werror=int-conversion",
            "-Werror=incompatible-pointer-types",
        ]);
    } else {
        cmd.arg("-w");
    }
    // Build under a unique name and rename: parallel workers never see a partial object.
    let part = obj.with_extension(format!("{}.part", std::process::id()));
    let out = cc_cache::output(cmd.arg(src).arg("-o").arg(&part)).map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    std::fs::rename(&part, obj).map_err(|e| e.to_string())
}

fn work_limit() -> u64 {
    std::env::var("CVERIF_RANDPROG_WORK")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(30_000)
}

/// What a verification run produced, or why there is none.
enum Run {
    Report(Box<Report>),
    /// cverif could not parse a program the compiler accepted.
    Parse(String),
    /// cverif panicked.
    Panic(String),
}

fn run_cverif(src: &Path, obj: &Path, only: Option<&str>) -> Run {
    let image = match Image::from_elf(&minilib::read(obj)) {
        Ok(i) => i,
        Err(e) => return Run::Parse(format!("load ELF: {e}")),
    };
    let src = src.to_path_buf();
    let only = only.map(|s| s.to_string());
    // Term construction recurses deeply: use a large stack, as the command line does.
    let h = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let prog = match cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)) {
                Ok(p) => p,
                Err(e) => return Run::Parse(e),
            };
            let opts = {
                let mut built = Options::default();
                built.jobs = 1;
                built.work_limit = work_limit();
                built.time_limit = Duration::from_secs(120);
                built.only = only.into_iter().collect();
                built
            };
            Run::Report(Box::new(verify(&prog, &image, &opts)))
        })
        .unwrap();
    match h.join() {
        Ok(r) => r,
        Err(e) => Run::Panic(
            e.downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "panic".into()),
        ),
    }
}

/// A result that the test does not accept.
#[derive(Clone, Debug)]
struct Failure {
    seed: u64,
    build: Build,
    /// The function concerned (empty for whole-program failures).
    func: String,
    /// `MISMATCH`, `UNSUPPORTED`, `DATA`, `PARSE`, `PANIC`, `COMPILE`.
    kind: &'static str,
    detail: String,
}

#[derive(Default)]
struct Tally {
    builds: usize,
    status: BTreeMap<&'static str, usize>,
    failures: Vec<Failure>,
    /// Non-proved results that are allowed: (seed, build, function, status, detail).
    soft: Vec<String>,
}

/// Is `detail` "uses `x`, which could not be located" for an `x` that the program declares
/// `static`?
fn unlocated_static(text: &str, detail: &str) -> bool {
    let Some(name) = detail
        .split_once("uses `")
        .and_then(|(_, r)| r.split_once("`, which could not be located"))
        .map(|(n, _)| n)
    else {
        return false;
    };
    text.lines().any(|l| {
        // The declarator, not a function and not the initialiser.
        let decl = l.trim_start().split('=').next().unwrap_or("");
        decl.starts_with("static ")
            && !decl.contains('(')
            && decl
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|w| w == name)
    })
}

fn check_build(seed: u64, src: &Path, b: Build, tally: &Mutex<Tally>) {
    let text = std::fs::read_to_string(src).unwrap();
    let obj = src.with_file_name(format!("seed-{seed}-{}.o", b.tag()));
    let fail = |func: &str, kind: &'static str, detail: String| Failure {
        seed,
        build: b,
        func: func.to_string(),
        kind,
        detail,
    };
    let mut fails = Vec::new();
    let mut counts: Vec<&'static str> = Vec::new();
    let mut soft = Vec::new();
    if let Err(e) = compile(b.target, b.level, src, &obj, false) {
        // The generator wrote something the compiler rejects: a bug in the generator.
        fails.push(fail("", "COMPILE", e));
    } else {
        match run_cverif(src, &obj, None) {
            Run::Parse(e) => fails.push(fail("", "PARSE", e)),
            Run::Panic(e) => fails.push(fail("", "PANIC", e)),
            Run::Report(r) => {
                for f in &r.funcs {
                    match &f.status {
                        // An object with internal linkage that the compiler removed because it
                        // worked out its contents across functions: what the source computes
                        // from it cannot be compared (`docs/limits.md`).
                        Status::Unsupported(d) if unlocated_static(&text, d) => {
                            counts.push("UNLOCATED");
                            soft.push(format!("seed {seed} {} {}: UNLOCATED {d}", b.tag(), f.name));
                            continue;
                        }
                        _ => counts.push(f.status.label()),
                    }
                    match &f.status {
                        Status::Proved => {}
                        Status::Bounded(d) | Status::Inconclusive(d) => {
                            soft.push(format!("seed {seed} {} {}: {} {d}", b.tag(), f.name, f.status.label()))
                        }
                        Status::Mismatch(d) => fails.push(fail(&f.name, "MISMATCH", d.clone())),
                        Status::Unsupported(d) => fails.push(fail(&f.name, "UNSUPPORTED", d.clone())),
                        // Nothing asks for constant time here.
                        Status::CtViolation(d) => fails.push(fail(&f.name, "CT-VIOLATION", d.clone())),
                        other => fails.push(fail(&f.name, other.label(), other.detail().to_string())),
                    }
                }
                for d in &r.data_issues {
                    fails.push(fail("", "DATA", d.clone()));
                }
            }
        }
    }
    let _ = std::fs::remove_file(&obj);
    let mut t = tally.lock().unwrap();
    t.builds += 1;
    for c in counts {
        *t.status.entry(c).or_default() += 1;
    }
    t.failures.extend(fails);
    t.soft.extend(soft);
}

/// Generate the programs of `seeds` and check them under `builds_of(seed)`, on `jobs` threads.
fn run_seeds(seeds: &[u64], cfg: &randprog::Config, builds_of: &dyn Fn(u64) -> Vec<Build>, jobs: usize) -> Tally {
    let dir = tmpdir("randprog");
    let mut work: Vec<(u64, PathBuf, Build)> = Vec::new();
    for &seed in seeds {
        let src = dir.join(format!("seed-{seed}.c"));
        std::fs::write(&src, randprog::generate(seed, cfg)).unwrap();
        for b in builds_of(seed) {
            if have(&b.target) {
                work.push((seed, src.clone(), b));
            }
        }
    }
    let tally = Mutex::new(Tally::default());
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let start = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..jobs.max(1) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some((seed, src, b)) = work.get(i) else { break };
                    check_build(*seed, src, *b, &tally);
                    let n = done.fetch_add(1, Ordering::SeqCst) + 1;
                    if n.is_multiple_of(50) {
                        eprintln!(
                            "  {n}/{} builds checked, {:.0} s",
                            work.len(),
                            start.elapsed().as_secs_f64()
                        );
                    }
                }
            });
        }
    });
    tally.into_inner().unwrap()
}

fn summary(t: &Tally) -> String {
    let mut s = format!("{} builds;", t.builds);
    for (k, v) in &t.status {
        s.push_str(&format!(" {k} {v};"));
    }
    s.push_str(&format!(" {} failures", t.failures.len()));
    s
}

fn describe(f: &Failure) -> String {
    let d: String = f.detail.chars().take(400).collect();
    format!("seed {} {} {} {}: {}", f.seed, f.build.tag(), f.kind, f.func, d)
}

/// Does `text` still show failure `f` (same function, same kind)?
fn still_fails(text: &str, f: &Failure, scratch: &Path) -> bool {
    let src = scratch.join("cand.c");
    let obj = scratch.join("cand.o");
    std::fs::write(&src, text).unwrap();
    if compile(f.build.target, f.build.level, &src, &obj, true).is_err() {
        return false;
    }
    let only = (!f.func.is_empty()).then_some(f.func.as_str());
    match run_cverif(&src, &obj, only) {
        Run::Parse(_) => f.kind == "PARSE",
        Run::Panic(_) => f.kind == "PANIC",
        Run::Report(r) => match f.kind {
            "DATA" => !r.data_issues.is_empty(),
            kind => r.funcs.iter().any(|g| {
                g.name == f.func
                    && g.status.label() == kind
                    && (kind != "UNSUPPORTED" || reason(g.status.detail()) == reason(&f.detail))
            }),
        },
    }
}

/// The reason an unsupported result gives, without what it was comparing (`memory at return:
/// ...: the address of a local object escapes` -> `the address of a local object escapes`).
fn reason(detail: &str) -> &str {
    let r = detail.rsplit(": ").next().unwrap_or(detail);
    r.split_once("uses `")
        .map_or(r, |(_, rest)| rest.split_once('`').map_or(rest, |(_, tail)| tail))
}

/// Matching closing line of the block opened at line `i` (a line ending in `{`).
fn block_end(lines: &[String], i: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (j, l) in lines.iter().enumerate().skip(i) {
        depth += l.matches('{').count() as i32 - l.matches('}').count() as i32;
        if depth <= 0 && j > i {
            return Some(j);
        }
    }
    None
}

/// Line-based reduction (delta debugging over lines and brace-balanced blocks).  Statements
/// are one per line and every expression is UB-free on its own, so deleting lines keeps the
/// program free of undefined behaviour; deletions that break it fail to compile under
/// `-Werror=return-type -Werror=uninitialized` and are rejected.
fn shrink(text: &str, f: &Failure, scratch: &Path, budget: usize) -> String {
    let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
    let mut tries = 0;
    let test = |cand: &[String], tries: &mut usize| {
        *tries += 1;
        still_fails(&(cand.join("\n") + "\n"), f, scratch)
    };
    let mut progress = true;
    while progress && tries < budget {
        progress = false;
        // Whole blocks, outermost first.
        let mut i = 0;
        while i < lines.len() && tries < budget {
            if lines[i].trim_end().ends_with('{')
                && let Some(j) = block_end(&lines, i)
            {
                let mut cand = lines.clone();
                // Keep a trailing `} else {`/`} while (...);` line intact by removing whole lines only.
                cand.drain(i..=j);
                if test(&cand, &mut tries) {
                    lines = cand;
                    progress = true;
                    continue;
                }
            }
            i += 1;
        }
        // Chunks of lines, halving.
        let mut chunk = (lines.len() / 2).max(1);
        while chunk >= 1 && tries < budget {
            let mut i = 0;
            while i < lines.len() && tries < budget {
                let end = (i + chunk).min(lines.len());
                let mut cand = lines.clone();
                cand.drain(i..end);
                if test(&cand, &mut tries) {
                    lines = cand;
                    progress = true;
                } else {
                    i += chunk;
                }
            }
            if chunk == 1 {
                break;
            }
            chunk /= 2;
        }
    }
    lines.join("\n") + "\n"
}

fn save_failures(t: &Tally, cfg: &randprog::Config, shrink_on: bool) {
    let out = std::env::var("CVERIF_RANDPROG_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| tmpdir("randprog-fail"));
    std::fs::create_dir_all(&out).unwrap();
    let scratch = tmpdir("randprog-shrink");
    let mut shrunk: Vec<(u64, String, &'static str)> = Vec::new();
    for f in &t.failures {
        let text = randprog::generate(f.seed, cfg);
        let path = out.join(format!("seed-{}.c", f.seed));
        std::fs::write(&path, &text).unwrap();
        let t = f.build.target;
        let cmd = format!(
            "{} {} -ffreestanding -w -c {} {} -o x.o && cverif x.o {}",
            t.cc,
            t.flags.join(" "),
            f.build.level,
            path.display(),
            path.display()
        );
        let note = out.join(format!("seed-{}-{}-{}.txt", f.seed, f.build.tag(), f.func));
        std::fs::write(&note, format!("{}\n{cmd}\n", describe(f))).unwrap();
        // One reduction per (seed, function, kind): the same failure usually shows in many builds.
        if !shrink_on || f.kind == "COMPILE" || shrunk.contains(&(f.seed, f.func.clone(), f.kind)) {
            continue;
        }
        shrunk.push((f.seed, f.func.clone(), f.kind));
        let min = shrink(&text, f, &scratch, 600);
        let mpath = out.join(format!("seed-{}-{}-{}.min.c", f.seed, f.build.tag(), f.func));
        std::fs::write(&mpath, &min).unwrap();
        eprintln!("  reduced to {} lines: {}", min.lines().count(), mpath.display());
    }
    eprintln!("failing programs saved in {}", out.display());
}

fn env_cfg() -> randprog::Config {
    randprog::Config::from_list(&std::env::var("CVERIF_RANDPROG_NO").unwrap_or_default())
}

fn all_builds() -> Vec<Build> {
    let tsel = std::env::var("CVERIF_RANDPROG_TARGETS").unwrap_or_default();
    let lsel = std::env::var("CVERIF_RANDPROG_LEVELS").unwrap_or_default();
    let mut v = Vec::new();
    for t in TARGETS {
        if !tsel.is_empty() && !tsel.split(',').any(|s| t.name.contains(s.trim())) {
            continue;
        }
        for l in LEVELS {
            if !lsel.is_empty() && !lsel.split(',').any(|s| s.trim() == *l) {
                continue;
            }
            v.push(Build { target: *t, level: l });
        }
    }
    v
}

/// The CI set: a few seeds, each under a different sixth of the build matrix.
#[test]
fn fixed_seeds() {
    let seeds: Vec<u64> = (1..=8).collect();
    let builds = all_builds();
    let cfg = randprog::Config::default();
    let jobs = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let t = run_seeds(
        &seeds,
        &cfg,
        &|seed| {
            builds
                .iter()
                .enumerate()
                .filter(|(i, _)| (*i as u64 + seed).is_multiple_of(6))
                .map(|(_, b)| *b)
                .collect()
        },
        jobs,
    );
    eprintln!("randprog fixed seeds: {}", summary(&t));
    let bad: Vec<String> = t.failures.iter().map(describe).collect();
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

/// Generation is deterministic and every program is accepted by the compilers without
/// warnings that would indicate undefined behaviour.
#[test]
fn generator_is_deterministic_and_clean() {
    let cfg = randprog::Config::default();
    for seed in 0..40 {
        assert_eq!(randprog::generate(seed, &cfg), randprog::generate(seed, &cfg));
    }
    let Some(t) = TARGETS.iter().find(|t| have(t)) else {
        return;
    };
    let dir = tmpdir("randprog");
    for seed in 0..40 {
        let src = dir.join(format!("clean-{seed}.c"));
        std::fs::write(&src, randprog::generate(seed, &cfg)).unwrap();
        let obj = dir.join(format!("clean-{seed}.o"));
        if let Err(e) = compile(*t, "-O2", &src, &obj, true) {
            panic!("seed {seed} does not compile cleanly with {}:\n{e}", t.name);
        }
    }
}

/// (file, function) of `tests/corpus/randprog` whose binary is right only under the compilers'
/// aliasing rule beyond ISO C's effective types, which is no longer assumed: where the build
/// relies on it they are not_sure (proved under that rule, a difference where only ISO C's
/// effective types hold), never proved.  `member_path.c` `f5`: the character member `a1->f1`
/// is read once across stores through `unsigned long *`; `bitfield_alias.c` `store_bf` and
/// `store_bf_uint`: `*a0` is read once across a store to a bit-field.
const BEYOND_ISO: &[(&str, &str)] = &[
    ("member_path.c", "f5"),
    ("bitfield_alias.c", "store_bf"),
    ("bitfield_alias.c", "store_bf_uint"),
];

const NOT_SURE_BEYOND_ISO: &str = "not_sure: proved where accesses through incompatible types never meet (the \
     compilers' aliasing rule beyond ISO C's effective types), but where only ISO C's effective-type rules hold: ";

/// Reduced programs of the bugs random testing found (`tests/corpus/randprog`), under every
/// build: every function proved, except those listed, which may be inconclusive (a static
/// function the compiler specialised to its callers is verified through them; `*`: any
/// function may also stop at a limit) or unsupported because an object could not be located
/// (one the compiler stored in its own representation).  (One test per target, so that they
/// run in parallel.)
fn corpus_regressions(target: &str) {
    type Case = (&'static str, &'static [&'static str], &'static [&'static str]);
    let cases: &[Case] = &[
        ("static_specialised.c", &["safe_add", "side_effect"], &[]),
        ("extern_objects.c", &[], &[]),
        ("ghost_static.c", &[], &[]),
        ("q31_dsp.c", &[], &[]),
        ("dsp_pack.c", &[], &[]),
        ("sealed_static.c", &[], &[]),
        ("aligned_frame.c", &[], &[]),
        ("or_const_frame.c", &[], &[]),
        ("object_bounds.c", &[], &[]),
        ("folded_table.c", &[], &[]),
        ("int_long_alias.c", &[], &[]),
        ("declared_type.c", &[], &[]),
        ("member_type.c", &[], &[]),
        ("member_path.c", &[], &[]),
        ("bitfield_alias.c", &[], &[]),
        ("static_range.c", &[], &[]),
        ("static_shift.c", &[], &[]),
        ("dead_initialiser.c", &[], &["f4"]),
        ("local_holder.c", &[], &["bump", "peek"]),
        ("folded_const.c", &[], &[]),
        ("shrunk_static.c", &[], &["set_mode", "get_mode"]),
        (
            "byte_flag.c",
            &[],
            &["set_state", "get_state", "clear_mode", "get_mode"],
        ),
        ("ghost_pointer.c", &[], &["f1"]),
        ("static_garbage_result.c", &["*"], &[]),
        ("rem_index.c", &["*"], &[]),
    ];
    let dir = tmpdir("randprog-corpus");
    let mut bad = Vec::new();
    for (file, inconclusive, unlocated) in cases {
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/randprog")
            .join(file);
        for b in all_builds().into_iter().filter(|b| b.target.name == target) {
            if !have(&b.target) {
                continue;
            }
            let obj = dir.join(format!("{}-{}.o", file.trim_end_matches(".c"), b.tag()));
            compile(b.target, b.level, &src, &obj, false).unwrap_or_else(|e| panic!("{file} {}: {e}", b.tag()));
            match run_cverif(&src, &obj, None) {
                Run::Report(r) => {
                    assert!(!r.funcs.is_empty(), "{file} {}: nothing verified", b.tag());
                    for f in &r.funcs {
                        let ok = match &f.status {
                            Status::Proved => true,
                            // A routine of the run-time library the object is linked with (see
                            // `support/minilib.rs`), not a function of the corpus file: on the
                            // M0, libgcc's division routines and `__aeabi_lmul` are not proved
                            // at this work limit (`docs/how-it-works.md`, "Library routines
                            // without source"), and the callers say what they rest on.  Never
                            // a difference, though.
                            Status::Bounded(_) | Status::Inconclusive(_) if f.library.is_some() => true,
                            // A function that rests on such an unproved routine (`__aeabi_lmul`,
                            // the 64-bit and soft-float ones) is not PROVED, and says so.
                            Status::Inconclusive(why) if why.starts_with("rests on what the run-time routine") => true,
                            Status::Inconclusive(d) => {
                                inconclusive.contains(&f.name.as_str())
                                    || inconclusive.contains(&"*")
                                    || (BEYOND_ISO.contains(&(*file, f.name.as_str()))
                                        && d.starts_with(NOT_SURE_BEYOND_ISO))
                            }
                            Status::Bounded(_) => inconclusive.contains(&"*"),
                            Status::Unsupported(d) => {
                                unlocated.contains(&f.name.as_str()) && d.contains("could not be located")
                            }
                            _ => false,
                        };
                        if !ok {
                            bad.push(format!(
                                "{file} {}: {} {} {}",
                                b.tag(),
                                f.status.label(),
                                f.name,
                                f.status.detail()
                            ));
                        }
                    }
                    bad.extend(r.data_issues.iter().map(|d| format!("{file} {}: DATA {d}", b.tag())));
                }
                Run::Parse(e) | Run::Panic(e) => bad.push(format!("{file} {}: {e}", b.tag())),
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn corpus_regressions_gcc_m0() {
    corpus_regressions("gcc-m0");
}

#[test]
fn corpus_regressions_gcc_m3() {
    corpus_regressions("gcc-m3");
}

#[test]
fn corpus_regressions_gcc_m4() {
    corpus_regressions("gcc-m4");
}

#[test]
fn corpus_regressions_clang_m0() {
    corpus_regressions("clang-m0");
}

#[test]
fn corpus_regressions_clang_m3() {
    corpus_regressions("clang-m3");
}

#[test]
fn corpus_regressions_clang_m4() {
    corpus_regressions("clang-m4");
}

/// The long campaign: `CVERIF_RANDPROG=<number of seeds>`.
#[test]
fn campaign() {
    let Ok(n) = std::env::var("CVERIF_RANDPROG") else {
        eprintln!("set CVERIF_RANDPROG=<seeds> to run the random-program campaign");
        return;
    };
    let seeds: Vec<u64> = match std::env::var("CVERIF_RANDPROG_SEEDS") {
        Ok(list) => list.split(',').filter_map(|s| s.trim().parse().ok()).collect(),
        Err(_) => {
            let n: u64 = n.parse().expect("CVERIF_RANDPROG: number of seeds");
            let start: u64 = std::env::var("CVERIF_RANDPROG_START")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(1000);
            (start..start + n).collect()
        }
    };
    let jobs: usize = std::env::var("CVERIF_RANDPROG_JOBS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4);
    let cfg = env_cfg();
    let builds = all_builds();
    let start = Instant::now();
    let t = run_seeds(&seeds, &cfg, &|_| builds.clone(), jobs);
    eprintln!(
        "randprog campaign: {} seeds, {:.0} s: {}",
        seeds.len(),
        start.elapsed().as_secs_f64(),
        summary(&t)
    );
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    for s in &t.soft {
        let k = s.split(": ").nth(1).unwrap_or("").chars().take(60).collect::<String>();
        *by_kind.entry(k).or_default() += 1;
    }
    for (k, v) in by_kind.iter().rev().take(15) {
        eprintln!("  {v:5}  {k}");
    }
    for f in &t.failures {
        eprintln!("FAIL {}", describe(f));
    }
    if !t.failures.is_empty() {
        save_failures(
            &t,
            &cfg,
            std::env::var("CVERIF_RANDPROG_SHRINK").map_or(true, |v| v != "0"),
        );
    }
    assert!(t.failures.is_empty(), "{} failures", t.failures.len());
}
