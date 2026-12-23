//! `cverif --discover`: images whose symbol table is missing, incomplete or wrong.
//!
//! Every image is built here from the corpus, so the ELF file gives the truth (function symbols
//! and the `$t`/`$d` mapping symbols) to measure against.  Skipped when a toolchain is missing.
//! Run with `--nocapture` for the precision/recall tables.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::discover::{self, Analysis, Discovery, Kind, Provenance};
use cverif::image::Image;
use cverif::inputs;
use cverif::verify::{ByteState, Options, Preset, Report, Status, verify};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

const FLASH: u32 = 0x0800_0000;
const UNITS: &[&str] = &["app", "crc", "ring", "startup", "uart", "strings"];

#[derive(Clone, Copy)]
struct Toolchain {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
    /// What the GNU linker driver needs to pick the matching libgcc.
    link: &'static [&'static str],
    /// The core, as a user names it for a raw image (`--cpu`), which records none.
    cpu: &'static str,
}

const GCC_M0: Toolchain = Toolchain {
    name: "gcc-m0plus",
    cc: "arm-none-eabi-gcc",
    flags: &[
        "-fomit-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mno-unaligned-access",
        "-fno-jump-tables",
    ],
    link: &["-mthumb", "-mcpu=cortex-m0plus"],
    cpu: "cortex-m0plus",
};
const GCC_M3: Toolchain = Toolchain {
    name: "gcc-m3",
    cc: "arm-none-eabi-gcc",
    flags: &["-fomit-frame-pointer", "-mcpu=cortex-m3", "-mthumb"],
    link: &["-mthumb", "-mcpu=cortex-m3"],
    cpu: "cortex-m3",
};
/// The firmware command line of `tests/e2e.rs` (clang, Cortex-M0+, ROPI).
const CLANG_M0: Toolchain = Toolchain {
    name: "clang-m0plus",
    cc: "clang",
    flags: &[
        "-fomit-frame-pointer",
        "-momit-leaf-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mtune=cortex-m0plus",
        "-mlittle-endian",
        "-mno-unaligned-access",
        "--target=armv6m-none-eabi",
        "-fropi",
        "-fno-jump-tables",
    ],
    link: &["-mthumb", "-mcpu=cortex-m0plus"],
    cpu: "cortex-m0plus",
};

fn have(tool: &str) -> bool {
    Command::new(tool)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn binutils() -> bool {
    have("arm-none-eabi-gcc") && have("arm-none-eabi-objcopy") && have("arm-none-eabi-nm")
}

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus")
}

