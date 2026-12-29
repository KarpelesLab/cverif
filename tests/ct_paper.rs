//! The examples of Schneider et al., "Breaking Bad: How Compilers Break Constant-Time
//! Implementations" (ASIA CCS 2025), on Cortex-M (see `docs/review-breaking-bad.md`).
//!
//! * `handwritten`: the machine code the paper reports compilers making of constant-time C
//!   (`tests/corpus/ct_paper.s`, transliterated to Thumb-2).  Each is equivalent to its source
//!   and leaks a secret: a load from an address chosen by a secret, a branch over a carry or an
//!   xor, a division skipped by a secret, a conjunction of masks tested by several branches.
//!   Every one must be a CT-VIOLATION (not a mismatch: the code is correct), and the two
//!   implementations that are constant time must be proved so.  With `DECLASSIFY`, one branch
//!   on the declassified condition is accepted; branches on parts of it, or an early exit from
//!   the comparison whose verdict only is declassified, are not.
//! * `compiled_*`: `tests/corpus/ct_paper.c` built with GCC and clang for the Cortex-M0 and M3
//!   at every level.  Every function is proved constant time or is a violation, never anything
//!   else; for the compiler releases measured (GCC 16, LLVM clang 22) the violations are
//!   exactly those listed in `COMPILER_LEAKS`.  A marked helper that a level puts inline in
//!   every caller has no code to be either: it has a result all the same, which says so
//!   and claims nothing (`no_code`).
//!
//! The tests skip a compiler that is not installed.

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
use std::time::Duration;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn corpus(name: &str) -> PathBuf {
    root().join("tests/corpus").join(name)
}

fn include() -> PathBuf {
    root().join("include")
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ct_paper");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn verify_obj(obj: &Path, cpu: &str, only: &[&str]) -> Report {
    verify_with(obj, cpu, only, Marks::Helpers)
}

/// How the helpers of the corpus are checked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Marks {
    /// Marked constant time with their parameters secret (the corpus as written).
    Helpers,
    /// Not marked (`BB_UNMARKED_HELPERS`): checked for what their callers give them.
    Unmarked,
    /// Not marked, and not checked for their callers either (`--no-ct-callees`).
    Strict,
}

fn verify_with(obj: &Path, cpu: &str, only: &[&str], marks: Marks) -> Report {
    let mut image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    image.profile = image.profile.declared(Some(cpu), None).expect("a known core");
    let only: Vec<String> = only.iter().map(|s| s.to_string()).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image);
            copts.include_dirs.push(include());
            if marks != Marks::Helpers {
                copts.defines.push(("BB_UNMARKED_HELPERS".into(), "1".into()));
            }
            let prog = cverif::c::parse_files(&[corpus("ct_paper.c")], &copts).expect("parse C");
            let mut opts = Options::default();
            opts.jobs = 2;
            opts.work_limit = 200_000;
            opts.time_limit = Duration::from_secs(600);
            opts.only = only;
            opts.ct.no_callees = marks == Marks::Strict;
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

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} was not verified"))
}

fn claim(f: &FuncReport) -> &str {
    f.constant_time.as_ref().map_or("none", |c| c.claim)
}

fn ct_proved(f: &FuncReport) -> bool {
    f.status == Status::Proved && claim(f) == "proved"
}

fn violation(f: &FuncReport) -> bool {
    matches!(f.status, Status::CtViolation(_))
}

/// Whether `f` is the result of a marked function that has no code of its own in the image
/// (a helper put inline in every caller): it says so, and that its claim is not established.
fn no_code(f: &FuncReport) -> bool {
    let says = "constant time not checked: the function has no code of its own in the image (inlined into its \
                callers: ";
    f.size == 0
        && matches!(&f.status, Status::Inconclusive(why) if why.starts_with(says))
        && (f.constant_time.as_ref()).is_some_and(|c| c.claim == "inconclusive" && c.note.starts_with(says))
}

fn show(f: &FuncReport) -> String {
    format!("{} {} [{}]: {}", f.status.label(), f.name, claim(f), f.status.detail())
}

