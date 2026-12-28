//! The address of a live local in a record that another store of the path publishes, before
//! a call that may read and write the local through it (issue #257):
//!
//! ```c
//! unsigned local = value;
//! struct item *p = get_item();
//! p->ptr = &local;
//! *slot = p;
//! consume();
//! p->ptr = 0;
//! ```
//!
//! Where only ISO C's effective-type rules hold, `slot` may point at `p->ptr` (the record is
//! storage without a declared type), so what the callee finds at `p->ptr` is a choice: the
//! address where `slot` points elsewhere, `p` where it points there.  On the inputs of the
//! second kind every place of the local makes the two sides agree, and the place was not
//! taken from such a value (`UNSUPPORTED`, "the address of a local object escapes"); without
//! the store through `slot` the function was proved.  The place is the only one on the
//! inputs on which the value holds the address, and that is what places the local now:
//! where the binary's value says, checked as any place is (inside the frame, above the
//! stack pointer at the call, aligned, apart from the other locals), with the contents of
//! the local compared at the call and unknown after it on both sides.
//!
//! Each case comes with binaries that are wrong in one thing and must not be proved: the
//! local holds another value at the call, the record holds the address of another place,
//! the place is below the stack pointer, over a saved register or in the caller's frame,
//! the record is published late or not at all, the address is left in the record, the local
//! is not read again after the call.
//!
//! The tests on the image's bytes run everywhere; those that compile the corpus file need
//! `arm-none-eabi-gcc` and are skipped without it.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::c::exec::Aliasing;
use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The reproducer of the issue.
const PUBLISH: &str = "
struct item { unsigned *ptr; };
extern struct item *get_item(void);
extern void consume(void);

void publish(struct item **slot, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
    *slot = p;
    consume();
    p->ptr = 0;
}
";

/// The same, with the local read after the call.
const READ_AFTER: &str = "
struct item { unsigned *ptr; };
extern struct item *get_item(void);
extern void consume(void);

unsigned publish(struct item **slot, unsigned value)
{
    unsigned local = value;
    struct item *p = get_item();
    p->ptr = &local;
    *slot = p;
    consume();
    p->ptr = 0;
    return local;
}
";

/// Where the image is loaded, and the two calls in a listing of `publish`.
const BASE: u32 = 0x10000;
const GET_ITEM: u32 = 0x1_0000;
const CONSUME: u32 = 0x1_0001;

/// A raw image of `get_item` and `consume` (a `bx lr` each: the source declares them
/// without a body, so what they do is not looked at) and of `publish`, whose code is
/// `body`: the halfwords of its instructions, the two calls by name.
fn raw(body: &[u32]) -> Image {
    let mut code: Vec<u16> = vec![0x4770, 0x4770];
    for &w in body {
        if w == GET_ITEM || w == CONSUME {
            // (bl: the offset from the instruction after next, in halfwords.)
            let to = if w == GET_ITEM { 0 } else { 1 };
            let off = to - (code.len() as i32 + 2);
            code.push(0xf000 | ((off >> 11) & 0x7ff) as u16);
            code.push(0xf800 | (off & 0x7ff) as u16);
        } else {
            code.push(u16::try_from(w).expect("a halfword"));
        }
    }
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let symbols = format!(
        "{BASE:08x} 00000002 T get_item\n{:08x} 00000002 T consume\n{:08x} {:08x} T publish\n",
        BASE + 2,
        BASE + 4,
        bytes.len() - 4
    );
    let mut image = Image::from_raw(&bytes, BASE, &symbols).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
    image
}

/// `publish` as GCC 16 emits it at `-Os` for a Cortex-M3, in five parts: the store of the
/// local, the address taken of it, the stores of the address and of the record, what
/// follows them before the call of `consume`, and what follows that call.
///
/// ```text
/// push {r0, r1, r2, r4, r5, lr}    the frame: sp+4 is the local, sp+12 r4, sp+16 r5, sp+20 lr
/// mov  r5, r0                      slot
/// str  r1, [sp, #4]                local = value
/// bl   get_item
/// add  r3, sp, #4                  &local
/// str  r3, [r0]                    p->ptr = &local
/// str  r0, [r5]                    *slot = p
/// mov  r4, r0
/// bl   consume
/// movs r3, #0
/// str  r3, [r4]                    p->ptr = 0
/// add  sp, #12
/// pop  {r4, r5, pc}
/// ```
fn publish(local: &[u32], addr: &[u32], stores: &[u32], then: &[u32], after: &[u32]) -> Vec<u32> {
    let mut body = vec![0xb537, 0x4605];
    body.extend_from_slice(local);
    body.push(GET_ITEM);
    body.extend_from_slice(addr);
    body.extend_from_slice(stores);
    body.push(0x4604);
    body.extend_from_slice(then);
    body.push(CONSUME);
    body.extend_from_slice(after);
    body.extend_from_slice(&[0xb003, 0xbd30]);
    body
}

