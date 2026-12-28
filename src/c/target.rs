//! What the compiler that built the binary predefines.
//!
//! Real headers (the toolchain's own `stdint.h`, newlib, vendor SDKs) are written against
//! the compiler's predefined macros: the types behind `int32_t`, the limits, the compiler
//! family and version, the architecture.  The source must be read the way the compiler read
//! it, so these follow what the binary records about its build; `-D` and `-U` override them.

use crate::image::Image;
use crate::thumb::arch::{Arch, Core, Fpu, Profile};

/// The compiler family and version (major, minor, patch).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Compiler {
    #[default]
    Unknown,
    Gcc(u32, u32, u32),
    Clang(u32, u32, u32),
}

impl Compiler {
    /// The compiler named by `--compiler`: `gcc-MAJOR.MINOR.PATCH` or
    /// `clang-MAJOR.MINOR.PATCH` (the version `--version` prints; `__GNUC_MINOR__` and the
    /// like are its parts, so all three are needed).
    pub fn parse(s: &str) -> Option<Compiler> {
        let (family, v) = s.split_once('-')?;
        let mut it = v.split('.').map(|p| p.parse::<u32>().ok());
        let (a, b, c) = (it.next()??, it.next()??, it.next()??);
        if it.next().is_some() {
            return None;
        }
        match family {
            "gcc" => Some(Compiler::Gcc(a, b, c)),
            "clang" => Some(Compiler::Clang(a, b, c)),
            _ => None,
        }
    }

    /// As people name it: "GCC 13.2.1".
    pub fn name(&self) -> String {
        match self {
            Compiler::Unknown => "an unidentified compiler".to_string(),
            Compiler::Gcc(a, b, c) => format!("GCC {a}.{b}.{c}"),
            Compiler::Clang(a, b, c) => format!("clang {a}.{b}.{c}"),
        }
    }
}

/// What says which compiler built a unit (`Target::compiler`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CompilerBy {
    /// Whoever made the `Target` (a caller of the library that sets `compiler` itself).
    #[default]
    Told,
    /// Nothing of the unit's own: the one compiler the image names (`.comment`, the debug
    /// records of its units), which is an assumption about a unit that has no record: an
    /// object clang builds with `-Qn` or `-fno-ident` and without `-g` leaves no trace of its
    /// compiler, and neither does one built without `-g` whose `.comment` was stripped.  The
    /// results of the unit's functions name it (`verify::ASSUMED_COMPILER`).
    Image,
    /// The unit's own `DW_AT_producer`.
    Record,
    /// `--compiler`, of a unit that has no record of its own.
    CommandLine,
}

/// Target description for the preprocessor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Target {
    /// The compiler the unit is read as built by.  Of an image as a whole
    /// ([`Target::for_image`]): the one compiler its records name, Unknown where they name
    /// none or more than one (nothing says which unit is whose).
    pub compiler: Compiler,
    /// What says so.
    pub(crate) compiler_by: CompilerBy,
    /// ARMv6-M or ARMv8-M Baseline: Thumb-1 only.
    pub thumb1: bool,
    /// `Tag_CPU_arch` of the build attributes, e.g. "v7E-M", when recorded.
    pub arch: Option<String>,
    /// Optimisation recorded in debug info: `Some(false)` for `-O0`.
    pub optimize: Option<bool>,
    pub optimize_size: bool,
    /// `-std=` recorded in debug info, as a `__STDC_VERSION__` value.
    pub stdc_version: Option<u32>,
    /// Whether calls may rely on the hosted C library's contracts.
    pub hosted: Option<bool>,
    /// `-std=c..` or `-ansi` recorded (not `-std=gnu..`): `__STRICT_ANSI__`.
    pub strict_ansi: bool,
    pub hard_float: bool,
    /// `-ftrivial-auto-var-init=` recorded, where every unit that records its flags agrees
    /// (a unit without the option records `uninitialized`).
    pub auto_var_init: Option<super::AutoVarInit>,
    /// `-ffp-contract=` recorded (`-ffast-math` and `-Ofast` imply `fast`).
    pub fp_contract_flag: Option<super::FpContract>,
    /// `-mcmse` recorded (the ARMv8-M security extension's secure-state code): `Some(true)`
    /// when every unit that records its flags was built with it, `Some(false)` when they
    /// record their flags and one was not, None when none records its flags.
    pub cmse: Option<bool>,
    /// `-fsanitize=` recorded: `Some(true)` when a unit that records its flags was built
    /// with one, `Some(false)` when units record their flags and none was, None when none
    /// records its flags (what `__has_feature(address_sanitizer)` says depends on it).
    pub sanitize: Option<bool>,
    /// Whether an unsuffixed floating constant has type `float` (GCC's
    /// `-fsingle-precision-constant`) rather than `double` (C11 6.4.4.2p4), as the image's
    /// own records of the unit's options say: `Some(true)` where GCC recorded the option (the
    /// last of it and `-fno-single-precision-constant`), `Some(false)` where the options are
    /// recorded without it, None where they are not recorded, or where a compiler other
    /// than GCC recorded it (what that compiler makes of it is not something the image
    /// shows).  None is not_sure: the preprocessor makes it an atom of the unit (see
    /// `lex::Preprocessor::single_constants`).  Only the image's records decide it, never
    /// what cverif was told (`--options`, a compilation database).
    pub(crate) single_constant: Option<bool>,
    /// Whether `stdc_version` is known: recorded (`-std=`, or the language GCC names in its
    /// producer string), given to cverif, or the compiler's default where the unit's options
    /// are known.  `stdc_version` None is then a standard without `__STDC_VERSION__` (C89).
    pub std_known: bool,
    /// Whether `strict_ansi` is known (the unit's options are, or `-std=` was given).
    pub strict_ansi_known: bool,
    /// `__STDC_HOSTED__`: `-ffreestanding` (`Some(false)`) or not, where the unit's options are
    /// known or cverif was told; None where not known.  (`hosted` is what the verifier assumes
    /// of library functions, which `-fno-builtin` also turns off.)
    pub stdc_hosted: Option<bool>,
    /// What the rest of the unit's options say (`-fno-inline`, `-ffast-math`,
    /// `-fstack-protector`, `-fpic`, `-fsigned-char`, `-mfloat-abi=`, `-mno-unaligned-access`,
    /// `+nodsp`), where its options are known: recorded or given to cverif.  None where not.
    pub flags: Option<Flags>,
    /// The DSP extension (`__ARM_FEATURE_DSP`), as the build attributes or `--cpu` say; None
    /// where not known.
    pub dsp: Option<bool>,
    /// The floating-point unit the code may use (`__ARM_FP`, `__SOFTFP__`): `Absent` when the
    /// build attributes record no FP architecture (every unit was built for the soft-float
    /// ABI); None or `Unknown` where nothing says.
    pub fpu: Option<crate::thumb::arch::Fpu>,
    /// Unaligned accesses allowed (`__ARM_FEATURE_UNALIGNED`; `Tag_CPU_unaligned_access`,
    /// which `-mno-unaligned-access` clears); None where not known.
    pub unaligned_access: Option<bool>,
    /// Enumerations take the smallest type that fits (`__ARM_SIZEOF_MINIMAL_ENUM`), as the
    /// build attributes record; None where not known.
    pub short_enums: Option<bool>,
    /// The integer types the image's debug information records under the standard's type
    /// names (`int32_t`, `size_t`, newlib's `__int32_t`...), where every unit that records
    /// one agrees: (name, the type as C spells it).  They decide the type macros
    /// (`__INT32_TYPE__`...) instead of what the compiler is believed to choose (see
    /// `dwarf_types`).
    pub(crate) recorded_types: Vec<(String, &'static str)>,
    /// `wchar_t` is 2 bytes (`-fshort-wchar`), as the build attributes record
    /// (`Tag_ABI_PCS_wchar_t` 2); 4 where they record 4 or nothing (a unit that uses
    /// `wchar_t` records its size).
    pub(crate) short_wchar: bool,
    /// Of the C units the image's debug information describes (those of another language,
    /// rustc's or the assembler's, left out), how many record their options and how many
    /// there are: for the report, where the units' options are not all alike.
    pub(crate) c_units: (usize, usize),
}

/// What a unit's command-line options say beyond optimisation and the standard: the options
/// that change predefined macros.  Each is the last of its kind given (or the default).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Flags {
    /// `-fno-inline` (`__NO_INLINE__` even when optimising).
    pub no_inline: bool,
    /// `-fgnu89-inline` (`Some(true)`) or `-fno-gnu89-inline`.
    pub gnu89_inline: Option<bool>,
    /// `-ffast-math` or `-Ofast`, not undone (`__FAST_MATH__`).
    pub fast_math: bool,
    /// `-ffinite-math-only` (`__FINITE_MATH_ONLY__` 1).
    pub finite_math: bool,
    /// `-fno-math-errno` (`__NO_MATH_ERRNO__`).
    pub no_math_errno: bool,
    /// `-fstack-protector` (1), `-all` (2), `-strong` (3), `-explicit` (4); 0 for none.
    pub stack_protector: u8,
    /// `-fpic` (1) or `-fPIC` (2), also set by `-fpie` / `-fPIE`; 0 for none.
    pub pic: u8,
    /// `-fpie` or `-fPIE`.
    pub pie: bool,
    /// `-fsigned-char`: plain `char` is signed, against the ABI.
    pub signed_char: bool,
    /// `-mfloat-abi=`: "soft", "softfp" or "hard".
    pub float_abi: Option<String>,
    /// `-munaligned-access` (`Some(true)`) or `-mno-unaligned-access`.
    pub unaligned: Option<bool>,
    /// Architecture selected by `-mcpu=` or `-march=`.
    arch: Option<Arch>,
    /// Whether the selected CPU or architecture enables DSP instructions.
    pub dsp: Option<bool>,
    /// The unit selected by `-mfpu=` or by the core, before `-mfloat-abi=soft`.
    fpu: Option<Fpu>,
    /// `-fwrapv` (or `-fno-strict-overflow`), not undone by a later `-fno-wrapv` or
    /// `-fstrict-overflow`: signed `+`, `-`, `*` and negation wrap around instead of being
    /// undefined on overflow (unless `trapv` also holds).
    pub wrapv: bool,
    /// `-fwrapv-pointer` (or `-fno-strict-overflow`): pointer arithmetic wraps around.
    pub wrapv_pointer: bool,
    /// `-ftrapv`, not undone by a later `-fno-trapv`: signed overflow traps (GCC lets a
    /// later `-fwrapv` win over it, clang does not).
    pub trapv: bool,
    /// `-fno-delete-null-pointer-checks`: the compiler does not assume that a pointer that is
    /// dereferenced is not null (an object may lie at address 0).
    pub keep_null_pointer_checks: bool,
    /// `-fstrict-aliasing` (`Some(true)`) or `-fno-strict-aliasing` given explicitly.
    pub strict_aliasing: Option<bool>,
    /// The last `-O`, as a level: 0 for `-O0` (or none), 1 for `-O`, `-O1` and `-Og`, 2 for
    /// `-O2`, `-Os` and `-Oz`, 3 for `-O3` and `-Ofast`.
    pub opt_level: u8,
    /// `-fno-builtin`, not undone by a later `-fbuiltin`: no function of the C library is
    /// the compiler's built-in.
    pub no_builtin: bool,
    /// The functions `-fno-builtin-NAME` names (nothing undoes one).
    pub no_builtins: Vec<String>,
    /// `-fpack-struct` (`Some(0)`) or `-fpack-struct=N` (`Some(N)`, N one of 1, 2, 4, 8 and
    /// 16), where it is the only option of that family; None without one.
    pub pack_struct: Option<u32>,
    /// Options of the `-fpack-struct` family that are not read: more than one of them (GCC
    /// and clang combine them differently), `-fno-pack-struct`, or a value that is none of
    /// those.
    pub pack_struct_unread: bool,
}

impl Flags {
    /// Read the options `args` (only those that start with `-` matter), in order.
    pub fn parse<S: AsRef<str>>(args: &[S]) -> Flags {
        Self::parse_for(args, Compiler::Unknown)
    }

