//! A read and a side effect that C does not sequence (issue #269).
//!
//! In `code[prog->bytelen++] = *re` (the `EMIT(PC++, *re)` of MicroPython's re1.5) the store
//! to `prog->bytelen` and the read of `*re` are unsequenced (C11 6.5p2-3, 6.5.16p3; the store
//! of `++` is sequenced after the value it yields only, 6.5.2.4p2).  Where `re` points into
//! `prog->bytelen` the byte read is the old one or the new one, as the compiler ordered the
//! two: GCC 16 stores first, clang reads first.  The source was run reading first only, and
//! GCC's code was a `MISMATCH` on such an input.  Either order is the source's, for every
//! operator whose operands C leaves unsequenced: the two sides of an assignment, where the
//! object of a compound assignment is and its right side, the operands of an operator, the
//! pointer and the count of a subscript, the arguments of a call.
//!
//! Whether that input has undefined behaviour is not decided here (a `char` read of a byte
//! of the `int` being stored is arguably not an access to "the same scalar object"): nothing
//! is assumed of it, the binary must do there what one of the two orders does.  So:
//!
//! * the compilers' code, and code that makes the two in either order, are proved (in a
//!   loop shaped like the issue's function, it is at least no difference);
//! * code that does neither, on every input or only where `re` points into `prog->bytelen`,
//!   differs;
//! * what C sequences stays sequenced: the comma operator, `&&`, `||`, `?:`, the arguments
//!   of a call before the body of the callee, two statements, and a read that the value
//!   stored is computed from.  Code that makes the two the other way round differs;
//! * with a comma operator in an operand, the other operand may come between its two parts
//!   (GCC's order), and the two parts keep their order.
//!
//! The tests on the image's bytes run everywhere; those that compile the corpus need the
//! cross compilers and are skipped without them.  None depends on the order a compiler
//! chooses: the corpus has each order written out in statements (`fixed.c`).

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const GCC: (&str, &[&str]) = ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m4"]);
const CLANG: (&str, &[&str]) = (
    "clang",
    &[
        "--target=armv7em-none-eabi",
        "-mcpu=cortex-m4",
        "-mthumb",
        "-mfloat-abi=soft",
    ],
);

/// The functions of `unseq.c` and `fixed.c`, and of `seq.c` and `other.c`.
const UNSEQUENCED: usize = 9;
const SEQUENCED: usize = 9;

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/unsequenced")
        .join(name)
}

/// The object `cc` makes of the corpus file `name` with `flags`, or None without the compiler.
fn build((cc, target): (&str, &[&str]), flags: &[&str], name: &str) -> Option<Image> {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("unsequenced");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!(
        "{}-{}.o",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    let mut cmd = Command::new(cc);
    cmd.args(target).args(flags).args(["-w", "-c"]);
    cmd.arg(corpus(name)).arg("-o").arg(&obj);
    toolchain::compile_or_skip(&mut cmd, "unsequenced reads and side effects (issue #269)")?;
    let image = Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    Some(image)
}

/// `image` against the corpus file `name` read with the macros `defines`.
fn check(image: &Image, name: &str, defines: &[&str]) -> Report {
    let defines: Vec<(&str, &str)> = defines.iter().map(|d| (*d, "1")).collect();
    check_defined(image, name, &defines)
}

/// `check` with a value for each macro.
fn check_defined(image: &Image, name: &str, defines: &[(&str, &str)]) -> Report {
    let mut copts = cverif::c::Options::for_image(image);
    for (d, v) in defines {
        copts.defines.push(((*d).into(), (*v).into()));
    }
    let prog = cverif::c::parse_files(&[corpus(name)], &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 2;
    verify(&prog, image, &opts)
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {:?} {}: {}\n", f.status, f.name, f.status.detail()))
        .collect()
}

fn all_proved(r: &Report, funcs: usize, what: &str) {
    assert_eq!(r.funcs.len(), funcs, "{what}\n{}", describe(r));
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(r));
    }
}

/// The value the counterexample of a difference gives register `reg`.
fn register(message: &str, reg: &str) -> Option<u32> {
    let at = message.find(&format!(" {reg}=0x"))? + reg.len() + 4;
    let digits: String = message[at..].chars().take_while(char::is_ascii_hexdigit).collect();
    u32::from_str_radix(&digits, 16).ok()
}

/// Every function differs.  With `inside`, on an input where `re` (the first argument)
/// points into `prog->bytelen` (the first member of what the second points to): the only
/// inputs on which the binary is not the source in either order.
fn all_differ(r: &Report, funcs: usize, inside: &dyn Fn(&str) -> bool, what: &str) {
    assert_eq!(r.funcs.len(), funcs, "{what}\n{}", describe(r));
    for f in &r.funcs {
        let Status::Mismatch(m) = &f.status else {
            panic!("{what}: {} should differ\n{}", f.name, describe(r));
        };
        if inside(&f.name) {
            let (re, prog) = (register(m, "r0"), register(m, "r1"));
            assert!(
                matches!((re, prog), (Some(re), Some(prog)) if re.wrapping_sub(prog) < 4),
                "{what}: {} differs on an input where `re` is not in `prog->bytelen`: {m}",
                f.name
            );
        }
    }
}

const LEVELS: [&str; 3] = ["-O0", "-Os", "-O2"];

/// What the compilers make of the unsequenced expressions, whichever order each chose, and
/// of the sequenced ones.
#[test]
fn the_compilers_code_is_proved() {
    for cc in [GCC, CLANG] {
        for level in LEVELS {
            let what = format!("{} {level}", cc.0);
            let Some(image) = build(cc, &[level], "unseq.c") else {
                continue;
            };
            all_proved(&check(&image, "unseq.c", &[]), UNSEQUENCED, &what);
            let Some(image) = build(cc, &[level], "seq.c") else {
                continue;
            };
            all_proved(&check(&image, "seq.c", &[]), SEQUENCED, &what);
        }
    }
}

/// Code that reads `*re` before it stores `prog->bytelen` and code that stores first are both
/// what the unsequenced source may do.  They are not each other: with the order written
/// out in statements, each differs from the other where `re` points into `prog->bytelen`.
#[test]
fn either_order_is_the_source() {
    for cc in [GCC, CLANG] {
        for level in ["-Os", "-O2"] {
            let what = format!("{} {level}", cc.0);
            let Some(read_first) = build(cc, &[level, "-DREAD_FIRST"], "fixed.c") else {
                continue;
            };
            let Some(store_first) = build(cc, &[level], "fixed.c") else {
                continue;
            };
            all_proved(
                &check(&read_first, "unseq.c", &[]),
                UNSEQUENCED,
                &format!("{what}, read first"),
            );
            all_proved(
                &check(&store_first, "unseq.c", &[]),
                UNSEQUENCED,
                &format!("{what}, store first"),
            );
            // (Each is its own source ...)
            all_proved(
                &check(&read_first, "fixed.c", &["READ_FIRST"]),
                UNSEQUENCED,
                &format!("{what}, read first, its own source"),
            );
            all_proved(
                &check(&store_first, "fixed.c", &[]),
                UNSEQUENCED,
                &format!("{what}, store first, its own source"),
            );
            // (... and not the other's: the statements are sequenced.  `call_plus` reads
            // after the call in one and before it in the other, which differs wherever
            // the callee stores to `*re`.)
            let inside = |name: &str| name != "call_plus";
            all_differ(
                &check(&read_first, "fixed.c", &[]),
                UNSEQUENCED,
                &inside,
                &format!("{what}, read first, against the source that stores first"),
            );
            all_differ(
                &check(&store_first, "fixed.c", &["READ_FIRST"]),
                UNSEQUENCED,
                &inside,
                &format!("{what}, store first, against the source that reads first"),
            );
        }
    }
}

