//! What the compiler that built the binary predefines.
//!
//! Real headers (the toolchain's own `stdint.h`, newlib, vendor SDKs) are written against
//! the compiler's predefined macros: the types behind `int32_t`, the limits, the compiler
//! family and version, the architecture.  The source must be read the way the compiler read
//! it, so these follow what the binary records about its build; `-D` and `-U` override them.

use crate::image::Image;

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

/// Target description for the preprocessor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Target {
    pub compiler: Compiler,
    /// ARMv6-M or ARMv8-M Baseline: Thumb-1 only.
    pub thumb1: bool,
    /// `Tag_CPU_arch` of the build attributes, e.g. "v7E-M", when recorded.
    pub arch: Option<String>,
    /// Optimisation recorded in debug info: `Some(false)` for `-O0`.
    pub optimize: Option<bool>,
    pub optimize_size: bool,
    /// `-std=` recorded in debug info, as a `__STDC_VERSION__` value.
    pub stdc_version: Option<u32>,
    /// A hosted implementation (no `-ffreestanding` recorded).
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
}

impl Target {
    /// What the source was read as, for the report: the image's own records decide which
    /// compiler's predefined macros the preprocessor provides, and so which branches of
    /// `#ifdef __clang__` and the like are verified.  Those records are not authenticated.
    pub fn describe(&self) -> String {
        let compiler = match self.compiler {
            Compiler::Unknown => {
                "an unidentified compiler (an #if that depends on which one is refused: --compiler)".to_string()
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
            None => {}
        }
        if let Some(v) = self.stdc_version {
            s.push_str(&format!(", __STDC_VERSION__ {v}"));
        }
        match self.hosted {
            Some(true) => s.push_str(", hosted (library functions keep their standard contracts)"),
            Some(false) => s.push_str(", freestanding"),
            None => {}
        }
        if self.hard_float {
            s.push_str(", hard float");
        }
        if let Some(v) = self.feature_cmse() {
            s.push_str(&format!(", __ARM_FEATURE_CMSE {v}"));
        }
        s
    }

    /// The value of `__ARM_FEATURE_CMSE`, as GCC and clang predefine it: 1 for every ARMv8-M
    /// core (Baseline, Mainline, v8.1-M), 3 when the unit was also built with `-mcmse`; not
    /// defined for older cores.  Whether a unit was built with `-mcmse` is known only from its
    /// recorded flags (the producer string of `-g`, or `-grecord-gcc-switches`): without them
    /// it is read as built without, and `-D__ARM_FEATURE_CMSE=3` says otherwise.
    pub fn feature_cmse(&self) -> Option<u32> {
        let v8m = matches!(
            self.arch.as_deref(),
            Some("v8-M.baseline" | "v8-M.mainline" | "v8.1-M.mainline")
        );
        v8m.then_some(if self.cmse == Some(true) { 3 } else { 1 })
    }
}

/// Macros every ARM bare-metal compiler defines the same way, with GCC's choice of types.
const COMMON: &str = "\
#define __APCS_32__ 1\n\
#define __ARM_32BIT_STATE 1\n\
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
#define __FINITE_MATH_ONLY__ 0\n\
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
#define __GCC_ATOMIC_BOOL_LOCK_FREE 2\n\
#define __GCC_ATOMIC_CHAR16_T_LOCK_FREE 2\n\
#define __GCC_ATOMIC_CHAR32_T_LOCK_FREE 2\n\
#define __GCC_ATOMIC_CHAR8_T_LOCK_FREE 2\n\
#define __GCC_ATOMIC_CHAR_LOCK_FREE 2\n\
#define __GCC_ATOMIC_INT_LOCK_FREE 2\n\
#define __GCC_ATOMIC_LLONG_LOCK_FREE 1\n\
#define __GCC_ATOMIC_LONG_LOCK_FREE 2\n\
#define __GCC_ATOMIC_POINTER_LOCK_FREE 2\n\
#define __GCC_ATOMIC_SHORT_LOCK_FREE 2\n\
#define __GCC_ATOMIC_TEST_AND_SET_TRUEVAL 1\n\
#define __GCC_ATOMIC_WCHAR_T_LOCK_FREE 2\n\
#define __GCC_HAVE_SYNC_COMPARE_AND_SWAP_1 1\n\
#define __GCC_HAVE_SYNC_COMPARE_AND_SWAP_2 1\n\
#define __GCC_HAVE_SYNC_COMPARE_AND_SWAP_4 1\n\
#define __GCC_IEC_559 0\n\
#define __GCC_IEC_559_COMPLEX 0\n\
#define __GXX_ABI_VERSION 1021\n\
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

impl Target {
    /// What the binary records about the compiler and options that built it.
    pub fn for_image(image: &Image) -> Target {
        let mut t = Target {
            hard_float: image.hard_float,
            ..Target::default()
        };
        // Debug info describes the compilation of the user's code; `.comment` may also name
        // the compiler of a library that was linked in.
        let texts = image.producer.iter().chain(&image.meta.producers).chain(&image.comment);
        for text in texts {
            if t.compiler == Compiler::Unknown {
                t.compiler = compiler_of(text);
            }
        }
        let producers: Vec<&str> = (image.producer.iter().chain(&image.meta.producers))
            .map(String::as_str)
            .collect();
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
        t
    }

