//! The difference of two pointers is the distance between them, read with its sign.
//!
//! `p - q` is defined where both point into one array object or one past its end, and is
//! then the difference of the two subscripts (C11 6.5.6p9).  An object does not wrap around
//! the end of the address space, and none is larger than `PTRDIFF_MAX` bytes (what is
//! already taken of `p + n`: GCC and clang create none, and of two pointers to bytes the
//! standard says it itself, a difference `ptrdiff_t` does not hold being undefined).  So the
//! 32 bits of the two addresses subtracted are the distance in bytes with its sign, and that
//! is what a compiler divides by the size of an element.
//!
//! clang relies on it: `(a + i) - (a + j)` is `i - j` in its code, where GCC divides the
//! difference of the addresses.  The two agree only where `a + i` and `a + j` are less than
//! 2 GiB apart, and the source was read as GCC computes it for every pair of addresses, so
//! clang's code was a `MISMATCH` on two pointers further apart than any object is long.
//!
//! Nothing of this is said of integers: a source that converts the two pointers and
//! subtracts the integers wraps, and clang's code is then a difference.
//!
//! The images are kept as bytes (clang 22 and GCC 16.2.1 for a Cortex-M4, the listings
//! beside them), so the tests run without a compiler.

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};

/// Where the images are loaded.
const BASE: u32 = 0x10000;

/// A raw image of the functions `funcs` one after the other.
fn raw(funcs: &[(&str, &[u16])]) -> Image {
    let mut bytes: Vec<u8> = Vec::new();
    let mut symbols = String::new();
    for &(name, code) in funcs {
        symbols.push_str(&format!(
            "{:08x} {:08x} T {name}\n",
            BASE + bytes.len() as u32,
            2 * code.len()
        ));
        bytes.extend(code.iter().flat_map(|w| w.to_le_bytes()));
    }
    let mut image = Image::from_raw(&bytes, BASE, &symbols).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    image
}

