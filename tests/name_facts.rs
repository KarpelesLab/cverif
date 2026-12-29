//! A fact of a function is that function's, not its name's.
//!
//! Two units may each have a static function of one name: that is ordinary C, and they are
//! two functions.  A function of external linkage is one function in every unit (C11
//! 6.2.2p2).  Each test here is a fact that was kept by name and so was lent from one
//! function to another of its name, with what went wrong, both ways round: the function
//! that has the fact still has it, and the one that does not no longer does.
//!
//! * That a function does not return, as the constant-time check reads it: a branch on a
//!   secret into a call of a function that does not return is accepted (the claim is for
//!   the runs that return), and nothing is checked after such a call.  With a static
//!   function `die` that does not return in one unit and one that returns in another, the
//!   second was taken not to return: a function that branched on a secret into a call of
//!   it, or leaked after the call, was reported constant time.
//!
//! The images are kept as their bytes (GCC 16.2.1, `-mcpu=cortex-m4 -mthumb -Os`, linked at
//! 0x8000, the listings beside them), so the tests need no compiler.

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};

/// Where the images are loaded.
const BASE: u32 = 0x8000;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn corpus(name: &str) -> PathBuf {
    root().join("tests/corpus/name_facts").join(name)
}

/// The image of `words` at `BASE`, with the symbols `symbols` (an `nm` listing).
fn image(words: &[u16], symbols: &str) -> Image {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut image = Image::from_raw(&bytes, BASE, symbols).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    image
}

fn verify_units(image: &Image, units: &[&str]) -> Report {
    verify_units_with(image, units, &cverif::ct::Options::default())
}

fn verify_units_with(image: &Image, units: &[&str], ct: &cverif::ct::Options) -> Report {
    let image = image.clone();
    let ct = ct.clone();
    let files: Vec<PathBuf> = units.iter().map(|u| corpus(u)).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image).with_target(&image);
            copts.include_dirs.push(root().join("include"));
            let prog = cverif::c::parse_files(&files, &copts).expect("parse the units");
            cverif::ct::validate(&prog, &ct).expect("the marks name what the sources have");
            let mut opts = Options::default();
            opts.jobs = 2;
            opts.ct = ct;
            // A work budget, not a time limit: the outcome must not depend on the machine.
            opts.work_limit = 30_000;
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn claim(f: &FuncReport) -> &str {
    f.constant_time.as_ref().map_or("none", |c| c.claim)
}

