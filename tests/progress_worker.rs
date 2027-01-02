//! The progress log (`--progress`) names the worker thread that verifies each function
//! (issue #236): a thread that fails (a stack overflow, a panic) is reported under its name,
//! and the function it was verifying is the one whose `start` line names that thread and has
//! no `done` line.
//!
//! * the field is the name of the thread, as the run time reports a failure on it;
//! * both lines of a function name the same worker, and a worker verifies one function at a
//!   time;
//! * the field is left out where no worker verifies the function: a result taken from the
//!   cache, the lines written once a check made for a caller is settled, and those of a
//!   routine of an assembly file;
//! * every result of the report has its two lines, whether a worker verified it or not
//!   (issue #237: see also `every_result_of_the_report_has_its_lines_in_the_progress_log`
//!   in `time_limit_wait.rs`);
//! * the fields the lines always had are as they were; the `done` line of a function that
//!   a worker verified says before the worker what its verification held (issue #256).
//!
//! The tests that build C skip themselves without `arm-none-eabi-gcc`.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// One line of the log: its fields, as written (a string without its quotes).
#[derive(Debug)]
struct Line {
    text: String,
    fields: Vec<(String, String)>,
}

impl Line {
    /// The fields of a line: one JSON object of strings, numbers and booleans.
    fn parse(text: &str) -> Line {
        let inner = (text.strip_prefix('{').and_then(|t| t.strip_suffix('}')))
            .unwrap_or_else(|| panic!("not an object: {text}"));
        let mut fields = Vec::new();
        let mut rest = inner;
        while !rest.is_empty() {
            let (key, after) = string(rest).unwrap_or_else(|| panic!("no field name in {text}"));
            let after = after.strip_prefix(':').unwrap_or_else(|| panic!("no value in {text}"));
            let (value, after) = match string(after) {
                Some(s) => s,
                None => {
                    let end = after.find(',').unwrap_or(after.len());
                    (after[..end].to_string(), &after[end..])
                }
            };
            fields.push((key, value));
            rest = after.strip_prefix(',').unwrap_or(after);
        }
        Line {
            text: text.to_string(),
            fields,
        }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.fields.iter().find(|f| f.0 == key).map(|f| f.1.as_str())
    }

    fn event(&self) -> &str {
        self.get("event").unwrap_or_else(|| panic!("no event: {}", self.text))
    }

    fn elapsed(&self) -> u64 {
        self.get("elapsed_ms")
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("missing elapsed_ms: {}", self.text))
    }

    /// What a line is about: the function's name and address.
    fn subject(&self) -> (String, String) {
        let field = |k: &str| self.get(k).unwrap_or_else(|| panic!("no {k}: {}", self.text));
        (field("name").to_string(), field("address").to_string())
    }

    fn worker(&self) -> Option<&str> {
        self.get("worker")
    }
}

/// The JSON string `text` starts with, and what follows it.
fn string(text: &str) -> Option<(String, &str)> {
    let body = text.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = body.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &body[i + 1..])),
            '\\' => out.push(chars.next()?.1),
            c => out.push(c),
        }
    }
    None
}

/// The rounds of a log (a relocatable object is verified in two placements): the lines of
/// each, without the `end` that closes it. Keep only results, excluding checks of
/// constant time (`"phase":"ct"`, #267) and candidate trials (`"phase":"resolve"`, #309).
fn rounds(log: &Path) -> Vec<Vec<Line>> {
    let text = std::fs::read_to_string(log).unwrap_or_else(|e| panic!("{}: {e}", log.display()));
    let mut all = vec![Vec::new()];
    // Timestamps stay in file order across worker threads, checks and
    // placements. The end of a placement does not restart the clock.
    let mut previous = 0;
    for line in text.lines().map(Line::parse) {
        if line.event() == "end" {
            assert_eq!(line.text, r#"{"event":"end"}"#);
            all.push(Vec::new());
        } else {
            let elapsed = line.elapsed();
            assert!(
                elapsed >= previous,
                "elapsed_ms went backwards from {previous}: {}",
                line.text
            );
            previous = elapsed;
            if line.get("phase").is_none() {
                all.last_mut().unwrap().push(line);
            }
        }
    }
    assert_eq!(all.pop().map(|r| r.len()), Some(0), "the log ends with `end`:\n{text}");
    assert!(!all.is_empty(), "no round:\n{text}");
    all
}

/// What every round of a log must be, whoever verified its functions: a `start` and then a
/// `done` for each, the fields the lines always had first and in their order, and the worker
/// of a line, where it has one, the last.  The worker is a thread `-j jobs` makes, the same
/// on both lines, and has started nothing else between them.  Returns each function's
/// worker.
fn workers(round: &[Line], jobs: usize) -> HashMap<(String, String), Option<String>> {
    let mut by: HashMap<(String, String), Option<String>> = HashMap::new();
    // (What each worker has started and not ended.)
    let mut busy: HashMap<String, (String, String)> = HashMap::new();
    let mut ended = 0;
    for line in round {
        let keys: Vec<&str> = line.fields.iter().map(|f| f.0.as_str()).collect();
        let (own, last) = match line.worker() {
            Some(_) => (&keys[..keys.len() - 1], keys.last().copied()),
            None => (&keys[..], None),
        };
        assert!(matches!(last, None | Some("worker")), "{}", line.text);
        let own = own
            .strip_suffix(&["elapsed_ms"])
            .unwrap_or_else(|| panic!("{}", line.text));
        let subject = line.subject();
        if let Some(w) = line.worker() {
            let number: usize = (w.strip_prefix("cverif-worker-"))
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("not a worker's name: {}", line.text));
            assert!((1..=jobs).contains(&number), "-j {jobs}: {}", line.text);
            assert_eq!(number.to_string(), &w["cverif-worker-".len()..], "{}", line.text);
        }
        match line.event() {
            "start" => {
                let own = if line.worker().is_some() {
                    let slots: usize = line.get("memory_slots").unwrap().parse().unwrap();
                    assert!(slots > 0, "{}", line.text);
                    own.strip_suffix(&["memory_slots"]).unwrap()
                } else {
                    own
                };
                assert_eq!(own, ["event", "name", "address"], "{}", line.text);
                let worker = line.worker().map(str::to_string);
                if let Some(w) = &worker {
                    let before = busy.insert(w.clone(), subject.clone());
                    assert_eq!(before, None, "{w} starts {subject:?} before it ends another");
                }
                assert!(by.insert(subject, worker).is_none(), "started twice: {}", line.text);
            }
            "done" => {
                let fields = ["event", "name", "address", "status", "detail", "work", "ms", "cached"];
                let own = if let Some(wait) = line.get("wait_ms") {
                    assert!(line.worker().is_some() && wait.parse::<u64>().unwrap() > 0);
                    own.strip_suffix(&["wait_ms"]).unwrap()
                } else {
                    own
                };
                // (Then the most memory its verification held, in bytes, where a worker
                // verified it, and only there.)
                let own = match own.split_last() {
                    Some((&"held", before)) => before,
                    _ => own,
                };
                assert_eq!(own, fields, "{}", line.text);
                let held = line.get("held").map(|h| h.parse::<u64>());
                assert!(!matches!(held, Some(Err(_))), "{}", line.text);
                assert_eq!(held.is_some(), line.worker().is_some(), "{}", line.text);
                let started = by
                    .get(&subject)
                    .unwrap_or_else(|| panic!("ends unstarted: {}", line.text));
                assert_eq!(started.as_deref(), line.worker(), "{}", line.text);
                if let Some(w) = line.worker() {
                    assert_eq!(busy.remove(w), Some(subject), "{}", line.text);
                }
                ended += 1;
            }
            other => panic!("event {other}: {}", line.text),
        }
    }
    assert_eq!(ended, by.len(), "a start and an end each");
    assert!(busy.is_empty(), "{busy:?}");
    by
}

