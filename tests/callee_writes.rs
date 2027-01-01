//! A caller that keeps a value it read across the call of a function of its unit that
//! stores only through a pointer parameter, which is given a local of the caller (issue
//! #266, secp256k1's `secp256k1_eckey_pubkey_parse`):
//!
//! ```c
//! if (size == 33 && (pub[0] == 2 || pub[0] == 3)) {
//!     fe x;
//!     return set_limit(&x, pub + 1) && set_xo(elem, &x, pub[0] == 3);
//! }
//! ```
//!
//! GCC reads `pub[0]` once: it knows from the body of `set_limit` that the call stores
//! only in `x`.  Compared as a call, the call was taken to change every byte the callee
//! could reach, `pub[0]` among them, and the source's second read was another value than
//! the binary's first.  Where following the callee could not settle that (here a function
//! in assembly is called before the two sides part), the result was a difference that is
//! none.  The source side now knows what the callee's source can store to
//! (`c::writes::written_params`), and such a call leaves memory of the world and the other
//! locals as they were, on both sides.
//!
//! Nothing may be proved by it that is not so: a callee whose source stores through
//! another pointer, to an object of the file or through a pointer it loads, or that calls
//! a function defined elsewhere, keeps nothing, and neither does a call given something
//! else than a local of the caller; a local that a pointer got since may point into is
//! still read through that pointer after the call; and the local the callee stores in is
//! unknown after it.  Each case has a binary that keeps the value all the same, which is
//! not the source's.
//!
//! The tests on the image's bytes run everywhere; those that compile the corpus file
//! (`tests/corpus/callee_writes/callee_writes.c`) need a cross compiler and skip
//! themselves without one.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

// ----- on the image's bytes -------------------------------------------------------------------

/// The issue in small: `normalize` is in assembly, so the source cannot follow it, and
/// the two sides part after its call where the source's `pub[0]` is not the binary's.
const ISSUE: &str = r#"
typedef struct { unsigned n[10]; } fe;

void negate(fe *r);
int root(fe *r, const fe *x);
__attribute__((naked)) void normalize(fe *r) { __asm__("bx lr"); }

__attribute__((noinline)) static void set_mod(fe *r, const unsigned char *a)
{
    unsigned i;
    for (i = 0; i < 10; i++) {
        r->n[i] = (unsigned)a[3 * i] | ((unsigned)a[3 * i + 1] << 8) | ((unsigned)a[3 * i + 2] << 16);
    }
}

__attribute__((noinline)) static int set_limit(fe *r, const unsigned char *a)
{
    set_mod(r, a);
    return !((r->n[9] == 0x3FFFFFu) & (r->n[0] >= 0x3FFFC2Fu));
}

__attribute__((noinline)) static int set_xo(fe *r, const fe *x, int odd)
{
    int ret = root(r, x);
    normalize(r);
    if ((int)(r->n[0] & 1) != odd) {
        negate(r);
    }
    return ret;
}

int parse(fe *elem, const unsigned char *pub, unsigned size)
{
    if (size == 33 && (pub[0] == 2 || pub[0] == 3)) {
        fe x;
        return set_limit(&x, pub + 1) && set_xo(elem, &x, pub[0] == 3);
    }
    return 0;
}
"#;

/// Where the images are loaded.
const BASE: u32 = 0x10000;

