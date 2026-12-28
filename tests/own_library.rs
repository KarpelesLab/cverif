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
//! The images are kept as bytes (GCC 16.2.1 at `-Os` for a Cortex-M4, the listings beside
//! them), so the tests run without a compiler.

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