const LOCAL: &[u32] = &[0x9101];
const ADDR: &[u32] = &[0xab01];
const STORES: &[u32] = &[0x6003, 0x6028];
const CLEAR: &[u32] = &[0x2300, 0x6023];

fn verify_text(image: &Image, source: &str, aliasing: Aliasing, strict_stack: bool) -> Report {
    let copts = cverif::c::Options::for_image(image);
    let prog = cverif::c::parse_text("publish.c", source, &copts).expect("parse C");
    verify(&prog, image, &options(aliasing, strict_stack))
}

fn options(aliasing: Aliasing, strict_stack: bool) -> Options {
    let mut opts = Options::default();
    opts.jobs = 2;
    opts.work_limit = 30_000;
    opts.aliasing = aliasing;
    opts.limits.strict_stack = strict_stack;
    opts
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {} {} {}", f.name, f.status.label(), f.status.detail()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    let f = (r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} missing\n{}", describe(r)));
    &f.status
}

/// The three ways the source is read: by ISO C's effective types only (the issue's
/// `--standard-aliasing`), as the compilers read it, and with no rule on types at all.
const READINGS: [Aliasing; 3] = [Aliasing::Standard, Aliasing::Compiler, Aliasing::Off];

/// The reproducer, on the bytes GCC emits for it: proved, however the source is read, and
/// with an access below the stack pointer made a difference (`--strict-stack`: there is
/// none).  The image records nothing of its build, so where the compilers' rule is tried
/// the function is proved without it as well, and the result rests on no assumption.
#[test]
fn the_record_is_published_before_the_call() {
    let image = raw(&publish(LOCAL, ADDR, STORES, &[], CLEAR));
    for aliasing in READINGS {
        for strict_stack in [false, true] {
            let r = verify_text(&image, PUBLISH, aliasing, strict_stack);
            let what = format!("{aliasing:?} strict_stack={strict_stack}");
            assert_eq!(status(&r, "publish"), &Status::Proved, "{what}\n{}", describe(&r));
            let f = r.funcs.iter().find(|f| f.name == "publish").unwrap();
            assert!(f.assumes.is_empty(), "{what}: {:?}", f.assumes);
        }
    }
    // The store through `slot` first, then the address: the same record at the call.
    let swapped = raw(&publish(LOCAL, ADDR, &[0x6028, 0x6003], &[], CLEAR));
    let source = PUBLISH.replace(
        "    p->ptr = &local;\n    *slot = p;",
        "    *slot = p;\n    p->ptr = &local;",
    );
    assert_ne!(source, PUBLISH);
    for aliasing in READINGS {
        let r = verify_text(&swapped, &source, aliasing, false);
        assert_eq!(status(&r, "publish"), &Status::Proved, "{aliasing:?}\n{}", describe(&r));
    }
    // The local read after the call, from its place: `ldr r0, [sp, #4]` before the clear.
    let read = raw(&publish(LOCAL, ADDR, STORES, &[], &[0x2300, 0x9801, 0x6023]));
    for aliasing in READINGS {
        let r = verify_text(&read, READ_AFTER, aliasing, false);
        assert_eq!(status(&r, "publish"), &Status::Proved, "{aliasing:?}\n{}", describe(&r));
    }
}

