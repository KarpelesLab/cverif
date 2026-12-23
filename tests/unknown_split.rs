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
//!   reports and the result of each placement are those of the one range;
//! - in an ELF file or an object, whose coverage is that of the code sections, the bytes of
//!   a code section that a range names are listed as declared, not left out of the total
//!   without a word, and no other section starts to count for being named;
//! - a word of those bytes that a proved path reads counts as read there as it does on a
//!   raw image, and only such a word: none where the function does not read, or is not
//!   proved.  Which bytes those are is what the image records of the ranges, whatever its
//!   sections are called (an ELF section may be called `raw`, as the loader calls the
//!   bytes of a raw image);
//! - what the JSON report says of a range (its section and the offset in it, whether the
//!   image knows it to be code) it says of every byte of it: a range ends with its section
//!   and where code meets bytes that are declared unknown, and its offset is one in the
//!   section, whatever is declared before it.  Every report of this file is checked for
//!   that ([`ranges_describe_their_bytes`]).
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
    /// Where the JSON report says each of `ranges` is: its section, the offset of its first
    /// byte there, and whether the image knows it to be code, where the report says.
    places: Vec<(String, u32, Option<bool>)>,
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
    let r = report(&dir, &mut cmd);
    let table = format!("{symbols}{words}\n");
    let image = cverif::inputs::load(bin, BASE, &[], &[table], None).expect("a raw image");
    assert!(image.soft_bounds, "an image that does not say what is code");
    ranges_describe_their_bytes(&r, &image, ranges);
    r
}

