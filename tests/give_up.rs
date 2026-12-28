//! A function whose verification is given up leaves nothing behind (issue #191).
//!
//! When memory runs out, the verification of a function in progress is given up where it
//! builds its next term: it unwinds, the function is `BOUNDED`, `out of memory`, and the
//! thread that had it goes on, with the same function once more under a limit on the run's
//! memory, and with every function it is given after.  Whatever the function given up had
//! set on its thread or in what the threads share must not reach them: a reading of the
//! build, what its attempts had noted, a table half written.
//!
//! So here a function is given up at many different terms of a run (`CVERIF_SWEEP=full`:
//! at many more), on one thread, so that every function verified after it is on the thread
//! that unwound, over sources with loops, callers and callees, functions marked constant
//! time, floating-point contraction and readings of the build that the image does not
//! record.  Each time,
//!
//! * a function given up says so, with the words of a result of the run, is no defect of
//!   the verifier, is not proved, and claims nothing of its timing (the objects are
//!   relocatable, so each function is verified with the sections placed two ways: a
//!   function given up in one has the result of the run, or a difference that the other
//!   shows);
//! * every function whose result is not one of the run has the verdict, the detail, the
//!   assumptions and the constant-time claim it has in a run where nothing is given up, to
//!   the last counter, but for what it says of a function it rests on that was given up
//!   (`modulo f: BOUNDED`, a callee not checked for the secrets of a caller given up,
//!   or a violation inherited only from a callee whose timing check was given up);
//! * and where the function has its second turn, so has that one: the whole report is the
//!   one of a run where nothing happened.
//!
//! A function also looks whether it is asked to give up where it builds no term (issue
//! #256: at the steps of its paths, in the solver's search, as it turns terms into
//! circuits), and unwinds from there as well: the same is asked of runs in which a function
//! is given up at one of all its looks, over a source whose proof is the solver's work.
//!
//! The test skips itself when the cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const M3: &[&str] = &["-mcpu=cortex-m3", "-mthumb", "-ffreestanding"];
const M4F: &[&str] = &[
    "-mcpu=cortex-m4",
    "-mthumb",
    "-mfloat-abi=hard",
    "-mfpu=fpv4-sp-d16",
    "-ffreestanding",
];

/// The sources: file of `tests/corpus`, the options of its build, how much of the default
/// sweep it gets (its runs take from a few milliseconds to a few seconds), and what it is
/// here for.  (No `-g`: the image does not record how it was built, and what is proved under
/// one reading of the build is verified again under the other, see `give_up.c`.)
const UNITS: &[(&str, &[&str], &str, usize, &str)] = &[
    (
        "give_up.c",
        M3,
        "-O2",
        4,
        "readings of the build, loops, an internal function",
    ),
    ("arith.c", M3, "-O1", 3, "arithmetic, the run-time's division"),
    ("loops3.c", M3, "-Os", 3, "loops proved by induction"),
    ("memory.c", M3, "-Os", 3, "locals whose address escapes"),
    (
        "ct.c",
        M3,
        "-O1",
        2,
        "functions marked constant time, and their callees",
    ),
    (
        "joins.c",
        M3,
        "-Os",
        1,
        "paths that join, a function that stays bounded",
    ),
    (
        "fpcontract.c",
        M4F,
        "-O2",
        1,
        "floating-point contraction the build may allow",
    ),
    ("solver_work.c", M3, "-O1", 1, "a proof that is the solver's work"),
];

/// The units in which a function is also given up at looks that are not terms (see
/// `cverif::mem::count_looks`).
const LOOKS: &[&str] = &["solver_work.c", "loops3.c", "give_up.c"];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The unit built, or None (the test skips it) without the GNU ARM tools.
fn build(file: &str, flags: &[&str], level: &str) -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("give_up");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!("{}-{}.o", file.replace('.', "_"), std::process::id()));
    let out = toolchain::compile_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(flags)
            .args([level, "-g0", "-c"])
            .arg("-I")
            .arg(root().join("include"))
            .arg(root().join("tests/corpus").join(file))
            .arg("-o")
            .arg(&obj),
        "arm-none-eabi-gcc",
    )?;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some(obj)
}

/// Everything a report says of each function, but the time it took.
fn outcome(r: &Report) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = (r.funcs.iter())
        .map(|f| {
            let mut f = f.clone();
            f.millis = 0;
            (format!("{} @{:#x}", f.name, f.addr), format!("{f:?}"))
        })
        .collect();
    all.sort();
    all
}

/// Everything else a report says.
fn rest(r: &Report) -> String {
    let mut r = r.clone();
    r.funcs.clear();
    format!("{r:?}")
}

