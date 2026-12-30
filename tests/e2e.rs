//! End-to-end tests: compile the C corpus with arm-none-eabi-gcc at every optimisation
//! level and check that cverif proves each binary equivalent to its source — and that
//! deliberately different binaries ("mutants") are rejected.
//!
//! The tests skip themselves when the cross compiler is not installed.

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
use std::time::Duration;

const LEVELS: &[&str] = &["-O0", "-O1", "-O2", "-O3", "-Os", "-Og"];
const GCC: &str = "arm-none-eabi-gcc";

fn have_gcc() -> bool {
    Command::new(GCC)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("e2e");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn compile(src: &Path, level: &str, extra: &[&str]) -> PathBuf {
    compile_for(src, "cortex-m3", level, extra)
}

fn compile_for(src: &Path, cpu: &str, level: &str, extra: &[&str]) -> PathBuf {
    let stem = src.file_stem().unwrap().to_string_lossy();
    let tag: String = extra
        .iter()
        .flat_map(|e| e.chars())
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let obj = tmp(&format!("{stem}-{cpu}{level}{tag}.o"));
    let out = cc_cache::output(
        Command::new(GCC)
            .args(["-mthumb", &format!("-mcpu={cpu}"), "-ffreestanding", "-c", level])
            .args(extra)
            .arg(src)
            .arg("-o")
            .arg(&obj),
    )
    .expect("run gcc");
    assert!(
        out.status.success(),
        "gcc failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    obj
}

fn check(image: Image, src: &Path) -> Report {
    let src = src.to_path_buf();
    // Term construction recurses deeply; use a generous stack like the CLI does.
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).expect("parse C");
            // A work budget, not a time limit: the outcome must not depend on how fast or how
            // loaded the machine is.  The largest proof in the corpus needs about a third of it.
            let opts = {
                let mut built = Options::default();
                built.work_limit = 30_000;
                built.time_limit = Duration::from_secs(900);
                built
            };
            // (The results of the library routines linked in, see `support/minilib.rs`, are what
            // the results that rest on them name, in `modulo`.)
            let mut r = verify(&prog, &image, &opts);
            r.funcs.retain(|f| f.library.is_none());
            r
        })
        .unwrap()
        .join()
        .unwrap()
}

fn check_obj(obj: &Path, src: &Path) -> Report {
    check(Image::from_elf(&minilib::read(obj)).expect("load ELF"), src)
}

/// A result that rests on a run-time routine nothing proves (64-bit multiplication and
/// division, soft-float arithmetic and conversions): not PROVED, and it says so.
fn on_unproved_routine(f: &cverif::verify::FuncReport) -> bool {
    matches!(&f.status, Status::Inconclusive(m) if m.starts_with("rests on what the run-time routine"))
}

/// The functions of cfeatures.c that compute with a bit-field of 33 to 63 bits.  GCC
/// computes with one in a type of its width, which is not modelled (#268): a unit GCC
/// built is refused, and says so.  clang computes in the declared type: PROVED.
const WIDE_FIELDS: &[&str] = &["bf_wide", "bf_const", "lay2_get"];

fn on_wide_field_of_gcc(f: &cverif::verify::FuncReport) -> bool {
    WIDE_FIELDS.contains(&f.name.as_str())
        && matches!(&f.status, Status::Unsupported(m)
            if m.starts_with("arithmetic on a bit-field of ")
                && m.contains("GCC computes in a type of that width (not modelled)"))
}