/// Code that is neither order differs: one that adds to the byte read on every input, and
/// one that does so only where `re` points into `prog->bytelen` (the source in either order
/// everywhere else).
#[test]
fn a_binary_that_is_neither_order_differs() {
    for cc in [GCC, CLANG] {
        for order in [&["-Os", "-DREAD_FIRST"][..], &["-Os"][..]] {
            let what = format!("{} {order:?}", cc.0);
            let mut everywhere = order.to_vec();
            everywhere.push("-DTWIST=1");
            let Some(image) = build(cc, &everywhere, "fixed.c") else {
                continue;
            };
            all_differ(
                &check(&image, "unseq.c", &[]),
                UNSEQUENCED,
                &|_| false,
                &format!("{what}, another byte on every input"),
            );
            let mut there = order.to_vec();
            there.push("-DTWIST=2");
            let Some(image) = build(cc, &there, "fixed.c") else {
                continue;
            };
            // (The difference reported is one of the last order tried.  Of `call_plus` that
            // may be the read made before the call, which differs from the binary's read
            // after it wherever the callee stores to `*re`.)
            all_differ(
                &check(&image, "unseq.c", &[]),
                UNSEQUENCED,
                &|name| name != "call_plus",
                &format!("{what}, another byte where `re` points into `prog->bytelen`"),
            );
        }
    }
}

/// The comma operator, `&&`, `||`, `?:`, a call's arguments and the callee's body, two
/// statements, a read the stored value is computed from: code that makes the read and the
/// store the other way round differs, on an input where `re` points into `prog->bytelen`.
#[test]
fn what_c_sequences_stays_sequenced() {
    for cc in [GCC, CLANG] {
        for level in ["-Os", "-O2"] {
            let what = format!("{} {level}", cc.0);
            let Some(image) = build(cc, &[level], "other.c") else {
                continue;
            };
            all_differ(&check(&image, "seq.c", &[]), SEQUENCED, &|_| true, &what);
        }
    }
}

/// A comma operator in an operand of a binary operator (`comma.c`): what comes before the
/// comma may be evaluated before the other operand and the rest after it, which is what GCC
/// does, or the two operands one after the other.  The compilers' code and each of the three
/// orders written out are the source; each written out differs from the two others.  The
/// order that makes the comma's second store before its first is none of them.
#[test]
fn a_comma_in_an_operand_keeps_its_order() {
    const FUNCS: usize = 4;
    for cc in [GCC, CLANG] {
        for level in LEVELS {
            let Some(image) = build(cc, &[level], "comma.c") else {
                continue;
            };
            all_proved(&check(&image, "comma.c", &[]), FUNCS, &format!("{} {level}", cc.0));
        }
        let orders = ["-DORDER=1", "-DORDER=2", "-DORDER=3"];
        for (i, order) in orders.iter().enumerate() {
            let what = format!("{} {order}", cc.0);
            let Some(image) = build(cc, &["-Os", order], "comma.c") else {
                continue;
            };
            all_proved(&check(&image, "comma.c", &[]), FUNCS, &what);
            for (j, other) in orders.iter().enumerate() {
                let r = check_defined(&image, "comma.c", &[("ORDER", &(j + 1).to_string())]);
                let plus = r.funcs.iter().find(|f| f.name == "plus").expect("plus");
                let what = format!("{what} against the source with {other}\n{}", describe(&r));
                if i == j {
                    assert_eq!(plus.status, Status::Proved, "{what}");
                } else {
                    assert!(matches!(plus.status, Status::Mismatch(_)), "{what}");
                }
            }
        }
        let Some(image) = build(cc, &["-Os", "-DORDER=4"], "comma.c") else {
            continue;
        };
        let r = check(&image, "comma.c", &[]);
        assert_eq!(r.funcs.len(), FUNCS, "{}\n{}", cc.0, describe(&r));
        for f in &r.funcs {
            let what = format!("{}, the second store first: {}\n{}", cc.0, f.name, describe(&r));
            if f.name == "plus" {
                assert!(matches!(f.status, Status::Mismatch(_)), "{what}");
            } else {
                assert_eq!(f.status, Status::Proved, "{what}");
            }
        }
    }
}

/// The expression in a loop, as the issue has it (`loop.c`): no compiler's code is a
/// difference (GCC's, which stores first, was; a loop that is not proved is not decided,
/// never different), and code that emits another byte is one.
#[test]
fn the_loop_of_the_issue_is_no_difference() {
    for cc in [GCC, CLANG] {
        let Some(image) = build(cc, &["-Os"], "loop.c") else {
            continue;
        };
        let r = check(&image, "loop.c", &[]);
        assert_eq!(r.funcs.len(), 1, "{}\n{}", cc.0, describe(&r));
        assert!(!r.has_mismatch(), "{}\n{}", cc.0, describe(&r));
        let Some(image) = build(cc, &["-Os", "-DWRONG"], "loop.c") else {
            continue;
        };
        let r = check(&image, "loop.c", &[]);
        assert!(
            matches!(r.funcs[0].status, Status::Mismatch(_)),
            "{}, another byte emitted\n{}",
            cc.0,
            describe(&r)
        );
    }
}

/// A raw image of `emit` alone, built for a Cortex-M4, from the halfwords of its code.
fn raw(code: &[u16]) -> Image {
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let symbols = format!("00010000 {:08x} T emit\n", bytes.len());
    let mut image = Image::from_raw(&bytes, 0x10000, &symbols).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    image
}

/// `emit` of `unseq.c`.
const EMIT: &str = "
struct ByteProg { int bytelen; int len; int sub; char insts[0]; };

#define PC (prog->bytelen)
#define EMIT(at, byte) (code ? (code[at] = byte) : (at))

enum { Char = 1 };

void emit(const char *re, struct ByteProg *prog, int sizecode)
{
    char *code = sizecode ? 0 : prog->insts;
    EMIT(PC++, Char);
    EMIT(PC++, *re);
}
";

fn check_emit(image: &Image) -> Status {
    let mut opts = Options::default();
    opts.only = vec!["emit".into()];
    opts.jobs = 2;
    let prog = cverif::c::parse_text("emit.c", EMIT, &cverif::c::Options::for_image(image)).expect("parse C");
    let r = verify(&prog, image, &opts);
    assert_eq!(r.funcs.len(), 1, "{}", describe(&r));
    r.funcs.into_iter().next().unwrap().status
}

/// `emit` as GCC 16 emits it at `-Os`, which stores `prog->bytelen` before it reads `*re`:
///
/// ```text
/// push {r4, lr}
/// ldr  r3, [r1]            prog->bytelen
/// cbnz r2, 1f              sizecode: no code
/// mov  r2, r1
/// adds r4, r3, #1
/// str  r4, [r2], #12       prog->bytelen++, code = prog->insts
/// movs r4, #1
/// strb r4, [r2, r3]        code[..] = Char
/// ldr  r3, [r1]
/// adds r4, r3, r4
/// str  r4, [r1]            prog->bytelen++
/// ldrb r1, [r0]            *re, read after the store
/// strb r1, [r2, r3]        code[..] = *re
/// pop  {r4, pc}
/// 1: adds r3, #2
/// str  r3, [r1]
/// b    the pop
/// ```
const STORE_FIRST: [u16; 18] = [
    0xb510, 0x680b, 0xb95a, 0x460a, 0x1c5c, 0xf842, 0x4b0c, 0x2401, 0x54d4, 0x680b, 0x191c, 0x600c, 0x7801, 0x54d1,
    0xbd10, 0x3302, 0x600b, 0xe7fb,
];

