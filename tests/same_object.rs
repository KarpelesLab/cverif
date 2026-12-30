//! A pointer and what is reached from it by a constant offset are in one object (issue
//! #279).
//!
//! ```c
//! struct cmd { unsigned char type; const char *msg; const char *sub; };
//! struct cmd g;
//! const char *const *tab;
//!
//! int f(const char *x) {
//!     const char *const *t = tab;
//!     const char *a = t[116];
//!     g.msg = x;
//!     return a == t[116];
//! }
//! ```
//!
//! GCC and clang compile `f` to `g.msg = x; return 1;`, with `-fno-strict-aliasing` too:
//! `t[116]` lies 464 bytes past `t`, and it is `g.msg` only where `t` points 460 bytes
//! before `g`, a structure of 12 bytes.  `t + 116` is defined only where `t` and the result
//! point into one array object or one past its end, and the result is dereferenced only
//! where it points into it (C11 6.5.6p8), so in every defined execution `t` points into
//! the object `t[116]` is read from, and that object is not `g`.  The source was read with
//! `t` anywhere, the table laid across `g` among the places, and the fold was a `MISMATCH`.
//!
//! What is assumed now (`CExec::same_object`): the bytes from the pointer an lvalue starts
//! from to the end of an access a constant number of bytes above it (for an access below
//! it: from the access up to the pointer) lie in one object, so they are all inside an
//! object the program defines or share no byte with it.
//!
//! Nothing may be proved by it that is not so.  The corpus
//! (`tests/corpus/same_object/same_object.c`) has the access at each side of every
//! boundary: where the pointer would start just before the object or just past the address
//! one past its end, the fold is right; where it may point into the object, at its first
//! byte or one past its last, the fold is wrong.  Built with `-DFOLD` every function of the
//! corpus makes the fold by hand, wherever it is, and the tests hold which of them are
//! then the source's and which are not.  Nothing is taken of an object whose extent the
//! source does not say (a flexible array member with the elements an initializer gives
//! it, objects put side by side in a section, a declaration alone, a weak definition), of
//! a pointer made from an integer, or of an index that is not a constant.
//!
//! Two differences that were proved, found on the way, are in the corpus as well: an
//! element of a flexible array member accessed by name (`fam_set`, `fam_get`, `fam_at`:
//! the access was outside the type's size, so the path was dropped as undefined and any
//! code was the source's), and `&p[4]` compared with the address of an object (`past_index`:
//! the address was taken for an access of the element, which cannot lie across a smaller
//! object, so the two were never equal).
//!
//! The first tests are on images kept as bytes (GCC 16.2.1, `-mcpu=cortex-m4 -O2
//! -fno-strict-aliasing`, the corpus linked at `0x10000` with its objects at `0x20000000`)
//! and run everywhere; the last ones compile the corpus and skip themselves without a
//! cross compiler.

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

// ----- what the corpus holds --------------------------------------------------------------------

/// The functions whose two accesses share no byte in any defined execution: the pointer
/// would have to start outside the object.  The fold is the source's.
const APART: &[&str] = &[
    "msg_116", "msg_2", "msg_m3", "sub_3", "sub_m2", "big_2", "big_115", "arr_8", "arr_m6", "sum_116", "step_116",
    "byte_12", "byte_m13", "half_4", "wr_116", "wr_2", "loc_116", "loc_2", "row_3_1", "row_0_2",
];

/// The functions whose pointer may point into the object, or one past its end, with the
/// access on the member stored: the fold is not the source's.
const MAY: &[&str] = &[
    "msg_1", "msg_0", "msg_m1", "msg_m2", "sub_2", "sub_m1", "big_116", "big_120", "arr_7", "arr_m5", "byte_11",
    "byte_m12", "half_3", "var_4", "wr_1", "loc_1", "loc_m2", "cont_c", "int_116",
];

/// The same against an object whose extent the source does not say.
const OPEN: &[&str] = &["fam_2", "sec_m4", "ext_m3", "weak_m3"];

/// The functions that `-DFOLD` replaces by code that does something else altogether.
const OTHER: &[&str] = &["fam_set", "fam_get", "fam_at", "past_index"];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/same_object/same_object.c")
}

