//! Floating point, end to end: the float corpora compiled for software floating point and for
//! the floating-point units of Cortex-M4 (FPv4-SP), Cortex-M7 (FPv5 with double precision) and
//! Cortex-M33 (FPv5-SP), with the hard-float and the soft-float calling conventions, by gcc and
//! clang at every optimisation level must be proved; `-ffast-math` and contracted
//! (fused multiply-add) builds and the floating-point mutants must not be.
//!
//! The tests skip themselves when a cross compiler is not installed.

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

/// A result that rests on a soft-float routine with no contract its code is proved against
/// (the arithmetic and the conversions, whose rounding the model keeps as functions it knows
/// nothing of): not PROVED, and it says so.  (A call of the routine is still compared as the
/// operation: a difference elsewhere in the function is found all the same.)
fn on_soft_float(f: &cverif::verify::FuncReport) -> bool {
    matches!(&f.status, Status::Inconclusive(m) if m.starts_with("rests on what the run-time routine") && m.contains("no contract") && !m.contains("against its contract"))
}

fn check_obj(obj: &Path, src: &Path) -> Report {
    check_obj_with(obj, src, false)
}

/// `check_obj` with or without the `no-snan` assumption.
fn check_obj_with(obj: &Path, src: &Path, no_snan: bool) -> Report {
    check_obj_within(obj, src, no_snan, Duration::from_secs(10))
}

/// `check_obj` where every result must be a proof or a difference: the wall-clock limit per
/// function only a safety net, so that the work budget decides (the proofs of the division
/// routines linked in honor the limit too, and take seconds on a slow machine).
fn check_obj_decided(obj: &Path, src: &Path) -> Report {
    check_obj_within(obj, src, false, Duration::from_secs(600))
}

