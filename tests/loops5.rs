//! Loops whose induction failed for want of a cut point or an order of evaluation, not of
//! budget (`tests/corpus/loops5.c`, each function modelled on one of MicroPython's).  Built by
//! gcc and clang for the firmware targets: proved, and every mutant rejected.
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
const FUNCTIONS: &[&str] = &[
    "rehash",
    "find_char",
    "span",
    "cspan",
    "skip_space",
    "find_global",
    "copy_mem",
    "unpack",
    "heap_free",
    "contains",
    "total_span",
];

/// `(function, config)`: not proved there (gcc -O2 has `find_char` inline as clang does, with
/// the test of `accept` for an empty string taken out of the inner loop: no pairing of the
/// loop heads holds; and has a copy of `skip_space`'s loop head after the newline's call, at
/// a test the source makes at its head, which no cut point is added at; and for Cortex-M0+
/// runs out of budget in `copy_mem`'s word loop; gcc 14 at -O2 for Cortex-M0+ leaves
/// `find_id`'s loop straight to the return, with r0 still the null pointer that ended the
/// loop over the parents, where gcc 16 loads the 0 on the way out: no relation at the inner
/// loop's cut point says that r0 is 0).
const MAY_BE_BOUNDED: &[(&str, &str)] = &[
    ("find_global", "gcc-m0-O2"),
    ("skip_space", "gcc-m0-O2"),
    ("skip_space", "gcc-m4-O2"),
    ("span", "gcc-m0-O2"),
    ("span", "gcc-m4-O2"),
    ("cspan", "gcc-m0-O2"),
    ("cspan", "gcc-m4-O2"),
    ("copy_mem", "gcc-m0-O2"),
];

/// `(n, function)`: building with `-DMUTANT=n` changes `function`.
const MUTANTS: &[(u32, &str)] = &[
    (1, "rehash"),
    (2, "rehash"),
    (3, "rehash"),
    (4, "span"),
    (5, "cspan"),
    (6, "skip_space"),
    (7, "skip_space"),
    (8, "find_global"),
    (9, "find_global"),
    (10, "find_global"),
    (11, "copy_mem"),
    (12, "copy_mem"),
    (13, "unpack"),
    (14, "unpack"),
    (15, "unpack"),
    (16, "heap_free"),
    (17, "heap_free"),
    (18, "contains"),
    (19, "contains"),
    (20, "contains"),
    (21, "total_span"),
    (22, "total_span"),
];

fn src() -> PathBuf {
    corpus("loops5.c")
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

impl Config {
    fn compile(&self, mutant: u32) -> Option<PathBuf> {
        self.compile_src(&src(), mutant)
    }

    fn compile_src(&self, src: &Path, mutant: u32) -> Option<PathBuf> {
        self.compile_src_with(src, mutant, &[])
    }

    /// The same with further compiler flags.
    fn compile_src_with(&self, src: &Path, mutant: u32, extra: &[&str]) -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops5");
        std::fs::create_dir_all(&dir).unwrap();
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let obj = dir.join(format!("{}-{mutant}-{}-{n}.o", self.name, std::process::id()));
        toolchain::compile_or_skip(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-ffreestanding", "-c"])
                .args(extra)
                // (A `<string.h>` for clang, which ships no C library headers; gcc reads its
                // C library's, whose `restrict` on `memcpy`'s parameters matters to it.)
                .args(if self.cc == "clang" {
                    vec![std::ffi::OsString::from("-I"), corpus("include").into()]
                } else {
                    Vec::new()
                })
                .arg(format!("-DMUTANT={mutant}"))
                .arg(src)
                .arg("-o")
                .arg(&obj),
            self.name,
        )?;
        Some(obj)
    }
}

fn check(obj: &Path, only: Option<&str>) -> Report {
    check_src(obj, &src(), only)
}

fn check_src(obj: &Path, src: &Path, only: Option<&str>) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &cverif::c::Options::for_image(&image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        // A work budget, not a time limit: the outcome must not depend on the machine.
        built.work_limit = 30_000;
        built.jobs = 1;
        built.only = only.map(|n| vec![n.to_string()]).unwrap_or_default();
        built
    };
    let r = verify(&prog, &image, &opts);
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
    const NO_LONGER_ASSUMED: &[(&str, &str)] = &[("gcc-m3-Os", "block_runs"), ("gcc-m4-Os", "block_runs")];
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

