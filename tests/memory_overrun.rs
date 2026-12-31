//! A limit on the memory of the run holds while a function does not answer (issue #256).
//!
//! A run under `--memory-limit 32G` reached 94 GB and was ended by the system.  Under a
//! limit, the function that holds the most memory is asked to give up when memory runs
//! short; it looked whether it was asked only where it built a term, and the watch of the
//! limit asked no other function until that one had answered.  So a function in work that
//! builds no term (the solver's search, which can last as long as the function's time
//! limit) left every other function in progress to take memory for as long as that work
//! lasted.  Here:
//!
//! * a function that is in the solver when memory runs short does not stop the limit from
//!   holding: the run stays under it where it reached almost four times as much;
//! * a function that looks at nothing at all for a long time, and holds the most, is not
//!   waited for: the others are asked in its place, one after the other;
//! * a function in its second turn is asked when the only other function in progress holds
//!   next to nothing: it was never asked while any other was in progress;
//! * with the memory in use above the mark at which nothing new starts, functions are
//!   verified one at a time, whatever `-j`;
//! * the progress log says what each function held, and, while memory is short, what the
//!   functions in progress hold.
//!
//! What is asserted is what the run reports (the results, the log, the words of the test
//! hook) and, on Linux, the most resident memory the process had, with a bound of twice
//! the limit where the run without the fix had three to four times: nothing here depends
//! on how fast the machine is.  The tests skip themselves without `arm-none-eabi-gcc`.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MB: u64 = 1 << 20;

/// `heavy` functions whose verification takes some 125 MB each with `--max-paths 8000` (the
/// one of `tests/corpus/out_of_memory.c`, with other constants: see `memory_budget.rs`,
/// which measures that), small ones, and with `product` the function of
/// `tests/corpus/solver_work.c`, whose proof is the solver's work.
fn source(heavy: usize, product: bool) -> String {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    let read = |file: &str| {
        std::fs::read_to_string(corpus.join(file))
            .unwrap_or_else(|e| panic!("{file}: {e}"))
            .replace("\r\n", "\n")
    };
    let text = read("out_of_memory.c");
    let from = text.find("void heavy(").expect("the function");
    let to = text.find("uint32_t small_after").expect("the function after it");
    let body = &text[from..to];
    let mut out = String::from("#include <stdint.h>\n");
    for i in 0..heavy {
        out.push_str(
            &body
                .replace("void heavy(", &format!("void heavy{i}("))
                .replace("101u", &format!("{}u", 201 + 2 * i)),
        );
    }
    for i in 0..2 {
        let _ = writeln!(
            out,
            "uint32_t small{i}(uint32_t a, uint32_t b) {{ return (a ^ b) + (a & {}); }}",
            i + 1
        );
    }
    if product {
        let text = read("solver_work.c");
        let from = text.find("uint64_t product(").expect("the function");
        let to = text.find("uint32_t after(").expect("the function after it");
        out.push_str(&text[from..to]);
    }
    out
}

/// The source `text` and its object for a Cortex-M3, in a directory of their own, or None
/// (the test skips) without the GNU ARM tools.
fn build(name: &str, text: &str) -> Option<(PathBuf, PathBuf)> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("memory_overrun-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("unit.c");
    std::fs::write(&source, text).unwrap();
    let object = dir.join("unit.o");
    let out = toolchain::compile_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m3", "-mthumb", "-O1", "-ffreestanding", "-c"])
            .arg(&source)
            .arg("-o")
            .arg(&object),
        "arm-none-eabi-gcc",
    )?;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some((object, source))
}

/// What a run of the executable gave.
struct Run {
    code: Option<i32>,
    out: String,
    err: String,
    /// The lines of its progress log.
    log: Vec<String>,
    /// The most resident memory the process had (bytes; Linux, 0 elsewhere).
    peak: u64,
}

/// The value, in bytes, of a line of `/proc/<pid>/status` given in kB.
#[cfg(target_os = "linux")]
fn status_kb(pid: u32, key: &str) -> Option<u64> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix(key))?;
    Some(line.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
}

/// The hooks of the executable that these tests set: none is taken from the environment
/// of the test.
const HOOKS: [&str; 4] = [
    "CVERIF_TEST_PAUSE",
    "CVERIF_TEST_PAUSE_HELD",
    "CVERIF_TEST_PAUSE_UNTIL",
    "CVERIF_TEST_PAUSE_WORKERS",
];

