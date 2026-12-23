//! Memory whose contents may change (`--unknown`, `Image::set_unknown`): what the image
//! becomes depends on the bytes that are unknown, not on the ranges that name them (issue
//! #240).  One range and the ranges that add up to it (touching, overlapping, in any order,
//! completed by the range of an object the source declares) give the same segments, and so
//! the same coverage: a word or an object lying across two of the ranges is in the image
//! like any other.
//!
//! Each comes with what must not follow from it:
//! - a binary that reads another word than the source is rejected whatever the ranges are,
//!   and no byte is proved that no proved path read;
//! - bytes beside the ranges stay known, and bytes in them stay unknown: code proved for the
//!   image's value of a word is not proved once the word, or half of it, is unknown;
//! - the image's bytes are still compared with the source's initial values across ranges.
//!
//! What follows from the bytes, not from the ranges, is also what the reports say of them
//! (the follow-ups of the issue):
//! - a range of the JSON report that is set aside has one reason, that of every byte of it:
//!   bytes set aside for different reasons are listed apart where they touch, and no byte
//!   changes state for that;
//! - a byte that several ranges name is left out of the totals once, while the summary
//!   lists each range as it was declared, with the bytes of it that rest on a declaration;
//! - in a relocatable object, which is verified with its sections placed in two ways, the
//!   reports and the result of each placement are those of the one range.
//!
//! The reproducer is the issue's: clang for a Cortex-M0, GNU ld, objcopy and nm.  Skipped
//! without them.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

/// Where the issue's link puts the code and `words` (16 bytes, to the end of the image).
const BASE: u32 = 0x8000;
const WORDS: u32 = 0x8100;
const END: u32 = 0x8110;

const READS_WORD_1: &str = "extern unsigned words[4];\n\nunsigned sample(void)\n{\n    return words[1];\n}\n";

fn dir(tag: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("unknown_split").join(tag);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The issue's build of `source`: the code at 0x8000 and `words` at 0x8100, as a raw image
/// that ends at 0x8110 with `fill` wherever the link put nothing, and the symbol table's
/// functions.  None (the test skips) without the tools.
fn build(dir: &Path, source: &str, fill: u8) -> Option<(Vec<u8>, String)> {
    let file = |name: &str| dir.join(name);
    std::fs::write(file("built.c"), source).unwrap();
    toolchain::compile_or_skip(
        Command::new("clang")
            .args(["--target=arm-none-eabi", "-mcpu=cortex-m0", "-mthumb"])
            .args(["-ffreestanding", "-Os", "-c"])
            .arg(file("built.c"))
            .arg("-o")
            .arg(file("built.o")),
        "clang",
    )?;
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-ld")
            .args(["-e", "sample", "-Ttext=0x8000", "--defsym", "words=0x8100"])
            .arg(file("built.o"))
            .arg("-o")
            .arg(file("built.elf")),
        "arm-none-eabi-ld",
    )?;
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-objcopy")
            .args(["-O", "binary", "-j", ".text", "--pad-to=0x8110"])
            .arg(format!("--gap-fill={fill:#x}"))
            .arg(file("built.elf"))
            .arg(file("built.bin")),
        "arm-none-eabi-objcopy",
    )?;
    let nm = toolchain::run_or_skip(
        Command::new("arm-none-eabi-nm")
            .args(["-n", "-S"])
            .arg(file("built.elf")),
        "arm-none-eabi-nm",
    )?;
    let functions: String = (String::from_utf8_lossy(&nm.stdout).lines())
        .filter(|l| l.split_whitespace().nth(2) == Some("T"))
        .map(|l| format!("{l}\n"))
        .collect();
    let bin = std::fs::read(file("built.bin")).unwrap();
    assert_eq!(bin.len() as u32, END - BASE, "the image ends where `words` does");
    Some((bin, functions))
}

/// A state of the JSON report's binary coverage: (start, end, state, why).
type Range = (u32, u32, String, String);

/// What a run says.
struct Run {
    /// The exit code: 0 when no difference was found, 1 for a mismatch.
    code: i32,
    /// The status of `sample`, as the JSON report has it.
    status: String,
    /// `binary_coverage` of the JSON report, whole (it has no times), and its ranges.
    coverage: String,
    proved: u32,
    total: u32,
    ranges: Vec<Range>,
    /// The differences found in the initial values.
    data: String,
    out: String,
    /// The JSON report, whole, without the times it gives.
    json: String,
    /// Where a progress log was asked for: the address `sample` was verified at and its
    /// status there, for each round of the log (a relocatable object has one for each of
    /// its two placements).
    rounds: Vec<(u32, String)>,
}

impl Run {
    /// The state of the byte at `a`, and why it is set aside if it is.
    fn at(&self, a: u32) -> (&str, &str) {
        (self.ranges.iter())
            .find(|r| r.0 <= a && a < r.1)
            .map(|r| (r.2.as_str(), r.3.as_str()))
            .unwrap_or_else(|| panic!("{a:#x} is in no range:\n{}", self.coverage))
    }

    /// The states of the bytes `lo..hi`, one after the other without repetition.
    fn states(&self, lo: u32, hi: u32) -> Vec<&str> {
        let mut all: Vec<&str> = (lo..hi).map(|a| self.at(a).0).collect();
        all.dedup();
        all
    }

    /// The ranges that are set aside, each with its reason.
    fn aside(&self) -> Vec<(u32, u32, &str)> {
        (self.ranges.iter())
            .filter(|r| r.2 == "set-aside")
            .map(|r| (r.0, r.1, r.3.as_str()))
            .collect()
    }

    /// The lines of the text report that begin with `start`.
    fn lines(&self, start: &str) -> Vec<&str> {
        self.out.lines().filter(|l| l.starts_with(start)).collect()
    }

    /// The text report without the times it gives (`12 ms`), word by word.
    fn text(&self) -> String {
        let mut text = String::new();
        for line in self.out.lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            for (i, w) in words.iter().enumerate() {
                let time = words.get(i + 1) == Some(&"ms") && w.bytes().all(|b| b.is_ascii_digit());
                text.push_str(if time { "-" } else { w });
                text.push(' ');
            }
            text.push('\n');
        }
        text
    }
}

/// The value of the field `key` in the JSON object or line `text`: a number, or a string
/// without its quotes (none of those read here has an escape).
fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let at = text.find(&format!("\"{key}\":"))? + key.len() + 3;
    let rest = text[at..].trim_start();
    match rest.strip_prefix('"') {
        Some(s) => s.split('"').next(),
        None => rest.split([',', '}', '\n']).next().map(str::trim),
    }
}