    fn parse_for<S: AsRef<str>>(args: &[S], compiler: Compiler) -> Flags {
        let mut f = Flags::default();
        let (mut cpu, mut arch) = (None, None);
        for a in args.iter().map(AsRef::as_ref) {
            match a {
                "-fno-inline" => f.no_inline = true,
                "-finline" => f.no_inline = false,
                "-fgnu89-inline" => f.gnu89_inline = Some(true),
                "-fno-gnu89-inline" => f.gnu89_inline = Some(false),
                "-ffast-math" => (f.fast_math, f.finite_math, f.no_math_errno) = (true, true, true),
                "-Ofast" => (f.fast_math, f.finite_math, f.no_math_errno, f.opt_level) = (true, true, true, 3),
                "-fno-fast-math" => (f.fast_math, f.finite_math, f.no_math_errno) = (false, false, false),
                "-ffinite-math-only" => f.finite_math = true,
                "-fno-finite-math-only" => (f.finite_math, f.fast_math) = (false, false),
                "-fno-math-errno" => f.no_math_errno = true,
                "-fmath-errno" => (f.no_math_errno, f.fast_math) = (false, false),
                "-fno-unsafe-math-optimizations"
                | "-fsigned-zeros"
                | "-ftrapping-math"
                | "-frounding-math"
                | "-fsignaling-nans"
                | "-fno-associative-math"
                | "-fno-reciprocal-math" => f.fast_math = false,
                "-fstack-protector" => f.stack_protector = 1,
                "-fstack-protector-all" => f.stack_protector = 2,
                "-fstack-protector-strong" => f.stack_protector = 3,
                "-fstack-protector-explicit" => f.stack_protector = 4,
                "-fno-stack-protector" => f.stack_protector = 0,
                "-fpic" => (f.pic, f.pie) = (1, false),
                "-fPIC" => (f.pic, f.pie) = (2, false),
                "-fpie" => (f.pic, f.pie) = (1, true),
                "-fPIE" => (f.pic, f.pie) = (2, true),
                "-fno-pic" | "-fno-PIC" | "-fno-pie" | "-fno-PIE" => (f.pic, f.pie) = (0, false),
                "-fsigned-char" | "-fno-unsigned-char" => f.signed_char = true,
                "-funsigned-char" | "-fno-signed-char" => f.signed_char = false,
                "-munaligned-access" => f.unaligned = Some(true),
                "-mno-unaligned-access" => f.unaligned = Some(false),
                "-msoft-float" => f.float_abi = Some("soft".into()),
                "-mhard-float" => f.float_abi = Some("hard".into()),
                // (-fno-strict-overflow is -fwrapv -fwrapv-pointer, -fstrict-overflow undoes
                // both, in GCC and in clang 20 and later.  GCC lets the last of -fwrapv and
                // -ftrapv win, clang lets -ftrapv win wherever it is: `trapv` is any -ftrapv
                // not undone by -fno-trapv, which is refused either way.)
                "-fwrapv" => f.wrapv = true,
                "-fno-wrapv" => f.wrapv = false,
                "-fwrapv-pointer" => f.wrapv_pointer = true,
                "-fno-wrapv-pointer" => f.wrapv_pointer = false,
                "-fno-strict-overflow" => (f.wrapv, f.wrapv_pointer) = (true, true),
                "-fstrict-overflow" => (f.wrapv, f.wrapv_pointer) = (false, false),
                "-ftrapv" => f.trapv = true,
                "-fno-trapv" => f.trapv = false,
                "-fno-delete-null-pointer-checks" => f.keep_null_pointer_checks = true,
                "-fdelete-null-pointer-checks" => f.keep_null_pointer_checks = false,
                "-fstrict-aliasing" => f.strict_aliasing = Some(true),
                "-fno-strict-aliasing" => f.strict_aliasing = Some(false),
                "-fno-builtin" => f.no_builtin = true,
                "-fbuiltin" => f.no_builtin = false,
                "-O0" => f.opt_level = 0,
                "-O" | "-O1" | "-Og" => f.opt_level = 1,
                "-O2" | "-Os" | "-Oz" => f.opt_level = 2,
                "-O3" => f.opt_level = 3,
                // (`-fno-pack-struct` before any of them undoes nothing.)
                "-fno-pack-struct" => f.pack_struct_unread |= f.pack_struct.is_some(),
                "-fpack-struct" => {
                    f.pack_struct_unread |= f.pack_struct.is_some();
                    f.pack_struct = Some(0);
                }
                _ => {
                    if let Some(n) = a.strip_prefix("-fpack-struct=") {
                        f.pack_struct_unread |= f.pack_struct.is_some() || !matches!(n, "1" | "2" | "4" | "8" | "16");
                        f.pack_struct = Some(n.parse().unwrap_or(0));
                    } else if let Some(n) = a
                        .strip_prefix("-O")
                        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    {
                        f.opt_level = n.parse::<u32>().map_or(3, |n| n.min(3) as u8);
                    } else if let Some(name) = a.strip_prefix("-fno-builtin-") {
                        f.no_builtins.push(name.to_string());
                    } else if let Some(v) = a.strip_prefix("-mfloat-abi=") {
                        f.float_abi = Some(v.to_string());
                    } else if let Some(v) = a.strip_prefix("-mfpu=") {
                        f.fpu = (v != "auto").then(|| Profile::UNKNOWN.with_fpu(v).map_or(Fpu::Unknown, |p| p.fpu));
                    } else if let Some(v) = a.strip_prefix("-mcpu=") {
                        cpu = Some(v);
                    } else if let Some(v) = a.strip_prefix("-march=") {
                        arch = Some(v);
                    }
                }
            }
        }
        // GCC records both the CPU and its effective -march, including
        // extensions. Clang uses -mcpu when both are given.
        let name = match compiler {
            Compiler::Gcc(..) => arch.or(cpu),
            Compiler::Clang(..) => cpu.or(arch),
            Compiler::Unknown if cpu.is_some() && arch.is_some() => None,
            Compiler::Unknown => cpu.or(arch),
        };
        if let Some(mut p) = name.and_then(compile_profile) {
            f.arch = p.arch;
            f.dsp = Some(p.dsp);
            // Under the soft ABI GCC omits the FP extension from the
            // recorded -march. Older releases still test the CPU's
            // FPU when defining __ARM_FEATURE_FMA.
            if p.fpu == Fpu::Unknown && matches!(compiler, Compiler::Gcc(..)) {
                p.fpu = cpu
                    .and_then(compile_profile)
                    .filter(|c| c.arch == p.arch)
                    .map_or(Fpu::Absent, |c| c.fpu);
            }
            if p.fpu != Fpu::Unknown {
                f.fpu.get_or_insert(p.fpu);
            }
        }
        f
    }
}

/// The compiler's target for a translation unit. This changes the
/// predefined macros only. The executor still uses the image's profile.
fn compile_profile(name: &str) -> Option<Profile> {
    let mut parts = name.split('+');
    let mut p = Profile::from_cpu(parts.next()?).ok()?;
    p.fpu = match p.core {
        Some(Core::M4) => Fpu::Present {
            double: false,
            v8: false,
        },
        Some(Core::M7) => Fpu::Present { double: true, v8: true },
        Some(Core::M33 | Core::M35P) => Fpu::Present {
            double: false,
            v8: true,
        },
        _ => p.fpu,
    };
    for ext in parts {
        match ext {
            "dsp" => p.dsp = true,
            "nodsp" => p.dsp = false,
            "nofp" => p.fpu = Fpu::Absent,
            "fp" | "fpv5" | "nofp.dp" => {
                p.fpu = Fpu::Present {
                    double: false,
                    v8: ext != "fp" || p.arch == Some(Arch::V8MMain),
                };
            }
            "fp.dp" => p.fpu = Fpu::Present { double: true, v8: true },
            _ => return None,
        }
    }
    Some(p)
}

/// What a predefined macro is, for a target: defined with a value, not defined, or not known
/// (with what decides it, for the message that refuses an `#if` that depends on it).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Def {
    Val(String),
    Undef,
    Unknown(&'static str),
}

fn val(v: impl std::fmt::Display) -> Def {
    Def::Val(v.to_string())
}

fn flag(on: bool) -> Def {
    if on { val(1) } else { Def::Undef }
}

/// The macros [`Target::option_macros`] and [`Target::arm_macros`] decide: also what
/// [`Target::undecided`] may name.
const OPTION_HINT: &str = "the image does not record the unit's options (no -g, or clang without \
                           -grecord-command-line): give them with --options, e.g. --options \"-Os -std=gnu11\"";

impl Target {
    /// What the source was read as, for the report: the image's own records decide which
    /// compiler's predefined macros the preprocessor provides, and so which branches of
    /// `#ifdef __clang__` and the like are verified.  Those records are not authenticated.
    pub fn describe(&self) -> String {
        let compiler = match self.compiler {
            Compiler::Unknown => {
                "an unidentified compiler (an #if that depends on which one is not_sure, read both ways: --compiler)"
                    .to_string()
            }
            c => c.name(),
        };
        let mut s = format!(
            "{compiler}, {}",
            self.arch
                .as_deref()
                .unwrap_or(if self.thumb1 { "Thumb-1" } else { "Thumb-2" })
        );
        match self.optimize {
            Some(false) => s.push_str(", not optimising"),
            Some(true) if self.optimize_size => s.push_str(", optimising for size"),
            Some(true) => s.push_str(", optimising"),
            None => match self.c_units {
                (0, _) => s.push_str(
                    ", options not recorded (an #if that depends on them is not_sure, read both ways: --options)",
                ),
                (r, n) if r == n => {
                    s.push_str(", options recorded by every unit, not all alike (each unit is read with its own)")
                }
                (r, n) => s.push_str(&format!(
                    ", options recorded by {r} of {n} units (each is read with its own; in the others an #if \
                     that depends on them is not_sure, read both ways: --options)"
                )),
            },
        }
        if let Some(v) = self.stdc_version {
            s.push_str(&format!(", __STDC_VERSION__ {v}"));
        }
        match self.hosted {
            Some(true) => s.push_str(", hosted (library functions keep their standard contracts)"),
            Some(false) if self.stdc_hosted == Some(true) => s.push_str(", hosted with builtins disabled"),
            Some(false) => s.push_str(", freestanding"),
            None => {}
        }
        if self.hard_float {
            s.push_str(", hard float");
        }
        if let Some(f) = &self.flags {
            if f.wrapv {
                s.push_str(", -fwrapv (signed overflow wraps around)");
            }
            if f.signed_char {
                s.push_str(", -fsigned-char (plain char is signed)");
            }
        }
        if let Some(v) = self.feature_cmse() {
            s.push_str(&format!(", __ARM_FEATURE_CMSE {v}"));
        }
        s
    }

    /// The value of `__ARM_FEATURE_CMSE`, as GCC and clang predefine it: 1 for every ARMv8-M
    /// core (Baseline, Mainline, v8.1-M), 3 when the unit was also built with `-mcmse`; not
    /// defined for older cores.  Whether a unit was built with `-mcmse` is known only from its
    /// recorded flags (the producer string of `-g`, or `-grecord-gcc-switches`) or its options
    /// as given: without them this says 1, but the predefined macro is not known (see
    /// `arm_macros`).
    pub fn feature_cmse(&self) -> Option<u32> {
        let v8m = match self.flags.as_ref().and_then(|f| f.arch) {
            Some(a) => matches!(a, Arch::V8MBase | Arch::V8MMain),
            None => matches!(
                self.arch.as_deref(),
                Some("v8-M.baseline" | "v8-M.mainline" | "v8.1-M.mainline")
            ),
        };
        v8m.then_some(if self.cmse == Some(true) { 3 } else { 1 })
    }
}

