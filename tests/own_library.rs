//! A program that defines a function of the C library's under its name, with a body that
//! is not the library's function: a `memset` that stores nothing, a `strlen` that stores.
//!
//! A hosted compiler may take a call of such a function for a call of the library's
//! (C11 7.1.3: the name is reserved), and expand it as its built-in; where it sees the body
//! it may use that instead (GCC 16 at `-Os` inlines the body of a `memset` defined in the
//! unit, and expands its built-in for one that is only declared there).  So the call has two
//! meanings, and every fact about it has to be the one of the meaning it is read with:
//!
//! - a call of the function itself is given what its body says (it stores nothing) only
//!   where it is read as the program's function, and what the library's function does only
//!   where it is read as that, a result that then rests on the definition being the
//!   library's function and says so;
//! - a function that calls it, compared as a call by its own caller, stores nothing by the
//!   bodies and stores where its call is the library's.  A caller that keeps a value across
//!   it is right one way and wrong the other: not proved, and not a difference either
//!   (`not_sure`), where the program is hosted; proved in a freestanding program, where the
//!   call is the program's function.
//!
//! The same holds of every fact about a function that is read through the calls it makes,
//! and the other way round, of a name the program does not give the library's meaning:
//!
//! - which pointers a function keeps: one handed on to the program's own `memcpy` is kept
//!   where the library's `memcpy` returns it, whatever the body returns; and one handed on
//!   to a `strlen` the program only declares is kept by whatever has that name in a
//!   freestanding program;
//! - where a function's paths end: a function the program defines under the name `abort`
//!   returns where its body does, and one an object file leaves to the link is not known to
//!   be the library's, so a caller's test after it is not dead.
//!
//! The images are kept as bytes (GCC 16.2.1 at `-Os` for a Cortex-M4, the listings beside
//! them), so the tests run without a compiler (but the one of an object file's undefined
//! symbol, which needs an object file).

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};

/// Where the images are loaded.
const BASE: u32 = 0x10000;

/// A raw image of the functions `funcs` one after the other: (name, whether the symbol is
/// a local one, code).
fn raw(funcs: &[(&str, bool, &[u16])]) -> Image {
    let mut bytes: Vec<u8> = Vec::new();
    let mut symbols = String::new();
    for &(name, local, code) in funcs {
        let kind = if local { 't' } else { 'T' };
        symbols.push_str(&format!(
            "{:08x} {:08x} {kind} {name}\n",
            BASE + bytes.len() as u32,
            2 * code.len()
        ));
        bytes.extend(code.iter().flat_map(|w| w.to_le_bytes()));
    }
    let mut image = Image::from_raw(&bytes, BASE, &symbols).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    image
}

/// How the program is read: as a hosted one, a freestanding one, or one of which nothing
/// says which it is.
const READINGS: [Option<bool>; 3] = [Some(true), Some(false), None];