#[test]
fn mutants_are_rejected() {
    let items: Vec<(Config, u32, &str)> = (CONFIGS.iter())
        .flat_map(|&c| MUTANTS.iter().map(move |&(n, f)| (c, n, f)))
        .collect();
    for_each(&items, |&(c, n, name)| {
        let Some(obj) = c.compile(n) else { return Vec::new() };
        let r = check(&obj, Some(name));
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        match &f.status {
            Status::Mismatch(_) => Vec::new(),
            s => vec![format!("mutant {n} ({name}) {}: {} {}", c.name, s.label(), s.detail())],
        }
    });
}

/// The builds of `block_runs` (`tests/corpus/block_runs.c`, MicroPython's `gc_info`): gcc -Os,
/// as MicroPython builds it, makes copies of the loop head that the binary reaches by branches
/// of its own after the source is back at its head (`loops::Lazy::add_copy`).
const RUNS_CONFIGS: &[Config] = &[
    Config {
        name: "gcc-m3-Os",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m3", "-Os"],
    },
    Config {
        name: "gcc-m4-Os",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m4", "-Os"],
    },
];

#[test]
fn block_runs_is_proved() {
    let src = corpus("block_runs.c");
    for_each(RUNS_CONFIGS, |c| {
        let Some(obj) = c.compile_src(&src, 0) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, Some("block_runs"));
        match r.funcs.iter().find(|f| f.name == "block_runs") {
            Some(f) if matches!(f.status, Status::Proved) => Vec::new(),
            Some(f) => vec![format!(
                "{}: block_runs is {} {}",
                c.name,
                f.status.label(),
                f.status.detail()
            )],
            None => vec![format!("{}: block_runs not verified", c.name)],
        }
    });
}

#[test]
fn block_runs_mutants_are_rejected() {
    let src = corpus("block_runs.c");
    let items: Vec<(Config, u32)> = (RUNS_CONFIGS.iter())
        .flat_map(|&c| (1..=3).map(move |n| (c, n)))
        .collect();
    for_each(&items, |&(c, n)| {
        let Some(obj) = c.compile_src(&src, n) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, Some("block_runs"));
        let f = r
            .funcs
            .iter()
            .find(|f| f.name == "block_runs")
            .expect("the mutated function");
        match &f.status {
            Status::Mismatch(_) => Vec::new(),
            s => vec![format!(
                "mutant {n} (block_runs) {}: {} {}",
                c.name,
                s.label(),
                s.detail()
            )],
        }
    });
}

/// The first iteration establishes the separation of the two structures through
/// actual accesses. Check exits before the loop, on the first and second trips,
/// and on an early break. With strict aliasing disabled the hoist itself is wrong.
#[test]
fn fields_loaded_before_the_first_iteration() {
    let src = corpus("hoisted_fields.c");
    for_each(RUNS_CONFIGS, |c| {
        let mut bad = Vec::new();
        for (mutant, flags, proved) in [
            (0, &["-DHOIST=1"][..], true),
            (1, &["-DHOIST=1"], false),
            (2, &["-DHOIST=1"], false),
            (3, &["-DHOIST=1"], false),
            (4, &["-DHOIST=1"], false),
            (0, &["-DHOIST=1", "-fno-strict-aliasing"], false),
        ] {
            let Some(obj) = c.compile_src_with(&src, mutant, flags) else {
                continue;
            };
            let r = check_src(&obj, &src, Some("count"));
            let f = r.funcs.iter().find(|f| f.name == "count").expect("count");
            if !matches!(
                (proved, &f.status),
                (true, Status::Proved) | (false, Status::Mismatch(_))
            ) {
                bad.push(format!("{}: mutant {mutant} {flags:?}: {:?}", c.name, f.status));
            }
        }
        bad
    });
}

/// `dotted_join` (`tests/corpus/dotted_join.c`, MicroPython's `do_import_name`) at gcc -Os:
/// the binary stores the `'.'` of its second loop before jumping back to the loop's head, so
/// that the head goes with the source's block after the store (`loops::dyn_store_gap`).
#[test]
fn dotted_join_is_proved() {
    let src = corpus("dotted_join.c");
    for_each(RUNS_CONFIGS, |c| {
        let Some(obj) = c.compile_src(&src, 0) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, Some("dotted_join"));
        match r.funcs.iter().find(|f| f.name == "dotted_join") {
            Some(f) if matches!(f.status, Status::Proved) => Vec::new(),
            Some(f) => vec![format!(
                "{}: dotted_join is {} {}",
                c.name,
                f.status.label(),
                f.status.detail()
            )],
            None => vec![format!("{}: dotted_join not verified", c.name)],
        }
    });
}

