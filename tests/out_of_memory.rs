//! A run that has no more memory gives a function up and goes on (issue #191):
//!
//! * when an allocation fails, the verification of one function in progress is given up:
//!   it is `BOUNDED`, `out of memory`, with words that say the result is the run's, and
//!   every other function is verified as usual;
//! * the report is written, and says how many functions were given up;
//! * where nothing can be given up (the sources are being read), the process ends as
//!   before, after a line that says what it was doing, and writes nothing that could be
//!   taken for a report.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("out_of_memory");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `source` built for a Cortex-M3, or None (the test skips) without the GNU ARM tools.
fn build(source: &Path, tag: &str) -> Option<PathBuf> {
    let obj = dir().join(format!("{tag}-{}.o", std::process::id()));
    let out = toolchain::compile_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m3", "-mthumb", "-O1", "-ffreestanding", "-c"])
            .arg(source)
            .arg("-o")
            .arg(&obj),
        "arm-none-eabi-gcc",
    )?;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some(obj)
}

fn statuses(obj: &Path, source: &Path) -> Vec<(String, Status)> {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[source.to_path_buf()], &copts).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.jobs = 1;
        built.work_limit = 30_000;
        built
    };
    let r = verify(&prog, &image, &opts);
    let mut v: Vec<(String, Status)> = r.funcs.iter().map(|f| (f.name.clone(), f.status.clone())).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// What a failed allocation asks for (`cverif::mem::ask`), answered by a run: one function
/// is given up, says so, and nothing else changes; the next run is as if nothing happened.
#[test]
fn a_request_for_memory_gives_one_function_up_and_the_run_goes_on() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/arith.c");
    let Some(obj) = build(&source, "arith") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let free = statuses(&obj, &source);
    assert_eq!(cverif::mem::functions_given_up(), 0);
    cverif::mem::ask();
    // (No function is in progress: the first one that builds a term answers, whatever it
    // holds, as the only one in progress does for an allocation that waits.)
    let pressed = statuses(&obj, &source);
    assert_eq!(cverif::mem::functions_given_up(), 1, "one request, one function");
    assert_eq!(pressed.len(), free.len(), "every function has a result");
    let mut given_up = 0;
    for ((name, s), (_, s0)) in pressed.iter().zip(&free) {
        if s.detail().contains("out of memory") {
            given_up += 1;
            // Nothing is claimed of it, the words are those of a result of the run (which
            // no cache keeps: see `cverif::mem::STOPPED`), and it is no defect.
            assert!(
                matches!(s, Status::Bounded(_) | Status::Inconclusive(_)),
                "{name}: {s:?}"
            );
            assert!(s.detail().contains("time limit"), "{name}: {s:?}");
            assert!(!s.detail().contains("internal error"), "{name}: {s:?}");
        } else {
            assert_eq!(s, s0, "{name}: as without the request");
        }
    }
    assert!(given_up >= 1, "the function given up says so: {pressed:?}");
    assert!(
        pressed.iter().any(|(_, s)| matches!(s, Status::Proved)),
        "the others are proved: {pressed:?}"
    );
    assert_eq!(statuses(&obj, &source), free, "nothing is left of the request");
    assert_eq!(cverif::mem::functions_given_up(), 1);
}

fn heavy_source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/out_of_memory.c")
}

fn result_lines(out: &str) -> Vec<(&str, &str, &str)> {
    (out.lines())
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (status, name) = (w.next()?, w.next()?);
            ["PROVED", "BOUNDED", "MISMATCH", "INCONCLUSIVE", "UNSUPPORTED"]
                .contains(&status)
                .then_some((status, name, l))
        })
        .collect()
}

/// `count` functions that build many terms, each followed by a small one (`heavy0`,
/// `small0`, ...), built for a Cortex-M3: the source and the object, or None (the test
/// skips) without the GNU ARM tools.  `tag` names the files of one test.
fn heavies(count: usize, tag: &str) -> Option<(PathBuf, PathBuf)> {
    let text = std::fs::read_to_string(heavy_source())
        .expect("read the corpus")
        .replace("\r\n", "\n");
    let from = text.find("void heavy(").expect("the function");
    let to = text.find("uint32_t small_after").expect("the function after it");
    let mut all = String::from("#include <stdint.h>\n");
    for i in 0..count {
        // (Other constants in each, so that no two are one function to the linker.)
        let own = (text[from..to].replace("void heavy(", &format!("void heavy{i}(")))
            .replace("101u", &format!("{}u", 201 + 2 * i));
        all.push_str(&own);
        all.push_str(&format!(
            "uint32_t small{i}(uint32_t a, uint32_t b) {{ return (a ^ b) + (a & {}); }}\n",
            i + 1
        ));
    }
    let source = dir().join(format!("{tag}-{}.c", std::process::id()));
    std::fs::write(&source, all).unwrap();
    let obj = build(&source, tag)?;
    Some((source, obj))
}