/// Verify `bin` against `source` with `symbols` (and `more`, the line of `words`) and the
/// options `ranges`, as the issue does.
fn check(dir: &Path, bin: &[u8], symbols: &str, words: &str, source: &str, ranges: &[&str]) -> Run {
    let dir = run_dir(dir);
    std::fs::write(dir.join("sample.bin"), bin).unwrap();
    std::fs::write(dir.join("sample.nm"), format!("{symbols}{words}\n")).unwrap();
    std::fs::write(dir.join("sample.c"), source).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
    cmd.args(["-j", "1", "--only", "sample", "--cpu", "cortex-m0"])
        .args(["--symbols", "sample.nm", "--base", "0x8000", "--json", "report.json"])
        .args(ranges)
        .args(["sample.bin", "sample.c"]);
    report(&dir, &mut cmd)
}

/// A directory of its own for one run, under `dir`.
fn run_dir(dir: &Path) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = dir.join(format!("run-{}", SERIAL.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run `cmd` (cverif, with its JSON report in `report.json`) in `dir`: what it says of
/// `sample`.
fn report(dir: &Path, cmd: &mut Command) -> Run {
    cmd.current_dir(dir).env_remove("CVERIF_DEBUG");
    let o = cmd.output().expect("run cverif");
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    let said = format!("{cmd:?}:\n{out}{}", String::from_utf8_lossy(&o.stderr));
    let code = o.status.code().unwrap_or_else(|| panic!("killed: {said}"));
    assert!(matches!(code, 0 | 1), "{said}");
    let json = std::fs::read_to_string(dir.join("report.json")).unwrap_or_else(|e| panic!("{e}: {said}"));
    let function = (json.lines())
        .find(|l| l.contains("\"name\":\"sample\""))
        .unwrap_or_else(|| panic!("`sample` was not verified: {said}"));
    let from = json.find("  \"binary_coverage\": {").expect("binary coverage");
    let coverage = &json[from..from + json[from..].find("\n  }").expect("its end")];
    let number = |text: &str, key: &str| -> u32 {
        (field(text, key).and_then(|v| v.parse().ok())).unwrap_or_else(|| panic!("no {key} in {text}"))
    };
    let ranges = (coverage.lines())
        .filter(|l| l.trim_start().starts_with("{\"start\":"))
        .map(|l| {
            let text = |key: &str| field(l, key).unwrap_or("").to_string();
            (number(l, "start"), number(l, "end"), text("state"), text("why"))
        })
        .collect();
    let data = (json.lines())
        .find(|l| l.starts_with("  \"data\":"))
        .expect("the data comparison")
        .to_string();
    // (The rounds of the progress log: each ends with a line `{"event":"end"}`.)
    let mut rounds = Vec::new();
    if let Ok(log) = std::fs::read_to_string(dir.join("progress.log")) {
        let done = |l: &&str| field(l, "event") == Some("done") && field(l, "name") == Some("sample");
        for l in log.lines().filter(done) {
            let status = field(l, "status").expect("a status").to_string();
            rounds.push((number(l, "address"), status));
        }
        let ends = log.lines().filter(|l| field(l, "event") == Some("end")).count();
        assert_eq!(rounds.len(), ends, "`sample` once in each round:\n{log}");
    }
    // (The times of the JSON report: `"ms":12`.)
    let mut timeless = String::with_capacity(json.len());
    let mut rest = json.as_str();
    while let Some(at) = rest.find("\"ms\":") {
        timeless.push_str(&rest[..at + 5]);
        rest = rest[at + 5..].trim_start_matches(|c: char| c.is_ascii_digit());
    }
    timeless.push_str(rest);
    Run {
        code,
        status: field(function, "status").expect("a status").to_string(),
        coverage: coverage.to_string(),
        proved: number(coverage, "proved"),
        total: number(coverage, "total"),
        ranges,
        data,
        out,
        json: timeless,
        rounds,
    }
}

/// Ways of naming the sixteen bytes of `words`, apart from the one range: two ranges that
/// meet in the middle of the word read, in both orders, at an odd address, overlapping,
/// one inside the other, three of them inside the word, and the same range twice.
const SAME_BYTES: &[&[&str]] = &[
    &["--unknown", "0x8100-0x8106", "--unknown", "0x8106-0x8110"],
    &["--unknown", "0x8106-0x8110", "--unknown", "0x8100-0x8106"],
    &["--unknown", "0x8100-0x8105", "--unknown", "0x8105-0x8110"],
    &["--unknown", "0x8100-0x8107", "--unknown", "0x8102-0x8110"],
    &["--unknown", "0x8105-0x8107", "--unknown", "0x8100-0x8110"],
    &[
        "--unknown",
        "0x8100-0x8105",
        "--unknown",
        "0x8105-0x8106",
        "--unknown",
        "0x8106-0x8107",
        "--unknown",
        "0x8107-0x8110",
    ],
    &[
        "--unknown",
        "0x8100-0x8104",
        "--unknown",
        "0x8108-0x8110",
        "--unknown",
        "0x8104-0x8108",
    ],
    &["--unknown", "0x8100-0x8110", "--unknown", "0x8100-0x8110"],
];

const WHOLE: &[&str] = &["--unknown", "0x8100-0x8110"];
const WRITABLE: &str = "00008100 00000010 B words";

/// Why a byte is set aside that an option names, as the reports say it.
const UNKNOWN: &str = "declared by the user (--unknown)";
const DATA: &str = "declared by the user (--data)";

/// The ranges the options `ranges` declare, each with the reason it gives.
fn declared(ranges: &[&str]) -> Vec<(u32, u32, &'static str)> {
    let hex = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).expect("an address");
    (ranges.chunks(2))
        .map(|option| {
            let (lo, hi) = option[1].split_once('-').expect("a range");
            let why = match option[0] {
                "--unknown" => UNKNOWN,
                "--data" => DATA,
                other => panic!("{other}"),
            };
            (hex(lo), hex(hi), why)
        })
        .collect()
}

/// The lines of the summary for the ranges that `ranges` declare when `counted` of the
/// bytes of each rest on a declaration, sorted.
fn not_counted(ranges: &[&str], counted: &[u32]) -> Vec<String> {
    let declared = declared(ranges);
    assert_eq!(declared.len(), counted.len(), "{ranges:?}");
    let mut lines: Vec<String> = (declared.iter().zip(counted))
        .map(|(&(lo, hi, why), n)| {
            let size = hi - lo;
            format!("  not counted: {n} of the {size} bytes at {lo:#x}-{hi:#x}, taken to be data: {why}")
        })
        .collect();
    lines.sort();
    lines
}

/// What the report of the run `r` with the options `ranges` says of the bytes it sets aside
/// is so of each of them: the ranges are apart and in order, each for a reason that the
/// options give for every byte of it, and the binary total of the text report is the JSON
/// report's.
fn reasons_hold(r: &Run, ranges: &[&str]) {
    let declared = declared(ranges);
    for (lo, hi, why) in r.aside() {
        for a in lo..hi {
            assert!(
                (declared.iter()).any(|d| d.0 <= a && a < d.1 && d.2 == why),
                "{ranges:?}: {a:#x} of {lo:#x}-{hi:#x} is not `{why}`:\n{}",
                r.coverage
            );
        }
    }
    for pair in r.ranges.windows(2) {
        assert!(
            pair[0].0 < pair[0].1 && pair[0].1 <= pair[1].0,
            "{ranges:?}: {}",
            r.coverage
        );
        // (Two ranges that touch differ in state, or in the reason they are set aside for.)
        if pair[0].1 == pair[1].0 {
            assert_ne!(
                (&pair[0].2, &pair[0].3),
                (&pair[1].2, &pair[1].3),
                "{ranges:?}: {}",
                r.coverage
            );
        }
    }
    let totals = format!("({} of {} code bytes proved)", r.proved, r.total);
    let line = r.lines("binary coverage:");
    assert!(
        line.len() == 1 && line[0].ends_with(&totals),
        "{ranges:?}: {line:?} is not {totals}"
    );
}

/// The issue: the load of `words[1]` lies across the two ranges.  Its four bytes are read
/// by the proved path whichever way the sixteen bytes are named, and the report is the same.
#[test]
fn ranges_that_name_the_same_bytes_give_the_same_coverage() {
    let dir = dir("issue");
    // (As the issue builds it: zero where the link put nothing.)
    let Some((bin, symbols)) = build(&dir, READS_WORD_1, 0) else {
        return;
    };
    let run = |ranges: &[&str]| check(&dir, &bin, &symbols, WRITABLE, READS_WORD_1, ranges);
    let whole = run(WHOLE);
    assert_eq!((whole.code, whole.status.as_str()), (0, "proved"), "{}", whole.out);
    assert_eq!(whole.states(WORDS + 4, WORDS + 8), ["proved"], "{}", whole.coverage);
    // The function's own bytes and the word, and nothing else of `words`.
    let code = (BASE..WORDS).filter(|&a| whole.at(a).0 == "proved").count() as u32;
    assert!(code >= 8, "{}", whole.coverage);
    assert_eq!(whole.proved, code + 4, "{}", whole.coverage);
    for a in (WORDS..WORDS + 4).chain(WORDS + 8..END) {
        assert_ne!(whole.at(a).0, "proved", "{a:#x} was not read:\n{}", whole.coverage);
    }
    for ranges in SAME_BYTES {
        let split = run(ranges);
        assert_eq!(
            (split.code, split.status.as_str()),
            (0, "proved"),
            "{ranges:?}: {}",
            split.out
        );
        assert_eq!(split.coverage, whole.coverage, "{ranges:?}");
    }
    // A range for a part of the object the source declares, which is unknown as a whole
    // (it is not `const`): alone, and beside a range that declares the rest data.  The bytes
    // are the same again, and so is what is counted.
    let parts: [&[&str]; 3] = [
        &[],
        &["--unknown", "0x8106-0x8110"],
        &["--data", "0x8100-0x8106", "--unknown", "0x8106-0x8110"],
    ];
    for ranges in parts {
        let part = run(ranges);
        assert_eq!(
            (part.code, part.status.as_str()),
            (0, "proved"),
            "{ranges:?}: {}",
            part.out
        );
        assert_eq!((part.proved, part.total), (whole.proved, whole.total), "{ranges:?}");
        for a in BASE..END {
            assert_eq!(part.at(a).0, whole.at(a).0, "{ranges:?}: {a:#x}\n{}", part.coverage);
        }
    }
}

/// With bytes that are not fill, what no proved path read is not proved: it is set aside on
/// the word of whoever declared it, each range for its own reason, also where a range of
/// one kind ends inside the word and one of the other kind begins.
#[test]
fn bytes_nobody_read_are_not_proved() {
    let dir = dir("unread");
    let Some((bin, symbols)) = build(&dir, READS_WORD_1, 0xa5) else {
        return;
    };
    let run = |ranges: &[&str]| check(&dir, &bin, &symbols, WRITABLE, READS_WORD_1, ranges);
    let unknown = "declared by the user (--unknown)";
    let data = "declared by the user (--data)";
    let whole = run(WHOLE);
    assert_eq!((whole.code, whole.status.as_str()), (0, "proved"), "{}", whole.out);
    for ranges in SAME_BYTES {
        assert_eq!(run(ranges).coverage, whole.coverage, "{ranges:?}");
    }
    let kinds: [(&[&str], &str, &str); 3] = [
        (WHOLE, unknown, unknown),
        (
            &["--data", "0x8100-0x8106", "--unknown", "0x8106-0x8110"],
            data,
            unknown,
        ),
        (
            &["--unknown", "0x8100-0x8106", "--data", "0x8106-0x8110"],
            unknown,
            data,
        ),
    ];
    for (ranges, low, high) in kinds {
        let r = run(ranges);
        assert_eq!((r.code, r.status.as_str()), (0, "proved"), "{ranges:?}: {}", r.out);
        assert_eq!((r.proved, r.total), (whole.proved, whole.total), "{ranges:?}");
        for a in WORDS..END {
            let want = match a - WORDS {
                0..4 => ("set-aside", low),
                4..8 => ("proved", ""),
                _ => ("set-aside", high),
            };
            assert_eq!(r.at(a), want, "{ranges:?}: {a:#x}\n{}", r.coverage);
        }
    }
    // Without a declaration the bytes that were not read count, as unproved.
    let none = run(&[]);
    assert_eq!(
        none.states(WORDS, END),
        ["unproved", "proved", "unproved"],
        "{}",
        none.coverage
    );
    assert_eq!((none.proved, none.total), (whole.proved, whole.total + 12));
}

/// The binary reads `words[2]` where the source reads `words[1]`: a difference, whatever
/// the ranges and wherever they meet, and nothing of `words` is proved to have been read.
#[test]
fn a_binary_that_reads_another_word_is_rejected() {
    let dir = dir("another");
    let reads_word_2 = READS_WORD_1.replace("words[1]", "words[2]");
    let Some((bin, symbols)) = build(&dir, &reads_word_2, 0xa5) else {
        return;
    };
    let run = |ranges: &[&str]| check(&dir, &bin, &symbols, WRITABLE, READS_WORD_1, ranges);
    // (Also two ranges that meet inside the word the binary reads.)
    // (And ranges of the two kinds that touch, over bytes of which it reads some.)
    let more: &[&[&str]] = &[
        &[],
        WHOLE,
        &["--unknown", "0x8100-0x810a", "--unknown", "0x810a-0x8110"],
        &["--data", "0x8104-0x810a", "--unknown", "0x810a-0x8110"],
    ];
    for ranges in more.iter().chain(SAME_BYTES) {
        let r = run(ranges);
        assert_eq!((r.code, r.status.as_str()), (1, "mismatch"), "{ranges:?}: {}", r.out);
        assert_eq!(r.proved, 0, "{ranges:?}: {}", r.coverage);
        assert!(!r.states(BASE, END).contains(&"proved"), "{ranges:?}: {}", r.coverage);
    }
    // The same binary is the source that reads `words[2]`: the word across the other
    // boundary is the one read, and the report is that of the one range.
    let run = |ranges: &[&str]| check(&dir, &bin, &symbols, WRITABLE, &reads_word_2, ranges);
    let whole = run(WHOLE);
    assert_eq!((whole.code, whole.status.as_str()), (0, "proved"), "{}", whole.out);
    assert_eq!(
        whole.states(WORDS, END),
        ["set-aside", "proved", "set-aside"],
        "{}",
        whole.coverage
    );
    assert_eq!(whole.states(WORDS + 8, WORDS + 12), ["proved"], "{}", whole.coverage);
    let split = run(&["--unknown", "0x8100-0x810a", "--unknown", "0x810a-0x8110"]);
    assert_eq!(split.coverage, whole.coverage);
}

/// Bytes the ranges do not name stay what the image holds, and bytes they name are
/// unknown, also in a piece that several ranges made.  The binary returns the constant
/// that the image has in `words[1]`, which the source declares `const`: that is the source's
/// function for this image.  It is not once the word may change, in whole or in part,
/// under one range or under two that meet in it; ranges on both sides of the word, each
/// made of two, leave the word known.
#[test]
fn unknown_bytes_are_unknown_and_the_others_are_not() {
    let dir = dir("constant");
    let Some((bin, symbols)) = build(&dir, "unsigned sample(void)\n{\n    return 0xa5a5a5a5;\n}\n", 0xa5) else {
        return;
    };
    let source = READS_WORD_1.replace("extern unsigned", "extern const unsigned");
    let run = |ranges: &[&str]| check(&dir, &bin, &symbols, "00008100 00000010 R words", &source, ranges);
    let known: [&[&str]; 3] = [
        &[],
        &["--unknown", "0x8100-0x8104", "--unknown", "0x8108-0x8110"],
        &[
            "--unknown",
            "0x8100-0x8102",
            "--unknown",
            "0x8102-0x8104",
            "--unknown",
            "0x810c-0x8110",
            "--unknown",
            "0x8108-0x810c",
        ],
    ];
    for ranges in known {
        let r = run(ranges);
        assert_eq!((r.code, r.status.as_str()), (0, "proved"), "{ranges:?}: {}", r.out);
        // (The binary does not read the word: it is not counted as read.)
        assert_eq!(
            r.states(WORDS + 4, WORDS + 8),
            ["unproved"],
            "{ranges:?}: {}",
            r.coverage
        );
    }
    let unknown: &[&[&str]] = &[
        WHOLE,
        &["--unknown", "0x8104-0x8108"],
        &["--unknown", "0x8104-0x8106"],
        &["--unknown", "0x8107-0x8108"],
        &["--unknown", "0x8104-0x8106", "--unknown", "0x8106-0x8108"],
        &["--unknown", "0x8100-0x8105", "--unknown", "0x8107-0x8110"],
    ];
    for ranges in unknown.iter().chain(SAME_BYTES) {
        let r = run(ranges);
        assert_eq!((r.code, r.status.as_str()), (1, "mismatch"), "{ranges:?}: {}", r.out);
        assert_eq!(r.proved, 0, "{ranges:?}: {}", r.coverage);
    }
}

/// The bytes of an object the source defines are compared with its initial values across
/// the ranges, and count as the object's where they are those values.  A byte that differs,
/// in either range, is a difference: the object is then not accounted for, and only the
/// word a proved path read is.
#[test]
fn initial_values_are_compared_across_the_ranges() {
    let dir = dir("defined");
    let Some((bin, symbols)) = build(&dir, READS_WORD_1, 0xa5) else {
        return;
    };
    let source = READS_WORD_1.replace(
        "extern unsigned words[4];",
        "unsigned words[4] = {0x11111111, 0x22222222, 0x33333333, 0x44444444};",
    );
    let mut image = bin.clone();
    for (i, word) in [0x11111111u32, 0x22222222, 0x33333333, 0x44444444].iter().enumerate() {
        let at = (WORDS - BASE) as usize + 4 * i;
        image[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    let run =
        |image: &[u8], ranges: &[&str]| check(&dir, image, &symbols, "00008100 00000010 D words", &source, ranges);
    let whole = run(&image, WHOLE);
    assert_eq!((whole.code, whole.status.as_str()), (0, "proved"), "{}", whole.out);
    assert!(whole.data.contains("\"compared\": 1, \"issues\": []"), "{}", whole.data);
    assert_eq!(whole.states(WORDS, END), ["proved"], "{}", whole.coverage);
    for ranges in SAME_BYTES {
        let split = run(&image, ranges);
        assert_eq!(split.coverage, whole.coverage, "{ranges:?}");
        assert_eq!(split.data, whole.data, "{ranges:?}");
    }
    for offset in [1usize, 5, 6, 13] {
        let mut wrong = image.clone();
        wrong[(WORDS - BASE) as usize + offset] ^= 0x40;
        let issue = format!("words: initial value differs at offset {offset}:");
        let one = run(&wrong, WHOLE);
        for ranges in [&[][..], WHOLE].iter().chain(SAME_BYTES) {
            let r = run(&wrong, ranges);
            assert_eq!(r.code, 1, "offset {offset}, {ranges:?}: {}", r.out);
            assert!(r.data.contains(&issue), "offset {offset}, {ranges:?}: {}", r.data);
            if !ranges.is_empty() {
                assert_eq!(r.coverage, one.coverage, "offset {offset}, {ranges:?}");
                let states = ["set-aside", "proved", "set-aside"];
                assert_eq!(r.states(WORDS, END), states, "offset {offset}, {ranges:?}");
            }
        }
    }
}

/// Bytes that are set aside for different reasons are as many ranges of the JSON report,
/// each with the reason of all its bytes, also where they touch: one range for them had the
/// reason of its first byte for all (`--data 0x8108-0x810c --unknown 0x810c-0x8110` over
/// bytes nobody reads was one range of eight bytes "declared by the user (--data)").  Bytes
/// set aside for one reason that touch are one range, as one declaration for them makes
/// them.  Only the ranges are cut: every byte is in the state it has under one declaration
/// for the same bytes, and the totals are the same.
#[test]
fn ranges_set_aside_for_different_reasons_are_listed_apart() {
    let dir = dir("reasons");
    let Some((bin, symbols)) = build(&dir, READS_WORD_1, 0xa5) else {
        return;
    };
    let run = |ranges: &[&str]| check(&dir, &bin, &symbols, WRITABLE, READS_WORD_1, ranges);
    // The eight bytes after the word that is read, which nothing reads: under one
    // declaration, of either kind.
    let one = run(&["--unknown", "0x8108-0x8110"]);
    assert_eq!((one.code, one.status.as_str()), (0, "proved"), "{}", one.out);
    assert_eq!(one.aside(), [(0x8108, 0x8110, UNKNOWN)], "{}", one.coverage);
    assert_eq!(
        one.states(WORDS, END),
        ["unproved", "proved", "set-aside"],
        "{}",
        one.coverage
    );
    let data = run(&["--data", "0x8108-0x8110"]);
    assert_eq!(data.aside(), [(0x8108, 0x8110, DATA)], "{}", data.coverage);
    // (What is listed for each case: the ranges set aside.)
    type Case = (&'static [&'static str], &'static [(u32, u32, &'static str)]);
    let cases: &[Case] = &[
        (
            &["--data", "0x8108-0x810c", "--unknown", "0x810c-0x8110"],
            &[(0x8108, 0x810c, DATA), (0x810c, 0x8110, UNKNOWN)],
        ),
        (
            &["--unknown", "0x8108-0x810c", "--data", "0x810c-0x8110"],
            &[(0x8108, 0x810c, UNKNOWN), (0x810c, 0x8110, DATA)],
        ),
        (
            &["--unknown", "0x810c-0x8110", "--data", "0x8108-0x810c"],
            &[(0x8108, 0x810c, DATA), (0x810c, 0x8110, UNKNOWN)],
        ),
        // Where the reason changes at an odd address, and twice.
        (
            &["--data", "0x8108-0x810b", "--unknown", "0x810b-0x8110"],
            &[(0x8108, 0x810b, DATA), (0x810b, 0x8110, UNKNOWN)],
        ),
        (
            &[
                "--data",
                "0x8108-0x810a",
                "--unknown",
                "0x810a-0x810f",
                "--data",
                "0x810f-0x8110",
            ],
            &[
                (0x8108, 0x810a, DATA),
                (0x810a, 0x810f, UNKNOWN),
                (0x810f, 0x8110, DATA),
            ],
        ),
        // One reason: one range, however many options give it.
        (
            &["--data", "0x8108-0x810c", "--data", "0x810c-0x8110"],
            &[(0x8108, 0x8110, DATA)],
        ),
        (
            &["--unknown", "0x8108-0x810b", "--unknown", "0x810b-0x8110"],
            &[(0x8108, 0x8110, UNKNOWN)],
        ),
    ];
    for &(ranges, listed) in cases {
        let r = run(ranges);
        assert_eq!((r.code, r.status.as_str()), (0, "proved"), "{ranges:?}: {}", r.out);
        assert_eq!(r.aside(), listed, "{ranges:?}: {}", r.coverage);
        reasons_hold(&r, ranges);
        // No byte is in another state for it, and nothing else is counted.
        assert_eq!((r.proved, r.total), (one.proved, one.total), "{ranges:?}");
        for a in BASE..END {
            assert_eq!(r.at(a).0, one.at(a).0, "{ranges:?}: {a:#x}\n{}", r.coverage);
        }
        // The summary has every range as it was declared, with the bytes of it that rest
        // on the declaration: all of them here, each in the line of one range.
        let sizes: Vec<u32> = declared(ranges).iter().map(|d| d.1 - d.0).collect();
        let mut lines = r.lines("  not counted:");
        lines.sort();
        assert_eq!(lines, not_counted(ranges, &sizes), "{ranges:?}");
        assert_eq!(sizes.iter().sum::<u32>(), 8, "{ranges:?}");
    }
    // The word that is read stays proved between two ranges set aside for one reason, and
    // between two set aside for different ones.
    let around: [(&[&str], &str, &str); 3] = [
        (&["--unknown", "0x8100-0x8110"], UNKNOWN, UNKNOWN),
        (&["--data", "0x8100-0x8110"], DATA, DATA),
        (
            &["--data", "0x8100-0x8107", "--unknown", "0x8107-0x8110"],
            DATA,
            UNKNOWN,
        ),
    ];
    for (ranges, low, high) in around {
        let r = run(ranges);
        let listed = [(0x8100, 0x8104, low), (0x8108, 0x8110, high)];
        assert_eq!(r.aside(), listed, "{ranges:?}: {}", r.coverage);
        assert_eq!(r.states(WORDS, END), ["set-aside", "proved", "set-aside"], "{ranges:?}");
        reasons_hold(&r, ranges);
    }
}

