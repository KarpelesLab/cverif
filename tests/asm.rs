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
        ("set_lr", Some("uses sp, lr or pc")),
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
    for unknown in [false, true] {
        let mut copts = cverif::c::Options::default().with_target(&image);
        copts.include_dirs.push(corpus("cmsis_core"));
        copts.defines.push(("__IO".into(), "volatile".into()));
        let hint = if unknown {
            copts.target.compiler = cverif::c::target::Compiler::Unknown;
            copts.include_dirs.extend(searched_for(&obj));
            "name it with --compiler"
        } else {
            "give the toolchain's include directories (-isystem)"
        };
        let (_, skipped) = cverif::c::parse_files_lenient(std::slice::from_ref(&src), &copts).unwrap();
        assert_eq!(skipped.len(), 1, "{skipped:?}");
        assert!(skipped[0].1.contains(hint), "{skipped:?}");
    }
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
        source
            .replace(
                "unsigned index_of",
                "unsigned helper(void) { return offset; } unsigned index_of",
            )
            .replace("n + offset", "n + helper()"),
    ] {
        let status = check(&unsupported, &raw);
        assert!(matches!(status, Status::Unsupported(_)), "{unsupported}: {status:?}");
    }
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