/// What a run of the executable printed is the report of a run that went on to its end:
/// a result for each of `count` functions, each `PROVED` or given up for memory with the
/// words of a result of the run, and nothing that failed.  The names of those given up.
fn report_of_a_run_that_went_on<'a>(out: &'a str, err: &str, count: usize, what: &str) -> Vec<&'a str> {
    assert!(
        !err.contains("panicked") && !err.contains("memory allocation of") && !err.contains("internal error"),
        "{what}:\n{out}\n{err}"
    );
    let lines = result_lines(out);
    assert_eq!(lines.len(), count, "{what}: every function has a result\n{out}\n{err}");
    let mut given_up = Vec::new();
    for (status, name, line) in lines {
        if status == "PROVED" {
            continue;
        }
        assert_eq!(status, "BOUNDED", "{what}: {line}");
        assert!(
            line.contains(" out of memory: ") && line.contains("another run") && line.contains("time limit"),
            "{what}: {line}"
        );
        given_up.push(name);
    }
    assert!(out.contains("functions:"), "{what}: the summary is written\n{out}");
    given_up
}

/// The executable, when the function it verifies has no memory any more (from one term
/// on every allocation of the thread fails, see `CVERIF_TEST_STARVE`: the function waits
/// in an allocation, from which nothing unwinds): it is given up all the same, the others
/// are proved, and the report is written, with the count of the functions given up in the
/// summary and a warning on the standard error.
#[test]
fn the_executable_gives_a_function_up_and_writes_its_report() {
    let Some(obj) = build(&heavy_source(), "heavy") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let json = obj.with_extension("json");
    let _ = std::fs::remove_file(&json);
    let o = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&obj)
        .arg(heavy_source())
        .args(["-j", "1", "--json"])
        .arg(&json)
        .env("CVERIF_TEST_STARVE", "2000")
        .output()
        .expect("run cverif");
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.status.code(), Some(0), "no difference was found:\n{out}\n{err}");
    let lines = result_lines(&out);
    assert_eq!(lines.len(), 3, "{out}");
    for (status, name, line) in lines {
        if name == "heavy" {
            assert_eq!(status, "BOUNDED", "{line}");
            assert!(line.contains("out of memory") && line.contains("another run"), "{line}");
        } else {
            assert_eq!(status, "PROVED", "{line}");
        }
    }
    assert!(
        out.contains("1 of the bounded given up: the process ran out of memory"),
        "{out}"
    );
    assert!(err.contains("cverif: warning: out of memory"), "{err}");
    let report = std::fs::read_to_string(&json).expect("the report is written");
    assert!(report.contains("out of memory"), "{report}");
    assert!(report.trim_end().ends_with('}'), "the report is whole");
}

/// One allocation that fails while a function is verified (the first one a verifying
/// thread makes, see `CVERIF_TEST_ALLOC_FAIL`) and that the reserve serves gives no
/// function up: the run is the one it is without it.  (A function is given up for an
/// allocation that has no memory, not for the first sign that memory is short: the
/// function that takes long here is alone, and nothing would be gained.)
#[test]
fn an_allocation_that_the_reserve_serves_gives_no_function_up() {
    let Some(obj) = build(&heavy_source(), "served") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let run = |fail: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cverif"));
        command.arg(&obj).arg(heavy_source()).args(["-j", "1"]);
        if fail {
            command.env("CVERIF_TEST_ALLOC_FAIL", "1");
        }
        let o = command.output().expect("run cverif");
        let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert_eq!(o.status.code(), Some(0), "{fail}:\n{out}\n{err}");
        assert!(!err.contains("out of memory"), "{fail}: {err}");
        assert!(!out.contains("given up"), "{fail}: {out}");
        let results: Vec<(String, String)> = (result_lines(&out).iter())
            .map(|l| (l.1.to_string(), l.0.to_string()))
            .collect();
        assert_eq!(results.len(), 3, "{fail}: {out}");
        assert!(results.iter().all(|r| r.1 == "PROVED"), "{fail}: {out}");
        results
    };
    assert_eq!(run(true), run(false));
}