/// Ranges that overlap, and a range given twice: a byte that several of them name is left
/// out of the totals once.  The totals (the binary coverage of the summary and of the JSON
/// report, the bytes not accounted for, the score) are those of one range for the same
/// bytes, and the JSON report has each byte in one range.  The summary lists each range as
/// it was declared, with the bytes of it that rest on a declaration: the lines of two
/// ranges both count the bytes they share, so the lines do not add up to what is left out.
#[test]
fn a_byte_that_several_ranges_name_counts_once() {
    let dir = dir("shared");
    let Some((bin, symbols)) = build(&dir, READS_WORD_1, 0xa5) else {
        return;
    };
    let run = |ranges: &[&str]| check(&dir, &bin, &symbols, WRITABLE, READS_WORD_1, ranges);
    let none = run(&[]);
    assert_eq!((none.code, none.status.as_str()), (0, "proved"), "{}", none.out);
    assert!(none.lines("  not counted:").is_empty(), "{}", none.out);
    // One range for the sixteen bytes: the twelve that nothing reads are left out.
    let whole = run(WHOLE);
    assert_eq!((whole.code, whole.status.as_str()), (0, "proved"), "{}", whole.out);
    assert_eq!((whole.proved, whole.total), (none.proved, none.total - 12));
    assert_eq!(whole.lines("  not counted:"), not_counted(WHOLE, &[12]));
    reasons_hold(&whole, WHOLE);
    let totals = ["source coverage:", "binary coverage:", "score:", "verdict:"];
    // (The ranges, and of how many bytes of each the summary says that they are not
    // counted, in the order of the options.)
    let cases: &[(&[&str], &[u32])] = &[
        // Two that share four bytes, of one kind and of the two.
        (&["--unknown", "0x8100-0x810c", "--unknown", "0x8108-0x8110"], &[8, 8]),
        (&["--data", "0x8100-0x810c", "--data", "0x8108-0x8110"], &[8, 8]),
        (&["--data", "0x8100-0x810c", "--unknown", "0x8108-0x8110"], &[8, 8]),
        (&["--unknown", "0x8100-0x810c", "--data", "0x8108-0x8110"], &[8, 8]),
        // One inside the other.
        (&["--unknown", "0x8100-0x8110", "--unknown", "0x810a-0x810e"], &[12, 4]),
        (&["--data", "0x8100-0x8110", "--unknown", "0x810a-0x810e"], &[12, 4]),
        (&["--unknown", "0x8100-0x8110", "--data", "0x8102-0x8106"], &[12, 2]),
        // The same range twice, and once as each kind.
        (&["--unknown", "0x8100-0x8110", "--unknown", "0x8100-0x8110"], &[12, 12]),
        (&["--data", "0x8100-0x8110", "--data", "0x8100-0x8110"], &[12, 12]),
        (&["--data", "0x8100-0x8110", "--unknown", "0x8100-0x8110"], &[12, 12]),
        // Three, each sharing bytes with the next.
        (
            &[
                "--unknown",
                "0x8100-0x8109",
                "--data",
                "0x8107-0x810d",
                "--unknown",
                "0x810b-0x8110",
            ],
            &[5, 5, 5],
        ),
    ];
    for &(ranges, counted) in cases {
        let r = run(ranges);
        assert_eq!((r.code, r.status.as_str()), (0, "proved"), "{ranges:?}: {}", r.out);
        // The totals are those of the bytes.
        assert_eq!((r.proved, r.total), (whole.proved, whole.total), "{ranges:?}");
        for start in totals {
            assert_eq!(r.lines(start), whole.lines(start), "{ranges:?}");
            assert_eq!(r.lines(start).len(), 1, "{ranges:?}: {start}");
        }
        let unaccounted = |r: &Run| -> Vec<String> {
            (r.out.lines())
                .filter(|l| l.contains("bytes outside the known code are unaccounted for"))
                .map(str::to_string)
                .collect()
        };
        assert_eq!(unaccounted(&r), unaccounted(&whole), "{ranges:?}");
        assert_eq!(unaccounted(&r).len(), 1, "{ranges:?}");
        // Each byte is in one range of the JSON report, in the state it has under the one
        // declaration, and what is set aside is the twelve bytes.
        reasons_hold(&r, ranges);
        for a in BASE..END {
            assert_eq!(r.at(a).0, whole.at(a).0, "{ranges:?}: {a:#x}\n{}", r.coverage);
        }
        let aside: u32 = r.aside().iter().map(|x| x.1 - x.0).sum();
        assert_eq!((aside, none.total - r.total), (12, 12), "{ranges:?}: {}", r.coverage);
        if declared(ranges).iter().all(|d| d.2 == UNKNOWN) {
            assert_eq!(r.coverage, whole.coverage, "{ranges:?}");
        }
        // The summary: each range as declared, with its own bytes.
        let mut lines = r.lines("  not counted:");
        lines.sort();
        assert_eq!(lines, not_counted(ranges, counted), "{ranges:?}");
        assert!(counted.iter().sum::<u32>() > 12, "{ranges:?}: the ranges share bytes");
    }
}