/// `emit` as clang 22 emits it at `-Os`, which reads `*re` before it stores:
///
/// ```text
/// cbz  r2, 1f
/// ldr  r0, [r1]
/// adds r0, #2
/// str  r0, [r1]
/// bx   lr
/// 1: ldr r2, [r1]
/// add.w ip, r1, #12        code = prog->insts
/// adds r3, r2, #1
/// str  r3, [r1]            prog->bytelen++
/// movs r3, #1
/// strb.w r3, [ip, r2]      code[..] = Char
/// ldr  r2, [r1]
/// ldrb r0, [r0]            *re, read before the store
/// adds r3, r2, #1
/// str  r3, [r1]            prog->bytelen++
/// strb.w r0, [ip, r2]      code[..] = *re
/// bx   lr
/// ```
const READ_FIRST: [u16; 20] = [
    0xb11a, 0x6808, 0x3002, 0x6008, 0x4770, 0x680a, 0xf101, 0x0c0c, 0x1c53, 0x600b, 0x2301, 0xf80c, 0x3002, 0x680a,
    0x7800, 0x1c53, 0x600b, 0xf80c, 0x0002, 0x4770,
];

/// The issue's function against both compilers' code, without a compiler: the image the
/// issue reports (the store first) was a `MISMATCH` for `re` inside `prog->bytelen`.
#[test]
fn both_compilers_emit_is_proved() {
    assert_eq!(check_emit(&raw(&STORE_FIRST)), Status::Proved, "the store first (GCC)");
    assert_eq!(check_emit(&raw(&READ_FIRST)), Status::Proved, "the read first (clang)");
}

/// The same code changed in one thing differs: `*re` read before the statement before
/// (which C sequences: the byte is then older than either order's), another byte read, the
/// second store to `prog->bytelen` left out.
#[test]
fn emit_changed_differs() {
    // `ldrb r0, [r0]` moved up to where the path with code begins.
    let mut early = READ_FIRST.to_vec();
    let read = early.remove(14);
    assert_eq!(read, 0x7800);
    early.insert(5, read);
    assert!(
        matches!(check_emit(&raw(&early)), Status::Mismatch(_)),
        "the read before the statement before"
    );
    for (image, changed, what) in [
        // ldrb r1, [r0, #1]
        (&STORE_FIRST[..], (12, 0x7801, 0x7841), "another byte read"),
        // ldrb r0, [r0, #1]
        (&READ_FIRST[..], (14, 0x7800, 0x7840), "another byte read"),
        // str r4, [r1] -> nop
        (&STORE_FIRST[..], (11, 0x600c, 0xbf00), "the second store left out"),
        // str r3, [r1] -> nop
        (&READ_FIRST[..], (16, 0x600b, 0xbf00), "the second store left out"),
    ] {
        let mut code = image.to_vec();
        let (at, was, now) = changed;
        assert_eq!(code[at], was);
        code[at] = now;
        assert!(matches!(check_emit(&raw(&code)), Status::Mismatch(_)), "{what}");
    }
}

// ----- two stores that are not sequenced ----------------------------------------------------
//
// The store of an assignment is sequenced after the values of its operands, not after the
// stores they make as side effects (C11 6.5.16p3, 6.5.2.4p2).  Two such stores to the same
// scalar object are undefined (6.5p2), and that much is assumed.  Two that only share bytes
// were taken not to overlap at all, so code that stored something else where they do was
// proved.  They are now made in either order, and in no other way.

/// A raw image of the function `name` alone, built for a Cortex-M4, from the halfwords of
/// its code.
fn raw_fn(name: &str, code: &[u16]) -> Image {
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let symbols = format!("00010000 {:08x} T {name}\n", bytes.len());
    let mut image = Image::from_raw(&bytes, 0x10000, &symbols).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    image
}

const STORES: &str = "
union u { int i; char c; short s; };
struct st { char *dst; const char *src; int n; int m; unsigned char buf[16]; unsigned short w[8]; };

/* A byte of the int incremented, half of the long long, a member of the union, half of the
   int: two stores that share bytes where the pointers say so. */
void f1(char *cp, int *ip) { *cp = (*ip)++; }
void f2(int *ip, long long *lp) { *ip = (*lp)++; }
void f3(union u *u) { u->c = u->i++; }
void f4(short *sp, int *ip) { *sp = (*ip)++; }
/* The same scalar object where the pointers are equal. */
void f5(int *p, int *q) { *p = (*q)++; }

/* What is sequenced before the store: what a comma operator ends, and a side effect that
   a value of the assignment may have been read from (the value returned shows which byte
   was read). */
void comma(char *cp, int *ip, int *jp) { *cp = ((*ip)++, *jp); }
int seen(char *cp, int *ip, char *jp) { return *cp = (*ip)++ + *jp; }
int compound(char *cp, int *ip) { return *cp += (*ip)++; }

/* Two statements whose stores to `s->n` a compiler makes as one. */
void twice(struct st *s, int v) { s->w[s->n++] = v; s->w[s->n++] = v >> 16; }
";

use cverif::c::exec::Aliasing;

/// `name` of `STORES` against `code`, the source held to the aliasing rules `aliasing`.
fn check_stores(name: &str, code: &[u16], aliasing: Aliasing) -> Status {
    let image = raw_fn(name, code);
    let mut opts = Options::default();
    opts.only = vec![name.into()];
    opts.jobs = 2;
    opts.aliasing = aliasing;
    let prog = cverif::c::parse_text("stores.c", STORES, &cverif::c::Options::for_image(&image)).expect("parse C");
    let r = verify(&prog, &image, &opts);
    assert_eq!(r.funcs.len(), 1, "{name}\n{}", describe(&r));
    r.funcs.into_iter().next().unwrap().status
}

/// A function's name and its code in three versions (see `TWO_STORES`).
type Orders = (&'static str, &'static [u16], &'static [u16], &'static [u16]);

/// Each function of `STORES` with two stores that may share bytes: (name, the side effect
/// stored first, the assignment's store first, neither).  The first is what GCC 16 emits at
/// `-Os`; the two others are the function written out in statements, the last one storing
/// 0x55 where the two pointers are equal (`f3`: storing 0x55 for the count):
///
/// ```text
/// f1, side effect first        assignment first         neither
/// ldr  r3, [r1]                ldr  r3, [r1]            ldr  r3, [r1]
/// adds r2, r3, #1              strb r3, [r0]            adds r2, r3, #1
/// str  r2, [r1]                adds r3, #1              cmp  r1, r0
/// strb r3, [r0]                str  r3, [r1]            it   eq
/// bx   lr                      bx   lr                  moveq r3, #0x55
///                                                       str  r2, [r1]
///                                                       strb r3, [r0]
///                                                       bx   lr
/// ```
const TWO_STORES: [Orders; 5] = [
    (
        "f1",
        &[0x680b, 0x1c5a, 0x600a, 0x7003, 0x4770],
        &[0x680b, 0x7003, 0x3301, 0x600b, 0x4770],
        &[0x680b, 0x1c5a, 0x4281, 0xbf08, 0x2355, 0x600a, 0x7003, 0x4770],
    ),
    (
        "f2",
        &[
            0xe9d1, 0x3200, 0xb510, 0x1c5c, 0xf142, 0x0200, 0xe9c1, 0x4200, 0x6003, 0xbd10,
        ],
        &[0xe9d1, 0x3200, 0x6003, 0x3301, 0xf142, 0x0200, 0xe9c1, 0x3200, 0x4770],
        &[
            0xe9d1, 0x3200, 0xb510, 0x1c5c, 0xf142, 0x0200, 0x4281, 0xbf08, 0x2355, 0xe9c1, 0x4200, 0x6003, 0xbd10,
        ],
    ),
    (
        "f3",
        &[0x6803, 0x1c5a, 0x6002, 0x7003, 0x4770],
        &[0x6803, 0x3301, 0x6003, 0x4770],
        &[0x6803, 0x2255, 0x6002, 0x7003, 0x4770],
    ),
    (
        "f4",
        &[0x680b, 0x1c5a, 0x600a, 0x8003, 0x4770],
        &[0x680b, 0x8003, 0x3301, 0x600b, 0x4770],
        &[0x680b, 0x1c5a, 0x4281, 0xbf08, 0x2355, 0x600a, 0x8003, 0x4770],
    ),
    (
        "f5",
        &[0x680b, 0x1c5a, 0x600a, 0x6003, 0x4770],
        &[0x680b, 0x6003, 0x3301, 0x600b, 0x4770],
        &[0x680b, 0x1c5a, 0x4281, 0xbf08, 0x2355, 0x600a, 0x6003, 0x4770],
    ),
];