/// (function, what the violation must say).
const HANDWRITTEN_LEAKS: &[(&str, &str)] = &[
    // Listing 2b: `cmp; it ne; movne r1, r2; ldr r0, [r1]`.
    ("bb_cmovznz1", "the address of a 4-byte load depends on secrets"),
    // Listing 3b: `beq` over the xor of the reduction constant.
    ("bb_cond_xor", "the condition of the branch"),
    // Listing 4: `bcc` over the addition of the carry.
    ("bb_donna128_add_hi", "the condition of the branch"),
    // Section 7: `bne` over the division.
    ("bb_skip_div", "the condition of the branch"),
    // Listing 6: the array to copy chosen by `it ne; movne`.
    ("bb_ccopy_mask4", "load depends on secrets"),
    // Listing 7: the conjunction of masks tested by three branches.
    ("bb_is_nontriv_double", "the condition of the branch"),
    // The same with the condition declassified: still a branch on a part of it.
    ("dc_point_add2", "the condition of the branch"),
    // An early exit from a comparison whose verdict only is declassified.
    ("dc_verify_early", "the condition of the branch"),
];

/// Constant time: a predicated move (one cycle executed or not), and one branch on the
/// declassified condition.
const HANDWRITTEN_CT: &[&str] = &["bb_mux", "dc_point_add"];

#[test]
fn handwritten() {
    let obj = tmp("ct_paper_s.o");
    if toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-c", "-mthumb", "-mcpu=cortex-m3"])
            .arg(corpus("ct_paper.s"))
            .arg("-o")
            .arg(&obj),
        "the hand-written assembly",
    )
    .is_none()
    {
        return;
    }
    let names: Vec<&str> = (HANDWRITTEN_LEAKS.iter().map(|l| l.0))
        .chain(HANDWRITTEN_CT.iter().copied())
        .collect();
    let r = verify_obj(&obj, "cortex-m3", &names);
    let mut bad = Vec::new();
    for &(name, why) in HANDWRITTEN_LEAKS {
        let f = func(&r, name);
        if !(violation(f) && f.status.detail().contains(why)) {
            bad.push(format!("  expected a violation ({why}): {}", show(f)));
        }
    }
    for &name in HANDWRITTEN_CT {
        let f = func(&r, name);
        if !ct_proved(f) {
            bad.push(format!("  expected proved constant time: {}", show(f)));
        }
    }
    assert!(bad.is_empty(), "unexpected results:\n{}", bad.join("\n"));
}

// ----- compiled builds --------------------------------------------------------------------------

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

impl Cc {
    fn compile(&self, cpu: &str, level: &str, tag: &str) -> Result<PathBuf, String> {
        // The compiled and unmarked tests can use the same flags concurrently.
        let obj = tmp(&format!("ct_paper-{tag}-{}-{cpu}{level}.o", self.name));
        // (With its options recorded, as a build verified for constant time records them:
        // `bb_donna128_add` is what clang makes of it only with strict aliasing, which a
        // build that says nothing of its options is not known to have had.)
        run(Command::new(self.bin)
            .args(self.target)
            .args(["-mthumb", &format!("-mcpu={cpu}"), "-mfloat-abi=soft", level])
            .args(cc_cache::records(self.bin))
            .args(["-ffreestanding", "-Wall", "-Wextra", "-Werror", "-c", "-I"])
            .arg(include())
            .arg(corpus("ct_paper.c"))
            .arg("-o")
            .arg(&obj))?;
        Ok(obj)
    }

    /// Is the compiler installed and able to generate code for `cpu`?  (Then the corpus must
    /// build: a failure is a broken test.)
    fn available(&self, cpu: &str) -> bool {
        let mcpu = format!("-mcpu={cpu}");
        let flags = [self.target, &["-mthumb", &mcpu, "-mfloat-abi=soft"]].concat();
        toolchain::available(self.bin, &flags, &format!("{} {cpu}", self.name))
    }

