//! The arithmetic corpus: division and remainder by constants in every width, widening and
//! high multiplies, double-word arithmetic and the usual bit tricks, compiled by gcc and
//! clang for every supported target at every optimisation level and proved equivalent to
//! the source; and a set of arithmetic miscompilations that must all be rejected.
//!
//! The tests skip themselves when a compiler is not installed.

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
const GCC_M4: Toolchain = Toolchain {
    name: "gcc-m4",
    cc: GCC,
    flags: &["-mthumb", "-mcpu=cortex-m4"],
};
const GCC_M35P: Toolchain = Toolchain {
    name: "gcc-m35p",
    cc: GCC,
    flags: &["-mthumb", "-mcpu=cortex-m35p+nodsp", "-msoft-float"],
};
const CLANG_M0PLUS: Toolchain = Toolchain {
    name: "clang-m0plus-ropi",
    cc: CLANG,
    flags: &[
        "--target=armv6m-none-eabi",
        "-fomit-frame-pointer",
        "-momit-leaf-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mtune=cortex-m0plus",
        "-mlittle-endian",
        "-mno-unaligned-access",
        "-fropi",
        "-fno-jump-tables",
    ],
};
const CLANG_M3: Toolchain = Toolchain {
    name: "clang-m3-rwpi",
    cc: CLANG,
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb", "-frwpi"],
};
const CLANG_M35P: Toolchain = Toolchain {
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

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn check_obj(obj: &Path, src: &Path) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let src = src.to_path_buf();
    // Term construction recurses deeply; use a generous stack like the CLI does.
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).expect("parse C");
            // A work budget, not a time limit, so that the outcome does not depend on the machine.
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

fn describe(r: &Report) -> String {
    let mut s = String::new();
    for f in &r.funcs {
        if f.status != Status::Proved {
            s.push_str(&format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()));
        }
    }
    s
}

/// Functions known not to be decided for some compilers.  They are never allowed to be
/// reported as different, only as undecided.
///
/// * `ud64_10`, `um64_10`: gcc divides the double word by 5 and then halves the quotient,
///   where the normal form halves first; relating the two needs a division circuit.
/// * `mulhi64`: clang's carry chain for the high half of a 64x64 product is left to the
///   SAT solver, which does not always finish within the budget.
fn known_gap(tc: &Toolchain, name: &str) -> bool {
    match name {
        "ud64_10" | "um64_10" => tc.cc == GCC,
        "mulhi64" => tc.cc == CLANG,
        _ => false,
    }
}

/// The run-time routines whose code nothing proves to do what a call of them is given to do:
/// 64-bit division (libgcc's `__udivmoddi4` behind them, which the 64-bit division contract
/// is not proved of: see `div64`), and the 64-bit multiplication of cores without a long multiply (`__aeabi_lmul`,
/// libgcc's `__muldi3` from 16-bit halves: its contract is stated, but the proof of the
/// product does not come through within the budget).
const UNPROVED_ROUTINES: &[&str] = &[
    "__aeabi_uldivmod",
    "__aeabi_ldivmod",
    "__udivdi3",
    "__divdi3",
    "__umoddi3",
    "__moddi3",
    "__aeabi_lmul",
    "__muldi3",
];

/// A function proved but for the meaning of its calls of `UNPROVED_ROUTINES`: no result
/// rests on a run-time routine's name, so it is INCONCLUSIVE, naming them (and only them).
fn on_unproved_routine(f: &cverif::verify::FuncReport) -> bool {
    let Status::Inconclusive(m) = &f.status else {
        return false;
    };
    let Some(list) = (m.strip_prefix("rests on what the run-time routines "))
        .or_else(|| m.strip_prefix("rests on what the run-time routine "))
        .and_then(|l| l.split_once(" do"))
        .map(|l| l.0)
    else {
        return false;
    };
    (list.split(", ")).all(|r| r.split_once(" (").is_some_and(|(n, _)| UNPROVED_ROUTINES.contains(&n)))
}

impl Toolchain {
    fn try_compile(&self, src: &Path, level: &str, extra: &[&str]) -> Result<PathBuf, String> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("arith2");
        std::fs::create_dir_all(&dir).unwrap();
        let stem = src.file_stem().unwrap().to_string_lossy();
        let tag: String = extra
            .iter()
            .flat_map(|e| e.chars())
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let obj = dir.join(format!("{stem}-{}{level}{tag}.o", self.name));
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

    fn available(&self) -> bool {
        toolchain::available(self.cc, self.flags, self.name)
    }

    /// Everything in `arith2.c` is proved at every level, bar the known gaps and what rests on
    /// `UNPROVED_ROUTINES`.
    fn expect_proved(&self) {
        if !self.available() {
            return;
        }
        let src = corpus("arith2.c");
        for level in ALL_LEVELS {
            let r = check_obj(&self.compile(&src, level, &[]), &src);
            let ctx = format!("arith2.c {} {level}", self.name);
            assert!(r.funcs.len() > 200, "{ctx}: only {} functions", r.funcs.len());
            assert!(!r.has_mismatch(), "{ctx}:\n{}", describe(&r));
            for f in &r.funcs {
                let ok = match &f.status {
                    Status::Proved => true,
                    _ if on_unproved_routine(f) => true,
                    Status::Inconclusive(_) | Status::Bounded(_) => known_gap(self, &f.name),
                    _ => false,
                };
                assert!(ok, "{ctx}: unexpected results\n{}", describe(&r));
            }
        }
    }