/// Code that makes the two stores in either order is the source, whatever the aliasing
/// rules: the side effect first (what GCC and clang emit) and the assignment's store first
/// (which was a `MISMATCH` for the members of a union, whose places are known).
#[test]
fn two_stores_are_made_in_either_order() {
    for aliasing in [Aliasing::Off, Aliasing::Standard, Aliasing::Compiler] {
        for (name, effect_first, assignment_first, _) in TWO_STORES {
            assert_eq!(
                check_stores(name, effect_first, aliasing),
                Status::Proved,
                "{name}, the side effect first, {aliasing:?}"
            );
            assert_eq!(
                check_stores(name, assignment_first, aliasing),
                Status::Proved,
                "{name}, the assignment's store first, {aliasing:?}"
            );
        }
    }
}

/// Code that stores something else where the two stores share bytes is neither order.  It
/// was proved, on the assumption that the two never overlap.  With the compilers' aliasing
/// rule an `int` and a `long long` or a `short` never meet, which the result then names
/// (where the rule is not known to be the build's, the function is not proved).
#[test]
fn code_that_makes_neither_order_of_two_stores_differs() {
    for (name, _, _, neither) in TWO_STORES {
        if name == "f5" {
            continue;
        }
        let status = check_stores(name, neither, Aliasing::Off);
        assert!(matches!(status, Status::Mismatch(_)), "{name}: {status:?}");
        // (A `char` may be an access to any object, and the members of a union are at
        // known places: no rule keeps those apart.)
        let typed = check_stores(name, neither, Aliasing::Compiler);
        match name {
            "f1" | "f3" => assert!(matches!(typed, Status::Mismatch(_)), "{name}: {typed:?}"),
            _ => assert!(
                matches!(&typed, Status::Inconclusive(why) if why.starts_with("not_sure: ") && why.contains("MISMATCH")),
                "{name}: {typed:?}"
            ),
        }
    }
}

/// A difference that shows where the two stores share no byte is reported there: on such an
/// input the order of the two is nothing a binary can show, so it is a difference in every
/// order.  `f1` with the count incremented by two (`adds r2, r3, #2`) differs on every
/// input, and the one reported has `cp` outside `*ip`.
#[test]
fn a_difference_is_shown_where_the_two_stores_are_apart() {
    let wrong = [0x680b, 0x1c9a, 0x600a, 0x7003, 0x4770];
    for aliasing in [Aliasing::Off, Aliasing::Compiler] {
        let status = check_stores("f1", &wrong, aliasing);
        let Status::Mismatch(why) = &status else {
            panic!("{aliasing:?}: {status:?}");
        };
        let reg = |name: &str| -> u32 {
            let at = why
                .find(name)
                .unwrap_or_else(|| panic!("{aliasing:?}: no {name} in {why}"));
            let hex: String = why[at + name.len()..]
                .chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            u32::from_str_radix(&hex, 16).unwrap()
        };
        let (cp, ip) = (reg("r0=0x"), reg("r1=0x"));
        assert!(cp.wrapping_sub(ip) >= 4, "{aliasing:?}: cp is a byte of *ip in {why}");
    }
}

/// Two side effects on the same scalar object that are not sequenced are undefined (C11
/// 6.5p2): `*p = (*q)++` with `p == q`.  That is what is assumed, and no more: the code that
/// stores 0x55 there is the source, and code that stores it where `q` is the next `int`
/// (two objects) is not.  (`same` of `types.c`, which is `f5`, with the compiler named:
/// where nothing names it `long` is read as `int`, and two lvalues that read `int` are not
/// known to be of one type, see `where_long_is_not_told_from_int_nothing_is_assumed`.)
#[test]
fn one_scalar_object_stored_twice_is_undefined() {
    let (name, neither) = ("same", TWO_STORES[4].3);
    let check_stores = |name: &str, code: &[u16], aliasing| check_in(name, code, aliasing, GCC_16);
    for aliasing in [Aliasing::Off, Aliasing::Compiler] {
        assert_eq!(check_stores(name, neither, aliasing), Status::Proved, "{aliasing:?}");
        // ldr r3, [r1]; add.w ip, r3, #1; adds r2, r0, #4; cmp r1, r2; it eq; moveq r3, #0x55;
        // str.w ip, [r1]; str r3, [r0]; bx lr
        let next = [
            0x680b, 0xf103, 0x0c01, 0x1d02, 0x4291, 0xbf08, 0x2355, 0xf8c1, 0xc000, 0x6003, 0x4770,
        ];
        let status = check_stores(name, &next, aliasing);
        assert!(matches!(status, Status::Mismatch(_)), "{aliasing:?}: {status:?}");
    }
}

/// What C sequences before the store of an assignment stays before it.  A side effect that
/// a comma operator ends (`*cp = ((*ip)++, *jp)`): code that stores `*cp` first differs.
/// A side effect that a value of the assignment was read after (`*cp = (*ip)++ + *jp` and
/// `*cp += (*ip)++`, the byte read after the count is stored, which the value returned
/// shows): code that then stores the count once more after `*cp` is no order of the
/// source's, while the read, the store of `*cp` and the store of the count in that order
/// is one.  Both were proved, the two stores taken apart.
#[test]
fn a_side_effect_sequenced_before_the_store_stays_before_it() {
    // ldr r3, [r1]; adds r3, #1; str r3, [r1]; ldr r3, [r2]; strb r3, [r0]; bx lr
    let comma = [0x680b, 0x3301, 0x600b, 0x6813, 0x7003, 0x4770];
    // ldr r3, [r1]; cmp r1, r2; add.w r3, r3, #1; ite ne; ldrne r2, [r2]; moveq r2, r3;
    // strb r2, [r0]; str r3, [r1]; bx lr
    let comma_store_first = [
        0x680b, 0x4291, 0xf103, 0x0301, 0xbf14, 0x6812, 0x461a, 0x7002, 0x600b, 0x4770,
    ];
    // push {r4, lr}; ldr r3, [r1]; adds r4, r3, #1; str r4, [r1]; ldrb r2, [r2]; add r3, r2;
    // strb r3, [r0]; uxtb r0, r3; pop {r4, pc}
    let seen = [0xb510, 0x680b, 0x1c5c, 0x600c, 0x7812, 0x4413, 0x7003, 0xb2d8, 0xbd10];
    // push {r4, lr}; ldrb r3, [r2]; ldr r4, [r1]; add r3, r4; strb r3, [r0]; adds r4, #1;
    // str r4, [r1]; uxtb r0, r3; pop {r4, pc}
    let seen_read_first = [0xb510, 0x7813, 0x680c, 0x4423, 0x7003, 0x3401, 0x600c, 0xb2d8, 0xbd10];
    // `seen` with `str r4, [r1]` once more after `strb r3, [r0]`.
    let seen_stored_again = [
        0xb510, 0x680b, 0x1c5c, 0x600c, 0x7812, 0x4413, 0x7003, 0x600c, 0xb2d8, 0xbd10,
    ];
    // ldr r3, [r1]; adds r2, r3, #1; str r2, [r1]; ldrb r2, [r0]; add r3, r2; strb r3, [r0];
    // uxtb r0, r3; bx lr
    let compound = [0x680b, 0x1c5a, 0x600a, 0x7802, 0x4413, 0x7003, 0xb2d8, 0x4770];
    // ldr r2, [r1]; ldrb r3, [r0]; add r3, r2; adds r2, #1; strb r3, [r0]; str r2, [r1];
    // uxtb r0, r3; bx lr
    let compound_read_first = [0x680a, 0x7803, 0x4413, 0x3201, 0x7003, 0x600a, 0xb2d8, 0x4770];
    // push {r4, lr}; ldr r3, [r1]; adds r2, r3, #1; str r2, [r1]; ldrb r4, [r0]; add r3, r4;
    // strb r3, [r0]; str r2, [r1]; uxtb r0, r3; pop {r4, pc}
    let compound_stored_again = [
        0xb510, 0x680b, 0x1c5a, 0x600a, 0x7804, 0x4423, 0x7003, 0x600a, 0xb2d8, 0xbd10,
    ];
    for aliasing in [Aliasing::Off, Aliasing::Compiler] {
        for (name, code, what) in [
            ("comma", &comma[..], "the comma's side effect first"),
            ("seen", &seen[..], "the count stored, the byte read, the store"),
            (
                "seen",
                &seen_read_first[..],
                "the byte read, the store, the count stored",
            ),
            ("compound", &compound[..], "the count stored, the byte read, the store"),
            (
                "compound",
                &compound_read_first[..],
                "the byte read, the store, the count stored",
            ),
        ] {
            assert_eq!(
                check_stores(name, code, aliasing),
                Status::Proved,
                "{name}, {what}, {aliasing:?}"
            );
        }
        for (name, code, what) in [
            (
                "comma",
                &comma_store_first[..],
                "the store before the comma's side effect",
            ),
            (
                "seen",
                &seen_stored_again[..],
                "the count stored once more after the store",
            ),
            (
                "compound",
                &compound_stored_again[..],
                "the count stored once more after the store",
            ),
        ] {
            let status = check_stores(name, code, aliasing);
            assert!(
                matches!(status, Status::Mismatch(_)),
                "{name}, {what}, {aliasing:?}: {status:?}"
            );
        }
    }
}