fn dir(tag: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("progress_worker").join(tag);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

/// The corpus file built for a Cortex-M3, or None (the test skips) without the GNU ARM tools.
fn build(dir: &Path, name: &str) -> Option<PathBuf> {
    let obj = dir.join(Path::new(name).with_extension("o"));
    toolchain::compile_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m3", "-mthumb", "-Os", "-ffreestanding", "-c", "-I"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("include"))
            .arg(corpus(name))
            .arg("-o")
            .arg(&obj),
        "arm-none-eabi-gcc",
    )?;
    Some(obj)
}

fn cverif() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cverif"));
    c.env_remove("CVERIF_DEBUG").env_remove("CVERIF_TEST_PANIC");
    c
}

/// Run to the end (whatever the verdict), and the log read.
fn run(cmd: &mut Command, log: &Path) -> (Output, Vec<Vec<Line>>) {
    let out = cmd.arg("--progress").arg(log).output().expect("run cverif");
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    (out, rounds(log))
}

/// Three functions of four bytes each, as a raw image: no compiler is needed.
fn three_functions(dir: &Path) -> Command {
    // adds r0, #1; bx lr / subs r0, #1; bx lr / lsls r0, r0, #1; bx lr
    let code = [0x01, 0x30, 0x70, 0x47, 0x01, 0x38, 0x70, 0x47, 0x40, 0x00, 0x70, 0x47];
    std::fs::write(dir.join("three.bin"), code).unwrap();
    std::fs::write(
        dir.join("three.nm"),
        "00010000 00000004 T inc\n00010004 00000004 T dec\n00010008 00000004 T twice\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("three.c"),
        "unsigned inc(unsigned x) { return x + 1; }\n\
         unsigned dec(unsigned x) { return x - 1; }\n\
         unsigned twice(unsigned x) { return x << 1; }\n",
    )
    .unwrap();
    let mut c = cverif();
    c.current_dir(dir)
        .args(["--cpu", "cortex-m3", "--base", "0x10000", "--symbols", "three.nm"])
        .args(["three.bin", "three.c"]);
    c
}

#[test]
fn start_shows_the_memory_budget_even_before_a_shortage() {
    let dir = dir("memory-slots");
    for limit in ["256M", "0"] {
        let (_, log) = run(
            three_functions(&dir).args(["-j", "16", "--memory-limit", limit]),
            &dir.join(format!("{limit}.log")),
        );
        let mut starts = 0;
        for line in log.iter().flatten() {
            if line.event() == "start" && limit != "0" {
                let slots: usize = line.get("memory_slots").unwrap().parse().unwrap();
                assert!((1..=8).contains(&slots), "{}", line.text);
                starts += 1;
            } else {
                assert!(line.get("memory_slots").is_none(), "{}", line.text);
            }
        }
        assert_eq!(starts, if limit == "0" { 0 } else { 3 });
    }
}

/// A pause in one function advances the shared clock even with
/// multiple workers writing to the log. No cross compiler is needed.
#[test]
fn progress_times_include_a_pause() {
    let dir = dir("elapsed");
    let (_, rounds) = run(
        three_functions(&dir)
            .args(["-j", "3"])
            .env("CVERIF_TEST_PAUSE", "inc:40"),
        &dir.join("elapsed.progress"),
    );
    let times: Vec<_> = rounds[0]
        .iter()
        .filter(|l| l.get("name") == Some("inc"))
        .map(Line::elapsed)
        .collect();
    assert_eq!(times.len(), 2);
    assert!(times[1] - times[0] >= 30, "{times:?}");
}