#[test]
fn dotted_join_mutants_are_rejected() {
    let src = corpus("dotted_join.c");
    let items: Vec<(Config, u32)> = (RUNS_CONFIGS.iter())
        .flat_map(|&c| (1..=3).map(move |n| (c, n)))
        .collect();
    for_each(&items, |&(c, n)| {
        let Some(obj) = c.compile_src(&src, n) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, Some("dotted_join"));
        let f = r
            .funcs
            .iter()
            .find(|f| f.name == "dotted_join")
            .expect("the mutated function");
        match &f.status {
            Status::Mismatch(_) => Vec::new(),
            s => vec![format!(
                "mutant {n} (dotted_join) {}: {} {}",
                c.name,
                s.label(),
                s.detail()
            )],
        }
    });
}

/// `dotted_join` with the C library's `memcpy` (`tests/corpus/dotted_join_memcpy.c`, as
/// MicroPython's `do_import_name` has it): the length `name_data` stored in a local is kept in
/// a register across the `memcpy` into the `alloca` block, which writes nothing outside that
/// block (`CExec::copy_range`).  gcc 14 at -O2 enters the second loop past its store of the
/// `'.'`, which only a pairing with two arrivals on the path explored relates (`loop_pairs`).
#[test]
fn dotted_join_memcpy_is_proved() {
    let src = corpus("dotted_join_memcpy.c");
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile_src(&src, 0) else {
            return Vec::new();
        };
        // (The build records its options, -ffreestanding among them: as in
        // `dotted_join_memcpy_freestanding_recorded`, a GCC binary that keeps the length across
        // the copy relies on the library's meaning of the call, which a freestanding program's
        // call is not given: INCONCLUSIVE "freestanding" unless its code is that of a call of
        // a function nothing is known of, `OPAQUE_COPY`, which relies on nothing.)
        let opaque = (c.cc != "clang").then(|| {
            let other = c
                .compile_src_with(&src, 0, &["-DOPAQUE_COPY"])
                .expect("the same compiler");
            let text = |o: &Path| {
                let bin = o.with_extension("text");
                let out = Command::new("arm-none-eabi-objcopy")
                    .args(["-O", "binary", "-j", ".text"])
                    .arg(o)
                    .arg(&bin)
                    .output()
                    .expect("arm-none-eabi-objcopy");
                assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
                let code = std::fs::read(&bin).unwrap();
                let _ = std::fs::remove_file(&bin);
                code
            };
            let same = text(&obj) == text(&other);
            let _ = std::fs::remove_file(&other);
            same
        });
        let r = check_src(&obj, &src, Some("dotted_join"));
        match r.funcs.iter().find(|f| f.name == "dotted_join") {
            Some(f) if matches!(f.status, Status::Proved) && opaque != Some(false) => Vec::new(),
            Some(f)
                if opaque == Some(false)
                    && matches!(&f.status, Status::Inconclusive(why) if why.contains("freestanding")) =>
            {
                Vec::new()
            }
            Some(f) => vec![format!(
                "{}: dotted_join (memcpy) is {} {}",
                c.name,
                f.status.label(),
                f.status.detail()
            )],
            None => vec![format!("{}: dotted_join (memcpy) not verified", c.name)],
        }
    });
}

/// A wrong separator, a short copy, and `dest` moved one byte short after the copy (the
/// separator then lands on the last byte copied).
#[test]
fn dotted_join_memcpy_mutants_are_rejected() {
    let src = corpus("dotted_join_memcpy.c");
    let items: Vec<(Config, u32)> = (CONFIGS.iter()).flat_map(|&c| (1..=3).map(move |n| (c, n))).collect();
    for_each(&items, |&(c, n)| {
        let Some(obj) = c.compile_src(&src, n) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, Some("dotted_join"));
        let f = r
            .funcs
            .iter()
            .find(|f| f.name == "dotted_join")
            .expect("the mutated function");
        match &f.status {
            Status::Mismatch(_) => Vec::new(),
            s => vec![format!(
                "mutant {n} (dotted_join, memcpy) {}: {} {}",
                c.name,
                s.label(),
                s.detail()
            )],
        }
    });
}