/// Two statements that each store an element and the count (`s->w[s->n++] = v`), as GCC 16
/// emits them at `-O1`: it stores the count once, after the first element and before the
/// second, which is the first statement with its assignment's store first and the second
/// with the count first.  Proved under each aliasing rule, also where the rule is not known
/// to be the build's and the function is read once more without it.  A store moved to
/// another element differs.
///
/// ```text
/// ldr  r3, [r0, #8]            s->n
/// add.w r2, r0, r3, lsl #1
/// strh r1, [r2, #32]           s->w[n] = v
/// adds r3, #2
/// str  r3, [r0, #8]            s->n = n + 2
/// asrs r1, r1, #16
/// strh r1, [r2, #34]           s->w[n + 1] = v >> 16
/// bx   lr
/// ```
#[test]
fn two_statements_whose_counts_are_stored_once() {
    let code = [0x6883, 0xeb00, 0x0243, 0x8411, 0x3302, 0x6083, 0x1409, 0x8451, 0x4770];
    for aliasing in [Aliasing::Off, Aliasing::Standard, Aliasing::Compiler] {
        assert_eq!(check_stores("twice", &code, aliasing), Status::Proved, "{aliasing:?}");
        // strh r1, [r2, #34] -> strh r1, [r2, #36]
        let mut moved = code;
        assert_eq!(moved[7], 0x8451);
        moved[7] = 0x8491;
        let status = check_stores("twice", &moved, aliasing);
        assert!(matches!(status, Status::Mismatch(_)), "{aliasing:?}: {status:?}");
    }
}

// ----- which two lvalues are one scalar object ----------------------------------------------
//
// C11 6.5p2 is about "the same scalar object".  6.5p7 names the lvalue types through which
// the stored value of one object may be accessed: its own type, a qualified version of it,
// the signed or unsigned type that corresponds to it, a character type.  Two lvalues of one
// size at one address whose types are the same but for qualifiers, or the signed and
// unsigned versions of one integer type, are therefore lvalues for one object, and two
// stores to it that are not sequenced are undefined whatever the unit was built with.
//
// Of two other scalar types of one size (an `int` and a `long`, an integer and a pointer)
// the standard has no defined execution in which an lvalue of one accesses an object of the
// other, and a unit built with `-fno-strict-aliasing` defines one: as an access to the same
// bytes, with nothing that says the two lvalues are then one scalar object (GCC's manual
// speaks of "an object of one type" at "the same address as an object of a different type").
// They were taken to be one object, and code that stored something else where the two
// pointers are equal was proved.  Nothing is assumed of them now: the two stores are made
// in either order.

/// The compiler a raw image is said to be built by, which has `long` a type of its own.
const GCC_16: Option<&str> = Some("gcc-16.2.1");

/// The function `name` of the corpus file `types.c` against `code`, held to the aliasing
/// rules `aliasing`, the image built by `compiler` (`--compiler`) or by none that is known.
/// (A file, not a text: `long` is a type of its own only in a program read from its units,
/// each with its compiler.)
fn check_in(name: &str, code: &[u16], aliasing: Aliasing, compiler: Option<&str>) -> Status {
    check_file("types.c", name, code, aliasing, compiler)
}

/// The same for the function `name` of the corpus file `file`.
fn check_file(file: &str, name: &str, code: &[u16], aliasing: Aliasing, compiler: Option<&str>) -> Status {
    explain_file(file, name, code, aliasing, compiler).0
}

/// The same, with what `--explain` prints of the function where it has an explanation.
fn explain_file(
    file: &str,
    name: &str,
    code: &[u16],
    aliasing: Aliasing,
    compiler: Option<&str>,
) -> (Status, Option<String>) {
    let image = raw_fn(name, code);
    let mut opts = Options::default();
    opts.only = vec![name.into()];
    opts.jobs = 2;
    opts.aliasing = aliasing;
    let mut copts = cverif::c::Options::for_image(&image);
    if let Some(c) = compiler {
        copts.compiler = Some(cverif::c::target::Compiler::parse(c).expect("the compiler's name"));
    }
    let prog = cverif::c::parse_files(&[corpus(file)], &copts).expect("parse C");
    let r = verify(&prog, &image, &opts);
    assert_eq!(r.funcs.len(), 1, "{name}\n{}", describe(&r));
    let names = cverif::explain::Names::new(&image, Some(&prog));
    let style = cverif::explain::Style::default();
    let explained = (r.funcs[0].detail.as_ref()).and_then(|d| d.explanation.as_ref());
    let text = explained.map(|e| e.text(&names, style));
    (r.funcs.into_iter().next().unwrap().status, text)
}

/// `*p = (*q)++` for two objects of four bytes, and of one: (the side effect first, the
/// assignment's store first, neither: 0x55 stored where the pointers are equal).  The
/// first six are `f5` of `TWO_STORES` and the same with `ldrb` and `strb`.
const WORDS: [&[u16]; 3] = [
    &[0x680b, 0x1c5a, 0x600a, 0x6003, 0x4770],
    &[0x680b, 0x6003, 0x3301, 0x600b, 0x4770],
    &[0x680b, 0x1c5a, 0x4281, 0xbf08, 0x2355, 0x600a, 0x6003, 0x4770],
];
const BYTES: [&[u16]; 3] = [
    &[0x780b, 0x1c5a, 0x700a, 0x7003, 0x4770],
    &[0x780b, 0x7003, 0x3301, 0x700b, 0x4770],
    &[0x780b, 0x1c5a, 0x4281, 0xbf08, 0x2355, 0x700a, 0x7003, 0x4770],
];