/// `source` as a relocatable object with `words` in its `.text`, in front of the code:
/// four different words in the section that holds the code, read-only as the code is.  The
/// bytes of the object file, and where cverif places `words` (the addresses `--unknown`
/// takes are those of its layout).  None (the test skips) without the compiler.
fn build_object(dir: &Path, source: &str) -> Option<(Vec<u8>, u32)> {
    let words = "__asm__(\".text\\n.balign 4\\n.global words\\n.type words, %object\\nwords:\\n\
                 .word 0x11111111, 0x22222222, 0x33333333, 0x44444444\\n.size words, 16\\n\");\n";
    let file = |name: &str| dir.join(name);
    std::fs::write(file("built.c"), format!("{words}{source}")).unwrap();
    toolchain::compile_or_skip(
        Command::new("clang")
            .args(["--target=arm-none-eabi", "-mcpu=cortex-m0", "-mthumb"])
            .args(["-ffreestanding", "-Os", "-c"])
            .arg(file("built.c"))
            .arg("-o")
            .arg(file("built.o")),
        "clang",
    )?;
    let object = std::fs::read(file("built.o")).unwrap();
    let image = cverif::inputs::load(&object, 0, &[], &[], None).expect("an object file");
    assert!(image.relocatable, "a relocatable object");
    let at = (image.symbols.iter())
        .find(|s| s.name == "words")
        .map(|s| s.addr)
        .expect("`words` is in the object");
    let section = (image.segments.iter())
        .find(|s| s.addr <= at && at + 16 <= s.addr + s.data.len() as u32)
        .expect("`words` is in a section");
    assert!(
        section.name == ".text" && section.exec && !section.writable,
        "{} at {:#x}",
        section.name,
        section.addr
    );
    let held: Vec<u8> = [0x11111111u32, 0x22222222, 0x33333333, 0x44444444]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    assert_eq!(image.read_const(at, 16), Some(&held[..]));
    Some((object, at))
}

