//! Objects of run-time size on the stack (variable-length arrays, `alloca`) and inline
//! assembly (system instructions as events, functions written in assembly, routines that
//! return twice): the corpora `vla.c`, `vla_frame.c` / `vla_frame.S` and `asm.c`, built with
//! the gcc and clang firmware command lines at several optimisation levels, and their mutants.
//!
//! The tests skip themselves when a compiler is not installed or cannot build for the target
//! (see `tests/support/toolchain.rs`).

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
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

const LEVELS: &[&str] = &["-O0", "-Os", "-O2"];

#[derive(Clone, Copy)]
struct Toolchain {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const GCC_M0P: Toolchain = Toolchain {
    name: "gcc-m0plus",
    cc: "arm-none-eabi-gcc",
    flags: &[
        "-fomit-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mlittle-endian",
        "-mno-unaligned-access",
        "-fno-jump-tables",
    ],
};
const GCC_M3: Toolchain = Toolchain {
    name: "gcc-m3",
    cc: "arm-none-eabi-gcc",
    flags: &["-mcpu=cortex-m3", "-mthumb"],
};
const CLANG_M0P: Toolchain = Toolchain {
    name: "clang-m0plus-ropi",
    cc: "clang",
    flags: &[
        "-fomit-frame-pointer",
        "-momit-leaf-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mlittle-endian",
        "-mno-unaligned-access",
        "--target=armv6m-none-eabi",
        "-fropi",
        "-fno-jump-tables",
    ],
};
const CLANG_M3: Toolchain = Toolchain {
    name: "clang-m3-rwpi",
    cc: "clang",
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb", "-frwpi"],
};
const TOOLCHAINS: &[Toolchain] = &[GCC_M0P, GCC_M3, CLANG_M0P, CLANG_M3];

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

impl Toolchain {
    /// Compile to an object.  The object is written under a name of its own and renamed, so
    /// that a test running at the same time never reads a file that is being written.
    fn try_compile(&self, src: &Path, level: &str, extra: &[&str]) -> Result<PathBuf, String> {
        static SERIAL: AtomicU32 = AtomicU32::new(0);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("vla_asm");
        std::fs::create_dir_all(&dir).unwrap();
        let stem = src.file_stem().unwrap().to_string_lossy();
        let tag: String = extra
            .iter()
            .flat_map(|e| e.chars())
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let obj = dir.join(format!("{stem}-{}{level}{tag}.o", self.name));
        let part = dir.join(format!(
            "{stem}-{}{level}{tag}.{}.{}.part",
            self.name,
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let out = cc_cache::output(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-ffreestanding", "-c", level])
                .args(extra)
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

    fn compile(&self, src: &Path, level: &str, extra: &[&str]) -> PathBuf {
        self.try_compile(src, level, extra)
            .unwrap_or_else(|e| panic!("{} failed: {e}", self.cc))
    }

    /// Is the compiler installed and able to generate code for this target?  (Then `file`
    /// must build: a failure is a broken test, and panics.)
    fn builds(&self, file: &str) -> bool {
        if !toolchain::available(self.cc, self.flags, self.name) {
            return false;
        }
        self.compile(&corpus(file), "-Os", &[]);
        true
    }

    fn is_gcc(&self) -> bool {
        self.cc.ends_with("gcc")
    }
}

fn check(obj: &Path, src: &Path) -> Report {
    check_with(obj, src, false)
}

fn check_with(obj: &Path, src: &Path, strict_stack: bool) -> Report {
    check_limit(obj, src, strict_stack, 30_000)
}

fn check_limit(obj: &Path, src: &Path, strict_stack: bool, work_limit: u64) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let src = src.to_path_buf();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).expect("parse C");
            let mut opts = {
                let mut built = Options::default();
                built.jobs = 2;
                built.work_limit = work_limit;
                built.time_limit = Duration::from_secs(900);
                built
            };
            opts.limits.strict_stack = strict_stack;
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

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} was not verified"))
        .status
}

/// An access below the stack pointer, with `strict_stack`.  Some gcc versions, generating
/// Thumb-1 code, restore the stack pointer before the last access to a variable-length array
/// (an interrupt arriving in between overwrites the array).  Without the option that is a
/// hazard reported next to the verdict; which functions are affected depends on the compiler.
fn below_sp(s: &Status) -> bool {
    matches!(s, Status::Mismatch(_)) && s.detail().contains("below its stack pointer")
}

fn accepted(s: &Status) -> bool {
    matches!(s, Status::Proved | Status::Bounded(_))
}

// ----- variable-length arrays and alloca ------------------------------------------------------

/// Functions with a loop whose trip count is an input.
const VLA_BOUNDED: &[&str] = &["vl_loop", "vp_sum"];

fn vla_baseline(tc: &Toolchain, level: &str) -> Report {
    let src = corpus("vla.c");
    let r = check(&tc.compile(&src, level, &[]), &src);
    let ctx = format!("vla.c {} {level}", tc.name);
    assert!(r.funcs.len() >= 20, "{ctx}: only {} functions verified", r.funcs.len());
    for f in &r.funcs {
        let ok = match &f.status {
            Status::Proved => true,
            Status::Bounded(_) => VLA_BOUNDED.contains(&f.name.as_str()),
            s => tc.is_gcc() && below_sp(s),
        };
        assert!(ok, "{ctx}: unexpected results\n{}", describe(&r));
    }
    r
}

#[test]
fn vla_and_alloca_are_proved() {
    for tc in TOOLCHAINS {
        if !tc.builds("vla.c") {
            continue;
        }
        for level in LEVELS {
            let r = vla_baseline(tc, level);
            let proved = r.funcs.iter().filter(|f| f.status == Status::Proved).count();
            // The shapes an interpreter is made of must be among the proofs wherever the
            // compiler keeps the stack pointer below the array while it uses it.
            if !r.funcs.iter().any(|f| below_sp(&f.status)) {
                for name in [
                    "vl_args",
                    "vl_buf",
                    "vl_str",
                    "vl_const",
                    "vl_alloca_fixed",
                    "vl_sizeof_type",
                    "vl_sizeof_effect",
                    "vl_assert_expr",
                ] {
                    assert_eq!(*status(&r, name), Status::Proved, "{name} {} {level}", tc.name);
                }
            }
            assert!(
                proved >= 14,
                "vla.c {} {level}: only {proved} proved\n{}",
                tc.name,
                describe(&r)
            );
            eprintln!(
                "vla.c {} {level}: {proved} proved, {} bounded, {} with an access below sp",
                tc.name,
                r.funcs
                    .iter()
                    .filter(|f| matches!(f.status, Status::Bounded(_)))
                    .count(),
                r.funcs.iter().filter(|f| !f.hazards.is_empty()).count()
            );
        }
    }
}

/// Code that uses memory below its stack pointer computes what the source says as long as
/// no exception is taken: it is proved, with the hazard noted; `strict_stack` refuses it.
#[test]
fn accesses_below_the_stack_pointer_are_hazards() {
    let src = corpus("vla.c");
    let mut seen = 0;
    for tc in TOOLCHAINS {
        if !tc.builds("vla.c") {
            continue;
        }
        for level in LEVELS {
            let obj = tc.compile(&src, level, &[]);
            let r = vla_baseline(tc, level);
            let strict = check_with(&obj, &src, true);
            for f in &r.funcs {
                let s = status(&strict, &f.name);
                if f.hazards.is_empty() {
                    assert!(!below_sp(s), "{} {level}: {} only with the option", tc.name, f.name);
                    continue;
                }
                seen += 1;
                assert!(accepted(&f.status), "{} {level}: {} {:?}", tc.name, f.name, f.status);
                assert!(
                    below_sp(s),
                    "{} {level}: {} is {s:?} with strict_stack",
                    tc.name,
                    f.name
                );
            }
        }
    }
    eprintln!("{seen} functions with an access below the stack pointer");
}

const VLA_MUTANTS: &[(u32, &str)] = &[
    (1, "vl_args"),           // wrong count passed with the array
    (2, "vl_str"),            // terminator one past the end
    (3, "vl_str"),            // wrong terminator
    (4, "vl_const"),          // wrong (constant) size
    (5, "vl_sizeof"),         // sizeof off by one element
    (6, "vl_two_elems"),      // last element stored one slot low
    (7, "vl_short"),          // array too short for the store and for the callee
    (8, "vl_read_back"),      // wrong element read back
    (9, "vl_two"),            // the two arrays swapped
    (10, "vl_alloca_fixed"),  // wrong value in a block of constant size
    (11, "vl_sizeof_type"),   // sizeof of a type name with a variable bound, one element off
    (12, "vl_sizeof_effect"), // size computed from an evaluated bound, off by one
    (13, "vl_assert_expr"),   // result changed after an assertion spelt as an array bound
];

/// Every mutant of vla.c is rejected, and only in the function it changes.
/// (One test per toolchain, so that they run in parallel.)
fn vla_mutants_are_rejected(tc: &Toolchain) {
    let src = corpus("vla.c");
    if !tc.builds("vla.c") {
        return;
    }
    for level in LEVELS {
        let base = vla_baseline(tc, level);
        for &(n, func) in VLA_MUTANTS {
            if !accepted(status(&base, func)) {
                // Already refused for the compiler's own doing: the mutant shows nothing.
                continue;
            }
            let r = check(&tc.compile(&src, level, &[&format!("-DMUTANT={n}")]), &src);
            let ctx = format!("vla.c mutant {n} ({func}) with {} at {level}", tc.name);
            assert!(
                matches!(status(&r, func), Status::Mismatch(_)),
                "{ctx} was not detected\n{}",
                describe(&r)
            );
            for f in &r.funcs {
                if f.name != func {
                    assert_eq!(
                        accepted(&f.status),
                        accepted(status(&base, &f.name)),
                        "{ctx}: {} should be unaffected\n{}",
                        f.name,
                        describe(&r)
                    );
                }
            }
        }
    }
}

#[test]
fn vla_mutants_are_rejected_gcc_m0plus() {
    vla_mutants_are_rejected(&GCC_M0P);
}

#[test]
fn vla_mutants_are_rejected_gcc_m3() {
    vla_mutants_are_rejected(&GCC_M3);
}

#[test]
fn vla_mutants_are_rejected_clang_m0plus_ropi() {
    vla_mutants_are_rejected(&CLANG_M0P);
}

#[test]
fn vla_mutants_are_rejected_clang_m3_rwpi() {
    vla_mutants_are_rejected(&CLANG_M3);
}

/// Hand-written code with a frame of computed size, and the mistakes that only assembly can
/// make: an array below the stack pointer, a stack pointer that is not restored.
#[test]
fn frame_mistakes_are_rejected() {
    let (c, s) = (corpus("vla_frame.c"), corpus("vla_frame.S"));
    let tc = GCC_M0P;
    if !toolchain::available(tc.cc, tc.flags, tc.name) {
        return;
    }
    let r = check(&tc.compile(&s, "-Os", &["-DMUTANT=0"]), &c);
    assert_eq!(*status(&r, "vf_fill"), Status::Proved, "{}", describe(&r));
    let expect = [
        // (stores below the stack pointer are a hazard of their own; what makes these a
        // difference is that the callee must find the array above it)
        (1, "below the stack pointer"),
        (2, ""),
        (3, "stack pointer at return"),
        (4, "below the stack pointer"),
        (5, ""),
        (6, ""),
    ];
    for (n, why) in expect {
        let r = check(&tc.compile(&s, "-Os", &[&format!("-DMUTANT={n}")]), &c);
        let st = status(&r, "vf_fill");
        assert!(
            matches!(st, Status::Mismatch(_)),
            "frame mutant {n} was not detected: {st:?}"
        );
        assert!(st.detail().contains(why), "frame mutant {n}: {}", st.detail());
    }
}

/// A local aligned on 16 bytes, placed at a stack address rounded down at run time: the
/// function is verified once per phase of the stack pointer's low bits, and an access
/// below the stack pointer is found in every phase.  The mutants read below the stack
/// pointer (one after releasing the frame, one through a word that is below it in one phase
/// only): proved only with the hazard noted, and a difference with `strict_stack`.  The
/// binary that reads first has no hazard either way.
#[test]
fn below_the_stack_pointer_with_a_realigned_local() {
    let (c, s) = (corpus("realign_below.c"), corpus("realign_below.S"));
    let tc = GCC_M3;
    if !toolchain::available(tc.cc, tc.flags, tc.name) {
        return;
    }
    let right = tc.compile(&s, "-Os", &["-DMUTANT=0"]);
    for strict in [false, true] {
        let r = check_with(&right, &c, strict);
        let f = r.funcs.iter().find(|f| f.name == "rb").expect("rb verified");
        assert_eq!(f.status, Status::Proved, "strict {strict}\n{}", describe(&r));
        assert!(f.hazards.is_empty(), "strict {strict}: {:?}", f.hazards);
    }
    for n in [1, 2] {
        let wrong = tc.compile(&s, "-Os", &[&format!("-DMUTANT={n}")]);
        // (Without the option: what was stored is still there where no exception is
        // taken, so it is proved, the hazard noted.)
        let r = check(&wrong, &c);
        let f = r.funcs.iter().find(|f| f.name == "rb").expect("rb verified");
        assert!(
            accepted(&f.status) && !f.hazards.is_empty(),
            "mutant {n}: {:?}, hazards {:?}",
            f.status,
            f.hazards
        );
        let r = check_with(&wrong, &c, true);
        let st = status(&r, "rb");
        assert!(below_sp(st), "mutant {n}, strict_stack: {st:?}");
    }
}

/// An address into an array of computed size that the code rounds down to 8 bytes (`(sp >>
/// 3) << 3`, the shift in the addressing mode): the array's address, the stack pointer being
/// a multiple of 8, and not where the array may lie 4 bytes above it, or 8 bytes off.
#[test]
fn rounded_array_addresses() {
    let (c, s) = (corpus("vla_round.c"), corpus("vla_round.S"));
    let tc = GCC_M3;
    if !toolchain::available(tc.cc, tc.flags, tc.name) {
        return;
    }
    let r = check(&tc.compile(&s, "-Os", &["-DMUTANT=0"]), &c);
    assert_eq!(*status(&r, "vr_dot"), Status::Proved, "{}", describe(&r));
    for n in [1, 2] {
        let r = check(&tc.compile(&s, "-Os", &[&format!("-DMUTANT={n}")]), &c);
        let st = status(&r, "vr_dot");
        assert!(
            matches!(st, Status::Mismatch(_)),
            "rounding mutant {n} was not detected: {st:?}"
        );
    }
}

/// An alloca block live at the heads of two loops, the relation of the second guessed from a
/// step of the first (MicroPython's do_import_name at gcc -O2): proved, with the block's
/// alignment carried from one loop head to the next; a block that may be misaligned or too
/// short is a difference.
#[test]
fn alloca_live_across_two_loops() {
    let (c, s) = (corpus("vla_import.c"), corpus("vla_import.S"));
    let tc = GCC_M4;
    if !toolchain::available(tc.cc, tc.flags, tc.name) {
        return;
    }
    // (more work than the other tests here allow: three loops, the last two cut while the
    // attempt runs)
    let check = |obj: &Path| check_limit(obj, &c, false, 120_000);
    let r = check(&tc.compile(&s, "-O2", &["-DMUTANT=0"]));
    // The binary is assembled from `vla_import.S`, which records nothing of the options its
    // code was compiled with: the code relies on strict aliasing (it keeps a value across a
    // store through another type), which the image does not say the build allowed, so the
    // verdict is not_sure (proved with strict aliasing, a difference without), never proved.
    assert!(
        matches!(status(&r, "import_name"), Status::Inconclusive(d)
            if d.starts_with("not_sure: proved where") && d.contains("they may (-fno-strict-aliasing): ")),
        "{}",
        describe(&r)
    );
    for (n, why) in [(1, "not aligned"), (2, "")] {
        let r = check(&tc.compile(&s, "-O2", &[&format!("-DMUTANT={n}")]));
        let st = status(&r, "import_name");
        assert!(
            matches!(st, Status::Mismatch(_)),
            "alloca mutant {n} was not detected: {st:?}"
        );
        assert!(st.detail().contains(why), "alloca mutant {n}: {}", st.detail());
    }
}

/// Shapes outside the model are refused with the reason, not guessed at.
#[test]
fn unmodelled_vla_shapes_are_refused() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("vla_asm");
    std::fs::create_dir_all(&dir).unwrap();
    let cases = [
        (
            "int f(int n, int m) { int a[n][m]; a[0][0] = 1; return a[0][0]; }",
            "variable",
        ),
        ("int f(int n) { int a[3][n]; a[0][0] = 1; return a[0][0]; }", "variable"),
        (
            "int f(int n) { typedef int row[n]; row a; a[0] = 1; return a[0]; }",
            "variable array bound",
        ),
        ("int f(int n) { int (*p)[n] = 0; return p != 0; }", "pointer to"),
        ("int f(int n) { return sizeof(int (*)[n]); }", "pointer to"),
        (
            "int f(int n, void *p) { return ((int (*)[n])p) != 0; }",
            "variable array bound",
        ),
        ("int g(int *); int f(int n) { int a[n] = {0}; return g(a); }", ""),
    ];
    for (i, (text, why)) in cases.iter().enumerate() {
        let path = dir.join(format!("refused{i}.c"));
        std::fs::write(&path, text).unwrap();
        match cverif::c::parse_files(&[path], &Default::default()) {
            Err(e) => assert!(format!("{e:?}").contains(why), "case {i}: {e:?}"),
            Ok(prog) => {
                let f = prog.funcs.iter().find(|f| &*f.name == "f").expect("f");
                let reason = f
                    .unsupported
                    .as_deref()
                    .unwrap_or_else(|| panic!("case {i} was accepted"));
                assert!(reason.contains(why), "case {i}: {reason}");
            }
        }
    }
}

// ----- objects of dynamic size live across a loop --------------------------------------------

const GCC_M4: Toolchain = Toolchain {
    name: "gcc-m4",
    cc: "arm-none-eabi-gcc",
    flags: &["-mcpu=cortex-m4", "-mthumb"],
};
const CLANG_M4: Toolchain = Toolchain {
    name: "clang-m4",
    cc: "clang",
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m4", "-mthumb"],
};

#[test]
fn array_parameters_keep_their_row_size_at_entry() {
    let file = "vla_params.c";
    let src = corpus(file);
    for tc in [GCC_M4, CLANG_M4] {
        if !tc.builds(file) {
            continue;
        }
        for level in ["-Os", "-O2"] {
            let ctx = format!("{} {level}", tc.name);
            for mutant in [false, true] {
                let flags: &[&str] = if mutant { &["-DMUTANT"] } else { &[] };
                let r = check(&tc.compile(&src, level, flags), &src);
                for name in [
                    "rows",
                    "second",
                    "saved",
                    "previous",
                    "offset",
                    "distinct",
                    "cube",
                    "shadow",
                    "evaluated",
                    "distance",
                ] {
                    let s = status(&r, name);
                    let ok = if mutant && matches!(name, "second" | "saved") {
                        matches!(s, Status::Mismatch(_))
                    } else if name == "rows" && !tc.is_gcc() {
                        accepted(s)
                    } else {
                        *s == Status::Proved
                    };
                    assert!(ok, "{ctx} mutant={mutant}: {name} {s:?}\n{}", describe(&r));
                }
            }
        }
    }
}

const LOOP_TOOLCHAINS: &[Toolchain] = &[GCC_M0P, GCC_M4, CLANG_M0P, CLANG_M4];
const LOOP_LEVELS: &[&str] = &["-Os", "-O2"];

/// The functions of `vla_loop.c` that are proved by induction with each toolchain and level:
/// (toolchain, level, functions).  Elsewhere they are bounded: the binary stores a separator
/// one piece ahead of the source (gcc -O2), or the step has too many paths (clang -O2), or the
/// loop is rotated so that it returns from its head (clang -Os).
fn vla_loop_proved(tc: &Toolchain, level: &str) -> &'static [&'static str] {
    match (tc.is_gcc(), level) {
        (true, "-Os") => &["vl_fill", "al_fill_read", "al_join"],
        (true, _) => &["vl_fill", "al_fill_read"],
        (false, "-Os") => &["vl_fill", "al_join"],
        (false, _) => &["vl_fill"],
    }
}