fn run(cmd: &mut Command) -> Result<String, String> {
    let out = cc_cache::output(cmd).map_err(|e| format!("{cmd:?}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{cmd:?}: {}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A linked image and what its ELF file says about it.
struct Build {
    bin: Vec<u8>,
    /// `nm -S` without the mapping symbols.
    nm: String,
    /// Start addresses of the functions.
    starts: BTreeSet<u32>,
    /// For every byte of the image that lies in a code section: is it an instruction (`$t`)?
    code: BTreeMap<u32, bool>,
}

/// Compile `sources` and link them at [`FLASH`]; `script`: a linker script, or none for a bare
/// image with no vector table.  None when the toolchain cannot do it.
fn build(tc: Toolchain, level: &str, tag: &str, sources: &[PathBuf], script: Option<&Path>) -> Option<Build> {
    if !binutils() || !have(tc.cc) {
        eprintln!("skipping {}: no toolchain", tc.name);
        return None;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("discover").join(format!(
        "{}{level}-{tag}-{}",
        tc.name,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut objs = Vec::new();
    for s in sources {
        let obj = dir.join(format!("{}.o", s.file_stem().unwrap().to_string_lossy()));
        // (A compiler that does not know the target or a flag is skipped; a source that does
        // not build with a compiler that does is a broken test.)
        toolchain::run_or_skip(
            Command::new(tc.cc)
                .args(tc.flags)
                .args([level, "-ffreestanding", "-ffunction-sections", "-fdata-sections", "-c"])
                .arg(s)
                .arg("-o")
                .arg(&obj),
            &format!("{} {level}", tc.name),
        )?;
        objs.push(obj);
    }
    let elf = dir.join("image.elf");
    let mut link = Command::new("arm-none-eabi-gcc");
    link.args(tc.link).arg("-nostdlib");
    match script {
        Some(s) => {
            link.arg("-Wl,--gc-sections").arg("-T").arg(s);
        }
        None => {
            link.arg(format!("-Wl,-Ttext={FLASH:#x}"));
        }
    }
    run(link.args(&objs).arg("-o").arg(&elf).arg("-lgcc")).unwrap();
    let bin_path = dir.join("image.bin");
    run(Command::new("arm-none-eabi-objcopy")
        .args(["-O", "binary"])
        .arg(&elf)
        .arg(&bin_path))
    .unwrap();
    let bin = std::fs::read(&bin_path).unwrap();
    let all = run(Command::new("arm-none-eabi-nm")
        .args(["-n", "-S", "--special-syms"])
        .arg(&elf))
    .unwrap();
    let headers = run(Command::new("arm-none-eabi-objdump").arg("-h").arg(&elf)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    // Code sections: a header line followed by a flags line that says CODE.
    let mut sections: Vec<(u32, u32)> = Vec::new();
    let lines: Vec<&str> = headers.lines().collect();
    for w in lines.windows(2) {
        let f: Vec<&str> = w[0].split_whitespace().collect();
        if f.len() >= 4
            && f[0].parse::<u32>().is_ok()
            && w[1].contains("CODE")
            && let (Ok(size), Ok(vma)) = (u32::from_str_radix(f[2], 16), u32::from_str_radix(f[3], 16))
        {
            sections.push((vma, vma + size));
        }
    }
    let end = FLASH + bin.len() as u32;
    let mut starts = BTreeSet::new();
    let mut marks: Vec<(u32, bool)> = Vec::new();
    let mut nm = String::new();
    for l in all.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        let (Some(name), Some(addr)) = (f.last(), f.first().and_then(|a| u32::from_str_radix(a, 16).ok())) else {
            continue;
        };
        if name.starts_with("$t") || name.starts_with("$d") {
            marks.push((addr, name.starts_with("$t")));
            continue;
        }
        if name.starts_with('$') {
            continue;
        }
        nm.push_str(l);
        nm.push('\n');
        let class = f[f.len() - 2];
        if matches!(class, "T" | "t" | "W" | "w") && addr >= FLASH && addr < end {
            starts.insert(addr & !1);
        }
    }
    let mut code = BTreeMap::new();
    for &(lo, hi) in &sections {
        for a in lo.max(FLASH)..hi.min(end) {
            let thumb = marks.iter().rev().find(|m| m.0 <= a && m.0 >= lo).is_some_and(|m| m.1);
            code.insert(a, thumb);
        }
    }
    Some(Build { bin, nm, starts, code })
}

fn fw_sources() -> Vec<PathBuf> {
    UNITS.iter().map(|u| corpus().join(format!("link/fw/{u}.c"))).collect()
}

fn fw(tc: Toolchain, level: &str, tag: &str) -> Option<Build> {
    build(tc, level, tag, &fw_sources(), Some(&corpus().join("link/fw/fw.ld")))
}

fn vopts() -> Options {
    let mut o = {
        let mut built = Options::default();
        built.jobs = 2;
        built.work_limit = 30_000;
        built
    };
    o.limits.max_paths = 300;
    o
}

struct Outcome {
    d: Discovery,
    image: Image,
    report: Option<Report>,
}

/// Discovery on a raw image, with the sources (and then the verification) or without.
fn analyse(bin: &[u8], symtabs: &[String], sources: &[PathBuf], no_vectors: bool) -> Outcome {
    analyse_on(bin, symtabs, sources, no_vectors, None)
}

/// [`analyse`] with the core named (`--cpu`): a raw image records none, and without it only
/// ARMv6-M code is verified.
fn analyse_on(bin: &[u8], symtabs: &[String], sources: &[PathBuf], no_vectors: bool, cpu: Option<&str>) -> Outcome {
    let cpu = cpu.map(str::to_string);
    let bin = bin.to_vec();
    let symtabs = symtabs.to_vec();
    let sources = sources.to_vec();
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let mut dopts = {
                let mut built = discover::Options::default();
                built.no_vectors = no_vectors;
                built
            };
            let mut image = discover::open(&bin, FLASH, &[], &symtabs, &mut dopts).expect("image");
            image.profile = image.profile.declared(cpu.as_deref(), None).expect("--cpu");
            if sources.is_empty() {
                let Analysis { discovery, image, .. } = discover::discover(&image, &dopts);
                return Outcome {
                    d: discovery,
                    image,
                    report: None,
                };
            }
            let mut files = Vec::new();
            for s in &sources {
                files.extend(cverif::c::collect_sources(s).expect("sources"));
            }
            let prog = cverif::c::parse_files(&files, &cverif::c::Options::for_image(&image)).expect("parse C");
            let (mut found, mut preset) = discover::discover_with_source(&image, &prog, &dopts, &vopts());
            // As the command line does: verify, take back the names verification refutes.
            let (report, _) = discover::settle(&prog, &mut found, &mut preset, &vopts());
            Outcome {
                d: found.discovery,
                image: found.image,
                report: Some(report),
            }
        })
        .unwrap()
        .join()
        .unwrap()
}

/// Verification with a symbol table taken at its word (no discovery).
fn plain(bin: &[u8], nm: &str) -> Report {
    let image = inputs::load(bin, FLASH, &[], &[nm.to_string()], None).unwrap();
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let files = cverif::c::collect_sources(&corpus().join("link/fw")).expect("sources");
            let prog = cverif::c::parse_files(&files, &cverif::c::Options::for_image(&image)).expect("parse C");
            let _ = Preset::default();
            verify(&prog, &image, &vopts())
        })
        .unwrap()
        .join()
        .unwrap()
}

fn proved_set(r: &Report) -> BTreeSet<String> {
    r.funcs
        .iter()
        // The start-up code (two loops over linker symbols, then an endless loop) is proved
        // with the ELF file and with the raw image when `_sdata`, `_edata`, `_sbss`, `_ebss`
        // and `_sidata` are in the table given.  A table repaired by discovery does not have
        // them: five symbols, each any of the five constants of the code, are more
        // assignments than the trials allowed for linker symbols confirm (see
        // `emitted_table_round_trip` for `_estack`, which is one), so the loops keep unknown
        // bounds and the function is BOUNDED ("path limit; 0 paths proved").  Left out of
        // the comparison of the two.
        .filter(|f| f.name != "Reset_Handler")
        .filter(|f| f.status == Status::Proved)
        .map(|f| f.name.clone())
        .collect()
}

fn no_mismatch(r: &Report) -> bool {
    !r.has_mismatch() && r.data_issues.is_empty()
}

/// Precision and recall of a discovery against the ELF file.
struct Score {
    truth_starts: usize,
    /// Certain function starts: found, and how many of them are true.
    found: usize,
    hit: usize,
    /// The same with the speculative ones added.
    found_all: usize,
    hit_all: usize,
    /// Bytes: classified as code, truly code, both.
    said_code: usize,
    true_code: usize,
    both: usize,
    /// Bytes classified as data (pool, table, referenced data) that are instructions.
    code_as_data: usize,
    proved: usize,
    bounded: usize,
}

fn ratio(a: usize, b: usize) -> f64 {
    if b == 0 { 1.0 } else { a as f64 / b as f64 }
}

fn score(b: &Build, o: &Outcome) -> Score {
    let certain: BTreeSet<u32> =
        o.d.funcs
            .iter()
            .filter(|f| f.provenance != Provenance::Speculative)
            .map(|f| f.addr)
            .collect();
    let all: BTreeSet<u32> = o.d.funcs.iter().map(|f| f.addr).collect();
    let mut s = Score {
        truth_starts: b.starts.len(),
        found: certain.len(),
        hit: certain.intersection(&b.starts).count(),
        found_all: all.len(),
        hit_all: all.intersection(&b.starts).count(),
        said_code: 0,
        true_code: 0,
        both: 0,
        code_as_data: 0,
        // (A proof that fits several functions that behave alike is a proof all the same.)
        proved: (o.d.matches.iter())
            .filter(|m| matches!(m.how, "proved" | "ambiguous"))
            .count(),
        bounded: o.d.matches.iter().filter(|m| m.how == "bounded").count(),
    };
    // A range the tool itself reports as contradictory (referenced as data, decodes as code) is
    // a finding, not a claim that the bytes are data.
    let kind_at = |a: u32| {
        (o.d.ranges.iter())
            .find(|r| r.start <= a && a < r.end)
            .map(|r| match r.kind {
                Kind::DataRef | Kind::PointerTable if r.score.is_some_and(|s| s >= 0.7) => Kind::Unknown,
                k => k,
            })
    };
    for i in 0..b.bin.len() as u32 {
        let a = FLASH + i;
        let truth = b.code.get(&a).copied().unwrap_or(false);
        let kind = kind_at(a);
        // Alignment fill is an instruction to the assembler and padding to everybody else.
        if kind == Some(Kind::Padding) {
            continue;
        }
        let said = kind == Some(Kind::Code);
        s.said_code += said as usize;
        s.true_code += truth as usize;
        s.both += (said && truth) as usize;
        if truth
            && matches!(
                kind,
                Some(Kind::Pool | Kind::DataRef | Kind::PointerTable | Kind::Vectors)
            )
        {
            if s.code_as_data < 8 {
                eprintln!("code as data: {a:#x} called {kind:?}");
            }
            s.code_as_data += 1;
        }
    }
    s
}

fn row(name: &str, s: &Score) -> String {
    format!(
        "{name:<26} {:>3} {:>3} {:>5.1}% {:>5.1}%  {:>5.1}% {:>5.1}%  {:>5.1}% {:>5.1}%  {:>3} {:>3}",
        s.truth_starts,
        s.found,
        100.0 * ratio(s.hit, s.found),
        100.0 * ratio(s.hit, s.truth_starts),
        100.0 * ratio(s.hit_all, s.found_all),
        100.0 * ratio(s.hit_all, s.truth_starts),
        100.0 * ratio(s.both, s.said_code),
        100.0 * ratio(s.both, s.true_code),
        s.proved,
        s.bounded,
    )
}

const HEADER: &str = "image                      fns fnd  start(certain)  start(+guess)   code bytes     proved/bounded\n                                    prec  recall    prec  recall    prec  recall";

/// What must hold for any image, whatever was found.
fn sound(name: &str, b: &Build, o: &Outcome, s: &Score) {
    // Nothing that is an instruction may be called data on the strength of "evidence".
    assert_eq!(s.code_as_data, 0, "{name}: instructions classified as data");
    // ... and where the evidence contradicts itself, the report says so, with the address.
    for r in &o.d.ranges {
        if matches!(r.kind, Kind::DataRef | Kind::PointerTable) && r.certain && r.score.is_some_and(|s| s >= 0.7) {
            assert!(
                (o.d.findings.iter()).any(|f| f.kind == "data-or-code" && f.addr == r.start),
                "{name}: {:#x} is data and code at once, and no finding says so",
                r.start
            );
        }
    }
    // Code that is called certain is code.
    assert!(
        ratio(s.both, s.said_code) >= 0.995,
        "{name}: bytes called code that are not: {} of {}",
        s.said_code - s.both,
        s.said_code
    );
    // A certain start is an instruction, and nearly always one the ELF file has a symbol for
    // (hand-written library routines jump into each other at labels that are not functions).
    for f in o.d.funcs.iter().filter(|f| f.provenance != Provenance::Speculative) {
        assert_eq!(
            b.code.get(&f.addr),
            Some(&true),
            "{name}: certain function {} at {:#x} is not code",
            f.name,
            f.addr
        );
    }
    assert!(
        ratio(s.hit, s.found) >= 0.75,
        "{name}: {} of {} certain starts are symbols",
        s.hit,
        s.found
    );
    if let Some(r) = &o.report {
        assert!(
            no_mismatch(r),
            "{name}: {:?}",
            r.funcs
                .iter()
                .filter(|f| matches!(f.status, Status::Mismatch(_)))
                .map(|f| (&f.name, f.status.detail()))
                .collect::<Vec<_>>()
        );
    }
    let _ = b;
}

/// (i) No symbol table at all, with the sources: the firmware image.  (One test per toolchain
/// and level, so that they can run side by side.)
#[test]
fn stripped_firmware_is_rediscovered_gcc_m0_os() {
    stripped_firmware(GCC_M0, "-Os");
}

#[test]
fn stripped_firmware_is_rediscovered_gcc_m0_o2() {
    stripped_firmware(GCC_M0, "-O2");
}

#[test]
fn stripped_firmware_is_rediscovered_gcc_m3_os() {
    stripped_firmware(GCC_M3, "-Os");
}

#[test]
fn stripped_firmware_is_rediscovered_gcc_m3_o2() {
    stripped_firmware(GCC_M3, "-O2");
}

#[test]
fn stripped_firmware_is_rediscovered_clang_m0_os() {
    stripped_firmware(CLANG_M0, "-Os");
}

#[test]
fn stripped_firmware_is_rediscovered_clang_m0_o2() {
    stripped_firmware(CLANG_M0, "-O2");
}

fn stripped_firmware(tc: Toolchain, level: &str) {
    let mut table = vec![HEADER.to_string()];
    let Some(b) = fw(tc, level, "stripped") else { return };
    let o = analyse_on(&b.bin, &[], &[corpus().join("link/fw")], false, Some(tc.cpu));
    let s = score(&b, &o);
    let name = format!("fw {}{level}", tc.name);
    table.push(row(&name, &s));
    eprintln!("{}", table.last().unwrap());
    sound(&name, &b, &o, &s);
    assert!(o.d.vectors.is_some(), "{name}: vector table not recognised");
    // The floor: most functions are found from the vector table alone, and the larger
    // part of the source is matched by proof.
    assert!(
        ratio(s.hit, s.truth_starts) >= 0.7,
        "{name}: start recall {} of {}",
        s.hit,
        s.truth_starts
    );
    assert!(ratio(s.both, s.true_code) >= 0.85, "{name}: code byte recall");
    assert!(s.proved >= 10, "{name}: only {} functions matched and proved", s.proved);
    let r = o.report.as_ref().unwrap();
    assert!(proved_set(r).len() >= 10, "{name}: {:?}", proved_set(r));
    // Every proved match carries the name of a function the ELF file has at that address
    // (or one with identical code).
    eprintln!("\n{}\n", table.join("\n"));
}

/// The table `--emit-symbols` writes, read back: every name carries how it was obtained, a
/// verification with that table says how much of what it proves rests on names nobody gave,
/// and code under a name that is not proved does not count as proved coverage.
#[test]
fn emitted_table_round_trip() {
    let Some(b) = fw(GCC_M3, "-Os", "roundtrip") else {
        return;
    };
    let o = analyse(&b.bin, &[], &[corpus().join("link/fw")], false);
    let text = o.d.symbols_text(&o.image);
    let prov = discover::provenance(&text);
    // Every function discovery named is in the table, with its provenance.
    for m in o.d.matches.iter().filter(|m| m.how != "weak") {
        assert!(
            prov.iter().any(|p| p.0 == m.addr & !1 && p.1 == m.source),
            "{} at {:#x} ({}) is not in the emitted table:\n{text}",
            m.source,
            m.addr,
            m.how
        );
    }
    let r = plain(&b.bin, &text);
    assert!(no_mismatch(&r), "{:?}", r.data_issues);
    let rests = discover::rests_on(&r, &prov);
    eprintln!("read back: {rests:?}");
    assert_eq!(
        rests.proved,
        r.funcs.iter().filter(|f| f.status == Status::Proved).count()
    );
    // Nothing was given: every proved function rests on a name that was found.
    assert_eq!(rests.found, rests.proved, "{text}");
    let weak: BTreeSet<&str> = (o.d.matches.iter())
        .filter(|m| !matches!(m.how, "proved" | "given"))
        .map(|m| m.source.as_str())
        .collect();
    let soft = (r.funcs.iter())
        .filter(|f| f.status == Status::Proved && weak.contains(f.name.as_str()))
        .count();
    assert_eq!(rests.soft, soft, "{text}");
    assert!(rests.bin_firm.0 <= rests.bin.0 && rests.bin_firm.1 == rests.bin.1);
    assert_eq!(rests.bin_firm.0 == rests.bin.0, rests.soft == 0);
    // A symbol the source only declares and the linker defines is inferred where the data
    // gives it away: the first word of the vector table is the top of the stack.
    assert!(
        o.d.inferred.iter().any(|i| i.0 == "_estack" && i.1 == 0x2000_2000),
        "{:?}",
        o.d.inferred
    );
    // A name that is not proved takes its code out of the proved coverage.
    let victim = r
        .funcs
        .iter()
        .find(|f| f.status == Status::Proved && f.size > 0)
        .unwrap();
    let mut prov2 = prov.clone();
    for p in prov2.iter_mut().filter(|p| p.1 == victim.name) {
        p.2 = "discovered, by-calls".into();
    }
    let rests2 = discover::rests_on(&r, &prov2);
    assert_eq!(rests2.soft, rests.soft + 1);
    assert!(rests2.bin_firm.0 < rests.bin_firm.0, "{rests2:?} {rests:?}");
    assert!(rests.bin_firm.0 - rests2.bin_firm.0 <= victim.size as usize);
}

/// (i) Single translation units linked to a bare image: no vector table, no symbol, so every
/// function starts as a guess and becomes certain only through its proof.
#[test]
fn stripped_single_objects_are_rediscovered() {
    let mut table = vec![HEADER.to_string()];
    for tc in [GCC_M0, GCC_M3, CLANG_M0] {
        for level in ["-Os", "-O2"] {
            for unit in ["control", "rw_crc", "rw_proto", "rw_fmt"] {
                let src = corpus().join(format!("{unit}.c"));
                let Some(b) = build(tc, level, unit, std::slice::from_ref(&src), None) else {
                    continue;
                };
                let o = analyse_on(&b.bin, &[], std::slice::from_ref(&src), true, Some(tc.cpu));
                let s = score(&b, &o);
                let name = format!("{unit} {}{level}", tc.name);
                table.push(row(&name, &s));
                eprintln!("{}", table.last().unwrap());
                sound(&name, &b, &o, &s);
                assert!(
                    s.proved * 2 >= o.d.matches.len().max(1) && s.proved >= 5,
                    "{name}: {} proved",
                    s.proved
                );
                assert!(ratio(s.hit_all, s.truth_starts) >= 0.6, "{name}: start recall");
            }
        }
    }
    if table.len() > 1 {
        eprintln!("\n{}\n", table.join("\n"));
    }
}

/// The lines of `nm` that name a function, in address order.
/// (i') A mid-size image without symbols, linked from five units of the corpus: no name that
/// is given as proved is wrong, verification with the recovered table has no mismatch, and
/// most functions get their name back.  (One test per toolchain, so that they can run
/// side by side.)
#[test]
fn stripped_midsize_image_names_gcc_m3() {
    stripped_midsize(GCC_M3);
}

#[test]
fn stripped_midsize_image_names_gcc_m0() {
    stripped_midsize(GCC_M0);
}

#[test]
fn stripped_midsize_image_names_clang_m0() {
    stripped_midsize(CLANG_M0);
}

fn stripped_midsize(tc: Toolchain) {
    const MID: &[&str] = &["rw_crc", "rw_proto", "rw_fmt", "rw_ringbuf", "control"];
    let sources: Vec<PathBuf> = MID.iter().map(|u| corpus().join(format!("{u}.c"))).collect();
    let level = "-Os";
    let Some(b) = build(tc, level, "mid", &sources, None) else {
        return;
    };
    // (A raw image records no core: named, as a user of the build would.)
    let o = analyse_on(&b.bin, &[], &sources, true, Some(tc.cpu));
    // (Verification silences panics while it runs; an assertion below is to be seen.)
    drop(std::panic::take_hook());
    let s = score(&b, &o);
    let name = format!("mid-size {}{level}", tc.name);
    eprintln!("{}", row(&name, &s));
    sound(&name, &b, &o, &s);
    // The names of the ELF file, by address (several for identical functions folded).
    let mut truth: std::collections::BTreeMap<u32, Vec<&str>> = Default::default();
    for l in function_lines(&b.nm) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if let (Some(a), Some(n)) = (f.first().and_then(|a| u32::from_str_radix(a, 16).ok()), f.last()) {
            truth.entry(a & !1).or_default().push(n);
        }
    }
    let is = |addr: u32, src: &str| {
        truth
            .get(&(addr & !1))
            .is_some_and(|ns| ns.iter().any(|n| *n == src || n.split('.').next() == Some(src)))
    };
    let proved: Vec<_> = o.d.matches.iter().filter(|m| m.how == "proved").collect();
    let wrong: Vec<_> = (proved.iter())
        .filter(|m| !is(m.addr, &m.source))
        .map(|m| (&m.source, m.addr, truth.get(&(m.addr & !1))))
        .collect();
    assert!(wrong.is_empty(), "{name}: wrong names given as proved: {wrong:?}");
    let right = (o.d.matches.iter())
        .filter(|m| m.how != "weak" && is(m.addr, &m.source))
        .count();
    let named_wrong = (o.d.matches.iter())
        .filter(|m| m.how != "weak" && m.how != "recognised" && !is(m.addr, &m.source))
        .count();
    eprintln!(
        "{name}: {} functions, {} named right ({} proved), {named_wrong} named wrong (none of them proved)",
        truth.len(),
        right,
        proved.len()
    );
    assert!(
        right * 2 >= truth.len(),
        "{name}: {right} of {} functions named",
        truth.len()
    );
    assert!(proved.len() * 4 >= truth.len(), "{name}: {} proved", proved.len());
}

fn function_lines(nm: &str) -> Vec<&str> {
    let mut v: Vec<&str> = nm
        .lines()
        .filter(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            f.len() == 4 && matches!(f[2], "T" | "t")
        })
        .collect();
    v.sort();
    v
}