/// Verify the relocatable object `object` against `source` with the options `ranges`,
/// which are written for `words` at [`WORDS`] and given for `words` at `at`.  With a
/// progress log, for the result of each of the two placements.
fn check_object(dir: &Path, object: &[u8], at: u32, source: &str, ranges: &[&str]) -> Run {
    let dir = run_dir(dir);
    std::fs::write(dir.join("sample.o"), object).unwrap();
    std::fs::write(dir.join("sample.c"), source).unwrap();
    let ranges: Vec<String> = (ranges.chunks(2))
        .zip(declared(ranges))
        .flat_map(|(option, (lo, hi, _))| {
            let moved = format!("{:#x}-{:#x}", lo - WORDS + at, hi - WORDS + at);
            [option[0].to_string(), moved]
        })
        .collect();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
    cmd.args(["-j", "1", "--only", "sample", "--json", "report.json"])
        .args(["--progress", "progress.log"])
        .args(&ranges)
        .args(["sample.o", "sample.c"]);
    report(&dir, &mut cmd)
}

/// The statuses of the two placements of a relocatable object, which are apart.
fn placements(r: &Run) -> [&str; 2] {
    assert_eq!(r.rounds.len(), 2, "two placements: {:?}", r.rounds);
    assert_ne!(r.rounds[0].0, r.rounds[1].0, "{:?}", r.rounds);
    [r.rounds[0].1.as_str(), r.rounds[1].1.as_str()]
}

