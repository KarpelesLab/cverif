//! Red-team tests at firmware level: a linked image given as a raw binary, Intel HEX or
//! S-records with a symbol table and/or link map, where the files themselves lie.
//!
//! Skipped when the cross toolchain is not installed.

use cverif::image::Image;
use cverif::inputs;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: &str = "arm-none-eabi-gcc";
const FLASH: u32 = 0x0800_0000;
const UNITS: &[&str] = &["app", "crc", "ring", "startup", "uart", "strings"];
const FLAGS: &[&str] = &[
    "-fomit-frame-pointer",
    "-mcpu=cortex-m0plus",
    "-mthumb",
    "-mno-unaligned-access",
    "-fno-jump-tables",
    "-Os",
];

fn have(tool: &str) -> bool {
    Command::new(tool)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn fw() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/link/fw")
}

fn run(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
    assert!(
        out.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

struct Build {
    bin: Vec<u8>,
    hex: String,
    srec: String,
    /// `nm -S`
    nm: String,
    map: String,
}

fn build(tag: &str) -> Option<Build> {
    if !have(GCC) || !have("arm-none-eabi-objcopy") || !have("arm-none-eabi-nm") {
        eprintln!("skipping: no cross toolchain");
        return None;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("redteam-fw").join(tag);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut objs = Vec::new();
    for u in UNITS {
        let obj = dir.join(format!("{u}.o"));
        run(Command::new(GCC)
            .args(FLAGS)
            .args(["-ffreestanding", "-ffunction-sections", "-fdata-sections", "-c"])
            .arg(fw().join(format!("{u}.c")))
            .arg("-o")
            .arg(&obj));
        objs.push(obj);
    }
    let elf = dir.join("fw.elf");
    run(Command::new(GCC)
        .args(["-mthumb", "-mcpu=cortex-m0plus", "-nostdlib", "-Wl,--gc-sections"])
        .arg(format!("-Wl,-Map={}", dir.join("fw.map").display()))
        .arg("-T")
        .arg(fw().join("fw.ld"))
        .args(&objs)
        .arg("-o")
        .arg(&elf)
        .arg("-lgcc"));
    for (fmt, name) in [("binary", "fw.bin"), ("ihex", "fw.hex"), ("srec", "fw.srec")] {
        run(Command::new("arm-none-eabi-objcopy")
            .args(["-O", fmt])
            .arg(&elf)
            .arg(dir.join(name)));
    }
    Some(Build {
        bin: std::fs::read(dir.join("fw.bin")).unwrap(),
        hex: std::fs::read_to_string(dir.join("fw.hex")).unwrap(),
        srec: std::fs::read_to_string(dir.join("fw.srec")).unwrap(),
        nm: run(Command::new("arm-none-eabi-nm").arg("-S").arg(&elf)),
        map: std::fs::read_to_string(dir.join("fw.map")).unwrap(),
    })
}

fn check(image: Image) -> Report {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let files = cverif::c::collect_sources(&fw()).expect("sources");
            let prog = cverif::c::parse_files(&files, &Default::default()).expect("parse C");
            let mut opts = Options {
                work_limit: 30_000,
                ..Default::default()
            };
            opts.limits.max_paths = 300;
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn describe(r: &Report) -> String {
    let mut s = format!("binary coverage {} of {} bytes\n", r.bin.0, r.bin.1);
    for f in &r.funcs {
        if f.status != Status::Proved {
            s.push_str(&format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()));
        }
    }
    for d in &r.data_issues {
        s.push_str(&format!("  DATA {d}\n"));
    }
    s
}

fn proved(r: &Report, f: &str) -> bool {
    r.funcs.iter().any(|x| x.name == f && x.status == Status::Proved)
}

fn sym(nm: &str, name: &str) -> (u32, u32) {
    let l = nm
        .lines()
        .find(|l| l.split_whitespace().last() == Some(name))
        .unwrap_or_else(|| panic!("no symbol {name}"));
    let mut w = l.split_whitespace();
    let addr = u32::from_str_radix(w.next().unwrap(), 16).unwrap();
    (
        addr,
        w.next().and_then(|s| u32::from_str_radix(s, 16).ok()).unwrap_or(0),
    )
}

/// `add r0, #1 ; str r0, [r1] ; bx lr`, eight times: code that no source accounts for.
fn payload() -> Vec<u8> {
    [0x01u8, 0x30, 0x08, 0x60, 0x70, 0x47]
        .iter()
        .copied()
        .cycle()
        .take(48)
        .collect()
}

fn ihex_record(addr16: u16, ty: u8, data: &[u8]) -> String {
    let mut rec = vec![data.len() as u8, (addr16 >> 8) as u8, addr16 as u8, ty];
    rec.extend_from_slice(data);
    let sum = rec.iter().fold(0u8, |a, b| a.wrapping_add(*b));
    rec.push(sum.wrapping_neg());
    format!(":{}", rec.iter().map(|b| format!("{b:02X}")).collect::<String>())
}

/// The symbol table names a function but gives it a size that stops short of its end.
#[test]
fn symbol_table_shrinks_a_function() {
    let Some(b) = build("shrink") else { return };
    let base = check(inputs::load(&b.bin, FLASH, &[], std::slice::from_ref(&b.nm), None).unwrap());
    assert!(proved(&base, "crc8_byte"), "{}", describe(&base));
    let (addr, size) = sym(&b.nm, "crc8_byte");
    let line =
        b.nm.lines()
            .find(|l| l.split_whitespace().last() == Some("crc8_byte"))
            .unwrap();
    let lie = line.replacen(&format!("{size:08x}"), &format!("{:08x}", (size / 2) & !1), 1);
    let nm = b.nm.replace(line, &lie);
    assert_ne!(nm, b.nm);
    let r = check(inputs::load(&b.bin, FLASH, &[], &[nm], None).unwrap());
    let f = r.funcs.iter().find(|f| f.name == "crc8_byte");
    // Either the function is no longer vouched for, or the bytes cut off are counted as unproved.
    let covered = |a: u32| {
        r.bin_ranges
            .iter()
            .any(|x| x.state == cverif::verify::ByteState::Proved && x.start <= a && a < x.end)
    };
    let tail_proved = (addr + size / 2..addr + size).all(covered);
    assert!(
        f.is_none_or(|f| f.status != Status::Proved) || tail_proved || r.bin.0 < r.bin.1,
        "half a function vanished from the report\n{}",
        describe(&r)
    );
    assert!(
        r.bin.1 >= base.bin.1 - 2,
        "code left the total: {} -> {}",
        base.bin.1,
        r.bin.1
    );
}

/// Two functions with the same prototype exchange their names in the symbol table.
#[test]
fn symbol_table_swaps_two_functions() {
    let Some(b) = build("swap") else { return };
    let (a, _) = sym(&b.nm, "ring_push");
    let (c, _) = sym(&b.nm, "ring_pop");
    let nm: String =
        b.nm.lines()
            .map(|l| match l.split_whitespace().last() {
                Some("ring_push") => l.replacen(&format!("{a:08x}"), &format!("{c:08x}"), 1),
                Some("ring_pop") => l.replacen(&format!("{c:08x}"), &format!("{a:08x}"), 1),
                _ => l.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n");
    let r = check(inputs::load(&b.bin, FLASH, &[], &[nm], None).unwrap());
    assert!(
        r.has_mismatch() && !proved(&r, "ring_push") && !proved(&r, "ring_pop"),
        "{}",
        describe(&r)
    );
}

/// Code appended to the image, described by nothing: with a link map every byte of flash has
/// to be accounted for.
#[test]
fn code_appended_to_the_image_with_a_map() {
    let Some(b) = build("append-map") else { return };
    let tables = [b.map.clone(), b.nm.clone()];
    let base = check(inputs::load(&b.bin, FLASH, &[], &tables, None).unwrap());
    let mut bin = b.bin.clone();
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    bin.extend(payload());
    let r = check(inputs::load(&bin, FLASH, &[], &tables, None).unwrap());
    assert!(
        r.bin.1 >= base.bin.1 + 48,
        "48 bytes of code are invisible: total {} -> {}",
        base.bin.1,
        r.bin.1
    );
    assert!(r.score() < base.score() || base.score() == 0.0);
}

/// The same with only a symbol listing: nothing says what the extra bytes are, so they cannot
/// be waved through as data.
///
/// KNOWN GAP: with a bare symbol listing, bytes that no symbol covers (beyond 16 bytes after a
/// sized symbol) are taken to be anonymous read-only data and leave the coverage total.  A
/// link map closes the gap (previous test).
#[test]
#[ignore = "known gap: unexplained bytes of a raw image with symbols only are assumed to be data"]
fn code_appended_to_the_image_with_symbols_only() {
    let Some(b) = build("append-nm") else { return };
    let tables = [b.nm.clone()];
    let base = check(inputs::load(&b.bin, FLASH, &[], &tables, None).unwrap());
    let mut bin = b.bin.clone();
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    bin.extend(payload());
    let r = check(inputs::load(&bin, FLASH, &[], &tables, None).unwrap());
    assert!(
        r.bin.1 >= base.bin.1 + 48,
        "48 bytes of code are invisible: total {} -> {}",
        base.bin.1,
        r.bin.1
    );
}

/// A function is left out of the symbol listing: its bytes are still in flash.
///
/// KNOWN GAP, as above: the bytes are assumed to be data.  With a map they are code.
#[test]
#[ignore = "known gap: unexplained bytes of a raw image with symbols only are assumed to be data"]
fn function_missing_from_the_symbol_table() {
    let Some(b) = build("missing") else { return };
    let base = check(inputs::load(&b.bin, FLASH, &[], std::slice::from_ref(&b.nm), None).unwrap());
    let (_, size) = sym(&b.nm, "crc8_byte");
    let nm: String =
        b.nm.lines()
            .filter(|l| l.split_whitespace().last() != Some("crc8_byte"))
            .collect::<Vec<_>>()
            .join("\n");
    let r = check(inputs::load(&b.bin, FLASH, &[], &[nm], None).unwrap());
    assert!(!proved(&r, "crc8_byte"));
    assert!(
        r.bin.1 + 2 >= base.bin.1 && r.bin.1 - r.bin.0 >= size as usize - 2,
        "the function's {size} bytes left the report: {} of {} -> {} of {}",
        base.bin.0,
        base.bin.1,
        r.bin.0,
        r.bin.1
    );
}

/// An Intel HEX file that writes the same address twice with different bytes: what ends up in
/// flash depends on the programming tool, so the file describes no definite image.
#[test]
fn hex_records_that_overwrite_each_other() {
    let Some(b) = build("hex-overlap") else { return };
    let (addr, _) = sym(&b.nm, "crc8_byte");
    let addr = addr & !1;
    let at = (addr - FLASH) as usize;
    let patch = [b.bin[at] ^ 0x40, b.bin[at + 1]];
    let upper = ihex_record(0, 4, &[(addr >> 24) as u8, (addr >> 16) as u8]);
    let over = ihex_record(addr as u16, 0, &patch);
    for after in [true, false] {
        // the overwriting record placed after, then before, the genuine data
        let eof = b.hex.rfind(":00000001FF").expect("EOF record");
        let hex = if after {
            format!("{}{upper}\n{over}\n{}", &b.hex[..eof], &b.hex[eof..])
        } else {
            format!("{upper}\n{over}\n{}", b.hex)
        };
        match inputs::load(hex.as_bytes(), 0, &[], std::slice::from_ref(&b.nm), None) {
            Err(_) => {}
            Ok(image) => {
                let r = check(image);
                assert!(
                    !proved(&r, "crc8_byte"),
                    "ambiguous HEX file accepted (overwrite {})\n{}",
                    if after { "after" } else { "before" },
                    describe(&r)
                );
            }
        }
    }
    // The same for S-records.
    let line = b
        .srec
        .lines()
        .find(|l| l.starts_with("S3") || l.starts_with("S1") || l.starts_with("S2"))
        .unwrap();
    let mut bytes: Vec<u8> = (2..line.trim().len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
        .collect();
    let n = bytes.len();
    bytes[n - 2] ^= 0x40;
    bytes[n - 1] = !bytes[..n - 1].iter().fold(0u8, |a, x| a.wrapping_add(*x));
    let dup = format!(
        "{}{}",
        &line[..2],
        bytes.iter().map(|x| format!("{x:02X}")).collect::<String>()
    );
    let srec = b.srec.replacen(line, &format!("{line}\n{dup}"), 1);
    assert!(
        inputs::load(srec.as_bytes(), 0, &[], std::slice::from_ref(&b.nm), None).is_err(),
        "ambiguous S-record file accepted"
    );
}

/// With a link map a function hidden from the symbol listing is still code nobody proved.
#[test]
fn function_missing_from_the_symbol_table_with_a_map() {
    let Some(b) = build("missing-map") else { return };
    let base = check(inputs::load(&b.bin, FLASH, &[], &[b.map.clone(), b.nm.clone()], None).unwrap());
    let (_, size) = sym(&b.nm, "crc8_byte");
    let nm: String =
        b.nm.lines()
            .filter(|l| l.split_whitespace().last() != Some("crc8_byte"))
            .collect::<Vec<_>>()
            .join("\n");
    let r = check(inputs::load(&b.bin, FLASH, &[], &[b.map.clone(), nm], None).unwrap());
    assert!(
        r.bin.1 + 2 >= base.bin.1 && r.bin.1 - r.bin.0 >= size as usize - 2,
        "the function's {size} bytes left the report: {} of {} -> {} of {}",
        base.bin.0,
        base.bin.1,
        r.bin.0,
        r.bin.1
    );
}

/// Damaged records are refused rather than skipped.
#[test]
fn damaged_records() {
    let Some(b) = build("damaged") else { return };
    let nm = std::slice::from_ref(&b.nm);
    let line = b.hex.lines().nth(3).unwrap();
    let mut bad = line.to_string();
    let c = if &bad[10..11] == "0" { "1" } else { "0" };
    bad.replace_range(10..11, c);
    assert!(
        inputs::load(b.hex.replacen(line, &bad, 1).as_bytes(), 0, &[], nm, None).is_err(),
        "bad HEX checksum accepted"
    );
    assert!(
        inputs::load(
            b.hex.replacen(line, &line[..line.len() - 4], 1).as_bytes(),
            0,
            &[],
            nm,
            None
        )
        .is_err(),
        "truncated HEX record accepted"
    );
    let line = b.srec.lines().nth(3).unwrap();
    let mut bad = line.to_string();
    let c = if &bad[12..13] == "0" { "1" } else { "0" };
    bad.replace_range(12..13, c);
    assert!(
        inputs::load(b.srec.replacen(line, &bad, 1).as_bytes(), 0, &[], nm, None).is_err(),
        "bad S-record checksum accepted"
    );
}
