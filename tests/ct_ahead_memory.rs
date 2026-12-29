//! Checks of constant time made ahead of their round, and the memory of the run (issue #267).
//!
//! A check made ahead is work that nothing may come to need: the round it is for makes its
//! own if it is not there.  So when memory runs short it goes first.  Under a limit on the
//! memory of the run (`--memory-limit`), with the memory in use above the mark at which
//! nothing new starts:
//!
//! * a check being made ahead that no round waits for is stopped, as one that the rounds no
//!   longer ask for is (`"status":"dropped"` in the progress log), by itself, where it next
//!   looks at its clock.  It was stopped by the thread that foresees the rounds only, when
//!   that thread next looked: up to a fifth of a second later where nothing else happened;
//! * no function is asked to give its verification up while such a check is in progress
//!   and has not had the time to stop.  The check made ahead that held the most memory was
//!   itself asked meanwhile, as a function: it ended `out of memory`, and the run warned
//!   that the verification of a function was given up, for a check that nothing needed;
//! * it is not made ahead again in that pass: it was, as soon as the memory was free;
//! * the round makes the check itself, and the report is the one of a run that has all the
//!   memory it wants.
//!
//! The run is made short of memory by the test hook that makes one function take memory at
//! its first look and go on without looking (`CVERIF_TEST_PAUSE`), here for a check made
//! ahead only (`CVERIF_TEST_PAUSE_SPARE`), while a check of the first round is held until
//! nothing more can be made ahead of it (`CVERIF_CT_HOLD`).  What is asserted is what the
//! run reports: its results, its progress log, the words of the hook and its warnings.  No
//! clock is read.  The corpus is `tests/corpus/ct_ahead_memory/chain.c`; the tests skip
//! themselves without `arm-none-eabi-gcc`.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::path::{Path, PathBuf};
use std::process::Command;

const MB: u64 = 1 << 20;

/// The hooks these tests set: none is taken from the environment of the tests.
const HOOKS: [&str; 8] = [
    "CVERIF_CT_AHEAD",
    "CVERIF_CT_HOLD",
    "CVERIF_CT_CUT_AFTER",
    "CVERIF_CT_SHARE_MS",
    "CVERIF_CT_GIVE_UP",
    "CVERIF_TEST_PAUSE",
    "CVERIF_TEST_PAUSE_HELD",
    "CVERIF_TEST_PAUSE_SPARE",
];

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn source() -> PathBuf {
    root().join("tests/corpus/ct_ahead_memory/chain.c")
}

/// The corpus built for a Cortex-M3 in a directory of its own, or None (the test skips)
/// without the GNU ARM tools.
fn build(tag: &str) -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ct_ahead_memory-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join("chain.o");
    let mut cc = Command::new("arm-none-eabi-gcc");
    cc.args(["-mcpu=cortex-m3", "-mthumb", "-Os", "-ffreestanding"])
        .args(["-Wall", "-Wextra", "-Werror", "-c", "-I"])
        .arg(root().join("include"));
    toolchain::compile_or_skip(cc.arg(source()).arg("-o").arg(&obj), "arm-none-eabi-gcc")?;
    Some(obj)
}

/// What a run of the executable gave.
struct Run {
    /// The report, but for the time each function took.
    report: String,
    err: String,
    /// The lines of the progress log.
    log: Vec<String>,
}