/// A relocatable object is verified with its sections placed in two ways, and the ranges
/// are moved with them: in both placements, ranges inside `.text` that name the same bytes
/// give what the one range gives, the text report and the JSON report whole.  And what must
/// not follow: an object that reads another word than the source is rejected in each of the
/// two placements whatever the ranges are.
#[test]
fn a_relocatable_object_depends_only_on_the_unknown_bytes() {
    let dir = dir("object");
    let Some((object, at)) = build_object(&dir, READS_WORD_1) else {
        return;
    };
    let run = |object: &[u8], source: &str, ranges: &[&str]| check_object(&dir, object, at, source, ranges);
    let whole = run(&object, READS_WORD_1, WHOLE);
    assert_eq!((whole.code, whole.status.as_str()), (0, "proved"), "{}", whole.out);
    assert_eq!(placements(&whole), ["proved", "proved"], "{:?}", whole.rounds);
    // (Proved without a range as well, with another report: the range changes what the
    // bytes are, see the next test.)
    let none = run(&object, READS_WORD_1, &[]);
    assert_eq!(
        (none.code, placements(&none)),
        (0, ["proved", "proved"]),
        "{}",
        none.out
    );
    assert_ne!(none.coverage, whole.coverage);
    for ranges in SAME_BYTES {
        let split = run(&object, READS_WORD_1, ranges);
        assert_eq!(
            (split.code, split.status.as_str()),
            (0, "proved"),
            "{ranges:?}: {}",
            split.out
        );
        assert_eq!(split.rounds, whole.rounds, "{ranges:?}");
        assert_eq!(split.coverage, whole.coverage, "{ranges:?}");
        assert_eq!(split.json, whole.json, "{ranges:?}");
        assert_eq!(split.text(), whole.text(), "{ranges:?}");
    }
    // The object reads `words[2]` where the source reads `words[1]`.
    let reads_word_2 = READS_WORD_1.replace("words[1]", "words[2]");
    let (other, there) = build_object(&dir, &reads_word_2).expect("the compiler built the first");
    assert_eq!(there, at);
    let more: &[&[&str]] = &[
        &[],
        WHOLE,
        &["--unknown", "0x8100-0x810a", "--unknown", "0x810a-0x8110"],
        &["--unknown", "0x8108-0x810c"],
    ];
    for ranges in more.iter().chain(SAME_BYTES) {
        let r = run(&other, READS_WORD_1, ranges);
        assert_eq!((r.code, r.status.as_str()), (1, "mismatch"), "{ranges:?}: {}", r.out);
        assert_eq!(placements(&r), ["mismatch", "mismatch"], "{ranges:?}: {:?}", r.rounds);
        assert_eq!(r.proved, 0, "{ranges:?}: {}", r.coverage);
        assert!(r.ranges.iter().all(|x| x.2 != "proved"), "{ranges:?}: {}", r.coverage);
    }
    // It is the object of the source that reads `words[2]`, with the word that is read
    // across the other boundary.
    let whole = run(&other, &reads_word_2, WHOLE);
    assert_eq!(
        (whole.code, placements(&whole)),
        (0, ["proved", "proved"]),
        "{}",
        whole.out
    );
    let split = run(
        &other,
        &reads_word_2,
        &["--unknown", "0x8100-0x810a", "--unknown", "0x810a-0x8110"],
    );
    assert_eq!((split.code, &split.rounds), (0, &whole.rounds), "{}", split.out);
    assert_eq!((&split.json, split.text()), (&whole.json, whole.text()));
}