fn verify_text(image: &Image, source: &str, hosted: Option<bool>) -> Report {
    let mut copts = cverif::c::Options::for_image(image);
    copts.hosted = hosted;
    let prog = cverif::c::parse_text("own.c", source, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 2;
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    verify(&prog, image, &opts)
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {} {} {} {:?}", f.name, f.status.label(), f.status.detail(), f.modulo))
        .collect::<Vec<_>>()
        .join("\n")
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    (r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} missing\n{}", describe(r)))
}

const BX_LR: &[u16] = &[0x4770];

/// What a result that compared a call as the library's function says it rests on, where
/// the program's definition is not that function.
const RESTS: &str = "the library's meaning for a function the program defines";

// ----- a call of the function itself ----------------------------------------------------------

/// `set` reads `*p` around a call of the program's `memset`, which stores nothing where the
/// library's zeroes; `len` reads `s[1]` around a call of the program's `strlen`, which
/// zeroes it where the library's stores nothing.
const DIRECT: &str = r#"
void *memset(void *d, int c, unsigned n) { (void)c; (void)n; return d; }
unsigned strlen(const char *s) { ((char *)s)[1] = 0; return (unsigned char)s[0]; }

int set(int *p) { int x = *p; memset(p, 0, sizeof *p); return x + *p; }
int len(char *s) { int x = s[1]; unsigned n = strlen(s); return x + s[1] + (int)n; }
"#;

/// The program's `strlen`: `movs r3, #0; strb r3, [r0, #1]; ldrb r0, [r0, #0]; bx lr`.
const STRLEN: &[u16] = &[0x2300, 0x7043, 0x7800, 0x4770];

/// `set` and `len` as a hosted GCC emits them where it sees no body (the two functions
/// only declared): the calls are its built-ins'.  `memset` is expanded, and `*p` after it
/// is the zero it stored; `strlen` is called, and `s[1]` is read once, after it, as a
/// function that stores nothing leaves it.
///
/// ```text
/// set:  mov  r3, r0
///       movs r2, #0
///       ldr  r0, [r0, #0]
///       str  r2, [r3, #0]
///       bx   lr
/// len:  push {r4, lr}
///       mov  r4, r0
///       bl   strlen
///       ldrb r3, [r4, #1]
///       add.w r0, r0, r3, lsl #1
///       pop  {r4, pc}
/// ```
const SET_BUILTIN: &[u16] = &[0x4603, 0x2200, 0x6800, 0x601a, 0x4770];
const LEN_BUILTIN: &[u16] = &[0xb510, 0x4604, 0xf000, 0xf805, 0x7863, 0xeb00, 0x0043, 0xbd10];

/// And as it emits them where it sees the bodies (`DIRECT` as it is, hosted or not): the
/// bodies inline.  `set` is twice `*p`, with no store; `len` zeroes `s[1]`.
///
/// ```text
/// set:  ldr  r0, [r0, #0]
///       lsls r0, r0, #1
///       bx   lr
/// len:  movs r2, #0
///       ldrb r3, [r0, #1]
///       strb r2, [r0, #1]
///       ldrb r0, [r0, #0]
///       add  r0, r3
///       bx   lr
/// ```
const SET_BODY: &[u16] = &[0x6800, 0x0040, 0x4770];
const LEN_BODY: &[u16] = &[0x2200, 0x7843, 0x7042, 0x7800, 0x4418, 0x4770];

/// `set` with the call made and `*p` kept across it (`-ffreestanding`, `memset` only
/// declared, for a source that returns `x + x`): right where the call stores nothing.
///
/// ```text
/// set:  push {r4, lr}
///       ldr  r4, [r0, #0]
///       movs r2, #4
///       movs r1, #0
///       bl   memset
///       lsls r0, r4, #1
///       pop  {r4, pc}
/// ```
const SET_KEEPS: &[u16] = &[0xb510, 0x6804, 0x2204, 0x2100, 0xf000, 0xf802, 0x0060, 0xbd10];

/// A call is given the fact of the function it is read as, never the other's.
///
/// The code a compiler emits for its built-ins does what the library's functions do and
/// not what the program's do: it is a difference in a freestanding program, and in a hosted
/// one a result that rests on the definitions being the library's functions, which they
/// are not.  Never proved: the library's `memset` is not given "stores nothing" from the
/// body of the program's, nor the program's `strlen` what the library's leaves as it was.
/// The code for the bodies is proved in a freestanding program, where the calls are the
/// program's functions, with what their bodies say: also where the call is made and a
/// value kept across it.
#[test]
fn a_call_is_given_the_fact_of_the_function_it_is_read_as() {
    let builtins = raw(&[
        ("set", false, SET_BUILTIN),
        ("len", false, LEN_BUILTIN),
        ("memset", false, BX_LR),
        ("strlen", false, STRLEN),
    ]);
    for hosted in READINGS {
        let r = verify_text(&builtins, DIRECT, hosted);
        for name in ["set", "len"] {
            let f = func(&r, name);
            match (hosted, &f.status) {
                (Some(false), Status::Mismatch(_)) => {}
                (Some(true) | None, Status::Inconclusive(why)) => {
                    assert!(why.contains(RESTS), "{hosted:?} {name}: {why}")
                }
                _ => panic!("{hosted:?} {name}\n{}", describe(&r)),
            }
        }
        // (The definitions are their own sources' code whatever the callers were built for.)
        for name in ["memset", "strlen"] {
            assert_eq!(func(&r, name).status, Status::Proved, "{hosted:?}\n{}", describe(&r));
        }
    }
    let bodies = raw(&[
        ("memset", false, BX_LR),
        ("strlen", false, STRLEN),
        ("set", false, SET_BODY),
        ("len", false, LEN_BODY),
    ]);
    let r = verify_text(&bodies, DIRECT, Some(false));
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
        assert!(f.unconditional && f.assumes.is_empty(), "{}\n{}", f.name, describe(&r));
    }
    let keeps = raw(&[("set", false, SET_KEEPS), ("memset", false, BX_LR)]);
    let source = DIRECT
        .lines()
        .filter(|l| !l.contains("strlen"))
        .collect::<Vec<_>>()
        .join("\n");
    let r = verify_text(&keeps, &source, Some(false));
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
    // (And the built-in's code is still not the source's there: `set` alone, as above.)
    let zeroes = raw(&[("set", false, SET_BUILTIN), ("memset", false, BX_LR)]);
    let r = verify_text(&zeroes, &source, Some(false));
    assert!(
        matches!(func(&r, "set").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

// ----- a function that calls it ---------------------------------------------------------------

/// `g` calls the program's `memset`, and `f` reads `*p` around its call of `g`.
const THROUGH_MEMSET: &str = r#"
void *memset(void *d, int c, unsigned n) { (void)c; (void)n; return d; }

__attribute__((noinline)) static int g(int *p) { memset(p, 0, sizeof *p); return p[1]; }

int f(int *p) { int x = *p; int r = g(p); return x + *p + r; }
"#;

/// The same with the program's `strcpy`, one of the functions a hosted program's calls are
/// read both ways for from the start (`memcmp`, `strcmp`, `strcpy`, `strchr`: as the
/// program's own function first).
const THROUGH_STRCPY: &str = r#"
char *strcpy(char *d, const char *s) { (void)s; return d; }

__attribute__((noinline)) static int g(char *d) { strcpy(d, ""); return d[3]; }

int f(char *d) { int x = d[0]; int r = g(d); return x + d[0] + r; }
"#;

/// The code of one of them: `g` where its call is the compiler's built-in (it stores) and
/// where it is the body of the program's function (it stores nothing), and `f` beside
/// each: reading the value again after the call, as GCC emits it beside a `g` that stores,
/// and keeping it across the call, which is right only for a `g` that stores nothing.
struct Through {
    /// The program's function `g` calls.
    name: &'static str,
    source: &'static str,
    g_stores: &'static [u16],
    f_reads: &'static [u16],
    f_keeps: &'static [u16],
    g_body: &'static [u16],
    f_keeps_body: &'static [u16],
}

/// GCC 16 at `-Os`, hosted: `memset` only declared in the unit of `g` and `f` (its
/// built-in, expanded), the keeping `f` from a source that returns `x + x + r`; and with
/// the body of `memset` in the unit, which GCC inlines.
///
/// ```text
/// g:  movs r3, #0                 g:  ldr r0, [r0, #4]
///     str  r3, [r0, #0]               bx  lr
///     ldr  r0, [r0, #4]
///     bx   lr
/// f:  push {r3, lr}               f:  push {r3, lr}
///     mov  r1, r0                     ldr  r2, [r0, #0]
///     ldr  r2, [r0, #0]               bl   g
///     bl   g                          add.w r0, r0, r2, lsl #1
///     ldr  r3, [r1, #0]               pop  {r3, pc}
///     add  r2, r3
///     add  r0, r2
///     pop  {r3, pc}
/// ```
///
/// (`f` beside the `g` of the body is the keeping `f`, `g` four bytes nearer and `memset`
/// between them.)
const MEMSET: Through = Through {
    name: "memset",
    source: THROUGH_MEMSET,
    g_stores: &[0x2300, 0x6003, 0x6840, 0x4770],
    f_reads: &[0xb508, 0x4601, 0x6802, 0xf7ff, 0xfff7, 0x680b, 0x441a, 0x4410, 0xbd08],
    f_keeps: &[0xb508, 0x6802, 0xf7ff, 0xfff8, 0xeb00, 0x0042, 0xbd08],
    g_body: &[0x6840, 0x4770],
    f_keeps_body: &[0xb508, 0x6803, 0xf7ff, 0xfff9, 0xeb00, 0x0043, 0xbd08],
};

/// GCC 16 at `-O2` (at `-Os` it leaves the call of `strcpy`), hosted, as above: `strcpy`
/// of the empty string is the store of its terminator.
///
/// ```text
/// g:  movs r3, #0                 g:  ldrb r0, [r0, #3]
///     strb r3, [r0, #0]               bx   lr
///     ldrb r0, [r0, #3]
///     bx   lr
/// f:  push {r3, lr}               f:  push {r3, lr}
///     mov  r2, r0                     ldrb r2, [r0, #0]
///     ldrb r1, [r0, #0]               bl   g
///     bl   g                          add.w r0, r0, r2, lsl #1
///     ldrb r3, [r2, #0]               pop  {r3, pc}
///     add  r3, r1
///     add  r0, r3
///     pop  {r3, pc}
/// ```
const STRCPY: Through = Through {
    name: "strcpy",
    source: THROUGH_STRCPY,
    g_stores: &[0x2300, 0x7003, 0x78c0, 0x4770],
    f_reads: &[0xb508, 0x4602, 0x7801, 0xf7ff, 0xfff7, 0x7813, 0x440b, 0x4418, 0xbd08],
    f_keeps: &[0xb508, 0x7802, 0xf7ff, 0xfff8, 0xeb00, 0x0042, 0xbd08],
    g_body: &[0x78c0, 0x4770],
    f_keeps_body: &[0xb508, 0x7803, 0xf7ff, 0xfff9, 0xeb00, 0x0043, 0xbd08],
};

fn not_sure(r: &Report, name: &str, callee: &str) {
    match &func(r, name).status {
        Status::Inconclusive(why) => {
            assert!(why.starts_with("not_sure:") && why.contains(callee), "{why}")
        }
        _ => panic!("{name}\n{}", describe(r)),
    }
}

/// A caller that keeps a value across a callee whose own call may be the library's
/// function is not proved by what the bodies say of the callee.
///
/// `g` stores where its `memset` is the built-in, and its code that stores is verified so
/// in a hosted program (a result that rests on the program's `memset` being the library's);
/// by the bodies it stores nothing.  An `f` that keeps `*p` across it was proved by the
/// bodies' fact beside that `g`, so that an image in which `f` and `g` cannot both be
/// their sources had no difference found.  Now `f` is verified with nothing taken of such
/// a callee: reading `*p` again is proved either way; keeping it is a difference where the
/// call in `g` is the library's function and none where it is the program's, which is not
/// known of a hosted program (`not_sure`), and is proved in a freestanding one, whose call
/// is the program's function.
#[test]
fn a_callee_that_calls_one_is_read_both_ways() {
    for t in [MEMSET, STRCPY] {
        let image = |g: &[u16], f: &[u16]| raw(&[("g", true, g), ("f", false, f), (t.name, false, BX_LR)]);
        // The code of the built-in, `f` keeping the value: not the source's in any one
        // reading.
        for hosted in READINGS {
            let r = verify_text(&image(t.g_stores, t.f_keeps), t.source, hosted);
            let (f, g) = (func(&r, "f"), func(&r, "g"));
            match hosted {
                // (`f` is its source if `g` is, and `g` is not: it stores.)
                Some(false) => {
                    assert!(matches!(g.status, Status::Mismatch(_)), "{}", describe(&r));
                    assert!(f.status == Status::Proved && !f.unconditional, "{}", describe(&r));
                }
                _ => {
                    match &g.status {
                        Status::Inconclusive(why) => assert!(why.contains(RESTS), "{why}"),
                        _ => panic!("{} {hosted:?}\n{}", t.name, describe(&r)),
                    }
                    not_sure(&r, "f", t.name);
                }
            }
        }
        // Reading the value again is what the source does whatever `g` stores.
        for hosted in READINGS {
            let r = verify_text(&image(t.g_stores, t.f_reads), t.source, hosted);
            assert_eq!(
                func(&r, "f").status,
                Status::Proved,
                "{} {hosted:?}\n{}",
                t.name,
                describe(&r)
            );
            assert_ne!(
                func(&r, "g").status,
                Status::Proved,
                "{} {hosted:?}\n{}",
                t.name,
                describe(&r)
            );
        }
        // The code of the bodies, in a freestanding program: the callee stores nothing,
        // its caller keeps the value, and nothing is left open.
        let bodies = raw(&[
            ("g", true, t.g_body),
            (t.name, false, BX_LR),
            ("f", false, t.f_keeps_body),
        ]);
        let r = verify_text(&bodies, t.source, Some(false));
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{} {}\n{}", t.name, f.name, describe(&r));
            assert!(
                f.unconditional && f.assumes.is_empty(),
                "{} {}\n{}",
                t.name,
                f.name,
                describe(&r)
            );
        }
        assert!(func(&r, "f").modulo.iter().any(|m| m.0 == "g"), "{}", describe(&r));
        // In a hosted one: `memset`, whose call is the library's function in every reading
        // of a hosted program, leaves the same `f` unproved (and no difference: the
        // compiler that saw the body read `g` so); `strcpy`, whose call is read as the
        // program's own function first, has it proved with `g` followed into the code the
        // binary has for it, which takes nothing of what the bodies say of `g`.
        for hosted in [Some(true), None] {
            let r = verify_text(&bodies, t.source, hosted);
            if t.name == "memset" {
                not_sure(&r, "f", t.name);
            } else {
                assert_eq!(func(&r, "f").status, Status::Proved, "{hosted:?}\n{}", describe(&r));
                assert_eq!(func(&r, "g").status, Status::Proved, "{hosted:?}\n{}", describe(&r));
            }
        }
    }
}

/// A callee that calls no such function is unchanged by all this: the fact of its body is
/// the only one there is, hosted or not, and its wrong caller is still a wrong caller.
#[test]
fn a_callee_that_calls_none_is_read_by_its_body() {
    let t = MEMSET;
    let plain = t.source.replace("memset(p, 0, sizeof *p); ", "");
    assert_ne!(plain, t.source);
    let stores = plain.replace("return p[1];", "p[0] = 0; return p[1];");
    assert_ne!(stores, plain);
    for hosted in READINGS {
        let bodies = raw(&[
            ("g", true, t.g_body),
            ("memset", false, BX_LR),
            ("f", false, t.f_keeps_body),
        ]);
        let r = verify_text(&bodies, &plain, hosted);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{hosted:?} {}\n{}", f.name, describe(&r));
        }
        // (`g` stores, by its source, and `*p` is kept.)
        let wrong = raw(&[
            ("g", true, t.g_stores),
            ("f", false, t.f_keeps),
            ("memset", false, BX_LR),
        ]);
        let r = verify_text(&wrong, &stores, hosted);
        assert!(
            matches!(func(&r, "f").status, Status::Mismatch(_)),
            "{hosted:?}\n{}",
            describe(&r)
        );
        assert_eq!(func(&r, "g").status, Status::Proved, "{hosted:?}\n{}", describe(&r));
    }
}

// ----- which pointers a function that calls it keeps ------------------------------------------

/// `g` hands its pointer on to the program's `memcpy`, whose body returns its second
/// argument and stores nothing; the library's `memcpy` copies and returns its first.  So
/// `g` returns `o` by the bodies and `&x` where its call is the library's function, and the
/// store through what it returns goes to `*o` or to `x`.
const KEPT: &str = r#"
void *memcpy(void *d, const void *s, unsigned n) { (void)d; (void)n; return (void *)s; }

__attribute__((noinline)) static char *g(char *p, char *o) { return memcpy(p, o, 1); }

int f(char *o) { char x = 1; char *q = g(&x, o); *q = 5; return x; }
"#;

/// The program's `memcpy`, and `g` with its body inline: `mov r0, r1; bx lr`.
const RETURNS_SECOND: &[u16] = &[0x4608, 0x4770];

/// `g` where its call is the compiler's built-in (GCC 16 at `-Os`, hosted, `memcpy` only
/// declared): it copies the byte and returns `p`.
///
/// ```text
/// g:  ldrb r3, [r1, #0]
///     strb r3, [r0, #0]
///     bx   lr
/// ```
const G_COPIES: &[u16] = &[0x780b, 0x7003, 0x4770];

/// `f` beside that `g`, as the source has it (the store through `q`, then `x` read):
///
/// ```text
/// f:  push {r0, r1, r2, lr}
///     movs r3, #1
///     mov  r1, r0
///     add.w r0, sp, #7
///     strb.w r3, [sp, #7]
///     bl   g
///     movs r3, #5
///     strb r3, [r0, #0]
///     ldrb.w r0, [sp, #7]
///     add  sp, #12
///     pop  {pc}
/// ```
const F_STORES_THEN_READS: &[u16] = &[
    0xb507, 0x2301, 0x4601, 0xf10d, 0x0007, 0xf88d, 0x3007, 0xf7ff, 0xfff4, 0x2305, 0x7003, 0xf89d, 0x0007, 0xb003,
    0xbd00,
];

/// And reading `x` before the store through `q` (a source that returns `y`, read between
/// the two): right only where `q` does not point to `x`, which is what the bodies say.
///
/// ```text
///     bl   g
///     ldrb.w r3, [sp, #7]
///     movs r2, #5
///     strb r2, [r0, #0]
///     mov  r0, r3
/// ```
const F_READS_THEN_STORES: &[u16] = &[
    0xb507, 0x2301, 0x4601, 0xf10d, 0x0007, 0xf88d, 0x3007, 0xf7ff, 0xfff4, 0xf89d, 0x3007, 0x2205, 0x7002, 0x4618,
    0xb003, 0xbd00,
];

/// The same `f` beside the `g` of the body (two bytes nearer), and one that keeps the
/// constant in a register across both (a source that returns 1), as a compiler that sees
/// the bodies may.
const F_READS_THEN_STORES_BODY: &[u16] = &[
    0xb507, 0x2301, 0x4601, 0xf10d, 0x0007, 0xf88d, 0x3007, 0xf7ff, 0xfff5, 0xf89d, 0x3007, 0x2205, 0x7002, 0x4618,
    0xb003, 0xbd00,
];
const F_KEEPS_BODY: &[u16] = &[
    0xb513, 0x4601, 0x2401, 0xf10d, 0x0007, 0xf88d, 0x4007, 0xf7ff, 0xfff5, 0x2305, 0x7003, 0x4620, 0xb002, 0xbd10,
];

/// A pointer a callee hands on to the program's own `memcpy` is not known to be given back.
///
/// Which pointers a callee keeps is read from the bodies, through the functions it calls.
/// `g` is verified, in a hosted program, as a function that returns `p` (its `memcpy` the
/// built-in: a result that rests on the program's `memcpy` being the library's); by the
/// bodies it returns `o` and keeps nothing.  An `f` that read `x` before its store through
/// what `g` returned was proved by the bodies' fact beside that `g`, though under neither
/// meaning of the call are the two their sources.  Now the pointer is borrowed only where
/// both meanings say so: the `f` of the source is proved either way; the other is a
/// difference where the call in `g` is the library's function and none where it is the
/// program's, `not_sure` in a hosted program and proved in a freestanding one.
#[test]
fn a_pointer_handed_to_one_is_kept_where_the_library_function_returns_it() {
    let image = |g: &[u16], f: &[u16]| raw(&[("g", true, g), ("f", false, f), ("memcpy", false, RETURNS_SECOND)]);
    for hosted in READINGS {
        // Beside the `g` that copies and returns `p`.
        let r = verify_text(&image(G_COPIES, F_READS_THEN_STORES), KEPT, hosted);
        match hosted {
            // (`f` is its source if `g` is, and `g` is not: it returns `p`.)
            Some(false) => {
                assert!(matches!(func(&r, "g").status, Status::Mismatch(_)), "{}", describe(&r));
                assert!(func(&r, "f").status == Status::Proved && !func(&r, "f").unconditional);
            }
            _ => {
                match &func(&r, "g").status {
                    Status::Inconclusive(why) => assert!(why.contains(RESTS), "{why}"),
                    _ => panic!("{hosted:?}\n{}", describe(&r)),
                }
                not_sure(&r, "f", "memcpy");
            }
        }
        // What the source does is proved whatever `g` returns.
        let r = verify_text(&image(G_COPIES, F_STORES_THEN_READS), KEPT, hosted);
        assert_eq!(func(&r, "f").status, Status::Proved, "{hosted:?}\n{}", describe(&r));
        assert_ne!(func(&r, "g").status, Status::Proved, "{hosted:?}\n{}", describe(&r));
        // The code of the bodies: the program's functions in a freestanding program, and
        // no more than `not_sure` in a hosted one.
        for f in [F_READS_THEN_STORES_BODY, F_KEEPS_BODY] {
            let r = verify_text(&image(RETURNS_SECOND, f), KEPT, hosted);
            match hosted {
                Some(false) => {
                    for f in &r.funcs {
                        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
                        assert!(f.assumes.is_empty(), "{}\n{}", f.name, describe(&r));
                    }
                }
                _ => not_sure(&r, "f", "memcpy"),
            }
        }
    }
    // A `memcpy` whose body returns its first argument says the same as the library's of
    // what it is given: nothing is read two ways, and the wrong `f` is a wrong `f`.
    let returns_first = KEPT.replace("return (void *)s;", "(void)s; return d;");
    assert_ne!(returns_first, KEPT);
    let r = verify_text(
        &raw(&[
            ("g", true, G_COPIES),
            ("f", false, F_READS_THEN_STORES),
            ("memcpy", false, BX_LR),
        ]),
        &returns_first,
        Some(true),
    );
    assert!(matches!(func(&r, "f").status, Status::Mismatch(_)), "{}", describe(&r));
}

// ----- a name the program only declares -------------------------------------------------------

/// `g` hands its pointer on to `strlen`, which the program only declares, and `f` stores to
/// the array it lent `g` before it calls `h`.
const DECLARED: &str = r#"
unsigned strlen(const char *s);
void h(void);

__attribute__((noinline)) unsigned g(const char *s) { return strlen(s) + 1; }

int f(int c) { char buf[4]; buf[1] = 0; unsigned n = g(buf); buf[0] = c; h(); return buf[0] + n; }
"#;

/// The routines the image has under those names (no source): a `strlen`, and an `h` that
/// returns.
///
/// ```text
/// strlen: mov  r3, r0
///         ldrb r2, [r3], #1
///         cmp  r2, #0
///         bne  strlen+2
///         subs r0, r3, r0
///         subs r0, #1
///         bx   lr
/// ```
const STRLEN_ROUTINE: &[u16] = &[0x4603, 0xf813, 0x2b01, 0x2a00, 0xd1fb, 0x1a18, 0x3801, 0x4770];

/// `g`: `push {r3, lr}; bl strlen; adds r0, #1; pop {r3, pc}`, beside each `f` below.
const G_CALLS_STRLEN: &[u16] = &[0xb508, 0xf000, 0xf814, 0x3001, 0xbd08];
const G_CALLS_STRLEN_NEAR: &[u16] = &[0xb508, 0xf000, 0xf811, 0x3001, 0xbd08];

/// `f` as GCC 16 emits it at `-Os -ffreestanding`: `buf[0]` is stored before the call of
/// `h` and read after it, for `strlen` may have kept the address of `buf` and `h` may use
/// it.
///
/// ```text
/// f:  push {r0, r1, r2, r4, r5, lr}
///     movs r3, #0
///     mov  r5, r0
///     add  r0, sp, #4
///     strb.w r3, [sp, #5]
///     bl   g
///     strb.w r5, [sp, #4]
///     mov  r4, r0
///     bl   h
///     ldrb.w r0, [sp, #4]
///     add  r0, r4
///     add  sp, #12
///     pop  {r4, r5, pc}
/// ```
const F_STORES_FOR_H: &[u16] = &[
    0xb537, 0x2300, 0x4605, 0xa801, 0xf88d, 0x3005, 0xf7ff, 0xfff3, 0xf88d, 0x5004, 0x4604, 0xf000, 0xf80d, 0xf89d,
    0x0004, 0x4420, 0xb003, 0xbd30,
];

/// And as it emits it for a hosted program, whose `strlen` keeps no pointer: `buf[0]` is
/// never stored, and `c` stays in a register across `h`.
///
/// ```text
///     bl   g
///     mov  r4, r0
///     bl   h
///     uxtab r0, r4, r5
/// ```
const F_KEEPS_ACROSS_H: &[u16] = &[
    0xb537, 0x2300, 0x4605, 0xa801, 0xf88d, 0x3005, 0xf7ff, 0xfff3, 0x4604, 0xf000, 0xf80c, 0xfa54, 0xf085, 0xb003,
    0xbd30,
];

/// A pointer a callee hands on to a function the program only declares under a name of
/// the C library's is borrowed where the call is the library's function, and nowhere else.
///
/// In a hosted program `strlen` is the library's function, which keeps no pointer: `g`
/// only borrows `s`, and `f` need not have `buf` in memory for `h`.  In a freestanding one
/// the call is one of whatever function has that name, which may keep `s` for `h` to use,
/// and `g` is verified there as a function that makes that call and nothing more.  The fact
/// was read from the name in every program, so the hosted code of `f` was proved as a
/// freestanding program's.  Now it is taken where the program is hosted; where nothing
/// says which it is, the function is verified both ways.
#[test]
fn a_pointer_handed_to_a_declared_name_is_borrowed_in_a_hosted_program_only() {
    let image = |g: &[u16], f: &[u16]| {
        raw(&[
            ("g", false, g),
            ("f", false, f),
            ("strlen", false, STRLEN_ROUTINE),
            ("h", false, BX_LR),
        ])
    };
    for hosted in READINGS {
        // The freestanding code is what the source does in either program.
        let r = verify_text(&image(G_CALLS_STRLEN, F_STORES_FOR_H), DECLARED, hosted);
        assert_eq!(func(&r, "f").status, Status::Proved, "{hosted:?}\n{}", describe(&r));
        let r = verify_text(&image(G_CALLS_STRLEN_NEAR, F_KEEPS_ACROSS_H), DECLARED, hosted);
        let f = func(&r, "f");
        match hosted {
            Some(true) => assert_eq!(f.status, Status::Proved, "{}", describe(&r)),
            // (Not proved, and what it says is that the binary may rely on what the library
            // promises of `strlen`.)
            Some(false) => match &f.status {
                Status::Inconclusive(why) | Status::Mismatch(why) => assert!(why.contains("strlen"), "{why}"),
                _ => panic!("{}", describe(&r)),
            },
            None => match &f.status {
                Status::Inconclusive(why) => assert!(why.starts_with("not_sure:"), "{why}"),
                _ => panic!("{}", describe(&r)),
            },
        }
        // (`g` makes the call its source makes, in every reading.)
        assert_ne!(func(&r, "g").status.label(), "MISMATCH", "{hosted:?}\n{}", describe(&r));
    }
    // A callee that hands its pointer to nothing is what it was: the hosted code is
    // proved in a freestanding program too.
    let plain = DECLARED.replace("return strlen(s) + 1;", "return s[1] + 1u;");
    assert_ne!(plain, DECLARED);
    // (`g`: `ldrb r0, [r0, #1]; adds r0, #1; bx lr`, and `f` six bytes nearer to it.)
    let mut f = F_KEEPS_ACROSS_H.to_vec();
    (f[7], f[10]) = (0xfff5, 0xf80c);
    let r = verify_text(
        &raw(&[
            ("g", false, &[0x7840, 0x3001, 0x4770]),
            ("f", false, &f),
            ("strlen", false, STRLEN_ROUTINE),
            ("h", false, BX_LR),
        ]),
        &plain,
        Some(false),
    );
    assert_eq!(func(&r, "f").status, Status::Proved, "{}", describe(&r));
}

// ----- where a function's paths end -----------------------------------------------------------

/// The program defines `abort`, with a body that returns.  `g` and `k` call it where their
/// argument is zero and go on: `g` returns that zero, and `k` hands it to `h`.
const OWN_ABORT: &str = r#"
void abort(void) { }

__attribute__((noinline)) int g(int x) { if (!x) abort(); return x; }
int f(int x) { return g(x) ? 1 : 2; }

__attribute__((noinline)) static int h(int x) { return x ? 10 / x : 7; }
int k(int x) { if (!x) abort(); return h(x); }
"#;

/// The same with `abort` declared as a function that does not return, and not defined: the
/// paths of `g` and `k` end at its call, as the source says.
const DECLARED_ABORT: &str = r#"
__attribute__((noreturn)) void abort(void);

__attribute__((noinline)) int g(int x) { if (!x) abort(); return x; }
int f(int x) { return g(x) ? 1 : 2; }

__attribute__((noinline)) static int h(int x) { return x ? 10 / x : 7; }
int k(int x) { if (!x) abort(); return h(x); }
"#;

/// GCC 16 at `-Os -ffreestanding`, `abort` only declared in the unit of the others:
///
/// ```text
/// g:  push {r4, lr}               f:  push {r3, lr}
///     mov  r4, r0                     bl   g
///     cbnz r0, 1f                     cmp  r0, #0
///     bl   abort                      ite  eq
/// 1:  mov  r0, r4                     moveq r0, #2
///     pop  {r4, pc}                   movne r0, #1
///                                     pop  {r3, pc}
/// h:  cbz  r0, 1f                 k:  push {r4, lr}
///     movs r3, #10                    mov  r4, r0
///     sdiv r0, r3, r0                 cbnz r0, 1f
///     bx   lr                         bl   abort
/// 1:  movs r0, #7                 1:  mov  r0, r4
///     bx   lr                         ldmia.w sp!, {r4, lr}
///                                     b.w  h
/// ```
const G_ABORTS: &[u16] = &[0xb510, 0x4604, 0xb908, 0xf7ff, 0xfffa, 0x4620, 0xbd10];
const F_TESTS: &[u16] = &[0xb508, 0xf7ff, 0xfff6, 0x2800, 0xbf0c, 0x2002, 0x2001, 0xbd08];
const H_TESTS: &[u16] = &[0xb118, 0x230a, 0xfb93, 0xf0f0, 0x4770, 0x2007, 0x4770];
const K_AFTER_H_TESTS: &[u16] = &[
    0xb510, 0x4604, 0xb908, 0xf7ff, 0xffe4, 0x4620, 0xe8bd, 0x4010, 0xf7ff, 0xbfef,
];

/// `f` with the test of what `g` returned dropped (a source that returns 1), and `h` with
/// its test dropped (one that returns `10 / x`: 0 for a zero, not 7), with the `k` beside
/// each: right only if `g` never returns zero and `h` is never given one.
///
/// ```text
/// f:  push {r3, lr}               h:  movs r3, #10
///     bl   g                          sdiv r0, r3, r0
///     movs r0, #1                     bx   lr
///     pop  {r3, pc}
/// ```
const F_ALWAYS_ONE: &[u16] = &[0xb508, 0xf7ff, 0xfff6, 0x2001, 0xbd08];
const K_AFTER_F_ALWAYS_ONE: &[u16] = &[
    0xb510, 0x4604, 0xb908, 0xf7ff, 0xffe7, 0x4620, 0xe8bd, 0x4010, 0xf7ff, 0xbfef,
];
const H_DIVIDES: &[u16] = &[0x230a, 0xfb93, 0xf0f0, 0x4770];
const K_AFTER_H_DIVIDES: &[u16] = &[
    0xb510, 0x4604, 0xb908, 0xf7ff, 0xffe7, 0x4620, 0xe8bd, 0x4010, 0xf7ff, 0xbff2,
];

/// The three images: as compiled, `f` without its test, `h` without its test.  `abort`
/// first: `bx lr` for the program's own, `b .` for a routine that does not return.
fn abort_images(abort: &'static [u16]) -> [Image; 3] {
    let image = |f: &'static [u16], h: &'static [u16], k: &'static [u16]| {
        raw(&[
            ("abort", false, abort),
            ("g", false, G_ABORTS),
            ("f", false, f),
            ("h", true, h),
            ("k", false, k),
        ])
    };
    [
        image(F_TESTS, H_TESTS, K_AFTER_H_TESTS),
        image(F_ALWAYS_ONE, H_TESTS, K_AFTER_F_ALWAYS_ONE),
        image(F_TESTS, H_DIVIDES, K_AFTER_H_DIVIDES),
    ]
}