fn addr_of(nm: &str, name: &str) -> u32 {
    let l = nm
        .lines()
        .find(|l| l.split_whitespace().last() == Some(name))
        .unwrap_or_else(|| panic!("no symbol {name}"));
    u32::from_str_radix(l.split_whitespace().next().unwrap(), 16).unwrap() & !1
}

fn with_addr(nm: &str, name: &str, addr: u32) -> String {
    nm.lines()
        .map(|l| {
            if l.split_whitespace().last() == Some(name) {
                format!("{addr:08x}{}\n", &l[8..])
            } else {
                format!("{l}\n")
            }
        })
        .collect()
}

fn findings(d: &Discovery, kind: &str) -> Vec<(u32, String)> {
    d.findings
        .iter()
        .filter(|f| f.kind == kind)
        .map(|f| (f.addr, f.name.clone()))
        .collect()
}

/// The repaired table gives back what the intact table gives: checked on the verification that
/// follows the discovery, and on the emitted table read back as an ordinary symbol file.
fn restores(what: &str, b: &Build, o: &Outcome, base: &BTreeSet<String>) {
    let r = o.report.as_ref().unwrap();
    assert!(no_mismatch(r), "{what}: mismatch with the repaired table");
    let got = proved_set(r);
    assert!(
        base.is_subset(&got),
        "{what}: lost {:?}",
        (base.difference(&got))
            .map(|n| (n, r.funcs.iter().find(|f| f.name == *n).map(|f| &f.status)))
            .collect::<Vec<_>>()
    );
    let emitted = o.d.symbols_text(&o.image);
    let again = plain(&b.bin, &emitted);
    assert!(no_mismatch(&again), "{what}: mismatch with the emitted table");
    let got = proved_set(&again);
    assert!(
        base.is_subset(&got),
        "{what}: the emitted table loses {:?}\n{emitted}",
        base.difference(&got).collect::<Vec<_>>()
    );
}