fn vla_loop_baseline(tc: &Toolchain, level: &str) -> Report {
    let src = corpus("vla_loop.c");
    let r = check(&tc.compile(&src, level, &[]), &src);
    let ctx = format!("vla_loop.c {} {level}", tc.name);
    assert_eq!(r.funcs.len(), 3, "{ctx}: {} functions verified", r.funcs.len());
    for f in &r.funcs {
        assert!(accepted(&f.status), "{ctx}: unexpected results\n{}", describe(&r));
    }
    for name in vla_loop_proved(tc, level) {
        assert_eq!(*status(&r, name), Status::Proved, "{ctx}: {name}\n{}", describe(&r));
    }
    r
}

/// A variable-length array or an `alloca` block live at a loop head (filled in the loop,
/// handed out or read after it) is proved by induction.
#[test]
fn vla_live_across_a_loop_is_proved() {
    for tc in LOOP_TOOLCHAINS {
        if !tc.builds("vla_loop.c") {
            continue;
        }
        for level in LOOP_LEVELS {
            vla_loop_baseline(tc, level);
        }
    }
}

/// Mutants of `vla_loop.c`: (number, function, whether a path from the entry shows the
/// difference).  The last three differ only three hundred iterations into the loop, beyond
/// any path explored from the entry: the proof by induction must fail for them, and the
/// function is left bounded.
const VLA_LOOP_MUTANTS: &[(u32, &str, bool)] = &[
    (1, "vl_fill", true),       // the last element left unwritten
    (2, "vl_fill", true),       // stores run past the array
    (3, "al_fill_read", true),  // a block of the wrong size
    (4, "al_fill_read", true),  // the wrong value in every element
    (5, "al_join", true),       // a block too short
    (6, "al_join", true),       // the separator overwritten
    (7, "vl_fill", false),      // a wrong element far into the loop
    (8, "al_fill_read", false), // a store to the wrong element far into the loop
    (9, "al_join", false),      // a wrong piece far into the loop
];