    /// What producer strings say about the options of the build: optimisation, `-std=` (or
    /// the language GCC names), `-ffreestanding`.  With several producers (several units),
    /// the last optimisation and standard recorded win, and the build is freestanding only
    /// if every unit that records its flags was built that way.
    fn apply_records(&mut self, producers: &[&str]) {
        let flags: Vec<&str> = (producers.iter())
            .filter(|p| p.contains(" -"))
            .flat_map(|p| p.split_whitespace())
            .collect();
        let mut std = None;
        // (A unit's own records replace the image's: one that records its flags without
        // `-ffp-contract=` was built with the default.)
        if !flags.is_empty() {
            self.fp_contract_flag = None;
        }
        for f in &flags {
            if let Some(v) = f.strip_prefix("-ffp-contract=") {
                self.fp_contract_flag = super::FpContract::parse(v).or(self.fp_contract_flag);
            } else if *f == "-ffast-math" || *f == "-Ofast" {
                self.fp_contract_flag = Some(super::FpContract::Fast);
            }
            match *f {
                "-O0" => self.optimize = Some(false),
                "-Os" | "-Oz" => (self.optimize, self.optimize_size) = (Some(true), true),
                "-O" | "-O1" | "-O2" | "-O3" | "-Og" | "-Ofast" => {
                    (self.optimize, self.optimize_size) = (Some(true), false)
                }
                _ => {}
            }
            if let Some(s) = f.strip_prefix("-std=") {
                std = stdc_version(s.trim_start_matches("gnu").trim_start_matches('c'));
                self.strict_ansi = s.starts_with('c') || s.starts_with("iso");
            } else if *f == "-ansi" {
                self.strict_ansi = true;
            }
        }
        // (One producer string is not known to be the one of the unit being read.)
        let mut recorded = producers.iter().filter(|p| p.contains(" -"));
        if !flags.is_empty() {
            self.hosted = Some(!recorded.all(|p| {
                p.split_whitespace()
                    .any(|f| f == "-ffreestanding" || f == "-fno-builtin")
            }));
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
        // `-mcmse`, as `-ffreestanding`: only if every unit that records its flags has it.
        let mut recorded = producers.iter().filter(|p| p.contains(" -"));
        if !flags.is_empty() {
            self.cmse = Some(recorded.all(|p| p.split_whitespace().any(|f| f == "-mcmse")));
            self.sanitize = Some(flags.iter().any(|f| f.starts_with("-fsanitize=")));
        }
        // GCC names the language in the producer string even without -std: "GNU C99 ...".
        let std = std.or_else(|| {
            (producers.iter())
                .find_map(|p| p.strip_prefix("GNU C"))
                .and_then(|r| stdc_version(r.split(' ').next().unwrap_or("")))
        });
        if std.is_some() {
            self.stdc_version = std;
        }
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
                def("__GNUC_STDC_INLINE__", &1);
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
                def("__GNUC_STDC_INLINE__", &1);
            }
            Compiler::Unknown => {}
        }
        if !matches!(self.compiler, Compiler::Gcc(..)) {
            for line in CLANG_TYPES.lines() {
                let name = line["#define ".len()..].split([' ', '(']).next().unwrap_or("");
                let _ = writeln!(o, "#undef {name}\n{line}");
            }
        }
        let mut def = |name: &str, value: &dyn std::fmt::Display| {
            let _ = writeln!(o, "#undef {name}\n#define {name} {value}");
        };
        if self.optimize != Some(false) && self.compiler != Compiler::Unknown {
            def("__OPTIMIZE__", &1);
            if self.optimize_size {
                def("__OPTIMIZE_SIZE__", &1);
            }
        }
        if let Some(v) = self.stdc_version {
            def("__STDC_VERSION__", &format_args!("{v}L"));
        }
        // A compiler is hosted unless told `-ffreestanding`: also when nothing is recorded
        // (a raw image), as the verifier then assumes too.
        def("__STDC_HOSTED__", &((self.hosted != Some(false)) as u32));
        if self.strict_ansi {
            def("__STRICT_ANSI__", &1);
        }
        if self.hard_float {
            def("__ARM_PCS_VFP", &1);
        } else {
            def("__SOFTFP__", &1);
            def("__ARM_PCS", &1);
        }
        def("__ARM_ARCH_PROFILE", &77);
        if self.thumb1 {
            let _ = writeln!(o, "#undef __thumb2__");
        }
        let mut def = |name: &str, value: &dyn std::fmt::Display| {
            let _ = writeln!(o, "#undef {name}\n#define {name} {value}");
        };
        def("__ARM_ARCH_ISA_THUMB", &(if self.thumb1 { 1 } else { 2 }));
        match self.arch.as_deref() {
            Some("v6-M" | "v6S-M") => {
                def("__ARM_ARCH", &6);
                def("__ARM_ARCH_6M__", &1);
            }
            Some("v7") => {
                def("__ARM_ARCH", &7);
                def("__ARM_ARCH_7M__", &1);
            }
            Some("v7E-M") => {
                def("__ARM_ARCH", &7);
                def("__ARM_ARCH_7EM__", &1);
            }
            Some("v8-M.baseline") => {
                def("__ARM_ARCH", &8);
                def("__ARM_ARCH_8M_BASE__", &1);
            }
            Some("v8-M.mainline" | "v8.1-M.mainline") => {
                def("__ARM_ARCH", &8);
                def("__ARM_ARCH_8M_MAIN__", &1);
            }
            _ => {}
        }
        if let Some(v) = self.feature_cmse() {
            def("__ARM_FEATURE_CMSE", &v);
        }
        o
    }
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