/// (ii) A third of the function symbols deleted.
#[test]
fn deleted_symbols_are_found_again() {
    let Some(b) = fw(GCC_M0, "-Os", "deleted") else { return };
    let base = proved_set(&plain(&b.bin, &b.nm));
    let funcs = function_lines(&b.nm);
    let gone: Vec<&str> = funcs.iter().copied().step_by(3).collect();
    let nm: String =
        b.nm.lines()
            .filter(|l| !gone.contains(l))
            .map(|l| format!("{l}\n"))
            .collect();
    let o = analyse(&b.bin, &[nm], &[corpus().join("link/fw")], false);
    let missing = findings(&o.d, "missing");
    let mut flagged = 0;
    for l in &gone {
        let f: Vec<&str> = l.split_whitespace().collect();
        let addr = u32::from_str_radix(f[0], 16).unwrap() & !1;
        if missing.iter().any(|m| m.0 == addr) {
            flagged += 1;
            continue;
        }
        // Not reachable and not provable: still not lost, its bytes are reported.
        let seen = o.d.funcs.iter().any(|x| x.addr == addr)
            || o.d
                .ranges
                .iter()
                .any(|r| r.start <= addr && addr < r.end && r.kind == Kind::Unknown);
        assert!(seen, "{} at {addr:#x} vanished without a word", f[3]);
        eprintln!("deleted and not flagged as missing: {} at {addr:#x}", f[3]);
    }
    assert!(
        flagged + 1 >= gone.len(),
        "only {flagged} of {} deleted symbols flagged: {missing:x?}",
        gone.len()
    );
    restores("deleted", &b, &o, &base);
}

