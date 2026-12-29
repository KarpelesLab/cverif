//! The words of a switch's table of addresses are counted for what the paths read, in a raw
//! image as in an ELF file (issue #274).
//!
//! A switch compiled to `ldr pc, [table, index, lsl #2]` reads one word of its table per
//! input.  Inputs without a case of their own go to the default through different words that
//! hold the same address, on one path.  Each of those words is counted when some input of the
//! proved path reads it; which words that is asked of was taken from the range a `$d` mapping
//! symbol marks, so only an ELF file had them counted: the same bytes given as a raw image
//! with a symbol file were left with two words of `convert`'s table unproved (106 of 114
//! bytes), with or without the mapping symbols in the symbol file.  The words asked about
//! are now those the path leaves the index a way to.
//!
//! What must stay so, each with images that are wrong or that say more than the paths do:
//! - an entry altered to another destination is a difference, and is not counted;
//! - an entry no input selects is not counted, in the table's marked range or not, and
//!   whatever it holds;
//! - what a symbol file marks as data (`$d`) counts for nothing: code under such a mark is
//!   proved as the code a path runs or not at all, and the verdicts are the same.
//!
//! The first tests keep their images as bytes (GCC 16.2.1's code for a Cortex-M3) and run
//! without a compiler; the last builds `tests/corpus/raw_table/switch.c` with the compiler
//! that is installed and compares the ELF file with the raw image of every build, whatever
//! table that compiler makes.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{ByteState, Options, Report, Status, verify};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where the images are loaded.
const BASE: u32 = 0x8000;

/// `convert` as `arm-none-eabi-gcc` 16.2.1 `-O0 -mthumb -mcpu=cortex-m3 -fjump-tables`
/// compiles it, linked at 0x8000:
///
/// ```text
///     8000: b480       push  {r7}
///     8002: b083       sub   sp, #12
///     8004: af00       add   r7, sp, #0
///     8006: 6078       str   r0, [r7, #4]
///     8008: 687b       ldr   r3, [r7, #4]
///     800a: 2b0b       cmp   r3, #11
///     800c: d82b       bhi.n 8066
///     800e: a201       add   r2, pc, #4          @ 8014
///     8010: f852 f023  ldr.w pc, [r2, r3, lsl #2]
///     8014: 00008045 00008049 0000804d 00008067  @ 0 1 2 (3)
///     8024: 00008051 00008067 00008057 0000805b  @ 4 (5) 6 7
///     8034: 00008067 0000805f 00008067 00008063  @ (8) 9 (10) 11
///     8044: 2350       movs  r3, #80             @ case 0
///     8046: e00f       b.n   8068
///     8048: 2365       movs  r3, #101            @ case 1
///     804a: e00d       b.n   8068
///     804c: 2325       movs  r3, #37             @ case 2
///     804e: e00b       b.n   8068
///     8050: f240 337a  movw  r3, #890            @ case 4
///     8054: e008       b.n   8068
///     8056: 2343       movs  r3, #67             @ case 6
///     8058: e006       b.n   8068
///     805a: 2303       movs  r3, #3              @ case 7
///     805c: e004       b.n   8068
///     805e: 2310       movs  r3, #16             @ case 9
///     8060: e002       b.n   8068
///     8062: 235b       movs  r3, #91             @ case 11
///     8064: e000       b.n   8068
///     8066: 2300       movs  r3, #0              @ default
///     8068: 4618       mov   r0, r3
///     806a: 370c       adds  r7, #12
///     806c: 46bd       mov   sp, r7
///     806e: bc80       pop   {r7}
///     8070: 4770       bx    lr
///     8072: bf00       nop                       @ after the function
/// ```
const CONVERT: [u16; 58] = [
    0xb480, 0xb083, 0xaf00, 0x6078, 0x687b, 0x2b0b, 0xd82b, 0xa201, 0xf852, 0xf023, 0x8045, 0x0000, 0x8049, 0x0000,
    0x804d, 0x0000, 0x8067, 0x0000, 0x8051, 0x0000, 0x8067, 0x0000, 0x8057, 0x0000, 0x805b, 0x0000, 0x8067, 0x0000,
    0x805f, 0x0000, 0x8067, 0x0000, 0x8063, 0x0000, 0x2350, 0xe00f, 0x2365, 0xe00d, 0x2325, 0xe00b, 0xf240, 0x337a,
    0xe008, 0x2343, 0xe006, 0x2303, 0xe004, 0x2310, 0xe002, 0x235b, 0xe000, 0x2300, 0x4618, 0x370c, 0x46bd, 0xbc80,
    0x4770, 0xbf00,
];