fn describe(r: &Report) -> String {
    let mut s = String::new();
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

/// Every function must be proved, except those listed in `bounded`, which contain loops whose
/// trip count depends on the input and may therefore be proved only up to the exploration bound.
fn expect_equivalent(file: &str, bounded: &[&str]) {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let src = corpus(file);
    for level in LEVELS {
        let r = check_obj(&compile(&src, level, &[]), &src);
        assert!(!r.funcs.is_empty(), "{file} {level}: nothing verified");
        for f in &r.funcs {
            let ok = match &f.status {
                Status::Proved => true,
                Status::Inconclusive(_) => on_unproved_routine(f),
                Status::Bounded(_) => bounded.contains(&f.name.as_str()),
                Status::Unsupported(_) => on_wide_field_of_gcc(f),
                _ => false,
            };
            assert!(ok, "{file} {level}: unexpected results\n{}", describe(&r));
        }
        assert!(r.data_issues.is_empty(), "{file} {level}:\n{}", describe(&r));
        assert!(r.score() > 50.0, "{file} {level}: score {}", r.score());
        eprintln!(
            "{file} {level}: {} functions, source {:.1}%, binary {:.1}%, score {:.1}",
            r.funcs.len(),
            100.0 * r.src_coverage(),
            100.0 * r.bin_coverage(),
            r.score()
        );
    }
}

#[test]
fn arith() {
    expect_equivalent("arith.c", &[]);
}

#[test]
fn control() {
    expect_equivalent("control.c", &["sum_n", "gcd"]);
}

#[test]
fn memory() {
    expect_equivalent("memory.c", &[]);
}

#[test]
fn calls() {
    expect_equivalent("calls.c", &["fact"]);
}

#[test]
fn unmodified_mutant_source_is_proved() {
    expect_equivalent("mutants.c", &[]);
}

/// Each mutant differs from the source in one function; cverif must report exactly that.
#[test]
fn mutants_are_rejected() {
    if !have_gcc() {
        return;
    }
    let src = corpus("mutants.c");
    let mutants = [
        (1, "m_add"),
        (2, "m_cmp"),
        (3, "m_const"),
        (4, "m_loop"),
        (5, "m_store"),
        (6, "m_call"),
        (7, "m_backdoor"),
        (8, "m_table"),
        (9, "m_order"),
        (10, "m_shift"),
    ];
    for level in LEVELS {
        for (n, func) in mutants {
            let obj = compile(&src, level, &[&format!("-DMUTANT={n}")]);
            let r = check_obj(&obj, &src);
            assert!(
                r.has_mismatch(),
                "mutant {n} ({func}) at {level} was not detected\n{}",
                describe(&r)
            );
            assert_eq!(r.score(), 0.0);
            for f in &r.funcs {
                if f.name == func {
                    // The table mutant may be caught as a data difference, as a function difference, or both.
                    let data = n == 8 && !r.data_issues.is_empty();
                    assert!(
                        matches!(f.status, Status::Mismatch(_)) || data,
                        "mutant {n} at {level}: {func} is {:?}\n{}",
                        f.status,
                        describe(&r)
                    );
                } else {
                    assert!(
                        f.status == Status::Proved || on_unproved_routine(f),
                        "mutant {n} at {level}: {} should be unaffected\n{}",
                        f.name,
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// The same code as a raw binary plus an `nm`-style symbol table, and as a linked executable.
#[test]
fn raw_binary_and_linked_elf() {
    if !have_gcc() {
        return;
    }
    let src = corpus("arith.c");
    let obj = compile(&src, "-O2", &[]);
    let elf = tmp("arith-linked.elf");
    let st = Command::new(GCC)
        .args([
            "-mthumb",
            "-mcpu=cortex-m3",
            "-nostdlib",
            "-Wl,-Ttext=0x08000000",
            "-Wl,-e,add",
            "-o",
        ])
        .arg(&elf)
        .arg(&obj)
        .output()
        .expect("link");
    assert!(
        st.status.success(),
        "link failed: {}",
        String::from_utf8_lossy(&st.stderr)
    );
    let r = check_obj(&elf, &src);
    assert!(
        r.funcs
            .iter()
            .all(|f| f.status == Status::Proved || on_unproved_routine(f))
            && r.funcs.len() >= 50,
        "linked ELF:\n{}",
        describe(&r)
    );

    let bin = tmp("arith.bin");
    let st = Command::new("arm-none-eabi-objcopy")
        .args(["-O", "binary", "-j", ".text"])
        .arg(&elf)
        .arg(&bin)
        .status()
        .expect("objcopy");
    assert!(st.success());
    let nm = Command::new("arm-none-eabi-nm")
        .arg("-S")
        .arg(&elf)
        .output()
        .expect("nm");
    assert!(nm.status.success());
    let symtab = String::from_utf8_lossy(&nm.stdout).into_owned();
    let mut image = Image::from_raw(&std::fs::read(&bin).unwrap(), 0x0800_0000, &symtab).expect("load raw");
    // A raw binary records no core: `--cpu cortex-m3`.
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
    let r = check(image, &src);
    assert!(
        r.funcs
            .iter()
            .all(|f| f.status == Status::Proved || on_unproved_routine(f))
            && r.funcs.len() >= 50,
        "raw binary:\n{}",
        describe(&r)
    );
    assert!(r.bin_coverage() > 0.9, "raw binary coverage {}", r.bin_coverage());
}

#[test]
fn cfeatures() {
    expect_equivalent("cfeatures.c", &["vol_putc"]);
}

/// Mutants of `file`: `(n, function)` — building with `-DMUTANT=n` must make exactly `function`
/// fail (or, when `data` lists `n`, an initialised object differ).
fn expect_mutants(file: &str, mutants: &[(u32, &str)], data: &[u32]) {
    if !have_gcc() {
        return;
    }
    let src = corpus(file);
    for level in LEVELS {
        for &(n, func) in mutants {
            let obj = compile(&src, level, &[&format!("-DMUTANT={n}")]);
            let r = check_obj(&obj, &src);
            assert!(
                r.has_mismatch(),
                "{file} mutant {n} ({func}) at {level} was not detected\n{}",
                describe(&r)
            );
            for f in &r.funcs {
                if f.name == func {
                    let as_data = data.contains(&n) && !r.data_issues.is_empty();
                    assert!(
                        matches!(f.status, Status::Mismatch(_)) || as_data,
                        "{file} mutant {n} at {level}: {func} is {:?}\n{}",
                        f.status,
                        describe(&r)
                    );
                } else {
                    assert!(
                        f.status == Status::Proved || on_unproved_routine(f),
                        "{file} mutant {n} at {level}: {} should be unaffected\n{}",
                        f.name,
                        describe(&r)
                    );
                }
            }
        }
    }
}

#[test]
fn unmodified_cfeature_mutant_source_is_proved() {
    expect_equivalent("mutants_c.c", &[]);
}

#[test]
fn cfeature_mutants_are_rejected() {
    expect_mutants(
        "mutants_c.c",
        &[
            (1, "mc_fp_table"),
            (2, "mc_fp_target"),
            (3, "mc_fp_args"),
            (4, "mc_sv_ret"),
            (5, "mc_sv_stack"),
            (6, "mc_sv_big"),
            (7, "mc_bf_set"),
            (8, "mc_bf_signed"),
            (9, "mc_range"),
            (10, "mc_vol_twice"),
            (11, "mc_vol_dup"),
            (12, "mc_vol_order"),
            (13, "mc_vol_value"),
            (14, "mc_bf_global"),
            (15, "mc_vol_extra"),
        ],
        &[1, 14],
    );
}

// ----- other CPUs, external calls -------------------------------------------------------------

/// Like `expect_equivalent`, for another CPU.
fn expect_equivalent_on(cpu: &str, file: &str, bounded: &[&str]) {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let src = corpus(file);
    for level in LEVELS {
        let r = check_obj(&compile_for(&src, cpu, level, &[]), &src);
        assert!(!r.funcs.is_empty(), "{file} {cpu} {level}: nothing verified");
        for f in &r.funcs {
            let ok = match &f.status {
                Status::Proved => true,
                Status::Inconclusive(_) => on_unproved_routine(f),
                Status::Bounded(_) => bounded.contains(&f.name.as_str()),
                _ => false,
            };
            assert!(ok, "{file} {cpu} {level}: unexpected results\n{}", describe(&r));
        }
        assert!(r.data_issues.is_empty(), "{file} {cpu} {level}:\n{}", describe(&r));
        assert!(r.score() > 50.0, "{file} {cpu} {level}: score {}", r.score());
    }
}

/// Every mutant must be reported as a mismatch in exactly the function it changes.
fn expect_mutants_rejected(cpu: &str, file: &str, levels: &[&str], mutants: &[(u32, &str)]) {
    if !have_gcc() {
        return;
    }
    let src = corpus(file);
    for level in levels {
        for &(n, func) in mutants {
            let obj = compile_for(&src, cpu, level, &[&format!("-DMUTANT={n}")]);
            let r = check_obj(&obj, &src);
            let ctx = format!("{file} mutant {n} ({func}) on {cpu} at {level}");
            assert!(r.has_mismatch(), "{ctx} was not detected\n{}", describe(&r));
            for f in &r.funcs {
                if f.name == func {
                    let data = !r.data_issues.is_empty();
                    assert!(matches!(f.status, Status::Mismatch(_)) || data, "{ctx}: {:?}", f.status);
                } else {
                    assert!(
                        f.status == Status::Proved || on_unproved_routine(f),
                        "{ctx}: {} should be unaffected",
                        f.name
                    );
                }
            }
        }
    }
}

const MUTANTS: &[(u32, &str)] = &[
    (1, "m_add"),
    (2, "m_cmp"),
    (3, "m_const"),
    (4, "m_loop"),
    (5, "m_store"),
    (6, "m_call"),
    (7, "m_backdoor"),
    (8, "m_table"),
    (9, "m_order"),
    (10, "m_shift"),
];

const CALL_MUTANTS: &[(u32, &str)] = &[
    (1, "x_out"),
    (2, "x_which"),
    (3, "x_buf"),
    (4, "x_nested"),
    (5, "x_div64"),
    (6, "x_str"),
    (7, "x_stackarg"),
    (8, "x_strlen"),
    (9, "x_shift64"),
    (10, "x_stale_store"),
];

/// Thumb-1 only: no IT blocks, no wide instructions, library calls for division and switches.
#[test]
fn cortex_m0() {
    expect_equivalent_on("cortex-m0", "arith.c", &[]);
    expect_equivalent_on("cortex-m0", "memory.c", &[]);
    expect_equivalent_on("cortex-m0", "calls.c", &["fact"]);
    expect_equivalent_on("cortex-m0", "mutants.c", &[]);
}

#[test]
fn cortex_m0_control() {
    expect_equivalent_on("cortex-m0", "control.c", &["sum_n", "gcd"]);
}

#[test]
fn cortex_m0_mutants() {
    expect_mutants_rejected("cortex-m0", "mutants.c", &["-O1", "-Os"], MUTANTS);
}

#[test]
fn cortex_m4() {
    expect_equivalent_on("cortex-m4", "arith.c", &[]);
    expect_equivalent_on("cortex-m4", "memory.c", &[]);
    expect_equivalent_on("cortex-m4", "calls.c", &["fact"]);
    expect_equivalent_on("cortex-m4", "mutants.c", &[]);
}

#[test]
fn cortex_m4_control() {
    expect_equivalent_on("cortex-m4", "control.c", &["sum_n", "gcd"]);
}

#[test]
fn cortex_m4_mutants() {
    expect_mutants_rejected("cortex-m4", "mutants.c", &["-O2"], MUTANTS);
}

/// Out-parameters and buffers on the stack, runtime helpers, argument passing, string literals.
#[test]
fn extcalls() {
    expect_equivalent("extcalls.c", &[]);
}

#[test]
fn extcalls_other_cpus() {
    expect_equivalent_on("cortex-m0", "extcalls.c", &[]);
    expect_equivalent_on("cortex-m4", "extcalls.c", &[]);
}

#[test]
fn unmodified_call_mutant_source_is_proved() {
    expect_equivalent("mutants_x.c", &[]);
    expect_equivalent_on("cortex-m0", "mutants_x.c", &[]);
}

#[test]
fn call_mutants_are_rejected() {
    expect_mutants_rejected("cortex-m3", "mutants_x.c", LEVELS, CALL_MUTANTS);
    expect_mutants_rejected("cortex-m0", "mutants_x.c", &["-O1", "-Os"], CALL_MUTANTS);
}

// ----- size-optimised Cortex-M0+ firmware profile, clang and gcc --------------------------------

const CLANG: &str = "clang";

/// The command line typical firmware for small Cortex-M0+ parts is built with (clang).
const CLANG_FIRMWARE: &[&str] = &[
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
];

/// The closest gcc equivalent (gcc has no `-fropi` or `-momit-leaf-frame-pointer` for ARM).
const GCC_FIRMWARE: &[&str] = &[
    "-fomit-frame-pointer",
    "-mcpu=cortex-m0plus",
    "-mthumb",
    "-mtune=cortex-m0plus",
    "-mlittle-endian",
    "-mno-unaligned-access",
    "-fno-jump-tables",
];

#[derive(Clone, Copy)]
struct Toolchain {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const CLANG_FW: Toolchain = Toolchain {
    name: "clang-m0plus-ropi",
    cc: CLANG,
    flags: CLANG_FIRMWARE,
};
const GCC_FW: Toolchain = Toolchain {
    name: "gcc-m0plus",
    cc: GCC,
    flags: GCC_FIRMWARE,
};
/// Cortex-M3 with read-write position independence: data is addressed through r9.
const CLANG_M3_RWPI: Toolchain = Toolchain {
    name: "clang-m3-rwpi",
    cc: CLANG,
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb", "-frwpi"],
};
/// ARMv8-M Mainline without the DSP extension, software floating point, RWPI.
const CLANG_M35P_RWPI: Toolchain = Toolchain {
    name: "clang-m35p-rwpi",
    cc: CLANG,
    flags: &[
        "--target=armv8m.main-none-eabi",
        "-mcpu=cortex-m35p+nodsp",
        "-mthumb",
        "-msoft-float",
        "-frwpi",
    ],
};
const GCC_M35P: Toolchain = Toolchain {
    name: "gcc-m35p",
    cc: GCC,
    flags: &["-mcpu=cortex-m35p+nodsp", "-mthumb", "-msoft-float"],
};

/// The whole range of optimisation levels.
const ALL_LEVELS: &[&str] = &["-Oz", "-Os", "-O0", "-O1", "-O2", "-O3"];

impl Toolchain {
    fn try_compile(&self, src: &Path, level: &str, extra: &[&str]) -> Result<PathBuf, String> {
        let stem = src.file_stem().unwrap().to_string_lossy();
        let tag: String = extra
            .iter()
            .flat_map(|e| e.chars())
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let obj = tmp(&format!("{stem}-{}{level}{tag}.o", self.name));
        let out = cc_cache::output(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-ffreestanding", "-c", level, "-I"])
                .arg(corpus("include"))
                .args(extra)
                .arg(src)
                .arg("-o")
                .arg(&obj),
        )
        .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(obj)
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    fn compile(&self, src: &Path, level: &str, extra: &[&str]) -> PathBuf {
        self.try_compile(src, level, extra)
            .unwrap_or_else(|e| panic!("{} failed: {e}", self.cc))
    }

    /// Is the compiler installed and able to generate code for this target?
    fn available(&self) -> bool {
        toolchain::available(self.cc, self.flags, self.name)
    }

    fn expect_equivalent(&self, levels: &[&str], file: &str, bounded: &[&str]) {
        if !self.available() {
            return;
        }
        let src = corpus(file);
        for level in levels {
            let r = check_obj(&self.compile(&src, level, &[]), &src);
            let ctx = format!("{file} {} {level}", self.name);
            assert!(!r.funcs.is_empty(), "{ctx}: nothing verified");
            for f in &r.funcs {
                let ok = match &f.status {
                    Status::Proved => true,
                    Status::Inconclusive(_) => on_unproved_routine(f),
                    Status::Bounded(_) => bounded.contains(&f.name.as_str()),
                    Status::Unsupported(_) => on_wide_field_of_gcc(f),
                    _ => false,
                };
                assert!(ok, "{ctx}: unexpected results\n{}", describe(&r));
            }
            assert!(r.data_issues.is_empty(), "{ctx}:\n{}", describe(&r));
            assert!(r.score() > 50.0, "{ctx}: score {}", r.score());
        }
    }

    fn expect_rejected(&self, levels: &[&str], file: &str, mutants: &[(u32, &str)]) {
        if !self.available() {
            return;
        }
        let src = corpus(file);
        for level in levels {
            for &(n, func) in mutants {
                let r = check_obj(&self.compile(&src, level, &[&format!("-DMUTANT={n}")]), &src);
                let ctx = format!("{file} mutant {n} ({func}) with {} at {level}", self.name);
                assert!(r.has_mismatch(), "{ctx} was not detected\n{}", describe(&r));
                assert_eq!(r.score(), 0.0, "{ctx}");
                for f in &r.funcs {
                    if f.name == func {
                        let data = !r.data_issues.is_empty();
                        assert!(matches!(f.status, Status::Mismatch(_)) || data, "{ctx}: {:?}", f.status);
                    } else {
                        assert!(
                            f.status == Status::Proved || on_unproved_routine(f),
                            "{ctx}: {} should be unaffected",
                            f.name
                        );
                    }
                }
            }
        }
    }
}

const CFEATURE_MUTANTS: &[(u32, &str)] = &[
    (1, "mc_fp_table"),
    (2, "mc_fp_target"),
    (3, "mc_fp_args"),
    (4, "mc_sv_ret"),
    (5, "mc_sv_stack"),
    (6, "mc_sv_big"),
    (7, "mc_bf_set"),
    (8, "mc_bf_signed"),
    (9, "mc_range"),
    (10, "mc_vol_twice"),
    (11, "mc_vol_dup"),
    (12, "mc_vol_order"),
    (13, "mc_vol_value"),
    (14, "mc_bf_global"),
    (15, "mc_vol_extra"),
];

/// Every corpus file with the firmware command line.
fn firmware_equivalent(tc: Toolchain, levels: &[&str]) {
    tc.expect_equivalent(levels, "arith.c", &[]);
    tc.expect_equivalent(levels, "control.c", &["sum_n", "gcd"]);
    tc.expect_equivalent(levels, "memory.c", &[]);
    tc.expect_equivalent(levels, "calls.c", &["fact"]);
    tc.expect_equivalent(levels, "cfeatures.c", &["vol_putc"]);
    tc.expect_equivalent(levels, "extcalls.c", &[]);
    tc.expect_equivalent(levels, "mutants.c", &[]);
    tc.expect_equivalent(levels, "mutants_c.c", &[]);
    tc.expect_equivalent(levels, "mutants_x.c", &[]);
}

fn firmware_rejected(tc: Toolchain, levels: &[&str]) {
    tc.expect_rejected(levels, "mutants.c", MUTANTS);
    tc.expect_rejected(levels, "mutants_c.c", CFEATURE_MUTANTS);
    tc.expect_rejected(levels, "mutants_x.c", CALL_MUTANTS);
}

#[test]
fn clang_m0plus_ropi_all_levels() {
    firmware_equivalent(CLANG_FW, ALL_LEVELS);
}

#[test]
fn clang_m0plus_ropi_mutants_are_rejected() {
    firmware_rejected(CLANG_FW, &["-Os", "-Oz"]);
}

#[test]
fn clang_m3_rwpi_all_levels() {
    firmware_equivalent(CLANG_M3_RWPI, ALL_LEVELS);
}

#[test]
fn clang_m3_rwpi_mutants_are_rejected() {
    firmware_rejected(CLANG_M3_RWPI, &["-Os", "-Oz"]);
}

#[test]
fn clang_m35p_rwpi_all_levels() {
    firmware_equivalent(CLANG_M35P_RWPI, ALL_LEVELS);
}

#[test]
fn clang_m35p_rwpi_mutants_are_rejected() {
    firmware_rejected(CLANG_M35P_RWPI, &["-Os", "-O2"]);
}

#[test]
fn gcc_m0plus_all_levels() {
    firmware_equivalent(GCC_FW, ALL_LEVELS);
}

#[test]
fn gcc_m0plus_mutants_are_rejected() {
    firmware_rejected(GCC_FW, &["-Os", "-Oz"]);
}

#[test]
fn gcc_m35p_all_levels() {
    firmware_equivalent(GCC_M35P, ALL_LEVELS);
}

#[test]
fn gcc_m35p_mutants_are_rejected() {
    firmware_rejected(GCC_M35P, &["-Os"]);
}

// ----- coverage output --------------------------------------------------------------------------

#[test]
fn coverage_of_an_aligned_byte_branch_table() {
    use cverif::verify::ByteState;

    const BASE: u32 = 0x0800_0000;
    let source = "unsigned f(unsigned n, unsigned x) {
        switch (n) {
        case 0: return x + 1;
        case 1: return x + 2;
        case 2: return x + 3;
        default: return x;
        }
    }";
    for (last_byte, marked, expected) in [
        (0, true, ByteState::Padding),
        (1, true, ByteState::Unproved),
        (0, false, ByteState::Unproved),
    ] {
        let words: [u16; 14] = [
            0x2802, 0xd809, // cmp r0, #2; bhi default
            0xe8df, 0xf000, // tbb [pc, r0]
            0x0402, 0x0006, // three entries followed by one alignment byte
            0x1c48, 0x4770, // adds r0, r1, #1; bx lr
            0x1c88, 0x4770, // adds r0, r1, #2; bx lr
            0x1cc8, 0x4770, // adds r0, r1, #3; bx lr
            0x4608, 0x4770, // default: mov r0, r1; bx lr
        ];
        let mut binary: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        binary[11] = last_byte;
        let mut image = Image::from_raw(&binary, BASE, "08000000 0000001c T f\n").unwrap();
        image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
        image.data_ranges = vec![(BASE + 8, BASE + 12)];
        if marked {
            image.data_ranges.push((BASE + 11, BASE + 12));
        }
        let prog = cverif::c::parse_text("table.c", source, &cverif::c::Options::for_image(&image)).unwrap();
        let report = verify(&prog, &image, &Options::default());
        assert_eq!(report.funcs[0].status, Status::Proved);
        let last = report
            .bin_ranges
            .iter()
            .find(|r| r.start <= BASE + 11 && BASE + 11 < r.end)
            .unwrap();
        assert_eq!(last.state, expected);
        assert_eq!(report.bin.0, binary.len() - 1);
    }
}

/// A load into pc can have a unique target but several possible addresses.
/// Three words dispatch to the same code. The fourth has the same contents
/// but the bounds check excludes it, so it must stay uncovered.
#[test]
fn coverage_of_absolute_table_with_shared_targets() {
    use cverif::verify::ByteState;

    const BASE: u32 = 0x10000;
    // The data marker can include the alignment halfword before the table.
    for (start, mutant) in [(12, false), (10, false), (12, true)] {
        let second = if mutant { 0x001d } else { 0x0021 };
        let words = [
            0x2802, 0xd80b, // cmp r0, #2; bhi default
            0xa301, 0xf853, 0xf020, // adr r3, table; ldr.w pc, [r3, r0, lsl #2]
            0xbf00, // alignment
            0x0021, 1, second, 1, 0x0021, 1, 0x0021, 1, // table
            0x2000, 0x4770, // default: movs r0, #0; bx lr
            0x2007, 0x4770, // movs r0, #7; bx lr
        ];
        let bytes: Vec<u8> = words.into_iter().flat_map(u16::to_le_bytes).collect();
        let mut image = Image::from_raw(&bytes, BASE, "00010000 T f").unwrap();
        image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
        image.data_ranges.push((BASE + start, BASE + 28));
        let src = "unsigned f(unsigned x) { if (x > 2) return 0; return 7; }";
        let prog = cverif::c::parse_text("table.c", src, &cverif::c::Options::for_image(&image)).unwrap();
        let report = verify(&prog, &image, &Options::default());
        let status = &report.funcs[0].status;
        if mutant {
            assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
            continue;
        }
        assert_eq!(*status, Status::Proved);
        for off in 12..28 {
            let byte = BASE + off;
            let at = report
                .bin_ranges
                .iter()
                .find(|r| r.start <= byte && byte < r.end)
                .unwrap();
            let expected = if off < 24 {
                ByteState::Proved
            } else {
                ByteState::Unproved
            };
            assert_eq!(at.state, expected, "table byte at {byte:#x}");
        }
    }
}

/// The LCOV, drcov and JSON outputs agree with the report they are made from.
#[test]
fn coverage_outputs() {
    use cverif::verify::ByteState;
    if !have_gcc() {
        return;
    }
    let src = corpus("mutants.c");
    let obj = compile(&src, "-O2", &["-DMUTANT=7"]);
    let image = Image::from_elf(&minilib::read(&obj)).unwrap();
    let r = check_obj(&obj, &src);
    assert!(r.has_mismatch());

    // Ranges tile the code without gaps or overlaps, and add up to the reported totals.
    assert!(
        r.bin_ranges
            .windows(2)
            .all(|w| w[0].end <= w[1].start && w[0].start < w[0].end)
    );
    let count = |s: ByteState| {
        r.bin_ranges
            .iter()
            .filter(|b| b.state == s)
            .map(|b| (b.end - b.start) as usize)
            .sum::<usize>()
    };
    assert_eq!(count(ByteState::Proved), r.bin.0);
    assert_eq!(count(ByteState::Proved) + count(ByteState::Unproved), r.bin.1);
    assert_eq!(r.src_points.iter().filter(|p| p.proved).count(), r.src.0);
    assert_eq!(r.src_points.len(), r.src.1);
    // The altered function is not covered on either side.
    let bad = r.funcs.iter().find(|f| f.name == "m_backdoor").unwrap();
    assert!(
        r.bin_ranges
            .iter()
            .any(|b| b.state == ByteState::Unproved && b.start <= bad.addr && bad.addr < b.end)
    );
    assert!(r.src_points.iter().any(|p| p.func == "m_backdoor" && !p.proved));

    let lcov = cverif::report::lcov(&r);
    assert!(lcov.contains("SF:") && lcov.trim_end().ends_with("end_of_record"));
    assert!(lcov.contains("FNDA:0,m_backdoor") && lcov.contains("FNDA:1,m_add"));
    let da: Vec<&str> = lcov.lines().filter(|l| l.starts_with("DA:")).collect();
    let hit = da.iter().filter(|l| l.ends_with(",1")).count();
    assert!(lcov.contains(&format!("LF:{}", da.len())) && lcov.contains(&format!("LH:{hit}")));
    assert!(hit > 0 && hit < da.len());

    let drcov = cverif::report::drcov(&r, &image, "mutants.o");
    let marker = b"bbs\n";
    let at = drcov.windows(marker.len()).position(|w| w == marker).unwrap() + marker.len();
    let header = String::from_utf8(drcov[..at].to_vec()).unwrap();
    assert!(header.starts_with("DRCOV VERSION: 2\n"));
    let blocks: Vec<(u32, u16)> = drcov[at..]
        .chunks(8)
        .map(|c| {
            (
                u32::from_le_bytes(c[..4].try_into().unwrap()),
                u16::from_le_bytes(c[4..6].try_into().unwrap()),
            )
        })
        .collect();
    assert!(header.contains(&format!("BB Table: {} bbs", blocks.len())));
    assert_eq!(blocks.iter().map(|b| b.1 as usize).sum::<usize>(), r.bin.0);

    let json = cverif::report::json(&r, &image, "mutants.o");
    assert!(json.contains("\"verdict\": \"mismatch\"") && json.contains("\"status\":\"mismatch\""));
    assert!(json.contains("\"state\":\"unproved\"") && json.contains("\"symbol\":\"m_backdoor\""));
    // Balanced and free of raw control characters (a full parser is not available without dependencies).
    let depth = json.chars().fold((0i32, 0i32), |(b, k), c| match c {
        '{' => (b + 1, k),
        '}' => (b - 1, k),
        '[' => (b, k + 1),
        ']' => (b, k - 1),
        _ => (b, k),
    });
    assert_eq!(depth, (0, 0));
}

// ----- volatile bit-fields, variadic function definitions ------------------------------------

const GCC_M3: Toolchain = Toolchain {
    name: "gcc-m3",
    cc: GCC,
    flags: &["-mthumb", "-mcpu=cortex-m3"],
};
const GCC_M0: Toolchain = Toolchain {
    name: "gcc-m0",
    cc: GCC,
    flags: &["-mthumb", "-mcpu=cortex-m0"],
};
const CLANG_M3: Toolchain = Toolchain {
    name: "clang-m3",
    cc: CLANG,
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb"],
};
const CLANG_M0: Toolchain = Toolchain {
    name: "clang-m0",
    cc: CLANG,
    flags: &["--target=armv6m-none-eabi", "-mcpu=cortex-m0", "-mthumb"],
};

/// A mutant `(n, function, callers)`: building with `-DMUTANT=n` must make `function` a
/// mismatch; `callers` call it and may fail with it.
type CallerMutant = (u32, &'static str, &'static [&'static str]);

/// Every other function must stay proved (or bounded, if listed in `bounded`).
fn expect_mutants_with_callers(tc: Toolchain, levels: &[&str], file: &str, mutants: &[CallerMutant], bounded: &[&str]) {
    if !tc.available() {
        return;
    }
    let src = corpus(file);
    for level in levels {
        for &(n, func, callers) in mutants {
            let r = check_obj(&tc.compile(&src, level, &[&format!("-DMUTANT={n}")]), &src);
            let ctx = format!("{file} mutant {n} ({func}) with {} at {level}", tc.name);
            for f in &r.funcs {
                let name = f.name.as_str();
                let ok = if name == func {
                    matches!(f.status, Status::Mismatch(_))
                } else {
                    f.status == Status::Proved
                        || on_unproved_routine(f)
                        || callers.contains(&name)
                        || (bounded.contains(&name) && matches!(f.status, Status::Bounded(_)))
                };
                assert!(ok, "{ctx}: {name} is {}\n{}", f.status.label(), describe(&r));
            }
        }
    }
}

const VB_BOUNDED: &[&str] = &["vb_wait_mode"];
const VB_MUTANTS: &[CallerMutant] = &[
    (1, "vb_width", &[]),
    (2, "vb_wr_mode", &[]),
    (3, "vb_inc_mode", &[]),
    (4, "vb_two_fields", &[]),
    (5, "vb_rd_level", &[]),
    (6, "vb_poll_write", &[]),
    (7, "vb_ptr_mode", &[]),
];
const VA_MUTANTS: &[CallerMutant] = &[
    (1, "va_min", &[]),
    (2, "va_sum_ll", &["va_call_ll"]),
    (3, "va_w8", &["va_call_w8"]),
    (4, "va_odd", &["va_call_odd"]),
    (5, "va_level", &["va_call_log", "va_call_log_odd"]),
    (6, "va_copy_twice", &[]),
];

#[test]
fn volatile_bitfields() {
    for tc in [GCC_M3, GCC_M0] {
        tc.expect_equivalent(LEVELS, "mutants_vb.c", VB_BOUNDED);
    }
    for tc in [CLANG_M3, CLANG_M0, CLANG_FW, CLANG_M3_RWPI] {
        tc.expect_equivalent(ALL_LEVELS, "mutants_vb.c", VB_BOUNDED);
    }
}

#[test]
fn volatile_bitfield_mutants_are_rejected() {
    expect_mutants_with_callers(GCC_M3, LEVELS, "mutants_vb.c", VB_MUTANTS, VB_BOUNDED);
    expect_mutants_with_callers(GCC_M0, &["-O0", "-Os"], "mutants_vb.c", VB_MUTANTS, VB_BOUNDED);
    expect_mutants_with_callers(CLANG_M3, &["-O0", "-O2", "-Oz"], "mutants_vb.c", VB_MUTANTS, VB_BOUNDED);
}

#[test]
fn variadic_definitions() {
    for tc in [GCC_M3, GCC_M0] {
        tc.expect_equivalent(LEVELS, "mutants_va.c", &[]);
    }
    for tc in [CLANG_M3, CLANG_M0, CLANG_FW, CLANG_M3_RWPI] {
        tc.expect_equivalent(ALL_LEVELS, "mutants_va.c", &[]);
    }
}

#[test]
fn variadic_mutants_are_rejected() {
    expect_mutants_with_callers(GCC_M3, LEVELS, "mutants_va.c", VA_MUTANTS, &[]);
    expect_mutants_with_callers(GCC_M0, &["-O0", "-Os"], "mutants_va.c", VA_MUTANTS, &[]);
    expect_mutants_with_callers(CLANG_M3, &["-O0", "-O2", "-Oz"], "mutants_va.c", VA_MUTANTS, &[]);
}

/// The edges of the AAPCS volatile bit-field rule (see `tests/corpus/vbf_abi.c`), and what the
/// compilers do there.
#[test]
fn volatile_bitfield_abi() {
    // (toolchain, extra flags, levels, whether a write of a field that fills its container
    // reads the container first, as the ABI requires)
    let cases: &[(Toolchain, &[&str], &[&str], bool)] = &[
        // GCC never reads before writing a field that fills its container.
        (GCC_M3, &[], &["-O0", "-O2", "-Os"], false),
        (GCC_M0, &[], &["-O0", "-Os"], false),
        // Neither does Clang by default; -faapcs-bitfield-load makes it follow the ABI.
        (CLANG_M3, &[], &["-O0", "-O2", "-Oz"], false),
        (CLANG_M3, &["-faapcs-bitfield-load"], &["-O0", "-O2", "-Oz"], true),
        (CLANG_M0, &["-faapcs-bitfield-load"], &["-O0", "-Os"], true),
    ];
    let src = corpus("vbf_abi.c");
    for &(tc, extra, levels, reads_full) in cases {
        if !tc.available() {
            continue;
        }
        for level in levels {
            let r = check_obj(&tc.compile(&src, level, extra), &src);
            let ctx = format!("vbf_abi.c with {} {extra:?} at {level}", tc.name);
            assert!(!r.funcs.is_empty(), "{ctx}: nothing verified");
            for f in &r.funcs {
                let name = f.name.as_str();
                let ok = match name.split('_').next() {
                    Some("vf") => f.status == Status::Proved,
                    Some("vw") if reads_full => f.status == Status::Proved,
                    Some("vw") => matches!(f.status, Status::Mismatch(_)),
                    Some("vu") => matches!(f.status, Status::Unsupported(_)),
                    _ => false,
                };
                assert!(ok, "{ctx}: {name} is {}\n{}", f.status.label(), describe(&r));
            }
        }
    }
}

/// `-fno-strict-volatile-bitfields` lets GCC access volatile bit-fields with other widths than
/// their containers.  The binary does not record the option and the AAPCS requires the
/// container width, so such accesses are mismatches.
#[test]
fn volatile_bitfields_not_strict() {
    if !GCC_M3.available() {
        return;
    }
    let src = corpus("vbf_abi.c");
    let r = check_obj(&GCC_M3.compile(&src, "-O2", &["-fno-strict-volatile-bitfields"]), &src);
    let status = |n: &str| &r.funcs.iter().find(|f| f.name == n).unwrap().status;
    // Byte containers read as a word and written as a halfword, a halfword read as a word.
    for n in ["vf_rd_b8", "vf_wr_b8", "vf_wr_c8", "vf_rd_h16"] {
        assert!(matches!(status(n), Status::Mismatch(_)), "{n}: {:?}", status(n));
    }
    assert_eq!(status("vf_wr_mode"), &Status::Proved);
}
