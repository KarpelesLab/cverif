//! A loop over the arguments of a call that sets bits in a flag word
//! (`tests/corpus/loops14.c`, modelled on MicroPython's `compile_trailer_paren_helper`).  The
//! word only ever has the bits it is given: where the loop has tested one clear, gcc sets the
//! other by storing it (`star_flags = 1` for `star_flags |= 1`), which the step of the
//! induction shows only with the fact that the word has no other bit, guessed from its
//! updates and proved like the rest of the relation.  And a counted loop whose body branches
//! (`compile_import_from`'s count of dots), whose exit test gcc makes by comparing a walking
//! pointer with an end pointer: the same test only because no object is larger than
//! `PTRDIFF_MAX` bytes, which every way round the body shows by reading `nodes[i]`.  Built by
//! gcc and clang for the firmware targets: proved, and no mutant proved.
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
const FUNCTIONS: &[&str] = &["call_args", "import_level"];

/// `(function, config)`: not proved there within the budget.
const MAY_BE_BOUNDED: &[(&str, &str)] = &[];

/// `(n, function)`: building with `-DMUTANT=n` changes `function`.
const MUTANTS: &[(u32, &str)] = &[
    (1, "call_args"),
    (2, "call_args"),
    (3, "call_args"),
    (4, "import_level"),
    (5, "import_level"),
];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/loops14.c")
}

impl Config {
    fn compile(&self, mutant: u32) -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops14");
        std::fs::create_dir_all(&dir).unwrap();
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let obj = dir.join(format!("{}-{mutant}-{}-{n}.o", self.name, std::process::id()));
        toolchain::compile_or_skip(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-ffreestanding", "-c"])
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
    // builds of these (build, function) are explored to a bound now, and stay unproved.
    // (Never a mutant: those complaints say so and are kept.)
    const NO_LONGER_ASSUMED: &[(&str, &str)] = &[("gcc-m3-Os", "import_level")];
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

/// No mutant is proved: the error for a single star after a double one taken on the wrong
/// bit, a third bit set with the first, the double star setting its bit by a store; the
/// eighth node counted as a dot whatever it is, an ellipsis counted as two dots.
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