/// The function's extent, its table, and the code of its cases.
const END: u32 = BASE + 0x72;
const TABLE: u32 = BASE + 0x14;
const CASES: u32 = BASE + 0x44;

const CONVERT_C: &str = "unsigned convert(unsigned n) {
    switch (n) {
    case 0: return 80;
    case 1: return 101;
    case 2: return 37;
    case 4: return 890;
    case 6: return 67;
    case 7: return 3;
    case 9: return 16;
    case 11: return 91;
    default: return 0;
    }
}
";

/// The symbol file as `nm -S` gives it, as `nm --special-syms` gives it, and with the mark
/// of the data alone (nothing says where the code goes on).
const PLAIN: &str = "00008000 00000072 T convert\n";
const MARKED: &str = "00008014 t $d\n00008000 t $t\n00008044 t $t\n00008000 00000072 T convert\n";
const DATA_ONLY: &str = "00008014 t $d\n00008000 00000072 T convert\n";

fn raw(code: &[u16], symbols: &str) -> Image {
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut image = Image::from_raw(&bytes, BASE, symbols).expect("load raw image");
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
    image
}

/// The image with the table marked as data the way the reader of an ELF file records a
/// `$d` mapping symbol.
fn marked_as_elf(code: &[u16]) -> Image {
    let mut image = raw(code, PLAIN);
    image.data_ranges.push((TABLE, CASES));
    image
}

/// `merge`: with the ways of a jump merged where they meet again (the default), or one
/// path per way (`--no-merge --no-joins`, as the issue ran it).
fn check(image: &Image, source: &str, merge: bool) -> Report {
    let copts = cverif::c::Options::for_image(image);
    let prog = cverif::c::parse_text("switch.c", source, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 1;
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    opts.merge = merge;
    opts.joins = merge;
    verify(&prog, image, &opts)
}

fn describe(r: &Report) -> String {
    let funcs: String = (r.funcs.iter())
        .map(|f| format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()))
        .collect();
    let ranges: String = (r.bin_ranges.iter())
        .map(|b| format!("  {:#x}..{:#x} {:?}\n", b.start, b.end, b.state))
        .collect();
    format!("{funcs}{ranges}")
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &(r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no result for {name}\n{}", describe(r)))
        .status
}

/// The state the report gives the byte at `addr`.
fn state(r: &Report, addr: u32) -> ByteState {
    (r.bin_ranges.iter())
        .find(|b| b.start <= addr && addr < b.end)
        .unwrap_or_else(|| panic!("no state for {addr:#x}\n{}", describe(r)))
        .state
}

/// The bytes of `lo..hi` the report has as proved.
fn proved(r: &Report, lo: u32, hi: u32) -> BTreeSet<u32> {
    (r.bin_ranges.iter())
        .filter(|b| b.state == ByteState::Proved)
        .flat_map(|b| b.start.max(lo)..b.end.min(hi))
        .collect()
}

fn all(lo: u32, hi: u32) -> BTreeSet<u32> {
    (lo..hi).collect()
}

/// The issue's image: all of the function is proved, the four words of the inputs without a
/// case among it, whatever the symbol file says of the table and as where the image itself
/// marks it.
#[test]
fn the_entries_that_share_the_default_are_counted_in_a_raw_image() {
    for merge in [true, false] {
        let images = [
            ("nm -S", raw(&CONVERT, PLAIN)),
            ("nm --special-syms", raw(&CONVERT, MARKED)),
            ("$d alone", raw(&CONVERT, DATA_ONLY)),
            ("marked as in an ELF file", marked_as_elf(&CONVERT)),
        ];
        for (what, image) in &images {
            let r = check(image, CONVERT_C, merge);
            let said = format!("{what}, merge {merge}\n{}", describe(&r));
            assert_eq!(*status(&r, "convert"), Status::Proved, "{said}");
            assert_eq!(proved(&r, BASE, END), all(BASE, END), "{said}");
            // (The halfword after the function is fill between functions.)
            assert_eq!(state(&r, END), ByteState::Padding, "{said}");
            assert_eq!(r.bin, (114, 114), "{said}");
        }
    }
}

/// An entry of an input without a case, altered to go where another case goes or past the
/// default's first instruction: the function differs, and the entry is not counted.
#[test]
fn an_altered_entry_is_a_difference_and_is_not_counted() {
    // (index, the address put there)
    for (index, to) in [(3u32, 0x8045u16), (5, 0x8049), (8, 0x8069), (10, 0x8063)] {
        let mut code = CONVERT;
        let entry = TABLE + 4 * index;
        code[((entry - BASE) / 2) as usize] = to;
        for merge in [true, false] {
            let images = [raw(&code, PLAIN), raw(&code, MARKED), marked_as_elf(&code)];
            for image in &images {
                let r = check(image, CONVERT_C, merge);
                let said = format!("entry {index} to {to:#x}, merge {merge}\n{}", describe(&r));
                assert!(matches!(status(&r, "convert"), Status::Mismatch(_)), "{said}");
                assert!(proved(&r, entry, entry + 4).is_empty(), "{said}");
            }
        }
    }
}

/// The image with its index made even (`bic.w r3, r0, #1` in place of the store and the load
/// of the argument at 0x8006): the entries of the odd values are in the table, between
/// entries that are read, and no input selects them.
fn even_index() -> [u16; 58] {
    let mut code = CONVERT;
    code[3] = 0xf020;
    code[4] = 0x0301;
    code
}

const EVEN_C: &str = "unsigned convert(unsigned n) {
    switch (n & ~1u) {
    case 0: return 80;
    case 2: return 37;
    case 4: return 890;
    case 6: return 67;
    default: return 0;
    }
}
";