/// Run the executable on the unit with four threads and `args`, and `env` set.
fn run(object: &Path, source: &Path, args: &[&str], env: &[(&str, String)]) -> Run {
    let log = object.with_extension("progress");
    let _ = std::fs::remove_file(&log);
    let mut command = Command::new(env!("CARGO_BIN_EXE_cverif"));
    command.arg(object).arg(source).args(["-j", "4"]).args(args);
    command.arg("--progress").arg(&log);
    for hook in HOOKS {
        command.env_remove(hook);
    }
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run cverif");
    // (The output is read as it comes, so that the process never waits for its reader.)
    let (mut stdout, mut stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let read_out = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut text);
        text
    });
    let read_err = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stderr, &mut text);
        text
    });
    // (The kernel keeps the high-water mark of the process while it lives: read it until
    // the process is gone.)
    #[allow(unused_mut)]
    let mut peak = 0u64;
    let status = loop {
        #[cfg(target_os = "linux")]
        if let Some(hwm) = status_kb(child.id(), "VmHWM:") {
            peak = peak.max(hwm);
        }
        if let Some(status) = child.try_wait().expect("wait for cverif") {
            break status;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    let log = std::fs::read_to_string(&log).unwrap_or_default();
    Run {
        code: status.code(),
        out: read_out.join().unwrap(),
        err: read_err.join().unwrap(),
        log: log.lines().map(str::to_string).collect(),
        peak,
    }
}

/// (name, status, whether the detail says the function was given up for memory), by name.
fn results(out: &str) -> Vec<(String, String, bool)> {
    let mut v: Vec<_> = (out.lines())
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (status, name) = (w.next()?, w.next()?);
            ["PROVED", "BOUNDED", "MISMATCH", "INCONCLUSIVE", "UNSUPPORTED"]
                .contains(&status)
                .then(|| (name.to_string(), status.to_string(), l.contains("out of memory")))
        })
        .collect();
    v.sort();
    v
}

/// The result of the function `name`: its status, and whether it was given up for memory.
fn result<'a>(all: &'a [(String, String, bool)], name: &str) -> (&'a str, bool) {
    let r = (all.iter().find(|r| r.0 == name)).unwrap_or_else(|| panic!("no result for {name}: {all:?}"));
    (r.1.as_str(), r.2)
}

