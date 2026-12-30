//! Binary-to-binary comparison (`cverif --compare old new`): the same source built in two ways
//! must come out equivalent, a changed function must be reported for exactly what it changes,
//! with and without the source.
//!
//! The tests skip themselves when the cross tools are not installed.  Nothing here depends on
//! the shape of the code a particular compiler version emits: without the source the
//! assertions are about what may never happen (a difference reported in an unchanged pure
//! function) and the measured rates are printed, not asserted.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::bindiff::{Assumptions, Comparison, Options, Route, Verdict, compare, compare_replayed};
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
        let out = cc_cache::output(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-ffreestanding", "-c", level, "-I"])
                .arg(corpus("include"))
                .args(extra)
                .arg(src)
                .arg("-o")
                .arg(&part),
        )
        .map_err(|e| e.to_string())?;
        if out.status.success() {
            // With the library routines it calls, as a firmware has them (see
            // `support/minilib.rs`).
            let linked = part.with_extension("linked.o");
            minilib::link(self.cc, self.flags, &part, &linked)?;
            let _ = std::fs::remove_file(&part);
            std::fs::rename(&linked, &obj).map_err(|e| e.to_string())?;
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
        toolchain::available(self.cc, self.flags, self.name)
    }
}

fn load(path: &Path) -> Image {
    let bytes = std::fs::read(path).unwrap();
    cverif::inputs::load(&bytes, 0, &[], &[], None).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Verification is capped: two worker threads and a deterministic work budget.
fn options(assume: Assumptions) -> Options {
    {
        let mut built = Options::default();
        built.verify = {
            let mut built = cverif::verify::Options::default();
            built.jobs = 2;
            built.work_limit = 30_000;
            built.time_limit = Duration::from_secs(900);
            built
        };
        built.assume = assume;
        built.explain = false;
        built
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
                    let copts = {
                        let mut built = cverif::c::Options::for_image(image);
                        built.include_dirs = vec![corpus("include")];
                        built.short_enums = image.short_enums;
                        built
                    };
                    cverif::c::parse_files(&files, &copts).expect("parse C")
                };
                (parse(&a), parse(&b))
            });
            let c = compare_replayed(&a, &b, progs.as_ref().map(|p| (&p.0, &p.1)), &opts);
            replays_hold(&c);
            c
        })
        .unwrap()
        .join()
        .unwrap()
}

/// Does a replay's account name calls of soft-float routines (whose results the replay does
/// not compute)?
fn soft_float_calls(how: &str) -> bool {
    let Some(calls) = how.split("make the call(s) [").nth(1).and_then(|r| r.split(']').next()) else {
        return false;
    };
    calls.split(", ").any(|c| {
        let c = c.trim_matches('"');
        [
            "__aeabi_f",
            "__aeabi_d",
            "__aeabi_i2",
            "__aeabi_ui2",
            "__aeabi_l2",
            "__aeabi_ul2",
        ]
        .iter()
        .any(|p| c.starts_with(p))
            || [
                "sf3", "df3", "sf2", "df2", "sisf", "sidf", "disf", "didf", "sfsi", "dfsi", "sfdi", "dfdi",
            ]
            .iter()
            .any(|p| c.ends_with(p))
    })
}

/// Every counterexample that was run on the two functions (by an interpreter that shares
/// nothing with the comparison) shows the difference the verdict states.
fn replays_hold(c: &Comparison) {
    use cverif::bindiff::replay::Replay;
    for f in &c.funcs {
        // (Nothing in the corpus is different in a way that execution does not show.)
        assert!(
            !matches!(f.verdict, Verdict::Different(_)) || f.replay.is_some(),
            "{}: DIFFERENT without a counterexample that was run",
            f.name
        );
        match &f.replay {
            // (A difference in what a soft-float routine returns, which the replay does not
            // run: with the routine unproved, the comparison with the source no longer
            // decides the function, and the machine code is compared with the calls taken as
            // the operations.)
            Some(Replay::NotReproduced(how)) if soft_float_calls(how) => {
                eprintln!("{}: counterexample in a soft-float result, not run: {how}", f.name)
            }
            Some(Replay::NotReproduced(how)) => panic!(
                "{}: {}: running both functions on the counterexample shows no difference: {how}",
                f.name,
                f.detail()
            ),
            Some(Replay::NotModelled(how)) => eprintln!("{}: counterexample not run: {how}", f.name),
            _ => {}
        }
    }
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
    expect_same_with_source_as(a, b, files, true)
}