/// With --timeout the initial queue also verifies linked runtime routines.
/// Their reference environments and the one built for -v must not restart
/// the phase clock (#267). With one worker the next routine used to take
/// the entire wait as its "environment: start" time.
#[test]
fn phase_timings_include_early_runtime_checks() {
    let dir = dir("runtime");
    // adds r0, #1; bx lr, then two copies of abs from corpus/lib/abs.S.
    let code = [
        0x3001u16, 0x4770, 0x2800, 0xbfb8, 0x4240, 0x4770, 0x2800, 0xbfb8, 0x4240, 0x4770,
    ];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    std::fs::write(dir.join("app.bin"), bytes).unwrap();
    std::fs::write(dir.join("app.nm"), "10000 4 T inc\n10004 8 T abs\n1000c 8 T labs\n").unwrap();
    std::fs::write(dir.join("app.c"), "unsigned inc(unsigned x) { return x + 1; }\n").unwrap();
    for jobs in ["1", "3"] {
        let log = dir.join(format!("{jobs}.log"));
        let (out, rounds) = run(
            cverif()
                .current_dir(&dir)
                .args(["--cpu", "cortex-m3", "--base", "0x10000", "--symbols", "app.nm"])
                .args(["-j", jobs, "--timeout", "60", "-v", "app.bin", "app.c"])
                .env("CVERIF_TIMING", "1")
                .env("CVERIF_TEST_ADMIT_WAIT", "abs:80")
                .env("CVERIF_TEST_ADMIT_WAITS", "1"),
            &log,
        );
        // Early jobs and the ordinary function share the same workers, but
        // only inc gets ordinary result lines. Keep all pairs before end.
        assert_eq!(rounds.len(), 1);
        assert_eq!(rounds[0].len(), 2);
        let text = std::fs::read_to_string(log).unwrap();
        let mut lines: Vec<_> = text.lines().map(Line::parse).collect();
        assert_eq!(lines.pop().unwrap().event(), "end", "{text}");
        let mut abs = Vec::new();
        for line in &mut lines {
            let (name, addr) = line.subject();
            let runtime = match name.as_str() {
                "inc" => false,
                "abs" => {
                    assert_eq!(addr, 0x10004.to_string());
                    abs.push(line.elapsed());
                    if line.event() == "done" {
                        let waited: u64 = line.get("wait_ms").unwrap().parse().unwrap();
                        assert!(waited >= 80 && waited <= abs[1] - abs[0], "{text}");
                    }
                    true
                }
                "labs" => {
                    assert_eq!(addr, 0x1000c.to_string());
                    true
                }
                _ => panic!("unexpected function: {text}"),
            };
            assert_eq!(line.get("phase"), runtime.then_some("runtime"), "{text}");
            if line.event() == "done" {
                assert_eq!(line.get("status"), Some("proved"), "{text}");
            }
            line.fields.retain(|(key, _)| key != "phase");
        }
        let by = workers(&lines, jobs.parse().unwrap());
        assert_eq!(by.len(), 3, "{text}");
        assert!(by.values().all(Option::is_some), "{text}");
        assert_eq!(abs.len(), 2, "{text}");
        assert!(abs[1] - abs[0] >= 80, "{text}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(err.matches(" s  environment: start ").count(), 1, "{err}");
        assert!(err.contains(" s  environment: constants "), "{err}");
        assert!(err.contains(" s  report: details, lcov, drcov "), "{err}");
        let queue = err.lines().find(|l| l.contains(" s  verify functions ")).unwrap();
        let seconds: f64 = queue.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert!(seconds >= 0.080, "{err}");
    }
}

/// A runtime proof can wait for memory too. It must leave the later
/// queue its time, and get another turn if the report needs it (#267).
#[test]
fn early_runtime_wait_respects_the_first_part_deadline() {
    let dir = dir("runtime-wait");
    // inc, dec, abs (the same as in phase_timings_include_early_runtime_checks).
    let code = [0x3001u16, 0x4770, 0x3801, 0x4770, 0x2800, 0xbfb8, 0x4240, 0x4770];
    std::fs::write(
        dir.join("app.bin"),
        code.into_iter().flat_map(u16::to_le_bytes).collect::<Vec<_>>(),
    )
    .unwrap();
    std::fs::write(dir.join("app.nm"), "10000 4 T inc\n10004 4 T dec\n10008 8 T abs\n").unwrap();
    std::fs::write(
        dir.join("app.c"),
        "unsigned inc(unsigned x){return x+1;} unsigned dec(unsigned x){return x-1;}",
    )
    .unwrap();
    for (jobs, first_ms) in [("1", "250"), ("3", "250"), ("1", "0")] {
        let log = dir.join(format!("{jobs}-{first_ms}.log"));
        let mut cmd = cverif();
        cmd.current_dir(&dir)
            .args(["--cpu", "cortex-m3", "--base", "0x10000", "--symbols", "app.nm"])
            .args([
                "-j",
                jobs,
                "--timeout",
                "2",
                "--constant-time",
                "inc",
                "app.bin",
                "app.c",
            ])
            .env("CVERIF_TEST_FIRST_PART_MS", first_ms);
        if first_ms != "0" {
            cmd.env("CVERIF_TEST_ADMIT_WAIT", "abs:2500")
                .env("CVERIF_TEST_ADMIT_WAITS", "1");
        }
        let (out, rounds) = run(&mut cmd, &log);
        assert_eq!(verdicts(&out), ["PROVED inc", "PROVED dec", "PROVED abs"], "{out:?}");
        assert!(rounds.iter().flatten().all(|l| l.get("name") != Some("abs")));

        // A functional and a timing check can run for the same symbol.
        // Even if neither gets a turn, both pairs end before the late retry.
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<_> = text
            .lines()
            .map(Line::parse)
            .filter(|l| l.get("name") == Some("abs"))
            .collect();
        assert_eq!(lines.len(), 4, "{text}");
        for timing in [None, Some("true")] {
            let pair: Vec<_> = lines.iter().filter(|l| l.get("timing") == timing).collect();
            assert_eq!(pair.len(), 2, "{text}");
            assert!(pair.iter().all(|l| l.get("phase") == Some("runtime")), "{text}");
            assert_eq!(pair[0].event(), "start");
            assert_eq!(pair[1].event(), "done");
            assert!(
                pair[0].worker().is_some() && pair[0].worker() == pair[1].worker(),
                "{text}"
            );
            if first_ms == "0" {
                assert_eq!(pair[1].get("status"), Some("skipped"), "{text}");
            }
        }
    }
}

/// The use the field is for: the thread the run time reports a failure on is the worker
/// that the `start` line of the function it was verifying names.  (A panic, which the run
/// survives; a stack overflow is reported under the same name and ends the process, leaving
/// the `start` line without its `done`.)
#[test]
fn a_failure_is_reported_on_the_thread_the_start_line_names() {
    let dir = dir("failure");
    let log = dir.join("three.progress");
    for jobs in [1, 3] {
        let (out, rounds) = run(
            three_functions(&dir)
                .args(["-j", &jobs.to_string()])
                .env("CVERIF_TEST_PANIC", "dec")
                // (The run time's own report of the panic, on the standard error.)
                .env("CVERIF_DEBUG", "1"),
            &log,
        );
        let err = String::from_utf8_lossy(&out.stderr);
        let failed: Vec<&str> = (err.lines())
            .filter(|l| l.starts_with("thread '") && l.contains("panicked at"))
            .map(|l| l["thread '".len()..].split('\'').next().unwrap())
            .collect();
        assert!(!failed.is_empty(), "no panic was reported:\n{err}");
        assert_eq!(rounds.len(), 1);
        let by = workers(&rounds[0], jobs);
        assert_eq!(by.len(), 3, "{by:?}");
        let victim = by[&("dec".to_string(), 0x10004.to_string())].as_deref();
        assert!(victim.is_some(), "{by:?}");
        for thread in failed {
            assert_eq!(Some(thread), victim, "-j {jobs}:\n{err}");
        }
        // Every function was verified by a worker, and says which.
        assert!(by.values().all(|w| w.is_some()), "{by:?}");
        let done = (rounds[0].iter())
            .find(|l| l.event() == "done" && l.get("name") == Some("dec"))
            .unwrap();
        assert_eq!(done.get("status"), Some("inconclusive"), "{}", done.text);
        assert!(
            done.get("detail").unwrap().contains("CVERIF_TEST_PANIC"),
            "{}",
            done.text
        );
    }
}

/// With several workers, every function of a corpus names the worker that verifies it on
/// both of its lines, and the report is what it is without the log.
#[test]
fn every_function_names_the_worker_that_verifies_it() {
    let dir = dir("corpus");
    let Some(obj) = build(&dir, "arith.c") else { return };
    let report = |out: &Output| -> Vec<String> {
        // (Without the times.)
        (String::from_utf8_lossy(&out.stdout).lines())
            .map(|l| l.split_whitespace().take(2).collect::<Vec<_>>())
            .filter(|w| {
                matches!(
                    w[..],
                    ["PROVED" | "BOUNDED" | "MISMATCH" | "INCONCLUSIVE" | "UNSUPPORTED", _]
                )
            })
            .map(|w| w.join(" "))
            .collect()
    };
    let base = |jobs: usize| {
        let mut c = cverif();
        c.arg(&obj)
            .arg(corpus("arith.c"))
            .args(["--work-limit", "30000", "-j", &jobs.to_string()]);
        c
    };
    let plain = base(3).output().expect("run cverif");
    let functions = report(&plain);
    assert!(functions.len() > 10, "{functions:?}");
    for jobs in [1, 3] {
        let log = dir.join(format!("arith-{jobs}.progress"));
        let (out, rounds) = run(&mut base(jobs), &log);
        assert_eq!(report(&out), functions, "-j {jobs}");
        // (A relocatable object: verified in two placements.)
        assert_eq!(rounds.len(), 2, "-j {jobs}");
        for round in &rounds {
            let by = workers(round, jobs);
            assert_eq!(by.len(), functions.len(), "-j {jobs}: {by:?}");
            for (function, worker) in &by {
                assert!(worker.is_some(), "-j {jobs}: {function:?} names no worker");
            }
        }
    }
}

/// A result the cache had was verified by no worker of this run: neither of its lines
/// names one.  The functions verified beside it do.
#[test]
fn a_result_of_the_cache_names_no_worker() {
    let dir = dir("cache");
    let Some(obj) = build(&dir, "cache.c") else { return };
    let cache = dir.join("kept");
    let base = || {
        let mut c = cverif();
        c.arg(&obj)
            .arg(corpus("cache.c"))
            .args(["--work-limit", "30000", "-j", "2", "--cache"])
            .arg(&cache);
        c
    };
    let cached = |round: &[Line]| -> HashMap<String, bool> {
        (round.iter())
            .filter(|l| l.event() == "done")
            .map(|l| (l.get("name").unwrap().to_string(), l.get("cached") == Some("true")))
            .collect()
    };
    // First one function alone, then all four: the one is in the cache, the others not.
    let (_, first) = run(base().args(["--only", "alone"]), &dir.join("first.progress"));
    for round in &first {
        let by = workers(round, 2);
        assert_eq!(by.len(), 1, "{by:?}");
        assert!(by.values().all(|w| w.is_some()), "{by:?}");
        assert_eq!(cached(round), [("alone".to_string(), false)].into());
    }
    let (_, second) = run(&mut base(), &dir.join("second.progress"));
    let (_, third) = run(&mut base(), &dir.join("third.progress"));
    for (rounds, fresh) in [(&second, 3), (&third, 0)] {
        assert_eq!(rounds.len(), 2);
        for round in rounds {
            let by = workers(round, 2);
            let cached = cached(round);
            assert_eq!(by.len(), 4, "{by:?}");
            assert!(cached["alone"], "{cached:?}");
            assert_eq!(cached.values().filter(|c| !**c).count(), fresh, "{cached:?}");
            for ((name, _), worker) in &by {
                assert_eq!(worker.is_none(), cached[name], "{name}: {worker:?}");
            }
        }
    }
}

/// With a run deadline and one thread, a helper that a function marked constant time gives
/// secrets to is checked for that caller before the other functions start, and gets its two
/// lines once the check is settled: they are written by the thread that runs the workers, and
/// name none.  The functions the workers verify one by one name theirs.
#[test]
fn lines_written_once_a_check_is_settled_name_no_worker() {
    let dir = dir("deadline");
    let Some(obj) = build(&dir, "ct_deadline.c") else {
        return;
    };
    let base = |jobs: usize| {
        let mut c = cverif();
        c.arg(&obj)
            .arg(corpus("ct_deadline.c"))
            .arg("-I")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("include"))
            .args(["--cpu", "cortex-m3", "--timeout", "3600", "-j", &jobs.to_string()]);
        c
    };
    let (_, rounds) = run(&mut base(1), &dir.join("one.progress"));
    assert_eq!(rounds.len(), 2);
    for round in &rounds {
        let by = workers(round, 1);
        let mut named: Vec<(&str, Option<&str>)> = by.iter().map(|(f, w)| (f.0.as_str(), w.as_deref())).collect();
        named.sort();
        let worker = Some("cverif-worker-1");
        let expected = [
            ("app_mix", worker),
            ("app_next", worker),
            ("app_sum", worker),
            ("ct_fold", worker),
            ("h_fold", None),
            ("h_index", None),
            ("leak_index", worker),
        ];
        assert_eq!(named, expected);
    }
    // With more threads the helpers are verified either way (by an idle worker, or for
    // their caller): every line is still well formed, and the marked functions and those
    // given no secret, which only workers verify, name theirs.
    let (_, rounds) = run(&mut base(3), &dir.join("three.progress"));
    for round in &rounds {
        let by = workers(round, 3);
        assert_eq!(by.len(), 7, "{by:?}");
        for ((name, _), worker) in &by {
            assert!(worker.is_some() || name.starts_with("h_"), "{name}: {worker:?}");
        }
    }
}