/// The number that follows `key` in `line`.
fn number_after(line: &str, key: &str) -> Option<u64> {
    let rest = &line[line.find(key)? + key.len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// What the test hook said of the function it paused (`cverif::mem::pause_function`): how
/// many functions were given up while it went on without looking.  None: it paused none.
fn given_up_meanwhile(err: &str) -> Option<u64> {
    assert!(
        err.contains("cverif: test: a function goes on without looking"),
        "no function was paused:\n{err}"
    );
    let line = err
        .lines()
        .find(|l| l.contains("cverif: test: the function looks again"))?;
    number_after(line, " ms, ")
}

/// The names of the functions in progress that a line of the progress log lists, if it
/// says what memory the run has (`"memory":{...,"in_progress":[{"name":"f","held":N},...]}`).
#[cfg(target_os = "linux")]
fn in_progress(line: &str) -> Option<Vec<String>> {
    let memory = &line[line.find("\"memory\":{")?..];
    let list = &memory[memory.find("\"in_progress\":[")? + "\"in_progress\":[".len()..];
    let list = &list[..list.find(']')?];
    Some(
        list.split("{\"name\":\"")
            .skip(1)
            .filter_map(|f| f.split('"').next())
            .map(str::to_string)
            .collect(),
    )
}

/// The peak of a run under a limit of `limit` MB is under twice the limit (on Linux; the
/// high-water mark also counts the pages of the executable).
fn stays_under_twice(run: &Run, limit: u64) {
    assert!(
        run.peak <= 2 * limit * MB,
        "limit {limit} MB, peak {} MB\n{}",
        run.peak / MB,
        run.err
    );
}

/// The reproduction of the issue: a function whose proof is the solver's work holds the
/// most memory when the run first runs short, and three others go on growing.  It was
/// asked, did not look for as long as the solver worked, and nothing else was asked: under
/// a limit of 100 MB the run reached 380 MB and proved a function that takes 125 MB.  Now
/// the function looks in the solver, and the others are asked without waiting for it.
#[test]
fn a_function_in_the_solver_does_not_let_the_others_pass_the_limit() {
    let Some((object, source)) = build("solver", &source(3, true)) else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let args = ["--max-paths", "8000", "--memory-limit", "100M", "--time-limit", "20"];
    let limited = run(&object, &source, &args, &[]);
    assert_eq!(limited.code, Some(0), "{}\n{}", limited.out, limited.err);
    let got = results(&limited.out);
    assert_eq!(got.len(), 6, "{}", limited.out);
    // None of the large functions fits in the limit: none is proved.  (One that is was
    // verified in memory the run was not to take.  Each is given up, and on a machine so
    // slow that 20 seconds do not take it to the limit, its time limit ends it.)
    for i in 0..3 {
        let name = format!("heavy{i}");
        assert_eq!(result(&got, &name).0, "BOUNDED", "{name}: {}", limited.out);
    }
    // The small ones are proved as without a limit, and the one in the solver is bounded:
    // by its own limits, or given up as the others.
    for name in ["small0", "small1"] {
        assert_eq!(result(&got, name), ("PROVED", false), "{name}: {}", limited.out);
    }
    assert_eq!(result(&got, "product").0, "BOUNDED", "{}", limited.out);
    // (The three do not fit together beside what the fourth holds: some were given up.)
    assert!(
        limited.err.contains("cverif: warning: out of memory") && limited.err.contains("--memory-limit"),
        "{}",
        limited.err
    );
    stays_under_twice(&limited, 100);
    // What each function held is in the log: the large ones were stopped below the limit.
    let mut seen = 0;
    for line in limited.log.iter().filter(|l| l.contains("\"event\":\"done\"")) {
        let held = number_after(line, "\"held\":").unwrap_or_else(|| panic!("no held: {line}"));
        assert!(held < 100 * MB, "{line}");
        seen += usize::from(line.contains("\"name\":\"heavy") && held > 4 * MB);
    }
    assert!(
        seen >= 3,
        "the large functions held memory:\n{}",
        limited.log.join("\n")
    );
    let _ = std::fs::remove_dir_all(object.parent().unwrap());
}

/// A function that holds the most memory and looks at nothing for a long time (the test
/// hook: it takes 40 MB at its first look and goes on for a minute without another, or
/// until three functions have been given up) is asked first, and does not answer.  The
/// watch waited for it, and the three large functions took 125 MB each meanwhile under a
/// limit of 100 MB.  Now they are asked in its place, a tenth of a second apart, and each
/// is given up: the three.  (Their second turns start when that function is over: with
/// what it holds, the memory in use is above the mark at which nothing new starts.)
#[test]
fn the_watch_does_not_wait_for_a_function_that_does_not_answer() {
    let Some((object, source)) = build("deaf", &source(3, false)) else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let args = ["--max-paths", "8000", "--memory-limit", "100M"];
    let env = [
        ("CVERIF_TEST_PAUSE", "small0:60000".to_string()),
        // 40 MiB alone is above the 36 MiB admission threshold. The
        // three heavy functions must enter before the pause takes it.
        ("CVERIF_TEST_PAUSE_WORKERS", "4".to_string()),
        ("CVERIF_TEST_PAUSE_HELD", (40 * MB).to_string()),
        ("CVERIF_TEST_PAUSE_UNTIL", "3".to_string()),
    ];
    let limited = run(&object, &source, &args, &env);
    assert_eq!(limited.code, Some(0), "{}\n{}", limited.out, limited.err);
    // The others were given up while that one did not look: all three.
    assert_eq!(given_up_meanwhile(&limited.err), Some(3), "{}", limited.err);
    let got = results(&limited.out);
    assert_eq!(got.len(), 5, "{}", limited.out);
    for i in 0..3 {
        let name = format!("heavy{i}");
        assert_eq!(result(&got, &name), ("BOUNDED", true), "{name}: {}", limited.out);
    }
    // The function that did not answer is not given up once memory is free again: what
    // was asked of it is asked no more.  (Nor is its result one of the run.)
    for name in ["small0", "small1"] {
        assert_eq!(result(&got, name), ("PROVED", false), "{name}: {}", limited.out);
    }
    stays_under_twice(&limited, 100);
    let _ = std::fs::remove_dir_all(object.parent().unwrap());
}

/// A function in its second turn is the last one asked, and was asked only when no other
/// function was in progress: here one that holds nothing goes on for a minute beside it
/// (the test hook: until two functions have been given up), and the large function, which
/// does not fit in the limit, took all it needed in its second turn and was proved.  Now
/// it is asked when the others hold too little to be asked themselves.
#[test]
fn a_function_in_its_second_turn_is_asked_when_the_others_hold_nothing() {
    let Some((object, source)) = build("turn", &source(1, false)) else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let args = ["--max-paths", "8000", "--memory-limit", "100M"];
    let env = [
        ("CVERIF_TEST_PAUSE", "small0:60000".to_string()),
        ("CVERIF_TEST_PAUSE_UNTIL", "2".to_string()),
    ];
    let limited = run(&object, &source, &args, &env);
    assert_eq!(limited.code, Some(0), "{}\n{}", limited.out, limited.err);
    // Given up in its first turn, and in its second: both while the other did not look.
    assert_eq!(given_up_meanwhile(&limited.err), Some(2), "{}", limited.err);
    let got = results(&limited.out);
    assert_eq!(got.len(), 3, "{}", limited.out);
    assert_eq!(result(&got, "heavy0"), ("BOUNDED", true), "{}", limited.out);
    for name in ["small0", "small1"] {
        assert_eq!(result(&got, name), ("PROVED", false), "{name}: {}", limited.out);
    }
    // (125 MB and what the run holds besides are above the limit, and below twice it: the
    // bound here is the one `memory_budget.rs` has for this limit.)
    assert!(
        limited.peak <= 140 * MB,
        "limit 100 MB, peak {} MB\n{}",
        limited.peak / MB,
        limited.err
    );
    let _ = std::fs::remove_dir_all(object.parent().unwrap());
}

/// With the memory in use above the mark at which nothing new starts (here from the
/// start: the limit, 2 MB, is below what the run takes before it verifies anything, which
/// is so where the resident memory of the process is counted), one function is verified
/// at a time.  The workers of a pool all found nothing in progress as they
/// looked together, and started at once.  The log says so: each of its lines has what the
/// functions in progress hold, and none has more than one.
#[cfg(target_os = "linux")]
#[test]
fn nothing_starts_beside_a_function_while_memory_is_short() {
    let Some((object, source)) = build("admit", &source(3, false)) else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    // (The function that is paused is in progress for a second and a half: what starts
    // beside it has all the time to end, and to say so in the log.)
    let args = ["--max-paths", "8000", "--memory-limit", "2M"];
    let env = [("CVERIF_TEST_PAUSE", "small0:1500".to_string())];
    let limited = run(&object, &source, &args, &env);
    assert_eq!(limited.code, Some(0), "{}\n{}", limited.out, limited.err);
    assert_eq!(given_up_meanwhile(&limited.err), Some(0), "{}", limited.err);
    let got = results(&limited.out);
    assert_eq!(got.len(), 5, "{}", limited.out);
    for name in ["small0", "small1"] {
        assert_eq!(result(&got, name), ("PROVED", false), "{name}: {}", limited.out);
    }
    let lines: Vec<&String> = limited.log.iter().filter(|l| l.contains("\"name\":")).collect();
    assert!(lines.len() >= 10, "{}", limited.log.join("\n"));
    for line in &lines {
        // Memory is short from the first line on: every line says what the run has.
        let Some(names) = in_progress(line) else {
            panic!(
                "a line without the memory of the run: {line}\n{}",
                limited.log.join("\n")
            );
        };
        assert!(names.len() <= 1, "more than one function in progress: {line}");
        // No function ends while the paused one is in progress: none was started.
        if line.contains("\"event\":\"done\"") {
            assert!(!names.iter().any(|n| n == "small0"), "{line}");
        }
        let limit = number_after(line, "\"memory\":{\"limit\":");
        assert_eq!(limit, Some(2 * MB), "{line}");
        let in_use = number_after(line, "\"in_use\":").expect("in use");
        let allocated = number_after(line, "\"allocated\":").expect("allocated");
        assert!(in_use >= allocated && allocated > 0, "{line}");
    }
    let _ = std::fs::remove_dir_all(object.parent().unwrap());
}