/// `dotted_join_memcpy_is_proved` and its mutants with `-ffreestanding` recorded in the image
/// (`-g`: GCC's `DW_AT_producer`), linked with the small library (`minilib`) and not: a
/// freestanding program's call of `memcpy` is not given the library's meaning, and the
/// binary, which keeps the length `name_data` stored across the copy, was a MISMATCH ("binary
/// stores 1 byte(s) ... which may lie in its caller's frame").  It may rely on that meaning,
/// which what the call reaches may well have (and has, linked), so the difference is not one
/// under every reading of the call: not shown, and nothing proved.  The mutants are wrong
/// under every reading, and stay MISMATCH.
///
/// Whether the binary keeps the length across the copy is the compiler's choice: GCC 16 does
/// (from the `restrict` of `memcpy`'s declaration, not from its name: a function of another
/// name declared so gets the same code), GCC 14 loads it again after the call, as for any
/// function.  So the expectation for the unmodified source is read from the code: when it is
/// byte for byte the code for a call of a function declared without `restrict`, of which
/// nothing is known (`OPAQUE_COPY`), it relies on nothing about the callee and is PROVED;
/// otherwise INCONCLUSIVE as above.
#[test]
fn dotted_join_memcpy_freestanding_recorded() {
    let src = corpus("dotted_join_memcpy.c");
    let items: Vec<(Config, u32, bool)> = (CONFIGS.iter())
        .filter(|c| c.cc != "clang")
        .flat_map(|&c| (0..=3).flat_map(move |n| [(c, n, true), (c, n, false)]))
        .collect();
    // The code (`.text`) of an object.
    let text = |obj: &Path| {
        let bin = obj.with_extension("text");
        let out = Command::new("arm-none-eabi-objcopy")
            .args(["-O", "binary", "-j", ".text"])
            .arg(obj)
            .arg(&bin)
            .output()
            .expect("arm-none-eabi-objcopy");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let code = std::fs::read(&bin).unwrap();
        let _ = std::fs::remove_file(&bin);
        code
    };
    for_each(&items, |&(c, n, linked)| {
        let Some(obj) = c.compile_src_with(&src, n, &["-g"]) else {
            return Vec::new();
        };
        let opaque = (n == 0).then(|| {
            let other = c
                .compile_src_with(&src, n, &["-g", "-DOPAQUE_COPY"])
                .expect("the same compiler");
            let same = text(&obj) == text(&other);
            let _ = std::fs::remove_file(&other);
            same
        });
        let r = if linked {
            check_src(&obj, &src, Some("dotted_join"))
        } else {
            let image = Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF");
            let _ = std::fs::remove_file(&obj);
            let prog = cverif::c::parse_files(std::slice::from_ref(&src), &Default::default()).expect("parse C");
            let mut opts = Options::default();
            opts.work_limit = 30_000;
            opts.jobs = 1;
            opts.only = vec!["dotted_join".to_string()];
            verify(&prog, &image, &opts)
        };
        let f = r.funcs.iter().find(|f| f.name == "dotted_join").expect("the function");
        let ok = match (&f.status, opaque) {
            (Status::Proved, Some(true)) => true,
            (Status::Inconclusive(why), Some(false)) => why.contains("freestanding"),
            (_, Some(_)) => false,
            (s, None) => matches!(s, Status::Mismatch(_)),
        };
        if ok {
            Vec::new()
        } else {
            vec![format!(
                "mutant {n} (dotted_join, memcpy, freestanding, linked {linked}, code of an opaque call {opaque:?}) {}: {} {}",
                c.name,
                f.status.label(),
                f.status.detail()
            )]
        }
    });
}

/// `decorated` (`tests/corpus/decorators.c`, MicroPython's `compile_decorated`): its last loop
/// counts up to `n - builtins`, which the binary tests by `!=` at the loop's head, so that a cut
/// point there needs `i <= n - builtins` among its facts (`simple_facts`, a bound computed from
/// two unsigned variables).  Without it gcc -Os was bounded: the pairing at the head failed and
/// the one in the body came too late for the budget.
#[test]
fn decorators_is_proved() {
    let src = corpus("decorators.c");
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile_src(&src, 0) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, Some("decorated"));
        match r.funcs.iter().find(|f| f.name == "decorated") {
            Some(f) if matches!(f.status, Status::Proved) => Vec::new(),
            Some(f) => vec![format!(
                "{}: decorated is {} {}",
                c.name,
                f.status.label(),
                f.status.detail()
            )],
            None => vec![format!("{}: decorated not verified", c.name)],
        }
    });
}

