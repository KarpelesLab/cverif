//! Calls through a linker veneer (issue #67): `push {r0, r1}; ldr r0, =g; str r0, [sp, #4];
//! pop {r0, pc}`, the stub GNU ld puts between a call and a target it cannot reach.  A stub is
//! recognised by what its code does (see `verify::veneers`): run from its entry it reaches,
//! with no choice, a jump to one constant address, with every register but `ip`, the stack
//! pointer, the link register and the flags as it found them.  A call to it is then a call to
//! its target, compared as a call when the target is verified on its own: a caller of a
//! callee with loops is proved as it is with a direct `bl`, without following the callee's
//! loops inline.  A stub that does anything else (changes an argument, leaves the stack
//! pointer off, goes to another function, chooses where to go) is not one, and the caller
//! is not proved.
//!
//! The tests skip themselves when the cross toolchain is not installed.

#[path = "support/minilib.rs"]
mod minilib;
use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const GCC: &str = "arm-none-eabi-gcc";

fn have_gcc() -> bool {
    let ok = Command::new(GCC).arg("--version").output().is_ok();
    if !ok {
        eprintln!("skipping: {GCC} not installed");
    }
    ok
}

/// The source: `g` and `h` wait on a register then store their arguments (in either order),
/// `f` waits, stores, and calls `g`.
const SOURCE: &str = r#"
#include <stdint.h>
#define R (*(volatile uint32_t *)0x40001000u)
#define T (*(volatile uint32_t *)0x40001008u)
#define U (*(volatile uint32_t *)0x4000100cu)
void g(uint32_t x, uint32_t y)
{
    while (!(R & 2))
        ;
    while (!(R & 4))
        ;
    T = x;
    U = y;
}
void h(uint32_t x, uint32_t y)
{
    while (!(R & 2))
        ;
    while (!(R & 4))
        ;
    T = y;
    U = x;
}
void f(uint32_t a, uint32_t b)
{
    while (!(R & 2))
        ;
    T = a;
    g(a, b);
}
"#;

/// The binary, with `CALLEE` the address `f` calls and `VENEER` the code of `g_veneer`.
const ASM: &str = r#"
    .syntax unified
    .cpu cortex-m0
    .thumb
    .text
    .global g
    .type g, %function
    .thumb_func
g:
    ldr r2, =0x40001000
1:  ldr r3, [r2]
    lsls r3, r3, #30
    bpl 1b
