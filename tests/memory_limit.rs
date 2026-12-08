//! A run that is stopped must leave what it established behind (issue #121): `--progress`
//! writes a line for each function as its verification starts and ends.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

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
