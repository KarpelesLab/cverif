//! Loop shapes of real firmware (`tests/corpus/loops2.c`: loops around calls, over objects other
//! code allocated, sentinel and pointer-chasing loops, loops left from the middle), compiled
//! by gcc and clang for the firmware targets: never rejected, mostly proved by induction at
//! `-Os`, and every mutant rejected or at least not proved.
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
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops2");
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
        .flat_map(|&t| LEVELS.iter().map(move |&l| (t, l)))
        .collect()
}

fn acceptable(s: &Status) -> bool {
    matches!(s, Status::Proved | Status::Bounded(_))
}

/// `(n, function)`: building with `-DMUTANT=n` changes `function`.
const MUTANTS: &[(u32, &str)] = &[
    (1, "q_new_list"),
    (2, "q_each"),
    (3, "q_all"),
    (4, "q_count"),
    (5, "q_sum"),
    (6, "q_skip_spaces"),
    (7, "q_strlen"),
    (8, "q_hash"),
    (9, "q_puts"),
    (10, "q_find"),
    (11, "q_list_len"),
    (12, "q_list_visit"),
    (13, "q_lookup"),
    (14, "q_clear"),
    (15, "q_copy_back"),
    (16, "q_buf_sum"),
    (17, "q_buf_calls"),
    (18, "q_rows"),
    (19, "q_parse_uint"),
    (20, "q_decode_uint"),
    (21, "q_seq_equal"),
    (22, "q_iter_all"),
    (23, "q_buf_keep"),
    (24, "q_buf_put"),
    (25, "q_cmp_swapped"),
    (26, "q_map_bytes"),
    (27, "q_goto_fetch"),
    (28, "q_iter_fold"),
    (29, "q_copy_words"),
    (30, "q_find_word"),
    (31, "q_put_words"),
];

/// Proved by induction with every compiler tried when optimising for size.
const PROVED_AT_OS: &[&str] = &[
    "q_each",
    "q_all",
    "q_sum",
    "q_strlen",
    "q_puts",
    "q_find",
    "q_list_len",
    "q_list_visit",
    "q_lookup",
    "q_decode_uint",
    "q_seq_equal",
    "q_buf_calls",
    "q_iter_all",
    "q_buf_keep",
    "q_buf_put",
    "q_map_bytes",
    "q_goto_fetch",
    "q_iter_fold",
];

#[test]
fn firmware_loops_are_accepted() {
    let src = corpus("loops2.c");
    for_each(&configurations(), |&(tc, level)| {
        let obj = tc.try_compile(&src, level, &[]).expect("compile");
        let r = check_obj(&obj, &src);
        let ctx = format!("loops2.c {} {level}", tc.name);
        let mut bad = Vec::new();
        if r.funcs.len() != MUTANTS.len() {
            bad.push(format!("{ctx}: {} functions verified", r.funcs.len()));
        }
        for f in &r.funcs {
            let must = level == "-Os" && PROVED_AT_OS.contains(&f.name.as_str());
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
        let proved = r.funcs.iter().filter(|f| f.status == Status::Proved).count();
        if proved * 3 < r.funcs.len() * 2 {
            bad.push(format!(
                "{ctx}: only {proved} of {} proved\n{}",
                r.funcs.len(),
                describe(&r)
            ));
        }
        bad
    });
}

#[test]
fn firmware_loop_mutants_are_not_proved() {
    let src = corpus("loops2.c");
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
        rejected * 10 >= items.len() * 9,
        "only {rejected} of {} mutants rejected outright",
        items.len()
    );
}