/// `expect_same_with_source`, with most functions required equivalent only if `most`.
fn expect_same_with_source_as(a: (Tc, &str), b: (Tc, &str), files: &[&str], most: bool) {
    if !a.0.available() || !b.0.available() {
        return;
    }
    for file in files {
        let src = corpus(file);
        let c = run(&a.0.build(&src, a.1, &[]), &b.0.build(&src, b.1, &[]), Some(&src));
        let what = format!("{file} {}{} / {}{}", a.0.name, a.1, b.0.name, b.1);
        eprintln!("{}", row(&format!("{what} +source"), &c));
        // (GCC and clang give `uint32_t` and the like different types (`long unsigned int`
        // and `unsigned int`), which each image's records say: the source of a function that
        // names them reads differently for each build.  Such a function, proved against its
        // own reading in both images, is compared as machine code only, where a dead register
        // may differ: MAY-DIFFER, never DIFFERENT.)
        let typed_apart = |f: &&cverif::bindiff::FuncDiff| {
            a.0.cc != b.0.cc
                && matches!(f.verdict, Verdict::MayDiffer(_))
                && f.detail().ends_with(
                    "[CHANGED IN SOURCE; against its own source the old image is PROVED, the new image is PROVED]",
                )
        };
        let false_diff: Vec<&str> = (c.funcs.iter())
            .filter(|f| matches!(f.verdict, Verdict::Different(_) | Verdict::MayDiffer(_)))
            .filter(|f| !typed_apart(f))
            .map(|f| f.name.as_str())
            .collect();
        assert!(false_diff.is_empty(), "{what}: false difference\n{}", describe(&c));
        assert!(c.data.is_empty(), "{what}\n{}", describe(&c));
        assert!(!c.differs(), "{what}");
        assert!(
            (!most || equivalent(&c) * 5 >= paired(&c) * 4) && paired(&c) > 0,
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

/// Without the source: what is proved is printed (`docs/compare.md` quotes these tables), and the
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
            let lenient = {
                let mut built = Assumptions::default();
                built.ext_arity = true;
                built.void_r0 = true;
                built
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
        let strict = {
            let mut built = Assumptions::default();
            built.ret32 = false;
            built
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
        // (Or, on a core without a floating-point unit, where the old build's match with the
        // source rests on a soft-float routine nothing proves: the source no longer decides
        // the pair, and the mutated build is shown to differ from the source without the pair
        // being claimed different.)
        let soft = file == "mutants_f.c" && f.detail().contains("differs from the source");
        assert!(
            matches!(f.verdict, Verdict::Different(_)) || !c.data.is_empty() || soft,
            "{what}: not reported\n{}",
            describe(&c)
        );
        assert!(
            flagged(&c).iter().all(|&g| g == func),
            "{what}: reported elsewhere\n{}",
            describe(&c)
        );
        assert!(c.differs() || soft, "{what}");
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
    // (Where one side computes in software, through routines nothing proves, the source does
    // not decide those functions: no difference may be claimed, but few are equivalent.)
    expect_same_with_source_as((GCC_M3, "-O2"), (GCC_M4F, "-O2"), files, false);
    expect_same_with_source_as((GCC_M4F_SOFTFP, "-Os"), (GCC_M4F, "-Os"), files, false);
    expect_same_with_source_as((GCC_M4F, "-O0"), (GCC_M7, "-O3"), files, false);
    expect_same_with_source_as((CLANG_M33, "-Oz"), (GCC_M7, "-O2"), files, false);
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
    // (clang's code for a Cortex-M33 with a single-precision unit calls libgcc's routines for
    // the doubles, which nothing verifies against what their names say: a changed function is
    // not shown to differ from the source, only not to be the other's equal.)
    expect_mutants_not_equivalent_with(CLANG_M33, "mutants_hf.c", "-Os", HF_MUTANTS);
}

fn expect_mutants_not_equivalent_with(tc: Tc, file: &str, level: &str, mutants: &[(u32, &str)]) {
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
            !matches!(f.verdict, Verdict::Equivalent) || !c.data.is_empty(),
            "{what}: taken for equivalent\n{}",
            describe(&c)
        );
        assert!(
            flagged(&c).iter().all(|&g| g == func),
            "{what}: reported elsewhere\n{}",
            describe(&c)
        );
    }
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
        let out = cc_cache::output(cmd).unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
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

/// A one-line patch that makes a function longer, so that the code and the constant data
/// behind it move: the patched function is DIFFERENT, nothing else is reported.
#[test]
fn layout_shift_patch() {
    if !have(GCC) || !have("arm-none-eabi-objcopy") || !have("arm-none-eabi-nm") {
        eprintln!("skipping: no GNU cross toolchain");
        return;
    }
    let (old, new) = (build_fw("shift-base", &[]), build_fw("shift-m6", &["-DMUTANT=6"]));
    let c = run(&old.join("fw.elf"), &new.join("fw.elf"), None);
    assert!(
        c.funcs
            .iter()
            .any(|f| matches!((f.old, f.new), (Some(a), Some(b)) if a.0 != b.0)),
        "the patch moves nothing\n{}",
        describe(&c)
    );
    assert_eq!(flagged(&c), ["ring_pop"], "{}", describe(&c));
    assert!(
        matches!(c.func("ring_pop").unwrap().verdict, Verdict::Different(_)),
        "{}",
        describe(&c)
    );
    assert!(c.data.is_empty(), "{}", describe(&c));
}

fn causes_src() -> PathBuf {
    corpus("bindiff/causes.c")
}

/// What made a patch of a real firmware look like more than it was: pointers to moved
/// objects (compared, stored and read back, one of two values, in a table of functions),
/// code after a call that does not return, a register shifted into another.  With the code
/// and data moved nothing differs; with the patch, the patched function and the one that
/// inlines it do, and nothing else.
#[test]
fn moved_code_and_data() {
    for tc in [GCC_M0, GCC_M3, CLANG_M3] {
        if !tc.available() {
            continue;
        }
        let src = causes_src();
        let base = tc.build(&src, "-Os", &[]);
        let c = run(&base, &tc.build(&src, "-Os", &["-DSHIFT"]), None);
        let what = format!("moved code and data, {}", tc.name);
        // Known limit: a pointer constant built by movw/movt, stored, read back byte by byte
        // (another store may have overwritten it) and told from the constant by subtraction
        // is compared by its number: MAY-DIFFER, never DIFFERENT.
        let limit: &[&str] = if tc.cc == CLANG { &["store_and_read"] } else { &[] };
        assert!(paired(&c) >= 8, "{what}\n{}", describe(&c));
        assert!(got_only(&c, limit), "{what}\n{}", describe(&c));
        assert!(
            !c.funcs.iter().any(|f| matches!(f.verdict, Verdict::Different(_))),
            "{what}\n{}",
            describe(&c)
        );
        assert!(c.data.is_empty(), "{what}\n{}", describe(&c));
        println!("{}", row(&what, &c));

        let c = run(&base, &tc.build(&src, "-Os", &["-DSHIFT", "-DPATCH"]), None);
        let what = format!("moved and patched, {}", tc.name);
        let got = flagged(&c);
        assert!(
            got.iter()
                .all(|g| ["patched", "caller"].contains(g) || limit.contains(g)),
            "{what}\n{}",
            describe(&c)
        );
        let v = &c.func("patched").unwrap().verdict;
        assert!(matches!(v, Verdict::Different(_)), "{what}\n{}", describe(&c));
        assert!(c.data.is_empty(), "{what}\n{}", describe(&c));
    }
}

/// Two builds that order a load and a store through pointers of different types differently
/// differ only where the two overlap: never DIFFERENT, and the caller that calls the function
/// is not reported for it.
#[test]
fn load_store_order() {
    for tc in [GCC_M3, CLANG_M3] {
        if !tc.available() {
            continue;
        }
        let src = corpus("bindiff/overlap.c");
        let c = run(&tc.build(&src, "-Os", &[]), &tc.build(&src, "-O2", &[]), None);
        let what = format!("load/store order, {}", tc.name);
        for name in ["adjust", "use"] {
            let v = &c.func(name).unwrap_or_else(|| panic!("{what}: no {name}")).verdict;
            assert!(!matches!(v, Verdict::Different(_)), "{what}\n{}", describe(&c));
        }
        if let Verdict::MayDiffer(why) = &c.func("adjust").unwrap().verdict {
            assert!(why.contains("overlaps"), "{what}\n{}", describe(&c));
            assert!(!flagged(&c).contains(&"use"), "{what}\n{}", describe(&c));
        }
        println!("{}", row(&what, &c));
    }
}

/// A source for each image: the function whose definition changed is reported as changed in
/// the source and decided by its machine code; the functions that are the same in both
/// sources and match them are equivalent through the source.
#[test]
fn two_sources() {
    let tc = GCC_M3;
    if !tc.available() {
        return;
    }
    let src = causes_src();
    let (old, new) = (
        tc.build(&src, "-Os", &[]),
        tc.build(&src, "-Os", &["-DSHIFT", "-DPATCH"]),
    );
    let (a, b) = (load(&old), load(&new));
    let c = std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let parse = |image: &Image, defs: &[&str]| {
                let copts = {
                    let mut built = cverif::c::Options::for_image(image);
                    built.include_dirs = vec![corpus("include")];
                    built.defines = defs.iter().map(|d| (d.to_string(), "1".to_string())).collect();
                    built.short_enums = image.short_enums;
                    built
                };
                cverif::c::parse_files(&[causes_src()], &copts).expect("parse C")
            };
            let (pa, pb) = (parse(&a, &[]), parse(&b, &["SHIFT", "PATCH"]));
            compare(&a, &b, Some((&pa, &pb)), &options(Assumptions::default()))
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(c.source_changed, ["patched", "shift_code"], "{}", describe(&c));
    // `caller` calls the patched function: its own code is unchanged, and the report says
    // what it rests on.
    assert!(c.source_affected.is_empty(), "{}", describe(&c));
    let caller = c.func("caller").unwrap();
    assert!(
        caller.is_equivalent() && caller.modulo.iter().any(|m| m.0 == "patched" && m.1 == "DIFFERENT"),
        "{}",
        describe(&c)
    );
    let p = c.func("patched").unwrap();
    assert!(matches!(p.verdict, Verdict::Different(_)), "{}", describe(&c));
    assert!(
        p.via_source
            .as_deref()
            .is_some_and(|s| s.starts_with("CHANGED IN SOURCE")),
        "{}",
        describe(&c)
    );
    for name in ["is_empty", "pick", "checked", "shifted", "dispatch", "store_and_read"] {
        let f = c.func(name).unwrap();
        assert!(
            !matches!(f.verdict, Verdict::Different(_) | Verdict::MayDiffer(_)),
            "{name}\n{}",
            describe(&c)
        );
    }
    assert!(got_only(&c, &["patched", "caller"]), "{}", describe(&c));
}

/// A review with one source per image (tests/corpus/bindiff/review.c): what the sources say
/// differently is found exactly, and each function is decided by the cheapest means that
/// decides it.
#[test]
fn two_source_review() {
    let tc = GCC_M3;
    if !tc.available() {
        return;
    }
    // The two versions as two files, as a reviewer has them: the lines under `#ifdef NEW`
    // are in the new one only, those under its `#else` in the old one only.
    let version = |new: bool| -> PathBuf {
        let text = std::fs::read_to_string(corpus("bindiff/review.c")).unwrap();
        let mut keep = true;
        let mut o = String::new();
        for l in text.lines() {
            match l.trim() {
                "#ifdef NEW" => keep = new,
                "#else" => keep = !new,
                "#endif" => keep = true,
                _ if keep => {
                    o.push_str(l);
                    o.push('\n');
                }
                _ => {}
            }
        }
        let dir = tmp(&format!(
            "review-{}-{}",
            if new { "new" } else { "old" },
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("review.c");
        std::fs::write(&path, o).unwrap();
        path
    };
    let (src_old, src_new) = (version(false), version(true));
    for level in ["-Os", "-O2"] {
        let (old, new) = (
            tc.build(&src_old, level, &["-DOLD"]),
            tc.build(&src_new, level, &["-DNEW"]),
        );
        let (a, b) = (load(&old), load(&new));
        let (src_old, src_new) = (src_old.clone(), src_new.clone());
        let c = std::thread::Builder::new()
            .stack_size(32 << 20)
            .spawn(move || {
                let parse = |image: &Image, file: &Path| {
                    let copts = {
                        let mut built = cverif::c::Options::for_image(image);
                        built.include_dirs = vec![corpus("include")];
                        built.short_enums = image.short_enums;
                        built
                    };
                    cverif::c::parse_files(&[file.to_path_buf()], &copts).expect("parse C")
                };
                let (pa, pb) = (parse(&a, &src_old), parse(&b, &src_new));
                compare(&a, &b, Some((&pa, &pb)), &options(Assumptions::default()))
            })
            .unwrap()
            .join()
            .unwrap();
        let text = format!("{level}\n{}\n{}", describe(&c), c.render());
        // White space, comments and position are no change; a line number is one, and is
        // named as such; assembly is compared as text.
        assert_eq!(
            c.source_changed,
            ["asm_changed", "lined", "patched", "quiet", "soft"],
            "{text}"
        );
        let via = |n: &str| c.func(n).unwrap().via_source.clone().unwrap_or_default();
        assert!(via("lined").contains("line numbers"), "{text}");
        assert!(!via("patched").contains("line numbers"), "{text}");
        let verdict = |n: &str| &c.func(n).unwrap().verdict;
        for n in ["asm_changed", "patched", "inliner", "reads_knob"] {
            assert!(matches!(verdict(n), Verdict::Different(_)), "{n}\n{text}");
        }
        // (The line number is an argument of a function the images do not define.)
        assert!(
            matches!(verdict("lined"), Verdict::Different(_) | Verdict::MayDiffer(_)),
            "{text}"
        );
        for n in ["moved", "asm_same", "plain"] {
            assert!(c.func(n).unwrap().is_equivalent(), "{n}\n{text}");
        }
        // The caller of a changed function is equivalent through the source, and says so:
        // it was not compared as machine code.
        let caller = c.func("caller").unwrap();
        assert!(caller.is_equivalent(), "{text}");
        assert!(caller.modulo.iter().any(|m| m.0 == "patched"), "{text}");
        assert!(caller.route != Route::Machine, "{text}");
        // ... but not where it has the changed code in place, with or without a symbol for
        // the function it came from; nor where a constant or a declaration changed.
        for n in ["inliner", "reads_knob", "uses_stop"] {
            assert!(c.source_affected.iter().any(|x| x == n), "{n}\n{text}");
            assert!(c.func(n).unwrap().route != Route::Source, "{n}\n{text}");
        }
        let sc = c.func("soft_caller").unwrap();
        let calls_soft = sc.modulo.iter().any(|m| m.0 == "soft");
        assert!(
            matches!(sc.verdict, Verdict::Different(_)) || (sc.is_equivalent() && calls_soft),
            "{text}"
        );
        if level == "-O2" {
            assert!(matches!(sc.verdict, Verdict::Different(_)), "{text}");
        }
        assert!(
            !c.source_affected.iter().any(|x| x == "caller" || x == "plain"),
            "{text}"
        );
    }
}

fn got_only(c: &Comparison, allowed: &[&str]) -> bool {
    flagged(c).iter().all(|g| allowed.contains(g))
}

/// The patch review on MicroPython itself (opt-in): `CVERIF_MICROPYTHON` is a built checkout
/// (see tests/upy.rs), `CVERIF_MICROPYTHON_PATCHED` a second one in which `list_pop` of
/// py/objlist.c tests `self->len < 2` instead of `self->len == 0`.  Exactly that function
/// differs; a function that prints the build's version banner may be reported as well.
#[test]
#[ignore]
fn micropython_patch() {
    let (Ok(old), Ok(new)) = (
        std::env::var("CVERIF_MICROPYTHON"),
        std::env::var("CVERIF_MICROPYTHON_PATCHED"),
    ) else {
        eprintln!("skipping: CVERIF_MICROPYTHON and CVERIF_MICROPYTHON_PATCHED are not both set");
        return;
    };
    let elf = |root: &str| Path::new(root).join("ports/minimal/build/firmware.elf");
    let c = run(&elf(&old), &elf(&new), None);
    println!("{}", row("MicroPython, list_pop patched", &c));
    let different: Vec<&str> = (c.funcs.iter())
        .filter(|f| matches!(f.verdict, Verdict::Different(_)))
        .map(|f| f.name.as_str())
        .collect();
    assert_eq!(different, ["list_pop"], "{}", describe(&c));
    assert!(got_only(&c, &["list_pop", "pyexec_friendly_repl"]), "{}", describe(&c));
    assert!(equivalent(&c) * 10 >= paired(&c) * 9, "{}", describe(&c));
    // Measured: 628 equivalent, 614 of the 640 pairs settled by their instructions alone.
    assert!(equivalent(&c) >= 620, "{}", row("", &c));
    let same = (c.funcs.iter()).filter(|f| f.route == Route::SameInstructions).count();
    assert!(same >= 600, "{same} pairs with the same instructions");
}

/// Several names for one piece of code.  Identical functions that the linker folds in one
/// image and not in the other are paired by name and are equivalent, not added, removed or
/// different, and so are their callers; a change in a caller is still found.  A run-time
/// routine under two ABI names is one callee.
#[test]
fn folded_functions_and_aliases() {
    let dir = tmp("alias");
    std::fs::create_dir_all(&dir).unwrap();
    let ok = |cmd: &mut Command| cc_cache::output(cmd).is_ok_and(|o| o.status.success());
    let alias = |f: &str| corpus("alias").join(f);
    let cc = |src: &Path, out: &Path, extra: &[&str]| {
        ok(Command::new(GCC)
            .args(GCC_M3.flags)
            .args(["-ffreestanding", "-c"])
            .args(extra)
            .arg(src)
            .arg("-o")
            .arg(out))
    };
    let uniq = std::process::id();
    if !have(GCC) {
        eprintln!("skipping: no GNU cross toolchain");
        return;
    }
    // The division routines: the same callers at two levels, then a changed one.
    let lib = dir.join(format!("divmod-{uniq}.o"));
    assert!(cc(&alias("divmod.S"), &lib, &[]));
    let div = |tag: &str, flags: &[&str]| -> PathBuf {
        let (o, all) = (
            dir.join(format!("div-{tag}-{uniq}.o")),
            dir.join(format!("divall-{tag}-{uniq}.o")),
        );
        assert!(cc(&alias("div.c"), &o, flags));
        assert!(ok(Command::new("arm-none-eabi-ld")
            .arg("-r")
            .arg(&o)
            .arg(&lib)
            .arg("-o")
            .arg(&all)));
        all
    };
    let base = div("os", &["-Os"]);
    let c = run(&base, &div("o2", &["-O2"]), None);
    assert!(
        !c.funcs
            .iter()
            .any(|f| matches!(f.verdict, Verdict::Different(_) | Verdict::Added | Verdict::Removed)),
        "division routines\n{}",
        describe(&c)
    );
    let c = run(&base, &div("m1", &["-Os", "-DMUTANT=1"]), None);
    assert_eq!(flagged(&c), ["qr"], "division routines, mutant\n{}", describe(&c));

    // Folding at link time.
    if !toolchain::installed("ld.lld") {
        eprintln!("skipping the folded functions: no ld.lld");
        return;
    }
    let ext = dir.join(format!("ext-{uniq}.o"));
    assert!(cc(&alias("ext.c"), &ext, &["-Os"]));
    let link = |tag: &str, mutant: u32, fold: bool| -> PathBuf {
        let (o, elf) = (
            dir.join(format!("folded-{tag}-{uniq}.o")),
            dir.join(format!("folded-{tag}-{uniq}.elf")),
        );
        let m = format!("-DMUTANT={mutant}");
        assert!(cc(
            &alias("folded.c"),
            &o,
            &[
                "-Os",
                "-fno-inline",
                "-fno-ipa-icf",
                "-ffunction-sections",
                "-DNO_SAME",
                &m
            ]
        ));
        let mut ld = Command::new("ld.lld");
        if fold {
            ld.arg("--icf=all");
        }
        toolchain::run_or_skip(
            ld.args(["-e", "g1"]).arg(&o).arg(&ext).arg("-o").arg(&elf),
            "the folded functions",
        )
        .expect("ld.lld is installed");
        elf
    };
    let (plain, folded, changed) = (link("plain", 0, false), link("icf", 0, true), link("icf-m1", 1, true));
    let at = |p: &Path, n: &str| load(p).func(n).map(|s| s.addr);
    assert_eq!(
        at(&folded, "f1"),
        at(&folded, "f2"),
        "the linker was expected to fold f1 and f2"
    );
    assert_ne!(at(&plain, "f1"), at(&plain, "f2"));
    for (old, new, what) in [
        (&plain, &folded, "folded in the new image"),
        (&folded, &plain, "folded in the old image"),
    ] {
        let c = run(old, new, None);
        assert!(flagged(&c).is_empty(), "{what}\n{}", describe(&c));
        assert!(
            !c.funcs
                .iter()
                .any(|f| matches!(f.verdict, Verdict::Added | Verdict::Removed)),
            "{what}\n{}",
            describe(&c)
        );
        for name in ["f1", "f2", "g1", "g2", "h"] {
            let f = c
                .func(name)
                .unwrap_or_else(|| panic!("{what}: no {name}\n{}", describe(&c)));
            assert!(f.is_equivalent(), "{what}: {name}\n{}", describe(&c));
        }
        let f1 = c.func("f1").unwrap();
        assert!(
            f1.via_source.as_deref().is_some_and(|s| s.starts_with("folded")),
            "{what}: {:?}\n{}",
            f1.via_source,
            describe(&c)
        );
    }
    let c = run(&plain, &changed, None);
    assert_eq!(flagged(&c), ["g2"], "folded and changed\n{}", describe(&c));
}

// ----- command line -------------------------------------------------------------------------

#[test]
fn command_line_checks_the_number_of_comparison_inputs() {
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .args(["--compare", "--dump-binary", "main", "old.elf"])
        .output()
        .expect("run cverif");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("cverif: --compare expects two binaries"), "{stderr}");
}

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
    let relaxed = {
        let mut built = Assumptions::default();
        built.no_snan = true;
        built
    };
    let c = run_images(load(&a), load(&b), Some(vec![src]), relaxed);
    assert!(!c.differs() && !c.may_differ(), "{}", describe(&c));
    assert!(c.func("clamp0").is_some_and(|f| f.is_equivalent()));
}

/// Two object files are equivalent only if they are in every link, and an object does not
/// say whether the link defines the symbols it refers to weakly: where nothing does, their
/// address is zero.  Two builds of the same source are equivalent; a build whose functions
/// return another value where the symbol is left undefined (78 for 77) is not, though the
/// two do the same wherever the symbol is defined, which is all that was compared (#238).
/// Nor is one built from ordinary declarations, whose code has no test of the address:
/// where the link leaves the symbol undefined, the two are not interchangeable.
#[test]
fn weak_symbols_the_link_leaves_undefined() {
    let src = corpus("bindiff/weak.c");
    for (old, new) in [(GCC_M3, GCC_M3), (CLANG_M3, CLANG_M3), (GCC_M3, CLANG_M3)] {
        if !old.available() || !new.available() {
            continue;
        }
        let pair = format!("{} and {}", old.name, new.name);
        // (`weak_f` takes no argument: what the scratch registers hold at its call is no
        // difference.)
        let run = |a: &Path, b: &Path| {
            let mut assume = Assumptions::default();
            assume.ext_arity = true;
            run_images(load(a), load(b), None, assume)
        };
        let base = old.build(&src, "-Os", &[]);
        let same = run(&base, &new.build(&src, "-O2", &[]));
        assert_eq!(paired(&same), 3, "{pair}\n{}", describe(&same));
        assert_eq!(equivalent(&same), 3, "{pair}\n{}", describe(&same));
        for other in [&["-DNULLV=78"][..], &["-DSTRONG"][..]] {
            let c = run(&base, &new.build(&src, "-Os", other));
            for name in ["weak_obj", "weak_fn"] {
                let f = c.func(name).expect("paired");
                assert!(
                    matches!(&f.verdict, Verdict::Different(why) | Verdict::MayDiffer(why) if why.contains("undefined")),
                    "{pair} {other:?}: {name}\n{}",
                    describe(&c)
                );
            }
            assert!(
                c.func("plain").is_some_and(|f| f.is_equivalent()),
                "{pair} {other:?}\n{}",
                describe(&c)
            );
        }
    }
}

/// An object file does not say where its sections will be, and a value of it is an address
/// only if a relocation computes it.  An object that holds, where the other has a
/// relocation against `table`, the number that is `table`'s address as cverif first places
/// the sections holds another value than the other once linked: the two are compared with
/// the sections placed elsewhere too, where the number is no address.
#[test]
fn a_constant_equal_to_an_address_in_one_placement() {
    if !have(GCC) {
        return;
    }
    let assemble = |name: &str, value: &str| {
        let (src, obj) = (tmp(&format!("placement-{name}.s")), tmp(&format!("placement-{name}.o")));
        let text = format!(
            "    .syntax unified\n    .thumb\n    .text\n    .global f\n    .type f, %function\n    .thumb_func\n\
             f:\n    ldr r0, ={value}\n    bx lr\n    .ltorg\n    .size f, .-f\n    .data\n    .global table\n\
             \x20   .type table, %object\ntable:\n    .word 1, 2, 3, 4\n    .size table, .-table\n"
        );
        std::fs::write(&src, text).unwrap();
        let out = Command::new(GCC)
            .args(["-mthumb", "-mcpu=cortex-m3", "-c"])
            .arg(&src)
            .arg("-o")
            .arg(&obj)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        obj
    };
    let by_relocation = assemble("relocated", "table");
    let at = (load(&by_relocation).symbols.iter())
        .find(|s| s.name == "table")
        .expect("table")
        .addr;
    let constant = assemble("constant", &format!("{at:#x}"));
    // (The number is the address in the first placement of the object that holds it.)
    assert!(
        load(&constant)
            .symbols
            .iter()
            .any(|s| s.name == "table" && s.addr == at)
    );
    for (old, new) in [(&by_relocation, &constant), (&constant, &by_relocation)] {
        let c = run(old, new, None);
        let f = c.func("f").expect("paired");
        assert!(
            matches!(&f.verdict, Verdict::Different(why) | Verdict::MayDiffer(why) if why.contains("placed elsewhere")),
            "{}",
            describe(&c)
        );
    }
    for same in [&by_relocation, &constant] {
        let c = run(same, same, None);
        assert!(c.func("f").is_some_and(|f| f.is_equivalent()), "{}", describe(&c));
    }
}

#[test]
fn comparing_inactive_psp_writes_requires_privileged_msp() {
    let image = |words: &[u16]| {
        let bytes: Vec<_> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut image = Image::from_raw(&bytes, 0x8000, "00008000 T f\n").unwrap();
        image.profile = image.profile.declared(Some("cortex-m3"), None).unwrap();
        image
    };
    let direct = image(&[0xf380, 0x8809, 0x4770]); // msr psp, r0; bx lr
    let copied = image(&[0x4602, 0xf382, 0x8809, 0x4770]); // mov r2, r0; msr psp, r2; bx lr
    let mut opts = options(Assumptions::default());
    let verdict = |c: Comparison| c.func("f").unwrap().verdict.clone();
    assert!(matches!(
        verdict(compare(&direct, &copied, None, &opts)),
        Verdict::Unsupported(_)
    ));
    opts.assume.set("privileged-msp", true).unwrap();
    let same = compare(&direct, &copied, None, &opts);
    assert!(same.json("a", "b").contains(r#""privileged-msp": true"#));
    assert!(matches!(verdict(same), Verdict::Equivalent));
    for other in [
        image(&[0xf381, 0x8809, 0x4770]), // msr psp, r1
        image(&[0xf380, 0x8810, 0x4770]), // msr primask, r0
    ] {
        assert!(matches!(
            verdict(compare(&direct, &other, None, &opts)),
            Verdict::Different(_)
        ));
    }
    let msp = image(&[0xf380, 0x8808, 0x4770]);
    assert!(matches!(
        verdict(compare(&direct, &msp, None, &opts)),
        Verdict::Unsupported(_)
    ));
}
