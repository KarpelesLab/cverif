//! The scheduling of the checks of constant time (issue #267).
//!
//! The functions that constant-time functions give secrets to are checked in rounds once
//! the functions are verified: each round is given what the checks before it found, and
//! makes every check that this changes.  A round ended with its slowest check, and the
//! checks of the next rounds waited for it, most of which do not depend on it.
//!
//! * each check has its two lines in the progress log, with its round and the thread that
//!   makes it, and each round a line as it starts;
//! * a check is made ahead of its round, while a slow check of an earlier round is in
//!   progress, where what it will be given can be told from the results so far.  The order
//!   of the lines of the log shows it, on an input where one check is held until nothing
//!   more can be made ahead of it (`CVERIF_CT_HOLD`): no clock is read;
//! * the report is the same, text for text, with any number of threads, with and without
//!   the checks made ahead, and whichever check is the slow one;
//! * a check made ahead for less than its round comes to give it (the slow check found
//!   that its function is given more secrets) is not taken: the violation that only those
//!   secrets show is reported;
//! * a violation three calls below the marked function, which takes four rounds, is
//!   reported with the same text however the checks were scheduled;
//! * past the end of the time of the checks nothing is taken that the rounds did not get
//!   to: a function whose check was made ahead is reported as not checked, as it is where
//!   nothing is made ahead.
//!
//! The corpus is `tests/corpus/ct_rounds/chains.c`.  The tests skip themselves without
//! `arm-none-eabi-gcc`.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The hooks of the rounds: none is taken from the environment of the tests.
const HOOKS: [&str; 7] = [
    "CVERIF_CT_AHEAD",
    "CVERIF_CT_HOLD",
    "CVERIF_CT_CUT_AFTER",
    "CVERIF_CT_SHARE_MS",
    "CVERIF_CT_GIVE_UP",
    "CVERIF_TIMING",
    "CVERIF_TEST_SPAWN_FAIL",
];

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn dir(tag: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct_rounds").join(tag);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn source() -> PathBuf {
    root().join("tests/corpus/ct_rounds/chains.c")
}

/// The corpus built for a Cortex-M3 (`leaks`: with `JOIN_LEAKS`), or None (the test skips)
/// without the GNU ARM tools.
fn build(dir: &Path, leaks: bool) -> Option<PathBuf> {
    let obj = dir.join(if leaks { "chains-leaks.o" } else { "chains.o" });
    let mut cc = Command::new("arm-none-eabi-gcc");
    cc.args(["-mcpu=cortex-m3", "-mthumb", "-Os", "-ffreestanding"])
        .args(["-Wall", "-Wextra", "-Werror", "-c", "-I"])
        .arg(root().join("include"));
    if leaks {
        cc.arg("-DJOIN_LEAKS");
    }
    toolchain::compile_or_skip(cc.arg(source()).arg("-o").arg(&obj), "arm-none-eabi-gcc")?;
    Some(obj)
}

/// One line of the progress log: its fields in the order written (a string without its
/// quotes).
#[derive(Debug)]
struct Line {
    text: String,
    fields: Vec<(String, String)>,
}

impl Line {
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

    fn is(&self, key: &str, value: &str) -> bool {
        self.get(key) == Some(value)
    }

    fn keys(&self) -> Vec<&str> {
        self.fields.iter().map(|f| f.0.as_str()).collect()
    }