/// What the JSON report of `r` says of a range, it says of every byte of it.  `image` is
/// the file as it is loaded, without the options `options` of the run: a range lies in one
/// of its segments, `section` is that segment's name and `section_offset` the offset of the
/// first byte there (so the bytes that follow are at the offsets that follow, whatever is
/// declared unknown before them), and the bytes are of one kind: code as the image has it
/// and not declared unknown, or not.  `known_code`, which the report gives where the image
/// does not say what is code, is that kind.  And a range ends for nothing else: two ranges
/// that touch differ in state, in the reason they are set aside for, or in what the image
/// says of them.
fn ranges_describe_their_bytes(r: &Run, image: &Image, options: &[&str]) {
    let unknown: Vec<(u32, u32, &str)> = (declared(options).into_iter()).filter(|d| d.2 == UNKNOWN).collect();
    // (What the image says of a byte: the segment it is in, and whether it is code.)
    let kind = |a: u32| -> (usize, bool) {
        let holds = |s: &cverif::image::Segment| s.addr <= a && a - s.addr < s.data.len() as u32;
        let segment = (image.segments.iter())
            .position(holds)
            .unwrap_or_else(|| panic!("{a:#x} is in no segment:\n{}", r.coverage));
        let declared = unknown.iter().any(|u| u.0 <= a && a < u.1);
        (segment, image.segments[segment].exec && !declared)
    };
    assert_eq!(r.ranges.len(), r.places.len());
    for (range, (section, offset, known_code)) in r.ranges.iter().zip(&r.places) {
        let (segment, code) = kind(range.0);
        for a in range.0..range.1 {
            assert_eq!(
                kind(a),
                (segment, code),
                "{options:?}: {a:#x} of {:#x}-{:#x}\n{}",
                range.0,
                range.1,
                r.coverage
            );
        }
        let held = &image.segments[segment];
        assert_eq!(
            (section.as_str(), *offset, *known_code),
            (
                held.name.as_str(),
                range.0 - held.addr,
                image.soft_bounds.then_some(code)
            ),
            "{options:?}: {:#x}-{:#x}\n{}",
            range.0,
            range.1,
            r.coverage
        );
    }
    for pair in r.ranges.windows(2) {
        if pair[0].1 == pair[1].0 && (&pair[0].2, &pair[0].3) == (&pair[1].2, &pair[1].3) {
            assert_ne!(
                kind(pair[0].1 - 1),
                kind(pair[1].0),
                "{options:?}: two ranges for nothing at {:#x}\n{}",
                pair[1].0,
                r.coverage
            );
        }
    }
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
    let listed = || coverage.lines().filter(|l| l.trim_start().starts_with("{\"start\":"));
    let ranges = listed()
        .map(|l| {
            let text = |key: &str| field(l, key).unwrap_or("").to_string();
            (number(l, "start"), number(l, "end"), text("state"), text("why"))
        })
        .collect();
    let places = listed()
        .map(|l| {
            let section = field(l, "section").unwrap_or_else(|| panic!("no section in {l}"));
            let code = field(l, "known_code").map(|v| v == "true");
            (section.to_string(), number(l, "section_offset"), code)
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
        places,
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
    // (Two ranges that touch differ in state, in the reason they are set aside for, or in
    // what the image says of their bytes: see `ranges_describe_their_bytes`, which every
    // run is checked with.)
    for pair in r.ranges.windows(2) {
        assert!(
            pair[0].0 < pair[0].1 && pair[0].1 <= pair[1].0,
            "{ranges:?}: {}",
            r.coverage
        );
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
    check_file(dir, "sample.o", object, source, &moved(ranges, at))
}

/// The options `ranges`, which are written for `words` at [`WORDS`], for `words` at `at`.
fn moved(ranges: &[&str], at: u32) -> Vec<String> {
    (ranges.chunks(2))
        .zip(declared(ranges))
        .flat_map(|(option, (lo, hi, _))| {
            let moved = format!("{:#x}-{:#x}", lo - WORDS + at, hi - WORDS + at);
            [option[0].to_string(), moved]
        })
        .collect()
}

/// Verify the ELF file or relocatable object `bytes`, written as `name`, against `source`
/// with the options `options` as they are.  With a progress log.
fn check_file(dir: &Path, name: &str, bytes: &[u8], source: &str, options: &[String]) -> Run {
    let dir = run_dir(dir);
    std::fs::write(dir.join(name), bytes).unwrap();
    std::fs::write(dir.join("sample.c"), source).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
    cmd.args(["-j", "1", "--only", "sample", "--json", "report.json"])
        .args(["--progress", "progress.log"])
        .args(options)
        .args([name, "sample.c"]);
    let r = report(&dir, &mut cmd);
    let image = cverif::inputs::load(bytes, 0, &[], &[], None).expect("an ELF file");
    // (The options that declare ranges: the others say what is verified.)
    let declaring = |option: &&[String]| matches!(option[0].as_str(), "--unknown" | "--data");
    let ranges: Vec<&str> = (options.chunks(2).filter(declaring).flatten())
        .map(String::as_str)
        .collect();
    ranges_describe_their_bytes(&r, &image, &ranges);
    r
}

/// The statuses of the two placements of a relocatable object, which are apart.
fn placements(r: &Run) -> [&str; 2] {
    assert_eq!(r.rounds.len(), 2, "two placements: {:?}", r.rounds);
    assert_ne!(r.rounds[0].0, r.rounds[1].0, "{:?}", r.rounds);
    [r.rounds[0].1.as_str(), r.rounds[1].1.as_str()]
}

/// The text report of `r` without the times it gives and without the lines of the ranges
/// that were declared, which the summary has as they were declared.
fn text_but_declared(r: &Run) -> String {
    let text = r.text();
    let lines = text.lines().filter(|l| !l.starts_with("not counted:"));
    lines.map(|l| format!("{l}\n")).collect()
}

/// The lines of the summary for the ranges `ranges` (written for `words` at [`WORDS`],
/// given for `words` at `at`) when every byte of each rests on its declaration but those
/// of `words[read]`, which a proved path reads: a range that names no other byte has no
/// line.
fn not_counted_but_read(ranges: &[&str], at: u32, read: u32) -> Vec<String> {
    let options = moved(ranges, at);
    let named: Vec<&str> = options.iter().map(String::as_str).collect();
    let word = (at + 4 * read, at + 4 * read + 4);
    let mut lines: Vec<String> = (declared(&named).iter())
        .filter_map(|&(lo, hi, why)| {
            let n = (hi - lo) - hi.min(word.1).saturating_sub(lo.max(word.0));
            let size = hi - lo;
            let line = format!("  not counted: {n} of the {size} bytes at {lo:#x}-{hi:#x}, taken to be data: {why}");
            (n > 0).then_some(line)
        })
        .collect();
    lines.sort();
    lines
}

/// A relocatable object is verified with its sections placed in two ways, and the ranges
/// are moved with them: in both placements, ranges inside `.text` that name the same bytes
/// give what the one range gives, the JSON report whole and the text report but for the
/// lines of the ranges, which the summary lists as they were declared (the twelve bytes
/// that nothing reads are listed, and the word that is read counts as read: see
/// [`code_declared_unknown_is_listed`]).  And what must not follow: an object that reads
/// another word than the source is rejected in each of the two placements whatever the
/// ranges are.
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
        assert_eq!(text_but_declared(&split), text_but_declared(&whole), "{ranges:?}");
        let mut lines = split.lines("  not counted:");
        lines.sort();
        assert_eq!(lines, not_counted_but_read(ranges, at, 1), "{ranges:?}");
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
    let halves: &[&str] = &["--unknown", "0x8100-0x810a", "--unknown", "0x810a-0x8110"];
    let split = run(&other, &reads_word_2, halves);
    assert_eq!((split.code, &split.rounds), (0, &whole.rounds), "{}", split.out);
    assert_eq!(
        (&split.json, text_but_declared(&split)),
        (&whole.json, text_but_declared(&whole))
    );
    assert_eq!(whole.lines("  not counted:"), not_counted_but_read(WHOLE, at, 2));
    let mut lines = split.lines("  not counted:");
    lines.sort();
    assert_eq!(lines, not_counted_but_read(halves, at, 2));
    assert_eq!(whole.states(at, at + 16), ["set-aside", "proved", "set-aside"]);
    assert_eq!(whole.states(at + 8, at + 12), ["proved"], "{}", whole.coverage);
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

/// The words that [`build_sections`] puts in `.text` and in `.second` where a test does
/// not change one.
const IN_TEXT: [u32; 4] = [0x11111111, 0x22222222, 0x33333333, 0x44444444];
const IN_SECOND: [u32; 4] = [0x55555555, 0x66666666, 0x77777777, 0x88888888];

/// A relocatable object with three sections of code: `.text` holds `words` and nothing
/// else, `.second` holds `others` and nothing else, and `sample`, which returns `value`,
/// is in `.third`.  So a range from inside `words` to inside `others` lies across two
/// sections, with bytes of nothing between them, and names no code of the function.  The
/// bytes of the object file, and where cverif places `words` and `others`.  None (the test
/// skips) without the compiler.
fn build_sections(dir: &Path, value: &str, words: [u32; 4], others: [u32; 4]) -> Option<(Vec<u8>, u32, u32)> {
    let held = |name: &str, section: &str, v: [u32; 4]| {
        format!(
            "__asm__(\"{section}\\n.balign 4\\n.global {name}\\n.type {name}, %object\\n{name}:\\n\
             .word {:#x}, {:#x}, {:#x}, {:#x}\\n.size {name}, 16\\n.text\\n\");\n",
            v[0], v[1], v[2], v[3]
        )
    };
    let built = format!(
        "{}{}extern unsigned words[4];\nextern unsigned others[4];\n\n\
         __attribute__((section(\".third\"))) unsigned sample(void)\n{{\n    return {value};\n}}\n",
        held("words", ".text", words),
        held("others", ".section .second,\\\"ax\\\",%progbits", others),
    );
    let file = |name: &str| dir.join(name);
    std::fs::write(file("built.c"), built).unwrap();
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
    // Each object is the whole of its section, which is code that cannot be written.
    let place = |name: &str, section: &str, v: [u32; 4]| -> u32 {
        let symbol = image.symbols.iter().find(|s| s.name == name);
        let at = symbol.unwrap_or_else(|| panic!("no `{name}`")).addr;
        let s = image
            .segment_at(at)
            .unwrap_or_else(|| panic!("`{name}` is in no section"));
        assert_eq!(
            (s.name.as_str(), s.addr, s.data.len(), s.exec, s.writable),
            (section, at, 16, true, false),
            "{name}"
        );
        let bytes: Vec<u8> = v.into_iter().flat_map(u32::to_le_bytes).collect();
        assert_eq!(s.data, bytes, "{name}");
        at
    };
    let (w, o) = (place("words", ".text", words), place("others", ".second", others));
    assert!(w + 16 < o, "{w:#x} {o:#x}");
    Some((object, w, o))
}

/// The source of [`build_sections`] for `value`, with `words` and `others` declared or
/// defined, with the words they hold.
fn of_sections(value: &str, defined: bool) -> String {
    let object = |name: &str, v: [u32; 4]| match defined {
        true => format!(
            "unsigned {name}[4] = {{{:#x}, {:#x}, {:#x}, {:#x}}};\n",
            v[0], v[1], v[2], v[3]
        ),
        false => format!("extern unsigned {name}[4];\n"),
    };
    let (words, others) = (object("words", IN_TEXT), object("others", IN_SECOND));
    format!("{words}{others}\nunsigned sample(void)\n{{\n    return {value};\n}}\n")
}

/// A range may lie across two sections of a relocatable object, whose sections cverif
/// places twice, each moved by an amount of its own: the range is each section's share of
/// it, in both placements, and one range from the middle of `words` to the middle of
/// `others` gives what a range for each of the two gives, the JSON report whole and the
/// text report but for the lines of the ranges.  (The second placement moved the range as
/// a whole with its first byte: the share of the second section was unknown in its
/// segments and known in the list of what was declared, so an object of the source there
/// was reported as outside the image, and bytes were reported as unaccounted for.)
///
/// And what must not follow: the bytes of each section that the range names are unknown
/// in both placements and those beside them are not, and a byte that differs from the
/// source's initial value just outside the range, and just inside it, in either section,
/// is reported under the one range as under the two.
#[test]
fn a_range_across_two_sections_is_a_range_in_each() {
    let dir = dir("object-two-sections");
    let reads = "words[1] + others[2]";
    let Some((object, w, o)) = build_sections(&dir, reads, IN_TEXT, IN_SECOND) else {
        return;
    };
    let options = |option: &str, ranges: &[(u32, u32)]| -> Vec<String> {
        let range = |r: &(u32, u32)| [option.to_string(), format!("{:#x}-{:#x}", r.0, r.1)];
        ranges.iter().flat_map(range).collect()
    };
    let run = |object: &[u8], source: &str, options: &[String]| check_file(&dir, "sample.o", object, source, options);
    // The second half of `words` and the first half of `others`: as one range, which has
    // the bytes of nothing between the sections as well, and as a range in each section.
    let across = [(w + 8, o + 8)];
    let each = [(w + 8, w + 16), (o, o + 8)];
    for (defined, option) in [
        (false, "--unknown"),
        (true, "--unknown"),
        (false, "--data"),
        (true, "--data"),
    ] {
        let what = format!("{option}, defined: {defined}");
        let source = of_sections(reads, defined);
        let (one, two) = (options(option, &across), options(option, &each));
        let (r, s) = (run(&object, &source, &one), run(&object, &source, &two));
        for (x, given) in [(&r, &one), (&s, &two)] {
            assert_eq!((x.code, x.status.as_str()), (0, "proved"), "{what}: {}", x.out);
            assert_eq!(placements(x), ["proved", "proved"], "{what}: {:?}", x.rounds);
            let compared = format!("\"compared\": {}, \"issues\": [],", if defined { 2 } else { 0 });
            assert!(x.data.contains(&compared), "{what}: {}", x.data);
            let given: Vec<&str> = given.iter().map(String::as_str).collect();
            reasons_hold(x, &given);
            // (Nothing is unaccounted for: the text report says so in a line of its own.)
            assert!(!x.out.contains("unaccounted"), "{what}: {}", x.out);
        }
        assert_eq!(r.rounds, s.rounds, "{what}");
        assert_eq!(r.json, s.json, "{what}");
        assert_eq!(text_but_declared(&r), text_but_declared(&s), "{what}");
        if !defined {
            // The bytes that are named and that nothing accounts for are set aside, in each
            // section, and listed: of the 16 bytes between the sections there is nothing.
            let why = declared(&[option, "0-0"])[0].2;
            assert_eq!(
                r.aside(),
                [(w + 8, w + 16, why), (o, o + 8, why)],
                "{what}: {}",
                r.coverage
            );
            let (one, two): (Vec<&str>, Vec<&str>) = (
                one.iter().map(String::as_str).collect(),
                two.iter().map(String::as_str).collect(),
            );
            assert_eq!(r.lines("  not counted:"), not_counted(&one, &[16]), "{what}");
            let mut lines = s.lines("  not counted:");
            lines.sort();
            assert_eq!(lines, not_counted(&two, &[8, 8]), "{what}");
        }
    }
    // What the range names is unknown in both placements, in each section, and nothing
    // else is: an object that returns the sum of the two words as a constant is the
    // source's function where neither word is named, and is not where one of them is.
    let cases = [
        (1, 2, false),
        (0, 3, false),
        (2, 2, true),
        (1, 1, true),
        (3, 0, true),
        (2, 1, true),
    ];
    for (i, j, named) in cases {
        let what = format!("words[{i}] + others[{j}]");
        let sum = format!("{:#x}", IN_TEXT[i].wrapping_add(IN_SECOND[j]));
        let (constant, ..) = build_sections(&dir, &sum, IN_TEXT, IN_SECOND).expect("the compiler built the first");
        let source = of_sections(&what, false);
        let none = run(&constant, &source, &[]);
        assert_eq!(
            (none.code, placements(&none)),
            (0, ["proved", "proved"]),
            "{what}: {}",
            none.out
        );
        for ranges in [&across[..], &each[..]] {
            let r = run(&constant, &source, &options("--unknown", ranges));
            let (code, status) = if named { (1, "mismatch") } else { (0, "proved") };
            assert_eq!(
                (r.code, r.status.as_str()),
                (code, status),
                "{what}, {ranges:x?}: {}",
                r.out
            );
            assert_eq!(placements(&r), [status, status], "{what}, {ranges:x?}: {:?}", r.rounds);
            if named {
                assert_eq!(r.proved, 0, "{what}, {ranges:x?}: {}", r.coverage);
            }
        }
    }
    // Words that the function reads inside the range, one in each section: the one range
    // is the two ranges there too, and each word counts as read, which it does where both
    // placements read it (see [`a_word_read_in_code_declared_unknown_counts`]).
    let inside = "words[2] + others[1]";
    let (object, ..) = build_sections(&dir, inside, IN_TEXT, IN_SECOND).expect("the compiler built the first");
    let source = of_sections(inside, false);
    let (one, two) = (options("--unknown", &across), options("--unknown", &each));
    let (r, s) = (run(&object, &source, &one), run(&object, &source, &two));
    assert_eq!((r.code, placements(&r)), (0, ["proved", "proved"]), "{}", r.out);
    assert_eq!((&r.json, &r.rounds), (&s.json, &s.rounds));
    assert_eq!(text_but_declared(&r), text_but_declared(&s));
    assert_eq!(
        r.aside(),
        [(w + 12, w + 16, UNKNOWN), (o, o + 4, UNKNOWN)],
        "{}",
        r.coverage
    );
    assert_eq!(r.states(w + 8, w + 12), ["proved"], "{}", r.coverage);
    assert_eq!(r.states(o + 4, o + 8), ["proved"], "{}", r.coverage);
    let (one, two): (Vec<&str>, Vec<&str>) = (
        one.iter().map(String::as_str).collect(),
        two.iter().map(String::as_str).collect(),
    );
    assert_eq!(r.lines("  not counted:"), not_counted(&one, &[8]));
    let mut lines = s.lines("  not counted:");
    lines.sort();
    assert_eq!(lines, not_counted(&two, &[4, 4]));
    // A byte of the object that is not the source's, beside the range and inside it, in
    // each section: the initial value is compared there whatever the ranges are.
    let source = of_sections(reads, true);
    for (name, offset) in [("words", 7), ("words", 8), ("others", 7), ("others", 8)] {
        let (mut words, mut others) = (IN_TEXT, IN_SECOND);
        let held = if name == "words" { &mut words } else { &mut others };
        let was = held[offset / 4].to_le_bytes()[offset % 4];
        held[offset / 4] ^= 0x80 << (8 * (offset % 4));
        let (wrong, ..) = build_sections(&dir, reads, words, others).expect("the compiler built the first");
        let issues = format!(
            "\"compared\": 2, \"issues\": [\"{name}: initial value differs at offset {offset}: \
             source has {was:#04x}, binary has {:#04x}\"],",
            was ^ 0x80
        );
        for ranges in [&[][..], &across[..], &each[..]] {
            let r = run(&wrong, &source, &options("--unknown", ranges));
            assert_eq!(r.code, 1, "{name} at {offset}, {ranges:x?}: {}", r.out);
            assert!(r.data.contains(&issues), "{name} at {offset}, {ranges:x?}: {}", r.data);
        }
    }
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

/// `source` as an ELF file linked at 0x8000, with `words` in `.text` as [`build_object`]
/// has it, and one object for each of the sections that are not code, which no function
/// uses: `table` in `.rodata`, `counter` in `.data`, `zeroed` in `.bss`.  The bytes of the
/// file and the image cverif loads from it.  None (the test skips) without the tools.
///
/// The file's load segment of code begins with its code: see [`build_elf_paged`].
fn build_elf(dir: &Path, source: &str) -> Option<(Vec<u8>, Image)> {
    let (elf, image) = build_elf_paged(dir, source, 0x1000)?;
    let below = image.segments.iter().filter(|s| s.addr < 0x8000).count();
    assert_eq!(below, 0, "a file whose code is all that it loads there");
    Some((elf, image))
}

/// [`build_elf`] for a linker whose pages are of `page` bytes.  The linker loads the file
/// by pages, so that the code at 0x8000 is at an offset of the file that is 0x8000 modulo
/// `page`: with pages of 0x1000 the load segment begins with the code, and with pages of
/// 0x10000 (what the GNU linker of some systems has for this target, and of others not)
/// it begins at the address 0 with the headers of the file, which are then bytes of an
/// executable segment that no section describes.  Each test says which it is about: the
/// figures of a report are not the same for the two.
fn build_elf_paged(dir: &Path, source: &str, page: u32) -> Option<(Vec<u8>, Image)> {
    let sections = "const unsigned table[4] = {0xa1a1a1a1, 0xb2b2b2b2, 0xc3c3c3c3, 0xd4d4d4d4};\n\
                    unsigned counter[2] = {0x51515151, 0x62626262};\nunsigned zeroed[2];\n";
    build_object(dir, &format!("{sections}{source}"))?;
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-ld")
            .args(["-z", &format!("max-page-size={page:#x}")])
            .args(["-e", "sample", "-Ttext=0x8000", "-Tdata=0x20000000"])
            .arg(dir.join("built.o"))
            .arg("-o")
            .arg(dir.join("built.elf")),
        "arm-none-eabi-ld",
    )?;
    let elf = std::fs::read(dir.join("built.elf")).unwrap();
    let image = cverif::inputs::load(&elf, 0, &[], &[], None).expect("an ELF file");
    assert!(
        !image.relocatable && !image.soft_bounds,
        "a linked file that says what is code"
    );
    Some((elf, image))
}

/// Where the symbol `name` of `image` is.
fn address(image: &Image, name: &str) -> u32 {
    let symbol = image.symbols.iter().find(|s| s.name == name);
    symbol.unwrap_or_else(|| panic!("no symbol `{name}`")).addr
}

/// The bytes that the report of `r` has in a range, whatever its state.
fn listed(r: &Run) -> Vec<u32> {
    r.ranges.iter().flat_map(|x| x.0..x.1).collect()
}

/// The number of bytes that the report of `r` has in the state `state`.
fn bytes_in(r: &Run, state: &str) -> u32 {
    (r.ranges.iter()).filter(|x| x.2 == state).map(|x| x.1 - x.0).sum()
}

/// What the report of a run with declarations (`r`) owes the report of the run without
/// (`none`): every byte that one has is in a range of this one too, so that none left the
/// report for being declared and none joined it; the totals are those of the ranges; and
/// no byte is proved that was not proved without the declarations.
fn nothing_is_dropped(r: &Run, none: &Run, what: &str) {
    assert_eq!(listed(r), listed(none), "{what}: {}", r.coverage);
    let (proved, unproved) = (bytes_in(r, "proved"), bytes_in(r, "unproved"));
    assert_eq!(
        (r.proved, r.total),
        (proved, proved + unproved),
        "{what}: {}",
        r.coverage
    );
    for a in listed(r) {
        if r.at(a).0 == "proved" {
            assert_eq!(none.at(a).0, "proved", "{what}: {a:#x}\n{}", r.coverage);
        }
    }
}

/// How one of the files below is verified: with these options, as they are.
type Verify<'a> = &'a dyn Fn(&[String]) -> Run;

/// A file whose coverage is that of its code sections (`run`: an ELF file or an object that
/// reads `words[1]`, with `words` at `at` in the section of the code and the instructions
/// of `sample` at `code`), and the same file built to read `words[2]` (`wrong`), both
/// verified against the source that reads `words[1]`.
///
/// The bytes of the code section that `--unknown` names are code no more, and were left
/// out of the report without a word: no range in the JSON report, no line in the summary,
/// and a total that had lost them, so that naming all that was not proved made the
/// coverage complete.  They are listed: set aside on the declaration, each range for its
/// reason, as `--data` lists the same bytes and as a raw image does: those that nothing
/// reads are listed, and the word a proved path reads counts as read (see
/// [`a_word_read_in_code_declared_unknown_counts`]).  What must not follow: no byte leaves
/// the report and none joins it, none is proved that was not proved without the
/// declaration, instructions that are declared unknown are listed and their function is
/// not verified, and the file that reads another word is rejected with nothing proved.
fn code_declared_unknown_is_listed(run: Verify, wrong: Verify, at: u32, code: u32, placements: usize) {
    let placed = |r: &Run, status: &str| {
        assert_eq!(r.rounds.len(), placements, "{:?}", r.rounds);
        assert!(r.rounds.iter().all(|x| x.1 == status), "{status}: {:?}", r.rounds);
    };
    let none = run(&[]);
    assert_eq!((none.code, none.status.as_str()), (0, "proved"), "{}", none.out);
    placed(&none, "proved");
    assert!(none.lines("  not counted:").is_empty(), "{}", none.out);
    // Without a declaration: the word that is read, between words nothing accounts for.
    let words = ["unproved", "proved", "unproved"];
    assert_eq!(none.states(at, at + 16), words, "{}", none.coverage);
    assert_eq!(none.states(at + 4, at + 8), ["proved"], "{}", none.coverage);
    assert_eq!(none.total - none.proved, 12, "{}", none.coverage);
    // (What a run with the options `ranges` says, the report checked against `none`.)
    let declare = |options: Vec<String>| -> (Run, Vec<String>) {
        let r = run(&options);
        let what = format!("{options:?}");
        nothing_is_dropped(&r, &none, &what);
        let named: Vec<&str> = options.iter().map(String::as_str).collect();
        reasons_hold(&r, &named);
        (r, options)
    };
    let lines = |r: &Run, options: &[String], counted: &[u32]| {
        let named: Vec<&str> = options.iter().map(String::as_str).collect();
        let mut lines = r.lines("  not counted:");
        lines.sort();
        assert_eq!(lines, not_counted(&named, counted), "{options:?}:\n{}", r.out);
    };
    // The bytes beside the ranges are what they were.
    let beside = |r: &Run, lo: u32, hi: u32| {
        for a in listed(&none).into_iter().filter(|a| !(lo..hi).contains(a)) {
            assert_eq!(r.at(a), none.at(a), "{a:#x}:\n{}", r.coverage);
        }
    };

    // The sixteen bytes: the twelve that nothing reads are listed and not counted, and the
    // word that is read is counted as it was, as on a raw image.
    let (whole, options) = declare(moved(WHOLE, at));
    assert_eq!((whole.code, whole.status.as_str()), (0, "proved"), "{}", whole.out);
    placed(&whole, "proved");
    let around = [(at, at + 4, UNKNOWN), (at + 8, at + 16, UNKNOWN)];
    assert_eq!(whole.aside(), around, "{}", whole.coverage);
    assert_eq!((whole.proved, whole.total), (none.proved, none.total - 12));
    lines(&whole, &options, &[12]);
    beside(&whole, at, at + 16);
    // However the ranges divide them.
    for ranges in [SAME_BYTES[0], SAME_BYTES[3]] {
        let (split, _) = declare(moved(ranges, at));
        assert_eq!(split.coverage, whole.coverage, "{ranges:?}");
    }
    // A part of them: the rest is what it was.
    let (part, options) = declare(moved(&["--unknown", "0x8108-0x8110"], at));
    assert_eq!((part.code, part.status.as_str()), (0, "proved"), "{}", part.out);
    assert_eq!(part.aside(), [(at + 8, at + 16, UNKNOWN)], "{}", part.coverage);
    assert_eq!((part.proved, part.total), (none.proved, none.total - 8));
    lines(&part, &options, &[8]);
    beside(&part, at + 8, at + 16);
    // `--data` for the same bytes lists those that nothing reads, and the two kinds side by
    // side are listed each for its reason.
    let (data, options) = declare(moved(&["--data", "0x8100-0x8110"], at));
    assert_eq!(data.aside(), [(at, at + 4, DATA), (at + 8, at + 16, DATA)]);
    assert_eq!((data.proved, data.total), (none.proved, none.total - 12));
    lines(&data, &options, &[12]);
    let (kinds, options) = declare(moved(&["--data", "0x8100-0x8108", "--unknown", "0x8108-0x8110"], at));
    assert_eq!(kinds.aside(), [(at, at + 4, DATA), (at + 8, at + 16, UNKNOWN)]);
    assert_eq!((kinds.proved, kinds.total), (none.proved, none.total - 12));
    lines(&kinds, &options, &[4, 8]);

    // Everything that was not proved, declared unknown: the figure is complete, and the
    // summary and the JSON report say of which bytes it is not a figure.
    let unproved: Vec<(u32, u32)> = (none.ranges.iter())
        .filter(|x| x.2 == "unproved")
        .map(|x| (x.0, x.1))
        .collect();
    assert_eq!(unproved, [(at, at + 4), (at + 8, at + 16)], "{}", none.coverage);
    let options = (unproved.iter())
        .flat_map(|&(lo, hi)| ["--unknown".to_string(), format!("{lo:#x}-{hi:#x}")])
        .collect();
    let (all, options) = declare(options);
    assert_eq!((all.code, all.status.as_str()), (0, "proved"), "{}", all.out);
    assert_eq!((all.proved, all.total), (none.proved, none.proved), "{}", all.out);
    assert_eq!(all.aside(), [(at, at + 4, UNKNOWN), (at + 8, at + 16, UNKNOWN)]);
    assert_eq!(bytes_in(&all, "set-aside"), none.total - none.proved);
    lines(&all, &options, &[4, 8]);

    // Instructions of the function: it is not verified, they are listed, and nothing of
    // the file is proved.
    let (code_gone, options) = declare(vec!["--unknown".into(), format!("{code:#x}-{:#x}", code + 2)]);
    assert_eq!((code_gone.code, code_gone.status.as_str()), (0, "unsupported"));
    placed(&code_gone, "unsupported");
    assert_eq!(code_gone.aside(), [(code, code + 2, UNKNOWN)], "{}", code_gone.coverage);
    assert_eq!(code_gone.proved, 0, "{}", code_gone.coverage);
    lines(&code_gone, &options, &[2]);

    // The file that reads `words[2]`: a difference with the ranges and without them, and
    // what is declared is listed there too, beside nothing that is proved.
    let none = wrong(&[]);
    assert_eq!((none.code, none.status.as_str()), (1, "mismatch"), "{}", none.out);
    for ranges in [WHOLE, &["--unknown", "0x8108-0x810c"], SAME_BYTES[0]] {
        let options = moved(ranges, at);
        let r = wrong(&options);
        assert_eq!((r.code, r.status.as_str()), (1, "mismatch"), "{ranges:?}: {}", r.out);
        placed(&r, "mismatch");
        nothing_is_dropped(&r, &none, &format!("{ranges:?}"));
        assert_eq!((r.proved, bytes_in(&r, "proved")), (0, 0), "{ranges:?}: {}", r.coverage);
        let named: u32 = if ranges.len() == 2 && ranges != WHOLE { 4 } else { 16 };
        assert_eq!(bytes_in(&r, "set-aside"), named, "{ranges:?}: {}", r.coverage);
        assert_eq!(r.total, none.total - named, "{ranges:?}: {}", r.coverage);
        assert!(r.aside().iter().all(|x| x.2 == UNKNOWN), "{ranges:?}: {}", r.coverage);
        assert!(!r.lines("  not counted:").is_empty(), "{ranges:?}: {}", r.out);
    }
}

/// A linked ELF file: see [`code_declared_unknown_is_listed`].
#[test]
fn code_declared_unknown_is_listed_in_an_elf_file() {
    let dir = dir("elf");
    let Some((elf, image)) = build_elf(&dir, READS_WORD_1) else {
        return;
    };
    let reads_word_2 = READS_WORD_1.replace("words[1]", "words[2]");
    let (other, there) = build_elf(&dir, &reads_word_2).expect("the tools built the first");
    let (at, code) = (address(&image, "words"), address(&image, "sample"));
    assert_eq!((address(&there, "words"), address(&there, "sample")), (at, code));
    let run = |options: &[String]| check_file(&dir, "sample.elf", &elf, READS_WORD_1, options);
    let wrong = |options: &[String]| check_file(&dir, "sample.elf", &other, READS_WORD_1, options);
    code_declared_unknown_is_listed(&run, &wrong, at, code, 1);
}

/// A relocatable object, in both placements: see [`code_declared_unknown_is_listed`].
#[test]
fn code_declared_unknown_is_listed_in_a_relocatable_object() {
    let dir = dir("object-listed");
    let Some((object, at)) = build_object(&dir, READS_WORD_1) else {
        return;
    };
    let image = cverif::inputs::load(&object, 0, &[], &[], None).expect("an object file");
    let code = address(&image, "sample");
    let reads_word_2 = READS_WORD_1.replace("words[1]", "words[2]");
    let (other, there) = build_object(&dir, &reads_word_2).expect("the compiler built the first");
    assert_eq!(there, at);
    let run = |options: &[String]| check_file(&dir, "sample.o", &object, READS_WORD_1, options);
    let wrong = |options: &[String]| check_file(&dir, "sample.o", &other, READS_WORD_1, options);
    code_declared_unknown_is_listed(&run, &wrong, at, code, 2);
}

/// A file whose coverage is that of its code sections, built from each of three sources
/// with `words` at `at` in the section of the code (`build`: the bytes of the file, or
/// None to skip), and verified with the options given (`verify`: the file, the source, the
/// options).
///
/// The file of a source (none without the compiler), and the run that verifies a file
/// against a source with the options given.
type Build<'a> = &'a dyn Fn(&str) -> Option<Vec<u8>>;
type VerifyFile<'a> = &'a dyn Fn(&[u8], &str, &[String]) -> Run;

/// A word of code declared unknown that a proved path reads counts as read, as it does on
/// a raw image: the executor recorded such reads for raw images only, so an ELF file and
/// an object had the word listed with the rest of its range.  The word is proved and in
/// the total as it was without the declaration, and the other twelve bytes are listed.
/// What must not follow, a byte counting as read that no proved path read:
/// - it is the word that is read which counts, and no other (the file and the source that
///   read `words[2]`);
/// - where the function does not read (file and source return a constant), all sixteen
///   bytes are listed and none is proved;
/// - where the function is not proved (the file reads another word than the source), none
///   is proved either;
/// - and every byte is in one state: none leaves the report or joins it, and the totals
///   are those of the ranges.
fn a_word_read_in_code_declared_unknown_counts(build: Build, verify: VerifyFile, at: u32, placements: usize) {
    let reads_word_2 = READS_WORD_1.replace("words[1]", "words[2]");
    let constant = "unsigned sample(void)\n{\n    return 0x22222222;\n}\n";
    let Some(reads_1) = build(READS_WORD_1) else {
        return;
    };
    let (reads_2, returns) = (build(&reads_word_2).unwrap(), build(constant).unwrap());
    let placed = |r: &Run, status: &str| {
        assert_eq!(r.rounds.len(), placements, "{:?}", r.rounds);
        assert!(r.rounds.iter().all(|x| x.1 == status), "{status}: {:?}", r.rounds);
    };
    let whole = moved(WHOLE, at);
    // (The file, the source, the word of `words` that the proved path reads.)
    for (file, source, read) in [(&reads_1, READS_WORD_1, 1u32), (&reads_2, reads_word_2.as_str(), 2)] {
        let word = (at + 4 * read, at + 4 * read + 4);
        let none = verify(file, source, &[]);
        assert_eq!((none.code, none.status.as_str()), (0, "proved"), "{}", none.out);
        placed(&none, "proved");
        let r = verify(file, source, &whole);
        assert_eq!((r.code, r.status.as_str()), (0, "proved"), "{}", r.out);
        placed(&r, "proved");
        nothing_is_dropped(&r, &none, "the whole of `words`");
        for a in at..at + 16 {
            let want = if (word.0..word.1).contains(&a) {
                ("proved", "")
            } else {
                ("set-aside", UNKNOWN)
            };
            assert_eq!(r.at(a), want, "word {read}: {a:#x}\n{}", r.coverage);
        }
        assert_eq!((r.proved, r.total), (none.proved, none.total - 12), "word {read}");
        // Only the word: no byte is listed, and the totals are those without a range.
        let only = vec!["--unknown".to_string(), format!("{:#x}-{:#x}", word.0, word.1)];
        let r = verify(file, source, &only);
        assert_eq!((r.code, r.status.as_str()), (0, "proved"), "{}", r.out);
        nothing_is_dropped(&r, &none, "the word that is read");
        assert_eq!((r.proved, r.total), (none.proved, none.total), "word {read}");
        assert!(
            r.aside().is_empty() && r.lines("  not counted:").is_empty(),
            "{}",
            r.out
        );
        for a in at..at + 16 {
            assert_eq!(r.at(a).0, none.at(a).0, "word {read}: {a:#x}\n{}", r.coverage);
        }
    }
    // No read: the sixteen bytes are listed, and nothing of them is proved.
    let none = verify(&returns, constant, &[]);
    assert_eq!((none.code, none.status.as_str()), (0, "proved"), "{}", none.out);
    assert_eq!(none.states(at, at + 16), ["unproved"], "{}", none.coverage);
    let r = verify(&returns, constant, &whole);
    assert_eq!((r.code, r.status.as_str()), (0, "proved"), "{}", r.out);
    placed(&r, "proved");
    nothing_is_dropped(&r, &none, "no read");
    assert_eq!(r.aside(), [(at, at + 16, UNKNOWN)], "{}", r.coverage);
    assert_eq!((r.proved, r.total), (none.proved, none.total - 16), "{}", r.coverage);
    // A function that is not proved: what it read does not count.
    let none = verify(&reads_2, READS_WORD_1, &[]);
    assert_eq!((none.code, none.status.as_str()), (1, "mismatch"), "{}", none.out);
    let r = verify(&reads_2, READS_WORD_1, &whole);
    assert_eq!((r.code, r.status.as_str()), (1, "mismatch"), "{}", r.out);
    placed(&r, "mismatch");
    nothing_is_dropped(&r, &none, "not proved");
    assert_eq!(r.aside(), [(at, at + 16, UNKNOWN)], "{}", r.coverage);
    assert_eq!((r.proved, bytes_in(&r, "proved")), (0, 0), "{}", r.coverage);
}

/// A linked ELF file: see [`a_word_read_in_code_declared_unknown_counts`].
#[test]
fn a_word_read_in_code_declared_unknown_counts_in_an_elf_file() {
    let dir = dir("elf-read");
    let Some((_, image)) = build_elf(&dir, READS_WORD_1) else {
        return;
    };
    let at = address(&image, "words");
    let build = |source: &str| {
        let (elf, image) = build_elf(&dir, source)?;
        assert_eq!(address(&image, "words"), at);
        Some(elf)
    };
    let verify = |elf: &[u8], source: &str, options: &[String]| check_file(&dir, "sample.elf", elf, source, options);
    a_word_read_in_code_declared_unknown_counts(&build, &verify, at, 1);
}

/// A relocatable object, where the word counts as read if both placements read it: see
/// [`a_word_read_in_code_declared_unknown_counts`].
#[test]
fn a_word_read_in_code_declared_unknown_counts_in_a_relocatable_object() {
    let dir = dir("object-read");
    let Some((_, at)) = build_object(&dir, READS_WORD_1) else {
        return;
    };
    let build = |source: &str| {
        let (object, there) = build_object(&dir, source)?;
        assert_eq!(there, at);
        Some(object)
    };
    let verify =
        |object: &[u8], source: &str, options: &[String]| check_file(&dir, "sample.o", object, source, options);
    a_word_read_in_code_declared_unknown_counts(&build, &verify, at, 2);
}

/// A relocatable object is verified in two placements, and a byte counts as read where
/// both read it.  This object loads `words[1]` from the address that the first placement
/// gives it, a constant that no relocation computes: the first placement proves it and
/// reads the word, the second reads elsewhere and finds the difference, and the object is
/// rejected.  The word that one placement read is not proved, and where a range declares
/// it, it rests on that declaration like the bytes that nothing reads: it is listed with
/// them, under `--unknown` and under `--data`, in the range of its reason.  (It was
/// unproved between two ranges that were set aside: not counted as read, and not among
/// the bytes the report lists as declared either.)
#[test]
fn a_word_that_one_placement_reads_rests_on_its_declaration() {
    let dir = dir("object-one-placement");
    let Some((_, at)) = build_object(&dir, READS_WORD_1) else {
        return;
    };
    let by_chance = format!(
        "__attribute__((naked)) unsigned sample(void)\n{{\n    __asm__(\"ldr r0, 1f\\n ldr r0, [r0]\\n bx lr\\n \
         .balign 4\\n1: .word {:#x}\\n\");\n}}\n",
        at + 4
    );
    let (object, there) = build_object(&dir, &by_chance).expect("the compiler built the first");
    assert_eq!(there, at);
    let run = |ranges: &[&str]| check_object(&dir, &object, at, READS_WORD_1, ranges);
    let none = run(&[]);
    assert_eq!((none.code, none.status.as_str()), (1, "mismatch"), "{}", none.out);
    assert_eq!(placements(&none), ["proved", "mismatch"], "{:?}", none.rounds);
    assert_eq!(none.states(at, at + 16), ["unproved"], "{}", none.coverage);
    assert_eq!(none.proved, 0, "{}", none.coverage);
    // (The ranges, and what is listed: every byte of each range.)
    type Case = (&'static [&'static str], &'static [(u32, u32, &'static str)]);
    let cases: &[Case] = &[
        (WHOLE, &[(0, 16, UNKNOWN)]),
        (&["--data", "0x8100-0x8110"], &[(0, 16, DATA)]),
        // The word alone, and the word as the first and as the last of a range of its own
        // reason beside a range of the other.
        (&["--unknown", "0x8104-0x8108"], &[(4, 8, UNKNOWN)]),
        (&["--data", "0x8104-0x8108"], &[(4, 8, DATA)]),
        (
            &["--data", "0x8100-0x8104", "--unknown", "0x8104-0x8110"],
            &[(0, 4, DATA), (4, 16, UNKNOWN)],
        ),
        (
            &["--unknown", "0x8100-0x8108", "--data", "0x8108-0x8110"],
            &[(0, 8, UNKNOWN), (8, 16, DATA)],
        ),
    ];
    for &(ranges, listed) in cases {
        let r = run(ranges);
        assert_eq!((r.code, r.status.as_str()), (1, "mismatch"), "{ranges:?}: {}", r.out);
        assert_eq!(placements(&r), ["proved", "mismatch"], "{ranges:?}: {:?}", r.rounds);
        nothing_is_dropped(&r, &none, &format!("{ranges:?}"));
        let listed: Vec<(u32, u32, &str)> = listed.iter().map(|x| (at + x.0, at + x.1, x.2)).collect();
        assert_eq!(r.aside(), listed, "{ranges:?}: {}", r.coverage);
        let named: u32 = listed.iter().map(|x| x.1 - x.0).sum();
        assert_eq!(
            (r.proved, r.total),
            (0, none.total - named),
            "{ranges:?}: {}",
            r.coverage
        );
        let options = moved(ranges, at);
        let options: Vec<&str> = options.iter().map(String::as_str).collect();
        reasons_hold(&r, &options);
        let sizes: Vec<u32> = declared(&options).iter().map(|d| d.1 - d.0).collect();
        let mut lines = r.lines("  not counted:");
        lines.sort();
        assert_eq!(lines, not_counted(&options, &sizes), "{ranges:?}: {}", r.out);
    }
}

