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
