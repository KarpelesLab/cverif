//! That a function does not return is a fact of that function, not of its name.
//!
//! `_Noreturn` and `__attribute__((noreturn))` say that a function shall not return to its
//! caller (C11 6.7.4p8): a path of the source ends at a call of it, and what the binary does
//! after such a call is not compared.  That was kept by name, so it was taken of every
//! function of the name:
//!
//! - a static function of one unit that returns, where another unit has a static function
//!   of the same name that does not: a caller's code after the call was not compared, and a
//!   binary wrong there was PROVED;
//! - a function declared after one that has the attribute in one declaration (`void
//!   stop(int) __attribute__((noreturn)), note(int);`), or one with a parameter, a member
//!   of its return type or an object beside it that points to a function that does not
//!   return: the attribute of another declarator was taken as its own.
//!
//! A function of external linkage is one function in every unit (C11 6.2.2p2): declared
//! `noreturn` in one unit and defined without it in another, its returning is undefined
//! for every caller.
//!
//! Each image is kept as its bytes (GCC 16.2.1 at `-Os` for a Cortex-M4, the listings beside
//! them), so the tests need no compiler.  The mutants are the same bytes with one
//! instruction changed.
//!
//! The last test is of a name alone: a call of `abort` that an object file leaves to the
//! link, in a program built as a hosted one.  It needs the compiler (an undefined symbol is
//! an object file's) and is skipped without it.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};

/// Where the images are loaded.
const BASE: u32 = 0x8000;

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/noreturn_unit")
        .join(name)
}

/// The image of the functions `funcs` one after the other: (name, whether the symbol is a
/// local one, code).
fn image(funcs: &[(&str, bool, &[u16])]) -> Image {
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

/// `funcs` with the word `at` of the function `name` changed from `from` to `to`.
fn changed<'a>(
    funcs: &[(&'a str, bool, &[u16])],
    name: &str,
    at: usize,
    (from, to): (u16, u16),
) -> Vec<(&'a str, bool, Vec<u16>)> {
    let mut out: Vec<(&str, bool, Vec<u16>)> = funcs.iter().map(|f| (f.0, f.1, f.2.to_vec())).collect();
    let f = out.iter_mut().find(|f| f.0 == name).expect("the function to change");
    assert_eq!(f.2[at], from, "{name}: the word to change");
    f.2[at] = to;
    out
}

fn verify_units(image: &Image, units: &[&str]) -> Report {
    let image = image.clone();
    let files: Vec<PathBuf> = units.iter().map(|u| corpus(u)).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let copts = cverif::c::Options::for_image(&image).with_target(&image);
            let prog = cverif::c::parse_files(&files, &copts).expect("parse the units");
            let mut opts = Options::default();
            opts.jobs = 2;
            // A work budget, not a time limit: the outcome must not depend on the machine.
            opts.work_limit = 30_000;
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {} {} {}", f.name, f.status.label(), f.status.detail()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    (r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} missing\n{}", describe(r)))
}

fn all_proved(r: &Report, n: usize) {
    assert_eq!(r.funcs.len(), n, "{}", describe(r));
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(r));
    }
}

/// `image` with one word of `name` changed is a MISMATCH of `name`.
fn differs(funcs: &[(&str, bool, &[u16])], units: &[&str], name: &str, at: usize, change: (u16, u16)) {
    let wrong = changed(funcs, name, at, change);
    let wrong: Vec<(&str, bool, &[u16])> = wrong.iter().map(|f| (f.0, f.1, &f.2[..])).collect();
    let r = verify_units(&image(&wrong), units);
    assert!(
        matches!(func(&r, name).status, Status::Mismatch(_)),
        "{name} with word {at} changed to {:#06x}\n{}",
        change.1,
        describe(&r)
    );
}

// ----- two static functions of one name ------------------------------------------------------