/// A further copy of a function (the same name at a second address) is verified by a worker
/// as well, under the name the report lists it by.
#[test]
fn a_copy_of_a_function_names_its_worker() {
    let dir = dir("copy");
    let code = [0x01, 0x30, 0x70, 0x47, 0x01, 0x30, 0x70, 0x47];
    std::fs::write(dir.join("copy.bin"), code).unwrap();
    std::fs::write(
        dir.join("copy.nm"),
        "00010000 00000004 T inc\n00010004 00000004 T inc\n",
    )
    .unwrap();
    std::fs::write(dir.join("copy.c"), "unsigned inc(unsigned x) { return x + 1; }\n").unwrap();
    let mut c = cverif();
    c.current_dir(&dir)
        .args(["--cpu", "cortex-m3", "--base", "0x10000", "--symbols", "copy.nm"])
        .args(["-j", "2", "copy.bin", "copy.c"]);
    let (out, rounds) = run(&mut c, &dir.join("copy.progress"));
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(text.lines().filter(|l| l.starts_with("PROVED")).count(), 2, "{text}");
    assert_eq!(rounds.len(), 1);
    let by = workers(&rounds[0], 2);
    let mut names: Vec<&str> = by.keys().map(|f| f.0.as_str()).collect();
    names.sort();
    assert_eq!(names, ["inc", "inc @ 0x10004"]);
    assert!(by.values().all(|w| w.is_some()), "{by:?}");
}