/// The report without what depends on the clock: the time of each function.
fn timeless(report: &str) -> String {
    let mut out = String::new();
    for line in report.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.iter().position(|w| *w == "ms") {
            Some(at) if at > 0 && words[at - 1].bytes().all(|b| b.is_ascii_digit()) => {
                let mut words = words.clone();
                words[at - 1] = "-";
                out.push_str(&words.join(" "));
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// Run the executable on the corpus with four threads, `args` and the hooks `hooks`.
fn run(obj: &Path, args: &[&str], hooks: &[(&str, String)]) -> Run {
    let log = obj.with_extension("progress");
    let _ = std::fs::remove_file(&log);
    let mut c = Command::new(env!("CARGO_BIN_EXE_cverif"));
    c.arg(obj).arg(source()).arg("-I").arg(root().join("include"));
    c.args(["--cpu", "cortex-m3", "-j", "4"]).args(args);
    c.arg("--progress").arg(&log);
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
    assert_eq!(out.status.code(), Some(0), "{c:?}\n{text}\n{err}");
    let written = std::fs::read_to_string(&log).unwrap_or_else(|e| panic!("{}: {e}", log.display()));
    Run {
        report: timeless(&text),
        err: err.into_owned(),
        log: written.lines().map(str::to_string).collect(),
    }
}

/// The number that follows `key` in `line`.
fn number_after(line: &str, key: &str) -> Option<u64> {
    let rest = &line[line.find(key)? + key.len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// What the test hook said of the function it paused (`cverif::mem::pause_function`): for
/// how long it went on without looking (milliseconds), and how many functions were given
/// up meanwhile.
fn paused(err: &str) -> (u64, u64) {
    assert!(
        err.contains("cverif: test: a function goes on without looking"),
        "no function was paused:\n{err}"
    );
    let line = (err.lines())
        .find(|l| l.contains("cverif: test: the function looks again"))
        .unwrap_or_else(|| panic!("the pause did not end:\n{err}"));
    (
        number_after(line, "looks again after ").expect("how long"),
        number_after(line, " ms, ").expect("how many"),
    )
}

/// The lines of the progress log about checks of `name` made ahead of their round, with
/// the event `event`.
fn ahead<'a>(log: &'a [String], event: &str, name: &str) -> Vec<&'a str> {
    let (event, name) = (format!("\"event\":\"{event}\""), format!("\"name\":\"{name}\""));
    (log.iter())
        .filter(|l| l.contains(&event) && l.contains(&name) && l.contains("\"ahead\":true"))
        .map(String::as_str)
        .collect()
}

/// The check of `b_second` is of the second round, and is the one check made ahead while
/// the check of `h_slow`, of the first, is held.  At its first look it takes 100 MB, under
/// a limit of 128 MB: the memory in use is above the mark at which a function is given up
/// (96 MB), and that check holds nearly all of it.
///
/// It was asked to give up, as a function, and went on until the thread that foresees the
/// rounds next looked (the hook looks at nothing but the clock of its function): then it
/// ended `out of memory`, with the warning of a run that lost a verification to memory,
/// and was made ahead once more.  Now it stops by itself as soon as the run is short, no
/// function is asked meanwhile and none is given up, and it is not made ahead again: the
/// round makes the check when it comes to it, and the report is the one of a run without
/// a limit.
#[test]
fn a_check_made_ahead_is_stopped_when_memory_runs_short_and_no_function_is_given_up() {
    let Some(obj) = build("short") else { return };
    let hold = ("CVERIF_CT_HOLD", "h_slow".to_string());
    let plain = run(&obj, &["--memory-limit", "0"], std::slice::from_ref(&hold));
    assert!(
        (ahead(&plain.log, "done", "b_second").iter()).any(|l| l.contains("\"status\":\"proved\"")),
        "the check is made ahead: {}",
        plain.log.join("\n")
    );
    let hooks = [
        hold,
        ("CVERIF_TEST_PAUSE", "b_second:60000".to_string()),
        ("CVERIF_TEST_PAUSE_HELD", (100 * MB).to_string()),
        ("CVERIF_TEST_PAUSE_SPARE", "1".to_string()),
    ];
    let short = run(&obj, &["--memory-limit", "128M"], &hooks);
    let all = || format!("{}\n{}", short.err, short.log.join("\n"));
    // The check that was made ahead is the one that took the memory, and it was stopped:
    // it did not go on for its minute, and no function was given up, itself included.
    let (ms, given_up) = paused(&short.err);
    assert!(ms < 60_000, "the check made ahead was not stopped: {}", all());
    assert_eq!(given_up, 0, "{}", all());
    assert!(!short.err.contains("out of memory"), "{}", all());
    assert!(!short.log.iter().any(|l| l.contains("out of memory")), "{}", all());
    // (What it held when it was stopped is in its line: the memory of the hook.)
    let stopped: Vec<&str> = (ahead(&short.log, "done", "b_second").into_iter())
        .filter(|l| l.contains("\"status\":\"dropped\""))
        .filter(|l| number_after(l, "\"held\":").is_some_and(|held| held >= 100 * MB))
        .collect();
    assert_eq!(stopped.len(), 1, "{}", all());
    // It is not made ahead again where it was stopped (the image is verified at two
    // addresses, one after the other: the hook acts once in a run, at the first).
    let at = number_after(stopped[0], "\"address\":").expect("where");
    let here = |l: &&str| number_after(l, "\"address\":") == Some(at);
    let started = ahead(&short.log, "start", "b_second").into_iter().filter(here).count();
    assert_eq!(started, 1, "made ahead again: {}", all());
    // Its round makes it, and the report is that of the other run.
    let own = (short.log.iter())
        .filter(|l| l.contains("\"event\":\"done\"") && l.contains("\"name\":\"b_second\""))
        .filter(|l| l.contains("\"phase\":\"ct\"") && !l.contains("\"ahead\":true"))
        .filter(|l| number_after(l, "\"address\":") == Some(at))
        .collect::<Vec<_>>();
    assert!(
        own.len() == 1 && own[0].contains("\"status\":\"proved\""),
        "the round's own check: {}",
        all()
    );
    assert_eq!(short.report, plain.report, "{}", all());
    assert!(
        (short.report.lines()).any(|l| l.starts_with("PROVED") && l.split_whitespace().nth(1) == Some("b_second")),
        "{}",
        short.report
    );
    let _ = std::fs::remove_dir_all(obj.parent().unwrap());
}
