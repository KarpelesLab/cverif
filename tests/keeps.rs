//! Callers that rely on the registers a callee leaves alone (gcc's `-fipa-ra`): a function
//! of the same translation unit that does not touch `r0` lets its caller keep a pointer
//! there across the call.  cverif follows every path of the code the call reaches and
//! keeps, after the call, only the registers that code leaves as it found them on all of
//! them.  A binary whose callee clobbers such a register on one path (the callee still
//! correct by itself) must not be proved.  The same holds over the callee's loops, and the
//! callees it calls in turn (issue #64).
//!
//! The tests that build objects skip themselves when the cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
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

/// The source of every binary below.
const SOURCE: &str = r#"
struct s { int a; int b; };
void ext(struct s *p, int w);
__attribute__((noinline)) void touch(struct s *p, int v) {
    if (v > 0)
        p->a = v;
    else
        p->b = v;
}
void g(struct s *p, int v, int w) {
    touch(p, v);
    p->b += w;
}
void h(struct s *p, int v, int w) {
    touch(p, v);
    ext(p, w);
}
"#;

/// The binary gcc makes of `SOURCE` at -O2 keeps `p` in r0 and `w` in r2 across the call to
/// `touch`; the same, written out, with `touch` changed as each mutant says.
const ASM: &str = r#"
    .syntax unified
    .thumb
    .text
    .global touch
    .type touch, %function
    .thumb_func
touch:
    cmp     r1, #0
    ble     1f
    str     r1, [r0]
    bx      lr