/// Macros every ARM bare-metal compiler defines the same way, with GCC's choice of types.
const COMMON: &str = "\
#define __APCS_32__ 1\n\
#define __ARM_SIZEOF_WCHAR_T 4\n\
#define __ATOMIC_ACQUIRE 2\n\
#define __ATOMIC_ACQ_REL 4\n\
#define __ATOMIC_CONSUME 1\n\
#define __ATOMIC_RELAXED 0\n\
#define __ATOMIC_RELEASE 3\n\
#define __ATOMIC_SEQ_CST 5\n\
#define __BIGGEST_ALIGNMENT__ 8\n\
#define __CHAR16_TYPE__ short unsigned int\n\
#define __CHAR32_TYPE__ long unsigned int\n\
#define __CHAR8_TYPE__ unsigned char\n\
#define __DBL_DECIMAL_DIG__ 17\n\
#define __DBL_DENORM_MIN__ ((double)4.9406564584124654e-324L)\n\
#define __DBL_DIG__ 15\n\
#define __DBL_EPSILON__ ((double)2.2204460492503131e-16L)\n\
#define __DBL_MANT_DIG__ 53\n\
#define __DBL_MAX_10_EXP__ 308\n\
#define __DBL_MAX_EXP__ 1024\n\
#define __DBL_MAX__ ((double)1.7976931348623157e+308L)\n\
#define __DBL_MIN_10_EXP__ (-307)\n\
#define __DBL_MIN_EXP__ (-1021)\n\
#define __DBL_MIN__ ((double)2.2250738585072014e-308L)\n\
#define __DBL_NORM_MAX__ ((double)1.7976931348623157e+308L)\n\
#define __DECIMAL_DIG__ 17\n\
#define __ELF__ 1\n\
#define __FLOAT_WORD_ORDER__ __ORDER_LITTLE_ENDIAN__\n\
#define __FLT_DECIMAL_DIG__ 9\n\
#define __FLT_DENORM_MIN__ 1.4012984643248171e-45F\n\
#define __FLT_DIG__ 6\n\
#define __FLT_EPSILON__ 1.1920928955078125e-7F\n\
#define __FLT_EVAL_METHOD_TS_18661_3__ 0\n\
#define __FLT_EVAL_METHOD__ 0\n\
#define __FLT_MANT_DIG__ 24\n\
#define __FLT_MAX_10_EXP__ 38\n\
#define __FLT_MAX_EXP__ 128\n\
#define __FLT_MAX__ 3.4028234663852886e+38F\n\
#define __FLT_MIN_10_EXP__ (-37)\n\
#define __FLT_MIN_EXP__ (-125)\n\
#define __FLT_MIN__ 1.1754943508222875e-38F\n\
#define __FLT_NORM_MAX__ 3.4028234663852886e+38F\n\
#define __FLT_RADIX__ 2\n\
#define __INT16_C(c) c\n\
#define __INT16_MAX__ 0x7fff\n\
#define __INT16_TYPE__ short int\n\
#define __INT32_C(c) c ## L\n\
#define __INT32_MAX__ 0x7fffffffL\n\
#define __INT64_C(c) c ## LL\n\
#define __INT64_MAX__ 0x7fffffffffffffffLL\n\
#define __INT64_TYPE__ long long int\n\
#define __INT8_C(c) c\n\
#define __INT8_MAX__ 0x7f\n\
#define __INT8_TYPE__ signed char\n\
#define __INTMAX_C(c) c ## LL\n\
#define __INTMAX_MAX__ 0x7fffffffffffffffLL\n\
#define __INTMAX_TYPE__ long long int\n\
#define __INTMAX_WIDTH__ 64\n\
#define __INTPTR_MAX__ 0x7fffffff\n\
#define __INTPTR_WIDTH__ 32\n\
#define __INT_FAST16_MAX__ 0x7fffffff\n\
#define __INT_FAST16_TYPE__ int\n\
#define __INT_FAST16_WIDTH__ 32\n\
#define __INT_FAST32_MAX__ 0x7fffffff\n\
#define __INT_FAST32_TYPE__ int\n\
#define __INT_FAST32_WIDTH__ 32\n\
#define __INT_FAST64_MAX__ 0x7fffffffffffffffLL\n\
#define __INT_FAST64_TYPE__ long long int\n\
#define __INT_FAST64_WIDTH__ 64\n\
#define __INT_FAST8_MAX__ 0x7fffffff\n\
#define __INT_FAST8_TYPE__ int\n\
#define __INT_FAST8_WIDTH__ 32\n\
#define __INT_LEAST16_MAX__ 0x7fff\n\
#define __INT_LEAST16_TYPE__ short int\n\
#define __INT_LEAST16_WIDTH__ 16\n\
#define __INT_LEAST32_MAX__ 0x7fffffffL\n\
#define __INT_LEAST32_TYPE__ long int\n\
#define __INT_LEAST32_WIDTH__ 32\n\
#define __INT_LEAST64_MAX__ 0x7fffffffffffffffLL\n\
#define __INT_LEAST64_TYPE__ long long int\n\
#define __INT_LEAST64_WIDTH__ 64\n\
#define __INT_LEAST8_MAX__ 0x7f\n\
#define __INT_LEAST8_TYPE__ signed char\n\
#define __INT_LEAST8_WIDTH__ 8\n\
#define __INT_WIDTH__ 32\n\
#define __LDBL_DECIMAL_DIG__ 17\n\
#define __LDBL_DENORM_MIN__ 4.9406564584124654e-324L\n\
#define __LDBL_DIG__ 15\n\
#define __LDBL_EPSILON__ 2.2204460492503131e-16L\n\
#define __LDBL_MANT_DIG__ 53\n\
#define __LDBL_MAX_10_EXP__ 308\n\
#define __LDBL_MAX_EXP__ 1024\n\
#define __LDBL_MAX__ 1.7976931348623157e+308L\n\
#define __LDBL_MIN_10_EXP__ (-307)\n\
#define __LDBL_MIN_EXP__ (-1021)\n\
#define __LDBL_MIN__ 2.2250738585072014e-308L\n\
#define __LDBL_NORM_MAX__ 1.7976931348623157e+308L\n\
#define __LONG_LONG_WIDTH__ 64\n\
#define __LONG_WIDTH__ 32\n\
#define __ORDER_PDP_ENDIAN__ 3412\n\
#define __PTRDIFF_MAX__ 0x7fffffff\n\
#define __PTRDIFF_WIDTH__ 32\n\
#define __REGISTER_PREFIX__ \n\
#define __SCHAR_MAX__ 0x7f\n\
#define __SCHAR_WIDTH__ 8\n\
#define __SHRT_MAX__ 0x7fff\n\
#define __SHRT_WIDTH__ 16\n\
#define __SIG_ATOMIC_MAX__ 0x7fffffff\n\
#define __SIG_ATOMIC_MIN__ (-__SIG_ATOMIC_MAX__ - 1)\n\
#define __SIG_ATOMIC_TYPE__ int\n\
#define __SIG_ATOMIC_WIDTH__ 32\n\
#define __SIZEOF_DOUBLE__ 8\n\
#define __SIZEOF_FLOAT__ 4\n\
#define __SIZEOF_LONG_DOUBLE__ 8\n\
#define __SIZEOF_PTRDIFF_T__ 4\n\
#define __SIZEOF_WCHAR_T__ 4\n\
#define __SIZEOF_WINT_T__ 4\n\
#define __SIZE_MAX__ 0xffffffffU\n\
#define __SIZE_WIDTH__ 32\n\
#define __THUMBEL__ 1\n\
#define __UINT16_C(c) c\n\
#define __UINT16_MAX__ 0xffff\n\
#define __UINT16_TYPE__ short unsigned int\n\
#define __UINT32_C(c) c ## UL\n\
#define __UINT32_MAX__ 0xffffffffUL\n\
#define __UINT64_C(c) c ## ULL\n\
#define __UINT64_MAX__ 0xffffffffffffffffULL\n\
#define __UINT64_TYPE__ long long unsigned int\n\
#define __UINT8_C(c) c\n\
#define __UINT8_MAX__ 0xff\n\
#define __UINT8_TYPE__ unsigned char\n\
#define __UINTMAX_C(c) c ## ULL\n\
#define __UINTMAX_MAX__ 0xffffffffffffffffULL\n\
#define __UINTMAX_TYPE__ long long unsigned int\n\
#define __UINTPTR_MAX__ 0xffffffffU\n\
#define __UINT_FAST16_MAX__ 0xffffffffU\n\
#define __UINT_FAST16_TYPE__ unsigned int\n\
#define __UINT_FAST32_MAX__ 0xffffffffU\n\
#define __UINT_FAST32_TYPE__ unsigned int\n\
#define __UINT_FAST64_MAX__ 0xffffffffffffffffULL\n\
#define __UINT_FAST64_TYPE__ long long unsigned int\n\
#define __UINT_FAST8_MAX__ 0xffffffffU\n\
#define __UINT_FAST8_TYPE__ unsigned int\n\
#define __UINT_LEAST16_MAX__ 0xffff\n\
#define __UINT_LEAST16_TYPE__ short unsigned int\n\
#define __UINT_LEAST32_MAX__ 0xffffffffUL\n\
#define __UINT_LEAST32_TYPE__ long unsigned int\n\
#define __UINT_LEAST64_MAX__ 0xffffffffffffffffULL\n\
#define __UINT_LEAST64_TYPE__ long long unsigned int\n\
#define __UINT_LEAST8_MAX__ 0xff\n\
#define __UINT_LEAST8_TYPE__ unsigned char\n\
#define __USER_LABEL_PREFIX__ \n\
#define __VFP_FP__ 1\n\
#define __WCHAR_MAX__ 0xffffffffU\n\
#define __WCHAR_MIN__ 0U\n\
#define __WCHAR_TYPE__ unsigned int\n\
#define __WCHAR_WIDTH__ 32\n\
#define __WINT_MAX__ 0xffffffffU\n\
#define __WINT_MIN__ 0U\n\
#define __WINT_TYPE__ unsigned int\n\
#define __WINT_WIDTH__ 32\n\
";

/// Where clang's choices differ from GCC's (also used when the compiler is unknown, as the
/// built-in headers always did: `int32_t` is `int`).
const CLANG_TYPES: &str = "\
#define __INT32_TYPE__ int\n\
#define __UINT32_TYPE__ unsigned int\n\
#define __INT_LEAST32_TYPE__ int\n\
#define __UINT_LEAST32_TYPE__ unsigned int\n\
#define __INT32_MAX__ 2147483647\n\
#define __UINT32_MAX__ 4294967295U\n\
#define __INT_LEAST32_MAX__ 2147483647\n\
#define __UINT_LEAST32_MAX__ 4294967295U\n\
#define __INT32_C(c) c\n\
#define __UINT32_C(c) c ## U\n\
#define __INT_FAST8_TYPE__ signed char\n\
#define __UINT_FAST8_TYPE__ unsigned char\n\
#define __INT_FAST8_MAX__ 127\n\
#define __UINT_FAST8_MAX__ 255\n\
#define __INT_FAST8_WIDTH__ 8\n\
#define __INT_FAST16_TYPE__ short\n\
#define __UINT_FAST16_TYPE__ unsigned short\n\
#define __INT_FAST16_MAX__ 32767\n\
#define __UINT_FAST16_MAX__ 65535\n\
#define __INT_FAST16_WIDTH__ 16\n\
#define __CHAR32_TYPE__ unsigned int\n\
#define __WINT_TYPE__ int\n\
#define __WINT_MAX__ 2147483647\n\
#define __WINT_MIN__ (-__WINT_MAX__ - 1)\n";

/// The type macros (`__INT32_TYPE__`, `__SIZE_TYPE__`...) of each family, and the standard's
/// type names (with newlib's spelling) that name the type it defines.
const TYPE_FAMILIES: &[(&str, &[&str])] = &[
    ("INT8", &["int8_t", "__int8_t"]),
    ("UINT8", &["uint8_t", "__uint8_t"]),
    ("INT16", &["int16_t", "__int16_t"]),
    ("UINT16", &["uint16_t", "__uint16_t"]),
    ("INT32", &["int32_t", "__int32_t"]),
    ("UINT32", &["uint32_t", "__uint32_t"]),
    ("INT64", &["int64_t", "__int64_t"]),
    ("UINT64", &["uint64_t", "__uint64_t"]),
    ("INT_LEAST8", &["int_least8_t", "__int_least8_t"]),
    ("UINT_LEAST8", &["uint_least8_t", "__uint_least8_t"]),
    ("INT_LEAST16", &["int_least16_t", "__int_least16_t"]),
    ("UINT_LEAST16", &["uint_least16_t", "__uint_least16_t"]),
    ("INT_LEAST32", &["int_least32_t", "__int_least32_t"]),
    ("UINT_LEAST32", &["uint_least32_t", "__uint_least32_t"]),
    ("INT_LEAST64", &["int_least64_t", "__int_least64_t"]),
    ("UINT_LEAST64", &["uint_least64_t", "__uint_least64_t"]),
    ("INT_FAST8", &["int_fast8_t", "__int_fast8_t"]),
    ("UINT_FAST8", &["uint_fast8_t", "__uint_fast8_t"]),
    ("INT_FAST16", &["int_fast16_t", "__int_fast16_t"]),
    ("UINT_FAST16", &["uint_fast16_t", "__uint_fast16_t"]),
    ("INT_FAST32", &["int_fast32_t", "__int_fast32_t"]),
    ("UINT_FAST32", &["uint_fast32_t", "__uint_fast32_t"]),
    ("INT_FAST64", &["int_fast64_t", "__int_fast64_t"]),
    ("UINT_FAST64", &["uint_fast64_t", "__uint_fast64_t"]),
    ("INTPTR", &["intptr_t", "__intptr_t"]),
    ("UINTPTR", &["uintptr_t", "__uintptr_t"]),
    ("INTMAX", &["intmax_t", "__intmax_t"]),
    ("UINTMAX", &["uintmax_t", "__uintmax_t"]),
    ("SIZE", &["size_t"]),
    ("PTRDIFF", &["ptrdiff_t"]),
    ("WCHAR", &["wchar_t"]),
    ("WINT", &["wint_t"]),
    ("CHAR16", &["char16_t"]),
    ("CHAR32", &["char32_t"]),
];

/// An integer type as the debug information names it (`long int`, `unsigned`, `long long
/// unsigned int`), checked against its size and encoding on this ABI (char 1 byte, short 2,
/// int and long 4, long long 8; plain char unsigned): the type as C spells it, or None
/// where the record is not one of the standard integer types or does not fit.
pub(crate) fn c_integer_type(name: &str, size: u8, encoding: u8) -> Option<&'static str> {
    let (mut unsigned, mut signed, mut short, mut long, mut int, mut char) = (0, 0, 0, 0, 0, 0);
    for w in name.split_whitespace() {
        match w {
            "unsigned" => unsigned += 1,
            "signed" => signed += 1,
            "short" => short += 1,
            "long" => long += 1,
            "int" => int += 1,
            "char" => char += 1,
            _ => return None,
        }
    }
    if unsigned + signed > 1 || int > 1 || char > 1 || short > 1 || long > 2 || (short > 0 && long > 0) {
        return None;
    }
    let (spelled, bytes, is_unsigned) = match (char, short, long) {
        (1, 0, 0) if int == 0 => match (signed, unsigned) {
            (1, 0) => ("signed char", 1, false),
            (0, 1) => ("unsigned char", 1, true),
            _ => ("char", 1, true),
        },
        (0, 1, 0) => (
            if unsigned == 1 {
                "short unsigned int"
            } else {
                "short int"
            },
            2,
            unsigned == 1,
        ),
        (0, 0, 1) => (
            if unsigned == 1 { "long unsigned int" } else { "long int" },
            4,
            unsigned == 1,
        ),
        (0, 0, 2) => (
            if unsigned == 1 {
                "long long unsigned int"
            } else {
                "long long int"
            },
            8,
            unsigned == 1,
        ),
        (0, 0, 0) if int + signed + unsigned > 0 => {
            (if unsigned == 1 { "unsigned int" } else { "int" }, 4, unsigned == 1)
        }
        _ => return None,
    };
    let enc_unsigned = match encoding {
        0x07 | 0x08 => true,
        0x05 | 0x06 => false,
        _ => return None,
    };
    (bytes == size && enc_unsigned == is_unsigned).then_some(spelled)
}

/// The integer types the compile units record under the standard's type names, where every
/// unit that records the name agrees (see `Target::recorded_types`).
fn recorded_types(units: &[crate::lines::CompUnit]) -> Vec<(String, &'static str)> {
    let wanted: std::collections::HashSet<&str> = TYPE_FAMILIES.iter().flat_map(|f| f.1.iter().copied()).collect();
    let mut seen: std::collections::BTreeMap<String, Option<&'static str>> = std::collections::BTreeMap::new();
    for u in units {
        for (name, base, size, enc) in &u.typedefs {
            if !wanted.contains(name.as_str()) {
                continue;
            }
            let t = c_integer_type(base, *size, *enc);
            let e = seen.entry(name.clone()).or_insert(t);
            if *e != t {
                *e = None;
            }
        }
    }
    seen.into_iter().filter_map(|(n, t)| Some((n, t?))).collect()
}