/// A single ambiguous name is tried on the main thread even with -j 3.
/// Two names can be tried concurrently. Each candidate gets a pair of
/// lines before the results, even the rejected candidate for dec (#309).
#[test]
fn ambiguous_symbol_trials_precede_the_results() {
    let dir = dir("resolve");
    let inc = [0x01, 0x30, 0x70, 0x47]; // adds r0, #1; bx lr
    let dec = [0x01, 0x38, 0x70, 0x47]; // subs r0, #1; bx lr
    let candidates = [
        ("inc", inc, "proved"),
        ("inc", inc, "proved"),
        ("inc", inc, "proved"),
        ("dec", inc, "mismatch"),
        ("dec", dec, "proved"),
    ];
    for (count, jobs) in [(1, 3), (3, 1), (3, 3), (5, 1), (5, 3)] {
        let mut symbols = String::new();
        let mut bytes = Vec::new();
        let mut expected = HashMap::new();
        let mut accepted = Vec::new();
        for &(name, code, status) in &candidates[..count] {
            let address = 0x10000 + bytes.len();
            bytes.extend(code);
            symbols.push_str(&format!("{address:x} 4 T {name}\n"));
            if count > 1 {
                expected.insert((name.to_string(), address.to_string()), status);
            }
            if status == "proved" {
                accepted.push(address.to_string());
            }
        }
        let mut source = String::from("unsigned inc(unsigned x) { return x + 1; }\n");
        if count == 5 {
            source.push_str("unsigned dec(unsigned x) { return x - 1; }\n");
        }
        std::fs::write(dir.join("copies.c"), source).unwrap();
        std::fs::write(dir.join("copies.bin"), bytes).unwrap();
        std::fs::write(dir.join("copies.nm"), symbols).unwrap();
        let log = dir.join(format!("{count}-{jobs}.progress"));
        let (out, rounds) = run(
            cverif()
                .current_dir(&dir)
                .args(["--cpu", "cortex-m3", "--base", "0x10000", "--symbols", "copies.nm"])
                .args(["-j", &jobs.to_string(), "copies.bin", "copies.c"]),
            &log,
        );
        let text = std::fs::read_to_string(&log).unwrap();
        let mut lines: Vec<_> = text.lines().map(Line::parse).collect();
        let n = lines.iter().take_while(|l| l.get("phase") == Some("resolve")).count();
        assert_eq!(n, 2 * expected.len(), "{text}");
        let (trials, rest) = lines.split_at_mut(n);
        assert!(rest.iter().all(|l| l.get("phase").is_none()), "{text}");
        for line in trials.iter_mut() {
            if line.event() == "done" {
                assert_eq!(line.get("status"), expected.remove(&line.subject()), "{text}");
                assert_eq!(line.get("cached"), Some("false"), "{text}");
            }
            // Check the remaining fields and worker pairing like ordinary results.
            line.fields.retain(|(key, _)| key != "phase");
        }
        assert!(expected.is_empty(), "{text}");
        let parallel = count == 5 && jobs > 1;
        let by = workers(trials, jobs);
        assert!(by.values().all(|w| w.is_some() == parallel), "{text}");
        assert_eq!(rounds.len(), 1, "{text}");
        let results = workers(&rounds[0], jobs);
        let mut addresses: Vec<_> = results.keys().map(|key| key.1.clone()).collect();
        addresses.sort();
        assert_eq!(addresses, accepted, "{text}");
        assert_eq!(verdicts(&out).len(), results.len(), "{text}");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    }
}