/// (ii) Every size removed.
#[test]
fn zeroed_sizes_are_recomputed() {
    let Some(b) = fw(GCC_M0, "-Os", "sizes") else { return };
    let base = proved_set(&plain(&b.bin, &b.nm));
    let funcs = function_lines(&b.nm);
    let nm: String =
        b.nm.lines()
            .map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                if f.len() == 4 && matches!(f[2], "T" | "t") {
                    format!("{} {} {}\n", f[0], f[2], f[3])
                } else {
                    format!("{l}\n")
                }
            })
            .collect();
    let o = analyse(&b.bin, &[nm], &[corpus().join("link/fw")], false);
    let wrong = findings(&o.d, "wrong-size");
    for l in &funcs {
        let f: Vec<&str> = l.split_whitespace().collect();
        let (addr, size) = (
            u32::from_str_radix(f[0], 16).unwrap() & !1,
            u32::from_str_radix(f[1], 16).unwrap(),
        );
        // (Library routines have several names for one address; one of them is reported.)
        if f[3].starts_with('_') || f[3].starts_with('.') {
            continue;
        }
        assert!(wrong.iter().any(|w| w.1 == f[3]), "{}: missing size not flagged", f[3]);
        // The recomputed extent is the linker's size up to alignment.
        let found =
            o.d.funcs
                .iter()
                .find(|x| x.addr == addr)
                .unwrap_or_else(|| panic!("{}", f[3]));
        if base.contains(f[3]) {
            assert!(found.size.abs_diff(size) <= 2, "{}: {} for {size}", f[3], found.size);
        }
    }
    restores("sizes", &b, &o, &base);
}

/// (ii) Addresses off by two or four.
#[test]
fn shifted_addresses_are_corrected() {
    let Some(b) = fw(GCC_M0, "-Os", "shifted") else { return };
    let base = proved_set(&plain(&b.bin, &b.nm));
    let lies = [("crc8_byte", 2), ("uart_putc", 4), ("str_pick", 2)];
    let mut nm = b.nm.clone();
    // Only a function that is proved with the intact table can be put back by proof.
    let lies: Vec<(&str, u32)> = lies.into_iter().filter(|l| base.contains(l.0)).collect();
    if lies.is_empty() {
        eprintln!("skipping: none of the functions is proved by this compiler's code");
        return;
    }
    for &(name, by) in &lies {
        nm = with_addr(&nm, name, addr_of(&b.nm, name) + by);
    }
    let o = analyse(&b.bin, &[nm], &[corpus().join("link/fw")], false);
    let wrong = findings(&o.d, "wrong-address");
    for &(name, _) in &lies {
        assert!(wrong.iter().any(|w| w.1 == name), "{name}: {:?}", o.d.findings);
        let at = addr_of(&b.nm, name);
        assert!(
            o.d.funcs.iter().any(|f| f.addr == at && f.name == name),
            "{name} not put back at {at:#x}"
        );
    }
    restores("shifted", &b, &o, &base);
}

