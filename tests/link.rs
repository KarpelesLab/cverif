//! Whole-firmware tests: a small multi-file project (`tests/corpus/link/fw`) is compiled with
//! gcc and with clang, linked with a linker script (vector table, `.data` loaded in flash,
//! `.bss`, `--gc-sections`, library code from libgcc), and verified in every form a firmware
//! image comes in: the linked ELF, a raw binary with an `nm` listing, with the link map,
//! Intel HEX and S-records.  Firmware-level mutants (a changed function, vector entry, data
//! initialiser or string, and bytes patched after linking) must be reported for exactly the
//! item they touch.
//!
//! The tests skip themselves when the cross tools are not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;

use cverif::image::Image;
use cverif::inputs;
use cverif::thumb::arch::{Arch, Profile};
use cverif::verify::{Options, Report, Status, verify};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const GCC: &str = "arm-none-eabi-gcc";
const CLANG: &str = "clang";
const FLASH: u32 = 0x0800_0000;
const UNITS: &[&str] = &["app", "crc", "ring", "startup", "uart", "strings"];

fn have(tool: &str) -> bool {
    Command::new(tool)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn have_gnu() -> bool {
    have(GCC) && have("arm-none-eabi-objcopy") && have("arm-none-eabi-nm")
}

fn fw() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/link/fw")
}

#[derive(Clone, Copy)]
struct Toolchain {
    name: &'static str,
    cc: &'static str,
    cpu: &'static str,
    flags: &'static [&'static str],
    /// Extra arguments for the link.
    link: &'static [&'static str],
    /// Value of r9 for images that need one given.
    static_base: Option<u32>,
}

const GCC_M0: Toolchain = Toolchain {
    name: "gcc-m0plus",
    cc: GCC,
    cpu: "cortex-m0plus",
    flags: &[
        "-fomit-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mtune=cortex-m0plus",
        "-mlittle-endian",
        "-mno-unaligned-access",
        "-fno-jump-tables",
    ],
    link: &[],
    static_base: None,
};
const GCC_M3: Toolchain = Toolchain {
    name: "gcc-m3",
    cc: GCC,
    cpu: "cortex-m3",
    flags: &["-mcpu=cortex-m3", "-mthumb"],
    link: &[],
    static_base: None,
};
/// The command line typical firmware for small Cortex-M0+ parts is built with.
const CLANG_M0_ROPI: Toolchain = Toolchain {
    name: "clang-m0plus-ropi",
    cc: CLANG,
    cpu: "cortex-m0plus",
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
    link: &[],
    static_base: None,
};
/// Data addressed through r9.  GNU ld resolves the SB-relative relocations against a static
/// base of zero, which nothing in the image records.  The options are recorded with line
/// tables only: full debug information locates the variables SB-relatively too, relocations
/// GNU ld refuses in `.debug_info`.
const CLANG_M3_RWPI: Toolchain = Toolchain {
    name: "clang-m3-rwpi",
    cc: CLANG,
    cpu: "cortex-m3",
    flags: &[
        "--target=armv7m-none-eabi",
        "-mcpu=cortex-m3",
        "-mthumb",
        "-frwpi",
        "-gline-tables-only",
        "-grecord-command-line",
    ],
    link: &[],
    static_base: Some(0),
};
/// The same, with the relocations kept in the image: the static base is inferred from them.
const CLANG_M3_RWPI_RELOCS: Toolchain = Toolchain {
    name: "clang-m3-rwpi-relocs",
    link: &["-Wl,--emit-relocs"],
    static_base: None,
    ..CLANG_M3_RWPI
};