/// In this image the private helper takes x in r0. Its first argument
/// disappeared. With an .isra suffix the verifier tries clone interfaces.
/// With the original name it verifies the caller again, following helper.
fn changed_interface(dir: &Path, symbol: &str) -> Command {
    // adds r0, #1; bx lr / b helper / subs r0, #1; bx lr
    let code = [0x3001u16, 0x4770, 0xe7fc, 0x3801, 0x4770];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    std::fs::write(dir.join("app.bin"), bytes).unwrap();
    std::fs::write(
        dir.join("app.nm"),
        format!("10000 4 t {symbol}\n10004 2 T caller\n10006 4 T dec\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("app.c"),
        "static unsigned helper(unsigned ignore, unsigned x) { (void)ignore; return x + 1; }\n\
         unsigned caller(unsigned x) { return helper(7, x); }\n\
         unsigned dec(unsigned x) { return x - 1; }\n",
    )
    .unwrap();
    let mut c = cverif();
    c.current_dir(dir)
        .args(["--cpu", "cortex-m3", "--base", "0x10000", "--symbols", "app.nm"])
        .args(["-j", "1", "app.bin", "app.c"]);
    c
}

/// With one worker the lines of each attempt are consecutive. The same
/// function can have several attempts at the same address.
fn attempts(log: &Path, phase: &str, name: &str, address: u32) -> Vec<Line> {
    let text = std::fs::read_to_string(log).unwrap();
    let mut lines: Vec<_> = text
        .lines()
        .map(Line::parse)
        .filter(|l| l.get("phase") == Some(phase))
        .collect();
    assert!(!lines.is_empty(), "{text}");
    for pair in lines.chunks_mut(2) {
        for line in &mut *pair {
            line.fields.retain(|(key, _)| key != "phase");
        }
        let by = workers(pair, 1);
        assert_eq!(
            by[&(name.to_string(), address.to_string())].as_deref(),
            Some("cverif-worker-1"),
            "{text}"
        );
    }
    lines
}

#[test]
fn clone_interface_trials_precede_function_results() {
    let dir = dir("clone");
    let log = dir.join("app.progress");
    let (out, rounds) = run(&mut changed_interface(&dir, "helper.isra.0"), &log);
    assert_eq!(verdicts(&out), ["PROVED helper", "PROVED caller", "PROVED dec"]);
    assert_eq!(workers(&rounds[0], 1).len(), 3);
    let trials = attempts(&log, "clone", "helper", 0x10000);
    // All arguments, then dropping x, then dropping ignore.
    assert_eq!(trials.len(), 6, "{trials:?}");
    assert_eq!(trials[1].get("status"), Some("mismatch"));
    assert_ne!(trials[3].get("status"), Some("proved"));
    assert_eq!(trials[5].get("status"), Some("proved"));
    let text = std::fs::read_to_string(log).unwrap();
    assert!(
        text.lines()
            .take(6)
            .all(|l| Line::parse(l).get("phase") == Some("clone")),
        "{text}"
    );
}

/// A successful caller check can settle the caller before its turn
/// in the later queue. Its result still needs both ordinary lines.
#[test]
fn private_caller_check_has_its_own_progress_lines() {
    let dir = dir("caller");
    let log = dir.join("app.progress");
    let (out, rounds) = run(
        changed_interface(&dir, "helper").args(["--constant-time", "helper", "--timeout", "60"]),
        &log,
    );
    assert_eq!(verdicts(&out), ["INCONCLUSIVE helper", "PROVED caller", "PROVED dec"]);
    let results = workers(&rounds[0], 1);
    assert_eq!(results.len(), 3);
    assert_eq!(results[&("caller".into(), 0x10004.to_string())], None);
    let check = attempts(&log, "caller", "caller", 0x10004);
    assert_eq!(check.len(), 2, "{check:?}");
    assert_eq!(check[1].get("status"), Some("proved"));
}

/// A wait before rechecking a caller used to outlast the entire run,
/// costing even dec its turn in the later queue (#267).
#[test]
fn private_caller_check_obeys_the_first_part_deadline() {
    let dir = dir("caller-deadline");
    let log = dir.join("app.progress");
    let (out, rounds) = run(
        changed_interface(&dir, "helper")
            .args(["--constant-time", "helper", "--timeout", "2"])
            .env("CVERIF_TEST_FIRST_PART_MS", "250")
            .env("CVERIF_TEST_ADMIT_WAIT", "caller:2500")
            .env("CVERIF_TEST_ADMIT_WAITS", "1"),
        &log,
    );
    assert_eq!(verdicts(&out), ["INCONCLUSIVE helper", "PROVED caller", "PROVED dec"]);
    let results = workers(&rounds[0], 1);
    assert_eq!(results.len(), 3);
    assert!(results.values().all(Option::is_some));
    let check = attempts(&log, "caller", "caller", 0x10004);
    assert_eq!(check[1].get("status"), Some("bounded"), "{check:?}");
    assert!(check[1].get("detail").unwrap().contains("time limit"), "{check:?}");
}

/// The lines of the report, without the times.
fn verdicts(out: &Output) -> Vec<String> {
    (String::from_utf8_lossy(&out.stdout).lines())
        .map(|l| l.split_whitespace().take(2).collect::<Vec<_>>())
        .filter(|w| {
            matches!(
                w[..],
                ["PROVED" | "BOUNDED" | "MISMATCH" | "INCONCLUSIVE" | "UNSUPPORTED", _]
            )
        })
        .map(|w| w.join(" "))
        .collect()
}

/// A run that cannot start all the worker threads `-j` asks for (the system has no room
/// for their stacks under a limit on the memory of the process; here
/// `CVERIF_TEST_SPAWN_FAIL=n` refuses the `n`-th worker of every pool and those after it,
/// as the system does) goes on with those it could start (issue #241: it ended there,
/// `spawn verification thread: ... Resource temporarily unavailable`).  The results are
/// those of a run with all of them, the workers the log names are the ones started, the
/// first ones, each with one function at a time, and the run says once that it has fewer.
#[test]
fn a_run_goes_on_with_the_workers_it_could_start() {
    let dir = dir("fewer");
    let all = three_functions(&dir).args(["-j", "3"]).output().expect("run cverif");
    assert_eq!(all.status.code(), Some(0), "{}", String::from_utf8_lossy(&all.stderr));
    assert_eq!(verdicts(&all).len(), 3);
    assert!(!String::from_utf8_lossy(&all.stderr).contains("could be started"));
    for started in [1usize, 2] {
        let log = dir.join(format!("fewer-{started}.progress"));
        let mut c = three_functions(&dir);
        c.args(["-j", "3"])
            .env("CVERIF_TEST_SPAWN_FAIL", (started + 1).to_string());
        let (out, rounds) = run(&mut c, &log);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{started} started: {err}");
        assert_eq!(verdicts(&out), verdicts(&all), "{started} started: {err}");
        assert!(
            !err.contains("panicked") && !err.contains("internal error"),
            "{started} started: {err}"
        );
        let said = format!("cverif: warning: only {started} of 3 verification threads could be started");
        assert!(err.contains(&said), "{started} started: {err}");
        assert_eq!(
            err.matches("verification threads could be started").count(),
            1,
            "said once: {err}"
        );
        assert_eq!(rounds.len(), 1, "{started} started");
        // (`workers` checks that each is one of the first `started`, with one function
        // at a time.)
        let by = workers(&rounds[0], started);
        assert_eq!(by.len(), 3, "{started} started: {by:?}");
        assert!(by.values().all(|w| w.is_some()), "{started} started: {by:?}");
        if started == 1 {
            assert!(by.values().all(|w| w.as_deref() == Some("cverif-worker-1")), "{by:?}");
        }
    }
}

/// A hosted program's own `memcpy` and a function that calls it, as a raw image (GCC's
/// `-Os` code for a Cortex-M3: no compiler is needed).  The call is read as the library's
/// function, which the definition is then checked to be: a library contract.
fn own_memcpy(dir: &Path) -> Command {
    // memcpy: push {r4, lr}; subs r3, r0, #1; add r2, r1; 1: cmp r1, r2; bne 2f;
    //         pop {r4, pc}; 2: ldrb r4, [r1], #1; strb r4, [r3, #1]!; b 1b
    // copy4:  movs r2, #4; b.w memcpy
    let code = [
        0x10, 0xb5, 0x43, 0x1e, 0x0a, 0x44, 0x91, 0x42, 0x00, 0xd1, 0x10, 0xbd, 0x11, 0xf8, 0x01, 0x4b, 0x03, 0xf8,
        0x01, 0x4f, 0xf7, 0xe7, 0x04, 0x22, 0xff, 0xf7, 0xf2, 0xbf,
    ];
    std::fs::write(dir.join("own.bin"), code).unwrap();
    std::fs::write(
        dir.join("own.nm"),
        "00010000 00000016 T memcpy\n00010016 00000006 T copy4\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("own.c"),
        "void *memcpy(void *d, const void *s, unsigned n)\n{\n    unsigned char *p = d;\n    \
         const unsigned char *q = s;\n    while (n--)\n        *p++ = *q++;\n    return d;\n}\n\
         void copy4(unsigned char *d, const unsigned char *s) { memcpy(d, s, 4); }\n",
    )
    .unwrap();
    let mut c = cverif();
    c.current_dir(dir)
        .args(["--cpu", "cortex-m3", "--base", "0x10000", "--symbols", "own.nm"])
        .args(["own.bin", "own.c", "-fhosted"]);
    c
}

/// The library contracts are checked on a thread of their own while the functions are
/// verified (with more than one worker).  Where the system has no room for that thread,
/// as it may have none for a worker, the run does not end there: they are checked once the
/// functions are, and the report is the one of a run that got the thread
/// (`CVERIF_TEST_NO_LIBRARY_THREAD` refuses it as the system does).
#[test]
fn the_library_contracts_are_checked_without_a_thread_of_their_own() {
    let dir = dir("library-thread");
    let with = own_memcpy(&dir)
        .args(["-j", "2"])
        .env("CVERIF_TIMING", "1")
        .output()
        .expect("run cverif");
    let err = String::from_utf8_lossy(&with.stderr);
    assert_eq!(with.status.code(), Some(0), "{err}");
    assert_eq!(err.matches(" s  environment: start ").count(), 1, "{err}");
    assert_eq!(verdicts(&with), ["PROVED memcpy", "PROVED copy4"], "{err}");
    let without = own_memcpy(&dir)
        .args(["-j", "2"])
        .env("CVERIF_TEST_NO_LIBRARY_THREAD", "1")
        .env("CVERIF_TIMING", "1")
        .output()
        .expect("run cverif");
    let err = String::from_utf8_lossy(&without.stderr);
    assert_eq!(without.status.code(), Some(0), "{err}");
    assert_eq!(err.matches(" s  environment: start ").count(), 1, "{err}");
    assert!(!err.contains("panicked") && !err.contains("internal error"), "{err}");
    assert_eq!(verdicts(&without), verdicts(&with), "{err}");
    // (All that the report says but the times: what each result rests on too.)
    let said = |o: &Output| -> Vec<String> {
        (String::from_utf8_lossy(&o.stdout).lines())
            .map(|l| l.split(" ms").last().unwrap_or(l).to_string())
            .collect()
    };
    assert_eq!(said(&without), said(&with));
}

/// The sources are read on threads of their own, several units at once.  Where the system
/// refuses those threads, as it may a worker's, the run does not end there: the thread that
/// asked reads the units itself, and the report is the one of a run that got the threads
/// (`CVERIF_TEST_NO_READER_THREAD` refuses them as the system does).
#[test]
fn the_sources_are_read_without_a_thread_for_it() {
    let dir = dir("reader-thread");
    // (Two units: the second holds one of the three functions.)
    let split = |c: &mut Command| {
        std::fs::write(
            dir.join("three.c"),
            "unsigned inc(unsigned x) { return x + 1; }\nunsigned dec(unsigned x) { return x - 1; }\n",
        )
        .unwrap();
        std::fs::write(dir.join("twice.c"), "unsigned twice(unsigned x) { return x << 1; }\n").unwrap();
        c.args(["twice.c", "-j", "2"]);
    };
    let mut with = three_functions(&dir);
    split(&mut with);
    let with = with.output().expect("run cverif");
    let err = String::from_utf8_lossy(&with.stderr);
    assert_eq!(with.status.code(), Some(0), "{err}");
    assert_eq!(verdicts(&with), ["PROVED inc", "PROVED dec", "PROVED twice"], "{err}");
    let mut without = three_functions(&dir);
    split(&mut without);
    let without = without
        .env("CVERIF_TEST_NO_READER_THREAD", "1")
        .output()
        .expect("run cverif");
    let err = String::from_utf8_lossy(&without.stderr);
    assert_eq!(without.status.code(), Some(0), "{err}");
    assert!(!err.contains("panicked") && !err.contains("internal error"), "{err}");
    assert_eq!(verdicts(&without), verdicts(&with), "{err}");
}

/// A run that can start no worker thread at all has nothing to verify with: it says so,
/// writes no report, and ends with the status of a run that could not be made.  That is
/// no defect of the verifier, and is not reported as one: no panic, no internal error.
#[test]
fn a_run_that_can_start_no_worker_says_so_and_ends() {
    let dir = dir("none");
    let log = dir.join("none.progress");
    let out = three_functions(&dir)
        .args(["-j", "3", "--progress"])
        .arg(&log)
        .env("CVERIF_TEST_SPAWN_FAIL", "1")
        .output()
        .expect("run cverif");
    let (text, err) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(out.status.code(), Some(2), "{text}\n{err}");
    assert!(err.contains("cverif: no verification thread could be started"), "{err}");
    assert!(
        !err.contains("panicked") && !err.contains("internal error") && !err.contains("RUST_BACKTRACE"),
        "{err}"
    );
    assert!(
        verdicts(&out).is_empty() && !text.contains("functions:"),
        "no report: {text}"
    );
    // (No function was verified: the log has no result, and no `end`.)
    let logged = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(!logged.contains("\"done\"") && !logged.contains("\"end\""), "{logged}");
}

/// The same where it is the thread of the run itself that cannot be started (its stack
/// is the largest: `CVERIF_TEST_SPAWN_FAIL=0` refuses it): the run says so and ends,
/// with no panic.
#[test]
fn a_run_that_cannot_start_its_own_thread_says_so_and_ends() {
    let dir = dir("main");
    let out = three_functions(&dir)
        .args(["-j", "3"])
        .env("CVERIF_TEST_SPAWN_FAIL", "0")
        .output()
        .expect("run cverif");
    let (text, err) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(out.status.code(), Some(2), "{text}\n{err}");
    assert!(
        err.contains("cverif: the thread of the run could not be started"),
        "{err}"
    );
    assert!(
        !err.contains("panicked") && !err.contains("internal error") && !err.contains("RUST_BACKTRACE"),
        "{err}"
    );
    assert!(
        verdicts(&out).is_empty() && !text.contains("functions:"),
        "no report: {text}"
    );
}

/// A routine of an assembly file is a result of the report like the functions of the C
/// sources, and has its two lines like them, before the `end` of its round (issue #237: it
/// had none, so the log of this run had two `done` lines for three results).  It is
/// compared with its text by the thread that runs the workers: the lines name none.
#[test]
fn a_routine_of_an_assembly_file_has_its_lines() {
    let dir = dir("assembly");
    let mut c = three_functions(&dir);
    // (`twice` is no longer a function of the C source: the assembly file has it.)
    std::fs::write(
        dir.join("three.c"),
        "unsigned inc(unsigned x) { return x + 1; }\n\
         unsigned dec(unsigned x) { return x - 1; }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("twice.s"),
        "        .syntax unified\n        .thumb\n        .global twice\n        .thumb_func\n\
         twice:\n        lsls    r0, r0, #1\n        bx      lr\n",
    )
    .unwrap();
    c.args(["twice.s", "-j", "2"]);
    let (out, rounds) = run(&mut c, &dir.join("three.progress"));
    let text = String::from_utf8_lossy(&out.stdout);
    let results: Vec<&str> = text.lines().filter(|l| l.starts_with("PROVED")).collect();
    assert_eq!(results.len(), 3, "{text}");
    assert!(
        results[2].contains(" twice ") && results[2].contains("(assembly:"),
        "{text}"
    );
    assert_eq!(rounds.len(), 1);
    let by = workers(&rounds[0], 2);
    let mut named: Vec<(&str, bool)> = by.iter().map(|(f, w)| (f.0.as_str(), w.is_some())).collect();
    named.sort();
    assert_eq!(named, [("dec", true), ("inc", true), ("twice", false)]);
    let done = rounds[0].iter().rfind(|l| l.event() == "done").unwrap();
    assert_eq!(
        done.subject(),
        ("twice".to_string(), 0x10008.to_string()),
        "{}",
        done.text
    );
    assert_eq!(done.get("status"), Some("proved"), "{}", done.text);
}