/// An `unsigned` lvalue and an `int` one, a `signed char` and an `unsigned char`, an `int`
/// and a `may_alias` version of it: one object where the pointers are equal, under every
/// rule, so the code that stores 0x55 there is the source (as for two lvalues of one type).
#[test]
fn the_signed_and_unsigned_types_are_one_object() {
    for aliasing in [Aliasing::Off, Aliasing::Standard, Aliasing::Compiler] {
        for (name, codes) in [("sign", WORDS), ("chars", BYTES), ("alias", WORDS)] {
            for (code, what) in codes
                .iter()
                .zip(["the side effect first", "the store first", "neither"])
            {
                assert_eq!(
                    check_in(name, code, aliasing, GCC_16),
                    Status::Proved,
                    "{name}, {what}, {aliasing:?}"
                );
            }
        }
    }
}

/// Where nothing names the compiler, `long` is read as `int` (which asks less of the
/// aliasing rules), and two lvalues that read `int` may be an `int` and a `long`: nothing is
/// assumed of them, and the code that stores 0x55 where the pointers are equal differs.
/// The character types are told from every other type, and stay one object.
#[test]
fn where_long_is_not_told_from_int_nothing_is_assumed() {
    for name in ["sign", "wide"] {
        for (code, what) in WORDS[..2].iter().zip(["the side effect first", "the store first"]) {
            assert_eq!(
                check_in(name, code, Aliasing::Off, None),
                Status::Proved,
                "{name}, {what}"
            );
        }
        let status = check_in(name, WORDS[2], Aliasing::Off, None);
        assert!(matches!(status, Status::Mismatch(_)), "{name}: {status:?}");
    }
    assert_eq!(check_in("chars", BYTES[2], Aliasing::Off, None), Status::Proved);
}

/// An `int` and a `long`, an `int` and a pointer: in a unit built with
/// `-fno-strict-aliasing` the two may be the same bytes, and the code that stores 0x55
/// there is neither order of the source's.  It was proved.  Either order still is, and
/// under the compilers' rule the two never meet, which the result then rests on.
#[test]
fn two_scalar_types_of_one_size_are_not_taken_for_one_object() {
    for name in ["wide", "ptr"] {
        for aliasing in [Aliasing::Off, Aliasing::Standard, Aliasing::Compiler] {
            for (code, what) in WORDS[..2].iter().zip(["the side effect first", "the store first"]) {
                assert_eq!(
                    check_in(name, code, aliasing, GCC_16),
                    Status::Proved,
                    "{name}, {what}, {aliasing:?}"
                );
            }
        }
        let status = check_in(name, WORDS[2], Aliasing::Off, GCC_16);
        assert!(matches!(status, Status::Mismatch(_)), "{name}: {status:?}");
        let typed = check_in(name, WORDS[2], Aliasing::Compiler, GCC_16);
        assert!(
            matches!(&typed, Status::Inconclusive(why) if why.starts_with("not_sure: ") && why.contains("MISMATCH")),
            "{name}: {typed:?}"
        );
    }
}

/// A `long` that may alias any type (`may_alias`) and an `int`: the two may be the same
/// bytes under every rule, the compilers' too, and are two types.  The code that stores
/// 0x55 there differs whatever the unit was built with.
#[test]
fn a_type_that_may_alias_another_is_not_one_object_with_it() {
    for aliasing in [Aliasing::Off, Aliasing::Standard, Aliasing::Compiler] {
        for (code, what) in WORDS[..2].iter().zip(["the side effect first", "the store first"]) {
            assert_eq!(
                check_in("lalias", code, aliasing, GCC_16),
                Status::Proved,
                "{what}, {aliasing:?}"
            );
        }
        let status = check_in("lalias", WORDS[2], aliasing, GCC_16);
        assert!(matches!(status, Status::Mismatch(_)), "{aliasing:?}: {status:?}");
    }
}

// ----- two side effects of two operands ------------------------------------------------------
//
// The operands of an assignment, of a binary operator and of a call are evaluated in no
// order (C11 6.5p3, 6.5.16p3, 6.5.2.2p10), and each may make a side effect: in
// `*(*d)++ = *(*s)++` the stores to `*d` and to `*s`.  Where `d == s` those are two side
// effects on one scalar object that are not sequenced: undefined (6.5p2).  GCC's code reads
// `*s`, stores it, reads `*d`, stores it, and only then reads the byte, which with `d == s`
// is no order of the two operands: it was a MISMATCH on exactly those inputs.  They are
// excluded now, as `p == q` is in `*p = (*q)++`, and nothing else is: not two places that
// only share bytes, not two types that are not one, not two side effects with a sequence
// point between them.

/// The function `name` of `effects.c` against `code`, without the typed rule (so that no
/// two accesses are kept apart by their types), the image GCC's.
fn effects(name: &str, code: &[u16]) -> Status {
    check_file("effects.c", name, code, Aliasing::Off, GCC_16)
}

/// `cp`, `*(*d)++ = *(*s)++`, as GCC (`-Os`, `-O2`) and clang compile it.
///
/// ```text
/// GCC:    ldr r2, [r1]; adds r3, r2, #1; str r3, [r1]; ldr r3, [r0]; adds r1, r3, #1;
///         str r1, [r0]; ldrb r2, [r2]; strb r2, [r3]; bx lr
/// clang:  ldr r2, [r1]; adds r3, r2, #1; str r3, [r1]; ldr r1, [r0]; ldrb r2, [r2];
///         adds r3, r1, #1; str r3, [r0]; strb r2, [r1]; bx lr
/// ```
const CP_GCC: &[u16] = &[0x680a, 0x1c53, 0x600b, 0x6803, 0x1c59, 0x6001, 0x7812, 0x701a, 0x4770];
const CP_CLANG: &[u16] = &[0x680a, 0x1c53, 0x600b, 0x6801, 0x7812, 0x1c4b, 0x6003, 0x700a, 0x4770];

/// `ar`, `a[(*i)++] = a[(*j)++]`, as GCC compiles it.
///
/// ```text
/// push {r4, lr}; ldr r4, [r2]; adds r3, r4, #1; str r3, [r2]; ldr r3, [r1]; adds r2, r3, #1;
/// str r2, [r1]; ldr.w r2, [r0, r4, lsl #2]; str.w r2, [r0, r3, lsl #2]; pop {r4, pc}
/// ```
const AR_GCC: &[u16] = &[
    0xb510, 0x6814, 0x1c63, 0x6013, 0x680b, 0x1c5a, 0x600a, 0xf850, 0x2024, 0xf840, 0x2023, 0xbd10,
];

/// `sum` and `args`, `(*i)++ + (*j)++` and `add((*i)++, (*j)++)`, as GCC compiles both.
///
/// ```text
/// ldr r2, [r0]; adds r3, r2, #1; str r3, [r0]; ldr r3, [r1]; adds r0, r3, #1; str r0, [r1];
/// adds r0, r2, r3; bx lr
/// ```
const SUM_GCC: &[u16] = &[0x6802, 0x1c53, 0x6003, 0x680b, 0x1c58, 0x6008, 0x18d0, 0x4770];

/// The compilers' code is the source: GCC's was a MISMATCH where the two pointers are equal.
#[test]
fn two_side_effects_on_one_object_are_undefined() {
    for (name, code) in [
        ("cp", CP_GCC),
        ("cp", CP_CLANG),
        ("ar", AR_GCC),
        ("sum", SUM_GCC),
        ("args", SUM_GCC),
        // (The last expression of a statement expression is an operand like any other:
        // GCC compiles `*(*d)++ = ({ *(*s)++; })` to the code of `cp`.)
        ("cp_braces", CP_GCC),
    ] {
        assert_eq!(effects(name, code), Status::Proved, "{name}");
    }
}