/// The terms a run builds on the threads that verify a function (what
/// `cverif::mem::give_up_at_term` counts).
const FAR: usize = usize::MAX / 2;

struct Unit {
    name: &'static str,
    share: usize,
    prog: cverif::c::ast::Program,
    image: Image,
    opts: Options,
    free: Report,
    /// The terms of a run, or all its looks while those are what is counted (`looks`).
    terms: usize,
    looks: bool,
}

impl Unit {
    fn run(&self) -> Report {
        verify(&self.prog, &self.image, &self.opts)
    }
}

fn units() -> Vec<Unit> {
    let mut all = Vec::new();
    // (`CVERIF_GIVE_UP_ONLY`: one file, to look at what a run finds.)
    let only = std::env::var("CVERIF_GIVE_UP_ONLY").ok();
    for &(file, flags, level, share, _) in UNITS {
        if only.as_ref().is_some_and(|o| o != file) {
            continue;
        }
        let Some(obj) = build(file, flags, level) else {
            continue;
        };
        let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
        let mut copts = cverif::c::Options::for_image(&image);
        copts.include_dirs.push(root().join("include"));
        let source = root().join("tests/corpus").join(file);
        let prog = cverif::c::parse_files(&[source], &copts).expect("parse C");
        let mut opts = Options::default();
        // (One thread: every function verified after one given up is on the thread that
        // unwound.)
        opts.jobs = 1;
        // (The search of `solver_work.c` goes on to the limit, in every run of the sweep.)
        opts.work_limit = if file == "solver_work.c" { 10_000 } else { 30_000 };
        let mut unit = Unit {
            name: file,
            share,
            prog,
            image,
            opts,
            free: Report::default(),
            terms: 0,
            looks: false,
        };
        cverif::mem::give_up_at_term(FAR, 0, false);
        unit.free = unit.run();
        unit.terms = FAR - cverif::mem::test_terms_left();
        cverif::mem::give_up_at_term(0, 0, false);
        all.push(unit);
    }
    all
}

/// The words of a result that the run decided (see `cverif::mem::STOPPED`).
fn of_the_run(status: &Status) -> bool {
    status.detail().contains("time limit")
}

fn claim(f: &FuncReport) -> Option<&'static str> {
    f.constant_time.as_ref().map(|c| c.claim)
}

/// What `f` says but for the time it took; `apart`: and but for what it says of the
/// functions it rests on (their verdicts, and whether every one of them is proved).
fn said(f: &FuncReport, apart: bool) -> String {
    let mut f = f.clone();
    f.millis = 0;
    if apart {
        f.modulo.iter_mut().for_each(|m| m.1.clear());
        f.unconditional = false;
    }
    format!("{f:?}")
}

