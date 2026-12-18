//! `__attribute__((may_alias))` under strict aliasing: an access through an lvalue of a type
//! declared with it may alias an access of any type, and no other access does (issue #184:
//! a `may_alias` type somewhere in the program used to turn the type-based rules off for
//! every function).
//!
//! Each mutant is the binary the compiler makes when the attribute is not there: it folds a
//! load across a store that the attribute says may change the object, and is rejected.
//!
//! The tests skip themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: &[&str] = &["arm-none-eabi-gcc", "-mcpu=cortex-m0", "-mthumb", "-O2"];
const GCC_M4: &[&str] = &["arm-none-eabi-gcc", "-mcpu=cortex-m4", "-mthumb", "-Os"];
const CLANG: &[&str] = &[
    "clang",
    "--target=armv6m-none-eabi",
    "-mcpu=cortex-m0plus",
    "-mthumb",
    "-O2",
];

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("may_alias");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn write(name: &str, text: &str) -> PathBuf {
    let p = tmp(name);
    std::fs::write(&p, text).unwrap();
    p
}

/// `srcs` compiled with strict aliasing into one relocatable object (several: joined by the
/// compiler's driver); None when the compiler is missing.  No debug records: that the build used strict aliasing is given to `check`.
fn compile(cc: &[&str], srcs: &[&Path], tag: &str, flags: &[&str]) -> Option<PathBuf> {
    let obj = tmp(&format!("{tag}.o"));
    toolchain::compile_or_skip(
        Command::new(cc[0])
            .args(&cc[1..])
            .args(["-ffreestanding", "-fstrict-aliasing"])
            .args(if srcs.len() == 1 {
                &["-c"][..]
            } else {
                &["-nostdlib", "-r"]
            })
            .args(flags)
            .args(srcs)
            .arg("-o")
            .arg(&obj),
        tag,
    )?;
    Some(obj)
}

/// The sources read with `--options -fstrict-aliasing`, in the order given.
fn check(obj: &Path, srcs: &[&Path]) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let srcs: Vec<PathBuf> = srcs.iter().map(|s| s.to_path_buf()).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image);
            copts.command_line = Some(vec!["-fstrict-aliasing".into()]);
            let copts = copts.with_target(&image);
            let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
            let mut opts = Options::default();
            opts.work_limit = 30_000;
            opts.jobs = 1;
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

fn expect(r: &Report, names: &[&str], proved: bool, what: &str) {
    for n in names {
        let f = (r.funcs.iter())
            .find(|f| f.name == *n)
            .unwrap_or_else(|| panic!("{what}: {n} missing\n{}", describe(r)));
        let ok = if proved {
            matches!(f.status, Status::Proved)
        } else {
            matches!(f.status, Status::Mismatch(_))
        };
        assert!(ok, "{what}: {n} is {}\n{}", f.status.label(), describe(r));
    }
}

const METRIC: &str = r#"
unsigned sample(unsigned *counter, unsigned short *status)
{
    *counter = 9;
    *status = 1;
    return *counter;
}
"#;

const OTHER: &str = r#"
typedef unsigned any_word __attribute__((may_alias));
unsigned peek(const any_word *p)
{
    return *p;
}
"#;

/// Issue #184.  GCC folds the load of `*counter` (an `unsigned short` store does not change
/// an `unsigned`), and `sample` is proved, whether or not another unit declares a `may_alias`
/// type, in either order of the source files.
#[test]
fn a_may_alias_type_in_another_unit_changes_nothing() {
    let (metric, other) = (write("metric.c", METRIC), write("other.c", OTHER));
    let Some(obj) = compile(GCC, &[&metric, &other], "two-units", &[]) else {
        return;
    };
    let r = check(&obj, &[&metric]);
    expect(&r, &["sample"], true, "metric.c alone");
    for (what, srcs) in [
        ("metric.c other.c", [&metric, &other]),
        ("other.c metric.c", [&other, &metric]),
    ] {
        let r = check(&obj, &[srcs[0], srcs[1]]);
        expect(&r, &["sample", "peek"], true, what);
    }
}

/// The same with the `may_alias` type and the function that uses it in the unit of `sample`.
#[test]
fn a_may_alias_type_another_function_uses_changes_nothing() {
    let src = write("same-unit.c", &format!("{OTHER}{METRIC}"));
    let Some(obj) = compile(GCC, &[&src], "same-unit", &[]) else {
        return;
    };
    let r = check(&obj, &[&src]);
    expect(&r, &["sample", "peek"], true, "one unit");
}

const USES: &str = r#"
#ifdef PLAIN
#define MA
#else
#define MA __attribute__((may_alias))
#endif
typedef unsigned short status_a MA;
typedef unsigned any_word MA;
struct MA halves { unsigned short lo, hi; };
union MA pun { unsigned short s[2]; float f; };
unsigned g_count;