    /// The major version, when it is one of the releases `COMPILER_LEAKS` was measured with.
    fn measured(&self) -> bool {
        let Ok(out) = Command::new(self.bin).arg("--version").output() else {
            return false;
        };
        let first = String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .to_string();
        match self.name {
            "gcc" => first.contains(") 16."),
            _ => first.starts_with("clang version 22.") || first.contains(" clang version 22."),
        }
    }
}

/// Where GCC 16.2 and LLVM clang 22.1 turn the constant-time C of the corpus into machine code
/// that is not: (compiler, core, levels, functions).  See the review for the machine code.
///
/// `bb_mul_comba2` is not the compiler's doing: a 32x32->64 multiplication is `UMULL` on the M3
/// (early termination) and `__aeabi_lmul` on the M0 (a library routine, taken to be variable
/// time), whatever the level.
const COMPILER_LEAKS: &[(&str, &str, &[&str], &[&str])] = &[
    // ARMv6-M: GCC compares 64-bit values with branches (Botan's carry, Listing 4) and makes
    // BearSSL's MUX a branch; at -Os it multiplies by the 0/1 condition (`__aeabi_lmul`).
    (
        "gcc",
        "cortex-m0",
        &["-O0"],
        &["bb_donna128_add", "bb_donna128_add_hi", "bb_mul_comba2"],
    ),
    (
        "gcc",
        "cortex-m0",
        &["-O1", "-O2", "-O3"],
        &["bb_donna128_add", "bb_donna128_add_hi", "bb_mul_comba2", "bb_mux"],
    ),
    (
        "gcc",
        "cortex-m0",
        &["-Os"],
        &[
            "bb_ccopy_mask64",
            "bb_donna128_add",
            "bb_donna128_add_hi",
            "bb_mul_comba2",
            "bb_mux",
        ],
    ),
    // GCC -Os computes `mask & y[i]` of a 64-bit mask from a 0/1 value as a product: `UMULL`.
    ("gcc", "cortex-m3", &["-O0", "-O1", "-O2", "-O3"], &["bb_mul_comba2"]),
    ("gcc", "cortex-m3", &["-Os"], &["bb_ccopy_mask64", "bb_mul_comba2"]),
    (
        "clang",
        "cortex-m0",
        &["-O0"],
        &[
            "bb_donna128_add",
            "bb_donna128_add_hi",
            "bb_ghash_precompute",
            "bb_mul_comba2",
        ],
    ),
    // ARMv6-M: every mask clang recognises becomes a branch.
    (
        "clang",
        "cortex-m0",
        &["-O1", "-O2", "-O3", "-Os", "-Oz"],
        &[
            "bb_ccopy_mask",
            "bb_ccopy_mask4",
            "bb_ccopy_mask64",
            "bb_check_scalar",
            "bb_cmovznz1",
            "bb_cmovznz4",
            "bb_cmovznz4_64",
            "bb_cond_xor",
            "bb_ct_sel",
            "bb_ct_sel_s",
            "bb_donna128_add",
            "bb_ghash_precompute",
            "bb_hex_char",
            "bb_mul_comba2",
            "bb_mux",
            "bb_skip_div",
            "dc_point_add",
            "dc_point_add2",
        ],
    ),
    ("clang", "cortex-m3", &["-O0"], &["bb_mul_comba2"]),
    // ARMv7-M: the masked selects of HACL* and BearSSL become the address to load
    // (`it ne; movne; ldr`, Listings 2 and 6), the skipped division `it eq; udiveq`, and the
    // declassified conjunction of BoringSSL three branches (Listing 7).
    (
        "clang",
        "cortex-m3",
        &["-O1", "-O2", "-O3", "-Os", "-Oz"],
        &[
            "bb_ccopy_mask",
            "bb_ccopy_mask4",
            "bb_ccopy_mask64",
            "bb_cmovznz1",
            "bb_cmovznz4",
            "bb_cmovznz4_64",
            "bb_mul_comba2",
            "bb_skip_div",
            "dc_point_add",
            "dc_point_add2",
        ],
    ),
];