/// Functions that run out of memory together: from one term on, every allocation of every
/// thread that verifies a function fails, and fails again when it is tried again
/// (`CVERIF_TEST_STARVE`), so each of them comes to wait in an allocation, which nothing
/// unwinds from, and no function is left that could answer at its next term (issue #241:
/// the run then ended there, `no function's verification could be given up`, with every
/// function still to verify).  One of them is given up, exactly one, and the run goes on
/// to its report with every other function proved.  With one worker the function is alone,
/// and is the one.
#[test]
fn functions_out_of_memory_together_give_one_up_and_the_run_goes_on() {
    let Some((source, obj)) = heavies(4, "together") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    for jobs in ["4", "1"] {
        let o = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg(&obj)
            .arg(&source)
            .args(["-j", jobs, "--max-paths", "2000"])
            .env("CVERIF_TEST_STARVE", "20000")
            .output()
            .expect("run cverif");
        let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        let what = format!("-j {jobs}");
        assert_eq!(
            o.status.code(),
            Some(0),
            "{what}: the run ends with its report\n{out}\n{err}"
        );
        let given_up = report_of_a_run_that_went_on(&out, &err, 8, &what);
        assert_eq!(
            given_up.len(),
            1,
            "{what}: one function is given up, and only one\n{out}"
        );
        assert!(given_up[0].starts_with("heavy"), "{what}: one that held memory\n{out}");
        assert!(
            out.contains("1 of the bounded given up: the process ran out of memory"),
            "{what}: {out}"
        );
        assert!(err.contains("cverif: warning: out of memory"), "{what}: {err}");
    }
}

/// After a function was given up for memory, no other is given up because the reserve
/// could not be set aside again (the second field of `CVERIF_TEST_STARVE`: it cannot,
/// as where what the function freed is free in the heap and nowhere 64 MiB at once).
/// Issue #241: every function that a worker started from then on was given up at its
/// first term, down to the smallest, which held nothing.
#[test]
fn no_function_is_given_up_for_the_reserve() {
    let Some((source, obj)) = heavies(4, "reserve") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let o = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&obj)
        .arg(&source)
        .args(["-j", "2", "--max-paths", "2000"])
        .env("CVERIF_TEST_STARVE", "20000,1")
        .output()
        .expect("run cverif");
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.status.code(), Some(0), "{out}\n{err}");
    let given_up = report_of_a_run_that_went_on(&out, &err, 8, "-j 2");
    assert_eq!(
        given_up.len(),
        1,
        "the functions verified after the one given up are verified\n{out}"
    );
}

/// The executable, with a function given up at one term of its run after another
/// (`CVERIF_TEST_GIVE_UP`, on one thread: every function verified after it is on the thread
/// that unwound; `tests/give_up.rs` has the sweep, in one process): the report is written,
/// each function that is not a result of the run has the line of a run where nothing is
/// given up, and where the function has its second turn the report is that one's.
#[test]
fn the_executable_gives_functions_up_and_the_others_are_as_they_were() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/give_up.c");
    let Some(obj) = build(&source, "give-up") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    // (The lines of the results, without the time each took.)
    let run = |give_up: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cverif"));
        command
            .arg(&obj)
            .arg(&source)
            .args(["-j", "1", "--memory-limit", "64G"]);
        if let Some(at) = give_up {
            command.env("CVERIF_TEST_GIVE_UP", at);
        }
        let o = command.output().expect("run cverif");
        let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(matches!(o.status.code(), Some(0 | 1)), "{give_up:?}:\n{out}\n{err}");
        assert!(
            !out.contains("internal error") && !err.contains("panicked"),
            "{give_up:?}:\n{out}\n{err}"
        );
        let lines: Vec<(String, String)> = (result_lines(&out).iter())
            .map(|(_, name, line)| {
                let mut words: Vec<&str> = Vec::new();
                for w in line.split_whitespace() {
                    if w == "ms" {
                        words.pop();
                    } else {
                        words.push(w);
                    }
                }
                (name.to_string(), words.join(" "))
            })
            .collect();
        (lines, o.status.code(), out.into_owned())
    };
    let free = run(None);
    assert!(free.0.len() >= 10, "{}", free.2);
    assert!(!free.2.contains("time limit"), "{}", free.2);
    for at in ["40,700", "333,900", "150,1100,turn", "2000,0,turn", "4500,0,turn"] {
        let now = run(Some(at));
        assert_eq!(
            now.0.len(),
            free.0.len(),
            "{at}: every function has a result\n{}",
            now.2
        );
        let mut of_the_run = 0;
        for (was, is) in free.0.iter().zip(&now.0) {
            if is.1.contains("time limit") {
                of_the_run += 1;
                assert!(!is.1.starts_with("PROVED"), "{at}: {}", is.1);
            } else if was != is {
                // (What it rests on is: the line names that function, with its verdict.)
                let own = |line: &str| line.split(" (modulo ").next().unwrap_or(line).to_string();
                assert!(
                    is.1.contains(": BOUNDED"),
                    "{at}: not a result of the run: {} / {}",
                    was.1,
                    is.1
                );
                assert_eq!(own(&was.1), own(&is.1), "{at}: not a result of the run");
            }
        }
        if at.ends_with(",0,turn") {
            assert_eq!(of_the_run, 0, "{at}: the function had its second turn\n{}", now.2);
            assert_eq!(now.1, free.1, "{at}");
        } else if !at.ends_with("turn") {
            assert!(of_the_run >= 1, "{at}: a function given up says so\n{}", now.2);
            assert!(
                now.2.contains("given up: the process ran out of memory"),
                "{at}: {}",
                now.2
            );
        }
    }
}

