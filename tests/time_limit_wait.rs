//! The time limit of a function counts the function's own work (`--time-limit`, issue #237).
//!
//! In whole-image runs, functions that are verified in seconds on their own ended `time
//! limit; 0 paths proved; induction not-attempted: time limit reached first`, with a limit
//! of half an hour and a run that ended long before its deadline.  What took their limit
//! was not their work:
//!
//! * the wait before a function is let start under a limit on the run's memory, and the
//!   turn it was given up in and the wait for its second one;
//! * under `--timeout`, a share of the time left that was a small part of the limit, cut
//!   to an eighth of that again once a check had been cut short, and reported as `time
//!   limit` like the limit itself.
//!
//! So here,
//!
//! * a function that waits longer than its whole limit before it starts is verified, and a
//!   difference in it is still found;
//! * one whose own work uses up its limit is still `time limit`, is not proved, and is not
//!   kept in the cache, whatever it waited;
//! * one that waits until the deadline of the run was not started, and says so;
//! * a function that its share of the run cut short is verified once more when its queue
//!   is over, with what the run has left, and a difference in it is still found; one that
//!   then uses up its own limit is `time limit`, and is not tried a third time;
//! * a constant-time check that its share of the run cut short before any path is made
//!   again with the function's own limit once nothing else is left to settle, and the
//!   violation it finds is reported; where the run has no time for that, the result names
//!   the share, and no line reads as if the check had been made;
//! * a marked function that never ran names the functions it calls: they were not checked
//!   for the secrets it gives them;
//! * one that waited through the first part of the run and is verified with the other
//!   functions has the checks of its callees made after those, and its real result;
//! * the checks of callees that the first part of the run did not finish (its time was over
//!   in the middle of their rounds, on one of them, or before one that its share cut short
//!   could be made once more) are made after the other functions, and those it did finish
//!   are not made again; where the deadline of the run cuts them there, the report says
//!   what was checked and what was not, and what they found by then is in it;
//! * a function given up for memory and verified once more (its second turn) has the time
//!   of the turn it was given up in back, and no more;
//! * a constant-time check given up for memory is not taken for a slow one: checked again,
//!   it has the limit it had, and a result that says `time limit` is one the clock decided.
//!
//! The waits are made by the executable's `CVERIF_TEST_ADMIT_WAIT` (the function waits as
//! it does for memory, for a time that is given; `CVERIF_TEST_ADMIT_WAITS`: only so many
//! times) and the shares by `CVERIF_TEST_SHARE_MS` (a function's first one),
//! `CVERIF_CT_SHARE_MS` (those of the constant-time checks) and `CVERIF_TEST_FIRST_PART_MS`
//! (how long the marked functions go first).  `CVERIF_CT_CUT_AFTER` ends the time of the
//! checks of callees after a number of their rounds (`n,m`: after `n` rounds in the first
//! part, and after `m` where they are made again after the other functions), or on the
//! check of a function that is named, when it has explored a number of paths (`name:k` in
//! place of a number of rounds: the clock cuts that check there, as the deadline does).
//! `CVERIF_TEST_GIVE_UP` gives a function up as
//! memory that runs out does, after a time that is given, and `CVERIF_CT_GIVE_UP` a
//! constant-time check that is named.  So no result depends on how fast the machine is: a
//! wait is longer than the limit by construction, and the work it is compared with takes
//! milliseconds, or the limit many times over.  The clock itself is tested in
//! `src/timing.rs`.
//!
//! The tests skip themselves when the cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("time_limit_wait-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `source` linked for a Cortex-M3 (one image: every function is verified once), or None
/// (the test skips) without the GNU ARM tools.
fn link(source: &Path, level: &str, entry: &str) -> Option<PathBuf> {
    let image = source.with_extension("elf");
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m3", "-mthumb", level, "-ffreestanding", "-nostdlib", "-g"])
            .arg("-I")
            .arg(root().join("include"))
            .arg(format!("-Wl,-e,{entry},-Ttext=0x10000"))
            .arg(source)
            .arg("-o")
            .arg(&image),
        "arm-none-eabi-gcc",
    )?;
    Some(image)
}

const QUICK: &str = "#include <stdint.h>
uint32_t quick(uint32_t a, uint32_t b) { return (a ^ b) + (a & 3); }
uint32_t other(uint32_t a) { return a * 7u + 1; }
";

/// The body of a function with 2^n paths: `n` conditions on the bits of `p`.
fn branches(text: &mut String, n: u32) {
    for i in 0..n {
        let _ = writeln!(
            text,
            "    if (p & {}u) {{ s[{}] += (s[{}] ^ k[{}]) * {}u; }} else {{ s[{}] ^= k[{}] >> {}; }}",
            1u32 << i,
            i % 8,
            (i + 1) % 8,
            i % 4,
            201 + 2 * i,
            (i + 3) % 8,
            (i + 1) % 4,
            i % 7 + 1
        );
    }
}

/// `quick`, and a function with 2^16 paths: its verification takes the limit of the tests
/// (a second) many times over on any machine.
fn slow() -> String {
    let mut text = String::from("#include <stdint.h>\nvoid slow(uint32_t *s, const uint32_t *k, uint32_t p)\n{\n");
    branches(&mut text, 16);
    text.push_str("}\nuint32_t quick(uint32_t a, uint32_t b) { return (a ^ b) + (a & 3); }\n");
    text
}

/// What a run of the executable gave.
struct Run {
    out: String,
    err: String,
    json: String,
    took: Duration,
}

impl Run {
    /// The report line of function `name`.
    fn line(&self, name: &str) -> &str {
        (self.out.lines())
            .find(|l| l.split_whitespace().nth(1) == Some(name))
            .unwrap_or_else(|| panic!("no line for {name} in\n{}\n{}", self.out, self.err))
    }

    /// The entry of function `name` in the JSON report.
    fn entry(&self, name: &str) -> &str {
        let key = format!("{{\"name\":\"{name}\",");
        (self.json.lines())
            .find(|l| l.trim_start().starts_with(&key))
            .unwrap_or_else(|| panic!("no entry for {name} in\n{}", self.json))
    }

    /// How many times the run says that it gave a function up for memory.
    fn given_up(&self) -> usize {
        [
            "the verification of a function was given up ",
            "memory pressure interrupted ",
        ]
        .into_iter()
        .find_map(|key| self.err.split_once(key))
        .map_or(0, |(_, rest)| rest.split(' ').next().unwrap().parse().unwrap())
    }

    /// The JSON report but for the time each function took.
    fn timeless(&self) -> String {
        let mut text = String::new();
        for (i, part) in self.json.split("\"ms\":").enumerate() {
            if i > 0 {
                text.push_str("\"ms\":-");
            }
            text.push_str(part.trim_start_matches(|c: char| i > 0 && c.is_ascii_digit()));
        }
        text
    }

    /// The report lines but for the time each function took (and the spaces that align it).
    fn said(&self) -> Vec<String> {
        (self.out.lines())
            .map(|l| {
                let mut words: Vec<&str> = l.split(' ').collect();
                if let Some(ms) = words.iter().position(|w| *w == "ms")
                    && ms > 0
                {
                    words[ms - 1] = "-";
                    let aligned = words[..ms - 1].iter().rev().take_while(|w| w.is_empty()).count();
                    words.drain(ms - 1 - aligned..ms - 1);
                }
                words.join(" ")
            })
            .collect()
    }
}

/// The names of the test hooks of the executable that these tests use, and `CVERIF_TIMING`,
/// under which a run says what each round of checks of callees had to make.
const HOOKS: [&str; 9] = [
    "CVERIF_TIMING",
    "CVERIF_TEST_ADMIT_WAIT",
    "CVERIF_TEST_ADMIT_WAITS",
    "CVERIF_TEST_SHARE_MS",
    "CVERIF_TEST_FIRST_PART_MS",
    "CVERIF_TEST_GIVE_UP",
    "CVERIF_CT_SHARE_MS",
    "CVERIF_CT_CUT_AFTER",
    "CVERIF_CT_GIVE_UP",
];

fn run(image: &Path, source: &Path, args: &[&str], hooks: &[(&str, &str)]) -> Run {
    let json = image.with_extension("json");
    let _ = std::fs::remove_file(&json);
    let mut command = Command::new(env!("CARGO_BIN_EXE_cverif"));
    command
        .arg(image)
        .arg(source)
        .arg("-I")
        .arg(root().join("include"))
        .args(["-j", "2", "--memory-limit", "0", "--json"])
        .arg(&json)
        .args(args);
    for hook in HOOKS {
        command.env_remove(hook);
    }
    for (hook, value) in hooks {
        assert!(HOOKS.contains(hook), "{hook}");
        command.env(hook, value);
    }
    let start = Instant::now();
    let out = command.output().expect("run cverif");
    let took = start.elapsed();
    let (text, err) = (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    );
    // (0: no difference; 1: one was found, or something is not proved.)
    assert!(
        out.status.code().is_some_and(|c| c < 2),
        "{:?}\n{text}\n{err}",
        out.status
    );
    let report = std::fs::read_to_string(&json).unwrap_or_else(|e| panic!("{}: {e}\n{text}\n{err}", json.display()));
    let _ = std::fs::remove_file(&json);
    Run {
        out: text,
        err,
        json: report,
        took,
    }
}

/// A function that waits before it is let start, for longer than its whole time limit, is
/// verified as if it had not waited: the wait is not its work.  (Its work takes
/// milliseconds, and the limit is two seconds.)  And what it is verified for is the same: a
/// source that differs is still a mismatch.
#[test]
fn a_wait_before_a_function_starts_is_not_taken_from_its_time_limit() {
    let d = dir("wait");
    let source = d.join("quick.c");
    std::fs::write(&source, QUICK).unwrap();
    let Some(image) = link(&source, "-O1", "quick") else {
        return;
    };
    let waited = [("CVERIF_TEST_ADMIT_WAIT", "quick:2500"), ("CVERIF_TIMING", "1")];
    let plain = run(&image, &source, &["--time-limit", "2"], &[]);
    let log = d.join("progress");
    let held = run(
        &image,
        &source,
        &["--time-limit", "2", "--progress", log.to_str().unwrap()],
        &waited,
    );
    let text = std::fs::read_to_string(log).unwrap();
    let result = done(&text, "quick");
    let wait: u64 = result[0]
        .split_once("\"wait_ms\":")
        .unwrap()
        .1
        .split(',')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(wait >= 2500, "{text}");
    assert!(plain.line("quick").starts_with("PROVED"), "{}", plain.out);
    assert_eq!(held.said(), plain.said(), "{}\n{}", held.out, held.err);
    assert!(
        held.took >= Duration::from_millis(2500),
        "the function did wait: {:?}",
        held.took
    );
    // The wait belongs to the verification phase in wall-clock timings,
    // even though it is excluded from quick's own time limit.
    let timed = held.err.lines().any(|line| {
        line.contains(" s  verify functions ")
            && line
                .strip_prefix("timing:")
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.parse::<f64>().ok())
                .is_some_and(|s| s >= 2.5)
    });
    assert!(timed, "{}", held.err);
    // The same wait, and a source that says something else.
    let other = d.join("differs.c");
    std::fs::write(&other, QUICK.replace("(a & 3)", "(a & 5)")).unwrap();
    let differs = run(&image, &other, &["--time-limit", "2"], &waited);
    assert!(differs.line("quick").starts_with("MISMATCH"), "{}", differs.out);
    assert!(differs.line("other").starts_with("PROVED"), "{}", differs.out);
    let _ = std::fs::remove_dir_all(&d);
}

/// A function whose own work uses up its time limit is still `time limit`: a wait gives it
/// no more time than the wait took.  It is not proved, it does not read as one that was not
/// started or that had a share of the run only, and the cache does not keep its result.
#[test]
fn a_function_that_uses_up_its_own_limit_is_still_time_limit_and_not_kept() {
    let d = dir("own");
    let source = d.join("slow.c");
    std::fs::write(&source, slow()).unwrap();
    let Some(image) = link(&source, "-O1", "slow") else {
        return;
    };
    let cache = d.join("cache");
    let args = ["--max-paths", "200000", "--cache", cache.to_str().unwrap()];
    let limited = |limit: &str, hooks: &[(&str, &str)]| {
        let mut all = args.to_vec();
        all.extend(["--time-limit", limit]);
        run(&image, &source, &all, hooks)
    };
    let check = |r: &Run, what: &str| {
        let (line, entry) = (r.line("slow"), r.entry("slow"));
        assert!(line.starts_with("BOUNDED"), "{what}: {}", r.out);
        assert!(entry.contains("\"detail\":\"time limit; "), "{what}: {entry}");
        for no in ["not started", "a share of", "\"cached\":true", "\"not_started\":true"] {
            assert!(!entry.contains(no), "{what}: {no}: {entry}");
        }
    };
    // No time at all, and a wait: nothing of the wait is the function's to use.
    let none = limited("0", &[("CVERIF_TEST_ADMIT_WAIT", "slow:300")]);
    check(&none, "no time");
    assert!(none.entry("slow").contains("\"paths\":0,"), "{}", none.entry("slow"));
    assert!(!none.line("quick").starts_with("PROVED"), "{}", none.out);
    // A second of its own, after a wait longer than that, and then again with what the
    // first run kept: the result of the clock is not there, the proof of `quick` is.
    let first = limited("1", &[("CVERIF_TEST_ADMIT_WAIT", "slow:1500")]);
    check(&first, "a second");
    assert!(first.line("quick").starts_with("PROVED"), "{}", first.out);
    assert!(!first.json.contains("\"cached\":true"), "{}", first.json);
    let again = limited("1", &[]);
    check(&again, "a second, again");
    assert!(again.line("quick").starts_with("PROVED"), "{}", again.out);
    assert!(
        again.entry("quick").contains("\"cached\":true"),
        "{}",
        again.entry("quick")
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// A function that waits until the deadline of the run was not started: it says so, in
/// the words of a function that `--timeout` left no time to start and with what it waited
/// for, the JSON report marks it, nothing of it is kept, and the wait ends with the run.
#[test]
fn a_function_that_waits_until_the_run_deadline_was_not_started() {
    let d = dir("deadline");
    let source = d.join("quick.c");
    std::fs::write(&source, QUICK).unwrap();
    let Some(image) = link(&source, "-O1", "quick") else {
        return;
    };
    let cache = d.join("cache");
    let cache = ["--cache", cache.to_str().unwrap(), "--time-limit", "600"];
    let mut args = cache.to_vec();
    args.extend(["--timeout", "2"]);
    // (A wait of ten minutes, if nothing ended it.)
    let late = run(&image, &source, &args, &[("CVERIF_TEST_ADMIT_WAIT", "quick:600000")]);
    let (line, entry) = (late.line("quick"), late.entry("quick"));
    assert!(
        line.starts_with("BOUNDED")
            && line.contains(" 0 paths ")
            && line.contains("time limit; not started: run deadline reached while the function waited for memory"),
        "{}",
        late.out
    );
    assert!(entry.contains("\"not_started\":true"), "{entry}");
    assert!(
        late.out
            .contains("1 of the bounded not started: run deadline reached (--timeout)"),
        "{}",
        late.out
    );
    assert!(late.line("other").starts_with("PROVED"), "{}", late.out);
    assert!(late.took < Duration::from_secs(300), "{:?}", late.took);
    // The next run has it to verify, and `other` from the cache.
    let next = run(&image, &source, &cache, &[]);
    assert!(next.line("quick").starts_with("PROVED"), "{}", next.out);
    assert!(!next.entry("quick").contains("\"cached\":true"), "{}", next.json);
    assert!(next.entry("other").contains("\"cached\":true"), "{}", next.json);
    let _ = std::fs::remove_dir_all(&d);
}

/// Trials and constant-time checks have separate progress lines with a phase.
fn of_a_result(line: &&str) -> bool {
    !line.contains(",\"phase\":")
}

/// The `done` lines of function `name` in a progress log.
fn done<'a>(log: &'a str, name: &str) -> Vec<&'a str> {
    let key = format!("{{\"event\":\"done\",\"name\":\"{name}\",");
    (log.lines().filter(of_a_result))
        .filter(|l| l.starts_with(&key))
        .collect()
}