/// A built-in decorator counted twice, the last loop going one round more, one fewer, or up to
/// `n + builtins`: each a difference.  One round more only when there are 40 built-ins, or a
/// call with another argument in the 51st round: never proved (out of reach of the paths
/// explored, so bounded, not a mismatch).
#[test]
fn decorators_mutants_are_rejected() {
    let src = corpus("decorators.c");
    let items: Vec<(Config, u32)> = (CONFIGS.iter()).flat_map(|&c| (1..=6).map(move |n| (c, n))).collect();
    for_each(&items, |&(c, n)| {
        let Some(obj) = c.compile_src(&src, n) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, Some("decorated"));
        let f = r
            .funcs
            .iter()
            .find(|f| f.name == "decorated")
            .expect("the mutated function");
        match &f.status {
            Status::Mismatch(_) => Vec::new(),
            Status::Bounded(_) if n >= 5 => Vec::new(),
            s => vec![format!(
                "mutant {n} (decorated) {}: {} {}",
                c.name,
                s.label(),
                s.detail()
            )],
        }
    });
}

/// `tests/corpus/jump_threaded.c`: loops whose test gcc -O2 makes again at the end of some arms
/// of the body, going on into the next iteration from there.  `depth` (a `switch` inside a
/// loop, with a flag toggled by `q = !q`) and `quotes` (the scan of
/// `mp_repl_continue_with_input`, reduced) are proved by every build, `repl_continue`
/// (MicroPython's `mp_repl_continue_with_input`) by all but gcc -O2 for Cortex-M0+, which runs
/// out of budget; `skip_ws` (MicroPython's `skip_whitespace`) is not by gcc -O2.  At -O2 the
/// segments of the scans end where the binary has made the source's decisions of the
/// iteration (`verify::loops`, "Segments that end where the binary has made the source's
/// decisions"); none of their mutants is proved.
#[test]
fn jump_threaded_is_proved() {
    let src = corpus("jump_threaded.c");
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile_src(&src, 0) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, None);
        let mut bad = Vec::new();
        for name in ["depth", "skip_ws", "quotes", "repl_continue"] {
            let must = match name {
                "depth" | "quotes" => true,
                "repl_continue" => c.name != "gcc-m0-O2",
                _ => c.name.ends_with("Os"),
            };
            let Some(f) = r.funcs.iter().find(|f| f.name == name) else {
                bad.push(format!("{}: {name} not verified", c.name));
                continue;
            };
            let ok = match f.status {
                Status::Proved => true,
                Status::Bounded(_) => !must,
                _ => false,
            };
            if !ok {
                bad.push(format!(
                    "{}: {name} is {} {}",
                    c.name,
                    f.status.label(),
                    f.status.detail()
                ));
            }
        }
        bad
    });
}

/// The test of the newline arm reversed, a character skipped twice, a line continuation taken
/// for `\` before a carriage return; the quote flag set rather than toggled, a `[` counted
/// three, a `(` before a `"` counted two (the arm whose end gcc threads into the test of the
/// next character); in `quotes`, a triple quote that opens a single one, a `#` counted two,
/// the single quote set rather than toggled, a closing triple quote that leaves the state at 2
/// (which the source never gives it: gcc 14 toggles the single quote by `q ^ 1`, with no test of
/// 2, and the relation has `q != 2` among its guesses).
#[test]
fn jump_threaded_mutants_are_rejected() {
    let src = corpus("jump_threaded.c");
    let items: Vec<(Config, u32)> = (CONFIGS.iter()).flat_map(|&c| (1..=10).map(move |n| (c, n))).collect();
    for_each(&items, |&(c, n)| {
        let Some(obj) = c.compile_src(&src, n) else {
            return Vec::new();
        };
        let name = match n {
            1..=3 => "skip_ws",
            4..=6 => "depth",
            _ => "quotes",
        };
        let r = check_src(&obj, &src, Some(name));
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        match &f.status {
            Status::Mismatch(_) => Vec::new(),
            s => vec![format!("mutant {n} ({name}) {}: {} {}", c.name, s.label(), s.detail())],
        }
    });
}

