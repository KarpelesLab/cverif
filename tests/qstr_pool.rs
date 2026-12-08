//! A search over a list of pools, each bisected with `strncmp` when sorted and then scanned
//! with `memcmp` (`tests/corpus/qstr_pool.c`, modelled on MicroPython's `qstr_find_strn`),
//! with the program's own `memcmp` in another unit (`tests/corpus/qstr_memcmp.c`).  Three
//! nested loops, and three things the proofs need:
//!
//! * gcc -O2 splits `find` after its test of the length (`find.part.0`, partial inlining):
//!   `find` is a test and a jump, its loops are in the piece, which its callers call too.
//!   The piece's code is the function's (`verify::Code`), so its jumps back are loops of it.
//!   A caller that made `find`'s test itself and calls the piece calls `find` where that test
//!   leads to the piece (`thumb::exec::entry_test`), and the source follows `find` where the
//!   test returns at once: callers rest on `find`'s proof instead of running its loops.  A
//!   caller that calls the piece without the test, or another piece, is not proved.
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
    check_with(obj, if writing { &["WRITING_MEMCMP"] } else { &[] })
}

fn check_with(obj: &Path, defines: &[&str]) -> Report {
    let image = cverif::inputs::load(&minilib::read(obj), 0, &[], &[], None).unwrap();
    let mut copts = cverif::c::Options::for_image(&image);
    for d in defines {
        copts.defines.push((d.to_string(), "1".into()));
    }
    let prog = cverif::c::parse_files(&[corpus("qstr_pool.c"), corpus("qstr_memcmp.c")], &copts).expect("parse C");
    let opts = {
        let mut built = Options::default();
        // A work budget, not a time limit: the outcome must not depend on the machine.
        built.work_limit = 30_000;
        built.jobs = 1;
        built
    };
    let mut r = verify(&prog, &image, &opts);
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    r.funcs.retain(|f| f.library.is_none());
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

/// No mutant of `find` is proved, and where its callers call `find.part.0` (gcc -O2), they
/// are proved only as resting on `find` (their call of the piece is their call of `find`).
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
            .filter(|n| matches!(status(&r, n), Some(Status::Proved)) && !rests_on(&r, n, "find"))
            .map(|n| format!("{} mutant {m}: {n} proved", c.name))
            .collect()
    });
}

/// `name`'s proof rests on `callee`'s.
fn rests_on(r: &Report, name: &str, callee: &str) -> bool {
    r.funcs
        .iter()
        .any(|f| f.name == name && f.modulo.iter().any(|m| m.0 == callee))
}

/// gcc -O2's code for the unit, as assembly, changed by `edit` and assembled, then joined to
/// `memcmp`'s; None where a compiler is missing, or where gcc did not split `find` (`edit`
/// finds nothing to change).
fn build_edited(edit: impl Fn(&str) -> Option<String>, tag: &str, defines: &[&str]) -> Option<PathBuf> {
    let c = &CONFIGS[1];
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("qstr_pool");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!("{tag}-{}", std::process::id());
    let (s, a, b, out) = (
        dir.join(format!("{uniq}.s")),
        dir.join(format!("{uniq}-a.o")),
        dir.join(format!("{uniq}-b.o")),
        dir.join(format!("{uniq}.o")),
    );
    let ok = run(Command::new(c.cc)
        .args(c.flags)
        .args(defines.iter().map(|d| format!("-D{d}")))
        .arg("-S")
        .arg(corpus("qstr_pool.c"))
        .arg("-o")
        .arg(&s));
    if !ok {
        return None;
    }
    let text = std::fs::read_to_string(&s).unwrap();
    let Some(text) = edit(&text) else {
        assert!(
            !text.contains("find.part.0"),
            "{tag}: the edit does not apply to gcc's code:\n{text}"
        );
        eprintln!("{tag}: gcc did not split find, skipped");
        return None;
    };
    std::fs::write(&s, text).unwrap();
    let mut ok = run(Command::new(c.cc).args(c.flags).arg("-c").arg(&s).arg("-o").arg(&a));
    ok = ok
        && run(Command::new(c.cc)
            .args(c.flags)
            .args(["-c", "-fno-builtin"])
            .arg(corpus("qstr_memcmp.c"))
            .arg("-o")
            .arg(&b));
    ok = ok
        && run(Command::new("arm-none-eabi-ld")
            .arg("-r")
            .arg(&a)
            .arg(&b)
            .arg("-o")
            .arg(&out));
    for f in [&s, &a, &b] {
        let _ = std::fs::remove_file(f);
    }
    ok.then_some(out)
}