/// Under `--timeout` a function has a share of the time the run has left, which may be a
/// small part of its own time limit.  One that its share cut short is verified once more
/// when its queue is over: here the first share of every function is no time at all, and
/// the report is that of a run where none was cut.  The progress log has both results of
/// a function, and the first names the share and the limit it was a part of.  A source
/// that differs is still a mismatch.
#[test]
fn a_function_its_share_of_the_run_cut_short_is_verified_once_more() {
    let d = dir("share");
    let source = d.join("quick.c");
    std::fs::write(&source, QUICK).unwrap();
    let Some(image) = link(&source, "-O1", "quick") else {
        return;
    };
    let log = d.join("progress");
    let args = [
        "--time-limit",
        "600",
        "--timeout",
        "3600",
        "--progress",
        log.to_str().unwrap(),
    ];
    let plain = run(&image, &source, &args, &[]);
    assert!(plain.line("quick").starts_with("PROVED"), "{}", plain.out);
    let shared = run(&image, &source, &args, &[("CVERIF_TEST_SHARE_MS", "0")]);
    assert_eq!(shared.said(), plain.said(), "{}\n{}", shared.out, shared.err);
    let text = std::fs::read_to_string(&log).unwrap();
    let results = done(&text, "quick");
    assert_eq!(results.len(), 2, "{text}");
    assert!(
        results[0].contains(
            "\"status\":\"bounded\",\"detail\":\"time limit (a share of the time left under --timeout: 0.0 s of the \
             600 s of --time-limit); 0 paths proved; induction not-attempted: time limit reached first\""
        ),
        "{text}"
    );
    assert!(results[1].contains("\"status\":\"proved\""), "{text}");
    let other = d.join("differs.c");
    std::fs::write(&other, QUICK.replace("(a & 3)", "(a & 5)")).unwrap();
    let differs = run(&image, &other, &args, &[("CVERIF_TEST_SHARE_MS", "0")]);
    assert!(differs.line("quick").starts_with("MISMATCH"), "{}", differs.out);
    assert!(differs.line("other").starts_with("PROVED"), "{}", differs.out);
    // Specialize before giving the worker its share, then give it the
    // function's own allowance again for the retry (#312).
    let mut limited = args.to_vec();
    limited.extend(["--function-limits", "quick:time-limit=45"]);
    let retried = run(&image, &source, &limited, &[("CVERIF_TEST_SHARE_MS", "0")]);
    assert_eq!(retried.said(), plain.said());
    let text = std::fs::read_to_string(&log).unwrap();
    for (name, seconds) in [("quick", 45), ("other", 600)] {
        let results = done(&text, name);
        assert_eq!(results.len(), 2, "{text}");
        assert!(
            results[0].contains(&format!("of the {seconds} s of --time-limit")),
            "{text}"
        );
        assert!(results[1].contains("\"status\":\"proved\""), "{text}");
        assert!(retried.entry(name).contains(&format!("\"time_limit\":{seconds}")));
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// Once the run has ended, an empty retry used to leave the progress log
/// saying "not started" for a function that had used its first share.
#[test]
fn a_queue_finishing_at_the_deadline_does_not_log_empty_retries() {
    let d = dir("empty-retries");
    let source = d.join("quick.c");
    std::fs::write(&source, QUICK).unwrap();
    let Some(image) = link(&source, "-O1", "quick") else {
        return;
    };
    let log = d.join("progress");
    let result = run(
        &image,
        &source,
        &["--timeout", "2", "--progress", log.to_str().unwrap()],
        &[
            ("CVERIF_TEST_SHARE_MS", "0"),
            ("CVERIF_TEST_ADMIT_WAIT", "quick:600000"),
        ],
    );
    assert!(result.line("quick").contains("not started"), "{}", result.out);
    assert!(result.line("other").contains("a share of"), "{}", result.out);
    let text = std::fs::read_to_string(&log).unwrap();
    let lines = done(&text, "other");
    assert_eq!(lines.len(), 1, "{text}");
    assert!(lines[0].contains("a share of"), "{text}");
    let _ = std::fs::remove_dir_all(&d);
}

/// The time `entry`, the entry of a function in the JSON report, says the function took.
fn millis(entry: &str) -> u64 {
    let (_, ms) = entry.split_once("\"ms\":").expect("a time");
    ms.split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
}

/// The second time, a function has its own time limit where the run has the time, and one
/// whose work uses that up is `time limit` as any other: the result does not name a share,
/// it is not proved, and the function is not verified a third time.
#[test]
fn a_function_verified_once_more_that_uses_up_its_own_limit_is_time_limit() {
    let d = dir("twice");
    let source = d.join("slow.c");
    std::fs::write(&source, slow()).unwrap();
    let Some(image) = link(&source, "-O1", "slow") else {
        return;
    };
    let log = d.join("progress");
    let args = ["--max-paths", "200000", "--time-limit", "1", "--timeout", "3600"];
    let mut all = args.to_vec();
    all.extend(["--progress", log.to_str().unwrap()]);
    let r = run(&image, &source, &all, &[("CVERIF_TEST_SHARE_MS", "0")]);
    let (line, entry) = (r.line("slow"), r.entry("slow"));
    assert!(line.starts_with("BOUNDED"), "{}", r.out);
    assert!(entry.contains("\"detail\":\"time limit; "), "{entry}");
    assert!(
        !entry.contains("a share of") && !entry.contains("not started"),
        "{entry}"
    );
    // (The limit it reached was its own, by its own work: at least half of its second,
    // where a second attempt with a share like the first would have had no time.)
    let took = millis(entry);
    assert!(took >= 500, "{took} ms: {entry}");
    assert!(r.line("quick").starts_with("PROVED"), "{}", r.out);
    let text = std::fs::read_to_string(&log).unwrap();
    let results = done(&text, "slow");
    assert_eq!(results.len(), 2, "{text}");
    assert!(results[0].contains("a share of the time left under --timeout: 0.0 s of the 1.0 s of --time-limit"));
    assert!(results[1].contains("\"detail\":\"time limit; "), "{text}");
    let _ = std::fs::remove_dir_all(&d);
}

/// The corpus of the constant-time checks under a run deadline (see `tests/ct.rs`): marked
/// functions, one of which gives its secret to a helper that looks up a table with it.
fn marked(test: &str) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let d = dir(test);
    let source = d.join("ct_deadline.c");
    std::fs::copy(root().join("tests/corpus/ct_deadline.c"), &source).unwrap();
    let image = link(&source, "-Os", "ct_fold")?;
    Some((d, image, source))
}

/// Under `--timeout` a constant-time check has a share of the time left, so that the rounds
/// of checks go on.  A check that its share cut short before any path is made again with
/// the function's own time limit once nothing else is left to settle: here every check
/// has no time at all as its share, and the report is that of a run where none was cut,
/// with the violation of the helper and of the function that gives it the secret.
#[test]
fn a_check_its_share_of_the_run_cut_short_is_made_again_with_the_function_s_limit() {
    let Some((d, image, source)) = marked("again") else {
        return;
    };
    let args = ["--time-limit", "600", "--timeout", "3600"];
    let plain = run(&image, &source, &args, &[]);
    for (name, verdict) in [
        ("ct_fold", "PROVED"),
        ("h_fold", "PROVED"),
        ("leak_index", "CT-VIOLATION"),
        ("h_index", "CT-VIOLATION"),
        ("app_sum", "PROVED"),
    ] {
        assert!(plain.line(name).starts_with(verdict), "{name}: {}", plain.out);
    }
    assert!(
        plain
            .line("h_fold")
            .contains("[constant time, checked for caller ct_fold]"),
        "{}",
        plain.out
    );
    let shared = run(&image, &source, &args, &[("CVERIF_CT_SHARE_MS", "0")]);
    assert_eq!(shared.said(), plain.said(), "{}\n{}", shared.out, shared.err);
    // A callee's own time budget also applies in the later rounds (#312).
    let mut limited = args.to_vec();
    limited.extend(["--function-limits", "h_fold:time-limit=45"]);
    let cut = run(
        &image,
        &source,
        &limited,
        &[("CVERIF_CT_SHARE_MS", "0"), ("CVERIF_CT_CUT_AFTER", "1")],
    );
    let helper = cut.entry("h_fold");
    assert!(helper.contains("of the 45 s of --time-limit"), "{helper}");
    let retried = run(&image, &source, &limited, &[("CVERIF_CT_SHARE_MS", "0")]);
    assert_eq!(retried.said(), plain.said());
    let _ = std::fs::remove_dir_all(&d);
}

/// Where the run has no time left for that (here the checks stop after their first round,
/// as at the deadline), the result of a check that its share cut short names the share and
/// the function's own limit, and nothing reads as if the check had been made: the helper is
/// not constant time "checked for" its caller, the caller rests on a helper that is not
/// established, and no violation is reported that the complete run does not report.
#[test]
fn a_check_its_share_cut_short_says_so_where_no_time_is_left_for_another() {
    let Some((d, image, source)) = marked("cut") else {
        return;
    };
    let args = ["--time-limit", "600", "--timeout", "3600"];
    let cut = run(
        &image,
        &source,
        &args,
        &[("CVERIF_CT_SHARE_MS", "0"), ("CVERIF_CT_CUT_AFTER", "1")],
    );
    for (helper, caller) in [("h_fold", "ct_fold"), ("h_index", "leak_index")] {
        let (line, entry) = (cut.line(helper), cut.entry(helper));
        assert!(line.starts_with("BOUNDED") && line.contains(" 0 paths "), "{}", cut.out);
        assert!(
            entry.contains(
                "\"detail\":\"time limit (a share of the time left under --timeout: 0.0 s of the 600 s of \
                 --time-limit); 0 paths proved; induction not-attempted: time limit reached first\""
            ),
            "{entry}"
        );
        let note = format!(
            "[constant time not checked: time limit reached before any path was explored, for the secrets of caller \
             {caller}]"
        );
        assert!(line.contains(&note), "{line}");
        assert!(!line.contains("checked for caller"), "{line}");
        assert!(entry.contains("\"claim\":\"inconclusive\""), "{entry}");
        // (Its own check was made, and took the helper's for one that would end.)
        let rests = format!(
            "constant time not established: no time left under --timeout to settle the checks of its callers and \
             callees (not settled: {helper})"
        );
        let line = cut.line(caller);
        assert!(line.starts_with("INCONCLUSIVE") && line.ends_with(&rests), "{line}");
    }
    assert!(!cut.out.contains("CT-VIOLATION"), "{}", cut.out);
    assert!(
        cut.out.contains("0 violations, 4 not established (2 not checked)"),
        "{}",
        cut.out
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// A marked function that never ran (it waited until the deadline of the run) gave its
/// helper nothing: the helper's own line cannot say that it was not checked for the secret,
/// so the function's result names it, in the text report, in the JSON report and in the
/// summary.  Nothing claims that the helper is constant time, and nothing of the function.
#[test]
fn a_marked_function_that_never_ran_names_the_callees_left_unchecked() {
    let Some((d, image, source)) = marked("never") else {
        return;
    };
    let args = ["--time-limit", "600", "--timeout", "3"];
    let late = run(
        &image,
        &source,
        &args,
        &[("CVERIF_TEST_ADMIT_WAIT", "leak_index:600000")],
    );
    let (line, entry) = (late.line("leak_index"), late.entry("leak_index"));
    assert!(
        line.starts_with("BOUNDED")
            && line.contains("time limit; not started: run deadline reached while the function waited for memory")
            && line.contains(
                "[constant time not checked: no time left under --timeout; not checked either, for the secrets it \
                 may give them: h_index]"
            ),
        "{}",
        late.out
    );
    assert!(
        entry.contains("\"not_started\":true")
            && entry.contains("\"claim\":\"inconclusive\"")
            && entry.contains("\"callees_not_checked\":[\"h_index\"]"),
        "{entry}"
    );
    let helper = late.line("h_index");
    assert!(
        !helper.starts_with("CT-VIOLATION") && !helper.contains("[constant time"),
        "{helper}"
    );
    assert!(
        late.out
            .contains("of the not checked call functions that are not checked for the secrets they may give them"),
        "{}",
        late.out
    );
    assert!(late.took < Duration::from_secs(300), "{:?}", late.took);
    let _ = std::fs::remove_dir_all(&d);
}

/// Two marked functions and the helpers they give secrets to.  `top` gives `mid` a secret
/// as its first argument, and `top2` gives one to `via`, which gives it to `mid` as its
/// second: `mid` is checked for the secret of `top`, and again once the check of `via` has
/// shown what `via` gives it.  `TABLE` and `SECOND`: see `chain`.
const CHAIN: &str = "#include <stdint.h>
#include \"cverif.h\"

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif
TABLE
NI uint32_t mid(uint32_t a, uint32_t b)
{
    return (a ^ SECOND) * 0x9e3779b9u + (a >> 3);
}

NI uint32_t via(uint32_t a, uint32_t b)
{
    return mid(a, b) + 1;
}

CT uint32_t top(SECRET uint32_t k, uint32_t x)
{
    return mid(k, x);
}

CT uint32_t top2(uint32_t x, SECRET uint32_t k)
{
    return via(x, k) ^ 5;
}

uint32_t app_next(uint32_t x)
{
    return x + 1;
}
";

/// `CHAIN` linked.  With `leaks`, `mid` looks up a table with its second argument: it is
/// not constant time for the secret that `via` gives it, which only the check of `mid`
/// that is made after the one of `via` can find.
fn chain(test: &str, leaks: bool) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let d = dir(test);
    let source = d.join("chain.c");
    let (table, second) = match leaks {
        true => (
            "\nstatic const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};\n",
            "tbl[b & 15]",
        ),
        false => ("", "b"),
    };
    std::fs::write(&source, CHAIN.replace("TABLE", table).replace("SECOND", second)).unwrap();
    let image = link(&source, "-Os", "top")?;
    Some((d, image, source))
}

/// A constant-time check given up for memory is not a slow one, though its result names the
/// time limit as any result of the run does.  Here every share is no time at all, so each
/// check is cut and then made with the function's own limit; that one of `mid` is given up
/// for memory, and `mid` is checked once more when `via` gives it another secret.  That
/// check has the function's limit again, not a share whose result reads `time limit` for a
/// limit the function never had: the report is that of a run where nothing is cut or given
/// up.  So is the violation that only this last check can find.
/// (One thread: the check given up is the one that builds the next term.)
#[test]
fn a_check_given_up_for_memory_is_checked_again_with_the_limit_it_had() {
    for (test, leaks) in [("memory", false), ("memory-leak", true)] {
        let Some((d, image, source)) = chain(test, leaks) else {
            return;
        };
        let args = ["-j", "1", "--time-limit", "600", "--timeout", "3600"];
        let plain = run(&image, &source, &args, &[]);
        let verdict = if leaks { "CT-VIOLATION" } else { "PROVED" };
        for name in ["mid", "via", "top", "top2"] {
            assert!(plain.line(name).starts_with(verdict), "{name}: {}", plain.out);
        }
        assert_eq!(plain.given_up(), 0, "{}", plain.err);
        let hooks = [("CVERIF_CT_SHARE_MS", "0"), ("CVERIF_CT_GIVE_UP", "mid:2")];
        let given = run(&image, &source, &args, &hooks);
        assert_eq!(given.given_up(), 1, "{}", given.err);
        assert_eq!(given.said(), plain.said(), "{}\n{}", given.out, given.err);
        assert_eq!(given.timeless(), plain.timeless());
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Given up for memory every time it is made from then on, the check says what ended it:
/// `out of memory`, in the words of any function given up, counted as one, and not `time
/// limit` as a check that the clock cut.  Nothing is claimed of it or through it: it is not
/// constant time "checked for" its callers, they rest on a function that is not
/// established, and the violation that its check would find is not reported as found.
#[test]
fn a_check_given_up_for_memory_every_time_says_out_of_memory() {
    let Some((d, image, source)) = chain("memory-all", true) else {
        return;
    };
    let args = ["-j", "1", "--time-limit", "600", "--timeout", "3600"];
    let hooks = [("CVERIF_CT_SHARE_MS", "0"), ("CVERIF_CT_GIVE_UP", "mid:2-99")];
    let r = run(&image, &source, &args, &hooks);
    assert!(r.given_up() >= 2, "{}", r.err);
    let (line, entry) = (r.line("mid"), r.entry("mid"));
    assert!(line.starts_with("BOUNDED") && line.contains(" 0 paths "), "{}", r.out);
    assert!(entry.contains("\"detail\":\"out of memory: "), "{entry}");
    let note = "[constant time not checked: the verification of the function did not end, for the secrets of caller \
                top, via]";
    assert!(line.contains(note), "{line}");
    for no in ["a share of", "not started", "checked for caller"] {
        assert!(!line.contains(no), "{no}: {line}");
    }
    for (caller, callee) in [("via", "mid"), ("top", "mid"), ("top2", "via")] {
        let rests = format!("constant time not established: it rests on {callee}: inconclusive");
        let line = r.line(caller);
        assert!(line.starts_with("INCONCLUSIVE") && line.contains(&rests), "{line}");
    }
    assert!(!r.out.contains("CT-VIOLATION"), "{}", r.out);
    assert!(
        r.out
            .contains("1 of the bounded given up: the process ran out of memory"),
        "{}",
        r.out
    );
    assert!(
        r.out.contains("0 violations, 4 not established (1 not checked)"),
        "{}",
        r.out
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// The names of the functions a progress log says were started, in that order.
fn started(log: &str) -> Vec<&str> {
    let key = "{\"event\":\"start\",\"name\":\"";
    (log.lines().filter(of_a_result))
        .filter_map(|l| l.strip_prefix(key))
        .map(|l| l.split('"').next().unwrap())
        .collect()
}

/// A function given up for memory under a limit on the run's memory is verified once more,
/// from the start, when the functions given up before it are done (its second turn), and
/// has its time limit from the start as well: the turn it was given up in was the run's
/// doing.  Here that turn lasts longer than the whole limit (2.5 s, as the hook has it, for
/// a limit of 2 s) and the second takes milliseconds: the report is that of a run where
/// nothing is given up.  The same for a function that a limit of its own ends: its result
/// names that limit, not the clock.  Without a second turn the function is `out of memory`,
/// and with one a source that differs is still a mismatch.
/// (One thread, so that the function given up, which is the one that builds the first
/// term, is the first one verified; and a limit on the memory, without which no function
/// has a second turn.)
#[test]
fn a_second_turn_has_the_time_of_the_turn_given_up_back() {
    let d = dir("turn");
    let source = d.join("quick.c");
    std::fs::write(&source, QUICK).unwrap();
    let Some(image) = link(&source, "-O1", "quick") else {
        return;
    };
    let args = ["-j", "1", "--memory-limit", "64G", "--time-limit", "2"];
    let long_turn = [("CVERIF_TEST_GIVE_UP", "1,0,turn,2500")];
    let plain = run(&image, &source, &args, &[]);
    for name in ["quick", "other"] {
        assert!(plain.line(name).starts_with("PROVED"), "{}", plain.out);
    }
    assert_eq!(plain.given_up(), 0, "{}", plain.err);
    let turned = run(&image, &source, &args, &long_turn);
    assert_eq!(turned.given_up(), 1, "{}", turned.err);
    assert!(turned.err.contains("All returned a result on retry"), "{}", turned.err);
    assert!(!turned.err.contains("out of memory"), "{}", turned.err);
    assert!(
        turned.took >= Duration::from_millis(2500),
        "the turn given up did last: {:?}",
        turned.took
    );
    assert_eq!(turned.said(), plain.said(), "{}\n{}", turned.out, turned.err);
    // Given up as a failed allocation gives a function up, there is no second turn.
    let once = run(&image, &source, &args, &[("CVERIF_TEST_GIVE_UP", "1")]);
    assert_eq!(once.given_up(), 1, "{}", once.err);
    assert!(once.err.contains("warning: out of memory"), "{}", once.err);
    assert!(once.err.contains("0 returned a result on retry"), "{}", once.err);
    assert_eq!(once.out.matches("out of memory: ").count(), 1, "{}", once.out);
    assert_eq!(once.out.lines().filter(|l| l.starts_with("PROVED")).count(), 1);
    let other = d.join("differs.c");
    std::fs::write(&other, QUICK.replace("(a & 3)", "(a & 5)")).unwrap();
    let differs = run(&image, &other, &args, &[("CVERIF_TEST_GIVE_UP", "1,0,turn,1")]);
    assert_eq!(differs.given_up(), 1, "{}", differs.err);
    assert!(differs.line("quick").starts_with("MISMATCH"), "{}", differs.out);
    assert!(differs.line("other").starts_with("PROVED"), "{}", differs.out);

    // A function that its work limit ends, in milliseconds.
    let source = d.join("slow.c");
    std::fs::write(&source, slow()).unwrap();
    let Some(image) = link(&source, "-O1", "slow") else {
        return;
    };
    let log = d.join("progress");
    let mut limited = args.to_vec();
    limited.extend(["--work-limit", "2000", "--progress", log.to_str().unwrap()]);
    let plain = run(&image, &source, &limited, &[]);
    assert!(plain.line("slow").starts_with("BOUNDED"), "{}", plain.out);
    assert!(
        plain.entry("slow").contains("\"detail\":\"work limit; "),
        "{}",
        plain.json
    );
    let turned = run(&image, &source, &limited, &long_turn);
    let text = std::fs::read_to_string(&log).unwrap();
    assert_eq!(started(&text).first(), Some(&"slow"), "{text}");
    assert_eq!(turned.given_up(), 1, "{}", turned.err);
    assert_eq!(turned.said(), plain.said(), "{}\n{}", turned.out, turned.err);
    let _ = std::fs::remove_dir_all(&d);
}

/// What a second turn has back is the turn given up, not more: a function whose own work
/// uses up its time limit in its second turn is `time limit` as any other.  It is not
/// proved, it does not read as given up or as cut by a share, and the cache does not keep
/// its result.  That it worked for its limit in that turn, after a first one that lasted
/// longer than the limit, is in the time it says it took.
#[test]
fn a_second_turn_that_uses_up_its_own_limit_is_time_limit_and_not_kept() {
    let d = dir("turn-own");
    let source = d.join("slow.c");
    std::fs::write(&source, slow()).unwrap();
    let Some(image) = link(&source, "-O1", "slow") else {
        return;
    };
    let (cache, log) = (d.join("cache"), d.join("progress"));
    let args = [
        "-j",
        "1",
        "--memory-limit",
        "64G",
        "--max-paths",
        "200000",
        "--time-limit",
        "1",
        "--cache",
        cache.to_str().unwrap(),
        "--progress",
        log.to_str().unwrap(),
    ];
    let check = |r: &Run, what: &str| {
        let (line, entry) = (r.line("slow"), r.entry("slow"));
        assert!(line.starts_with("BOUNDED"), "{what}: {}", r.out);
        assert!(entry.contains("\"detail\":\"time limit; "), "{what}: {entry}");
        for no in ["not started", "a share of", "out of memory", "\"cached\":true"] {
            assert!(!entry.contains(no), "{what}: {no}: {entry}");
        }
        assert!(r.line("quick").starts_with("PROVED"), "{what}: {}", r.out);
    };
    let turned = run(&image, &source, &args, &[("CVERIF_TEST_GIVE_UP", "1,0,turn,1500")]);
    let text = std::fs::read_to_string(&log).unwrap();
    assert_eq!(started(&text).first(), Some(&"slow"), "{text}");
    assert_eq!(turned.given_up(), 1, "{}", turned.err);
    check(&turned, "second turn");
    // (At least half of its second: a turn that had only what the first left would have
    // had none.)
    let took = millis(turned.entry("slow"));
    assert!(took >= 500, "{took} ms: {}", turned.entry("slow"));
    assert!(!turned.json.contains("\"cached\":true"), "{}", turned.json);
    // The next run has the function to verify, and `quick` from the cache.
    let again = run(&image, &source, &args, &[]);
    check(&again, "again");
    assert!(
        again.entry("quick").contains("\"cached\":true"),
        "{}",
        again.entry("quick")
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// The verdicts of the corpus of `marked` in a run that nothing disturbs.
const MARKED: [(&str, &str); 7] = [
    ("ct_fold", "PROVED"),
    ("h_fold", "PROVED"),
    ("leak_index", "CT-VIOLATION"),
    ("h_index", "CT-VIOLATION"),
    ("app_next", "PROVED"),
    ("app_mix", "PROVED"),
    ("app_sum", "PROVED"),
];

/// A marked function that waits through the whole first part of the run (the half of the
/// time in which the marked functions and the checks of their callees go first) is verified
/// with the other functions, in the later queue.  By then the checks of callees have had no
/// time: none was made, for any marked function.  They are made once the later queue is
/// over, with the time the run has left, and the report is that of a run that nothing
/// disturbs: the function has its real result, the violation that its helper has for the
/// secret it gives it, and the other marked function is constant time with its helper
/// checked for it.  The same where the first part has no time at all, and every marked
/// function is verified in the later queue.  A source that differs is still a mismatch.
/// (The first part lasts half a second here, of a run that has an hour, and the function
/// waits ten minutes if nothing ends its wait, the first time only.)
#[test]
fn a_marked_function_that_waited_through_the_first_part_has_its_callees_checked() {
    let Some((d, image, source)) = marked("later") else {
        return;
    };
    let log = d.join("progress");
    let args = [
        "--time-limit",
        "600",
        "--timeout",
        "3600",
        "--progress",
        log.to_str().unwrap(),
    ];
    let waits = [
        ("CVERIF_TEST_FIRST_PART_MS", "500"),
        ("CVERIF_TEST_ADMIT_WAIT", "leak_index:600000"),
        ("CVERIF_TEST_ADMIT_WAITS", "1"),
    ];
    let plain = run(&image, &source, &args, &[]);
    for (name, verdict) in MARKED {
        assert!(plain.line(name).starts_with(verdict), "{name}: {}", plain.out);
    }
    assert!(
        plain
            .line("h_fold")
            .contains("[constant time, checked for caller ct_fold]"),
        "{}",
        plain.out
    );
    assert!(
        plain
            .line("leak_index")
            .contains("gives secrets to h_index, which is not constant time"),
        "{}",
        plain.out
    );
    let held = run(&image, &source, &args, &waits);
    assert!(
        held.took >= Duration::from_millis(500) && held.took < Duration::from_secs(300),
        "{:?}",
        held.took
    );
    assert_eq!(held.said(), plain.said(), "{}\n{}", held.out, held.err);
    assert_eq!(held.timeless(), plain.timeless());
    // The function was not started in the first part, and then verified.
    let text = std::fs::read_to_string(&log).unwrap();
    let results = done(&text, "leak_index");
    assert_eq!(results.len(), 2, "{text}");
    assert!(
        results[0].contains(
            "\"status\":\"bounded\",\"detail\":\"time limit; not started: run deadline reached while the function \
             waited for memory\""
        ),
        "{text}"
    );
    assert!(results[1].contains("\"status\":\"proved\""), "{text}");
    let none = run(&image, &source, &args, &[("CVERIF_TEST_FIRST_PART_MS", "0")]);
    assert_eq!(none.said(), plain.said(), "{}\n{}", none.out, none.err);
    assert_eq!(none.timeless(), plain.timeless());
    // The helper of the other marked function, with a source that says something else: the
    // difference is found, and the marked function is not constant time through a helper
    // that differs.  (The report is that of a run with one queue, without `--timeout`,
    // which is how these checks are made: after every function was verified.)
    let other = d.join("differs.c");
    let text = std::fs::read_to_string(&source).unwrap();
    assert!(text.contains("0x9e3779b9u + (a >> 3)"));
    std::fs::write(&other, text.replace("0x9e3779b9u + (a >> 3)", "0x9e3779b9u + (a >> 5)")).unwrap();
    let differs = run(&image, &other, &["--time-limit", "600"], &[]);
    let held = run(&image, &other, &args, &waits);
    for r in [&differs, &held] {
        assert!(r.line("h_fold").starts_with("MISMATCH"), "{}", r.out);
        let line = r.line("ct_fold");
        assert!(
            line.starts_with("INCONCLUSIVE") && line.contains("constant time not established: it rests on h_fold"),
            "{}",
            r.out
        );
        assert!(r.line("leak_index").starts_with("CT-VIOLATION"), "{}", r.out);
    }
    assert_eq!(held.said(), differs.said(), "{}\n{}", held.out, held.err);
    let _ = std::fs::remove_dir_all(&d);
}

/// Where the run has no time for those checks after the other functions either (here they
/// stop before their first round, as at the deadline), nothing is claimed, and every
/// function says what was not checked, as where the checks of any run are cut: a marked
/// function was not checked for what its helper does with the secret and names the helper,
/// a helper was not checked for the secret its caller gives it (it is proved as a function,
/// which says nothing of its timing: it does not read `PROVED`), and no violation is
/// reported.  It is the report of a run with one queue whose checks stop there.
#[test]
fn checks_with_no_time_after_the_other_functions_either_claim_nothing() {
    let Some((d, image, source)) = marked("later-cut") else {
        return;
    };
    let args = ["--time-limit", "600", "--timeout", "3600"];
    let hooks = [
        ("CVERIF_TEST_FIRST_PART_MS", "500"),
        ("CVERIF_TEST_ADMIT_WAIT", "leak_index:600000"),
        ("CVERIF_TEST_ADMIT_WAITS", "1"),
        ("CVERIF_CT_CUT_AFTER", "0"),
    ];
    let cut = run(&image, &source, &args, &hooks);
    const NO_TIME: &str = "constant time not checked: no time left under --timeout";
    for (caller, helper) in [("leak_index", "h_index"), ("ct_fold", "h_fold")] {
        let line = cut.line(caller);
        let names = format!("not checked either, for the secrets it may give them: {helper}");
        assert!(
            line.starts_with("INCONCLUSIVE") && line.contains(NO_TIME) && line.contains(&names),
            "{}",
            cut.out
        );
        let line = cut.line(helper);
        let asked = format!("{NO_TIME} for the check with the secrets its callers give it");
        assert!(
            line.starts_with("INCONCLUSIVE") && line.contains(&asked) && !line.contains("[constant time"),
            "{}",
            cut.out
        );
    }
    assert!(!cut.out.contains("CT-VIOLATION"), "{}", cut.out);
    assert!(
        cut.out
            .contains("0 proved, 0 bounded, 0 violations, 4 not established (4 not checked)"),
        "{}",
        cut.out
    );
    let one = run(
        &image,
        &source,
        &["--time-limit", "600"],
        &[("CVERIF_CT_CUT_AFTER", "0")],
    );
    assert_eq!(cut.said(), one.said(), "{}\n{}", cut.out, cut.err);
    assert_eq!(cut.timeless(), one.timeless());
    let _ = std::fs::remove_dir_all(&d);
}

/// The corpus of the checks that take several rounds (`tests/corpus/ct_resume.c`): the
/// secret of `leak_deep` reaches a table lookup three calls down, in `r_leaf`, which the
/// check of the third round finds; `ct_deep` is constant time through three helpers;
/// `leak_gives` gives its secret to `leak_own`, marked and not constant time in its own
/// code, and to `g_leaf`, which is.
fn rounds(test: &str) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let d = dir(test);
    let source = d.join("ct_resume.c");
    std::fs::copy(root().join("tests/corpus/ct_resume.c"), &source).unwrap();
    let image = link(&source, "-Os", "ct_deep")?;
    Some((d, image, source))
}

/// The verdicts of the corpus of `rounds` in a run that nothing disturbs.
const ROUNDS: [(&str, &str); 14] = [
    ("r_leaf", "CT-VIOLATION"),
    ("r_mid", "CT-VIOLATION"),
    ("r_top", "CT-VIOLATION"),
    ("leak_deep", "CT-VIOLATION"),
    ("c_leaf", "PROVED"),
    ("c_mid", "PROVED"),
    ("c_top", "PROVED"),
    ("ct_deep", "PROVED"),
    ("leak_own", "CT-VIOLATION"),
    ("g_leaf", "PROVED"),
    ("leak_gives", "CT-VIOLATION"),
    ("app_next", "PROVED"),
    ("app_mix", "PROVED"),
    ("app_sum", "PROVED"),
];

/// The source of `rounds` with another constant in `c_leaf`: the binary differs from it.
fn differing(d: &Path, source: &Path) -> PathBuf {
    let other = d.join("differs.c");
    let text = std::fs::read_to_string(source).unwrap();
    assert!(text.contains("0x9e3779b9u + (s >> 3)"));
    std::fs::write(&other, text.replace("0x9e3779b9u + (s >> 3)", "0x9e3779b9u + (s >> 5)")).unwrap();
    other
}

/// What a run says of its rounds of checks of callees (on the standard error, under
/// `CVERIF_TIMING`): for the rounds of the first part of the run, and then for those made
/// after the other functions if there are any, per round, how many checks it had to make and
/// how many of them an earlier round of the run had made.
fn passes(err: &str) -> Vec<Vec<(usize, usize)>> {
    let (mut all, mut pass) = (Vec::new(), Vec::new());
    for line in err.lines().filter(|l| l.starts_with("timing:")) {
        if let Some((_, round)) = line.split_once("constant-time checks: round ") {
            let number = |text: &str| -> usize {
                let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
                digits.parse().unwrap_or_else(|_| panic!("{line}"))
            };
            let (_, made) = round.split_once(", ").expect("how many to make");
            let before = made.split_once("to make, ").map_or(0, |(_, n)| number(n));
            pass.push((number(made), before));
        } else if line.contains("constant-time functions and callees")
            || line.contains("constant-time callees, after the other functions")
        {
            all.push(std::mem::take(&mut pass));
        }
    }
    all
}

/// Under `--timeout` the marked functions and the checks of their callees go first, with
/// half of the time the run has left.  Where that half is over in the middle of the rounds
/// of checks, the checks that were not made by then are made once the other functions are
/// verified, with the time the run then has: the report is that of a run that nothing
/// disturbs, text and JSON, whichever round the first part ends after.  So is the
/// violation three calls down a chain of helpers, which is reached one helper a round.
/// The checks that the first part made are not made again: the rounds are the same up to
/// where the time ran out, and go on from there.  Where the first part ends with its
/// checks settled, nothing is made again.  A source that differs is still a mismatch.
/// (Here the first part ends after a number of rounds that is given, of a run that has an
/// hour: what a deadline does, without a clock.)
#[test]
fn checks_the_first_part_did_not_finish_are_made_after_the_other_functions() {
    // (With the least number of rounds that have checks to make: a helper and the check
    // again of what took it for clean, or the three helpers of a chain.)
    for (deep, least) in [(false, 2), (true, 3)] {
        let (corpus, verdicts) = match deep {
            false => (marked("resume"), &MARKED[..]),
            true => (rounds("resume-deep"), &ROUNDS[..]),
        };
        let Some((d, image, source)) = corpus else {
            return;
        };
        let args = ["--time-limit", "600", "--timeout", "3600"];
        let timing = ("CVERIF_TIMING", "1");
        let plain = run(&image, &source, &args, &[timing]);
        for (name, verdict) in verdicts {
            assert!(plain.line(name).starts_with(verdict), "{name}: {}", plain.out);
        }
        // (The rounds that have checks to make: the one after them finds all settled.)
        let made = passes(&plain.err);
        assert_eq!(made.len(), 1, "{}", plain.err);
        let settled = made[0].len() - 1;
        assert!(settled >= least && made[0][settled].0 == 0, "{}", plain.err);
        assert!(made[0][..settled].iter().all(|round| round.0 > 0), "{}", plain.err);
        for ended in 0..settled {
            let after = format!("{ended},");
            let cut = run(&image, &source, &args, &[("CVERIF_CT_CUT_AFTER", &after), timing]);
            assert_eq!(cut.said(), plain.said(), "after {ended}: {}\n{}", cut.out, cut.err);
            assert_eq!(cut.timeless(), plain.timeless(), "after {ended}");
            let made = passes(&cut.err);
            assert_eq!(made.len(), 2, "after {ended}: {}", cut.err);
            assert!(made[0].iter().all(|round| round.1 == 0), "after {ended}: {}", cut.err);
            // (The rounds made again are those of the run that nothing disturbs.)
            assert_eq!(made[1].len(), settled + 1, "after {ended}: {}", cut.err);
            for (round, &(checks, before)) in made[1].iter().enumerate() {
                assert_eq!(checks, plain_checks(&plain.err, round), "after {ended}: {}", cut.err);
                let kept = if round < ended { checks } else { 0 };
                assert_eq!(before, kept, "after {ended}, round {}: {}", round + 1, cut.err);
            }
        }
        // The first part ends once its checks have settled: they are not made again.
        let after = format!("{settled},");
        let whole = run(&image, &source, &args, &[("CVERIF_CT_CUT_AFTER", &after), timing]);
        assert_eq!(whole.said(), plain.said(), "{}\n{}", whole.out, whole.err);
        assert_eq!(passes(&whole.err).len(), 1, "{}", whole.err);
        let _ = std::fs::remove_dir_all(&d);
    }
    // The same for a run of some functions only (`--only`), where the helpers are not
    // functions of the run and the checks add their results: they add them again.
    let Some((d, image, source)) = rounds("resume-only") else {
        return;
    };
    let only = ["--only", "leak_deep", "--only", "leak_gives", "--only", "app_next"];
    let one: Vec<&str> = only.iter().copied().chain(["--time-limit", "600"]).collect();
    let args: Vec<&str> = one.iter().copied().chain(["--timeout", "3600"]).collect();
    let plain = run(&image, &source, &args, &[]);
    for name in ["leak_deep", "r_top", "r_mid", "r_leaf", "leak_own", "leak_gives"] {
        assert!(plain.line(name).starts_with("CT-VIOLATION"), "{name}: {}", plain.out);
    }
    assert_eq!(
        plain.out.lines().filter(|l| l.contains(" paths ")).count(),
        8,
        "{}",
        plain.out
    );
    for ended in 0..3 {
        let after = format!("{ended},");
        let cut = run(&image, &source, &args, &[("CVERIF_CT_CUT_AFTER", &after)]);
        assert_eq!(cut.said(), plain.said(), "after {ended}: {}\n{}", cut.out, cut.err);
        assert_eq!(cut.timeless(), plain.timeless(), "after {ended}");
    }
    let cut = run(&image, &source, &args, &[("CVERIF_CT_CUT_AFTER", "1,2")]);
    let same = run(&image, &source, &one, &[("CVERIF_CT_CUT_AFTER", "2")]);
    assert!(!cut.out.contains("CT-VIOLATION"), "{}", cut.out);
    assert_eq!(cut.said(), same.said(), "{}\n{}", cut.out, cut.err);
    assert_eq!(cut.timeless(), same.timeless());
    let _ = std::fs::remove_dir_all(&d);
    // A helper of the chain with a source that says something else: the difference is found
    // whichever round the first part ends after, and nothing is constant time through it.
    // (The report is that of a run with one queue, without `--timeout`, which is how the
    // checks made after the other functions are made.)
    let Some((d, image, source)) = rounds("resume-differs") else {
        return;
    };
    let other = differing(&d, &source);
    let one = run(&image, &other, &["--time-limit", "600"], &[]);
    assert!(one.line("c_leaf").starts_with("MISMATCH"), "{}", one.out);
    for name in ["c_mid", "c_top", "ct_deep"] {
        let line = one.line(name);
        assert!(
            line.starts_with("INCONCLUSIVE") && line.contains("constant time not established: it rests on c_"),
            "{}",
            one.out
        );
    }
    assert!(one.line("leak_deep").starts_with("CT-VIOLATION"), "{}", one.out);
    for ended in [0, 2, 3] {
        let after = format!("{ended},");
        let args = ["--time-limit", "600", "--timeout", "3600"];
        let cut = run(&image, &other, &args, &[("CVERIF_CT_CUT_AFTER", &after)]);
        assert_eq!(cut.said(), one.said(), "after {ended}: {}\n{}", cut.out, cut.err);
        assert_eq!(cut.timeless(), one.timeless(), "after {ended}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// How many checks round `round` (from 0) of the only pass of a run had to make.
fn plain_checks(err: &str, round: usize) -> usize {
    passes(err)[0][round].0
}

/// What a report of the corpus of `rounds` must say whatever the checks of callees got the
/// time for, `plain` being the run that nothing disturbs: a violation is one of that run,
/// and a function reads `PROVED` and constant time only where that run says so.
fn claims_no_more(r: &Run, plain: &Run) {
    for line in r.out.lines() {
        let Some(name) = line.split_whitespace().nth(1) else {
            continue;
        };
        if line.starts_with("CT-VIOLATION") {
            assert!(plain.line(name).starts_with("CT-VIOLATION"), "{name}: {}", r.out);
        }
        if line.starts_with("PROVED") && line.contains("[constant time") {
            let whole = plain.line(name);
            assert!(
                whole.starts_with("PROVED") && whole.contains("[constant time"),
                "{name}: {}",
                r.out
            );
        }
    }
}

/// Where the deadline of the run cuts the checks made after the other functions, the
/// report says what was checked and what was not, as where the checks of any run are cut:
/// it is the report of a run with one queue whose checks stop after as many rounds.  Here
/// the first part ends after its first round and the checks made again stop after their
/// second: the last helper of each chain was not checked, and says so; each function above
/// it names the one it was not checked with, and none of them is constant time, the marked
/// functions included; the violation in the last helper is not reported, and none is that
/// the whole run does not report.  What the two rounds did establish is there: the helper
/// that is constant time for its caller, and the violation of the marked function that
/// gives its secret to a marked function that is not constant time.  One round more finds
/// the violation of the last helper, which is then not confirmed, and not lost.
///
/// The rounds that the first part had made take no time when they are made again, so they
/// are there whenever the deadline comes: where the first part ended after more rounds
/// than the checks made again get, the report is that of the rounds of the first part.
/// A source that differs is still a mismatch.
#[test]
fn checks_made_after_the_other_functions_that_the_deadline_cuts_say_what_was_not_checked() {
    let Some((d, image, source)) = rounds("resume-cut") else {
        return;
    };
    let args = ["--time-limit", "600", "--timeout", "3600"];
    let one = ["--time-limit", "600"];
    let plain = run(&image, &source, &args, &[]);
    for (name, verdict) in ROUNDS {
        assert!(plain.line(name).starts_with(verdict), "{name}: {}", plain.out);
    }
    const NO_TIME: &str = "constant time not checked: no time left under --timeout";
    let names = |callee: &str| format!("not checked either, for the secrets it may give them: {callee}");
    for (first, again) in [(0, 0), (0, 1), (1, 1), (1, 2), (1, 3), (2, 4), (4, 2), (3, 0)] {
        let after = format!("{first},{again}");
        let cut = run(&image, &source, &args, &[("CVERIF_CT_CUT_AFTER", &after)]);
        let rounds = first.max(again).to_string();
        let same = run(&image, &source, &one, &[("CVERIF_CT_CUT_AFTER", &rounds)]);
        assert_eq!(cut.said(), same.said(), "{after}: {}\n{}", cut.out, cut.err);
        assert_eq!(cut.timeless(), same.timeless(), "{after}");
        claims_no_more(&cut, &plain);
        assert!(cut.said() != plain.said(), "{after}: {}", cut.out);
        if (first, again) == (1, 2) {
            for chain in [
                ["leak_deep", "r_top", "r_mid", "r_leaf"],
                ["ct_deep", "c_top", "c_mid", "c_leaf"],
            ] {
                for (i, name) in chain.iter().enumerate() {
                    let line = cut.line(name);
                    assert!(
                        line.starts_with("INCONCLUSIVE") && line.contains(NO_TIME) && !line.contains("[constant time"),
                        "{name}: {}",
                        cut.out
                    );
                    if let Some(callee) = chain.get(i + 1) {
                        assert!(line.contains(&names(callee)), "{name}: {}", cut.out);
                    }
                }
            }
            let helper = cut.line("g_leaf");
            assert!(
                helper.starts_with("PROVED") && helper.contains("[constant time, checked for caller leak_gives]"),
                "{}",
                cut.out
            );
            assert!(cut.line("leak_own").starts_with("CT-VIOLATION"), "{}", cut.out);
            let line = cut.line("leak_gives");
            assert!(
                line.starts_with("CT-VIOLATION")
                    && line.contains("gives secrets to leak_own, which is not constant time"),
                "{}",
                cut.out
            );
            let violations = cut.out.lines().filter(|l| l.starts_with("CT-VIOLATION")).count();
            assert_eq!(violations, 2, "{}", cut.out);
        }
        if (first, again) == (1, 3) {
            let line = cut.line("r_leaf");
            assert!(
                line.starts_with("INCONCLUSIVE")
                    && line.contains("(not confirmed: the address of a 1-byte load depends on secrets"),
                "{}",
                cut.out
            );
            let line = cut.line("r_mid");
            assert!(
                line.starts_with("INCONCLUSIVE") && line.contains("it rests on r_leaf: inconclusive"),
                "{}",
                cut.out
            );
        }
    }
    let other = differing(&d, &source);
    let cut = run(&image, &other, &args, &[("CVERIF_CT_CUT_AFTER", "1,3")]);
    let same = run(&image, &other, &one, &[("CVERIF_CT_CUT_AFTER", "3")]);
    assert!(cut.line("c_leaf").starts_with("MISMATCH"), "{}", cut.out);
    assert!(!cut.line("c_mid").starts_with("PROVED"), "{}", cut.out);
    assert_eq!(cut.said(), same.said(), "{}\n{}", cut.out, cut.err);
    let _ = std::fs::remove_dir_all(&d);
}

/// Where the deadline of the run cuts the checks made after the other functions, what they
/// found by then is in the report.  Here the first part had no time for any check (a marked
/// function waited through it, and is verified with the other functions), and the checks,
/// all made after the other functions, are cut after their second round.  The marked
/// function that gives its secret to one that is not constant time is a violation, which
/// the results there were before these checks did not say (it was not checked at all in
/// the first part); the helper it is checked with is constant time for it; and the helpers
/// whose checks were not made say so, where their results as functions read `PROVED`.  It
/// is the report of a run with one queue whose checks stop after as many rounds.  A source
/// that differs is still a mismatch.
#[test]
fn checks_made_only_after_the_other_functions_keep_what_they_found_when_cut() {
    let Some((d, image, source)) = rounds("later-found") else {
        return;
    };
    let args = ["--time-limit", "600", "--timeout", "3600"];
    let one = ["--time-limit", "600"];
    let waits = |after: &'static str| {
        [
            ("CVERIF_TEST_FIRST_PART_MS", "500"),
            ("CVERIF_TEST_ADMIT_WAIT", "leak_deep:600000"),
            ("CVERIF_TEST_ADMIT_WAITS", "1"),
            ("CVERIF_CT_CUT_AFTER", after),
        ]
    };
    let plain = run(&image, &source, &args, &[]);
    let cut = run(&image, &source, &args, &waits("2"));
    assert!(
        cut.took >= Duration::from_millis(500) && cut.took < Duration::from_secs(300),
        "{:?}",
        cut.took
    );
    assert!(cut.line("leak_own").starts_with("CT-VIOLATION"), "{}", cut.out);
    let line = cut.line("leak_gives");
    assert!(
        line.starts_with("CT-VIOLATION") && line.contains("gives secrets to leak_own, which is not constant time"),
        "{}",
        cut.out
    );
    let helper = cut.line("g_leaf");
    assert!(
        helper.starts_with("PROVED") && helper.contains("[constant time, checked for caller leak_gives]"),
        "{}",
        cut.out
    );
    for name in ["r_leaf", "r_mid", "r_top", "c_leaf", "c_mid", "c_top"] {
        let line = cut.line(name);
        assert!(
            line.starts_with("INCONCLUSIVE")
                && line.contains(
                    "constant time not checked: no time left under --timeout for the check with the secrets its \
                     callers give it"
                ),
            "{name}: {}",
            cut.out
        );
    }
    claims_no_more(&cut, &plain);
    let same = run(&image, &source, &one, &[("CVERIF_CT_CUT_AFTER", "2")]);
    assert_eq!(cut.said(), same.said(), "{}\n{}", cut.out, cut.err);
    assert_eq!(cut.timeless(), same.timeless());
    let other = differing(&d, &source);
    let cut = run(&image, &other, &args, &waits("3"));
    let same = run(&image, &other, &one, &[("CVERIF_CT_CUT_AFTER", "3")]);
    assert!(cut.line("c_leaf").starts_with("MISMATCH"), "{}", cut.out);
    assert!(!cut.line("c_mid").starts_with("PROVED"), "{}", cut.out);
    assert_eq!(cut.said(), same.said(), "{}\n{}", cut.out, cut.err);
    let _ = std::fs::remove_dir_all(&d);
}

/// The same with the clock: the first part lasts two seconds, and the check of the second
/// helper of the chain waits through them as a function waits for memory, so that the end
/// of the first part comes in the second round of checks, on a check that was not started.  The checks are made after the
/// other functions, the first round is not made again, and the report is that of a run
/// that nothing disturbs.  The progress log has the helper that the first round had checked
/// twice: as settled when the first part ended, and as verified before its checks were
/// made again.
/// (One thread: no other function starts before the checks are over, so the function that
/// waits does so for its check.  The wait lasts twenty seconds if nothing ends it.)
#[test]
fn a_check_that_waits_through_the_end_of_the_first_part_is_made_after_the_other_functions() {
    let Some((d, image, source)) = rounds("resume-clock") else {
        return;
    };
    let log = d.join("progress");
    let args = [
        "-j",
        "1",
        "--time-limit",
        "600",
        "--timeout",
        "3600",
        "--progress",
        log.to_str().unwrap(),
    ];
    let plain = run(&image, &source, &args, &[]);
    for (name, verdict) in ROUNDS {
        assert!(plain.line(name).starts_with(verdict), "{name}: {}", plain.out);
    }
    let hooks = [
        ("CVERIF_TEST_FIRST_PART_MS", "2000"),
        ("CVERIF_TEST_ADMIT_WAIT", "r_mid:20000"),
        ("CVERIF_TEST_ADMIT_WAITS", "1"),
        ("CVERIF_TIMING", "1"),
    ];
    let held = run(&image, &source, &args, &hooks);
    assert!(
        held.took >= Duration::from_millis(2000) && held.took < Duration::from_secs(300),
        "{:?}",
        held.took
    );
    assert_eq!(held.said(), plain.said(), "{}\n{}", held.out, held.err);
    assert_eq!(held.timeless(), plain.timeless());
    let made = passes(&held.err);
    assert_eq!(made.len(), 2, "{}", held.err);
    let text = std::fs::read_to_string(&log).unwrap();
    // (Where the first part did get to its first round: on any machine but one that takes
    // two seconds for four functions of a few instructions.)
    if made[0].first().is_some_and(|round| round.0 > 0) && made[1][0].1 > 0 {
        assert_eq!(made[1][0].0, made[1][0].1, "{}", held.err);
        let results = done(&text, "r_top");
        assert_eq!(results.len(), 2, "{text}");
        assert!(!results[0].contains("\"worker\":"), "{text}");
        assert!(
            results[1].contains("\"status\":\"proved\"") && results[1].contains("\"worker\":"),
            "{text}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// A check that its share of the time left cut short is made once more with the function's
/// own limit when the rounds have settled.  Where the first part's time is over by then,
/// that is done after the other functions too: here every check has no time at all as its
/// share and the first part ends after its first round, with every result naming a share,
/// and the report is that of a run where no check was cut.
#[test]
fn a_check_its_share_cut_short_in_the_first_part_is_made_again_after_the_other_functions() {
    let Some((d, image, source)) = rounds("resume-share") else {
        return;
    };
    let args = ["--time-limit", "600", "--timeout", "3600"];
    let plain = run(&image, &source, &args, &[]);
    for (name, verdict) in ROUNDS {
        assert!(plain.line(name).starts_with(verdict), "{name}: {}", plain.out);
    }
    let hooks = [("CVERIF_CT_SHARE_MS", "0"), ("CVERIF_CT_CUT_AFTER", "1,")];
    let shared = run(&image, &source, &args, &hooks);
    assert_eq!(shared.said(), plain.said(), "{}\n{}", shared.out, shared.err);
    assert_eq!(shared.timeless(), plain.timeless());
    let _ = std::fs::remove_dir_all(&d);
}

/// A check that the clock cut in the first part is made again after the other functions
/// like the others, and keeps what it had found where the run cannot make it again: here
/// every check has no time at all as its share, the first part ends after its first round,
/// and the checks made again have no time for any round.  Each helper has the result of the
/// check that its share cut short, which names the share, and not that of a check that was
/// never made; nothing reads as if the check had been made.  It is the report of the run
/// where the checks made again stop after the same round as those of the first part.
#[test]
fn a_check_the_clock_cut_in_the_first_part_keeps_its_result_where_it_is_not_made_again() {
    let Some((d, image, source)) = marked("resume-kept") else {
        return;
    };
    let args = ["--time-limit", "600", "--timeout", "3600"];
    let hooks = |after: &'static str| [("CVERIF_CT_SHARE_MS", "0"), ("CVERIF_CT_CUT_AFTER", after)];
    let cut = run(&image, &source, &args, &hooks("1,0"));
    for (helper, caller) in [("h_fold", "ct_fold"), ("h_index", "leak_index")] {
        let (line, entry) = (cut.line(helper), cut.entry(helper));
        assert!(line.starts_with("BOUNDED") && line.contains(" 0 paths "), "{}", cut.out);
        assert!(
            entry.contains("\"detail\":\"time limit (a share of the time left under --timeout: 0.0 s of the 600 s of"),
            "{entry}"
        );
        let note = format!(
            "[constant time not checked: time limit reached before any path was explored, for the secrets of caller \
             {caller}]"
        );
        assert!(line.contains(&note) && !line.contains("checked for caller"), "{line}");
        // (Its own check was made, and took the helper's for one that would end.)
        let rests = format!(
            "constant time not established: no time left under --timeout to settle the checks of its callers and \
             callees (not settled: {helper})"
        );
        let line = cut.line(caller);
        assert!(line.starts_with("INCONCLUSIVE") && line.ends_with(&rests), "{line}");
    }
    assert!(!cut.out.contains("CT-VIOLATION"), "{}", cut.out);
    let same = run(&image, &source, &args, &hooks("1,1"));
    assert_eq!(cut.said(), same.said(), "{}\n{}", cut.out, cut.err);
    assert_eq!(cut.timeless(), same.timeless());
    let _ = std::fs::remove_dir_all(&d);

    // With a helper whose source says something else, the difference is found all the same,
    // and the helper its caller's check did not reach is not constant time for it: the
    // check that was cut, which keeps its result, is the one of the function above them.
    let Some((d, image, source)) = rounds("resume-kept-differs") else {
        return;
    };
    let other = differing(&d, &source);
    let cut = run(&image, &other, &args, &hooks("1,0"));
    assert!(cut.line("c_leaf").starts_with("MISMATCH"), "{}", cut.out);
    let line = cut.line("c_top");
    let note = "[constant time not checked: time limit reached before any path was explored, for the secrets of \
                caller ct_deep; not checked either, for the secrets it may give them: c_mid, c_leaf]";
    assert!(line.starts_with("BOUNDED") && line.contains(note), "{}", cut.out);
    for name in ["c_leaf", "c_mid", "c_top", "ct_deep"] {
        let line = cut.line(name);
        assert!(
            !line.contains("[constant time]") && !line.contains("[constant time, checked"),
            "{}",
            cut.out
        );
    }
    let same = run(&image, &other, &args, &hooks("1,1"));
    assert_eq!(cut.said(), same.said(), "{}\n{}", cut.out, cut.err);
    assert_eq!(cut.timeless(), same.timeless());
    let _ = std::fs::remove_dir_all(&d);
}

/// A marked function that gives its secret to a helper with 2^10 paths, and a function
/// that is not marked.  The check of the helper explores every path: it takes hundreds of
/// milliseconds, where the other checks of these tests take one or two.
fn long_helper(test: &str) -> Option<(PathBuf, PathBuf, PathBuf)> {
    long_helper_of(test, 10, false)
}

/// The corpus of `long_helper` with a helper of 2^`conditions` paths.  With `lookup`, the
/// helper first looks up a table with the secret, before its conditions: every path of it
/// has the violation, and the check finds it on the first one it follows.
fn long_helper_of(test: &str, conditions: u32, lookup: bool) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let d = dir(test);
    let source = d.join("long.c");
    let mut text = String::from(
        "#include <stdint.h>\n#include \"cverif.h\"\n\n#if defined(__clang__) || defined(__CVERIF__)\n#define NI \
         __attribute__((noinline))\n#else\n#define NI __attribute__((noipa))\n#endif\n\nstatic const uint8_t \
         tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};\n\nNI void h_long(uint32_t *s, const \
         uint32_t *k, uint32_t p)\n{\n",
    );
    if lookup {
        text.push_str("    s[7] ^= tbl[k[0] & 15];\n");
    }
    branches(&mut text, conditions);
    text.push_str(
        "}\n\nCT void ct_long(uint32_t *s, SECRET const uint32_t *k, uint32_t p)\n{\n    h_long(s, k, p);\n}\n\nuint32_t \
         quick(uint32_t a, uint32_t b) { return (a ^ b) + (a & 3); }\n",
    );
    std::fs::write(&source, text).unwrap();
    let image = link(&source, "-O1", "ct_long")?;
    Some((d, image, source))
}

/// The end of the first part can also come while a check is made.  That check then has
/// what it had found by then as its result, and where the rounds settle with it nothing
/// else says that the time ran out.  It is made again after the other functions too.  Here
/// the first part lasts a hundred milliseconds and the check of the helper takes several
/// times that: its share cuts it short, and the end of the first part then cuts the attempt
/// it has with the function's own limit.  The report is that of a run that nothing
/// disturbs, where the helper is constant time for its caller.
/// (A machine that makes the check within the first part cuts nothing: the same report.)
///
/// The helper is verified as a function once, by a worker: by the one that the checks left
/// idle in the first part, whose result is the one the checks made again start from, or,
/// had none started it by the end of the first part, before those checks.
#[test]
fn a_check_in_progress_at_the_end_of_the_first_part_is_made_again_after_the_other_functions() {
    let Some((d, image, source)) = long_helper("resume-struck") else {
        return;
    };
    let log = d.join("progress");
    let args = [
        "--time-limit",
        "600",
        "--timeout",
        "3600",
        "--progress",
        log.to_str().unwrap(),
    ];
    let plain = run(&image, &source, &args, &[]);
    let helper = plain.line("h_long");
    assert!(
        helper.starts_with("PROVED")
            && helper.contains(" 1024 paths ")
            && helper.contains("[constant time, checked for caller ct_long]"),
        "{}",
        plain.out
    );
    let line = plain.line("ct_long");
    assert!(
        line.starts_with("PROVED") && line.contains("[constant time]"),
        "{}",
        plain.out
    );
    // (The first part ends on the check in progress where the last of its rounds had that
    // check to make.  On a machine at work on other things it may end sooner, between two
    // rounds, which is the case of other tests: a few runs, so that this one is seen.)
    let hooks = [("CVERIF_TEST_FIRST_PART_MS", "100"), ("CVERIF_TIMING", "1")];
    for _ in 0..4 {
        let cut = run(&image, &source, &args, &hooks);
        assert_eq!(cut.said(), plain.said(), "{}\n{}", cut.out, cut.err);
        assert_eq!(cut.timeless(), plain.timeless());
        let text = std::fs::read_to_string(&log).unwrap();
        let by_a_worker = |line: &&str| line.contains("\"worker\":");
        assert_eq!(
            done(&text, "h_long").into_iter().filter(by_a_worker).count(),
            1,
            "{text}"
        );
        let made = passes(&cut.err);
        if made.len() == 2 && made[0].last().is_some_and(|round| round.0 > 0) {
            break;
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The image of `rounds` as raw bytes with the list of its symbols, in which the last
/// helper of each chain has one more copy: the same code at a second address, under the
/// same name.  Each copy is verified, and checked as the function is.  With the image and
/// the source: the list, and the names of the copies in a report.
fn copies(test: &str) -> Option<(PathBuf, PathBuf, PathBuf, PathBuf, Vec<String>)> {
    let (d, linked, source) = rounds(test)?;
    if !["arm-none-eabi-objcopy", "arm-none-eabi-nm"]
        .iter()
        .all(|tool| toolchain::installed(tool))
    {
        return None;
    }
    let tool = |command: &mut Command| {
        let out = command.output().expect("run a binary utility");
        assert!(
            out.status.success(),
            "{command:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let image = d.join("copies.bin");
    tool(
        Command::new("arm-none-eabi-objcopy")
            .args(["-O", "binary", "-j", ".text", "-j", ".rodata"])
            .arg(&linked)
            .arg(&image),
    );
    let mut bytes = std::fs::read(&image).unwrap();
    // (The symbols that have a size: the functions and the table.)
    let listed = tool(Command::new("arm-none-eabi-nm").args(["-S", "-n"]).arg(&linked));
    let mut symbols: Vec<String> = (listed.lines())
        .filter(|l| l.split_whitespace().count() == 4)
        .map(str::to_string)
        .collect();
    const BASE: usize = 0x10000;
    let mut names = Vec::new();
    for name in ["c_leaf", "r_leaf"] {
        let line = (symbols.iter())
            .find(|l| l.ends_with(&format!(" T {name}")))
            .unwrap_or_else(|| panic!("{name} in\n{listed}"));
        let number = |k: usize| usize::from_str_radix(line.split_whitespace().nth(k).unwrap(), 16).unwrap();
        let (at, size) = (number(0), number(1));
        // (Aligned as the function is: a load of a constant kept after the code reads the
        // same word in the copy.)
        while (BASE + bytes.len()) % 4 != at % 4 {
            bytes.push(0);
        }
        let copy = BASE + bytes.len();
        bytes.extend_from_within(at - BASE..at - BASE + size);
        symbols.push(format!("{copy:08x} {size:08x} T {name}"));
        names.push(format!("{name} @ {copy:#x}"));
    }
    std::fs::write(&image, bytes).unwrap();
    let list = d.join("copies.nm");
    std::fs::write(&list, symbols.join("\n") + "\n").unwrap();
    Some((d, image, source, list, names))
}

/// A function that the image has more than once is checked at each address, and the
/// checks of its copies are made again like the others: whichever round the first part
/// ends after, the report is that of a run that nothing disturbs, with the copy of the
/// helper that is constant time and the copy of the one that is not.  A copy that the first
/// part had checked is verified as a function before its checks are made again, like the
/// helper it is a copy of: the progress log has it once, by a worker.  Where the deadline
/// cuts the checks made again, the report is that of a run with one queue cut there.
#[test]
fn the_checks_of_the_copies_of_a_function_are_made_after_the_other_functions_too() {
    let Some((d, image, source, list, names)) = copies("resume-copies") else {
        return;
    };
    let log = d.join("progress");
    let raw = [
        "--cpu",
        "cortex-m3",
        "--base",
        "0x10000",
        "--symbols",
        list.to_str().unwrap(),
    ];
    let one: Vec<&str> = raw.iter().copied().chain(["--time-limit", "600"]).collect();
    let args: Vec<&str> = (one.iter().copied())
        .chain(["--timeout", "3600", "--progress", log.to_str().unwrap()])
        .collect();
    let line = |r: &Run, name: &str| -> String {
        let found = r.out.lines().find(|l| l.contains(name));
        found
            .unwrap_or_else(|| panic!("no line for {name} in\n{}", r.out))
            .to_string()
    };
    let plain = run(&image, &source, &args, &[]);
    for (name, verdict) in ROUNDS {
        assert!(plain.line(name).starts_with(verdict), "{name}: {}", plain.out);
    }
    let clean = line(&plain, &names[0]);
    assert!(
        clean.starts_with("PROVED") && clean.contains("[constant time, checked for caller c_mid]"),
        "{}",
        plain.out
    );
    assert!(line(&plain, &names[1]).starts_with("CT-VIOLATION"), "{}", plain.out);
    // (The last helpers are given the secret in the third round.)
    for ended in [0, 2, 3, 4] {
        let after = format!("{ended},");
        let cut = run(&image, &source, &args, &[("CVERIF_CT_CUT_AFTER", &after)]);
        assert_eq!(cut.said(), plain.said(), "after {ended}: {}\n{}", cut.out, cut.err);
        assert_eq!(cut.timeless(), plain.timeless(), "after {ended}");
        let text = std::fs::read_to_string(&log).unwrap();
        for name in &names {
            let results = done(&text, name);
            assert_eq!(results.len(), 1, "after {ended}, {name}: {text}");
            assert!(
                results[0].contains("\"status\":\"proved\"") && results[0].contains("\"worker\":"),
                "after {ended}: {text}"
            );
        }
    }
    for (first, again) in [(1, 3), (3, 1), (4, 2)] {
        let after = format!("{first},{again}");
        let cut = run(&image, &source, &args, &[("CVERIF_CT_CUT_AFTER", &after)]);
        let rounds = first.max(again).to_string();
        let same = run(&image, &source, &one, &[("CVERIF_CT_CUT_AFTER", &rounds)]);
        assert_eq!(cut.said(), same.said(), "{after}: {}\n{}", cut.out, cut.err);
        assert_eq!(cut.timeless(), same.timeless(), "{after}");
        assert!(
            !line(&cut, &names[0]).contains("[constant time"),
            "{after}: {}",
            cut.out
        );
        assert!(
            !line(&cut, &names[1]).starts_with("CT-VIOLATION"),
            "{after}: {}",
            cut.out
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// How many paths the report of `r` says that function `name` explored and proved.
fn paths(r: &Run, name: &str) -> u32 {
    let words: Vec<&str> = r.line(name).split_whitespace().collect();
    let at = words.iter().position(|w| *w == "paths").expect("a count of paths");
    words[at - 1].parse().expect("a count of paths")
}

/// A check that the clock cut in the first part of the run, and that the clock cuts again
/// where it is made again after the other functions, before it has explored as much, keeps
/// what the first part had found (issue #237): made again with less time than it had, a
/// check does not lose what it found.  The rule (`earlier_stands` in `ct_hooks.rs`) had a
/// unit test only; the cuts are made here, in the run.
///
/// `CVERIF_CT_CUT_AFTER=h_long:k,h_long:j` makes the deadline fall on the check of `h_long`
/// when it has explored `k` paths in the first part, and `j` where the check is made again:
/// the cuts are where the test puts them, on any machine.  (The check follows its paths in
/// rounds, to a greater depth each time; the paths the report counts are those of the last
/// round, so they are fewer than the hook's.)
///
/// * cut again after fewer paths, the report is the one of the run whose second pass had
///   no time at all: the first part's result, to the letter;
/// * cut again after more, it is what the second pass found, as that pass alone finds it;
/// * not cut again, it is the report of the run that nothing cut;
/// * and no run that was cut claims what the whole run does not: no line of the helper or
///   of its caller says `[constant time` on what a shorter exploration found.
#[test]
fn a_check_cut_again_after_fewer_paths_keeps_what_the_first_part_found() {
    let Some((d, image, source)) = long_helper_of("recut-paths", 7, false) else {
        return;
    };
    let args = ["--time-limit", "600", "--timeout", "3600"];
    let cut = |after: &str| run(&image, &source, &args, &[("CVERIF_CT_CUT_AFTER", after)]);
    let plain = run(&image, &source, &args, &[]);
    let helper = plain.line("h_long");
    assert!(
        helper.starts_with("PROVED")
            && helper.contains(" 128 paths ")
            && helper.contains("[constant time, checked for caller ct_long]"),
        "{}",
        plain.out
    );
    assert!(plain.line("ct_long").contains("[constant time]"), "{}", plain.out);

    // The first part cut on the check, and no time to make it again: what the first part
    // had found is the result.
    let first = cut("h_long:150,0");
    let explored = paths(&first, "h_long");
    assert!(0 < explored && explored < 128, "{}", first.out);
    // (The same check where only the rounds made again make it: cut sooner, and later.)
    let (sooner, later) = (cut("0,h_long:100"), cut("0,h_long:200"));
    let (fewer, more) = (paths(&sooner, "h_long"), paths(&later, "h_long"));
    assert!(0 < fewer && fewer < explored, "{fewer} of {explored}: {}", sooner.out);
    assert!(explored < more && more < 128, "{more} for {explored}: {}", later.out);

    let again = cut("h_long:150,h_long:100");
    assert_eq!(paths(&again, "h_long"), explored, "{}", again.out);
    assert_eq!(again.said(), first.said(), "{}\n{}", again.out, again.err);
    assert_eq!(again.timeless(), first.timeless());

    let longer = cut("h_long:150,h_long:200");
    assert_eq!(paths(&longer, "h_long"), more, "{}", longer.out);
    assert_eq!(longer.said(), later.said(), "{}\n{}", longer.out, longer.err);
    assert_eq!(longer.timeless(), later.timeless());

    let whole = cut("h_long:150,");
    assert_eq!(whole.said(), plain.said(), "{}\n{}", whole.out, whole.err);
    assert_eq!(whole.timeless(), plain.timeless());

    for (at, r) in [
        ("150,0", &first),
        ("0,100", &sooner),
        ("0,200", &later),
        ("150,100", &again),
        ("150,200", &longer),
    ] {
        assert!(claims_what_the_whole_run_does(r, &plain, at).is_empty(), "{at}");
        for name in ["h_long", "ct_long"] {
            let line = r.line(name);
            assert!(line.starts_with("INCONCLUSIVE"), "{at}: {line}");
            assert!(!line.contains("[constant time"), "{at}: {line}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The same where the first part had a verdict: the check of the helper found the lookup
/// that depends on the secret on the first path it followed, and the clock cut it after
/// that, before any path was explored to the end of its round.  Made again after the other
/// functions and cut at once, the check has found nothing, and has explored as many paths
/// as the first (none): the verdict of the first part stands because it is one, which a
/// result that the clock decided does not replace (issue #237).
///
/// The report then says of the helper what it says where the check is not made again: the
/// violation, not confirmed, since the rounds were cut.  The run that nothing cut reports
/// it as a violation, and the caller for it; no run that was cut reports more than that
/// one, and none says `[constant time`.
#[test]
fn a_check_cut_again_keeps_the_verdict_the_first_part_had() {
    let Some((d, image, source)) = long_helper_of("recut-verdict", 6, true) else {
        return;
    };
    let args = ["--time-limit", "600", "--timeout", "3600"];
    let cut = |after: &str| run(&image, &source, &args, &[("CVERIF_CT_CUT_AFTER", after)]);
    let plain = run(&image, &source, &args, &[]);
    let found = "the address of a 1-byte load depends on secrets at ";
    let helper = plain.line("h_long");
    assert!(
        helper.starts_with("CT-VIOLATION") && helper.contains(" 64 paths ") && helper.contains(found),
        "{}",
        plain.out
    );
    let gives = "gives secrets to h_long, which is not constant time for the secrets its callers give it";
    let caller = plain.line("ct_long");
    assert!(
        caller.starts_with("CT-VIOLATION") && caller.contains(gives),
        "{}",
        plain.out
    );

    let first = cut("h_long:5,0");
    let line = first.line("h_long");
    let unconfirmed = format!(
        "constant time not established: no time left under --timeout to settle the checks of its callers and \
         callees (not confirmed: {found}"
    );
    assert!(
        line.starts_with("INCONCLUSIVE") && line.contains(&unconfirmed),
        "{}",
        first.out
    );
    assert_eq!(paths(&first, "h_long"), 0, "{}", first.out);
    // (Where only the rounds made again make the check, cut at once: nothing was found.)
    let alone = cut("0,h_long:0");
    let line = alone.line("h_long");
    assert!(
        line.starts_with("BOUNDED")
            && line.contains("[constant time not checked: time limit reached before any path was explored")
            && !line.contains(found),
        "{}",
        alone.out
    );
    assert_eq!(paths(&alone, "h_long"), 0, "{}", alone.out);

    let again = cut("h_long:5,h_long:0");
    assert_eq!(again.said(), first.said(), "{}\n{}", again.out, again.err);
    assert_eq!(again.timeless(), first.timeless());

    let whole = cut("h_long:5,");
    assert_eq!(whole.said(), plain.said(), "{}\n{}", whole.out, whole.err);
    assert_eq!(whole.timeless(), plain.timeless());

    for (at, r) in [("5,0", &first), ("0,0", &alone), ("5,0 again", &again)] {
        assert!(claims_what_the_whole_run_does(r, &plain, at).is_empty(), "{at}");
        assert!(!r.out.contains("CT-VIOLATION"), "{at}: {}", r.out);
        for name in ["h_long", "ct_long"] {
            assert!(!r.line(name).contains("[constant time]"), "{at}: {}", r.out);
            assert!(!r.line(name).contains("[constant time,"), "{at}: {}", r.out);
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// What the progress log `log` of a run has for each result of its report, in the order of
/// the report: the name, how many times the result has its two lines, and whether a worker
/// wrote the last of them.  A result is a function or a further copy of one, by its name
/// and address, which the log and the JSON report write alike.
///
/// The log is one round of lines and its `end`.  Every line is the `start` or the `done` of
/// a result the report has, and a `done` follows the `start` of its result, by the same
/// worker or by none, with no other line about that result between the two.
fn pairs(log: &str, r: &Run) -> Vec<(String, usize, bool)> {
    let subject = |fields: &str| -> String {
        let key = ",\"address\":";
        let at = fields.find(key).unwrap_or_else(|| panic!("no address in {fields}")) + key.len();
        let digits = fields[at..].chars().take_while(char::is_ascii_digit).count();
        fields[..at + digits].to_string()
    };
    let worker = |line: &str| line.rsplit_once(",\"worker\":").map(|w| w.1.to_string());
    let results: Vec<String> = (r.json.lines())
        .filter_map(|l| l.trim_start().strip_prefix("{\"name\":"))
        .filter(|l| l.contains(",\"status\":"))
        .map(|l| subject(&format!("\"name\":{l}")))
        .collect();
    let mut running: HashMap<String, Option<String>> = HashMap::new();
    let mut ended: HashMap<String, (usize, bool)> = HashMap::new();
    let mut lines = log.lines();
    assert_eq!(lines.next_back(), Some("{\"event\":\"end\"}"), "{log}");
    for line in lines.filter(of_a_result) {
        if let Some(fields) = line.strip_prefix("{\"event\":\"start\",") {
            let result = subject(fields);
            assert!(results.contains(&result), "a line for no result: {line}\n{}", r.out);
            let before = running.insert(result, worker(line));
            assert!(before.is_none(), "started while it runs: {line}\n{log}");
        } else if let Some(fields) = line.strip_prefix("{\"event\":\"done\",") {
            let result = subject(fields);
            let by = (running.remove(&result)).unwrap_or_else(|| panic!("ends unstarted: {line}\n{log}"));
            assert_eq!(by, worker(line), "{line}\n{log}");
            let pairs = ended.entry(result).or_default();
            *pairs = (pairs.0 + 1, by.is_some());
        } else {
            panic!("{line}\n{log}");
        }
    }
    assert!(running.is_empty(), "{running:?}\n{log}");
    (results.into_iter())
        .map(|result| {
            let (pairs, worker) = ended.get(&result).copied().unwrap_or_default();
            (result.split('"').nth(3).unwrap().to_string(), pairs, worker)
        })
        .collect()
}

/// The progress log has every result of the report (issue #237): a consumer that counts the
/// `done` lines of a run reaches the number of its results.
///
/// A result that no worker verified as a function, because a check made for a caller that
/// gives it secrets settled it, has its two lines like any other, once, and they name no
/// worker.  Those are the further copies of the callees given secrets, in a run with a
/// deadline, whose marked functions and their callees go first; and under `--only`, the
/// callees the checks add to the functions of the run, and their copies.  They had none:
/// the log of a run of sixteen results had fourteen `done` lines, and the log of
/// `--only leak_deep`, with five results, had one.
///
/// Where the checks are made again after the other functions, a result that a worker
/// verifies then has its lines from that worker, and the others when the run has their
/// results: none has its lines for a result the run made once more than once.
#[test]
fn every_result_of_the_report_has_its_lines_in_the_progress_log() {
    let Some((d, image, source, list, copied)) = copies("progress-copies") else {
        return;
    };
    let log = d.join("progress");
    let raw = [
        "--cpu",
        "cortex-m3",
        "--base",
        "0x10000",
        "--symbols",
        list.to_str().unwrap(),
        "--time-limit",
        "600",
        "--progress",
        log.to_str().unwrap(),
    ];
    let logged = |args: &[&str], hooks: &[(&str, &str)]| {
        let _ = std::fs::remove_file(&log);
        let all: Vec<&str> = raw.iter().chain(args).copied().collect();
        let r = run(&image, &source, &all, hooks);
        let text = std::fs::read_to_string(&log).unwrap();
        let pairs = pairs(&text, &r);
        assert!(pairs.iter().all(|p| p.1 > 0), "{pairs:?}\n{text}\n{}", r.out);
        (pairs, text, r)
    };
    let marked = ["leak_deep", "ct_deep", "leak_own", "leak_gives"];
    let apart = |name: &str| marked.contains(&name) || name.starts_with("app_");
    let is_copy = |name: &str| copied.iter().any(|c| c == name);

    // With one queue, every function and copy is verified by a worker.
    let (pairs, text, _) = logged(&[], &[]);
    assert_eq!(pairs.len(), ROUNDS.len() + copied.len());
    assert!(pairs.iter().all(|p| p.1 == 1 && p.2), "{pairs:?}\n{text}");

    // With a deadline, the helpers given secrets are settled by the checks made for the
    // marked functions (or verified by a worker that those checks leave idle), and their
    // copies by those checks alone.
    let (pairs, text, whole) = logged(&["--timeout", "3600"], &[]);
    assert_eq!(pairs.len(), ROUNDS.len() + copied.len());
    assert_eq!(
        (text.lines().filter(of_a_result))
            .filter(|l| l.contains("\"event\":\"done\""))
            .count(),
        pairs.len()
    );
    for (name, n, worker) in &pairs {
        assert_eq!(*n, 1, "{name}: {text}");
        assert!(!apart(name) || *worker, "{name}: {text}");
        assert!(!is_copy(name) || !*worker, "{name}: {text}");
    }
    for name in &copied {
        let line = done(&text, name)[0];
        let verdict = match name.starts_with("c_leaf") {
            true => "\"status\":\"proved\"",
            false => "\"status\":\"ct-violation\"",
        };
        assert!(line.contains(verdict), "{line}");
    }
    // They have them once those checks are settled, as the helpers have, and not only when
    // the log ends: before a function of the later queue that waits to start is done.
    let wait = [("CVERIF_TEST_ADMIT_WAIT", "app_sum:600")];
    let (pairs, text, waited) = logged(&["--timeout", "3600"], &wait);
    assert_eq!(waited.said(), whole.said());
    assert!(pairs.iter().all(|p| p.1 == 1), "{pairs:?}\n{text}");
    let at = |name: &str| text.lines().position(|l| l == done(&text, name)[0]).unwrap();
    for name in &copied {
        assert!(at(name) < at("app_sum"), "{name}: {text}");
    }

    // Where the first part is cut and the checks are made again after the other functions,
    // each copy is verified by a worker, as its function is, and has its lines from it:
    // once.  The report is that of the run that nothing cut.
    for ended in 0..5 {
        let after = format!("{ended},");
        let (pairs, text, cut) = logged(&["--timeout", "3600"], &[("CVERIF_CT_CUT_AFTER", &after)]);
        assert_eq!(cut.said(), whole.said(), "after {ended}");
        for (name, n, worker) in &pairs {
            assert!(!is_copy(name) || (*n == 1 && *worker), "after {ended}, {name}: {text}");
            assert!(!apart(name) || (*n == 1 && *worker), "after {ended}, {name}: {text}");
            assert!(*n <= 2 && (*n == 1 || *worker), "after {ended}, {name}: {text}");
        }
    }
    // Cut in both passes, with the checks of the second not made for want of time: the
    // copies that no worker verified have their lines all the same, once.
    for (first, again) in [(0, 0), (1, 1), (3, 1), (2, 4)] {
        let after = format!("{first},{again}");
        let (pairs, text, _) = logged(&["--timeout", "3600"], &[("CVERIF_CT_CUT_AFTER", &after)]);
        assert_eq!(pairs.len(), ROUNDS.len() + copied.len(), "{after}: {text}");
        for (name, n, _) in &pairs {
            assert!(!is_copy(name) || *n == 1, "{after}, {name}: {text}");
        }
    }

    // `--only`: the callees that the checks of the function add to the results, and the
    // copy of one, in a run with one queue and in one with a deadline and a function for
    // the later queue.
    let added = ["r_top", "r_mid", "r_leaf", copied[1].as_str()];
    for (args, results) in [
        (&["--only", "leak_deep"][..], 5),
        (&["--only", "leak_deep", "--timeout", "3600"], 5),
        (&["--only", "leak_deep", "--only", "app_sum", "--timeout", "3600"], 6),
    ] {
        let (pairs, text, r) = logged(args, &[]);
        assert_eq!(pairs.len(), results, "{args:?}: {}", r.out);
        assert_eq!(pairs[0], ("leak_deep".to_string(), 1, true), "{args:?}: {text}");
        for name in added {
            let found = pairs.iter().find(|p| p.0 == name);
            assert_eq!(found.map(|p| (p.1, p.2)), Some((1, false)), "{args:?}, {name}: {text}");
        }
        assert!(r.line("r_leaf").starts_with("CT-VIOLATION"), "{args:?}: {}", r.out);
        assert!(
            done(&text, "r_leaf")[0].contains("\"status\":\"ct-violation\""),
            "{text}"
        );
    }
    // The same where the first part is cut, whether the checks are made again to their end
    // or cut again: what they add has its lines once, with the result the run keeps.
    let two = ["--only", "leak_deep", "--only", "app_sum", "--timeout", "3600"];
    for (after, results) in [("1,", 6), ("0,", 6), ("1,1", 4), ("0,0", 3), ("2,3", 6)] {
        let (pairs, text, r) = logged(&two, &[("CVERIF_CT_CUT_AFTER", after)]);
        assert_eq!(pairs.len(), results, "{after}: {}", r.out);
        for (name, n, worker) in &pairs {
            assert_eq!(*n, 1, "{after}, {name}: {text}");
            assert_eq!(*worker, apart(name), "{after}, {name}: {text}");
        }
        // (The line of a result is what its own check found, as that of a function is what
        // its verification gave: the lookup in `r_leaf`, where the checks reached it, and
        // nothing of a callee that is not constant time.)
        if results == 6 {
            assert!(r.line("r_mid").starts_with("CT-VIOLATION"), "{after}: {}", r.out);
            assert!(
                done(&text, "r_mid")[0].contains("\"status\":\"proved\""),
                "{after}: {text}"
            );
            assert!(
                done(&text, "r_leaf")[0].contains("\"status\":\"ct-violation\""),
                "{after}: {text}"
            );
            assert!(
                done(&text, &copied[1])[0].contains("\"status\":\"ct-violation\""),
                "{after}: {text}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// A helper that two marked functions give a secret to, one of them through three other
/// helpers: `top` gives `mid` its secret as the first argument, in the first round, and the
/// secret of `top2` only reaches the second argument of `mid` in the fourth, through `v3`,
/// `v2` and `via`.  `mid` looks up a table with it: every function here is a violation but
/// `app_next`, and until the fourth round `mid` is constant time for all it was checked
/// for.
const SHARED: &str = "#include <stdint.h>
#include \"cverif.h\"

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

NI uint32_t mid(uint32_t a, uint32_t b)
{
    return (a ^ tbl[b & 15]) * 0x9e3779b9u + (a >> 3);
}

NI uint32_t via(uint32_t a, uint32_t b)
{
    return mid(a, b) + 1;
}

NI uint32_t v2(uint32_t a, uint32_t b)
{
    return via(a, b) + 2;
}

NI uint32_t v3(uint32_t a, uint32_t b)
{
    return v2(a, b) + 3;
}

CT uint32_t top(SECRET uint32_t k, uint32_t x)
{
    return mid(k, x);
}

CT uint32_t top2(uint32_t x, SECRET uint32_t k)
{
    return v3(x, k) ^ 5;
}

uint32_t app_next(uint32_t x)
{
    return x + 1;
}
";

/// `SHARED` linked.
fn shared(test: &str) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let d = dir(test);
    let source = d.join("shared.c");
    std::fs::write(&source, SHARED).unwrap();
    let image = link(&source, "-Os", "top")?;
    Some((d, image, source))
}

/// A marked function, `wide`, whose secret goes to `w_near`, from there to `w_far`, and
/// from there to ten helpers, `w0` to `w9`, the last of which looks up a table with it:
/// all of them are violations, found in the third round.
fn wide(test: &str) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let d = dir(test);
    let source = d.join("wide.c");
    let mut text = String::from(
        "#include <stdint.h>\n#include \"cverif.h\"\n\n#if defined(__clang__) || defined(__CVERIF__)\n#define NI \
         __attribute__((noinline))\n#else\n#define NI __attribute__((noipa))\n#endif\n\nstatic const uint8_t tbl[16] = \
         {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};\n\n",
    );
    for i in 0..9 {
        text.push_str(&format!(
            "NI uint32_t w{i}(uint32_t s)\n{{\n    return (s ^ {i}) * 0x9e3779b9u + (s >> {});\n}}\n\n",
            i + 1
        ));
    }
    text.push_str("NI uint32_t w9(uint32_t s)\n{\n    return tbl[s & 15];\n}\n\n");
    let calls: Vec<String> = (0..10).map(|i| format!("w{i}(s)")).collect();
    text.push_str(&format!(
        "NI uint32_t w_far(uint32_t a, uint32_t s)\n{{\n    return a + {};\n}}\n\n",
        calls.join(" + ")
    ));
    text.push_str(
        "NI uint32_t w_near(uint32_t a, uint32_t s)\n{\n    return w_far(a ^ 1, s) + 1;\n}\n\nCT uint32_t \
         wide(SECRET uint32_t k, uint32_t x)\n{\n    return w_near(x, k) * 3;\n}\n\nuint32_t app_next(uint32_t \
         x)\n{\n    return x + 1;\n}\n",
    );
    std::fs::write(&source, text).unwrap();
    let image = link(&source, "-Os", "wide")?;
    Some((d, image, source))
}

/// A marked function, `leak_top`, that gives its secret to a marked function that is not
/// constant time in its own code, `leak_mid`, which leaves the secret in memory through a
/// helper.  That it does is known once the helper was checked (the first round) and
/// `leak_mid` again with that (the second): only then is `leak_top` to be checked again, in
/// the third round.  `RETURNED`: what `leak_mid` returns, the table lookup that makes it a
/// violation.
const LATE: &str = "#include <stdint.h>
#include \"cverif.h\"

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};
uint32_t kept;

NI void h_keep(uint32_t s)
{
    kept = s;
}

NI CT uint32_t leak_mid(SECRET uint32_t k)
{
    h_keep(k);
    return RETURNED;
}

CT uint32_t leak_top(SECRET uint32_t k)
{
    return leak_mid(k) ^ 5;
}

uint32_t app_next(uint32_t x)
{
    return x + 1;
}
";

/// The lookup of `LATE`, and what `leak_mid` returns where it is constant time instead.
const LOOKUP: &str = "tbl[k & 15]";
const NO_LOOKUP: &str = "(k * 0x9e3779b9u + 7)";

/// The corpus of `LATE`, `leak_mid` returning `returned`, linked.
fn late(test: &str, returned: &str) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let d = dir(test);
    let source = d.join("late.c");
    std::fs::write(&source, LATE.replace("RETURNED", returned)).unwrap();
    let image = link(&source, "-Os", "leak_top")?;
    Some((d, image, source))
}

/// The lines of the functions of a report, by name, without their times.
fn lines(r: &Run) -> Vec<(String, String)> {
    (r.said().into_iter())
        .filter(|l| l.contains(" paths "))
        .map(|l| (l.split_whitespace().nth(1).expect("a name").to_string(), l))
        .collect()
}

/// The callers a JSON entry says the function was checked for.
fn checked_for(entry: &str) -> Vec<&str> {
    let Some((_, rest)) = entry.split_once("\"checked_for\":[") else {
        return Vec::new();
    };
    let list = rest.split(']').next().unwrap();
    list.split(',').map(|n| n.trim_matches('"')).collect()
}

/// The functions that the results of a report name as not checked for the secrets another
/// may give them: the lists of the JSON entries, and those of the notes and of the lines of
/// further violations (which have the first eight, and how many more).
fn named(r: &Run) -> Vec<String> {
    let mut all = Vec::new();
    for (_, rest) in r
        .json
        .match_indices("\"callees_not_checked\":[")
        .map(|m| r.json.split_at(m.0 + m.1.len()))
    {
        let list = rest.split(']').next().unwrap();
        all.extend(list.split(',').map(|n| n.trim_matches('"').to_string()));
    }
    let said = "for the secrets it may give them: ";
    for (_, rest) in r.json.match_indices(said).map(|m| r.json.split_at(m.0 + m.1.len())) {
        let list = rest.split('"').next().unwrap();
        all.extend(list.split(", ").filter(|n| !n.ends_with(" more")).map(str::to_string));
    }
    all
}

/// What a run whose checks of callees were cut (`cut`, at `at`) may say, `plain` being the
/// run that nothing cut.  No result is better for the cut: the line of each function is
/// the one it has in `plain`, or it claims less.  So
///
/// * a violation is one of `plain`, in its words;
/// * a function reads `PROVED` and constant time only where it does in `plain`, and its
///   entry names no caller that the one of `plain` does not (a marked function may be
///   constant time for its own marks only, where `plain` has it checked for a caller too);
/// * any other line says that constant time was not checked, or not established, with a
///   claim that is `inconclusive`, or is the line of a function with no claim at all (one
///   that no check gave secrets to: verified as a function, which says nothing of its
///   timing);
/// * and a function of that last kind that `plain` did check for secrets is named: by the
///   result of a function that may give it some, as not checked for them.
///
/// Returns the functions that `cut` says are not constant time.
fn claims_what_the_whole_run_does(cut: &Run, plain: &Run, at: &str) -> Vec<String> {
    let whole = lines(plain);
    let constant_time = |line: &str| line.contains("[constant time") && !line.contains("[constant time not ");
    let mut violations = Vec::new();
    for (name, line) in lines(cut) {
        let said = (whole.iter().find(|l| l.0 == name)).unwrap_or_else(|| panic!("{at}: {name} in\n{}", plain.out));
        let entry = cut.entry(&name);
        for caller in checked_for(entry) {
            assert!(
                checked_for(plain.entry(&name)).contains(&caller),
                "{at}: {name} for {caller}:\n{}",
                cut.out
            );
        }
        if line.starts_with("CT-VIOLATION") {
            violations.push(name.clone());
        }
        if line == said.1 {
            continue;
        }
        assert!(!line.starts_with("CT-VIOLATION"), "{at}: {name}:\n{}", cut.out);
        if constant_time(&line) {
            assert!(
                line.starts_with("PROVED") && said.1.starts_with("PROVED") && constant_time(&said.1),
                "{at}: {name}:\n{}",
                cut.out
            );
        } else if entry.contains("\"constant_time\":") {
            assert!(
                entry.contains("\"constant_time\":{\"claim\":\"inconclusive\"")
                    && (line.contains("constant time not checked") || line.contains("constant time not established")),
                "{at}: {name}:\n{}",
                cut.out
            );
        } else if plain.entry(&name).contains("\"constant_time\":") {
            assert!(named(cut).contains(&name), "{at}: {name}:\n{}", cut.out);
        }
    }
    violations
}

/// The reports of the runs of a corpus whose checks of callees are cut after each number
/// of rounds, in one pass (`one`: no deadline) and, with a deadline (`two`), in the first
/// part of the run after `n` rounds and after the other functions after `m`, for every `n`
/// and `m`.  For each of them: `claims_what_the_whole_run_does`; the violations a run
/// reports are those of the run cut one round sooner, and more; and the run in two parts
/// says what the run in one pass says that is cut after as many rounds as the longer of
/// its two.  Returns the violations of the runs in one pass, by the number of rounds, the
/// last being that of the run that nothing cut.
fn cut_after_each_round(image: &Path, source: &Path, one: &[&str], two: &[&str], test: &str) -> Vec<Vec<String>> {
    let plain = run(image, source, one, &[]);
    // (The rounds that have checks to make: the one after them finds all settled.)
    let whole = run(image, source, two, &[("CVERIF_TIMING", "1")]);
    let rounds = passes(&whole.err);
    assert_eq!(rounds.len(), 1, "{test}: {}", whole.err);
    let settled = rounds[0].len() - 1;
    assert_eq!(whole.said(), plain.said(), "{test}");
    let mut reports = Vec::new();
    let mut all: Vec<Vec<String>> = Vec::new();
    for n in 0..=settled {
        let at = format!("{test}, after {n}");
        let cut = run(image, source, one, &[("CVERIF_CT_CUT_AFTER", &n.to_string())]);
        let violations = claims_what_the_whole_run_does(&cut, &plain, &at);
        if let Some(sooner) = all.last() {
            assert!(sooner.iter().all(|v| violations.contains(v)), "{at}: {}", cut.out);
        }
        all.push(violations);
        reports.push((cut.said(), cut.timeless()));
    }
    assert_eq!(reports[settled].0, plain.said(), "{test}");
    assert_eq!(reports[settled].1, plain.timeless(), "{test}");
    for n in 0..=settled {
        for m in 0..=settled {
            let after = format!("{n},{m}");
            let cut = run(image, source, two, &[("CVERIF_CT_CUT_AFTER", &after)]);
            let same = &reports[n.max(m)];
            assert_eq!(cut.said(), same.0, "{test}, after {after}: {}\n{}", cut.out, cut.err);
            assert_eq!(cut.timeless(), same.1, "{test}, after {after}");
        }
    }
    all
}

/// A violation that the checks established stands wherever the rounds of checks are cut
/// after it: it is a fact about the code, and a cut withdraws none.  A marked function
/// whose own check gives its secret to a marked function that is not constant time in its
/// own code is a violation by that alone, before any round, and reads so, in the words of
/// the run that nothing cut, also where its check was to be made again (a callee of it had
/// been checked meanwhile) and the time ran out first.  It read `constant time not checked`
/// there: in the corpus of `rounds`, `leak_gives` after no round and after one, beside the
/// violation of `leak_own`; and in the corpus of `late`, `leak_top` after two rounds, where
/// the runs cut after none and after one had reported it.  Its line of further violations
/// says that it was not checked again, and names what was not checked for it; so does that
/// of the function it gives the secret to, which a run with the time checks for more.
///
/// For every number of rounds the checks are cut after, in one pass and in the two parts of
/// a run under `--timeout`, no result is better for the cut and the violations reported are
/// those of the run cut sooner, and more (`cut_after_each_round`).  So nothing is a
/// violation that the whole run does not report: a function that gives its secret to one
/// that is constant time is never one, and says `constant time not checked` where its check
/// was not made again; and a function whose binary differs from its source is a mismatch,
/// whatever the cut, with nothing constant time through it.
#[test]
fn a_violation_that_was_established_stands_wherever_the_rounds_are_cut() {
    let one = ["--time-limit", "600"];
    let two = ["--time-limit", "600", "--timeout", "3600"];
    const AGAIN: &str =
        "also: further violations not checked: no time left under --timeout to check the function again";

    let Some((d, image, source)) = rounds("stands-rounds") else {
        return;
    };
    let violations = cut_after_each_round(&image, &source, &one, &two, "rounds");
    // (The chain of helpers three calls down is settled by the sixth round.)
    assert_eq!(violations.len(), 7, "{violations:?}");
    for found in &violations[..6] {
        assert_eq!(found, &["leak_own", "leak_gives"], "{violations:?}");
    }
    assert_eq!(violations[6].len(), 6, "{violations:?}");
    for n in ["0", "1"] {
        let cut = run(&image, &source, &one, &[("CVERIF_CT_CUT_AFTER", n)]);
        let line = cut.line("leak_gives");
        assert!(
            line.starts_with("CT-VIOLATION")
                && line.contains("gives secrets to leak_own, which is not constant time for the secrets its callers"),
            "after {n}: {}",
            cut.out
        );
        // (Its check was not made again: what it then gives its callees was not checked.)
        let also = format!("{AGAIN}; not checked either, for the secrets it may give them: g_leaf, leak_own");
        assert!(
            cut.out.lines().any(|l| l.trim_start() == also),
            "after {n}: {}",
            cut.out
        );
        let entry = cut.entry("leak_gives");
        assert!(
            entry.contains("\"rests_on\":[{\"name\":\"leak_own\",\"claim\":\"violation\"}]")
                && entry.contains(&format!("\"violations_cut_short\":\"{}", &also["also: ".len()..]))
                // (The list has every name, where the line has the first eight.)
                && entry.contains("\"callees_not_checked\":[\"g_leaf\",\"leak_own\"]"),
            "after {n}: {entry}"
        );
        // (Nor was the function it gives its secret to checked again, for what that gives.)
        assert!(cut.entry("leak_own").contains(&AGAIN["also: ".len()..]), "after {n}");
        assert!(
            cut.out.contains(" 2 violations (2 not all listed), "),
            "after {n}: {}",
            cut.out
        );
        // (The helper that was not checked for it says so, and is not constant time for it.)
        let helper = cut.line("g_leaf");
        assert!(
            helper.starts_with("INCONCLUSIVE") && helper.contains("constant time not checked"),
            "after {n}: {}",
            cut.out
        );
    }
    let _ = std::fs::remove_dir_all(&d);

    let Some((d, image, source)) = marked("stands-marked") else {
        return;
    };
    let violations = cut_after_each_round(&image, &source, &one, &two, "marked");
    assert_eq!(violations.len(), 3, "{violations:?}");
    assert!(violations[0].is_empty() && violations[1].is_empty(), "{violations:?}");
    assert_eq!(violations[2], ["h_index", "leak_index"], "{violations:?}");
    let _ = std::fs::remove_dir_all(&d);

    let Some((d, image, source)) = late("stands-late", LOOKUP) else {
        return;
    };
    let violations = cut_after_each_round(&image, &source, &one, &two, "late");
    assert_eq!(violations.len(), 4, "{violations:?}");
    for found in &violations {
        assert_eq!(found, &["leak_mid", "leak_top"], "{violations:?}");
    }
    let cut = run(&image, &source, &one, &[("CVERIF_CT_CUT_AFTER", "2")]);
    assert!(
        cut.line("leak_top")
            .contains("gives secrets to leak_mid, which is not constant time for the secrets its callers give it"),
        "{}",
        cut.out
    );
    assert!(cut.out.lines().any(|l| l.trim_start() == AGAIN), "{}", cut.out);
    // A source that says something else of the function that is not constant time: it is a
    // mismatch whatever the cut, and nothing is a violation or constant time through it.
    let other = d.join("differs.c");
    std::fs::write(&other, LATE.replace("RETURNED", "tbl[k & 7]")).unwrap();
    for n in 0..4 {
        let cut = run(&image, &other, &one, &[("CVERIF_CT_CUT_AFTER", &n.to_string())]);
        assert!(cut.line("leak_mid").starts_with("MISMATCH"), "after {n}: {}", cut.out);
        let line = cut.line("leak_top");
        assert!(
            !line.starts_with("CT-VIOLATION") && !line.starts_with("PROVED") && !line.contains("[constant time"),
            "after {n}: {}",
            cut.out
        );
    }
    let _ = std::fs::remove_dir_all(&d);

    // The same functions with nothing that depends on the secret: no violation at any cut,
    // and the function whose check was not made again says so.
    let Some((d, image, source)) = late("stands-clean", NO_LOOKUP) else {
        return;
    };
    let plain = run(&image, &source, &one, &[]);
    for name in ["leak_mid", "leak_top"] {
        let line = plain.line(name);
        assert!(
            line.starts_with("PROVED") && line.contains("[constant time"),
            "{}",
            plain.out
        );
    }
    let violations = cut_after_each_round(&image, &source, &one, &two, "clean");
    assert!(violations.iter().all(|found| found.is_empty()), "{violations:?}");
    let cut = run(&image, &source, &one, &[("CVERIF_CT_CUT_AFTER", "2")]);
    let line = cut.line("leak_top");
    assert!(
        line.starts_with("INCONCLUSIVE") && line.contains("constant time not checked: no time left under --timeout"),
        "{}",
        cut.out
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// A check that was not made leaves more than its own function open: what it would give the
/// functions it calls is not known, so none of them is constant time for all it is given,
/// whatever the checks that were made found, and no caller of one of them is constant time
/// through it.  In the corpus of `shared`, `mid` is constant time for the secret of `top`,
/// which is all it was checked for until the fourth round, and a violation for the secret
/// that reaches it from `top2` through three helpers.  Cut after two rounds, the run read
/// `PROVED mid [constant time, checked for caller top]` and `PROVED top [constant time]`,
/// while the helper whose check was not made named `mid` as not checked for what it may
/// give it; the run that nothing cuts reports both as violations.  Now `mid` says that it
/// was not checked for what its callers give it, and `top`, whose own check was made, that
/// its constant time is not established, naming `mid`.
///
/// The property of `cut_after_each_round`, at every cut: no result is better for it, and
/// every function that the whole run checks for secrets is checked, or says that it was
/// not, or is named as not checked by a function that may give it some.
#[test]
fn a_check_that_was_not_made_leaves_no_claim_on_what_it_may_call() {
    let one = ["--time-limit", "600"];
    let two = ["--time-limit", "600", "--timeout", "3600"];
    let Some((d, image, source)) = shared("open-shared") else {
        return;
    };
    let plain = run(&image, &source, &one, &[]);
    for name in ["mid", "via", "v2", "v3", "top", "top2"] {
        assert!(plain.line(name).starts_with("CT-VIOLATION"), "{}", plain.out);
    }
    let violations = cut_after_each_round(&image, &source, &one, &two, "shared");
    // (The secret of `top2` is found in the table lookup by the fourth round, and the
    // callers of `mid` are settled by the sixth.)
    assert_eq!(violations.len(), 7, "{violations:?}");
    assert!(violations[..6].iter().all(|found| found.is_empty()), "{violations:?}");
    assert_eq!(violations[6].len(), 6, "{violations:?}");
    let not_checked = "constant time not checked: no time left under --timeout for the check with the secrets its \
                       callers give it";
    let cut = run(&image, &source, &one, &[("CVERIF_CT_CUT_AFTER", "2")]);
    let (line, entry) = (cut.line("mid"), cut.entry("mid"));
    assert!(
        line.starts_with("INCONCLUSIVE") && line.ends_with(not_checked),
        "{}",
        cut.out
    );
    // (Its entry still says whom it was to be checked for, and not that it was.)
    assert!(
        entry.contains("\"claim\":\"inconclusive\"")
            && entry.contains(
                "\"note\":\"constant time not checked: no time left under --timeout, for the secrets of caller top\""
            ),
        "{entry}"
    );
    let line = cut.line("top");
    assert!(
        line.starts_with("INCONCLUSIVE")
            && line.ends_with(
                "constant time not established: no time left under --timeout to settle the checks of its callers \
                 and callees (not settled: mid)"
            ),
        "{}",
        cut.out
    );
    assert!(
        cut.entry("top")
            .contains("\"rests_on\":[{\"name\":\"mid\",\"claim\":\"inconclusive\"}]"),
        "{}",
        cut.entry("top")
    );
    // (The helper whose check was not made names the one below it, as before.)
    let line = cut.line("via");
    assert!(
        line.ends_with(&format!(
            "{not_checked}; not checked either, for the secrets it may give them: mid"
        )),
        "{}",
        cut.out
    );
    assert!(
        cut.out
            .contains("0 proved, 0 bounded, 0 violations, 6 not established (5 not checked)"),
        "{}",
        cut.out
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// A function whose check was not made names the functions that were not checked for the
/// secrets it may give them, since their own lines do not: they read `PROVED`, which says
/// nothing of constant time.  Those it calls, and those that these call, through every
/// function whose own result says nothing of it: a helper two calls below read `PROVED`
/// with nothing naming it (in the corpus of `rounds`, `r_leaf` and `c_leaf` where no round
/// was made).  Not through a function that names its callees itself.  The nearest first,
/// then by name; the line has the first eight and how many more there are, and the JSON
/// entry has them all.
///
/// In the corpus of `wide` all of them are violations in the run that nothing cuts, the
/// one in the last of ten helpers: at every cut each is checked, or says that it was not,
/// or is named (`cut_after_each_round`).
#[test]
fn a_function_that_was_not_checked_names_all_that_it_may_give_secrets() {
    let one = ["--time-limit", "600"];
    let two = ["--time-limit", "600", "--timeout", "3600"];
    let not_checked = "constant time not checked: no time left under --timeout for the check with the secrets its \
                       callers give it; not checked either, for the secrets it may give them: ";
    let list = |r: &Run, name: &str| -> String {
        let (_, rest) = (r.entry(name).split_once("\"callees_not_checked\":[")).unwrap_or_else(|| panic!("{}", r.out));
        rest.split(']').next().unwrap().replace('"', "")
    };

    let Some((d, image, source)) = rounds("named-rounds") else {
        return;
    };
    let cut = run(&image, &source, &one, &[("CVERIF_CT_CUT_AFTER", "0")]);
    for (top, helper, below) in [
        ("leak_deep", "r_top", "r_mid, r_leaf"),
        ("ct_deep", "c_top", "c_mid, c_leaf"),
    ] {
        // (The helper says that it was not checked, and names the two below it.)
        assert!(
            cut.line(helper).ends_with(&format!("{not_checked}{below}")),
            "{}",
            cut.out
        );
        assert_eq!(list(&cut, helper), below.replace(", ", ","));
        // (The marked function names the helper, which names the rest.)
        assert!(
            cut.line(top).ends_with(&format!("{not_checked}{helper}")),
            "{}",
            cut.out
        );
        assert_eq!(list(&cut, top), helper);
        for name in below.split(", ") {
            let line = cut.line(name);
            assert!(
                line.starts_with("PROVED") && !line.contains("constant time"),
                "{}",
                cut.out
            );
            assert!(!cut.entry(name).contains("\"constant_time\""), "{}", cut.entry(name));
        }
    }
    let _ = std::fs::remove_dir_all(&d);

    let Some((d, image, source)) = wide("named-wide") else {
        return;
    };
    let plain = run(&image, &source, &one, &[]);
    for name in ["w9", "w_far", "w_near", "wide"] {
        assert!(plain.line(name).starts_with("CT-VIOLATION"), "{}", plain.out);
    }
    let violations = cut_after_each_round(&image, &source, &one, &two, "wide");
    // (Found in the third round, and the three functions above it are settled by the sixth.)
    assert_eq!(violations.len(), 7, "{violations:?}");
    assert!(violations[..6].iter().all(|found| found.is_empty()), "{violations:?}");
    assert_eq!(violations[6], ["w9", "w_far", "w_near", "wide"], "{violations:?}");
    // No round: the helper the marked function gives its secret to was not checked, and
    // names the one it calls and the ten below that one.
    let cut = run(&image, &source, &one, &[("CVERIF_CT_CUT_AFTER", "0")]);
    assert!(
        cut.line("w_near")
            .ends_with(&format!("{not_checked}w_far, w0, w1, w2, w3, w4, w5, w6, 3 more")),
        "{}",
        cut.out
    );
    assert_eq!(list(&cut, "w_near"), "w_far,w0,w1,w2,w3,w4,w5,w6,w7,w8,w9");
    // One round: that helper was checked, and the next one names its ten.
    let cut = run(&image, &source, &one, &[("CVERIF_CT_CUT_AFTER", "1")]);
    assert!(
        cut.line("w_far")
            .ends_with(&format!("{not_checked}w0, w1, w2, w3, w4, w5, w6, w7, 2 more")),
        "{}",
        cut.out
    );
    assert_eq!(list(&cut, "w_far"), "w0,w1,w2,w3,w4,w5,w6,w7,w8,w9");
    for i in 0..10 {
        let line = cut.line(&format!("w{i}"));
        assert!(
            line.starts_with("PROVED") && !line.contains("constant time"),
            "{}",
            cut.out
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}