/// The type macros of each family whose type the image records (`recorded`), with the
/// macros that go with them where `defined` (the predefined text so far) has them: the
/// maximum (and minimum), the width, the constant macro.  As preprocessor text.
fn dwarf_types(recorded: &[(String, &'static str)], defined: &str) -> String {
    use std::fmt::Write;
    let mut o = String::new();
    for (family, names) in TYPE_FAMILIES {
        let Some(ty) = names
            .iter()
            .find_map(|n| recorded.iter().find(|r| r.0 == *n).map(|r| r.1))
        else {
            continue;
        };
        let unsigned = ty.contains("unsigned") || ty == "char";
        let bits: u32 = match ty {
            "char" | "signed char" | "unsigned char" => 8,
            "short int" | "short unsigned int" => 16,
            "long long int" | "long long unsigned int" => 64,
            _ => 32,
        };
        let suffix = match ty {
            "unsigned int" => "U",
            "long int" => "L",
            "long unsigned int" => "UL",
            "long long int" => "LL",
            "long long unsigned int" => "ULL",
            _ => "",
        };
        let max: u64 = if unsigned {
            u64::MAX >> (64 - bits)
        } else {
            u64::MAX >> (65 - bits)
        };
        let has = |m: &str| defined.contains(&format!("#define {m} ")) || defined.contains(&format!("#define {m}("));
        let mut def = |m: String, v: String| {
            let _ = writeln!(o, "#undef {m}\n#define {m} {v}");
        };
        def(format!("__{family}_TYPE__"), ty.to_string());
        let mx = if *family == "SIZE" {
            "__SIZE_MAX__".to_string()
        } else {
            format!("__{family}_MAX__")
        };
        if has(&mx) {
            def(mx.clone(), format!("{max:#x}{suffix}"));
        }
        let mn = format!("__{family}_MIN__");
        if has(&mn) {
            def(
                mn,
                if unsigned {
                    format!("0{}", if suffix.is_empty() { "U" } else { suffix })
                } else {
                    format!("(-{mx} - 1)")
                },
            );
        }
        let w = format!("__{family}_WIDTH__");
        if has(&w) {
            def(w, bits.to_string());
        }
        let c = format!("__{family}_C");
        if has(&c) {
            let _ = writeln!(
                o,
                "#undef {c}\n#define {c}(c) {}",
                if suffix.is_empty() {
                    "c".to_string()
                } else {
                    format!("c ## {suffix}")
                }
            );
        }
    }
    o
}

/// Macros whose value is the compiler's own choice, which neither the ABI nor the image
/// fixes: whether 64-bit atomics are lock-free (`__GCC_ATOMIC_LLONG_LOCK_FREE`; no
/// M-profile core has a 64-bit exclusive pair, and the compilers say so differently), the
/// value `__atomic_test_and_set` stores, whether the compiler claims IEEE 754 conformance
/// (`__GCC_IEC_559`, which turns on `__STDC_IEC_559__`), the C++ ABI version.  not_sure: an
/// `#if` that depends on one is read both ways.  (The other predefined constants are the
/// ABI's: the AAPCS's sizes, alignments and floating-point formats, ELF's names; or the
/// build attributes': see `arm_macros`.)
fn compiler_constants() -> Vec<(&'static str, Def)> {
    const WHY: &str = "the compiler's own choice: only the compiler knows (not_sure)";
    [
        "__GCC_ATOMIC_LLONG_LOCK_FREE",
        "__GCC_ATOMIC_TEST_AND_SET_TRUEVAL",
        "__GCC_IEC_559",
        "__GCC_IEC_559_COMPLEX",
        "__GXX_ABI_VERSION",
    ]
    .into_iter()
    .map(|n| (n, Def::Unknown(WHY)))
    .collect()
}

/// The predefined macros that name a type GCC and clang choose differently (`int32_t` is
/// `long` for GCC and `int` for clang): those of `CLANG_TYPES`.
pub(crate) fn compiler_type_macros() -> impl Iterator<Item = &'static str> {
    CLANG_TYPES
        .lines()
        .filter_map(|l| l.strip_prefix("#define ")?.split([' ', '(']).next())
}

/// The first `a.b.c` version number in `s`.
fn version(s: &str) -> Option<(u32, u32, u32)> {
    s.split(|c: char| !(c.is_ascii_digit() || c == '.')).find_map(|w| {
        let mut it = w.split('.');
        let v = (
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
        );
        it.next().is_none().then_some(v)
    })
}

fn compiler_of(text: &str) -> Compiler {
    if let Some(i) = text.find("clang version ") {
        return match version(&text[i..]) {
            Some((a, b, c)) => Compiler::Clang(a, b, c),
            None => Compiler::Unknown,
        };
    }
    // ".comment": "GCC: (vendor text) 13.2.1 20231009"; producer: "GNU C17 13.2.1 20231009 -mcpu=...".
    let rest = if let Some(i) = text.find("GCC: (") {
        text[i..].split_once(')').map(|x| x.1)
    } else if let Some(i) = text.find("GNU C") {
        text[i + 5..].split_once(' ').map(|x| x.1)
    } else {
        None
    };
    match rest.and_then(version) {
        Some((a, b, c)) => Compiler::Gcc(a, b, c),
        None => Compiler::Unknown,
    }
}

/// The one compiler the texts `texts` name (producer strings, the strings of `.comment`
/// joined by "; "): Unknown where they name none, or more than one (two families, or two
/// versions of one: nothing then says which built what).
pub(crate) fn sole_compiler<'a>(texts: impl Iterator<Item = &'a str>) -> Compiler {
    let mut found = Compiler::Unknown;
    for c in texts.flat_map(|t| t.split("; ")).map(compiler_of) {
        if c == Compiler::Unknown {
            continue;
        }
        if found != Compiler::Unknown && found != c {
            return Compiler::Unknown;
        }
        found = c;
    }
    found
}

/// Whether a compile unit's `DW_AT_language` says it is not C: Rust (0x1c), assembly
/// (`DW_LANG_Mips_Assembler`, 0x8001, which GNU as records), C++ (0x04, 0x19, 0x1a, 0x21).
/// A unit with any other value, or none, may be C.
fn not_c(language: Option<u16>) -> bool {
    matches!(language, Some(0x1c | 0x8001 | 0x04 | 0x19 | 0x1a | 0x21))
}

/// The GCC version a compile unit's own `DW_AT_producer` names, where it is GCC's C front
/// end's ("GNU C11 13.3.1 20240614 -mthumb ..."): None for any other producer (clang,
/// rustc, GCC's assembler or C++ or LTO front ends) and where it names no version.
pub(crate) fn producer_gcc(producer: &str) -> Option<(u32, u32, u32)> {
    let rest = producer.strip_prefix("GNU C")?;
    if !rest.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    match compiler_of(producer) {
        Compiler::Gcc(a, b, c) => Some((a, b, c)),
        _ => None,
    }
}

/// The compiler a compile unit's own `DW_AT_producer` names (GCC's C front end, or clang),
/// Unknown where it names none of them.
pub(crate) fn producer_compiler(producer: &str) -> Compiler {
    match producer_gcc(producer) {
        Some((a, b, c)) => Compiler::Gcc(a, b, c),
        None if producer.contains("clang version ") => compiler_of(producer),
        None => Compiler::Unknown,
    }
}

/// Whether this GCC gives a structure or union that holds an array of `char`, `signed
/// char` or `unsigned char` the alias set of a character type (see
/// `ast::Program::typeless`), None where the version does not tell.
///
/// GCC does so from 15.1 and from 14.3 (the rule of C2Y, in `c_build_array_type`: commit
/// "c: detect variably-modified types", on the 14 branch since 22 March 2025), and not
/// before: 14.2 and every earlier release tell the members of such a structure from an
/// object of another type by the structure's type, and keep a value across a store to
/// one.  (Measured: 7.4, 8.5, 9.3, 10.3, 11.4, 12.2, 12.4, 12.5, 13.2, 13.3, 13.4, 14.1 and
/// 14.2 keep it; 14.3, 15.1, 15.2, 15.3 and 16.2 read it again; whatever `-std`.)  A
/// snapshot of a branch between two releases (14.2.1, 15.0.x) is told by its date, which
/// `text` (a producer or `.comment` string) gives after the version; `--compiler` gives
/// none.
pub(crate) fn gcc_char_array_typeless(compiler: Compiler, text: Option<&str>) -> Option<bool> {
    let Compiler::Gcc(a, b, c) = compiler else {
        return None;
    };
    // (The day the 14 branch got it; the trunk had it before.  That day's own snapshot
    // may be either.)
    const SINCE: u32 = 20250322;
    let date = || {
        let v = format!("{a}.{b}.{c}");
        let rest = &text?[text?.find(&v)? + v.len()..];
        let d = rest.split_whitespace().next()?;
        (d.len() == 8 && d.bytes().all(|x| x.is_ascii_digit())).then(|| d.parse::<u32>().ok())?
    };
    match (a, b, c) {
        (16.., ..) | (15, 1.., _) | (14, 3.., _) => Some(true),
        (15, 0, _) => date().filter(|&d| d > SINCE).map(|_| true),
        (14, 2, 1..) => date().filter(|&d| d != SINCE).map(|d| d > SINCE),
        _ => Some(false),
    }
}

/// GCC's C front end defaults to fast contraction in GNU dialects and
/// disables it in ISO dialects (`c_common_post_options`). Only called
/// with a unit's complete options. Explicit settings take precedence.
pub(crate) fn gcc_default_contract<S: AsRef<str>>(compiler: Compiler, args: &[S]) -> Option<super::FpContract> {
    if !matches!(compiler, Compiler::Gcc(8..=16, ..)) {
        return None;
    }
    let mut strict = false;
    for a in args.iter().map(AsRef::as_ref) {
        if a == "-ansi" {
            strict = true;
        } else if let Some(v) = a.strip_prefix("-std=").or_else(|| a.strip_prefix("--std=")) {
            std_value(v)?;
            strict = !v.starts_with("gnu");
        } else if a == "-funsafe-math-optimizations" {
            return None;
        }
    }
    Some(if strict {
        super::FpContract::Off
    } else {
        super::FpContract::Fast
    })
}

/// Whether GCC builds a unit compiled with the options `args` (in order) with strict
/// aliasing: the last of `-fstrict-aliasing` and `-fno-strict-aliasing` decides where one is
/// given; otherwise the last `-O` option, which turns it on at `-O2`, `-O3`, `-Os`, `-Oz`
/// and `-Ofast` (every level from 2 up: `gcc -Oz -Q --help=optimizers` says so) and
/// leaves it off at `-O0`, `-O1`, `-Og` and without one.  (Another `-O` spelling, `-O4`
/// say, is not taken to: the fact is GCC's for these levels only.)
pub(crate) fn gcc_strict_aliasing<S: AsRef<str>>(args: &[S]) -> bool {
    let args: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
    if let Some(on) = args.iter().rev().find_map(|a| match *a {
        "-fstrict-aliasing" => Some(true),
        "-fno-strict-aliasing" => Some(false),
        _ => None,
    }) {
        return on;
    }
    matches!(
        args.iter().rev().find(|a| a.starts_with("-O")).copied(),
        Some("-O2" | "-O3" | "-Os" | "-Oz" | "-Ofast")
    )
}

/// One string operand of GCC's `optimize` (the attribute's or the pragma's), where all it
/// names is the stack protector: `Some(Some(false))` where it asks for none
/// (`"no-stack-protector"`), `Some(Some(true))` where it asks for one (`"stack-protector"`,
/// `-all`, `-strong`, `-explicit`), `Some(None)` where it names both; None for any other
/// operand.  GCC reads one string as a list of options separated by commas, each with or
/// without `-f`.
pub(crate) fn gcc_optimize_stack_protector(operand: &str) -> Option<Option<bool>> {
    let mut asked: Option<Option<bool>> = None;
    for option in operand.split(',') {
        let on = match option.strip_prefix("-f").unwrap_or(option) {
            "no-stack-protector" => false,
            "stack-protector" | "stack-protector-all" | "stack-protector-strong" | "stack-protector-explicit" => true,
            _ => return None,
        };
        asked = Some(match asked {
            None => Some(on),
            Some(before) => before.filter(|b| *b == on),
        });
    }
    asked
}

/// What the operands of `optimize` (`text`, as for `gcc_optimize_keeps_unit_options`) say
/// of strict aliasing by name: `Some(Some(false))` where the option they leave in force is
/// `no-strict-aliasing`, `Some(Some(true))` where it is `strict-aliasing`, `Some(None)`
/// where they name neither; None where that cannot be told.
///
/// GCC builds the function with the option named, whatever the unit's options: its manual
/// says of the attribute that the function is compiled with other optimization options
/// than the command line's, and of the pragma that it sets them for the functions that
/// follow.  Measured with GCC 16.2.1 at `-Os`, on a function that stores through an `int *`,
/// then through a `float *`, and returns what the first points to: with
/// `"no-strict-aliasing"` or `"-fno-strict-aliasing"`, alone, after or before a level in
/// the same string or in another operand, it reads the `int` again; with
/// `"strict-aliasing"` named after it, it keeps the value (the last one named is in
/// force); `"fno-strict-aliasing"` and `" no-strict-aliasing"` are no option (a warning,
/// and the value is kept).  clang 22 ignores the attribute and the pragma altogether.
///
/// Read so: string literals and numbers separated by commas, in parentheses or not, a
/// string being a list of options separated by commas.  An option that has `alias` in it
/// and is neither of the two, with or without `-f`, and a form not read here (no literal,
/// an escape in one) cannot be told.
pub(crate) fn gcc_optimize_strict_aliasing(text: &str) -> Option<Option<bool>> {
    let text = text.trim();
    let text = match text.strip_prefix('(') {
        Some(inner) => inner.strip_suffix(')')?,
        None => text,
    };
    if text.contains('\\') {
        return None;
    }
    let mut named = None;
    let mut rest = text.trim();
    loop {
        if let Some((operand, after)) = rest.strip_prefix('"').and_then(|r| r.split_once('"')) {
            for option in operand.split(',') {
                match option.strip_prefix("-f").unwrap_or(option) {
                    "no-strict-aliasing" => named = Some(false),
                    "strict-aliasing" => named = Some(true),
                    other if other.contains("alias") => return None,
                    _ => {}
                }
            }
            rest = after.trim_start();
        } else {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            rest = rest[digits..].trim_start();
        }
        match rest.strip_prefix(',') {
            Some(more) => rest = more.trim_start(),
            None => return rest.is_empty().then_some(named),
        }
    }
}