fn vla_loop_mutants_are_rejected(tc: &Toolchain) {
    let src = corpus("vla_loop.c");
    if !tc.builds("vla_loop.c") {
        return;
    }
    for level in LOOP_LEVELS {
        let base = vla_loop_baseline(tc, level);
        for &(n, func, shallow) in VLA_LOOP_MUTANTS {
            let r = check(&tc.compile(&src, level, &[&format!("-DMUTANT={n}")]), &src);
            let ctx = format!("vla_loop.c mutant {n} ({func}) with {} at {level}", tc.name);
            let st = status(&r, func);
            if shallow {
                assert!(
                    matches!(st, Status::Mismatch(_)),
                    "{ctx} was not detected\n{}",
                    describe(&r)
                );
            } else {
                assert!(*st != Status::Proved, "{ctx} was proved");
            }
            for f in &r.funcs {
                if f.name != func {
                    assert_eq!(
                        f.status == Status::Proved,
                        *status(&base, &f.name) == Status::Proved,
                        "{ctx}: {} should be unaffected\n{}",
                        f.name,
                        describe(&r)
                    );
                }
            }
        }
    }
}

#[test]
fn vla_loop_mutants_are_rejected_gcc() {
    vla_loop_mutants_are_rejected(&GCC_M0P);
    vla_loop_mutants_are_rejected(&GCC_M4);
}

