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
//! * The constant-time marks (`cverif.h`): `CT`, `SECRET` and `PUBLIC` are said of the
//!   function whose declaration carries them.  The memory that one static function
//!   declared public was taken as public in the check of another of its name, which was
//!   reported constant time where it branched on it; and a secret given to the function of
//!   external linkage was accepted for the marks of a static one of another unit.
//!
//! * The value of an earlier call of a function that writes no memory, taken for a later
//!   call with the same arguments: the earlier call has to be one of the same function.
//!   No wrong result was found for this one (the tests keep the outcome that was right
//!   before and after).
//!
//! * The attributes of one declarator of a list, which the parser kept for the declarators
//!   after it: `unsigned s1 SECRET, s2 PUBLIC;` declared `s2` both, which is an error.
//!
//! The images are kept as their bytes (GCC 16.2.1, `-mcpu=cortex-m4 -mthumb -Os`, linked at
//! 0x8000, the listings beside them), so the tests need no compiler; the one test that
//! needs a call of a function the image does not have builds a relocatable object, and is
//! skipped without `arm-none-eabi-gcc`.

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

/// The units, read for `image`.
fn parse(image: &Image, units: &[&str]) -> cverif::c::ast::Program {
    let files: Vec<PathBuf> = units.iter().map(|u| corpus(u)).collect();
    let mut copts = cverif::c::Options::for_image(image).with_target(image);
    copts.include_dirs.push(root().join("include"));
    cverif::c::parse_files(&files, &copts).expect("parse the units")
}

