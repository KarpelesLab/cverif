//! A limit on the memory of the run (`--memory-limit`, issue #191): the run backs off before
//! the system refuses it memory or ends it.
//!
//! * Functions that fit in the limit one at a time but not together are all verified: the
//!   one that holds the most is given up when memory runs short, and has a second turn
//!   once the others are over.  The results are those of a run without a limit.
//! * A function that does not fit in the limit on its own is `BOUNDED`, `out of memory`,
//!   and everything else has the result of a run without a limit.
//! * The report is whole in both cases, and the memory of the process stays under the
//!   limit (measured on Linux: the most resident memory the process had, with a margin for
//!   what a loaded machine lets a run allocate between two looks at its memory).

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MB: u64 = 1 << 20;

/// Four functions whose verification takes some 125 MB each with `--max-paths 8000` (the
/// one of `tests/corpus/out_of_memory.c`, with other constants), and small ones between.
fn hungry() -> String {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/out_of_memory.c");
    let text = std::fs::read_to_string(corpus)
        .expect("read the corpus")
        .replace("\r\n", "\n");
    let from = text.find("void heavy(").expect("the function");
    let to = text.find("uint32_t small_after").expect("the function after it");
    let heavy = &text[from..to];
    let mut out = String::from("#include <stdint.h>\n");
    for i in 0..4 {
        out.push_str(
            &heavy
                .replace("void heavy(", &format!("void heavy{i}("))
                .replace("101u", &format!("{}u", 201 + 2 * i)),
        );
        let _ = writeln!(
            out,
            "uint32_t small{i}(uint32_t a, uint32_t b) {{ return (a ^ b) + (a & {}); }}",
            i + 1
        );
    }
    out
}