#[test]
fn vla_loop_mutants_are_rejected_clang() {
    vla_loop_mutants_are_rejected(&CLANG_M0P);
    vla_loop_mutants_are_rejected(&CLANG_M4);
}

// ----- inline assembly --------------------------------------------------------------------------

fn asm_baseline(tc: &Toolchain, level: &str) -> Report {
    let src = corpus("asm.c");
    let r = check(&tc.compile(&src, level, &[]), &src);
    let ctx = format!("asm.c {} {level}", tc.name);
    assert!(r.funcs.len() >= 24, "{ctx}: only {} functions verified", r.funcs.len());
    for f in &r.funcs {
        let detail = f.status.detail();
        let ok = match (f.name.as_str(), &f.status) {
            // Assembly statements in a function the compiler gives a frame: nothing to compare
            // with, and said so.
            ("as_raw", Status::Unsupported(_)) => detail.contains("assembly"),
            ("as_raw", _) => false,
            // A naked function made of assembly: compared instruction by instruction.
            ("as_naked", s) => *s == Status::Proved && f.assembly,
            // A frame slot changes between the two returns of the routine: proved where the
            // slot holds the volatile local at every call (its value at the second return is
            // modelled), not otherwise.
            ("as_try_volatile", Status::Inconclusive(_)) => detail.contains("return"),
            ("as_try_volatile", s) => *s == Status::Proved,
            // Whether the frame is the same at both returns is the compiler's choice.
            (n, Status::Inconclusive(_)) if n.starts_with("as_try") => detail.contains("return"),
            (_, s) => *s == Status::Proved,
        };
        assert!(ok, "{ctx}: unexpected results\n{}", describe(&r));
    }
    r
}