/// In both placements the bytes the ranges name are unknown, also in a piece that several
/// ranges made, and the bytes beside them are what the object holds.  The object returns
/// the constant that it has in `words[1]`, in the section of its code: that is the source's
/// function for this object.  It is not once the word may change, in whole or in part,
/// under one range or under two that meet in it, and each placement says so; ranges on
/// both sides of the word, each made of two, leave the word what it is.
#[test]
fn unknown_bytes_of_a_relocatable_object_are_unknown_in_both_placements() {
    let dir = dir("object-constant");
    let constant = "unsigned sample(void)\n{\n    return 0x22222222;\n}\n";
    let Some((object, at)) = build_object(&dir, constant) else {
        return;
    };
    let run = |ranges: &[&str]| check_object(&dir, &object, at, READS_WORD_1, ranges);
    let known: [&[&str]; 3] = [
        &[],
        &["--unknown", "0x8100-0x8104", "--unknown", "0x8108-0x8110"],
        &[
            "--unknown",
            "0x8100-0x8102",
            "--unknown",
            "0x8102-0x8104",
            "--unknown",
            "0x810c-0x8110",
            "--unknown",
            "0x8108-0x810c",
        ],
    ];
    for ranges in known {
        let r = run(ranges);
        assert_eq!((r.code, r.status.as_str()), (0, "proved"), "{ranges:?}: {}", r.out);
        assert_eq!(placements(&r), ["proved", "proved"], "{ranges:?}: {:?}", r.rounds);
    }
    let unknown: &[&[&str]] = &[
        WHOLE,
        &["--unknown", "0x8104-0x8108"],
        &["--unknown", "0x8104-0x8106"],
        &["--unknown", "0x8107-0x8108"],
        &["--unknown", "0x8104-0x8106", "--unknown", "0x8106-0x8108"],
        &["--unknown", "0x8100-0x8105", "--unknown", "0x8107-0x8110"],
    ];
    for ranges in unknown.iter().chain(SAME_BYTES) {
        let r = run(ranges);
        assert_eq!((r.code, r.status.as_str()), (1, "mismatch"), "{ranges:?}: {}", r.out);
        assert_eq!(placements(&r), ["mismatch", "mismatch"], "{ranges:?}: {:?}", r.rounds);
        assert_eq!(r.proved, 0, "{ranges:?}: {}", r.coverage);
    }
}

