//! Constant-time verification (`src/ct.rs`): the corpus `tests/corpus/ct.c` built with GCC
//! and clang for the Cortex-M0, M3 and M4 at every optimisation level.
//!
//! * `ct_*` functions are constant-time idioms: PROVED and constant time, except in the builds
//!   listed by `compiler_leaks`, where the compiler turned them into code that branches on a
//!   secret.  `cand_*` functions are idioms that are constant time in C and known candidates
//!   for such leaks: the same list says exactly where they leak.  The list is the finding.
//! * `leak_*` functions are not constant time: CT-VIOLATION in every build (the 64-bit product
//!   only where UMULL is variable-time).
//!
//! The tests skip a compiler that is not installed or cannot build for the target.  GCC needs
//! a `CPATH` with the corpus include directory when it has no C library of its own.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

#[derive(Clone, Copy)]
struct Cc {
    name: &'static str,
    bin: &'static str,
    target: &'static [&'static str],
    levels: &'static [&'static str],
}

const GCC: Cc = Cc {
    name: "gcc",
    bin: "arm-none-eabi-gcc",
    target: &[],
    levels: &["-O0", "-O1", "-O2", "-O3", "-Os"],
};

const CLANG: Cc = Cc {
    name: "clang",
    bin: "clang",
    target: &["--target=arm-none-eabi"],
    levels: &["-O0", "-O1", "-O2", "-O3", "-Os", "-Oz"],
};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn corpus() -> PathBuf {
    root().join("tests/corpus/ct.c")
}

fn include() -> PathBuf {
    root().join("include")
}

impl Cc {
    /// Build `src` to an object: with debug information (for the source lines of violations)
    /// and with every warning an error (the annotations must cost nothing to a compiler).
    fn try_compile(&self, src: &Path, cpu: &str, level: &str) -> Result<PathBuf, String> {
        self.try_compile_with(src, cpu, level, &[])
    }

    /// The same with macros defined (`-D`).
    fn try_compile_with(&self, src: &Path, cpu: &str, level: &str, defines: &[&str]) -> Result<PathBuf, String> {
        self.try_compile_flags(src, cpu, level, defines, &[])
    }

    /// The same with further compiler flags.
    fn try_compile_flags(
        &self,
        src: &Path,
        cpu: &str,
        level: &str,
        defines: &[&str],
        flags: &[&str],
    ) -> Result<PathBuf, String> {
        static SERIAL: AtomicU32 = AtomicU32::new(0);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct");
        std::fs::create_dir_all(&dir).unwrap();
        let stem = src.file_stem().unwrap().to_string_lossy();
        let tag: String = (defines.iter().chain(flags))
            .map(|d| format!("-{}", d.trim_start_matches('-')))
            .collect();
        let obj = dir.join(format!("{stem}{tag}-{}-{cpu}{level}.o", self.name));
        let part = dir.join(format!(
            "{stem}{tag}-{}-{cpu}{level}.{}.{}.part",
            self.name,
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let (core, hard) = match cpu.strip_suffix("+hard") {
            Some(core) => (core, true),
            None => (cpu, false),
        };
        let float: &[&str] = match (hard, core) {
            (false, _) => &["-mfloat-abi=soft"],
            (true, "cortex-m7") => &["-mfloat-abi=hard", "-mfpu=fpv5-d16"],
            (true, _) => &["-mfloat-abi=hard", "-mfpu=fpv4-sp-d16"],
        };
        let out = cc_cache::output(
            Command::new(self.bin)
                .args(self.target)
                .args(["-mthumb", &format!("-mcpu={core}"), level, "-g", "-ffreestanding"])
                .args(float)
                .args(defines.iter().map(|d| format!("-D{d}")))
                .args(flags)
                .args(["-Wall", "-Wextra", "-Werror", "-c"])
                .arg("-I")
                .arg(include())
                .arg(src)
                .arg("-o")
                .arg(&part),
        )
        .map_err(|e| e.to_string())?;
        if !out.status.success() {
            let _ = std::fs::remove_file(&part);
            return Err(String::from_utf8_lossy(&out.stderr).into_owned());
        }
        std::fs::rename(&part, &obj).map_err(|e| e.to_string())?;
        Ok(obj)
    }

    fn compile(&self, cpu: &str, level: &str) -> PathBuf {
        self.try_compile(&corpus(), cpu, level)
            .unwrap_or_else(|e| panic!("{} {cpu} {level} failed: {e}", self.bin))
    }

    fn available(&self) -> bool {
        let flags = [self.target, &["-mthumb", "-mcpu=cortex-m3"]].concat();
        toolchain::available(self.bin, &flags, self.name)
    }
}

/// Verify the object built for `cpu`, as `--cpu` names the core (GCC records only the
/// architecture, which does not tell a Cortex-M4 from an M7).
fn check_with(obj: &Path, cpu: &str, undefine: &[&str], opts: Options) -> Report {
    check_source(obj, &corpus(), cpu, undefine, &[], opts)
}

/// The same for the source `src`, with macros defined (`defines`) and undefined.
fn check_source(obj: &Path, src: &Path, cpu: &str, undefine: &[&str], defines: &[&str], opts: Options) -> Report {
    check_source_as(obj, src, cpu, (undefine, defines), None, opts)
}

/// The same, with cverif told that the program is hosted or freestanding (`hosted`), as its
/// `-fhosted` and `-ffreestanding` do, where the build was given that option.
fn check_source_as(
    obj: &Path,
    src: &Path,
    cpu: &str,
    (undefine, defines): (&[&str], &[&str]),
    hosted: Option<bool>,
    opts: Options,
) -> Report {
    let src = src.to_path_buf();
    let defines: Vec<(String, String)> = defines.iter().map(|d| (d.to_string(), "1".to_string())).collect();
    let mut image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let core = cpu.strip_suffix("+hard").unwrap_or(cpu);
    image.profile = image.profile.declared(Some(core), None).expect("a known core");
    let undefines: Vec<String> = undefine.iter().map(|s| s.to_string()).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image);
            copts.include_dirs.push(include());
            copts.undefines = undefines;
            copts.defines.extend(defines);
            copts.hosted = hosted.or(copts.hosted);
            let prog = cverif::c::parse_files(&[src], &copts).expect("parse C");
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

fn options() -> Options {
    {
        let mut built = Options::default();
        built.jobs = 2;
        built.work_limit = 200_000;
        built.time_limit = Duration::from_secs(600);
        built
    }
}

fn check(obj: &Path, cpu: &str) -> Report {
    check_with(obj, cpu, &[], options())
}

/// Build the corpus for `cpu` at `level` and verify it.
fn build(cc: Cc, cpu: &str, level: &str) -> Report {
    check(&cc.compile(cpu, level), cpu)
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} was not verified"))
}

fn claim(f: &FuncReport) -> &str {
    f.constant_time.as_ref().map_or("none", |c| c.claim)
}

/// Where the compilers turn constant-time C into machine code that is not: (compiler, core,
/// optimisation levels, functions).  Found with GCC 16.2 and Apple clang 21 (see
/// `INTRODUCED_IN_GCC` and `FIXED_IN_CLANG` for other releases); each is a branch
/// on a secret, or (clang, 64-bit comparison) a load from a stack address chosen by a secret.
const COMPILER_LEAKS: &[(&str, &str, &[&str], &[&str])] = &[
    // The conditional operator is a branch at -O0 everywhere (not constant-time C anyway).
    ("gcc", "cortex-m3", &["-O0"], &["cand_ternary"]),
    ("gcc", "cortex-m4", &["-O0"], &["cand_ternary"]),
    ("clang", "cortex-m3", &["-O0"], &["cand_ternary"]),
    ("clang", "cortex-m4", &["-O0"], &["cand_ternary"]),
    ("gcc", "cortex-m7", &["-O0"], &["cand_ternary"]),
    ("clang", "cortex-m7", &["-O0"], &["cand_ternary"]),
    // A mask from a 64-bit comparison selects between stack arguments: GCC branches, clang
    // computes the address of the one to load with IT instructions.
    ("gcc", "cortex-m3", &["-O2", "-O3", "-Os"], &["cand_mask_lt64"]),
    ("gcc", "cortex-m4", &["-O2", "-O3", "-Os"], &["cand_mask_lt64"]),
    ("gcc", "cortex-m7", &["-O1", "-O2", "-O3", "-Os"], &["cand_mask_lt64"]),
    (
        "clang",
        "cortex-m7",
        &["-O1", "-O2", "-O3", "-Os", "-Oz"],
        &["cand_mask_lt64"],
    ),
    (
        "clang",
        "cortex-m3",
        &["-O1", "-O2", "-O3", "-Os", "-Oz"],
        &["cand_mask_lt64"],
    ),
    (
        "clang",
        "cortex-m4",
        &["-O1", "-O2", "-O3", "-Os", "-Oz"],
        &["cand_mask_lt64"],
    ),
    // Absolute value with a sign mask: a conditional return (`it pl; bxpl lr`) or a branch.
    ("clang", "cortex-m3", &["-Os", "-Oz"], &["cand_abs"]),
    ("clang", "cortex-m4", &["-Os", "-Oz"], &["cand_abs"]),
    ("clang", "cortex-m7", &["-Os", "-Oz"], &["cand_abs"]),
    // ARMv6-M has no IT blocks: masks made from comparisons become branches.
    (
        "gcc",
        "cortex-m0",
        &["-O0"],
        &["cand_ternary", "cand_max_s", "cand_mask_lt64"],
    ),
    (
        "gcc",
        "cortex-m0",
        &["-O1", "-O2", "-Os"],
        &[
            "cand_mask_lt",
            "cand_mask_lt64",
            "cand_select_nz",
            "cand_ternary",
            "cand_min_lt",
            "cand_lookup_eq",
            "cand_max_s",
        ],
    ),
    (
        "gcc",
        "cortex-m0",
        &["-O3"],
        &[
            "cand_mask_lt",
            "cand_mask_lt64",
            "cand_select_nz",
            "cand_ternary",
            "cand_min_lt",
            "cand_max_s",
        ],
    ),
    (
        "clang",
        "cortex-m0",
        &["-O0", "-O1", "-O2", "-O3", "-Os", "-Oz"],
        &[
            "cand_mask_lt",
            "cand_mask_lt64",
            "cand_select_nz",
            "cand_ternary",
            "cand_min_lt",
            "cand_eq_mask",
            "cand_lookup_eq",
            "cand_max_s",
        ],
    ),
    // clang recognises the branch-free minimum and maximum, the masked table scan, and the
    // masked select of `ct_select` once inlined, and branches.
    (
        "clang",
        "cortex-m0",
        &["-O1", "-O2", "-O3", "-Os", "-Oz"],
        &["ct_lookup", "ct_min", "ct_max", "ct_calls_ct"],
    ),
    // ... and turns the accumulated boolean into an early exit.
    ("clang", "cortex-m0", &["-O1", "-Os", "-Oz"], &["cand_bool_acc"]),
];

/// Builds in which the equivalence proof of a function runs out of budget, so that the claim is
/// bounded: GCC -O3 versions the swap loop on whether the two arrays overlap.
const EQUIVALENCE_BOUNDED: &[(&str, &[&str], &str)] = &[("gcc", &["-O3"], "ct_cswap8")];

/// Leaks of `COMPILER_LEAKS` that later releases of LLVM's clang no longer make: (function,
/// first major version without it).  clang 22 makes the absolute value a predicated negation
/// (`cmp r0, #0; it mi; negmi r0, r0`), with no branch and no conditional return.
const FIXED_IN_CLANG: &[(&str, u32)] = &[("cand_abs", 22)];

/// Leaks of `COMPILER_LEAKS` that earlier releases of GCC do not make: (function, first major
/// version with it).  Up to GCC 15, ARMv6-M builds the comparison masks without a branch (`cmp;
/// sbcs` for `a < b`, `subs; sbcs` for `c != 0`); GCC 16 sees through the mask to a select and
/// branches on the comparison (`cmp r0, r1; bcs`), at -O1 and above.  (Checked on GCC 13.2,
/// 13.4, 14.4, 15.3, 16.1 and 16.2.)
const INTRODUCED_IN_GCC: &[(&str, u32)] = &[("cand_mask_lt", 16), ("cand_select_nz", 16)];

/// The major version of arm-none-eabi-gcc (`-dumpversion`: `16.2.1`, or `13` for some builds).
fn gcc_major() -> Option<u32> {
    static MAJOR: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *MAJOR.get_or_init(|| {
        let out = Command::new(GCC.bin).arg("-dumpversion").output().ok()?;
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .split('.')
            .next()?
            .parse()
            .ok()
    })
}

/// The major version of LLVM's clang (`clang version 22.1.8`); None for another clang (Apple's
/// numbers its releases differently) or none.
fn clang_major() -> Option<u32> {
    static MAJOR: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *MAJOR.get_or_init(|| {
        let out = Command::new(CLANG.bin).arg("--version").output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let first = text.lines().next()?;
        let rest = first.strip_prefix("clang version ").or_else(|| {
            // (a distribution's build: "Ubuntu clang version 18.1.3 (...)")
            (!first.starts_with("Apple")).then(|| first.split_once(" clang version ").map(|s| s.1))?
        })?;
        rest.split('.').next()?.trim().parse().ok()
    })
}

/// The entries of a core apply to its hard-float builds too (`cortex-m4+hard`).
fn compiler_leaks(cc: &str, cpu: &str, level: &str) -> Vec<&'static str> {
    let core = cpu.strip_suffix("+hard").unwrap_or(cpu);
    let fixed = |f: &str| {
        (cc == "clang"
            && FIXED_IN_CLANG
                .iter()
                .any(|&(g, v)| g == f && clang_major().is_some_and(|m| m >= v)))
            || (cc == "gcc"
                && INTRODUCED_IN_GCC
                    .iter()
                    .any(|&(g, v)| g == f && gcc_major().is_some_and(|m| m < v)))
    };
    COMPILER_LEAKS
        .iter()
        .filter(|l| l.0 == cc && l.1 == core && l.2.contains(&level))
        .flat_map(|l| l.3.iter().copied())
        .filter(|f| !fixed(f))
        .collect()
}

/// Every function of the corpus where it belongs.
fn expect(cc: &str, cpu: &str, level: &str, r: &Report) -> Vec<String> {
    let leaks = compiler_leaks(cc, cpu, level);
    let mut bad = Vec::new();
    for f in &r.funcs {
        let n = f.name.as_str();
        let is_violation = matches!(f.status, Status::CtViolation(_));
        let ct_proved = f.status == Status::Proved && claim(f) == "proved";
        let bounded = matches!(f.status, Status::Bounded(_)) && claim(f) == "bounded";
        let ok = if leaks.contains(&n) {
            is_violation
        } else if EQUIVALENCE_BOUNDED
            .iter()
            .any(|e| e.0 == cc && e.1.contains(&level) && e.2 == n)
        {
            ct_proved || bounded
        } else if n == "ct_memcmp" {
            // A loop over a public length: proved by induction or explored to a bound.
            (f.status == Status::Proved && claim(f) == "proved")
                || (matches!(f.status, Status::Bounded(_)) && claim(f) == "bounded")
        } else if n == "leak_mul64" && cpu.starts_with("cortex-m4") {
            // UMULL takes one cycle on the M4: the product is constant time there.
            ct_proved
        } else if n.starts_with("fp_") {
            // Fixed-latency FPU instructions on the M4 only; soft float calls variable-time
            // library routines, and nothing documents the M7's FPU timing as fixed.
            if cpu == "cortex-m4+hard" {
                ct_proved
            } else {
                is_violation
            }
        } else if n == "leak_delay" {
            // Never a constant-time claim; found by exploration or bounded by the induction.
            is_violation || (matches!(f.status, Status::Bounded(_)) && claim(f) == "bounded")
        } else if n.starts_with("leak_") {
            is_violation
        } else if n.starts_with("ct_") || n.starts_with("cand_") {
            ct_proved
        } else if n == "key_byte_helper" || n == "key_test_helper" {
            // Checked for its caller where the call is kept (GCC -O3 inlines it).
            let checked = |c: &str| f.constant_time.as_ref().is_some_and(|ct| ct.checked_for == [c]);
            (f.status == Status::Proved && f.constant_time.is_none())
                || if n == "key_byte_helper" {
                    ct_proved && checked("leak_key_result")
                } else {
                    is_violation && checked("leak_key_callee")
                }
        } else if n == "plain_lookup_helper" {
            // Not marked; checked for the secret its caller gives it.
            is_violation && f.constant_time.as_ref().is_some_and(|c| !c.checked_for.is_empty())
        } else if n == "plain_helper" {
            ct_proved
                && f.constant_time
                    .as_ref()
                    .is_some_and(|c| c.checked_for == ["ct_calls_plain"])
        } else {
            f.status == Status::Proved && f.constant_time.is_none()
        };
        if !ok {
            bad.push(format!(
                "  {cc} {cpu} {level}: {} {n} [{}]: {}",
                f.status.label(),
                claim(f),
                f.status.detail()
            ));
        }
        // A violation names the source line of the instruction (the objects have debug information).
        if is_violation
            && f.constant_time
                .as_ref()
                .is_some_and(|c| c.violation.is_some() && c.source.is_none())
        {
            bad.push(format!("  {cc} {cpu} {level}: {n}: violation without a source line"));
        }
    }
    for want in [
        "ct_memcmp16",
        "ct_lookup",
        "leak_sbox",
        "cand_abs",
        "leak_delay",
        "plain_mix",
        "fp_scale",
        "ct_calls_ct_ni",
    ] {
        if !r.funcs.iter().any(|f| f.name == want) {
            bad.push(format!("  {cc} {cpu} {level}: {want} was not verified"));
        }
    }
    bad
}