fn run(cmd: &mut Command) {
    let out = cc_cache::output(cmd).unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
    assert!(
        out.status.success(),
        "{cmd:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn stdout(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
    assert!(out.status.success(), "{cmd:?} failed");
    String::from_utf8(out.stdout).unwrap()
}

/// One built firmware image, in every form.
struct Build {
    dir: PathBuf,
    static_base: Option<u32>,
    /// The core, for images without build attributes (`--cpu`).
    cpu: &'static str,
}

impl Build {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
    fn bytes(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.path(name)).unwrap()
    }
    fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }
    fn nm(&self, format: &[&str]) -> String {
        stdout(Command::new("arm-none-eabi-nm").args(format).arg(self.path("fw.elf")))
    }
}

/// Compile every unit to its own object file and link them.  `tag` keeps the directories of
/// tests that run concurrently apart.
fn build(tc: Toolchain, level: &str, extra: &[&str], tag: &str) -> Build {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("link")
        .join(format!("{}{level}-{tag}", tc.name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut objs = Vec::new();
    for u in UNITS {
        let obj = dir.join(format!("{u}.o"));
        run(Command::new(tc.cc)
            .args(tc.flags)
            .args(["-ffreestanding", "-ffunction-sections", "-fdata-sections", "-c", level])
            .args(extra)
            .arg(fw().join(format!("{u}.c")))
            .arg("-o")
            .arg(&obj));
        objs.push(obj);
    }
    let elf = dir.join("fw.elf");
    run(Command::new(GCC)
        .args([
            "-mthumb",
            &format!("-mcpu={}", tc.cpu),
            "-nostdlib",
            "-Wl,--gc-sections",
        ])
        .arg(format!("-Wl,-Map={}", dir.join("fw.map").display()))
        .arg("-T")
        .arg(fw().join("fw.ld"))
        .args(tc.link)
        .args(extra.iter().filter(|e| e.starts_with("-flto") || e.starts_with("-O")))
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
    Build {
        dir,
        static_base: tc.static_base,
        cpu: tc.cpu,
    }
}

fn check(image: Image) -> Report {
    // Term construction recurses deeply; use a generous stack like the CLI does.
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let files = cverif::c::collect_sources(&fw()).expect("sources");
            let prog = cverif::c::parse_files(&files, &cverif::c::Options::for_image(&image)).expect("parse C");
            let mut opts = {
                let mut built = Options::default();
                // A work budget decides, not the clock: the wall-clock limit per function is
                // only a safety net (the proofs of the division routines linked in honor it
                // too, and take seconds on a slow machine).
                built.work_limit = 30_000;
                built.time_limit = Duration::from_secs(120);
                built
            };
            opts.limits.max_paths = 300;
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn describe(r: &Report) -> String {
    let mut s = String::new();
    for f in &r.funcs {
        s.push_str(&format!(
            "  {:<12} {} {}\n",
            f.status.label(),
            f.name,
            f.status.detail()
        ));
    }
    for d in &r.data_issues {
        s.push_str(&format!("  DATA {d}\n"));
    }
    s
}

fn names(r: &Report, p: fn(&Status) -> bool) -> BTreeSet<String> {
    r.funcs
        .iter()
        .filter(|f| p(&f.status))
        .map(|f| f.name.clone())
        .collect()
}

fn proved(r: &Report) -> BTreeSet<String> {
    names(r, |s| matches!(s, Status::Proved))
}

fn mismatched(r: &Report) -> BTreeSet<String> {
    names(r, |s| matches!(s, Status::Mismatch(_)))
}

/// Functions every build and every input form must prove completely.
const MUST: &[&str] = &[
    "crc8_byte",
    "ring_push",
    "ring_pop",
    "str_ready",
    "str_tail",
    "str_full",
    "str_pick",
    "str_entry",
    "str_value",
    "str_banner",
    "SysTick_Handler",
    "UART_Handler",
];

fn expect_clean(r: &Report, what: &str, must: &[&str]) {
    assert!(
        mismatched(r).is_empty() && r.data_issues.is_empty(),
        "{what}: false difference\n{}",
        describe(r)
    );
    let p = proved(r);
    for m in must {
        assert!(p.contains(*m), "{what}: {m} not proved\n{}", describe(r));
    }
    assert!(
        r.data_checked >= 10,
        "{what}: only {} data objects compared",
        r.data_checked
    );
}

/// Load an image as the CLI does with `--cpu <the build's core>`: the ELF file's build
/// attributes are checked to name that core; the other forms have none.
fn load(b: &Build, file: &str, base: u32, tables: &[String]) -> Image {
    let mut img = load_bare(b, file, base, tables);
    let given = Profile::from_cpu(b.cpu).unwrap();
    if img.profile.arch.is_some() {
        assert_eq!(img.profile.arch, given.arch, "{file}: build attributes");
    } else {
        img.profile = img.profile.declared(Some(b.cpu), None).unwrap();
    }
    img
}

/// Load an image without `--cpu`.
fn load_bare(b: &Build, file: &str, base: u32, tables: &[String]) -> Image {
    inputs::load(&b.bytes(file), base, &[], tables, b.static_base).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// Verify one build in every input form.  `local_statics_in_nm`: the compiler names
/// function-local statics so that a bare symbol listing tells them apart (clang's
/// `function.name`; GCC's `name.N` repeats across files).
fn all_forms(tc: Toolchain, level: &str, local_statics_in_nm: bool) {
    let b = build(tc, level, &[], "forms");
    let what = |form: &str| format!("{}{level} {form}", tc.name);
    let full: Vec<&str> = MUST.iter().copied().chain(["ring_pushed"]).collect();
    let bare: &[&str] = if local_statics_in_nm { &full } else { MUST };

    // The linked ELF: file symbols say which unit each static belongs to.
    let elf = load(&b, "fw.elf", 0, &[]);
    assert!(elf.needs_static_base, "a linked image");
    let r = check(elf);
    expect_clean(&r, &what("elf"), &full);
    assert_eq!(r.data_checked, 15, "{}", what("elf"));

    // Raw binary and a symbol listing, in each of nm's formats.
    let bsd = b.nm(&["-S"]);
    let r = check(load(&b, "fw.bin", FLASH, std::slice::from_ref(&bsd)));
    expect_clean(&r, &what("bin+nm"), bare);
    // Without --cpu, only ARMv6-M code can be followed: Thumb-2 functions are UNSUPPORTED (and
    // say why), never mismatched.
    let r = check(load_bare(&b, "fw.bin", FLASH, std::slice::from_ref(&bsd)));
    if Profile::from_cpu(tc.cpu).unwrap().arch == Some(Arch::V6M) {
        expect_clean(&r, &what("bin+nm, no --cpu"), bare);
    } else {
        assert!(mismatched(&r).is_empty(), "{}: {}", what("no --cpu"), describe(&r));
        assert!(
            r.funcs
                .iter()
                .any(|f| matches!(&f.status, Status::Unsupported(w) if w.contains("--cpu"))),
            "{}: {}",
            what("no --cpu"),
            describe(&r)
        );
    }
    let r = check(load(&b, "fw.srec", 0, &[b.nm(&["-S", "-f", "posix"])]));
    expect_clean(&r, &what("srec+nm(posix)"), bare);
    let r = check(load(&b, "fw.hex", 0, &[b.nm(&["-f", "sysv"])]));
    expect_clean(&r, &what("hex+nm(sysv)"), bare);

    // With the link map every byte has an owner again.
    let map = b.text("fw.map");
    let img = load(&b, "fw.bin", FLASH, &[map.clone(), b.nm(&[])]);
    assert!(img.owners.iter().any(|o| o.1.ends_with("crc.o")));
    let r = check(img);
    expect_clean(&r, &what("bin+map+nm"), &full);
    assert_eq!(r.data_checked, 15, "{}", what("bin+map+nm"));
    let r = check(load(&b, "fw.hex", 0, &[map]));
    // The map alone names statics only through their sections; clang puts a constant table
    // in an anonymous mergeable section, so the function using it cannot be judged.
    let named: Vec<&str> = MUST.iter().copied().filter(|m| *m != "crc8_byte").collect();
    expect_clean(&r, &what("hex+map"), &named);
}

#[test]
fn gcc_m0plus() {
    if !have_gnu() {
        return;
    }
    all_forms(GCC_M0, "-Os", false);
    all_forms(GCC_M0, "-O2", false);
}

#[test]
fn gcc_m3() {
    if !have_gnu() {
        return;
    }
    all_forms(GCC_M3, "-Os", false);
    all_forms(GCC_M3, "-O2", false);
}

#[test]
fn clang_m0plus_ropi() {
    if !have_gnu() || !have(CLANG) {
        return;
    }
    all_forms(CLANG_M0_ROPI, "-Os", true);
    all_forms(CLANG_M0_ROPI, "-O2", true);
}

#[test]
fn clang_m3_rwpi() {
    if !have_gnu() || !have(CLANG) {
        return;
    }
    all_forms(CLANG_M3_RWPI, "-Os", true);
    all_forms(CLANG_M3_RWPI, "-O2", true);
}

/// The static base of an RWPI image is not guessed: it is given, inferred from retained
/// relocations, or its absence is an error.
#[test]
fn rwpi_static_base() {
    if !have_gnu() || !have(CLANG) {
        return;
    }
    let b = build(CLANG_M3_RWPI, "-Os", &[], "sb");
    let Err(e) = inputs::load(&b.bytes("fw.elf"), 0, &[], &[], None) else {
        panic!("an RWPI image loaded without a static base")
    };
    assert!(e.contains("--static-base"), "{e}");

    let b = build(CLANG_M3_RWPI_RELOCS, "-Os", &[], "sb");
    let img = load(&b, "fw.elf", 0, &[]);
    assert_eq!(img.static_base, Some(0));
    let full: Vec<&str> = MUST.iter().copied().chain(["ring_pushed"]).collect();
    expect_clean(&check(img), "clang-m3-rwpi --emit-relocs", &full);

    // A wrong static base moves every object: nothing that touches data may still pass.
    let b = build(CLANG_M3_RWPI, "-Os", &[], "sbwrong");
    let img = inputs::load(&b.bytes("fw.elf"), 0, &[], &[], Some(0x100)).unwrap();
    let r = check(img);
    let p = proved(&r);
    for f in ["ring_pushed", "SysTick_Handler", "UART_Handler"] {
        assert!(!p.contains(f), "{f} proved with a wrong static base\n{}", describe(&r));
    }
}

/// Link-time optimisation: symbols lose their file, functions are inlined across units and
/// renamed.  Whatever is still identifiable is proved, and nothing is reported as different.
#[test]
fn gcc_lto() {
    if !have_gnu() {
        return;
    }
    for (tc, level) in [(GCC_M0, "-Os"), (GCC_M3, "-O2")] {
        let b = build(tc, level, &["-flto"], "lto");
        let r = check(load(&b, "fw.elf", 0, &[]));
        let what = format!("{}{level} -flto", tc.name);
        assert!(
            mismatched(&r).is_empty() && r.data_issues.is_empty(),
            "{what}: false difference\n{}",
            describe(&r)
        );
        let p = proved(&r);
        for m in MUST.iter().filter(|m| m.starts_with("str_")) {
            assert!(p.contains(*m), "{what}: {m} not proved\n{}", describe(&r));
        }
    }
}

/// Binary coverage is broken down by object file, and library code without source counts
/// as unverified unless it is proved by its code.
#[test]
fn per_object_coverage() {
    if !have_gnu() {
        return;
    }
    let b = build(GCC_M0, "-Os", &[], "cov");
    for tables in [vec![], vec![b.text("fw.map")]] {
        let img = load(&b, "fw.elf", 0, &tables);
        let r = check(load(&b, "fw.elf", 0, &tables));
        let cov = cverif::report::object_coverage(&r, &img);
        let of = |stem: &str| {
            cov.iter()
                .find(|c| c.0.contains(stem))
                .unwrap_or_else(|| panic!("no entry for {stem} in {cov:?}"))
        };
        let crc = of("crc.");
        assert!(crc.1 > 0 && crc.1 <= crc.2, "{cov:?}");
        // (The division routine is proved by its code, every byte of it; `__aeabi_idiv0`,
        // which only a division by zero calls, is no part of it and is not verified.)
        let lib = of("divsi3");
        assert!(lib.1 == lib.2 && lib.2 > 100, "{cov:?}");
        let zero = of("dvmd");
        assert!(zero.1 < zero.2, "{cov:?}");
        assert_eq!(cov.iter().map(|c| c.2).sum::<usize>(), r.bin.1, "{cov:?}");
    }
}

/// Source-level mutants: the binary is built with `-DMUTANT=n`, the source is verified
/// without.  `(mutant, mismatching function, differing object)`.
const MUTANTS: &[(u32, &str, &str)] = &[
    (1, "crc8_byte", ""),
    (2, "", "g_vectors"),
    (3, "", "g_level"),
    (4, "str_ready", ""),
    (5, "", "entries"),
];

fn expect_only(r: &Report, what: &str, func: &str, object: &str) {
    let want: BTreeSet<String> = [func].iter().filter(|f| !f.is_empty()).map(|f| f.to_string()).collect();
    assert_eq!(mismatched(r), want, "{what}\n{}", describe(r));
    if object.is_empty() {
        assert!(r.data_issues.is_empty(), "{what}\n{}", describe(r));
    } else {
        assert!(
            !r.data_issues.is_empty() && r.data_issues.iter().all(|d| d.starts_with(&format!("{object}:"))),
            "{what}\n{}",
            describe(r)
        );
    }
    // Everything the mutation does not touch is still proved.
    let p = proved(r);
    for m in MUST.iter().filter(|m| **m != func) {
        assert!(p.contains(*m), "{what}: {m} no longer proved\n{}", describe(r));
    }
}

fn mutants(tc: Toolchain, level: &str) {
    for &(n, func, object) in MUTANTS {
        let b = build(tc, level, &[&format!("-DMUTANT={n}")], &format!("m{n}"));
        let what = format!("{}{level} mutant {n}", tc.name);
        let r = check(load(&b, "fw.elf", 0, &[]));
        expect_only(&r, &format!("{what} elf"), func, object);
        let r = check(load(&b, "fw.bin", FLASH, &[b.text("fw.map"), b.nm(&["-S"])]));
        expect_only(&r, &format!("{what} bin+map+nm"), func, object);
        let r = check(load(&b, "fw.hex", 0, &[b.nm(&["-S"])]));
        expect_only(&r, &format!("{what} hex+nm"), func, object);
    }
}

#[test]
fn gcc_mutants() {
    if !have_gnu() {
        return;
    }
    mutants(GCC_M0, "-Os");
}

#[test]
fn clang_mutants() {
    if !have_gnu() || !have(CLANG) {
        return;
    }
    mutants(CLANG_M3_RWPI, "-O2");
}

/// Address of a symbol in an `nm` listing.
fn sym(nm: &str, name: &str) -> u32 {
    nm.lines()
        .find(|l| l.split_whitespace().last() == Some(name))
        .and_then(|l| u32::from_str_radix(l.split_whitespace().next()?, 16).ok())
        .unwrap_or_else(|| panic!("no symbol {name}"))
}

/// Bytes changed after linking, in the raw binary.
#[test]
fn patched_images() {
    if !have_gnu() {
        return;
    }
    let b = build(GCC_M0, "-Os", &[], "patch");
    let nm = b.nm(&["-S"]);
    let tables = [b.text("fw.map"), nm.clone()];
    let orig = b.bytes("fw.bin");
    let verify_patched =
        |bin: &[u8], tables: &[String]| check(inputs::load(bin, FLASH, &[], tables, None).expect("load"));
    let off = |name: &str| (sym(&nm, name) - FLASH) as usize;

    // An immediate operand: the first `lsrs rd, rm, #imm` of crc8_byte shifts one bit further.
    let mut bin = orig.clone();
    let at = (off("crc8_byte")..off("crc8_byte") + 28)
        .step_by(2)
        .find(|&i| bin[i + 1] & 0xf8 == 0x08)
        .expect("a shift in crc8_byte");
    bin[at] ^= 0x40;
    for t in [&tables[..], &tables[1..]] {
        expect_only(&verify_patched(&bin, t), "patched shift amount", "crc8_byte", "");
    }

    // Two vector table entries exchanged.
    let mut bin = orig.clone();
    let v = off("g_vectors");
    let (a, c) = (bin[v + 16..v + 20].to_vec(), bin[v + 20..v + 24].to_vec());
    assert_ne!(a, c);
    bin[v + 16..v + 20].copy_from_slice(&c);
    bin[v + 20..v + 24].copy_from_slice(&a);
    for t in [&tables[..], &tables[1..]] {
        expect_only(&verify_patched(&bin, t), "swapped vectors", "", "g_vectors");
    }

    // The initial value of a variable, in the copy of .data that startup code loads from flash.
    let mut bin = orig.clone();
    let lma = sym(&nm, "_sidata") + (sym(&nm, "g_level") - sym(&nm, "_sdata")) - FLASH;
    assert_eq!(bin[lma as usize], 3);
    bin[lma as usize] = 5;
    for t in [&tables[..], &tables[1..]] {
        expect_only(&verify_patched(&bin, t), "patched .data initialiser", "", "g_level");
    }

    // One character of a string literal: the function returning it and the table pointing to it.
    let mut bin = orig.clone();
    let at = bin
        .windows(12)
        .position(|w| w == b"hello world\0")
        .expect("the literal");
    assert!(bin[at + 1..].windows(12).all(|w| w != b"hello world\0"));
    bin[at] = b'j';
    for t in [&tables[..], &tables[1..]] {
        expect_only(&verify_patched(&bin, t), "patched string", "str_full", "g_words");
    }

    // The unpatched image, through the same path.
    expect_clean(&verify_patched(&orig, &tables), "unpatched", MUST);
}

/// Memory given as several files, and a symbol table without sizes or Thumb bits.
#[test]
fn split_images() {
    if !have_gnu() {
        return;
    }
    let b = build(GCC_M3, "-Os", &[], "split");
    let bin = b.bytes("fw.bin");
    let cut = 0x100;
    let mut img = inputs::load(
        &bin[..cut],
        FLASH,
        &[(bin[cut..].to_vec(), FLASH + cut as u32)],
        &[b.nm(&["-S"])],
        None,
    )
    .expect("load");
    img.profile = Profile::from_cpu(b.cpu).unwrap();
    expect_clean(&check(img), "two --load pieces", MUST);

    // No sizes: extents come from the next symbol.
    let mut img = inputs::load(&bin, FLASH, &[], &[b.nm(&[])], None).expect("load");
    img.profile = Profile::from_cpu(b.cpu).unwrap();
    let r = check(img);
    assert!(
        mismatched(&r).is_empty() && r.data_issues.is_empty(),
        "nm without sizes: false difference\n{}",
        describe(&r)
    );
    let p = proved(&r);
    for m in ["crc8_byte", "ring_push", "ring_pop", "SysTick_Handler", "UART_Handler"] {
        assert!(p.contains(m), "nm without sizes: {m} not proved\n{}", describe(&r));
    }

    // Overlapping pieces are refused.
    assert!(inputs::load(&bin, FLASH, &[(bin.clone(), FLASH + 4)], &[b.nm(&[])], None).is_err());
    // A raw image without any symbol table is refused.
    assert!(inputs::load(&bin, FLASH, &[], &[], None).is_err());
}