/// The source and its object for a Cortex-M3, or None (the test skips) without the GNU ARM
/// tools.
fn build() -> Option<(PathBuf, PathBuf)> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("memory_budget-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("hungry.c");
    std::fs::write(&source, hungry()).unwrap();
    let object = dir.join("hungry.o");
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

fn run(object: &Path, source: &Path, limit: &str, json: Option<&Path>) -> Run {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cverif"));
    command
        .arg(object)
        .arg(source)
        .args(["-j", "4", "--max-paths", "8000", "--memory-limit", limit]);
    if let Some(json) = json {
        command.arg("--json").arg(json);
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
    Run {
        code: status.code(),
        out: read_out.join().unwrap(),
        err: read_err.join().unwrap(),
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

#[test]
fn a_run_under_a_memory_limit_backs_off_and_writes_its_report() {
    let Some((object, source)) = build() else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    // Without a limit: every function is proved, and the four large ones are verified at
    // once.
    let free = run(&object, &source, "0", None);
    assert_eq!(free.code, Some(0), "{}\n{}", free.out, free.err);
    let expected = results(&free.out);
    assert_eq!(expected.len(), 8, "{}", free.out);
    assert!(expected.iter().all(|r| r.1 == "PROVED"), "{}", free.out);
    assert!(!free.err.contains("out of memory"), "{}", free.err);
    if cfg!(target_os = "linux") {
        assert!(
            free.peak > 330 * MB,
            "the run is to need more than the limits below: {} MB",
            free.peak / MB
        );
    }

    // A limit that one of the large functions fits in, but not two with what the run
    // holds besides: all are verified, one after the other where they must be.
    let json = object.with_extension("json");
    let fits = run(&object, &source, "250M", Some(&json));
    assert_eq!(fits.code, Some(0), "{}\n{}", fits.out, fits.err);
    assert_eq!(results(&fits.out), expected, "{}\n{}", fits.out, fits.err);
    let report = std::fs::read_to_string(&json).expect("the report is written");
    assert!(report.trim_end().ends_with('}'), "the report is whole");
    assert!(!report.contains("out of memory"), "{report}");
    // (The limit is on the anonymous memory of the process and the high-water mark also
    // counts the pages of the executable; 40 MB on top for those and for a busy machine.)
    assert!(
        fits.peak <= 290 * MB,
        "limit 250 MB, peak {} MB\n{}",
        fits.peak / MB,
        fits.err
    );

    // A limit that none of them fits in: each is given up and says so, the others are
    // proved, and the report is whole.
    let short = run(&object, &source, "100M", Some(&json));
    assert_eq!(short.code, Some(0), "{}\n{}", short.out, short.err);
    let got = results(&short.out);
    assert_eq!(got.len(), expected.len(), "{}", short.out);
    for ((name, status, given_up), (name0, status0, _)) in got.iter().zip(&expected) {
        assert_eq!(name, name0);
        if name.starts_with("heavy") {
            assert!(status == "BOUNDED" && *given_up, "{name}: {}", short.out);
        } else {
            assert!(status == status0 && !*given_up, "{name}: {}", short.out);
        }
    }
    assert!(
        short
            .out
            .contains("4 of the bounded given up: the process ran out of memory"),
        "{}",
        short.out
    );
    assert!(
        short.err.contains("cverif: warning: out of memory") && short.err.contains("--memory-limit"),
        "{}",
        short.err
    );
    let report = std::fs::read_to_string(&json).expect("the report is written");
    assert!(report.trim_end().ends_with('}'), "the report is whole");
    assert_eq!(report.matches("out of memory: ").count(), 4, "{report}");
    assert!(
        short.peak <= 140 * MB,
        "limit 100 MB, peak {} MB\n{}",
        short.peak / MB,
        short.err
    );
    let _ = std::fs::remove_dir_all(object.parent().unwrap());
}

/// A long display clear as in OneKey Pro. With 6,000 steps the samples
/// alone used over 200 MiB. The proof should reach its ordinary step limit
/// with room left, even with the memory watch active.
#[test]
fn sampling_a_display_clear_fits_before_the_step_limit() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("display_clear-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("clear.c"),
        "void clear(void) {
            unsigned short *pixels = (unsigned short *)0xd0400000;
            for (unsigned i = 0; i < 480 * 800; i++) pixels[i] = 0;
        }",
    )
    .unwrap();
    let code: [u16; 12] = [
        0x4b03, 0x2100, 0x4a03, // load start, zero and end
        0xf823, 0x1b02, // strh.w r1, [r3], #2
        0x4293, 0xd1fb, 0x4770, // cmp r3, r2; bne back; bx lr
        0, 0xd040, 0xb800, 0xd04b,
    ];
    std::fs::write(
        dir.join("clear.bin"),
        code.into_iter().flat_map(u16::to_le_bytes).collect::<Vec<_>>(),
    )
    .unwrap();
    std::fs::write(dir.join("clear.nm"), "00008001 00000018 T clear\n").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .current_dir(&dir)
        .args([
            "clear.bin",
            "--base",
            "0x8000",
            "--cpu",
            "cortex-m7",
            "--symbols",
            "clear.nm",
            "clear.c",
        ])
        .args(["--memory-limit", "160M", "--max-steps", "6000", "--work-limit", "30000"])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&result.stdout);
    let err = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{out}\n{err}");
    assert_eq!(results(&out), [("clear".into(), "BOUNDED".into(), false)], "{out}");
    assert!(
        out.contains("step limit") && !err.contains("out of memory"),
        "{out}\n{err}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The sizes `--memory-limit` takes, and what it says of one it cannot read.
#[test]
fn the_sizes_of_a_limit() {
    use cverif::mem::parse_size;
    assert_eq!(parse_size("0"), Some(0));
    assert_eq!(parse_size("1048576"), Some(1 << 20));
    assert_eq!(parse_size("512K"), Some(512 << 10));
    assert_eq!(parse_size("250M"), Some(250 << 20));
    assert_eq!(parse_size("96G"), Some(96 << 30));
    assert_eq!(parse_size("96GiB"), Some(96 << 30));
    assert_eq!(parse_size("2 gb"), Some(2 << 30));
    assert_eq!(parse_size("1T"), Some(1 << 40));
    for bad in ["", "G", "-1", "1.5G", "12X", "99999999999999999999", "99999999999T"] {
        assert_eq!(parse_size(bad), None, "{bad:?}");
    }
    let o = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .args(["--memory-limit", "lots", "x.elf"])
        .output()
        .expect("run cverif");
    assert_eq!(o.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("--memory-limit lots: not a size"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}
