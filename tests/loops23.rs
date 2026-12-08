//! Three shapes of MicroPython's code at gcc -O2 that the loop induction could not prove.
//!
//! A `bool` saved from a byte field and two adjacent `uint16_t` fields saved together, around
//! a loop, and restored after it (`compile_funcdef_lambdef` inline in `compile_lambdef`): the
//! binary keeps the byte as it was loaded and stores `byte != 0` back, where the source holds
//! the `bool`; it saves both counts with one 32-bit load and restores them with one store.
//! Neither register is a function of one source variable, so the step started with both
//! unknown, and the restore stored what the relation did not know.  The register is now
//! guessed to be nonzero exactly when the `bool` is (`VFact::Truth`), and the word to hold
//! the two variables side by side (`Cand::Cat`), guesses the base case and the step check like
//! every other.  Mutants are not proved: the byte restored as it was loaded, the flag inverted,
//! the counts swapped, one count left unrestored, the flag saved from another field.
//!
//! A loop of a function the source follows inline whose cut point is added while the attempt
//! runs (`mp_obj_new_tuple`'s copy loop in `mp_obj_tuple_make_new`): the binary compares a
//! walking pointer with the end of the array where the source compares `i < n`, which is the
//! same test only if `4 * n` does not wrap.  What the size limit of objects says about the
//! loop (`size_assumption`) is now assumed at the cut points added there too, as it is at the
//! cut points of the plans.  Mutants are not proved: one element copied too many or too few,
//! an element copied from the wrong slot, the array grown to the wrong size, the length
//! stored one too large.
//!
//! A pointer to a local object that external code sees only inside the loop (`str_finder`'s
//! `needle = &needle_data`, passed to `memcmp` by `find_subbytes` inline): when the relation
//! pairs it again with the register holding it, every copy of the pointer the source holds
//! there (`needle` of the caller and of the function inline) is paired with that register, not
//! the first alone.  Mutants are not proved: a length of one compared, the haystack compared
//! with itself, the byte not stored, the search going one place further.
//!
//! The tests skip themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{Options, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The reduced `compile_funcdef_lambdef` (original code).
const SAVE_C: &str = r#"#include <stdbool.h>
#include <stdint.h>
typedef struct {
    uint8_t pass;
    uint8_t have_star;
    uint16_t pad;
    void *err;
    uint16_t nd, ndef;
} comp_t;
extern void param(comp_t *c, void *pn);
extern void close_over(comp_t *c, unsigned a, unsigned b);
extern void prep(comp_t *c);
void f(comp_t *c, void **pns, unsigned n)
{
    if (c->pass == 1)
        prep(c);
    bool orig_have_star = c->have_star;
    uint16_t orig_nd = c->nd;
    uint16_t orig_ndef = c->ndef;
    c->have_star = false;
    c->nd = 0;
    c->ndef = 0;
    for (unsigned i = 0; i < n; i++)
        param(c, pns[i]);
    if (c->err)
        return;
    close_over(c, c->ndef, c->nd);
    c->have_star = orig_have_star;
    c->nd = orig_nd;
    c->ndef = orig_ndef;
}
"#;

/// gcc -O2's code for `SAVE_C` (Cortex-M4).
const SAVE_S: &str = r#"    .syntax unified
    .cpu cortex-m4
    .thumb
    .text
    .align 1
    .global f
    .thumb_func
    .type f, %function
f:
    push {r3, r4, r5, r6, r7, r8, r9, lr}
    ldrb r3, [r0]
    cmp r3, #1
    mov r6, r0
    mov r5, r1
    mov r7, r2
    beq .L12