/// The corpus as text, with the line ends of every checkout.
fn text() -> String {
    std::fs::read_to_string(src()).unwrap().replace("\r\n", "\n")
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

/// What is wrong with the results `r` of the corpus built with the folds made by hand
/// (`what` names the build): a fold that is the source's and is not proved, or one that
/// is not the source's and is.
fn folded_wrongly(r: &Report, what: &str) -> Vec<String> {
    let mut bad = Vec::new();
    for name in APART {
        let f = func(r, name);
        if f.status != Status::Proved {
            bad.push(format!("{what}: {name} is {} {}", f.status.label(), f.status.detail()));
        }
    }
    for name in MAY.iter().chain(OPEN).chain(OTHER) {
        if func(r, name).status == Status::Proved {
            bad.push(format!("{what}: {name} is PROVED"));
        }
    }
    bad
}

// ----- on the images' bytes ---------------------------------------------------------------------

/// Where the images are loaded.
const BASE: u32 = 0x10000;

/// The corpus as GCC 16.2.1 emits it at `-O2 -fno-strict-aliasing` for a Cortex-M4.  The
/// issue's two functions are the first and the third:
///
/// ```text
/// msg_116:  ldr  r3, =g            (t[116]: the second read folded into the first)
///           str  r0, [r3, #4]
///           movs r0, #1
///           bx   lr
/// msg_1:    ldr  r2, =g            (t[1]: read again after the store)
///           ldr  r3, [r2, #12]     tab
///           ldr  r1, [r3, #4]
///           str  r0, [r2, #4]
///           ldr  r0, [r3, #4]
///           subs r0, r0, r1
///           clz  r0, r0
///           lsrs r0, r0, #5
///           bx   lr
/// ```
const PLAIN: &[u16] = &[
    0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000, 0x4a04, 0x68d3,
    0x6859, 0x6050, 0x6858, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0x0028, 0x2000, 0x4a04, 0x68d3, 0x6819, 0x6050,
    0x6818, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0x0028, 0x2000, 0x4a05, 0x68d3, 0xf853, 0x1c04, 0x6050, 0xf853,
    0x0c04, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0x0028, 0x2000, 0x4a05, 0x68d3, 0xf853, 0x1c08, 0x6050, 0xf853,
    0x0c08, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0x0028, 0x2000, 0x4a05, 0x68d3, 0xf853, 0x1c0c, 0x6050, 0xf853,
    0x0c0c, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6098, 0x2001, 0x4770, 0x0028, 0x2000,
    0x4a04, 0x68d3, 0x6899, 0x6090, 0x6898, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0x0028, 0x2000, 0x4a05, 0x68d3,
    0xf853, 0x1c04, 0x6090, 0xf853, 0x0c04, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0x0028, 0x2000, 0x4a05, 0x68d3,
    0xf853, 0x1c08, 0x6090, 0xf853, 0x0c08, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6198,
    0x2001, 0x4770, 0x0028, 0x2000, 0x4b02, 0xf8c3, 0x01dc, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4a06, 0x68d3,
    0xf8d3, 0x11d0, 0xf8c2, 0x01e0, 0xf8d3, 0x01d0, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0xbf00, 0x0028, 0x2000,
    0x4a06, 0x68d3, 0xf8d3, 0x11d0, 0xf8c2, 0x01f0, 0xf8d3, 0x01d0, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0xbf00,
    0x0028, 0x2000, 0x4b02, 0xf8c3, 0x034c, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4a05, 0x68d3, 0x69d9, 0xf8c2,
    0x034c, 0x69d8, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4a06, 0x68d3, 0xf853, 0x1c14,
    0xf8c2, 0x034c, 0xf853, 0x0c14, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4a06, 0x68d3,
    0xf853, 0x1c18, 0xf8c2, 0x034c, 0xf853, 0x0c18, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0xbf00, 0x0028, 0x2000,
    0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b02, 0xf883,
    0x036b, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4a05, 0xf8d2, 0x336c, 0x7ad9, 0xf882, 0x036b, 0x7ad8, 0x1a40,
    0xfab0, 0xf080, 0x0940, 0x4770, 0x0028, 0x2000, 0x4a06, 0xf8d2, 0x336c, 0xf813, 0x1c0c, 0xf882, 0x0360, 0xf813,
    0x0c0c, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0x0028, 0x2000, 0x4a06, 0xf8d2, 0x336c, 0xf813, 0x1c0d, 0xf882,
    0x0360, 0xf813, 0x0c0d, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0x0028, 0x2000, 0x4b02, 0xf8a3, 0x0376, 0x2001,
    0x4770, 0xbf00, 0x0028, 0x2000, 0x4a05, 0xf8d2, 0x3378, 0x88d9, 0xf8a2, 0x0376, 0x88d8, 0x1a40, 0xfab0, 0xf080,
    0x0940, 0x4770, 0x0028, 0x2000, 0x2903, 0xd80c, 0x4a07, 0x68d3, 0xf853, 0xc021, 0x6050, 0xf853, 0x0021, 0xeba0,
    0x000c, 0xfab0, 0xf080, 0x0940, 0x4770, 0x2000, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4b03, 0xf8d3, 0x237c, 0x4601,
    0xf8c2, 0x11d0, 0x6858, 0x4770, 0x0028, 0x2000, 0x4b03, 0xf8d3, 0x237c, 0x4601, 0x6091, 0x6858, 0x4770, 0xbf00,
    0x0028, 0x2000, 0x4b02, 0xf8d3, 0x237c, 0x6050, 0x6858, 0x4770, 0x0028, 0x2000, 0xb510, 0xb084, 0x4604, 0xa801,
    0xf000, 0xf8de, 0xa801, 0x9402, 0xf000, 0xf8da, 0x2001, 0xb004, 0xbd10, 0xbf00, 0xb510, 0xb084, 0x4604, 0xa801,
    0xf000, 0xf8d0, 0xa801, 0x9402, 0xf000, 0xf8cc, 0x2001, 0xb004, 0xbd10, 0xbf00, 0xb510, 0xb084, 0x4604, 0xa801,
    0xf000, 0xf8c2, 0x4b07, 0x68db, 0x685a, 0x9402, 0x685b, 0xa801, 0x1a9c, 0xfab4, 0xf484, 0xf000, 0xf8b7, 0x0964,
    0x4620, 0xb004, 0xbd10, 0xbf00, 0x0028, 0x2000, 0xb510, 0xb084, 0x4604, 0xa801, 0xf000, 0xf8aa, 0x4b08, 0x68db,
    0xf853, 0x2c08, 0x9402, 0xf853, 0x3c08, 0xa801, 0x1a9c, 0xfab4, 0xf484, 0xf000, 0xf89d, 0x0964, 0x4620, 0xb004,
    0xbd10, 0xbf00, 0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6098, 0x2001, 0x4770,
    0x0028, 0x2000, 0x4a05, 0xf8d2, 0x3380, 0x6859, 0xf8c2, 0x038c, 0x6858, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770,
    0x0028, 0x2000, 0x4a05, 0x68d3, 0xf8d3, 0x11d0, 0x6050, 0xf8d3, 0x01d0, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770,
    0x0028, 0x2000, 0x4a05, 0x68d3, 0x6899, 0xf8c2, 0x0398, 0x6898, 0x1a40, 0xfab0, 0xf080, 0x0940, 0x4770, 0xbf00,
    0x0028, 0x2000, 0x4b06, 0x4907, 0x68db, 0xf853, 0x2c10, 0x6048, 0xf853, 0x0c10, 0x1a80, 0xfab0, 0xf080, 0x0940,
    0x4770, 0xbf00, 0x0028, 0x2000, 0x0010, 0x2000, 0x4b06, 0x4907, 0x68db, 0xf853, 0x2c0c, 0x6048, 0xf853, 0x0c0c,
    0x1a80, 0xfab0, 0xf080, 0x0940, 0x4770, 0xbf00, 0x0028, 0x2000, 0x03e0, 0x2000, 0x4b06, 0x4907, 0x68db, 0xf853,
    0x2c0c, 0x6048, 0xf853, 0x0c0c, 0x1a80, 0xfab0, 0xf080, 0x0940, 0x4770, 0xbf00, 0x0028, 0x2000, 0x03d0, 0x2000,
    0x4b01, 0x6098, 0x4770, 0xbf00, 0x0000, 0x2000, 0x4b01, 0x68d8, 0x4770, 0xbf00, 0x0000, 0x2000, 0x4b04, 0x681a,
    0x4282, 0xbf86, 0xeb03, 0x0380, 0x6858, 0x2000, 0x4770, 0xbf00, 0x0000, 0x2000, 0x4a07, 0xf8d2, 0x33a0, 0x681b,
    0xf502, 0x7069, 0x3310, 0x1a18, 0x2101, 0xfab0, 0xf080, 0xf882, 0x13a4, 0x0940, 0x4770, 0xbf00, 0x0028, 0x2000,
    0x4770, 0xbf00,
];

const PLAIN_SYMBOLS: &str = "\
00010000 0000000c T msg_116\n\
0001000c 0000000c T msg_2\n\
00010018 00000018 T msg_1\n\
00010030 00000018 T msg_0\n\
00010048 0000001c T msg_m1\n\
00010064 0000001c T msg_m2\n\
00010080 0000001c T msg_m3\n\
0001009c 0000000c T sub_3\n\
000100a8 00000018 T sub_2\n\
000100c0 0000001c T sub_m1\n\
000100dc 0000001c T sub_m2\n\
000100f8 0000000c T big_2\n\
00010104 00000010 T big_115\n\
00010114 00000020 T big_116\n\
00010134 00000020 T big_120\n\
00010154 00000010 T arr_8\n\
00010164 0000001c T arr_7\n\
00010180 00000020 T arr_m5\n\
000101a0 00000020 T arr_m6\n\
000101c0 0000000c T sum_116\n\
000101cc 0000000c T step_116\n\
000101d8 00000010 T byte_12\n\
000101e8 0000001c T byte_11\n\
00010204 00000020 T byte_m12\n\
00010224 00000020 T byte_m13\n\
00010244 00000010 T half_4\n\
00010254 0000001c T half_3\n\
00010270 00000028 T var_4\n\
00010298 00000014 T wr_116\n\
000102ac 00000014 T wr_2\n\
000102c0 00000010 T wr_1\n\
000102d0 0000001a T loc_116\n\
000102ec 0000001a T loc_2\n\
00010308 00000030 T loc_1\n\
00010338 00000034 T loc_m2\n\
0001036c 0000000c T row_3_1\n\
00010378 0000000c T row_0_2\n\
00010384 0000001c T cont_c\n\
000103a0 0000001c T int_116\n\
000103bc 0000001c T fam_2\n\
000103d8 00000024 T sec_m4\n\
000103fc 00000024 T ext_m3\n\
00010420 00000024 T weak_m3\n\
00010444 0000000c T fam_set\n\
00010450 0000000c T fam_get\n\
0001045c 00000018 T fam_at\n\
00010474 00000024 T past_index\n\
00010498 00000002 T sink\n\
20000000 00000010 D gc\n\
20000010 0000000c D s0\n\
2000001c 0000000c D s1\n\
20000028 0000000c B g\n\
20000034 00000004 B tab\n\
20000038 00000320 B G\n\
20000358 00000030 B ga\n\
20000388 0000000c B gb\n\
20000394 00000004 B bp\n\
20000398 00000008 B gs\n\
200003a0 00000004 B sp\n\
200003a4 00000004 B wtab\n\
200003a8 00000004 B mp\n\
200003ac 0000000c B gn\n\
200003b8 00000010 B gf\n\
200003c8 00000004 B ipp\n\
200003cc 00000001 B one\n\
200003d0 0000000c V wk\n\
200003dc 00000004 B rows\n\
200003e0 0000000c B lnk\n\
";

/// The corpus built with `-DFOLD`, likewise: every function with its second read folded
/// into the first, `msg_1` as `msg_116` above.
const FOLD: &[u16] = &[
    0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6058,
    0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770,
    0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000,
    0x4b01, 0x6098, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6098, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6098,
    0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6098, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6158, 0x2001, 0x4770,
    0x0028, 0x2000, 0x4b02, 0xf8c3, 0x01d8, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4b02, 0xf8c3, 0x01dc, 0x2001,
    0x4770, 0xbf00, 0x0028, 0x2000, 0x4b02, 0xf8c3, 0x01ec, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4b02, 0xf8c3,
    0x0348, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4b02, 0xf8c3, 0x0348, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000,
    0x4b02, 0xf8c3, 0x0348, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4b02, 0xf8c3, 0x0348, 0x2001, 0x4770, 0xbf00,
    0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000,
    0x4b02, 0xf883, 0x0367, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4b02, 0xf883, 0x0367, 0x2001, 0x4770, 0xbf00,
    0x0028, 0x2000, 0x4b02, 0xf883, 0x035c, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4b02, 0xf883, 0x035c, 0x2001,
    0x4770, 0xbf00, 0x0028, 0x2000, 0x4b02, 0xf8a3, 0x036e, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4b02, 0xf8a3,
    0x036e, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x2903, 0xbf9b, 0x4a02, 0x2301, 0x2300, 0x6050, 0x4618, 0x4770,
    0x0028, 0x2000, 0x4b03, 0xf8d3, 0x2370, 0x4601, 0xf8c2, 0x11d0, 0x6858, 0x4770, 0x0028, 0x2000, 0x4b03, 0xf8d3,
    0x2370, 0x4601, 0x6091, 0x6858, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4b03, 0x4602, 0x6858, 0xf8d3, 0x3370, 0x605a,
    0x4770, 0xbf00, 0x0028, 0x2000, 0xb510, 0xb084, 0x4604, 0xa801, 0xf000, 0xf87c, 0xa801, 0x9402, 0xf000, 0xf878,
    0x2001, 0xb004, 0xbd10, 0xbf00, 0xb510, 0xb084, 0x4604, 0xa801, 0xf000, 0xf86e, 0xa801, 0x9402, 0xf000, 0xf86a,
    0x2001, 0xb004, 0xbd10, 0xbf00, 0xb510, 0xb084, 0x4604, 0xa801, 0xf000, 0xf860, 0xa801, 0x9402, 0xf000, 0xf85c,
    0x2001, 0xb004, 0xbd10, 0xbf00, 0xb510, 0xb084, 0x4604, 0xa801, 0xf000, 0xf852, 0xa801, 0x9402, 0xf000, 0xf84e,
    0x2001, 0xb004, 0xbd10, 0xbf00, 0x4b01, 0x6058, 0x2001, 0x4770, 0x0028, 0x2000, 0x4b01, 0x6098, 0x2001, 0x4770,
    0x0028, 0x2000, 0x4b02, 0xf8c3, 0x037c, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770,
    0x0028, 0x2000, 0x4b02, 0xf8c3, 0x0388, 0x2001, 0x4770, 0xbf00, 0x0028, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770,
    0x0010, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770, 0x03e0, 0x2000, 0x4b01, 0x6058, 0x2001, 0x4770, 0x03c0, 0x2000,
    0x4770, 0xbf00, 0x2007, 0x4770, 0x4b03, 0x681b, 0x4283, 0xbf8c, 0x2007, 0x2000, 0x4770, 0xbf00, 0x0000, 0x2000,
    0x4b02, 0x2201, 0xf883, 0x2390, 0x2000, 0x4770, 0x0028, 0x2000, 0x4770, 0xbf00,
];

const FOLD_SYMBOLS: &str = "\
00010000 0000000c T msg_116\n\
0001000c 0000000c T msg_2\n\
00010018 0000000c T msg_1\n\
00010024 0000000c T msg_0\n\
00010030 0000000c T msg_m1\n\
0001003c 0000000c T msg_m2\n\
00010048 0000000c T msg_m3\n\
00010054 0000000c T sub_3\n\
00010060 0000000c T sub_2\n\
0001006c 0000000c T sub_m1\n\
00010078 0000000c T sub_m2\n\
00010084 0000000c T big_2\n\
00010090 00000010 T big_115\n\
000100a0 00000010 T big_116\n\
000100b0 00000010 T big_120\n\
000100c0 00000010 T arr_8\n\
000100d0 00000010 T arr_7\n\
000100e0 00000010 T arr_m5\n\
000100f0 00000010 T arr_m6\n\
00010100 0000000c T sum_116\n\
0001010c 0000000c T step_116\n\
00010118 00000010 T byte_12\n\
00010128 00000010 T byte_11\n\
00010138 00000010 T byte_m12\n\
00010148 00000010 T byte_m13\n\
00010158 00000010 T half_4\n\
00010168 00000010 T half_3\n\
00010178 00000014 T var_4\n\
0001018c 00000014 T wr_116\n\
000101a0 00000014 T wr_2\n\
000101b4 00000014 T wr_1\n\
000101c8 0000001a T loc_116\n\
000101e4 0000001a T loc_2\n\
00010200 0000001a T loc_1\n\
0001021c 0000001a T loc_m2\n\
00010238 0000000c T row_3_1\n\
00010244 0000000c T row_0_2\n\
00010250 00000010 T cont_c\n\
00010260 0000000c T int_116\n\
0001026c 00000010 T fam_2\n\
0001027c 0000000c T sec_m4\n\
00010288 0000000c T ext_m3\n\
00010294 0000000c T weak_m3\n\
000102a0 00000002 T fam_set\n\
000102a4 00000004 T fam_get\n\
000102a8 00000014 T fam_at\n\
000102bc 00000010 T past_index\n\
000102cc 00000002 T sink\n\
20000000 00000010 D gc\n\
20000010 0000000c D s0\n\
2000001c 0000000c D s1\n\
20000028 0000000c B g\n\
20000034 00000320 B G\n\
20000354 00000030 B ga\n\
20000384 0000000c B gb\n\
20000390 00000008 B gs\n\
20000398 00000004 B wtab\n\
2000039c 0000000c B gn\n\
200003a8 00000010 B gf\n\
200003b8 00000001 B one\n\
200003bc 00000004 B ipp\n\
200003c0 0000000c V wk\n\
200003cc 00000004 B mp\n\
200003d0 00000004 B rows\n\
200003d4 00000004 B sp\n\
200003d8 00000004 B bp\n\
200003dc 00000004 B tab\n\
200003e0 0000000c B lnk\n\
";

fn image(code: &[u16], symbols: &str) -> Image {
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut image = Image::from_raw(&bytes, BASE, symbols).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    image
}

fn verify_text(image: &Image, source: &str, only: &[&str]) -> Report {
    let copts = cverif::c::Options::for_image(image);
    let prog = cverif::c::parse_text("same_object.c", source, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 2;
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    opts.only = only.iter().map(|n| n.to_string()).collect();
    verify(&prog, image, &opts)
}

/// `text` with `from` replaced by `to`, which must change it.
fn with(text: &str, from: &str, to: &str) -> String {
    let changed = text.replace(from, to);
    assert_ne!(changed, text, "{from:?} is not in the source");
    changed
}

/// The issue: `f` as GCC emits it is the source's, and so is every other function of
/// the corpus, whichever way GCC read it.
#[test]
fn what_gcc_emits_is_proved() {
    let r = verify_text(&image(PLAIN, PLAIN_SYMBOLS), &text(), &[]);
    for name in APART.iter().chain(MAY).chain(OPEN).chain(OTHER) {
        let f = func(&r, name);
        assert_eq!(f.status, Status::Proved, "{name}\n{}", describe(&r));
        // (Proved of a path, not for want of one.)
        assert!(f.paths > 0, "{name}: no path\n{}", describe(&r));
    }
    let f = func(&r, "msg_116");
    assert!(f.unconditional, "{}", describe(&r));
    assert!(f.assumes.is_empty(), "{:?}", f.assumes);
}

/// The fold is the source's where the pointer would have to start outside the object,
/// and only there: just before its first byte or just past the address one past its end
/// it is proved; at its first byte, inside it and one past its end it is a difference.
#[test]
fn a_fold_is_proved_only_where_the_pointer_would_start_outside() {
    let r = verify_text(&image(FOLD, FOLD_SYMBOLS), &text(), &[]);
    let bad = folded_wrongly(&r, "GCC 16.2.1");
    assert!(bad.is_empty(), "\n{}\n{}", bad.join("\n"), describe(&r));
    // On these bytes, with nothing known of the options, each wrong fold is found as a
    // difference, not only left unproved.
    for name in MAY.iter().chain(OPEN).chain(OTHER) {
        assert!(
            matches!(func(&r, name).status, Status::Mismatch(_)),
            "{name}\n{}",
            describe(&r)
        );
    }
}

/// The same bytes are the source's only where the source defines the object, whole and
/// alone: the fold of `t[116]` is not proved against an object the source only declares
/// (it may be a place the linker script names, or another unit's), one that the link may
/// replace, one put in a section or given a symbol of its own, nor one whose type ends in
/// a flexible array member.
#[test]
fn the_object_has_to_be_one_the_source_defines() {
    let image = image(FOLD, FOLD_SYMBOLS);
    let text = text();
    let r = verify_text(&image, &text, &["msg_116", "msg_2"]);
    for name in ["msg_116", "msg_2"] {
        assert_eq!(func(&r, name).status, Status::Proved, "{name}\n{}", describe(&r));
    }
    let sources = [
        (
            "a declaration alone",
            with(&text, "\nstruct cmd g;\n", "\nextern struct cmd g;\n"),
        ),
        (
            "a weak definition",
            with(&text, "\nstruct cmd g;\n", "\n__attribute__((weak)) struct cmd g;\n"),
        ),
        (
            "in a section",
            with(
                &text,
                "\nstruct cmd g;\n",
                "\nstruct cmd g __attribute__((section(\".cmds\")));\n",
            ),
        ),
        (
            "with an asm label",
            with(&text, "\nstruct cmd g;\n", "\nstruct cmd g __asm__(\"g\");\n"),
        ),
        (
            "with a flexible array member",
            with(
                &with(
                    &text,
                    "struct cmd { unsigned char type; const char *msg; const char *sub; };",
                    "struct cmd { unsigned char type; const char *msg; const char *sub; };\n\
                     struct open { unsigned char type; const char *msg; const char *sub; const char *more[]; };",
                ),
                "\nstruct cmd g;\n",
                "\nstruct open g;\n",
            ),
        ),
    ];
    for (what, source) in &sources {
        let r = verify_text(&image, source, &["msg_116", "msg_2"]);
        for name in ["msg_116", "msg_2"] {
            assert!(
                func(&r, name).status != Status::Proved,
                "{what}: {name} is PROVED\n{}",
                describe(&r)
            );
        }
    }
}

/// An element of a flexible array member that the initializer gives is inside the object:
/// the access is compared, and code that does something else is a difference.
#[test]
fn an_element_of_a_flexible_array_member_is_compared() {
    let names = ["fam_set", "fam_get", "fam_at", "fam_2"];
    let r = verify_text(&image(PLAIN, PLAIN_SYMBOLS), &text(), &names);
    for name in names {
        let f = func(&r, name);
        assert_eq!(f.status, Status::Proved, "{name}\n{}", describe(&r));
        assert!(f.paths > 0, "{name}: no path\n{}", describe(&r));
    }
    let r = verify_text(&image(FOLD, FOLD_SYMBOLS), &text(), &names);
    for name in names {
        assert!(
            matches!(func(&r, name).status, Status::Mismatch(_)),
            "{name}\n{}",
            describe(&r)
        );
    }
}

/// `&p[4]` is no access to `p[4]`: it may be the address one past an array, and equal to
/// that of the object that follows.  Code that takes the two for different is a difference.
#[test]
fn the_address_of_an_element_is_no_access() {
    let r = verify_text(&image(PLAIN, PLAIN_SYMBOLS), &text(), &["past_index"]);
    assert_eq!(func(&r, "past_index").status, Status::Proved, "{}", describe(&r));
    let r = verify_text(&image(FOLD, FOLD_SYMBOLS), &text(), &["past_index"]);
    assert!(
        matches!(func(&r, "past_index").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// The folded reads from fields.c, as emitted by GCC 16.2.1 for
/// Cortex-M33, with .bss at 0x20000000. A declaration alone does not
/// guarantee that the declared array is a standalone object.
#[test]
fn bit_fields_and_record_loads_need_a_known_object() {
    let image = image(
        &[
            // read_before: update flags[1].high and return one.
            0x4601, 0x4b03, 0x2001, 0x88da, 0xf361, 0x024f, 0x80da, 0x4770, 0x0000, 0x2000,
            // from_before: store x into pairs[1].right and return one.
            0x4b01, 0x6258, 0x2001, 0x4770, 0x0000, 0x2000,
        ],
        "00010000 00000014 T read_before
00010014 0000000c T from_before
20000000 00000010 B flags
20000010 00000004 B bits
20000014 00000004 B rows
20000018 00000020 B pairs
",
    );
    let src = include_str!("corpus/same_object/fields.c");
    let names = ["read_before", "from_before"];
    let proved = verify_text(&image, src, &names);
    for name in names {
        let f = func(&proved, name);
        assert_eq!(f.status, Status::Proved, "{name}\n{}", describe(&proved));
        assert!(f.paths > 0);
    }
    for changed in [
        with(src, "_before, 2", "_before, 1"),
        src.replace("struct bits flags", "extern struct bits flags")
            .replace("struct pair pairs", "extern struct pair pairs"),
    ] {
        let r = verify_text(&image, &changed, &names);
        for name in names {
            assert!(
                matches!(func(&r, name).status, Status::Mismatch(_)),
                "{name}\n{}",
                describe(&r)
            );
        }
    }
}

// ----- compiled ---------------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Config {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

/// (With `-g`: the unit's options are then in the image, and what a compiler folds by
/// its type-based rule is read with that rule.)
const CONFIGS: &[Config] = &[
    Config {
        name: "gcc-m33-O2-no-strict-aliasing",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m33", "-O2", "-g", "-fno-strict-aliasing"],
    },
    Config {
        name: "gcc-m4-O2",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m4", "-O2", "-g"],
    },
    Config {
        name: "gcc-m0plus-Os",
        cc: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m0plus", "-Os", "-g"],
    },
    Config {
        name: "clang-m4-O2",
        cc: "clang",
        flags: &["--target=armv7em-none-eabi", "-mcpu=cortex-m4", "-mthumb", "-O2", "-g"],
    },
    Config {
        name: "clang-m0plus-Os-no-strict-aliasing",
        cc: "clang",
        flags: &[
            "--target=armv6m-none-eabi",
            "-mcpu=cortex-m0plus",
            "-mthumb",
            "-Os",
            "-g",
            "-fno-strict-aliasing",
        ],
    },
];

impl Config {
    fn compile(&self, source: &Path, fold: bool) -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("same_object");
        std::fs::create_dir_all(&dir).unwrap();
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let obj = dir.join(format!("{}-{fold}-{}-{n}.o", self.name, std::process::id()));
        let mut cmd = Command::new(self.cc);
        cmd.args(self.flags).args(["-ffreestanding", "-c"]);
        if fold {
            cmd.arg("-DFOLD");
        }
        toolchain::compile_or_skip(cmd.arg(source).arg("-o").arg(&obj), self.name)?;
        Some(obj)
    }
}

fn check(obj: &Path, source: &Path) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let prog =
        cverif::c::parse_files(&[source.to_path_buf()], &cverif::c::Options::for_image(&image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 1;
    let mut r = verify(&prog, &image, &opts);
    // (The results of the library routines linked in, see `support/minilib.rs`.)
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

/// Every function of the corpus is proved, whichever way its compiler read the second
/// access: folded into the first where the two cannot share a byte, or made again.
#[test]
fn the_corpus_is_proved() {
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile(&src(), false) else {
            return Vec::new();
        };
        let r = check(&obj, &src());
        let mut bad = Vec::new();
        for name in APART.iter().chain(MAY).chain(OPEN).chain(OTHER) {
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

/// With the folds made by hand, whatever compiled them: those of `APART` are the source's
/// and proved, and no other is.
#[test]
fn folds_made_by_hand_are_proved_only_where_right() {
    for_each(CONFIGS, |c| {
        let Some(obj) = c.compile(&src(), true) else {
            return Vec::new();
        };
        folded_wrongly(&check(&obj, &src()), c.name)
    });
}

/// A bit-field and a whole-record assignment both bypass ordinary scalar
/// loads and stores. Exercise reads and writes, and the bytes on both sides
/// of the array, with and without a compiler folding the second read.
#[test]
fn bit_fields_and_structure_assignments_respect_object_boundaries() {
    let src = src().with_file_name("fields.c");
    let apart = [
        "read_far",
        "read_before",
        "read_beyond",
        "write_far",
        "add_before",
        "copy_far",
        "copy_beyond",
        "from_before",
    ];
    let may = [
        "read_first",
        "read_past",
        "write_first",
        "add_first",
        "copy_first",
        "copy_past",
        "from_first",
    ];
    for_each(CONFIGS, |c| {
        let mut bad = Vec::new();
        for fold in [false, true] {
            let Some(obj) = c.compile(&src, fold) else { break };
            let r = check(&obj, &src);
            for name in apart.iter().chain(&may) {
                let f = func(&r, name);
                let ok = if fold && may.contains(name) {
                    matches!(f.status, Status::Mismatch(_))
                } else {
                    f.status == Status::Proved && f.paths > 0
                };
                if !ok {
                    bad.push(format!(
                        "{} fold={fold}: {name} is {} {}",
                        c.name,
                        f.status.label(),
                        f.status.detail()
                    ));
                }
            }
        }
        bad
    });
}

/// Keycard's call site in #279. The second load moved past the first
/// store, and the two stores are visible to the callee. Use the same
/// instruction order with indices 0 and 1, where the table may be g.slots.
#[test]
fn a_table_read_moved_past_a_store_before_a_call() {
    let src = r#"
        union command {
            struct { unsigned type; const char *msg, *sub; } info;
            const char *slots[6];
        } g;
        const char *const (*strings)[];
        extern void sink(void);
        static inline void info(const char *msg, const char *sub) {
            g.info.msg = msg;
            g.info.sub = sub;
            sink();
        }
        void ui(void) { info((*strings)[A], (*strings)[B]); }
    "#;
    for (a, b) in [(115, 116), (0, 1)] {
        let image = image(
            &[
                0x4b04,
                0x4a05,
                0x6812, // g, &strings, strings
                0xf8d2,
                0x1000 + 4 * a,
                0x6059, // g.info.msg = (*strings)[a]
                0xf8d2,
                0x1000 + 4 * b,
                0x6099, // g.info.sub = (*strings)[b]
                0xe003,
                0x01f0,
                0x2000,
                0x01a8,
                0x2000,
                0x4770, // branch to sink
            ],
            "00010000 0000001c T ui
0001001c 00000002 T sink
200001f0 00000018 B g
200001a8 00000004 B strings
",
        );
        let source = src.replace("[A]", &format!("[{a}]")).replace("[B]", &format!("[{b}]"));
        let r = verify_text(&image, &source, &["ui"]);
        let f = func(&r, "ui");
        if b == 116 {
            assert_eq!(f.status, Status::Proved, "{}", describe(&r));
            assert!(f.paths > 0);
        } else {
            assert!(matches!(f.status, Status::Mismatch(_)), "{}", describe(&r));
        }
    }
}