fn matrix(cc: Cc, cpu: &str) {
    if !cc.available() {
        return;
    }
    let mut bad = Vec::new();
    for level in cc.levels {
        let r = build(cc, cpu, level);
        let v = r
            .funcs
            .iter()
            .filter(|f| matches!(f.status, Status::CtViolation(_)))
            .count();
        eprintln!(
            "ct.c {} {cpu} {level}: {} functions, {v} not constant time",
            cc.name,
            r.funcs.len()
        );
        bad.extend(expect(cc.name, cpu, level, &r));
    }
    assert!(bad.is_empty(), "unexpected constant-time results:\n{}", bad.join("\n"));
}

#[test]
fn gcc_cortex_m0() {
    matrix(GCC, "cortex-m0");
}

#[test]
fn gcc_cortex_m3() {
    matrix(GCC, "cortex-m3");
}

#[test]
fn gcc_cortex_m4() {
    matrix(GCC, "cortex-m4");
}

#[test]
fn clang_cortex_m0() {
    matrix(CLANG, "cortex-m0");
}

#[test]
fn clang_cortex_m3() {
    matrix(CLANG, "cortex-m3");
}

#[test]
fn clang_cortex_m4() {
    matrix(CLANG, "cortex-m4");
}

#[test]
fn gcc_cortex_m4_hard_float() {
    matrix(GCC, "cortex-m4+hard");
}

#[test]
fn clang_cortex_m4_hard_float() {
    matrix(CLANG, "cortex-m4+hard");
}

#[test]
fn gcc_cortex_m7_hard_float() {
    matrix(GCC, "cortex-m7+hard");
}

#[test]
fn clang_cortex_m7_hard_float() {
    matrix(CLANG, "cortex-m7+hard");
}

/// Calls compared as calls: a constant-time caller of a constant-time callee verified on its
/// own rests on the callee; secrets given to a callee marked constant time that is not, or to
/// one that is not marked, make the caller a violation.
#[test]
fn modular_calls() {
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for level in ["-O1", "-O2", "-Os"] {
            let r = build(cc, "cortex-m3", level);
            let ok = func(&r, "ct_calls_ct_ni");
            let ct = ok.constant_time.as_ref().expect("marked");
            assert_eq!(ct.claim, "proved", "{} {level}: {}", cc.name, ok.status.detail());
            assert!(
                ct.rests_on.iter().any(|c| c.0 == "ct_mix_ni" && c.1 == "proved"),
                "{} {level}: {:?}",
                cc.name,
                ct.rests_on
            );
            let bad = func(&r, "leak_calls_leaky");
            assert!(
                matches!(&bad.status, Status::CtViolation(d) if d.contains("leak_sbox_ni")),
                "{} {level}: {}",
                cc.name,
                bad.status.detail()
            );
            let plain = func(&r, "leak_calls_plain");
            assert!(
                matches!(&plain.status, Status::CtViolation(d) if d.starts_with("gives secrets to plain_lookup_helper, ")),
                "{} {level}: {}",
                cc.name,
                plain.status.detail()
            );
            // A function that is not marked, checked for what its caller gives it.
            let ok = func(&r, "ct_calls_plain");
            let ct = ok.constant_time.as_ref().expect("marked");
            assert!(
                ok.status == Status::Proved
                    && ct.claim == "proved"
                    && ct.rests_on.iter().any(|c| c.0 == "plain_helper" && c.1 == "proved"),
                "{} {level}: {} {:?}",
                cc.name,
                ok.status.detail(),
                ct.rests_on
            );
            // Not with --no-ct-callees: a violation, as before such callees were checked.
            let mut strict = options();
            strict.ct.no_callees = true;
            let obj = cc.compile("cortex-m3", level);
            let r = check_with(&obj, "cortex-m3", &[], strict);
            let plain = func(&r, "ct_calls_plain");
            assert!(
                matches!(&plain.status, Status::CtViolation(d) if d.contains("argument 1 of the call to plain_helper")),
                "{} {level} --no-ct-callees: {}",
                cc.name,
                plain.status.detail()
            );
            assert!(func(&r, "plain_helper").constant_time.is_none());
        }
    }
}

/// The line of the corpus that contains `text`.
fn line_of(text: &str) -> u32 {
    let src = std::fs::read_to_string(corpus()).unwrap();
    src.lines().position(|l| l.contains(text)).expect("text in the corpus") as u32 + 1
}

/// What the reports say: the instruction, the timing on the core, the witness, the line.
#[test]
fn reasons_and_witnesses() {
    if GCC.available() {
        let r = build(GCC, "cortex-m3", "-O2");
        let d = |n: &str| func(&r, n).status.detail().to_string();
        assert!(
            d("leak_mod").contains("udiv") && d("leak_mod").contains("Cortex-M3"),
            "{}",
            d("leak_mod")
        );
        assert!(d("leak_mul64").contains("umull") && d("leak_mul64").contains("finish early"));
        assert!(
            d("leak_memcmp").contains("a[0]") && d("leak_memcmp").contains("b[0]"),
            "{}",
            d("leak_memcmp")
        );
        assert!(
            d("leak_sbox").contains("address of a 1-byte load"),
            "{}",
            d("leak_sbox")
        );
        assert!(d("leak_call").contains("argument 1 of the call to ext_consume"));
        assert!(
            d("leak_calls_plain").contains("plain_lookup_helper"),
            "{}",
            d("leak_calls_plain")
        );
        assert!(d("leak_key_index").contains("device_key[3]"), "{}", d("leak_key_index"));
        let sbox = func(&r, "leak_sbox").constant_time.clone().unwrap();
        let v = sbox.violation.expect("a violation");
        // (GCC places the load on the line of the closing brace.)
        let line = sbox.source.map(|s| s.1).unwrap_or(0);
        let want = line_of("return sbox[x & 0xff];");
        assert!(line == want || line == want + 1, "line {line}, expected {want}");
        assert!(v.witness.contains("with secret x = "), "{}", v.witness);
        // A constant-time function given secrets for its secret parameters.
        assert_eq!(claim(func(&r, "ct_calls_ct")), "proved");
        // An object marked secret, read but not used in an address.
        assert_eq!(claim(func(&r, "ct_key_diff")), "proved");
        let m0 = build(GCC, "cortex-m0", "-Os");
        let d = func(&m0, "leak_mod").status.detail().to_string();
        assert!(d.contains("__aeabi_uidivmod"), "{d}");
    }
    if CLANG.available() {
        let r = build(CLANG, "cortex-m3", "-O2");
        let d = func(&r, "leak_condload").status.detail().to_string();
        assert!(d.contains("in an IT block") && d.contains("ldr"), "{d}");
        assert_eq!(claim(func(&r, "cand_mask_lt")), "proved");
    }
}

/// Loops: a public trip count proved by induction keeps the constant-time claim for every
/// iteration; a secret that reaches an address only in a later iteration never gets one.
/// (`leak_delay` was BOUNDED, "constant time only for the loop iterations explored": the
/// third iteration, where the secret reaches the table index, is on a path the branch depth
/// limit cuts, on which the binary is now run on for the timing check (#210), and the load
/// is found there.)
#[test]
fn loops_by_induction() {
    if !GCC.available() {
        return;
    }
    let r = build(GCC, "cortex-m3", "-O2");
    let f = func(&r, "ct_memcmp");
    assert_eq!(f.status, Status::Proved);
    let note = &f.constant_time.as_ref().unwrap().note;
    assert!(note.contains("every loop iteration"), "{note}");
    let r = build(GCC, "cortex-m0", "-Os");
    let f = func(&r, "leak_delay");
    assert!(
        matches!(&f.status, Status::CtViolation(d) if d.contains("the address of a 1-byte load depends on secrets")),
        "{}: {}",
        f.status.label(),
        f.status.detail()
    );
    assert_eq!(claim(f), "violation");
}

/// The checks of constant time add obligations; they change nothing about equivalence.
#[test]
fn equivalence_unchanged() {
    for (cc, cpu) in [(GCC, "cortex-m3"), (CLANG, "cortex-m0")] {
        if !cc.available() {
            continue;
        }
        let obj = cc.compile(cpu, "-Os");
        let with = check(&obj, cpu);
        let without = check_with(&obj, cpu, &["__CVERIF__"], options());
        assert!(without.funcs.iter().all(|f| f.constant_time.is_none()));
        for f in &without.funcs {
            let g = func(&with, &f.name);
            // The same verdict, except that a violation replaces it, and that a function whose
            // selects on secrets are executed as such (not as two paths) may be proved where
            // the exploration of both paths ran out of budget.  Never a mismatch of its own.
            let same = match (&f.status, &g.status) {
                (Status::Mismatch(_), s) | (s, Status::Mismatch(_)) => {
                    matches!(s, Status::Mismatch(_))
                }
                // (or bounded: the equivalence proved by induction, constant time not).
                (Status::Proved, s) => {
                    matches!(s, Status::Proved | Status::CtViolation(_))
                        || matches!(s, Status::Bounded(_)) && claim(g) == "bounded"
                }
                (_, Status::CtViolation(_)) => true,
                (Status::Bounded(_), Status::Proved) => g.constant_time.is_some(),
                (a, b) => a.label() == b.label(),
            };
            if f.constant_time.is_none() && g.constant_time.is_none() {
                assert_eq!(f.status, g.status, "{}: an unmarked function", f.name);
            }
            assert!(
                same,
                "{} {cpu}: {} is {} without the marks, {} with",
                cc.name,
                f.name,
                f.status.label(),
                g.status.label()
            );
        }
    }
}

/// The annotations of `include/cverif.h` reach the program: `CT` on a declaration or a
/// definition, `SECRET` on parameters (any declaration) and on objects.
#[test]
fn annotations_parse() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("annotations.c");
    std::fs::write(
        &src,
        "#include \"cverif.h\"\n\
         SECRET unsigned char key[16];\n\
         unsigned char nonce[16];\n\
         CT int f(const unsigned char *SECRET a, int n);\n\
         int f(const unsigned char *a, SECRET int n) { return a[0] + n; }\n\
         int g(int x) CT;\n\
         int g(int x) { return x; }\n\
         int h(int x) { return x; }\n",
    )
    .unwrap();
    let copts = {
        let mut built = cverif::c::Options::default();
        built.include_dirs = vec![include()];
        built
    };
    let p = cverif::c::parse_files(std::slice::from_ref(&src), &copts).expect("parse");
    let ct: Vec<&str> = p.constant_time.iter().map(|s| &**s).collect();
    assert!(ct.contains(&"f") && ct.contains(&"g") && !ct.contains(&"h"), "{ct:?}");
    let f: Vec<usize> = p.secret_params.get("f").unwrap().iter().copied().collect();
    assert_eq!(f, vec![0, 1]);
    assert!(p.secret_globals.iter().any(|g| &**g == "key"));
    assert!(!p.secret_globals.iter().any(|g| &**g == "nonce"));
    // Without __CVERIF__ the macros are empty: nothing is marked.
    let copts = {
        let mut built = cverif::c::Options::default();
        built.include_dirs = vec![include()];
        built.undefines = vec!["__CVERIF__".into()];
        built
    };
    let p = cverif::c::parse_files(&[src], &copts).expect("parse");
    assert!(p.constant_time.is_empty() && p.secret_params.is_empty() && p.secret_globals.is_empty());
}

fn cli(obj: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .args(args)
        .arg("-I")
        .arg(include())
        .arg(obj)
        .arg(corpus())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn line_for<'a>(out: &'a str, name: &str) -> &'a str {
    out.lines()
        .find(|l| l.split_whitespace().nth(1) == Some(name))
        .unwrap_or_else(|| panic!("no line for {name} in\n{out}"))
}