/// The name of a section decides nothing.  The loaders call `raw` the bytes of a raw image
/// that nothing describes, and what such an image holds was told from memory that is in no
/// file by that name; an ELF section has the name its author gave it, which may be `raw`.
/// An ELF file whose code section is called `raw`, with `words` and the function in it,
/// gives the reports of the same file with the section under another name, section for
/// section and byte for byte: without a range, with `words` declared unknown (the word that
/// is read counts as read under both names, and the twelve others are listed), and for the
/// file that reads another word, which is rejected under both.
#[test]
fn a_section_called_raw_is_a_section_like_another() {
    let dir = dir("elf-named-raw");
    // (The file that reads `words[index]`, with the code section called `name`.)
    let build = |name: &str, index: u32| -> Option<(Vec<u8>, Image)> {
        let source = format!(
            "__asm__(\".section {name},\\\"ax\\\",%progbits\\n.balign 4\\n.global words\\n\
             .type words, %object\\nwords:\\n.word 0x11111111, 0x22222222, 0x33333333, 0x44444444\\n\
             .size words, 16\\n.text\\n\");\nextern unsigned words[4];\n\n\
             __attribute__((section(\"{name}\"))) unsigned sample(void)\n{{\n    return words[{index}];\n}}\n"
        );
        let file = |end: &str| dir.join(format!("named-{}-{index}.{end}", name.trim_start_matches('.')));
        std::fs::write(file("c"), source).unwrap();
        toolchain::compile_or_skip(
            Command::new("clang")
                .args(["--target=arm-none-eabi", "-mcpu=cortex-m0", "-mthumb"])
                .args(["-ffreestanding", "-Os", "-c"])
                .arg(file("c"))
                .arg("-o")
                .arg(file("o")),
            "clang",
        )?;
        let script = format!(
            "ENTRY(sample)\nSECTIONS\n{{\n  . = 0x8000;\n  {name} : {{ *({name}) }}\n  .text : {{ *(.text*) }}\n}}\n"
        );
        std::fs::write(file("ld"), script).unwrap();
        toolchain::run_or_skip(
            Command::new("arm-none-eabi-ld")
                .arg("-T")
                .arg(file("ld"))
                .arg(file("o"))
                .arg("-o")
                .arg(file("elf")),
            "arm-none-eabi-ld",
        )?;
        let elf = std::fs::read(file("elf")).unwrap();
        let image = cverif::inputs::load(&elf, 0, &[], &[], None).expect("an ELF file");
        let section = image.segment_at(address(&image, "sample")).expect("a section");
        assert!(
            section.name == name && section.exec && !section.writable && !image.soft_bounds,
            "{} at {:#x}",
            section.name,
            section.addr
        );
        assert_eq!(
            image.segment_at(address(&image, "words")).map(|s| &s.name),
            Some(&section.name)
        );
        Some((elf, image))
    };
    let Some((raw, image)) = build("raw", 1) else {
        return;
    };
    let (other, there) = build(".other", 1).expect("the tools built the first");
    let at = address(&image, "words");
    assert_eq!(address(&there, "words"), at);
    assert_eq!(address(&there, "sample"), address(&image, "sample"));
    let (raw_wrong, _) = build("raw", 2).unwrap();
    let (other_wrong, _) = build(".other", 2).unwrap();
    // (What a report says, with the name of the section taken out of it.)
    let said = |r: &Run, name: &str| -> (i32, String, String, Vec<String>) {
        let section = format!("\"section\":\"{name}\"");
        assert!(r.coverage.contains(&section), "{}", r.coverage);
        let coverage = r.coverage.replace(&section, "\"section\":\"-\"");
        let lines = ["binary coverage:", "  not counted:", "score:", "verdict:"];
        let text = lines.iter().flat_map(|l| r.lines(l)).map(str::to_string).collect();
        (r.code, r.status.clone(), coverage, text)
    };
    let whole = moved(WHOLE, at);
    for options in [&[][..], &whole[..]] {
        let named = check_file(&dir, "sample.elf", &raw, READS_WORD_1, options);
        let plain = check_file(&dir, "sample.elf", &other, READS_WORD_1, options);
        assert_eq!(said(&named, "raw"), said(&plain, ".other"), "{options:?}");
        assert_eq!((named.code, named.status.as_str()), (0, "proved"), "{}", named.out);
        let words = if options.is_empty() { "unproved" } else { "set-aside" };
        assert_eq!(
            named.states(at, at + 16),
            [words, "proved", words],
            "{}",
            named.coverage
        );
        assert_eq!(named.states(at + 4, at + 8), ["proved"], "{}", named.coverage);
        let wrong = check_file(&dir, "sample.elf", &raw_wrong, READS_WORD_1, options);
        let plain = check_file(&dir, "sample.elf", &other_wrong, READS_WORD_1, options);
        assert_eq!(said(&wrong, "raw"), said(&plain, ".other"), "{options:?}");
        assert_eq!((wrong.code, wrong.status.as_str()), (1, "mismatch"), "{}", wrong.out);
        assert_eq!((wrong.proved, bytes_in(&wrong, "proved")), (0, 0), "{}", wrong.coverage);
    }
}

