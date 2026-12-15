//! A run that grows without end must not take the machine with it, and a run that is stopped
//! must leave what it established behind (issue #121):
//!
//! * the terms a function's verification builds are capped (`Options::max_terms`) at every
//!   term, not only between steps: a function that reaches the cap is `BOUNDED` (memory
//!   limit), the same in every run and with any number of threads, and the others are
//!   verified as usual;
//! * `--progress` writes a line for each function as its verification starts and ends.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/arith.c")
}

/// The corpus built for a Cortex-M3, or None (the test skips) without the GNU ARM tools.
fn build(tag: &str) -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("memory_limit");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!("{tag}-{}.o", std::process::id()));
    let out = toolchain::compile_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m3", "-mthumb", "-Os", "-ffreestanding", "-c"])
            .arg(source())
            .arg("-o")
            .arg(&obj),
        "arm-none-eabi-gcc",
    )?;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some(obj)
}

fn check(obj: &Path, max_terms: usize, jobs: usize) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[source()], &copts).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.jobs = jobs;
        built.work_limit = 30_000;
        built.max_terms = max_terms;
        built
    };
    verify(&prog, &image, &opts)
}

fn statuses(r: &Report) -> Vec<(String, Status)> {
    let mut v: Vec<(String, Status)> = r.funcs.iter().map(|f| (f.name.clone(), f.status.clone())).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

#[test]
fn a_function_past_the_cap_on_terms_is_bounded() {
    let Some(obj) = build("cap") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let free = statuses(&check(&obj, 20_000_000, 2));
    // A cap that the smallest functions stay under and the others do not.
    let capped = check(&obj, 95, 2);
    let st = statuses(&capped);
    assert_eq!(st.len(), free.len(), "every function has a result");
    let limited: Vec<&str> = (st.iter())
        .filter(|(_, s)| matches!(s, Status::Bounded(why) if why.starts_with("memory limit")))
        .map(|(n, _)| n.as_str())
        .collect();
    assert!(!limited.is_empty(), "some function reaches a cap of 95 terms: {st:?}");
    for ((name, s), (_, s0)) in st.iter().zip(&free) {
        // Nothing is proved or refuted that was not without the cap, and a function stopped
        // at the cap is no defect of the verifier.
        assert!(
            !matches!(s, Status::Inconclusive(why) if why.contains("internal error")),
            "{name}: {s:?}"
        );
        if matches!(s, Status::Proved) {
            assert_eq!(s0, &Status::Proved, "{name}");
        }
        assert!(!matches!(s, Status::Mismatch(_)), "{name}: {s:?}");
    }
    assert!(
        st.iter().any(|(_, s)| matches!(s, Status::Proved)),
        "the functions under the cap are proved: {st:?}"
    );
    // Where it stops does not depend on the machine or on the threads: it counts terms.
    assert_eq!(statuses(&check(&obj, 95, 1)), st, "the same with one thread");
    assert_eq!(statuses(&check(&obj, 95, 4)), st, "the same with four threads");
}

#[test]
fn progress_log_has_a_line_for_each_start_and_end() {
    let Some(obj) = build("progress") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let log = obj.with_extension("progress");
    std::fs::write(&log, "left from an earlier run\n").unwrap();
    let json = obj.with_extension("json");
    let o = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&obj)
        .arg(source())
        .args(["--work-limit", "30000", "-j", "2", "--progress"])
        .arg(&log)
        .arg("--json")
        .arg(&json)
        .output()
        .expect("run cverif");
    assert!(o.status.code().is_some(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(!text.contains("earlier run"), "the log is the run's own:\n{text}");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.last(), Some(&"{\"event\":\"end\"}"), "{text}");
    let report = std::fs::read_to_string(&json).unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    let mut verified = 0;
    for l in out.lines() {
        let mut w = l.split_whitespace();
        let (Some(status), Some(name)) = (w.next(), w.next()) else {
            continue;
        };
        if !["PROVED", "BOUNDED", "MISMATCH", "INCONCLUSIVE", "UNSUPPORTED"].contains(&status) {
            continue;
        }
        verified += 1;
        let quoted = format!("\"name\":\"{name}\"");
        let start = lines
            .iter()
            .position(|l| l.contains("\"event\":\"start\"") && l.contains(&quoted));
        let done = lines
            .iter()
            .position(|l| l.contains("\"event\":\"done\"") && l.contains(&quoted));
        let (Some(start), Some(done)) = (start, done) else {
            panic!("{name}: no start or no end in the log:\n{text}");
        };
        assert!(start < done, "{name}: ends before it starts:\n{text}");
        // (The function's own result, which the final report has too, here.)
        let status = status.to_lowercase();
        assert!(
            lines[done].contains(&format!("\"status\":\"{status}\"")),
            "{name}: {}",
            lines[done]
        );
        assert!(report.contains(&quoted), "{name} in the report");
    }
    assert!(verified > 10, "{out}");
    // (A relocatable object is verified in two placements: a round of lines each.)
    let rounds = lines.iter().filter(|l| **l == "{\"event\":\"end\"}").count();
    assert_eq!(
        lines.len(),
        rounds * (2 * verified + 1),
        "one start and one end each:\n{text}"
    );
}

/// GCC 16.2.1's Cortex-M3 -Os code from #162. The fixed trip count needs
/// many steps on a single path, even without undetermined branches.
#[test]
fn max_steps_bounds_each_path_independently_of_work_and_time() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("steps-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("steps.bin"),
        [
            0x42, 0x1e, 0x00, 0xf6, 0xff, 0x73, 0x00, 0x20, 0x12, 0xf8, 0x01, 0x1f, 0x9a, 0x42, 0x08, 0x44, 0xfa, 0xd1,
            0x70, 0x47,
        ],
    )
    .unwrap();
    std::fs::write(dir.join("steps.nm"), "00010000 00000014 T total\n").unwrap();
    std::fs::write(
        dir.join("steps.c"),
        "unsigned total(const unsigned char *p) {
            unsigned x = 0;
            for (unsigned i = 0; i < 4096; ++i) x += p[i];
            return x;
        }",
    )
    .unwrap();
    std::fs::write(
        dir.join("steps.rs"),
        "#![no_std]
        #[unsafe(no_mangle)]
        pub fn total(p: &[u8; 4096]) -> u32 {
            let mut x = 0u32;
            for i in 0..4096 { x += p[i] as u32; }
            x
        }",
    )
    .unwrap();
    let run = |source: &str, options: &[&str], code| {
        let output = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .current_dir(&dir)
            .args(["--cpu", "cortex-m3", "--base", "0x10000", "--symbols", "steps.nm"])
            .args(options)
            .args(["steps.bin", source])
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.code(), Some(code), "{text}");
        text
    };
    let text = run("steps.c", &[], 0);
    assert!(
        text.starts_with("BOUNDED") && text.contains("step limit (--max-steps 20000)"),
        "{text}"
    );
    assert!(run("steps.c", &["--max-steps", "-1"], 2).contains("--max-steps needs a number"));
    for source in ["steps.c", "steps.rs"] {
        let text = run(source, &["--max-steps", "50"], 0);
        assert!(
            text.starts_with("BOUNDED") && text.contains("step limit (--max-steps 50)"),
            "{text}"
        );
        let text = run(source, &["--max-steps", "90000"], 0);
        assert!(text.starts_with("PROVED"), "{text}");
        for (option, value, cause) in [("--work-limit", "1", "work limit"), ("--time-limit", "0", "time limit")] {
            let text = run(source, &["--max-steps", "90000", option, value], 0);
            assert!(text.starts_with("BOUNDED") && text.contains(cause), "{text}");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