/// The text of `f` in the assembly: from its `.type` line to its `.size` line.
fn function_text(text: &str, f: &str) -> Option<(usize, usize)> {
    let start = text.find(&format!("\t.type\t{f}, %function"))?;
    let size = format!("\t.size\t{f}, .-{f}\n");
    let end = text[start..].find(&size)? + start + size.len();
    Some((start, end))
}

/// A caller that calls `find.part.0` where `find`'s own test does not lead there (`from_strn`
/// without its test of `len`: the piece searches the pools for the empty string, where `find`
/// gives 1) is not proved: the call of the piece is the call of `find` only where the test at
/// `find`'s entry leads to it.  With `-DSCALED_LEN` the source passes `len * 1`, which it
/// does not split on (it compares every call of `find` as a call): only that test then tells
/// the piece's code from `find`'s.
#[test]
fn a_piece_called_past_no_test_is_not_find() {
    let edit = |text: &str| {
        let at = text.find("\nfrom_strn:\n")?;
        let cbz = text[at..].find("\tcbz\tr1, ")? + at;
        let end = text[cbz..].find('\n')? + cbz + 1;
        Some(format!("{}{}", &text[..cbz], &text[end..]))
    };
    for defines in [&[][..], &["SCALED_LEN"]] {
        let Some(obj) = build_edited(edit, "untested", defines) else {
            return;
        };
        let r = check_with(&obj, defines);
        assert!(
            matches!(status(&r, "find"), Some(Status::Proved)),
            "find: {:?}",
            status(&r, "find").map(|s| s.label())
        );
        assert!(
            !matches!(status(&r, "from_strn"), Some(Status::Proved)),
            "from_strn proved where it calls find.part.0 with a length of 0 ({defines:?})"
        );
    }
}

/// A caller that calls another piece than the one `find` jumps to (a copy of `find.part.0`
/// whose result is cut to 30 bits) is not proved: only the piece the test at `find`'s entry
/// leads to is `find`'s code.
#[test]
fn another_piece_is_not_find() {
    let edit = |text: &str| {
        let (start, end) = function_text(text, "find.part.0")?;
        let piece = &text[start..end];
        let at = piece.find(", #0, #31\n")?;
        let copy = format!("{}, #0, #30\n{}", &piece[..at], &piece[at + ", #0, #31\n".len()..])
            .replace("find.part.0", "find.part.1")
            .replace(".L", ".LX");
        let text = format!(
            "{}\t.align\t1\n\t.thumb\n\t.thumb_func\n{copy}{}",
            &text[..end],
            &text[end..]
        );
        let caller = text.find("\nfrom_strn:\n")?;
        let call = text[caller..].find("\tbl\tfind.part.0")? + caller;
        Some(format!(
            "{}\tbl\tfind.part.1{}",
            &text[..call],
            &text[call + "\tbl\tfind.part.0".len()..]
        ))
    };
    let Some(obj) = build_edited(edit, "other-piece", &[]) else {
        return;
    };
    let r = check(&obj, false);
    assert!(
        matches!(status(&r, "find"), Some(Status::Proved)),
        "find: {:?}",
        status(&r, "find").map(|s| s.label())
    );
    assert!(
        !matches!(status(&r, "from_strn"), Some(Status::Proved)),
        "from_strn proved where it calls a piece find does not jump to"
    );
}

/// A `memcmp` of the program that writes memory (it counts its calls) does not keep memory
/// across its calls: gcc -O2, which treats it as the built-in all the same and keeps
/// `pool->lengths` in a register, is not proved to be the source (its callers, which call
/// `find`'s piece, only as resting on `find`).
#[test]
fn a_writing_memcmp_keeps_nothing() {
    let c = &CONFIGS[1];
    let Some(obj) = build(c, 0, true) else { return };
    let r = check(&obj, true);
    for n in ["find", "from_strn", "from_str"] {
        assert!(
            !matches!(status(&r, n), Some(Status::Proved)) || (n != "find" && rests_on(&r, n, "find")),
            "{n} proved with a memcmp that writes memory"
        );
    }
}