/// One run of `u` in which a function is given up at its `first`-th term and then every
/// `every` terms (0: only once), with a second turn or without: how many were, and in `bad`
/// what is wrong with the report.
fn disturbed(u: &Unit, first: usize, every: usize, turn: bool, bad: &mut Vec<String>) -> usize {
    let what = format!(
        "{}: given up at {} {first} of {}{}{}",
        u.name,
        if u.looks { "look" } else { "term" },
        u.terms,
        if every == 0 {
            String::new()
        } else {
            format!(" and every {every} after")
        },
        if turn { ", with a second turn" } else { "" }
    );
    let before = cverif::mem::functions_given_up();
    cverif::mem::give_up_at_term(first, every, turn);
    let r = u.run();
    cverif::mem::give_up_at_term(0, 0, false);
    let times = cverif::mem::functions_given_up() - before;
    if times == 0 {
        bad.push(format!("{what}: no function was given up"));
    }
    let (free, now) = (sorted(&u.free), sorted(&r));
    if free.len() != now.len()
        || free
            .iter()
            .zip(&now)
            .any(|(a, b)| (&a.name, a.addr) != (&b.name, b.addr))
    {
        bad.push(format!(
            "{what}: {} functions have a result, not the {} of the unit",
            now.len(),
            free.len()
        ));
        return times;
    }
    // The functions whose result says that the run decided it; and those given up where
    // the object was placed one way, whose result is the other placement's and says that.
    let elsewhere = |f: &FuncReport| f.note.as_ref().is_some_and(|n| n.contains("placed elsewhere"));
    let limited: Vec<&str> = (now.iter())
        .filter(|f| of_the_run(&f.status))
        .map(|f| f.name.as_str())
        .collect();
    let touched: Vec<&str> = (free.iter().zip(&now))
        .filter(|(was, f)| of_the_run(&f.status) || (elsewhere(f) && !elsewhere(was)))
        .map(|(_, f)| f.name.as_str())
        .collect();
    for (was, f) in free.iter().zip(&now) {
        let name = &f.name;
        let detail = f.status.detail();
        if ["internal error", "panicked", "poison"]
            .iter()
            .any(|w| detail.contains(w))
        {
            bad.push(format!("{what}: {name}: a defect: {detail}"));
            continue;
        }
        if of_the_run(&f.status) {
            // Nothing is proved of it, and nothing is claimed of its timing by a function
            // that was given up before it had explored anything.
            if matches!(f.status, Status::Proved) {
                bad.push(format!("{what}: {name}: a result of the run, and proved"));
            }
            if detail.contains("out of memory") && matches!(claim(f), Some("proved" | "bounded")) {
                bad.push(format!("{what}: {name}: given up, and constant time {:?}", claim(f)));
            }
            if detail.contains("out of memory") && was.constant_time.is_some() && f.constant_time.is_none() {
                bad.push(format!("{what}: {name}: given up, and nothing is said of its timing"));
            }
            continue;
        }
        // Not a result of the run: the one of a run where nothing is given up.  But for
        // what the function says of those it rests on, where one of them is such a result;
        if said(was, false) == said(f, false) {
            continue;
        }
        let rests = |f: &FuncReport| f.modulo.iter().any(|m| touched.contains(&m.0.as_str()));
        if (rests(was) || rests(f)) && said(was, true) == said(f, true) {
            if f.unconditional {
                bad.push(format!(
                    "{what}: {name} rests on a function given up, and is proved outright"
                ));
            }
            continue;
        }
        // for a function given up where the object was placed one way, a difference that
        // the other placement shows, which stands;
        if elsewhere(f)
            && !elsewhere(was)
            && matches!(f.status, Status::Mismatch(_) | Status::CtViolation(_))
            && f.status.label() == was.status.label()
        {
            continue;
        }
        // and for what a function marked constant time asked of this one, its callee, where
        // that one is a result of the run: the verdict is the same, and no more is claimed
        // of the timing.
        let asked = |f: &FuncReport| {
            (f.constant_time.iter())
                .flat_map(|c| &c.checked_for)
                .any(|c| touched.contains(&c.as_str()))
        };
        let rank = |c: Option<&str>| {
            ["proved", "bounded", "inconclusive", "violation"]
                .iter()
                .position(|k| Some(*k) == c)
        };
        if (asked(was) || asked(f))
            && (was.status == f.status)
            && (was.assumes == f.assumes)
            && (claim(f).is_none() || rank(claim(f)) >= rank(claim(was)))
        {
            continue;
        }
        // Likewise for one that gives secrets to a function that is a result of the run:
        // its claim rests on that one, which it names, and nothing more is said of it
        // than that it is open.
        let gives = |f: &FuncReport| {
            (f.constant_time.iter())
                .flat_map(|c| &c.rests_on)
                .any(|c| touched.contains(&c.0.as_str()))
        };
        if (gives(was) || gives(f))
            && (was.status == f.status || matches!(f.status, Status::Bounded(_) | Status::Inconclusive(_)))
            && rank(claim(f)) >= rank(claim(was))
            && claim(f) != Some("violation")
        {
            continue;
        }
        // A violation inherited solely from callees given up (leak_key_callee in
        // ct.c) can no longer be confirmed. Each such dependency must still be
        // named as inconclusive. A violation in the caller itself must stand.
        if matches!(was.status, Status::CtViolation(_))
            && matches!(f.status, Status::Inconclusive(_))
            && !f.unconditional
            && was.assumes == f.assumes
            && let (Some(old), Some(now)) = (&was.constant_time, &f.constant_time)
            && old.claim == "violation"
            && old.violation.is_none()
            && !old.callee_violations.is_empty()
            && now.claim == "inconclusive"
            && now.violation.is_none()
            && now.callee_violations.is_empty()
            && old.callee_violations.iter().all(|(callee, _)| {
                limited.contains(&callee.as_str())
                    && now
                        .rests_on
                        .iter()
                        .any(|(n, state)| n == callee && state == "inconclusive")
            })
        {
            continue;
        }
        bad.push(format!(
            "{what}: {name} is no result of the run, and not as in a run where nothing is given up \
             (given up: {touched:?}):\n    was {}\n    is  {}",
            said(was, false),
            said(f, false)
        ));
    }
    if turn && every == 0 && (!limited.is_empty() || outcome(&u.free) != outcome(&r) || rest(&u.free) != rest(&r)) {
        bad.push(format!(
            "{what}: the function has a second turn, and the report is not that of a run where nothing happened \
             (results of the run: {limited:?})"
        ));
    }
    times
}