    /// Everything in `div64.c` (64-bit division and remainder by constants) is proved at every
    /// level, bar the forms GCC expands inline for even divisors and signed operands on cores
    /// with a long multiply, and its 64-bit multiplication by shifts, and what rests on
    /// `UNPROVED_ROUTINES` (every division left to the run-time library).
    fn expect_div64(&self) {
        if !self.available() {
            return;
        }
        const GCC_INLINE: &[&str] = &[
            "ud64_10",
            "ud64_100",
            "um64_10_32",
            "last_digit",
            "sd64_3",
            "sd64_10",
            "sm64_10",
            "ticks_to_us",
        ];
        let long_multiply = self.cc == GCC && !self.flags.iter().any(|f| f.contains("cortex-m0"));
        let src = corpus("div64.c");
        for level in ALL_LEVELS {
            let r = check_obj(&self.compile(&src, level, &[]), &src);
            let ctx = format!("div64.c {} {level}", self.name);
            assert!(r.funcs.len() >= 20, "{ctx}: only {} functions", r.funcs.len());
            assert!(!r.has_mismatch(), "{ctx}:\n{}", describe(&r));
            for f in &r.funcs {
                let ok = match &f.status {
                    Status::Proved => true,
                    _ if on_unproved_routine(f) => true,
                    Status::Inconclusive(_) | Status::Bounded(_) => {
                        long_multiply && GCC_INLINE.contains(&f.name.as_str())
                    }
                    _ => false,
                };
                assert!(ok, "{ctx}: unexpected results\n{}", describe(&r));
            }
        }
    }

    /// Each mutant is found, in the function it changes and nowhere else (where another rests
    /// on `UNPROVED_ROUTINES`, it is not proved, never different).
    fn expect_rejected(&self) {
        if !self.available() {
            return;
        }
        let src = corpus("mutants_a.c");
        for level in ["-Os", "-O2"] {
            let r = check_obj(&self.compile(&src, level, &[]), &src);
            assert!(
                r.funcs
                    .iter()
                    .all(|f| f.status == Status::Proved || on_unproved_routine(f)),
                "mutants_a.c unmodified, {} {level}:\n{}",
                self.name,
                describe(&r)
            );
            for &(n, func) in MUTANTS {
                let r = check_obj(&self.compile(&src, level, &[&format!("-DMUTANT={n}")]), &src);
                let ctx = format!("mutant {n} ({func}) with {} at {level}", self.name);
                assert!(r.has_mismatch(), "{ctx} was not detected\n{}", describe(&r));
                for f in &r.funcs {
                    if f.name == func {
                        assert!(matches!(f.status, Status::Mismatch(_)), "{ctx}: {:?}", f.status);
                    } else {
                        assert!(
                            f.status == Status::Proved || on_unproved_routine(f),
                            "{ctx}: {} should be unaffected: {:?}",
                            f.name,
                            f.status
                        );
                    }
                }
            }
        }
    }
}

const MUTANTS: &[(u32, &str)] = &[
    (1, "a_div10"),      // wrong reciprocal
    (2, "a_div7"),       // shift off by one
    (3, "a_sdiv8"),      // rounding of negative dividends (shift)
    (4, "a_sdiv10"),     // rounding of negative dividends (floor)
    (5, "a_add64"),      // missing carry
    (6, "a_sub"),        // swapped operands
    (7, "a_below"),      // signed instead of unsigned compare
    (8, "a_divisible3"), // wrong bound in a remainder test
    (9, "a_mulhi"),      // unsigned instead of signed high multiply
    (10, "a_rotl5"),     // wrong rotate amount
    (11, "a_lt64"),      // double-word compare ignoring the low words
    (12, "a_clamp"),     // saturation limit off by one
    (13, "a_smod7"),     // unsigned remainder of a signed value
    (14, "a_ptrdiff"),   // wrong element size
    (15, "a_clz"),       // count off by one
    (16, "a_mul100"),    // multiplication by a nearby constant
    (17, "a_quarter"),   // shift of a bounded sum by the wrong amount
];

macro_rules! matrix {
    ($($proved:ident, $rejected:ident => $tc:expr;)*) => {$(
        #[test]
        fn $proved() {
            $tc.expect_proved();
        }

        #[test]
        fn $rejected() {
            $tc.expect_rejected();
        }
    )*};
}

matrix! {
    gcc_m3_proved, gcc_m3_mutants => GCC_M3;
    gcc_m0_proved, gcc_m0_mutants => GCC_M0;
    gcc_m4_proved, gcc_m4_mutants => GCC_M4;
    gcc_m35p_proved, gcc_m35p_mutants => GCC_M35P;
    clang_m0plus_proved, clang_m0plus_mutants => CLANG_M0PLUS;
    clang_m3_proved, clang_m3_mutants => CLANG_M3;
    clang_m35p_proved, clang_m35p_mutants => CLANG_M35P;
}

#[test]
fn div64_gcc_m3() {
    GCC_M3.expect_div64();
}

#[test]
fn div64_gcc_m0() {
    GCC_M0.expect_div64();
}

#[test]
fn div64_clang_m0plus() {
    CLANG_M0PLUS.expect_div64();
}

#[test]
fn div64_clang_m3() {
    CLANG_M3.expect_div64();
}