#[test]
fn inline_assembly_is_proved() {
    for tc in TOOLCHAINS {
        if !tc.builds("asm.c") {
            continue;
        }
        for level in LEVELS {
            let r = asm_baseline(tc, level);
            let proved = r.funcs.iter().filter(|f| f.status == Status::Proved).count();
            assert!(
                proved >= 18,
                "asm.c {} {level}: only {proved} proved\n{}",
                tc.name,
                describe(&r)
            );
            // Code written in assembly is not vouched for.
            assert!(
                r.bin_coverage() < 1.0,
                "asm.c {} {level}: assembly counted as verified",
                tc.name
            );
            eprintln!(
                "asm.c {} {level}: {proved} proved, {} inconclusive, {} unsupported",
                tc.name,
                r.funcs
                    .iter()
                    .filter(|f| matches!(f.status, Status::Inconclusive(_)))
                    .count(),
                r.funcs
                    .iter()
                    .filter(|f| matches!(f.status, Status::Unsupported(_)))
                    .count()
            );
        }
    }
}

const ASM_MUTANTS: &[(u32, &str)] = &[
    (1, "as_critical"),     // store moved out of the critical section
    (2, "as_critical"),     // enable and disable swapped
    (3, "as_save_restore"), // wrong value restored
    (4, "as_bkpt"),         // wrong breakpoint number
    (5, "as_svc"),          // wrong service number
    (6, "as_around_call"),  // interrupts enabled before the call instead of after
    (7, "as_wfi"),          // one more event
    (8, "as_disable"),      // one event fewer
    (9, "as_wfe_sev"),      // events reordered
    (10, "as_barriers"),    // another barrier
    (11, "as_inc_atomic"),  // increment without masking
    (12, "as_cond"),        // faults masked instead of interrupts
    (13, "as_set_primask"), // wrong mask on the value written
    (14, "as_try"),         // handler not popped
    (15, "as_try_keep"),    // wrong value on the second return
];