/// Under limits on the address space too small for the run, whatever stops the process:
/// a run that does not end with a verdict leaves no report, and one that an allocation
/// ends says first, in a line of its own, what it was verifying.
#[cfg(target_os = "linux")]
#[test]
fn a_run_that_memory_ends_leaves_no_report() {
    let Some(obj) = build(&heavy_source(), "limits") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let json = obj.with_extension("json");
    for kb in [100_000, 160_000, 230_000] {
        let _ = std::fs::remove_file(&json);
        let command = format!("ulimit -v {kb} && exec \"$0\" \"$1\" \"$2\" -j 2 --time-limit 2 --json \"$3\"");
        let o = Command::new("sh")
            .arg("-c")
            .arg(&command)
            .arg(env!("CARGO_BIN_EXE_cverif"))
            .arg(&obj)
            .arg(heavy_source())
            .arg(&json)
            .output()
            .expect("run sh");
        let err = String::from_utf8_lossy(&o.stderr);
        if matches!(o.status.code(), Some(0 | 1)) {
            assert!(
                json.exists(),
                "{kb} KiB: a run that ends with a verdict writes its report\n{err}"
            );
            continue;
        }
        assert!(!json.exists(), "{kb} KiB: no report from a run that did not end\n{err}");
        if let Some(at) = err.find("memory allocation of") {
            let said = err.find("cverif: out of memory: an allocation of");
            assert!(said.is_some_and(|s| s < at), "{kb} KiB: {err}");
            assert!(err.contains("Functions being verified:"), "{kb} KiB: {err}");
        }
    }
}

/// Under a limit on the address space that a function which builds many terms reaches:
/// the function is given up, and the ones verified after it are verified.  What it held is
/// free again, and the reserve is set aside from that.  (While it could not be, every
/// function that built a term was given up in its turn, down to the smallest; no function
/// is given up for the reserve any more: see `no_function_is_given_up_for_the_reserve`.)
///
/// For the executable of a build for a `musl` target, whose allocator holds the memory
/// freed in large pieces and seldom has a whole one to give back to the system (issue
/// #241): this one if it is such a build, and the one `CVERIF_TEST_MUSL` names (see
/// `tests/map_count.rs`).  With the allocator of the GNU C library the reserve is
/// address space of the system, and whether that is there again depends on what the
/// library gave back.  (Which of these limits a run reaches depends on the machine: the
/// stacks of its threads and the reserve take some 190 MB of address space here, and the
/// function 80 MB.)
#[cfg(target_os = "linux")]
#[test]
fn the_functions_after_one_given_up_are_verified() {
    let mut executables: Vec<(String, PathBuf)> = Vec::new();
    if cfg!(target_env = "musl") {
        executables.push(("this build".to_string(), PathBuf::from(env!("CARGO_BIN_EXE_cverif"))));
    }
    if let Some(other) = std::env::var_os("CVERIF_TEST_MUSL") {
        executables.push((format!("CVERIF_TEST_MUSL ({})", other.to_string_lossy()), other.into()));
    }
    if executables.is_empty() {
        eprintln!("skipping: no executable of a build for a musl target");
        return;
    }
    // Two functions that build many terms, each followed by a small one.
    let text = std::fs::read_to_string(heavy_source())
        .expect("read the corpus")
        .replace("\r\n", "\n");
    let from = text.find("void heavy(").expect("the function");
    let to = text.find("uint32_t small_after").expect("the function after it");
    let mut two = String::from("#include <stdint.h>\n");
    for i in 0..2 {
        two.push_str(&text[from..to].replace("void heavy(", &format!("void heavy{i}(")));
        two.push_str(&format!(
            "uint32_t small{i}(uint32_t a, uint32_t b) {{ return (a ^ b) + (a & {}); }}\n",
            i + 1
        ));
    }
    let source = dir().join(format!("two-{}.c", std::process::id()));
    std::fs::write(&source, two).unwrap();
    let Some(obj) = build(&source, "two") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    for (name, executable) in &executables {
        let mut given_up = 0;
        for kb in [220_000, 250_000, 280_000] {
            let command = format!("ulimit -v {kb} && exec \"$0\" \"$1\" \"$2\" -j 1 --max-paths 2000");
            let o = Command::new("sh")
                .arg("-c")
                .arg(&command)
                .arg(executable)
                .arg(&obj)
                .arg(&source)
                .output()
                .expect("run sh");
            let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            // (A run that the limit did not let start, or end, says nothing of this.)
            if o.status.code() != Some(0) {
                continue;
            }
            let lines = result_lines(&out);
            assert_eq!(lines.len(), 4, "{name}, {kb} KiB:\n{out}\n{err}");
            if !lines.iter().any(|l| l.2.contains("out of memory")) {
                continue;
            }
            given_up += 1;
            for (status, function, line) in lines {
                if function.starts_with("small") {
                    assert_eq!(
                        status, "PROVED",
                        "{name}, {kb} KiB: a function verified after one was given up: {line}\n{out}"
                    );
                }
            }
        }
        eprintln!("{name}: {given_up} run(s) gave a function up");
    }
}