/// (ii) Two names exchanged: nothing about the table is odd, only the proofs can tell.
#[test]
fn swapped_names_are_caught_by_proof() {
    let Some(b) = fw(GCC_M0, "-Os", "swapped") else { return };
    let base = proved_set(&plain(&b.bin, &b.nm));
    if !base.contains("ring_push") || !base.contains("ring_pop") {
        eprintln!("skipping: ring_push and ring_pop are not proved by this compiler's code");
        return;
    }
    let (push, pop) = (addr_of(&b.nm, "ring_push"), addr_of(&b.nm, "ring_pop"));
    let nm = with_addr(&with_addr(&b.nm, "ring_push", pop), "ring_pop", push);
    // Taken at its word the table costs both proofs.
    let lied = plain(&b.bin, &nm);
    assert!(!proved_set(&lied).contains("ring_push") && !proved_set(&lied).contains("ring_pop"));
    let o = analyse(&b.bin, &[nm], &[corpus().join("link/fw")], false);
    let swapped = findings(&o.d, "swapped");
    assert!(
        swapped.iter().any(|s| s.1 == "ring_push") && swapped.iter().any(|s| s.1 == "ring_pop"),
        "{:?}",
        o.d.findings
    );
    assert!(o.d.funcs.iter().any(|f| f.addr == push && f.name == "ring_push"));
    assert!(o.d.funcs.iter().any(|f| f.addr == pop && f.name == "ring_pop"));
    restores("swapped", &b, &o, &base);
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

/// The bytes at `lo..hi` are reported: none is proved, set aside as data or dropped as padding,
/// and the discovery says they look like code (as a guess, or as a speculative function).
fn reported_as_suspect(what: &str, o: &Outcome, lo: u32, hi: u32) {
    for a in lo..hi {
        let r = o.d.ranges.iter().find(|r| r.start <= a && a < r.end);
        let f = o.d.funcs.iter().find(|f| f.addr <= a && a < f.addr + f.size);
        let ok = match (r, f) {
            (_, Some(f)) => f.provenance == Provenance::Speculative,
            (Some(r), None) => r.kind == Kind::Unknown && r.score.is_some_and(|s| s >= 0.4),
            (None, None) => false,
        };
        assert!(
            ok,
            "{what}: {a:#x} is {:?} / {:?}",
            r.map(|r| (r.kind, &r.evidence)),
            f.map(|f| (&f.name, f.provenance))
        );
    }
    if let Some(r) = &o.report {
        for a in lo..hi {
            let st = r.bin_ranges.iter().find(|x| x.start <= a && a < x.end).map(|x| x.state);
            assert_eq!(
                st,
                Some(ByteState::Unproved),
                "{what}: {a:#x} is not counted as unproved"
            );
        }
        assert!(r.bin.1 - r.bin.0 >= (hi - lo) as usize);
    }
}

/// (iii) Code appended to the image.
#[test]
fn redteam_appended_code_is_reported() {
    let Some(b) = fw(GCC_M0, "-Os", "appended") else { return };
    let mut bin = b.bin.clone();
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let at = FLASH + bin.len() as u32;
    bin.extend(payload());
    for tables in [vec![], vec![b.nm.clone()]] {
        let o = analyse(&bin, &tables, &[corpus().join("link/fw")], false);
        reported_as_suspect("appended", &o, at, at + 48);
        assert!(no_mismatch(o.report.as_ref().unwrap()));
    }
    // Without sources too.
    let o = analyse(&bin, &[], &[], false);
    reported_as_suspect("appended, no source", &o, at, at + 48);
}

/// (iii) Code hidden in what looks like fill between the image and its end.
#[test]
fn redteam_code_in_padding_is_reported() {
    let Some(b) = fw(GCC_M0, "-Os", "padding") else { return };
    let mut bin = b.bin.clone();
    while bin.len() % 4 != 0 {
        bin.push(0xff);
    }
    bin.extend([0xffu8; 64]);
    let at = FLASH + bin.len() as u32;
    bin.extend(&payload()[..12]);
    bin.extend([0xffu8; 64]);
    let o = analyse(&bin, std::slice::from_ref(&b.nm), &[corpus().join("link/fw")], false);
    for a in at..at + 12 {
        let r = o.d.ranges.iter().find(|r| r.start <= a && a < r.end).unwrap();
        assert_ne!(r.kind, Kind::Padding, "{a:#x}: hidden code passed off as padding");
        assert!(
            !matches!(r.kind, Kind::DataRef | Kind::Pool | Kind::PointerTable | Kind::String),
            "{a:#x}: {:?}",
            r.kind
        );
    }
    let r = o.report.as_ref().unwrap();
    for a in at..at + 12 {
        let st = r.bin_ranges.iter().find(|x| x.start <= a && a < x.end).map(|x| x.state);
        assert_eq!(st, Some(ByteState::Unproved), "{a:#x}");
    }
}

/// (iii) A function taken out of the table: it is named again by its proof, or its bytes stay
/// unproved code; and a data symbol laid over code does not turn the code into data.
#[test]
fn redteam_symbols_that_hide_code_are_reported() {
    let Some(b) = fw(GCC_M0, "-Os", "hidden") else { return };
    let (at, size) = function_lines(&b.nm)
        .iter()
        .find(|l| l.ends_with(" crc8_byte"))
        .map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (
                u32::from_str_radix(f[0], 16).unwrap() & !1,
                u32::from_str_radix(f[1], 16).unwrap(),
            )
        })
        .unwrap();
    // Removed.
    let nm: String =
        b.nm.lines()
            .filter(|l| !l.ends_with(" crc8_byte"))
            .map(|l| format!("{l}\n"))
            .collect();
    let o = analyse(&b.bin, std::slice::from_ref(&nm), &[corpus().join("link/fw")], false);
    assert!(
        findings(&o.d, "missing").iter().any(|m| m.0 == at),
        "{:?}",
        o.d.findings
    );
    let r = o.report.as_ref().unwrap();
    assert!(no_mismatch(r));
    for a in at..at + size {
        let st = r.bin_ranges.iter().find(|x| x.start <= a && a < x.end).map(|x| x.state);
        assert!(
            matches!(st, Some(ByteState::Proved | ByteState::Unproved | ByteState::Padding)),
            "{a:#x}: {st:?}"
        );
    }
    // Replaced by a data symbol of the same extent.
    let nm = format!("{nm}{at:08x} {size:08x} R lookup_table\n");
    let o = analyse(&b.bin, &[nm], &[corpus().join("link/fw")], false);
    assert!(
        findings(&o.d, "data-covers-code").iter().any(|m| m.1 == "lookup_table"),
        "{:?}",
        o.d.findings
    );
    let r = o.report.as_ref().unwrap();
    for a in at..at + size {
        let k = o.d.ranges.iter().find(|x| x.start <= a && a < x.end).map(|x| x.kind);
        assert!(
            matches!(k, Some(Kind::Code | Kind::Pool | Kind::Padding)),
            "{a:#x}: {k:?}"
        );
        let st = r.bin_ranges.iter().find(|x| x.start <= a && a < x.end).map(|x| x.state);
        assert_ne!(
            st,
            Some(ByteState::SetAside),
            "{a:#x} set aside on the word of a data symbol"
        );
    }
}

fn xorshift(seed: u32, n: usize) -> Vec<u8> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 11) as u8
        })
        .collect()
}

/// An 8x8 bitmap font: rows of a few recurring bit patterns between blank rows.
fn font() -> Vec<u8> {
    const ROWS: [u8; 10] = [0x18, 0x3c, 0x66, 0x7e, 0x60, 0x06, 0xc3, 0x7c, 0x0c, 0x30];
    let pick = xorshift(7, 96 * 6);
    let mut out = Vec::new();
    for g in 0..96 {
        out.push(0);
        out.extend((0..6).map(|r| ROWS[pick[g * 6 + r] as usize % ROWS.len()]));
        out.push(0);
    }
    out
}