/// Whether the operands of `optimize`, as written after the word in `#pragma GCC optimize`
/// or in the attribute (`__attribute__((optimize("no-stack-protector")))`; `text`:
/// string literals separated by commas, in parentheses or not), leave strict aliasing and
/// floating-point contraction as the unit's options set them.
///
/// GCC builds the options of the functions that follow from the unit's and changes what
/// the operands name: a level (`"O1"`, `2`) sets everything a level decides, strict
/// aliasing included, and `"no-strict-aliasing"` that option.  An operand that names the
/// stack protector changes neither.  (Measured with GCC 13.4 and 16.2, for each operand
/// below, with and without `-f`, alone, in a list and in one string: after the pragma a
/// unit built at `-Os`, or at `-O1 -fstrict-aliasing`, still keeps a value across a store
/// of another type, and one built at `-O1` or with `-fno-strict-aliasing` still reads it
/// again; `a * b + c` is contracted exactly where it is without the pragma, under each of
/// `-std=gnu11`, `-std=c11` and the three `-ffp-contract` settings.  The attribute the
/// same, with GCC 13.4, 14, 15 and 16.2.1, also written `__optimize__`, `[[gnu::optimize]]`
/// and among other attributes: at `-Os`, `-O1`, `-O1 -fstrict-aliasing`,
/// `-O2 -fno-strict-aliasing` and `-O3`, with each of the four stack protector options of
/// the unit, the function keeps or reads again, and contracts, exactly as without it.)
/// Only those operands are taken to: of any other, and of a form not read here (no string
/// literal, an escape in one), the answer is no.
pub(crate) fn gcc_optimize_keeps_unit_options(text: &str) -> bool {
    let text = text.trim();
    let text = match text.strip_prefix('(') {
        Some(inner) => match inner.strip_suffix(')') {
            Some(inner) => inner,
            None => return false,
        },
        None => text,
    };
    if text.contains('\\') {
        return false;
    }
    let mut rest = text.trim();
    loop {
        let Some((operand, after)) = rest.strip_prefix('"').and_then(|r| r.split_once('"')) else {
            return false;
        };
        if gcc_optimize_stack_protector(operand).is_none() {
            return false;
        }
        rest = after.trim_start();
        match rest.strip_prefix(',') {
            Some(more) => rest = more.trim_start(),
            None => return rest.is_empty(),
        }
    }
}

impl Target {
    /// What the binary records about the compiler and options that built it.
    pub fn for_image(image: &Image) -> Target {
        let mut t = Target {
            hard_float: image.hard_float,
            ..Target::default()
        };
        // The one compiler everything in the image names: `.comment` (every string of it:
        // each object that kept its own adds one, a library's too), the debug records.  It
        // is what a unit without a record of its own is read as built by, an assumption the
        // results name (`CompilerBy::Image`); a unit with one is read by its own
        // (`c::unit_compiler`).  Where they name more than one, nothing says which unit is
        // whose: none is taken (not the first found, which made clang win over GCC).
        let texts = (image.producer.iter().chain(&image.meta.producers).chain(&image.comment))
            .map(String::as_str)
            .chain(image.units.iter().map(|u| u.producer.as_str()));
        t.compiler = sole_compiler(texts);
        t.compiler_by = CompilerBy::Image;
        // (And every unit's own `DW_AT_producer`, read from its compile unit: the strings
        // found by their start in the sections miss a vendor's clang, whose producer starts
        // "Ubuntu clang version" or the like, and a hosted unit built so then went uncounted,
        // which made the build read as freestanding where another unit records
        // `-ffreestanding`.)
        // Only C units say how the C sources were read: a unit the debug information records
        // in another language (rustc's "clang LLVM (rustc version ...)", the assembler's)
        // records no C options, and counted with the others it made every C unit's options
        // read as not recorded.  (Each C unit is read with its own producer in any case, see
        // `for_unit`; this is what the image says as a whole.)
        let (c, other): (Vec<&crate::lines::CompUnit>, Vec<&crate::lines::CompUnit>) = (image.units.iter())
            .filter(|u| !u.producer.is_empty())
            .partition(|u| !not_c(u.language));
        let foreign = |p: &str| other.iter().any(|u| u.producer == p) && !c.iter().any(|u| u.producer == p);
        let mut producers: Vec<&str> = (image.producer.iter().chain(&image.meta.producers))
            .map(String::as_str)
            .filter(|p| !foreign(p))
            .collect();
        for u in &c {
            if !producers.contains(&u.producer.as_str()) {
                producers.push(&u.producer);
            }
        }
        t.c_units = (c.iter().filter(|u| u.producer.contains(" -")).count(), c.len());
        t.apply_records(&producers);
        let attrs = crate::detect::build_attributes(&image.meta.attributes);
        t.arch = attrs.iter().find(|a| a.0 == "Tag_CPU_arch").map(|a| a.1.clone());
        // A core the user named (`--cpu`) replaces what the attributes say.
        if image.profile.source != "build attributes"
            && let Some(a) = image.profile.arch
        {
            use crate::thumb::arch::Arch;
            t.arch = Some(
                match a {
                    Arch::V6M => "v6-M",
                    Arch::V8MBase => "v8-M.baseline",
                    Arch::V7M => "v7",
                    Arch::V7EM => "v7E-M",
                    Arch::V8MMain => "v8-M.mainline",
                }
                .to_string(),
            );
        }
        t.thumb1 = matches!(t.arch.as_deref(), Some("v6-M" | "v6S-M" | "v8-M.baseline"));
        // What the core and its floating-point unit make the compiler predefine: from the
        // build attributes (or `--cpu` / `--fpu`).  A linked image's attributes are those of
        // its units merged: a unit whose own options are recorded says otherwise where they do
        // (`-mfloat-abi=soft`, `-mno-unaligned-access`, `+nodsp`).
        if image.profile.arch.is_some() {
            t.dsp = Some(image.profile.dsp);
            t.fpu = Some(image.profile.fpu);
        }
        if image.profile.source == "build attributes" {
            t.unaligned_access =
                Some(crate::image::aeabi_attribute(&image.meta.attributes, 34).is_some_and(|v| v != 0));
        }
        t.short_enums = image.short_enums;
        t.recorded_types = recorded_types(&image.units);
        t.short_wchar = crate::image::aeabi_attribute(&image.meta.attributes, 18) == Some(2);
        t
    }

    /// What producer strings say about the options of the build: optimisation, `-std=` (or
    /// the language GCC names), `-ffreestanding`.  With several producers (several units),
    /// what the options of the units say is known only where they all say the same (each
    /// unit's own is in `for_unit`); the build is freestanding (for the verifier's library
    /// contracts) only if every unit that records its flags was built that way.
    fn apply_records(&mut self, producers: &[&str]) {
        let flags: Vec<&str> = (producers.iter())
            .filter(|p| p.contains(" -"))
            .flat_map(|p| p.split_whitespace())
            .collect();
        // (A unit's own records replace the image's: one that records its flags without
        // `-ffp-contract=` was built with the default.)
        self.fp_contract_flag = None;
        for f in &flags {
            if let Some(v) = f.strip_prefix("-ffp-contract=") {
                self.fp_contract_flag = super::FpContract::parse(v).or(self.fp_contract_flag);
            } else if *f == "-ffast-math" || *f == "-Ofast" {
                self.fp_contract_flag = Some(super::FpContract::Fast);
            }
        }
        // (One producer string is not known to be the one of the unit being read.)
        if !flags.is_empty() {
            let mut recorded = producers.iter().filter(|p| p.contains(" -"));
            self.hosted = Some(recorded.any(|p| hosted_library(p.split_whitespace())));
        }
        // What each unit that records its flags stores in its uninitialised locals; with
        // units that differ, nothing is known of any one of them.
        let mut inits = (producers.iter().filter(|p| p.contains(" -"))).map(|p| {
            (p.split_whitespace())
                .rev()
                .filter_map(|f| f.strip_prefix("-ftrivial-auto-var-init="))
                .find_map(super::AutoVarInit::parse)
                .unwrap_or(super::AutoVarInit::Uninitialized)
        });
        if let Some(first) = inits.next() {
            self.auto_var_init = inits.all(|i| i == first).then_some(first);
        }
        // `-mcmse`: known where every unit records its flags and they agree (a unit that
        // records none may have been built either way).
        // (`.comment`'s "GCC: (...) 13.2.1" names the compiler of some object, not a unit.)
        let units: Vec<&str> = producers.iter().copied().filter(|p| !p.starts_with("GCC: ")).collect();
        let cmse = |p: &&str| p.split_whitespace().any(|f| f == "-mcmse");
        let all_recorded = !units.is_empty() && units.iter().all(|p| p.contains(" -"));
        self.cmse = (all_recorded && units.iter().all(cmse) == units.iter().any(cmse)).then(|| units.iter().all(cmse));
        // Whether a sanitizer may be on: known off only where every unit records its
        // options and none has an option of the `-fsanitize` family (`-fno-sanitize...` does
        // not turn one on).
        self.sanitize =
            all_recorded.then(|| (units.iter()).any(|p| p.split_whitespace().any(|f| f.starts_with("-fsanitize"))));
        // Whether unsuffixed floating constants are `float`: known where every unit records
        // its options and they agree (see `single_constant`).
        let single = |p: &&str| -> Option<bool> {
            let given = (p.split_whitespace())
                .rev()
                .find_map(|f| match f {
                    "-fsingle-precision-constant" => Some(true),
                    "-fno-single-precision-constant" => Some(false),
                    _ => None,
                })
                .unwrap_or(false);
            // (Without the option a constant has the standard's type, whatever the compiler;
            // with it, GCC documents what it does: no other compiler's meaning is taken.)
            (!given || matches!(compiler_of(p), Compiler::Gcc(..))).then_some(given)
        };
        let mut singles = units.iter().map(single);
        self.single_constant = match (all_recorded, singles.next()) {
            (true, Some(first)) if singles.all(|s| s == first) => first,
            _ => None,
        };
        // The options that decide predefined macros: each producer's reading, kept where
        // every producer reads the same (otherwise a unit not matched to its own producer
        // could be read with another unit's options).
        let mut readings = units.iter().map(|p| Reading::of_producer(p, self.compiler));
        let first = readings.next();
        let agreed = match first {
            Some(r) if readings.all(|o| o == r) => r,
            _ => Reading::default(),
        };
        agreed.apply(self);
    }

    /// The options of a unit's command line `args` (as given to cverif with `--options`, or in
    /// a compilation database), in place of what its records say: the predefined macros they
    /// decide are then known (the compiler's defaults for what they do not say).
    pub fn with_command_line<S: AsRef<str>>(&self, args: &[S]) -> Target {
        let mut t = self.clone();
        let args: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
        Reading::of_flags(&args, None, t.compiler).apply(&mut t);
        t.hosted = Some(hosted_library(args.iter().copied()));
        t.cmse = Some(args.contains(&"-mcmse"));
        t
    }

    /// Nothing is known of the unit's options (its compile unit is not found in the debug
    /// information: the image-wide records are other units').
    pub fn without_records(&self) -> Target {
        let mut t = self.clone();
        Reading::default().apply(&mut t);
        t.cmse = None;
        t.sanitize = None;
        t.single_constant = None;
        t.fp_contract_flag = None;
        t
    }

    /// This (image-wide) target for one translation unit whose own compile unit records
    /// `producer`: the options of that unit (its `-std=`, `-O`, `-ffreestanding`) replace
    /// what the image as a whole says.  Units of one image are often built with different
    /// options (a vendor library with `-std=c99`, the rest with `-std=gnu11`).
    pub fn for_unit(&self, producer: &str) -> Target {
        let mut t = self.clone();
        t.apply_records(&[producer]);
        t
    }

    /// The byte the compiler fills an automatic variable declared without an initialiser
    /// with, under `init` (`-ftrivial-auto-var-init=`): None for `uninitialized`.  GCC's
    /// pattern is 0xFE in every byte of every scalar; clang's is 0xFF (older releases used 0xAA:
    /// such a build is read as 0xFF, which can only make its proofs fail).
    ///
    /// With it, whether the fill is the value of every such variable, as with clang, or only
    /// of a variable-length array, as with GCC (and a compiler not identified): see
    /// `parse::parse_unit_filling`.
    pub fn auto_fill(&self, init: &super::AutoVarInit) -> Option<(u8, bool)> {
        let clang = matches!(self.compiler, Compiler::Clang(..));
        let byte = match init {
            super::AutoVarInit::Uninitialized => return None,
            super::AutoVarInit::Zero => 0,
            super::AutoVarInit::Pattern if clang => 0xff,
            super::AutoVarInit::Pattern => 0xfe,
        };
        Some((byte, clang))
    }

    /// Whether this unit's floating-point expressions may be contracted, as the records say,
    /// else by the compiler's default: GCC's is `off` in the ISO modes (`-std=c11`) and `fast`
    /// in the GNU ones, clang's is `on`.  Of a compiler not identified nothing is assumed:
    /// `off`.  (Where contraction is allowed the binary decides whether it took place, and
    /// a proof that relies on it says so.)
    pub fn fp_contract(&self) -> super::FpContract {
        use super::FpContract;
        if let Some(c) = self.fp_contract_flag {
            return c;
        }
        match self.compiler {
            Compiler::Gcc(..) if self.strict_ansi => FpContract::Off,
            Compiler::Gcc(..) => FpContract::Fast,
            Compiler::Clang(..) => FpContract::On,
            Compiler::Unknown => FpContract::Off,
        }
    }

    /// Whether the compiler predefines `__FILE_NAME__`: GCC from 12, clang from 9 (and an
    /// unidentified compiler, read as a recent one).
    pub fn has_file_name_macro(&self) -> bool {
        match self.compiler {
            Compiler::Gcc(a, ..) => a >= 12,
            Compiler::Clang(a, ..) => a >= 9,
            Compiler::Unknown => true,
        }
    }

