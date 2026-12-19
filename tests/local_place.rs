//! A branch decided by the address of a local (issue #197): MicroPython measures its stack
//! by subtracting the address of a local from the stack top (`mp_stack_usage`) and compares
//! the result with a limit (`mp_stack_check`).  The standard does not say where a local
//! lives, so the source's branch is whatever the binary's choice of a place makes it: the
//! local is placed where the binary's own test has it (a slot of its frame, read from the
//! machine code), the same place on every path, and the pairs of paths no input takes with
//! the local there are dropped.  A binary whose test goes the other way, reads another
//! limit, tests a place its frame cannot hold the local at, or tests one place and passes
//! another is still a difference.
//!
//! The bodies are what GCC 16 emits at -Os for the source, written out so that the tests
//! do not depend on the compiler's choices.  The tests skip themselves when the cross
//! compiler (used as the assembler) is not installed.

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const GCC: &str = "arm-none-eabi-gcc";

const SOURCE: &str = "
struct state { char *stack_top; unsigned stack_limit; unsigned other; } st;
void nlr_jump(void *v) __attribute__((noreturn));
void note(void);
void fine(void);
unsigned keep(volatile int *p);
__attribute__((noreturn, noinline)) void raise_depth(void) { nlr_jump(0); }
static inline unsigned stack_usage(void) { volatile int dummy; return st.stack_top - (char *)&dummy; }
static inline int over(unsigned limit) { return stack_usage() >= limit; }
struct pair { int a, b; };
static inline unsigned usage_arr(void) { volatile char buf[16]; return st.stack_top - (char *)&buf[4]; }
static inline unsigned usage_rec(void) { volatile struct pair p; return st.stack_top - (char *)&p.b; }
void stack_check(void) { if (stack_usage() >= st.stack_limit) raise_depth(); }
void two_levels(void) { if (over(st.stack_limit)) raise_depth(); }
void array_local(void) { if (usage_arr() >= st.stack_limit) raise_depth(); }
void struct_local(void) { if (usage_rec() >= st.stack_limit) raise_depth(); }
void twice(void)
{
    if (stack_usage() >= st.stack_limit)
        raise_depth();
    note();
    if (stack_usage() >= st.other)
        raise_depth();
}
unsigned both(void)
{
    volatile int dummy;
    if ((unsigned)(st.stack_top - (char *)&dummy) >= st.stack_limit)
        raise_depth();
    return keep(&dummy);
}
void either(void)
{
    if (stack_usage() >= st.stack_limit)
        note();
    else
        fine();
}
";

const RAISE: &str = "
    push {r3, lr}
    movs r0, #0
    bl nlr_jump
";