/// The units compiled by `arm-none-eabi-gcc` and linked into one relocatable object, in
/// which a call of a function that no unit defines stays a call of an external function.
/// `None` where the compiler is not installed.
fn relocatable(tag: &str, units: &[&str]) -> Option<Image> {
    use std::process::Command;
    let has = |tool: &str| {
        Command::new(tool)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !has("arm-none-eabi-gcc") || !has("arm-none-eabi-ld") {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("cverif-name-facts-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory for the objects");
    let mut objects = Vec::new();
    for u in units {
        let o = dir.join(format!("{u}.o"));
        let done = Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m4", "-mthumb", "-Os", "-ffreestanding", "-c", "-I"])
            .arg(root().join("include"))
            .arg(corpus(u))
            .arg("-o")
            .arg(&o)
            .status()
            .expect("run the compiler");
        assert!(done.success(), "{u} does not compile");
        objects.push(o);
    }
    let all = dir.join("all.o");
    let done = Command::new("arm-none-eabi-ld")
        .arg("-r")
        .args(&objects)
        .arg("-o")
        .arg(&all)
        .status()
        .expect("run the linker");
    assert!(done.success(), "the units do not link");
    let bytes = std::fs::read(&all).expect("read the object");
    let _ = std::fs::remove_dir_all(&dir);
    let mut image = Image::from_elf(&bytes).expect("load the object");
    image.profile = image.profile.declared(Some("cortex-m4"), None).expect("a known core");
    Some(image)
}

fn verify_units_with(image: &Image, units: &[&str], ct: &cverif::ct::Options) -> Report {
    let image = image.clone();
    let ct = ct.clone();
    let units: Vec<String> = units.iter().map(|u| u.to_string()).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let units: Vec<&str> = units.iter().map(String::as_str).collect();
            let prog = parse(&image, &units);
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

/// Two versions of an object file compared without their source.  `stop_a.c` has a static
/// `die` that does not return (its code loops for ever, which the comparison finds);
/// `ext_old.c` and `ext_new.c` call the function of external linkage `die`, which the
/// object does not define, and return `x + 7` and `x + 8` after it.  That a function does
/// not return was kept by the name the functions are paired under, and the external
/// function had the name: the comparison stopped at its call, `EQUIVALENT after_e`.
#[test]
fn a_call_of_an_external_function_is_not_one_of_the_static_function_that_does_not_return() {
    use cverif::bindiff::{Options, Verdict, compare};
    let (Some(old), Some(new)) = (
        relocatable("old", &["stop_a.c", "ext_old.c"]),
        relocatable("new", &["stop_a.c", "ext_new.c"]),
    ) else {
        return;
    };
    let mut opts = Options::default();
    opts.verify.jobs = 2;
    let c = compare(&old, &new, None, &opts);
    let of = |name: &str| {
        (c.funcs.iter())
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name} missing: {:?}", c.funcs))
    };
    assert!(
        matches!(&of("after_e").verdict, Verdict::MayDiffer(d) | Verdict::Different(d) if d.contains("r0 at return")),
        "{:?}",
        of("after_e")
    );
    // The function that calls the static one is the same code in both, and is found so.
    assert_eq!(of("guard_a").verdict, Verdict::Equivalent, "{:?}", of("guard_a"));
}

// ----- the constant-time marks ---------------------------------------------------------------

/// `pub_a.c` then `pub_b.c`, with the data of `pub_b.c` after the code (`-Tdata=0x8040
/// -Tbss=0x8044`):
///
/// ```text
/// 8000 <use_a>:     684a 6880 4050 4770
/// 8008 <h_curve>:   6903        ldr  r3, [r0, #16]      ; pub_b.c's: cv->a
///                   b11b        cbz  r3, 8014
///                   680b 6840 4418 4770
///                   684b 6880 4058 4770
/// 801c <h_unknown>: 4b02 7802 681b 601a 4770 bf00 .word 0x8040
/// 802c <top_b>:     b538 4605 460c
///                   f7ff fff3   bl   801c <h_unknown>
///                   4629 4620 e8bd 4038
///                   e7e3        b.n  8008 <h_curve>
/// 8040 <g_dest>:    .word 0x8044
/// ```
const PUB_AB: &[u16] = &[
    0x684a, 0x6880, 0x4050, 0x4770, 0x6903, 0xb11b, 0x680b, 0x6840, 0x4418, 0x4770, 0x684b, 0x6880, 0x4058, 0x4770,
    0x4b02, 0x7802, 0x681b, 0x601a, 0x4770, 0xbf00, 0x8040, 0x0000, 0xb538, 0x4605, 0x460c, 0xf7ff, 0xfff3, 0x4629,
    0x4620, 0xe8bd, 0x4038, 0xe7e3, 0x8044, 0x0000,
];

const PUB_AB_SYMBOLS: &str = "\
00008000 00000008 T use_a
00008008 00000014 t h_curve
0000801c 00000010 T h_unknown
0000802c 00000014 T top_b
00008040 00000004 D g_dest
00008044 00000004 B g_sink
";

/// The memory a parameter is declared to point to public is an assumption of the function
/// that declares it.  `pub_a.c` has a static `h_curve` whose first parameter is `PUBLIC`
/// (inline in its caller); `pub_b.c` has a static `h_curve` that declares nothing and
/// branches on what its first parameter points to, called after a function that may have
/// left the secrets anywhere.  Read by name, the declaration of the first was the second's:
/// `PROVED h_curve [constant time, assuming public: h_curve:*cv, checked for caller top_b]`.
/// With `pub_b.c` alone it always was the violation it is.
#[test]
fn memory_declared_public_is_declared_by_the_function() {
    for units in [["pub_a.c", "pub_b.c"], ["pub_b.c", "pub_a.c"]] {
        let r = verify_units(&image(PUB_AB, PUB_AB_SYMBOLS), &units);
        violation(
            &r,
            "h_curve",
            "the condition of the branch `cbz r3, 0x8014` depends on secrets",
        );
        violation(&r, "top_b", "gives secrets to h_curve, which is not constant time");
        assert!(
            !note(func(&r, "h_curve")).contains("assuming public"),
            "{}",
            describe(&r)
        );
        assert_eq!(func(&r, "use_a").status, Status::Proved, "{}", describe(&r));
    }
    // Said of the name on the command line, it is said of every function of the name,
    // which the claims then name: the assumption is the person's, of both.
    let mut ct = cverif::ct::Options::default();
    ct.public.push("h_curve:*cv".into());
    let r = verify_units_with(&image(PUB_AB, PUB_AB_SYMBOLS), &["pub_a.c", "pub_b.c"], &ct);
    for name in ["h_curve", "top_b"] {
        let f = func(&r, name);
        assert!(
            f.status == Status::Proved && claim(f) == "proved" && note(f).contains("assuming public: h_curve:*cv"),
            "{name}\n{}",
            describe(&r)
        );
    }
}

/// `mark_c.c`, `mark_d.c` and `mark_e.c` (whose source the tests do not give):
///
/// ```text
/// 8000 <mix>:    4048 4770              ; mark_c.c's, static: k ^ n
/// 8004 <use_c>:  e7fc
/// 8006 <top_d>:  b508 2101
///                f000 f803   bl   8014 <mix>
///                3001 bd08 0000
/// 8014 <mix>:    4b02 f000 000f 5c18 4408 4770 .word 0x8024   ; mark_e.c's: tab[k & 15] + n
/// 8024 <tab>
/// ```
const MARK_CDE: &[u16] = &[
    0x4048, 0x4770, 0xe7fc, 0xb508, 0x2101, 0xf000, 0xf803, 0x3001, 0xbd08, 0x0000, 0x4b02, 0xf000, 0x000f, 0x5c18,
    0x4408, 0x4770, 0x8024, 0x0000, 0x0103, 0x0104, 0x0905, 0x0602, 0x0305, 0x0805, 0x0709, 0x0309,
];

const MARK_CDE_SYMBOLS: &str = "\
00008000 00000004 t mix
00008004 00000002 T use_c
00008006 0000000c T top_d
00008014 00000010 T mix
00008024 00000010 R tab
";

/// The marks of a static function are not those of the function of external linkage of its
/// name.  `mark_c.c` has a static `mix` marked constant time for its first parameter;
/// `mark_d.c` gives a secret to the external `mix`, which nobody marked and whose code
/// loads from an address made of it.  Read by name, the call was one of a marked function:
/// `PROVED top_d [constant time]`.  Nothing is read under a name whose functions do not
/// carry the same marks: the caller is not constant time, and the marked function says
/// that it was not checked.
#[test]
fn the_marks_of_a_static_function_are_not_the_external_function_s() {
    let refused = |f: &FuncReport, r: &Report| {
        assert!(
            matches!(f.status, Status::Inconclusive(_))
                && claim(f) == "inconclusive"
                && note(f).contains("2 functions named mix whose constant-time marks are not the same"),
            "{}",
            describe(r)
        );
    };
    // The whole image: the external function's code is there, and is no function of the
    // sources.
    for units in [["mark_c.c", "mark_d.c"], ["mark_d.c", "mark_c.c"]] {
        let r = verify_units(&image(MARK_CDE, MARK_CDE_SYMBOLS), &units);
        refused(func_at(&r, 0x8000), &r);
        let f = func(&r, "top_d");
        assert!(
            !matches!(f.status, Status::Proved | Status::Bounded(_)) && claim(f) != "proved",
            "{}",
            describe(&r)
        );
    }
    // The two units as an object file, where the call is one of an external function.
    let Some(object) = relocatable("mark", &["mark_c.c", "mark_d.c"]) else {
        return;
    };
    for units in [["mark_c.c", "mark_d.c"], ["mark_d.c", "mark_c.c"]] {
        let r = verify_units(&object, &units);
        violation(&r, "top_d", "argument 1 of the call to mix depends on secrets");
        refused(func(&r, "mix"), &r);
    }
}

/// A name on the command line names every function of the name, and what it says has to be
/// sayable of each: of two functions of a name it is never the first one's alone.
#[test]
fn a_name_on_the_command_line_names_every_function_of_the_name() {
    let image = image(MARK_CDE, MARK_CDE_SYMBOLS);
    let prog = parse(&image, &["mark_c.c", "mark_d.c"]);
    let said = |funcs: &[(&str, &[&str])], public: &[&str]| {
        let mut ct = cverif::ct::Options::default();
        for (f, params) in funcs {
            ct.funcs
                .push((f.to_string(), params.iter().map(|p| p.to_string()).collect()));
        }
        ct.public.extend(public.iter().map(|p| p.to_string()));
        cverif::ct::validate(&prog, &ct)
    };
    // (The declaration of mark_d.c is of a function without a definition: its parameters
    // have no names to be named by.)
    let e = said(&[("mix", &["k"])], &[]).unwrap_err();
    assert!(
        e.contains("no parameter k") && e.contains("one of 2 of that name"),
        "{e}"
    );
    assert_eq!(said(&[("mix", &["0"])], &[]), Ok(()));
    assert_eq!(said(&[("mix", &[])], &[]), Ok(()));
    let e = said(&[], &["mix:*0"]).unwrap_err();
    assert!(
        e.contains("is not a pointer") && e.contains("one of 2 of that name"),
        "{e}"
    );
    // One function of the name: as before.
    let e = said(&[("top_d", &["k"])], &[]).unwrap_err();
    assert_eq!(e, "--constant-time top_d: no parameter k");
    assert_eq!(said(&[("top_d", &["key"])], &[]), Ok(()));
}

/// `blend_a.c` then `blend_b.c`, which include `blend.h`:
///
/// ```text
/// 8000 <blend>:  ea81 00c0 4770
/// 8006 <top_ba>: b508 2101 f7ff fff9 3001 bd08
/// 8012 <blend>:  ea81 00c0 4770
/// 8018 <top_bb>: b508 2102 f7ff fff9 3801 bd08
/// ```
const BLEND_AB: &[u16] = &[
    0xea81, 0x00c0, 0x4770, 0xb508, 0x2101, 0xf7ff, 0xfff9, 0x3001, 0xbd08, 0xea81, 0x00c0, 0x4770, 0xb508, 0x2102,
    0xf7ff, 0xfff9, 0x3801, 0xbd08,
];

const BLEND_AB_SYMBOLS: &str = "\
00008000 00000006 t blend
00008006 0000000c T top_ba
00008012 00000006 t blend
00008018 0000000c T top_bb
";

/// A static function of a header, marked constant time, is a function of every unit that
/// includes it, and they all carry the same marks: each is checked under them, and each
/// caller that gives its own a secret rests on them, as before.
#[test]
fn the_static_functions_of_a_header_carry_the_same_marks() {
    for units in [["blend_a.c", "blend_b.c"], ["blend_b.c", "blend_a.c"]] {
        let r = verify_units(&image(BLEND_AB, BLEND_AB_SYMBOLS), &units);
        for f in [
            func_at(&r, 0x8000),
            func_at(&r, 0x8012),
            func(&r, "top_ba"),
            func(&r, "top_bb"),
        ] {
            assert!(
                f.status == Status::Proved && claim(f) == "proved",
                "{}\n{}",
                f.name,
                describe(&r)
            );
        }
    }
}

// ----- the value of an earlier call ------------------------------------------------------------

/// `pure_x.c` then `pure_y.c`, written by hand (the two `get` at 0x8000 and 0x8020):
///
/// ```text
/// 8000 <get>:   3001 4770                ; pure_x.c's: a + 1
/// 8004 <top>:   b570 4605 460e
///               f7ff fff9   bl   8000 <get>
///               4604        mov  r4, r0
///               b10e        cbz  r6, 8016
///               4628 e000   mov  r0, r5 ; b 8018
///               1c68        adds r0, r5, #1
///               f000 f80a   bl   8030 <other>
///               4420 bd70
/// 8020 <get>:   4b02 4298 bf0c 2007 3001 4770 .word 0x5eed1234   ; pure_y.c's
/// 8030 <other>: b508 f7ff fff5 f080 0005 bd08
/// ```
const PURE_XY: &[u16] = &[
    0x3001, 0x4770, 0xb570, 0x4605, 0x460e, 0xf7ff, 0xfff9, 0x4604, 0xb10e, 0x4628, 0xe000, 0x1c68, 0xf000, 0xf80a,
    0x4420, 0xbd70, 0x4b02, 0x4298, 0xbf0c, 0x2007, 0x3001, 0x4770, 0x1234, 0x5eed, 0xb508, 0xf7ff, 0xfff5, 0xf080,
    0x0005, 0xbd08,
];

const PURE_XY_SYMBOLS: &str = "\
00008000 00000004 t get
00008004 0000001c T top
00008020 00000010 t get
00008030 0000000c T other
";

/// The same where, for `c` not zero, `top` takes `get(a) ^ 5` of its own unit's `get` for
/// `other(a)`, which is `get(a) ^ 5` of the `get` of `pure_y.c`: the two differ for one
/// argument only (`get` at 0x8024, `other` at 0x8034).
///
/// ```text
/// 8010:         b116        cbz  r6, 8018
///               f084 0005   eor.w r0, r4, #5
///               e002        b.n  801e
///               1c68        adds r0, r5, #1
///               f000 f80b   bl   8034 <other>
/// 801e:         4420 bd70 0000
/// ```
const PURE_XY_TAKEN: &[u16] = &[
    0x3001, 0x4770, 0xb570, 0x4605, 0x460e, 0xf7ff, 0xfff9, 0x4604, 0xb116, 0xf084, 0x0005, 0xe002, 0x1c68, 0xf000,
    0xf80b, 0x4420, 0xbd70, 0x0000, 0x4b02, 0x4298, 0xbf0c, 0x2007, 0x3001, 0x4770, 0x1234, 0x5eed, 0xb508, 0xf7ff,
    0xfff5, 0xf080, 0x0005, 0xbd08,
];

const PURE_XY_TAKEN_SYMBOLS: &str = "\
00008000 00000004 t get
00008004 0000001e T top
00008024 00000010 t get
00008034 0000000c T other
";

/// A call of a function that writes no memory, made again with the same arguments, has the
/// value of the first call: of the same function.  `top` calls its unit's static `get`,
/// then a function of another unit that calls that unit's own static `get` with the same
/// argument.  Code that takes the first value for the second call differs from the source
/// where the two functions do, and is reported so; the right code is proved.
#[test]
fn the_value_of_an_earlier_call_is_that_of_the_same_function() {
    for units in [["pure_x.c", "pure_y.c"], ["pure_y.c", "pure_x.c"]] {
        let r = verify_units(&image(PURE_XY, PURE_XY_SYMBOLS), &units);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
        }
        let r = verify_units(&image(PURE_XY_TAKEN, PURE_XY_TAKEN_SYMBOLS), &units);
        let f = func(&r, "top");
        assert!(
            matches!(&f.status, Status::Mismatch(d) if d.contains("r0=0x5eed1234")),
            "{}",
            describe(&r)
        );
    }
}

// ----- the attributes of the declarators of a list ----------------------------------------------

/// An attribute among the specifiers of a declaration is every declarator's; one after a
/// declarator, or before a declarator that is not the first, is that declarator's alone.
/// GCC 16.2 and clang 22 agree (measured by the binding of the symbols with `weak`, for
/// functions and for objects, and by the code of the functions with `naked` and
/// `noreturn`).  The parser kept the attributes of a declarator for those after it, the
/// marks of `cverif.h` included: `unsigned s1 SECRET, s2 PUBLIC, s3;` declared `s2` secret
/// and public, which is refused as a contradiction, and `unsigned u1, u2 PUBLIC, u3;`
/// declared `u3` public, which is an assumption nobody made.
#[test]
fn an_attribute_after_a_declarator_is_that_declarator_s() {
    let image = image(PURE_XY, PURE_XY_SYMBOLS);
    let prog = parse(&image, &["decl_list.c"]);
    let names = |set: &mut dyn Iterator<Item = &str>| {
        let mut all: Vec<String> = set.map(str::to_string).collect();
        all.sort();
        all.join(" ")
    };
    assert_eq!(names(&mut prog.naked.iter().map(|n| &**n)), "m1 m2 n1");
    assert_eq!(names(&mut prog.returns_twice.iter().map(|n| &**n)), "q1 q2 r2");
    assert_eq!(names(&mut prog.constant_time.iter().map(|n| &**n)), "c1 c3 c4");
    assert_eq!(names(&mut prog.secret_globals.iter().map(|n| &**n)), "s1 t1 t2");
    assert_eq!(names(&mut prog.public_globals.iter().map(|n| &**n)), "s2 u2");
    assert_eq!(cverif::ct::validate(&prog, &cverif::ct::Options::default()), Ok(()));
}