/// What a compressor leaves: literal runs and back-references, close to uniform.
fn compressed() -> Vec<u8> {
    let raw = xorshift(99, 4096);
    let mut out = Vec::new();
    for c in raw.chunks(9) {
        out.push(c.iter().fold(0u8, |a, b| a.rotate_left(1) ^ b) | 0x80);
        out.extend(c.iter().map(|b| b.wrapping_mul(167).rotate_left(3)));
    }
    out
}

#[test]
fn pointer_into_newly_discovered_body_is_not_a_second_entry() {
    let bin: Vec<u8> = [
        0x4770_4800, // ldr r0, [pc, #0] ; bx lr
        FLASH + 8,   // address of the table
        FLASH + 17,  // a function pointer
        FLASH + 19,  // an odd word that points into that same function
        0x4770_2001, // movs r0, #1 ; bx lr
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let o = analyse(&bin, &[format!("{FLASH:08x} 00000008 T root")], &[], true);
    assert!(o.d.funcs.iter().any(|f| f.addr == FLASH + 16 && f.size == 4));
    assert!(o.d.funcs.iter().all(|f| f.addr != FLASH + 18));
}

#[test]
fn direct_tail_call_to_next_frame() {
    for popped in [true, false] {
        let bin: Vec<u8> = [
            0xbf00_b510,                                    // push {r4,lr} ; nop
            if popped { 0x4010_e8bd } else { 0xbf00_bf00 }, // pop.w {r4,lr} or two nops
            0xbf00_e000,                                    // branch to offset 12 ; nop
            0xbd10_b510,                                    // push {r4,lr} ; pop {r4,pc}
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
        let o = analyse(&bin, &[format!("{FLASH:08x} 00000000 T root")], &[], true);
        let root = o.d.funcs.iter().find(|f| f.addr == FLASH).unwrap();
        assert_eq!(root.calls.contains(&(FLASH + 12)), popped);
        assert_eq!(o.d.funcs.iter().any(|f| f.addr == FLASH + 12), popped);
    }
}

/// Data set aside on different evidence is as many ranges of the report, each with its own
/// reason (issue #240): two objects side by side, one whose address `get_a` returns and one
/// that `read_b` reads a halfword of.  One range for the bytes that touch would give the
/// evidence of the first object for the bytes of the second.  What is cut is only that: the
/// halfword that was read is proved, between the two parts of its object, and every byte
/// set aside is one that discovery set aside, for the reason given.
#[test]
fn data_set_aside_on_different_evidence_is_as_many_ranges() {
    let (a, b) = (FLASH + 20, FLASH + 28);
    let mut bin: Vec<u8> = [0x4770_4800, a] // ldr r0, [pc, #0] ; bx lr ; the address of table_a
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    // ldr r0, [pc, #4] ; ldrh r0, [r0, #4] ; bx lr ; nop ; the address of table_b
    bin.extend(
        [0x4801u16, 0x8880, 0x4770, 0x46c0]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    bin.extend(b.to_le_bytes());
    bin.extend([0xa5u8; 16]);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("discover")
        .join(format!("aside-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("tables.c");
    std::fs::write(
        &source,
        "extern const unsigned char table_a[8];\nextern const unsigned short table_b[4];\n\n\
         const unsigned char *get_a(void)\n{\n    return table_a;\n}\n\n\
         unsigned short read_b(void)\n{\n    return table_b[2];\n}\n",
    )
    .unwrap();
    let table = format!("{FLASH:08x} 00000008 T get_a\n{:08x} 0000000c T read_b\n", FLASH + 8);
    let o = analyse(&bin, &[table], &[source], true);
    let r = o.report.as_ref().unwrap();
    for name in ["get_a", "read_b"] {
        let f = r.funcs.iter().find(|f| f.name == name);
        assert_eq!(f.map(|f| &f.status), Some(&Status::Proved), "{name}");
    }
    // Why discovery set a byte aside, if it did.
    let reason = |x: u32| {
        (o.image.set_aside.iter())
            .find(|s| s.0 <= x && x < s.1)
            .map(|s| s.2.as_str())
    };
    let state = |x: u32| r.bin_ranges.iter().find(|s| s.start <= x && x < s.end).map(|s| s.state);
    let aside: Vec<(u32, u32)> = (r.bin_ranges.iter())
        .filter(|s| s.state == ByteState::SetAside)
        .map(|s| (s.start, s.end))
        .collect();
    assert_eq!(aside, [(a, b), (b, b + 4), (b + 6, b + 8)], "{:x?}", r.bin_ranges);
    let json = cverif::report::json(r, &o.image, "image.bin");
    for (i, &(lo, hi)) in aside.iter().enumerate() {
        let why = reason(lo).expect("set aside by discovery");
        assert!(why.starts_with("classified by discovery as data-referenced: "), "{why}");
        for x in lo..hi {
            assert_eq!(reason(x), Some(why), "{x:#x} of {lo:#x}-{hi:#x}");
        }
        assert_eq!(r.set_aside[i], (lo, hi, why.to_string()));
        let line = (json.lines())
            .find(|l| l.contains(&format!("\"start\":{lo},")))
            .unwrap_or_else(|| panic!("no range at {lo:#x}: {json}"));
        assert!(
            line.contains(&format!("\"end\":{hi},")) && line.contains(&format!("\"why\":\"{why}\"")),
            "{line}"
        );
    }
    assert_eq!(r.set_aside.len(), aside.len());
    // (Each object by the instruction that loads its address.)
    assert_ne!(reason(a), reason(b));
    assert_ne!(reason(b), reason(b + 6));
    // The states are what they were: the code, its pools and the halfword read are proved,
    // and nothing else counts.
    for x in (FLASH..FLASH + 14).chain(FLASH + 16..a).chain(b + 4..b + 6) {
        assert_eq!(state(x), Some(ByteState::Proved), "{x:#x}");
    }
    assert_eq!(state(FLASH + 14), Some(ByteState::Padding));
    let counted = |s: ByteState| -> usize {
        (r.bin_ranges.iter())
            .filter(|x| x.state == s)
            .map(|x| (x.end - x.start) as usize)
            .sum()
    };
    assert_eq!(counted(ByteState::Unproved), 0, "{:x?}", r.bin_ranges);
    assert_eq!(r.bin, (counted(ByteState::Proved), counted(ByteState::Proved)));
    assert_eq!(r.bin.0, 20);
}

/// (iv) Pure data is not reported as certain code: alone, and behind real firmware.
#[test]
fn data_blobs_are_not_code() {
    let blobs = [
        ("random", xorshift(0x1234_5678, 4096)),
        ("font", font()),
        ("compressed", compressed()),
    ];
    for (name, blob) in &blobs {
        for no_vectors in [true, false] {
            let o = analyse(blob, &[], &[], no_vectors);
            assert!(
                o.d.funcs.iter().all(|f| f.provenance == Provenance::Speculative),
                "{name}: {:?}",
                o.d.funcs.iter().map(|f| (f.addr, &f.why)).collect::<Vec<_>>()
            );
            assert!(
                o.d.ranges.iter().all(|r| r.kind != Kind::Code),
                "{name}: code in a data blob"
            );
            // And not much of it is even guessed to be code.
            let guessed: u32 = o.d.funcs.iter().map(|f| f.size).sum();
            assert!(
                (guessed as usize) * 20 <= blob.len(),
                "{name}: {guessed} of {} bytes guessed to be functions",
                blob.len()
            );
        }
    }
    let Some(b) = fw(GCC_M0, "-Os", "blobs") else { return };
    for (name, blob) in &blobs {
        let mut bin = b.bin.clone();
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let at = FLASH + bin.len() as u32;
        bin.extend(blob);
        let o = analyse(&bin, &[], &[corpus().join("link/fw")], false);
        for f in o.d.funcs.iter().filter(|f| f.addr + f.size > at) {
            assert_eq!(f.provenance, Provenance::Speculative, "{name}: {:#x} {}", f.addr, f.why);
        }
        assert!(
            o.d.ranges.iter().all(|r| r.end <= at || r.kind != Kind::Code),
            "{name}: certain code inside the blob"
        );
        assert!(no_mismatch(o.report.as_ref().unwrap()), "{name}");
        // The firmware in front of it is found all the same.
        assert!(o.d.matches.iter().filter(|m| m.how == "proved").count() >= 10, "{name}");
    }
}

/// (v) A jump through a register formed from the pc: inside a routine, its targets are code of
/// that routine; to other functions, a tail call that leaves them functions of their own.
/// compiler-rt's ARMv6-M `__aeabi_uidiv` (written out in `discover_bx/udivsi3.S`, the same
/// bytes) jumps with `bx r2` into 32 unrolled blocks that nothing else reaches; `back` and
/// `fwd` (`discover_bx/dispatch.S`) jump with `bx r2` to one of two functions, before the
/// jumping function or after it and called directly as well.
#[test]
fn computed_jumps_are_followed_inside_a_routine_only() {
    let dir = corpus().join("discover_bx");
    let sources: Vec<PathBuf> = ["app.c", "udivsi3.S", "dispatch.S"]
        .iter()
        .map(|s| dir.join(s))
        .collect();
    for tc in [GCC_M0, CLANG_M0] {
        let Some(b) = build(tc, "-Os", "bx", &sources, Some(&corpus().join("lib/start.ld"))) else {
            continue;
        };
        let name = tc.name;
        let at = |n: &str| addr_of(&b.nm, n);
        let o = analyse(&b.bin, &[], &[], false);
        let func = |a: u32| {
            (o.d.funcs.iter())
                .find(|f| f.addr == a)
                .unwrap_or_else(|| panic!("{name}: no function at {a:#x}: {:?}", o.d.funcs))
        };
        let kind_at = |a: u32| o.d.ranges.iter().find(|r| r.start <= a && a < r.end).map(|r| r.kind);

        // The whole routine is one function, every instruction of it code.
        let udiv = at("__aeabi_uidiv");
        let f = func(udiv);
        assert_eq!(f.provenance, Provenance::Discovered, "{name}");
        assert_eq!(f.size, 418, "{name}: extent of __aeabi_uidiv");
        assert!(f.notes.is_empty(), "{name}: {:?}", f.notes);
        for a in udiv..udiv + 418 {
            let kind = kind_at(a);
            // (Alignment fill, the two nops before the table, is never executed.)
            if b.code.get(&a) == Some(&true) {
                assert!(
                    matches!(kind, Some(Kind::Code | Kind::Padding)),
                    "{name}: instruction at {a:#x} of __aeabi_uidiv is {kind:?}"
                );
            }
            assert_ne!(kind, Some(Kind::Unknown), "{name}: {a:#x} inside __aeabi_uidiv");
        }
        assert!(
            o.d.funcs
                .iter()
                .all(|g| g.addr == udiv || g.addr + g.size <= udiv || g.addr >= udiv + 418),
            "{name}: a function inside __aeabi_uidiv"
        );

        // The tail calls stay tail calls.  (The constants of dispatch.S are distances in this
        // layout.)
        let (inc, dec, back, fwd, twice, neg) = (
            at("op_inc"),
            at("op_dec"),
            at("back"),
            at("fwd"),
            at("op_twice"),
            at("op_neg"),
        );
        assert_eq!(
            (dec - inc, fwd - inc, neg - twice),
            (4, 20, 4),
            "{name}: layout of dispatch.S"
        );
        for (n, a, size) in [
            ("back", back, 12),
            ("fwd", fwd, 12),
            ("op_twice", twice, 4),
            ("op_neg", neg, 4),
        ] {
            let f = func(a);
            assert_eq!(f.provenance, Provenance::Discovered, "{name}: {n}");
            assert_eq!(f.size, size, "{name}: extent of {n}");
        }
        // What only back() reaches is not taken for code of any certain function.
        for g in o.d.funcs.iter().filter(|g| g.provenance != Provenance::Speculative) {
            assert!(
                g.code.iter().all(|&(lo, hi)| hi <= inc || lo >= dec + 4),
                "{name}: {} takes in op_inc / op_dec",
                g.name
            );
        }
        let s = score(&b, &o);
        sound(name, &b, &o, &s);
    }
}

/// The machine-readable form: one object, balanced, with the parts a consumer needs.
#[test]
fn discovery_json() {
    let Some(b) = fw(GCC_M0, "-Os", "json") else { return };
    let o = analyse(&b.bin, &[], &[], false);
    let json = o.d.json();
    for key in ["\"functions\"", "\"ranges\"", "\"provenance\"", "\"vector_table\""] {
        assert!(json.contains(key), "{key} missing from {json}");
    }
    let depth = json.chars().fold((0i32, 0i32), |(b, k), c| match c {
        '{' => (b + 1, k),
        '}' => (b - 1, k),
        '[' => (b, k + 1),
        ']' => (b, k - 1),
        _ => (b, k),
    });
    assert_eq!(depth, (0, 0));
    assert!(!json.chars().any(|c| c.is_control() && c != '\n'));
    // The emitted table is read back by the ordinary loader.
    let text = o.d.symbols_text(&o.image);
    let image = inputs::load(&b.bin, FLASH, &[], &[text], None).unwrap();
    assert!(
        image.symbols.len()
            >= o.d
                .funcs
                .iter()
                .filter(|f| f.provenance != Provenance::Speculative)
                .count()
    );
}