#[test]
fn inline_assembly_mutants_are_rejected() {
    let src = corpus("asm.c");
    for tc in TOOLCHAINS {
        if !tc.builds("asm.c") {
            continue;
        }
        for level in LEVELS {
            let base = asm_baseline(tc, level);
            for &(n, func) in ASM_MUTANTS {
                if *status(&base, func) != Status::Proved {
                    continue;
                }
                let r = check(&tc.compile(&src, level, &[&format!("-DMUTANT={n}")]), &src);
                let ctx = format!("asm.c mutant {n} ({func}) with {} at {level}", tc.name);
                assert!(
                    matches!(status(&r, func), Status::Mismatch(_)),
                    "{ctx} was not detected\n{}",
                    describe(&r)
                );
                for f in &r.funcs {
                    if f.name != func {
                        assert_eq!(f.status.label(), status(&base, &f.name).label(), "{ctx}: {}", f.name);
                    }
                }
            }
        }
    }
}

/// Assembly the front end has no meaning for makes the function unsupported, with the text.
/// (Ordinary instructions have one: the source side executes them.)
#[test]
fn unmodelled_assembly_is_refused() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("vla_asm");
    std::fs::create_dir_all(&dir).unwrap();
    let cases = [
        (
            "int f(int x) { __asm volatile(\"ldr r0, [sp]\"); return x; }",
            "ldr r0, [sp]",
        ),
        (
            "int f(int x) { __asm volatile(\"msr msp, %0\" : : \"r\"(x)); return x; }",
            "msr msp",
        ),
        (
            "int f(int x) { int y; __asm volatile(\"mrs %0, apsr\" : \"=r\"(y)); return y; }",
            "apsr",
        ),
    ];
    for (i, (text, why)) in cases.iter().enumerate() {
        let path = dir.join(format!("asm_refused{i}.c"));
        std::fs::write(&path, text).unwrap();
        let prog = cverif::c::parse_files(&[path], &Default::default()).expect("parse");
        let f = prog.funcs.iter().find(|f| &*f.name == "f").expect("f");
        let reason = f
            .unsupported
            .as_deref()
            .unwrap_or_else(|| panic!("case {i} was accepted"));
        assert!(reason.contains(why), "case {i}: {reason}");
    }
    // A naked function has no C semantics either, but it is verified by identity with its
    // text rather than refused, and its callers see an external function.
    let path = dir.join("asm_naked.c");
    std::fs::write(
        &path,
        "__attribute__((naked)) int f(int x) { __asm volatile(\"bx lr\"); }",
    )
    .unwrap();
    let prog = cverif::c::parse_files(&[path], &Default::default()).expect("parse");
    let f = prog.funcs.iter().find(|f| &*f.name == "f").expect("f");
    assert!(f.opaque && f.unsupported.is_none(), "{:?}", f.unsupported);
}