    /// The predefined macros of this target, as preprocessor text.
    pub fn predefines(&self) -> String {
        use std::fmt::Write;
        let mut o = String::from(COMMON);
        // cverif's own: lets a project's header turn its annotations (see `include/cverif.h`)
        // into attributes for cverif and into nothing for a compiler.
        o.push_str("#define __CVERIF__ 1\n");
        let mut def = |name: &str, value: &dyn std::fmt::Display| {
            let _ = writeln!(o, "#undef {name}\n#define {name} {value}");
        };
        match self.compiler {
            Compiler::Gcc(a, b, c) => {
                def("__GNUC__", &a);
                def("__GNUC_MINOR__", &b);
                def("__GNUC_PATCHLEVEL__", &c);
                def("__VERSION__", &format_args!("\"{a}.{b}.{c}\""));
                def("__INT32_TYPE__", &"long int");
                def("__UINT32_TYPE__", &"long unsigned int");
            }
            Compiler::Clang(a, b, c) => {
                def("__clang__", &1);
                def("__clang_major__", &a);
                def("__clang_minor__", &b);
                def("__clang_patchlevel__", &c);
                def("__clang_version__", &format_args!("\"{a}.{b}.{c} \""));
                def("__VERSION__", &format_args!("\"Clang {a}.{b}.{c}\""));
                def("__GNUC__", &4);
                def("__GNUC_MINOR__", &2);
                def("__GNUC_PATCHLEVEL__", &1);
            }
            Compiler::Unknown => {}
        }
        if !matches!(self.compiler, Compiler::Gcc(..)) {
            for line in CLANG_TYPES.lines() {
                let name = line["#define ".len()..].split([' ', '(']).next().unwrap_or("");
                let _ = writeln!(o, "#undef {name}\n{line}");
            }
        }
        if self.short_wchar {
            o.push_str(
                "#undef __WCHAR_TYPE__\n#define __WCHAR_TYPE__ short unsigned int\n\
                 #undef __WCHAR_MAX__\n#define __WCHAR_MAX__ 0xffff\n#undef __WCHAR_WIDTH__\n#define __WCHAR_WIDTH__ 16\n\
                 #undef __SIZEOF_WCHAR_T__\n#define __SIZEOF_WCHAR_T__ 2\n\
                 #undef __ARM_SIZEOF_WCHAR_T\n#define __ARM_SIZEOF_WCHAR_T 2\n",
            );
        }
        // What the image records of the types beats what the compiler is believed to choose.
        let recorded = dwarf_types(&self.recorded_types, &o);
        o.push_str(&recorded);
        // What the unit's options and its core decide: as the compiler defines them, not
        // defined, or (where nothing says) not defined here and named by `undecided`, so that
        // an #if that depends on one is read both ways (not_sure) rather than one way.
        for (name, d) in (self.option_macros().into_iter())
            .chain(self.arm_macros())
            .chain(compiler_constants())
        {
            match d {
                Def::Val(v) => {
                    let _ = writeln!(o, "#undef {name}\n#define {name} {v}");
                }
                Def::Undef | Def::Unknown(_) => {
                    let _ = writeln!(o, "#undef {name}");
                }
            }
        }
        o
    }

    /// The predefined macros of this target whose definition is not known, each with what
    /// would decide it (the options to give cverif): an `#if` whose value depends on one is
    /// refused.  (Those that name the compiler, of an unidentified one, are
    /// `lex::COMPILER_MACROS`.)
    pub fn undecided(&self) -> Vec<(&'static str, &'static str)> {
        (self.option_macros().into_iter())
            .chain(self.arm_macros())
            .chain(compiler_constants())
            .filter_map(|(n, d)| match d {
                Def::Unknown(why) => Some((n, why)),
                _ => None,
            })
            .collect()
    }

    /// The macros the unit's options decide (optimisation, the standard, `-ffreestanding`,
    /// `-fno-inline`, `-ffast-math`, `-fstack-protector`, `-fpic`, `-fsigned-char`), as GCC and
    /// clang define them (checked against GCC 16 and clang 22).  Where the options are not
    /// known (not recorded, not given), they are unknown: reading `#ifdef __OPTIMIZE__` or
    /// `#if __STDC_VERSION__ >= 201112L` one way would verify the binary against a branch the
    /// compiler may not have taken.  Of a compiler not identified, those only GCC-like
    /// compilers define are unknown whatever the options say.
    fn option_macros(&self) -> Vec<(&'static str, Def)> {
        let gnu = self.compiler != Compiler::Unknown;
        let clang = matches!(self.compiler, Compiler::Clang(..));
        let hint = OPTION_HINT;
        let compiler_hint = "the image does not identify the compiler: name it with --compiler";
        let mut v = Vec::new();
        // Of an unidentified compiler, what the GNU extensions are is not known.
        let gnu_only = |d: Def| if gnu { d } else { Def::Unknown(compiler_hint) };
        let opt = |d: &dyn Fn(bool) -> Def| match self.optimize {
            None => Def::Unknown(hint),
            Some(on) => gnu_only(d(on)),
        };
        v.push(("__OPTIMIZE__", opt(&|on| flag(on))));
        v.push(("__OPTIMIZE_SIZE__", opt(&|on| flag(on && self.optimize_size))));
        let no_inline = self.flags.as_ref().is_some_and(|f| f.no_inline);
        v.push((
            "__NO_INLINE__",
            if self.flags.is_none() {
                Def::Unknown(hint)
            } else {
                opt(&|on| flag(!on || no_inline))
            },
        ));
        v.push((
            "__STDC_VERSION__",
            match (self.std_known, self.stdc_version) {
                (false, _) => Def::Unknown(hint),
                (true, Some(n)) => Def::Val(format!("{n}L")),
                (true, None) => Def::Undef,
            },
        ));
        v.push((
            "__STRICT_ANSI__",
            if self.strict_ansi_known {
                gnu_only(flag(self.strict_ansi))
            } else {
                Def::Unknown(hint)
            },
        ));
        v.push((
            "__STDC_HOSTED__",
            match self.stdc_hosted {
                Some(h) => val(h as u32),
                None => Def::Unknown(hint),
            },
        ));
        // `inline` as C99 has it, or as GNU C89 did (`-std=gnu89`, `-fgnu89-inline`).
        let (stdc_inline, gnu_inline) = match &self.flags {
            Some(f) if self.std_known && gnu => {
                let g = f.gnu89_inline.unwrap_or(self.stdc_version.is_none());
                (flag(!g), flag(g))
            }
            _ if gnu => (Def::Unknown(hint), Def::Unknown(hint)),
            _ => (Def::Unknown(compiler_hint), Def::Unknown(compiler_hint)),
        };
        v.push(("__GNUC_STDC_INLINE__", stdc_inline));
        v.push(("__GNUC_GNU_INLINE__", gnu_inline));
        let each = |d: &dyn Fn(&Flags) -> Def| match &self.flags {
            Some(f) => gnu_only(d(f)),
            None => Def::Unknown(hint),
        };
        v.push(("__FAST_MATH__", each(&|f| flag(f.fast_math))));
        v.push(("__FINITE_MATH_ONLY__", each(&|f| val(f.finite_math as u32))));
        v.push(("__NO_MATH_ERRNO__", each(&|f| flag(f.no_math_errno))));
        v.push(("__ARM_FP_FAST", each(&|f| flag(clang && f.fast_math))));
        // (clang numbers them otherwise, and has no -explicit.)
        let ssp = |want: u8, gcc: u32, cl: u32| {
            each(&move |f: &Flags| {
                if f.stack_protector != want {
                    Def::Undef
                } else if clang {
                    if cl == 0 { Def::Unknown(hint) } else { val(cl) }
                } else {
                    val(gcc)
                }
            })
        };
        v.push(("__SSP__", ssp(1, 1, 1)));
        v.push(("__SSP_ALL__", ssp(2, 2, 3)));
        v.push(("__SSP_STRONG__", ssp(3, 3, 2)));
        v.push(("__SSP_EXPLICIT__", ssp(4, 4, 0)));
        v.push(("__PIC__", each(&|f| if f.pic > 0 { val(f.pic) } else { Def::Undef })));
        v.push(("__pic__", each(&|f| if f.pic > 0 { val(f.pic) } else { Def::Undef })));
        v.push(("__PIE__", each(&|f| if f.pie { val(f.pic) } else { Def::Undef })));
        v.push(("__pie__", each(&|f| if f.pie { val(f.pic) } else { Def::Undef })));
        // Plain char is unsigned in the ARM ABI, signed in a unit built with `-fsigned-char`.
        // GCC's macros for a sanitizer that is on: not defined where the recorded options
        // show none (see `sanitize`), not known where they are not recorded.
        for n in ["__SANITIZE_ADDRESS__", "__SANITIZE_THREAD__", "__SANITIZE_HWADDRESS__"] {
            v.push((
                n,
                match self.sanitize {
                    Some(false) => Def::Undef,
                    _ => Def::Unknown("whether a sanitizer is on: only -fsanitize= recorded in the image says"),
                },
            ));
        }
        v.push((
            "__CHAR_UNSIGNED__",
            flag(!self.flags.as_ref().is_some_and(|f| f.signed_char)),
        ));
        v
    }