/// A binary wrong in one thing is not proved, and the reason says what differs.
#[test]
fn wrong_binaries_are_not_proved() {
    // (what, the code of `publish`, a part of the reason; a difference unless said otherwise)
    let wrong: &[(&str, Vec<u32>, &str)] = &[
        (
            // ldr r2, [sp, #4]; adds r2, #1; str r2, [sp, #4]
            "the local holds another value at the call",
            publish(LOCAL, ADDR, STORES, &[0x9a01, 0x3201, 0x9201], CLEAR),
            "(offset 0) at call #2 to consume",
        ),
        (
            // add r3, sp, #8: the word next to the local, which holds what r2 did
            "the record holds the address of another place",
            publish(LOCAL, &[0xab02], STORES, &[], CLEAR),
            "(offset 0) at call #2 to consume",
        ),
        (
            // str r1, [sp, #-4]; sub r3, sp, #4: the callee's frame is over the local
            "the local is below the stack pointer",
            publish(&[0xf84d, 0x1c04], &[0xf1ad, 0x0304], STORES, &[], CLEAR),
            "lies below the stack pointer",
        ),
        (
            // str r1, [sp, #12]; add r3, sp, #12: the callee may write what r4 is restored from
            "the local is over a saved register",
            publish(&[0x9103], &[0xab03], STORES, &[], CLEAR),
            "callee-saved register r4",
        ),
        (
            // str r1, [sp, #24]; add r3, sp, #24: the caller's frame
            "the local is in the caller's frame",
            publish(&[0x9106], &[0xab06], STORES, &[], CLEAR),
            "outside its own frame",
        ),
        (
            "the address is left in the record",
            publish(LOCAL, ADDR, STORES, &[], &[]),
            "memory at return",
        ),
        (
            // str r4, [r5] after the call
            "the record is published after the call",
            publish(LOCAL, ADDR, &[0x6003], &[], &[0x2300, 0x602c, 0x6023]),
            "memory at call #2 to consume",
        ),
        (
            "the record is never published",
            publish(LOCAL, ADDR, &[0x6003], &[], CLEAR),
            "memory at call #2 to consume",
        ),
    ];
    for (what, body, reason) in wrong {
        let image = raw(body);
        for aliasing in READINGS {
            let r = verify_text(&image, PUBLISH, aliasing, false);
            match status(&r, "publish") {
                Status::Mismatch(why) => assert!(why.contains(reason), "{what}, {aliasing:?}: {why}"),
                other => panic!("{what}, {aliasing:?}: {other:?}"),
            }
        }
    }
    // The local is not read again after the call: the value is kept in r5 across it.
    //   push {r0, r1, r4, r5, r6, lr}; mov r5, r1; mov r6, r0; str r1, [sp, #4]; bl get_item
    //   add r3, sp, #4; str r3, [r0]; str r0, [r6]; mov r4, r0; bl consume
    //   movs r3, #0; mov r0, r5; str r3, [r4]; add sp, #8; pop {r4, r5, r6, pc}
    let kept = raw(&[
        0xb573, 0x460d, 0x4606, 0x9101, GET_ITEM, 0xab01, 0x6003, 0x6030, 0x4604, CONSUME, 0x2300, 0x4628, 0x6023,
        0xb002, 0xbd70,
    ]);
    for aliasing in READINGS {
        let r = verify_text(&kept, READ_AFTER, aliasing, false);
        match status(&r, "publish") {
            Status::Mismatch(why) => assert!(why.contains("return value"), "{aliasing:?}: {why}"),
            other => panic!("{aliasing:?}: {other:?}"),
        }
    }
}

/// A place the callee could not use is not taken for the local's: the address of a byte
/// that is not aligned for the type, the local stored a byte at a time.
///   strb r1, [sp, #5]; lsrs r2, r1, #8; strb r2, [sp, #6]; lsrs r2, r1, #16;
///   strb r2, [sp, #7]; lsrs r2, r1, #24; strb r2, [sp, #8]; ...; add r3, sp, #5
#[test]
fn an_unaligned_place_is_not_the_local() {
    let local = [
        0xf88d, 0x1005, 0x0a0a, 0xf88d, 0x2006, 0x0c0a, 0xf88d, 0x2007, 0x0e0a, 0xf88d, 0x2008,
    ];
    let image = raw(&publish(&local, &[0xf10d, 0x0305], STORES, &[], CLEAR));
    for aliasing in READINGS {
        let r = verify_text(&image, PUBLISH, aliasing, false);
        assert!(
            !matches!(status(&r, "publish"), Status::Proved),
            "{aliasing:?}\n{}",
            describe(&r)
        );
    }
}

/// The local's contents are compared on every input, also on those where `slot` points at
/// `p->ptr` and the record holds `p`: the source lets the callee reach the local there too.
/// A binary whose local differs on those inputs alone is not proved; it is not shown wrong
/// either, since nothing there hands the callee the address, and the result says so.
///   subs r3, r5, r0; clz r3, r3; lsrs r3, r3, #5      1 where slot == p, else 0
///   ldr r2, [sp, #4]; add r2, r3; str r2, [sp, #4]    local += that
#[test]
fn a_difference_where_the_address_is_not_there() {
    let then = [0x1a2b, 0xfab3, 0xf383, 0x095b, 0x9a01, 0x441a, 0x9201];
    let image = raw(&publish(LOCAL, ADDR, STORES, &then, CLEAR));
    for aliasing in [Aliasing::Standard, Aliasing::Off] {
        let r = verify_text(&image, PUBLISH, aliasing, false);
        match status(&r, "publish") {
            Status::Unsupported(why) => {
                assert!(why.contains("(offset 0) at call #2 to consume"), "{aliasing:?}: {why}");
                assert!(why.contains("need not hold its address"), "{aliasing:?}: {why}");
            }
            other => panic!("{aliasing:?}: {other:?}"),
        }
    }
}