/// Under limits on the address space that a run on several threads reaches while it
/// verifies, with the memory that is really not there (what `CVERIF_TEST_STARVE` cannot
/// show: the allocator of the build, and what it has left when the system gives no more):
/// whatever the limit, the run goes on to its report, with each function proved or given
/// up for memory, and the words of a result of the run.  Issue #241: with four threads the
/// run ended, `no function's verification could be given up`, or with `spawn verification
/// thread`; with two, every function was given up, down to the smallest.
///
/// Only what holds at any limit is asked for.  How many functions are given up depends on
/// the machine and on the threads.  A run that the limit does not let start its threads
/// says so; one that an allocation ends when no function is being verified (the report is
/// being written) names none, and nothing could be given up for it.
///
/// For the executable of a build for a `musl` target, as
/// `the_functions_after_one_given_up_are_verified` is.
#[cfg(target_os = "linux")]
#[test]
fn under_a_limit_on_the_address_space_the_run_goes_on_to_its_report() {
    let mut executables: Vec<(String, PathBuf)> = Vec::new();
    if cfg!(target_env = "musl") {
        executables.push(("this build".to_string(), PathBuf::from(env!("CARGO_BIN_EXE_cverif"))));
    }
    if let Some(other) = std::env::var_os("CVERIF_TEST_MUSL") {
        executables.push((format!("CVERIF_TEST_MUSL ({})", other.to_string_lossy()), other.into()));
    }
    if executables.is_empty() {
        eprintln!("skipping: no executable of a build for a musl target");
        return;
    }
    let Some((source, obj)) = heavies(4, "limited") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    for (name, executable) in &executables {
        let (mut reports, mut given_up) = (0, 0);
        for (jobs, kb) in [(4, 340_000), (4, 400_000), (4, 460_000), (2, 280_000), (1, 220_000)] {
            let command = format!("ulimit -v {kb} && exec \"$0\" \"$1\" \"$2\" -j {jobs} --max-paths 2000");
            let o = Command::new("sh")
                .arg("-c")
                .arg(&command)
                .arg(executable)
                .arg(&obj)
                .arg(&source)
                .output()
                .expect("run sh");
            let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            let what = format!("{name}, -j {jobs}, {kb} KiB");
            assert!(!err.contains("panicked"), "{what}:\n{out}\n{err}");
            match o.status.code() {
                Some(0 | 1) => {
                    reports += 1;
                    given_up += report_of_a_run_that_went_on(&out, &err, 8, &what).len();
                }
                // (The limit leaves no room for the stack of a thread.)
                Some(2) => assert!(err.contains("could be started"), "{what}:\n{out}\n{err}"),
                _ => {
                    assert!(
                        err.contains("cverif: out of memory: an allocation of"),
                        "{what}: it says what ended it\n{out}\n{err}"
                    );
                    assert!(
                        err.contains("Functions being verified: none"),
                        "{what}: a function was being verified, and could have been given up\n{out}\n{err}"
                    );
                }
            }
        }
        eprintln!("{name}: {reports} run(s) of 5 went on to their report, {given_up} function(s) given up");
    }
}