/// A function the program defines under the name `abort` returns where its body does.
///
/// What a function returns and what its callers pass are read from the paths of the
/// bodies, and a path ended at a call of anything called `abort`, `exit`, `_exit`,
/// `__assert_fail`: the library's functions that do not return.  The program's own `abort`
/// is run, or compared as a call of that function, and returns: `g(0)` is 0 and `h` is
/// called with 0.  So `g` was "never zero" and `h` "never given zero" by the name alone,
/// and an `f` without its test, an `h` wrong for zero, were proved in a program all of
/// whose functions were proved.  Now a name ends a path only for a function the program
/// does not define, where its call is read as the library's function.
#[test]
fn a_function_called_abort_returns_where_its_body_does() {
    let [right, wrong_f, wrong_h] = abort_images(BX_LR);
    for hosted in READINGS {
        let r = verify_text(&right, OWN_ABORT, hosted);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{hosted:?} {}\n{}", f.name, describe(&r));
        }
        // (`h` is verified for every argument: nothing says that zero is never passed.)
        assert!(func(&r, "h").given.is_none(), "{hosted:?}\n{}", describe(&r));
        let r = verify_text(&wrong_f, OWN_ABORT, hosted);
        assert!(
            matches!(func(&r, "f").status, Status::Mismatch(_)),
            "{hosted:?}\n{}",
            describe(&r)
        );
        assert_eq!(func(&r, "g").status, Status::Proved, "{hosted:?}\n{}", describe(&r));
        let r = verify_text(&wrong_h, OWN_ABORT, hosted);
        assert!(
            matches!(func(&r, "h").status, Status::Mismatch(_)),
            "{hosted:?}\n{}",
            describe(&r)
        );
    }
}