/// The command-line forms, for code whose source cannot carry the annotations.
#[test]
fn command_line() {
    if !GCC.available() {
        return;
    }
    let obj = GCC.compile("cortex-m3", "-O2");
    let json = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct").join("cli.json");
    let (code, out) = cli(
        &obj,
        &[
            "--constant-time",
            "plain_lookup:k",
            "--secret",
            "session_nonce",
            "--constant-time",
            "plain_mix:*tbl",
            "--only",
            "plain_lookup",
            "--only",
            "plain_mix",
            "--json",
            json.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 1, "{out}");
    assert!(line_for(&out, "plain_lookup").starts_with("CT-VIOLATION"), "{out}");
    assert!(
        line_for(&out, "plain_lookup").contains("address of a 4-byte load"),
        "{out}"
    );
    assert!(
        line_for(&out, "plain_mix").starts_with("PROVED") && line_for(&out, "plain_mix").contains("[constant time]")
    );
    assert!(out.contains("verdict:         CT-VIOLATION"), "{out}");
    let j = std::fs::read_to_string(&json).unwrap();
    assert!(j.contains("\"verdict\": \"ct-violation\""), "{j}");
    assert!(j.contains("\"status\":\"ct-violation\""));
    assert!(j.contains("\"constant_time\":{\"claim\":\"violation\""));
    assert!(j.contains("\"witness\":"));
    assert!(j.contains("\"constant_time\":{\"claim\":\"proved\",\"note\":\"constant time\""));
    // Positions work as well as names; the timing model can be chosen.
    let (code, out) = cli(&obj, &["--constant-time", "plain_mix:0", "--only", "plain_mix"]);
    assert_eq!(code, 0, "{out}");
    assert!(line_for(&out, "plain_mix").contains("[constant time]"), "{out}");
    let (code, out) = cli(&obj, &["--constant-time", "plain_lookup:1", "--only", "plain_lookup"]);
    assert_eq!(code, 1, "{out}");
    assert!(line_for(&out, "plain_lookup").contains("with secret tbl = "), "{out}");
    let (code, out) = cli(&obj, &["--cpu", "cortex-m4", "--only", "leak_mul64"]);
    assert_eq!(code, 0, "{out}");
    assert!(line_for(&out, "leak_mul64").contains("[constant time]"), "{out}");
    // Names that do not exist are errors.
    let (code, _) = cli(&obj, &["--constant-time", "no_such_function"]);
    assert_eq!(code, 2);
    let (code, _) = cli(&obj, &["--constant-time", "plain_lookup:zz"]);
    assert_eq!(code, 2);
    let (code, _) = cli(&obj, &["--secret", "no_such_object"]);
    assert_eq!(code, 2);
}

fn run_cverif(args: &[&std::ffi::OsStr]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_cverif")).args(args).output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

fn tool(bin: &str, args: &[&std::ffi::OsStr]) -> Vec<u8> {
    let out = Command::new(bin).args(args).output().expect(bin);
    assert!(out.status.success(), "{bin}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// `nm` output with marks added after the names in `marks`.
fn mark_table(nm: &str, marks: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for line in nm.lines() {
        out.push_str(line);
        let name = line.split_whitespace().last().unwrap_or("");
        if let Some((_, m)) = marks.iter().find(|(n, _)| *n == name) {
            out.push(' ');
            out.push_str(m);
        }
        out.push('\n');
    }
    out
}

/// What `tests/corpus/ct_tags.c` must give with the marks of its symbol table.
fn expect_tagged(out: &str, code: i32, what: &str) {
    assert_eq!(code, 1, "{what}:\n{out}");
    for f in ["tag_compare", "tag_key_mix"] {
        let l = line_for(out, f);
        assert!(
            l.starts_with("PROVED") && l.contains("[constant time"),
            "{what}: {f}\n{out}"
        );
    }
    for f in ["tag_compare_leaky", "tag_key_lookup"] {
        assert!(line_for(out, f).starts_with("CT-VIOLATION"), "{what}: {f}\n{out}");
    }
}

/// Constant-time marks shipped in a symbol table (`ct=...`, `secret` after a name) for a
/// source without any annotation: for the linked ELF file, its relocatable object, and the raw
/// binary described by the table; marks add up with the command line's; a mark on a name or at
/// an address the image does not have is an error; `--emit-symbols` writes the marks back.
#[test]
fn symbol_table_marks() {
    if !GCC.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_tags.c");
    let obj = GCC.try_compile(&src, "cortex-m3", "-O2").expect("compile");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct");
    let p = |name: &str| dir.join(format!("ct_tags-{}-{name}", std::process::id()));
    let (elf, bin, table) = (p("linked.elf"), p("linked.bin"), p("table.sym"));
    let os = |s: &Path| s.as_os_str().to_owned();
    tool(
        "arm-none-eabi-gcc",
        &[
            "-mthumb".as_ref(),
            "-mcpu=cortex-m3".as_ref(),
            "-nostdlib".as_ref(),
            "-Wl,-Ttext=0x08000000".as_ref(),
            "-Wl,-Tbss=0x20000000".as_ref(),
            "-Wl,-e,tag_compare".as_ref(),
            "-o".as_ref(),
            &os(&elf),
            &os(&obj),
        ],
    );
    tool(
        "arm-none-eabi-objcopy",
        &[
            "-O".as_ref(),
            "binary".as_ref(),
            "-j".as_ref(),
            ".text".as_ref(),
            &os(&elf),
            &os(&bin),
        ],
    );
    let marks = [
        ("tag_compare", "ct=*a,*b"),
        ("tag_compare_leaky", "ct=*0,*1"),
        ("tag_key_mix", "ct"),
        ("tag_key_lookup", "ct"),
        ("round_keys", "secret"),
    ];
    let nm = String::from_utf8(tool("arm-none-eabi-nm", &["-S".as_ref(), &os(&elf)])).unwrap();
    std::fs::write(&table, mark_table(&nm, &marks)).unwrap();
    let common = |extra: &[&std::ffi::OsStr]| -> Vec<std::ffi::OsString> {
        let mut v: Vec<std::ffi::OsString> = vec!["--cpu".into(), "cortex-m3".into()];
        v.extend(extra.iter().map(|s| s.to_os_string()));
        v
    };
    let go = |extra: &[&std::ffi::OsStr], binary: &Path, table: &Path| {
        let mut v = common(extra);
        v.extend(["--symbols".into(), os(table), os(binary), os(&src)]);
        let refs: Vec<&std::ffi::OsStr> = v.iter().map(|s| s.as_os_str()).collect();
        run_cverif(&refs)
    };
    // The linked ELF file with the table.
    let (code, out) = go(&[], &elf, &table);
    expect_tagged(&out, code, "ELF");
    // Without the marks nothing is claimed.
    let plain = p("plain.sym");
    std::fs::write(&plain, &nm).unwrap();
    let (code, out) = go(&[], &elf, &plain);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("constant time"), "{out}");
    // The raw binary described by the table.
    let (code, out) = go(&["--base".as_ref(), "08000000".as_ref()], &bin, &table);
    expect_tagged(&out, code, "raw binary");
    // The relocatable object with the object's own table (its addresses are not the image's).
    let otable = p("obj.sym");
    let onm = String::from_utf8(tool("arm-none-eabi-nm", &["-S".as_ref(), &os(&obj)])).unwrap();
    std::fs::write(&otable, mark_table(&onm, &marks)).unwrap();
    let (code, out) = go(&[], &obj, &otable);
    expect_tagged(&out, code, "object");
    // Marks add up with the command line's (a public length made secret leaks through the
    // loop bound), and repeating one is harmless.
    let (code, out) = go(
        &[
            "--constant-time".as_ref(),
            "tag_compare:n".as_ref(),
            "--constant-time".as_ref(),
            "tag_key_mix".as_ref(),
            "--secret".as_ref(),
            "round_keys".as_ref(),
        ],
        &elf,
        &table,
    );
    assert_eq!(code, 1, "{out}");
    assert!(line_for(&out, "tag_compare").starts_with("CT-VIOLATION"), "{out}");
    assert!(line_for(&out, "tag_key_mix").contains("[constant time"), "{out}");
    // Marks that the image or the source does not bear out are errors.
    let nm_line = |name: &str| {
        nm.lines()
            .find(|l| l.ends_with(&format!(" {name}")))
            .unwrap()
            .to_string()
    };
    let compare = nm_line("tag_compare");
    let moved = format!(
        "{:08x}{}",
        u32::from_str_radix(&compare[..8], 16).unwrap() + 0x40,
        &compare[8..]
    );
    for (bad, why) in [
        (
            "08000001 T no_such_function ct\n".to_string(),
            "no function no_such_function",
        ),
        (format!("{moved} ct\n"), "the line says"),
        (
            format!("{compare} ct=*nope\n"),
            "no parameter *nope (a mark of the symbol table)",
        ),
        (format!("{} ct\n", nm_line("round_keys")), "marks a function"),
        (format!("{compare} secret\n"), "marks a data object"),
    ] {
        let t = p("bad.sym");
        std::fs::write(&t, bad.as_bytes()).unwrap();
        let (code, out) = go(&[], &elf, &t);
        assert_eq!(code, 2, "{bad}{out}");
        assert!(out.contains(why), "{bad}: {out}");
    }
    // --emit-symbols writes the marks back, and the table it writes gives the same results.
    let emitted = p("emitted.sym");
    let (code, out) = run_cverif(&[
        "--discover".as_ref(),
        "--cpu".as_ref(),
        "cortex-m3".as_ref(),
        "--base".as_ref(),
        "08000000".as_ref(),
        "--symbols".as_ref(),
        &os(&table),
        "--emit-symbols".as_ref(),
        &os(&emitted),
        &os(&bin),
    ]);
    assert_eq!(code, 0, "{out}");
    let text = std::fs::read_to_string(&emitted).unwrap();
    for (name, mark) in marks {
        assert!(
            text.lines()
                .any(|l| l.split("  #").next().unwrap().ends_with(&format!(" {name} {mark}"))),
            "{name} {mark} not written back:\n{text}"
        );
    }
    let (code, out) = go(&["--base".as_ref(), "08000000".as_ref()], &bin, &emitted);
    expect_tagged(&out, code, "emitted table");
}

// ----- functions given secrets that are not marked (`tests/corpus/ct_callees.c`) ----------------

fn callees_corpus() -> PathBuf {
    root().join("tests/corpus/ct_callees.c")
}

/// (caller, what its violation must say): the reason is the callee's, or the call's.
const CALLEE_LEAKS: &[(&str, &str)] = &[
    ("leak_calls_lookup", "gives secrets to h_lookup, "),
    ("leak_first_index", "gives secrets to h_first_index, "),
    // Through a chain: h_l1 is a violation because h_l2 is.
    ("leak_chain", "gives secrets to h_l1, "),
    ("leak_rec", "gives secrets to h_rec_leak, "),
    // A function whose code is not here.
    ("leak_ext", "argument 1 of the call to ext_mix depends on secrets"),
    // h_store leaves the secret in g_out: memory is secret after it.
    (
        "leak_store_then_ext",
        "the call to ext_log may read secrets from memory",
    ),
    (
        "leak_store_then_index",
        "the address of a 1-byte load depends on secrets",
    ),
    ("leak_put_then_index", "the address of a 1-byte load depends on secrets"),
    // The caller stores the secret where the callee reads it.
    ("leak_via_global", "gives secrets to h_read_index, "),
    ("leak_store_ext", "the call to ext_log may read secrets from memory"),
    ("leak_local_index", "gives secrets to h_first_index, "),
    // The value a helper returns depends on the secrets it is given (directly, or through a
    // helper of its own).
    ("leak_ret_index", "the address of a 1-byte load depends on secrets"),
    ("leak_ret_chain", "the address of a 1-byte load depends on secrets"),
];

/// Helpers that are violations for what their callers give them.
const LEAKY_HELPERS: &[&str] = &[
    "h_lookup",
    "h_first_index",
    "h_l1",
    "h_l2",
    "h_rec_leak",
    "h_read_index",
];

fn callees(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = callees_corpus();
    let mut bad = Vec::new();
    let mut note = |what: String| bad.push(what);
    for level in ["-O0", "-O1", "-O2", "-Os"] {
        let tag = format!("{} {level}", cc.name);
        let obj = cc.try_compile_with(&src, "cortex-m3", level, &[]).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], options());
        for f in &r.funcs {
            let n = f.name.as_str();
            let ct = f.constant_time.as_ref();
            let line = format!("{tag}: {} {n} [{}]: {}", f.status.label(), claim(f), f.status.detail());
            if let Some(&(_, why)) = CALLEE_LEAKS.iter().find(|l| l.0 == n) {
                if !matches!(&f.status, Status::CtViolation(d) if d.starts_with(why)) {
                    note(format!("  expected a violation ({why}): {line}"));
                }
            } else if n == "ct_rec" || n == "h_rec" {
                // The recursion (or the loop clang makes of it) may be explored to a bound only.
                let ok = (f.status == Status::Proved && claim(f) == "proved")
                    || (matches!(f.status, Status::Bounded(_)) && claim(f) == "bounded");
                if !ok {
                    note(format!("  expected constant time (or bounded): {line}"));
                }
            } else if n.starts_with("ct_") {
                if !(f.status == Status::Proved && claim(f) == "proved") {
                    note(format!("  expected proved constant time: {line}"));
                }
            } else if n.starts_with("h_") {
                // Every helper is given secrets by some caller, and checked for it (but the
                // equivalence proof of ct_status may follow the code of h_status, built by
                // clang, in place of the call).
                if ct.is_none_or(|c| c.checked_for.is_empty()) && !(n == "h_status" && cc.name == "clang") {
                    note(format!("  expected a helper checked for its callers: {line}"));
                } else if LEAKY_HELPERS.contains(&n) != matches!(f.status, Status::CtViolation(_)) {
                    note(format!("  helper: {line}"));
                }
            }
        }
        for want in ["h_mix", "h_store", "h_c2", "ct_then_ext", "leak_store_then_ext"] {
            if !r.funcs.iter().any(|f| f.name == want) {
                note(format!("  {tag}: {want} was not verified"));
            }
        }
        let checked_for = |n: &str| {
            (r.funcs.iter().find(|f| f.name == n))
                .and_then(|f| f.constant_time.as_ref())
                .map(|c| c.checked_for.clone())
                .unwrap_or_default()
        };
        if checked_for("h_mix") != ["ct_calls_mix", "ct_then_ext"] || checked_for("h_c2") != ["h_c1"] {
            note(format!(
                "  {tag}: h_mix checked for {:?}, h_c2 for {:?}",
                checked_for("h_mix"),
                checked_for("h_c2")
            ));
        }

        // The mutant: a second caller gives h_pat a secret index.  h_pat is checked for both
        // callers together, and is not constant time for that: both callers are violations.
        let obj = cc
            .try_compile_with(&src, "cortex-m3", level, &["CALLEES_MUTANT"])
            .unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &["CALLEES_MUTANT"], options());
        // (And h_status returns a value that depends on the secrets: ct_status indexes with it.)
        for n in ["h_pat", "leak_pat_i", "ct_pat_a", "ct_status"] {
            let f = func(&r, n);
            if !matches!(f.status, Status::CtViolation(_)) {
                note(format!(
                    "  {tag} mutant: expected a violation: {} {n}: {}",
                    f.status.label(),
                    f.status.detail()
                ));
            }
        }

        // --no-ct-callees: as before such callees were checked.
        let mut strict = options();
        strict.ct.no_callees = true;
        let obj = cc.try_compile_with(&src, "cortex-m3", level, &[]).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], strict);
        let f = func(&r, "ct_calls_mix");
        if !matches!(&f.status, Status::CtViolation(d) if d.contains("call to h_mix")) {
            note(format!(
                "  {tag} --no-ct-callees: {}: {}",
                f.status.label(),
                f.status.detail()
            ));
        }
        if r.funcs
            .iter()
            .any(|f| f.name.starts_with("h_") && f.constant_time.is_some())
        {
            note(format!("  {tag} --no-ct-callees: a helper was checked"));
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn callees_gcc() {
    callees(GCC);
}

#[test]
fn callees_clang() {
    callees(CLANG);
}

// ----- stores into secret memory, public globals, fatal error paths (`tests/corpus/ct_fatal.c`) --

/// A helper that stores secrets only through a pointer whose memory its caller treats as
/// secret leaves the rest of memory public: a public global read afterwards stays public.
/// A branch on the secrets into a handler declared not to return is accepted, the claim
/// naming it (for the runs that do not end in it).  Still violations: the secret stored into
/// memory the caller treats as public and then used as an index, a branch on a key byte, a
/// secret-indexed lookup, an arm that logs a secret before failing, and a handler that
/// returns.
fn fatal_and_stores(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_fatal.c");
    let mut bad = Vec::new();
    for level in ["-O0", "-O1", "-O2", "-Os"] {
        let tag = format!("{} {level}", cc.name);
        let obj = cc.try_compile_with(&src, "cortex-m3", level, &[]).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], options());
        for f in &r.funcs {
            let n = f.name.as_str();
            let line = format!("{tag}: {} {n} [{}]: {}", f.status.label(), claim(f), f.status.detail());
            let note = f.constant_time.as_ref().map_or("", |c| c.note.as_str());
            if n.starts_with("leak_") {
                if !matches!(f.status, Status::CtViolation(_)) {
                    bad.push(format!("  expected a violation: {line}"));
                }
            } else if n.starts_with("ct_checked") {
                let fatal = f.constant_time.as_ref().is_some_and(|c| c.fatal == ["fatal_error"]);
                if !(f.status == Status::Proved && claim(f) == "proved" && fatal && note.contains("fatal_error")) {
                    bad.push(format!("  expected constant time but for fatal_error: {line} ({note})"));
                }
            } else if n.starts_with("ct_") || n.starts_with("h_") {
                // (clang -O2 unrolls the rounds with a remainder loop: explored to a bound.)
                let bounded = cc.name == "clang" && level == "-O2" && matches!(f.status, Status::Bounded(_));
                if !((f.status == Status::Proved && claim(f) == "proved") || bounded) {
                    bad.push(format!("  expected constant time: {line}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn fatal_and_stores_gcc() {
    fatal_and_stores(GCC);
}

#[test]
fn fatal_and_stores_clang() {
    fatal_and_stores(CLANG);
}

// ----- the C library's memory routines (`tests/corpus/ct_mem.c`) ---------------------------------

/// Wiping (`explicit_bzero`, `bzero`) is `memset`: constant time for secret memory, and zeros
/// stored there leave public memory public; secret bytes copied into secret memory too.  Still
/// violations: a secret length, secret bytes copied (from a local array or from secret memory)
/// or a secret fill byte stored into public memory and then used as an index, and a secret fill
/// byte read back from secret memory.
fn memory_routines(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_mem.c");
    let mut bad = Vec::new();
    for level in ["-O0", "-O1", "-O2", "-Os"] {
        let tag = format!("{} {level}", cc.name);
        let obj = cc.try_compile_with(&src, "cortex-m3", level, &[]).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], options());
        for f in &r.funcs {
            let n = f.name.as_str();
            let line = format!("{tag}: {} {n} [{}]: {}", f.status.label(), claim(f), f.status.detail());
            if n.starts_with("leak_") {
                if !matches!(f.status, Status::CtViolation(_)) {
                    bad.push(format!("  expected a violation: {line}"));
                }
            } else if n.starts_with("ct_") && !(f.status == Status::Proved && claim(f) == "proved") {
                bad.push(format!("  expected constant time: {line}"));
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn memory_routines_gcc() {
    memory_routines(GCC);
}

#[test]
fn memory_routines_clang() {
    memory_routines(CLANG);
}

// ----- the stack protector (`tests/corpus/ct_ssp.c`) ---------------------------------------------

/// Built with `-fstack-protector-all`: the arm of the canary check that calls
/// `__stack_chk_fail` is one into a function that does not return, so nothing the registers
/// hold there is given to it, and the function is constant time (for the runs that do not
/// end there: whether a store through a secret pointer changes the guard may depend on the
/// secrets); a secret-indexed store is still a violation.
fn stack_protector(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_ssp.c");
    let mut bad = Vec::new();
    let record: &[&str] = if cc.name == "clang" {
        &["-fstack-protector-all", "-g", "-grecord-command-line"]
    } else {
        &["-fstack-protector-all", "-g"]
    };
    for level in ["-O1", "-O2", "-Os"] {
        let tag = format!("{} {level}", cc.name);
        let obj = cc
            // (-g records the option, with -grecord-command-line for clang: the protector is
            // then part of what the source means.)
            .try_compile_flags(&src, "cortex-m3", level, &[], record)
            .unwrap();
        // The arm into the handler is recognised as one that does not return.
        let mut image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
        image.profile = image.profile.declared(Some("cortex-m3"), None).expect("a known core");
        let mut copts = cverif::c::Options::for_image(&image);
        copts.include_dirs.push(include());
        let prog = cverif::c::parse_files(std::slice::from_ref(&src), &copts).expect("parse C");
        let spec = cverif::ct::Spec::new(&prog, &image, &[], &cverif::ct::Options::default()).expect("marked");
        let f = image.func("ct_ssp").expect("ct_ssp in the image");
        let (lo, hi) = (f.addr & !1, (f.addr & !1) + f.size);
        let arms = (lo..hi)
            .step_by(2)
            .filter(|&a| spec.leads_to_noreturn(&image, a).as_deref() == Some(cverif::ct::STACK_CHK_FAIL))
            .count();
        if arms == 0 {
            bad.push(format!("  {tag}: no arm of ct_ssp found to lead to __stack_chk_fail"));
        }
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], options());
        for f in &r.funcs {
            let n = f.name.as_str();
            let line = format!("{tag}: {} {n} [{}]: {}", f.status.label(), claim(f), f.status.detail());
            let fatal = f.constant_time.as_ref().map_or(&[][..], |c| &c.fatal[..]);
            if n.starts_with("leak_") {
                if !matches!(f.status, Status::CtViolation(_)) {
                    bad.push(format!("  expected a violation: {line}"));
                }
            } else if n.starts_with("ct_")
                && !(f.status == Status::Proved
                    && claim(f) == "proved"
                    && fatal.iter().all(|x| x == cverif::ct::STACK_CHK_FAIL))
            {
                bad.push(format!("  expected constant time: {line} ({fatal:?})"));
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn stack_protector_gcc() {
    stack_protector(GCC);
}

#[test]
fn stack_protector_clang() {
    stack_protector(CLANG);
}

// ----- memory declared public (`tests/corpus/ct_public.c`) ----------------------------------------

/// What `PUBLIC` (or `--public`) declares is public where the analysis would take it as
/// secret: a member behind a secret pointer, an object read after a call that may have left
/// secrets anywhere, the memory a pointer parameter points to (or a record as a whole), what
/// a pointer loaded from a member or an object points to, the claim naming the declarations
/// it rests on; and the value a helper returns where its check finds it public given them.  A
/// secret stored into a member declared public (by the function, or by a helper it gives
/// that memory to), or where a pointer declared so points, and secret memory given for a
/// parameter declared public are violations; and without the declarations (`-DNO_PUBLIC`)
/// the functions that rest on them are violations.
fn declared_public(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_public.c");
    let mut bad = Vec::new();
    // (Declared in the source; nothing declared; declared on the command line, the curve as a
    // type.)
    let cli = [
        "hctx.count",
        "g_clock",
        "curve_t",
        "*info_t.curve",
        "h_info:*inf",
        "g_curve",
        "*g_curve",
        "h_memcmp_var:*s1",
        "h_memcmp_var:*1",
        "leak_put_public:*d",
    ];
    for (how, defines, public) in [
        ("source", &[][..], &[][..]),
        ("none", &["NO_PUBLIC"][..], &[][..]),
        ("command line", &["NO_PUBLIC"][..], &cli[..]),
    ] {
        for level in ["-O0", "-O1", "-O2", "-Os"] {
            let tag = format!("{} {level} ({how})", cc.name);
            let obj = cc.try_compile_with(&src, "cortex-m3", level, defines).unwrap();
            let mut opts = options();
            opts.ct.public = public.iter().map(|s| s.to_string()).collect();
            let r = check_source(&obj, &src, "cortex-m3", &[], defines, opts);
            for f in &r.funcs {
                let n = f.name.as_str();
                let line = format!("{tag}: {} {n} [{}]: {}", f.status.label(), claim(f), f.status.detail());
                let assumed = f.constant_time.as_ref().map_or(&[][..], |c| &c.assumed_public[..]);
                let proved = f.status == Status::Proved && claim(f) == "proved";
                let violation = matches!(f.status, Status::CtViolation(_));
                let want_proved = match how {
                    "none" => {
                        n.starts_with("ct_plain")
                            || matches!(
                                n,
                                "leak_store_count"
                                    | "leak_local_count"
                                    | "leak_store_info"
                                    | "h_compress"
                                    | "h_sink"
                                    | "h_unknown"
                                    | "ct_clock_after_call"
                                    | "h_update"
                                    | "h_put"
                            )
                    }
                    _ => n.starts_with("ct_") || n.starts_with("h_"),
                };
                if want_proved != proved || (!want_proved && !violation) {
                    let want = if want_proved { "constant time" } else { "a violation" };
                    bad.push(format!("  expected {want}: {line}"));
                    continue;
                }
                // The declarations each claim rests on.
                let want: &[&str] = match (how, n) {
                    ("none", _) | (_, "ct_plain_xor" | "h_compress" | "h_sink") => &[],
                    (_, "ct_final" | "ct_update" | "ct_local_ctx" | "h_update") => &["hctx.count"],
                    // The fixed store to g_sink alone can change neither
                    // g_clock nor g_curve. Its alias through *g_curve is
                    // still possible, as is a write through g_dest.
                    (_, "ct_clock_after_call") => &[],
                    (_, "ct_clock_after_unknown") => &["g_clock"],
                    // (The caller shows the words of the curve, a constant, to be public to
                    // h_curve, which is checked with all of memory secret but those: the
                    // claim does not need the declaration, see `ct::Mark::public_words`.)
                    (_, "ct_curve" | "h_curve") => &[],
                    (_, "ct_info" | "h_info") => &["*info_t.curve", "h_info:*inf"],
                    (_, "ct_global_curve") => &["*g_curve"],
                    (_, "ct_algo_tag" | "h_memcmp_var") => &["h_memcmp_var:*s1", "h_memcmp_var:*s2"],
                    _ => continue,
                };
                if proved && assumed != want {
                    bad.push(format!("  expected to rest on {want:?}: {line} ({assumed:?})"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn declared_public_gcc() {
    declared_public(GCC);
}

#[test]
fn declared_public_clang() {
    declared_public(CLANG);
}

// ----- a `static` function of a header that several units include (`tests/corpus/ct_units*`) --

/// `put`, defined `static` in a header included by two units, is kept out of line in one of
/// them and inlined in the other (#78): a call of the binary reaches that one copy, which is
/// checked for the secrets its caller gives it, whichever order the units come in.  The
/// mutant makes the out-of-line copy branch on the value it stores (and the inlined one not):
/// the caller is then a violation.
#[test]
fn header_static_two_units() {
    if !GCC.available() {
        return;
    }
    let dir = root().join("tests/corpus");
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct");
    let mut bad = Vec::new();
    for mutant in [false, true] {
        let defines: &[&str] = if mutant { &["UNITS_MUTANT"] } else { &[] };
        let a = GCC
            .try_compile_with(&dir.join("ct_units_a.c"), "cortex-m3", "-Os", defines)
            .unwrap();
        let b = GCC
            .try_compile_with(&dir.join("ct_units_b.c"), "cortex-m3", "-Os", defines)
            .unwrap();
        for (first, second) in [("a", "b"), ("b", "a")] {
            let unit = |u: &str| {
                if u == "a" {
                    (&a, dir.join("ct_units_a.c"))
                } else {
                    (&b, dir.join("ct_units_b.c"))
                }
            };
            let ((o1, s1), (o2, s2)) = (unit(first), unit(second));
            let linked = tmp.join(format!("ct_units-{first}{second}-{mutant}.o"));
            let ok = Command::new("arm-none-eabi-ld")
                .arg("-r")
                .arg(o1)
                .arg(o2)
                .arg("-o")
                .arg(&linked)
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                eprintln!("skipping: arm-none-eabi-ld cannot link");
                return;
            }
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
            cmd.args(["--constant-time", "fa:*1"]).arg(&linked).arg(s1).arg(s2);
            if mutant {
                cmd.arg("-DUNITS_MUTANT");
            }
            let out = cmd.output().unwrap();
            let out = String::from_utf8_lossy(&out.stdout).into_owned();
            let (fa, put) = (line_for(&out, "fa"), line_for(&out, "put"));
            let tag = format!("mutant {mutant}, units {first} {second}");
            if mutant {
                if !(fa.starts_with("CT-VIOLATION") && fa.contains("gives secrets to put")) {
                    bad.push(format!("{tag}: expected a violation: {fa}"));
                }
                if !put.starts_with("CT-VIOLATION") {
                    bad.push(format!("{tag}: expected a violation: {put}"));
                }
            } else {
                if !(fa.starts_with("PROVED") && fa.contains("[constant time]")) {
                    bad.push(format!("{tag}: expected constant time: {fa}"));
                }
                if !(put.starts_with("PROVED") && put.contains("checked for caller fa")) {
                    bad.push(format!("{tag}: expected put checked for fa: {put}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

// ----- a public pointer into memory that holds secrets beside public bytes (`ct_pointee.c`) --

/// Helpers given a public pointer into memory where their caller stored secrets beside public
/// bytes (#74): the pointer is a public value, and the bytes the caller holds as public stay
/// public for the helper, stored before an earlier call included.  The mutants (`leak_*`)
/// make the byte a helper branches on, or computes an address from, secret at the call or
/// before an earlier call that leaves it there: they stay violations, for that reason.
fn pointee(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_pointee.c");
    let leaks: &[(&str, &str)] = &[
        ("leak_count", "gives secrets to h_update_a, "),
        ("h_update_a", "the condition of the branch"),
        ("leak_count_kept", "gives secrets to h_update_b, "),
        ("h_update_b", "the condition of the branch"),
        ("leak_final", "gives secrets to h_final_c, "),
        ("h_final_c", "the address of a 1-byte store depends on secrets"),
        ("leak_peek", "gives secrets to h_peek_d, "),
        ("h_peek_d", "the address of a 1-byte load depends on secrets"),
    ];
    let mut bad = Vec::new();
    for level in ["-O1", "-O2", "-Os"] {
        let tag = format!("{} {level}", cc.name);
        let obj = cc.try_compile_with(&src, "cortex-m3", level, &[]).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], options());
        for f in &r.funcs {
            let n = f.name.as_str();
            let line = format!("{tag}: {} {n} [{}]: {}", f.status.label(), claim(f), f.status.detail());
            if n == "leak_loop" {
                // (Found in a step of the loop from an arbitrary state: constant time only
                // for the iterations explored, or a violation.)
                let found = |d: &str| d.contains("the address of a 1-byte load depends on secrets");
                if !(matches!(&f.status, Status::CtViolation(d) | Status::Bounded(d) if found(d))) {
                    bad.push(format!("  expected the leak in the loop: {line}"));
                }
            } else if let Some(&(_, why)) = leaks.iter().find(|l| l.0 == n) {
                if !matches!(&f.status, Status::CtViolation(d) if d.starts_with(why)) {
                    bad.push(format!("  expected a violation ({why}): {line}"));
                }
            } else if (n.starts_with("ct_") || n.starts_with("h_"))
                // (An init helper called before any secret is stored is given none, and not
                // checked.)
                && !(f.status == Status::Proved && (claim(f) == "proved" || (n.starts_with("h_init_") && claim(f) == "none")))
            {
                bad.push(format!("  expected constant time: {line}"));
            }
        }
        for want in ["h_update", "h_final", "h_peek0", "ct_hinit", "ct_final"] {
            if !r.funcs.iter().any(|f| f.name == want) {
                bad.push(format!("  {tag}: {want} was not verified"));
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn pointee_gcc() {
    pointee(GCC);
}

#[test]
fn pointee_clang() {
    pointee(CLANG);
}

// ----- where a helper stores secrets behind a pointer (`ct_extent.c`) -------------------------

/// Helpers that store secrets behind a pointer parameter at known places (#74): the caller
/// takes as secret after the call only the bytes the helper may have made secret, in a static
/// object, behind its own pointer parameter, in a local object, and across the iterations of
/// a loop.  The mutants (`leak_*`) read a byte a helper really made secret (or give a helper a
/// secret length): they stay violations (a leak in a later iteration of a loop: BOUNDED or a
/// violation), never PROVED.
fn extent(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_extent.c");
    let mut bad = Vec::new();
    for level in ["-O1", "-O2", "-Os"] {
        let tag = format!("{} {level}", cc.name);
        let obj = cc.try_compile_with(&src, "cortex-m3", level, &[]).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], options());
        for f in &r.funcs {
            let n = f.name.as_str();
            let line = format!("{tag}: {} {n} [{}]: {}", f.status.label(), claim(f), f.status.detail());
            let mutant = n.starts_with("leak_")
                || n.ends_with("_a")
                || n.ends_with("_b")
                || n.ends_with("_c")
                || n.ends_with("_e");
            if n.starts_with("leak_") {
                let ok = match n {
                    "leak_loop" => matches!(&f.status, Status::CtViolation(_) | Status::Bounded(_)),
                    _ => matches!(&f.status, Status::CtViolation(_)),
                };
                if !ok || claim(f) == "proved" {
                    bad.push(format!("  expected a violation: {line}"));
                }
            } else if !mutant
                && (n.starts_with("ct_") || n.starts_with("h_"))
                && !(f.status == Status::Proved && (claim(f) == "proved" || claim(f) == "none"))
            {
                bad.push(format!("  expected constant time: {line}"));
            }
        }
        for want in ["h_update", "h_final", "h_raw", "h_put", "ct_hinit", "ct_past"] {
            if !r.funcs.iter().any(|f| f.name == want) {
                bad.push(format!("  {tag}: {want} was not verified"));
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn extent_gcc() {
    extent(GCC);
}

#[test]
fn extent_clang() {
    extent(CLANG);
}

/// A nullable output only carries a secret when its callee can write it.
/// Keep reporting other stores and callers that can pass a real output.
#[test]
fn optional_secret_output() {
    let src = root().join("tests/corpus/ct_optional_output.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        let obj = cc.try_compile_with(&src, "cortex-m33", "-Os", &[]).unwrap();
        let mut opts = options();
        for entry in ["discard", "keep", "second"] {
            opts.ct.funcs.push((entry.into(), vec!["0".into()]));
        }
        let r = check_source(&obj, &src, "cortex-m33", &[], &[], opts);
        for name in ["convert", "split", "discard"] {
            let f = func(&r, name);
            assert_eq!(f.status, Status::Proved, "{} {name}", cc.name);
            assert_eq!(claim(f), "proved", "{} {name}", cc.name);
        }
        for name in ["keep", "second"] {
            let f = func(&r, name);
            assert!(
                matches!(&f.status, Status::CtViolation(s) if s.contains("observe may read secrets")),
                "{} {name} {:?}",
                cc.name,
                f.status
            );
        }
    }
}

/// The source leaves freestanding calls opaque. A checked copy contract
/// nevertheless bounds the change to the bytes covered by the call (#74).
#[test]
fn freestanding_copy_beside_a_public_count() {
    let src = root().join("tests/corpus/ct_freestanding_copy.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        let obj = cc.try_compile(&src, "cortex-m4", "-Os").unwrap();
        let mut image = Image::from_elf(&minilib::read(&obj)).unwrap();
        image.profile = image.profile.declared(Some("cortex-m4"), None).unwrap();
        let mut copts = cverif::c::Options::for_image(&image);
        copts.hosted = Some(false);
        let prog = cverif::c::parse_files(std::slice::from_ref(&src), &copts).unwrap();
        let mut opts = options();
        for name in ["entry", "bad"] {
            opts.ct.funcs.push((name.into(), vec!["*1".into()]));
        }
        let r = verify(&prog, &image, &opts);
        for name in ["entry", "append", "finish", "memcpy"] {
            let f = func(&r, name);
            assert_eq!(f.status, Status::Proved, "{} {name}", cc.name);
            assert_eq!(claim(f), "proved", "{} {name}", cc.name);
        }
        for name in ["bad", "inspect"] {
            let status = &func(&r, name).status;
            assert!(
                matches!(status, Status::CtViolation(_)),
                "{} {name}: {status:?}",
                cc.name
            );
        }
    }
}

// ----- the words a helper writes (`ct_written.c`) ---------------------------------------------

/// A local object the source leaves indeterminate, given to a helper that is given secrets
/// (#74, trezor-crypto's `hmac_sha256` and its local context): after the call the words the
/// helper writes on every path that returns are public, but those it may make secret, so the
/// next helper may branch on the count the first one set, and on the address of the object;
/// and a helper that writes a word of its caller's memory gives it a public value where the
/// caller had stored a secret.  The mutants (`leak_*`) read a word that is secret: written
/// with a secret, written on one path only (elsewhere the stack's old contents, perhaps an
/// earlier secret), or not written at all where the pointer may be null.  They stay
/// violations, never PROVED.
fn written(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_written.c");
    let mut bad = Vec::new();
    for level in ["-O1", "-O2", "-Os"] {
        let tag = format!("{} {level}", cc.name);
        let obj = cc.try_compile_with(&src, "cortex-m3", level, &[]).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], options());
        for f in &r.funcs {
            let n = f.name.as_str();
            let line = format!("{tag}: {} {n} [{}]: {}", f.status.label(), claim(f), f.status.detail());
            let mutant = n == "h_peek_pad"
                || n.ends_with("_a")
                || n.ends_with("_b")
                || n.ends_with("_c")
                || n.ends_with("_d")
                || n.ends_with("_e");
            if n.starts_with("leak_") {
                if !matches!(&f.status, Status::CtViolation(_)) || claim(f) == "proved" {
                    bad.push(format!("  expected a violation: {line}"));
                }
            } else if !mutant
                && (n.starts_with("ct_") || n.starts_with("h_"))
                && !(f.status == Status::Proved && (claim(f) == "proved" || claim(f) == "none"))
            {
                bad.push(format!("  expected constant time: {line}"));
            }
        }
        for want in [
            "ct_local",
            "ct_addr",
            "ct_rewritten",
            "h_update",
            "h_addr",
            "h_peek_count",
            "h_update_r",
            "leak_null",
            "leak_stale",
        ] {
            if !r.funcs.iter().any(|f| f.name == want) {
                bad.push(format!("  {tag}: {want} was not verified"));
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn written_gcc() {
    written(GCC);
}

#[test]
fn written_clang() {
    written(CLANG);
}

/// Carry a nested initializer's null check through a separately marked
/// wrapper. The condition holds for the local box used by entry (#74).
#[test]
fn nested_initializer_in_marked_wrapper() {
    let src = root().join("tests/corpus/ct_nested_init.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for defs in [
            &[][..],
            &["SECRET_COUNT"][..],
            &["WIDE_CONTEXT"][..],
            &["WIDE_CONTEXT", "SECRET_COUNT"][..],
            &["WIDE_CONTEXT", "OVERWRITE_COUNT"][..],
        ] {
            let obj = cc.try_compile_with(&src, "cortex-m4", "-Os", defs).unwrap();
            let mut opts = options();
            opts.ct.funcs.extend([
                ("wipe".into(), vec!["*0".into()]),
                ("start".into(), vec!["*1".into()]),
                ("entry".into(), vec!["*0".into(), "*1".into()]),
            ]);
            let r = check_source(&obj, &src, "cortex-m4", &[], defs, opts);
            if !defs.contains(&"SECRET_COUNT") && !defs.contains(&"OVERWRITE_COUNT") {
                for name in ["entry", "start", "end", "update", "init", "finish", "wipe"] {
                    let f = func(&r, name);
                    assert_eq!(f.status, Status::Proved, "{} {defs:?} {name}", cc.name);
                    assert_eq!(claim(f), "proved", "{} {defs:?} {name}", cc.name);
                }
            } else {
                for name in ["entry", "update"] {
                    let status = &func(&r, name).status;
                    assert!(
                        matches!(status, Status::CtViolation(_)),
                        "{} {defs:?} {name}: {status:?}",
                        cc.name
                    );
                }
            }
        }
    }
}

// ----- what the calls of a helper show of its arguments (`ct_facts.c`) -------------------------

/// trezor-crypto's `hmac_sha256_Final` as a separate function (#74): it stores the digest
/// through a pointer that may point into the context it was given, then has the count set
/// again by an init helper that writes nothing for a null context.  Every call passes the
/// address of a local context, so the context, and the member 16 bytes into it, are not
/// null: the helper is checked assuming so, and the count is public again.  A
/// helper also called from a function that is not checked is constant time too (that call
/// gives it no secrets and imposes nothing).  The mutants (`leak_*`) stay violations: a
/// caller whose context may be null, two marked callers of which one passes a context that
/// may be null, and a digest pointer into the word the helper branches on.
fn facts(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_facts.c");
    let mut bad = Vec::new();
    for level in ["-O1", "-O2", "-Os"] {
        let tag = format!("{} {level}", cc.name);
        let obj = cc.try_compile_with(&src, "cortex-m3", level, &[]).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], options());
        for f in &r.funcs {
            let n = f.name.as_str();
            let line = format!("{tag}: {} {n} [{}]: {}", f.status.label(), claim(f), f.status.detail());
            let mutant = ["_n", "_a", "_m"].iter().any(|s| n.ends_with(s));
            if n.starts_with("leak_") {
                if !matches!(&f.status, Status::CtViolation(_)) || claim(f) == "proved" {
                    bad.push(format!("  expected a violation: {line}"));
                }
            } else if !mutant
                && (n.starts_with("ct_") || n.starts_with("h_"))
                && !(f.status == Status::Proved && (claim(f) == "proved" || claim(f) == "none"))
            {
                bad.push(format!("  expected constant time: {line}"));
            }
        }
        for want in [
            "ct_final",
            "ct_final_direct",
            "h_final",
            "h_final_d",
            "ct_final_unchecked",
            "h_final_u",
            "leak_final_null",
            "leak_final_alias",
            "leak_final_mixed",
            "leak_final_mixed_local",
        ] {
            if !r.funcs.iter().any(|f| f.name == want) {
                bad.push(format!("  {tag}: {want} was not verified"));
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

/// Assembly referring to the helper prevents assuming that all calls to it
/// have the known non-null argument. Other helpers still get their own facts.
#[test]
fn facts_assembly_reference() {
    let src = root().join("tests/corpus/ct_facts.c");
    let defs = ["ASM_REFERENCE"];
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        let obj = cc.try_compile_with(&src, "cortex-m3", "-Os", &defs).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &defs, options());
        let f = func(&r, "ct_final");
        assert!(matches!(f.status, Status::CtViolation(_)), "{} {:?}", cc.name, f.status);
        assert_eq!(func(&r, "ct_final_direct").status, Status::Proved, "{}", cc.name);
    }
}

#[test]
fn facts_gcc() {
    facts(GCC);
}

#[test]
fn facts_clang() {
    facts(CLANG);
}

// ----- what a loop step takes as secret (`ct_loopstate.c`) ------------------------------------

/// A loop step starts from what was secret at the arrivals at the loop head: a secret that
/// reached a register, a stack slot or memory before the loop (made secret by a call, or
/// stored by the function itself before a call that leaves it there) and is carried through
/// the loop is secret in every iteration.  The mutants (`leak_*`) divide by it in a later
/// iteration: never PROVED (a violation, or constant time for the explored iterations only,
/// for that reason); the same secrets in fixed-time arithmetic (`ct_*`) stay PROVED.
fn loop_state(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_loopstate.c");
    let mut bad = Vec::new();
    for level in ["-O1", "-O2", "-Os"] {
        let tag = format!("{} {level}", cc.name);
        let obj = cc.try_compile_with(&src, "cortex-m3", level, &[]).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], options());
        for f in &r.funcs {
            let n = f.name.as_str();
            let line = format!("{tag}: {} {n} [{}]: {}", f.status.label(), claim(f), f.status.detail());
            let found = |d: &str| d.contains("`udiv") && d.contains("gets an operand that depends on secrets");
            if n.starts_with("leak_") {
                if !matches!(&f.status, Status::CtViolation(d) | Status::Bounded(d) if found(d)) {
                    bad.push(format!("  expected the division by the secret: {line}"));
                }
            } else if n.starts_with("ct_") && !(f.status == Status::Proved && claim(f) == "proved") {
                bad.push(format!("  expected constant time: {line}"));
            }
        }
        for want in [
            "leak_global",
            "leak_reg",
            "leak_stack",
            "leak_stored",
            "leak_later",
            "ct_global",
            "ct_reg",
        ] {
            if !r.funcs.iter().any(|f| f.name == want) {
                bad.push(format!("  {tag}: {want} was not verified"));
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn loop_state_gcc() {
    loop_state(GCC);
}

#[test]
fn loop_state_clang() {
    loop_state(CLANG);
}

// ----- every violation of a claim (`ct_all.c`) ------------------------------------------------

/// Every distinct violation of a claim is reported, not only the first (#104): a branch on a
/// secret (as a round count the spec does not yet declare public) and the table load indexed
/// by a secret after it; a division of a secret after a call to a callee that is not constant
/// time, and every such callee.  One instruction is reported once, whatever the number of
/// paths or iterations that reach it.  The verdicts are as before: the first violation
/// found is the verdict's, and a constant-time function stays PROVED.
fn all_violations(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_all.c");
    let mut bad = Vec::new();
    for level in ["-O1", "-O2", "-Os"] {
        let tag = format!("{} {level}", cc.name);
        let obj = cc.try_compile_with(&src, "cortex-m3", level, &[]).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], options());
        for f in &r.funcs {
            let n = f.name.as_str();
            let line = format!("{tag}: {} {n} [{}]: {}", f.status.label(), claim(f), f.status.detail());
            let Some(ct) = &f.constant_time else {
                bad.push(format!("  no constant-time outcome: {line}"));
                continue;
            };
            let own: Vec<&str> = ct.violations.iter().map(|v| v.0.reason.as_str()).collect();
            let callees: Vec<&str> = ct.callee_violations.iter().map(|c| c.0.as_str()).collect();
            let mut seen = std::collections::HashSet::new();
            if !ct
                .violations
                .iter()
                .all(|v| seen.insert((v.0.addr, v.0.reason.clone())))
            {
                bad.push(format!("  a violation reported twice: {line}: {own:?}"));
            }
            if ct.violations.first().map(|v| v.0.addr) != ct.violation.as_ref().map(|v| v.addr) {
                bad.push(format!("  the first violation is not the verdict's: {line}"));
            }
            let load = |r: &&str| r.contains("the address of a 1-byte load depends on secrets");
            let ok = match n {
                "leak_branch_then_load" => {
                    matches!(&f.status, Status::CtViolation(d) if d.starts_with(own[0]))
                        && own.len() == 2
                        && (own[0].contains("the condition of the branch") || own[0].contains("in an IT block"))
                        && load(&own[1])
                }
                "leak_same_load" => own.len() == 1 && load(&own[0]),
                // (Clang unrolls the loop at -O2: a load of its own per copy, each reported.)
                "leak_loop_load" => !own.is_empty() && own.iter().all(load),
                "leak_callee_then_div" => {
                    own.len() == 1
                        && own[0].contains("`udiv")
                        && callees == ["h_branchy"]
                        && matches!(&f.status, Status::CtViolation(d) if d.contains("`udiv"))
                }
                "leak_two_callees" => {
                    own.is_empty()
                        && callees.len() == 2
                        && callees.contains(&"h_branchy")
                        && callees.contains(&"h_divide")
                        && matches!(&f.status, Status::CtViolation(d) if d.starts_with("gives secrets to h_"))
                }
                "h_branchy" | "h_divide" => matches!(f.status, Status::CtViolation(_)) && own.len() == 1,
                "ct_table" => f.status == Status::Proved && claim(f) == "proved" && own.is_empty(),
                _ => true,
            };
            if !ok {
                bad.push(format!("  unexpected: {line}: {own:?}, callees {callees:?}"));
            }
        }
        for want in [
            "leak_branch_then_load",
            "leak_same_load",
            "leak_loop_load",
            "leak_callee_then_div",
            "leak_two_callees",
            "ct_table",
        ] {
            if !r.funcs.iter().any(|f| f.name == want) {
                bad.push(format!("  {tag}: {want} was not verified"));
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn all_violations_gcc() {
    all_violations(GCC);
}

#[test]
fn all_violations_clang() {
    all_violations(CLANG);
}

/// The further violations in the text report (a line each, after the function's) and in the
/// JSON report (`violations`, `callee_violations`).
#[test]
fn all_violations_reported() {
    if !GCC.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_all.c");
    let obj = GCC.try_compile_with(&src, "cortex-m3", "-Os", &[]).unwrap();
    let json = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct").join("all.json");
    let args: Vec<std::ffi::OsString> = vec![
        "--cpu".into(),
        "cortex-m3".into(),
        "--jobs".into(),
        "2".into(),
        "--json".into(),
        json.clone().into(),
        "-I".into(),
        include().into(),
        obj.into(),
        src.into(),
    ];
    let args: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_os_str()).collect();
    let (_, out) = run_cverif(&args);
    let lines: Vec<&str> = out.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.split_whitespace().nth(1) == Some("leak_branch_then_load"))
        .unwrap_or_else(|| panic!("no line for leak_branch_then_load in\n{out}"));
    let next = lines[at + 1].trim_start();
    assert!(
        next.starts_with("also: the address of a 1-byte load depends on secrets at"),
        "{out}"
    );
    let at = lines
        .iter()
        .position(|l| l.split_whitespace().nth(1) == Some("leak_two_callees"))
        .unwrap();
    assert!(lines[at].contains("gives secrets to h_branchy"), "{out}");
    assert!(
        lines[at + 1]
            .trim_start()
            .starts_with("also: gives secrets to h_divide, "),
        "{out}"
    );
    let j = std::fs::read_to_string(&json).unwrap();
    let rec = j
        .lines()
        .find(|l| l.contains("\"name\":\"leak_branch_then_load\""))
        .unwrap_or_else(|| panic!("{j}"));
    assert!(rec.contains("\"violations\":[{\"reason\":"), "{rec}");
    assert_eq!(rec.matches("\"witness\":").count(), 3, "{rec}");
    let rec = j.lines().find(|l| l.contains("\"name\":\"leak_two_callees\"")).unwrap();
    assert!(
        rec.contains("\"callee_violations\":[{\"name\":\"h_branchy\",\"reason\":")
            && rec.contains("{\"name\":\"h_divide\",\"reason\":"),
        "{rec}"
    );
}

/// Every violation of a long straight-line function is listed (#111): the table loads of
/// three AES rounds, 48 of them, each indexed by the state (secret); in Gladman's shape, each
/// test of the secret round count and every table load of every case of the switch on it
/// (the list stopped at the first violation, or a few, before, and said nothing).  Nothing
/// says the list is cut short, since it is not.
///
/// With `defines`, the source read with those macros, as the binary is built.
fn long_violation_lists(cc: Cc, defines: &[&str]) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_rounds.c");
    let mut bad = Vec::new();
    for level in ["-O2", "-Os"] {
        let tag = format!("{} {level} {defines:?}", cc.name);
        let obj = cc.try_compile_with(&src, "cortex-m3", level, defines).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], defines, options());
        for want in ["leak_rounds3", "leak_gladman"] {
            let Some(f) = r.funcs.iter().find(|f| f.name == want) else {
                bad.push(format!("  {tag}: {want} was not verified"));
                continue;
            };
            let line = format!(
                "{tag}: {} {want} [{}]: {}",
                f.status.label(),
                claim(f),
                f.status.detail()
            );
            let Some(ct) = &f.constant_time else {
                bad.push(format!("  no constant-time outcome: {line}"));
                continue;
            };
            let own: Vec<&str> = ct.violations.iter().map(|v| v.0.reason.as_str()).collect();
            let loads = own
                .iter()
                .filter(|r| r.contains("the address of a 4-byte load depends on secrets"))
                .count();
            let tests = own
                .iter()
                .filter(|r| r.contains("the condition of the branch") || r.contains("in an IT block"))
                .count();
            // (Each table access of the source is a load of its own in the binary; the
            // switch's cases may be copied, each copy's loads listed.)
            let ok = matches!(f.status, Status::CtViolation(_))
                && ct.cut_short.is_none()
                && match want {
                    "leak_rounds3" => loads == 48 && own.len() == 48,
                    _ => loads >= 64 && tests >= 2 && loads + tests == own.len(),
                };
            if !ok {
                bad.push(format!(
                    "  unexpected: {line}: {} violations ({loads} loads, {tests} tests), cut short: {:?}",
                    own.len(),
                    ct.cut_short
                ));
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

/// A function whose source branches on every bit of a secret (GHASH's bitwise multiplication,
/// `tests/corpus/ct_gf_mul.c`, issue #210): no path through it ends within the limits, and
/// its branches on secrets were not checked at all ("0 paths proved" and BOUNDED, the leak
/// not reported).  The binary is run on along the source's path prefixes cut by the branch
/// depth limit, and the first branch on the secret is found there.
fn exploding_paths(cc: Cc) {
    if !cc.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_gf_mul.c");
    let mut bad = Vec::new();
    for level in ["-O2", "-Os"] {
        let tag = format!("{} {level}", cc.name);
        let obj = cc.try_compile(&src, "cortex-m3", level).unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], options());
        let Some(f) = r.funcs.iter().find(|f| f.name == "leak_gf_mul") else {
            bad.push(format!("  {tag}: leak_gf_mul was not verified"));
            continue;
        };
        let ok = matches!(&f.status, Status::CtViolation(d) if d.contains("the condition of the branch"));
        if !ok {
            bad.push(format!(
                "  {tag}: {} [{}]: {}",
                f.status.label(),
                claim(f),
                f.status.detail()
            ));
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

#[test]
fn exploding_paths_gcc() {
    exploding_paths(GCC);
}

#[test]
fn exploding_paths_clang() {
    exploding_paths(CLANG);
}

#[test]
fn long_violation_lists_gcc() {
    long_violation_lists(GCC, &[]);
}

#[test]
fn long_violation_lists_clang() {
    long_violation_lists(CLANG, &[]);
}

/// The same with the table declared `extern const` and defined in a unit not given, the
/// object file verified unlinked: the table's contents are unknown, and a store through `out`
/// cannot land in it (modifying a `const` object is undefined, C11 6.7.3p6, and so is a
/// definition without the `const` of the declaration, 6.2.7p2), so GCC -O2 may load from it
/// after the stores of `leak_gladman`'s first words.  It was a MISMATCH ("memory at return:
/// 4-byte value stored at (r1 + 8)"): `out` was let point into the table.
#[test]
fn long_violation_lists_extern_table_gcc() {
    long_violation_lists(GCC, &["EXTERN_TABLE"]);
}

#[test]
fn long_violation_lists_extern_table_clang() {
    long_violation_lists(CLANG, &["EXTERN_TABLE"]);
}

/// The binaries of `long_violation_lists_extern_table_*` that are wrong: one built with a
/// wrong table index (`SHIFT=23`), and, against a source whose table is modifiable (`extern
/// uint32_t T[1024]`, so that `out` may point into it), GCC -O2's, which loads from the table
/// after storing through `out`.  Neither may be found equivalent to its source.
#[test]
fn extern_table_mutants_are_rejected() {
    let mut bad = Vec::new();
    let src = root().join("tests/corpus/ct_rounds.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for level in ["-O2", "-Os"] {
            let obj = cc
                .try_compile_with(&src, "cortex-m3", level, &["EXTERN_TABLE", "SHIFT=23"])
                .unwrap();
            let r = check_source(&obj, &src, "cortex-m3", &[], &["EXTERN_TABLE"], options());
            for want in ["leak_rounds3", "leak_gladman"] {
                match r.funcs.iter().find(|f| f.name == want) {
                    Some(f) if matches!(f.status, Status::Mismatch(_)) => {}
                    f => bad.push(format!(
                        "  {} {level} SHIFT=23 {want}: {:?}",
                        cc.name,
                        f.map(|f| (f.status.label(), f.status.detail()))
                    )),
                }
            }
        }
    }
    if GCC.available() {
        let obj = GCC
            .try_compile_with(&src, "cortex-m3", "-O2", &["EXTERN_TABLE"])
            .unwrap();
        let r = check_source(&obj, &src, "cortex-m3", &[], &["MODIFIABLE_TABLE"], options());
        match r.funcs.iter().find(|f| f.name == "leak_gladman") {
            Some(f) if matches!(f.status, Status::Mismatch(_)) => {}
            f => bad.push(format!(
                "  gcc -O2 modifiable table leak_gladman: {:?}",
                f.map(|f| (f.status.label(), f.status.detail()))
            )),
        }
    }
    assert!(bad.is_empty(), "wrong binaries not rejected:\n{}", bad.join("\n"));
}

/// A list of violations cut short says so (#111): with the checks past the first violation
/// left to the solver alone (`CVERIF_NO_CANDIDATES`, a setting for measurements), its budget
/// for them runs out in these long functions, and the report says that further violations
/// were not checked and how many instructions were not, on a line of its own, in the JSON
/// report (`violations_cut_short`), and in the count of violations.  Without it, the lists
/// are whole and nothing of the kind is said.
#[test]
fn cut_short_lists_say_so() {
    if !GCC.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_rounds.c");
    let obj = GCC.try_compile_with(&src, "cortex-m3", "-O2", &[]).unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct");
    std::fs::create_dir_all(&dir).unwrap();
    for solver_only in [true, false] {
        let json = dir.join(format!("rounds-{solver_only}.json"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
        cmd.args(["--cpu", "cortex-m3", "--jobs", "2", "--json"])
            .arg(&json)
            .arg("-I")
            .arg(include())
            .arg(&obj)
            .arg(&src);
        if solver_only {
            cmd.env("CVERIF_NO_CANDIDATES", "1");
        } else {
            cmd.env_remove("CVERIF_NO_CANDIDATES");
        }
        let out = cmd.output().unwrap();
        let out = String::from_utf8_lossy(&out.stdout).to_string();
        let lines: Vec<&str> = out.lines().collect();
        let at = lines
            .iter()
            .position(|l| l.split_whitespace().nth(1) == Some("leak_rounds3"))
            .unwrap_or_else(|| panic!("no line for leak_rounds3 in\n{out}"));
        let last = lines[at + 1..]
            .iter()
            .take_while(|l| l.trim_start().starts_with("also: "))
            .last()
            .map(|l| l.trim_start())
            .unwrap_or("");
        let cut =
            "also: further violations not checked: the solver's budget for checks past the first violation ran out (";
        let summary = lines
            .iter()
            .find(|l| l.starts_with("constant time:"))
            .copied()
            .unwrap_or("");
        let j = std::fs::read_to_string(&json).unwrap();
        let rec = j
            .lines()
            .find(|l| l.contains("\"name\":\"leak_rounds3\""))
            .unwrap_or_else(|| panic!("{j}"));
        if solver_only {
            assert!(
                last.starts_with(cut) && last.ends_with(" instructions not checked)"),
                "{out}"
            );
            assert!(summary.contains(" violations (2 not all listed), "), "{out}");
            assert!(
                rec.contains("\"violations_cut_short\":\"further violations not checked: "),
                "{rec}"
            );
        } else {
            assert!(
                !out.contains("not checked") && !summary.contains("not all listed"),
                "{out}"
            );
            assert!(!rec.contains("violations_cut_short"), "{rec}");
            assert_eq!(rec.matches("\"witness\":").count(), 49, "{rec}");
        }
    }
}

// ----- a value the path condition fixes (`ct_pathfixed.c`, #112) ------------------------------

/// A register computed from a secret, fixed to 0 by the branch the path takes on it (itself a
/// violation), passed as a NULL argument (`mov r1, r5`, as GCC reuses it): public on that
/// path, so the callee is checked with it public and is constant time for its caller (#112).
/// The mutants stay violations: the register passed where the path only says it is not 0
/// (`f`, MUTANT 1), and a value only a load's address revealed (`g`).
#[test]
fn path_fixed_values() {
    if !GCC.available() {
        return;
    }
    let dir = root().join("tests/corpus");
    let src = dir.join("ct_pathfixed.c");
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct");
    let c = GCC.try_compile_with(&src, "cortex-m3", "-Os", &["NO_F"]).unwrap();
    let run = |obj: &Path, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .args(["--cpu", "cortex-m3"])
            .args(args)
            .arg(obj)
            .arg(&src)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let mut objs = Vec::new();
    for mutant in [0, 1] {
        let asm = tmp.join(format!("ct_pathfixed-{mutant}.s.o"));
        let linked = tmp.join(format!("ct_pathfixed-{mutant}.o"));
        let assembled = Command::new("arm-none-eabi-as")
            .args(["-mcpu=cortex-m3", "-mthumb", "--defsym", &format!("MUTANT={mutant}")])
            .arg(dir.join("ct_pathfixed.s"))
            .arg("-o")
            .arg(&asm)
            .status()
            .is_ok_and(|s| s.success());
        let ok = assembled
            && Command::new("arm-none-eabi-ld")
                .arg("-r")
                .arg(&c)
                .arg(&asm)
                .arg("-o")
                .arg(&linked)
                .status()
                .is_ok_and(|s| s.success());
        if !ok {
            eprintln!("skipping: arm-none-eabi-as or -ld cannot build");
            return;
        }
        objs.push(linked);
    }
    let only = [
        "--only",
        "f",
        "--only",
        "get",
        "--only",
        "valid",
        "--constant-time",
        "f:*0",
    ];
    // The fixed register: `get` is constant time for `f`, whose only violation is its branch.
    let out = run(&objs[0], &only);
    let (f, get) = (line_for(&out, "f"), line_for(&out, "get"));
    assert!(
        get.starts_with("PROVED") && get.contains("[constant time, checked for caller f]"),
        "{out}"
    );
    assert!(
        f.starts_with("CT-VIOLATION") && f.contains("the condition of the branch `bne "),
        "{out}"
    );
    assert!(!out.contains("gives secrets to get"), "{out}");
    // Mutant: `r5` where the path says only `r5 != 0`.
    let out = run(&objs[1], &[&only[..], &["-DMUTANT=1"]].concat());
    let (f, get) = (line_for(&out, "f"), line_for(&out, "get"));
    assert!(
        get.starts_with("CT-VIOLATION") && get.contains("secret parity"),
        "{out}"
    );
    assert!(
        f.starts_with("CT-VIOLATION") && out.contains("gives secrets to get, which is not constant time"),
        "{out}"
    );
    // Mutant: a value revealed by a load's address, not by a branch.
    let out = run(&objs[0], &["--only", "g", "--only", "get", "--constant-time", "g:*0"]);
    let (g, get) = (line_for(&out, "g"), line_for(&out, "get"));
    assert!(
        get.starts_with("CT-VIOLATION") && get.contains("secret parity"),
        "{out}"
    );
    assert!(
        g.starts_with("CT-VIOLATION") && out.contains("gives secrets to get, which is not constant time"),
        "{out}"
    );
}

// ----- secrets left in memory at fixed places (`ct_places.c`, #114) ----------------------------

/// A linked leaf has no timing contract. Its writes through r0 can still
/// be bounded independently (#74). A changed offset can write the count.
/// A changed base makes the entire footprint unknown.
#[test]
fn linked_leaf_writes() {
    let src = root().join("tests/corpus/ct_leaf.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for (entry, flags) in [
            ("entry", &[][..]),
            ("entry", &["WRONG"]),
            ("entry", &["OTHER"]),
            ("entry", &["OUTSIDE"]),
            ("local", &[]),
            ("local", &["EARLIER"]),
            ("local", &["OUTSIDE"]),
        ] {
            let obj = cc.try_compile_with(&src, "cortex-m33", "-Os", flags).unwrap();
            let mut opts = options();
            opts.ct.funcs.push((entry.into(), vec!["1".into()]));
            opts.ct.funcs.push(("consume".into(), vec![]));
            let r = check_source(&obj, &src, "cortex-m33", &[], flags, opts);
            let direct = if entry == "entry" { "process" } else { entry };
            let status = &func(&r, direct).status;
            assert!(
                matches!(status, Status::CtViolation(s) if s.contains("leaf may read secrets")),
                "{} {flags:?} {direct}: {status:?}",
                cc.name
            );
            assert!(matches!(func(&r, entry).status, Status::CtViolation(_)));
            let f = func(&r, "consume");
            if flags.is_empty() {
                assert_eq!(f.status, Status::Proved, "{} {flags:?}", cc.name);
                assert_eq!(claim(f), "proved", "{} {flags:?}", cc.name);
            } else {
                assert!(
                    matches!(f.status, Status::CtViolation(_)),
                    "{} {flags:?}: {:?}",
                    cc.name,
                    f.status
                );
            }
        }
    }
}

/// A fixed-address secret beside a public pointer and count must not make
/// either value secret in a helper (#74). Another caller that stores a secret
/// in the field itself must still be accounted for, even with both marked.
#[test]
fn public_fields_beside_a_fixed_secret() {
    let src = root().join("tests/corpus/ct_static_fields.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        let obj = cc.try_compile(&src, "cortex-m33", "-Os").unwrap();
        let check = |entry: &str, other: Option<&str>| {
            let mut opts = options();
            for name in [entry, "clear"].into_iter().chain(other) {
                opts.ct.funcs.push((name.into(), vec!["*0".into()]));
            }
            check_source(&obj, &src, "cortex-m33", &[], &[], opts)
        };
        for entry in ["entry", "local_entry"] {
            let r = check(entry, None);
            for name in [entry, "clear", "init", "update"] {
                let f = func(&r, name);
                assert_eq!(f.status, Status::Proved, "{} {entry} {name}", cc.name);
                assert_eq!(claim(f), "proved", "{} {entry} {name}", cc.name);
            }
        }
        let r = check("wrapped_entry", Some("wrapped"));
        for name in ["wrapped_entry", "wrapped", "store_last", "update"] {
            let f = func(&r, name);
            assert_eq!(f.status, Status::Proved, "{} {name}", cc.name);
            assert_eq!(claim(f), "proved", "{} {name}", cc.name);
        }
        let r = check("wrapped_secret", Some("wrapped"));
        for name in ["wrapped_secret", "use_last"] {
            let status = &func(&r, name).status;
            assert!(
                matches!(status, Status::CtViolation(_)),
                "{} {name}: {status:?}",
                cc.name
            );
        }
        let r = check("public_reset", None);
        for name in ["public_reset", "reset_and_read", "reset"] {
            let f = func(&r, name);
            assert_eq!(f.status, Status::Proved, "{} {name}", cc.name);
            assert_eq!(claim(f), "proved", "{} {name}", cc.name);
        }
        for (caller, helper) in [
            ("secret_alias", "reset_and_read"),
            ("secret_count", "update"),
            ("secret_pointer", "clear"),
            ("secret_last", "use_last"),
        ] {
            let r = check("entry", Some(caller));
            for name in [caller, helper] {
                let status = &func(&r, name).status;
                assert!(
                    matches!(status, Status::CtViolation(_)),
                    "{} {name}: {status:?}",
                    cc.name
                );
            }
        }
    }
}

/// A helper that stores secrets in a static scratch pad and in the state
/// of a caller's context (#74). Its caller can still rely on the public
/// count, including through a wrapper. A read of either secret or a
/// possible alias still gives a violation.
#[test]
fn static_stores_across_calls() {
    let src = root().join("tests/corpus/ct_static_fields.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        let obj = cc.try_compile(&src, "cortex-m4", "-Os").unwrap();
        let mut opts = options();
        for name in ["run_static", "clear", "read_pad", "read_state", "read_alias"] {
            opts.ct.funcs.push((name.into(), vec!["*0".into()]));
        }
        opts.ct.funcs.push(("prepare".into(), vec!["*1".into()]));
        let r = check_source(&obj, &src, "cortex-m4", &[], &[], opts);
        for name in ["run_static", "prepare_wrapper", "prepare", "finish", "clear"] {
            let f = func(&r, name);
            assert_eq!(f.status, Status::Proved, "{} {name}", cc.name);
            assert_eq!(claim(f), "proved", "{} {name}", cc.name);
        }
        for name in ["read_pad", "read_state", "read_alias"] {
            let status = &func(&r, name).status;
            assert!(
                matches!(status, Status::CtViolation(_)),
                "{} {name}: {status:?}",
                cc.name
            );
        }
    }
}

/// A caller that passes a secret pointer to a shared wrapper must not
/// invalidate another caller's proof when the pointer and the length
/// are public there. A secret pointer on any path still counts. So
/// do secret bytes reached through a public pointer.
#[test]
fn public_pointer_at_shared_wrapper() {
    let src = root().join("tests/corpus/ct_static_fields.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        let obj = cc.try_compile(&src, "cortex-m4", "-Os").unwrap();
        let mut opts = options();
        for name in [
            "run_static",
            "clear",
            "secret_pointer",
            "pass_address",
            "pass_bytes",
            "mixed",
        ] {
            opts.ct.funcs.push((name.into(), vec!["*0".into()]));
        }
        let r = check_source(&obj, &src, "cortex-m4", &[], &[], opts);
        for name in ["run_static", "finish"] {
            let f = func(&r, name);
            assert_eq!(f.status, Status::Proved, "{} {name}", cc.name);
            assert_eq!(claim(f), "proved", "{} {name}", cc.name);
        }
        let finish = func(&r, "finish").constant_time.as_ref().unwrap();
        assert!(finish.note.contains("clear checked separately"));
        assert_eq!(finish.rests_on, [("clear".to_string(), "proved".to_string())]);
        assert!(finish.callee_violations.is_empty());
        for name in [
            "clear",
            "secret_pointer",
            "mixed",
            "init",
            "inspect",
            "pass_address",
            "pass_bytes",
        ] {
            let status = &func(&r, name).status;
            assert!(
                matches!(status, Status::CtViolation(_)),
                "{} {name}: {status:?}",
                cc.name
            );
        }
    }
}

/// A caller that stores a secret into a global at a fixed address (`buf[40] = len`) gives its
/// callee secrets in memory only at that word: the callee reads every other global as public
/// (`name` on the UI language `lang`, `next` on `buf[44]`), to any depth (`mid_ok`), as for a
/// secret stored into a local (`f3`).  The callees that read the secret word stay violations:
/// directly, through a pointer parameter, through a pointer loaded from memory, at an index
/// they cannot bound, and one level down (`mid`, where `name` stays constant time).  A secret
/// stored at an address that depends on the secrets leaves no fixed place: `name` is then
/// checked with all of memory secret.  With and without section anchors.
#[test]
fn secrets_at_fixed_places() {
    if !GCC.available() {
        return;
    }
    let src = root().join("tests/corpus/ct_places.c");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct");
    let os = |s: &Path| s.as_os_str().to_owned();
    for anchors in ["-fsection-anchors", "-fno-section-anchors"] {
        let obj = GCC
            .try_compile_flags(&src, "cortex-m4", "-O2", &[], &[anchors])
            .expect("compile");
        let elf = dir.join(format!("ct_places{anchors}-{}.elf", std::process::id()));
        tool(
            "arm-none-eabi-gcc",
            &[
                "-mthumb".as_ref(),
                "-mcpu=cortex-m4".as_ref(),
                "-nostdlib".as_ref(),
                "-Wl,-Ttext=0x8000".as_ref(),
                "-Wl,-e,_start".as_ref(),
                "-o".as_ref(),
                &os(&elf),
                &os(&obj),
            ],
        );
        let go = |f: &str, others: &[&str]| -> String {
            let mut v: Vec<std::ffi::OsString> = vec!["--cpu".into(), "cortex-m4".into(), os(&elf), os(&src)];
            for o in std::iter::once(&f).chain(others) {
                v.extend(["--only".into(), (*o).into()]);
            }
            v.extend(["--constant-time".into(), format!("{f}:0").into()]);
            let refs: Vec<&std::ffi::OsStr> = v.iter().map(|s| s.as_os_str()).collect();
            run_cverif(&refs).1
        };
        let ct = |out: &str, f: &str| {
            let l = line_for(out, f);
            assert!(
                l.starts_with("PROVED") && l.contains("[constant time"),
                "{anchors}: {f}\n{out}"
            );
        };
        let leak = |out: &str, f: &str| {
            assert!(line_for(out, f).starts_with("CT-VIOLATION"), "{anchors}: {f}\n{out}");
        };
        // The issue's case, and the next word of the buffer.
        for (f, callees) in [
            ("f1", &["name"][..]),
            ("f3", &["name"]),
            ("f_next", &["next"]),
            ("f_mid_ok", &["mid_ok", "next", "name"]),
        ] {
            let out = go(f, callees);
            ct(&out, f);
            for c in callees {
                assert!(line_for(&out, c).starts_with("PROVED"), "{anchors}: {c}\n{out}");
            }
        }
        // Mutants: the secret word read.
        for (f, callee) in [
            ("m_direct", "leak_direct"),
            ("m_ptr", "leak_ptr"),
            ("m_loaded", "leak_loaded"),
            ("m_index", "leak_index"),
        ] {
            let out = go(f, &[callee]);
            leak(&out, callee);
            leak(&out, f);
            assert!(
                out.contains(&format!("gives secrets to {callee}, which is not constant time")),
                "{out}"
            );
        }
        let out = go("m_mid", &["mid", "leak_direct", "name"]);
        for f in ["m_mid", "mid", "leak_direct"] {
            leak(&out, f);
        }
        ct(&out, "name");
        // A secret stored at a secret address: all of memory secret for the callee.
        let out = go("m_secret_addr", &["name"]);
        leak(&out, "m_secret_addr");
        leak(&out, "name");
    }
}

// ----- registers that carry no parameter (`ct_regs.c`, #124) -----------------------------------

/// After a call given secrets, the caller-saved registers hold what it left: secret.  A callee
/// that takes fewer parameters than there are such registers (`is_retryable`, one; `release`,
/// none) is checked with those registers secret at its entry: it only saves and restores them
/// (with the stack protector too), so it is constant time, and so is its caller.  The mutant
/// (`ct_regs_mut.s`) branches on r1, which carries none of its parameters: a violation, in it
/// and in its caller, where the register held a secret (#124).
#[test]
fn registers_beyond_the_parameters() {
    if !GCC.available() {
        return;
    }
    let dir = root().join("tests/corpus");
    let src = dir.join("ct_regs.c");
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct");
    let os = |s: &Path| s.as_os_str().to_owned();
    let link = |tag: &str, objs: &[&Path]| -> PathBuf {
        let elf = tmp.join(format!("ct_regs-{tag}-{}.elf", std::process::id()));
        let mut args: Vec<std::ffi::OsString> = [
            "-mthumb",
            "-mcpu=cortex-m4",
            "-nostdlib",
            "-Wl,-Ttext=0x8000",
            "-Wl,-e,_start",
        ]
        .iter()
        .map(|s| s.into())
        .collect();
        args.extend(["-o".into(), os(&elf)]);
        args.extend(objs.iter().map(|o| os(o)));
        let refs: Vec<&std::ffi::OsStr> = args.iter().map(|s| s.as_os_str()).collect();
        tool("arm-none-eabi-gcc", &refs);
        elf
    };
    // (Without interprocedural register allocation, the caller keeps nothing of its own in r1
    // across the first call: r1 holds what that call left.)
    let flags = ["-fno-ipa-ra"];
    let plain = GCC
        .try_compile_flags(&src, "cortex-m4", "-O2", &[], &flags)
        .expect("compile");
    let guarded = GCC
        .try_compile_flags(&src, "cortex-m4", "-O2", &[], &["-fno-ipa-ra", "-fstack-protector-all"])
        .expect("compile");
    let caller = GCC
        .try_compile_flags(&src, "cortex-m4", "-O2", &["NO_CALLEE"], &flags)
        .expect("compile");
    let mutant = tmp.join(format!("ct_regs_mut-{}.o", std::process::id()));
    tool(
        "arm-none-eabi-as",
        &[
            "-mcpu=cortex-m4".as_ref(),
            "-mthumb".as_ref(),
            os(&dir.join("ct_regs_mut.s")).as_os_str(),
            "-o".as_ref(),
            os(&mutant).as_os_str(),
        ],
    );
    let run = |elf: &Path| -> String {
        let mut v: Vec<std::ffi::OsString> = vec!["--cpu".into(), "cortex-m4".into(), os(elf), os(&src)];
        for f in ["top", "mix", "is_retryable", "release"] {
            v.extend(["--only".into(), f.into()]);
        }
        v.extend(["--constant-time".into(), "top:*0".into()]);
        let refs: Vec<&std::ffi::OsStr> = v.iter().map(|s| s.as_os_str()).collect();
        run_cverif(&refs).1
    };
    for (tag, obj) in [("plain", &plain), ("guarded", &guarded)] {
        let out = run(&link(tag, &[obj]));
        for f in ["is_retryable", "release"] {
            let l = line_for(&out, f);
            assert!(
                l.starts_with("PROVED") && l.contains("[constant time, checked for caller top]"),
                "{tag}: {f}\n{out}"
            );
        }
        let top = line_for(&out, "top");
        assert!(
            top.starts_with("PROVED") && top.contains("[constant time]"),
            "{tag}\n{out}"
        );
        assert!(!out.contains("argument 2"), "{tag}\n{out}");
    }
    let out = run(&link("mutant", &[&caller, &mutant]));
    let callee = line_for(&out, "is_retryable");
    assert!(
        callee.starts_with("CT-VIOLATION") && callee.contains("secret r1 at the entry"),
        "{out}"
    );
    assert!(
        line_for(&out, "top").starts_with("CT-VIOLATION")
            && out.contains("gives secrets to is_retryable, which is not constant time"),
        "{out}"
    );
}

/// Two independent callers of the same helper leave secrets in
/// different words of a context. Only one writes the count (#74).
#[test]
fn shared_helper_with_distinct_public_fields() {
    let src = root().join("tests/corpus/ct_static_fields.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for core in ["cortex-m33", "cortex-m4"] {
            let obj = cc.try_compile(&src, core, "-Os").unwrap();
            let mut opts = options();
            for name in ["clear", "entry", "secret_count", "mixed_fields"] {
                opts.ct.funcs.push((name.into(), vec!["*0".into()]));
            }
            let r = check_source(&obj, &src, core, &[], &[], opts);
            for name in ["secret_count", "mixed_fields", "update"] {
                let f = func(&r, name);
                assert!(
                    matches!(f.status, Status::CtViolation(_)),
                    "{} {name}: {:?}",
                    cc.name,
                    f.status
                );
            }
            let caller = func(&r, "entry");
            assert_eq!(caller.status, Status::Proved, "{} entry", cc.name);
            assert_eq!(claim(caller), "proved");
            let check = caller.constant_time.as_ref().unwrap();
            assert!(check.note.contains("update checked separately"));
            assert!(check.callee_violations.is_empty());
        }
    }
}

/// A public write to a field of a marked pointee survives a call (#74).
/// A later secret store, including a possible alias, invalidates it.
#[test]
fn public_fields_in_marked_pointees() {
    let src = root().join("tests/corpus/ct_static_fields.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        let obj = cc.try_compile(&src, "cortex-m4", "-Os").unwrap();
        let check = |names: &[&str]| {
            let mut opts = options();
            for name in names {
                opts.ct.funcs.push((name.to_string(), vec!["*0".into()]));
            }
            check_source(&obj, &src, "cortex-m4", &[], &[], opts)
        };
        let r = check(&["reset_count", "reset_and_finish", "reset_destination", "clear"]);
        for name in [
            "reset_count",
            "reset_and_finish",
            "reset_destination",
            "update",
            "finish",
            "init",
            "clear",
        ] {
            let f = func(&r, name);
            assert_eq!(f.status, Status::Proved, "{} {name}", cc.name);
            assert_eq!(claim(f), "proved", "{} {name}", cc.name);
        }
        for (entry, callee) in [
            ("overwrite_count", "update"),
            ("maybe_overwrite_count", "update"),
            ("omit_count", "update"),
            ("reset_then_read_state", "observe_state"),
        ] {
            let r = check(&[entry]);
            for name in [entry, callee] {
                let f = func(&r, name);
                assert!(
                    matches!(f.status, Status::CtViolation(_)),
                    "{} {name}: {:?}",
                    cc.name,
                    f.status
                );
            }
        }
        // An explicit *0 requests a check even for callers that did
        // not reset the count. A single call cannot weaken that mark.
        let r = check(&["reset_count", "update"]);
        assert!(
            matches!(func(&r, "update").status, Status::CtViolation(_)),
            "{}",
            cc.name
        );
    }
}

/// A complete write by an initializer establishes the public count
/// in a marked context. Another write can invalidate it (#74).
#[test]
fn public_fields_after_marked_initializer() {
    let src = root().join("tests/corpus/ct_static_fields.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        let obj = cc.try_compile(&src, "cortex-m4", "-Os").unwrap();
        let mut opts = options();
        for name in [
            "initialize_and_finish",
            "initialize_and_read",
            "clear",
            "reread_alias",
            "reread_after_call",
        ] {
            opts.ct.funcs.push((name.to_string(), vec!["*0".into()]));
        }
        let r = check_source(&obj, &src, "cortex-m4", &[], &[], opts);
        for name in [
            "initialize_and_finish",
            "initialize_and_read",
            "initialize_marked",
            "finish",
            "clear",
        ] {
            let f = func(&r, name);
            assert_eq!(f.status, Status::Proved, "{} {name}", cc.name);
            assert_eq!(claim(f), "proved", "{} {name}", cc.name);
        }
        for name in ["reread_alias", "reread_after_call"] {
            let f = func(&r, name);
            assert!(
                matches!(f.status, Status::CtViolation(_)),
                "{} {name}: {:?}",
                cc.name,
                f.status
            );
        }
    }
}

/// A variable-length copy through a structure's array member leaves
/// the next word public. A copy through the record itself, a direct
/// store there and reads of the array bytes still carry secrets (#74).
#[test]
fn public_fields_after_member_copy() {
    let src = root().join("tests/corpus/ct_member_copy.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for defs in [
            &[][..],
            &["MOVE"][..],
            &["WHOLE"][..],
            &["OVERWRITE"][..],
            &["INDEX"][..],
            &["SECRET_LENGTH"][..],
        ] {
            let obj = cc
                .try_compile_flags(&src, "cortex-m4", "-Os", defs, &["-fhosted"])
                .unwrap();
            let mut opts = options();
            opts.ct.funcs.push(("entry".into(), vec!["*0".into()]));
            // (Built `-fhosted`, which clang's object does not record: cverif is told, as
            // the build was.  Told nothing, `append`, whose copy the compiler made from
            // what `memcpy` does, is verified as a freestanding program's too.)
            let r = check_source_as(&obj, &src, "cortex-m4", (&[], defs), Some(true), opts);
            let other = if defs.contains(&"SECRET_LENGTH") {
                "append"
            } else {
                "finish"
            };
            for name in ["entry", other] {
                let f = func(&r, name);
                if defs.is_empty() || defs.contains(&"MOVE") {
                    assert_eq!(f.status, Status::Proved, "{} {name}", cc.name);
                    assert_eq!(claim(f), "proved", "{} {name}", cc.name);
                } else {
                    assert!(
                        matches!(f.status, Status::CtViolation(_)),
                        "{} {defs:?} {name} {:?}",
                        cc.name,
                        f.status
                    );
                }
            }
        }
    }
}

/// Keep a getter's pointer public only where its caller shows it is.
/// A write from a secret, directly, through a setter or through an
/// escaped pointer still makes the address a secret (#74).
#[test]
fn static_pointer_getter() {
    let src = root().join("tests/corpus/ct_static_getter.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for defs in [
            &[][..],
            &["DIRECT"][..],
            &["SETTER"][..],
            &["ALIAS"][..],
            &["MIXED"][..],
            &["OPAQUE"][..],
            &["BRANCH"][..],
            &["BRANCH", "OPAQUE"][..],
            &["BRANCH", "DIRECT"][..],
            &["BRANCH", "SETTER"][..],
            &["BRANCH", "ALIAS"][..],
        ] {
            let obj = cc.try_compile_with(&src, "cortex-m4", "-Os", defs).unwrap();
            let mut opts = options();
            opts.ct.funcs.push(("entry".into(), vec!["0".into()]));
            let caller = if defs.contains(&"MIXED") {
                opts.ct.funcs.push(("other".into(), vec!["0".into()]));
                "other"
            } else {
                "entry"
            };
            let r = check_source(&obj, &src, "cortex-m4", &[], defs, opts);
            for name in [caller, "consume"] {
                let f = func(&r, name);
                if defs.is_empty() || (defs == ["BRANCH"] && name == "consume") {
                    assert_eq!(f.status, Status::Proved, "{} {defs:?} {name}", cc.name);
                    assert_eq!(claim(f), "proved", "{} {defs:?} {name}", cc.name);
                } else {
                    assert!(
                        matches!(f.status, Status::CtViolation(_)),
                        "{} {defs:?} {name} {:?}",
                        cc.name,
                        f.status
                    );
                }
            }
        }
    }
}

#[test]
fn sized_wipe_in_marked_wrapper() {
    let src = root().join("tests/corpus/ct_sized_wipe.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for flag in [None, Some("SKIP"), Some("SHORT"), Some("PARTIAL"), Some("OVERWRITE")] {
            let defs = flag.as_slice();
            let obj = cc.try_compile_with(&src, "cortex-m4", "-Os", defs).unwrap();
            let mut opts = options();
            opts.ct.funcs.extend([
                ("wipe".into(), vec!["*0".into()]),
                ("init".into(), vec!["*0".into()]),
                ("entry".into(), vec!["0".into()]),
            ]);
            let r = check_source(&obj, &src, "cortex-m4", &[], defs, opts);
            for name in ["finish", "entry"] {
                let f = func(&r, name);
                if flag.is_some() {
                    assert!(
                        matches!(&f.status, Status::CtViolation(_)),
                        "{} {flag:?} {f:?}",
                        cc.name
                    );
                } else {
                    assert_eq!(f.status, Status::Proved, "{} {f:?}", cc.name);
                    assert_eq!(claim(f), "proved", "{} {f:?}", cc.name);
                }
            }
        }
    }
}

#[test]
fn getter_result_is_checked_at_each_call() {
    let src = root().join("tests/corpus/ct_mixed_getter.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for defs in [&[][..], &["OTHER_RETURN"][..]] {
            let obj = cc.try_compile_with(&src, "cortex-m4", "-Os", defs).unwrap();
            let mut opts = options();
            for name in ["first", "second"] {
                opts.ct.funcs.push((name.into(), vec!["0".into()]));
            }
            let r = check_source(&obj, &src, "cortex-m4", &[], defs, opts);
            let get = func(&r, "get").constant_time.as_ref().unwrap();
            for name in ["first", "second"] {
                assert!(get.checked_for.iter().any(|n| n == name), "{get:?}");
                let f = func(&r, name);
                if defs.is_empty() && name == "first" {
                    assert_eq!(f.status, Status::Proved, "{} {f:?}", cc.name);
                    assert_eq!(claim(func(&r, "read_first")), "proved");
                    assert_eq!(claim(func(&r, "read_second")), "violation");
                } else {
                    assert!(matches!(f.status, Status::CtViolation(_)), "{} {defs:?} {f:?}", cc.name);
                }
            }
        }
    }
}

/// A wipe that stores only zeros does not expose the caller's local
/// to a getter. Storing the address or branching on the actual secret
/// must still fail. Exercise the ordinary and deadline queues (#74).
#[test]
fn linked_wipe_borrows_local() {
    let src = root().join("tests/corpus/ct_wipe_borrow.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for defs in [&[][..], &["KEEP"][..], &["READ_SECRET"][..], &["BAD_RUNTIME"][..]] {
            let obj = cc.try_compile_with(&src, "cortex-m4", "-Os", defs).unwrap();
            let linked = obj.with_extension("linked.o");
            let elf = obj.with_extension("elf");
            std::fs::write(&linked, minilib::read(&obj)).unwrap();
            let ok = Command::new("arm-none-eabi-ld")
                .args(["-e", "entry"])
                .arg(&linked)
                .arg("-o")
                .arg(&elf)
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                eprintln!("skipping: arm-none-eabi-ld cannot link");
                return;
            }
            for timed in [false, true] {
                let mut opts = options();
                opts.ct
                    .funcs
                    .extend([("wipe".into(), vec!["*0".into()]), ("entry".into(), vec!["0".into()])]);
                if timed {
                    opts.deadline = Some(std::time::Instant::now() + Duration::from_secs(60));
                }
                let r = check_source(&elf, &src, "cortex-m4", &[], defs, opts);
                assert!(
                    func(&r, "wipe")
                        .modulo
                        .iter()
                        .any(|(n, v)| n == "explicit_bzero" && (v == "PROVED") != defs.contains(&"BAD_RUNTIME"))
                );
                for name in ["consume", "entry"] {
                    let f = func(&r, name);
                    assert!(f.paths > 0, "{} {defs:?} {name}", cc.name);
                    if defs.is_empty() {
                        assert_eq!(f.status, Status::Proved, "{} {name}", cc.name);
                        assert_eq!(claim(f), "proved", "{} {name}", cc.name);
                    } else {
                        assert!(
                            matches!(f.status, Status::CtViolation(_)),
                            "{} {defs:?} {name} {:?}",
                            cc.name,
                            f.status
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn stale_store_is_rechecked_before_it_reaches_callers() {
    let src = root().join("tests/corpus/ct_stale_store.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for defs in [&[][..], &["LEAK"][..]] {
            let obj = cc.try_compile_with(&src, "cortex-m4", "-Os", defs).unwrap();
            let mut opts = options();
            for name in ["outer", "store", "fill"] {
                opts.ct.funcs.push((name.into(), vec!["0".into()]));
            }
            let r = check_source(&obj, &src, "cortex-m4", &[], defs, opts);
            let store = func(&r, "store");
            assert_eq!(claim(store), "proved");
            assert_eq!(store.constant_time.as_ref().unwrap().dirty, !defs.is_empty());
            let outer = func(&r, "outer");
            if defs.is_empty() {
                assert_eq!(claim(outer), "proved", "{outer:?}");
            } else {
                assert!(
                    matches!(&outer.status, Status::CtViolation(why) if why.contains("address")),
                    "{outer:?}"
                );
            }
        }
    }
}

#[test]
fn indirect_call_separates_only_the_unverified_continuation() {
    let src = root().join("tests/corpus/ct_after_indirect.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        for defs in [&[][..], &["DIRECT"][..]] {
            let obj = cc.try_compile_with(&src, "cortex-m4", "-Os", defs).unwrap();
            let mut opts = options();
            for name in ["one", "retry"] {
                opts.ct.funcs.push((name.into(), vec!["0".into()]));
            }
            let r = check_source(&obj, &src, "cortex-m4", &[], defs, opts);
            let caller = func(&r, "retry");
            assert!(matches!(caller.status, Status::CtViolation(_)), "{caller:?}");
            let c = caller.constant_time.as_ref().unwrap();
            assert!(
                c.violations.iter().any(|(v, _)| v.reason.contains("<indirect call>")),
                "{c:?}"
            );
            assert!(
                c.after_indirect
                    .iter()
                    .any(|v| v.starts_with("later: ") && v.contains("address")),
                "{c:?}"
            );
            let consume = func(&r, "consume");
            if defs.is_empty() {
                assert_eq!(claim(func(&r, "one")), "proved");
                assert_eq!(claim(consume), "proved");
                assert!(
                    consume
                        .constant_time
                        .as_ref()
                        .unwrap()
                        .note
                        .contains("before unchecked indirect calls")
                );
            } else {
                assert!(
                    matches!(consume.status, Status::CtViolation(_)) || caller.status.detail().contains("address"),
                    "{caller:?} {consume:?}"
                );
            }
        }
    }
}

#[test]
fn borrowed_stack_secrets() {
    let src = root().join("tests/corpus/ct_borrowed_secret.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        let obj = cc.try_compile(&src, "cortex-m4", "-Os").unwrap();
        for (caller, helper) in [
            ("entry", "consume"),
            ("field", "reset_count"),
            ("forwarded_field", "reset_count"),
            ("secret_field", "read_count"),
            ("leak_direct", "direct"),
            ("leak_offset", "through_pointer"),
            ("leak_overlap", "through_pointer"),
            ("leak_integer", "through_integer"),
            ("leak_holder", "through_holder"),
            ("leak_saved", "through_saved"),
            ("leak_global", "consume"),
            ("leak_after_return", "write_other"),
        ] {
            let mut opts = options();
            opts.ct.funcs.push((caller.into(), vec!["0".into()]));
            let r = check_source(&obj, &src, "cortex-m4", &[], &[], opts);
            for name in [caller, helper] {
                let f = func(&r, name);
                assert!(f.paths > 0, "{} {caller} {name} {:?}", cc.name, f.status);
                if matches!(caller, "entry" | "field" | "forwarded_field") || name == "write_other" {
                    assert_eq!(f.status, Status::Proved, "{} {caller} {name}", cc.name);
                    assert_eq!(claim(f), "proved", "{} {caller} {name}", cc.name);
                } else {
                    assert!(
                        matches!(f.status, Status::CtViolation(_)),
                        "{} {caller} {name} {:?}",
                        cc.name,
                        f.status
                    );
                }
            }
        }
    }
}

#[test]
fn private_output_in_nested_calls() {
    let src = root().join("tests/corpus/ct_private_output.c");
    for cc in [GCC, CLANG] {
        if !cc.available() {
            continue;
        }
        let obj = cc.try_compile(&src, "cortex-m4", "-Os").unwrap();
        for roots in [
            &["private_call"][..],
            &["private_call", "after_clear", "no_output"],
            &["mixed_address"],
            &["retained_output"],
            &["reused_output"],
            &["through_relay", "private_call"],
            &["through_relay", "external_output"],
            &["relay_alias"],
            &["flag_call"],
            &["alias_call"],
            &["external_output"],
            &["private_call", "external_output"],
            &["later_read"],
        ] {
            let mut opts = options();
            for &root in roots {
                opts.ct.funcs.push((root.into(), vec!["*0".into()]));
            }
            let r = check_source(&obj, &src, "cortex-m4", &[], &[], opts);
            let alias = roots.contains(&"external_output")
                || roots.contains(&"alias_call")
                || roots.contains(&"retained_output")
                || roots.contains(&"reused_output")
                || roots.contains(&"relay_alias")
                || roots.contains(&"mixed_address");
            let helper = if roots.contains(&"flag_call") {
                "with_flags"
            } else {
                "check_word"
            };
            for name in roots.iter().copied().chain([helper]) {
                let f = func(&r, name);
                assert!(f.paths > 0, "{} {roots:?} {name} {:?}", cc.name, f.status);
                if alias || name == "later_read" {
                    assert!(
                        matches!(f.status, Status::CtViolation(_)),
                        "{} {roots:?} {name} {:?}",
                        cc.name,
                        f.status
                    );
                } else {
                    assert_eq!(f.status, Status::Proved, "{} {roots:?} {name}", cc.name);
                    assert_eq!(claim(f), "proved", "{} {roots:?} {name}", cc.name);
                }
            }
        }
    }
}

// ----- a run deadline (`--timeout`): marked functions and their callees first (#181) ------------

fn deadline_corpus() -> PathBuf {
    root().join("tests/corpus/ct_deadline.c")
}

/// What a report says of each function, in the report's order.
fn deadline_summary(r: &Report) -> Vec<String> {
    (r.funcs.iter())
        .map(|f| {
            let ct = f.constant_time.as_ref();
            format!(
                "{} {} {} paths; {}; [{}: {}; for {:?}]",
                f.status.label(),
                f.name,
                f.paths,
                f.status.detail(),
                claim(f),
                ct.map_or("", |c| c.note.as_str()),
                ct.map_or(&[][..], |c| &c.checked_for[..]),
            )
        })
        .collect()
}

/// The names of a progress log's events of one kind, in the order they were written, up to
/// the first `end` (the functions are verified again for another reading of the source).
/// Of the functions, that is: the lines that each check of constant time has beside those
/// (`"phase":"ct"`, issue #267; see `ct_rounds.rs`) are not theirs.
fn logged(log: &Path, event: &str) -> Vec<String> {
    let text = std::fs::read_to_string(log).unwrap();
    let key = format!("{{\"event\":\"{event}\",\"name\":\"");
    (text.lines())
        .take_while(|l| !l.starts_with("{\"event\":\"end\""))
        .filter(|l| !l.contains(",\"phase\":\"ct\","))
        .filter_map(|l| l.strip_prefix(key.as_str()))
        .map(|l| l.split('"').next().unwrap().to_string())
        .collect()
}

/// With a run deadline the marked functions are started first, cheapest first, and the
/// checks of the helpers they give secrets to come before every other function: on one
/// thread they are all done before any other function starts.  With more threads than those
/// checks keep busy, the idle ones start the other functions meanwhile, after the marked
/// functions.  The results and their order are those of a run without a deadline.  (One
/// thread: the order in which the functions start is then the schedule itself, whatever
/// the machine's load.)
#[test]
fn run_deadline_checks_marked_functions_and_their_callees_first() {
    if !GCC.available() {
        return;
    }
    let src = deadline_corpus();
    let obj = GCC.try_compile_with(&src, "cortex-m3", "-Os", &[]).unwrap();
    let baseline = check_source(&obj, &src, "cortex-m3", &[], &[], options());
    let text = deadline_summary(&baseline).join("\n");
    for (name, want) in [
        ("ct_fold", "PROVED"),
        ("h_fold", "PROVED"),
        ("leak_index", "CT-VIOLATION"),
        ("h_index", "CT-VIOLATION"),
        ("app_next", "PROVED"),
        ("app_mix", "PROVED"),
        ("app_sum", "PROVED"),
    ] {
        assert_eq!(func(&baseline, name).status.label(), want, "{text}");
    }
    let size = |n: &str| func(&baseline, n).size;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct");
    for jobs in [1, 3] {
        let log = dir.join(format!("deadline-{}-{jobs}.progress", std::process::id()));
        let _ = std::fs::remove_file(&log);
        let mut opts = options();
        opts.jobs = jobs;
        opts.deadline = Some(std::time::Instant::now() + Duration::from_secs(3600));
        opts.progress = Some(log.clone());
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], opts);
        assert_eq!(deadline_summary(&r).join("\n"), text, "-j {jobs}");
        let (starts, dones) = (logged(&log, "start"), logged(&log, "done"));
        let _ = std::fs::remove_file(&log);
        let first_app = (starts.iter())
            .position(|n| n.starts_with("app_"))
            .expect("the application functions were started");
        // The marked functions: started before the first of the others.  The helpers given
        // secrets too, unless a thread was idle while they were checked.
        let first: &[&str] = match jobs {
            1 => &["ct_fold", "leak_index", "h_fold", "h_index"],
            _ => &["ct_fold", "leak_index"],
        };
        for name in first {
            assert!(
                starts[..first_app].iter().any(|n| n == name),
                "-j {jobs}: {name} not started first: {starts:?}"
            );
        }
        // Every function is started once, and logged done once.
        for list in [&starts, &dones] {
            let mut names: Vec<&String> = list.iter().collect();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), list.len(), "-j {jobs}: {list:?}");
        }
        assert_eq!(starts.len(), 7, "-j {jobs}: {starts:?}");
        if jobs == 1 {
            let app_done = dones.iter().position(|n| n.starts_with("app_")).unwrap();
            for name in ["ct_fold", "leak_index", "h_fold", "h_index"] {
                assert!(dones[..app_done].iter().any(|n| n == name), "{name}: {dones:?}");
            }
            // Within each queue, the cheapest function first.
            let marked: Vec<&String> = starts.iter().filter(|n| !n.starts_with(['h', 'a'])).collect();
            assert!(marked.is_sorted_by_key(|n| size(n)), "{starts:?}");
            assert!(starts[first_app..].is_sorted_by_key(|n| size(n)), "{starts:?}");
        }
    }
}

/// A function the run deadline left no time to start says so, with no path, and one marked
/// constant time says that its timing was not checked: zero paths claim nothing.  The report
/// keeps its order, and counts them.
#[test]
fn run_deadline_reached_first_is_not_started_and_not_checked() {
    if !GCC.available() {
        return;
    }
    let src = deadline_corpus();
    let obj = GCC.try_compile_with(&src, "cortex-m3", "-Os", &[]).unwrap();
    let baseline = check_source(&obj, &src, "cortex-m3", &[], &[], options());
    for jobs in [1, 3] {
        let mut opts = options();
        opts.jobs = jobs;
        opts.deadline = Some(std::time::Instant::now());
        let r = check_source(&obj, &src, "cortex-m3", &[], &[], opts);
        let names = |r: &Report| r.funcs.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&r), names(&baseline));
        for f in &r.funcs {
            let line = format!("{} {}: {}", f.status.label(), f.name, f.status.detail());
            assert!(f.not_started(), "{line}");
            assert!(
                matches!(&f.status, Status::Bounded(why) if why == "time limit; not started: run deadline reached"),
                "{line}"
            );
            assert_eq!((f.paths, f.millis), (0, 0), "{line}");
            if f.name.starts_with("ct_") || f.name.starts_with("leak_") {
                let ct = f.constant_time.as_ref().expect("a claim that says not checked");
                assert_eq!(ct.claim, "inconclusive", "{line}");
                assert!(ct.note.starts_with("constant time not checked"), "{line}: {}", ct.note);
            } else {
                assert!(f.constant_time.is_none(), "{line}");
            }
        }
        assert_eq!((r.src.0, r.bin.0), (0, 0));
    }
    // The same from the command line: the text, the summary and the JSON report.
    let json = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("ct")
        .join(format!("deadline-{}.json", std::process::id()));
    let (code, out) = run_cverif(&[
        "--timeout".as_ref(),
        "0".as_ref(),
        "-I".as_ref(),
        include().as_os_str(),
        "--json".as_ref(),
        json.as_os_str(),
        obj.as_os_str(),
        src.as_os_str(),
    ]);
    assert!(code < 2, "{out}");
    let ct = line_for(&out, "ct_fold");
    assert!(
        ct.starts_with("BOUNDED") && ct.contains("time limit; not started: run deadline reached"),
        "{out}"
    );
    assert!(ct.contains("[constant time not checked: "), "{out}");
    assert!(!out.contains("on the explored paths only"), "{out}");
    assert!(!line_for(&out, "app_next").contains("constant time"), "{out}");
    assert!(
        out.contains("7 of the bounded not started: run deadline reached (--timeout)"),
        "{out}"
    );
    assert!(out.contains("2 not established (2 not checked)"), "{out}");
    let report = std::fs::read_to_string(&json).unwrap();
    let _ = std::fs::remove_file(&json);
    assert_eq!(report.matches("\"not_started\":true").count(), 7, "{report}");
    assert_eq!(report.matches("\"claim\":\"inconclusive\"").count(), 2, "{report}");
}

/// The report lines of `src` built by GCC, with the checks of callers and callees cut after
/// `cut` rounds (`CVERIF_CT_CUT_AFTER`: what a run deadline does, without a clock).
fn cut_report(obj: &Path, src: &Path, cut: Option<usize>) -> Vec<String> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
    cmd.args(["-j", "2", "-I"]).arg(include()).arg(obj).arg(src);
    cmd.env_remove("CVERIF_CT_CUT_AFTER");
    if let Some(n) = cut {
        cmd.env("CVERIF_CT_CUT_AFTER", n.to_string());
    }
    let out = cmd.output().unwrap();
    assert!(out.status.code().is_some_and(|c| c < 2), "{:?}", out.status);
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

/// The checks of callers and callees stopped at any point (as `--timeout` stops them) report
/// only violations that the complete checks report: one found on the way may be an artefact
/// of secrets a caller's check took too coarsely (#74), and is `INCONCLUSIVE ... (not
/// confirmed: ...)`, as are the callers that gave the function secrets.  Nor is a function
/// proved constant time unless the complete checks prove it, or it names the callers it was
/// checked for.
#[test]
fn run_deadline_reports_only_confirmed_violations_and_claims() {
    if !GCC.available() {
        return;
    }
    let (mut unconfirmed, mut taken_back) = (0, 0);
    for name in ["ct_written.c", "ct_facts.c", "ct_callees.c", "ct_deadline.c"] {
        let src = root().join("tests/corpus").join(name);
        let obj = GCC.try_compile_with(&src, "cortex-m3", "-Os", &[]).unwrap();
        let full = cut_report(&obj, &src, None);
        let named = |lines: &[String], verdict: &str| -> Vec<String> {
            (lines.iter())
                .filter(|l| l.starts_with(verdict))
                .filter_map(|l| l.split_whitespace().nth(1).map(str::to_string))
                .collect()
        };
        let (violations, proved) = (named(&full, "CT-VIOLATION"), named(&full, "PROVED"));
        assert!(!violations.is_empty(), "{name}: {full:?}");
        for cut in 0..12 {
            let lines = cut_report(&obj, &src, Some(cut));
            let text = lines.join("\n");
            for v in named(&lines, "CT-VIOLATION") {
                assert!(
                    violations.contains(&v),
                    "{name}, cut {cut}: {v} is no violation:\n{text}"
                );
            }
            for l in lines
                .iter()
                .filter(|l| l.starts_with("PROVED") && l.contains("[constant time"))
            {
                let f = l.split_whitespace().nth(1).unwrap().to_string();
                assert!(
                    proved.contains(&f) || l.contains("checked for caller "),
                    "{name}, cut {cut}: {f} is not proved constant time:\n{text}"
                );
                if f.starts_with("h_") {
                    assert!(l.contains("checked for caller "), "{name}, cut {cut}: {l}");
                }
            }
            for l in lines.iter().filter(|l| l.contains("(not confirmed: ")) {
                assert!(l.starts_with("INCONCLUSIVE"), "{name}, cut {cut}: {l}");
                unconfirmed += 1;
                let f = l.split_whitespace().nth(1).unwrap().to_string();
                taken_back += usize::from(proved.contains(&f));
            }
        }
    }
    // (The cuts do stop the checks on the way, and on violations that the complete
    // checks take back.)
    assert!(unconfirmed > 0 && taken_back > 0, "{unconfirmed} {taken_back}");
}