// ----- endless loops ----------------------------------------------------------------------------

const HANG_MUTANTS: &[(u32, &str)] = &[
    (1, "h_while"),  // wrong argument to the call before the loop
    (2, "h_cond"),   // the loop is missing
    (3, "h_cond"),   // wrong store on the path that returns
    (4, "h_reg"),    // wrong value written to a device register before the loop
    (5, "h_ret"),    // a loop where the source returns
    (6, "h_caller"), // wrong result next to a call that never returns
];

/// `for (;;) {}` is an end of the path that both sides must reach alike; it is not a loop
/// to unroll until the step budget runs out.
#[test]
fn endless_loops_are_proved() {
    let src = corpus("hang.c");
    for tc in TOOLCHAINS {
        if !tc.builds("hang.c") {
            continue;
        }
        for level in LEVELS {
            let r = check(&tc.compile(&src, level, &[]), &src);
            let ctx = format!("hang.c {} {level}", tc.name);
            assert_eq!(r.funcs.len(), 7, "{ctx}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{ctx}: {}\n{}", f.name, describe(&r));
            }
            for &(n, func) in HANG_MUTANTS {
                let r = check(&tc.compile(&src, level, &[&format!("-DMUTANT={n}")]), &src);
                assert!(
                    matches!(status(&r, func), Status::Mismatch(_)),
                    "{ctx}: mutant {n} in {func}\n{}",
                    describe(&r)
                );
            }
        }
    }
}