2:  ldr r3, [r2]
    lsls r3, r3, #29
    bpl 2b
    str r0, [r2, #8]
    str r1, [r2, #12]
    bx lr
    .ltorg
    .size g, .-g
    .global h
    .type h, %function
    .thumb_func
h:
    ldr r2, =0x40001000
1:  ldr r3, [r2]
    lsls r3, r3, #30
    bpl 1b
2:  ldr r3, [r2]
    lsls r3, r3, #29
    bpl 2b
    str r1, [r2, #8]
    str r0, [r2, #12]
    bx lr
    .ltorg
    .size h, .-h
    .global f
    .type f, %function
    .thumb_func
f:
    push {r4, r5, r6, lr}
    mov r5, r0
    mov r6, r1
    ldr r4, =0x40001000
3:  ldr r0, [r4]
    lsls r0, r0, #30
    bpl 3b
    str r5, [r4, #8]
    mov r0, r5
    mov r1, r6
    bl CALLEE
    pop {r4, r5, r6, pc}
    .ltorg
    .size f, .-f
    GLOBAL
    .type g_veneer, %function
    .thumb_func
g_veneer:
VENEER
    .size g_veneer, .-g_veneer
"#;

/// GNU ld's veneer for a Thumb-1 core.
const VENEER: &str =
    "    push {r0, r1}\n    ldr r0, 5f\n    str r0, [sp, #4]\n    pop {r0, pc}\n    .align 2\n5:  .word g";

/// Link `ASM` with `f` calling `callee` and the stub's code `veneer`, its symbol global or
/// local (as GNU ld names its own, `__g_veneer`).
fn link(callee: &str, veneer: &str, global: bool) -> Image {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("veneer");
    std::fs::create_dir_all(&dir).unwrap();
    let n = SERIAL.fetch_add(1, Ordering::Relaxed);
    let stem = dir.join(format!("{}-{n}", std::process::id()));
    let (src, elf) = (stem.with_extension("s"), stem.with_extension("elf"));
    let text = ASM
        .replace("CALLEE", callee)
        .replace("VENEER", veneer)
        .replace("GLOBAL", if global { ".global g_veneer" } else { "" });
    std::fs::write(&src, text).unwrap();
    let out = Command::new(GCC)
        .args([
            "-mthumb",
            "-mcpu=cortex-m0",
            "-nostdlib",
            "-Wl,-Ttext=0x8000",
            "-Wl,-e,f",
        ])
        .arg(&src)
        .arg("-o")
        .arg(&elf)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&minilib::read(&elf)).expect("load ELF");
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&elf);
    image
}

fn source() -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("veneer");
    std::fs::create_dir_all(&dir).unwrap();
    let n = SERIAL.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!("src-{}-{n}.c", std::process::id()));
    std::fs::write(&path, SOURCE).unwrap();
    path
}

fn check(image: &Image) -> Report {
    let src = source();
    let prog =
        cverif::c::parse_files(std::slice::from_ref(&src), &cverif::c::Options::for_image(image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    let mut r = verify(&prog, image, &opts);
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    r.funcs.retain(|f| f.library.is_none());
    let _ = std::fs::remove_file(&src);
    r
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()))
        .collect()
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &(r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the report\n{}", describe(r)))
        .status
}

#[test]
fn a_call_through_a_veneer_is_a_call_of_its_target() {
    if !have_gcc() {
        return;
    }
    // (A stub may also leave the target in `ip`, which the calling convention gives it.)
    let via_ip =
        "    push {r0, r1}\n    ldr r0, 5f\n    mov ip, r0\n    pop {r0, r1}\n    bx ip\n    .align 2\n5:  .word g";
    for (callee, veneer, global) in [
        ("g", VENEER, true),
        ("g_veneer", VENEER, true),
        ("g_veneer", VENEER, false),
        ("g_veneer", via_ip, false),
    ] {
        let image = link(callee, veneer, global);
        let r = check(&image);
        assert_eq!(r.veneers, 1, "{callee}\n{}", describe(&r));
        for f in ["f", "g", "h"] {
            assert_eq!(*status(&r, f), Status::Proved, "{f} calling {callee}\n{}", describe(&r));
        }
    }
}

/// (what the mutant is, its stub's code)
const MUTANTS: &[(&str, &str)] = &[
    (
        "second argument changed",
        "    push {r0, r1}\n    adds r1, #1\n    ldr r0, 5f\n    str r0, [sp, #4]\n    pop {r0, pc}\n    .align 2\n5:  .word g",
    ),
    (
        "first argument changed",
        "    adds r0, #1\n    push {r0, r1}\n    ldr r0, 5f\n    str r0, [sp, #4]\n    pop {r0, pc}\n    .align 2\n5:  .word g",
    ),
    (
        "stack pointer left 4 bytes lower",
        "    sub sp, #4\n    push {r0, r1}\n    ldr r0, 5f\n    str r0, [sp, #4]\n    pop {r0, pc}\n    .align 2\n5:  .word g",
    ),
    (
        "stack pointer left 4 bytes higher",
        "    push {r0, r1}\n    ldr r0, 5f\n    mov ip, r0\n    pop {r0, r1}\n    add sp, #4\n    bx ip\n    .align 2\n5:  .word g",
    ),
    (
        "goes to another function",
        "    push {r0, r1}\n    ldr r0, 5f\n    str r0, [sp, #4]\n    pop {r0, pc}\n    .align 2\n5:  .word h",
    ),
    (
        "chooses where to go",
        "    push {r0, r1}\n    ldr r0, 5f\n    cmp r1, #0\n    bne 6f\n    ldr r0, 7f\n6:  str r0, [sp, #4]\n    pop {r0, pc}\n    .align 2\n5:  .word g\n7:  .word h",
    ),
    (
        "link register changed",
        "    push {r0, r1}\n    ldr r0, 5f\n    str r0, [sp, #4]\n    adds r0, #2\n    mov lr, r0\n    pop {r0, pc}\n    .align 2\n5:  .word g",
    ),
];

#[test]
fn a_stub_that_is_not_a_jump_to_the_callee_is_not_proved() {
    if !have_gcc() {
        return;
    }
    for &(what, veneer) in MUTANTS {
        for global in [true, false] {
            let image = link("g_veneer", veneer, global);
            let r = check(&image);
            // (A stub to another function is one: it is its call that differs.)
            let stub = what == "goes to another function";
            assert_eq!(r.veneers, stub as usize, "{what}: stub or not\n{}", describe(&r));
            assert!(
                matches!(status(&r, "f"), Status::Mismatch(_)),
                "{what} (global {global}): f must not be proved\n{}",
                describe(&r)
            );
        }
    }
}