/// The ranges of a report are in the order of their addresses, whatever is declared: in a
/// file whose load segment begins with its headers (see [`build_elf_paged`]), the image has
/// those bytes after the sections, and a range of unknown bytes puts its segments in
/// order.  The report without a range listed the code and then the headers, the one with a
/// range the headers and then the code: every byte was there, in another order, and the
/// two reports of bytes that a declaration does not concern were not the same.
#[test]
fn ranges_are_in_the_order_of_their_addresses_whatever_is_declared() {
    let dir = dir("elf-headers");
    let Some((elf, image)) = build_elf_paged(&dir, READS_WORD_1, 0x10000) else {
        return;
    };
    // (What this is about: bytes of the load segment before the code, in no section.)
    let headers: Vec<(u32, usize, bool)> = (image.segments.iter())
        .filter(|s| s.addr < 0x8000)
        .map(|s| (s.addr, s.data.len(), s.exec))
        .collect();
    assert_eq!(
        headers,
        [(0, 0x8000, true)],
        "the headers of the file are loaded with its code"
    );
    let at = address(&image, "words");
    let run = |options: &[String]| check_file(&dir, "sample.elf", &elf, READS_WORD_1, options);
    let in_order = |r: &Run, what: &str| {
        let ranges: Vec<(u32, u32)> = r.ranges.iter().map(|x| (x.0, x.1)).collect();
        assert!(ranges.windows(2).all(|w| w[0].1 <= w[1].0), "{what}: {}", r.coverage);
        assert_eq!(ranges.first().map(|x| x.0), Some(0), "{what}: {}", r.coverage);
    };
    let none = run(&[]);
    assert_eq!((none.code, none.status.as_str()), (0, "proved"), "{}", none.out);
    in_order(&none, "no range");
    // The headers are bytes of the report, none of them proved; the word that is read is.
    assert!(
        listed(&none).contains(&0) && listed(&none).contains(&at),
        "{}",
        none.coverage
    );
    assert!(!none.states(0, 0x8000).contains(&"proved"), "{}", none.coverage);
    assert_eq!(
        none.states(at, at + 16),
        ["unproved", "proved", "unproved"],
        "{}",
        none.coverage
    );
    for ranges in [WHOLE, &["--unknown", "0x8108-0x8110"], SAME_BYTES[0], SAME_BYTES[3]] {
        let options = moved(ranges, at);
        let r = run(&options);
        let what = format!("{options:?}");
        assert_eq!((r.code, r.status.as_str()), (0, "proved"), "{what}: {}", r.out);
        in_order(&r, &what);
        nothing_is_dropped(&r, &none, &what);
        // The bytes that the ranges do not name are what they were: the headers too.
        for a in listed(&none).into_iter().filter(|a| !(at..at + 16).contains(a)) {
            assert_eq!(r.at(a), none.at(a), "{what}: {a:#x}:\n{}", r.coverage);
        }
    }
    // A range over a section that was never code changes nothing, as in a file that loads
    // no headers (`other_sections_do_not_count_for_being_declared_unknown`).
    let table = address(&image, "table");
    let r = run(&["--unknown".to_string(), format!("{table:#x}-{:#x}", table + 16)]);
    assert_eq!(r.coverage, none.coverage);
}