/// `ISSUE` as GCC 16 emits it at `-Os` for a Cortex-M4, the calls resolved for the
/// functions laid out in this order, `root` and `negate` (a `bx lr` each: the source only
/// declares them, so what they do is not looked at) after `parse`.
///
/// ```text
/// set_mod:    push {r4, lr}               0x00
///             subs r0, #4
///             add.w r2, r1, #30
///         1:  ldrb r3, [r1, #2]
///             ldrb r4, [r1, #1]
///             lsls r3, r3, #16
///             orr.w r3, r3, r4, lsl #8
///             ldrb.w r4, [r1], #3
///             orrs r3, r4
///             cmp  r2, r1
///             str.w r3, [r0, #4]!
///             bne  1b
///             pop  {r4, pc}
/// set_limit:  push {r4, lr}               0x22
///             mov  r4, r0
///             bl   set_mod
///             ldr  r0, [r4, #0]
///             ldr  r3, =0x03fffc2e
///             ldr  r2, [r4, #36]
///             cmp  r0, r3
///             ldr  r3, =0x003fffff
///             ite  hi
///             movhi r0, #0
///             movls r0, #1
///             cmp  r2, r3
///             it   ne
///             orrne.w r0, r0, #1
///             pop  {r4, pc}
///             .word 0x03fffc2e, 0x003fffff
/// normalize:  bx   lr                     0x4c
/// set_xo:     push {r4, r5, r6, lr}       0x4e
///             mov  r4, r0
///             mov  r6, r2
///             bl   root
///             mov  r5, r0
///             mov  r0, r4
///             bl   normalize
///             ldr  r3, [r4, #0]
///             and.w r3, r3, #1
///             cmp  r3, r6
///             beq  1f
///             mov  r0, r4
///             bl   negate
///         1:  mov  r0, r5
///             pop  {r4, r5, r6, pc}
/// parse:      push {r4, r5, lr}           0x74
///             cmp  r2, #33
///             sub  sp, #44
///             mov  r5, r0
///             beq  2f
///         0:  movs r0, #0
///         1:  add  sp, #44
///             pop  {r4, r5, pc}
///         2:  ldrb r4, [r1, #0]           pub[0], read once
///             subs r3, r4, #2
///             cmp  r3, #1
///             bhi  0b
///             adds r1, #1
///             mov  r0, sp
///             bl   set_limit
///             cmp  r0, #0
///             beq  1b
///             subs r3, r4, #3             pub[0] == 3, of the byte read before the call
///             negs r2, r3
///             adcs r2, r3
///             mov  r1, sp
///             mov  r0, r5
///             bl   set_xo
///             subs r0, #0
///             it   ne
///             movne r0, #1
///             b    1b
/// ```
const SET_MOD: &[u16] = &[
    0xb510, 0x3804, 0xf101, 0x021e, 0x788b, 0x784c, 0x041b, 0xea43, 0x2304, 0xf811, 0x4b03, 0x4323, 0x428a, 0xf840,
    0x3f04, 0xd1f3, 0xbd10,
];
const SET_LIMIT: &[u16] = &[
    0xb510, 0x4604, 0xf7ff, 0xffeb, 0x6820, 0x4b05, 0x6a62, 0x4298, 0x4b05, 0xbf8c, 0x2000, 0x2001, 0x429a, 0xbf18,
    0xf040, 0x0001, 0xbd10, 0xfc2e, 0x03ff, 0xffff, 0x003f,
];
const SET_XO: &[u16] = &[
    0xb570, 0x4604, 0x4616, 0xf000, 0xf82b, 0x4605, 0x4620, 0xf7ff, 0xfff6, 0x6823, 0xf003, 0x0301, 0x42b3, 0xd002,
    0x4620, 0xf000, 0xf820, 0x4628, 0xbd70,
];
const PARSE: &[u16] = &[
    0xb530, 0x2a21, 0xb08b, 0x4605, 0xd002, 0x2000, 0xb00b, 0xbd30, 0x780c, 0x1ea3, 0x2b01, 0xd8f8, 0x3101, 0x4668,
    0xf7ff, 0xffc7, 0x2800, 0xd0f3, 0x1ee3, 0x425a, 0x415a, 0x4669, 0x4628, 0xf7ff, 0xffd4, 0x3800, 0xbf18, 0x2001,
    0xe7e8,
];
const BX_LR: &[u16] = &[0x4770];

/// A raw image of the functions `funcs` one after the other: (name, whether the symbol
/// is a local one, code).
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

/// The image of `ISSUE`, with `set_mod` and `parse` as given.
fn issue(set_mod: &[u16], parse: &[u16]) -> Image {
    assert_eq!((set_mod.len(), parse.len()), (SET_MOD.len(), PARSE.len()));
    raw(&[
        ("set_mod", true, set_mod),
        ("set_limit", true, SET_LIMIT),
        ("normalize", false, BX_LR),
        ("set_xo", true, SET_XO),
        ("parse", false, parse),
        ("root", false, BX_LR),
        ("negate", false, BX_LR),
    ])
}

