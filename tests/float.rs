//! Floating point, end to end: the float corpora compiled for software floating point and for
//! the floating-point units of Cortex-M4 (FPv4-SP), Cortex-M7 (FPv5 with double precision) and
//! Cortex-M33 (FPv5-SP), with the hard-float and the soft-float calling conventions, by gcc and
//! clang at every optimisation level must be proved; `-ffast-math` and contracted
//! (fused multiply-add) builds and the floating-point mutants must not be.
//!
//! The tests skip themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const GCC: &str = "arm-none-eabi-gcc";
const CLANG: &str = "clang";
const ALL_LEVELS: &[&str] = &["-Oz", "-Os", "-O0", "-O1", "-O2", "-O3"];

#[derive(Clone, Copy)]
struct Toolchain {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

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
const GCC_M35P: Toolchain = Toolchain {
    name: "gcc-m35p",
    cc: GCC,
    flags: &["-mcpu=cortex-m35p+nodsp", "-mthumb", "-msoft-float"],
};
// Builds for a floating-point unit use `-ffp-contract=off`: a source `a * b + c` is two
// roundings (gcc fuses by default, clang within an expression).
const GCC_M4F: Toolchain = Toolchain {
    name: "gcc-m4f-hard",
    cc: GCC,
    flags: &[
        "-mthumb",
        "-mcpu=cortex-m4",
        "-mfloat-abi=hard",
        "-mfpu=fpv4-sp-d16",
        "-ffp-contract=off",
    ],
};
const GCC_M4F_SOFTFP: Toolchain = Toolchain {
    name: "gcc-m4f-softfp",
    cc: GCC,
    flags: &[
        "-mthumb",
        "-mcpu=cortex-m4",
        "-mfloat-abi=softfp",
        "-mfpu=fpv4-sp-d16",
        "-ffp-contract=off",
    ],
};
const GCC_M7: Toolchain = Toolchain {
    name: "gcc-m7-hard",
    cc: GCC,
    flags: &[
        "-mthumb",
        "-mcpu=cortex-m7",
        "-mfloat-abi=hard",
        "-mfpu=fpv5-d16",
        "-ffp-contract=off",
    ],
};
const GCC_M7_SOFTFP: Toolchain = Toolchain {
    name: "gcc-m7-softfp",
    cc: GCC,
    flags: &[
        "-mthumb",
        "-mcpu=cortex-m7",
        "-mfloat-abi=softfp",
        "-mfpu=fpv5-d16",
        "-ffp-contract=off",
    ],
};
const GCC_M33: Toolchain = Toolchain {
    name: "gcc-m33-hard",
    cc: GCC,
    flags: &[
        "-mthumb",
        "-mcpu=cortex-m33",
        "-mfloat-abi=hard",
        "-mfpu=fpv5-sp-d16",
        "-ffp-contract=off",
    ],
};
const CLANG_M4F: Toolchain = Toolchain {
    name: "clang-m4f-hard",
    cc: CLANG,
    flags: &[
        "--target=armv7em-none-eabi",
        "-mthumb",
        "-mcpu=cortex-m4",
        "-mfloat-abi=hard",
        "-mfpu=fpv4-sp-d16",
        "-ffp-contract=off",
    ],
};
const CLANG_M7: Toolchain = Toolchain {
    name: "clang-m7-hard",
    cc: CLANG,
    flags: &[
        "--target=armv7em-none-eabi",
        "-mthumb",
        "-mcpu=cortex-m7",
        "-mfloat-abi=hard",
        "-mfpu=fpv5-d16",
        "-ffp-contract=off",
    ],
};
const CLANG_M33: Toolchain = Toolchain {
    name: "clang-m33-hard",
    cc: CLANG,
    flags: &[
        "--target=armv8m.main-none-eabi",
        "-mthumb",
        "-mcpu=cortex-m33",
        "-mfloat-abi=hard",
        "-mfpu=fpv5-sp-d16",
        "-ffp-contract=off",
    ],
};
const CLANG_M0PLUS_ROPI: Toolchain = Toolchain {
    name: "clang-m0plus-ropi",
    cc: CLANG,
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
};
const CLANG_M3_RWPI: Toolchain = Toolchain {
    name: "clang-m3-rwpi",
    cc: CLANG,
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb", "-frwpi"],
};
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

/// (mutant number, the one function it changes)
const MUTANTS: &[(u32, &str)] = &[
    (1, "mf_lt"),
    (2, "mf_ulp"),
    (3, "mf_prec"),
    (4, "mf_sub"),
    (5, "mf_div"),
    (6, "mf_round"),
    (7, "mf_assoc"),
    (8, "mf_nan"),
    (9, "mf_conv"),
    (10, "mf_table"),
    (11, "mf_zero"),
    (12, "mf_mul_zero"),
    (13, "mf_double_const"),
    (14, "mf_call"),
    (15, "mf_recip"),
    (16, "mf_negsub"),
];

/// Loops of `hardfp.c` with an input-dependent trip count, which clang unrolls at `-O2` and `-O3`.
const UNROLLED: &[&str] = &["sum_bytes_n", "power_n", "decay_n"];

/// Hard-float mutants (`mutants_hf.c`): (mutant number, the one function it changes)
const HF_MUTANTS: &[(u32, &str)] = &[
    (1, "mh_fused"),
    (2, "mh_unfused"),
    (3, "mh_fms"),
    (4, "mh_conv"),
    (5, "mh_round"),
    (6, "mh_floor"),
    (7, "mh_swap_div"),
    (8, "mh_swap_fma"),
    (9, "mh_swap_call"),
    (10, "mh_single"),
    (11, "mh_double"),
    (12, "mh_call_prec"),
    (13, "mh_max"),
    (14, "mh_select"),
    (15, "mh_sqrt"),
    (16, "mh_keep"),
    (17, "mh_minmax"),
    (18, "mh_fixed"),
    (19, "mh_loop"),
    (20, "mh_nan_lost"),
    (21, "mh_nan_made"),
];

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("float");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn check_obj(obj: &Path, src: &Path) -> Report {
    check_obj_with(obj, src, false)
}

/// `check_obj` with or without the `no-snan` assumption.
fn check_obj_with(obj: &Path, src: &Path, no_snan: bool) -> Report {
    let image = Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF");
    let src = src.to_path_buf();
    // Term construction recurses deeply; use a generous stack like the CLI does.
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let prog = cverif::c::parse_files(&[src], &Default::default()).expect("parse C");
            let opts = {
                let mut built = Options::default();
                built.time_limit = Duration::from_secs(10);
                built.no_snan = no_snan;
                built
            };
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap()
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
        let ok = self.try_compile(&corpus("float.c"), "-Os", &["-DCVERIF_PROBE"]).is_ok();
        if !ok {
            eprintln!("skipping: {} cannot build for {}", self.cc, self.name);
        }
        ok
    }