.L2:
    ldrb r3, [r6, #1]
    mov r8, r3
    ldr r3, [r6, #8]
    movs r4, #0
    mov r9, r3
    strb r4, [r6, #1]
    str r4, [r6, #8]
    cbz r7, .L3
    subs r5, r5, #4
.L4:
    ldr r1, [r5, #4]!
    mov r0, r6
    adds r4, r4, #1
    bl param
    cmp r7, r4
    bne .L4
.L3:
    ldr r3, [r6, #4]
    cbz r3, .L13
    pop {r3, r4, r5, r6, r7, r8, r9, pc}
.L13:
    ldrh r2, [r6, #8]
    ldrh r1, [r6, #10]
    mov r0, r6
    bl close_over
    subs r3, r8, #0
    it ne
    movne r3, #1
    strb r3, [r6, #1]
    str r9, [r6, #8]
    pop {r3, r4, r5, r6, r7, r8, r9, pc}
.L12:
    bl prep
    b .L2
"#;

/// Changes to `SAVE_S` that make it differ from the source.
const SAVE_MUTANTS: &[(&str, &str, &str)] = &[
    (
        "the flag restored as the byte was loaded",
        "    subs r3, r8, #0\n    it ne\n    movne r3, #1\n    strb r3, [r6, #1]\n",
        "    strb r8, [r6, #1]\n",
    ),
    (
        "the flag restored inverted",
        "    it ne\n    movne r3, #1\n",
        "    ite ne\n    movne r3, #0\n    moveq r3, #1\n",
    ),
    (
        "the counts restored swapped",
        "    str r9, [r6, #8]\n",
        "    ror r9, r9, #16\n    str r9, [r6, #8]\n",
    ),
    (
        "one count left unrestored",
        "    str r9, [r6, #8]\n",
        "    strh r9, [r6, #8]\n",
    ),
    (
        "the flag saved from another field",
        "    ldrb r3, [r6, #1]\n    mov r8, r3\n",
        "    ldrb r3, [r6, #0]\n    mov r8, r3\n",
    ),
];

/// The reduced `mp_obj_tuple_make_new` (original code).
const TUPLE_C: &str = r#"#include <stddef.h>
typedef struct { const void *type; size_t len; void *items[]; } tuple_t;
extern void *m_malloc(size_t n);
extern void *m_realloc(void *p, size_t n);
extern void m_free(void *p);
extern void *next(void *it);
extern tuple_t *new_obj(size_t n);
static inline void *new_tuple(size_t n, void **items)
{
    if (n == 0)
        return 0;
    tuple_t *o = new_obj(n);
    o->len = n;
    if (items) {
        for (size_t i = 0; i < n; i++)
            o->items[i] = items[i];
    }
    return o;
}
void *f(void *it)
{
    size_t alloc = 4;
    size_t len = 0;
    void **items = m_malloc(alloc * sizeof(void *));
    void *x;
    while ((x = next(it)) != 0) {
        if (len >= alloc) {
            items = m_realloc(items, alloc * 2 * sizeof(void *));
            alloc *= 2;
        }
        items[len++] = x;
    }
    void *t = new_tuple(len, items);
    m_free(items);
    return t;
}
"#;

/// gcc -O2's code for `TUPLE_C` (Cortex-M4): the copy loop of `new_tuple` inline, ended by a
/// comparison of pointers.
const TUPLE_S: &str = r#"    .syntax unified
    .cpu cortex-m4
    .thumb
    .text
    .align 1
    .global f
    .thumb_func
    .type f, %function
f:
    push {r4, r5, r6, r7, r8, lr}
    mov r8, r0
    movs r0, #16
    bl m_malloc
    movs r5, #0
    mov r6, r0
    movs r7, #4
    b .L2
.L3:
    str r4, [r6, r5, lsl #2]
    adds r5, r5, #1
.L2:
    mov r0, r8
    bl next
    mov r4, r0
    cbz r0, .L17
    cmp r7, r5
    bhi .L3
    lsls r1, r7, #3
    mov r0, r6
    bl m_realloc
    lsls r7, r7, #1
    mov r6, r0
    b .L3
.L17:
    cbz r5, .L5
    mov r0, r5
    bl new_obj
    mov r4, r0
    str r5, [r0, #4]
    cbz r6, .L5
    subs r3, r6, #4
    adds r2, r0, #4
    add r5, r3, r5, lsl #2
.L7:
    ldr r1, [r3, #4]!
    str r1, [r2, #4]!
    cmp r3, r5
    bne .L7
.L5:
    mov r0, r6
    bl m_free
    mov r0, r4
    pop {r4, r5, r6, r7, r8, pc}
"#;

/// Changes to `TUPLE_S` that make it differ from the source.
const TUPLE_MUTANTS: &[(&str, &str, &str)] = &[
    (
        "one element copied too many",
        "    add r5, r3, r5, lsl #2\n",
        "    add r5, r6, r5, lsl #2\n",
    ),
    (
        "one element copied too few",
        "    add r5, r3, r5, lsl #2\n",
        "    add r5, r3, r5, lsl #2\n    sub r5, r5, #4\n",
    ),
    (
        "an element copied from the next slot",
        "    ldr r1, [r3, #4]!\n",
        "    ldr r1, [r3, #8]\n    add r3, r3, #4\n",
    ),
    ("the array not grown", "    lsls r1, r7, #3\n", "    lsls r1, r7, #2\n"),
    (
        "the length stored one too large",
        "    str r5, [r0, #4]\n",
        "    add r1, r5, #1\n    str r1, [r0, #4]\n",
    ),
];

/// The reduced `str_finder` (original code).
const FIND_C: &str = r#"#include <stddef.h>
#include <stdbool.h>
extern int memcmp(const void *a, const void *b, size_t n);
extern bool get_int(void *o, int *v);
extern const char *get_str(void *o, size_t *len);
static const char *find_sub(const char *h, size_t hlen, const char *nd, size_t nlen, int dir)
{
    if (hlen >= nlen) {
        size_t i, end;
        if (dir > 0) {
            i = 0;
            end = hlen - nlen;
        } else {
            i = hlen - nlen;
            end = 0;
        }
        for (;;) {
            if (memcmp(&h[i], nd, nlen) == 0)
                return h + i;
            if (i == end)
                break;
            i += dir;
        }
    }
    return NULL;
}
int f(const char *h, size_t hlen, void *arg, int dir)
{
    int val;
    char byte;
    const char *nd;
    size_t nlen;
    if (!get_int(arg, &val)) {
        nd = get_str(arg, &nlen);
    } else {
        byte = val;
        nd = &byte;
        nlen = 1;
    }
    const char *p = find_sub(h, hlen, nd, nlen, dir);
    if (p == NULL)
        return -1;
    return p - h;
}
"#;

/// gcc -O2's code for `FIND_C` (Cortex-M4): `byte` in the frame, its address in `r9`.
const FIND_S: &str = r#"    .syntax unified
    .cpu cortex-m4
    .thumb
    .text
    .align 1
    .global f
    .thumb_func
    .type f, %function
f:
    push {r4, r5, r6, r7, r8, r9, r10, lr}
    sub sp, sp, #16
    mov r8, r0
    mov r7, r1
    mov r0, r2
    add r1, sp, #8
    mov r4, r2
    mov r10, r3
    bl get_int
    cbz r0, .L13
    ldr r3, [sp, #8]
    strb r3, [sp, #7]
    movs r6, #1
    str r6, [sp, #12]
    add r9, sp, #7
.L3:
    cmp r7, r6
    bcc .L4
    cmp r10, #0
    sub r7, r7, r6
    itet le
    movle r4, r7
    movgt r4, #0
    movle r7, #0
    b .L7
.L14:
    cmp r4, r7
    beq .L4
    add r4, r4, r10
.L7:
    add r5, r8, r4
    mov r2, r6
    mov r1, r9
    mov r0, r5
    bl memcmp
    cmp r0, #0
    bne .L14
    sub r0, r5, r8
    cbz r5, .L4
    add sp, sp, #16
    pop {r4, r5, r6, r7, r8, r9, r10, pc}
.L4:
    mov r0, #-1
    add sp, sp, #16
    pop {r4, r5, r6, r7, r8, r9, r10, pc}
.L13:
    add r1, sp, #12
    mov r0, r4
    bl get_str
    ldr r6, [sp, #12]
    mov r9, r0
    b .L3
"#;

/// Changes to `FIND_S` that make it differ from the source.
const FIND_MUTANTS: &[(&str, &str, &str)] = &[
    ("a length of one compared", "    mov r2, r6\n", "    movs r2, #1\n"),
    (
        "the haystack compared with itself",
        "    mov r1, r9\n    mov r0, r5\n",
        "    mov r1, r8\n    mov r0, r5\n",
    ),
    (
        "the byte not stored",
        "    strb r3, [sp, #7]\n",
        "    strb r4, [sp, #7]\n",
    ),
    (
        "the search going one place further",
        "    sub r7, r7, r6\n",
        "    sub r7, r7, r6\n    add r7, r7, #1\n",
    ),
];

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops23");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Assemble `asm` with its source `c`; `None` when the toolchain is missing.
fn build(tag: &str, c: &str, asm: &str) -> Option<(PathBuf, PathBuf)> {
    let tag = format!("{tag}-{}", std::process::id());
    let src = dir().join(format!("{tag}.c"));
    let s = dir().join(format!("{tag}.s"));
    let obj = s.with_extension("o");
    std::fs::write(&src, c).unwrap();
    std::fs::write(&s, asm).unwrap();
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m4", "-mthumb", "-c", "-o"])
            .arg(&obj)
            .arg(&s),
        "arm-none-eabi-gcc",
    )?;
    Some((src, obj))
}

/// The verdict on `f` of `obj` against `src`, cutting at joins or not.
fn check(obj: &Path, src: &Path, joins: bool) -> Status {
    let image = cverif::inputs::load(&minilib::read(obj), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts).expect("parse C");
    let mut opts = Options::default();
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    opts.jobs = 1;
    opts.joins = joins;
    opts.only = vec!["f".to_string()];
    let mut r = verify(&prog, &image, &opts);
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    r.funcs.retain(|f| f.library.is_none());
    let f = r.funcs.iter().find(|f| f.name == "f").expect("f verified");
    f.status.clone()
}

/// The verdicts on the mutants of `asm` that are proved.
fn proved_mutants(tag: &str, c: &str, asm: &str, mutants: &[(&str, &str, &str)], joins: bool) -> Vec<String> {
    let mut bad = Vec::new();
    for (k, &(what, from, to)) in mutants.iter().enumerate() {
        assert!(asm.contains(from), "{what}: not in the code");
        let Some((src, obj)) = build(&format!("{tag}-m{k}"), c, &asm.replacen(from, to, 1)) else {
            return bad;
        };
        let s = check(&obj, &src, joins);
        if matches!(s, Status::Proved) {
            bad.push(format!("{what}: {} {}", s.label(), s.detail()));
        }
    }
    bad
}

fn proved(tag: &str, c: &str, asm: &str) {
    let Some((src, obj)) = build(tag, c, asm) else {
        return;
    };
    let s = check(&obj, &src, false);
    assert!(matches!(s, Status::Proved), "{} {}", s.label(), s.detail());
}

#[test]
fn a_bool_and_two_counts_saved_around_a_loop_are_proved() {
    proved("save", SAVE_C, SAVE_S);
}

#[test]
fn save_mutants_are_not_proved() {
    for joins in [false, true] {
        let bad = proved_mutants("save", SAVE_C, SAVE_S, SAVE_MUTANTS, joins);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}

#[test]
fn a_copy_loop_inline_ended_by_pointers_is_proved() {
    proved("tuple", TUPLE_C, TUPLE_S);
}

#[test]
fn tuple_mutants_are_not_proved() {
    for joins in [false, true] {
        let bad = proved_mutants("tuple", TUPLE_C, TUPLE_S, TUPLE_MUTANTS, joins);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}

#[test]
fn a_pointer_to_a_local_passed_inside_the_loop_is_proved() {
    proved("find", FIND_C, FIND_S);
}

#[test]
fn find_mutants_are_not_proved() {
    for joins in [false, true] {
        let bad = proved_mutants("find", FIND_C, FIND_S, FIND_MUTANTS, joins);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