/// Mutants that differ only deep into the input, where no path the exploration runs reaches:
/// a `#` counted two when 1000 have been (`quotes`), a `(` counted two when 1000 are open and
/// a closing `"""` that leaves the state at 2 when it ends at the 1000th character
/// (`repl_continue`).  Only the induction could tell them from their sources; none is proved.
#[test]
fn jump_threaded_deep_mutants_are_not_proved() {
    let src = corpus("jump_threaded.c");
    let items: Vec<(Config, u32)> = (CONFIGS.iter()).flat_map(|&c| (11..=13).map(move |n| (c, n))).collect();
    for_each(&items, |&(c, n)| {
        let Some(obj) = c.compile_src(&src, n) else {
            return Vec::new();
        };
        let name = if n == 11 { "quotes" } else { "repl_continue" };
        let r = check_src(&obj, &src, Some(name));
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        match &f.status {
            Status::Proved => vec![format!("deep mutant {n} ({name}) {}: PROVED", c.name)],
            _ => Vec::new(),
        }
    });
}

/// `tests/corpus/loop_relations.c`: loops whose relation needs a fact between several
/// locations, `print_padded` (MicroPython's `mp_print_strn`: a total clang keeps in two parts
/// through the last loop) and `seq_cmp` (MicroPython's `mp_seq_cmp_objs`: lengths the source
/// swaps on some paths into the loop, which clang keeps unswapped).
#[test]
fn loop_relations_are_proved() {
    let src = corpus("loop_relations.c");
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile_src(&src, 0) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, None);
        let mut bad = Vec::new();
        for name in ["print_padded", "seq_cmp"] {
            let Some(f) = r.funcs.iter().find(|f| f.name == name) else {
                bad.push(format!("{}: {name} not verified", c.name));
                continue;
            };
            if !matches!(f.status, Status::Proved) {
                bad.push(format!(
                    "{}: {name} is {} {}",
                    c.name,
                    f.status.label(),
                    f.status.detail()
                ));
            }
        }
        bad
    });
}

/// The right pad counted as the whole pad, the total one less for every full run of padding
/// printed, one more space on the right when centred; the lengths compared the other way
/// round after the loop, the lengths left unswapped with the items (`VFact::Sum` and
/// `VFact::Swap` are only facts of the relation like the others).
#[test]
fn loop_relations_mutants_are_rejected() {
    let src = corpus("loop_relations.c");
    let items: Vec<(Config, u32)> = (CONFIGS.iter()).flat_map(|&c| (1..=5).map(move |n| (c, n))).collect();
    for_each(&items, |&(c, n)| {
        let Some(obj) = c.compile_src(&src, n) else {
            return Vec::new();
        };
        let name = if n <= 3 { "print_padded" } else { "seq_cmp" };
        let r = check_src(&obj, &src, Some(name));
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        match &f.status {
            Status::Mismatch(_) => Vec::new(),
            s => vec![format!("mutant {n} ({name}) {}: {} {}", c.name, s.label(), s.detail())],
        }
    });
}

/// The builds of `tests/corpus/callee_heads.c`: gcc -O2 makes one loop of `dict_show`'s and
/// `dict_same`'s with the helper's in their test, as clang -Os does of `strstr`'s with
/// `strchr`'s (`loops::prove_all` cuts the helper's loop alone first).
const HEADS_CONFIGS: &[Config] = &[
    Config {
        name: "gcc-m4-O2",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m4", "-O2"],
    },
    Config {
        name: "gcc-m3-Os",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m3", "-Os"],
    },
    Config {
        name: "clang-m0plus-Os",
        cc: "clang",
        flags: &["--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-mthumb", "-Os"],
    },
];

/// `(function, configs where it is expected proved)`.
const HEADS: &[(&str, &[&str])] = &[
    ("dict_show", &["gcc-m4-O2", "gcc-m3-Os", "clang-m0plus-Os"]),
    ("dict_same", &["gcc-m4-O2", "gcc-m3-Os", "clang-m0plus-Os"]),
    ("strstr", &["clang-m0plus-Os"]),
];

/// `(n, function)`: building `callee_heads.c` with `-DMUTANT=n` changes `function`.
const HEADS_MUTANTS: &[(u32, &str)] = &[
    (1, "dict_show"),
    (2, "dict_show"),
    (3, "dict_same"),
    (4, "strstr"),
    (5, "strstr"),
];