fn sorted(r: &Report) -> Vec<&FuncReport> {
    let mut all: Vec<_> = r.funcs.iter().collect();
    all.sort_by_key(|f| format!("{} @{:#x}", f.name, f.addr));
    all
}

/// (The one test of this file: what it sets is the process's, see
/// `cverif::mem::give_up_at_term`.)
#[test]
fn a_function_given_up_leaves_the_others_as_they_are() {
    let full = std::env::var("CVERIF_SWEEP").is_ok_and(|v| v == "full");
    let start = std::time::Instant::now();
    // (A second turn is had under a limit on the run's memory: one far above what there is.)
    cverif::mem::set_limit(1 << 46);
    let work = move || {
        let mut units = units();
        let mut bad = Vec::new();
        let mut points = 0;
        for u in &mut units {
            let t0 = std::time::Instant::now();
            assert!(
                !u.free.funcs.iter().any(|f| of_the_run(&f.status)),
                "{}: a result of the run where nothing is given up",
                u.name
            );
            // (What is compared is a function of the inputs: the same report again with
            // nothing given up.  `tests/determinism.rs` has more of this.)
            if (full || u.share > 1) && (outcome(&u.free), rest(&u.free)) != (outcome(&u.run()), rest(&u.run())) {
                bad.push(format!("{}: two runs where nothing is given up differ", u.name));
            }
            // Runs in which a function is given up every so many terms, from different
            // terms on: without a second turn, and with one.
            let (runs, each) = if full { (24, 16) } else { (u.share, 6) };
            for k in 0..runs {
                let every = u.terms / (each + k % 3) + 1;
                let first = 1 + (k * 7919 + 13) % every;
                points += disturbed(u, first, every, false, &mut bad);
                points += disturbed(u, first + every / 2, every, true, &mut bad);
            }
            // Runs in which one function is given up, and has its second turn.
            let singles = if full { 48 } else { 2 * (u.share - 1) };
            for k in 0..singles {
                let first = 1 + (2 * k + 1) * u.terms / (2 * singles);
                points += disturbed(u, first, 0, true, &mut bad);
            }
            let terms = u.terms;
            let mut looks = 0;
            // The same where a function is given up at any of its looks, not only at a term:
            // at a step of a path, in the solver's search, as a term is turned into a
            // circuit.  What is counted is every look, of which the terms are a part.
            if full || LOOKS.contains(&u.name) {
                cverif::mem::count_looks(true);
                cverif::mem::give_up_at_term(FAR, 0, false);
                let counted = u.run();
                looks = FAR - cverif::mem::test_terms_left();
                cverif::mem::give_up_at_term(0, 0, false);
                if (outcome(&u.free), rest(&u.free)) != (outcome(&counted), rest(&counted)) {
                    bad.push(format!("{}: the run in which every look is counted differs", u.name));
                }
                if looks <= terms {
                    bad.push(format!("{}: {looks} looks for {terms} terms", u.name));
                }
                // (The solver's search looks at every round: most looks of that unit are its.)
                if u.name == "solver_work.c" && looks < 4 * terms {
                    bad.push(format!(
                        "{}: {looks} looks for {terms} terms: the solver is to look",
                        u.name
                    ));
                }
                (u.terms, u.looks) = (looks, true);
                let runs = if full { 12 } else { 1 };
                for k in 0..runs {
                    let every = looks / (5 + k % 3) + 1;
                    let first = 1 + (k * 7919 + 13) % every;
                    points += disturbed(u, first, every, false, &mut bad);
                    points += disturbed(u, first + every / 2, every, true, &mut bad);
                }
                let singles = if full { 24 } else { 2 };
                for k in 0..singles {
                    let first = 1 + (2 * k + 1) * looks / (2 * singles);
                    points += disturbed(u, first, 0, true, &mut bad);
                }
                cverif::mem::count_looks(false);
                (u.terms, u.looks) = (terms, false);
            }
            eprintln!(
                "{}: {} functions, {} terms, {looks} looks, {:?}",
                u.name,
                u.free.funcs.len(),
                u.terms,
                t0.elapsed()
            );
        }
        (units.len(), points, bad)
    };
    let (units, points, bad) = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(work)
        .unwrap()
        .join()
        .unwrap();
    cverif::mem::set_limit(0);
    if units == 0 {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    }
    eprintln!(
        "{points} functions given up over {units} units in {:?}",
        start.elapsed()
    );
    assert!(bad.is_empty(), "{} things went wrong:\n{}", bad.len(), bad.join("\n"));
    assert!(points >= 12 * units, "{points} functions given up");
}