    /// Every function of the float corpus is proved, at every level.
    fn expect_proved(&self) {
        self.expect_proved_in("float.c", 100);
    }

    /// Every function of `file` (more than `min` of them) is proved, at every level.
    fn expect_proved_in(&self, file: &str, min: usize) {
        if !self.available() {
            return;
        }
        let src = corpus(file);
        for level in ALL_LEVELS {
            let r = check_obj(&self.compile(&src, level, &[]), &src);
            let ctx = format!("{file} {} {level}", self.name);
            assert!(r.funcs.len() > min, "{ctx}: only {} functions verified", r.funcs.len());
            // Loops that clang unrolls with a remainder loop are explored to a bound (see the
            // README); nothing else may be less than proved.
            let unrolled = |f: &cverif::verify::FuncReport| {
                matches!(f.status, Status::Bounded(_)) && self.cc == CLANG && UNROLLED.contains(&f.name.as_str())
            };
            assert!(
                r.funcs.iter().all(|f| f.status == Status::Proved || unrolled(f)),
                "{ctx}: unexpected results\n{}",
                describe(&r)
            );
            assert!(r.data_issues.is_empty(), "{ctx}:\n{}", describe(&r));
        }
    }

    /// Every mutant is reported as a mismatch (never merely left unproved), in the function it
    /// changes and nowhere else.
    fn expect_mutants_rejected(&self) {
        self.expect_mutants_rejected_in("mutants_f.c", MUTANTS, ALL_LEVELS);
    }