/// That is what is assumed: code that does something else where the two side effects are
/// on one object (it stores, or returns, 0x55 there) is the source.
#[test]
fn where_the_two_objects_are_one_anything_is_the_source() {
    // `cp` with `cmp r0, r1` and `it eq; moveq r2, #0x55` before the byte is stored.
    let cp = [
        0x680a, 0x4288, 0xf102, 0x0301, 0x600b, 0x6803, 0xf103, 0x0101, 0x6001, 0x7812, 0xbf08, 0x2255, 0x701a, 0x4770,
    ];
    // `ar` with `cmp r1, r2` and `it eq; moveq r2, #0x55` before the element is stored.
    let ar = [
        0xb510, 0x6814, 0x4291, 0xf104, 0x0301, 0x6013, 0x680b, 0xf103, 0x0201, 0x600a, 0xf850, 0x2024, 0xbf08, 0x2255,
        0xf840, 0x2023, 0xbd10,
    ];
    // `sum` with `cmp r0, r1` and `it eq; moveq r2, #0x55` on the value returned.
    let sum = [
        0x6802, 0x1c53, 0x6003, 0x680b, 0xf103, 0x0c01, 0xf8c1, 0xc000, 0x441a, 0x4288, 0xbf08, 0x2255, 0x4610, 0x4770,
    ];
    for (name, code) in [("cp", &cp[..]), ("ar", &ar[..]), ("sum", &sum[..]), ("args", &sum[..])] {
        assert_eq!(effects(name, code), Status::Proved, "{name}");
    }
}

/// And no more than that.  Code that does something else where the second pointer is the
/// next object (two objects) differs, and so does code that moves a pointer by two.
#[test]
fn two_side_effects_on_two_objects_are_compared() {
    // `cp` storing 0x55 where `s == d + 1` (`add.w ip, r0, #4; cmp ip, r1`).
    let cp_next = [
        0x680a, 0xf100, 0x0c04, 0x458c, 0xf102, 0x0301, 0x600b, 0x6803, 0xf103, 0x0101, 0x6001, 0x7812, 0xbf08, 0x2255,
        0x701a, 0x4770,
    ];
    // `cp` with `adds r1, r3, #2` for the destination.
    let cp_two = [0x680a, 0x1c53, 0x600b, 0x6803, 0x1c99, 0x6001, 0x7812, 0x701a, 0x4770];
    // `ar` storing 0x55 where `j == i + 1` (`add.w ip, r1, #4; cmp ip, r2`).
    let ar_next = [
        0xb510, 0x6814, 0xf101, 0x0c04, 0x4594, 0xf104, 0x0301, 0x6013, 0x680b, 0xf103, 0x0201, 0x600a, 0xf850, 0x2024,
        0xbf08, 0x2255, 0xf840, 0x2023, 0xbd10,
    ];
    // `sum` returning 0x55 where `j == i + 1` (`adds r3, r0, #4; cmp r1, r3`).
    let sum_next = [
        0x6802, 0x1c53, 0x6003, 0x680b, 0xf103, 0x0c01, 0xf8c1, 0xc000, 0x441a, 0x1d03, 0x4299, 0xbf08, 0x2255, 0x4610,
        0x4770,
    ];
    for (name, code) in [
        ("cp", &cp_next[..]),
        ("cp", &cp_two[..]),
        ("ar", &ar_next[..]),
        ("sum", &sum_next[..]),
        ("args", &sum_next[..]),
    ] {
        let status = effects(name, code);
        assert!(matches!(status, Status::Mismatch(_)), "{name}: {status:?}");
    }
    // What is assumed is said: the explanation of the difference lists the inequality of
    // the two pointers with the other conditions for defined behaviour.
    let (status, text) = explain_file("effects.c", "sum", &sum_next, Aliasing::Off, GCC_16);
    let text = text.unwrap_or_else(|| panic!("no explanation: {status:?}"));
    assert!(text.contains("assuming"), "{text}");
    assert!(text.contains("i != j") || text.contains("j != i"), "{text}");
}

/// An `int *` and an `int`: two types, of which nothing is assumed (see
/// `two_scalar_types_of_one_size_are_not_taken_for_one_object`).  The code GCC makes at
/// `-Os` is one order of the operands; the code it makes at `-O2`, which reads both before
/// it stores either, is none where the two are the same bytes, and rests on the typed rule.
///
/// ```text
/// -Os:  ldr r2, [r1]; adds r3, r2, #1; str r3, [r1]; ldr r3, [r0]; adds r1, r3, #4;
///       str r1, [r0]; str r2, [r3]; bx lr
/// -O2:  ldr r2, [r1]; ldr r3, [r0]; add.w ip, r2, #1; str.w ip, [r1]; adds r1, r3, #4;
///       str r1, [r0]; str r2, [r3]; bx lr
/// ```
#[test]
fn two_side_effects_through_two_types_are_compared() {
    let in_order = [0x680a, 0x1c53, 0x600b, 0x6803, 0x1d19, 0x6001, 0x601a, 0x4770];
    let both_read = [
        0x680a, 0x6803, 0xf102, 0x0c01, 0xf8c1, 0xc000, 0x1d19, 0x6001, 0x601a, 0x4770,
    ];
    assert_eq!(effects("mix", &in_order), Status::Proved);
    let status = effects("mix", &both_read);
    assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    let typed = check_file("effects.c", "mix", &both_read, Aliasing::Compiler, GCC_16);
    assert!(
        matches!(&typed, Status::Inconclusive(why) if why.starts_with("not_sure: ") && why.contains("MISMATCH")),
        "{typed:?}"
    );
}

/// With a sequence point between the two side effects (a comma operator, a call, `&&`)
/// nothing is undefined where the pointers are equal: the compiler's code is the source,
/// and code that does something else there (0x55 again) differs.
#[test]
fn two_side_effects_that_are_sequenced_are_compared() {
    // ldr r3, [r1]; adds r2, r3, #1; str r2, [r1]; ldrb r2, [r3]; ldr r3, [r0]; adds r1, r3, #1;
    // str r1, [r0]; strb r2, [r3]; bx lr
    let comma = [0x680b, 0x1c5a, 0x600a, 0x781a, 0x6803, 0x1c59, 0x6001, 0x701a, 0x4770];
    let comma_same = [
        0x680b, 0x4288, 0xf103, 0x0201, 0x600a, 0x781a, 0x6803, 0xf103, 0x0101, 0x6001, 0xbf08, 0x2255, 0x701a, 0x4770,
    ];
    // ldr r3, [r0]; adds r2, r3, #1; str r2, [r0]; ldr r2, [r1]; adds r0, r2, #1; str r0, [r1];
    // ldrb r2, [r2]; strb r2, [r3]; bx lr
    let call = [0x6803, 0x1c5a, 0x6002, 0x680a, 0x1c50, 0x6008, 0x7812, 0x701a, 0x4770];
    let call_same = [
        0x6803, 0x4288, 0xf103, 0x0201, 0x6002, 0x680a, 0xf102, 0x0001, 0x6008, 0x7812, 0xbf08, 0x2255, 0x701a, 0x4770,
    ];
    // ldr r3, [r0]; adds r2, r3, #1; str r2, [r0]; cbz r3, 1f; ldr r0, [r1]; adds r3, r0, #1;
    // subs r0, #0; str r3, [r1]; it ne; movne r0, #1; bx lr; 1: mov r0, r3; bx lr
    let both = [
        0x6803, 0x1c5a, 0x6002, 0xb133, 0x6808, 0x1c43, 0x3800, 0x600b, 0xbf18, 0x2001, 0x4770, 0x4618, 0x4770,
    ];
    let both_same = [
        0x6803, 0x4288, 0xf103, 0x0201, 0x6002, 0xd009, 0xb133, 0x6808, 0x1c43, 0x3800, 0x600b, 0xbf18, 0x2001, 0x4770,
        0x4618, 0x4770, 0x2055, 0x4770,
    ];
    for (name, code, same) in [
        ("cp_comma", &comma[..], &comma_same[..]),
        ("cp_call", &call[..], &call_same[..]),
        ("both", &both[..], &both_same[..]),
    ] {
        assert_eq!(effects(name, code), Status::Proved, "{name}");
        let status = effects(name, same);
        assert!(matches!(status, Status::Mismatch(_)), "{name}: {status:?}");
    }
}

