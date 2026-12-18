//! Loops of an interpreter whose machine code the proof by induction needs one more fact for
//! (`tests/corpus/interp_loops.c`, the shapes MicroPython has), compiled by gcc and clang for the
//! firmware targets: proved where listed, never rejected, and every mutant rejected or at
//! least not proved.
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
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("interp_loops");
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
        let out = Command::new(self.cc)
            .args(self.flags)
            .args(["-ffreestanding", "-c", level, "-I"])
            .arg(corpus("include"))
            .args(extra)
            .arg(src)
            .arg("-o")
            .arg(&part)
            .output()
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
    // (`e_heap_delete`: clang keeps members of one node across stores to other members
    // of another, which it does with strict aliasing only.  The build does not record its
    // options, and two structures of one type are no longer taken to be one or apart
    // where the code may have been built with `-fno-strict-aliasing`.)
    const NO_LONGER_ASSUMED: &[(&str, &str)] = &[
        ("clang-m0plus-ropi -O2", "e_term"),
        ("clang-m0plus-ropi -Os", "e_term"),
        ("clang-m0plus-ropi -Os", "e_heap_delete"),
    ];
    let complaints: Vec<String> = (complaints.into_iter())
        .filter(|c| c.contains("mutant") || !NO_LONGER_ASSUMED.iter().any(|(b, n)| bounded_only(c, b, n)))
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
    (1, "e_is_subclass"),
    (2, "e_reverse"),
    (3, "e_pad"),
    (4, "e_mul_overflow"),
    (5, "e_pool_len"),
    (6, "e_insert"),
    (7, "e_term"),
    (8, "e_cast"),
    (9, "e_heap_delete"),
];

/// Every function is proved in every configuration but these (toolchain, level, function).
const NOT_PROVED: &[(&str, &str, &str)] = &[
    // (unrolled by four, with a remainder loop)
    ("clang-m0plus-ropi", "-O2", "e_reverse"),
    // (clang keeps whether the pad is one character as a flag instead of the size)
    ("clang-m0plus-ropi", "-Os", "e_pad"),
    ("clang-m0plus-ropi", "-O2", "e_pad"),
    // (gcc peels the first round, the loop is entered at its test by a forward jump)
    ("gcc-m3", "-O2", "e_term"),
    ("gcc-m0", "-O2", "e_term"),
    ("gcc-m4", "-O2", "e_term"),
    // (unrolled)
    ("clang-m0plus-ropi", "-O2", "e_pool_len"),
    ("clang-m0plus-ropi", "-O2", "e_insert"),
    ("clang-m0plus-ropi", "-O2", "e_heap_delete"),
];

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
fn interpreter_loops_are_proved() {
    let src = corpus("interp_loops.c");
    for_each(&configurations(), |&(tc, level)| {
        let obj = tc.try_compile(&src, level, &[]).expect("compile");
        let r = check_obj(&obj, &src);
        let ctx = format!("interp_loops.c {} {level}", tc.name);
        let mut bad = Vec::new();
        if r.funcs.len() != MUTANTS.len() {
            bad.push(format!("{ctx}: {} functions verified", r.funcs.len()));
        }
        for f in &r.funcs {
            let must = !NOT_PROVED.contains(&(tc.name, level, f.name.as_str()));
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

#[test]
fn interpreter_loop_mutants_are_rejected() {
    let src = corpus("interp_loops.c");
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
    let rejected = rejected.into_inner();
    assert!(
        rejected == items.len(),
        "only {rejected} of {} mutants rejected outright",
        items.len()
    );
}