    fn expect_mutants_rejected_in(&self, file: &str, mutants: &[(u32, &str)], levels: &[&str]) {
        if !self.available() {
            return;
        }
        let src = corpus(file);
        for level in levels {
            let r = check_obj(&self.compile(&src, level, &[]), &src);
            assert!(
                r.funcs.iter().all(|f| f.status == Status::Proved) && r.data_issues.is_empty(),
                "{file} {} {level}: the original is not proved\n{}",
                self.name,
                describe(&r)
            );
            for &(n, func) in mutants {
                let r = check_obj(&self.compile(&src, level, &[&format!("-DMUTANT={n}")]), &src);
                let ctx = format!("{file} mutant {n} ({func}) with {} at {level}", self.name);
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

    /// With `-ffast-math` the compiler assumes there are no NaNs or signed zeros and replaces
    /// division by multiplication with a rounded reciprocal: the code no longer implements the
    /// source, and the affected functions must not be proved.
    fn expect_fast_math_rejected(&self) {
        if !self.available() {
            return;
        }
        let src = corpus("float.c");
        for level in ["-O2", "-Os"] {
            let r = check_obj(&self.compile(&src, level, &["-ffast-math"]), &src);
            let ctx = format!("float.c {} {level} -ffast-math", self.name);
            for name in ["f_isnan", "f_tenth", "f_not_lt", "f_abs", "f_ordered"] {
                let f = r.funcs.iter().find(|f| f.name == name).unwrap();
                assert!(
                    matches!(f.status, Status::Mismatch(_)),
                    "{ctx}: {name} is {:?}",
                    f.status
                );
            }
            // Code that fast-math leaves alone is still proved.
            for name in ["f_add", "d_mul", "f_lt", "i_to_f", "d_to_i", "f_bits", "call_mixed"] {
                let f = r.funcs.iter().find(|f| f.name == name).unwrap();
                assert_eq!(f.status, Status::Proved, "{ctx}: {name}");
            }
        }
    }
}

#[test]
fn float_gcc_m3() {
    GCC_M3.expect_proved();
}

#[test]
fn float_gcc_m0() {
    GCC_M0.expect_proved();
}

#[test]
fn float_gcc_m35p() {
    GCC_M35P.expect_proved();
}

#[test]
fn float_clang_m0plus_ropi() {
    CLANG_M0PLUS_ROPI.expect_proved();
}

#[test]
fn float_clang_m3_rwpi() {
    CLANG_M3_RWPI.expect_proved();
}

#[test]
fn float_clang_m35p_rwpi() {
    CLANG_M35P_RWPI.expect_proved();
}

#[test]
fn float_mutants_are_rejected_gcc() {
    for t in [GCC_M3, GCC_M0, GCC_M35P] {
        t.expect_mutants_rejected();
    }
}

#[test]
fn float_mutants_are_rejected_clang() {
    for t in [CLANG_M0PLUS_ROPI, CLANG_M3_RWPI, CLANG_M35P_RWPI] {
        t.expect_mutants_rejected();
    }
}

#[test]
fn fast_math_is_not_proved() {
    GCC_M3.expect_fast_math_rejected();
    CLANG_M3_RWPI.expect_fast_math_rejected();
}

/// Every function of the float corpora is proved for the floating-point units, with the
/// hard-float and with the soft-float calling convention.
#[test]
fn float_gcc_m4f_hard() {
    GCC_M4F.expect_proved();
    GCC_M4F.expect_proved_in("hardfp.c", 90);
}

#[test]
fn float_gcc_m4f_softfp() {
    GCC_M4F_SOFTFP.expect_proved();
    GCC_M4F_SOFTFP.expect_proved_in("hardfp.c", 90);
}

#[test]
fn float_gcc_m7_hard() {
    GCC_M7.expect_proved();
    GCC_M7.expect_proved_in("hardfp.c", 90);
}

#[test]
fn float_gcc_m7_softfp() {
    GCC_M7_SOFTFP.expect_proved();
    GCC_M7_SOFTFP.expect_proved_in("hardfp.c", 90);
}

#[test]
fn float_gcc_m33_hard() {
    GCC_M33.expect_proved();
    GCC_M33.expect_proved_in("hardfp.c", 90);
}

#[test]
fn float_clang_m4f_hard() {
    CLANG_M4F.expect_proved();
    CLANG_M4F.expect_proved_in("hardfp.c", 90);
}

#[test]
fn float_clang_m7_hard() {
    CLANG_M7.expect_proved();
    CLANG_M7.expect_proved_in("hardfp.c", 90);
}

#[test]
fn float_clang_m33_hard() {
    CLANG_M33.expect_proved();
    CLANG_M33.expect_proved_in("hardfp.c", 90);
}

/// The hard-float corpus built without a floating-point unit: the `<math.h>` functions are
/// library calls, modelled as the same operations.
#[test]
fn hardfp_corpus_soft_float() {
    GCC_M3.expect_proved_in("hardfp.c", 90);
    CLANG_M3_RWPI.expect_proved_in("hardfp.c", 90);
}

/// Fused against separately rounded multiply-adds, wrong rounding of conversions, swapped
/// operands, single against double precision: rejected on every floating-point unit.
#[test]
fn hard_float_mutants_are_rejected_gcc() {
    for t in [GCC_M4F, GCC_M7, GCC_M33] {
        t.expect_mutants_rejected_in("mutants_hf.c", HF_MUTANTS, ALL_LEVELS);
    }
    GCC_M7_SOFTFP.expect_mutants_rejected_in("mutants_hf.c", HF_MUTANTS, &["-O0", "-O2"]);
    GCC_M4F.expect_mutants_rejected_in("mutants_f.c", MUTANTS, &["-O0", "-O2", "-Os"]);
}

#[test]
fn hard_float_mutants_are_rejected_clang() {
    for t in [CLANG_M4F, CLANG_M7, CLANG_M33] {
        t.expect_mutants_rejected_in("mutants_hf.c", HF_MUTANTS, &["-O0", "-O1", "-Os", "-Oz"]);
    }
    CLANG_M7.expect_mutants_rejected_in("mutants_f.c", MUTANTS, &["-O1", "-Oz"]);
}

/// The compilers' default contraction of `a * b + c` into a fused multiply-add changes the
/// result: such builds are not proved.
#[test]
fn contraction_is_not_proved() {
    let src = corpus("float.c");
    for (t, flag) in [(GCC_M4F, "-ffp-contract=fast"), (CLANG_M7, "-ffp-contract=on")] {
        if !t.available() {
            continue;
        }
        let r = check_obj(&t.compile(&src, "-O2", &[flag]), &src);
        for name in ["lerp", "vec_len2", "f_cross", "pid_step"] {
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(
                matches!(f.status, Status::Mismatch(_)),
                "{} {flag}: {name} is {:?}",
                t.name,
                f.status
            );
        }
        let f = r.funcs.iter().find(|f| f.name == "f_add").unwrap();
        assert_eq!(f.status, Status::Proved, "{} {flag}: f_add", t.name);
    }
}

#[test]
fn fast_math_is_not_proved_hard_float() {
    GCC_M4F.expect_fast_math_rejected();
}

/// Which NaN an operation returns is left open: where the compiler applied `x * 1 = x`,
/// `x + (-0) = x` or moved a sign out of a product on a path where the source could not (its
/// operand was not a constant there), or ordered the operands of a commutative operation
/// differently, the two sides hold different NaNs for a NaN input.  That is no mismatch, for
/// results, stores, arguments and volatile writes, with either calling convention.
#[test]
fn which_nan_is_left_open() {
    let src = corpus("nan.c");
    for t in [GCC_M4F, GCC_M3, CLANG_M7] {
        if !t.available() {
            continue;
        }
        for level in ["-O0", "-O2"] {
            let r = check_obj(&t.compile(&src, level, &[]), &src);
            let ctx = format!("nan.c {} {level}", t.name);
            assert!(r.funcs.len() >= 11, "{ctx}: {} functions", r.funcs.len());
            for f in &r.funcs {
                // The reproducer follows a loop in its callee: explored to a bound, or out of
                // time, but never a mismatch.
                let looped = matches!(f.name.as_str(), "count_pos" | "scaled_count");
                assert!(
                    f.status == Status::Proved || (looped && !matches!(f.status, Status::Mismatch(_))),
                    "{ctx}: {} is {:?}",
                    f.name,
                    f.status
                );
            }
        }
    }
}

/// A number where the source gives a NaN, and a NaN where it gives a number, are still
/// mismatches without a floating-point unit (the hard-float builds are covered above).
#[test]
fn nan_mutants_are_rejected_soft_float() {
    GCC_M3.expect_mutants_rejected_in(
        "mutants_hf.c",
        &[(20, "mh_nan_lost"), (21, "mh_nan_made")],
        &["-O0", "-O2"],
    );
}

/// `--assume no-snan`: signalling-NaN inputs outside the contract.  clang compiles a clamp at
/// zero to VMAXNM, which differs from the source only for a signalling NaN: a mismatch by
/// default, proved with the assumption.  A change that differs for a quiet NaN is rejected
/// either way, and functions without floating point are not affected.
#[test]
fn signalling_nan_assumption() {
    let src = corpus("snan.c");
    let status = |r: &Report, name: &str| r.funcs.iter().find(|f| f.name == name).unwrap().status.clone();
    for t in [CLANG_M7, CLANG_M33, GCC_M7, GCC_M4F, GCC_M3, CLANG_M3_RWPI] {
        if !t.available() {
            continue;
        }
        for level in ["-O2", "-Os"] {
            let ctx = format!("snan.c {} {level}", t.name);
            let obj = t.compile(&src, level, &[]);
            let (exact, relaxed) = (check_obj(&obj, &src), check_obj_with(&obj, &src, true));
            assert!(!exact.no_snan && relaxed.no_snan, "{ctx}");
            assert!(
                relaxed.funcs.iter().all(|f| f.status == Status::Proved),
                "{ctx} with no-snan:\n{}",
                describe(&relaxed)
            );
            for f in &exact.funcs {
                match f.name.as_str() {
                    // VMAXNM where the FPv5 unit has it (clang), a comparison otherwise.
                    "clamp0" | "dclamp0" => {
                        let vmaxnm = t.cc == CLANG && t.name != "clang-m3-rwpi";
                        if vmaxnm && f.name == "clamp0" {
                            assert!(
                                matches!(f.status, Status::Mismatch(_)),
                                "{ctx}: {} is {:?}",
                                f.name,
                                f.status
                            );
                        } else if !vmaxnm {
                            assert_eq!(f.status, Status::Proved, "{ctx}: {}", f.name);
                        }
                    }
                    _ => assert_eq!(f.status, Status::Proved, "{ctx}: {}", f.name),
                }
            }
            // The assumption is applied only where floating-point values come in.
            for name in ["iclamp0", "mix"] {
                assert_eq!(status(&exact, name), status(&relaxed, name), "{ctx}: {name}");
                assert!(
                    !relaxed.funcs.iter().any(|f| f.name == name && f.no_snan),
                    "{ctx}: {name}"
                );
            }
            assert!(relaxed.funcs.iter().any(|f| f.name == "clamp0" && f.no_snan), "{ctx}");
            // A quiet NaN still counts.
            let r = check_obj_with(&t.compile(&src, level, &["-DMUTANT=1"]), &src, true);
            assert!(
                matches!(status(&r, "clamp0"), Status::Mismatch(_)),
                "{ctx} mutant: {:?}",
                status(&r, "clamp0")
            );
        }
    }
}

/// The assumption changes nothing for code without floating point.
#[test]
fn signalling_nan_assumption_leaves_integer_code_alone() {
    if !GCC_M3.available() {
        return;
    }
    for file in ["arith.c", "control.c"] {
        let src = corpus(file);
        let obj = GCC_M3.compile(&src, "-O2", &[]);
        let (a, b) = (check_obj(&obj, &src), check_obj_with(&obj, &src, true));
        assert_eq!(a.funcs.len(), b.funcs.len());
        for (x, y) in a.funcs.iter().zip(&b.funcs) {
            assert_eq!((&x.name, &x.status), (&y.name, &y.status), "{file}");
            assert!(!y.no_snan, "{file}: {}", y.name);
        }
    }
}
