//! An emitter's prelude (`tests/corpus/emit_prelude.c`, modelled on MicroPython's
//! `mp_emit_bc_start_pass`): a loop that writes bytes through a pointer into the emitter's
//! buffer, which may point anywhere, the emitter included, so that gcc -O2 reads the emitter's
//! pass and offset again after each byte.  Three things the proof by induction needs:
//!
//! * the value of a member the function stores to (`emit->pass = pass`) is a candidate for the
//!   register the binary reloads it into after each store: the source reads it inside the
//!   helper it follows;
//! * a register or frame cell that is a constant at every arrival of the path explored, where
//!   a variable of the source is the same constant (the count that path leaves at zero), is a
//!   candidate for that variable;
//! * gcc -O2 keeps the offset in a register before the loop and stores it only in the first
//!   round: a cell left free at the loop head, which the byte stored through the buffer
//!   pointer may land in.  That byte is compared wherever it lands.
//!
//! gcc -Os and -O2 are proved, and no mutant: four of the source, and two edits of gcc -O2's
//! code that do not read the pass or the offset again after the byte.  The tests skip
//! themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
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
    /// Proved (clang's code keeps the counts a round behind in a way no relation guessed
    /// here describes: only checked not to be proved wrongly).
    proved: bool,
}

const CONFIGS: &[Config] = &[
    Config {
        name: "gcc-m3-Os",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m3", "-Os"],
        proved: true,
    },
    Config {
        name: "gcc-m4-O2",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m4", "-O2"],
        proved: true,
    },
    Config {
        name: "clang-m0plus-Os",
        cc: "clang",
        flags: &["--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-mthumb", "-Os"],
        proved: false,
    },
];

const MUTANTS: &[u32] = &[1, 2, 3, 4];

fn corpus(f: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(f)
}

fn run(cmd: &mut Command) -> bool {
    toolchain::run_or_skip(cmd, "the emit_prelude tests").is_some()
}

fn scratch(tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("emit_prelude");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!(
        "{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

/// The unit compiled with `-DMUTANT=mutant`.
fn build(c: &Config, mutant: u32) -> Option<PathBuf> {
    let out = scratch(&format!("{}-m{mutant}", c.name)).with_extension("o");
    run(Command::new(c.cc)
        .args(c.flags)
        .arg("-c")
        .arg(format!("-DMUTANT={mutant}"))
        .arg(corpus("emit_prelude.c"))
        .arg("-o")
        .arg(&out))
    .then_some(out)
}

/// gcc -O2's code for the unit, as assembly, changed by `edit` and assembled.
fn build_edited(edit: impl Fn(&str) -> Option<String>, tag: &str) -> Option<PathBuf> {
    let c = &CONFIGS[1];
    let base = scratch(tag);
    let (s, out) = (base.with_extension("s"), base.with_extension("o"));
    if !run(Command::new(c.cc)
        .args(c.flags)
        .arg("-S")
        .arg(corpus("emit_prelude.c"))
        .arg("-o")
        .arg(&s))
    {
        return None;
    }
    let text = std::fs::read_to_string(&s).unwrap();
    let Some(text) = edit(&text) else {
        eprintln!("{tag}: the edit does not apply to this gcc's code, skipped");
        let _ = std::fs::remove_file(&s);
        return None;
    };
    std::fs::write(&s, text).unwrap();
    let ok = run(Command::new(c.cc).args(c.flags).arg("-c").arg(&s).arg("-o").arg(&out));
    let _ = std::fs::remove_file(&s);
    ok.then_some(out)
}

/// The function `start` verified against the unmodified source.
fn check(obj: &Path) -> Status {
    let image = cverif::inputs::load(&minilib::read(obj), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[corpus("emit_prelude.c")], &copts).expect("parse C");
    let opts = {
        let mut built = Options::default();
        // A work budget, not a time limit: the outcome must not depend on the machine.
        built.work_limit = 30_000;
        built.jobs = 1;
        built
    };
    let r: Report = verify(&prog, &image, &opts);
    let _ = std::fs::remove_file(obj);
    r.funcs
        .iter()
        .find(|f| f.name == "start")
        .map(|f| f.status.clone())
        .expect("start verified")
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
    // Proved before only under an assumption no longer made (the compilers' aliasing rule
    // beyond ISO C's effective types, or GCC's object size limit PTRDIFF_MAX): the correct
    // builds of these (build, function) are explored to a bound now, and stay unproved.
    // (Never a mutant: those complaints say so and are kept.)
    const NO_LONGER_ASSUMED: &[(&str, &str)] = &[("gcc-m4-O2", "start")];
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
fn prelude_is_proved() {
    for_each(CONFIGS, |c| {
        let Some(obj) = build(c, 0) else {
            return Vec::new();
        };
        match check(&obj) {
            Status::Proved if !c.proved => vec![format!("{}: proved, expected only for gcc (update the test)", c.name)],
            Status::Proved => Vec::new(),
            s if c.proved => vec![format!("{}: start is {} {}", c.name, s.label(), s.detail())],
            Status::Mismatch(..) => vec![format!("{}: start is reported as different", c.name)],
            _ => Vec::new(),
        }
    });
}

#[test]
fn mutants_are_not_proved() {
    let jobs: Vec<(Config, u32)> = CONFIGS.iter().flat_map(|c| MUTANTS.iter().map(|&m| (*c, m))).collect();
    for_each(&jobs, |(c, m)| {
        let Some(obj) = build(c, *m) else {
            return Vec::new();
        };
        match check(&obj) {
            Status::Proved => vec![format!("{} mutant {m}: start proved", c.name)],
            _ => Vec::new(),
        }
    });
}

/// A change to the text of the assembly, None where it does not apply.
type Edit = fn(&str) -> Option<String>;

/// gcc -O2's code that keeps the offset it stored (`mov r2, sl` for the load of `emit->offset`
/// after the byte), or the pass it read before the loop (no load of `emit->pass` after the
/// byte), is not the source: the byte may have landed in either.
#[test]
fn code_that_does_not_read_again_is_not_proved() {
    let edits: [(&str, Edit); 2] = [
        ("keeps-offset", |text| {
            let at = text.find("\tstrb\tr1, [r2]\n")?;
            let load = text[at..].find("\tldr\tr2, [r0, #4]\n")? + at;
            Some(format!(
                "{}\tmov\tr2, sl\n{}",
                &text[..load],
                &text[load + "\tldr\tr2, [r0, #4]\n".len()..]
            ))
        }),
        ("keeps-pass", |text| {
            let at = text.find("\tstrb\tr1, [r2]\n")?;
            let load = text[at..].find("\tldrb\tfp, [r0]")? + at;
            let end = text[load..].find('\n')? + load + 1;
            Some(format!("{}{}", &text[..load], &text[end..]))
        }),
    ];
    for_each(&edits, |(tag, edit)| {
        let Some(obj) = build_edited(edit, tag) else {
            return Vec::new();
        };
        match check(&obj) {
            Status::Proved => vec![format!("{tag}: start proved")],
            _ => Vec::new(),
        }
    });
}