fn verify_text(image: &Image, source: &str) -> Report {
    let copts = cverif::c::Options::for_image(image);
    let prog = cverif::c::parse_text("diff.c", source, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 2;
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    verify(&prog, image, &opts)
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

fn proved(image: &Image, source: &str) {
    let r = verify_text(image, source);
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
}

fn differs(image: &Image, source: &str, name: &str) {
    let r = verify_text(image, source);
    assert!(
        matches!(func(&r, name).status, Status::Mismatch(_)),
        "{name}\n{}",
        describe(&r)
    );
}

/// Two elements of one array, found from two counts read from memory, the first of them
/// stepped: with elements of 4, 2, 8 and 12 bytes.
const SUMS: &str = r#"
struct s12 { int a, b, c; };
long fi(int *a, int *i, int *j) { return (a + (*i)++) - (a + *j); }
long fs(short *a, int *i, int *j) { return (a + (*i)++) - (a + *j); }
long fl(long long *a, int *i, int *j) { return (a + (*i)++) - (a + *j); }
long ft(struct s12 *a, int *i, int *j) { return (a + (*i)++) - (a + *j); }
"#;

/// clang at `-Os` and at `-O2`, for the first three: the difference of the counts.
///
/// ```text
/// ldr  r0, [r1, #0]
/// adds r3, r0, #1
/// str  r3, [r1, #0]
/// ldr  r1, [r2, #0]
/// subs r0, r0, r1
/// bx   lr
/// ```
const CLANG_COUNTS: &[u16] = &[0x6808, 0x1c43, 0x600b, 0x6811, 0x1a40, 0x4770];

/// And for the elements of 12 bytes, where it divides three times the difference of the
/// counts, of which it keeps 30 bits, by three (times the inverse of 3 modulo 2^32):
///
/// ```text
/// ldr  r0, [r1, #0]
/// adds r3, r0, #1
/// str  r3, [r1, #0]
/// ldr  r1, [r2, #0]
/// subs r0, r0, r1
/// add.w r0, r0, r0, lsl #1
/// movw r1, #0xaaab
/// sbfx r0, r0, #0, #30
/// movt r1, #0xaaaa
/// muls r0, r1
/// bx   lr
/// ```
const CLANG_TWELVE: &[u16] = &[
    0x6808, 0x1c43, 0x600b, 0x6811, 0x1a40, 0xeb00, 0x0040, 0xf64a, 0x21ab, 0xf340, 0x001d, 0xf6ca, 0x21aa, 0x4348,
    0x4770,
];

/// GCC at `-Os`: the difference of the addresses divided by the size, which is the
/// difference of the counts with as many bits as the division leaves (30, 31 and 29).
///
/// ```text
/// ldr  r0, [r1, #0]
/// adds r3, r0, #1
/// str  r3, [r1, #0]
/// ldr  r3, [r2, #0]
/// subs r0, r0, r3
/// sbfx r0, r0, #0, #30
/// bx   lr
/// ```
const GCC_INT: &[u16] = &[0x6808, 0x1c43, 0x600b, 0x6813, 0x1ac0, 0xf340, 0x001d, 0x4770];
const GCC_SHORT: &[u16] = &[0x6808, 0x1c43, 0x600b, 0x6813, 0x1ac0, 0xf340, 0x001e, 0x4770];
const GCC_LONG_LONG: &[u16] = &[0x6808, 0x1c43, 0x600b, 0x6813, 0x1ac0, 0xf340, 0x001c, 0x4770];

/// ```text
/// ldr  r0, [r1, #0]
/// adds r3, r0, #1
/// str  r3, [r1, #0]
/// ldr  r3, [r2, #0]
/// subs r0, r0, r3
/// movs r3, #12
/// muls r0, r3
/// ldr  r3, [pc, #8]
/// asrs r0, r0, #2
/// muls r0, r3
/// bx   lr
/// nop
/// .word 0xaaaaaaab
/// ```
const GCC_TWELVE: &[u16] = &[
    0x6808, 0x1c43, 0x600b, 0x6813, 0x1ac0, 0x230c, 0x4358, 0x4b02, 0x1080, 0x4358, 0x4770, 0xbf00, 0xaaab, 0xaaaa,
];

/// Both compilers' code for the difference of two sums is the source's.
///
/// clang's was a `MISMATCH` (`source gives 0x1fffffff, binary gives 0xdfffffff` with the
/// counts 0xefffffff and 0x10000000: `a + i` and `a + j` 2 GiB and 4 bytes apart).
#[test]
fn the_difference_of_two_sums_is_the_difference_of_the_counts() {
    proved(
        &raw(&[
            ("fi", CLANG_COUNTS),
            ("fs", CLANG_COUNTS),
            ("fl", CLANG_COUNTS),
            ("ft", CLANG_TWELVE),
        ]),
        SUMS,
    );
    proved(
        &raw(&[
            ("fi", GCC_INT),
            ("fs", GCC_SHORT),
            ("fl", GCC_LONG_LONG),
            ("ft", GCC_TWELVE),
        ]),
        SUMS,
    );
}

/// Another difference is a difference: one more, the two the other way round, the count
/// after it was stepped, the stepped count not stored.
#[test]
fn another_difference_differs() {
    let image = |fi: &[u16]| {
        raw(&[
            ("fi", fi),
            ("fs", CLANG_COUNTS),
            ("fl", CLANG_COUNTS),
            ("ft", CLANG_TWELVE),
        ])
    };
    // (`adds r0, #1` before the return.)
    differs(
        &image(&[0x6808, 0x1c43, 0x600b, 0x6811, 0x1a40, 0x3001, 0x4770]),
        SUMS,
        "fi",
    );
    // (`subs r0, r1, r0`.)
    differs(&image(&[0x6808, 0x1c43, 0x600b, 0x6811, 0x1a08, 0x4770]), SUMS, "fi");
    // (`subs r0, r3, r1`: from the count plus one.)
    differs(&image(&[0x6808, 0x1c43, 0x600b, 0x6811, 0x1a58, 0x4770]), SUMS, "fi");
    // (`nop` for the store of the count.)
    differs(&image(&[0x6808, 0x1c43, 0xbf00, 0x6811, 0x1a40, 0x4770]), SUMS, "fi");
}

/// Two pointers the function is given, to `int` and to `char`.
const GIVEN: &str = r#"
long g1(int *p, int *q) { return p - q; }
long g2(int *p, int *q) { return p - q; }
long g3(int *p, int *q) { return p - q; }
long g4(char *p, char *q) { return p - q; }
long g5(char *p, char *q) { return p - q; }
"#;

/// What both compilers make of the first: `subs r0, r0, r1; asrs r0, r0, #2; bx lr`; and
/// of the last: `subs r0, r0, r1; bx lr`.
const ASR: &[u16] = &[0x1a40, 0x1080, 0x4770];
const BYTES: &[u16] = &[0x1a40, 0x4770];

/// What is taken of the two pointers is that they are less than 2 GiB apart, and no more:
/// which of the two is the higher is open, and so is every distance `ptrdiff_t` holds.
#[test]
fn the_distance_is_any_that_ptrdiff_t_holds() {
    let image = |g1: &[u16], g2: &[u16], g3: &[u16], g4: &[u16]| {
        raw(&[("g1", g1), ("g2", g2), ("g3", g3), ("g4", g4), ("g5", BYTES)])
    };
    proved(&image(ASR, ASR, ASR, BYTES), GIVEN);
    // Zero where the two are exactly 2 GiB apart, `p` below `q` (a distance `ptrdiff_t`
    // holds):
    //
    //     subs  r0, r0, r1
    //     cmp.w r0, #0x80000000
    //     ite   ne
    //     asrne r0, r0, #2
    //     moveq r0, #0
    //     bx    lr
    let apart: &[u16] = &[0x1a40, 0xf1b0, 0x4f00, 0xbf14, 0x1080, 0x2000, 0x4770];
    differs(&image(apart, ASR, ASR, BYTES), GIVEN, "g1");
    // The quotient without its sign (`lsrs r0, r0, #2`): wrong for `p` below `q`.
    differs(&image(ASR, &[0x1a40, 0x0880, 0x4770], ASR, BYTES), GIVEN, "g2");
    // The quotient of a distance of 28 bits (`sbfx r0, r0, #2, #28`): wrong from 512 MiB.
    differs(&image(ASR, ASR, &[0x1a40, 0xf340, 0x009b, 0x4770], BYTES), GIVEN, "g3");
    // Zero where two bytes are 2 GiB less one apart:
    //
    //     subs  r0, r0, r1
    //     mvn.w r3, #0x80000000
    //     cmp   r0, r3
    //     it    eq
    //     moveq r0, #0
    //     bx    lr
    let last: &[u16] = &[0x1a40, 0xf06f, 0x4300, 0x4298, 0xbf08, 0x2000, 0x4770];
    differs(&image(ASR, ASR, ASR, last), GIVEN, "g4");
}

/// The same two sums, converted to integers before they are subtracted: the difference
/// wraps, and nothing says that the two are in one object.
const INTEGERS: &str = r#"
long fi(int *a, int *i, int *j) {
    unsigned long x = (unsigned long)(a + (*i)++);
    return (long)(x - (unsigned long)(a + *j)) / 4;
}
"#;

/// Nothing is taken of two integers subtracted: clang's code for the difference of the
/// pointers is not the source's there, and GCC's, which divides the difference of the
/// addresses as the source does, is.
#[test]
fn integers_subtracted_wrap() {
    differs(&raw(&[("fi", CLANG_COUNTS)]), INTEGERS, "fi");
    proved(&raw(&[("fi", GCC_INT)]), INTEGERS);
}