/* A store through a may_alias lvalue, then a load through a plain one. */
unsigned typedef_store(unsigned *counter, status_a *status)
{
    *counter = 9;
    *status = 1;
    return *counter;
}
/* A store through a plain lvalue, then a load through a may_alias one. */
unsigned typedef_load(status_a *status, unsigned *counter)
{
    *status = 1;
    *counter = 9;
    return *status;
}
float word_load(float *f, const any_word *w)
{
    *f = 1.0f;
    unsigned v = *w;
    return v ? *f : 2.0f;
}
unsigned cast(unsigned *counter, void *status, unsigned i)
{
    *counter = 9;
    ((status_a *)status)[i] = 1;
    return *counter;
}
unsigned local_typedef(unsigned *counter, void *status)
{
    typedef unsigned short local_a MA;
    *counter = 9;
    *(local_a *)status = 1;
    return *counter;
}
/* A member of a structure defined with the attribute. */
unsigned structure(unsigned *counter, struct halves *h)
{
    *counter = 9;
    h->hi = 1;
    return *counter;
}
/* The may_alias access is in a function inlined here. */
static inline void poke(void *p)
{
    *(status_a *)p = 1;
}
unsigned inlined(unsigned *counter, unsigned short *status)
{
    *counter = 9;
    poke(status);
    return *counter;
}
/* An object accessed by name. */
unsigned named(status_a *status)
{
    g_count = 9;
    *status = 1;
    return g_count;
}
"#;

const USERS: &[&str] = &[
    "typedef_store",
    "typedef_load",
    "word_load",
    "cast",
    "local_typedef",
    "structure",
    "inlined",
    "named",
];

/// A function that accesses memory through a `may_alias` lvalue (directly, in a member of a
/// structure defined with the attribute, or in a function inlined into it) is proved against
/// the binary GCC makes, which reads the object again after the store; the binary built
/// without the attribute, which does not, is rejected.
#[test]
fn an_access_through_a_may_alias_lvalue_may_alias_any_other() {
    let src = write("uses.c", USES);
    let Some(good) = compile(GCC, &[&src], "uses", &[]) else {
        return;
    };
    let r = check(&good, &[&src]);
    expect(&r, USERS, true, "built as written");
    let folded = compile(GCC, &[&src], "uses-plain", &["-DPLAIN"]).unwrap();
    let r = check(&folded, &[&src]);
    expect(&r, USERS, false, "built without may_alias");
}

const LOOPS: &str = r#"
#ifdef PLAIN
#define MA
#else
#define MA __attribute__((may_alias))
#endif
typedef unsigned short status_a MA;
typedef struct { unsigned count; } table;

/* The count of a loop is read again after each store through the may_alias lvalue. */
unsigned loop(table *t, status_a *out, unsigned i)
{
    for (; i < t->count; ++i)
        out[i] = 7;
    return i;
}
/* No may_alias lvalue here: the count is read once. */
unsigned plain_loop(table *t, unsigned short *out, unsigned i)
{
    for (; i < t->count; ++i)
        out[i] = 7;
    return i;
}
"#;

/// The count of a loop, a member read through a pointer: GCC reads it once where the body
/// stores through an `unsigned short` lvalue only, and after every store where that lvalue
/// is `may_alias`.  Both are proved, and the binary that reads the count once is rejected
/// for the loop whose stores may change it.  (Built without the attribute the two functions
/// are one piece of code, so only the first is looked at there.)
#[test]
fn a_loop_count_a_may_alias_store_may_change() {
    let src = write("loops.c", LOOPS);
    let Some(good) = compile(GCC_M4, &[&src], "loops", &[]) else {
        return;
    };
    let r = check(&good, &[&src]);
    expect(&r, &["loop", "plain_loop"], true, "built as written");
    let hoisted = compile(GCC_M4, &[&src], "loops-plain", &["-DPLAIN"]).unwrap();
    let r = check(&hoisted, &[&src]);
    expect(&r, &["loop"], false, "built without may_alias");
}

const TYPEDEF_OF_STRUCT: &str = r#"
#ifdef PLAIN
#define MA
#else
#define MA __attribute__((may_alias))
#endif
struct pair { unsigned short lo, hi; };
typedef struct pair pair_a MA;
unsigned through_typedef(unsigned *counter, pair_a *p)
{
    *counter = 9;
    p->hi = 1;
    return *counter;
}
"#;

/// A typedef that gives `may_alias` to a structure type defined before: clang honours it
/// (GCC ignores the attribute there, with a warning), so the access may alias any other.
#[test]
fn a_may_alias_typedef_of_a_structure_with_clang() {
    let src = write("typedef-of-struct.c", TYPEDEF_OF_STRUCT);
    let Some(good) = compile(CLANG, &[&src], "typedef-of-struct", &[]) else {
        return;
    };
    let r = check(&good, &[&src]);
    expect(&r, &["through_typedef"], true, "clang, built as written");
    let folded = compile(CLANG, &[&src], "typedef-of-struct-plain", &["-DPLAIN"]).unwrap();
    let r = check(&folded, &[&src]);
    expect(&r, &["through_typedef"], false, "clang, built without may_alias");
}

const ELSEWHERE: &str = r#"
#ifdef TYPEDEF
typedef unsigned short status_a __attribute__((may_alias));
#define STATUS status_a
#else
#define STATUS unsigned short __attribute__((may_alias))
#endif
unsigned parameter(unsigned *counter, STATUS *status)
{
    *counter = 9;
    *status = 1;
    return *counter;
}
"#;

/// The attribute written where no type takes it (here in the declaration of a parameter) is
/// not dropped: the binary that reads the object again after the store is still proved.
#[test]
fn a_may_alias_attribute_outside_a_typedef_is_not_dropped() {
    let src = write("elsewhere.c", ELSEWHERE);
    let Some(reloading) = compile(GCC, &[&src], "elsewhere", &["-DTYPEDEF"]) else {
        return;
    };
    let r = check(&reloading, &[&src]);
    expect(&r, &["parameter"], true, "the binary reads the counter again");
}