/// `die_a.c` and `die_b.c`: the `die` of the first does not return and is inline in its
/// caller; the `die` of the second returns and is the only function of that name in the
/// image.
///
/// ```text
/// check_a:  cmp  r1, #9
///           bls  1f
///           str  r1, [r0, #0]
/// 0:        b    0b
/// 1:        adds r0, r1, #1
///           bx   lr
/// die:      str  r1, [r0, #0]
///           bx   lr
/// check_b:  cmp  r1, #9
///           push {r3, lr}
///           bls  1f
///           bl   die
///           movs r0, #7
/// 0:        pop  {r3, pc}
/// 1:        adds r0, r1, #1
///           b    0b
/// ```
const DIE: &[(&str, bool, &[u16])] = &[
    ("check_a", false, &[0x2909, 0xd901, 0x6001, 0xe7fe, 0x1c48, 0x4770]),
    ("die", true, &[0x6001, 0x4770]),
    (
        "check_b",
        false,
        &[0x2909, 0xb508, 0xd903, 0xf7ff, 0xfff9, 0x2007, 0xbd08, 0x1c48, 0xe7fc],
    ),
];

/// A call of the static function that returns is followed by the rest of its caller,
/// though a static function of another unit has its name and does not return: the code
/// after the call is compared.  It returned 8 for 7, and `x + 1`, and was PROVED.
#[test]
fn a_static_function_that_returns_is_not_its_namesake_that_does_not() {
    let units = ["die_a.c", "die_b.c"];
    all_proved(&verify_units(&image(DIE), &units), 3);
    // (`movs r0, #8`, and `adds r0, r1, #1`, after the call.)
    differs(DIE, &units, "check_b", 5, (0x2007, 0x2008));
    differs(DIE, &units, "check_b", 5, (0x2007, 0x1c48));
    // (Whatever the order the units are given in.)
    let units = ["die_b.c", "die_a.c"];
    all_proved(&verify_units(&image(DIE), &units), 3);
    differs(DIE, &units, "check_b", 5, (0x2007, 0x2008));
}

/// `spin_a.c` and `spin_b.c`, the other way round: the `spin` that does not return is the
/// function of the image, and the one that returns is inline in its caller.
///
/// ```text
/// spin:     str  r1, [r0, #0]
/// 0:        b    0b
/// held_a:   cmp  r1, #9
///           push {r3, lr}
///           bls  1f
///           bl   spin
/// 1:        adds r0, r1, #1
///           pop  {r3, pc}
/// held_b:   cmp  r1, #9
///           itte hi
///           strhi r1, [r0, #0]
///           movhi r0, #7
///           addls r0, r1, #1
///           bx   lr
/// ```
const SPIN: &[(&str, bool, &[u16])] = &[
    ("spin", true, &[0x6001, 0xe7fe]),
    (
        "held_a",
        false,
        &[0x2909, 0xb508, 0xd901, 0xf7ff, 0xfff9, 0x1c48, 0xbd08],
    ),
    ("held_b", false, &[0x2909, 0xbf86, 0x6001, 0x2007, 0x1c48, 0x4770]),
];

/// The caller of the static function that does not return ends at its call, which is all
/// the compiler left of it there; the caller of the one that returns is its whole body.
#[test]
fn a_static_function_that_does_not_return_is_not_its_namesake_that_does() {
    let units = ["spin_a.c", "spin_b.c"];
    all_proved(&verify_units(&image(SPIN), &units), 3);
    // (`cmp r1, #8` in the first; `movhi r0, #8` in the second.)
    differs(SPIN, &units, "held_a", 0, (0x2909, 0x2908));
    differs(SPIN, &units, "held_b", 3, (0x2007, 0x2008));
    let units = ["spin_b.c", "spin_a.c"];
    all_proved(&verify_units(&image(SPIN), &units), 3);
    differs(SPIN, &units, "held_b", 3, (0x2007, 0x2008));
}

/// `pure_a.c` and `pure_b.c`: the `scale` of the first does not return and is inline in its
/// caller; the `scale` of the second only computes a value, and the compiler calls it once
/// for the two calls of the source.
///
/// ```text
/// fail_a:   cmp  r1, #9
///           bls  1f
///           str  r1, [r0, #0]
/// 0:        b    0b
/// 1:        adds r0, r1, #1
///           bx   lr
/// scale:    muls r0, r0
///           adds r0, #3
///           bx   lr
/// twice_b:  push {r3, lr}
///           bl   scale
///           lsls r0, r0, #1
///           pop  {r3, pc}
/// ```
const PURE: &[(&str, bool, &[u16])] = &[
    ("fail_a", false, &[0x2909, 0xd901, 0x6001, 0xe7fe, 0x1c48, 0x4770]),
    ("scale", true, &[0x4340, 0x3003, 0x4770]),
    ("twice_b", false, &[0xb508, 0xf7ff, 0xfffa, 0x0040, 0xbd08]),
];