fn expected_leaks(cc: &str, cpu: &str, level: &str) -> Vec<&'static str> {
    COMPILER_LEAKS
        .iter()
        .filter(|l| l.0 == cc && l.1 == cpu && l.2.contains(&level))
        .flat_map(|l| l.3.iter().copied())
        .collect()
}

fn compiled(cc: Cc, cpu: &str) {
    if !cc.available(cpu) {
        return;
    }
    let measured = cc.measured();
    let mut bad = Vec::new();
    for &level in cc.levels {
        let obj = cc.compile(cpu, level, "compiled").unwrap();
        let r = verify_obj(&obj, cpu, &[]);
        let leaks = expected_leaks(cc.name, cpu, level);
        let mut found = Vec::new();
        for f in r.funcs.iter().filter(|f| f.constant_time.is_some()) {
            let n = f.name.as_str();
            // (A helper that has no code at this level: nothing of it is compiled code to
            // decide.  Only a helper is ever in no code of its own here.)
            if no_code(f) {
                if !HELPERS.contains(&n) {
                    bad.push(format!("  {} {cpu} {level}: {}", cc.name, show(f)));
                }
                continue;
            }
            if violation(f) {
                found.push(n);
            }
            // Never a mismatch, never undecided: the corpus is correct C, compiled.
            let decided = violation(f) || ct_proved(f);
            // (GCC -Os for ARMv6-M walks `bb_ccopy_mask`'s loop with an end pointer, the
            // same test as the source's only if `n * 4` does not wrap: it was proved assuming
            // no object larger than PTRDIFF_MAX, a limit of GCC's, not C's, no longer assumed.
            // The address space alone does not exclude the wrap: explored to a bound.)
            let gcc_m0_os = cc.name == "gcc" && cpu == "cortex-m0" && level == "-Os";
            let ok = match n {
                "bb_ccopy_mask" if gcc_m0_os && matches!(f.status, Status::Bounded(_)) => true,
                // A branch on a secret in the source.
                "dc_point_add_nd" => violation(f),
                _ if measured => decided && (violation(f) == leaks.contains(&n)),
                _ => decided,
            };
            if !ok {
                bad.push(format!("  {} {cpu} {level}: {}", cc.name, show(f)));
            }
        }
        eprintln!(
            "ct_paper.c {} {cpu} {level}: not constant time: {}",
            cc.name,
            found.join(" ")
        );
        for want in [
            "bb_cmovznz4",
            "bb_ccopy_mask",
            "bb_check_scalar",
            "dc_point_add",
            "dc_verify",
        ] {
            if !r.funcs.iter().any(|f| f.name == want) {
                bad.push(format!("  {} {cpu} {level}: {want} was not verified", cc.name));
            }
        }
        // Every helper is marked, and none ends without a result that has a claim: its
        // own where the level keeps its code, and one that says it has none otherwise.
        for helper in HELPERS {
            if !r.funcs.iter().any(|f| f.name == *helper && f.constant_time.is_some()) {
                bad.push(format!(
                    "  {} {cpu} {level}: {helper} has no result with a claim",
                    cc.name
                ));
            }
        }
    }
    assert!(bad.is_empty(), "unexpected constant-time results:\n{}", bad.join("\n"));
}

#[test]
fn compiled_gcc_cortex_m0() {
    compiled(GCC, "cortex-m0");
}

#[test]
fn compiled_gcc_cortex_m3() {
    compiled(GCC, "cortex-m3");
}

#[test]
fn compiled_clang_cortex_m0() {
    compiled(CLANG, "cortex-m0");
}

#[test]
fn compiled_clang_cortex_m3() {
    compiled(CLANG, "cortex-m3");
}

// ----- helpers not marked -------------------------------------------------------------------------