    /// The core: the architecture, its features, its floating-point unit and calling
    /// convention, as GCC and clang predefine them for it (checked against GCC 16 and clang
    /// 22 on every M-profile architecture, see `tests/prepro.rs`).  From the build attributes
    /// (or `--cpu` / `--fpu`); a unit's own recorded options say otherwise where they do.
    /// Where the core is not known (a raw image, no `--cpu`), or of a compiler not identified
    /// where GCC and clang differ, they are unknown.
    fn arm_macros(&self) -> Vec<(&'static str, Def)> {
        let cpu = "the image records no core (no build attributes): give --cpu";
        let flags = self.flags.as_ref();
        let arch = flags.and_then(|f| f.arch).or(match self.arch.as_deref() {
            Some("v6-M" | "v6S-M") => Some(Arch::V6M),
            Some("v7") => Some(Arch::V7M),
            Some("v7E-M") => Some(Arch::V7EM),
            Some("v8-M.baseline") => Some(Arch::V8MBase),
            Some("v8-M.mainline") => Some(Arch::V8MMain),
            _ => None,
        });
        let clang = matches!(self.compiler, Compiler::Clang(..));
        let mut v: Vec<(&'static str, Def)> = Vec::new();
        v.push((
            "__THUMB_INTERWORK__",
            Def::Unknown("GCC's own: only the compiler knows (not_sure)"),
        ));
        // (An M-profile core, whichever: the same value, spelt as a character by clang.)
        v.push(("__ARM_ARCH_PROFILE", if clang { val("'M'") } else { val(77) }));
        let per = |g: Def, c: Def| {
            if g == c {
                g
            } else {
                Def::Unknown("GCC and clang define it otherwise: only the compiler knows (not_sure)")
            }
        };
        // For ACLE macros with a known value in each compiler, take
        // the definition of the compiler that built this unit.
        let acle = |g: Def, c: Def| match self.compiler {
            Compiler::Gcc(..) => g,
            Compiler::Clang(..) => c,
            Compiler::Unknown => per(g, c),
        };
        let abi = flags.and_then(|f| f.float_abi.as_deref());
        let hard = match abi {
            Some("hard") => Some(true),
            Some("soft" | "softfp") => Some(false),
            _ if self.hard_float || self.arch.is_some() => Some(self.hard_float),
            _ => None,
        };
        v.push(("__ARM_PCS_VFP", hard.map_or(Def::Unknown(OPTION_HINT), flag)));
        v.push((
            "__ARM_PCS",
            hard.map_or(Def::Unknown(OPTION_HINT), |h| acle(flag(!h), val(1))),
        ));
        // A unit's -mfpu (or the default for its CPU) can name a
        // smaller unit than the merged image attributes. The soft ABI
        // disables even an explicitly named -mfpu.
        let selected = flags.and_then(|f| f.fpu);
        let fpu = match abi {
            Some("soft") => Some(Fpu::Absent),
            Some("softfp") => selected.or(self.fpu),
            _ if hard == Some(true) => selected.or(self.fpu),
            _ => self.fpu,
        };
        if let Some(fp @ (Fpu::Absent | Fpu::Present { .. })) = fpu {
            let on = fp != Fpu::Absent;
            let double = matches!(fp, Fpu::Present { double: true, .. });
            let v8 = matches!(fp, Fpu::Present { v8: true, .. });
            v.push(("__SOFTFP__", flag(!on && hard != Some(true))));
            v.push((
                "__ARM_FP",
                match fp {
                    Fpu::Present { double: true, .. } => acle(val(14), val("0xe")),
                    Fpu::Present { double: false, .. } => acle(val(4), val("0x6")),
                    _ => Def::Undef,
                },
            ));
            // GCC's arm_configure_build_target clears the FP feature
            // bits for soft float from 10.4, 11.3 and 12 onwards.
            // Earlier GCC can define FMA even without __ARM_FP.
            let old_gcc = matches!(self.compiler, Compiler::Gcc(10, 0..=3, _) | Compiler::Gcc(11, 0..=2, _));
            let fma = if on || old_gcc && matches!(selected, Some(Fpu::Present { .. })) {
                val(1)
            } else if selected != Some(Fpu::Absent)
                && (old_gcc || matches!(self.compiler, Compiler::Gcc(0..=9, ..) | Compiler::Unknown))
            {
                Def::Unknown("whether the compiler selects an FMA-capable FPU even with soft float")
            } else {
                Def::Undef
            };
            v.push(("__ARM_FEATURE_FMA", fma));
            for n in ["__FP_FAST_FMAF", "__FP_FAST_FMAF32"] {
                v.push((n, per(flag(on), Def::Undef)));
            }
            for n in [
                "__FP_FAST_FMA",
                "__FP_FAST_FMAL",
                "__FP_FAST_FMAF64",
                "__FP_FAST_FMAF32x",
            ] {
                v.push((n, per(flag(double), Def::Undef)));
            }
            for n in ["__ARM_VFPV2__", "__ARM_VFPV3__", "__ARM_VFPV4__"] {
                v.push((n, per(Def::Undef, flag(on))));
            }
            v.push(("__ARM_FPV5__", per(Def::Undef, flag(v8))));
        } else {
            for n in FP_MACROS {
                v.push((
                    n,
                    Def::Unknown("the floating-point unit is unknown: give --cpu and --fpu"),
                ));
            }
        }
        let Some(arch) = arch else {
            for n in ARM_MACROS {
                v.push((n, Def::Unknown(cpu)));
            }
            return v;
        };
        let main = arch.mainline();
        let v6m = arch == Arch::V6M;
        let v8m = matches!(arch, Arch::V8MBase | Arch::V8MMain);
        v.push((
            "__ARM_ARCH",
            val(if v6m {
                6
            } else if v8m {
                8
            } else {
                7
            }),
        ));
        v.push(("__ARM_ARCH_6M__", flag(v6m)));
        v.push(("__ARM_ARCH_7M__", flag(arch == Arch::V7M)));
        v.push(("__ARM_ARCH_7EM__", flag(arch == Arch::V7EM)));
        v.push(("__ARM_ARCH_8M_BASE__", flag(arch == Arch::V8MBase)));
        v.push(("__ARM_ARCH_8M_MAIN__", flag(arch == Arch::V8MMain)));
        v.push(("__ARM_ARCH_ISA_THUMB", val(if main { 2 } else { 1 })));
        v.push(("__thumb2__", flag(main)));
        v.push(("__ARM_ARCH_EXT_IDIV__", flag(!v6m)));
        v.push(("__ARM_FEATURE_IDIV", flag(!v6m)));
        // This deprecated mask depends on the unit's architecture
        // and the compiler release. Clang before 22 includes the
        // doubleword bit on ARMv8-M. Merged attributes alone cannot
        // establish which instructions the unit was built for.
        v.push((
            "__ARM_FEATURE_LDREX",
            match (flags.and_then(|f| f.arch), self.compiler) {
                (Some(Arch::V6M), _) => Def::Undef,
                (Some(_), Compiler::Gcc(10..=16, ..)) => val(7),
                (Some(_), Compiler::Clang(18..=21, ..)) if v8m => val("0xf"),
                (Some(_), Compiler::Clang(18..=22, ..)) => val("0x7"),
                _ => Def::Unknown("the unit's architecture and compiler release decide the LDREX mask"),
            },
        ));
        for n in ["__ARM_FEATURE_CLZ", "__ARM_FEATURE_QBIT", "__ARM_FEATURE_SAT"] {
            v.push((n, acle(flag(main), flag(!v6m))));
        }
        let dsp = match arch {
            Arch::V7EM => Some(true),
            Arch::V8MMain => flags.and_then(|f| f.dsp).or(self.dsp),
            _ => Some(false),
        };
        for n in ["__ARM_FEATURE_DSP", "__ARM_FEATURE_SIMD32"] {
            v.push((n, dsp.map_or(Def::Unknown(cpu), flag)));
        }
        let unaligned = if main {
            flags.and_then(|f| f.unaligned).or(self.unaligned_access)
        } else {
            Some(false)
        };
        v.push(("__ARM_FEATURE_UNALIGNED", unaligned.map_or(Def::Unknown(cpu), flag)));
        v.push((
            "__ARM_FEATURE_COPROC",
            if main {
                acle(val(15), val("0xf"))
            } else {
                acle(Def::Undef, val("0x0"))
            },
        ));
        for n in ["__ARM_FEATURE_DIRECTED_ROUNDING", "__ARM_FEATURE_NUMERIC_MAXMIN"] {
            v.push((n, acle(Def::Undef, flag(v8m))));
        }
        // (Of an ARMv8-M core, 3 with `-mcmse`: not known where the options are not.)
        v.push((
            "__ARM_FEATURE_CMSE",
            match (v8m, self.cmse) {
                (false, _) => Def::Undef,
                (true, Some(c)) => val(if c { 3 } else { 1 }),
                (true, None) => Def::Unknown(
                    "the image does not record whether the unit was built with -mcmse: give -mcmse if it was, \
                     --options without it or -D__ARM_FEATURE_CMSE=1 if not",
                ),
            },
        ));
        v.push(("__ARM_32BIT_STATE", per(flag(main), val(1))));
        v.push(("__ARM_ASM_SYNTAX_UNIFIED__", per(flag(main), Def::Undef)));
        v.push(("__GCC_ASM_FLAG_OUTPUTS__", per(flag(main), Def::Undef)));

        let lock_free = val(if v6m { 1 } else { 2 });
        for n in [
            "__GCC_ATOMIC_BOOL_LOCK_FREE",
            "__GCC_ATOMIC_CHAR16_T_LOCK_FREE",
            "__GCC_ATOMIC_CHAR32_T_LOCK_FREE",
            "__GCC_ATOMIC_CHAR_LOCK_FREE",
            "__GCC_ATOMIC_INT_LOCK_FREE",
            "__GCC_ATOMIC_LONG_LOCK_FREE",
            "__GCC_ATOMIC_POINTER_LOCK_FREE",
            "__GCC_ATOMIC_SHORT_LOCK_FREE",
            "__GCC_ATOMIC_WCHAR_T_LOCK_FREE",
        ] {
            v.push((n, lock_free.clone()));
        }
        v.push(("__GCC_ATOMIC_CHAR8_T_LOCK_FREE", per(lock_free.clone(), Def::Undef)));
        for n in [
            "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_1",
            "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_2",
            "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_4",
        ] {
            v.push((n, per(flag(!v6m), flag(main))));
        }
        v.push(("__GCC_HAVE_SYNC_COMPARE_AND_SWAP_8", per(Def::Undef, flag(main))));
        v.push((
            "__ARM_SIZEOF_MINIMAL_ENUM",
            match self.short_enums {
                Some(s) => val(if s { 1 } else { 4 }),
                None => Def::Unknown(
                    "the image does not record the size of enumerations: give -fshort-enums or -fno-short-enums",
                ),
            },
        ));
        // (Its value follows the ACLE release the compiler implements.)
        v.push((
            "__ARM_ACLE",
            Def::Unknown("its value is the ACLE release the compiler implements: only the compiler knows (not_sure)"),
        ));
        v.push(("__ARM_FP16_ARGS", per(Def::Undef, val(1))));
        v.push(("__ARM_FP16_FORMAT_IEEE", per(Def::Undef, val(1))));
        v
    }
}

/// The macros [`Target::arm_macros`] decides from the core, unknown where the core is.
const ARM_MACROS: &[&str] = &[
    "__ARM_ARCH",
    "__ARM_ARCH_6M__",
    "__ARM_ARCH_7M__",
    "__ARM_ARCH_7EM__",
    "__ARM_ARCH_8M_BASE__",
    "__ARM_ARCH_8M_MAIN__",
    "__ARM_ARCH_ISA_THUMB",
    "__thumb2__",
    "__ARM_ARCH_EXT_IDIV__",
    "__ARM_FEATURE_IDIV",
    "__ARM_FEATURE_LDREX",
    "__ARM_FEATURE_CLZ",
    "__ARM_FEATURE_QBIT",
    "__ARM_FEATURE_SAT",
    "__ARM_FEATURE_DSP",
    "__ARM_FEATURE_SIMD32",
    "__ARM_FEATURE_UNALIGNED",
    "__ARM_FEATURE_COPROC",
    "__ARM_FEATURE_DIRECTED_ROUNDING",
    "__ARM_FEATURE_NUMERIC_MAXMIN",
    "__ARM_FEATURE_CMSE",
    "__ARM_32BIT_STATE",
    "__ARM_ASM_SYNTAX_UNIFIED__",
    "__GCC_ASM_FLAG_OUTPUTS__",
    "__GCC_ATOMIC_BOOL_LOCK_FREE",
    "__GCC_ATOMIC_CHAR16_T_LOCK_FREE",
    "__GCC_ATOMIC_CHAR32_T_LOCK_FREE",
    "__GCC_ATOMIC_CHAR_LOCK_FREE",
    "__GCC_ATOMIC_INT_LOCK_FREE",
    "__GCC_ATOMIC_LONG_LOCK_FREE",
    "__GCC_ATOMIC_POINTER_LOCK_FREE",
    "__GCC_ATOMIC_SHORT_LOCK_FREE",
    "__GCC_ATOMIC_WCHAR_T_LOCK_FREE",
    "__GCC_ATOMIC_CHAR8_T_LOCK_FREE",
    "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_1",
    "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_2",
    "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_4",
    "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_8",
    "__ARM_SIZEOF_MINIMAL_ENUM",
    "__ARM_ACLE",
    "__ARM_FP16_ARGS",
    "__ARM_FP16_FORMAT_IEEE",
];

/// The macros the floating-point unit decides, independent of the PCS.
const FP_MACROS: &[&str] = &[
    "__SOFTFP__",
    "__ARM_FP",
    "__ARM_FEATURE_FMA",
    "__FP_FAST_FMAF",
    "__FP_FAST_FMAF32",
    "__FP_FAST_FMA",
    "__FP_FAST_FMAL",
    "__FP_FAST_FMAF64",
    "__FP_FAST_FMAF32x",
    "__ARM_VFPV2__",
    "__ARM_VFPV3__",
    "__ARM_VFPV4__",
    "__ARM_FPV5__",
];

fn hosted_switch(flag: &str) -> Option<bool> {
    match flag {
        "-ffreestanding" | "-fno-hosted" => Some(false),
        "-fhosted" => Some(true),
        _ => None,
    }
}

/// The last hosted-mode switch wins. Disabling builtins also disables
/// library assumptions, without changing the value of `__STDC_HOSTED__`.
pub(super) fn hosted_library<'a>(flags: impl Iterator<Item = &'a str>) -> bool {
    let mut hosted = true;
    for flag in flags {
        if flag == "-fno-builtin" {
            return false;
        }
        hosted = hosted_switch(flag).unwrap_or(hosted);
    }
    hosted
}

/// What one unit's records (or command line) say of the options that decide predefined
/// macros; the default says nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Reading {
    /// `-O`: Some(false) for `-O0`, the default where the options are known.
    optimize: Option<bool>,
    optimize_size: bool,
    /// The standard: `Some(None)` for one without `__STDC_VERSION__`.
    std: Option<Option<u32>>,
    strict_ansi: Option<bool>,
    stdc_hosted: Option<bool>,
    flags: Option<Flags>,
}

impl Reading {
    /// What the producer string of a compile unit says: GCC names the language ("GNU C99
    /// 13.2.1 ...") and, unless built with `-gno-record-gcc-switches`, the options; clang
    /// ("clang version 18.1.8") records them only with `-grecord-command-line`.
    fn of_producer(producer: &str, compiler: Compiler) -> Reading {
        // GCC names the language in the producer string even without -std: "GNU C99 ...".
        let lang = (producer.strip_prefix("GNU C"))
            .and_then(|r| std_value(&format!("c{}", r.split(' ').next().unwrap_or(""))));
        if !producer.contains(" -") {
            return Reading {
                std: lang,
                ..Reading::default()
            };
        }
        let args: Vec<&str> = producer.split_whitespace().filter(|a| a.starts_with('-')).collect();
        Reading::of_flags(&args, lang, compiler)
    }

    /// What the options `args` of a unit's compilation say: all of them, so an option not
    /// among them has the compiler's default (`-O0`, its default standard, hosted...).  `lang`
    /// is the standard the records name otherwise.
    fn of_flags(args: &[&str], lang: Option<Option<u32>>, compiler: Compiler) -> Reading {
        let mut r = Reading {
            optimize: Some(false),
            strict_ansi: Some(false),
            stdc_hosted: Some(args.iter().rev().find_map(|a| hosted_switch(a)).unwrap_or(true)),
            flags: Some(Flags::parse_for(args, compiler)),
            ..Reading::default()
        };
        let mut std = None;
        for a in args {
            match *a {
                "-O0" => (r.optimize, r.optimize_size) = (Some(false), false),
                "-Os" | "-Oz" => (r.optimize, r.optimize_size) = (Some(true), true),
                "-O" | "-Og" | "-Ofast" => (r.optimize, r.optimize_size) = (Some(true), false),
                "-ansi" => (std, r.strict_ansi) = (Some(None), Some(true)),
                _ => {
                    if let Some(n) = a.strip_prefix("-O").filter(|n| n.bytes().all(|b| b.is_ascii_digit())) {
                        (r.optimize, r.optimize_size) = (Some(n.parse::<u32>().map_or(true, |n| n > 0)), false);
                    } else if let Some(v) = a.strip_prefix("-std=").or_else(|| a.strip_prefix("--std="))
                        && let Some(value) = std_value(v)
                    {
                        std = Some(value);
                        r.strict_ansi = Some(!v.starts_with("gnu"));
                    }
                }
            }
        }
        r.std = std.or(lang).or_else(|| default_std(compiler));
        r
    }

    fn apply(&self, t: &mut Target) {
        t.optimize = self.optimize;
        t.optimize_size = self.optimize == Some(true) && self.optimize_size;
        t.std_known = self.std.is_some();
        t.stdc_version = self.std.flatten();
        t.strict_ansi_known = self.strict_ansi.is_some();
        t.strict_ansi = self.strict_ansi == Some(true);
        t.stdc_hosted = self.stdc_hosted;
        t.flags = self.flags.clone();
    }
}

/// The default C dialect without `-std=`. GCC switched from gnu11 to gnu17 in GCC 8
/// (c-family/c-opts.c), and to gnu23 in GCC 15. Clang switched to gnu17 in clang 11.
fn default_std(c: Compiler) -> Option<Option<u32>> {
    Some(Some(match c {
        Compiler::Gcc(5..=7, ..) => 201112,
        Compiler::Gcc(8..=14, ..) => 201710,
        Compiler::Gcc(15..=16, ..) => 202311,
        Compiler::Clang(3, 6.., _) | Compiler::Clang(4..=10, ..) => 201112,
        Compiler::Clang(11..=22, ..) => 201710,
        _ => return None,
    }))
}

fn stdc_version(std: &str) -> Option<u32> {
    Some(match std {
        "89" | "90" => return None,
        "99" | "9x" => 199901,
        "11" | "1x" => 201112,
        "17" | "18" => 201710,
        "23" | "2x" => 202311,
        _ => return None,
    })
}