/// What the caller does with the value of the static function that returns is compared:
/// four times the value for twice was PROVED, the path ended at the first call.  And the
/// function is still one that only computes a value, called once for two calls.
#[test]
fn a_static_function_that_computes_is_not_its_namesake_that_does_not_return() {
    let units = ["pure_a.c", "pure_b.c"];
    all_proved(&verify_units(&image(PURE), &units), 3);
    // (`lsls r0, r0, #2` after the call.)
    differs(PURE, &units, "twice_b", 3, (0x0040, 0x0080));
}

// ----- one function of external linkage, declared differently in two units -------------------

/// `mixed_a.c` and `mixed_b.c`: `halt` is declared `noreturn` where it is called and
/// defined without it; `park` is defined `noreturn` and called through a declaration
/// without it.
///
/// ```text
/// halts:    cmp  r1, #9
///           push {r3, lr}
///           bls  1f
///           bl   halt
/// 1:        adds r0, r1, #1
///           pop  {r3, pc}
/// parks:    cmp  r1, #9
///           push {r3, lr}
///           bls  1f
///           bl   park
///           movs r0, #7
/// 0:        pop  {r3, pc}
/// 1:        adds r0, r1, #1
///           b    0b
/// halt:     str  r1, [r0, #0]
///           bx   lr
/// park:     str  r1, [r0, #0]
/// 0:        b    0b
/// ```
const MIXED: &[(&str, bool, &[u16])] = &[
    (
        "halts",
        false,
        &[0x2909, 0xb508, 0xd901, 0xf000, 0xf80b, 0x1c48, 0xbd08],
    ),
    (
        "parks",
        false,
        &[0x2909, 0xb508, 0xd903, 0xf000, 0xf806, 0x2007, 0xbd08, 0x1c48, 0xe7fc],
    ),
    ("halt", false, &[0x6001, 0x4770]),
    ("park", false, &[0x6001, 0xe7fe]),
];

/// A function of external linkage is the same function in every unit, and what one unit
/// declares of it holds of it.  The caller that was told `halt` does not return has no code
/// after the call, and is proved though the definition returns: its returning is undefined
/// (C11 6.7.4p8).  The caller that was not told of `park` has code after the call, which no
/// defined execution reaches.  Each definition is its own source's code, and what comes
/// before the calls is compared.
#[test]
fn a_function_of_external_linkage_is_one_function_in_every_unit() {
    for units in [["mixed_a.c", "mixed_b.c"], ["mixed_b.c", "mixed_a.c"]] {
        all_proved(&verify_units(&image(MIXED), &units), 4);
        // (`cmp r1, #8` in each caller; `bx lr` for the loop of `park`.)
        differs(MIXED, &units, "halts", 0, (0x2909, 0x2908));
        differs(MIXED, &units, "parks", 0, (0x2909, 0x2908));
        differs(MIXED, &units, "park", 1, (0xe7fe, 0x4770));
    }
}

// ----- which declarator the attribute is written on ------------------------------------------

/// A caller that goes on after its call, at `bl` + 8 from its start:
/// `cmp r0, #9; push {r3, lr}; bls 1f; bl callee; movs r0, #7; 0: pop {r3, pc};
/// 1: adds r0, #1; b 0b`.
const fn goes_on(bl: u16) -> [u16; 9] {
    [0x2809, 0xb508, 0xd903, 0xf000, bl, 0x2007, 0xbd08, 0x3001, 0xe7fc]
}

/// A caller that ends at its call: `cmp r0, #9; push {r3, lr}; bls 1f; bl callee;
/// 1: adds r0, #1; pop {r3, pc}`.
const fn ends(bl: u16) -> [u16; 7] {
    [0x2809, 0xb508, 0xd901, 0xf000, bl, 0x3001, 0xbd08]
}