/// What was never code does not count for being declared unknown: a range over `.rodata`,
/// over `.data` or over `.bss` of an ELF file changes nothing in its report, which has no
/// range and no line for it, and of a range that begins in the code section and ends in
/// `.rodata` the bytes of the code section are listed, and no other.
#[test]
fn other_sections_do_not_count_for_being_declared_unknown() {
    let dir = dir("elf-sections");
    let Some((elf, image)) = build_elf(&dir, READS_WORD_1) else {
        return;
    };
    let run = |options: &[String]| check_file(&dir, "sample.elf", &elf, READS_WORD_1, options);
    let none = run(&[]);
    assert_eq!((none.code, none.status.as_str()), (0, "proved"), "{}", none.out);
    // (The section of an object: where it is, and whether it is code and writable.)
    let section = |name: &str| -> (u32, u32, bool, bool) {
        let at = address(&image, name);
        let s = image
            .segment_at(at)
            .unwrap_or_else(|| panic!("`{name}` is in no section"));
        (s.addr, s.addr + s.data.len() as u32, s.exec, s.writable)
    };
    let (text, rodata) = (section("sample"), section("table"));
    assert!(text.2 && !text.3 && !rodata.2 && !rodata.3, "{text:x?} {rodata:x?}");
    assert!(text.1 <= rodata.0, "{text:x?} {rodata:x?}");
    for name in ["table", "counter", "zeroed"] {
        let (lo, hi, exec, writable) = section(name);
        assert!(!exec && writable == (name != "table"), "{name}: {lo:#x}-{hi:#x}");
        assert!(
            !listed(&none).iter().any(|a| (lo..hi).contains(a)),
            "{name}: {}",
            none.coverage
        );
        for options in [
            vec!["--unknown".to_string(), format!("{lo:#x}-{hi:#x}")],
            vec!["--unknown".to_string(), format!("{:#x}-{:#x}", lo + 1, hi - 1)],
        ] {
            let r = run(&options);
            assert_eq!((r.code, r.status.as_str()), (0, "proved"), "{options:?}: {}", r.out);
            assert_eq!(r.coverage, none.coverage, "{options:?}");
            assert!(r.lines("  not counted:").is_empty(), "{options:?}: {}", r.out);
            for start in ["binary coverage:", "score:", "verdict:"] {
                assert_eq!(r.lines(start), none.lines(start), "{options:?}");
            }
        }
    }
    // From the last word of the code section (the address `sample` loads `words` from, so
    // that it is not proved any more) into `.rodata`.
    let options = vec![
        "--unknown".to_string(),
        format!("{:#x}-{:#x}", text.1 - 4, rodata.0 + 8),
    ];
    let r = run(&options);
    assert_ne!(r.status, "proved", "{}", r.out);
    nothing_is_dropped(&r, &none, "across two sections");
    assert_eq!(r.aside(), [(text.1 - 4, text.1, UNKNOWN)], "{}", r.coverage);
    assert_eq!((r.proved, r.total), (0, bytes_in(&r, "unproved")), "{}", r.coverage);
    let size = rodata.0 + 8 - (text.1 - 4);
    let line = format!(
        "  not counted: 4 of the {size} bytes at {:#x}-{:#x}, taken to be data: {UNKNOWN}",
        text.1 - 4,
        rodata.0 + 8
    );
    assert_eq!(r.lines("  not counted:"), [line.as_str()], "{}", r.out);
}

