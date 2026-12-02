//! Binary-to-binary comparison (`cverif --compare old new`): the same source built in two ways
//! must come out equivalent, a changed function must be reported for exactly what it changes,
//! with and without the source.
//!
//! The tests skip themselves when the cross tools are not installed.  Nothing here depends on
//! the shape of the code a particular compiler version emits: without the source the
//! assertions are about what may never happen (a difference reported in an unchanged pure
//! function) and the measured rates are printed, not asserted.

use cverif::bindiff::{Assumptions, Comparison, Options, Verdict, compare};
use cverif::image::Image;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const GCC: &str = "arm-none-eabi-gcc";
const CLANG: &str = "clang";

const CORPUS: &[&str] = &[
    "arith.c",
    "control.c",
    "memory.c",
    "calls.c",
    "cfeatures.c",
    "extcalls.c",
];

fn have(tool: &str) -> bool {
    Command::new(tool)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bindiff");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[derive(Clone, Copy)]
struct Tc {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const GCC_M3: Tc = Tc {
    name: "gcc-m3",
    cc: GCC,
    flags: &["-mthumb", "-mcpu=cortex-m3"],
};
const GCC_M0: Tc = Tc {
    name: "gcc-m0",
    cc: GCC,
    flags: &["-mthumb", "-mcpu=cortex-m0"],
};
const CLANG_M3: Tc = Tc {
    name: "clang-m3",
    cc: CLANG,
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb"],
};
const CLANG_M3_RWPI: Tc = Tc {
    name: "clang-m3-rwpi",
    cc: CLANG,
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb", "-frwpi"],
};
/// The firmware command line of the project's main target, without and with `-fropi`.
const CLANG_M0P: Tc = Tc {
    name: "clang-m0plus",
    cc: CLANG,
    flags: &[
        "-fomit-frame-pointer",
        "-momit-leaf-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mno-unaligned-access",
        "--target=armv6m-none-eabi",
        "-fno-jump-tables",
    ],
};
const CLANG_M0P_ROPI: Tc = Tc {
    name: "clang-m0plus-ropi",
    cc: CLANG,
    flags: &[
        "-fomit-frame-pointer",
        "-momit-leaf-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mno-unaligned-access",
        "--target=armv6m-none-eabi",
        "-fropi",
        "-fno-jump-tables",
    ],
};

/// Builds for floating-point units (see tests/float.rs for why `-ffp-contract=off`).
const GCC_M4F: Tc = Tc {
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
const GCC_M4F_SOFTFP: Tc = Tc {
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
const GCC_M7: Tc = Tc {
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
const CLANG_M33: Tc = Tc {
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

impl Tc {
    fn try_build(&self, src: &Path, level: &str, extra: &[&str]) -> Result<PathBuf, String> {
        let stem = src.file_stem().unwrap().to_string_lossy();
        let tag: String = extra
            .iter()
            .flat_map(|e| e.chars())
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let obj = tmp(&format!("{stem}-{}{level}{tag}.o", self.name));
        // Tests run in parallel and may build the same object: write it under a unique name
        // and rename, so that nobody reads a half-written file.
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let part = obj.with_extension(format!("{}-{n}.part.o", std::process::id()));
        let out = Command::new(self.cc)
            .args(self.flags)
            .args(["-ffreestanding", "-c", level, "-I"])
            .arg(corpus("include"))
            .args(extra)
            .arg(src)
            .arg("-o")
            .arg(&part)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            std::fs::rename(&part, &obj).map_err(|e| e.to_string())?;
            Ok(obj)
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    fn build(&self, src: &Path, level: &str, extra: &[&str]) -> PathBuf {
        self.try_build(src, level, extra)
            .unwrap_or_else(|e| panic!("{} failed: {e}", self.cc))
    }

    /// Is the compiler installed and able to generate code for this target?
    fn available(&self) -> bool {
        let ok = self.try_build(&corpus("arith.c"), "-Os", &["-DCVERIF_PROBE"]).is_ok();
        if !ok {
            eprintln!("skipping: {} cannot build for {}", self.cc, self.name);
        }
        ok
    }
}

fn load(path: &Path) -> Image {
    let bytes = std::fs::read(path).unwrap();
    cverif::inputs::load(&bytes, 0, &[], &[], None).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Verification is capped: two worker threads and a deterministic work budget.
fn options(assume: Assumptions) -> Options {
    Options {
        verify: cverif::verify::Options {
            jobs: 2,
            work_limit: 30_000,
            time_limit: Duration::from_secs(900),
            ..Default::default()
        },
        assume,
        explain: false,
    }
}

fn run_images(a: Image, b: Image, src: Option<Vec<PathBuf>>, assume: Assumptions) -> Comparison {
    // Term construction recurses deeply; use a generous stack like the CLI does.
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let opts = options(assume);
            let progs = src.map(|files| {
                let parse = |image: &Image| {
                    let copts = cverif::c::Options {
                        include_dirs: vec![corpus("include")],
                        short_enums: image.short_enums,
                        ..Default::default()
                    };
                    cverif::c::parse_files(&files, &copts).expect("parse C")
                };
                (parse(&a), parse(&b))
            });
            compare(&a, &b, progs.as_ref().map(|p| (&p.0, &p.1)), &opts)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn run(a: &Path, b: &Path, src: Option<&Path>) -> Comparison {
    run_images(
        load(a),
        load(b),
        src.map(|s| vec![s.to_path_buf()]),
        Assumptions::default(),
    )
}

fn describe(c: &Comparison) -> String {
    let mut s = String::new();
    for f in &c.funcs {
        s.push_str(&format!("  {:<12} {} {}\n", f.label(), f.name, f.detail()));
    }
    for (n, what) in &c.data {
        s.push_str(&format!("  DATA {n}: {what}\n"));
    }
    s
}

fn flagged(c: &Comparison) -> Vec<&str> {
    c.funcs
        .iter()
        .filter(|f| matches!(f.verdict, Verdict::Different(_) | Verdict::MayDiffer(_)))
        .map(|f| f.name.as_str())
        .collect()
}

fn paired(c: &Comparison) -> usize {
    c.funcs
        .iter()
        .filter(|f| !matches!(f.verdict, Verdict::Added | Verdict::Removed))
        .count()
}

fn equivalent(c: &Comparison) -> usize {
    c.funcs.iter().filter(|f| f.is_equivalent()).count()
}

/// A compiler configuration and an optimisation level.
type Build = (Tc, &'static str);

/// One line of the result tables printed by the tests.
fn row(what: &str, c: &Comparison) -> String {
    let n = |l: &str| c.count(l);
    format!(
        "{what:<44} {:>3} equivalent {:>3} may-differ {:>3} different {:>3} bounded {:>3} inconclusive {:>3} unsupported  ({} paired)",
        equivalent(c),
        n("MAY-DIFFER"),
        n("DIFFERENT"),
        n("BOUNDED"),
        n("INCONCLUSIVE"),
        n("UNSUPPORTED"),
        paired(c)
    )
}

/// With the source, two builds of it never differ: every function is equivalent, or a limit
/// was hit, and most are equivalent.
fn expect_same_with_source(a: (Tc, &str), b: (Tc, &str), files: &[&str]) {
    if !a.0.available() || !b.0.available() {
        return;
    }
    for file in files {
        let src = corpus(file);
        let c = run(&a.0.build(&src, a.1, &[]), &b.0.build(&src, b.1, &[]), Some(&src));
        let what = format!("{file} {}{} / {}{}", a.0.name, a.1, b.0.name, b.1);
        eprintln!("{}", row(&format!("{what} +source"), &c));
        assert!(flagged(&c).is_empty(), "{what}: false difference\n{}", describe(&c));
        assert!(c.data.is_empty(), "{what}\n{}", describe(&c));
        assert!(!c.differs() && !c.may_differ(), "{what}");
        assert!(
            equivalent(&c) * 5 >= paired(&c) * 4 && paired(&c) > 0,
            "{what}: too little proved\n{}",
            describe(&c)
        );
    }
}

#[test]
fn levels_with_source() {
    expect_same_with_source((GCC_M3, "-O0"), (GCC_M3, "-O2"), CORPUS);
    expect_same_with_source((GCC_M3, "-Os"), (GCC_M3, "-O3"), CORPUS);
}

#[test]
fn compilers_and_cpus_with_source() {
    expect_same_with_source((GCC_M3, "-Os"), (CLANG_M3, "-Os"), CORPUS);
    expect_same_with_source((GCC_M0, "-O2"), (GCC_M3, "-O2"), CORPUS);
}

#[test]
fn position_independence_with_source() {
    expect_same_with_source((CLANG_M0P, "-Os"), (CLANG_M0P_ROPI, "-Os"), CORPUS);
    expect_same_with_source((CLANG_M3, "-Os"), (CLANG_M3_RWPI, "-Os"), CORPUS);
}

/// Without the source: what is proved is printed (the README quotes these tables), and the
/// pure functions of arith.c, which can differ in nothing but r0, are never DIFFERENT.
#[test]
fn source_free_rates() {
    let pairs: &[(Build, Build)] = &[
        ((GCC_M3, "-O0"), (GCC_M3, "-O2")),
        ((GCC_M3, "-Os"), (GCC_M3, "-O3")),
        ((GCC_M3, "-Os"), (CLANG_M3, "-Os")),
        ((GCC_M0, "-O2"), (GCC_M3, "-O2")),
        ((CLANG_M0P, "-Os"), (CLANG_M0P_ROPI, "-Os")),
        ((CLANG_M3, "-Os"), (CLANG_M3_RWPI, "-Os")),
    ];
    for (a, b) in pairs {
        if !a.0.available() || !b.0.available() {
            continue;
        }
        for file in CORPUS {
            let src = corpus(file);
            let (oa, ob) = (a.0.build(&src, a.1, &[]), b.0.build(&src, b.1, &[]));
            let what = format!("{file} {}{} / {}{}", a.0.name, a.1, b.0.name, b.1);
            let c = run(&oa, &ob, None);
            eprintln!("{}", row(&what, &c));
            assert!(paired(&c) > 0, "{what}: nothing compared");
            if *file == "arith.c" {
                assert_eq!(c.count("DIFFERENT"), 0, "{what}\n{}", describe(&c));
                assert!(equivalent(&c) * 2 >= paired(&c), "{what}\n{}", describe(&c));
            }
            // With the registers that may be dead assumed dead.
            let lenient = Assumptions {
                ext_arity: true,
                void_r0: true,
                ..Default::default()
            };
            let c = run_images(load(&oa), load(&ob), None, lenient);
            eprintln!("{}", row(&format!("{what} +assume"), &c));
        }
    }
}

// ----- data layout, patches ----------------------------------------------------------------

fn patch_src() -> PathBuf {
    corpus("bindiff/patch.c")
}

/// The same program with its data at other addresses: everything is equivalent, without
/// the source.
#[test]
fn data_layout() {
    for tc in [GCC_M0, GCC_M3, CLANG_M3] {
        if !tc.available() {
            continue;
        }
        let src = patch_src();
        let c = run(
            &tc.build(&src, "-Os", &[]),
            &tc.build(&src, "-Os", &["-DREORDER"]),
            None,
        );
        let what = format!("reordered data, {}", tc.name);
        assert!(paired(&c) >= 14, "{what}\n{}", describe(&c));
        assert!(c.funcs.iter().all(|f| f.is_equivalent()), "{what}\n{}", describe(&c));
        assert!(c.data.is_empty(), "{what}\n{}", describe(&c));
        assert_eq!(c.data_added, ["g_pad"], "{what}");
        assert!(!c.differs() && !c.may_differ(), "{what}");
    }
}

/// A patch: the changed function and the function that inlines the change are DIFFERENT,
/// the caller is equivalent modulo its callee, the rest is untouched.
#[test]
fn patched_function() {
    for tc in [GCC_M0, GCC_M3, CLANG_M3] {
        if !tc.available() {
            continue;
        }
        let src = patch_src();
        let c = run(&tc.build(&src, "-Os", &[]), &tc.build(&src, "-Os", &["-DPATCH"]), None);
        let what = format!("patch, {}", tc.name);
        let verdict = |n: &str| {
            &c.func(n)
                .unwrap_or_else(|| panic!("{what}: no {n}\n{}", describe(&c)))
                .verdict
        };
        assert!(
            matches!(verdict("clampv"), Verdict::Different(_)),
            "{what}\n{}",
            describe(&c)
        );
        assert!(
            matches!(verdict("store_limited"), Verdict::Different(_)),
            "{what}\n{}",
            describe(&c)
        );
        assert_eq!(flagged(&c), ["clampv", "store_limited"], "{what}\n{}", describe(&c));
        let caller = c.func("add_clamped").unwrap();
        assert!(
            caller.is_equivalent() && caller.modulo.iter().any(|m| m.0 == "clampv" && m.1 == "DIFFERENT"),
            "{what}\n{}",
            describe(&c)
        );
        assert_eq!(*verdict("added_fn"), Verdict::Added, "{what}");
        assert_eq!(*verdict("removed_fn"), Verdict::Removed, "{what}");
        for f in &c.funcs {
            let touched = ["clampv", "store_limited", "added_fn", "removed_fn"].contains(&f.name.as_str());
            assert!(touched || f.is_equivalent(), "{what}: {}\n{}", f.name, describe(&c));
        }
        assert!(c.data.is_empty(), "{what}\n{}", describe(&c));
        assert!(c.differs(), "{what}");
    }
}

/// One immediate flipped in the object file: different exactly there.
#[test]
fn binary_patch() {
    let tc = GCC_M0;
    if !tc.available() {
        return;
    }
    let obj = tc.build(&patch_src(), "-Os", &[]);
    let image = load(&obj);
    let key = image.func("key").expect("key");
    let code = image.read(key.addr, key.size).unwrap().to_vec();
    let Some(imm) = code.iter().position(|&b| b == 0x5a) else {
        eprintln!("skipping: no 0x5a immediate in key()");
        return;
    };
    let mut bytes = std::fs::read(&obj).unwrap();
    let at: Vec<usize> = (0..bytes.len() - code.len())
        .filter(|&i| bytes[i..i + code.len()] == code[..])
        .collect();
    assert_eq!(at.len(), 1, "the code of key() occurs once in the file");
    bytes[at[0] + imm] = 0x5b;
    let patched = tmp("patch-flipped.o");
    std::fs::write(&patched, bytes).unwrap();
    let c = run(&obj, &patched, None);
    assert!(
        matches!(c.func("key").unwrap().verdict, Verdict::Different(_)),
        "{}",
        describe(&c)
    );
    assert_eq!(flagged(&c), ["key"], "{}", describe(&c));
    let user = c.func("use_key").unwrap();
    assert!(
        user.label() == "IDENTICAL" && user.modulo.iter().any(|m| m.0 == "key"),
        "{}",
        describe(&c)
    );
    for f in &c.funcs {
        assert!(f.name == "key" || f.label() == "IDENTICAL", "{}", describe(&c));
    }
    // With the source both sides are checked against it: the flipped one does not match.
    let c = run(&obj, &patched, Some(&patch_src()));
    assert!(
        matches!(c.func("key").unwrap().verdict, Verdict::Different(_)),
        "{}",
        describe(&c)
    );
    assert_eq!(flagged(&c), ["key"], "{}", describe(&c));
}

// ----- mutants ------------------------------------------------------------------------------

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
const LOOP_MUTANTS: &[(u32, &str)] = &[
    (1, "ml_sum_bytes"),
    (2, "ml_sum_n"),
    (3, "ml_xor_ints"),
    (4, "ml_split"),
    (5, "ml_fill"),
    (6, "ml_gcd"),
    (7, "ml_find"),
    (8, "ml_call_each"),
    (9, "ml_send"),
    (10, "ml_strlen"),
    (11, "ml_copy"),
    (12, "ml_digits"),
];
const FLOAT_MUTANTS: &[(u32, &str)] = &[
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

const ARITH_MUTANTS: &[(u32, &str)] = &[
    (1, "a_div10"),
    (2, "a_div7"),
    (3, "a_sdiv8"),
    (4, "a_sdiv10"),
    (5, "a_add64"),
    (6, "a_sub"),
    (7, "a_below"),
    (8, "a_divisible3"),
    (9, "a_mulhi"),
    (10, "a_rotl5"),
    (11, "a_lt64"),
    (12, "a_clamp"),
    (13, "a_smod7"),
    (14, "a_ptrdiff"),
    (15, "a_clz"),
    (16, "a_mul100"),
];

/// Every `-DMUTANT=n` build against the unmutated one, without the source: nothing but the
/// mutated function is reported, and that function is never called equivalent (it is
/// DIFFERENT or MAY-DIFFER; a limit or an unsupported construct is counted and printed).
/// A mutant that only changes initialised data is a data difference.
fn expect_mutants_found(file: &str, level: &str, mutants: &[(u32, &str)]) {
    expect_mutants_found_with(GCC_M3, file, level, mutants);
}

fn expect_mutants_found_with(tc: Tc, file: &str, level: &str, mutants: &[(u32, &str)]) {
    if !tc.available() {
        return;
    }
    let src = corpus(file);
    let base = tc.build(&src, level, &[]);
    let (mut hard, mut weak, mut data, mut other) = (0, 0, 0, 0);
    for &(n, func) in mutants {
        // A changed high word of a 64-bit result is a difference: nothing is assumed about r1.
        let strict = Assumptions {
            ret32: false,
            ..Default::default()
        };
        let mutant = tc.build(&src, level, &[&format!("-DMUTANT={n}")]);
        let c = run_images(load(&base), load(&mutant), None, strict);
        let what = format!("{file} {level} mutant {n} ({func})");
        let f = c.func(func).unwrap_or_else(|| panic!("{what}: no such function"));
        assert!(
            flagged(&c).iter().all(|&g| g == func),
            "{what}: reported elsewhere\n{}",
            describe(&c)
        );
        assert!(
            !f.is_equivalent() || !c.data.is_empty(),
            "{what}: not noticed\n{}",
            describe(&c)
        );
        match &f.verdict {
            Verdict::Different(_) => hard += 1,
            Verdict::MayDiffer(_) => weak += 1,
            _ if !c.data.is_empty() => data += 1,
            _ => other += 1,
        }
    }
    eprintln!(
        "{file} {level}: {} mutants: {hard} DIFFERENT, {weak} MAY-DIFFER, {data} data only, {other} not decided",
        mutants.len()
    );
    // Most are decided: a mutant is rarely beyond what machine code alone shows.
    assert!((hard + weak + data) * 2 > mutants.len(), "{file}: too few decided");
}

/// The same with the source: the mutated build does not match it, so the function is
/// DIFFERENT (or its data is), and nothing else is.
fn expect_mutants_different(file: &str, level: &str, mutants: &[(u32, &str)]) {
    expect_mutants_different_with(GCC_M3, file, level, mutants);
}

fn expect_mutants_different_with(tc: Tc, file: &str, level: &str, mutants: &[(u32, &str)]) {
    if !tc.available() {
        return;
    }
    let src = corpus(file);
    let base = tc.build(&src, level, &[]);
    for &(n, func) in mutants {
        let c = run(&base, &tc.build(&src, level, &[&format!("-DMUTANT={n}")]), Some(&src));
        let what = format!("{file} {level} mutant {n} ({func}) +source");
        let f = c.func(func).unwrap_or_else(|| panic!("{what}: no such function"));
        assert!(
            matches!(f.verdict, Verdict::Different(_)) || !c.data.is_empty(),
            "{what}: not reported\n{}",
            describe(&c)
        );
        assert!(
            flagged(&c).iter().all(|&g| g == func),
            "{what}: reported elsewhere\n{}",
            describe(&c)
        );
        assert!(c.differs(), "{what}");
    }
}

#[test]
fn mutants_without_source() {
    expect_mutants_found("mutants.c", "-O2", MUTANTS);
    expect_mutants_found("mutants.c", "-Os", MUTANTS);
    expect_mutants_found("mutants_x.c", "-Os", CALL_MUTANTS);
    expect_mutants_found("mutants_c.c", "-Os", CFEATURE_MUTANTS);
}

#[test]
fn loop_float_and_arithmetic_mutants_without_source() {
    expect_mutants_found("mutants_l.c", "-Os", LOOP_MUTANTS);
    expect_mutants_found("mutants_f.c", "-Os", FLOAT_MUTANTS);
    expect_mutants_found("mutants_a.c", "-Os", ARITH_MUTANTS);
}

#[test]
fn mutants_with_source() {
    expect_mutants_different("mutants.c", "-Os", MUTANTS);
    expect_mutants_different("mutants_x.c", "-Os", CALL_MUTANTS);
    expect_mutants_different("mutants_c.c", "-Os", CFEATURE_MUTANTS);
    expect_mutants_different("mutants_a.c", "-Os", ARITH_MUTANTS);
    expect_mutants_different("mutants_f.c", "-Os", FLOAT_MUTANTS);
}

// ----- floating-point units ----------------------------------------------------------------

/// Software floating point against the floating-point units, the hard-float against the
/// soft-float calling convention, one unit against another: with the source, the same.
#[test]
fn hard_float_with_source() {
    let files = &["float.c", "hardfp.c"];
    expect_same_with_source((GCC_M3, "-O2"), (GCC_M4F, "-O2"), files);
    expect_same_with_source((GCC_M4F_SOFTFP, "-Os"), (GCC_M4F, "-Os"), files);
    expect_same_with_source((GCC_M4F, "-O0"), (GCC_M7, "-O3"), files);
    expect_same_with_source((CLANG_M33, "-Oz"), (GCC_M7, "-O2"), files);
}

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

/// Changed floating-point code compared as machine code (floating-point registers are state
/// like the core registers) and with the source.
#[test]
fn hard_float_mutants() {
    expect_mutants_found_with(GCC_M4F, "mutants_hf.c", "-O2", HF_MUTANTS);
    expect_mutants_found_with(GCC_M7, "mutants_hf.c", "-Os", HF_MUTANTS);
    expect_mutants_different_with(GCC_M7, "mutants_hf.c", "-O2", HF_MUTANTS);
    expect_mutants_different_with(CLANG_M33, "mutants_hf.c", "-Os", HF_MUTANTS);
}

/// Builds that hold different NaNs (one applied `x * 1 = x` where the other multiplied):
/// without the source at most MAY-DIFFER, never DIFFERENT; with it, equivalent.
#[test]
fn nan_only_differences() {
    for t in [GCC_M4F, GCC_M3] {
        if !t.available() {
            continue;
        }
        let src = corpus("nan.c");
        let c = run(&t.build(&src, "-O0", &[]), &t.build(&src, "-O2", &[]), None);
        assert!(
            !c.differs(),
            "{}: a NaN-only difference called DIFFERENT\n{}",
            t.name,
            describe(&c)
        );
        let f = c.func("mul_known_one").expect("paired");
        assert!(
            matches!(&f.verdict, Verdict::MayDiffer(why) if why.contains("NaN")),
            "{}: {:?}",
            t.name,
            f.verdict
        );
    }
    expect_same_with_source((GCC_M4F, "-O0"), (GCC_M4F, "-O2"), &["nan.c"]);
    expect_same_with_source((GCC_M3, "-O0"), (GCC_M3, "-O2"), &["nan.c"]);
}

// ----- linked firmware ---------------------------------------------------------------------

const UNITS: &[&str] = &["app", "crc", "ring", "startup", "uart", "strings"];

fn fw() -> PathBuf {
    corpus("link/fw")
}

/// Build the firmware project of tests/link.rs; returns the directory with fw.elf, fw.bin
/// and fw.nm.
fn build_fw(tag: &str, extra: &[&str]) -> PathBuf {
    let dir = tmp(&format!("fw-{tag}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let run = |cmd: &mut Command| {
        let out = cmd.output().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
        assert!(
            out.status.success(),
            "{cmd:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    let mut objs = Vec::new();
    for u in UNITS {
        let obj = dir.join(format!("{u}.o"));
        run(Command::new(GCC)
            .args(["-mcpu=cortex-m3", "-mthumb", "-ffreestanding"])
            .args(["-ffunction-sections", "-fdata-sections", "-c", "-Os"])
            .args(extra)
            .arg(fw().join(format!("{u}.c")))
            .arg("-o")
            .arg(&obj));
        objs.push(obj);
    }
    let elf = dir.join("fw.elf");
    run(Command::new(GCC)
        .args(["-mthumb", "-mcpu=cortex-m3", "-nostdlib", "-Wl,--gc-sections", "-T"])
        .arg(fw().join("fw.ld"))
        .args(&objs)
        .arg("-o")
        .arg(&elf)
        .arg("-lgcc"));
    run(Command::new("arm-none-eabi-objcopy")
        .args(["-O", "binary"])
        .arg(&elf)
        .arg(dir.join("fw.bin")));
    let nm = run(Command::new("arm-none-eabi-nm").arg("-S").arg(&elf));
    std::fs::write(dir.join("fw.nm"), nm).unwrap();
    dir
}

/// A linked image against a patched one: a changed function (its callers read the result),
/// a changed vector entry, changed initialised data, a changed string, a changed table.
#[test]
fn linked_firmware() {
    if !have(GCC) || !have("arm-none-eabi-objcopy") || !have("arm-none-eabi-nm") {
        eprintln!("skipping: no GNU cross toolchain");
        return;
    }
    let base = build_fw("base", &[]);
    let elf = |d: &Path| d.join("fw.elf");
    // The image against itself.
    let c = run(&elf(&base), &elf(&base), None);
    assert!(paired(&c) >= 15, "{}", describe(&c));
    assert!(flagged(&c).is_empty() && c.data.is_empty(), "{}", describe(&c));
    assert!(
        c.funcs.iter().all(|f| f.same_code),
        "identical images have identical code\n{}",
        describe(&c)
    );
    assert!(equivalent(&c) * 3 >= paired(&c) * 2, "{}", describe(&c));
    // (mutant, functions that may be reported, object that differs)
    let cases: &[(u32, &[&str], &str)] = &[
        (1, &["crc8_byte"], ""),
        (2, &[], "g_vectors"),
        (3, &[], "g_level"),
        (4, &["str_ready", "str_entry"], ""),
        (5, &["str_entry"], "entries"),
    ];
    for &(n, funcs, object) in cases {
        let dir = build_fw(&format!("m{n}"), &[&format!("-DMUTANT={n}")]);
        let c = run(&elf(&base), &elf(&dir), None);
        let what = format!("firmware mutant {n}");
        let got = flagged(&c);
        assert!(got.iter().all(|g| funcs.contains(g)), "{what}\n{}", describe(&c));
        assert_eq!(got.is_empty(), funcs.is_empty(), "{what}\n{}", describe(&c));
        if object.is_empty() {
            assert!(c.data.is_empty(), "{what}\n{}", describe(&c));
        } else {
            assert!(
                !c.data.is_empty() && c.data.iter().all(|d| d.0.starts_with(object)),
                "{what}\n{}",
                describe(&c)
            );
        }
        assert!(c.differs() || c.may_differ(), "{what}");
        if n == 1 {
            // main() uses the result: the change is a difference, not a maybe.
            assert!(
                matches!(c.func("crc8_byte").unwrap().verdict, Verdict::Different(_)),
                "{what}\n{}",
                describe(&c)
            );
            // The same from raw binaries, each with its own symbol table and load address.
            // A raw binary records no core: each side gets its own `--old-cpu` / `--new-cpu`.
            let raw = |d: &Path, cpu: &str| {
                let nm = std::fs::read_to_string(d.join("fw.nm")).unwrap();
                let mut img =
                    cverif::inputs::load(&std::fs::read(d.join("fw.bin")).unwrap(), 0x0800_0000, &[], &[nm], None)
                        .expect("raw image");
                img.profile = cverif::thumb::arch::Profile::from_cpu(cpu).unwrap();
                img
            };
            let r = run_images(
                raw(&base, "cortex-m3"),
                raw(&dir, "cortex-m3"),
                None,
                Assumptions::default(),
            );
            assert_eq!(flagged(&r), ["crc8_byte"], "{what} (raw)\n{}", describe(&r));
            // The same Cortex-M3 code on a Cortex-M0 faults wherever it uses Thumb-2.
            let r = run_images(
                raw(&base, "cortex-m3"),
                raw(&base, "cortex-m0"),
                None,
                Assumptions::default(),
            );
            assert!(r.differs(), "{what} (raw, new image on an M0)\n{}", describe(&r));
            assert!(r.data.is_empty(), "{what} (raw)\n{}", describe(&r));
        }
    }
}

// ----- command line -------------------------------------------------------------------------

#[test]
fn command_line() {
    let tc = GCC_M0;
    if !tc.available() {
        return;
    }
    let src = patch_src();
    let (old, new, moved) = (
        tc.build(&src, "-Os", &[]),
        tc.build(&src, "-Os", &["-DPATCH"]),
        tc.build(&src, "-Os", &["-DREORDER"]),
    );
    let cverif = |args: &[&str], a: &Path, b: &Path| {
        Command::new(env!("CARGO_BIN_EXE_cverif"))
            .args(["--compare", "-j", "2", "--work-limit", "30000"])
            .args(args)
            .arg(a)
            .arg(b)
            .output()
            .expect("run cverif")
    };
    let json = tmp("compare.json");
    let out = cverif(&["--json", json.to_str().unwrap()], &old, &new);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("DIFFERENT    clampv"), "{text}");
    assert!(text.contains("assumptions:") && text.contains("sp-aligned"), "{text}");
    let doc = std::fs::read_to_string(&json).unwrap();
    assert!(
        doc.contains("\"type\": \"compare\"") && doc.contains("\"different\": true"),
        "{doc}"
    );
    assert!(
        doc.contains("{\"name\": \"clampv\", \"status\": \"DIFFERENT\""),
        "{doc}"
    );
    // --explain: the two values as expressions and the code of both versions.
    let out = cverif(&["--explain"], &old, &new);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("old code:") && text.contains("new code:"), "{text}");
    assert!(text.contains("cmp r0, #99") && text.contains("cmp r0, #100"), "{text}");
    let out = cverif(&[], &old, &moved);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(String::from_utf8_lossy(&out.stdout).contains("verdict:         EQUIVALENT"));
    let out = cverif(&["--assume", "nonsense"], &old, &moved);
    assert_eq!(out.status.code(), Some(2));
    // Three-way: the source is the remaining argument; -D selects what the source says.
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .args(["--compare", "-j", "2", "--work-limit", "30000"])
        .arg(&old)
        .arg(&moved)
        .arg(&src)
        .output()
        .expect("run cverif");
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("three-way"), "{text}");
}

/// `--assume no-snan` in --compare mode applies to both images: clang's VMAXNM clamp is no
/// difference against gcc's comparison under it, and is one (clang's image does not match the
/// source) without it.
#[test]
fn signalling_nan_assumption_with_source() {
    if !CLANG_M33.available() || !GCC_M7.available() {
        return;
    }
    let src = corpus("snan.c");
    let (a, b) = (CLANG_M33.build(&src, "-O2", &[]), GCC_M7.build(&src, "-O2", &[]));
    let exact = run_images(load(&a), load(&b), Some(vec![src.clone()]), Assumptions::default());
    let f = exact.func("clamp0").expect("paired");
    assert!(matches!(f.verdict, Verdict::Different(_)), "{:?}", f.verdict);
    let relaxed = Assumptions {
        no_snan: true,
        ..Default::default()
    };
    let c = run_images(load(&a), load(&b), Some(vec![src]), relaxed);
    assert!(!c.differs() && !c.may_differ(), "{}", describe(&c));
    assert!(c.func("clamp0").is_some_and(|f| f.is_equivalent()));
}