/// The helpers of the corpus (`HCT`): marked constant time, or not with `BB_UNMARKED_HELPERS`.
const HELPERS: &[&str] = &[
    "create_bitmask",
    "eq_mask",
    "eq_mask64",
    "NOT",
    "GT",
    "CMP",
    "EQ0",
    "NEQ",
    "LT0",
    "EQ",
    "MUX",
    "constant_time_msb_w",
    "constant_time_is_zero_w",
    "ct_is_lt",
    "ct_in_range",
];

/// The helpers not marked, at -O0 (every helper a call) and -Os (some kept out of line): the
/// callers get exactly the verdicts they get with the helpers marked, because each helper the
/// binary calls is checked as constant time for what its callers give it; a helper is never a
/// violation that is not one marked with all its parameters secret.  Without that check
/// (`--no-ct-callees`) the -O0 builds are violations that name the helper.
fn unmarked(cc: Cc, cpu: &str) {
    if !cc.available(cpu) {
        return;
    }
    let mut bad = Vec::new();
    for level in ["-O0", "-Os"] {
        let obj = cc.compile(cpu, level, "unmarked").unwrap();
        let marked = verify_with(&obj, cpu, &[], Marks::Helpers);
        let plain = verify_with(&obj, cpu, &[], Marks::Unmarked);
        let mut checked = Vec::new();
        for f in &plain.funcs {
            let n = f.name.as_str();
            let Some(m) = marked.funcs.iter().find(|g| g.name == f.name) else {
                bad.push(format!("  {} {cpu} {level}: {n} not in the marked run", cc.name));
                continue;
            };
            if HELPERS.contains(&n) {
                let Some(ct) = &f.constant_time else { continue };
                checked.push(n);
                if ct.checked_for.is_empty() {
                    bad.push(format!(
                        "  {} {cpu} {level}: helper checked for no caller: {}",
                        cc.name,
                        show(f)
                    ));
                }
                if violation(f) && !violation(m) {
                    bad.push(format!(
                        "  {} {cpu} {level}: helper a violation only unmarked: {} / marked {}",
                        cc.name,
                        show(f),
                        show(m)
                    ));
                }
                continue;
            }
            if m.constant_time.is_none() {
                continue;
            }
            if violation(f) != violation(m) || ct_proved(f) != ct_proved(m) {
                bad.push(format!(
                    "  {} {cpu} {level}: unmarked {} / marked {}",
                    cc.name,
                    show(f),
                    show(m)
                ));
            }
            // A violation of a caller is the helper's when the helper is one.
            if let Status::CtViolation(why) = &f.status
                && why.starts_with("gives secrets to ")
                && !HELPERS
                    .iter()
                    .any(|h| why.starts_with(&format!("gives secrets to {h},")))
            {
                bad.push(format!("  {} {cpu} {level}: {}", cc.name, show(f)));
            }
        }
        eprintln!(
            "ct_paper.c {} {cpu} {level}, helpers unmarked: checked for their callers: {}",
            cc.name,
            checked.join(" ")
        );
        if level == "-O0" {
            if checked.is_empty() {
                bad.push(format!("  {} {cpu} -O0: no helper checked for its callers", cc.name));
            }
            // The old behaviour: secrets given to a helper that is not marked.
            let strict = verify_with(&obj, cpu, &["bb_cmovznz4"], Marks::Strict);
            let f = func(&strict, "bb_cmovznz4");
            if !(violation(f) && f.status.detail().contains("eq_mask")) {
                bad.push(format!("  {} {cpu} -O0 --no-ct-callees: {}", cc.name, show(f)));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "unexpected results with the helpers unmarked:\n{}",
        bad.join("\n")
    );
}

#[test]
fn unmarked_helpers_gcc_cortex_m0() {
    unmarked(GCC, "cortex-m0");
}

#[test]
fn unmarked_helpers_gcc_cortex_m3() {
    unmarked(GCC, "cortex-m3");
}

#[test]
fn unmarked_helpers_clang_cortex_m0() {
    unmarked(CLANG, "cortex-m0");
}

#[test]
fn unmarked_helpers_clang_cortex_m3() {
    unmarked(CLANG, "cortex-m3");
}
