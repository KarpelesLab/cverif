//! A verdict is a function of the inputs and the options: the same binary and sources give
//! the same per-function results (status, paths, work units, solver effort) whether they are
//! verified twice in one process or in two processes (each with its own hasher seeds), and on
//! one thread or on several.  A difference here means something in the verifier depends on
//! the order of a hash container, on thread scheduling or on the wall clock.
//!
//! The tests skip themselves when the cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

use cverif::image::Image;
use cverif::verify::{Options, Report, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: &str = "arm-none-eabi-gcc";

/// Corpus files with loops, joins, a function left bounded by its work limit, and locals
/// whose address escapes to callees.
const FILES: &[&str] = &["joins.c", "loops3.c", "memory.c"];

fn have_gcc() -> bool {
    Command::new(GCC)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn compile(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("determinism");
    std::fs::create_dir_all(&dir).unwrap();
    // Each call gets its own object: the tests run in parallel and compile the same files,
    // and one test reading an object another is still writing fails with "not an ELF file".
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let obj = dir.join(format!("{}-{}-{n}.o", name.trim_end_matches(".c"), std::process::id()));
    let out = cc_cache::output(
        Command::new(GCC)
            .args(["-mthumb", "-mcpu=cortex-m3", "-ffreestanding", "-Os", "-c"])
            .arg(corpus(name))
            .arg("-o")
            .arg(&obj),
    )
    .expect("run gcc");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    obj
}

fn check(obj: &Path, src: PathBuf, jobs: usize) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).expect("parse C");
            let opts = {
                let mut built = Options::default();
                built.work_limit = 30_000;
                built.jobs = jobs;
                built
            };
            // (The results of the library routines linked in, see `support/minilib.rs`, are what
            // the results that rest on them name, in `modulo`.)
            let mut r = verify(&prog, &image, &opts);
            r.funcs.retain(|f| f.library.is_none());
            r
        })
        .unwrap()
        .join()
        .unwrap()
}

/// Everything of a report that must not vary from run to run (not the time taken).
fn outcome(r: &Report) -> Vec<String> {
    r.funcs
        .iter()
        .map(|f| {
            format!(
                "{} @{:#x}: {:?}, {} paths, {} undefined, work {}, {} SAT calls, {} conflicts, modulo {:?}, assumes {:?}, unconditional {}",
                f.name,
                f.addr,
                f.status,
                f.paths,
                f.undefined_paths,
                f.work,
                f.sat_calls,
                f.conflicts,
                f.modulo,
                f.assumes,
                f.unconditional
            )
        })
        .collect()
}

#[test]
fn same_results_in_one_process_on_one_thread_and_on_several() {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not found");
        return;
    }
    for name in FILES {
        let obj = compile(name);
        let first = outcome(&check(&obj, corpus(name), 1));
        assert!(!first.is_empty(), "{name}: no function verified");
        for (run, jobs) in [(2, 1), (3, 4), (4, 4)] {
            let again = outcome(&check(&obj, corpus(name), jobs));
            assert_eq!(
                first, again,
                "{name}: run {run} (with {jobs} threads) differs from run 1 (one thread)"
            );
        }
    }
}

/// The JSON report of the CLI without the times it records.
fn cli_json(obj: &Path, name: &str, jobs: &str, tag: &str) -> String {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("determinism");
    let json = dir.join(format!("{}-{tag}.json", name.trim_end_matches(".c")));
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(obj)
        .arg(corpus(name))
        .args(["--work-limit", "30000", "-j", jobs, "--json"])
        .arg(&json)
        .output()
        .expect("run cverif");
    assert!(
        out.status.code().is_some_and(|c| c < 2),
        "{name}: cverif failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = std::fs::read_to_string(&json).unwrap();
    // Drop every `"ms": <number>` (the only field that measures time).
    let mut kept = String::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("\"ms\":") {
        kept.push_str(&rest[..i]);
        rest = rest[i + 5..].trim_start_matches(|c: char| c == ' ' || c.is_ascii_digit());
    }
    kept.push_str(rest);
    kept
}

#[test]
fn same_report_from_two_processes() {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not found");
        return;
    }
    for name in FILES {
        let obj = compile(name);
        let a = cli_json(&obj, name, "1", "a");
        let b = cli_json(&obj, name, "4", "b");
        assert!(a.contains("\"functions\""), "{name}: no report");
        assert_eq!(a, b, "{name}: the reports of two processes (1 and 4 threads) differ");
    }
}

/// Run the CLI with `args` and return its JSON report.
fn cli_run(obj: &Path, name: &str, tag: &str, args: &[&str]) -> String {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("determinism");
    let json = dir.join(format!(
        "{}-{tag}-{}.json",
        name.trim_end_matches(".c"),
        std::process::id()
    ));
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(obj)
        .arg(corpus(name))
        .args(["--work-limit", "30000", "-j", "2", "--json"])
        .arg(&json)
        .args(args)
        .output()
        .expect("run cverif");
    assert!(
        out.status.code().is_some_and(|c| c < 2),
        "{name}: cverif failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::read_to_string(&json).unwrap()
}

/// The functions of a JSON report: (name, status, detail, cached), one per line of the
/// report's `functions` (the CLI writes one object per line).
fn functions(json: &str) -> Vec<(String, String, String, bool)> {
    let field = |line: &str, key: &str| -> String {
        let Some(i) = line.find(&format!("\"{key}\":\"")) else {
            return String::new();
        };
        let rest = &line[i + key.len() + 4..];
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.extend(chars.next()),
                '"' => break,
                c => out.push(c),
            }
        }
        out
    };
    json.lines()
        .filter(|l| l.contains("\"status\":\""))
        .map(|l| {
            (
                field(l, "name"),
                field(l, "status"),
                field(l, "detail"),
                l.contains("\"cached\":true"),
            )
        })
        .collect()
}

/// A run cut short by `--timeout` says `time limit` in every result the clock may have
/// decided (never a silent `BOUNDED` or `INCONCLUSIVE`), and the cache does not replay any of
/// them as a result of the inputs: a later run with its time gives what a run that never met
/// the clock gives.
#[test]
fn a_timeout_says_time_limit_and_is_not_replayed_from_the_cache() {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not found");
        return;
    }
    let name = "loops3.c";
    let obj = compile(name);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("determinism")
        .join(format!("cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cache = dir.to_str().unwrap();
    let late = functions(&cli_run(&obj, name, "late", &["--timeout", "0", "--cache", cache]));
    assert!(!late.is_empty(), "no function in the report");
    let mut cut = 0;
    for (f, status, detail, _) in &late {
        match status.as_str() {
            "proved" | "mismatch" => {}
            _ => {
                assert!(
                    detail.contains("time limit"),
                    "{f}: {status} without `time limit`: {detail}"
                );
                cut += 1;
            }
        }
    }
    assert!(cut > 0, "the timeout cut nothing short: {late:?}");
    let again = functions(&cli_run(&obj, name, "again", &["--cache", cache]));
    let fresh = functions(&cli_run(&obj, name, "fresh", &[]));
    for (f, status, detail, cached) in &again {
        let (_, before, _, _) = late.iter().find(|l| l.0 == *f).expect("same functions");
        assert!(
            !cached || before == "proved",
            "{f}: the result of a run cut short ({before}) was replayed"
        );
        let (_, s, d, _) = fresh.iter().find(|l| l.0 == *f).expect("same functions");
        assert_eq!(
            (status, detail),
            (s, d),
            "{f}: differs from a run that never met the clock"
        );
    }
}