/// And a function the source declares `noreturn` still ends them (C11 6.7.4p8: its
/// returning is undefined), whatever it is called: the test of what `g` returns is dead
/// code, `h` is only ever given a value that is not zero, and the same two images are
/// their sources.
#[test]
fn a_function_declared_noreturn_ends_the_paths() {
    // (`abort`: `b .`, a routine of the image the program has no source of.)
    let [right, wrong_f, wrong_h] = abort_images(&[0xe7fe]);
    for image in [&right, &wrong_f, &wrong_h] {
        let r = verify_text(image, DECLARED_ABORT, Some(false));
        for name in ["g", "f", "h", "k"] {
            let f = func(&r, name);
            assert_eq!(f.status, Status::Proved, "{name}\n{}", describe(&r));
        }
        assert!(func(&r, "h").given.is_some(), "{}", describe(&r));
    }
}

/// A name of the library's that an object file leaves to the link ends no path either.
///
/// `abort` is only declared, without `noreturn`, and the object refers to it: its call is
/// compared as a call of a function of which nothing is known (`CEnv::library_here`), after
/// which `g` returns its zero.  An `f` without its test was proved beside that `g`, by the
/// name.  (Needs the compiler: an undefined symbol is an object file's.)
#[test]
fn a_name_left_to_the_link_ends_no_path() {
    const SOURCE: &str = "void abort(void);\n\
        __attribute__((noinline)) int g(int x) { if (!x) abort(); return x; }\n\
        int f(int x) { return g(x) ? 1 : 2; }\n";
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("own_library");
    std::fs::create_dir_all(&dir).unwrap();
    let build = |name: &str, text: &str| -> Option<Image> {
        let (src, obj) = (dir.join(format!("{name}.c")), dir.join(format!("{name}.o")));
        std::fs::write(&src, text).unwrap();
        let mut cmd = std::process::Command::new("arm-none-eabi-gcc");
        cmd.args(["-mthumb", "-mcpu=cortex-m4", "-Os", "-ffreestanding", "-w", "-c"]);
        cmd.arg(&src).arg("-o").arg(&obj);
        toolchain::compile_or_skip(&mut cmd, "a library name an object file leaves to the link")?;
        Some(Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF"))
    };
    let Some(right) = build("left_right", SOURCE) else {
        return;
    };
    let wrong = SOURCE.replace("return g(x) ? 1 : 2;", "g(x); return 1;");
    assert_ne!(wrong, SOURCE);
    let Some(wrong) = build("left_wrong", &wrong) else {
        return;
    };
    let r = verify_text(&right, SOURCE, Some(false));
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
    for hosted in READINGS {
        let r = verify_text(&wrong, SOURCE, hosted);
        assert!(
            !matches!(func(&r, "f").status, Status::Proved | Status::Bounded(_)),
            "{hosted:?}\n{}",
            describe(&r)
        );
    }
    let r = verify_text(&wrong, SOURCE, Some(false));
    assert!(matches!(func(&r, "f").status, Status::Mismatch(_)), "{}", describe(&r));
}
