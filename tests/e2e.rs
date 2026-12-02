//! End-to-end tests: compile the C corpus with arm-none-eabi-gcc at every optimisation
//! level and check that cverif proves each binary equivalent to its source — and that
//! deliberately different binaries ("mutants") are rejected.
//!
//! The tests skip themselves when the cross compiler is not installed.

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
    let out = Command::new(GCC)
        .args(["-mthumb", &format!("-mcpu={cpu}"), "-ffreestanding", "-c", level])
        .args(extra)
        .arg(src)
        .arg("-o")
        .arg(&obj)
        .output()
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
        .stack_size(256 << 20)
        .spawn(move || {
            let prog = cverif::c::parse_files(&[src], &Default::default()).expect("parse C");
            let opts = Options {
                time_limit: Duration::from_secs(4),
                ..Default::default()
            };
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn check_obj(obj: &Path, src: &Path) -> Report {
    check(Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF"), src)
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
                Status::Bounded(_) => bounded.contains(&f.name.as_str()),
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
                    assert_eq!(
                        f.status,
                        Status::Proved,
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
        r.funcs.iter().all(|f| f.status == Status::Proved) && r.funcs.len() >= 50,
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
    let image = Image::from_raw(&std::fs::read(&bin).unwrap(), 0x0800_0000, &symtab).expect("load raw");
    let r = check(image, &src);
    assert!(
        r.funcs.iter().all(|f| f.status == Status::Proved) && r.funcs.len() >= 50,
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
                    assert_eq!(
                        f.status,
                        Status::Proved,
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
                    assert_eq!(f.status, Status::Proved, "{ctx}: {} should be unaffected", f.name);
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