const GCC: &str = "arm-none-eabi-gcc";
const FLAGS: &[&str] = &["-mthumb", "-mcpu=cortex-m3", "-ffreestanding", "-std=gnu11", "-w"];

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/escape_slot/publish.c")
}

/// The corpus file built at `level`, as it is or with `-DWRONG`; nothing of the build is
/// recorded in the object (`-g0`), as in the issue.  None without the compiler.
fn compile(level: &str, wrong: bool) -> Option<Image> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("escape_slot");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!(
        "{}-{}{}.o",
        std::process::id(),
        level.trim_start_matches('-'),
        if wrong { "-wrong" } else { "" }
    ));
    let mut cmd = Command::new(GCC);
    cmd.args(FLAGS).args([level, "-g0", "-c"]);
    if wrong {
        cmd.arg("-DWRONG");
    }
    cmd.arg(corpus()).arg("-o").arg(&obj);
    toolchain::compile_or_skip(&mut cmd, "the published record (issue #257)")?;
    let image = Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    Some(image)
}

fn verify_corpus(image: &Image, aliasing: Aliasing, strict_stack: bool) -> Report {
    let copts = cverif::c::Options::for_image(image);
    let prog = cverif::c::parse_files(&[corpus()], &copts).expect("parse C");
    verify(&prog, image, &options(aliasing, strict_stack))
}

/// The functions of the corpus file that are the source's in both builds, and those the
/// build with `-DWRONG` changes.
const RIGHT: &[&str] = &[
    "direct",
    "publish",
    "slot_first",
    "read_after",
    "two_locals",
    "two_levels",
    "array_local",
    "struct_local",
    "through_global",
    "two_slots",
    "byte_store",
    "in_a_loop",
];
const WRONG: &[&str] = &[
    "wrong_value",
    "wrong_address",
    "wrong_no_clear",
    "wrong_slot_after",
    "wrong_no_slot",
    "wrong_read_after",
    "wrong_swapped",
];
/// Functions the build with `-DWRONG` changes that are not proved, without the difference
/// being named however the source is read.  The byte stored before the address leaves
/// the address whole where the source has one byte of it replaced: each byte of the
/// record is a choice of its own there, and no one case of them has the address whole on
/// its inputs and nothing of it on the others.  One local published twice puts the second
/// local of the source over the first: a difference where the value is the address itself,
/// and not said to be one of a place found from a value that only may hold it.
const UNDECIDED: &[&str] = &["wrong_byte_first", "wrong_one_place"];

/// The family of the reproducer as the compiler builds it, at each level: two locals in
/// one record, the record reached through another, the store through the slot first, the
/// local read after the call, an array, a structure, the address published through an
/// object of the program, two stores that may each have replaced the address, a byte
/// stored through a pointer to characters (which may replace a byte of it whatever the
/// rule on types), the callee called in a loop.  Proved however the source is read.
#[test]
fn compiled_family_is_proved() {
    for level in ["-Os", "-O2", "-O1", "-O0"] {
        let Some(image) = compile(level, false) else { return };
        for aliasing in READINGS {
            let strict_stack = aliasing == Aliasing::Standard;
            let r = verify_corpus(&image, aliasing, strict_stack);
            for name in RIGHT.iter().chain(WRONG).chain(UNDECIDED) {
                assert_eq!(
                    status(&r, name),
                    &Status::Proved,
                    "{level} {aliasing:?}: {name}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Built from a source changed in one thing, each of the `wrong_*` functions is a
/// difference from the source it is verified against, and the others are proved as before.
#[test]
fn compiled_mutants_are_differences() {
    for level in ["-Os", "-O2", "-O1", "-O0"] {
        let Some(image) = compile(level, true) else { return };
        for aliasing in READINGS {
            let r = verify_corpus(&image, aliasing, false);
            for name in RIGHT {
                assert_eq!(
                    status(&r, name),
                    &Status::Proved,
                    "{level} {aliasing:?}: {name}\n{}",
                    describe(&r)
                );
            }
            for name in WRONG {
                assert!(
                    matches!(status(&r, name), Status::Mismatch(_)),
                    "{level} {aliasing:?}: {name}\n{}",
                    describe(&r)
                );
            }
            for name in UNDECIDED {
                assert!(
                    !matches!(status(&r, name), Status::Proved),
                    "{level} {aliasing:?}: {name}\n{}",
                    describe(&r)
                );
            }
        }
    }
}