/// The report of a relocatable object is made of those of its two placements, byte by
/// byte: there too a range that is set aside ends where the reason changes, and the ranges
/// of the report are those it lists with their reasons.  (No two options give reasons that
/// touch in an object file, whose bytes that may change are not among those counted: the
/// reasons are given here as a caller of the library gives them, for bytes of `.text`
/// that nothing reads.)
#[test]
fn reasons_are_kept_apart_in_both_placements() {
    let dir = dir("object-reasons");
    let Some((object, at)) = build_object(&dir, READS_WORD_1) else {
        return;
    };
    let mut image = cverif::inputs::load(&object, 0, &[], &[], None).expect("an object file");
    let (first, second, third) = (
        (at + 8, at + 11, "first".to_string()),
        (at + 11, at + 14, "second".to_string()),
        (at + 14, at + 16, "first".to_string()),
    );
    image.set_aside = vec![first.clone(), second.clone(), third.clone()];
    let options = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_text("sample.c", READS_WORD_1, &options).expect("the source");
    let mut options = cverif::verify::Options::default();
    options.jobs = 1;
    let r = cverif::verify::verify(&prog, &image, &options);
    assert_eq!(r.funcs.len(), 1);
    assert_eq!(r.funcs[0].status, cverif::verify::Status::Proved);
    let state = |a: u32| {
        let range = r.bin_ranges.iter().find(|x| x.start <= a && a < x.end);
        range.map(|x| x.state.label())
    };
    let states: Vec<Option<&str>> = (at..at + 16).map(state).collect();
    let mut expected = vec![Some("unproved"); 4];
    expected.extend([Some("proved"); 4]);
    expected.extend([Some("set-aside"); 8]);
    assert_eq!(states, expected, "{:x?}", r.bin_ranges);
    let aside: Vec<(u32, u32)> = (r.bin_ranges.iter())
        .filter(|x| x.state == cverif::verify::ByteState::SetAside)
        .map(|x| (x.start, x.end))
        .collect();
    assert_eq!(aside, [(at + 8, at + 11), (at + 11, at + 14), (at + 14, at + 16)]);
    assert_eq!(r.set_aside, [first, second, third]);
    let json = cverif::report::json(&r, &image, "sample.o");
    for (lo, hi, why) in &r.set_aside {
        let line = (json.lines())
            .find(|l| l.contains(&format!("\"start\":{lo},")))
            .unwrap_or_else(|| panic!("no range at {lo:#x}: {json}"));
        assert_eq!(
            (field(line, "end"), field(line, "state"), field(line, "why")),
            (Some(hi.to_string().as_str()), Some("set-aside"), Some(why.as_str())),
            "{line}"
        );
    }
    // One reason for bytes that touch: one range.
    image.set_aside = vec![(at + 8, at + 12, "one".into()), (at + 12, at + 16, "one".into())];
    let r = cverif::verify::verify(&prog, &image, &options);
    assert_eq!(r.set_aside, [(at + 8, at + 16, "one".to_string())]);
    assert_eq!(r.funcs[0].status, cverif::verify::Status::Proved);
}

/// What a segment is to the comparisons below: its name, where it is, whether it is
/// writable and executable, where it is loaded from, and its bytes.
type Shape = (String, u32, bool, bool, Option<u32>, Vec<u8>);

fn shape(image: &Image) -> Vec<Shape> {
    (image.segments.iter())
        .map(|s| (s.name.clone(), s.addr, s.writable, s.exec, s.load_addr, s.data.clone()))
        .collect()
}

/// `Image::set_unknown` itself, on a raw image of two segments (code, then data): the
/// segments are those of one call for the same bytes however the calls name them, every
/// byte is still where it was, and what is cut and made one again is one segment's bytes:
/// two segments the image came with stay two, though both are unknown where they meet.
#[test]
fn the_segments_depend_only_on_the_unknown_bytes() {
    let bytes: Vec<u8> = (0..0x60u32).map(|i| (i * 7 + 3) as u8).collect();
    let table = "00008000 00000010 T code\n00008020 00000040 R table\n";
    let base = Image::from_raw(&bytes, BASE, table).expect("a raw image");
    let whole = |image: &Image| -> Vec<u8> {
        let mut at = BASE;
        let mut all = Vec::new();
        for s in &image.segments {
            assert_eq!(s.addr, at, "the segments follow one another");
            at += s.data.len() as u32;
            all.extend_from_slice(&s.data);
        }
        all
    };
    assert_eq!(whole(&base), bytes);
    // The data: the last segment, which nothing can execute.
    let data = base.segments.last().unwrap();
    assert!(
        base.segments.len() >= 2 && !data.exec && !data.writable,
        "{:?}",
        shape(&base)
    );
    let (lo, hi) = (data.addr, data.addr + data.data.len() as u32);
    assert!(hi - lo >= 0x40, "{lo:#x}-{hi:#x}");
    let after = |ranges: &[(u32, u32)]| -> Image {
        let mut image = base.clone();
        for &(a, b) in ranges {
            image.set_unknown(a, b);
        }
        assert_eq!(whole(&image), bytes, "{ranges:x?}");
        image
    };
    let (a, b) = (lo + 0x08, lo + 0x30);
    let one = after(&[(a, b)]);
    // (What is known before the range, the range, what is known after it.)
    assert_eq!(one.segments.len(), base.segments.len() + 2);
    let piece = one
        .segments
        .iter()
        .find(|s| s.addr == a)
        .expect("the range is a segment");
    assert!(piece.writable && !piece.exec && piece.data.len() as u32 == b - a);
    let same: &[&[(u32, u32)]] = &[
        &[(a, a + 0x14), (a + 0x14, b)],
        &[(a + 0x14, b), (a, a + 0x14)],
        &[(a, a + 0x15), (a + 0x15, b)],
        &[(a, a + 0x20), (a + 0x10, b)],
        &[(a + 0x10, a + 0x18), (a, b)],
        &[(a, b), (a + 0x10, a + 0x18)],
        &[(a, a + 0x08), (b - 0x08, b), (a + 0x08, b - 0x08)],
        &[(a + 0x08, b - 0x08), (a, a + 0x08), (b - 0x08, b)],
        &[(a, a + 1), (a + 1, a + 2), (a + 2, a + 3), (a + 3, b)],
        &[(a, b), (a, b)],
    ];
    for ranges in same {
        assert_eq!(shape(&after(ranges)), shape(&one), "{ranges:x?}");
    }
    // Ranges that do not touch stay apart, with the known bytes between them known.
    let apart = after(&[(a, a + 0x10), (a + 0x11, b)]);
    assert_eq!(apart.segments.len(), base.segments.len() + 4);
    let between = apart.segments.iter().find(|s| s.addr == a + 0x10).unwrap();
    assert!(!between.writable && between.data.len() == 1);
    assert_eq!(
        apart.read_const(a + 0x10, 1),
        Some(&bytes[(a + 0x10 - BASE) as usize..][..1])
    );
    assert_eq!(apart.read_const(a + 0x0f, 1), None);
    assert_eq!(apart.read_const(a + 0x11, 1), None);
    // Across the two segments of the image: a piece of each, in one call or in several.
    let (c, d) = (lo - 0x08, lo + 0x08);
    let across = after(&[(c, d)]);
    let pieces: Vec<(u32, usize)> = (across.segments.iter())
        .filter(|s| s.writable)
        .map(|s| (s.addr, s.data.len()))
        .collect();
    assert_eq!(pieces, [(c, 8), (lo, 8)]);
    for ranges in [
        &[(c, lo), (lo, d)][..],
        &[(lo, d), (c, lo)],
        &[(c, lo + 4), (lo - 4, d)],
        &[(c + 4, d - 4), (c, d)],
    ] {
        assert_eq!(shape(&after(ranges)), shape(&across), "{ranges:x?}");
    }
    // And with the range of before, which touches the second piece: one segment with it.
    let both = after(&[(c, d), (a, b)]);
    assert_eq!(shape(&both), shape(&after(&[(a, b), (lo, d), (c, lo)])));
    assert_eq!(shape(&both), shape(&after(&[(c, b)])));
}