/// A byte of the code section that is declared unknown counts where it is the initial
/// value of the object the source defines there, as it does without the declaration and on
/// a raw image: the file holds what the source says.  In a relocatable object that is so in
/// both placements (a byte that one of them did not look at would not be proved: each
/// counts what the other counts).  And not where the file holds another value: the object
/// with one byte of `words` changed has a difference in its initial values, and the bytes
/// are listed as declared, none of them proved but the word that is read.
#[test]
fn initial_values_in_code_declared_unknown_count_in_both_placements() {
    let dir = dir("object-defined");
    let Some((object, at)) = build_object(&dir, READS_WORD_1) else {
        return;
    };
    let source = READS_WORD_1.replace(
        "extern unsigned words[4];",
        "unsigned words[4] = {0x11111111, 0x22222222, 0x33333333, 0x44444444};",
    );
    let constants = |r: &Run| field(&r.coverage, "constants").map(str::to_string);
    let run = |object: &[u8], ranges: &[&str]| check_file(&dir, "sample.o", object, &source, &moved(ranges, at));
    let none = run(&object, &[]);
    assert_eq!((none.code, none.status.as_str()), (0, "proved"), "{}", none.out);
    assert_eq!(none.states(at, at + 16), ["proved"], "{}", none.coverage);
    assert_eq!(constants(&none).as_deref(), Some("12"), "{}", none.coverage);
    let whole = run(&object, WHOLE);
    assert_eq!((whole.code, whole.status.as_str()), (0, "proved"), "{}", whole.out);
    assert_eq!(placements(&whole), ["proved", "proved"], "{:?}", whole.rounds);
    nothing_is_dropped(&whole, &none, "the initial values");
    assert_eq!(whole.states(at, at + 16), ["proved"], "{}", whole.coverage);
    assert_eq!((whole.proved, whole.total), (none.proved, none.total));
    // (Twelve as the object's initial value and the word that is read as read, as without
    // the declaration: the report is the same but for where its ranges end.)
    assert_eq!(constants(&whole).as_deref(), Some("12"), "{}", whole.coverage);
    assert!(whole.aside().is_empty() && whole.lines("  not counted:").is_empty());
    assert!(whole.data.contains("\"compared\": 1, \"issues\": []"), "{}", whole.data);

    // One byte of `words[3]` is another one in the file.
    let held: Vec<u8> = [0x11111111u32, 0x22222222, 0x33333333, 0x44444444]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let places: Vec<usize> = (0..object.len() - 15)
        .filter(|&i| object[i..i + 16] == held[..])
        .collect();
    assert_eq!(places.len(), 1, "`words` is in the file once");
    let mut changed = object.clone();
    changed[places[0] + 13] ^= 0x40;
    let issue = "words: initial value differs at offset 13:";
    let none = run(&changed, &[]);
    assert_eq!(none.code, 1, "{}", none.out);
    assert!(none.data.contains(issue), "{}", none.data);
    assert_eq!(none.states(at, at + 16), ["unproved", "proved", "unproved"]);
    let whole = run(&changed, WHOLE);
    assert_eq!(whole.code, 1, "{}", whole.out);
    assert!(whole.data.contains(issue), "{}", whole.data);
    nothing_is_dropped(&whole, &none, "another value");
    let around = [(at, at + 4, UNKNOWN), (at + 8, at + 16, UNKNOWN)];
    assert_eq!(whole.aside(), around, "{}", whole.coverage);
    assert_eq!((whole.proved, whole.total), (none.proved, none.total - 12));
    assert_eq!(constants(&whole).as_deref(), Some("0"), "{}", whole.coverage);
}