/// `check_obj_with`, with `time_limit` per function.
fn check_obj_within(obj: &Path, src: &Path, no_snan: bool, time_limit: Duration) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let src = src.to_path_buf();
    // Term construction recurses deeply; use a generous stack like the CLI does.
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            // (Every build here but those of the contraction tests is made with
            // `-ffp-contract=off`, which nothing records without `-g`: told to cverif, which
            // takes it as it asks the most of the binary.)
            let mut copts = cverif::c::Options::for_image(&image);
            copts.fp_contract = Some(cverif::c::FpContract::Off);
            let prog = cverif::c::parse_files(&[src], &copts).expect("parse C");
            let opts = {
                let mut built = Options::default();
                built.time_limit = time_limit;
                built.no_snan = no_snan;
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
        toolchain::available(self.cc, self.flags, self.name)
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
            // A linked division routine can take longer than the short
            // exploratory timeout on a busy runner. Require its proof.
            let r = check_obj_decided(&self.compile(&src, level, &[]), &src);
            let ctx = format!("{file} {} {level}", self.name);
            assert!(r.funcs.len() > min, "{ctx}: only {} functions verified", r.funcs.len());
            // Loops that clang unrolls with a remainder loop are explored to a bound (see
            // `docs/limits.md`); nothing else may be less than proved.
            let unrolled = |f: &cverif::verify::FuncReport| {
                matches!(f.status, Status::Bounded(_)) && self.cc == CLANG && UNROLLED.contains(&f.name.as_str())
            };
            // (Nor a call of a routine of the mathematical library, which the object is not
            // linked with: nothing says what it does, see `support/minilib.rs`.)
            let unlinked = |f: &cverif::verify::FuncReport| matches!(&f.status, Status::Unsupported(m) if m.contains("whose code is not in the input"));
            assert!(
                r.funcs
                    .iter()
                    .all(|f| f.status == Status::Proved || unrolled(f) || unlinked(f) || on_soft_float(f)),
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
        // (A function whose binary calls a routine of the mathematical library, which the
        // object is not linked with, is not verified: nothing says what the call does.)
        let unlinked = |f: &cverif::verify::FuncReport| matches!(&f.status, Status::Unsupported(m) if m.contains("whose code is not in the input"));
        for level in levels {
            let r = check_obj_decided(&self.compile(&src, level, &[]), &src);
            assert!(
                r.funcs
                    .iter()
                    .all(|f| f.status == Status::Proved || unlinked(f) || on_soft_float(f))
                    && r.data_issues.is_empty(),
                "{file} {} {level}: the original is not proved\n{}",
                self.name,
                describe(&r)
            );
            let skipped: Vec<String> = r.funcs.iter().filter(|f| unlinked(f)).map(|f| f.name.clone()).collect();
            for &(n, func) in mutants {
                if skipped.iter().any(|s| s == func) {
                    continue;
                }
                let r = check_obj_decided(&self.compile(&src, level, &[&format!("-DMUTANT={n}")]), &src);
                let ctx = format!("{file} mutant {n} ({func}) with {} at {level}", self.name);
                // (Or, where the change makes the binary call a routine of the mathematical
                // library, not verified.)
                let victim_unlinked = r.funcs.iter().any(|f| f.name == func && unlinked(f));
                assert!(
                    r.has_mismatch() || victim_unlinked,
                    "{ctx} was not detected\n{}",
                    describe(&r)
                );
                for f in &r.funcs {
                    if f.name == func {
                        let data = !r.data_issues.is_empty();
                        assert!(
                            matches!(f.status, Status::Mismatch(_)) || data || unlinked(f),
                            "{ctx}: {:?}",
                            f.status
                        );
                    } else {
                        assert!(
                            f.status == Status::Proved || unlinked(f) || on_soft_float(f),
                            "{ctx}: {} should be unaffected: {:?}",
                            f.name,
                            f.status
                        );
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
            // Strip the options even on toolchains that enable -g by default.
            // Without evidence for reciprocal math, f_tenth remains a mismatch.
            let r = check_obj(&self.compile(&src, level, &["-g0", "-ffast-math"]), &src);
            let ctx = format!("float.c {} {level} -ffast-math", self.name);
            for name in ["f_isnan", "f_tenth", "f_not_lt", "f_abs", "f_ordered"] {
                let f = r.funcs.iter().find(|f| f.name == name).unwrap();
                assert!(
                    matches!(f.status, Status::Mismatch(_)),
                    "{ctx}: {name} is {:?}",
                    f.status
                );
            }
            // Code that fast-math leaves alone is still proved (or rests on soft-float routines,
            // which nothing proves).
            for name in ["f_add", "d_mul", "f_lt", "i_to_f", "d_to_i", "f_bits", "call_mixed"] {
                let f = r.funcs.iter().find(|f| f.name == name).unwrap();
                assert!(
                    f.status == Status::Proved || on_soft_float(f),
                    "{ctx}: {name}: {:?}",
                    f.status
                );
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

/// A division with a rounded reciprocal can differ by one ulp or overflow.
/// Only explain the particular result permitted by the defining unit's flags.
#[test]
fn reciprocal_math_explains_only_matching_products() {
    if !GCC_M4F.available() {
        return;
    }
    let src = tmp("reciprocal.c");
    // Force both products, independently of which ones this GCC optimises.
    // A separate mutation changes a factor. Its division must still differ.
    let source = r#"
float direct(float x, float b) { return x / b; }
void grouped(float *p, float x, float y, float b) { *p = (x * y) / b; }
float changed(float x, float b) { return x / b; }
float exact(float x, float b) { return x / b; }
"#;
    let emitted = r#"
float direct(float x, float b) { return x * (1.0f / b); }
void grouped(float *p, float x, float y, float b) { *p = x * (y * (1.0f / b)); }
float changed(float x, float b) { return (x + 1.0f) * (1.0f / b); }
float exact(float x, float b) { return x / b; }
"#;
    std::fs::write(&src, emitted).unwrap();
    let fast = GCC_M4F.compile(&src, "-O0", &["-g", "-ffast-math"]);
    let strict = GCC_M4F.compile(&src, "-O2", &["-g", "-fno-fast-math"]);
    let bare = GCC_M4F.compile(&src, "-O2", &["-g0"]);
    std::fs::write(&src, source).unwrap();
    let check = |obj: &Path, command: &[&str], direct: bool, grouped: bool| {
        let image = Image::from_elf(&minilib::read(obj)).unwrap();
        let mut copts = cverif::c::Options::for_image(&image);
        if !command.is_empty() {
            let mut unit = cverif::c::UnitOptions::default();
            unit.command_line = Some(command.iter().map(|arg| arg.to_string()).collect());
            copts.per_file.push((src.clone(), unit));
        }
        let prog = cverif::c::parse_files(std::slice::from_ref(&src), &copts).unwrap();
        let r = verify(&prog, &image, &Options::default());
        let status = |name| &r.funcs.iter().find(|f| f.name == name).unwrap().status;
        let check_product = |name, allowed| {
            let ok = if allowed {
                matches!(status(name), Status::Inconclusive(why)
                    if why.contains("-freciprocal-math") && why.contains("rounded reciprocal")
                    && (name != "grouped" || why.contains("-fassociative-math")))
            } else {
                matches!(status(name), Status::Mismatch(_))
            };
            assert!(ok, "{obj:?} {command:?}: {name} {:?}", status(name));
        };
        check_product("direct", direct);
        check_product("grouped", grouped);
        assert!(matches!(status("changed"), Status::Mismatch(_)), "{}", describe(&r));
        assert_eq!(*status("exact"), Status::Proved);
    };
    check(&fast, &[], true, true);
    check(&strict, &["-ffast-math"], false, false);
    check(&bare, &[], false, false);
    check(&bare, &["-freciprocal-math"], true, false);
    check(&bare, &["-Ofast"], true, true);
    check(&bare, &["-Ofast", "-O2"], false, false);
    check(&bare, &["-fno-reciprocal-math", "-Ofast"], false, false);
    check(&bare, &["-funsafe-math-optimizations"], true, true);
    check(&bare, &["-ffast-math", "-fno-unsafe-math-optimizations"], false, false);
    check(&bare, &["-ffast-math", "-fno-reciprocal-math"], false, false);
    check(&bare, &["-ffast-math", "-fno-associative-math"], true, false);
}

/// The prototype is in the caller's unit, the division in the callee's.
/// Both divisions in mixed() make the same term, with two sets of options.
#[test]
fn reciprocal_math_uses_the_defining_unit() {
    if !GCC_M4F.available() {
        return;
    }
    let caller = tmp("reciprocal-caller.c");
    let callee = tmp("reciprocal-callee.c");
    let emitted = r#"
float single(float x, float b) { return x * (1.0f / b); }
float mixed(float x, float b) { return x * (1.0f / b); }
"#;
    std::fs::write(&caller, emitted).unwrap();
    let obj = GCC_M4F.compile(&caller, "-O2", &["-g0"]);
    std::fs::write(&callee, "float quotient(float x, float b) { return x / b; }").unwrap();
    std::fs::write(
        &caller,
        r#"
float quotient(float x, float b);
float single(float x, float b) { return quotient(x, b); }
float mixed(float x, float b) { float r = x / b; quotient(x, b); return r; }
"#,
    )
    .unwrap();
    let image = Image::from_elf(&minilib::read(&obj)).unwrap();
    for fast in [&caller, &callee] {
        let mut opts = cverif::c::Options::for_image(&image);
        let mut unit = cverif::c::UnitOptions::default();
        unit.command_line = Some(vec!["-ffast-math".into()]);
        opts.per_file.push((fast.clone(), unit));
        let prog = cverif::c::parse_files(&[caller.clone(), callee.clone()], &opts).unwrap();
        let r = verify(&prog, &image, &Options::default());
        let status = |name| &r.funcs.iter().find(|f| f.name == name).unwrap().status;
        assert!(matches!(status("mixed"), Status::Mismatch(_)), "{}", describe(&r));
        if fast == &caller {
            assert!(matches!(status("single"), Status::Mismatch(_)), "{}", describe(&r));
        } else {
            assert!(
                matches!(status("single"), Status::Inconclusive(w) if w.contains("reciprocal")),
                "{}",
                describe(&r)
            );
        }
    }
}

/// #232. GCC hoists the double-precision division on Cortex-M33 and may
/// combine the invariant factors. The first differing store must identify it.
#[test]
fn reciprocal_math_in_scale_loop() {
    if !GCC_M33.available() {
        return;
    }
    let src = tmp("reciprocal-loop.c");
    std::fs::write(
        &src,
        r#"
void scale(double *p, const double *a, int n, double sum) {
    for (int i = 0; i < n; ++i)
        p[i] = (a[i] * (double)n) / sum;
}
"#,
    )
    .unwrap();
    let r = check_obj(&GCC_M33.compile(&src, "-O2", &["-g", "-ffast-math"]), &src);
    let f = r.funcs.iter().find(|f| f.name == "scale").unwrap();
    assert!(
        matches!(&f.status, Status::Inconclusive(why)
            if why.contains("-freciprocal-math") && why.contains("memory at return")),
        "{}",
        describe(&r)
    );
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
/// result: such builds differ from the source where cverif is told `-ffp-contract=off` (see
/// `contraction_where_the_build_allows_it` for builds where nothing says).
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

/// `check_obj` with the front end set for the image, as the command line does: the
/// compiler its records name decides whether floating-point expressions may be contracted
/// (GCC's default `fast` in the GNU modes, clang's `on`), unless `contract` says.
fn check_obj_for_image(obj: &Path, src: &Path, contract: Option<cverif::c::FpContract>) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let src = src.to_path_buf();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image);
            copts.fp_contract = contract;
            let prog = cverif::c::parse_files(&[src], &copts).expect("parse C");
            let mut opts = Options::default();
            opts.time_limit = Duration::from_secs(10);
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

/// Compile `src` to assembly, change it with `edit`, and assemble it.
fn compile_edited(t: &Toolchain, src: &Path, level: &str, extra: &[&str], edit: impl Fn(&str) -> String) -> PathBuf {
    let stem = src.file_stem().unwrap().to_string_lossy();
    let asm = tmp(&format!("{stem}-{}{level}-edited.s", t.name));
    let obj = asm.with_extension("o");
    let run = |cmd: &mut Command| {
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    run(Command::new(t.cc)
        .args(t.flags)
        .args(["-ffreestanding", "-S", level])
        .args(extra)
        .arg(src)
        .arg("-o")
        .arg(&asm));
    let text = std::fs::read_to_string(&asm).unwrap();
    let edited = edit(&text);
    assert_ne!(text, edited, "the edit changed nothing");
    std::fs::write(&asm, edited).unwrap();
    run(Command::new(t.cc).args(t.flags).arg("-c").arg(&asm).arg("-o").arg(&obj));
    obj
}

/// The text of function `func` in GCC's assembly output, with `from` replaced by `to` once.
fn edit_in(text: &str, func: &str, from: &str, to: &str) -> String {
    let start = text.find(&format!("\n{func}:\n")).expect("function in the assembly") + 1;
    let end = start + text[start..].find("\t.size\t").expect("end of function");
    let at = start
        + text[start..end]
            .find(from)
            .unwrap_or_else(|| panic!("no {from:?} in {func}"));
    format!("{}{to}{}", &text[..at], &text[at + from.len()..])
}

/// GCC records the C dialect but omits the default -ffp-contract (#154).
/// The same fused instruction must still fail with contraction disabled.
#[test]
fn contraction_from_gcc_dialect() {
    let gcc = Toolchain {
        name: "gcc-m33-default",
        cc: GCC,
        flags: &["-mthumb", "-mcpu=cortex-m33", "-mfloat-abi=hard", "-mfpu=fpv5-sp-d16"],
    };
    if !gcc.available() {
        return;
    }
    let src = corpus("fpcontract.c");
    let obj = gcc.compile(&src, "-Os", &["-g", "-std=gnu11"]);
    let madd = |r: &Report| r.funcs.iter().find(|f| f.name == "madd").unwrap().status.clone();
    let r = check_obj_for_image(&obj, &src, None);
    assert_eq!(madd(&r), Status::Proved, "{}", describe(&r));
    let r = check_obj_for_image(&obj, &src, Some(cverif::c::FpContract::Off));
    assert!(matches!(madd(&r), Status::Mismatch(_)), "{}", describe(&r));
    let obj = gcc.compile(&src, "-Os", &["-g0", "-std=gnu11"]);
    let r = check_obj_for_image(&obj, &src, None);
    assert!(matches!(madd(&r), Status::Inconclusive(_)), "{}", describe(&r));
}

const CONTRACTION: &str = "floating-point contraction allowed";

/// Where the build lets the compiler contract `a * b + c` within an expression (C11 6.5p8)
/// and its records say so (GCC's with `-g`: `-ffp-contract=fast`), a fused multiply-add is
/// one of the source's evaluations: proved, nothing assumed.  Where nothing records it
/// (clang records no options; GCC without `-g`), whether the build allowed it is not known:
/// a fused build is not_sure (proved where contraction is allowed, not where it is not); a
/// build that does not fuse needs nothing.  A fused multiply-add of the wrong operands or
/// with a sign wrong is still a difference, as is fusion in a unit built with
/// `-ffp-contract=off` or under `#pragma STDC FP_CONTRACT OFF`.
#[test]
fn contraction_where_the_build_allows_it() {
    let src = corpus("fpcontract.c");
    let fused = ["madd", "msub", "nmsub", "two", "chain", "horner", "scale", "axpy"];
    for (t, flag) in [
        (GCC_M4F, "-ffp-contract=fast"),
        (GCC_M7, "-ffp-contract=fast"),
        (CLANG_M7, "-ffp-contract=on"),
    ] {
        if !t.available() {
            continue;
        }
        for level in ["-O0", "-Os", "-O2"] {
            let ctx = format!("{} {flag} {level}", t.name);
            // (GCC records the flag with -g, clang does not.)
            let r = check_obj_for_image(&t.compile(&src, level, &[flag, "-g"]), &src, None);
            let get = |name: &str| r.funcs.iter().find(|f| f.name == name).unwrap();
            for name in fused {
                let f = get(name);
                assert!(
                    f.assumes.iter().all(|a| !a.starts_with(CONTRACTION)),
                    "{ctx}: {:?}",
                    f.assumes
                );
                if t.cc == GCC {
                    assert_eq!(f.status, Status::Proved, "{ctx}: {name}\n{}", describe(&r));
                } else {
                    // (Proved where the binary did not fuse, not_sure where it did; never a
                    // difference.)
                    assert!(
                        !matches!(f.status, Status::Mismatch(_)),
                        "{ctx}: {name}\n{}",
                        describe(&r)
                    );
                }
            }
            // (GCC does not fuse at -O0, clang does.)
            if t.cc == CLANG {
                assert!(
                    matches!(&get("madd").status, Status::Inconclusive(why) if why.starts_with("not_sure")),
                    "{ctx}: {}",
                    describe(&r)
                );
            } else if level != "-O0" {
                // Not recorded (-g0): not_sure.
                let r = check_obj_for_image(&t.compile(&src, level, &[flag, "-g0"]), &src, None);
                let f = r.funcs.iter().find(|f| f.name == "madd").unwrap();
                assert!(
                    matches!(&f.status, Status::Inconclusive(why) if why.starts_with("not_sure")),
                    "{ctx} no records: {}",
                    describe(&r)
                );
            }
            // (GCC's `fast` fuses a product stored in a variable or converted by a cast as
            // well: see `contraction_across_statements`.)
            if t.cc == GCC {
                for name in ["across", "cast"] {
                    assert_eq!(get(name).status, Status::Proved, "{ctx}: {name}\n{}", describe(&r));
                }
            }
            // Contraction off, from the command line or by the pragma: the fused build differs.
            if level != "-O0" || t.cc == CLANG {
                let obj = t.compile(&src, level, &[flag, "-g"]);
                let off = check_obj_for_image(&obj, &src, Some(cverif::c::FpContract::Off));
                let pragma = check_obj_for_image(&obj, &corpus("fpcontract_off.c"), None);
                for r in [&off, &pragma] {
                    let f = r.funcs.iter().find(|f| f.name == "madd").unwrap();
                    assert!(
                        matches!(f.status, Status::Mismatch(_)),
                        "{ctx} off: madd is {:?}",
                        f.status
                    );
                }
            }
        }
        // Built without contraction: proved, with nothing assumed.
        let r = check_obj_for_image(&t.compile(&src, "-O2", &["-ffp-contract=off"]), &src, None);
        for name in fused.iter().chain(&["across", "cast"]) {
            let f = r.funcs.iter().find(|f| f.name == *name).unwrap();
            assert_eq!(f.status, Status::Proved, "{} off: {name}\n{}", t.name, describe(&r));
            assert!(f.assumes.is_empty(), "{} off: {name} {:?}", t.name, f.assumes);
        }
    }
    if !GCC_M4F.available() {
        return;
    }
    let fast = ["-ffp-contract=fast"];
    for (what, func, from, to) in [
        (
            "the wrong operand",
            "madd",
            "vfma.f32\ts2, s0, s1",
            "vfma.f32\ts2, s0, s0",
        ),
        ("the addend negated, not the product", "nmsub", "vfms.f32", "vfnms.f32"),
        ("the product negated, not the addend", "msub", "vfnms.f32", "vfms.f32"),
        (
            "the other product's operand",
            "two",
            "vfma.f32\ts2, s0, s1",
            "vfma.f32\ts2, s0, s2",
        ),
    ] {
        let obj = compile_edited(&GCC_M4F, &src, "-O2", &fast, |t| edit_in(t, func, from, to));
        let r = check_obj_for_image(&obj, &src, None);
        let f = r.funcs.iter().find(|f| f.name == func).unwrap();
        assert!(
            matches!(f.status, Status::Mismatch(_)),
            "{what}: {func} is {:?}",
            f.status
        );
    }
}

/// `-ffp-contract=fast`, GCC's default in the GNU modes, fuses a product with a sum or
/// difference it flows into wherever it was computed: assigned to a variable in an earlier
/// statement, negated, converted by a cast, returned by an inlined function (#195).  Where
/// the unit's records say the build allowed that, each product is fused or not as the
/// binary has it, product by product.  Where nothing records it, such a build is not_sure;
/// with `-ffp-contract=on` (within an expression only, clang's default) or `off` it is a
/// difference, as is a fused multiply-add of other operands, or two values for one sum.
#[test]
fn contraction_across_statements() {
    let src = corpus("fpcontract_fast.c");
    let fast = ["-ffp-contract=fast", "-g", "-std=gnu99"];
    let single = [
        "across",
        "rsub",
        "sub",
        "neg_sub",
        "neg_add",
        "neg_later",
        "neg_operand",
        "square",
        "cast",
        "half",
        "inlined",
        "twice",
        "both",
        "both_sub",
        "chained",
        "stored",
        "doubled",
        "branches",
        "some",
        "poly",
        "by_two",
        "pick",
        "sum",
        "kernel",
    ];
    let double = ["d_across", "d_rsub", "d_neg"];
    // (The loop GCC makes of `sum` at -O2, which runs to a final address, is proved to a
    // bound only, fused or not.)
    let proved = |name: &str, level: &str, status: &Status| {
        *status == Status::Proved || (name == "sum" && level == "-O2" && matches!(status, Status::Bounded(_)))
    };
    // What GCC fuses at -Os and -O2 (the rest it leaves as written).
    let fused = [
        "across",
        "rsub",
        "sub",
        "neg_sub",
        "neg_add",
        "neg_later",
        "neg_operand",
        "square",
        "cast",
        "half",
        "inlined",
        "twice",
        "both",
        "both_sub",
        "chained",
        "some",
        "poly",
        "by_two",
        "pick",
        "sum",
        "kernel",
    ];
    for t in [GCC_M4F, GCC_M7] {
        if !t.available() {
            continue;
        }
        for level in ["-O0", "-Os", "-O2"] {
            let ctx = format!("{} {level}", t.name);
            let obj = t.compile(&src, level, &fast);
            let r = check_obj_for_image(&obj, &src, None);
            let get = |r: &Report, name: &str| r.funcs.iter().find(|f| f.name == name).unwrap().clone();
            let doubles = if t.name == GCC_M7.name { &double[..] } else { &[] };
            for name in single.iter().chain(doubles) {
                let f = get(&r, name);
                assert!(
                    proved(name, level, &f.status),
                    "{ctx}: {name} is {:?}\n{}",
                    f.status,
                    describe(&r)
                );
                assert!(
                    f.assumes.iter().all(|a| !a.starts_with(CONTRACTION)),
                    "{ctx}: {:?}",
                    f.assumes
                );
            }
            if level == "-O0" {
                continue;
            }
            // The same binary, where the build is said not to contract: a difference.
            let off = check_obj_for_image(&obj, &src, Some(cverif::c::FpContract::Off));
            for name in fused.iter().chain(doubles) {
                let f = get(&off, name);
                assert!(
                    !matches!(f.status, Status::Proved | Status::Bounded(_)),
                    "{ctx} off: {name} is {:?}",
                    f.status
                );
            }
            for name in ["across", "rsub", "neg_sub", "inlined", "twice"].iter().chain(doubles) {
                let f = get(&off, name);
                assert!(
                    matches!(f.status, Status::Mismatch(_)),
                    "{ctx} off: {name} is {:?}",
                    f.status
                );
            }
            // Nothing records whether the build contracts (-g0): not_sure, never proved.
            let r = check_obj_for_image(&t.compile(&src, level, &["-ffp-contract=fast", "-g0"]), &src, None);
            for name in ["across", "rsub", "neg_sub", "inlined"] {
                let f = get(&r, name);
                assert!(
                    matches!(&f.status, Status::Inconclusive(why) if why.starts_with("not_sure")),
                    "{ctx} no records: {name} is {:?}",
                    f.status
                );
            }
        }
        // Built without contraction: proved as written, with nothing assumed.
        let r = check_obj_for_image(&t.compile(&src, "-O2", &["-ffp-contract=off", "-g"]), &src, None);
        for name in single {
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(
                proved(name, "-O2", &f.status),
                "{} off: {name}\n{}",
                t.name,
                describe(&r)
            );
            assert!(f.assumes.is_empty(), "{} off: {name} {:?}", t.name, f.assumes);
        }
    }
    // clang fuses across statements only with `-ffp-contract=fast`, which nothing records:
    // its units are read as built with its default (within one expression), under which
    // such a binary differs.
    if CLANG_M7.available() {
        let obj = CLANG_M7.compile(&src, "-O2", &["-ffp-contract=fast", "-g"]);
        let r = check_obj_for_image(&obj, &src, None);
        for name in ["across", "rsub", "neg_sub", "inlined", "d_across"] {
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(
                matches!(f.status, Status::Mismatch(_)),
                "clang fast: {name} is {:?}",
                f.status
            );
        }
        // (Its default: nothing fused across a statement, proved.)
        let obj = CLANG_M7.compile(&src, "-O2", &["-ffp-contract=on", "-g"]);
        let r = check_obj_for_image(&obj, &src, None);
        for name in ["across", "rsub", "neg_sub", "inlined", "d_across"] {
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert_eq!(f.status, Status::Proved, "clang on: {name}\n{}", describe(&r));
        }
    }
    if !GCC_M4F.available() {
        return;
    }
    let vfma = "vfma.f32\ts2, s0, s1";
    let unfused = "vmul.f32\ts3, s0, s1\n\tvadd.f32\ts3, s3, s2\n\tvfma.f32\ts2, s0, s1";
    for (what, func, edits) in [
        ("the wrong operand", "across", &[(vfma, "vfma.f32\ts2, s0, s0")][..]),
        ("the sum, not the difference", "rsub", &[("vfms.f32", "vfma.f32")][..]),
        (
            "the addend negated as well",
            "neg_add",
            &[("vfms.f32", "vfnma.f32")][..],
        ),
        (
            "a product the source does not have",
            "half",
            &[("vfma.f32\ts1, s0, s15", "vfma.f32\ts1, s0, s0")][..],
        ),
        // The branch is decided by the sum of the rounded product, the result is the
        // fused one: no single evaluation of the source gives both.
        (
            "two values for one sum",
            "pick",
            &[(vfma, unfused), ("vcmpe.f32\ts2, s15", "vcmpe.f32\ts3, s15")][..],
        ),
    ] {
        let obj = compile_edited(&GCC_M4F, &src, "-O2", &fast, |t| {
            edits
                .iter()
                .fold(t.to_string(), |t, (from, to)| edit_in(&t, func, from, to))
        });
        let r = check_obj_for_image(&obj, &src, None);
        let f = r.funcs.iter().find(|f| f.name == func).unwrap();
        // (An input for which the two sums fall on either side of 1 is not found: the
        // prover gives up on `pick`, which is then not proved.)
        let undecided = func == "pick" && matches!(f.status, Status::Inconclusive(_));
        assert!(
            matches!(f.status, Status::Mismatch(_)) || undecided,
            "{what}: {func} is {:?}",
            f.status
        );
    }
    // Built with `-ffp-contract=on`, as its records say, GCC rounds the product of
    // another statement: a binary that fuses it differs.
    let on = ["-ffp-contract=on", "-g", "-std=gnu99"];
    let r = check_obj_for_image(&GCC_M4F.compile(&src, "-O2", &on), &src, None);
    for name in single {
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        // (GCC fuses a product converted by a cast to its own type even so, which C does
        // not allow within an expression either: a difference.)
        if name == "cast" {
            assert!(matches!(f.status, Status::Mismatch(_)), "on: cast is {:?}", f.status);
            continue;
        }
        assert!(proved(name, "-O2", &f.status), "on: {name}\n{}", describe(&r));
    }
    let obj = compile_edited(&GCC_M4F, &src, "-O2", &on, |t| {
        let t = edit_in(t, "across", "vmul.f32\ts0, s0, s1", "vfma.f32\ts2, s0, s1");
        edit_in(&t, "across", "vadd.f32\ts0, s0, s2", "vmov.f32\ts0, s2")
    });
    let r = check_obj_for_image(&obj, &src, None);
    let f = r.funcs.iter().find(|f| f.name == "across").unwrap();
    assert!(
        matches!(f.status, Status::Mismatch(_)),
        "on, fused: across is {:?}",
        f.status
    );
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
                    f.status == Status::Proved
                        || on_soft_float(f)
                        || (looped && !matches!(f.status, Status::Mismatch(_))),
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
                relaxed
                    .funcs
                    .iter()
                    .all(|f| f.status == Status::Proved || on_soft_float(f)),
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
                            assert!(
                                f.status == Status::Proved || on_soft_float(f),
                                "{ctx}: {}: {:?}",
                                f.name,
                                f.status
                            );
                        }
                    }
                    _ => assert!(
                        f.status == Status::Proved || on_soft_float(f),
                        "{ctx}: {}: {:?}",
                        f.name,
                        f.status
                    ),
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