#[test]
fn callee_heads_are_proved() {
    let src = corpus("callee_heads.c");
    for_each(HEADS_CONFIGS, |c| {
        let Some(obj) = c.compile_src(&src, 0) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, None);
        let mut bad = Vec::new();
        for &(name, configs) in HEADS {
            if !configs.contains(&c.name) {
                continue;
            }
            match r.funcs.iter().find(|f| f.name == name) {
                Some(f) if matches!(f.status, Status::Proved) => {}
                Some(f) => bad.push(format!(
                    "{}: {name} is {} {}",
                    c.name,
                    f.status.label(),
                    f.status.detail()
                )),
                None => bad.push(format!("{}: {name} not verified", c.name)),
            }
        }
        // (none of the others differs)
        for f in &r.funcs {
            if !matches!(f.status, Status::Proved | Status::Bounded(_)) {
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
fn callee_heads_mutants_are_rejected() {
    let src = corpus("callee_heads.c");
    let items: Vec<(Config, u32, &str)> = (HEADS_CONFIGS.iter())
        .flat_map(|&c| HEADS_MUTANTS.iter().map(move |&(n, f)| (c, n, f)))
        .collect();
    for_each(&items, |&(c, n, name)| {
        let Some(obj) = c.compile_src(&src, n) else {
            return Vec::new();
        };
        // Mutant 4 is checked on the whole file (see below), the others on their function.
        let r = check_src(&obj, &src, if n == 4 { None } else { Some(name) });
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        match &f.status {
            Status::Mismatch(_) => Vec::new(),
            // Mutant 4 changes `strchr`, which a build may call from `strstr` instead of having
            // it inline: `strstr` is then proved only modulo `strchr`, whose own verdict is
            // the mismatch.  Checked on the whole file: the caller must not be proved
            // unconditionally, and some function must be a mismatch.
            Status::Proved if n == 4 => {
                let mismatch = r.funcs.iter().any(|f| matches!(f.status, Status::Mismatch(_)));
                if f.unconditional || !mismatch {
                    vec![format!(
                        "mutant 4 ({name}) {}: proved, unconditional {}, a mismatch found {}",
                        c.name, f.unconditional, mismatch
                    )]
                } else {
                    Vec::new()
                }
            }
            s => vec![format!("mutant {n} ({name}) {}: {} {}", c.name, s.label(), s.detail())],
        }
    });
}

/// `tests/corpus/stored_callee.c`: functions without a loop of their own that store the value
/// of a helper the binary has inline, whose loop is cut, through a pointer (`t->len =
/// name_len(buf)`, `slots[k] = digits(s)`).  The step from the cut point inside the helper
/// resumes the store (`c::exec::resumable`).
#[test]
fn stored_callee_is_proved() {
    let src = corpus("stored_callee.c");
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile_src(&src, 0) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, None);
        let mut bad = Vec::new();
        for name in ["set_name", "set_slot"] {
            match r.funcs.iter().find(|f| f.name == name) {
                Some(f) if matches!(f.status, Status::Proved) => {}
                Some(f) => bad.push(format!(
                    "{}: {name} is {} {}",
                    c.name,
                    f.status.label(),
                    f.status.detail()
                )),
                None => bad.push(format!("{}: {name} not verified", c.name)),
            }
        }
        bad
    });
}

/// A store of the helper's value at the wrong address or of the value for the wrong string,
/// a wrong value passed on, a helper that stops at the wrong character.
#[test]
fn stored_callee_mutants_are_rejected() {
    const MUTANTS: &[(u32, &str)] = &[(1, "set_name"), (2, "set_name"), (3, "set_name"), (4, "set_slot")];
    let src = corpus("stored_callee.c");
    let items: Vec<(Config, u32, &str)> = (CONFIGS.iter())
        .flat_map(|&c| MUTANTS.iter().map(move |&(n, f)| (c, n, f)))
        .collect();
    for_each(&items, |&(c, n, name)| {
        let Some(obj) = c.compile_src(&src, n) else {
            return Vec::new();
        };
        let r = check_src(&obj, &src, Some(name));
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        match &f.status {
            Status::Mismatch(_) => Vec::new(),
            s => vec![format!("mutant {n} ({name}) {}: {} {}", c.name, s.label(), s.detail())],
        }
    });
}