    /// Whether this is the line `event` of a check of `name` (`ahead`: one made ahead of
    /// its round).
    fn of(&self, event: &str, name: &str, ahead: bool) -> bool {
        self.is("event", event)
            && self.is("name", name)
            && self.is("phase", "ct")
            && self.get("ahead").is_some() == ahead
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

/// A run of cverif on the corpus.
struct Run {
    /// The report, but for the time each function took.
    report: String,
    /// The lines of the progress log about the checks of constant time, for each placement
    /// of the object (a relocatable object is verified in two).
    checks: Vec<Vec<Line>>,
    /// Ordinary function starts before the first round, per placement.
    initial: Vec<usize>,
}

impl Run {
    /// The report line of function `name`.
    fn line(&self, name: &str) -> &str {
        (self.report.lines())
            .find(|l| l.split_whitespace().nth(1) == Some(name))
            .unwrap_or_else(|| panic!("no line for {name} in\n{}", self.report))
    }
}

/// The report without what depends on the clock: the time of each function.
fn timeless(report: &str) -> String {
    let mut out = String::new();
    for line in report.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        match words.iter().position(|w| *w == "ms") {
            Some(at) if at > 0 && words[at - 1].bytes().all(|b| b.is_ascii_digit()) => {
                let mut words = words.clone();
                words[at - 1] = "-";
                // (The column is padded to the width of the number.)
                let line = words.join(" ");
                out.push_str(&line.split_whitespace().collect::<Vec<_>>().join(" "));
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

fn run(obj: &Path, leaks: bool, jobs: usize, args: &[&str], hooks: &[(&str, &str)]) -> Run {
    let log = obj.with_extension(format!("{}.progress", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let mut c = Command::new(env!("CARGO_BIN_EXE_cverif"));
    c.arg(obj).arg(source()).arg("-I").arg(root().join("include"));
    c.args(["--cpu", "cortex-m3", "-j", &jobs.to_string()]);
    if !args.contains(&"--memory-limit") {
        c.args(["--memory-limit", "0"]);
    }
    c.arg("--progress").arg(&log).args(args);
    if leaks {
        c.args(["-D", "JOIN_LEAKS"]);
    }
    for hook in HOOKS {
        c.env_remove(hook);
    }
    for (hook, value) in hooks {
        assert!(HOOKS.contains(hook), "{hook}");
        c.env(hook, value);
    }
    let out = c.output().expect("run cverif");
    let (text, err) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    // (1: a violation of the corpus was found; 0: the checks did not get to one.)
    assert!(matches!(out.status.code(), Some(0 | 1)), "{c:?}\n{text}\n{err}");
    let written = std::fs::read_to_string(&log).unwrap_or_else(|e| panic!("{}: {e}", log.display()));
    let _ = std::fs::remove_file(&log);
    let mut checks = vec![Vec::new()];
    let mut initial = vec![0];
    let mut ordinary = HashMap::new();
    let mut previous = 0;
    for line in written.lines().map(Line::parse) {
        if line.is("event", "end") {
            // The worker and the callee checks can finish together.
            // Each of the 16 functions still gets one ordinary pair.
            assert_eq!(ordinary.len(), 16, "{written}");
            assert!(ordinary.values().all(|v| *v == (1, 1)), "{written}");
            ordinary.clear();
            checks.push(Vec::new());
            initial.push(0);
        } else {
            let elapsed = line
                .get("elapsed_ms")
                .and_then(|n| n.parse::<u64>().ok())
                .expect("elapsed_ms");
            assert!(
                elapsed >= previous,
                "elapsed_ms went backwards from {previous}: {}",
                line.text
            );
            previous = elapsed;
            if line.is("phase", "ct") {
                checks.last_mut().unwrap().push(line);
            } else if line.get("phase").is_none() {
                let pair = ordinary.entry(line.get("name").unwrap().to_owned()).or_insert((0, 0));
                if line.is("event", "start") {
                    pair.0 += 1;
                    if checks.last().unwrap().is_empty() {
                        *initial.last_mut().unwrap() += 1;
                    }
                } else if line.is("event", "done") {
                    pair.1 += 1;
                }
            }
        }
    }
    assert!(checks.pop().is_some_and(|rest| rest.is_empty()), "no end: {written}");
    initial.pop();
    Run {
        report: timeless(&text),
        checks,
        initial,
    }
}

/// The verdicts of the corpus, by function: what every run of it reports.
fn verdicts(leaks: bool) -> Vec<(&'static str, &'static str)> {
    let join = if leaks { "CT-VIOLATION" } else { "PROVED" };
    vec![
        ("a_index", "CT-VIOLATION"),
        ("a_third", "CT-VIOLATION"),
        ("a_second", "CT-VIOLATION"),
        ("a_first", "CT-VIOLATION"),
        ("leak_deep", "CT-VIOLATION"),
        ("b_third", "PROVED"),
        ("b_second", "PROVED"),
        ("b_first", "PROVED"),
        ("ct_deep", "PROVED"),
        // (A function is checked for all that its callers give it together, and one that
        // is not constant time for that is a violation of each caller that gives it
        // secrets: also of the one whose own secret it is constant time for.)
        ("c_join", join),
        ("c_first", join),
        ("ct_join", join),
        ("s_after", "PROVED"),
        ("h_slow", join),
        ("ct_slow", join),
    ]
}

/// The lines of the checks of one placement are well formed: the fields of each, in their
/// order; every check that starts ends, on the thread that started it, which makes one
/// check at a time and is one of at most `jobs` of its kind; every round has its line
/// before those of its checks.  How many checks each function had, by whether they were
/// made ahead.
fn well_formed(lines: &[Line], jobs: usize) -> BTreeMap<(String, bool), usize> {
    let mut at: HashMap<&str, &Line> = HashMap::new();
    let mut made = BTreeMap::new();
    let mut round = 0;
    for line in lines {
        let ahead = line.get("ahead").is_some();
        let number = |key: &str| -> usize {
            (line.get(key).and_then(|v| v.parse().ok())).unwrap_or_else(|| panic!("no {key}: {}", line.text))
        };
        match line.get("event").unwrap() {
            "round" => {
                assert_eq!(
                    line.keys(),
                    ["event", "phase", "round", "checks", "expected_ms", "elapsed_ms"],
                    "{}",
                    line.text
                );
                // (The rounds are numbered from one, again where they are made again from
                // the start.)
                assert!(number("round") == round + 1 || number("round") == 1, "{}", line.text);
                round = number("round");
                assert!(number("checks") > 0, "{}", line.text);
                number("expected_ms");
            }
            "start" => {
                let mut keys = vec!["event", "name", "address", "phase", "round"];
                keys.extend(ahead.then_some("ahead"));
                keys.extend(["elapsed_ms", "worker"]);
                assert_eq!(line.keys(), keys, "{}", line.text);
                let worker = line.get("worker").unwrap();
                assert!(
                    at.insert(worker, line).is_none(),
                    "{worker} has two checks: {}",
                    line.text
                );
            }
            "done" => {
                let mut keys = vec!["event", "name", "address", "status", "detail", "work", "ms", "cached"];
                keys.extend(["phase", "round"]);
                keys.extend(ahead.then_some("ahead"));
                keys.push("held");
                if line.get("wait_ms").is_some() {
                    assert!(number("wait_ms") > 0);
                    keys.push("wait_ms");
                }
                keys.extend(["elapsed_ms", "worker"]);
                assert_eq!(line.keys(), keys, "{}", line.text);
                let worker = line.get("worker").unwrap();
                let start = at
                    .remove(worker)
                    .unwrap_or_else(|| panic!("ends unstarted: {}", line.text));
                for key in ["name", "address", "round", "ahead"] {
                    assert_eq!(start.get(key), line.get(key), "{}\n{}", start.text, line.text);
                }
                let name = line.get("name").unwrap().to_string();
                *made.entry((name, ahead)).or_default() += 1;
                // (Only a check made ahead is ever stopped.)
                assert!(ahead || !line.is("status", "dropped"), "{}", line.text);
            }
            other => panic!("{other}: {}", line.text),
        }
        if let Some(worker) = line.get("worker") {
            let kind = if ahead { "cverif-ahead-" } else { "cverif-worker-" };
            let n = worker.strip_prefix(kind).and_then(|n| n.parse::<usize>().ok());
            assert!(n.is_some_and(|n| (1..=jobs).contains(&n)), "{}", line.text);
            // (A check of a round is in the round that was last said to start.)
            assert!(ahead || number("round") == round, "{}", line.text);
        }
    }
    assert!(at.is_empty(), "checks that do not end: {at:?}");
    made
}

#[test]
fn rounds_and_workers_sample_the_memory_budget() {
    let dir = dir("memory-slots");
    let Some(obj) = build(&dir, false) else { return };
    let r = run(&obj, false, 12, &["--memory-limit", "256M"], &[]);
    for lines in &r.checks {
        assert!(lines.iter().any(|line| line.is("event", "round")));
        assert!(lines.iter().any(|line| line.is("event", "start")));
        for line in lines {
            if line.is("event", "done") {
                assert!(line.get("memory_slots").is_none(), "{}", line.text);
            } else {
                let slots: usize = line.get("memory_slots").unwrap().parse().unwrap();
                assert!((1..=8).contains(&slots), "{}", line.text);
            }
        }
    }
}

/// A caller and callee leave one of three initial slots free. Start the
/// largest independent function there and leave the smaller ones for later.
#[test]
fn a_short_initial_queue_takes_only_the_largest_independent_jobs_it_can_fit() {
    let dir = dir("short-initial");
    let src = dir.join("add.c");
    let obj = dir.join("add.o");
    std::fs::write(
        &src,
        r#"
        unsigned small(unsigned x) { return x + 1; }
        unsigned plus(unsigned x) { return x + 3; }
        unsigned large(unsigned x) { x += 4; x *= 7; x += 5; x *= 3; return x + 6; }
        unsigned caller(unsigned x) { return plus(x); }
        unsigned last(unsigned x) { return x + 2; }
    "#,
    )
    .unwrap();
    let mut cc = Command::new("arm-none-eabi-gcc");
    cc.args(["-mcpu=cortex-m3", "-mthumb", "-O0", "-ffreestanding", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&obj);
    if toolchain::compile_or_skip(&mut cc, "arm-none-eabi-gcc").is_none() {
        return;
    }

    let verify = |jobs: &str, one_worker: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
        for hook in HOOKS {
            cmd.env_remove(hook);
        }
        // A single worker keeps ordinary jobs from racing the first round.
        if one_worker {
            cmd.env("CVERIF_TEST_SPAWN_FAIL", "2");
        }
        let out = cmd
            .arg(&obj)
            .arg(&src)
            .args(["--cpu", "cortex-m3", "--constant-time", "caller:x", "-j", jobs])
            .args(["--progress", "-", "--memory-limit", "0"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{text}\n{log}");
        let mut initial = Vec::new();
        for line in log.lines().filter(|l| l.starts_with('{')).map(Line::parse) {
            if line.is("event", "round") {
                initial.sort();
                return (timeless(&text), initial);
            }
            if line.is("event", "start") && line.get("phase").is_none() {
                initial.push(line.get("name").unwrap().to_owned());
            }
        }
        panic!("no round in {log}");
    };
    let (serial, all) = verify("1", false);
    assert_eq!(all, ["caller", "large", "last", "plus", "small"]);
    let (split, initial) = verify("3", true);
    assert_eq!(initial, ["caller", "large", "plus"]);
    assert_eq!(split, serial);
    assert_eq!(verify("3", false).0, serial);
}

#[test]
fn independent_functions_can_overlap_rounds_without_a_run_deadline() {
    let dir = dir("no-deadline");
    let Some(obj) = build(&dir, false) else { return };
    let plain = run(&obj, false, 1, &[], &[]);
    assert_eq!(plain.initial, [16, 16]);
    // Leave only one worker in the shared pool so an ordinary job
    // cannot race the first round's progress event. All 15 functions
    // in the chains run first. Only the unrelated leaf can wait.
    for (jobs, starts) in [(2, 15), (4, 15), (16, 16)] {
        let r = run(&obj, false, jobs, &[], &[("CVERIF_TEST_SPAWN_FAIL", "2")]);
        assert_eq!(r.initial, [starts, starts], "-j {jobs}");
        assert_eq!(r.report, plain.report, "-j {jobs}");
    }
    // Even with 16 requested workers, 15 jobs fill all the slots
    // available under this limit. The leaf can wait for the rounds.
    let r = run(
        &obj,
        false,
        16,
        &["--memory-limit", "2G"],
        &[("CVERIF_TEST_SPAWN_FAIL", "2")],
    );
    assert_eq!(r.initial, [15, 15]);
    assert_eq!(r.report, plain.report);
}

/// Every check has its two lines, on the thread that makes it, and every round its line.
/// Without the checks made ahead the lines are those of the rounds as they are made: each
/// check once in its round, and no line says `ahead`.
#[test]
fn every_check_has_its_two_lines() {
    let dir = dir("lines");
    let Some(obj) = build(&dir, false) else { return };
    for (jobs, hooks) in [
        (1, &[][..]),
        (3, &[]),
        (3, &[("CVERIF_CT_AHEAD", "0")]),
        (3, &[("CVERIF_CT_HOLD", "h_slow")]),
    ] {
        let r = run(&obj, false, jobs, &[], hooks);
        assert_eq!(r.checks.len(), 2, "{hooks:?}");
        for lines in &r.checks {
            let made = well_formed(lines, jobs);
            let checks = |name: &str, ahead: bool| made.get(&(name.to_string(), ahead)).copied().unwrap_or(0);
            // Every function given secrets is checked, the marked ones are checked again.
            for (name, _) in verdicts(false) {
                let all = checks(name, false) + checks(name, true);
                assert!(all >= 1 || name == "leak_deep", "{name} -j {jobs} {hooks:?}: {made:?}");
            }
            if jobs == 1 || hooks == [("CVERIF_CT_AHEAD", "0")] {
                assert!(made.keys().all(|k| !k.1), "-j {jobs} {hooks:?}: {made:?}");
            }
            if hooks == [("CVERIF_CT_AHEAD", "0")] {
                // (The rounds as `chains.c` describes them: a chain is checked one helper
                // a round, and what a helper's check finds, one caller a round.)
                let rounds_of = |name: &str| -> Vec<&str> {
                    (lines.iter().filter(|l| l.of("start", name, false)))
                        .map(|l| l.get("round").unwrap())
                        .collect()
                };
                assert_eq!(rounds_of("a_first"), ["1"]);
                assert_eq!(rounds_of("a_second"), ["2"]);
                assert_eq!(rounds_of("a_third"), ["3"]);
                assert_eq!(rounds_of("a_index"), ["4"]);
                assert_eq!(rounds_of("h_slow"), ["1", "3"]);
                assert_eq!(rounds_of("c_join"), ["2", "4"]);
                assert_eq!(rounds_of("ct_deep"), ["6"]);
            }
        }
    }
}

/// The check of `h_slow` is of the first round, and held: it ends when nothing more can be
/// made ahead of it.  The checks of the two chains that do not depend on it are made
/// meanwhile, down to the table index of the fourth round and up to the marked function of
/// the sixth, and no round makes them again; the helper that `h_slow` gives a further
/// secret is checked for it by its round, once `h_slow` is checked.
#[test]
fn checks_are_made_while_a_slow_check_of_an_earlier_round_is_in_progress() {
    let dir = dir("overlap");
    let Some(obj) = build(&dir, false) else { return };
    // Under a deadline, other workers also take ordinary functions.
    for (jobs, args) in [(2, &[][..]), (4, &[]), (4, &["--timeout", "3600"])] {
        let r = run(&obj, false, jobs, args, &[("CVERIF_CT_HOLD", "h_slow")]);
        for lines in &r.checks {
            well_formed(lines, jobs);
            let text = || lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
            let find = |event: &str, name: &str, ahead: bool| -> usize {
                (lines.iter().position(|l| l.of(event, name, ahead)))
                    .unwrap_or_else(|| panic!("-j {jobs}: no {event} of {name} (ahead: {ahead}) in\n{}", text()))
            };
            let (start, end) = (find("start", "h_slow", false), find("done", "h_slow", false));
            assert!(
                lines[start].is("round", "1") && lines[end].is("round", "1"),
                "{}",
                text()
            );
            // Made ahead, while the check of the first round is in progress, each for the
            // round the rounds come to make it in.
            for (name, round) in [
                ("a_second", "2"),
                ("b_second", "2"),
                ("a_third", "3"),
                ("b_third", "3"),
                ("a_index", "4"),
                ("b_first", "5"),
                ("ct_deep", "6"),
            ] {
                // (To its end: a check that was started for what the rounds were first
                // expected to give it, and stopped, is not it.)
                let whole = |l: &&Line| l.of("done", name, true) && l.is("round", round) && !l.is("status", "dropped");
                let to = (start..end)
                    .find(|&at| whole(&&lines[at]))
                    .unwrap_or_else(|| panic!("-j {jobs}: {name} is not made ahead for round {round}:\n{}", text()));
                // (Its `start` line: the last one of its thread before that.)
                let from = (0..to)
                    .rev()
                    .find(|&at| lines[at].is("event", "start") && lines[at].get("worker") == lines[to].get("worker"));
                assert!(from.is_some_and(|from| start < from), "-j {jobs}, {name}:\n{}", text());
                // ... and its round does not make it again.
                let again = |l: &Line| l.of("start", name, false) && l.is("round", round);
                assert!(!lines.iter().any(again), "-j {jobs}, {name}:\n{}", text());
            }
            let found = lines
                .iter()
                .find(|l| l.of("done", "a_index", true) && !l.is("status", "dropped"));
            assert!(
                found.is_some_and(|l| l.is("status", "ct-violation")),
                "-j {jobs}:\n{}",
                text()
            );
            // What depends on the slow check is made after it: the helper it gives its
            // secret, and the one that it gives a secret beside what another caller gives
            // it (checked ahead for that caller alone, which is not the check its round
            // asks for).  (By their round, or for it as soon as the slow check has ended.)
            let starts = |name: &str| -> Vec<usize> {
                let of = |l: &Line| l.is("event", "start") && l.is("name", name) && l.is("round", "2");
                (0..lines.len()).filter(|&i| of(&lines[i])).collect()
            };
            assert!(starts("s_after").iter().all(|&at| end < at), "-j {jobs}:\n{}", text());
            for name in ["s_after", "c_join"] {
                assert!(
                    starts(name).iter().any(|&at| end < at),
                    "-j {jobs}, {name}:\n{}",
                    text()
                );
            }
            let alone = |l: &Line| l.of("done", "c_join", true) && l.is("status", "proved");
            assert!(lines[start..end].iter().any(alone), "-j {jobs}:\n{}", text());
        }
    }
}

/// The report is the same with one thread, two and eight, with the checks made ahead and
/// without, and with the slow check held or not: every line of it, the verdicts as the
/// corpus says.  So is the violation three calls below `leak_deep`, which is known in the
/// fourth round only, and named by every function on the way up.
#[test]
fn the_report_does_not_depend_on_the_threads_or_on_what_is_made_ahead() {
    let dir = dir("report");
    for leaks in [false, true] {
        let Some(obj) = build(&dir, leaks) else { return };
        // (Every round makes its own checks, on one thread: the rounds as they were.)
        let plain = run(&obj, leaks, 1, &[], &[("CVERIF_CT_AHEAD", "0")]);
        for (name, verdict) in verdicts(leaks) {
            assert!(plain.line(name).starts_with(verdict), "{name}: {}", plain.report);
        }
        let index = "the address of a 1-byte load depends on secrets at";
        let deep = plain.line("leak_deep");
        for callee in ["a_first", "a_second", "a_third", "a_index"] {
            let gives = format!("gives secrets to {callee}, which is not constant time");
            assert!(deep.contains(&gives) && deep.contains(index), "{deep}");
        }
        assert!(plain.line("a_index").contains(index) && plain.line("a_index").contains("<a_index+"));
        for jobs in [1, 2, 8] {
            for hooks in [
                &[][..],
                &[("CVERIF_CT_AHEAD", "0")],
                &[("CVERIF_CT_HOLD", "h_slow")],
                &[("CVERIF_CT_HOLD", "a_first")],
                &[("CVERIF_CT_HOLD", "c_first")],
            ] {
                let r = run(&obj, leaks, jobs, &[], hooks);
                assert_eq!(r.report, plain.report, "leaks: {leaks}, -j {jobs}, {hooks:?}");
            }
        }
        // A deadline that is not reached changes how the run goes about its functions (the
        // marked ones and their checks first), and nothing of what it reports of them.
        let whole = run(&obj, leaks, 1, &["--timeout", "3600"], &[("CVERIF_CT_AHEAD", "0")]);
        for jobs in [2, 8] {
            for hooks in [&[][..], &[("CVERIF_CT_HOLD", "h_slow")]] {
                let r = run(&obj, leaks, jobs, &["--timeout", "3600"], hooks);
                assert_eq!(
                    r.report, whole.report,
                    "leaks: {leaks}, -j {jobs}, {hooks:?}, --timeout"
                );
            }
        }
    }
}

/// With `JOIN_LEAKS`, `c_join` is not constant time for a secret in its second parameter,
/// and only `h_slow` gives it one: its other caller gives it a secret in the first.  While
/// the check of `h_slow` is held, `c_join` is checked ahead for what that other caller
/// gives it, and found constant time.  That is not the check its round asks for once
/// `h_slow` is checked: the round makes its own, and the violation is reported, with the
/// text it has where nothing is made ahead, up to the marked function that causes it.
#[test]
fn a_check_made_ahead_for_fewer_secrets_than_its_round_gives_it_is_not_taken() {
    let dir = dir("fewer");
    let Some(obj) = build(&dir, true) else { return };
    let plain = run(&obj, true, 1, &[], &[("CVERIF_CT_AHEAD", "0")]);
    assert!(plain.line("c_join").starts_with("CT-VIOLATION"), "{}", plain.report);
    assert!(plain.line("c_join").contains("with secret b ="), "{}", plain.report);
    assert!(plain.line("ct_slow").starts_with("CT-VIOLATION"), "{}", plain.report);
    assert!(plain.line("ct_join").starts_with("CT-VIOLATION"), "{}", plain.report);
    for jobs in [2, 4] {
        let r = run(&obj, true, jobs, &[], &[("CVERIF_CT_HOLD", "h_slow")]);
        assert_eq!(r.report, plain.report, "-j {jobs}");
        for lines in &r.checks {
            well_formed(lines, jobs);
            let text = || lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
            let position = |event: &str, name: &str, ahead: bool| {
                (lines.iter().position(|l| l.of(event, name, ahead)))
                    .unwrap_or_else(|| panic!("-j {jobs}: no {event} of {name} (ahead: {ahead}) in\n{}", text()))
            };
            // Checked ahead, and constant time for the secret it was checked for ...
            let held = position("done", "h_slow", false);
            let alone = |l: &Line| l.of("done", "c_join", true) && l.is("status", "proved");
            assert!(lines[..held].iter().any(alone), "-j {jobs}:\n{}", text());
            // ... and checked for what its round gives it, which is more, once that is
            // known.
            let of = |l: &Line| l.is("event", "done") && l.is("name", "c_join") && l.is("phase", "ct");
            let whole = |l: &&Line| of(l) && !l.is("status", "dropped");
            let own = (lines[held..].iter().find(whole))
                .unwrap_or_else(|| panic!("-j {jobs}: no check of c_join after that of h_slow in\n{}", text()));
            assert!(own.is("status", "ct-violation"), "{}", own.text);
            assert!(
                !lines[..held].iter().any(|l| of(l) && l.is("status", "ct-violation")),
                "{}",
                text()
            );
        }
    }
}

/// Past the end of the time of the checks, nothing is taken of what was made ahead: the
/// rounds that did not get their time made no check, and what the report says of the
/// functions they would have checked is what it says where nothing is made ahead, a
/// function that is not checked.  Here the time ends after a number of rounds
/// (`CVERIF_CT_CUT_AFTER`, what a deadline does without a clock), and the checks of all
/// the rounds were made ahead of the first one, the table index of the fourth among them.
#[test]
fn what_was_made_ahead_is_not_taken_past_the_end_of_the_time() {
    let dir = dir("cut");
    let Some(obj) = build(&dir, false) else { return };
    let whole = run(&obj, false, 1, &[], &[("CVERIF_CT_AHEAD", "0")]);
    for rounds in ["1", "2", "3", "4", "6"] {
        let cut = [("CVERIF_CT_CUT_AFTER", rounds), ("CVERIF_CT_AHEAD", "0")];
        let plain = run(&obj, false, 1, &[], &cut);
        for jobs in [2, 4] {
            let cut = [("CVERIF_CT_CUT_AFTER", rounds), ("CVERIF_CT_HOLD", "h_slow")];
            let r = run(&obj, false, jobs, &[], &cut);
            assert_eq!(r.report, plain.report, "after {rounds} rounds, -j {jobs}");
            for lines in &r.checks {
                well_formed(lines, jobs);
                // (Made ahead all the same: the violation was found, and is not reported
                // by rounds that did not come to it.)
                let found = |l: &Line| l.of("done", "a_index", true) && l.is("status", "ct-violation");
                assert!(lines.iter().any(found), "after {rounds} rounds, -j {jobs}");
            }
        }
        // What the rounds did not come to is not claimed: no function that the whole run
        // finds a violation in is reported constant time.
        for (name, verdict) in verdicts(false) {
            let line = plain.line(name);
            if verdict == "CT-VIOLATION" {
                assert!(
                    !line.contains("[constant time"),
                    "after {rounds} rounds, {name}: {line}"
                );
            }
            if rounds == "6" {
                assert_eq!(line, whole.line(name), "{name}");
            } else if rounds < "4" && name == "a_index" {
                // (Its check is of the fourth round.  The third found that it is given a
                // secret: it is then a function that was not checked, though its check
                // was made ahead and found the violation.  Before that no round gave it
                // a secret, and nothing is said of its time.)
                match rounds {
                    "3" => assert!(
                        line.starts_with("INCONCLUSIVE") && line.contains("constant time not checked"),
                        "{line}"
                    ),
                    _ => assert!(line.starts_with("PROVED"), "after {rounds} rounds: {line}"),
                }
            } else if rounds < "4" && name == "leak_deep" {
                assert!(
                    line.starts_with("INCONCLUSIVE") && line.contains("constant time not"),
                    "{rounds}: {line}"
                );
            }
        }
    }
}