/// `where.c` as GCC builds it: the callers of `note`, `run`, `emit`, `ops_of`, `first` and
/// `third` go on after the call, those of `stop`, `second`, `both_a` and `both_b` end at
/// it.  (`after_run` passes two arguments: `mov r1, r0; movs r0, #0` before the call.)  The
/// functions called are not the program's: each is a `bx lr` here.
const WHERE: &[(&str, bool, &[u16])] = &[
    ("after_note", false, &goes_on(0xf850)),
    (
        "after_run",
        false,
        &[
            0x2809, 0xb508, 0xd905, 0x4601, 0x2000, 0xf000, 0xf846, 0x2007, 0xbd08, 0x3001, 0xe7fc,
        ],
    ),
    ("after_emit", false, &goes_on(0xf83e)),
    ("after_ops", false, &goes_on(0xf836)),
    ("after_first", false, &goes_on(0xf82e)),
    ("after_third", false, &goes_on(0xf827)),
    ("after_stop", false, &ends(0xf817)),
    ("after_second", false, &ends(0xf816)),
    ("after_both_a", false, &ends(0xf811)),
    ("after_both_b", false, &ends(0xf80b)),
    ("stop", false, &[0x4770]),
    ("note", false, &[0x4770]),
    ("run", false, &[0x4770]),
    ("emit", false, &[0x4770]),
    ("ops_of", false, &[0x4770]),
    ("first", false, &[0x4770]),
    ("second", false, &[0x4770]),
    ("third", false, &[0x4770]),
    ("both_a", false, &[0x4770]),
    ("both_b", false, &[0x4770]),
];

/// `noreturn` is of the function whose declarator it is written before or after, and of
/// every function of a declaration that has it among its specifiers.  The declarator after
/// one that has it, a function with a parameter or a return type that points to such a
/// function, and a function declared beside such a pointer return: what follows their
/// calls is compared (each returned 8 for 7 and was PROVED, but `first`'s caller).
#[test]
fn noreturn_is_of_the_declarator_it_is_written_on() {
    let units = ["where.c"];
    let r = verify_units(&image(WHERE), &units);
    assert_eq!(r.funcs.len(), 10, "{}", describe(&r));
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
    // (`movs r0, #8` after the call.)
    for name in ["after_note", "after_emit", "after_ops", "after_first", "after_third"] {
        differs(WHERE, &units, name, 5, (0x2007, 0x2008));
    }
    differs(WHERE, &units, "after_run", 7, (0x2007, 0x2008));
    // (Those that end at the call are compared up to it: `cmp r0, #8`.)
    for name in ["after_stop", "after_second", "after_both_a", "after_both_b"] {
        differs(WHERE, &units, name, 0, (0x2809, 0x2808));
    }
}

/// The same read from the declarations alone, in more forms: which names the program takes
/// as declared `noreturn`.  (GCC 16 and clang 22 leave out what follows a call of each of
/// the first group and keep it for each of the second, but for the two noted.)
#[test]
fn the_declarations_that_say_noreturn() {
    let source = r#"
void (*get_ptr(void))(void) __attribute__((noreturn));
__attribute__((noreturn)) void (*get_spec(void))(void);
char * __attribute__((noreturn)) before_name(void);
void (__attribute__((noreturn)) in_parens)(void);
_Noreturn void std_a(void), std_b(void);
__attribute__((noreturn)) extern void (*hook)(void), beside_hook(void);
[[noreturn]] void c23(void);
[[gnu::noreturn]] void c23_gnu(void);

void (* __attribute__((noreturn)) returns_ptr(void))(void);
typedef void fatal_t(void) __attribute__((noreturn));
fatal_t by_typedef;
void takes(void (*cb)(void) __attribute__((noreturn)));
struct with { void (*fatal)(void) __attribute__((noreturn)); } *gives(void);
int (*sized(void))[sizeof(void (__attribute__((noreturn)) *)(void))];
void old_style(cb) void (*cb)(void) __attribute__((noreturn)); { }
void plain(void);
"#;
    let image = image(&[("plain", false, &[0x4770])]);
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_text("decls.c", source, &copts).expect("parse C");
    for name in [
        "get_ptr",
        "get_spec",
        "before_name",
        "in_parens",
        "std_a",
        "std_b",
        "beside_hook",
        "c23",
        "c23_gnu",
    ] {
        assert!(prog.noreturn.contains(name), "{name} is declared noreturn");
    }
    // (`returns_ptr`: GCC gives the attribute to the function declared, clang to the
    // function its result points to; read as clang does, which compares more.
    // `by_typedef`: clang gives the function the typedef's attribute, GCC ignores it.)
    for name in [
        "returns_ptr",
        "by_typedef",
        "takes",
        "gives",
        "sized",
        "old_style",
        "plain",
    ] {
        assert!(!prog.noreturn.contains(name), "{name} is not declared noreturn");
    }
}

