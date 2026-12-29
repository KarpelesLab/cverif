//! The type of a C expression is the one its compiler gives it.
//!
//! A type decides a value wherever it is asked (`_Generic`, `sizeof`,
//! `__builtin_types_compatible_p`) and wherever it chooses the arithmetic (`x > 0` of an
//! unsigned `x`, `x - 8 < 0` of a promoted one).  Each case here was read with another type
//! than the compiler's: the binary the compiler makes was a MISMATCH, and a binary computing
//! with cverif's type was PROVED.
//!
//! - a constant: the suffix `l`, an octal or hexadecimal form, and the prefix of a character
//!   constant choose its type (C11 6.4.4.1p5, 6.4.4.4p11);
//! - a built-in: its result has the type of its prototype (`long` for `__builtin_labs`);
//! - types the model of the program reads alike and C does not: `const int *` and `int *`,
//!   plain `char` and `unsigned char`, `long double` and `double`, two enumerated types.
//!   They are told apart where the type was followed from its declaration, and the question
//!   is refused where it was not;
//! - a bit-field: its value promotes by its width, and its own type is the compiler's
//!   choice (GCC: a type no name stands for; clang: the declared type).
//!
//! Each test has the two directions: the compiler's binary is proved, and the binary built
//! with `WRONG` (what cverif used to compute) is not.  Where GCC and clang differ, a unit
//! whose compiler is not known is refused, and the same binary read as clang's is a
//! MISMATCH where the two differ: the rule for clang is tested without a clang.
//!
//! The corpus is `tests/corpus/expr_types`.  The tests need the ARM compiler and are skipped
//! without it.  They rest on what the functions return, not on the code GCC makes.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const CC: &str = "arm-none-eabi-gcc";
const FLAGS: &[&str] = &[
    "-mcpu=cortex-m4",
    "-mthumb",
    "-Os",
    "-std=c11",
    "-w",
    "-ffunction-sections",
];
const WHAT: &str = "the tests of the types of expressions";
/// With its debug information, which names GCC as its compiler.
const GCC: &[&str] = &["-g"];
/// Nothing in the image names the compiler of the unit.
const UNKNOWN: &[&str] = &["-g0", "-fno-ident"];
/// The compiler `--compiler` names for a unit without a record.
const CLANG: Option<&str> = Some("clang-18.1.0");

fn corpus(f: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/expr_types")
        .join(f)
}

/// Compiles the unit with these flags and links it: the image.  None, after a `skipping`
/// line, where the toolchain is absent.
fn build(file: &str, flags: &[&str], wrong: bool) -> Option<Vec<u8>> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("expr_types");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!("{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
    let o = dir.join(format!("{uniq}-{file}.o"));
    let mut cmd = Command::new(CC);
    cmd.args(FLAGS).args(flags);
    if wrong {
        cmd.arg("-DWRONG");
    }
    cmd.arg("-c").arg(corpus(file)).arg("-o").arg(&o);
    toolchain::compile_or_skip(&mut cmd, WHAT)?;
    let elf = dir.join(format!("{uniq}.elf"));
    let mut cmd = Command::new(CC);
    cmd.args(FLAGS)
        .args(["-nostartfiles", "-nostdlib", "-Wl,-e,main"])
        .arg(&o)
        .arg("-o")
        .arg(&elf);
    toolchain::run_or_skip(&mut cmd, WHAT)?;
    let bytes = std::fs::read(&elf).unwrap();
    for f in [&o, &elf] {
        let _ = std::fs::remove_file(f);
    }
    Some(bytes)
}

