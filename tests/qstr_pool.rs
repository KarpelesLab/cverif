//! A search over a list of pools, each bisected with `strncmp` when sorted and then scanned
//! with `memcmp` (`tests/corpus/qstr_pool.c`, modelled on MicroPython's `qstr_find_strn`),
//! with the program's own `memcmp` in another unit (`tests/corpus/qstr_memcmp.c`).  Three
//! nested loops, and three things the proofs need:
//!
//! * gcc -O2 splits `find` after its test of the length (`find.part.0`, partial inlining):
//!   `find` is a test and a jump, its loops are in the piece, which its callers call too.
//!   The piece's code is the function's (`verify::Code`), so its jumps back are loops of it.
//! * gcc treats the program's `memcmp` as its built-in, which writes no memory, and keeps
//!   `pool->lengths` across its calls; the source's `memcmp` writes none either, so the call
//!   compared as a call keeps memory on both sides (a `memcmp` that counts its calls in a
//!   global does not: `-DWRITING_MEMCMP` is not proved).
//! * the bisection is entered at its test at the bottom (`b test; body: ...; test: bhi
//!   body`): the cut point pairs the source's test with the binary's test, a pairing tried
//!   when the one the jumps back favour (the test with the body) fails.
//! * the result adds the pool's base number, a bit-field, to the index: clang keeps that sum
//!   in a register, related to the bit-field of the current pool.
//!
//! Built by gcc and clang: proved, and no mutant proved.  The tests skip themselves when a
//! cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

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

const FUNCTIONS: &[&str] = &["find", "from_strn", "from_str", "memcmp"];

/// `-DMUTANT=n` changes `find`: a bisection that stops a step early, one that sends a match
/// to the other half, a scan that misses the last entry, a result of another field, a result
/// cut to 30 bits.
const MUTANTS: &[u32] = &[1, 2, 3, 4, 5];

fn corpus(f: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(f)
}

fn run(cmd: &mut Command) -> bool {
    toolchain::run_or_skip(cmd, "the qstr_pool tests").is_some()
}

/// The two units compiled (the search with the compiler's built-ins, as MicroPython builds
/// it; `memcmp` without, as a definition of it must be) and joined into one object.
fn build(c: &Config, mutant: u32, writing: bool) -> Option<PathBuf> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("qstr_pool");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!(
        "{}-m{mutant}-{}-{}",
        c.name,
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let (a, b, out) = (
        dir.join(format!("{uniq}-a.o")),
        dir.join(format!("{uniq}-b.o")),
        dir.join(format!("{uniq}.o")),
    );
    let mut ok = run(Command::new(c.cc)
        .args(c.flags)
        .arg("-c")
        .arg(format!("-DMUTANT={mutant}"))
        .arg(corpus("qstr_pool.c"))
        .arg("-o")
        .arg(&a));
    let mut cmd = Command::new(c.cc);
    cmd.args(c.flags).args(["-c", "-fno-builtin"]);
    if writing {
        cmd.arg("-DWRITING_MEMCMP");
    }
    ok = ok && run(cmd.arg(corpus("qstr_memcmp.c")).arg("-o").arg(&b));
    ok = ok
        && run(Command::new("arm-none-eabi-ld")
            .arg("-r")
            .arg(&a)
            .arg(&b)
            .arg("-o")
            .arg(&out));
    let _ = std::fs::remove_file(&a);
    let _ = std::fs::remove_file(&b);
    ok.then_some(out)
}

fn check(obj: &Path, writing: bool) -> Report {
    let image = cverif::inputs::load(&std::fs::read(obj).unwrap(), 0, &[], &[], None).unwrap();
    let mut copts = cverif::c::Options::for_image(&image);
    if writing {
        copts.defines.push(("WRITING_MEMCMP".into(), "1".into()));
    }
    let prog = cverif::c::parse_files(&[corpus("qstr_pool.c"), corpus("qstr_memcmp.c")], &copts).expect("parse C");
    let opts = {
        let mut built = Options::default();
        // A work budget, not a time limit: the outcome must not depend on the machine.
        built.work_limit = 30_000;
        built.jobs = 1;
        built
    };
    let r = verify(&prog, &image, &opts);
    let _ = std::fs::remove_file(obj);
    r
}

fn status<'a>(r: &'a Report, name: &str) -> Option<&'a Status> {
    r.funcs.iter().find(|f| f.name == name).map(|f| &f.status)
}

/// Run `job` for every item on two threads with deep stacks, collecting the complaints.
fn for_each<I: Send + Sync>(items: &[I], job: impl Fn(&I) -> Vec<String> + Sync) {
    let next = Mutex::new(0usize);
    let complaints = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..2 {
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
fn pool_search_is_proved() {
    for_each(CONFIGS, |c| {
        let Some(obj) = build(c, 0, false) else {
            return Vec::new();
        };
        let r = check(&obj, false);
        let mut bad = Vec::new();
        for name in FUNCTIONS {
            match status(&r, name) {
                Some(Status::Proved) => {}
                Some(s) => bad.push(format!("{}: {name} is {} {}", c.name, s.label(), s.detail())),
                None => bad.push(format!("{}: {name} not verified", c.name)),
            }
        }
        bad
    });
}

/// No mutant of `find` is proved, nor, where they run its code as their own (gcc -O2 calls
/// or jumps to `find.part.0`), its callers.
#[test]
fn mutants_are_not_proved() {
    let jobs: Vec<(Config, u32)> = CONFIGS.iter().flat_map(|c| MUTANTS.iter().map(|&m| (*c, m))).collect();
    for_each(&jobs, |(c, m)| {
        let Some(obj) = build(c, *m, false) else {
            return Vec::new();
        };
        let r = check(&obj, false);
        let mut names = vec!["find"];
        if c.name == "gcc-m4-O2" {
            names.extend(["from_strn", "from_str"]);
        }
        names
            .into_iter()
            .filter(|n| matches!(status(&r, n), Some(Status::Proved)))
            .map(|n| format!("{} mutant {m}: {n} proved", c.name))
            .collect()
    });
}

/// A `memcmp` of the program that writes memory (it counts its calls) does not keep memory
/// across its calls: gcc -O2, which treats it as the built-in all the same and keeps
/// `pool->lengths` in a register, is not proved to be the source.
#[test]
fn a_writing_memcmp_keeps_nothing() {
    let c = &CONFIGS[1];
    let Some(obj) = build(c, 0, true) else { return };
    let r = check(&obj, true);
    for n in ["find", "from_strn", "from_str"] {
        assert!(
            !matches!(status(&r, n), Some(Status::Proved)),
            "{n} proved with a memcmp that writes memory"
        );
    }
}