// ----- a library function that does not return, left to the link ----------------------------

/// `image` against `source`, read as a hosted program, a freestanding one, or one of which
/// nothing says which it is.
fn verify_source(image: &Image, source: &str, hosted: Option<bool>) -> Report {
    let mut copts = cverif::c::Options::for_image(image);
    copts.hosted = hosted;
    let prog = cverif::c::parse_text("left.c", source, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 2;
    opts.work_limit = 30_000;
    verify(&prog, image, &opts)
}

/// The object GCC makes of `text` with `flags`, or None without the compiler.
fn object(name: &str, text: &str, flags: &[&str]) -> Option<Image> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("noreturn_unit");
    std::fs::create_dir_all(&dir).unwrap();
    let (src, obj) = (dir.join(format!("{name}.c")), dir.join(format!("{name}.o")));
    std::fs::write(&src, text).unwrap();
    let mut cmd = std::process::Command::new("arm-none-eabi-gcc");
    cmd.args(["-mthumb", "-mcpu=cortex-m4", "-Os", "-w", "-c"]).args(flags);
    cmd.arg(&src).arg("-o").arg(&obj);
    toolchain::compile_or_skip(&mut cmd, "a call of abort an object file leaves to the link")?;
    Some(Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF"))
}

/// `abort` is declared without `noreturn` and the object only refers to it.  A hosted
/// compiler takes the call for its built-in's and leaves out what follows it; read as a
/// call of an unknown function, after which the source returns its zero, that was a
/// MISMATCH in a program said to be hosted too.  The difference is now looked at again
/// with the call read as the library's, which does not return (C11 7.22.4.1): it is gone,
/// and nothing is proved, the code of `abort` not being there.  It stays a difference in a
/// freestanding program, whose compiler keeps what follows the call, and code that differs
/// before the call differs in every reading.
#[test]
fn a_hosted_call_of_abort_left_to_the_link_is_no_difference() {
    const SOURCE: &str = "void abort(void);\nint g(int x) { if (!x) abort(); return x; }\n";
    let Some(hosted_build) = object("left_hosted", SOURCE, &[]) else {
        return;
    };
    let as_freestanding = verify_source(&hosted_build, SOURCE, Some(false));
    if func(&as_freestanding, "g").status == Status::Proved {
        // (This compiler kept what follows the call: its code is the source in every
        // reading, and there is nothing to show.)
        eprintln!("skipped: the compiler does not take a call of abort for one that does not return");
        return;
    }
    assert!(
        matches!(func(&as_freestanding, "g").status, Status::Mismatch(_)),
        "{}",
        describe(&as_freestanding)
    );
    for hosted in [Some(true), None] {
        let r = verify_source(&hosted_build, SOURCE, hosted);
        assert!(
            matches!(&func(&r, "g").status, Status::Inconclusive(why)
                if why.contains("what the C library promises of abort")),
            "{hosted:?}\n{}",
            describe(&r)
        );
    }
    // (Built as a freestanding program, the code has what follows the call.)
    if let Some(freestanding_build) = object("left_freestanding", SOURCE, &["-ffreestanding"]) {
        for hosted in [Some(true), Some(false), None] {
            let r = verify_source(&freestanding_build, SOURCE, hosted);
            assert_eq!(func(&r, "g").status, Status::Proved, "{hosted:?}\n{}", describe(&r));
        }
    }
    // (Another function before the call: `x == 1` aborts.)
    let wrong = SOURCE.replace("if (!x)", "if (x == 1)");
    assert_ne!(wrong, SOURCE);
    if let Some(wrong) = object("left_wrong", &wrong, &[]) {
        for hosted in [Some(true), Some(false), None] {
            let r = verify_source(&wrong, SOURCE, hosted);
            assert!(
                matches!(func(&r, "g").status, Status::Mismatch(_)),
                "{hosted:?}\n{}",
                describe(&r)
            );
        }
    }
}