/// Verifies the image against the unit as written (without `WRONG`), with the compiler of
/// a unit that has no record named where given (`--compiler`).
fn check(elf: &[u8], file: &str, compiler: Option<&str>) -> Report {
    let image = cverif::inputs::load(elf, 0, &[], &[], None).expect("load the image");
    let mut copts = cverif::c::Options::for_image(&image);
    copts.compiler = compiler.map(|c| cverif::c::target::Compiler::parse(c).expect("a compiler"));
    let prog = cverif::c::parse_files(&[corpus(file)], &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 2;
    verify(&prog, &image, &opts)
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    let all: Vec<&FuncReport> = r.funcs.iter().filter(|f| f.name == name).collect();
    match all[..] {
        [f] => f,
        _ => panic!("{name}: {} results", all.len()),
    }
}

#[track_caller]
fn expect_proved(r: &Report, names: &[&str], what: &str) {
    for name in names {
        assert_eq!(func(r, name).status, Status::Proved, "{what}: {name}");
    }
}

#[track_caller]
fn expect_mismatch(r: &Report, names: &[&str], what: &str) {
    for name in names {
        let f = func(r, name);
        assert!(
            matches!(f.status, Status::Mismatch(_)),
            "{what}: {name}: {:?}",
            f.status
        );
    }
}

/// Every one of these functions is refused, for a reason that has all of `has`.
#[track_caller]
fn expect_refused(r: &Report, names: &[&str], has: &[&str], what: &str) {
    for name in names {
        let Status::Unsupported(why) = &func(r, name).status else {
            panic!("{what}: {name}: {:?}", func(r, name).status);
        };
        for h in has {
            assert!(why.contains(h), "{what}: {name}: {why}");
        }
    }
}

/// The two directions for a unit GCC built with its record: the functions `fixed`, read
/// with another type before, are proved against the compiler's binary and are a MISMATCH
/// against the one built with `WRONG`; the functions `same` are proved against both.
#[track_caller]
fn both_directions(file: &str, fixed: &[&str], same: &[&str]) -> Option<()> {
    let elf = build(file, GCC, false)?;
    let r = check(&elf, file, None);
    expect_proved(&r, fixed, "the compiler's binary");
    expect_proved(&r, same, "the compiler's binary");
    let elf = build(file, GCC, true)?;
    let r = check(&elf, file, None);
    expect_mismatch(&r, fixed, "the binary computing with another type");
    expect_proved(&r, same, "the binary computing with another type");
    Some(())
}

const NOT_KEPT: &str = "depends on what is not followed";
const NAME_IT: &str = "--compiler";

/// `1L` is a `long`, `0x80000000L` an `unsigned long`, `L'\xffffffff'` an unsigned
/// `wchar_t` and `u'a'` a `char16_t` of two bytes.
#[test]
fn a_constant_has_the_type_of_its_suffix_form_and_prefix() {
    let fixed = ["suffix_l", "suffix_ul", "hex_l", "wide", "c16", "c32"];
    let same = ["decimal", "c16_minus", "wide_t", "c32_t", "above"];
    both_directions("consts.c", &fixed, &same);
}

/// Where GCC and clang give a constant two types (`U'a'`, a decimal constant above
/// LLONG_MAX), the unit's compiler decides: one that is not known is refused, and GCC's
/// binary is no proof of the unit read as clang's.
#[test]
fn a_constant_typed_by_the_compiler_needs_the_compiler() {
    let Some(elf) = build("consts.c", UNKNOWN, false) else {
        return;
    };
    let r = check(&elf, "consts.c", None);
    expect_refused(&r, &["above"], &["LLONG_MAX", NAME_IT], "no compiler known");
    expect_proved(&r, &["wide", "c16", "c32", "c16_minus"], "no compiler known");
    let r = check(&elf, "consts.c", CLANG);
    expect_mismatch(&r, &["c32_t", "above"], "GCC's binary read as clang's");
    expect_proved(
        &r,
        &["suffix_l", "suffix_ul", "hex_l", "wide", "c16", "c32"],
        "read as clang's",
    );
}

/// `__builtin_labs` returns a `long`, `__builtin_bswap32` a `uint32_t`, `__builtin_inf()`
/// is a `double` and an overflow predicate a `_Bool`.
#[test]
fn a_built_in_has_the_result_type_of_its_prototype() {
    let fixed = ["labs_t", "bswap_t", "inf_size", "overflow_t"];
    if both_directions("builtins.c", &fixed, &[]).is_none() {
        return;
    }
    // (`uint32_t` is `unsigned int` to clang.)
    let Some(elf) = build("builtins.c", UNKNOWN, false) else {
        return;
    };
    let r = check(&elf, "builtins.c", CLANG);
    expect_mismatch(&r, &["bswap_t"], "GCC's binary read as clang's");
    expect_proved(&r, &["labs_t", "inf_size", "overflow_t"], "read as clang's");
}

/// `const int *` is not `int *`, plain `char` not `unsigned char`, `long double` not
/// `double`; an array of unknown size is compatible with one of three elements and a
/// function without a prototype with one that takes nothing.
#[test]
fn types_the_model_reads_alike_are_told_apart() {
    let fixed = [
        "pc",
        "same",
        "plain",
        "ld",
        "str",
        "member",
        "addr",
        "idx",
        "call",
        "proto",
        "bound",
        "param",
        "local_static",
        "alike",
    ];
    both_directions("quals.c", &fixed, &["through", "only"]);
}

/// Where the type was not followed (a conditional expression of two pointers), or cannot
/// be (which enumerated type), the question is refused, and so is an association with a
/// qualified type, which compilers of two ages answer differently.
#[test]
fn a_question_about_a_type_that_was_not_followed_is_refused() {
    let Some(elf) = build("quals.c", GCC, false) else {
        return;
    };
    let r = check(&elf, "quals.c", None);
    expect_refused(&r, &["unfollowed"], &["_Generic", NOT_KEPT, "`const`"], "not followed");
    expect_refused(
        &r,
        &["bracket"],
        &["_Generic", NOT_KEPT],
        "a qualifier between the brackets",
    );
    expect_refused(
        &r,
        &["enums"],
        &["__builtin_types_compatible_p", NOT_KEPT],
        "two enumerated types",
    );
    expect_refused(
        &r,
        &["qualified"],
        &["_Generic", "qualified"],
        "a qualified association",
    );
}

/// A `U` string is an array of `char32_t`, which is `unsigned long` to GCC and `unsigned
/// int` to clang; an `L` string under -fshort-wchar and what a `u8` string is an array of
/// are not modelled.
#[test]
fn a_string_literal_has_the_element_type_of_its_prefix() {
    let same = ["str16", "wide_size", "utf8_size"];
    if both_directions("strings.c", &["str32"], &same).is_none() {
        return;
    }
    let Some(elf) = build("strings.c", GCC, false) else {
        return;
    };
    let r = check(&elf, "strings.c", None);
    expect_refused(&r, &["utf8"], &["_Generic", NOT_KEPT], "a u8 string");
    // (The image says that `wchar_t` has two bytes: its build attributes.)
    let Some(elf) = build("strings.c", &["-g", "-fshort-wchar"], false) else {
        return;
    };
    let r = check(&elf, "strings.c", None);
    expect_refused(&r, &["wide_size"], &["-fshort-wchar"], "an L string of two-byte units");
    expect_proved(&r, &["str32", "str16", "utf8_size"], "under -fshort-wchar");
    let Some(elf) = build("strings.c", UNKNOWN, false) else {
        return;
    };
    let r = check(&elf, "strings.c", None);
    expect_refused(&r, &["str32"], &["compiler"], "no compiler known");
    let r = check(&elf, "strings.c", CLANG);
    expect_mismatch(&r, &["str32"], "GCC's binary read as clang's");
    expect_proved(&r, &["str16", "wide_size", "utf8_size"], "read as clang's");
}

/// A bit-field narrower than `int` promotes to `int` whatever it is declared with, an
/// assignment to it and its increment as well; to GCC its own type has its width
/// (`unsigned char` for 8 bits, none that `_Generic` can name for 3, of one byte);
/// `f /= -1` divides an `int`.
#[test]
fn the_value_of_a_bit_field_has_the_type_its_width_gives() {
    let fixed = [
        "generic",
        "assigned",
        "before",
        "wide",
        "size",
        "divided",
        "byte",
        "asg_size",
        "stmt_value",
    ];
    if both_directions("fields.c", &fixed, &["full", "kept", "after"]).is_none() {
        return;
    }
    let Some(elf) = build("fields.c", GCC, false) else {
        return;
    };
    let r = check(&elf, "fields.c", None);
    expect_refused(&r, &["shifted"], &["40 bits", "GCC"], "GCC's arithmetic in 40 bits");
}

/// What GCC and clang do differently with a bit-field: its type in `_Generic`, its value
/// before an increment, the width of the arithmetic on one of 40 bits.
#[test]
fn a_bit_field_typed_by_the_compiler_needs_the_compiler() {
    let Some(elf) = build("fields.c", UNKNOWN, false) else {
        return;
    };
    let r = check(&elf, "fields.c", None);
    expect_refused(
        &r,
        &["generic", "byte", "asg_size"],
        &["bit-field", NAME_IT],
        "no compiler known",
    );
    expect_refused(&r, &["after"], &["increment", NAME_IT], "no compiler known");
    expect_refused(
        &r,
        &["stmt_value"],
        &["statement expression", NAME_IT],
        "no compiler known",
    );
    expect_refused(&r, &["shifted"], &["40 bits", NAME_IT], "no compiler known");
    expect_proved(
        &r,
        &["assigned", "before", "wide", "size", "divided", "kept"],
        "no compiler known",
    );
    let r = check(&elf, "fields.c", CLANG);
    expect_mismatch(
        &r,
        &["generic", "after", "byte", "asg_size", "stmt_value"],
        "GCC's binary read as clang's",
    );
    let shifted = &func(&r, "shifted").status;
    assert!(
        !matches!(shifted, Status::Proved),
        "GCC's binary read as clang's: shifted: {shifted:?}"
    );
    expect_proved(
        &r,
        &["assigned", "before", "wide", "size", "divided", "full", "kept"],
        "read as clang's",
    );
}