fn verify_text(image: &Image, source: &str, only: Option<&str>) -> Report {
    let copts = cverif::c::Options::for_image(image);
    let prog = cverif::c::parse_text("parse.c", source, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 2;
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    opts.only = only.map(|n| vec![n.to_string()]).unwrap_or_default();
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

/// `text` with `from` replaced by `to`, which must change it.
fn with(text: &str, from: &str, to: &str) -> String {
    let changed = text.replace(from, to);
    assert_ne!(changed, text, "{from:?} is not in the source");
    changed
}

/// GCC 16 -O2 -fno-ipa-sra for Cortex-M4. The first load of h->device in
/// clear stays in r4 across both calls. Each poll still observes the device,
/// even though it cannot replace the pointer in the handle (#306).
#[test]
fn a_volatile_read_keeps_the_handle_but_is_still_observable() {
    let source = r#"
        typedef struct { volatile unsigned status, reset; } Device;
        typedef struct { Device *device; } Handle;
        static __attribute__((noinline)) unsigned poll(Handle *h, unsigned mask) {
            unsigned n = 50;
            while (--n && !(h->device->status & mask)) { }
            return n;
        }
        void clear(Handle *h) {
            h->device->reset = 1;
            if (!poll(h, 2) || !poll(h, 4)) h->device->reset = 2;
        }
    "#;
    let mut poll = [
        0x6802, 0x2031, 0xe001, 0x3801, 0xd002, 0x6813, 0x420b, 0xd0fa, 0x4770, 0xbf00,
    ];
    let clear = [
        0xb538, 0x6804, 0x2301, 0x2102, 0x6063, 0x4605, 0xf7ff, 0xffee, 0xb910, 0x2302, 0x6063, 0xbd38, 0x2104, 0x4628,
        0xf7ff, 0xffe6, 0x2800, 0xd0f6, 0xbd38,
    ];
    let image = |poll: &[u16]| raw(&[("poll", true, poll), ("clear", false, &clear)]);
    let r = verify_text(&image(&poll), source, None);
    let caller = func(&r, "clear");
    assert_eq!(caller.status, Status::Proved, "{}", describe(&r));
    assert!(caller.modulo.iter().any(|m| m.0 == "poll"), "{}", describe(&r));
    assert_eq!(func(&r, "poll").status, Status::Proved, "{}", describe(&r));

    // movs r3, #0 in place of ldr r3, [r2] drops the volatile read.
    poll[5] = 0x2300;
    let r = verify_text(&image(&poll), source, None);
    assert!(
        matches!(func(&r, "poll").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    assert!(!func(&r, "clear").unconditional, "{}", describe(&r));
}

/// GCC loads args[1] into r5 before either check. Neither check writes on
/// return. The arguments of consume are evaluated left to right, so the load
/// of args[1] also precedes convert, which may change either pointer (#306).
#[test]
fn a_call_that_never_returns_does_not_clobber_the_returning_path() {
    let source = r#"
        typedef struct { unsigned tag, value; } Item;
        extern void stop(void) __attribute__((noreturn));
        extern unsigned convert(Item *);
        extern unsigned consume(Item *, unsigned *, unsigned, unsigned *);
        static __attribute__((noinline)) void check(Item *p) {
            if (p->tag != 7) stop();
        }
        unsigned apply(Item **args) {
            Item *out = args[0];
            check(args[1]);
            check(args[3]);
            return consume(out, &args[1]->value, convert(args[2]), &args[3]->value);
        }
    "#;
    let check = [0xb508, 0x6803, 0x2b07, 0xd100, 0xbd08, 0xf000, 0xf817, 0xbf00];
    let apply = [
        0xb570, 0xe9d0, 0x6500, 0x4604, 0x4628, 0xf7ff, 0xfff1, 0x68e0, 0xf7ff, 0xffee, 0x68a0, 0xf000, 0xf80b, 0x68e3,
        0x4602, 0x1d29, 0x4630, 0x3304, 0xe8bd, 0x4070, 0xf000, 0xb804,
    ];
    let image = raw(&[
        ("check", true, &check),
        ("apply", false, &apply),
        ("stop", false, &[0xe7fe, 0xbf00]),
        ("convert", false, &[0x6800, 0x4770]),
        ("consume", false, &[0x4610, 0x4770]),
    ]);
    let r = verify_text(&image, source, None);
    let caller = func(&r, "apply");
    assert_eq!(caller.status, Status::Proved, "{}", describe(&r));
    assert!(caller.modulo.iter().any(|m| m.0 == "check"), "{}", describe(&r));
    assert_eq!(func(&r, "check").status, Status::Proved, "{}", describe(&r));

    // A full expression forces the load after convert. Keeping r5 is then wrong.
    let later = with(
        source,
        "return consume(out, &args[1]->value, convert(args[2]),",
        "unsigned n = convert(args[2]); return consume(out, &args[1]->value, n,",
    );
    let r = verify_text(&image, &later, Some("apply"));
    assert!(
        matches!(func(&r, "apply").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// The issue's shape, on the bytes GCC emits for it: proved, every function of it, and
/// `parse` with its call of `set_limit` compared as a call (it is among what the result
/// rests on), which is where the byte read before the call has to be known unchanged.
#[test]
fn the_byte_read_before_the_call_is_kept() {
    let image = issue(SET_MOD, PARSE);
    let r = verify_text(&image, ISSUE, None);
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
    let parse = func(&r, "parse");
    assert!(parse.modulo.iter().any(|m| m.0 == "set_limit"), "{}", describe(&r));
    assert!(parse.unconditional, "{}", describe(&r));
    assert!(parse.assumes.is_empty(), "{:?}", parse.assumes);
    // On its own as well.
    let r = verify_text(&image, ISSUE, Some("parse"));
    assert_eq!(func(&r, "parse").status, Status::Proved, "{}", describe(&r));
}

/// The same bytes are not the source's where the source of the callee stores somewhere
/// else as well, itself or one level down: the byte may have changed, and the source
/// reads it again.
#[test]
fn a_callee_that_stores_elsewhere_keeps_nothing() {
    let image = issue(SET_MOD, PARSE);
    let sources = [
        (
            "through its second pointer, one level down",
            with(
                ISSUE,
                "    unsigned i;\n",
                "    unsigned i;\n    ((unsigned char *)a)[-1] ^= 1;\n",
            ),
        ),
        (
            "through its second pointer, by a local pointer",
            with(
                ISSUE,
                "    set_mod(r, a);\n",
                "    unsigned char *q = (unsigned char *)a;\n    set_mod(r, a);\n    q -= 1;\n    *q ^= 1;\n",
            ),
        ),
        (
            "to an object of the file",
            with(
                &with(ISSUE, "void negate(fe *r);", "void negate(fe *r);\nunsigned count;"),
                "    set_mod(r, a);\n",
                "    set_mod(r, a);\n    count++;\n",
            ),
        ),
        (
            "in a function defined elsewhere",
            with(ISSUE, "    set_mod(r, a);\n", "    set_mod(r, a);\n    negate(r);\n"),
        ),
        (
            "through a pointer that is an integer",
            with(
                ISSUE,
                "    set_mod(r, a);\n",
                "    set_mod(r, a);\n    *(unsigned char *)((unsigned long)a - 1) ^= 1;\n",
            ),
        ),
    ];
    for (what, source) in &sources {
        let r = verify_text(&image, source, Some("parse"));
        let parse = func(&r, "parse");
        assert!(
            !matches!(parse.status, Status::Proved),
            "{what}: PROVED\n{}",
            describe(&r)
        );
    }
    // Nor where the caller gives the callee a pointer of its own caller's, which may
    // point at the byte: the binary's argument is another too.
    let source = with(ISSUE, "set_limit(&x, pub + 1)", "set_limit(elem, pub + 1)");
    let r = verify_text(&image, &source, Some("parse"));
    assert!(
        matches!(func(&r, "parse").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// A binary wrong in one thing is not proved.
#[test]
fn wrong_binaries_are_not_proved() {
    // `subs r3, r4, #2`: the flag is `pub[0] == 2`.
    let mut parse = PARSE.to_vec();
    assert_eq!(parse[18], 0x1ee3);
    parse[18] = 0x1ea3;
    let r = verify_text(&issue(SET_MOD, &parse), ISSUE, Some("parse"));
    assert!(
        matches!(func(&r, "parse").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    // `lsls r3, r3, #8` in `set_mod`: the callee is not its source, and what calls it is
    // proved only for a callee that is (the result says which is not).
    let mut set_mod = SET_MOD.to_vec();
    assert_eq!(set_mod[6], 0x041b);
    set_mod[6] = 0x021b;
    let r = verify_text(&issue(&set_mod, PARSE), ISSUE, None);
    assert!(
        matches!(func(&r, "set_mod").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    let parse = func(&r, "parse");
    assert!(!parse.unconditional, "{}", describe(&r));
}

/// The local the callee stores in is unknown after the call: a binary that keeps what it
/// stored there before is not the source's, which reads the local again.
const OWN: &str = r#"
typedef struct { unsigned n[10]; } fe;
int set_xo(void *elem, const fe *x, int odd);

__attribute__((noinline)) static int set_b32(fe *r, const unsigned char *a)
{
    unsigned i;
    for (i = 0; i < 10; i++) {
        r->n[i] = (unsigned)a[3 * i] | ((unsigned)a[3 * i + 1] << 8) | ((unsigned)a[3 * i + 2] << 16);
    }
    return !((r->n[9] == 0x3FFFFFu) & (r->n[0] >= 0x3FFFC2Fu));
}

int parse(void *elem, const unsigned char *pub, unsigned size)
{
    fe x;
    x.n[0] = size;
    if (size != 2 && size != 3) {
        return 0;
    }
    return set_b32(&x, pub + 1) && set_xo(elem, &x, x.n[0] == 3);
}
"#;

/// `set_b32` of `OWN` as GCC 16 emits it at `-Os` for a Cortex-M4 (with its two constants).
const SET_B32: &[u16] = &[
    0xb530, 0x1f02, 0xf101, 0x041e, 0x788b, 0x784d, 0x041b, 0xea43, 0x2305, 0xf811, 0x5b03, 0x432b, 0x428c, 0xf842,
    0x3f04, 0xd1f3, 0x6a42, 0x4b06, 0x6800, 0x4298, 0x4b05, 0xbf8c, 0x2000, 0x2001, 0x429a, 0xbf18, 0xf040, 0x0001,
    0xbd30, 0xbf00, 0xfc2e, 0x03ff, 0xffff, 0x003f,
];

/// `parse` of `OWN` likewise, `set_xo` after it:
///
/// ```text
/// push {r4, lr}
/// sub  sp, #40
/// mov  r4, r0
/// str  r2, [sp, #0]        x.n[0] = size
/// subs r2, #2
/// cmp  r2, #1
/// bhi  2f
/// adds r1, #1
/// mov  r0, sp
/// bl   set_b32
/// cbz  r0, 1f
/// ldr  r2, [sp, #0]        x.n[0], read again
/// subs r3, r2, #3
/// negs r2, r3
/// adcs r2, r3
/// mov  r1, sp
/// mov  r0, r4
/// bl   set_xo
/// subs r0, #0
/// it   ne
/// movne r0, #1
/// 1: add sp, #40
/// pop  {r4, pc}
/// 2: movs r0, #0
/// b    1b
/// ```
const OWN_PARSE: &[u16] = &[
    0xb510, 0xb08a, 0x4604, 0x9200, 0x3a02, 0x2a01, 0xd811, 0x3101, 0x4668, 0xf7ff, 0xffd3, 0xb150, 0x9a00, 0x1ed3,
    0x425a, 0x415a, 0x4669, 0x4620, 0xf000, 0xf808, 0x3800, 0xbf18, 0x2001, 0xb00a, 0xbd10, 0x2000, 0xe7fb, 0xbf00,
];

/// And as GCC emits it for a source that passes `size == 3`: `size` is kept in r4 across
/// the call (`mov r4, r2` before it, `subs r3, r4, #3` after it).
const OWN_STALE: &[u16] = &[
    0xb530, 0x1e93, 0xb08b, 0x2b01, 0x4605, 0x4614, 0x9200, 0xd810, 0x3101, 0x4668, 0xf7ff, 0xffd2, 0xb148, 0x1ee3,
    0x425a, 0x415a, 0x4669, 0x4628, 0xf000, 0xf808, 0x3800, 0xbf18, 0x2001, 0xb00b, 0xbd30, 0x2000, 0xe7fb, 0xbf00,
];

#[test]
fn the_local_stored_in_is_read_again() {
    let image = |parse: &[u16]| {
        raw(&[
            ("set_b32", true, SET_B32),
            ("parse", false, parse),
            ("set_xo", false, BX_LR),
        ])
    };
    let r = verify_text(&image(OWN_PARSE), OWN, None);
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
    let r = verify_text(&image(OWN_STALE), OWN, Some("parse"));
    match &func(&r, "parse").status {
        Status::Mismatch(why) => assert!(why.contains("argument 3 of call"), "{why}"),
        other => panic!("{other:?}"),
    }
}

/// The issue's function with one callee, as clang compiles it: see `EARLY_PARSE`.
const EARLY: &str = r#"
typedef struct { unsigned n[10]; } fe;
int set_xo(fe *elem, const fe *x, int odd);

__attribute__((noinline)) static int set_b32(fe *r, const unsigned char *a)
{
    unsigned i;
    for (i = 0; i < 10; i++) {
        r->n[i] = (unsigned)a[3 * i] | ((unsigned)a[3 * i + 1] << 8) | ((unsigned)a[3 * i + 2] << 16);
    }
    return !((r->n[9] == 0x3FFFFFu) & (r->n[0] >= 0x3FFFC2Fu));
}

int parse(fe *elem, const unsigned char *pub, unsigned size)
{
    if (size == 33 && (pub[0] == 2 || pub[0] == 3)) {
        fe x;
        return set_b32(&x, pub + 1) && set_xo(elem, &x, pub[0] == 3);
    }
    return 0;
}
"#;

/// `parse` of `EARLY` as clang 22 emits it at `-Os` for a Cortex-M4, `set_b32` and
/// `set_xo` after it.  It returns early in an IT block, before it sets up its frame, and
/// keeps `pub[0]` in r5 across the call of `set_b32`:
///
/// ```text
/// cmp  r2, #33
/// itt  ne
/// movne r0, #0
/// bxne lr                  return 0, or go on
/// push {r4, r5, r7, lr}
/// sub  sp, #40
/// ldrb r5, [r1, #0]        pub[0]
/// mov  r4, r0
/// and.w r0, r5, #254
/// cmp  r0, #2
/// bne  1f
/// adds r1, #1
/// mov  r0, sp
/// bl   set_b32
/// cbz  r0, 1f
/// subs r0, r5, #3          pub[0] == 3, of the byte read before the call
/// clz  r0, r0
/// lsrs r2, r0, #5
/// mov  r1, sp
/// mov  r0, r4
/// bl   set_xo
/// cmp  r0, #0
/// it   ne
/// movne r0, #1
/// b    2f
/// 1: movs r0, #0
/// 2: add sp, #40
/// pop  {r4, r5, r7, pc}
/// ```
const EARLY_PARSE: &[u16] = &[
    0x2a21, 0xbf1c, 0x2000, 0x4770, 0xb5b0, 0xb08a, 0x780d, 0x4604, 0xf005, 0x00fe, 0x2802, 0xd110, 0x3101, 0x4668,
    0xf000, 0xf810, 0xb158, 0x1ee8, 0xfab0, 0xf080, 0x0942, 0x4669, 0x4620, 0xf000, 0xf82c, 0x2800, 0xbf18, 0x2001,
    0xe000, 0x2000, 0xb00a, 0xbdb0,
];

/// `set_b32` of `EARLY` likewise.
const EARLY_SET_B32: &[u16] = &[
    0xb580, 0x2200, 0xeb02, 0x0342, 0xeb01, 0x0c03, 0xf831, 0xe003, 0xf89c, 0x3002, 0xea4e, 0x4303, 0xf840, 0x3022,
    0x3201, 0x2a0a, 0xd1f0, 0x6801, 0x6a40, 0xf64f, 0x72ff, 0xf2c0, 0x023f, 0x1a80, 0xf64f, 0x422f, 0xf2c0, 0x32ff,
    0xbf18, 0x2001, 0x4291, 0xf04f, 0x0100, 0xbf38, 0x2101, 0x4308, 0xbd80,
];

/// A call the binary makes after a return in an IT block is a call it makes.
///
/// Which callees the source follows from the start is chosen by what the binary's code
/// calls (a callee it never calls is one it has inline).  The walk that finds the calls
/// took `bxne lr` for the end of the code, as if the instruction were not one of an IT
/// block, saw no call at all in clang's `parse`, and had the source follow `set_b32`
/// inline though the binary calls it.  The call is now seen: it is compared as a call,
/// `parse` rests on `set_b32` being its source, and the byte read before the call is kept
/// across it by what the callee's source stores (as on GCC's code).  A `parse` that passes
/// another value than `pub[0] == 3` is still not the source's.
#[test]
fn a_call_after_a_return_in_an_it_block_is_compared_as_a_call() {
    let image = |parse: &[u16]| {
        let mut image = raw(&[
            ("parse", false, parse),
            ("set_b32", true, EARLY_SET_B32),
            ("set_xo", false, BX_LR),
        ]);
        // (As clang's object declares, `Tag_CPU_unaligned_access`: its `set_b32` loads
        // two of the three bytes as a halfword, wherever they are.)
        image.profile.unaligned = true;
        image
    };
    let r = verify_text(&image(EARLY_PARSE), EARLY, None);
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
    let parse = func(&r, "parse");
    assert!(parse.modulo.iter().any(|m| m.0 == "set_b32"), "{}", describe(&r));
    assert!(parse.unconditional, "{}", describe(&r));
    assert!(parse.assumes.is_empty(), "{:?}", parse.assumes);
    // `subs r0, r5, #2`: `pub[0] == 2` is passed.
    let mut wrong = EARLY_PARSE.to_vec();
    assert_eq!(wrong[17], 0x1ee8);
    wrong[17] = 0x1ea8;
    let r = verify_text(&image(&wrong), EARLY, Some("parse"));
    match &func(&r, "parse").status {
        Status::Mismatch(why) => assert!(why.contains("argument 3 of call"), "{why}"),
        other => panic!("{other:?}"),
    }
    // And one that returns before the call where the source goes on (`cmp r2, #32`).
    let mut wrong = EARLY_PARSE.to_vec();
    assert_eq!(wrong[0], 0x2a21);
    wrong[0] = 0x2a20;
    let r = verify_text(&image(&wrong), EARLY, Some("parse"));
    assert!(
        matches!(func(&r, "parse").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

// ----- compiled ----------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Config {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const CONFIGS: &[Config] = &[
    Config {
        name: "gcc-m4-Os",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m4", "-Os"],
    },
    Config {
        name: "gcc-m4-O2",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m4", "-O2"],
    },
    Config {
        name: "gcc-m0plus-Os",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m0plus", "-Os"],
    },
    Config {
        name: "clang-m4-Os",
        cc: "clang",
        flags: &["--target=armv7em-none-eabi", "-mcpu=cortex-m4", "-mthumb", "-Os"],
    },
    Config {
        name: "clang-m0plus-O2",
        cc: "clang",
        flags: &["--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-mthumb", "-O2"],
    },
];

/// The callers of the corpus, all expected proved, with the callees they call.
const CALLERS: &[&str] = &[
    "parse",
    "parse_limit",
    "parse_flags",
    "parse_both",
    "parse_deep",
    "parse_counting",
    "parse_noting",
    "parse_sink",
    "parse_out",
    "parse_buf",
    "parse_published",
    "parse_stored",
    "parse_own",
    "parse_returned",
    "parse_shared",
    "parse_two",
    "parse_copy",
];

/// `(n, function)`: building with `-DMUTANT=n` makes `function` keep a value across its
/// call that the call may have changed (or, 12 and 14, give the callee other contents to
/// read than the source's has at the call).
const MUTANTS: &[(u32, &str)] = &[
    (1, "parse_both"),
    (2, "parse_deep"),
    (3, "parse_counting"),
    (4, "parse_noting"),
    (5, "parse_sink"),
    (6, "parse_out"),
    (7, "parse_buf"),
    (8, "parse_published"),
    (9, "parse_stored"),
    (10, "parse_own"),
    (11, "parse_returned"),
    (12, "parse_shared"),
    (13, "parse_two"),
    (14, "parse_copy"),
];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/callee_writes/callee_writes.c")
}

impl Config {
    fn compile(&self, mutant: u32) -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("callee_writes");
        std::fs::create_dir_all(&dir).unwrap();
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let obj = dir.join(format!("{}-{mutant}-{}-{n}.o", self.name, std::process::id()));
        toolchain::compile_or_skip(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-ffreestanding", "-c"])
                .arg(format!("-DMUTANT={mutant}"))
                .arg(src())
                .arg("-o")
                .arg(&obj),
            self.name,
        )?;
        Some(obj)
    }
}

fn check(obj: &Path, only: Option<&str>) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let prog = cverif::c::parse_files(&[src()], &cverif::c::Options::for_image(&image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 1;
    opts.only = only.map(|n| vec![n.to_string()]).unwrap_or_default();
    let mut r = verify(&prog, &image, &opts);
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    r.funcs.retain(|f| f.library.is_none());
    let _ = std::fs::remove_file(obj);
    r
}

/// Run `job` for every item on a few threads with deep stacks, collecting the complaints.
fn for_each<I: Send + Sync>(items: &[I], job: impl Fn(&I) -> Vec<String> + Sync) {
    let next = Mutex::new(0usize);
    let complaints = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(4);
    std::thread::scope(|s| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(32 << 20)
                .spawn_scoped(s, || {
                    loop {
                        let i = {
                            let mut n = next.lock().unwrap();
                            *n += 1;
                            *n - 1
                        };
                        let Some(item) = items.get(i) else { break };
                        let found = job(item);
                        complaints.lock().unwrap().extend(found);
                    }
                })
                .unwrap();
        }
    });
    let complaints = complaints.into_inner().unwrap();
    assert!(complaints.is_empty(), "\n{}", complaints.join("\n"));
}

/// Every function of the corpus is proved, whichever way its compiler read the byte.
#[test]
fn the_corpus_is_proved() {
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile(0) else { return Vec::new() };
        let r = check(&obj, None);
        let mut bad = Vec::new();
        for name in CALLERS {
            if !r.funcs.iter().any(|f| f.name == *name) {
                bad.push(format!("{}: {name} not verified", c.name));
            }
        }
        for f in &r.funcs {
            if f.status != Status::Proved {
                bad.push(format!(
                    "{}: {} is {} {}",
                    c.name,
                    f.name,
                    f.status.label(),
                    f.status.detail()
                ));
            }
        }
        bad
    });
}

/// No mutant is proved: each keeps, across a call, a value that the call may have
/// changed (the callee stores there, or the call is given something else than a local
/// that nothing else can reach), or makes the call with memory the callee reads in another
/// state than the source's.
#[test]
fn mutants_are_not_proved() {
    let items: Vec<(Config, u32, &str)> = (CONFIGS.iter())
        .flat_map(|&c| MUTANTS.iter().map(move |&(n, f)| (c, n, f)))
        .collect();
    for_each(&items, |&(c, n, name)| {
        let Some(obj) = c.compile(n) else { return Vec::new() };
        let r = check(&obj, Some(name));
        match &func(&r, name).status {
            Status::Proved => vec![format!("mutant {n} ({name}) {}: PROVED", c.name)],
            _ => Vec::new(),
        }
    });
}
