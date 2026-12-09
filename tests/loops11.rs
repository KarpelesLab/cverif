//! Loops whose relation needs the value of an expression the source reads from memory at
//! every iteration (`tests/corpus/loops11.c`, modelled on MicroPython's `mp_unpack_ex`): the
//! end of a list's items, or the index into them, kept by the binary from one read of the
//! list's length before the loop, where the source reads the length again at every
//! iteration, or the top of a stack (`push_result_rule`) the binary keeps less one; a word
//! of flags (`dict_popitem`) the binary keeps from before the loop, where a condition on its
//! value at entry, tested before the loop, is needed in the step.  And
//! MP_ERROR_TEXT's chain of comparisons of string literals in a loop of a callee the binary
//! has inline, which the compiler folds.  Built (for a hosted implementation) by gcc and
//! clang for the firmware targets: proved, and no mutant proved.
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
const FUNCTIONS: &[&str] = &["unpack_rest", "base_flags", "new_type", "push_rule", "popitem"];

/// `(function, config)`: not proved there.
const MAY_BE_BOUNDED: &[(&str, &str)] = &[];

/// (function, build) whose binary is right only under the compilers' aliasing rule beyond ISO
/// C's effective types, which is no longer assumed: not_sure (proved under that rule, a
/// difference where only ISO C's effective types hold), never proved.  gcc keeps values across
/// stores through other types into storage with no declared type: in `push_rule`, the node
/// `parser_alloc` returned (its header and its pointers); in `popitem`, the map's flag and
/// count word and the entry's pointers.
const BEYOND_ISO: &[(&str, &str)] = &[
    ("push_rule", "gcc-m0-O2"),
    ("push_rule", "gcc-m4-O2"),
    ("popitem", "gcc-m3-Os"),
    ("popitem", "gcc-m0-O2"),
    ("popitem", "gcc-m4-O2"),
];

const NOT_SURE_BEYOND_ISO: &str = "not_sure: proved where accesses through incompatible types never meet (the \
     compilers' aliasing rule beyond ISO C's effective types), but where only ISO C's effective-type rules hold: ";

/// `(n, function)`: building with `-DMUTANT=n` changes `function`.
const MUTANTS: &[(u32, &str)] = &[
    (1, "unpack_rest"),
    (2, "unpack_rest"),
    (3, "unpack_rest"),
    (4, "base_flags"),
    (5, "push_rule"),
    (6, "push_rule"),
    (7, "push_rule"),
    (8, "popitem"),
    (9, "popitem"),
    (10, "popitem"),
];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/loops11.c")
}

impl Config {
    fn compile(&self, mutant: u32) -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops11");
        std::fs::create_dir_all(&dir).unwrap();
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let obj = dir.join(format!("{}-{mutant}-{}-{n}.o", self.name, std::process::id()));
        toolchain::compile_or_skip(
            Command::new(self.cc)
                .args(self.flags)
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
    // builds of these (build, function) are explored to a bound now, and stay unproved:
    // BOUNDED, or INCONCLUSIVE naming the reading that proves them and the one that is
    // bounded (issue #132).  (Never a mutant: those complaints say so and are kept.)
    const NO_LONGER_ASSUMED: &[(&str, &str)] = &[
        ("gcc-m4-O2", "unpack_rest"),
        ("gcc-m0-O2", "unpack_rest"),
        ("clang-m0plus-Os", "unpack_rest"),
        ("gcc-m3-Os", "unpack_rest"),
        ("clang-m0plus-Os", "push_rule"),
    ];
    let complaints: Vec<String> = (complaints.into_iter())
        .filter(|c| {
            c.contains("mutant")
                || !NO_LONGER_ASSUMED.iter().any(|(b, n)| {
                    c.contains(&format!("{b}: {n} is BOUNDED"))
                        || (c.contains(&format!("{b}: {n} is INCONCLUSIVE {NOT_SURE_BEYOND_ISO}"))
                            && c.contains("BOUNDED: "))
                })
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
                Status::Inconclusive(d) => {
                    BEYOND_ISO.contains(&(f.name.as_str(), c.name)) && d.starts_with(NOT_SURE_BEYOND_ISO)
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
        bad
    });
}

/// No mutant is proved: an item stored one place off, an item read one place off, the
/// length left one too long, another error text raised in the loop, an item popped from one
/// place below the top, the arguments stored in the other order, one argument fewer, the
/// count decremented twice, the entry emptied instead of marked deleted, another flag tested.
#[test]
fn mutants_are_not_proved() {
    let items: Vec<(Config, u32, &str)> = (CONFIGS.iter())
        .flat_map(|&c| MUTANTS.iter().map(move |&(n, f)| (c, n, f)))
        .collect();
    for_each(&items, |&(c, n, name)| {
        let Some(obj) = c.compile(n) else { return Vec::new() };
        let r = check(&obj, Some(name));
        let f = r.funcs.iter().find(|f| f.name == name).expect("the mutated function");
        match &f.status {
            Status::Proved => vec![format!("mutant {n} ({name}) {}: PROVED", c.name)],
            _ => Vec::new(),
        }
    });
}
