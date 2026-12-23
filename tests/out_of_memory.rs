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
    // (A request this old is answered by the first function that builds a term, however
    // small it is.)
    std::thread::sleep(std::time::Duration::from_millis(1100));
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

/// The executable, when an allocation fails while it verifies a function (here the first
/// one a verifying thread makes, see `CVERIF_TEST_ALLOC_FAIL`): the function in progress
/// that takes long is given up, the others are proved, and the report is written, with
/// the count of the functions given up in the summary and a warning on the standard error.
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
        .env("CVERIF_TEST_ALLOC_FAIL", "1")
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
/// free again, and the reserve is set aside from that; while it cannot be, every function
/// that builds a term is given up in its turn, down to the smallest.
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
