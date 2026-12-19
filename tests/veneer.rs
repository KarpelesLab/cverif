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

/// A RAM function and a table, placed by the linker script in an output section named
/// `@NAME@`, and a caller in flash that reaches the function through GNU ld's long-branch
/// veneer.
const RAM_SOURCE: &str = r#"
#include <stdint.h>
__attribute__((section(".ramfunc"), noinline)) int burn(uint32_t v)
{
    __asm__ volatile("isb");
    return v & 1;
}
int table[4] = {1, 2, 3, 4};
int save(uint32_t a, uint32_t b)
{
    if (burn(a))
        return 1;
    return burn(b) + table[a & 3];
}
"#;

const RAM_SCRIPT: &str = "MEMORY { FLASH (rx) : ORIGIN = 0x08000000, LENGTH = 64K\n\
                          RAM (rwx) : ORIGIN = 0x2009e000, LENGTH = 8K }\n\
                          SECTIONS {\n  .text : { *(.text*) } > FLASH\n\
                          @NAME@ : { *(.ramfunc) *(.data*) } > RAM AT > FLASH\n}\n";

/// Link `source` with the RAM function in the output section `section`; verify the image
/// against `RAM_SOURCE`.  Also the ELF type of that section.
fn ram_function(source: &str, section: &str, link: &[&str]) -> (Report, u32) {
    ram_image(source, RAM_SOURCE, section, link)
}

