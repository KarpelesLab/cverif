//! Inline assembly end to end: the corpus files `asm_inline.c` (every Cortex-M) and `asm_v7m.c`
//! (Cortex-M3/M4) compiled with GCC at every optimisation level, and with clang when it is
//! installed, must be proved function by function; the naked handlers by identity with their
//! asm text; the computational asm must be reported by the lint.  Each `-DMUTANT=n` build
//! (a missing `cpsie`, a store moved out of a critical section, a wrong barrier, a changed
//! naked handler, ...) must be rejected in the function it changes and nowhere else.
//!
//! The tests skip themselves when the compiler they need is not installed.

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

const LEVELS: &[&str] = &["-O0", "-O1", "-O2", "-O3", "-Os", "-Og"];
const GCC: &str = "arm-none-eabi-gcc";
const CLANG: &str = "clang";

fn have(cc: &str) -> bool {
    // (Every ARM object is linked with the GNU ARM tools and libgcc: `support/minilib.rs`.)
    if let Some(why) = toolchain::arm_link_missing() {
        eprintln!("skipping {cc}: {why}");
        return false;
    }
    Command::new(cc)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("asm");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// The options that select the target of `cc` (GCC: `cpu` is a -mcpu value; clang: `cpu` is a
/// target triple prefix).
fn target_args(cc: &str, cpu: &str) -> Vec<String> {
    if cc == GCC {
        vec!["-mthumb".into(), format!("-mcpu={cpu}")]
    } else {
        vec![format!("--target={cpu}-none-eabi"), "-mthumb".into()]
    }
}

/// The directories `cc` searched for `#include <...>` in a compile for `cpu` (what it prints
/// with `-v`), in its order.  cverif is given them, as a compilation database would: without
/// them it reads its own stand-in for `<stdint.h>`, and what the real header defines beyond
/// the standard (a name reserved for the implementation, `__STATIC_FORCEINLINE` among them) is
/// not known.
fn searched(cc: &str, cpu: &str) -> Vec<PathBuf> {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = Command::new(cc)
        .args(target_args(cc, cpu))
        .args(["-ffreestanding", "-E", "-v", "-x", "c", null, "-o", null])
        .output()
        .expect("run the compiler");
    assert!(
        out.status.success(),
        "{cc} -v: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stderr);
    let list = text
        .split_once("#include <...> search starts here:")
        .and_then(|(_, rest)| rest.split_once("End of search list."))
        .unwrap_or_else(|| panic!("{cc} -v names no search list: {text}"))
        .0;
    list.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// The directories searched in the compile that made each object (see `searched`).
static SEARCHED: std::sync::Mutex<Vec<(PathBuf, Vec<PathBuf>)>> = std::sync::Mutex::new(Vec::new());

/// Compile with GCC (`cpu` is a -mcpu value) or clang (`cpu` is a target triple prefix).
fn compile(cc: &str, src: &Path, cpu: &str, level: &str, extra: &[&str]) -> PathBuf {
    let stem = src.file_stem().unwrap().to_string_lossy();
    let tag: String = extra
        .iter()
        .flat_map(|e| e.chars())
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let obj = tmp(&format!("{stem}-{cc}-{cpu}{level}{tag}.o"));
    let partial = obj.with_extension(format!("{}.part", std::process::id()));
    let mut cmd = Command::new(cc);
    cmd.args(target_args(cc, cpu));
    let out = cmd
        .args(["-ffreestanding", "-c", level])
        .args(extra)
        .arg(src)
        .arg("-o")
        .arg(&partial);
    let out = cc_cache::output(out).expect("run the compiler");
    assert!(
        out.status.success(),
        "{cc} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::rename(&partial, &obj).unwrap();
    let dirs = searched(cc, cpu);
    let mut known = SEARCHED.lock().unwrap();
    known.retain(|(o, _)| *o != obj);
    known.push((obj.clone(), dirs));
    obj
}

/// The directories searched in the compile of `obj`.
fn searched_for(obj: &Path) -> Vec<PathBuf> {
    let known = SEARCHED.lock().unwrap();
    known
        .iter()
        .find(|(o, _)| o == obj)
        .map(|(_, d)| d.clone())
        .expect("an object `compile` made")
}

fn check(obj: &Path, src: &Path) -> Report {
    check_with(obj, src, |_| {})
}

/// `check` with cverif's options for the source changed by `adjust` (after the compiler's
/// include directories are added).
fn check_with(obj: &Path, src: &Path, adjust: impl FnOnce(&mut cverif::c::Options) + Send + 'static) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let src = src.to_path_buf();
    let include = searched_for(obj);
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::default().with_target(&image);
            copts.include_dirs.extend(include);
            adjust(&mut copts);
            let prog = cverif::c::parse_files(&[src], &copts).expect("parse C");
            let opts = {
                let mut built = Options::default();
                built.work_limit = 30_000;
                built.time_limit = Duration::from_secs(900);
                built.jobs = 2;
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

const NAKED: &[&str] = &["HardFault_Handler", "PendSV_Handler", "start_first_task"];

/// Every function proved, the naked ones by identity; the lint names exactly `lints`.
fn expect_proved(r: &Report, what: &str, lints: &[&str]) {
    assert!(!r.funcs.is_empty(), "{what}: nothing verified");
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(r));
        if NAKED.contains(&f.name.as_str()) {
            // Assembly without operands is compared instruction by instruction; with
            // operands, by identity with the assembled text.
            assert!(
                f.assembly || f.note.as_deref() == Some("by identity with the asm text"),
                "{what}: {}",
                f.name
            );
        } else {
            assert_eq!(f.note, None, "{what}: {}", f.name);
        }
    }
    assert!(!r.has_mismatch(), "{what}");
    let mut got: Vec<&str> = r.asm_lints.iter().map(|l| l.func.as_str()).collect();
    got.sort_unstable();
    got.dedup();
    let mut want = lints.to_vec();
    want.sort_unstable();
    assert_eq!(got, want, "{what}: lints {:?}", r.asm_lints);
    // The lint does not change the score.
    assert!(r.score() > 50.0, "{what}: score {}", r.score());
}

const ASM_LINTS: &[&str] = &["add_carry", "load_word", "shift_mix", "__REV16"];
const V7M_LINTS: &[&str] = &["field", "__RBIT", "clamp_q7", "clamp_u10"];

#[test]
fn corpus_is_proved_with_gcc() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    for cpu in ["cortex-m0", "cortex-m3", "cortex-m4"] {
        for level in LEVELS {
            let src = corpus("asm_inline.c");
            let r = check(&compile(GCC, &src, cpu, level, &[]), &src);
            expect_proved(&r, &format!("asm_inline.c {cpu} {level}"), ASM_LINTS);
            if cpu != "cortex-m0" {
                let src = corpus("asm_v7m.c");
                let r = check(&compile(GCC, &src, cpu, level, &[]), &src);
                expect_proved(&r, &format!("asm_v7m.c {cpu} {level}"), V7M_LINTS);
            }
        }
    }
}

#[test]
fn corpus_is_proved_with_clang() {
    if !have(CLANG) {
        eprintln!("skipping: {CLANG} not installed");
        return;
    }
    for target in ["armv6m", "armv7m", "armv7em"] {
        for level in ["-O0", "-O1", "-O2", "-Os", "-Oz"] {
            let src = corpus("asm_inline.c");
            let r = check(&compile(CLANG, &src, target, level, &[]), &src);
            expect_proved(&r, &format!("asm_inline.c clang {target} {level}"), ASM_LINTS);
            if target != "armv6m" {
                let src = corpus("asm_v7m.c");
                let r = check(&compile(CLANG, &src, target, level, &[]), &src);
                expect_proved(&r, &format!("asm_v7m.c clang {target} {level}"), V7M_LINTS);
            }
        }
    }
}

/// Each mutant differs from the source in one function, which must be reported as a mismatch;
/// every other function must still be proved.
fn expect_mutants(file: &str, cpus: &[&str], mutants: &[(u32, &str)]) {
    let src = corpus(file);
    for cpu in cpus {
        for level in ["-O0", "-O2", "-Os"] {
            for &(n, func) in mutants {
                let obj = compile(GCC, &src, cpu, level, &[&format!("-DMUTANT={n}")]);
                let r = check(&obj, &src);
                let what = format!("{file} mutant {n} ({func}) {cpu} {level}");
                assert!(r.has_mismatch(), "{what} was not detected\n{}", describe(&r));
                assert_eq!(r.score(), 0.0, "{what}");
                for f in &r.funcs {
                    if f.name == func {
                        assert!(matches!(f.status, Status::Mismatch(_)), "{what}: {:?}", f.status);
                    } else {
                        assert_eq!(
                            f.status,
                            Status::Proved,
                            "{what}: {} affected\n{}",
                            f.name,
                            describe(&r)
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn mutants_are_rejected() {
    if !have(GCC) {
        return;
    }
    expect_mutants(
        "asm_inline.c",
        &["cortex-m0", "cortex-m3"],
        &[
            (1, "crit_increment"),    // missing cpsie
            (2, "crit_increment"),    // store moved out of the critical section
            (3, "crit_add"),          // PRIMASK not restored
            (4, "set_vector_table"),  // dmb instead of dsb
            (5, "pend_switch"),       // barriers swapped
            (6, "svc_add"),           // other supervisor call
            (7, "swap16"),            // rev instead of rev16
            (8, "HardFault_Handler"), // naked handler reads the wrong stack
            (9, "publish"),           // compiler barrier instead of a fence
        ],
    );
    expect_mutants(
        "asm_v7m.c",
        &["cortex-m3"],
        &[
            (1, "raise_basepri"),    // basepri instead of basepri_max
            (2, "kernel_tick"),      // BASEPRI not restored
            (3, "clamp_u10"),        // other saturation
            (4, "PendSV_Handler"),   // r11 not saved
            (5, "start_first_task"), // other svc number
        ],
    );
}

const VFP_M4: &[&str] = &["-mfloat-abi=hard", "-mfpu=fpv4-sp-d16"];
const VFP_M33: &[&str] = &["-mfloat-abi=hard", "-mfpu=fpv5-sp-d16"];
const VFP_M7: &[&str] = &["-mfloat-abi=hard", "-mfpu=fpv5-d16", "-DDOUBLE"];

/// Operands in the registers of the floating-point unit (GCC's ARM constraints `t`, `w`,
/// `x`): `vabs.f32 %0, %1`, the `vcvtr` forms of OpenMV's `fast_roundf` and the like are
/// given their meaning by the instructions, with `float` operands, with integer ones, and
/// with `double` ones where the unit has double precision (#189).
#[test]
fn vfp_register_operands() {
    if !have(GCC) {
        return;
    }
    let src = corpus("asm_vfp.c");
    for (cpu, flags, double) in [
        ("cortex-m4", VFP_M4, false),
        ("cortex-m33", VFP_M33, false),
        ("cortex-m7", VFP_M7, true),
    ] {
        for level in ["-O0", "-O2", "-Os"] {
            let obj = compile(GCC, &src, cpu, level, flags);
            let r = check_with(&obj, &src, move |o| {
                if double {
                    o.defines.push(("DOUBLE".into(), "1".into()));
                }
            });
            let what = format!("asm_vfp.c {cpu} {level}");
            assert_eq!(r.funcs.len(), if double { 17 } else { 13 }, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(&r));
            }
        }
    }
}

/// A binary whose instruction is another one than the source's is a mismatch, in the
/// function changed and nowhere else: rounding toward zero for `vcvtr`, `vneg` for `vabs`,
/// a difference for a sum, the other fused form, a changed word, the other condition.
#[test]
fn vfp_register_operand_mutants_are_rejected() {
    if !have(GCC) {
        return;
    }
    let src = corpus("asm_vfp.c");
    let single: &[(u32, &[&str])] = &[
        (1, &["round_scaled", "norm"]),
        (2, &["scaled_abs", "norm"]),
        (3, &["add"]),
        (4, &["fused"]),
        (5, &["bits"]),
        (6, &["is_less"]),
    ];
    let double: &[(u32, &[&str])] = &[(7, &["d_abs"]), (8, &["d_round"])];
    for (cpu, flags, mutants) in [("cortex-m33", VFP_M33, single), ("cortex-m7", VFP_M7, double)] {
        let with_double = flags.contains(&"-DDOUBLE");
        for level in ["-O0", "-O2"] {
            for &(n, funcs) in mutants {
                let mut extra = flags.to_vec();
                let mutant = format!("-DMUTANT={n}");
                extra.push(&mutant);
                let obj = compile(GCC, &src, cpu, level, &extra);
                let r = check_with(&obj, &src, move |o| {
                    if with_double {
                        o.defines.push(("DOUBLE".into(), "1".into()));
                    }
                });
                let what = format!("asm_vfp.c mutant {n} {cpu} {level}");
                for f in &r.funcs {
                    if funcs.contains(&f.name.as_str()) {
                        assert!(
                            matches!(f.status, Status::Mismatch(_)),
                            "{what}: {} is {:?}",
                            f.name,
                            f.status
                        );
                    } else {
                        assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(&r));
                    }
                }
            }
        }
    }
}

/// clang knows the same constraints for `float` operands.
#[test]
fn vfp_register_operands_with_clang() {
    if !have(CLANG) || !have(GCC) {
        return;
    }
    let src = corpus("asm_vfp.c");
    let flags = ["-mcpu=cortex-m7", "-mfloat-abi=hard", "-mfpu=fpv5-d16", "-DDOUBLE"];
    for level in ["-O0", "-O2"] {
        let obj = compile(CLANG, &src, "armv7em", level, &flags);
        let r = check_with(&obj, &src, |o| o.defines.push(("DOUBLE".into(), "1".into())));
        let what = format!("asm_vfp.c clang {level}");
        assert_eq!(r.funcs.len(), 17, "{what}\n{}", describe(&r));
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(&r));
        }
    }
    let mutant = [
        "-mcpu=cortex-m7",
        "-mfloat-abi=hard",
        "-mfpu=fpv5-d16",
        "-DDOUBLE",
        "-DMUTANT=1",
    ];
    let obj = compile(CLANG, &src, "armv7em", "-O2", &mutant);
    let r = check_with(&obj, &src, |o| o.defines.push(("DOUBLE".into(), "1".into())));
    let f = r.funcs.iter().find(|f| f.name == "round_scaled").unwrap();
    assert!(matches!(f.status, Status::Mismatch(_)), "clang mutant: {:?}", f.status);
}

/// What is given no meaning there is UNSUPPORTED with a reason: a 64-bit integer in a
/// floating-point register, a constraint that leaves the kind of register to the compiler,
/// a `double` named without `%P` (which GCC and clang write differently), the FPSCR.
#[test]
fn vfp_register_operands_without_a_meaning() {
    if !have(GCC) {
        return;
    }
    let src = corpus("asm_vfp_unsupported.c");
    let r = check(&compile(GCC, &src, "cortex-m7", "-O2", &VFP_M7[..2]), &src);
    let expect: &[(&str, Option<&str>)] = &[
        ("wide", Some("neither a 32-bit scalar nor a double")),
        ("either", Some("asm constraint `tr`")),
        ("low_word", Some("written without `%P`")),
        ("status", Some("vmrs")),
        ("plain", None),
    ];
    assert_eq!(r.funcs.len(), expect.len(), "{}", describe(&r));
    for (name, why) in expect {
        let f = r.funcs.iter().find(|f| f.name == *name).unwrap();
        match why {
            None => assert_eq!(f.status, Status::Proved, "{name}"),
            Some(w) => {
                let Status::Unsupported(d) = &f.status else {
                    panic!("{name}: {:?}", f.status)
                };
                assert!(d.contains(w), "{name}: {d}");
            }
        }
    }
}

/// The assembler's encodings of the floating-point instructions an `asm` statement may
/// hold are GNU as's (binutils 2.47, `-mfpu=fpv5-d16`), and decode to what was written.
#[test]
fn vfp_instructions_assemble_as_gnu_as_does() {
    use cverif::thumb::assembler::{Target, assemble, parse};
    use cverif::thumb::decode::decode;
    let table: &[(&str, u32)] = &[
        ("vabs.f32 s1, s2", 0xeef00ac1),
        ("vabs.f64 d3, d4", 0xeeb03bc4),
        ("vneg.f32 s31, s0", 0xeef1fa40),
        ("vsqrt.f64 d15, d1", 0xeeb1fbc1),
        ("vmov.f32 s3, s5", 0xeef01a62),
        ("vmov.f64 d2, d9", 0xeeb02b49),
        ("vadd.f32 s1, s2, s3", 0xee710a21),
        ("vsub.f64 d1, d2, d3", 0xee321b43),
        ("vmul.f32 s30, s29, s28", 0xee2efa8e),
        ("vdiv.f32 s0, s1, s2", 0xee800a81),
        ("vnmul.f32 s4, s5, s6", 0xee222ac3),
        ("vmla.f32 s7, s8, s9", 0xee443a24),
        ("vmls.f64 d7, d8, d9", 0xee087b49),
        ("vnmla.f32 s1, s2, s3", 0xee510a61),
        ("vnmls.f32 s1, s2, s3", 0xee510a21),
        ("vfma.f32 s1, s2, s3", 0xeee10a21),
        ("vfms.f32 s1, s2, s3", 0xeee10a61),
        ("vfnma.f64 d1, d2, d3", 0xee921b43),
        ("vfnms.f32 s1, s2, s3", 0xeed10a21),
        ("vcvt.s32.f32 s1, s2", 0xeefd0ac1),
        ("vcvt.u32.f32 s3, s4", 0xeefc1ac2),
        ("vcvtr.s32.f32 s5, s6", 0xeefd2a43),
        ("vcvtr.u32.f32 s7, s8", 0xeefc3a44),
        ("vcvt.s32.f64 s1, d2", 0xeefd0bc2),
        ("vcvtr.u32.f64 s9, d10", 0xeefc4b4a),
        ("vcvt.f32.s32 s1, s2", 0xeef80ac1),
        ("vcvt.f32.u32 s3, s4", 0xeef81a42),
        ("vcvt.f64.s32 d1, s5", 0xeeb81be2),
        ("vcvt.f64.u32 d2, s7", 0xeeb82b63),
        ("vcvt.f64.f32 d3, s9", 0xeeb73ae4),
        ("vcvt.f32.f64 s11, d4", 0xeef75bc4),
        ("vmov r3, s5", 0xee123a90),
        ("vmov s6, r12", 0xee03ca10),
        ("vcmp.f32 s1, s2", 0xeef40a41),
        ("vcmpe.f64 d1, d2", 0xeeb41bc2),
        ("vcmp.f32 s3, #0", 0xeef51a40),
        ("vcmpe.f32 s4, #0.0", 0xeeb52ac0),
        ("vmrs APSR_nzcv, fpscr", 0xeef1fa10),
        ("vrintr.f32 s1, s2", 0xeef60a41),
        ("vrintz.f64 d1, d2", 0xeeb61bc2),
        ("vrintx.f32 s3, s4", 0xeef71a42),
        ("vrinta.f32 s1, s2", 0xfef80a41),
        ("vrintn.f64 d3, d4", 0xfeb93b44),
        ("vrintp.f32 s5, s6", 0xfefa2a43),
        ("vrintm.f32 s7, s8", 0xfefb3a44),
        ("vcvta.s32.f32 s1, s2", 0xfefc0ac1),
        ("vcvtn.u32.f32 s3, s4", 0xfefd1a42),
        ("vcvtp.s32.f64 s5, d6", 0xfefe2bc6),
        ("vcvtm.u32.f32 s7, s8", 0xfeff3a44),
        ("vmaxnm.f32 s1, s2, s3", 0xfec10a21),
        ("vminnm.f64 d1, d2, d3", 0xfe821b43),
        ("vmov.f32 s0, s0", 0xeeb00a40),
    ];
    for &(text, word) in table {
        let stmts = parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        let code = assemble(&stmts, 0x1000, Target::V7M, &|_| None).unwrap_or_else(|e| panic!("{text}: {e}"));
        let got = code.bytes[..4]
            .chunks(2)
            .fold(0u32, |w, h| w << 16 | u16::from_le_bytes([h[0], h[1]]) as u32);
        assert_eq!(got, word, "{text}: {got:#010x}");
        let insn = decode(&code.bytes, 0x1000, false).unwrap_or_else(|| panic!("{text}: not decoded"));
        let (shown, want) = (insn.op.to_string().to_ascii_lowercase(), text.to_ascii_lowercase());
        let words = |s: &str| {
            s.replace(',', " ")
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        if !text.contains('#') {
            assert_eq!(words(&shown), words(&want), "{text}: decoded as {shown}");
        }
    }
    // Not a register of the unit, a register of the wrong format, a form that is not modelled.
    for text in [
        "vabs.f32 s32, s0",
        "vabs.f64 d16, d0",
        "vabs.f32 d0, d1",
        "vadd.f64 d0, d1, s2",
        "vcvt.s32.f32 d0, s1",
        "vabs s0, s1",
        "vldr s0, [r0]",
        "vmov r0, r1, d0",
    ] {
        let assembled = parse(text).and_then(|s| assemble(&s, 0x1000, Target::V7M, &|_| None));
        assert!(assembled.is_err(), "{text} was assembled");
    }
}

/// What cannot be given a meaning is UNSUPPORTED with a reason, and only there.
#[test]
fn unmodellable_asm_is_unsupported() {
    if !have(GCC) {
        return;
    }
    let src = corpus("asm_unsupported.c");
    let r = check(&compile(GCC, &src, "cortex-m3", "-O2", &[]), &src);
    let expect: &[(&str, Option<&str>)] = &[
        ("read_sp", Some("uses sp, lr or pc")),
        // (Issue #246: not "no encoding for this target", which is what the assembler
        // says of the wide form without Thumb-2, the last reading of the text tried.)
        ("read_sp_wide", Some("`mov.w r0, sp` uses sp, lr or pc")),
        ("set_lr", Some("uses sp, lr or pc")),
        ("set_saved_lr", None),
        ("set_psp", Some("switching stacks is not modelled")),
        ("external_branch", Some("unknown symbol `some_function`")),
        ("exclusive", Some("exclusive access instructions are not modelled")),
        ("with_goto", Some("asm goto is not modelled")),
        ("wide_operand", Some("operand modifier `%Q` is not modelled")),
        (
            "peripheral",
            Some("inline asm reads the peripheral register at 0x40000000"),
        ),
        ("naked_with_c", Some("naked function with C statements")),
        ("plain", None),
    ];
    assert_eq!(r.funcs.len(), expect.len(), "{}", describe(&r));
    for (name, why) in expect {
        let f = r.funcs.iter().find(|f| f.name == *name).unwrap();
        match why {
            None => assert_eq!(f.status, Status::Proved, "{name}"),
            Some(w) => {
                let Status::Unsupported(d) = &f.status else {
                    panic!("{name}: {:?}", f.status)
                };
                assert!(d.contains(w), "{name}: {d}");
            }
        }
    }
}

/// #288. The event is a write to the inactive stack register. No
/// inference about the active stack follows from the machine code.
#[test]
fn inactive_psp_requires_privileged_msp() {
    let check = |body: &str, code: &[u16], assume: bool| {
        let bytes: Vec<_> = code.iter().flat_map(|x| x.to_le_bytes()).collect();
        let mut image = Image::from_raw(&bytes, 0x8000, "00008000 T f\n").unwrap();
        image.profile = image.profile.declared(Some("cortex-m3"), None).unwrap();
        let source = format!("void f(unsigned top) {{ {body} }}");
        let p = cverif::c::parse_text("f.c", &source, &cverif::c::Options::for_image(&image)).unwrap();
        let mut opts = Options::default();
        opts.limits.strict_stack = true;
        opts.privileged_msp = assume;
        let mut r = verify(&p, &image, &opts);
        assert_eq!(r.funcs.len(), 1, "{source}\n{}", describe(&r));
        r.funcs.remove(0)
    };
    let set = r#"__asm volatile ("msr psp, %0" :: "r"(top));"#;
    let code = [0xf380, 0x8809, 0x4770]; // msr psp, r0; bx lr
    let unknown = check(set, &code, false);
    assert!(matches!(unknown.status, Status::Unsupported(_)));
    assert!(unknown.assumes.is_empty());
    // The same restriction applies if only the binary writes PSP.
    assert!(matches!(check("", &code, false).status, Status::Unsupported(_)));
    let established = check(set, &code, true);
    assert_eq!(established.status, Status::Proved);
    assert!(established.assumes.iter().any(|a| a.contains("MSP active")));
    // A real frame is still on MSP. Save r4 and LR, write PSP, restore the frame.
    let framed = [0xb510, 0xf380, 0x8809, 0xbd10];
    assert_eq!(check(set, &framed, true).status, Status::Proved);
    let plain = check("", &[0x4770], true);
    assert_eq!(plain.status, Status::Proved);
    assert!(plain.assumes.is_empty());

    for wrong in [
        &[0x3004, 0xf380, 0x8809, 0x4770][..],     // top + 4
        &[0xf380, 0x8810, 0x4770],                 // PRIMASK
        &[0x4770],                                 // omitted
        &[0xf380, 0x8809, 0xf380, 0x8809, 0x4770], // repeated
    ] {
        let f = check(set, wrong, true);
        assert!(matches!(f.status, Status::Mismatch(_)), "{wrong:x?}: {:?}", f.status);
        assert!(f.assumes.iter().any(|a| a.contains("MSP active")));
    }
    let ordered = format!(r#"{set} __asm volatile("isb"); {set}"#);
    let two = [0xf380, 0x8809, 0xf3bf, 0x8f6f, 0xf380, 0x8809, 0x4770];
    assert_eq!(check(&ordered, &two, true).status, Status::Proved);
    let moved = [0xf3bf, 0x8f6f, 0xf380, 0x8809, 0xf380, 0x8809, 0x4770];
    assert!(matches!(check(&ordered, &moved, true).status, Status::Mismatch(_)));
    for (reg, dest) in [("msp", 0x8808), ("control", 0x8814)] {
        let write = [0xf380, dest, 0x4770];
        assert!(matches!(check(set, &write, true).status, Status::Unsupported(_)));
        assert!(matches!(
            check(&set.replace("psp", reg), &code, true).status,
            Status::Unsupported(_)
        ));
    }
    for (insn, encoding) in [("svc 0", 0xdf00), ("bkpt 0", 0xbe00)] {
        let first = format!(r#"__asm volatile("{insn}");"#);
        let later = [encoding, 0xf380, 0x8809, 0x4770];
        // The source and the binary each lose the entry guarantee.
        for body in [format!("{first} {set}"), first] {
            let f = check(&body, &later, true);
            assert!(matches!(f.status, Status::Unsupported(_)), "{body}: {:?}", f.status);
        }
    }
}

/// Compile and preprocess the CMSIS startup example from #288.
#[test]
fn cmsis_set_psp_on_privileged_msp() {
    if !have(GCC) {
        return;
    }
    let dir = tmp(&format!("cmsis-psp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(corpus("asm_cmsis.h"), dir.join("asm_cmsis.h")).unwrap();
    std::fs::write(
        dir.join("init.c"),
        r#"#include "asm_cmsis.h"
void init_process_stack(uint32_t top) { __set_PSP(top); }
extern void opaque(void);
void after_call(uint32_t top) { opaque(); __set_PSP(top); }
"#,
    )
    .unwrap();
    for args in [vec!["-c", "-o", "init.o"], vec!["-E", "-P", "-o", "expanded.c"]] {
        let out = Command::new(GCC)
            .current_dir(&dir)
            .args([
                "-std=gnu11",
                "-mcpu=cortex-m3",
                "-mthumb",
                "-ffreestanding",
                "-Os",
                "init.c",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    for (on, flags) in [
        (false, vec![]),
        (true, vec!["--assume", "privileged-msp"]),
        (
            false,
            vec!["--assume", "privileged-msp", "--no-assume", "privileged-msp"],
        ),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .current_dir(&dir)
            .args([
                "-std=gnu11",
                "-ffreestanding",
                "--compiler",
                "gcc-16.2.1",
                "--cpu",
                "cortex-m3",
                "--strict-stack",
                "-j",
                "1",
            ])
            .args(flags)
            .args(["--json", "report.json", "init.o", "expanded.c"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8(out.stdout).unwrap();
        let json = std::fs::read_to_string(dir.join("report.json")).unwrap();
        let entry = text.lines().find(|s| s.contains("init_process_stack")).unwrap();
        assert!(entry.starts_with(if on { "PROVED " } else { "UNSUPPORTED " }), "{text}");
        assert_eq!(entry.contains("assuming privileged execution"), on, "{text}");
        assert_eq!(json.contains(r#""name":"privileged-msp""#), on, "{text}");
        assert_eq!(json.contains(r#""assumes":["privileged execution"#), on, "{text}");
        let after = text.lines().find(|s| s.contains("after_call")).unwrap();
        assert!(after.starts_with("UNSUPPORTED "), "{text}");
        if on {
            assert!(after.contains("privilege or active stack is no longer known"), "{text}");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// Issue #310. Reading a register supplied by the environment cannot be
/// expressed as plain C arithmetic. A C operand or a scratch register
/// written inside the statement, on the other hand, can be.
#[test]
fn asm_lint_needs_explicit_inputs() {
    for reg in ["r9", "R9", "sb"] {
        let src = format!(
            r#"unsigned f(void) {{
            unsigned out;
            __asm__ volatile("mov %0, {reg}" : "=r"(out));
            return out;
        }}"#
        );
        let r = report_of(&src, &[0x4648, 0x4770]); // mov r0, r9; bx lr
        assert!(r.asm_lints.is_empty(), "{src}: {:?}", r.asm_lints);
    }
    for (text, code) in [
        // r1 would coincide with a placeholder for the C input.
        ("mov %0, r1", &[0x4608, 0x4770][..]),
        ("add %0, %1, r9", &[0x4448, 0x4770]),
        // The branch can skip the write to r3.
        (
            "cbz %1, 1f; mov r3, %1; 1: mov %0, r3",
            &[0xb100, 0x4603, 0x4618, 0x4770],
        ),
    ] {
        let src = format!(
            r#"unsigned f(unsigned x) {{
            unsigned out;
            __asm__("{text}" : "=r"(out) : "r"(x) : "r3");
            return out;
        }}"#
        );
        let r = report_of(&src, code);
        assert!(r.asm_lints.is_empty(), "{src}: {:?}", r.asm_lints);
    }
    for asm in [
        r#""mov %0, %1" : "=r"(out) : "r"(x)"#,
        r#""mov r3, %1; mov %0, r3" : "=r"(out) : "r"(x) : "r3""#,
        r#""mov %0, %0" : "=r"(out) : "0"(x)"#,
        r#""mov %0, %0" : "+r"(out)"#,
    ] {
        let src = format!("unsigned f(unsigned x) {{ unsigned out = x; __asm__({asm}); return out; }}");
        let r = report_of(&src, &[0x4600, 0x4770]); // mov r0, r0; bx lr
        assert_eq!(r.funcs[0].status, Status::Proved, "{src}");
        assert_eq!(r.asm_lints.len(), 1, "{src}");
    }
}

/// The JSON report carries the lint and the identity note.
#[test]
fn json_has_lints_and_notes() {
    if !have(GCC) {
        return;
    }
    let src = corpus("asm_inline.c");
    let obj = compile(GCC, &src, "cortex-m3", "-O2", &[]);
    let r = check(&obj, &src);
    let image = Image::from_elf(&minilib::read(&obj)).unwrap();
    let j = cverif::report::json(&r, &image, "asm.o");
    assert!(j.contains("\"asm_lints\": ["), "{j}");
    assert!(j.contains("\"message\":\"inline asm could be written in C\""));
    assert!(j.contains("\"function\":\"add_carry\""));
    assert!(j.contains("\"suggestion\":\"__builtin_bswap32(x) rotated by 16"));
    assert!(j.contains("\"assembly\":true") || j.contains("\"note\":\"by identity with the asm text\""));
}

/// A real CMSIS `cmsis_gcc.h` (set `CMSIS_INCLUDE` to its directory) parses and its
/// intrinsics are proved.
#[test]
fn real_cmsis_header() {
    let Ok(dir) = std::env::var("CMSIS_INCLUDE") else {
        eprintln!("skipping: CMSIS_INCLUDE not set");
        return;
    };
    if !have(GCC) {
        return;
    }
    let src = tmp("cmsis_use.c");
    std::fs::write(
        &src,
        "#include <stdint.h>\n#include \"cmsis_gcc.h\"\nuint32_t g;\nvolatile uint32_t v;\n\
         void crit(void) { __disable_irq(); g++; __enable_irq(); }\n\
         uint32_t pm(void) { uint32_t p = __get_PRIMASK(); __disable_irq(); g += 2; __set_PRIMASK(p); return p; }\n\
         void bar(void) { v = 1; __DSB(); __ISB(); __DMB(); }\n\
         void idle(void) { if (!v) __WFI(); __NOP(); __SEV(); }\n\
         uint32_t rev(uint32_t x) { return __REV(x) ^ __REV16(x); }\n\
         uint32_t regs(void) { __set_CONTROL(__get_CONTROL() | 1); return __get_PSP() + __get_MSP() + __get_IPSR(); }\n",
    )
    .unwrap();
    for cpu in ["cortex-m0", "cortex-m4"] {
        let obj = compile(GCC, &src, cpu, "-O2", &[&format!("-I{dir}")]);
        let image = Image::from_elf(&minilib::read(&obj)).unwrap();
        let mut copts = cverif::c::Options::default().with_target(&image);
        copts.include_dirs.push(PathBuf::from(&dir));
        copts.include_dirs.extend(searched_for(&obj));
        let prog = cverif::c::parse_files(std::slice::from_ref(&src), &copts).expect("parse cmsis_gcc.h");
        let r = verify(&prog, &image, &Options::default());
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{cpu} {}: {}", f.name, f.status.detail());
        }
    }
}

/// #159. The handler can both observe the initializer and change the
/// array. Check each change of source against the same GCC object.
#[test]
fn svc_local_array() {
    if !have(GCC) {
        return;
    }
    let source = r#"
        unsigned sample(unsigned x) {
            unsigned pair[2] = {x, 7};
            register unsigned *p __asm__("r0") = pair;
            __asm__ volatile("svc #2" : "+r"(p) : : "memory");
            return pair[1];
        }
    "#;
    let src = tmp("svc_local.c");
    std::fs::write(&src, source).unwrap();
    for cpu in ["cortex-m0", "cortex-m3"] {
        let obj = compile(GCC, &src, cpu, "-Os", &[]);
        let report = check(&obj, &src);
        assert_eq!(report.funcs.len(), 1);
        assert_eq!(report.funcs[0].status, Status::Proved, "{cpu}");
        let changed = tmp("svc_changed.c");
        for altered in [
            source.replace("{x, 7}", "{x, 8}"),
            source.replace("return pair[1]", "return 7"),
            source.replace("= pair;", "= pair + 1;"),
        ] {
            std::fs::write(&changed, &altered).unwrap();
            let r = check(&obj, &changed);
            let status = &r.funcs[0].status;
            assert!(matches!(status, Status::Mismatch(_)), "{cpu}: {altered} -> {status:?}");
        }
        // Without the memory clobber no escaped object is recorded.
        std::fs::write(&changed, source.replace(r#" : : "memory""#, "")).unwrap();
        let r = check(&obj, &changed);
        assert!(
            matches!(r.funcs[0].status, Status::Unsupported(_)),
            "{cpu}: {}",
            describe(&r)
        );
    }
}

/// #185. A supervisor call that is given the address of a local, as a system call wrapper
/// passes a buffer: the handler sees the whole object and may write it.
const SVC_ESCAPE: &str = r#"
#ifndef MUT
#define MUT 0
#endif
static inline unsigned syscall1(unsigned id, void *arg)
{
    register unsigned r0 asm("r0") = id;
    register void *r1 asm("r1") = arg;
    asm volatile("svc #1" : "+r"(r0) : "r"(r1) : "memory");
    return r0;
}
static inline unsigned syscall2(unsigned id, void *arg, void *arg2)
{
    register unsigned r0 asm("r0") = id;
    register void *r1 asm("r1") = arg;
    register void *r2 asm("r2") = arg2;
    asm volatile("svc #1" : "+r"(r0) : "r"(r1), "r"(r2) : "memory");
    return r0;
}
static inline unsigned sys0(unsigned id)
{
    register unsigned r0 asm("r0") = id;
    asm volatile("svc #3" : "+r"(r0) : : "memory");
    return r0;
}
struct pad { char c; unsigned x; short s; };

/* The function of the issue. */
unsigned demo(unsigned a, unsigned b)
{
    unsigned local = MUT == 2 ? a + 1 : a;
#if MUT == 3
    unsigned keep = local;
#endif
    unsigned s = syscall1(7, &local);
#if MUT == 1
    return s + (unsigned)((int)local / (int)(b | 1u));
#elif MUT == 3
    return s + keep / (b | 1u);
#else
    return s + local / (b | 1u);
#endif
}
/* A pointer into the middle of an array hands over the whole array. */
unsigned mid_array(unsigned a, unsigned b)
{
    unsigned arr[4] = {MUT == 5 ? a + 1 : a, b, a + b, 3};
    unsigned s = syscall1(7, &arr[MUT == 4 ? 1 : 2]);
    return s + (MUT == 6 ? a : arr[0]) + arr[1] * arr[3] + arr[2];
}
/* A pointer to a member hands over the structure; its padding holds anything. */
unsigned padded(unsigned a, unsigned b)
{
    struct pad p;
    p.c = (char)a; p.x = b; p.s = (short)(MUT == 7 ? a ^ b ^ 1 : a ^ b);
    unsigned s = syscall1(7, &p.x);
    return s + p.c + p.x + p.s;
}
unsigned two_locals(unsigned a, unsigned b)
{
    unsigned x = a, y = b;
#if MUT == 8
    unsigned s = syscall2(9, &y, &x);
#elif MUT == 9
    unsigned s = syscall2(9, &x, &x);
#else
    unsigned s = syscall2(9, &x, &y);
#endif
    return s + x - (MUT == 10 ? b : y);
}
/* A later supervisor call that is given no pointer still reaches the local. */
unsigned stays_escaped(unsigned a, unsigned b)
{
    unsigned x = a;
    unsigned s = syscall1(7, &x);
#if MUT == 11
    unsigned t = x + b;
    s += sys0(4);
    return s + t;
#else
    x += MUT == 12 ? b + 1 : b;
    s += sys0(4);
    return s + x;
#endif
}
/* The handler may return the pointer it was given. */
unsigned returned(unsigned a)
{
    unsigned x = a;
    unsigned *p = (unsigned *)syscall1(7, &x);
#if MUT == 13
    unsigned t = x;
    *p = 5;
    return t;
#else
    *p = 5;
    return x;
#endif
}
"#;

/// The builds `svc_escape.c` is checked with: GCC for ARMv7-M and the issue's core, clang.
fn svc_escape_builds() -> Vec<(&'static str, &'static str, &'static str)> {
    let mut builds = vec![
        (GCC, "cortex-m3", "-O0"),
        (GCC, "cortex-m3", "-O2"),
        (GCC, "cortex-m35p+nodsp", "-Os"),
    ];
    if have(CLANG) {
        builds.push((CLANG, "thumbv7m", "-Os"));
    }
    builds
}

/// #185. Every function of `SVC_ESCAPE` is proved: the local is matched with its stack slot,
/// its bytes are compared at the instruction and are unknown after it.
#[test]
fn svc_with_the_address_of_a_local_is_proved() {
    if !have(GCC) {
        return;
    }
    let src = tmp("svc_escape.c");
    std::fs::write(&src, SVC_ESCAPE).unwrap();
    for (cc, cpu, level) in svc_escape_builds() {
        let r = check(&compile(cc, &src, cpu, level, &[]), &src);
        assert!(r.funcs.iter().any(|f| f.name == "demo"), "{cc} {cpu} {level}");
        for f in &r.funcs {
            assert_eq!(
                f.status,
                Status::Proved,
                "{cc} {cpu} {level} {}: {}",
                f.name,
                f.status.detail()
            );
        }
    }
}

/// #185. A binary that differs around such a supervisor call is a `MISMATCH` in the function
/// it changes: a signed division after the call (1), another value stored in the local before
/// it (2), the local's old value used after it (3), a pointer to another element (4), another
/// value in an element the pointer does not point to (5), an element not read again (6),
/// another value in a member next to the one pointed to (7), the two pointers exchanged (8),
/// one local passed twice (9), the second local not read again (10), a local not stored (11)
/// or stored with another value (12) before a later call that is given no pointer, and a
/// local not read again after a store through the pointer the handler returned (13).
#[test]
fn svc_with_the_address_of_a_local_mutants_are_rejected() {
    if !have(GCC) {
        return;
    }
    let src = tmp("svc_escape_mutant.c");
    std::fs::write(&src, SVC_ESCAPE).unwrap();
    let mutants = [
        (1, "demo"),
        (2, "demo"),
        (3, "demo"),
        (4, "mid_array"),
        (5, "mid_array"),
        (6, "mid_array"),
        (7, "padded"),
        (8, "two_locals"),
        (9, "two_locals"),
        (10, "two_locals"),
        (11, "stays_escaped"),
        (12, "stays_escaped"),
        (13, "returned"),
    ];
    for (cc, cpu, level) in svc_escape_builds() {
        for (n, name) in mutants {
            let r = check(&compile(cc, &src, cpu, level, &[&format!("-DMUT={n}")]), &src);
            for f in &r.funcs {
                if f.name == name {
                    assert!(
                        matches!(f.status, Status::Mismatch(_)),
                        "{cc} {cpu} {level} mutant {n}: {}\n{}",
                        f.status.detail(),
                        describe(&r)
                    );
                } else {
                    assert_eq!(f.status, Status::Proved, "{cc} {cpu} {level} mutant {n}: {}", f.name);
                }
            }
        }
    }
}

/// #185. Without a `memory` clobber the statement declares that the handler reads and writes
/// no memory: GCC leaves the local unstored. A local first handed out by such a statement is
/// `UNSUPPORTED`, and the message names the local and the clobber; one an earlier call was
/// given is where that call found it.
#[test]
fn svc_with_the_address_of_a_local_needs_the_memory_clobber() {
    if !have(GCC) {
        return;
    }
    let src = tmp("svc_noclobber.c");
    std::fs::write(
        &src,
        r#"
static inline unsigned sys(unsigned id, void *arg)
{
    register unsigned r0 asm("r0") = id;
    register void *r1 asm("r1") = arg;
    asm volatile("svc #1" : "+r"(r0) : "r"(r1));
    return r0;
}
extern unsigned ext(unsigned *);
unsigned first(unsigned a, unsigned b)
{
    unsigned local = a;
    unsigned s = sys(7, &local);
    return s + local + b;
}
unsigned placed(unsigned a, unsigned b)
{
    unsigned x = a;
    unsigned s = ext(&x);
    s += sys(7, &x);
    return s + x + b;
}
"#,
    )
    .unwrap();
    for (cc, cpu, level) in svc_escape_builds() {
        if level == "-O0" {
            // (not inlined: the statement is given a parameter of its function)
            continue;
        }
        let r = check(&compile(cc, &src, cpu, level, &[]), &src);
        let status = |name: &str| &r.funcs.iter().find(|f| f.name == name).unwrap().status;
        let Status::Unsupported(why) = status("first") else {
            panic!("{cc} {cpu} {level}\n{}", describe(&r));
        };
        assert!(
            why.contains("the address of local first.local") && why.contains("without a \"memory\" clobber"),
            "{cc} {cpu} {level}: {why}"
        );
        assert_eq!(
            *status("placed"),
            Status::Proved,
            "{cc} {cpu} {level}\n{}",
            describe(&r)
        );
    }
}

/// ARMv8-M's stack limit registers (CMSIS `__set_MSPLIM`, `__get_PSPLIM`, as a startup
/// routine sets them) are special registers like the others: an `msr` / `mrs` of them is an
/// event of the binary's matched with the source's.  A write to the other one is a
/// difference.
#[test]
fn stack_limit_registers() {
    if !have(GCC) {
        return;
    }
    let src = tmp("stack_limit.c");
    std::fs::write(
        &src,
        "#if MUTANT == 1\n#define LIM \"psplim\"\n#else\n#define LIM \"msplim\"\n#endif\n\
         void set_msplim(unsigned v) { __asm volatile (\"msr \" LIM \", %0\" :: \"r\" (v) : \"memory\"); }\n\
         unsigned get_psplim(void) { unsigned v; __asm volatile (\"mrs %0, psplim\" : \"=r\" (v)); return v + 1; }\n",
    )
    .unwrap();
    for cpu in ["cortex-m33", "cortex-m23"] {
        let r = check(&compile(GCC, &src, cpu, "-O2", &[]), &src);
        assert!(
            r.funcs.len() == 2 && r.funcs.iter().all(|f| f.status == Status::Proved),
            "{cpu}\n{}",
            describe(&r)
        );
        let r = check(&compile(GCC, &src, cpu, "-O2", &["-DMUTANT=1"]), &src);
        let f = r.funcs.iter().find(|f| f.name == "set_msplim").unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{cpu}\n{}", describe(&r));
    }
}

/// An immediate written as an expression (`#~7`, as in Trezor core's `ensure_thread_mode`) is
/// evaluated as GNU as does; another value is a difference.
#[test]
fn immediate_expressions() {
    if !have(GCC) {
        return;
    }
    let src = tmp("imm_expr.c");
    std::fs::write(
        &src,
        "#if MUTANT == 1\n#define MASK \"#~3\"\n#else\n#define MASK \"#~7\"\n#endif\n\
         unsigned clear_low(unsigned x) { __asm volatile (\"AND %0, %0, \" MASK : \"+r\" (x)); return x; }\n\
         unsigned shifted(unsigned x) { __asm (\"add %0, %0, #(1 << 4) | 3\" : \"+r\" (x)); return x; }\n",
    )
    .unwrap();
    for level in ["-O0", "-O2"] {
        let r = check(&compile(GCC, &src, "cortex-m3", level, &[]), &src);
        assert!(
            r.funcs.len() == 2 && r.funcs.iter().all(|f| f.status == Status::Proved),
            "{level}\n{}",
            describe(&r)
        );
        let r = check(&compile(GCC, &src, "cortex-m3", level, &["-DMUTANT=1"]), &src);
        let f = r.funcs.iter().find(|f| f.name == "clear_low").unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{level}\n{}", describe(&r));
    }
}

/// A CMSIS 3 style core header (`cmsis_core/core_sc.h`, in the shape of the core_sc000.h and
/// core_cm0.h that SDKs such as Ledger's vendor) used as an SDK application does: compiler
/// detection with armcc's embedded assembler functions and named register variables in the
/// branches not taken, `#warning`s, include guards on reserved names, bit-field register
/// unions, `volatile const` register blocks, `__IO` also defined on the command line,
/// always_inline functions of `mrs` / `msr` / `cps` / barriers without clobbers.  Built as
/// such an SDK builds (`-std=gnu99`, clang with `-fropi`), every function is proved but those
/// that read the flags the compiler's code left (`mrs apsr`) or switch stacks (`msr msp`),
/// which have no meaning to verify; each mutant is a difference in the functions it changes.
const CMSIS_CORE_UNSUPPORTED: &[(&str, &str)] = &[
    ("flags", "`MRS r0, apsr`: instruction is not modelled"),
    ("set_msp", "switching stacks is not modelled"),
];

/// The object of `cmsis_core/app.c` built by `cc` at `level` as mutant `mutant` (0: none),
/// with the build's options cverif is to be told where the image does not record them
/// (clang's), as `--options` gives them: the mutant's `-D` is not among them.
fn cmsis_core_build(cc: &str, level: &str, mutant: u32) -> (PathBuf, PathBuf, Option<Vec<String>>) {
    let dir = corpus("cmsis_core");
    let src = dir.join("app.c");
    let inc = format!("-I{}", dir.display());
    let m = format!("-DMUTANT={mutant}");
    let mut extra = vec!["-g", "-std=gnu99", "-D__IO=volatile", inc.as_str()];
    let (cpu, told) = if cc == GCC {
        ("cortex-m0", None)
    } else {
        extra.push("-fropi");
        let mut cl: Vec<String> = target_args(cc, "armv6m");
        cl.extend(["-ffreestanding", "-c", level].map(String::from));
        cl.extend(extra.iter().map(|s| s.to_string()));
        ("armv6m", Some(cl))
    };
    extra.push(m.as_str());
    (compile(cc, &src, cpu, level, &extra), src, told)
}

fn cmsis_core_check(obj: &Path, src: &Path, told: Option<Vec<String>>) -> Report {
    let dir = corpus("cmsis_core");
    check_with(obj, src, move |o| {
        o.include_dirs.insert(0, dir);
        o.defines.push(("__IO".into(), "volatile".into()));
        o.command_line = told;
    })
}

/// The functions of `cmsis_core/app.c`.
const CMSIS_CORE_APP: &[&str] = &[
    "irq_save",
    "irq_restore",
    "irq_on",
    "crit_inc",
    "nvic_enable",
    "nvic_prio",
    "tick_setup",
    "partno",
    "vtor",
    "sfcr_key",
    "actlr",
    "pending",
    "pendsv",
    "calib",
    "mpu_region",
    "mpu_regions",
    "isr_number",
    "spsel",
    "control_bits",
    "swap32",
    "swap16",
    "swap16s",
    "psp",
    "idle",
    "reset",
    "version",
    "flags",
    "set_msp",
];

/// Every function of the application there, and every function proved but those of
/// `CMSIS_CORE_UNSUPPORTED`, which are UNSUPPORTED with their reason, and those of `mutated`
/// (a mutant: the functions it changes, and those of the header it changes, which have code
/// of their own at -O0), of which one at least is a difference, and each one that is there
/// where everything is inlined (`inlined`).
fn expect_cmsis_core(r: &Report, what: &str, mutated: &[&str], inlined: bool) {
    for name in CMSIS_CORE_APP {
        assert!(
            r.funcs.iter().any(|f| f.name == *name),
            "{what}: {name} missing\n{}",
            describe(r)
        );
    }
    if !mutated.is_empty() {
        assert!(r.has_mismatch(), "{what} was not detected\n{}", describe(r));
    }
    for f in &r.funcs {
        if mutated.contains(&f.name.as_str()) {
            assert!(
                !inlined || matches!(f.status, Status::Mismatch(_)),
                "{what}: {} {:?}",
                f.name,
                f.status
            );
        } else if let Some((_, why)) = CMSIS_CORE_UNSUPPORTED.iter().find(|(n, _)| *n == f.name) {
            let Status::Unsupported(d) = &f.status else {
                panic!("{what}: {}: {:?}", f.name, f.status)
            };
            assert!(d.contains(why), "{what}: {}: {d}", f.name);
        } else {
            assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(r));
        }
    }
}

#[test]
fn cmsis_core_header_is_proved() {
    for cc in [GCC, CLANG] {
        if !have(cc) {
            continue;
        }
        let levels: &[&str] = if cc == GCC {
            &["-O0", "-Os", "-O2"]
        } else {
            &["-O0", "-Os", "-Oz"]
        };
        for level in levels {
            let (obj, src, told) = cmsis_core_build(cc, level, 0);
            let r = cmsis_core_check(&obj, &src, told);
            expect_cmsis_core(&r, &format!("cmsis_core {cc} {level}"), &[], false);
        }
    }
}

#[test]
fn cmsis_core_mutants_are_rejected() {
    let mutants: &[(u32, &[&str])] = &[
        // cpsid for cpsie in the header
        (1, &["irq_on", "__enable_irq"]),
        // PRIMASK restored with the mask set
        (2, &["irq_restore", "crit_inc", "__set_PRIMASK"]),
        // reload value not decremented
        (3, &["tick_setup", "SysTick_Config"]),
        // barrier before the reset request left out
        (4, &["reset", "NVIC_SystemReset"]),
        // clear-enable register for set-enable
        (5, &["nvic_enable"]),
        // rev for rev16
        (6, &["swap16", "__REV16"]),
        // increment out of the critical section
        (7, &["crit_inc"]),
        // dmb for dsb
        (8, &["mpu_region", "reset", "__DSB", "NVIC_SystemReset"]),
        // another bit-field of the union
        (9, &["spsel"]),
    ];
    for cc in [GCC, CLANG] {
        if !have(cc) {
            continue;
        }
        for level in ["-O0", "-Os"] {
            for &(n, funcs) in mutants {
                let (obj, src, told) = cmsis_core_build(cc, level, n);
                let r = cmsis_core_check(&obj, &src, told);
                let what = format!("cmsis_core {cc} {level} mutant {n}");
                expect_cmsis_core(&r, &what, funcs, level != "-O0");
            }
        }
    }
}

/// Without the toolchain's include directories cverif reads its own `<stddef.h>`, and which
/// names reserved for the implementation the real one defines (the header's include guards,
/// `__CORTEX_M`, `__TMS470__`) is not known: the header is read both ways, and where its
/// guards say it was read before, the application's prototypes name types nothing declares.
/// Where the image does not name its compiler, the header read where no compiler's macros
/// are defined cannot be read either.  Neither is proved, and the results say what would
/// decide it.
#[test]
fn cmsis_core_needs_the_toolchain_headers() {
    if !have(GCC) {
        return;
    }
    let (obj, src, _) = cmsis_core_build(GCC, "-Os", 0);
    let image = Image::from_elf(&minilib::read(&obj)).unwrap();
    // The same object with nothing that names its compiler: no debug records (the unit's
    // own say who built it, whatever else is said) and no `.comment`.
    let bare = obj.with_extension("bare.o");
    let stripped = have("arm-none-eabi-objcopy")
        && Command::new("arm-none-eabi-objcopy")
            .args(["--strip-debug", "--remove-section", ".comment"])
            .arg(&obj)
            .arg(&bare)
            .status()
            .is_ok_and(|s| s.success());
    for unknown in [false, true] {
        if unknown && !stripped {
            continue;
        }
        let image = if unknown {
            Image::from_elf(&minilib::read(&bare)).unwrap()
        } else {
            image.clone()
        };
        let mut copts = cverif::c::Options::default().with_target(&image);
        copts.include_dirs.push(corpus("cmsis_core"));
        copts.defines.push(("__IO".into(), "volatile".into()));
        let hint = if unknown {
            assert_eq!(copts.target.compiler, cverif::c::target::Compiler::Unknown);
            copts.include_dirs.extend(searched_for(&obj));
            "name it with --compiler"
        } else {
            "give the toolchain's include directories with -I (or -isystem in the compilation database)"
        };
        let (_, skipped) = cverif::c::parse_files_lenient(std::slice::from_ref(&src), &copts).unwrap();
        assert_eq!(skipped.len(), 1, "unknown compiler {unknown}: {skipped:?}");
        assert!(skipped[0].1.contains(hint), "{skipped:?}");
    }
    let _ = std::fs::remove_file(bare);
}

/// The Thumb PC is the address of this execution of the instruction plus
/// four. In particular a halfword offset survives and two reads can differ.
#[test]
fn pc_reads_use_the_executed_instruction_address() {
    fn status(body: &str, code: &[u16]) -> Status {
        let bytes: Vec<_> = code.iter().flat_map(|x| x.to_le_bytes()).collect();
        let image = Image::from_raw(&bytes, 0x8000, "00008000 T f\n").unwrap();
        let src = format!("unsigned f(void) {{ {body} }}");
        let p = cverif::c::parse_text("pc.c", &src, &cverif::c::Options::for_image(&image)).unwrap();
        verify(&p, &image, &Options::default()).funcs.remove(0).status
    }
    // nop; mov r3, pc; movs r0, #6; bx lr
    let read = r#"unsigned a; asm volatile("mov %0, pc" : "=r"(a)); return a & 255;"#;
    let mut code = [0xbf00, 0x467b, 0x2006, 0x4770];
    assert_eq!(status(read, &code), Status::Proved);
    let full = read.replace("a & 255", "a");
    // mov r12, pc; mov r0, r12; bx lr
    assert_eq!(status(&full, &[0x46fc, 0x4660, 0x4770]), Status::Proved);
    assert!(matches!(status(&full, &[0x46fc, 0x2004, 0x4770]), Status::Mismatch(_)));
    let branch = read.replace("return a & 255;", "if (a == 0x8006) return 6; return 4;");
    assert_eq!(status(&branch, &code), Status::Proved);
    code[2] = 0x2004;
    assert!(matches!(status(read, &code), Status::Mismatch(_)));
    assert!(matches!(status(&branch, &code), Status::Mismatch(_)));
    code[2] = 0x2006;
    code[1] = 0x4673; // mov r3, lr
    assert!(matches!(status(read, &code), Status::Mismatch(_)));
    let two = r#"unsigned a, b; asm volatile("mov %0, pc" : "=r"(a));
        asm volatile("mov %0, pc" : "=r"(b)); return b - a;"#;
    assert_eq!(status(two, &[0x467b, 0x467a, 0x2002, 0x4770]), Status::Proved);
    assert!(matches!(status(two, &[0x467b, 0x2002, 0x4770]), Status::Mismatch(_)));
    let lr = "return (unsigned)__builtin_return_address(0);";
    assert_eq!(status(lr, &[0x4670, 0x4770]), Status::Proved);
    assert!(matches!(status(lr, &[0x4678, 0x4770]), Status::Mismatch(_)));
    assert!(matches!(
        status(&lr.replace("(0)", "(1)"), &[0x4670, 0x4770]),
        Status::Unsupported(_)
    ));
}

/// Issue #208. The assertion only reads PC and LR on the failure path.
/// With -Os the caller is folded to a constant and has neither read.
#[test]
fn assertion_records_pc_and_return_address() {
    let src = tmp("assert_pc.c");
    std::fs::write(
        &src,
        r#"
        #ifndef MUTANT
        #define MUTANT 0
        #endif
        volatile unsigned last_pc;
        void assert_handler(unsigned pc, unsigned lr) { last_pc = pc ^ lr; }
        int g(int x) {
            if (!(x < 100)) {
                void *pc;
                __asm volatile("mov %0, pc" : "=r"(pc));
                unsigned lr = (unsigned)__builtin_return_address(0);
                assert_handler((unsigned)pc, lr + MUTANT);
            }
            return x + 1;
        }
        int main(void) { return g(3); }
    "#,
    )
    .unwrap();
    for (cc, cpu) in [(GCC, "cortex-m0"), (GCC, "cortex-m4"), (CLANG, "armv7em")] {
        if !have(cc) {
            continue;
        }
        for level in ["-O0", "-Os"] {
            let r = check(&compile(cc, &src, cpu, level, &[]), &src);
            for name in ["assert_handler", "g", "main"] {
                let f = r.funcs.iter().find(|f| f.name == name).unwrap();
                assert_eq!(f.status, Status::Proved, "{cc} {cpu} {level}: {name}\n{}", describe(&r));
            }
            let r = check(&compile(cc, &src, cpu, level, &["-DMUTANT=1"]), &src);
            let f = r.funcs.iter().find(|f| f.name == "g").unwrap();
            assert!(
                matches!(f.status, Status::Mismatch(_)),
                "{cc} {cpu} {level}: {:?}",
                f.status
            );
        }
    }
}

/// #310. The implicit input to the mov and a file-scope register variable
/// both read the incoming r9. Reading r8 instead must change the result.
#[test]
fn inline_mov_reads_incoming_r9() {
    if !have(GCC) {
        return;
    }
    let source = r#"
        unsigned read_base(void) {
            unsigned out;
            __asm__ volatile("mov %0, r9" : "=r"(out));
            return out;
        }
    "#;
    let src = tmp("inline_r9.c");
    let named = tmp("named_r9.c");
    let changed = tmp("inline_r8.c");
    std::fs::write(&src, source).unwrap();
    std::fs::write(
        &named,
        r#"
        register unsigned base __asm__("r9");
        unsigned read_base(void) { return base; }
    "#,
    )
    .unwrap();
    std::fs::write(&changed, source.replace("r9", "r8")).unwrap();
    for cpu in ["cortex-m0", "cortex-m3"] {
        let obj = compile(GCC, &src, cpu, "-Os", &["-std=gnu11"]);
        let other = compile(GCC, &changed, cpu, "-Os", &["-std=gnu11"]);
        let r = check(&other, &src);
        assert_eq!(r.funcs.len(), 1, "{cpu}");
        assert!(
            matches!(r.funcs[0].status, Status::Mismatch(_)),
            "{cpu}: {:?}",
            r.funcs[0].status
        );
        for input in [&named, &src] {
            let r = check(&obj, input);
            assert_eq!(r.funcs.len(), 1, "{cpu} {input:?}");
            assert_eq!(r.funcs[0].status, Status::Proved, "{cpu} {input:?}: {}", describe(&r));
        }
    }
}

#[test]
fn inline_entry_move_requires_a_direct_read() {
    let src = r#"unsigned f(void) {
        unsigned out;
        asm volatile("mov %0, r9" : "=r"(out));
        return out;
    }"#;
    for r in 4..=11 {
        let code = [0x4600 | r << 3, 0x4770]; // mov r0, rN; bx lr
        assert_eq!(status_of(&src.replace("r9", &format!("r{r}")), &code), Status::Proved);
    }
    let code = [0x4648, 0x4770];
    let named = src
        .replace("mov %0, r9", "MOV %[v], SB")
        .replace(": \"=r\"", ": [v] \"=l\"");
    assert_eq!(status_of(&named, &code), Status::Proved);
    // The returned value still matches, but the binary replaced r9 with r1.
    assert!(matches!(status_of(src, &[0x4648, 0x4689, 0x4770]), Status::Mismatch(_)));
    for other in [
        src.replace("%0", "r0"),
        src.replace("unsigned out", "register unsigned out asm(\"r9\")"),
        src.replace("asm volatile", "asm volatile(\"mov r9, r0\" ::: \"r9\"); asm volatile"),
        src.replace("mov %0, r9", "mov %0, r9; nop"),
        src.replace("(out)", "(out) : : \"memory\""),
    ] {
        let status = status_of(&other, &code);
        assert!(
            matches!(status, Status::Mismatch(_) | Status::Unsupported(_)),
            "{other}: {status:?}"
        );
    }
    // A caller need not reserve r9, even if the binary inlines the reader.
    let caller = src.replace("f(void)", "read_base(void)") + "unsigned f(void) { return read_base(); }";
    assert!(matches!(status_of(&caller, &code), Status::Unsupported(why) if why.contains("register inputs")));
}

#[test]
fn file_scope_register_inputs_are_not_linker_symbols() {
    let check = |src: &str, image: &Image| {
        let p = cverif::c::parse_text("index.c", src, &cverif::c::Options::for_image(image)).unwrap();
        let r = verify(&p, image, &Options::default());
        r.funcs.into_iter().find(|f| f.name == "index_of").unwrap().status
    };
    let source = r#"
        register unsigned offset __asm__("r8");
        unsigned index_of(unsigned n) { return n + offset; }
    "#;
    let raw = Image::from_raw(&[0x40, 0x44, 0x70, 0x47], 0x1000, "1000 4 T index_of\n").unwrap();
    let check_reg = |image: &Image| {
        assert_eq!(check(source, image), Status::Proved);
        for other in ["r4", "r9", "r11"] {
            let status = check(&source.replace("r8", other), image);
            assert!(
                matches!(&status, Status::Mismatch(why) if why.contains("r8=") && why.contains(&format!("{other}="))),
                "{other}: {status:?}"
            );
        }
    };
    check_reg(&raw);
    for unsupported in [
        source.replace("register ", "extern "),
        source.replace("r8", "r0"),
        source.replace("r8", "r12"),
        source.replace("r8", "sp"),
        source.replace("unsigned offset", "unsigned short offset"),
        source.replace("unsigned offset", "volatile unsigned offset"),
        source.replace("return n", "offset = n; return n"),
        source.replace("return n", "offset++; return n"),
        source.replace("return n", "extern void other(void); other(); return n"),
        source.replace("return n", "__asm__ volatile(\"nop\"); return n"),
    ] {
        let status = check(&unsupported, &raw);
        assert!(matches!(status, Status::Unsupported(_)), "{unsupported}: {status:?}");
    }
    // (Read in a function the binary has inline: the variable holds there what it held
    // when `index_of` was entered, see `a_call_passes_a_file_scope_register_on`.)
    let inlined = source
        .replace(
            "unsigned index_of",
            "unsigned helper(void) { return offset; } unsigned index_of",
        )
        .replace("n + offset", "n + helper()");
    assert_eq!(check(&inlined, &raw), Status::Proved);
    if have(GCC) {
        let src = tmp("file_scope_register.c");
        std::fs::write(&src, source).unwrap();
        for cpu in ["cortex-m0", "cortex-m3"] {
            for level in ["-Os", "-O0"] {
                let obj = compile(GCC, &src, cpu, level, &[]);
                check_reg(&Image::from_elf(&minilib::read(&obj)).unwrap());
            }
        }
    }
}

/// A function that calls one that reads a GNU file-scope register variable passes the
/// variable on: the callee reads the register as the caller leaves it, so the binary makes
/// the same call only with the register holding what the variable holds in the source, which
/// is what it held when the caller was entered (#249).  A binary that makes the call with
/// something else in the register is rejected, also where the read is two calls down; and
/// where the source does not say what the variable holds at the call (the caller reaches code
/// that is not read here and may assign it, or is compiled without the declaration), the
/// call of a function that reads it is not compared.  A call of code that is not read here,
/// which may read the variable as well, is compared with the register too.
#[test]
fn a_call_passes_a_file_scope_register_on() {
    const SOURCE: &str = r#"
        register unsigned offset __asm__("r8");
        unsigned index_of(unsigned n) { return n + offset; }
        unsigned next_index(unsigned n) { return index_of(n) + 1; }
        unsigned through(unsigned n) { return next_index(n) * 2; }
    "#;
    let statuses = |src: &str, image: &Image| {
        let p = cverif::c::parse_text("index.c", src, &cverif::c::Options::for_image(image)).unwrap();
        let r = verify(&p, image, &Options::default());
        move |name: &str| r.funcs.iter().find(|f| f.name == name).unwrap().status.clone()
    };
    // index_of:   add r0, r8; bx lr
    // next_index: push {r3, lr}; bl index_of; adds r0, #1; pop {r3, pc}
    // through:    push {r3, lr}; bl next_index; lsls r0, r0, #1; pop {r3, pc}
    let good = Image::from_raw(
        &[
            0x40, 0x44, 0x70, 0x47, 0x08, 0xb5, 0xff, 0xf7, 0xfb, 0xff, 0x01, 0x30, 0x08, 0xbd, 0x08, 0xb5, 0xff, 0xf7,
            0xf8, 0xff, 0x40, 0x00, 0x08, 0xbd,
        ],
        0x1000,
        "1000 4 T index_of\n1004 a T next_index\n100e a T through\n",
    )
    .unwrap();
    let st = statuses(SOURCE, &good);
    for name in ["index_of", "next_index", "through"] {
        assert_eq!(st(name), Status::Proved, "{name}");
    }
    // next_index: push {r4, lr}; mov r4, r8; mov r8, r0; bl index_of; adds r0, #1;
    //             mov r8, r4; pop {r4, pc}
    // It gives the register back as it found it, but `index_of` reads the argument there.
    let moved = Image::from_raw(
        &[
            0x40, 0x44, 0x70, 0x47, 0x10, 0xb5, 0x44, 0x46, 0x80, 0x46, 0xff, 0xf7, 0xf9, 0xff, 0x01, 0x30, 0xa0, 0x46,
            0x10, 0xbd,
        ],
        0x1000,
        "1000 4 T index_of\n1004 10 T next_index\n",
    )
    .unwrap();
    let st = statuses(SOURCE, &moved);
    assert_eq!(st("index_of"), Status::Proved);
    assert!(
        matches!(st("next_index"), Status::Mismatch(_)),
        "{:?}",
        st("next_index")
    );
    // through: push {r4, lr}; mov r4, r8; mov r8, r0; bl next_index; lsls r0, r0, #1;
    //          mov r8, r4; pop {r4, pc}
    // The same two calls above the read: `next_index` is the source's, `through` is not.
    let moved_above = Image::from_raw(
        &[
            0x40, 0x44, 0x70, 0x47, 0x08, 0xb5, 0xff, 0xf7, 0xfb, 0xff, 0x01, 0x30, 0x08, 0xbd, 0x10, 0xb5, 0x44, 0x46,
            0x80, 0x46, 0xff, 0xf7, 0xf6, 0xff, 0x40, 0x00, 0xa0, 0x46, 0x10, 0xbd,
        ],
        0x1000,
        "1000 4 T index_of\n1004 a T next_index\n100e 10 T through\n",
    )
    .unwrap();
    let st = statuses(SOURCE, &moved_above);
    assert_eq!(st("next_index"), Status::Proved);
    assert!(matches!(st("through"), Status::Mismatch(_)), "{:?}", st("through"));

    // Where the source does not say what the variable holds at the call.
    let body = "return index_of(n) + 1;";
    for (what, src, why) in [
        (
            "a function defined elsewhere, which may assign the variable",
            SOURCE.replace(body, "extern unsigned ext(unsigned); return index_of(ext(n)) + 1;"),
            "ext, whose source is not read",
        ),
        (
            "the same, one call down",
            SOURCE
                .replace(
                    "unsigned next_index",
                    "extern unsigned ext(unsigned); unsigned below(unsigned n) { return ext(n); } unsigned next_index",
                )
                .replace(body, "return index_of(below(n)) + 1;"),
            "ext, whose source is not read",
        ),
        (
            "a call through a pointer",
            SOURCE.replace(
                body,
                "extern unsigned (*hook)(unsigned); return index_of(hook(n)) + 1;",
            ),
            "calls through a pointer",
        ),
        (
            "inline assembly",
            SOURCE.replace(body, "__asm__ volatile(\"nop\"); return index_of(n) + 1;"),
            "with assembly",
        ),
        (
            "a caller defined before the declaration, where the register is not kept",
            SOURCE
                .replace(
                    "register unsigned",
                    "unsigned index_of(unsigned n); unsigned next_index(unsigned n) { return index_of(n) + 1; } register unsigned",
                )
                .replace("unsigned next_index(unsigned n) { return index_of(n) + 1; }\n", "\n"),
            "defined without the declaration of the variable in r8",
        ),
    ] {
        let st = statuses(&src, &good);
        assert_eq!(st("index_of"), Status::Proved, "{what}");
        let status = st("next_index");
        assert!(
            matches!(&status, Status::Unsupported(w) if w.contains("implicit file-scope register inputs") && w.contains(why)),
            "{what}: {status:?}"
        );
    }
    // (Not one of the compiler's own operations, which is no code that could assign it.)
    let swapped = SOURCE.replace(body, "return index_of(n) + 1 + __builtin_bswap32(0);");
    assert_eq!(statuses(&swapped, &good)("next_index"), Status::Proved);

    // Code that is not read here may read the variable too: every call made from a unit
    // that keeps a register for one is compared with the register as the function found
    // it, whoever is called.
    const UNREAD: &str = r#"
        register unsigned offset __asm__("r8");
        extern unsigned ext(unsigned);
        unsigned wraps(unsigned n) { return ext(n) + 1; }
        unsigned by_pointer(unsigned (*f)(unsigned), unsigned n) { return f(n) + 1; }
    "#;
    // ext:        bx lr; nop
    // wraps:      push {r3, lr}; bl ext; adds r0, #1; pop {r3, pc}
    // by_pointer: push {r4, lr}; movs r3, r0; movs r0, r1; blx r3; adds r0, #1; pop {r4, pc}
    let honest = Image::from_raw(
        &[
            0x70, 0x47, 0xc0, 0x46, 0x08, 0xb5, 0xff, 0xf7, 0xfb, 0xff, 0x01, 0x30, 0x08, 0xbd, 0x10, 0xb5, 0x03, 0x00,
            0x08, 0x00, 0x98, 0x47, 0x01, 0x30, 0x10, 0xbd,
        ],
        0x1000,
        "1000 4 T ext\n1004 a T wraps\n100e c T by_pointer\n",
    )
    .unwrap();
    let st = statuses(UNREAD, &honest);
    for name in ["wraps", "by_pointer"] {
        assert_eq!(st(name), Status::Proved, "{name}");
    }
    // wraps:      push {r4, lr}; mov r4, r8; mov r8, r0; bl ext; adds r0, #1; mov r8, r4;
    //             pop {r4, pc}
    // by_pointer: push {r4, lr}; mov r4, r8; mov r8, r1; movs r3, r0; movs r0, r1; blx r3;
    //             adds r0, #1; mov r8, r4; pop {r4, pc}
    let changed = Image::from_raw(
        &[
            0x70, 0x47, 0xc0, 0x46, 0x10, 0xb5, 0x44, 0x46, 0x80, 0x46, 0xff, 0xf7, 0xf9, 0xff, 0x01, 0x30, 0xa0, 0x46,
            0x10, 0xbd, 0x10, 0xb5, 0x44, 0x46, 0x88, 0x46, 0x03, 0x00, 0x08, 0x00, 0x98, 0x47, 0x01, 0x30, 0xa0, 0x46,
            0x10, 0xbd,
        ],
        0x1000,
        "1000 4 T ext\n1004 10 T wraps\n1014 14 T by_pointer\n",
    )
    .unwrap();
    let st = statuses(UNREAD, &changed);
    for name in ["wraps", "by_pointer"] {
        let status = st(name);
        assert!(
            matches!(&status, Status::Mismatch(why) if why.starts_with("register r8 at call #1")),
            "{name}: {status:?}"
        );
    }
    // (In a program without the variable, r8 is a register like r4: the same code is the
    // source's, which says nothing of it but that it is given back.)
    let plain = UNREAD.replace("register unsigned offset __asm__(\"r8\");", "");
    let st = statuses(&plain, &changed);
    for name in ["wraps", "by_pointer"] {
        assert_eq!(st(name), Status::Proved, "{name}");
    }

    if have(GCC) {
        let src = tmp("file_scope_register_calls.c");
        let more = r#"
            __attribute__((noinline)) unsigned twice(unsigned a, unsigned b) { return index_of(a) * index_of(b); }
            unsigned tail(unsigned n) { return index_of(n + 1); }
            unsigned looped(unsigned n) { unsigned s = 0; for (unsigned i = 0; i < n; i++) s += index_of(i); return s; }
            static inline unsigned small(unsigned n) { return n ^ offset; }
            unsigned inlined(unsigned n) { return small(n) + 2; }
        "#;
        let noinline = SOURCE.replace("unsigned index_of", "__attribute__((noinline)) unsigned index_of");
        std::fs::write(&src, format!("{noinline}{more}")).unwrap();
        for cpu in ["cortex-m0", "cortex-m3"] {
            for level in ["-Os", "-O2", "-O0"] {
                let obj = compile(GCC, &src, cpu, level, &[]);
                let r = check(&obj, &src);
                for f in &r.funcs {
                    assert_eq!(f.status, Status::Proved, "{cpu} {level}: {}", f.name);
                }
                assert!(r.funcs.iter().any(|f| f.name == "looped"), "{cpu} {level}");
            }
        }
    }
}

/// The report on the one function of `source`, against the Thumb-2 code `code` at 0x8000.
fn report_of(source: &str, code: &[u16]) -> Report {
    let bytes: Vec<_> = code.iter().flat_map(|x| x.to_le_bytes()).collect();
    let mut image = Image::from_raw(&bytes, 0x8000, "00008000 T f\n").unwrap();
    image.profile = image.profile.declared(Some("cortex-m3"), None).unwrap();
    let p = cverif::c::parse_text("f.c", source, &cverif::c::Options::for_image(&image)).unwrap();
    let r = verify(&p, &image, &Options::default());
    assert_eq!(r.funcs.len(), 1, "{source}\n{}", describe(&r));
    r
}

fn status_of(source: &str, code: &[u16]) -> Status {
    report_of(source, code).funcs.remove(0).status
}

/// A literal load of a naked function compared by identity: of a value of 16 bits that no
/// `mov` or `mvn` holds, GNU as makes a `movw`, and the binary's `movw` of that value into
/// that register is the statement; one of another value, and a `movt`, are not.
#[test]
fn a_literal_load_is_the_movw_gnu_as_makes_of_it() {
    let source = r#"__attribute__((naked)) unsigned f(void) {
        __asm__ volatile("ldr r0, =0x1ff\n bx lr" : : : "r0"); }"#;
    // movw r0, #511; bx lr
    assert_eq!(status_of(source, &[0xf240, 0x10ff, 0x4770]), Status::Proved);
    // ldr r0, [pc, #0]; bx lr; .word 0x1ff (what an assembler without the move makes)
    assert_eq!(status_of(source, &[0x4800, 0x4770, 0x01ff, 0x0000]), Status::Proved);
    for (what, code) in [
        ("another value", [0xf240, 0x10fe, 0x4770]),
        ("another register", [0xf240, 0x11ff, 0x4770]),
        ("the upper half", [0xf2c0, 0x10ff, 0x4770]),
    ] {
        let s = status_of(source, &code);
        assert!(
            matches!(s, Status::Mismatch(_)),
            "{what}: {}: {}",
            s.label(),
            s.detail()
        );
    }
}

/// Issue #253. A statement that names LR among its clobbers may write it: the compiler
/// keeps nothing there across the statement, and `ldmia %0, {r4, lr}` is a load of two words
/// like `ldmia %0, {r4, r8}`.  The code is what GCC 16 makes of each function at -Os; a
/// binary that loads other registers, from another base, or that writes the base back, is
/// not the source.
#[test]
fn a_load_into_a_clobbered_lr_is_an_ordinary_load() {
    // push {r4, lr}; ldmia.w r0, {r4, lr}; pop {r4, pc}
    let reproducer = r#"void f(const unsigned *p) {
        __asm__ volatile("ldmia %0, {r4, lr}" : : "r"(p) : "r4", "lr", "memory"); }"#;
    assert_eq!(status_of(reproducer, &[0xb510, 0xe890, 0x4010, 0xbd10]), Status::Proved);
    assert_eq!(
        status_of(
            &reproducer.replace("\"lr\"", "\"r14\""),
            &[0xb510, 0xe890, 0x4010, 0xbd10]
        ),
        Status::Proved
    );
    // push {r4, r5, lr}; ldmia.w r0, {r4, r5, lr}; add r0, r5; pop {r4, r5, pc}
    let second = r#"unsigned f(const unsigned *p) {
        register unsigned v __asm__("r5");
        __asm__ volatile("ldmia %1, {r4, r5, lr}" : "=r"(v) : "r"(p) : "r4", "lr", "memory");
        return v + (unsigned)p; }"#;
    assert_eq!(
        status_of(second, &[0xb530, 0xe890, 0x4030, 0x4428, 0xbd30]),
        Status::Proved
    );
    for (what, load) in [
        ("another list", [0xe890, 0x4020]),
        ("a register more", [0xe890, 0x4032]),
        ("another base", [0xe891, 0x4030]),
        ("the base written back", [0xe8b0, 0x4030]),
        ("the words before the base", [0xe910, 0x4030]),
    ] {
        let s = status_of(second, &[0xb530, load[0], load[1], 0x4428, 0xbd30]);
        assert!(
            matches!(s, Status::Mismatch(_)),
            "{what}: {}: {}",
            s.label(),
            s.detail()
        );
    }
    // push {lr}; ldmia.w r0, {r3, lr}; add r0, r3; pop {pc}
    let first = r#"unsigned f(const unsigned *p) {
        unsigned v;
        __asm__ volatile("ldmia %1, {%0, lr}" : "=r"(v) : "r"(p) : "lr", "memory");
        return v + (unsigned)p; }"#;
    assert_eq!(
        status_of(first, &[0xb500, 0xe890, 0x4008, 0x4418, 0xbd00]),
        Status::Proved
    );
    for (what, load) in [
        ("another register", [0xe890, 0x4004]),
        ("another base", [0xe891, 0x4008]),
        ("the base written back", [0xe8b0, 0x4008]),
    ] {
        let s = status_of(first, &[0xb500, load[0], load[1], 0x4418, 0xbd00]);
        assert!(
            matches!(s, Status::Mismatch(_)),
            "{what}: {}: {}",
            s.label(),
            s.detail()
        );
    }
    // push {lr}; mov lr, r0; pop {pc}
    let moved = r#"void f(unsigned x) { __asm__ volatile("mov lr, %0" : : "r"(x) : "lr"); }"#;
    assert_eq!(status_of(moved, &[0xb500, 0x4686, 0xbd00]), Status::Proved);
}

/// What still has no meaning for the source: LR written without the clobber that makes
/// the compiler save it, LR read, a transfer at SP, a call.
#[test]
fn lr_without_the_clobber_stays_without_a_meaning() {
    let code = [0xb510, 0xe890, 0x4010, 0xbd10];
    for (statement, why) in [
        (
            r#""ldmia %0, {r4, lr}" : : "r"(p) : "r4", "memory""#,
            "uses sp, lr or pc",
        ),
        (r#""ldmia %0, {r4, lr}" : : "r"(p) : "r4", "cc""#, "uses sp, lr or pc"),
        (
            r#""ldmia %0!, {r4, lr}\n pop {r4, lr}" : : "r"(p) : "r4", "lr", "memory""#,
            "uses sp, lr or pc",
        ),
        (
            r#""ldmia sp, {r4, lr}" : : "r"(p) : "r4", "lr", "memory""#,
            "uses sp, lr or pc",
        ),
        (r#""mov r4, lr" : : "r"(p) : "r4", "lr""#, "uses sp, lr or pc"),
        (r#""bl 1f\n1:" : : "r"(p) : "r4", "lr""#, "uses sp, lr or pc"),
        // not instructions GNU as has
        (
            r#""ldmia %0, {r4, lr, pc}" : : "r"(p) : "r4", "lr", "memory""#,
            "inline assembly is not modelled",
        ),
        (
            r#""ldmia %0, {r4, sp}" : : "r"(p) : "r4", "lr", "memory""#,
            "inline assembly is not modelled",
        ),
    ] {
        let source = format!("void f(const unsigned *p) {{ __asm__ volatile({statement}); }}");
        match status_of(&source, &code) {
            Status::Unsupported(text) => assert!(text.contains(why), "{statement}: {text}"),
            other => panic!("{statement}: {}: {}", other.label(), other.detail()),
        }
    }
}

/// A load of PC is a branch, whatever the statement clobbers: it is not a load of words
/// that goes on.  The statement is the end of the path, like `bx %0` (see `asm_src.rs`,
/// `assembly_statements_inside_c_functions`): the binary must have it, with the register
/// that holds the operand; a binary that goes on after loading LR, or that loads PC from
/// elsewhere, is not the source.
#[test]
fn a_load_of_pc_is_the_end_of_the_path() {
    let source = r#"void f(const unsigned *p) {
        __asm__ volatile("ldmia %0, {r4, pc}" : : "r"(p) : "r4", "lr", "memory"); }"#;
    // push {r4, lr}; ldmia.w r0, {r4, pc}; pop {r4, pc}
    assert_eq!(status_of(source, &[0xb510, 0xe890, 0x8010, 0xbd10]), Status::Proved);
    for (what, load) in [
        ("LR for PC", [0xe890, 0x4010]),
        ("another base", [0xe891, 0x8010]),
        ("another list", [0xe890, 0x8020]),
        ("the base written back", [0xe8b0, 0x8010]),
        ("the words before the base", [0xe910, 0x8010]),
    ] {
        let s = status_of(source, &[0xb510, load[0], load[1], 0xbd10]);
        assert!(
            matches!(s, Status::Mismatch(_) | Status::Unsupported(_)),
            "{what}: {}: {}",
            s.label(),
            s.detail()
        );
    }
    // Of PC alone the instruction is `ldr pc, [r0]`, as GNU as makes it.
    let one = r#"void f(const unsigned *p) { __asm__ volatile("ldmia %0, {pc}" : : "r"(p) : "memory"); }"#;
    assert_eq!(status_of(one, &[0xf8d0, 0xf000, 0x4770]), Status::Proved);
    let s = status_of(one, &[0xe890, 0x8000, 0x4770]);
    assert!(
        matches!(s, Status::Mismatch(_) | Status::Unsupported(_)),
        "{}: {}",
        s.label(),
        s.detail()
    );
}

/// A jump that is conditional is not the end of the path.  In the source: a statement whose
/// last instruction an `it` of it makes conditional falls through when the condition does
/// not hold, and what follows it is the function's.  In the binary: the instructions of a
/// statement that never falls through are not in an IT block, where they would be passed
/// over.  Each binary below returns 6 where the source returns 5, or goes on where the
/// source does not.
#[test]
fn a_conditional_jump_is_not_the_end_of_the_path() {
    let not_proved = |source: &str, code: &[u16], genuine: bool| {
        let s = status_of(source, code);
        assert!(
            matches!(s, Status::Unsupported(_)) || (!genuine && matches!(s, Status::Mismatch(_))),
            "{source}\n{code:04x?}: {}: {}",
            s.label(),
            s.detail()
        );
    };
    // push {r4, lr}; cmp r0, #0; it ne; ldmiane.w r0, {r4, pc}; movs r0, #k; pop {r4, pc}
    let load = r#"int f(const unsigned *p) {
        __asm__ volatile("cmp %0, #0\n it ne\n ldmiane %0, {r4, pc}" : : "r"(p) : "r4", "lr", "memory", "cc");
        return 5; }"#;
    not_proved(load, &[0xb510, 0x2800, 0xbf18, 0xe890, 0x8010, 0x2005, 0xbd10], true);
    not_proved(load, &[0xb510, 0x2800, 0xbf18, 0xe890, 0x8010, 0x2006, 0xbd10], false);
    // cmp r0, #0; it ne; bxne r0; movs r0, #k; bx lr
    let jump = r#"int f(void (*p)(void)) {
        __asm__ volatile("cmp %0, #0\n it ne\n bxne %0" : : "r"(p) : "memory", "cc");
        return 5; }"#;
    not_proved(jump, &[0x2800, 0xbf18, 0x4700, 0x2005, 0x4770], true);
    not_proved(jump, &[0x2800, 0xbf18, 0x4700, 0x2006, 0x4770], false);
    // the second of an `ite`, and a pop
    let pop = r#"int f(unsigned x) {
        __asm__ volatile("cmp %0, #0\n ite eq\n moveq r1, #1\n popne {r4, pc}" : : "r"(x) : "r1", "cc");
        return 5; }"#;
    not_proved(pop, &[0x2800, 0xbf0c, 0x2101, 0xbd10, 0x2006, 0x4770], false);

    // The statement without the condition is the end of the path (`bx r0` and nothing
    // more is what a compiler makes of the function) ...
    let always = r#"int f(void (*p)(void)) {
        __asm__ volatile("bx %0" : : "r"(p) : "memory");
        __builtin_unreachable(); }"#;
    assert_eq!(status_of(always, &[0x4700]), Status::Proved);
    // ... and so is one whose `it` is over before its last instruction ...
    let before = r#"int f(void (*p)(void)) {
        __asm__ volatile("cmp %0, #0\n it eq\n moveq r1, #1\n bx %0" : : "r"(p) : "r1", "cc", "memory");
        __builtin_unreachable(); }"#;
    assert_eq!(status_of(before, &[0x2800, 0xbf08, 0x2101, 0x4700]), Status::Proved);
    // ... but not in a binary that has it in an IT block and goes on to return:
    // push {lr}; cmp r0, #0; it ne; bxne r0; movs r0, #6; pop {pc}
    not_proved(always, &[0xb500, 0x2800, 0xbf18, 0x4700, 0x2006, 0xbd00], false);
    // push {r4, lr}; cmp r0, #0; it ne; ldmiane.w r0, {r4, pc}; movs r0, #6; pop {r4, pc}
    let loads = r#"int f(const unsigned *p) {
        __asm__ volatile("ldmia %0, {r4, pc}" : : "r"(p) : "r4", "lr", "memory");
        __builtin_unreachable(); }"#;
    assert_eq!(status_of(loads, &[0xb510, 0xe890, 0x8010]), Status::Proved);
    not_proved(loads, &[0xb510, 0x2800, 0xbf18, 0xe890, 0x8010, 0x2006, 0xbd10], false);
}

/// A statement that never falls through but branches to the function's own code comes
/// back to C: it is not the end of the path, and what the binary does from there is not
/// taken for compared.  Each function below returns through the code after its statement,
/// which the mutant changes.
#[test]
fn a_statement_that_branches_back_into_its_function_is_not_the_end_of_the_path() {
    if !have(GCC) {
        return;
    }
    let src = tmp("asm_back.c");
    std::fs::write(
        &src,
        "#ifndef MUTANT\n#define MUTANT 0\n#endif\n\
         int skipper(void (*p)(void)) {\n\
         __asm__ volatile(\"cbz %0, skip_here\\n bx %0\" : : \"r\"(p) : \"memory\");\n\
         __asm__ volatile(\"skip_here:\");\n\
         return 6 + MUTANT; }\n\
         int jumper(int x) {\n\
         __asm__ volatile(\"b jump_here\");\n\
         x = 5;\n\
         __asm__ volatile(\"jump_here:\");\n\
         return x + MUTANT; }\n\
         int caller(void (*p)(void)) {\n\
         __asm__ volatile(\"bl call_here\\n bx %0\" : : \"r\"(p) : \"memory\", \"lr\");\n\
         __asm__ volatile(\"call_here:\");\n\
         return 6 + MUTANT; }\n",
    )
    .unwrap();
    for level in ["-Os", "-O2"] {
        for mutant in [0, 1] {
            let r = check(
                &compile(GCC, &src, "cortex-m3", level, &[&format!("-DMUTANT={mutant}")]),
                &src,
            );
            assert_eq!(r.funcs.len(), 3, "{level} {mutant}\n{}", describe(&r));
            for f in &r.funcs {
                assert!(
                    matches!(f.status, Status::Unsupported(_))
                        || (mutant == 1 && matches!(f.status, Status::Mismatch(_))),
                    "{level} mutant {mutant}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// The reproducer of issue #253 as GCC compiles it, at each level: proved, and a build
/// whose statement loads other registers, or loads them from another place, is not.
#[test]
fn a_load_into_a_clobbered_lr_as_gcc_compiles_it() {
    if !have(GCC) {
        return;
    }
    let src = tmp("ldm_lr.c");
    std::fs::write(
        &src,
        "#if MUTANT == 1\n#define LIST \"{r5, lr}\"\n#else\n#define LIST \"{r4, r5, lr}\"\n#endif\n\
         #if MUTANT == 2\n#define FROM(p) ((p) + 1)\n#else\n#define FROM(p) (p)\n#endif\n\
         void load_words(const unsigned *p) {\n\
         __asm__ volatile(\"ldmia %0, {r4, lr}\" : : \"r\"(p) : \"r4\", \"lr\", \"memory\"); }\n\
         unsigned second(const unsigned *p) { register unsigned v __asm__(\"r5\");\n\
         __asm__ volatile(\"ldmia %1, \" LIST : \"=r\"(v) : \"r\"(p) : \"r4\", \"lr\", \"memory\");\n\
         return v + (unsigned)p; }\n\
         unsigned first(const unsigned *p) { unsigned v;\n\
         __asm__ volatile(\"ldmia %1, {%0, lr}\" : \"=r\"(v) : \"r\"(FROM(p)) : \"lr\", \"memory\");\n\
         return v + (unsigned)p; }\n",
    )
    .unwrap();
    for cpu in ["cortex-m3", "cortex-m4"] {
        for level in ["-O0", "-Os", "-O2"] {
            let r = check(&compile(GCC, &src, cpu, level, &[]), &src);
            assert!(
                r.funcs.len() == 3 && r.funcs.iter().all(|f| f.status == Status::Proved),
                "{cpu} {level}\n{}",
                describe(&r)
            );
            for (mutant, changed) in [("-DMUTANT=1", "second"), ("-DMUTANT=2", "first")] {
                let r = check(&compile(GCC, &src, cpu, level, &[mutant]), &src);
                for f in &r.funcs {
                    assert_eq!(
                        matches!(f.status, Status::Mismatch(_)),
                        f.name == changed,
                        "{cpu} {level} {mutant}\n{}",
                        describe(&r)
                    );
                    assert!(
                        f.name == changed || f.status == Status::Proved,
                        "{cpu} {level} {mutant}"
                    );
                }
            }
        }
    }
}

/// Issue #255, in a statement with operands: a number with a C suffix is the number, a
/// leading 0 makes it octal, and the operators have GNU as's ranks (`1 + 2 << 3` is 17).
#[test]
fn integers_of_a_statement_are_read_as_gnu_as_reads_them() {
    // add.w r0, r0, #imm; bx lr
    let status = |imm: &str, value: u16| {
        let source = format!(r#"unsigned f(unsigned x) {{ __asm__("add %0, %0, #{imm}" : "+r"(x)); return x; }}"#);
        status_of(&source, &[0xf100, value, 0x4770])
    };
    for (imm, value) in [
        ("16", 16),
        ("0x10u", 16),
        ("0x10UL", 16),
        ("16ull", 16),
        ("16lu", 16),
        ("020", 16),
        ("020u", 16),
        ("0b10000L", 16),
        ("1 + 2 << 3", 17),
        ("4 + 2 & 3", 6),
        ("(1ul << 4u) | 3", 19),
        ("0x1b", 27),
    ] {
        assert_eq!(status(imm, value), Status::Proved, "{imm}");
        let other = status(imm, value ^ 4);
        assert!(
            matches!(other, Status::Mismatch(_)),
            "{imm}: {}: {}",
            other.label(),
            other.detail()
        );
    }
    assert!(matches!(status("020", 20), Status::Mismatch(_)));
    assert!(matches!(status("1 + 2 << 3", 24), Status::Mismatch(_)));
    for imm in ["16uu", "16lul", "16z", "08", "0x", "16 u", "1B"] {
        let s = status(imm, 16);
        assert!(
            matches!(s, Status::Unsupported(_)),
            "{imm}: {}: {}",
            s.label(),
            s.detail()
        );
    }
}