// ----- the object of a compound assignment that is a bit-field -------------------------------
//
// In `a op= b` the value of `a` is read and `b` is evaluated in either order (C11
// 6.5.16p3), a bit-field `a` as any other object.  It was read first only: `d->b += (*n)++`
// as GCC and clang compile it, the count stored before the field is read, was a MISMATCH
// where `n` points at the structure.  (The store of the field itself comes after both, in
// every compiler's code: see `docs/limits.md`.)

/// `add` of `fields.c` (`d->b += (*n)++`, `b` twelve bits from bit 4) against `code`.
fn field(code: &[u16]) -> Status {
    check_file("fields.c", "add", code, Aliasing::Off, GCC_16)
}

/// The count stored before the field is read (GCC's code, and clang's order), and the
/// field read before the count is stored: both are the source.
#[test]
fn a_bit_field_is_read_before_or_after_the_other_operand() {
    // ldr r2, [r1]; adds r3, r2, #1; str r3, [r1]; ldrh r3, [r0]; ubfx r1, r3, #4, #12;
    // add r2, r1; bfi r3, r2, #4, #12; strh r3, [r0]; bx lr
    let stored_first = [
        0x680a, 0x1c53, 0x600b, 0x8803, 0xf3c3, 0x110b, 0x440a, 0xf362, 0x130f, 0x8003, 0x4770,
    ];
    // ldrh r3, [r0]; ldr r2, [r1]; ubfx ip, r3, #4, #12; add ip, r2; adds r2, #1; str r2, [r1];
    // ldrh r3, [r0]; bfi r3, ip, #4, #12; strh r3, [r0]; bx lr
    let read_first = [
        0x8803, 0x680a, 0xf3c3, 0x1c0b, 0x4494, 0x3201, 0x600a, 0x8803, 0xf36c, 0x130f, 0x8003, 0x4770,
    ];
    assert_eq!(field(&stored_first), Status::Proved);
    assert_eq!(field(&read_first), Status::Proved);
}

/// Either order and no other.  Nothing is assumed of the two (a bit-field is no scalar
/// object of its own bytes), so code that puts 0x55 in the field where `n` points at the
/// structure differs, and so does code that counts by two.
#[test]
fn a_bit_field_read_in_neither_order_differs() {
    // (`cmp r0, r1` and `it eq; moveq r2, #0x55` before the field is inserted.)
    let same = [
        0x680a, 0x4288, 0xf102, 0x0301, 0x600b, 0x8803, 0xf3c3, 0x110b, 0x440a, 0xbf08, 0x2255, 0xf362, 0x130f, 0x8003,
        0x4770,
    ];
    // (`adds r3, r2, #2` for the count.)
    let two = [
        0x680a, 0x1c93, 0x600b, 0x8803, 0xf3c3, 0x110b, 0x440a, 0xf362, 0x130f, 0x8003, 0x4770,
    ];
    for code in [&same[..], &two[..]] {
        let status = field(code);
        assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    }
}

// --- An index stored as a side effect, the element read through it, and the assignment ---
//
// `*d = s->items[--s->top]` makes three accesses that may be of the same bytes: the store of
// the count, the read of the element, the assignment's store.  The source was run with the
// count stored first only.  clang keeps such a count in a register through a loop and stores
// it after (`pop_into` of `tests/corpus/loops13.c`): the element read and the assignment's
// store made come before the count's.  Its aliasing rule keeps the three apart; read under
// ISO C's effective types alone, the assignment's store may be at the count, and the store
// made first was not offered because the element's read, at a place not known relative to
// the count, "may" have read it: a `MISMATCH` for an order C allows.  Whether it did is now
// decided on the path, and the read itself is made before or after the count is stored.

/// `pop` of the corpus file `index.c` against `code`.
fn pop(code: &[u16], aliasing: Aliasing) -> Status {
    check_file("index.c", "pop", code, aliasing, GCC_16)
}

/// `r3` = the element's address and `r2` = the count less one, nothing stored:
/// ldr r3, [r0, #4]; mov ip, r3; ldr r2, [r0]; subs r2, #1; lsls r3, r2, #2; add r3, ip
const POP_FIND: [u16; 6] = [0x6843, 0x469c, 0x6802, 0x3a01, 0x0093, 0x4463];

fn pop_code(rest: &[u16]) -> Vec<u16> {
    [&POP_FIND[..], rest].concat()
}

/// The count stored first (GCC's code), between the read and the assignment's store, and
/// last (clang's order in a loop): each is the source, whatever the unit was built with.
#[test]
fn an_index_is_stored_before_or_after_its_element_is_read_and_stored() {
    // str r2, [r0]; ldr r3, [r3]; str r3, [r1]; bx lr
    let first = pop_code(&[0x6002, 0x681b, 0x600b, 0x4770]);
    // ldr r3, [r3]; str r2, [r0]; str r3, [r1]; bx lr
    let between = pop_code(&[0x681b, 0x6002, 0x600b, 0x4770]);
    // ldr r3, [r3]; str r3, [r1]; str r2, [r0]; bx lr
    let last = pop_code(&[0x681b, 0x600b, 0x6002, 0x4770]);
    for (code, what) in [(&first, "first"), (&between, "between"), (&last, "last")] {
        for aliasing in [Aliasing::Off, Aliasing::Standard, Aliasing::Compiler] {
            assert_eq!(
                pop(code, aliasing),
                Status::Proved,
                "the count stored {what}, {aliasing:?}"
            );
        }
    }
}

/// No other order.  Code that reads the count again after the assignment's store and stores
/// that less one is the source where the two stores are apart, and neither order where they
/// are one place (the element less one is left there): it differs, and under the compilers'
/// rule, which keeps the two apart, the result says what it rests on.
#[test]
fn code_that_stores_an_index_in_no_order_differs() {
    // ldr r3, [r3]; str r3, [r1]; ldr r2, [r0]; subs r2, #1; str r2, [r0]; bx lr
    let again = pop_code(&[0x681b, 0x600b, 0x6802, 0x3a01, 0x6002, 0x4770]);
    for aliasing in [Aliasing::Off, Aliasing::Standard] {
        let status = pop(&again, aliasing);
        assert!(matches!(status, Status::Mismatch(_)), "{aliasing:?}: {status:?}");
    }
    let typed = pop(&again, Aliasing::Compiler);
    assert!(
        matches!(&typed, Status::Inconclusive(why) if why.starts_with("not_sure: ") && why.contains("MISMATCH")),
        "{typed:?}"
    );
}

/// Nor is the element read in another way.  Code that yields 0x55 where the element is the
/// count itself (neither the count before nor after it is stored) differs in a unit built
/// with `-fno-strict-aliasing`.  Under ISO C's effective types a pointer read of the bytes
/// an `unsigned` was just stored in is undefined, and that code is the source: proved with
/// the rule, different without it, and the image does not say which the unit was built
/// with.
#[test]
fn code_that_reads_an_element_in_no_order_differs() {
    // str r2, [r0]; cmp r3, r0; ldr r3, [r3]; it eq; moveq r3, #0x55; str r3, [r1]; bx lr
    let other = pop_code(&[0x6002, 0x4283, 0x681b, 0xbf08, 0x2355, 0x600b, 0x4770]);
    let status = pop(&other, Aliasing::Off);
    assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    for aliasing in [Aliasing::Standard, Aliasing::Compiler] {
        let typed = pop(&other, aliasing);
        assert!(
            matches!(&typed, Status::Inconclusive(why) if why.starts_with("not_sure: proved where ") && why.contains("MISMATCH")),
            "{aliasing:?}: {typed:?}"
        );
    }
}