1:  str     r1, [r0, #4]
    bx      lr
    .size touch, .-touch
    .global g
    .type g, %function
    .thumb_func
g:
    push    {r3, lr}
    bl      touch
    ldr     r3, [r0, #4]
    add     r3, r3, r2
    str     r3, [r0, #4]
    pop     {r3, pc}
    .size g, .-g
    .global h
    .type h, %function
    .thumb_func
h:
    push    {r3, lr}
    bl      touch
    mov     r1, r2
    pop     {r3, lr}
    b.w     ext
    .size h, .-h
"#;

/// Build an object from `text` (assembly, or C with `lang` "c").
fn build(text: &str, lang: &str, flags: &[&str]) -> Image {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("keeps");
    std::fs::create_dir_all(&dir).unwrap();
    let n = SERIAL.fetch_add(1, Ordering::Relaxed);
    let stem = dir.join(format!("{}-{n}", std::process::id()));
    let (src, obj) = (
        stem.with_extension(if lang == "c" { "c" } else { "s" }),
        stem.with_extension("o"),
    );
    std::fs::write(&src, text).unwrap();
    let out = cc_cache::output(
        Command::new(GCC)
            .args(["-mthumb", "-mcpu=cortex-m4", "-ffreestanding", "-c"])
            .args(flags)
            .arg(&src)
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&obj);
    image
}

fn source(text: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("keeps");
    std::fs::create_dir_all(&dir).unwrap();
    let n = SERIAL.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!("src-{}-{n}.c", std::process::id()));
    std::fs::write(&path, text).unwrap();
    path
}

fn check(image: &Image) -> Report {
    check_with(image, SOURCE)
}

fn check_with(image: &Image, text: &str) -> Report {
    let src = source(text);
    let prog =
        cverif::c::parse_files(std::slice::from_ref(&src), &cverif::c::Options::for_image(image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.work_limit = 30_000;
        built.jobs = 2;
        built
    };
    let mut r = verify(&prog, image, &opts);
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    r.funcs.retain(|f| f.library.is_none());
    let _ = std::fs::remove_file(&src);
    r
}

fn describe(r: &Report) -> String {
    r.funcs
        .iter()
        .map(|f| format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()))
        .collect()
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the report\n{}", describe(r)))
        .status
}

#[test]
fn callers_that_rely_on_registers_a_callee_keeps_are_proved() {
    if !have_gcc() {
        return;
    }
    for image in [build(SOURCE, "c", &["-O2"]), build(ASM, "s", &[])] {
        let r = check(&image);
        for f in ["touch", "g", "h"] {
            assert_eq!(*status(&r, f), Status::Proved, "{f}\n{}", describe(&r));
        }
    }
}

/// (what `touch` has, what the mutant has instead, the callers that must not be proved)
const MUTANTS: &[(&str, &str, &[&str])] = &[
    // r0 moved on one path (touch itself still stores where the source does)
    (
        "1:  str     r1, [r0, #4]",
        "1:  adds    r0, r0, #4\n    str     r1, [r0]",
        &["g"],
    ),
    // r2 clobbered on one path
    (
        "1:  str     r1, [r0, #4]",
        "1:  str     r1, [r0, #4]\n    movs r2, #0",
        &["g", "h"],
    ),
    // r0 clobbered on the other path, after the store
    (
        "    str     r1, [r0]\n",
        "    str     r1, [r0]\n    movs    r0, #1\n",
        &["g"],
    ),
];

#[test]
fn a_caller_relying_on_a_register_the_callee_changes_is_not_proved() {
    if !have_gcc() {
        return;
    }
    for (i, (from, to, callers)) in MUTANTS.iter().enumerate() {
        assert!(ASM.contains(from), "mutant {i}: {from:?} not in the binary");
        let image = build(&ASM.replacen(from, to, 1), "s", &[]);
        let r = check(&image);
        for f in *callers {
            let s = status(&r, f);
            assert!(
                matches!(s, Status::Mismatch(..)),
                "mutant {i}: {f} must be a mismatch\n{}",
                describe(&r)
            );
        }
    }
}

/// A loop that keeps its counter in r3 and a pointer in ip across calls (ARM Compiler 5
/// does, where it knows the callees leave them alone), one callee polling in a loop of its
/// own (issue #64).  What the callee keeps is proved over its loop, once, instead of the
/// callee being followed into at every call.
const LOOP_SOURCE: &str = r#"
#define DATA (*(volatile unsigned *)0x40000000u)
#define OP   (*(volatile unsigned *)0x40000004u)
#define STAT (*(volatile unsigned *)0x40000008u)

__attribute__((noinline)) void wait_idle(void) { while (STAT & 1u) ; }
__attribute__((noinline)) void put2(const unsigned *p) { DATA = p[0]; DATA = p[1]; }
__attribute__((noinline)) void get2(unsigned *p) { p[0] = DATA; p[1] = DATA; }

void blocks(unsigned *out, const unsigned *in, int n, unsigned op)
{
    int i;
    for (i = 0; i < n; i++) {
        put2(in + 2 * i);
        OP = op;
        wait_idle();
        get2(out + 2 * i);
    }
}
"#;

/// The caller (counter in r3, `out` in ip), and the callees as gcc builds them when told not
/// to touch r3 and ip.
const LOOP_CALLER: &str = r#"
    .syntax unified
    .thumb
    .text
    .global blocks
    .type blocks, %function
    .thumb_func
blocks:
    push    {r4, r5, r6, r7, lr}
    mov     ip, r0
    mov     r4, r3
    mov     r5, r2
    mov     r6, r1
    movs    r3, #0
    b       2f
1:  lsls    r7, r3, #3
    adds    r0, r7, r6
    bl      put2
    ldr     r0, =0x40000004
    str     r4, [r0]
    bl      wait_idle
    mov     r0, ip
    adds    r0, r7, r0
    bl      get2
    adds    r3, r3, #1
2:  cmp     r3, r5
    blt     1b
    pop     {r4, r5, r6, r7, pc}
    .ltorg
    .size blocks, .-blocks
    .global put2
    .type put2, %function
    .thumb_func
put2:
    movs    r2, #128
    ldr     r1, [r0]
    lsls    r2, r2, #23
    str     r1, [r2]
    ldr     r1, [r0, #4]
    str     r1, [r2]
    bx      lr
    .size put2, .-put2
    .global get2
    .type get2, %function
    .thumb_func
get2:
    movs    r2, #128
    lsls    r2, r2, #23
    ldr     r1, [r2]
    str     r1, [r0]
    ldr     r2, [r2]
    str     r2, [r0, #4]
    bx      lr
    .size get2, .-get2
"#;

const LOOP_WAIT: &str = r#"
    .global wait_idle
    .type wait_idle, %function
    .thumb_func
wait_idle:
    movs    r1, #1
    ldr     r0, =0x40000008
1:  ldr     r2, [r0]
    tst     r1, r2
    bne     1b
    bx      lr
    .ltorg
    .size wait_idle, .-wait_idle
"#;

/// The same with the polling done by a routine of its own, which `wait_idle` calls in its
/// loop (saving r3 with lr, as ARM Compiler 5 does to keep the stack aligned).
const NEST_SOURCE: &str = r#"
#define DATA (*(volatile unsigned *)0x40000000u)
#define OP   (*(volatile unsigned *)0x40000004u)
#define STAT (*(volatile unsigned *)0x40000008u)

__attribute__((noinline)) unsigned poll(void) { return STAT & 1u; }
__attribute__((noinline)) void wait_idle(void) { while (poll()) ; }
__attribute__((noinline)) void put2(const unsigned *p) { DATA = p[0]; DATA = p[1]; }
__attribute__((noinline)) void get2(unsigned *p) { p[0] = DATA; p[1] = DATA; }

void blocks(unsigned *out, const unsigned *in, int n, unsigned op)
{
    int i;
    for (i = 0; i < n; i++) {
        put2(in + 2 * i);
        OP = op;
        wait_idle();
        get2(out + 2 * i);
    }
}
"#;

const NEST_WAIT: &str = r#"
    .global poll
    .type poll, %function
    .thumb_func
poll:
    ldr     r0, =0x40000008
    ldr     r0, [r0]
    and     r0, r0, #1
    bx      lr
    .ltorg
    .size poll, .-poll
    .global wait_idle
    .type wait_idle, %function
    .thumb_func
wait_idle:
    push    {r3, lr}
1:  bl      poll
    cmp     r0, #0
    bne     1b
    pop     {r3, pc}
    .size wait_idle, .-wait_idle
"#;

#[test]
fn a_loop_keeping_registers_across_a_callee_with_a_loop_is_proved() {
    if !have_gcc() {
        return;
    }
    let variants: [(&str, String, &[&str]); 3] = [
        (
            LOOP_SOURCE,
            format!("{LOOP_CALLER}{LOOP_WAIT}"),
            &["wait_idle", "put2", "get2", "blocks"],
        ),
        (
            NEST_SOURCE,
            format!("{LOOP_CALLER}{NEST_WAIT}"),
            &["poll", "wait_idle", "blocks"],
        ),
        // r3 changed in wait_idle's loop, but restored from where its entry pushed it
        (
            NEST_SOURCE,
            format!("{LOOP_CALLER}{NEST_WAIT}").replacen(
                "    cmp     r0, #0\n",
                "    movs    r3, #7\n    cmp     r0, #0\n",
                1,
            ),
            &["wait_idle", "blocks"],
        ),
    ];
    for (i, (text, asm, names)) in variants.iter().enumerate() {
        let r = check_with(&build(asm, "s", &[]), text);
        for f in *names {
            assert_eq!(*status(&r, f), Status::Proved, "variant {i}: {f}\n{}", describe(&r));
        }
    }
}

/// (the source, the callees of `blocks`, what they have, what the mutant has instead)
const LOOP_MUTANTS: &[(&str, &str, &str, &str)] = &[
    // wait_idle changes r3 on the way round its loop only
    (
        LOOP_SOURCE,
        LOOP_WAIT,
        "    bne     1b\n",
        "    beq     2f\n    movs    r3, #0\n    b       1b\n2:\n",
    ),
    // ... or ip
    (
        LOOP_SOURCE,
        LOOP_WAIT,
        "    bne     1b\n",
        "    beq     2f\n    mov     ip, r2\n    b       1b\n2:\n",
    ),
    // wait_idle keeps ip, but poll, which it calls in its loop, changes it
    (
        NEST_SOURCE,
        NEST_WAIT,
        "    and     r0, r0, #1\n",
        "    and     r0, r0, #1\n    mov     ip, r0\n",
    ),
    // r3 restored from a slot wait_idle's loop overwrites
    (
        NEST_SOURCE,
        NEST_WAIT,
        "    cmp     r0, #0\n",
        "    str     r0, [sp]\n    cmp     r0, #0\n",
    ),
    // r3 not restored: what was pushed from it is popped into r2, the return address into r3
    (
        NEST_SOURCE,
        NEST_WAIT,
        "    pop     {r3, pc}\n",
        "    pop     {r2, r3}\n    bx      r3\n",
    ),
];

#[test]
fn a_loop_relying_on_a_register_a_looping_callee_changes_is_not_proved() {
    if !have_gcc() {
        return;
    }
    for (i, (text, wait, from, to)) in LOOP_MUTANTS.iter().enumerate() {
        assert!(wait.contains(from), "mutant {i}: {from:?} not in the callee");
        let asm = format!("{LOOP_CALLER}{}", wait.replacen(from, to, 1));
        let r = check_with(&build(&asm, "s", &[]), text);
        let s = status(&r, "blocks");
        assert!(
            matches!(s, Status::Mismatch(..)),
            "mutant {i}: blocks must be a mismatch\n{}",
            describe(&r)
        );
    }
}

/// #177. GCC 16 at -Os -fno-optimize-sibling-calls on Cortex-M3 leaves
/// both of compute's other arguments in place across the tree traversal.
/// Use the emitted halfwords so the test also exercises this calling
/// sequence on hosts where the installed compiler allocates differently.
const SUM: &[u16] = &[
    0xb570, 0x4604, 0xb148, // push {r4,r5,r6,lr}, mov r4,r0, cbz r0,done
    0xe9d0, 0x6000, // ldrd r6,r0,[r0]
    0xf7ff, 0xfff9, // bl sum
    0x4605, 0x68a0, // mov r5,r0, ldr r0,[r4,#8]
    0xf7ff, 0xfff5, // bl sum
    0x4405, 0x19a8, // add r5,r0, adds r0,r5,r6
    0xbd70, // done: pop {r4,r5,r6,pc}
];

fn tree(sum: &[u16], certify: bool) -> Report {
    let src = "typedef struct Node Node;
        struct Node { unsigned value; Node *left, *right; };
        unsigned sum(Node *t) {
            if (!t) return 0;
            return t->value + sum(t->left) + sum(t->right);
        }
        unsigned combine(unsigned a, unsigned b, unsigned c) { return (a + b) ^ c; }
        unsigned compute(Node *t, unsigned y, unsigned z) { return combine(sum(t), y, z); }";
    let combine = 0x10000 + 2 * sum.len();
    let names = format!("10000 T sum\n{combine:x} T combine\n{:x} T compute\n", combine + 6);
    // The first BL returns six halfwords after combine. Adjust its
    // backward displacement for each variant of sum.
    let back = 0u16.wrapping_sub(sum.len() as u16 + 6);
    let tail = [
        0x4408, 0x4050, 0x4770, // combine: add r0,r1, eors r0,r2, bx lr
        0xb508, 0xf7ff, back, 0xf7ff, 0xfff8, 0xbd08, // push {r3,lr}, bl sum, bl combine, pop {r3,pc}
    ];
    let code: Vec<u8> = sum.iter().chain(&tail).flat_map(|w| w.to_le_bytes()).collect();
    let mut image = Image::from_raw(&code, 0x10000, &names).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
    let mut read = cverif::c::Options::for_image(&image);
    read.hosted = Some(false);
    let prog = cverif::c::parse_text("sample.c", src, &read).unwrap();
    let mut opts = Options::default();
    opts.jobs = 1;
    opts.certify = certify;
    opts.work_limit = 100_000;
    opts.limits.max_depth = 7;
    opts.merge = false;
    opts.joins = false;
    verify(&prog, &image, &opts)
}

#[test]
fn registers_kept_across_recursive_calls() {
    for certify in [false, true] {
        let r = tree(SUM, certify);
        for name in ["sum", "combine", "compute"] {
            assert_eq!(*status(&r, name), Status::Proved, "{}", describe(&r));
        }
        let caller = r.funcs.iter().find(|f| f.name == "compute").unwrap();
        assert!(caller.unconditional);
        assert_eq!(caller.paths, 1);
    }
}

#[test]
fn a_recursive_clobber_invalidates_the_caller_even_when_the_callee_proves() {
    let mut base = SUM.to_vec();
    base[2] = 0xb150; // cbz r0,base
    base.extend([0x2100, 0xbd70]); // base: movs r1,#0, pop {r4,r5,r6,pc}

    let mut recursive = SUM.to_vec();
    recursive[2] = 0xb150;
    recursive.insert(11, 0x2200); // movs r2,#0 after the second bl

    // Change r1 only if the left child's result differs from its
    // argument. Assuming r0 survives the call hides this clobber,
    // so finding that r0 changes must trigger a fresh check of r1.
    let mut dependent = SUM.to_vec();
    dependent[2] = 0xb168;
    dependent.splice(
        5..7,
        [
            0x4605, 0xf7ff, 0xfff8, // mov r5,r0, bl sum
            0x4285, 0xbf18, 0x2100, // cmp r5,r0, it ne, movne r1,#0
        ],
    );
    dependent[14] = 0xfff1; // second bl sum

    for sum in [base, recursive, dependent] {
        let r = tree(&sum, false);
        assert_eq!(*status(&r, "sum"), Status::Proved, "{}", describe(&r));
        assert!(matches!(status(&r, "compute"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// #203. GCC 16 at -Os on Cortex-M3 passes a byte of a local array in r1,
/// keeps the next pointer in r2 across both calls and reuses r0 for the
/// second. Use the linked halfwords to pin that register allocation.
fn local_byte(add: [u16; 4], n: u16) -> Report {
    let src = format!(
        r#"
        extern void fill(unsigned char *);
        __attribute__((noinline, noclone)) void add(unsigned *p, unsigned v) {{ *p += v; }}
        void process(unsigned *p) {{
            unsigned char v[8];
            fill(v);
            for (unsigned i = 0; i < {n}; ++i) {{
                if (p[i] & 1) add(p + i, v[i]);
                if (p[i] & 2) add(p + i, v[i]);
                p[i] += 5;
            }}
        }}
    "#
    );
    let end = 0x0500 | (4 * n);
    let process = [
        0xb537, 0x4604, 0x4668, // push {r0-r2,r4,r5,lr}, mov r4,r0, mov r0,sp
        0xf000, 0xf81f, // bl fill
        0x4622, 0x466c, 0xf102, end, // mov r2,r4, mov r4,sp, add r5,r2,#(4*n)
        0x4610, 0x6803, 0x3204, // loop: mov r0,r2, ldr r3,[r0], adds r2,#4
        0x07d9, 0xd502, // lsls r1,r3,#31, bpl second
        0x7821, 0xf7ff, 0xffeb, // ldrb r1,[r4], bl add
        0xf852, 0x3c04, 0x079b, 0xd502, // second: ldr r3,[r2,#-4], lsls r3,r3,#30, bpl update
        0x7821, 0xf7ff, 0xffe4, // ldrb r1,[r4], bl add
        0xf852, 0x3c04, 0x42aa, // update: ldr r3,[r2,#-4], cmp r2,r5
        0xf103, 0x0305, 0xf842, 0x3c04, // add r3,r3,#5, str r3,[r2,#-4]
        0xf104, 0x0401, 0xd1e6, // add r4,r4,#1, bne loop
        0xb003, 0xbd30, // add sp,#12, pop {r4,r5,pc}
    ];
    let code: Vec<u8> = add.iter().chain(&process).flat_map(|w| w.to_le_bytes()).collect();
    let mut image = Image::from_raw(&code, 0x10000, "00010000 T add\n00010008 T process\n").unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
    image.externals.insert(0x10050, "fill".into());
    let mut read = cverif::c::Options::for_image(&image);
    read.hosted = Some(false);
    let prog = cverif::c::parse_text("loop.c", &src, &read).unwrap();
    let mut opts = Options::default();
    opts.jobs = 1;
    opts.work_limit = 100_000;
    verify(&prog, &image, &opts)
}

const ADD: [u16; 4] = [0x6803, 0x440b, 0x6003, 0x4770]; // ldr r3,[r0], add r3,r1, str r3,[r0], bx lr

#[test]
fn a_loop_passing_a_local_byte_at_a_symbolic_offset_keeps_both_pointers() {
    let r = local_byte(ADD, 8);
    for name in ["add", "process"] {
        assert_eq!(*status(&r, name), Status::Proved, "{}", describe(&r));
    }
    let caller = r.funcs.iter().find(|f| f.name == "process").unwrap();
    assert_eq!(caller.paths, 9);
    assert!(
        caller.modulo.iter().any(|(name, _)| name == "add"),
        "{:?}",
        caller.modulo
    );
}

#[test]
fn a_local_byte_does_not_hide_a_clobber_in_the_callee() {
    // One iteration suffices to exhibit both differences without exploring
    // all the call sequences of eight iterations after induction fails.
    let r = local_byte(ADD, 1);
    assert_eq!(*status(&r, "process"), Status::Proved, "{}", describe(&r));
    for add in [
        [0x6803, 0x440b, 0xc008, 0x4770], // stmia r0!,{r3} advances r0 after the store
        [0x6802, 0x440a, 0x6002, 0x4770], // use r2 in place of r3
    ] {
        let r = local_byte(add, 1);
        assert_eq!(*status(&r, "add"), Status::Proved, "{}", describe(&r));
        assert!(matches!(status(&r, "process"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// A callee that saves r0 on the stack, pushes and pops inside its loop, and restores r0
/// from the slot it pushed at its entry: GCC, which takes r0 as an input of the assembly
/// statement only, keeps `product`'s address there across the call (issue #194, micro-ecc's
/// `uECC_vli_modMult_fast` in the Coldcard bootloaders).
const STACK_LOOP_SOURCE: &str = r#"
#include <stdint.h>
typedef void (*mmod_t)(uint32_t *r, uint32_t *p);
__attribute__((noinline)) void mult(uint32_t *result, const uint32_t *a, int n)
{
    register uint32_t *r0 __asm__("r0") = result;
    register const uint32_t *r1 __asm__("r1") = a;
    register int r2 __asm__("r2") = n;
    __asm__ volatile(
        "push {%[r0]}\n\t"
        "1: push {%[r2]}\n\t"
        "ldr r0, [%[r1]]\n\t"
        "pop {%[r2]}\n\t"
        "subs %[r2], #1\n\t"
        "bne 1b\n\t"
        "pop {%[r0]}\n\t"
        : [r1] "+l"(r1), [r2] "+l"(r2)
        : [r0] "l"(r0)
        : "r3", "cc", "memory");
}
void modmult(uint32_t *res, const uint32_t *a, const int *n, mmod_t mmod)
{
    uint32_t product[16];
    mult(product, a, *n);
    mmod(res, product);
}
"#;

/// The caller as GCC 10.3 builds it at -Os: `product` is passed on from r0, where the call
/// to `mult` left it.
const STACK_LOOP_CALLER: &str = r#"
    .syntax unified
    .thumb
    .text
    .global modmult
    .type modmult, %function
    .thumb_func
modmult:
    push    {r4, r5, lr}
    sub     sp, #68
    ldr     r2, [r2]
    mov     r5, r0
    mov     r0, sp
    mov     r4, r3
    bl      mult
    mov     r1, r0
    mov     r0, r5
    blx     r4
    add     sp, #68
    pop     {r4, r5, pc}
    .size modmult, .-modmult
    .global mult
    .type mult, %function
    .thumb_func
mult:
"#;

/// `mult` as the compiler assembles the statement.
const STACK_LOOP_MULT: &str = r#"
    push    {r0}
1:  push    {r2}
    ldr     r0, [r1]
    pop     {r2}
    subs    r2, #1
    bne     1b
    pop     {r0}
    bx      lr
"#;

/// Two nested loops that push four registers and pop them in two steps, the saved r0 read
/// from its slot to store through it between the two (the shape of micro-ecc's Thumb-1
/// multiplication).
const STACK_LOOP_NESTED: &str = r#"
    push    {r4, r5, r6, lr}
    movs    r3, #0
    movs    r6, #0
    push    {r0}
1:  movs    r5, #0
    b       3f
2:  movs    r5, r6
3:  push    {r3, r4, r5, r6}
    ldr     r0, [r1, r5]
    adds    r4, r0, r6
    pop     {r3, r4, r5}
    adds    r3, r3, r0
    pop     {r6}
    adds    r5, #4
    cmp     r5, r6
    ble     3b
    ldr     r0, [sp, #0]
    str     r3, [r0, r6]
    adds    r6, #4
    cmp     r6, r2
    ble     1b
    cmp     r6, r2, lsl #1
    ble     2b
    pop     {r0}
    pop     {r4, r5, r6, pc}
"#;

/// A routine `mult` may call, which keeps every register.
const STACK_LOOP_LEAF: &str = r#"
    .syntax unified
    .thumb
    .text
    .global leaf
    .type leaf, %function
    .thumb_func
leaf:
    bx      lr
    .size leaf, .-leaf
"#;

fn stack_loop(mult: &str) -> Report {
    let image = build(
        &format!("{STACK_LOOP_LEAF}{STACK_LOOP_CALLER}{mult}    .size mult, .-mult\n"),
        "s",
        &[],
    );
    check_with(&image, STACK_LOOP_SOURCE)
}

#[test]
fn a_register_saved_around_a_loop_that_pushes_and_pops_is_kept() {
    if !have_gcc() {
        return;
    }
    for mult in [STACK_LOOP_MULT, STACK_LOOP_NESTED] {
        let r = stack_loop(mult);
        assert_eq!(*status(&r, "modmult"), Status::Proved, "{mult}\n{}", describe(&r));
    }
}

/// (what `mult` has, what the mutant has instead): each leaves r0, on some run, with another
/// value than the one it was called with.
const STACK_LOOP_MUTANTS: &[(&str, &str)] = &[
    // the saved value is popped into another register
    ("    pop     {r0}\n", "    pop     {r3}\n"),
    // another register is saved in the slot
    ("    push    {r0}\n", "    push    {r1}\n"),
    // restored from a register in place of the slot, which is dropped
    ("    pop     {r0}\n", "    mov     r0, r3\n    add     sp, #4\n"),
    // one push more than pops on one way through the loop
    (
        "1:  push    {r2}\n",
        "1:  cmp     r2, #3\n    bne     2f\n    push    {r2}\n2:  push    {r2}\n",
    ),
    // one pop more than pushes on one way through the loop: the last one pops what is above
    (
        "    pop     {r2}\n",
        "    pop     {r2}\n    cmp     r2, #3\n    it      eq\n    popeq   {r3}\n",
    ),
    // the saved slot is stored to in the loop, through the stack pointer
    (
        "    ldr     r0, [r1]\n",
        "    ldr     r0, [r1]\n    str     r0, [sp, #4]\n",
    ),
    // and through a copy of the stack pointer taken before the loop
    (
        "1:  push    {r2}\n    ldr     r0, [r1]\n",
        "    mov     r3, sp\n1:  push    {r2}\n    ldr     r0, [r1]\n    str     r0, [r3]\n",
    ),
    // through an address made in the loop, on one way only
    (
        "    ldr     r0, [r1]\n",
        "    ldr     r0, [r1]\n    add     r3, sp, #4\n    cmp     r2, #3\n    it      eq\n    streq   r0, [r3]\n",
    ),
    // the stack pointer rises past the saved slot in the loop: an exception taken there
    // overwrites it
    (
        "    pop     {r2}\n",
        "    pop     {r2}\n    add     sp, #4\n    sub     sp, #4\n",
    ),
    // through a pointer to the slot left below the stack pointer and read back from there
    (
        "1:  push    {r2}\n    ldr     r0, [r1]\n    pop     {r2}\n",
        "1:  mov     r3, sp\n    push    {r3}\n    add     sp, #4\n    sub     sp, #4\n    pop     {r3}\n    \
         ldr     r0, [r1]\n    str     r0, [r3]\n",
    ),
    // restored, then changed on the way out of the loop only
    (
        "    pop     {r0}\n",
        "    pop     {r0}\n    adds    r0, r0, r2\n    adds    r0, #4\n",
    ),
];

#[test]
fn a_register_a_loop_that_pushes_and_pops_does_not_restore_is_not_kept() {
    if !have_gcc() {
        return;
    }
    for (i, (from, to)) in STACK_LOOP_MUTANTS.iter().enumerate() {
        assert!(STACK_LOOP_MULT.contains(from), "mutant {i}: {from:?} not in the binary");
        let r = stack_loop(&STACK_LOOP_MULT.replacen(from, to, 1));
        let s = status(&r, "modmult");
        assert!(
            matches!(s, Status::Mismatch(..)),
            "mutant {i}: modmult must be a mismatch\n{}",
            describe(&r)
        );
    }
}

/// (what `mult` is instead): each stores through a word read from stack memory whose
/// contents are unknown, which may be the address of the slot r0 was saved in, and restores
/// r0 from that slot.
const STACK_GARBAGE_MUTANTS: &[&str] = &[
    // the address of the slot, left below the stack pointer and read back once the stack
    // pointer is under it again (no loop)
    "    push    {r0}\n    mov     r3, sp\n    push    {r3}\n    add     sp, #4\n    sub     sp, #4\n    \
     pop     {r3}\n    str     r2, [r3]\n    pop     {r0}\n    bx      lr\n",
    // a word of the stack nothing stored to
    "    push    {r0}\n    sub     sp, #4\n    pop     {r3}\n    str     r2, [r3]\n    pop     {r0}\n    bx      lr\n",
    // the same in a loop
    "    push    {r0}\n1:  sub     sp, #4\n    pop     {r3}\n    str     r2, [r3]\n    subs    r2, #1\n    \
     bne     1b\n    pop     {r0}\n    bx      lr\n",
    // read without moving the stack pointer, and offset
    "    push    {r0}\n    sub     sp, #8\n    ldr     r3, [sp, #4]\n    adds    r3, #8\n    str     r2, [r3, #4]\n    \
     add     sp, #8\n    pop     {r0}\n    bx      lr\n",
    // a word loaded through such a word (it may be read from the frame, which holds an
    // address of the frame)
    "    push    {r0}\n    mov     r3, sp\n    push    {r3}\n    sub     sp, #4\n    ldr     r3, [sp]\n    \
     ldr     r3, [r3]\n    str     r2, [r3]\n    add     sp, #8\n    pop     {r0}\n    bx      lr\n",
    // carried around a loop in a register
    "    push    {r0}\n    sub     sp, #4\n    pop     {r3}\n1:  str     r2, [r3]\n    subs    r2, #1\n    \
     bne     1b\n    pop     {r0}\n    bx      lr\n",
    // carried around a loop in a word of the frame
    "    push    {r0}\n    sub     sp, #8\n    ldr     r3, [sp, #4]\n    str     r3, [sp]\n1:  ldr     r3, [sp]\n    \
     str     r2, [r3]\n    adds    r3, #4\n    str     r3, [sp]\n    subs    r2, #1\n    bne     1b\n    \
     add     sp, #8\n    pop     {r0}\n    bx      lr\n",
    // stored to memory in a loop and loaded back from there
    "    push    {r0}\n    sub     sp, #4\n    pop     {r3}\n    str     r3, [r1]\n1:  ldr     r3, [r1]\n    \
     str     r2, [r3]\n    subs    r2, #1\n    bne     1b\n    pop     {r0}\n    bx      lr\n",
    // a word under the stack pointer at a call, read after it
    "    push    {r0, r4, lr}\n    mov     r4, r2\n    str     r1, [sp, #-4]\n    bl      leaf\n    \
     ldr     r3, [sp, #-4]\n    str     r4, [r3]\n    pop     {r0, r4, pc}\n",
    // such a word in a register at a call, which may store through it
    "    push    {r0, lr}\n    sub     sp, #4\n    pop     {r3}\n    bl      leaf\n    pop     {r0, pc}\n",
    // stored to memory before a call and loaded back from there after it
    "    push    {r0, r4, r5, lr}\n    mov     r4, r1\n    mov     r5, r2\n    sub     sp, #4\n    pop     {r3}\n    \
     str     r3, [r4]\n    movs    r3, #0\n    bl      leaf\n    ldr     r3, [r4]\n    str     r5, [r3]\n    \
     pop     {r0, r4, r5, pc}\n",
    // made again bit by bit, of constants chosen by its bits around a loop
    "    push    {r0}\n    sub     sp, #4\n    pop     {r3}\n    movs    r1, #0\n    movs    r2, #32\n1:  \
     lsls    r1, r1, #1\n    lsls    r3, r3, #1\n    bcc     2f\n    adds    r1, #1\n2:  subs    r2, #1\n    \
     bne     1b\n    str     r2, [r1]\n    pop     {r0}\n    bx      lr\n",
    // the return address read from such a word
    "    push    {r0}\n    sub     sp, #4\n    pop     {r3}\n    pop     {r0}\n    bx      r3\n",
    // a call through such a word
    "    push    {r0, lr}\n    sub     sp, #4\n    pop     {r3}\n    blx     r3\n    pop     {r0, pc}\n",
    // the stack pointer set from such a word, and back
    "    push    {r0}\n    sub     sp, #4\n    pop     {r3}\n    mov     r1, sp\n    mov     sp, r3\n    \
     mov     sp, r1\n    pop     {r0}\n    bx      lr\n",
];

#[test]
fn a_store_through_a_word_of_unknown_stack_contents_keeps_nothing() {
    if !have_gcc() {
        return;
    }
    for (i, mult) in STACK_GARBAGE_MUTANTS.iter().enumerate() {
        let r = stack_loop(mult);
        let s = status(&r, "modmult");
        assert!(
            matches!(s, Status::Mismatch(..)),
            "mutant {i}: modmult must be a mismatch\n{}",
            describe(&r)
        );
    }
}

/// What compilers emit is still kept: a store through a pointer argument, through a pointer
/// loaded from a global, and through a pointer spilled to the frame and stepped in a loop, in
/// a routine that saves and restores registers, with words of its frame it never stores to
/// and words it released.  (A pointer passed on the stack: `STACK_ARGUMENT_CONTROLS`.)
const STACK_GARBAGE_CONTROLS: &[&str] = &[
    "    push    {r4, lr}\n    sub     sp, #8\n    str     r2, [sp, #4]\n    ldr     r4, =0x20000000\n    \
     ldr     r3, [r4]\n    str     r2, [r3]\n    ldr     r3, [sp, #4]\n    str     r3, [r1]\n    add     sp, #8\n    \
     pop     {r4, pc}\n    .ltorg\n",
    "    push    {r0, r4}\n    sub     sp, #8\n    str     r1, [sp]\n1:  ldr     r3, [sp]\n    str     r2, [r3]\n    \
     adds    r3, #4\n    str     r3, [sp]\n    push    {r2}\n    pop     {r4}\n    subs    r2, #1\n    bne     1b\n    \
     add     sp, #8\n    pop     {r0, r4}\n    bx      lr\n",
    // a call, with a word under the stack pointer that is not read afterwards
    "    push    {r0, r4, r5, lr}\n    mov     r4, r1\n    mov     r5, r2\n    push    {r2}\n    pop     {r3}\n    \
     bl      leaf\n    str     r5, [r4]\n    pop     {r0, r4, r5, pc}\n",
    // a word of unknown contents read, compared and stored to memory, nothing stored through it
    "    push    {r0}\n    sub     sp, #4\n    pop     {r3}\n    cmp     r3, #0\n    it      ne\n    \
     strne   r3, [r1]\n    pop     {r0}\n    bx      lr\n",
];

#[test]
fn stores_through_pointers_that_are_no_stack_contents_are_still_kept() {
    if !have_gcc() {
        return;
    }
    for (i, mult) in STACK_GARBAGE_CONTROLS.iter().enumerate() {
        let r = stack_loop(mult);
        assert_eq!(*status(&r, "modmult"), Status::Proved, "control {i}\n{}", describe(&r));
    }
}

/// Routines `mult` may call, each with registers it keeps for its caller.
const CROSS_HELPERS: &str = r#"
    .syntax unified
    .thumb
    .text
    .macro  routine name
    .global \name
    .type \name, %function
    .thumb_func
    .endm
    @ returns a word of the stack nothing stored to
    routine garb
garb:
    sub     sp, #4
    pop     {r0}
    bx      lr
    .size garb, .-garb
    @ returns the address of its caller's frame
    routine spaddr
spaddr:
    mov     r0, sp
    bx      lr
    .size spaddr, .-spaddr
    @ leaves a word of unknown stack contents in r3, and a pointer from a global in r0
    routine garb3
garb3:
    sub     sp, #12
    ldr     r0, =0x20000000
    ldr     r0, [r0]
    pop     {r1, r2, r3}
    bx      lr
    .ltorg
    .size garb3, .-garb3
    @ returns bit r0 of a word of unknown stack contents, by a branch
    routine garbbit
garbbit:
    sub     sp, #4
    pop     {r3}
    lsrs    r3, r0
    lsls    r3, r3, #31
    beq     1f
    movs    r0, #1
    bx      lr
1:  movs    r0, #0
    bx      lr
    .size garbbit, .-garbbit
    @ returns bit r0 of the stack pointer, by a branch
    routine spbit
spbit:
    mov     r3, sp
    lsrs    r3, r0
    lsls    r3, r3, #31
    beq     1f
    movs    r0, #1
    bx      lr
1:  movs    r0, #0
    bx      lr
    .size spbit, .-spbit
    @ leaves a word of unknown stack contents in memory
    routine garbw
garbw:
    sub     sp, #4
    pop     {r3}
    str     r3, [r1]
    movs    r3, #0
    bx      lr
    .size garbw, .-garbw
    @ leaves the address of its caller's frame in memory
    routine spw
spw:
    mov     r3, sp
    str     r3, [r1]
    movs    r3, #0
    bx      lr
    .size spw, .-spw
    @ returns the word its caller has on top of its stack (an argument passed there)
    routine rdarg
rdarg:
    ldr     r0, [sp]
    bx      lr
    .size rdarg, .-rdarg
    @ stores through that word
    routine starg
starg:
    ldr     r3, [sp]
    str     r2, [r3]
    movs    r3, #0
    bx      lr
    .size starg, .-starg
    @ calls `starg` with its own caller's stack in place
    routine starg2
starg2:
    b       starg
    .size starg2, .-starg2
    @ stores to the word its caller has on top of its stack
    routine wrarg
wrarg:
    str     r2, [sp]
    bx      lr
    .size wrarg, .-wrarg
    @ lets `wrarg` do it
    routine wrarg2
wrarg2:
    b       wrarg
    .size wrarg2, .-wrarg2
    @ lets the stack pointer rise past it, and come back
    routine riseb
riseb:
    add     sp, #4
    sub     sp, #4
    bx      lr
    .size riseb, .-riseb
    @ stores through a word of the stack nothing stored to
    routine wild
wild:
    sub     sp, #4
    pop     {r3}
    str     r2, [r3]
    bx      lr
    .size wild, .-wild
    @ returns a pointer loaded from a global
    routine getp
getp:
    ldr     r0, =0x20000000
    ldr     r0, [r0]
    bx      lr
    .ltorg
    .size getp, .-getp
"#;

fn cross(mult: &str) -> Report {
    let image = build(
        &format!("{STACK_LOOP_LEAF}{CROSS_HELPERS}{STACK_LOOP_CALLER}{mult}    .size mult, .-mult\n"),
        "s",
        &[],
    );
    check_with(&image, STACK_LOOP_SOURCE)
}

/// (what `mult` is instead): each saves r0, lets a routine it calls hand it a word that may
/// be the address of the slot r0 is saved in, stores through it and restores r0 from the
/// slot.
const CROSS_CALL_MUTANTS: &[&str] = &[
    // 0: the callee returns a word of unknown stack contents
    "    push    {r0, r4, lr}\n    mov     r4, r2\n    bl      garb\n    str     r4, [r0]\n    pop     {r0, r4, pc}\n",
    // 1: the callee returns the address of the caller's frame
    "    push    {r0, r4, lr}\n    mov     r4, r2\n    bl      spaddr\n    str     r4, [r0]\n    pop     {r0, r4, pc}\n",
    // 2: the callee leaves such a word in a register that holds no result
    "    push    {r0, r4, lr}\n    mov     r4, r2\n    bl      garb3\n    str     r4, [r3]\n    pop     {r0, r4, pc}\n",
    // 3: the callee returns the bits of such a word one by one, as constants
    "    push    {r0, r4, r5, r6, lr}\n    mov     r6, r2\n    movs    r4, #0\n    movs    r5, #0\n1:  mov     r0, r4\n    \
     bl      garbbit\n    lsls    r0, r4\n    orrs    r5, r0\n    adds    r4, #1\n    cmp     r4, #32\n    bne     1b\n    \
     str     r6, [r5]\n    pop     {r0, r4, r5, r6, pc}\n",
    // 4: and those of the stack pointer
    "    push    {r0, r4, r5, r6, lr}\n    mov     r6, r2\n    movs    r4, #0\n    movs    r5, #0\n1:  mov     r0, r4\n    \
     bl      spbit\n    lsls    r0, r4\n    orrs    r5, r0\n    adds    r4, #1\n    cmp     r4, #32\n    bne     1b\n    \
     str     r6, [r5]\n    pop     {r0, r4, r5, r6, pc}\n",
    // 5: the callee leaves a word of unknown stack contents in memory, loaded back after it
    "    push    {r0, r4, r5, lr}\n    mov     r4, r1\n    mov     r5, r2\n    bl      garbw\n    ldr     r3, [r4]\n    \
     str     r5, [r3]\n    pop     {r0, r4, r5, pc}\n",
    // 6: the callee leaves the address of the caller's frame in memory
    "    push    {r0, r4, r5, lr}\n    mov     r4, r1\n    mov     r5, r2\n    bl      spw\n    ldr     r3, [r4]\n    \
     str     r5, [r3]\n    pop     {r0, r4, r5, pc}\n",
    // 7: the callee returns a word of the caller's frame that the caller never stored to
    "    push    {r0, lr}\n    sub     sp, #8\n    bl      rdarg\n    str     r2, [r0]\n    add     sp, #8\n    \
     pop     {r0, pc}\n",
    // 8: the callee stores through such a word
    "    push    {r0, lr}\n    sub     sp, #8\n    bl      starg\n    add     sp, #8\n    pop     {r0, pc}\n",
    // 9: the callee stores through a word of unknown stack contents the caller passes it
    "    push    {r0, lr}\n    sub     sp, #8\n    ldr     r3, [sp, #4]\n    str     r3, [sp]\n    movs    r3, #0\n    \
     bl      starg\n    add     sp, #8\n    pop     {r0, pc}\n",
    // 10: the callee's callee stores through a word the caller never stored to
    "    push    {r0, lr}\n    sub     sp, #8\n    bl      starg2\n    add     sp, #8\n    pop     {r0, pc}\n",
    // 11-13: the callee stores to the word on top of its caller's stack, where r0 is saved,
    // or lets an exception do it
    "    push    {r0, lr}\n    bl      wrarg\n    pop     {r0, pc}\n",
    "    push    {r0, lr}\n    bl      wrarg2\n    pop     {r0, pc}\n",
    "    push    {r0, lr}\n    bl      riseb\n    pop     {r0, pc}\n",
    // 14: the callee stores through a word of unknown stack contents of its own
    "    push    {r0, lr}\n    bl      wild\n    pop     {r0, pc}\n",
    // 15: the stack pointer made again bit by bit, of constants chosen by its bits around a loop
    "    push    {r0}\n    movs    r3, #0\n    mov     r1, sp\n    movs    r0, #1\n1:  tst     r1, r0\n    beq     2f\n    \
     orrs    r3, r0\n2:  lsls    r0, r0, #1\n    bne     1b\n    str     r2, [r3]\n    pop     {r0}\n    bx      lr\n",
];

#[test]
fn a_store_through_a_word_a_callee_may_have_made_a_frame_address_keeps_nothing() {
    if !have_gcc() {
        return;
    }
    let mut bad = Vec::new();
    for (i, mult) in CROSS_CALL_MUTANTS.iter().enumerate() {
        let r = cross(mult);
        let s = status(&r, "modmult");
        if !matches!(s, Status::Mismatch(..)) {
            bad.push(format!("mutant {i}: modmult must be a mismatch\n{}", describe(&r)));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// What compilers emit is still kept across a call.
const CROSS_CALL_CONTROLS: &[&str] = &[
    // 0: a store through a pointer the callee returns
    "    push    {r0, r4, lr}\n    mov     r4, r2\n    bl      getp\n    str     r4, [r0]\n    pop     {r0, r4, pc}\n",
    // 1: through the result of a callee that leaves unknown stack contents in other registers
    "    push    {r0, r4, lr}\n    mov     r4, r2\n    bl      garb3\n    str     r4, [r0]\n    pop     {r0, r4, pc}\n",
    // 2: a pointer passed on the stack, which the callee stores through
    "    push    {r0, lr}\n    sub     sp, #8\n    str     r1, [sp]\n    bl      starg\n    add     sp, #8\n    \
     pop     {r0, pc}\n",
    // 3: a pointer loaded from a global after a call
    "    push    {r0, r4, r5, lr}\n    mov     r4, r1\n    mov     r5, r2\n    bl      getp\n    ldr     r3, [r4]\n    \
     str     r5, [r3]\n    pop     {r0, r4, r5, pc}\n",
];

/// (what `mult` is instead): each stores through the word on top of its caller's stack (an
/// argument passed there), itself or in a callee; a word like one passed in a register where
/// the caller stored it, and a word of unknown stack contents where it did not.
const STACK_ARGUMENTS: &[&str] = &[
    "    push    {r0}\n    ldr     r3, [sp, #4]\n    str     r2, [r3]\n    pop     {r0}\n    bx      lr\n",
    // the callee's callee reads it, two jumps away
    "    b       starg2\n",
    // and with a frame of its own in between
    "    push    {r0, r4, r5, lr}\n    ldr     r4, [sp, #16]\n    mov     r5, r2\n    bl      leaf\n    str     r5, [r4]\n    \
     pop     {r0, r4, r5, pc}\n",
];

/// `modmult` storing `res` in the first word of `product`, the word on top of its stack
/// when it calls `mult`.
fn stack_argument(mult: &str, stored: bool) -> Report {
    let (mut caller, mut text) = (STACK_LOOP_CALLER.to_string(), STACK_LOOP_SOURCE.to_string());
    if stored {
        let at = "    sub     sp, #68\n";
        assert!(caller.contains(at));
        caller = caller.replacen(at, &format!("{at}    str     r0, [sp]\n"), 1);
        let at = "    uint32_t product[16];\n";
        assert!(text.contains(at));
        text = text.replacen(at, &format!("{at}    product[0] = (uint32_t)res;\n"), 1);
    }
    let image = build(
        &format!("{STACK_LOOP_LEAF}{CROSS_HELPERS}{caller}{mult}    .size mult, .-mult\n"),
        "s",
        &[],
    );
    check_with(&image, &text)
}

#[test]
fn a_word_of_the_callers_frame_is_an_argument_only_where_the_caller_stored_it() {
    if !have_gcc() {
        return;
    }
    let mut bad = Vec::new();
    for (i, mult) in STACK_ARGUMENTS.iter().enumerate() {
        let r = stack_argument(mult, true);
        if *status(&r, "modmult") != Status::Proved {
            bad.push(format!("{i}, stored: modmult must be proved\n{}", describe(&r)));
        }
        let r = stack_argument(mult, false);
        if !matches!(status(&r, "modmult"), Status::Mismatch(..)) {
            bad.push(format!("{i}, not stored: modmult must be a mismatch\n{}", describe(&r)));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn stores_through_what_a_callee_returns_or_is_passed_are_still_kept() {
    if !have_gcc() {
        return;
    }
    let mut bad = Vec::new();
    for (i, mult) in CROSS_CALL_CONTROLS.iter().enumerate() {
        let r = cross(mult);
        if *status(&r, "modmult") != Status::Proved {
            bad.push(format!("control {i}\n{}", describe(&r)));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A local array passed to a callee by address: the callee may store anywhere in the frame
/// for all its code is known to the analysis of the caller, so nothing is kept (no bound of
/// the object is assumed).
#[test]
fn a_frame_address_handed_to_a_callee_keeps_nothing() {
    if !have_gcc() {
        return;
    }
    let r = cross(
        "    push    {r0, lr}\n    sub     sp, #16\n    mov     r0, sp\n    bl      leaf\n    add     sp, #16\n    \
         pop     {r0, pc}\n",
    );
    assert!(
        matches!(status(&r, "modmult"), Status::Mismatch(..)),
        "{}",
        describe(&r)
    );
}