/// The producer recorded for the compile unit of the source file `path`, when debug
/// information names a unit for it: the unit's file (made absolute with its directory) is
/// the path, or failing that one of the two ends the other (a unit built as `src/x.c` from
/// some directory, the source given here as `/checkout/src/x.c`).  None when no unit
/// matches, or when units that match record different producers.
pub fn unit_producer<'a>(units: &'a [crate::lines::CompUnit], path: &std::path::Path) -> Option<&'a str> {
    unit_value(units, path, |u| &u.producer)
}

/// The name the compiler was given for the source file `path` (its compile unit's
/// `DW_AT_name`, found as for [`unit_producer`]): None when no unit matches, or when units
/// that match were given different names.
pub fn unit_name<'a>(units: &'a [crate::lines::CompUnit], path: &std::path::Path) -> Option<&'a str> {
    unit_value(units, path, |u| &u.name)
}

/// What `value` says of the compile units of `path` (with a producer), if they agree.
fn unit_value<'a>(
    units: &'a [crate::lines::CompUnit],
    path: &std::path::Path,
    value: impl Fn(&'a crate::lines::CompUnit) -> &'a String,
) -> Option<&'a str> {
    fn parts(p: &str) -> Vec<&str> {
        let mut v: Vec<&str> = Vec::new();
        for c in p.split(['/', '\\']) {
            match c {
                "" | "." => {}
                ".." => {
                    v.pop();
                }
                _ => v.push(c),
            }
        }
        v
    }
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let full = full.to_string_lossy().into_owned();
    let mine = parts(&full);
    let ends = |a: &[&str], b: &[&str]| !a.is_empty() && b.ends_with(a);
    let pick = |exact: bool| -> Option<Option<&'a str>> {
        let mut found: Option<&'a str> = None;
        for u in units.iter().filter(|u| !u.producer.is_empty()) {
            let theirs_full = if u.name.starts_with('/') || u.comp_dir.is_empty() {
                u.name.clone()
            } else {
                format!("{}/{}", u.comp_dir, u.name)
            };
            let (theirs_full, theirs) = (parts(&theirs_full), parts(&u.name));
            let hit = if exact {
                theirs_full == mine
            } else {
                ends(&theirs, &mine) || ends(&mine, &theirs_full)
            };
            if hit {
                match found {
                    Some(p) if p != value(u).as_str() => return Some(None),
                    _ => found = Some(value(u).as_str()),
                }
            }
        }
        found.map(Some)
    };
    pick(true).or_else(|| pick(false)).flatten()
}

/// The (OLD, NEW) of an option that maps the prefixes of the names `__FILE__` gives, as
/// GCC reads it: `-ffile-prefix-map=OLD=NEW` or `-fmacro-prefix-map=OLD=NEW` (OLD up to the
/// first `=`).
pub fn prefix_map(option: &str) -> Option<(String, String)> {
    let v = (option.strip_prefix("-ffile-prefix-map=")).or_else(|| option.strip_prefix("-fmacro-prefix-map="))?;
    let (old, new) = v.split_once('=')?;
    Some((old.to_string(), new.to_string()))
}

/// The prefix maps a producer string records (`-ffile-prefix-map`, `-fmacro-prefix-map`), in
/// order.
pub fn producer_prefix_maps(producer: &str) -> Vec<(String, String)> {
    producer.split_whitespace().filter_map(prefix_map).collect()
}

/// The `__STDC_VERSION__` of a `-std=` value: `Some(None)` for a standard that does not
/// define it (C89 / C90), None for a name that is no C standard.
pub fn std_value(std: &str) -> Option<Option<u32>> {
    Some(match std {
        "c89" | "c90" | "gnu89" | "gnu90" | "iso9899:1990" => None,
        "iso9899:199409" => Some(199409),
        "iso9899:1999" | "iso9899:199x" => Some(199901),
        "iso9899:2011" => Some(201112),
        "iso9899:2017" | "iso9899:2018" => Some(201710),
        "iso9899:2024" => Some(202311),
        _ => {
            let v = std.strip_prefix("gnu").or_else(|| std.strip_prefix('c'))?;
            Some(stdc_version(v)?)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::c::FpContract;

    /// GCC 14.3 and later read a structure that holds an array of `char` as typeless; a
    /// snapshot between 14.2 and 14.3 is told by its date, and not told without one.
    /// The image names one compiler only where everything in it that names one names the
    /// same: not the first found (clang used to win over GCC whatever came first).
    #[test]
    fn one_compiler_named() {
        let gcc = "GCC: (Arm GNU Toolchain 13.2.rel1 (Build arm-13.7)) 13.2.1 20231009";
        let clang = "clang version 18.1.8";
        let one = |texts: &[&str]| sole_compiler(texts.iter().copied());
        assert_eq!(one(&[]), Compiler::Unknown);
        assert_eq!(one(&[gcc]), Compiler::Gcc(13, 2, 1));
        assert_eq!(
            one(&[gcc, "GNU C17 13.2.1 20231009 -mthumb -Os", "", "GNU AS 2.41"]),
            Compiler::Gcc(13, 2, 1)
        );
        assert_eq!(one(&[clang, "Linker: LLD 18.1.8"]), Compiler::Clang(18, 1, 8));
        // Both families, in either order, in two texts or in one `.comment`.
        assert_eq!(one(&[gcc, clang]), Compiler::Unknown);
        assert_eq!(one(&[clang, gcc]), Compiler::Unknown);
        assert_eq!(one(&[&format!("{gcc}; {clang}")]), Compiler::Unknown);
        assert_eq!(one(&[&format!("{clang}; {gcc}")]), Compiler::Unknown);
        // Two versions of one family (a library another release built).
        assert_eq!(one(&[gcc, "GCC: (GNU) 12.2.0"]), Compiler::Unknown);
        assert_eq!(one(&[&format!("{gcc}; {gcc}")]), Compiler::Gcc(13, 2, 1));
    }

    #[test]
    fn gcc_reads_char_arrays_as_typeless_from_14_3() {
        let of = |text: &str| gcc_char_array_typeless(compiler_of(text), Some(text));
        assert_eq!(of("GNU C17 13.2.1 20231009 -mthumb -Os"), Some(false));
        assert_eq!(of("GNU C11 13.3.1 20240614 -mthumb"), Some(false));
        assert_eq!(of("GNU C17 14.2.0 -mthumb"), Some(false));
        assert_eq!(of("GNU C17 14.2.1 20241119 -mthumb"), Some(false));
        assert_eq!(of("GNU C17 14.2.1 20250322 -mthumb"), None);
        assert_eq!(of("GNU C17 14.2.1 20250405 -mthumb"), Some(true));
        assert_eq!(of("GNU C17 14.2.1 -mthumb"), None);
        assert_eq!(of("GNU C17 14.3.1 20250623 -mthumb"), Some(true));
        assert_eq!(of("GNU C23 15.0.1 20250101 (experimental) -mthumb"), None);
        assert_eq!(of("GNU C23 15.2.1 20251203 -mthumb"), Some(true));
        assert_eq!(of("GNU C23 16.2.1 20260926 -mthumb"), Some(true));
        assert_eq!(
            of("GCC: (Arm GNU Toolchain 14.2.Rel1 (Build arm-14.52)) 14.2.1 20241119"),
            Some(false)
        );
        // (`--compiler` names a version only.)
        assert_eq!(gcc_char_array_typeless(Compiler::Gcc(14, 2, 1), None), None);
        assert_eq!(gcc_char_array_typeless(Compiler::Gcc(14, 2, 0), None), Some(false));
        assert_eq!(gcc_char_array_typeless(Compiler::Gcc(14, 3, 0), None), Some(true));
        assert_eq!(gcc_char_array_typeless(Compiler::Clang(19, 1, 0), None), None);
        assert_eq!(gcc_char_array_typeless(Compiler::Unknown, None), None);
    }

    /// Only operands that name the stack protector leave the unit's options each
    /// function's; a level, another option, or a form that is not a list of string literals
    /// does not.
    #[test]
    fn optimize_operands_that_keep_the_units_options() {
        for keeps in [
            "(\"no-stack-protector\")",
            " ( \"no-stack-protector\" ) ",
            "\"no-stack-protector\"",
            "(\"-fno-stack-protector\")",
            "(\"stack-protector-strong\", \"no-stack-protector\")",
            "(\"stack-protector-all,stack-protector-explicit\",\"stack-protector\")",
        ] {
            assert!(gcc_optimize_keeps_unit_options(keeps), "{keeps}");
        }
        for changes in [
            "",
            "()",
            "(\"O1\")",
            "(1)",
            "(\"no-strict-aliasing\")",
            "(\"no-stack-protector\", \"O1\")",
            "(\"no-stack-protector,O1\")",
            "(\"no-stack-protector\", 1)",
            "(\"no-stack-protector\" \"-all\")",
            "(\"no-stack-protector \")",
            "(\"no-stack-protector\\n\")",
            "(\"no-stack-protector\",)",
            "(\"no-stack-protector\"",
            "(OPTION)",
            "(\"fno-stack-protector\")",
            "(\"ffp-contract=off\")",
        ] {
            assert!(!gcc_optimize_keeps_unit_options(changes), "{changes}");
        }
    }

    /// What the operands say of strict aliasing by name: the option they leave in force,
    /// none, or that it cannot be told.
    #[test]
    fn optimize_operands_that_name_strict_aliasing() {
        for (text, says) in [
            ("(\"no-strict-aliasing\")", Some(Some(false))),
            ("\"-fno-strict-aliasing\"", Some(Some(false))),
            ("(\"O2,no-strict-aliasing\")", Some(Some(false))),
            ("( \"no-strict-aliasing\" , \"O2\" )", Some(Some(false))),
            ("(2, \"no-strict-aliasing\")", Some(Some(false))),
            ("(\"no-strict-aliasing\", \"strict-aliasing\")", Some(Some(true))),
            ("(\"strict-aliasing,-fno-strict-aliasing\")", Some(Some(false))),
            ("(\"O1\")", Some(None)),
            ("(3)", Some(None)),
            ("(\"no-stack-protector\", \"unroll-loops\")", Some(None)),
            // (No option of GCC's, which drops each with a warning.)
            ("(\"fno-strict-aliasing\")", None),
            ("(\" no-strict-aliasing\")", None),
            ("(\"no-strict-aliasing=1\")", None),
            // (Not read.)
            ("(LEVEL)", None),
            ("(\"O2\" \"no-strict-aliasing\")", None),
            ("(\"no-strict-\\x61liasing\")", None),
            ("(\"O2\"", None),
            ("", None),
        ] {
            assert_eq!(gcc_optimize_strict_aliasing(text), says, "{text}");
        }
    }

    /// What an operand that names the stack protector asks for: none, one, or both.
    #[test]
    fn optimize_operands_that_name_the_stack_protector() {
        for (operand, asked) in [
            ("no-stack-protector", Some(Some(false))),
            ("-fno-stack-protector", Some(Some(false))),
            ("stack-protector", Some(Some(true))),
            ("-fstack-protector-all", Some(Some(true))),
            ("stack-protector-strong,stack-protector-explicit", Some(Some(true))),
            ("stack-protector-all,no-stack-protector", Some(None)),
            ("no-stack-protector,stack-protector,no-stack-protector", Some(None)),
            ("", None),
            ("O1", None),
            ("no-stack-protector,O1", None),
            ("no-stack-protector,", None),
            ("fno-stack-protector", None),
            ("no-stack-protector-all", None),
            ("no-stack-protector ", None),
        ] {
            assert_eq!(gcc_optimize_stack_protector(operand), asked, "{operand:?}");
        }
    }

    #[test]
    fn gcc_contraction_requires_a_known_dialect_and_compiler() {
        let gcc = Compiler::Gcc(13, 3, 1);
        for (flag, expected) in [
            ("-std=gnu11", Some(FpContract::Fast)),
            ("-Os", Some(FpContract::Fast)),
            ("-std=c11", Some(FpContract::Off)),
            ("-ansi", Some(FpContract::Off)),
            ("-std=unknown", None),
            ("-funsafe-math-optimizations", None),
        ] {
            assert_eq!(gcc_default_contract(gcc, &[flag]), expected);
        }
        assert_eq!(gcc_default_contract(Compiler::Clang(16, 0, 0), &["-std=gnu11"]), None);
        assert_eq!(gcc_default_contract(Compiler::Unknown, &["-std=gnu11"]), None);
    }

    /// Contraction: GCC's default is `fast` in the GNU modes and `off` in the ISO ones,
    /// clang's is `on`, nothing is assumed of an unknown compiler; a recorded
    /// `-ffp-contract=` (or `-ffast-math`) wins, and a unit's own records replace the image's.
    #[test]
    fn fp_contract_defaults_and_records() {
        let gcc = Target {
            compiler: Compiler::Gcc(13, 2, 1),
            ..Default::default()
        };
        assert_eq!(gcc.fp_contract(), FpContract::Fast);
        assert_eq!(
            gcc.for_unit("GNU C11 13.2.1 -mthumb -std=c11 -O2").fp_contract(),
            FpContract::Off
        );
        assert_eq!(
            gcc.for_unit("GNU C17 13.2.1 -mthumb -O2").fp_contract(),
            FpContract::Fast
        );
        let off = gcc.for_unit("GNU C17 13.2.1 -mthumb -O2 -ffp-contract=off");
        assert_eq!(off.fp_contract(), FpContract::Off);
        assert_eq!(off.without_records().fp_contract_flag, None);
        assert_eq!(off.for_unit("GNU C11 13.3.1").fp_contract_flag, None);
        assert_eq!(
            off.for_unit("GNU C17 13.2.1 -mthumb -Os").fp_contract(),
            FpContract::Fast
        );
        assert_eq!(
            gcc.for_unit("GNU C11 13.2.1 -std=c11 -ffast-math").fp_contract(),
            FpContract::Fast
        );
        let clang = Target {
            compiler: Compiler::Clang(17, 0, 0),
            ..Default::default()
        };
        assert_eq!(clang.fp_contract(), FpContract::On);
        assert_eq!(Target::default().fp_contract(), FpContract::Off);
        assert_eq!(FpContract::parse("fast"), Some(FpContract::Fast));
        assert_eq!(FpContract::parse("bogus"), None);
    }
}