/// What the paths of `even_index` account for: everything but the entries of the odd values
/// and the code of the cases 1, 7, 9 and 11, which only those entries lead to.
fn even_proved() -> BTreeSet<u32> {
    let mut want = all(BASE, END);
    for index in [1, 3, 5, 7, 9, 11] {
        for a in TABLE + 4 * index..TABLE + 4 * index + 4 {
            want.remove(&a);
        }
    }
    for (lo, hi) in [(0x8048, 0x804c), (0x805a, 0x8066)] {
        for a in lo..hi {
            want.remove(&a);
        }
    }
    want
}

/// An entry no input selects is not counted: not for lying within the bound the path puts
/// on the index, not for lying in the range marked as data, and whatever it holds.
#[test]
fn an_entry_no_input_selects_is_not_counted() {
    let code = even_index();
    // The same with other addresses in three of the entries nothing reads: nothing changes.
    let mut other = code;
    for (index, to) in [
        (1u32, [0xbeefu16, 0xdead]),
        (5, [0x8045, 0x0000]),
        (11, [0x8001, 0x0000]),
    ] {
        let at = ((TABLE + 4 * index - BASE) / 2) as usize;
        other[at..at + 2].copy_from_slice(&to);
    }
    for merge in [true, false] {
        for code in [&code, &other] {
            let images = [
                raw(code, PLAIN),
                raw(code, MARKED),
                raw(code, DATA_ONLY),
                marked_as_elf(code),
            ];
            for image in &images {
                let r = check(image, EVEN_C, merge);
                let said = format!("merge {merge}\n{}", describe(&r));
                assert_eq!(*status(&r, "convert"), Status::Proved, "{said}");
                assert_eq!(proved(&r, BASE, END), even_proved(), "{said}");
                assert_eq!(state(&r, TABLE + 4), ByteState::Unproved, "{said}");
            }
        }
    }
}

/// A symbol file that marks code as data makes none of it count as data that was read: code
/// a path runs is proved as that, code no path runs is not proved, and the report is the
/// one the symbol file without the marks gets.
#[test]
fn a_data_mark_over_code_counts_for_nothing() {
    let code = even_index();
    let plain = check(&raw(&code, PLAIN), EVEN_C, true);
    assert_eq!(*status(&plain, "convert"), Status::Proved, "{}", describe(&plain));
    for marks in [
        // over the code of the cases, the ones no path runs among them
        "00008044 t $d\n00008072 t $t\n",
        // over the function from its first instruction on, and nothing that ends it
        "00008000 t $d\n",
        // over the cases no path runs alone
        "00008048 t $d\n0000804c t $t\n0000805a t $d\n00008066 t $t\n",
    ] {
        let r = check(&raw(&code, &format!("{marks}{PLAIN}")), EVEN_C, true);
        let said = format!("{marks}{}", describe(&r));
        assert_eq!(*status(&r, "convert"), Status::Proved, "{said}");
        assert_eq!(r.bin_ranges, plain.bin_ranges, "{said}");
        assert_eq!(r.bin, plain.bin, "{said}");
        assert_eq!(proved(&r, BASE, END), even_proved(), "{said}");
    }
}

// ----- builds of the installed compiler ---------------------------------------------------

const GCC: &str = "arm-none-eabi-gcc";
const FLAGS: &[&str] = &[
    "-mthumb",
    "-mcpu=cortex-m3",
    "-ffreestanding",
    "-nostdlib",
    "-fjump-tables",
    "-ffunction-sections",
    "-fdata-sections",
];

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("raw-table");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

struct Built {
    elf: Vec<u8>,
    bin: Vec<u8>,
    /// `nm --special-syms -S`: the symbols that have a size, and the mapping symbols.
    marked: String,
    /// The same without the mapping symbols, and with those of data alone.
    plain: String,
    data_only: String,
}

