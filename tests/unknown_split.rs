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
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = dir.join(format!("run-{}", SERIAL.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("sample.bin"), bin).unwrap();
    std::fs::write(dir.join("sample.nm"), format!("{symbols}{words}\n")).unwrap();
    std::fs::write(dir.join("sample.c"), source).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
    cmd.current_dir(&dir)
        .env_remove("CVERIF_DEBUG")
        .args(["-j", "1", "--only", "sample", "--cpu", "cortex-m0"])
        .args(["--symbols", "sample.nm", "--base", "0x8000", "--json", "report.json"])
        .args(ranges)
        .args(["sample.bin", "sample.c"]);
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
    Run {
        code,
        status: field(function, "status").expect("a status").to_string(),
        coverage: coverage.to_string(),
        proved: number(coverage, "proved"),
        total: number(coverage, "total"),
        ranges,
        data,
        out,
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
    let more: &[&[&str]] = &[
        &[],
        WHOLE,
        &["--unknown", "0x8100-0x810a", "--unknown", "0x810a-0x8110"],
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