/// The range of the report of `r` that holds the byte at `a`: its place among the ranges.
fn range_at(r: &Run, a: u32) -> usize {
    (r.ranges.iter())
        .position(|x| x.0 <= a && a < x.1)
        .unwrap_or_else(|| panic!("{a:#x} is in no range:\n{}", r.coverage))
}

/// A range of the JSON report ends with its section.  Two code sections of an ELF file
/// that touch, with bytes in one state on both sides (functions that are proved): they
/// were one range, with the section and the offset of its first byte for the bytes of the
/// second section too.  They are two, the second at offset 0 of its own section.  A range
/// does not end with each function for that: the functions that follow one another in a
/// section, all proved, are one range as before.
#[test]
fn a_range_ends_with_its_section() {
    let dir = dir("elf-two-sections");
    let more = "unsigned third(unsigned x)\n{\n    return x + 1;\n}\n\n\
                unsigned fourth(unsigned x)\n{\n    return x ^ 5;\n}\n\n\
                __attribute__((section(\".second\"))) unsigned second(unsigned x)\n{\n    return x + 2;\n}\n";
    let source = format!("{READS_WORD_1}\n{more}");
    let Some(_) = build_object(&dir, &source) else {
        return;
    };
    let script = "ENTRY(sample)\nSECTIONS\n{\n  . = 0x8000;\n  .text : { *(.text*) }\n  \
                  .second : SUBALIGN(2) { *(.second) }\n  .rodata : { *(.rodata*) }\n}\n";
    std::fs::write(dir.join("two.ld"), script).unwrap();
    let linked = toolchain::run_or_skip(
        Command::new("arm-none-eabi-ld")
            .arg("-T")
            .arg(dir.join("two.ld"))
            .arg(dir.join("built.o"))
            .arg("-o")
            .arg(dir.join("built.elf")),
        "arm-none-eabi-ld",
    );
    if linked.is_none() {
        return;
    }
    let elf = std::fs::read(dir.join("built.elf")).unwrap();
    let image = cverif::inputs::load(&elf, 0, &[], &[], None).expect("an ELF file");
    let section = |name: &str| {
        let s = image.segment_at(address(&image, name)).expect("a section");
        assert!(s.exec && !s.writable, "{name} is in {}", s.name);
        (s.addr, s.addr + s.data.len() as u32, s.name.clone())
    };
    let (text, second) = (section("sample"), section("second"));
    assert_eq!((text.1, text.2.as_str()), (second.0, ".text"), "the two sections touch");
    assert_eq!(second.2, ".second");
    let (third, fourth) = (address(&image, "third"), address(&image, "fourth"));
    assert!(
        text.0 < third && third < fourth && fourth < text.1,
        "{third:#x} {fourth:#x}"
    );
    // (Every report is checked for what it says of its ranges: see `check_file`.)
    let all: Vec<String> = (["third", "fourth", "second"].iter())
        .flat_map(|name| ["--only".to_string(), name.to_string()])
        .collect();
    let r = check_file(&dir, "sample.elf", &elf, &source, &all);
    assert_eq!((r.code, r.status.as_str()), (0, "proved"), "{}", r.out);
    assert_eq!(r.lines("PROVED").len(), 4, "{}", r.out);
    // The bytes on both sides of the boundary are proved.
    let (last, first) = (range_at(&r, second.0 - 1), range_at(&r, second.0));
    assert_eq!(
        (r.ranges[last].2.as_str(), r.ranges[first].2.as_str()),
        ("proved", "proved")
    );
    assert_eq!(
        (first, r.ranges[last].1, r.ranges[first].0),
        (last + 1, second.0, second.0)
    );
    assert_eq!(r.places[first], (".second".to_string(), 0, None), "{}", r.coverage);
    assert_eq!(r.places[last], (".text".to_string(), r.ranges[last].0 - text.0, None));
    // `third` and `fourth`: one range, to the end of their section.  (And `second`, which
    // is its section, is the other.)
    assert_eq!(
        (range_at(&r, third), range_at(&r, fourth)),
        (last, last),
        "{}",
        r.coverage
    );
    assert!(
        r.ranges[last].0 <= third && r.ranges[last].1 == text.1,
        "{}",
        r.coverage
    );
    assert_eq!((r.ranges[first].0, r.ranges[first].1), (second.0, second.1));
}