/// `func` of the corpus file linked alone at `BASE`, as an ELF file and as the raw image of
/// its bytes.  None (after a `skipping` line) without the toolchain.
fn build(src: &Path, func: &str, level: &str) -> Option<Built> {
    let elf = tmp(&format!("{func}{level}.elf"));
    let bin = tmp(&format!("{func}{level}.bin"));
    toolchain::compile_or_skip(
        Command::new(GCC)
            .args(FLAGS)
            .arg(level)
            .arg(format!("-Wl,--gc-sections,-e,{func},-Ttext={BASE:#x}"))
            .arg(src)
            .arg("-o")
            .arg(&elf),
        "raw_table",
    )?;
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-objcopy")
            .args(["-O", "binary"])
            .arg(&elf)
            .arg(&bin),
        "raw_table",
    )?;
    let nm = toolchain::run_or_skip(
        Command::new("arm-none-eabi-nm")
            .args(["--special-syms", "-a", "-S"])
            .arg(&elf),
        "raw_table",
    )?;
    let nm = String::from_utf8(nm.stdout).unwrap();
    let mapping = |l: &str| l.split_whitespace().last().is_some_and(|n| n.starts_with('$'));
    let keep = |l: &&str| {
        let w: Vec<&str> = l.split_whitespace().collect();
        // (A mapping symbol of the code and of what lies among it, or a symbol with a size.)
        (mapping(l) && w.len() == 3 && w[1] == "t") || (w.len() == 4 && "tTbBdDrR".contains(w[2]))
    };
    let lines = |pick: &dyn Fn(&str) -> bool| -> String {
        (nm.lines().filter(keep).filter(|l| pick(l)))
            .map(|l| format!("{l}\n"))
            .collect()
    };
    Some(Built {
        elf: std::fs::read(&elf).unwrap(),
        bin: std::fs::read(&bin).unwrap(),
        marked: lines(&|_| true),
        plain: lines(&|l| !mapping(l)),
        data_only: lines(&|l| !l.ends_with("$t")),
    })
}

fn check_file(image: &Image, src: &Path, func: &str) -> Report {
    let copts = cverif::c::Options::for_image(image);
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 1;
    opts.work_limit = 30_000;
    opts.only = vec![func.to_string()];
    verify(&prog, image, &opts)
}

/// Every function of the corpus, without optimisation (a table of addresses) and with (a
/// table of offsets): the raw image gets the verdict of the ELF file, and the same bytes of
/// the function are proved, whatever the symbol file says of the data among the code.
///
/// (The totals may differ: the halfword that aligns a table or a literal pool is left out
/// of an ELF file's total, where the image marks the data after it, and is a byte nothing
/// accounts for in a raw image, which marks none.)
#[test]
fn the_elf_file_and_the_raw_image_of_a_build_have_the_same_bytes_proved() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/raw_table/switch.c");
    let mut compared = 0;
    for level in ["-O0", "-O2"] {
        for func in ["convert", "two", "distinct", "effects", "evens"] {
            let Some(b) = build(&src, func, level) else { return };
            let elf = Image::from_elf(&b.elf).expect("load ELF");
            let at = elf.func(func).expect("the function is in the image");
            let (lo, hi) = (at.addr & !1, (at.addr & !1) + at.size);
            let of_elf = check_file(&elf, &src, func);
            let want = status(&of_elf, func).label();
            for (what, symbols) in [("nm -S", &b.plain), ("--special-syms", &b.marked), ("$d", &b.data_only)] {
                let mut image = Image::from_raw(&b.bin, BASE, symbols).expect("load raw image");
                image.profile = elf.profile;
                let r = check_file(&image, &src, func);
                let said = format!(
                    "{func} {level}, {what}\nELF:\n{}raw:\n{}",
                    describe(&of_elf),
                    describe(&r)
                );
                assert_eq!(status(&r, func).label(), want, "{said}");
                assert_eq!(proved(&r, lo, hi), proved(&of_elf, lo, hi), "{said}");
                compared += 1;
            }
            // A table of addresses whose odd entries no input reads (`evens`): they are not
            // proved in the ELF file either, which marks all the table as data.
            let ldr_pc = b.bin.windows(4).any(|w| w == [0x52, 0xf8, 0x23, 0xf0]);
            if func == "evens" && ldr_pc && *status(&of_elf, func) == Status::Proved {
                let unread = (lo..hi).filter(|&a| state(&of_elf, a) == ByteState::Unproved).count();
                assert!(unread >= 24, "{func} {level}\n{}", describe(&of_elf));
            }
        }
    }
    eprintln!("{compared} raw images compared with their ELF files");
}
