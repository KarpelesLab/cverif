//! Loops that come with a function the compiler inlines (`tests/corpus/loops3.c`): the
//! function verified has no loop of its own, the source has it in a function it calls, the
//! binary has it inline.  The cut point is inside the followed callee, its relation covers
//! the callers' locals too, and the step resumes the callers when the callee returns.  Built
//! by gcc and clang for the firmware targets: proved at `-Os` (and mostly at `-O2`), and
//! every mutant rejected or at least not proved.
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
const GCC_M4: Toolchain = Toolchain {
    name: "gcc-m4",
    cc: GCC,
    flags: &["-mthumb", "-mcpu=cortex-m4"],
};
const TOOLCHAINS: &[Toolchain] = &[GCC_M3, GCC_M0, GCC_M4, CLANG_M0PLUS_ROPI];

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops3");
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

fn check_obj(obj: &Path, src: &Path) -> Report {
    check_with(obj, src, 30_000)
}

/// A work budget, not a time limit: the outcome must not depend on the speed of the machine.
fn check_with(obj: &Path, src: &Path, work_limit: u64) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &cverif::c::Options::for_image(&image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.work_limit = work_limit;
        // The tests already run one configuration per thread.
        built.jobs = 1;
        built
    };
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    let mut r = verify(&prog, &image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

/// Verify one function of the object.
fn check_only(obj: &Path, src: &Path, name: &str) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &cverif::c::Options::for_image(&image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.work_limit = 30_000;
        built.jobs = 1;
        built.only = vec![name.to_string()];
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
    // Proved before only under an assumption no longer made (the compilers' aliasing rule
    // beyond ISO C's effective types, or GCC's object size limit PTRDIFF_MAX): the correct
    // builds of these (build, function) are explored to a bound now, and stay unproved.
    // (Never a mutant: those complaints say so and are kept.)
    const NO_LONGER_ASSUMED: &[(&str, &str)] = &[
        ("gcc-m0 -Os", "r_new_zeroed"),
        ("gcc-m3 -Os", "r_new_zeroed"),
        ("gcc-m4 -Os", "r_new_zeroed"),
    ];
    let complaints: Vec<String> = (complaints.into_iter())
        .filter(|c| {
            c.contains("mutant")
                || !NO_LONGER_ASSUMED
                    .iter()
                    .any(|(b, n)| c.contains(&format!("{b}: {n} is BOUNDED")))
        })
        .collect();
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
    (1, "r_hash"),
    (2, "r_named"),
    (3, "r_visit"),
    (4, "r_lookup"),
    (5, "r_fits"),
    (6, "r_sum_buf"),
    (7, "r_longer"),
    (8, "r_new_zeroed"),
    (9, "r_any_prefix"),
];

/// Not proved by every compiler at `-O2` (clang unrolls the loops or duplicates their tests
/// into shapes the induction does not take yet).
const MAY_BE_BOUNDED_AT_O2: &[&str] = &["r_hash", "r_lookup", "r_longer", "r_new_zeroed"];

/// A callee's loop inside the function's own: proved with gcc at `-Os` (clang and `-O2` keep
/// more of the outer loop's state in the inner one than the relation guesses yet).
const GCC_OS_ONLY: &[&str] = &["r_any_prefix"];

#[test]
fn callee_loops_are_proved() {
    let src = corpus("loops3.c");
    for_each(&configurations(), |&(tc, level)| {
        let obj = tc.try_compile(&src, level, &[]).expect("compile");
        let r = check_obj(&obj, &src);
        let ctx = format!("loops3.c {} {level}", tc.name);
        let mut bad = Vec::new();
        if r.funcs.len() != MUTANTS.len() {
            bad.push(format!("{ctx}: {} functions verified", r.funcs.len()));
        }
        for f in &r.funcs {
            let may = (level == "-O2" && MAY_BE_BOUNDED_AT_O2.contains(&f.name.as_str()))
                || ((level != "-Os" || tc.cc != GCC) && GCC_OS_ONLY.contains(&f.name.as_str()));
            let ok = if may {
                acceptable(&f.status)
            } else {
                f.status == Status::Proved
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

#[test]
fn callee_loop_mutants_are_not_proved() {
    let src = corpus("loops3.c");
    let mut items = Vec::new();
    for (tc, level) in configurations() {
        for &(n, name) in MUTANTS {
            items.push((tc, level, n, name));
        }
    }
    let rejected = std::sync::atomic::AtomicUsize::new(0);
    for_each(&items, |&(tc, level, n, name)| {
        let obj = tc
            .try_compile(&src, level, &[&format!("-DMUTANT={n}")])
            .expect("compile");
        let r = check_only(&obj, &src, name);
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        let mut bad = Vec::new();
        match &f.status {
            Status::Mismatch(_) => {
                rejected.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            Status::Proved => bad.push(format!("mutant {n} ({name}) {} {level}: PROVED", tc.name)),
            _ => {}
        }
        bad
    });
    // (mutant 1 differs from the 42nd iteration on: only the step can tell, and it does not
    // prove it, which is all that can be asked)
    let rejected = rejected.into_inner();
    assert!(
        rejected * 8 >= items.len() * 7,
        "only {rejected} of {} mutants rejected outright",
        items.len()
    );
}