/// A range ends where code meets bytes that are declared unknown, in a relocatable object
/// too, whose report is made of those of its two placements byte by byte.  Fill between an
/// object and the function is padding, and is still padding (it is not listed) where
/// `--unknown` names half of it: two ranges then, of which one is code as the file has it
/// and the other is not, where `--data`, which changes nothing in the image, leaves one.
/// The range after them is at its offset in the section, not at one counted from where the
/// declared bytes end.
#[test]
fn a_range_ends_where_code_meets_bytes_declared_unknown() {
    let dir = dir("object-fill");
    let fill = "__asm__(\".text\\n.balign 4\\n.global gap\\n.type gap, %object\\ngap:\\n\
                .word 0, 0\\n.size gap, 8\\n\");\n";
    let Some((object, _)) = build_object(&dir, &format!("{fill}{READS_WORD_1}")) else {
        return;
    };
    let image = cverif::inputs::load(&object, 0, &[], &[], None).expect("an object file");
    let (gap, code) = (address(&image, "gap"), address(&image, "sample"));
    let text = image.segment_at(gap).expect("a section").addr;
    assert_eq!(code, gap + 8, "the fill is in front of the function");
    let run = |options: &[String]| check_file(&dir, "sample.o", &object, READS_WORD_1, options);
    let option = |kind: &str, lo: u32, hi: u32| vec![kind.to_string(), format!("{lo:#x}-{hi:#x}")];
    // (The ranges of the fill, and where the report says they are.)
    let fill = |r: &Run| -> Vec<(u32, u32, String, u32)> {
        let all = r.ranges.iter().zip(&r.places);
        all.filter(|(x, _)| gap <= x.0 && x.1 <= gap + 8)
            .map(|(x, place)| (x.0, x.1, x.2.clone(), place.1))
            .collect()
    };
    let padding = || "padding".to_string();
    let none = run(&[]);
    assert_eq!(
        (none.code, placements(&none)),
        (0, ["proved", "proved"]),
        "{}",
        none.out
    );
    assert_eq!(
        fill(&none),
        [(gap, gap + 8, padding(), gap - text)],
        "{}",
        none.coverage
    );
    let after = |r: &Run| (r.ranges[range_at(r, code)].0, r.places[range_at(r, code)].1);
    assert_eq!(after(&none), (code, code - text), "{}", none.coverage);
    // (An option and the bytes of the fill it names; the ranges the fill is then.)
    type Pieces = &'static [(u32, u32)];
    let cases: [(&str, u32, u32, Pieces); 5] = [
        ("--unknown", 4, 8, &[(0, 4), (4, 8)]),
        ("--unknown", 0, 4, &[(0, 4), (4, 8)]),
        ("--unknown", 2, 6, &[(0, 2), (2, 6), (6, 8)]),
        ("--unknown", 0, 8, &[(0, 8)]),
        ("--data", 4, 8, &[(0, 8)]),
    ];
    for (kind, lo, hi, ranges) in cases {
        let r = run(&option(kind, gap + lo, gap + hi));
        let what = format!("{kind} {lo}-{hi}");
        assert_eq!((r.code, placements(&r)), (0, ["proved", "proved"]), "{what}: {}", r.out);
        let expected: Vec<(u32, u32, String, u32)> = (ranges.iter())
            .map(|&(a, b)| (gap + a, gap + b, padding(), gap + a - text))
            .collect();
        assert_eq!(fill(&r), expected, "{what}: {}", r.coverage);
        // Nothing else is another range, nothing is counted otherwise, and no line of the
        // summary is for bytes that are padding.
        assert_eq!(r.ranges.len(), none.ranges.len() + ranges.len() - 1, "{what}");
        assert_eq!((r.proved, r.total), (none.proved, none.total), "{what}");
        assert!(r.lines("  not counted:").is_empty(), "{what}: {}", r.out);
        assert_eq!(after(&r), (code, code - text), "{what}: {}", r.coverage);
    }
}

/// On a raw image, which does not say what is code, the report says of each range whether
/// the symbol table has it as code (`known_code`).  The binary reads another word than the
/// source, so nothing is proved: the function and the bytes after it are unproved alike, and
/// were one range, "known code" to the end of the image.  They are two.  With the last word
/// of the function declared unknown there are three: that word is code no more, and it is
/// at its offset in the piece of the image that the function is, as the bytes around it
/// are.  A range does not end for less: where verification makes `words` unknown as an
/// object the source may change, the bytes on both sides are no code in one piece of the
/// image, and stay one range.
#[test]
fn a_range_of_a_raw_image_is_code_or_is_not() {
    let dir = dir("kinds");
    let reads_word_2 = READS_WORD_1.replace("words[1]", "words[2]");
    let Some((bin, symbols)) = build(&dir, &reads_word_2, 0xa5) else {
        return;
    };
    // (Where the function ends: the size the table gives it.)
    let size = (symbols.lines())
        .find(|l| l.ends_with(" sample"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| u32::from_str_radix(s, 16).ok())
        .expect("the size of `sample`");
    let end = BASE + size;
    assert!(size >= 8 && end + 16 < WORDS, "{symbols}");
    let run = |ranges: &[&str]| check(&dir, &bin, &symbols, WRITABLE, READS_WORD_1, ranges);
    let whole = |r: &Run| -> Vec<(u32, u32, String, u32, Option<bool>)> {
        let all = r.ranges.iter().zip(&r.places);
        all.map(|(x, place)| (x.0, x.1, x.2.clone(), place.1, place.2))
            .collect()
    };
    let unproved = || "unproved".to_string();
    let none = run(&[]);
    assert_eq!((none.code, none.status.as_str()), (1, "mismatch"), "{}", none.out);
    assert!(none.places.iter().all(|p| p.0 == "raw"), "{}", none.coverage);
    assert_eq!(
        whole(&none),
        [
            (BASE, end, unproved(), 0, Some(true)),
            (end, END, unproved(), 0, Some(false))
        ],
        "{}",
        none.coverage
    );
    let last = format!("{:#x}-{end:#x}", end - 4);
    let r = run(&["--unknown", &last]);
    assert_eq!((r.code, r.status.as_str()), (1, "mismatch"), "{}", r.out);
    assert_eq!(
        whole(&r),
        [
            (BASE, end - 4, unproved(), 0, Some(true)),
            (end - 4, end, "set-aside".to_string(), size - 4, Some(false)),
            (end, END, unproved(), 0, Some(false))
        ],
        "{}",
        r.coverage
    );
    assert_eq!((r.proved, r.total), (0, none.total - 4), "{}", r.coverage);
}