/// Link `binary` with its RAM functions in the output section `section`; verify the image
/// against `source`.  Also the ELF type of that section.
fn ram_image(binary: &str, source: &str, section: &str, link: &[&str]) -> (Report, u32) {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("veneer");
    std::fs::create_dir_all(&dir).unwrap();
    let stem = dir.join(format!(
        "ram-{}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    let file = |ext: &str| stem.with_extension(ext);
    std::fs::write(file("c"), binary).unwrap();
    std::fs::write(file("ld"), RAM_SCRIPT.replace("@NAME@", section)).unwrap();
    let out = Command::new(GCC)
        .args(["-mthumb", "-mcpu=cortex-m4", "-Os", "-nostdlib", "-Wl,-e,save", "-T"])
        .arg(file("ld"))
        .args(link)
        .arg(file("c"))
        .arg("-o")
        .arg(file("elf"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let bytes = std::fs::read(file("elf")).unwrap();
    // The type of the section the RAM address is in, from the section headers.
    let word = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    let half = |o: usize| u16::from_le_bytes(bytes[o..o + 2].try_into().unwrap()) as usize;
    let (shoff, shentsize, shnum) = (word(32) as usize, half(46), half(48));
    let ty = (0..shnum)
        .map(|i| shoff + i * shentsize)
        .find(|&o| word(o + 12) == 0x2009_e000 && word(o + 8) & 2 != 0)
        .map(|o| word(o + 4))
        .expect("a section at the RAM address");
    let image = Image::from_elf(&bytes).expect("load ELF");
    std::fs::write(file("c"), source).unwrap();
    let prog = cverif::c::parse_files(&[file("c")], &cverif::c::Options::for_image(&image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    let r = verify(&prog, &image, &opts);
    for ext in ["c", "ld", "elf"] {
        let _ = std::fs::remove_file(file(ext));
    }
    (r, ty)
}

/// GNU ld gives an output section whose name starts with `.rel` the type `SHT_REL`
/// (`.rela`: `SHT_RELA`) even when it holds code and data: the `.relocate` of the Atmel
/// linker scripts.  It is allocated and loaded, so it is the program's memory whatever its
/// type (#193): the RAM function in it is verified, its callers through the veneer are, and
/// the table is compared.  Code or data in it that is not the source's is still reported.
#[test]
fn code_and_data_in_a_section_typed_as_relocations() {
    if !have_gcc() {
        return;
    }
    for (section, ty) in [(".relocate", 9), (".relax", 4), (".data", 1)] {
        for link in [&[][..], &["-Wl,--emit-relocs"]] {
            let what = format!("{section} {link:?}");
            let (r, found) = ram_function(RAM_SOURCE, section, link);
            assert_eq!(found, ty, "{what}: the type GNU ld gives the section");
            for f in ["burn", "save"] {
                assert_eq!(*status(&r, f), Status::Proved, "{what}\n{}", describe(&r));
            }
            assert_eq!((r.data_checked, &r.data_issues), (1, &Vec::new()), "{what}");
            assert_eq!(r.veneers, 1, "{what}");
            // The RAM function does something else.
            let (r, _) = ram_function(&RAM_SOURCE.replace("v & 1", "v & 2"), section, link);
            assert!(
                matches!(status(&r, "burn"), Status::Mismatch(_)),
                "{what}\n{}",
                describe(&r)
            );
            assert_ne!(*status(&r, "save"), Status::Proved, "{what}\n{}", describe(&r));
            // The table has another value.
            let (r, _) = ram_function(&RAM_SOURCE.replace("3, 4}", "3, 5}"), section, link);
            assert_eq!(r.data_issues.len(), 1, "{what}: {:?}", r.data_issues);
            assert!(r.data_issues[0].contains("table"), "{what}: {:?}", r.data_issues);
        }
    }
}

/// RAM functions that take what they need from their own literal pools: `burn` a constant,
/// the address of a peripheral and the address of a variable, `peek` the address of another
/// variable, which lies in the same section after the functions.
const POOL_SOURCE: &str = r#"
#include <stdint.h>
extern int counter;
int other = 5;
__attribute__((section(".ramfunc"), noinline)) int burn(uint32_t v)
{
    __asm__ volatile("isb");
    *(volatile uint32_t *)0x40022010 = v ^ 0x12345678;
    counter++;
    return v & 1;
}
int counter = 3;
__attribute__((section(".ramfunc"), noinline)) int peek(void)
{
    return other;
}
int save(uint32_t a, uint32_t b)
{
    if (burn(a))
        return 1;
    return burn(b) + peek();
}
int plain(int x)
{
    return x + other;
}
"#;

fn assumes_ram_code(r: &Report, name: &str) -> bool {
    let f = r.funcs.iter().find(|f| f.name == name).expect("function");
    f.assumes.iter().any(|a| a.starts_with("code in writable memory"))
}

/// A function in a section that is writable and executable (the `.data` or `.relocate` a
/// startup routine copies to SRAM) reads its constants from the literal pool after its
/// instructions (#193).  The pool is part of the function as its instructions are: both are
/// taken as the image loads them, and the result says so.  A pool word that is not the
/// source's is a difference, and the variables of the same section, which the same `$d`
/// mapping symbol covers, keep contents nobody knows.
#[test]
fn a_ram_function_reads_its_own_literal_pool() {
    if !have_gcc() {
        return;
    }
    for section in [".data", ".relocate", ".relax"] {
        let what = section.to_string();
        let (r, _) = ram_image(POOL_SOURCE, POOL_SOURCE, section, &[]);
        for f in ["burn", "peek", "save", "plain"] {
            assert_eq!(*status(&r, f), Status::Proved, "{what}\n{}", describe(&r));
        }
        // What the functions in RAM rest on is named.  (So it is for `save`, in flash, which
        // keeps `b` in a register `burn`'s code is seen not to change.)  A function of flash
        // that runs no code of RAM rests on no such thing, whatever memory it reads.
        assert!(assumes_ram_code(&r, "burn"), "{what}\n{}", describe(&r));
        assert!(assumes_ram_code(&r, "peek"), "{what}\n{}", describe(&r));
        assert!(!assumes_ram_code(&r, "plain"), "{what}\n{}", describe(&r));
        // Another constant in the pool, another address in the pool: the instructions are
        // the same, the words after them are not.
        for (from, to) in [
            ("0x12345678", "0x12345679"),
            ("0x40022010", "0x40023010"),
            ("counter++", "other++"),
        ] {
            let (r, _) = ram_image(&POOL_SOURCE.replace(from, to), POOL_SOURCE, section, &[]);
            assert!(
                matches!(status(&r, "burn"), Status::Mismatch(_)),
                "{what} {to}\n{}",
                describe(&r)
            );
            assert_eq!(*status(&r, "peek"), Status::Proved, "{what} {to}\n{}", describe(&r));
        }
        // A word of the section outside the function is not what the image loads there:
        // `other` is 5 when the program starts and may be anything when `peek` runs.
        let (r, _) = ram_image(
            POOL_SOURCE,
            &POOL_SOURCE.replace("return other;", "return 5;"),
            section,
            &[],
        );
        assert!(
            matches!(status(&r, "peek"), Status::Mismatch(_)),
            "{what}\n{}",
            describe(&r)
        );
    }
}