/// The local at `sp0 - 12` (`stack_check`, `two_levels`), or the structure at `sp0 - 16`
/// with its second member there (`struct_local`).
const CHECK: &str = "
    push {r0, r1, r2, lr}
    ldr r2, =st
    add r1, sp, #4
    ldr r3, [r2]
    ldr r2, [r2, #4]
    subs r3, r3, r1
    cmp r2, r3
    bhi 1f
    bl raise_depth
1:
    add sp, sp, #12
    pop {pc}
    .ltorg
";

/// The array at `sp0 - 24`, its fifth byte at `sp0 - 20`.
const ARRAY: &str = "
    push {r0, r1, r2, r3, r4, lr}
    ldr r2, =st
    add r1, sp, #4
    ldr r3, [r2]
    ldr r2, [r2, #4]
    subs r3, r3, r1
    cmp r2, r3
    bhi 1f
    bl raise_depth
1:
    add sp, sp, #20
    pop {pc}
    .ltorg
";

/// The two copies of the inlined routine have their local at `sp0 - 16` and `sp0 - 12`.
const TWICE: &str = "
    push {r0, r1, r4, lr}
    mov r2, sp
    ldr r4, =st
    ldr r3, [r4]
    subs r3, r3, r2
    ldr r2, [r4, #4]
    cmp r2, r3
    bhi 2f
1:
    bl raise_depth
2:
    bl note
    ldr r3, [r4]
    add r2, sp, #4
    subs r3, r3, r2
    ldr r2, [r4, #8]
    cmp r2, r3
    bls 1b
    add sp, sp, #8
    pop {r4, pc}
    .ltorg
";

/// The local at `sp0 - 12`, tested and then passed to `keep`.
const BOTH: &str = "
    push {r0, r1, r2, lr}
    ldr r2, =st
    ldr r3, [r2]
    ldr r2, [r2, #4]
    add r0, sp, #4
    subs r3, r3, r0
    cmp r3, r2
    bcc 1f
    bl raise_depth
1:
    bl keep
    add sp, sp, #12
    pop {pc}
    .ltorg
";

const EITHER: &str = "
    push {r0, r1, r2, lr}
    ldr r2, =st
    add r1, sp, #4
    ldr r3, [r2]
    ldr r2, [r2, #4]
    subs r3, r3, r1
    cmp r2, r3
    bhi 2f
    bl note
1:
    add sp, sp, #12
    pop {pc}
2:
    bl fine
    b 1b
    .ltorg
";

/// `either` with two tests, of the places `sp0 - 12` and `sp0 - 8`: `fine` where neither is
/// over the limit, `note` where both are, and between the two (over the limit at one place
/// and not at the other) a call the source makes on no path.  Each of the source's two paths
/// is ruled out there for one of the two places, but not both for the same place.
const EITHER_TWO_PLACES: &str = "
    push {r0, r1, r2, lr}
    ldr r2, =st
    add r1, sp, #4
    ldr r3, [r2]
    ldr r2, [r2, #4]
    subs r0, r3, r1
    cmp r2, r0
    bhi 2f
    add r1, sp, #8
    subs r0, r3, r1
    cmp r2, r0
    bhi 3f
    bl note
1:
    add sp, sp, #12
    pop {pc}
2:
    bl fine
    b 1b
3:
    bl raise_depth
    .ltorg
";

const BODIES: [(&str, &str); 8] = [
    ("raise_depth", RAISE),
    ("stack_check", CHECK),
    ("two_levels", CHECK),
    ("array_local", ARRAY),
    ("struct_local", CHECK),
    ("twice", TWICE),
    ("both", BOTH),
    ("either", EITHER),
];

fn have(cc: &str) -> bool {
    Command::new(cc)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("local_place");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A path of its own for each use (tests run at the same time).
fn fresh(stem: &str, ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    dir().join(format!(
        "{stem}-{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

/// An object with the functions of the source, `name` built from `body` instead of its own.
fn assemble(changed: &[(&str, &str)]) -> PathBuf {
    let mut text = String::from(" .syntax unified\n .thumb\n .text\n");
    for (name, body) in BODIES {
        let body = changed.iter().find(|c| c.0 == name).map_or(body, |c| c.1);
        text.push_str(&format!(
            " .global {name}\n .type {name}, %function\n .p2align 2\n .thumb_func\n{name}:\n{body}\n .size {name}, . - {name}\n"
        ));
    }
    text.push_str(" .bss\n .global st\n .p2align 2\n st: .space 12\n .size st, 12\n .type st, %object\n");
    let (src, obj) = (fresh("asm", "S"), fresh("obj", "o"));
    std::fs::write(&src, text).unwrap();
    let out = Command::new(GCC)
        .args(["-mthumb", "-mcpu=cortex-m3", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "assembler failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    obj
}

fn check(obj: &Path) -> Report {
    let image = Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF");
    let src = fresh("src", "c");
    std::fs::write(&src, SOURCE).unwrap();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).expect("parse C");
            let mut opts = Options::default();
            opts.jobs = 1;
            opts.work_limit = 30_000;
            verify(&prog, &image, &opts)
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

fn describe(r: &Report) -> String {
    let mut s = String::new();
    for f in &r.funcs {
        s.push_str(&format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()));
    }
    s
}

/// `name` built from its body with `from` replaced by `to` is a difference.
fn differs(what: &str, name: &str, from: &str, to: &str) {
    let body = BODIES.iter().find(|b| b.0 == name).unwrap().1;
    assert!(body.contains(from), "{what}: `{from}` is not in the body of {name}");
    let r = check(&assemble(&[(name, &body.replacen(from, to, 1))]));
    assert!(
        matches!(&func(&r, name).status, Status::Mismatch(_)),
        "{what}:\n{}",
        describe(&r)
    );
}

#[test]
fn local_of_an_inlined_callee_is_placed_in_the_callers_frame() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let r = check(&assemble(&[]));
    // Inlined, inlined two levels deep, an array, a structure, two copies in one caller, the
    // local of the function itself (tested and then passed on), and both ways calling.
    for (name, _) in BODIES {
        assert_eq!(func(&r, name).status, Status::Proved, "{name}:\n{}", describe(&r));
    }
}

#[test]
fn test_the_other_way_round_is_a_mismatch() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    differs("raises below the limit", "stack_check", "bhi 1f", "bls 1f");
    differs("raises below the limit", "two_levels", "bhi 1f", "bls 1f");
    differs("raises below the limit", "array_local", "bhi 1f", "bls 1f");
    differs("raises below the limit", "both", "bcc 1f", "bcs 1f");
    differs("the two calls swapped", "either", "bhi 2f", "bls 2f");
    differs("second test inverted", "twice", "bls 1b", "bhi 1b");
    differs("first test inverted", "twice", "bhi 2f", "bls 2f");
    // (Not the same as the source's `>=` where the two are equal.)
    differs("raises only above the limit", "stack_check", "bhi 1f", "bhs 1f");
}

#[test]
fn another_limit_or_top_is_a_mismatch() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    differs(
        "limit read from `other`",
        "stack_check",
        "ldr r2, [r2, #4]",
        "ldr r2, [r2, #8]",
    );
    differs(
        "limit read from `other`",
        "struct_local",
        "ldr r2, [r2, #4]",
        "ldr r2, [r2, #8]",
    );
    differs(
        "second limit read from `stack_limit`",
        "twice",
        "ldr r2, [r4, #8]",
        "ldr r2, [r4, #4]",
    );
    differs(
        "top read from `stack_limit`",
        "stack_check",
        "ldr r3, [r2]",
        "ldr r3, [r2, #4]",
    );
    differs(
        "usage one more",
        "stack_check",
        "subs r3, r3, r1",
        "subs r3, r3, r1\n adds r3, #1",
    );
    differs(
        "usage doubled",
        "stack_check",
        "subs r3, r3, r1",
        "subs r3, r3, r1\n lsls r3, r3, #1",
    );
}

#[test]
fn place_the_frame_cannot_hold_the_local_at_is_a_mismatch() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    // In the caller's frame, above the entry stack pointer.
    differs("above the frame", "stack_check", "add r1, sp, #4", "add r1, sp, #20");
    // The last word of the frame holds an `int`; one that starts there and ends above does not.
    differs(
        "across the top of the frame",
        "stack_check",
        "add r1, sp, #4",
        "add r1, sp, #14",
    );
    // Not aligned for an `int`.
    differs(
        "not aligned",
        "stack_check",
        "add r1, sp, #4",
        "add r1, sp, #4\n adds r1, #2",
    );
    // The array's fifth byte 8 bytes below the top: its last 4 bytes would be the caller's.
    differs(
        "array across the top",
        "array_local",
        "add r1, sp, #4",
        "add r1, sp, #16",
    );
    // Below everything the function's code allocates.
    differs("below the frame", "stack_check", "add r1, sp, #4", "sub r1, sp, #64");
    // No place at all: the stack top itself.
    differs("no place", "stack_check", "add r1, sp, #4", "mov r1, r3");
}

#[test]
fn any_place_in_the_frame_will_do() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    // The compiler's choice is not the source's business: another slot of the same frame.
    for (name, from, to) in [
        ("stack_check", "add r1, sp, #4", "add r1, sp, #8"),
        ("stack_check", "add r1, sp, #4", "mov r1, sp"),
        ("array_local", "add r1, sp, #4", "add r1, sp, #8"),
        // The two copies of the inlined routine in one slot: their locals do not live at
        // the same time.
        ("twice", "add r2, sp, #4", "mov r2, sp"),
    ] {
        let body = BODIES.iter().find(|b| b.0 == name).unwrap().1;
        assert!(body.contains(from));
        let r = check(&assemble(&[(name, &body.replacen(from, to, 1))]));
        assert_eq!(
            func(&r, name).status,
            Status::Proved,
            "{name} with `{to}`:\n{}",
            describe(&r)
        );
    }
}

#[test]
fn one_place_tested_and_another_passed_is_not_proved() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    // `keep` receives the address of another slot than the one the test measured from: with
    // the local at either, one of the two is not what the source computes.  (Not proved:
    // reported as a local kept at two places, since the place a path was ruled out under is
    // a choice among those the binary's test allows, not shown to be the only one.)
    let r = check(&assemble(&[(
        "both",
        &BOTH.replacen("bl keep", "add r0, sp, #8\n bl keep", 1),
    )]));
    assert!(
        matches!(&func(&r, "both").status, Status::Mismatch(_) | Status::Unsupported(_)),
        "{}",
        describe(&r)
    );
    // The same slot passed again is the source's.
    let r = check(&assemble(&[(
        "both",
        &BOTH.replacen("bl keep", "add r0, sp, #4\n bl keep", 1),
    )]));
    assert_eq!(func(&r, "both").status, Status::Proved, "{}", describe(&r));
}

#[test]
fn paths_are_ruled_out_under_one_place_only() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let r = check(&assemble(&[("either", EITHER_TWO_PLACES)]));
    assert!(
        matches!(&func(&r, "either").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}