fn note(f: &FuncReport) -> &str {
    f.constant_time.as_ref().map_or("", |c| c.note.as_str())
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| {
            format!(
                "  {} @ {:#x} {} [{}: {}] {}",
                f.name,
                f.addr,
                f.status.label(),
                claim(f),
                note(f),
                f.status.detail()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    let mut named = r.funcs.iter().filter(|f| f.name == name);
    let f = named
        .next()
        .unwrap_or_else(|| panic!("{name} missing\n{}", describe(r)));
    assert!(named.next().is_none(), "several results named {name}\n{}", describe(r));
    f
}

/// The result of the function whose code is at `addr`.
fn func_at(r: &Report, addr: u32) -> &FuncReport {
    (r.funcs.iter())
        .find(|f| f.addr & !1 == addr)
        .unwrap_or_else(|| panic!("no result at {addr:#x}\n{}", describe(r)))
}

/// `name` is a violation whose reason starts with `why`.
fn violation(r: &Report, name: &str, why: &str) {
    let f = func(r, name);
    assert!(
        matches!(&f.status, Status::CtViolation(d) if d.starts_with(why)) && claim(f) == "violation",
        "{name}: expected a violation ({why})\n{}",
        describe(r)
    );
}

/// `name` is proved, and constant time for the runs that do not end in `handler`.
fn unless_ends_in(r: &Report, name: &str, handler: &str) {
    let f = func(r, name);
    let c = f.constant_time.as_ref();
    assert!(
        f.status == Status::Proved
            && claim(f) == "proved"
            && c.is_some_and(|c| c.fatal.iter().map(String::as_str).eq([handler])),
        "{name}: expected constant time for the runs that do not end in {handler}\n{}",
        describe(r)
    );
}

// ----- that a function does not return, for the constant-time check --------------------------

/// `die_a.c` then `die_b.c`: the `die` of the first does not return and is inline in its
/// caller; the `die` of the second returns and is the only code of that name.
///
/// ```text
/// check_a:  cmp  r1, #9          die:      str  r1, [r0, #0]
///           bls  1f                        bx   lr
///           str  r1, [r0, #0]
///        0: b    0b              leak_b:   push {r3, lr}
///        1: adds r0, r1, #1                lsls r3, r1, #31
///           bx   lr                        bpl  1f
///                                          mov  r1, r2
/// after_b:  push {r4, lr}                  bl   die
///           and  r4, r1, #15            1: movs r0, #3
///           mov  r1, r3                    pop  {r3, pc}
///           bl   die
///           ldrb r0, [r2, r4]
///           pop  {r4, pc}
/// ```
const DIE_AB: &[u16] = &[
    0x2909, 0xd901, 0x6001, 0xe7fe, 0x1c48, 0x4770, // check_a
    0x6001, 0x4770, // die (die_b.c)
    0xb508, 0x07cb, 0xd502, 0x4611, 0xf7ff, 0xfff8, 0x2003, 0xbd08, // leak_b
    0xb510, 0xf001, 0x040f, 0x4619, 0xf7ff, 0xfff0, 0x5d10, 0xbd10, // after_b
];

const DIE_AB_SYMBOLS: &str = "\
00008000 0000000c T check_a
0000800c 00000004 t die
00008010 00000010 T leak_b
00008020 00000010 T after_b
";

/// A static function that returns is no fatal error handler because a static function of
/// its name in another unit does not return: `leak_b` branches on its secret into a call of
/// it, and `after_b` loads from an address made of its secret after calling it.  Both were
/// reported constant time (`leak_b` "for the runs that do not end in die").  Whichever
/// order the units come in.
#[test]
fn a_static_function_that_returns_is_not_a_fatal_handler() {
    let img = image(DIE_AB, DIE_AB_SYMBOLS);
    for units in [["die_a.c", "die_b.c"], ["die_b.c", "die_a.c"]] {
        let r = verify_units(&img, &units);
        violation(&r, "leak_b", "the condition of the branch");
        violation(&r, "after_b", "the address of a 1-byte load depends on secrets");
        assert_eq!(func(&r, "check_a").status, Status::Proved, "{}", describe(&r));
        // (Alone, the unit gives the same.)
        let alone = verify_units(&img, &["die_b.c"]);
        violation(&alone, "leak_b", "the condition of the branch");
        violation(&alone, "after_b", "the address of a 1-byte load depends on secrets");
    }
}

/// `stop_a.c` then `die_b.c`: both functions named `die` have code, the first one's does
/// not return.
///
/// ```text
/// die:      str  r1, [r0, #0]    die:      str  r1, [r0, #0]
///        0: b    0b                        bx   lr
/// guard_a:  push {r3, lr}        leak_b:   (as above, calling the second die)
///           lsls r3, r1, #31     after_b:  (as above, calling the second die)
///           bpl  1f
///           mov  r1, r2
///           bl   die
///        1: movs r0, #3
///           pop  {r3, pc}
/// ```
const STOP_AB: &[u16] = &[
    0x6001, 0xe7fe, // die (stop_a.c)
    0xb508, 0x07cb, 0xd502, 0x4611, 0xf7ff, 0xfff8, 0x2003, 0xbd08, // guard_a
    0x6001, 0x4770, // die (die_b.c)
    0xb508, 0x07cb, 0xd502, 0x4611, 0xf7ff, 0xfff8, 0x2003, 0xbd08, // leak_b
    0xb510, 0xf001, 0x040f, 0x4619, 0xf7ff, 0xfff0, 0x5d10, 0xbd10, // after_b
];

const STOP_AB_SYMBOLS: &str = "\
00008000 00000004 t die
00008004 00000010 T guard_a
00008014 00000004 t die
00008018 00000010 T leak_b
00008028 00000010 T after_b
";

/// Two static functions named `die` with code of their own, one of which does not return:
/// the function that stops in that one is constant time for the runs that return, as
/// before, and the functions that call the other one are violations.  The fact goes with
/// the code of the function that has it, whichever order the units come in.
#[test]
fn each_of_two_static_functions_has_its_own_fact() {
    let img = image(STOP_AB, STOP_AB_SYMBOLS);
    for units in [["stop_a.c", "die_b.c"], ["die_b.c", "stop_a.c"]] {
        let r = verify_units(&img, &units);
        unless_ends_in(&r, "guard_a", "die");
        violation(&r, "leak_b", "the condition of the branch");
        violation(&r, "after_b", "the address of a 1-byte load depends on secrets");
        assert_eq!(func_at(&r, 0x8000).status, Status::Proved, "{}", describe(&r));
        assert_eq!(func_at(&r, 0x8014).status, Status::Proved, "{}", describe(&r));
    }
}

/// The same image with the call of `leak_b` made to go to the `die` that does not return
/// (`bl 0x8000`): the binary is not the source, which calls the one that returns, and no
/// claim is made of it.
#[test]
fn a_call_of_the_other_function_of_the_name_is_a_difference() {
    let mut words = STOP_AB.to_vec();
    // leak_b's `bl 0x8014` at 0x8020.
    assert_eq!(words[17], 0xfff8);
    words[17] = 0xffee;
    let img = image(&words, STOP_AB_SYMBOLS);
    for units in [["stop_a.c", "die_b.c"], ["die_b.c", "stop_a.c"]] {
        let r = verify_units(&img, &units);
        let f = func(&r, "leak_b");
        assert!(
            matches!(f.status, Status::Mismatch(_)) && claim(f) != "proved",
            "{}",
            describe(&r)
        );
        unless_ends_in(&r, "guard_a", "die");
    }
}

/// `twin_a.c` and `die_b.c`: the first `die` is declared not to return and has the body of
/// the second, which returns.  The image is `STOP_AB` with the first `die` returning (`bx
/// lr` for its loop), so both pieces of code fit both functions, and which is which is any
/// pairing.  Neither is then taken not to return: a branch on a secret into a call of
/// either is a violation.  (With the units in the order opposite to the code's, the code
/// `leak_b` calls was taken for the function declared not to return.)
#[test]
fn code_that_may_be_a_function_that_returns_is_not_a_fatal_handler() {
    let mut words = STOP_AB.to_vec();
    assert_eq!(words[1], 0xe7fe);
    words[1] = 0x4770;
    let symbols = STOP_AB_SYMBOLS.replace("guard_a", "guard_t");
    let img = image(&words, &symbols);
    for units in [["twin_a.c", "die_b.c"], ["die_b.c", "twin_a.c"]] {
        let r = verify_units(&img, &units);
        for name in ["leak_b", "guard_t"] {
            let f = func(&r, name);
            assert!(
                f.status != Status::Proved && claim(f) != "proved",
                "{name} in {units:?}\n{}",
                describe(&r)
            );
        }
        violation(&r, "leak_b", "the condition of the branch");
    }
}

/// `halt_a.c` and `halt_b.c`, which both include `halt.h`: a static function that does not
/// return, defined in a header, is a function of each unit, each with its own code.
///
/// ```text
/// halt:     str  r1, [r0, #0]    halt:     str  r1, [r0, #0]
///        0: b    0b                     0: b    0b
/// guard_ha: push {r3, lr}        guard_hb: push {r3, lr}
///           lsls r3, r1, #31               lsls r3, r1, #31
///           bpl  1f                        bmi  1f
///           mov  r1, r2                    adds r1, r2, #1
///           bl   halt                      bl   halt
///        1: movs r0, #3                 1: movs r0, #5
///           pop  {r3, pc}                  pop  {r3, pc}
/// ```
const HALT_AB: &[u16] = &[
    0x6001, 0xe7fe, // halt (halt_a.c)
    0xb508, 0x07cb, 0xd502, 0x4611, 0xf7ff, 0xfff8, 0x2003, 0xbd08, // guard_ha
    0x6001, 0xe7fe, // halt (halt_b.c)
    0xb508, 0x07cb, 0xd402, 0x1c51, 0xf7ff, 0xfff8, 0x2005, 0xbd08, // guard_hb
];

const HALT_AB_SYMBOLS: &str = "\
00008000 00000004 t halt
00008004 00000010 T guard_ha
00008014 00000004 t halt
00008018 00000010 T guard_hb
";

/// The function of a header that does not return is one that does not return in every unit
/// that includes it: each caller stops in its own unit's copy, and both are constant time
/// for the runs that return.  (By name, only the first address of the name was one.)
#[test]
fn a_static_function_of_a_header_does_not_return_in_any_unit() {
    let img = image(HALT_AB, HALT_AB_SYMBOLS);
    for units in [["halt_a.c", "halt_b.c"], ["halt_b.c", "halt_a.c"]] {
        let r = verify_units(&img, &units);
        unless_ends_in(&r, "guard_ha", "halt");
        unless_ends_in(&r, "guard_hb", "halt");
    }
    // A copy that returns is not the function: its caller's stop is then no stop.
    let mut words = HALT_AB.to_vec();
    assert_eq!(words[11], 0xe7fe);
    words[11] = 0x4770;
    let r = verify_units(&image(&words, HALT_AB_SYMBOLS), &["halt_a.c", "halt_b.c"]);
    unless_ends_in(&r, "guard_ha", "halt");
    let f = func(&r, "guard_hb");
    assert!(f.status != Status::Proved && claim(f) != "proved", "{}", describe(&r));
}
