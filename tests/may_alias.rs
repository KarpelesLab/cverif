//! `__attribute__((may_alias))` under strict aliasing: an access through an lvalue of a type
//! declared with it may alias an access of any type, and no other access does (issue #184:
//! a `may_alias` type somewhere in the program used to turn the type-based rules off for
//! every function).
//!
//! Each mutant is the binary the compiler makes when the attribute is not there: it folds a
//! load across a store that the attribute says may change the object, and is rejected.
//!
//! Where GCC and clang read a declaration differently, what either takes to alias counts,
//! unless GCC is known to have built the unit with strict aliasing (as it is for the GCC
//! builds here): then GCC's reading alone does.  The same holds for GNU vectors, whose accesses clang gives no type
//! and GCC the type of the lanes (issue #182).
//!
//! An access through a member of a union is special in the same way: GCC gives it the alias
//! set of the union, clang no type at all.
//!
//! What a member access says of the memory around it is likewise what the compilers take
//! of each pair of accesses, never more: an object accessed by name, a second pointer to
//! the same structure type, a pointer to a member.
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
    check_as(obj, srcs, None)
}

/// `check`, with the compiler `--compiler` would name (for an object that records none).
fn check_as(obj: &Path, srcs: &[&Path], compiler: Option<cverif::c::target::Compiler>) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let srcs: Vec<PathBuf> = srcs.iter().map(|s| s.to_path_buf()).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image);
            copts.command_line = Some(vec!["-fstrict-aliasing".into()]);
            copts.compiler = compiler;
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

/// Whether the `arm-none-eabi-gcc` installed gives a structure or union that holds an array
/// of `char` the alias set of a character type: GCC 14.3 and later do (and snapshots of the
/// 14 branch after 22 March 2025), earlier ones do not.  None where it is not installed or
/// its version does not tell.
fn gcc_reads_char_arrays_as_typeless() -> Option<bool> {
    let line = toolchain::version(std::ffi::OsStr::new(GCC[0]))?;
    let mut words = line.split_whitespace().skip_while(|w| {
        let parts: Vec<&str> = w.split('.').collect();
        parts.len() != 3
            || parts
                .iter()
                .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    });
    let v: Vec<u32> = words.next()?.split('.').map(|p| p.parse().unwrap()).collect();
    let date = words
        .next()
        .and_then(|d| d.parse::<u32>().ok().filter(|_| d.len() == 8));
    match (v[0], v[1], v[2]) {
        (16.., ..) | (15, 1.., _) | (14, 3.., _) => Some(true),
        (15, 0, _) => None,
        (14, 2, 1..) => date.filter(|&d| d != 20250322).map(|d| d > 20250322),
        _ => Some(false),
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

/// The address passed to fill can be returned through a pointer to a
/// larger structure. Only GCC's model rules out the store to the first
/// member overlapping the exposed scalar (#226).
#[test]
fn standard_aliasing_excludes_gcc_size_rule_for_exposed_locals() {
    use cverif::c::exec::Aliasing;
    let src = write(
        "exposed-size.c",
        r#"
        struct pair { unsigned value, next; };
        extern struct pair *fill(unsigned *);
        unsigned delta(void) {
            unsigned value;
            struct pair *record = fill(&value);
            unsigned old = value;
            record->value = 17;
        #ifdef KEEP
            return 0;
        #else
            return value - old;
        #endif
        }
    "#,
    );
    for debug in ["-g", "-g0"] {
        let Some(obj) = compile(GCC_M4, &[&src], "exposed-size", &[debug, "-DKEEP"]) else {
            return;
        };
        let image = Image::from_elf(&minilib::read(&obj)).unwrap();
        let mut options = cverif::c::Options::for_image(&image);
        if debug == "-g0" {
            options.compiler = Some(cverif::c::target::Compiler::parse("gcc-16.2.1").unwrap());
            options.command_line = Some(vec!["-fstrict-aliasing".into()]);
        }
        let p = cverif::c::parse_files(std::slice::from_ref(&src), &options).unwrap();
        for mode in [Aliasing::Compiler, Aliasing::Standard, Aliasing::Off] {
            let mut opts = Options::default();
            opts.aliasing = mode;
            let r = verify(&p, &image, &opts);
            let gcc = mode == Aliasing::Compiler;
            expect(&r, &["delta"], gcc, &format!("{debug} {mode:?}"));
            let f = r.funcs.iter().find(|f| f.name == "delta").unwrap();
            assert_eq!(
                f.assumes.iter().any(|s| s.contains("GCC's rule")),
                gcc,
                "{:?}",
                f.assumes
            );
        }
    }
}

/// A local with a bit-field, and an ordinary field whose value GCC keeps
/// across a store through a pointer returned by a call. An unrelated unit
/// without a debug record says nothing about the code that accesses the local.
#[test]
fn scalar_fields_of_an_exposed_local_in_a_recorded_unit() {
    let src = write(
        "local-fields.c",
        r#"
struct state {
    unsigned flags : 3, used : 29;
    unsigned length;
    unsigned short count;
};
extern unsigned short *expose(struct state *);
unsigned length_change(void) {
    struct state s;
    unsigned short *out = expose(&s);
    unsigned before = s.length;
    *out = 12;
#ifdef KEEP_LENGTH
    return 0;
#else
    return s.length - before;
#endif
}
unsigned count_change(void) {
    struct state s;
    unsigned short *out = expose(&s);
    unsigned before = s.count;
    *out = 12;
#ifdef KEEP_COUNT
    return 0;
#else
    return s.count - before;
#endif
}
"#,
    );
    let other = write("unrecorded.c", "unsigned other(void) { return 1; }");
    let Some(obj) = compile(GCC_M4, &[&src], "local-fields", &["-g"]) else {
        return;
    };
    let names = &["length_change", "count_change"];
    for files in [[src.as_path(), other.as_path()], [other.as_path(), src.as_path()]] {
        expect(&check(&obj, &files), names, true, "GCC, an unrelated unit");
    }
    // A pointer to count is possible, and with strict aliasing off a
    // store into length must also be considered.
    let kept = compile(GCC_M4, &[&src], "local-count", &["-g", "-DKEEP_COUNT"]).unwrap();
    expect(
        &check(&kept, &[&src, &other]),
        &["count_change"],
        false,
        "a compatible store",
    );
    let off = compile(
        GCC_M4,
        &[&src],
        "local-off",
        &["-g", "-fno-strict-aliasing", "-DKEEP_LENGTH"],
    )
    .unwrap();
    expect(
        &check(&off, &[&src, &other]),
        &["length_change"],
        false,
        "strict aliasing off",
    );
}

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

const POINTER_TYPEDEF: &str = r#"
#ifdef PLAIN
#define MA
#else
#define MA __attribute__((may_alias))
#endif
typedef unsigned short *half_p MA;
/* What a marked pointer points to is an ordinary object. */
unsigned pointee(unsigned *counter, half_p p)
{
    *counter = 9;
    *p = 1;
    return *counter;
}
/* The pointer itself, reached through a pointer to it, may be any object. */
unsigned pointer(unsigned *counter, half_p *pp)
{
    *counter = 9;
    *pp = 0;
    return *counter;
}
"#;

/// A typedef of a pointer type with the attribute marks the pointer, not what it points to
/// (GCC and clang agree): the load is folded across a store through the pointer, and read
/// again after a store to the pointer itself.  Built without the attribute both are folded.
#[test]
fn a_may_alias_typedef_of_a_pointer_marks_the_pointer_alone() {
    let src = write("pointer-typedef.c", POINTER_TYPEDEF);
    for (cc, name) in [(GCC, "gcc"), (CLANG, "clang")] {
        let Some(good) = compile(cc, &[&src], &format!("pointer-typedef-{name}"), &[]) else {
            continue;
        };
        let r = check(&good, &[&src]);
        expect(&r, &["pointee", "pointer"], true, &format!("{name}, built as written"));
        let folded = compile(cc, &[&src], &format!("pointer-typedef-{name}-plain"), &["-DPLAIN"]).unwrap();
        let r = check(&folded, &[&src]);
        expect(&r, &["pointee"], true, &format!("{name}, built without may_alias"));
        expect(&r, &["pointer"], false, &format!("{name}, built without may_alias"));
    }
}

const MEMBER: &str = r#"
#ifdef PLAIN
#define MA
#else
#define MA __attribute__((may_alias))
#endif
typedef unsigned short half_a MA;
struct holder { unsigned k; half_a m; unsigned short n; };
/* A member of a marked type, reached through its structure: no `unsigned` is there. */
unsigned member(unsigned *counter, struct holder *s)
{
    *counter = 9;
    s->m = 1;
    return *counter;
}
/* An `unsigned short` may be that member. */
unsigned same_type(unsigned short *half, struct holder *s)
{
    *half = 9;
    s->m = 1;
#ifdef STALE
    return 9;
#else
    return *half;
#endif
}
/* A pointer to the marked type may point to any member of the structure. */
unsigned through_pointer(struct holder *s, half_a *p)
{
    s->k = 9;
    *p = 1;
    return s->k;
}
"#;

/// A member of a `may_alias` scalar type does not make its structure alias everything: GCC
/// reaches it by the structure's path, as it does a member of character type, and folds the
/// load of an `unsigned` object across the store.  An object of the member's own type may
/// still be the member, and a pointer to the marked type still reaches anything.
#[test]
fn a_member_of_a_may_alias_type_is_reached_through_its_structure() {
    let src = write("member.c", MEMBER);
    let Some(good) = compile(GCC, &[&src], "member", &[]) else {
        return;
    };
    let r = check(&good, &[&src]);
    expect(
        &r,
        &["member", "same_type", "through_pointer"],
        true,
        "built as written",
    );
    let plain = compile(GCC, &[&src], "member-plain", &["-DPLAIN"]).unwrap();
    let r = check(&plain, &[&src]);
    expect(&r, &["through_pointer"], false, "built without may_alias");
    let stale = compile(GCC, &[&src], "member-stale", &["-DSTALE"]).unwrap();
    let r = check(&stale, &[&src]);
    expect(&r, &["same_type"], false, "the member's own type, not read again");
}

const TYPEDEF_OF_STRUCT_GCC: &str = r#"
#ifdef PLAIN
#define MA
#else
#define MA __attribute__((may_alias))
#endif
struct pair { unsigned short lo, hi; };
typedef struct pair pair_a MA;
typedef struct pair pairs_a[2] MA;
/* GCC ignores the attribute here ("ignoring attributes applied to 'struct pair'"). */
unsigned through_typedef(unsigned *counter, pair_a *p)
{
    *counter = 9;
    p->hi = 1;
    return *counter;
}
/* And follows it on an array of them. */
unsigned through_array(unsigned *counter, pairs_a *p)
{
    *counter = 9;
    (*p)[1].hi = 1;
    return *counter;
}
"#;

/// A typedef that gives `may_alias` to a structure type: GCC ignores it and folds the load,
/// and that binary is proved, GCC being known to have built it (clang reads the object
/// again: see the test above for the binary that does not).  A typedef of an array of
/// structures is followed by GCC too.
#[test]
fn a_may_alias_typedef_of_a_structure_with_gcc() {
    let src = write("typedef-of-struct-gcc.c", TYPEDEF_OF_STRUCT_GCC);
    let Some(good) = compile(GCC, &[&src], "typedef-of-struct-gcc", &["-Wno-attributes"]) else {
        return;
    };
    let r = check(&good, &[&src]);
    expect(&r, &["through_typedef", "through_array"], true, "GCC, built as written");
    let plain = compile(GCC, &[&src], "typedef-of-struct-gcc-plain", &["-DPLAIN"]).unwrap();
    let r = check(&plain, &[&src]);
    expect(&r, &["through_array"], false, "GCC, built without may_alias");
}

const PLACEMENTS: &str = r#"
#ifdef PLAIN
#define MA
#else
#define MA __attribute__((may_alias))
#endif
struct box { unsigned short MA m; unsigned short MA *p; };
unsigned short MA g_half;
enum MA level { LOW, HIGH = 70000 };

/* The attribute is given to the declared type, here a pointer: `*s` is an ordinary object. */
unsigned parameter(unsigned *counter, unsigned short MA *s)
{
    *counter = 9;
    *s = 1;
    return *counter;
}
unsigned cast(unsigned *counter, void *s)
{
    *counter = 9;
    *(unsigned short MA *)s = 1;
    return *counter;
}
unsigned local(unsigned *counter, void *s)
{
    unsigned short MA *q = s;
    *counter = 9;
    *q = 1;
    return *counter;
}
unsigned member_pointer(unsigned *counter, struct box *b)
{
    *counter = 9;
    *b->p = 1;
    return *counter;
}
/* It shows in a pointer to the declared type. */
unsigned object_type(unsigned *counter, void *s)
{
    *counter = 9;
    *(__typeof__(g_half) *)s = 1;
    return *counter;
}
unsigned member_type(unsigned *counter, struct box *b, void *s)
{
    *counter = 9;
    *(__typeof__(b->m) *)s = 1;
    return *counter;
}
unsigned parameter_type(unsigned *counter, unsigned short MA *s, void *t)
{
    *counter = 9;
    *(__typeof__(s) *)t = 0;
    return *counter;
}
/* And on a value of that type. */
unsigned value_type(unsigned *counter, void *s)
{
    *counter = 9;
    *(__typeof__((0, g_half)) *)s = 1;
    return *counter;
}
unsigned cast_type(unsigned *counter, void *s, unsigned v)
{
    *counter = 9;
    *(__typeof__((unsigned short MA)v) *)s = 1;
    return *counter;
}
/* After a `*` it is the pointer's; at the start of a parenthesised declarator, the pointee's. */
unsigned after_star(unsigned *counter, unsigned short * MA *s)
{
    *counter = 9;
    *s = 0;
    return *counter;
}
unsigned in_parentheses(unsigned *counter, unsigned short (MA *s))
{
    *counter = 9;
    *s = 1;
    return *counter;
}
"#;

const PLAIN_PLACEMENTS: &[&str] = &["parameter", "cast", "local", "member_pointer"];
const MARKED_PLACEMENTS: &[&str] = &[
    "object_type",
    "member_type",
    "parameter_type",
    "value_type",
    "cast_type",
    "after_star",
    "in_parentheses",
];

/// The attribute written on an object, a member, a parameter or in a type name: GCC gives it
/// to the type declared there (clang ignores it), so `unsigned short may_alias *s` marks the
/// pointer and leaves `*s` an ordinary access, which GCC folds a load across.  The mark shows
/// through `typeof`, after a `*` and inside a parenthesised declarator: there GCC reads the
/// object again, and the binary built without the attribute is rejected.
#[test]
fn a_may_alias_attribute_on_a_declaration_marks_its_type() {
    let src = write("placements.c", &PLACEMENTS.replace("enum MA level", "enum level"));
    let Some(good) = compile(GCC, &[&src], "placements", &[]) else {
        return;
    };
    let r = check(&good, &[&src]);
    expect(&r, PLAIN_PLACEMENTS, true, "built as written");
    expect(&r, MARKED_PLACEMENTS, true, "built as written");
    let folded = compile(GCC, &[&src], "placements-plain", &["-DPLAIN"]).unwrap();
    let r = check(&folded, &[&src]);
    expect(&r, PLAIN_PLACEMENTS, true, "built without may_alias");
    expect(&r, MARKED_PLACEMENTS, false, "built without may_alias");
}

/// Such a declaration in one unit leaves the type-based rules of the others as they are.
#[test]
fn a_may_alias_attribute_on_a_declaration_changes_nothing_elsewhere() {
    let metric = write("metric-placements.c", METRIC);
    let other = write("other-placements.c", &PLACEMENTS.replace("enum MA level", "enum level"));
    let Some(obj) = compile(GCC, &[&metric, &other], "placements-two-units", &[]) else {
        return;
    };
    let r = check(&obj, &[&metric, &other]);
    expect(&r, &["sample"], true, "metric.c with the declarations of another unit");
    expect(&r, PLAIN_PLACEMENTS, true, "the other unit");
}

/// On an enumeration both compilers follow the attribute.  The model does not tell an
/// enumeration from its integer type, so every access of the program then aliases any other:
/// the binary that reads the object again is proved, the one built without the attribute is
/// rejected, and so is a folded load anywhere else (`parameter`, which GCC is right to fold).
#[test]
fn a_may_alias_enumeration_counts_for_the_whole_program() {
    let text = format!(
        "{PLACEMENTS}
unsigned through_enum(unsigned short *half, enum level *l)
{{
    *half = 9;
    *l = HIGH;
    return *half;
}}
"
    );
    let src = write("enumeration.c", &text);
    let Some(good) = compile(GCC, &[&src], "enumeration", &[]) else {
        return;
    };
    let r = check(&good, &[&src]);
    expect(&r, &["through_enum"], true, "built as written");
    expect(&r, &["parameter"], false, "a folded load elsewhere");
    let folded = compile(GCC, &[&src], "enumeration-plain", &["-DPLAIN"]).unwrap();
    let r = check(&folded, &[&src]);
    expect(&r, &["through_enum"], false, "built without may_alias");
}

const VECTORS: &str = r#"
#ifdef FOLDED
#define AGAIN(x, v) (v)
#else
#define AGAIN(x, v) (x)
#endif
#ifdef OTHER_FOLDED
#define OTHER(x, v) (v)
#else
#define OTHER(x, v) (x)
#endif
typedef int lanes __attribute__((vector_size(16)));
struct words { int a[4]; };
struct halves { short a[8]; };
struct both { short h; lanes v; };
union mixed { lanes v; short h[8]; };

/* An object of the lane type, of its other signedness, or a member of that type. */
int lane_type(int *q, lanes *p) { *q = 1; (*p)[1] = 0; return AGAIN(*q, 1); }
int other_sign(unsigned *q, lanes *p) { *q = 1; (*p)[1] = 0; return AGAIN(*q, 1); }
int member(struct words *q, lanes *p) { q->a[1] = 1; (*p)[1] = 0; return AGAIN(q->a[1], 1); }
int whole(int *q, lanes *p) { *q = 1; *p = (lanes){0, 0, 0, 0}; return AGAIN(*q, 1); }
int lane_read(lanes *p, int *q) { (*p)[1] = 1; *q = 0; return AGAIN((*p)[1], 1); }
/* A vector in a union, and an object of the type of another member. */
int in_union(union mixed *u, short *q) { u->v[1] = 1; *q = 0; return AGAIN(u->v[1], 1); }
/* An object of another type: clang reads it again, GCC does not. */
int other_type(short *q, lanes *p) { *q = 1; (*p)[1] = 0; return OTHER(*q, 1); }
int other_member(struct halves *q, lanes *p) { q->a[1] = 1; (*p)[1] = 0; return OTHER(q->a[1], 1); }
/* Lanes of 16 bits: an object of the lane type, and one of another type. */
typedef short halves8 __attribute__((vector_size(8)));
int short_lane(short *q, halves8 *p) { *q = 1; (*p)[0] = 2; return AGAIN(*q, 1); }
int short_lane_other(int *q, halves8 *p) { *q = 1; (*p)[0] = 2; return OTHER(*q, 1); }
/* A member next to a vector, and accesses that have nothing to do with one. */
int beside(struct both *b, int *q) { b->h = 1; *q = 0; return b->h; }
unsigned unrelated(unsigned *counter, unsigned short *status)
{
    *counter = 9;
    *status = 1;
    return *counter;
}
"#;

const LANE_TYPED: &[&str] = &[
    "lane_type",
    "other_sign",
    "member",
    "whole",
    "lane_read",
    "in_union",
    "short_lane",
];
const OTHER_TYPED: &[&str] = &["other_type", "other_member", "short_lane_other"];
const NO_VECTOR: &[&str] = &["beside", "unrelated"];

/// A GNU vector type in the program leaves the other accesses their types (issue #182: it
/// used to turn the type-based rules off everywhere).  An access to a vector or to a lane
/// may overlap an object of the lane type for both compilers, and a binary that keeps such
/// an object's value across the store is rejected.  For an object of another type the
/// compilers differ: GCC gives the vector the alias set of its lanes and folds the load,
/// which is proved, GCC being known to have built the unit; clang gives the access no type
/// and reads the object again, so the folded binary is rejected for clang.
#[test]
fn a_vector_access_aliases_what_its_compiler_says() {
    let src = write("vectors.c", VECTORS);
    if let Some(good) = compile(GCC, &[&src], "vectors-gcc", &[]) {
        let r = check(&good, &[&src]);
        expect(&r, LANE_TYPED, true, "GCC, built as written");
        expect(&r, OTHER_TYPED, true, "GCC, built as written");
        expect(&r, NO_VECTOR, true, "GCC, built as written");
        let folded = compile(GCC, &[&src], "vectors-gcc-folded", &["-DFOLDED"]).unwrap();
        let r = check(&folded, &[&src]);
        expect(&r, LANE_TYPED, false, "GCC, an object of the lane type not read again");
    }
    if let Some(good) = compile(CLANG, &[&src], "vectors-clang", &[]) {
        let r = check(&good, &[&src]);
        expect(&r, LANE_TYPED, true, "clang, built as written");
        expect(&r, OTHER_TYPED, true, "clang, built as written");
        expect(&r, NO_VECTOR, true, "clang, built as written");
        let folded = compile(CLANG, &[&src], "vectors-clang-folded", &["-DFOLDED", "-DOTHER_FOLDED"]).unwrap();
        let r = check(&folded, &[&src]);
        expect(
            &r,
            LANE_TYPED,
            false,
            "clang, an object of the lane type not read again",
        );
        expect(
            &r,
            OTHER_TYPED,
            false,
            "clang, an object of another type not read again",
        );
    }
}

const UNIONS: &str = r#"
#ifdef FOLDED
#define AGAIN(x, v) (v)
#else
#define AGAIN(x, v) (x)
#endif
#ifdef OTHER_FOLDED
#define OTHER(x, v) (v)
#else
#define OTHER(x, v) (x)
#endif
typedef unsigned char u8;
union u { long i; float f; };
union w { long i; short s; };
struct s { int x; union u u; };
struct in { int a; short b; };
union us { struct in s; float f; };
struct other { int a; short b; long c; };
union uc { char c; long i; };
union bytes { char c[4]; long i; };
union octets { u8 b[8]; long i; };
union bits { unsigned bf : 3; float f; };
struct sa { int tag; union { long i; float f; }; };
struct outer { int k; struct s in; };
union ua { long a[2]; float f; };
union up { int *p; long i; };
union uu { union u in; short s; };
struct sc { char c; union u u; };
struct two { long m; float g; };
long gl, ga[2];
int gi;
union u gu;
struct in gin;
struct two g2;
void *lend(void *);

/* A member of the union's types, whatever member the access names: both compilers read
   the first object again. */
long member_type(union u *u, float *f) { u->i = 1; *f = 0; return AGAIN(u->i, 1); }
long member_type_load(long *l, union u *u) { *l = 1; u->f = 0; return AGAIN(*l, 1); }
long two_stores(union u *u, float *f) { *f = 1; u->i = 5; *f = 2; return AGAIN(u->i, 5); }
long nested_in_struct(struct s *s, float *f) { s->u.i = 1; *f = 0; return AGAIN(s->u.i, 1); }
long struct_in_union(union us *u, int *p) { u->s.b = 1; *p = 0; return AGAIN(u->s.b, 1); }
long initial_sequence(union us *u, struct in *o) { u->s.a = 1; o->a = 0; return AGAIN(u->s.a, 1); }
long array_of_unions(union u *a, int i, float *f) { a[i].i = 1; *f = 0; return AGAIN(a[i].i, 1); }
long array_member(union ua *u, int i, float *f) { u->a[i] = 1; *f = 0; return AGAIN(u->a[i], 1); }
long cast_back(long *l, long *m) { *l = 1; ((union u *)m)->f = 0; return AGAIN(*l, 1); }
long char_array(union bytes *u, float *f) { u->i = 1; *f = 0; return AGAIN(u->i, 1); }
long anonymous(struct sa *s, float *f) { s->i = 1; *f = 0; return AGAIN(s->i, 1); }
long chains(struct outer *o, struct s *s) { o->in.u.i = 1; s->u.f = 0; return AGAIN(o->in.u.i, 1); }
long outer_union(union uu *u, short *p) { u->in.i = 1; *p = 0; return AGAIN(u->in.i, 1); }
long pointer_member(union up *u, long *l, int *q) { u->p = q; *l = 0; return AGAIN(u->p == q, 1); }
long whole_copy(union u *u, union u *v, float *f) { u->i = 1; *v = *u; *f = 0; return AGAIN(v->i, 1); }
long declared_union(float *f) { gu.i = 1; *f = 0; return AGAIN(gu.i, 1); }
long declared_long(union u *u) { gl = 1; u->f = 0; return AGAIN(gl, 1); }
long declared_array(struct s *s) { ga[1] = 1; s->u.f = 0; return AGAIN(ga[1], 1); }
long declared_struct(union us *u) { gin.b = 1; u->f = 0; return AGAIN(gin.b, 1); }
long local(void) { long x; union u *u = lend(&x); x = 1; u->f = 0; return AGAIN(x, 1); }

/* No member of that type (a member of character type that is no array, a typedef's
   array of bytes and a bit-field do not stand for one), or structure types that have
   nothing to do with each other: GCC keeps the value, clang reads it again. */
long other_type(union u *u, int *p) { u->i = 1; *p = 0; return OTHER(u->i, 1); }
long other_union(union u *a, union w *b) { a->i = 1; b->i = 0; return OTHER(a->i, 1); }
long other_struct(union us *u, struct other *o) { u->s.a = 1; o->a = 0; return OTHER(u->s.a, 1); }
long char_member(union uc *u, float *f) { u->i = 1; *f = 0; return OTHER(u->i, 1); }
long octet_array(union octets *u, float *f) { u->i = 1; *f = 0; return OTHER(u->i, 1); }
long bit_field(union bits *u, unsigned *p) { *p = 1; u->bf = 0; return OTHER(*p, 1); }
long beside(struct sc *a, struct sc *b) { a->c = 1; b->u.i = 0; return OTHER(a->c, 1); }
long nested_other(struct outer *o, struct s *s) { o->k = 1; s->u.i = 0; return OTHER(o->k, 1); }
long declared_other(union u *u) { gi = 1; u->f = 0; return OTHER(gi, 1); }
long declared_union_other(int *p) { gu.i = 1; *p = 0; return OTHER(gu.i, 1); }

/* Not through the union: a member beside it, a pointer to a member, and a structure
   that does not fit in the object or lies at another place in it. */
long beside_union(struct s *s, float *f) { s->x = 1; *f = 0; return s->x; }
long beside_anonymous(struct sa *s, float *f) { s->tag = 1; *f = 0; return s->tag; }
long member_pointer(union u *u, float *f) { long *q = &u->i; *q = 1; *f = 0; return *q; }
long too_large(struct s *s) { gl = 1; s->u.f = 0; return gl; }
long another_place(struct s *s) { g2.m = 1; s->u.f = 0; return g2.m; }
"#;

const UNION_MEMBER: &[&str] = &[
    "member_type",
    "member_type_load",
    "two_stores",
    "nested_in_struct",
    "struct_in_union",
    "initial_sequence",
    "array_of_unions",
    "array_member",
    "cast_back",
    "char_array",
    "anonymous",
    "chains",
    "outer_union",
    "pointer_member",
    "whole_copy",
    "declared_union",
    "declared_long",
    "declared_array",
    "declared_struct",
    "local",
];
const UNION_OTHER: &[&str] = &[
    "other_type",
    "other_union",
    "other_struct",
    "char_member",
    "octet_array",
    "bit_field",
    "beside",
    "nested_other",
    "declared_other",
    "declared_union_other",
];
const NO_UNION: &[&str] = &[
    "beside_union",
    "beside_anonymous",
    "member_pointer",
    "too_large",
    "another_place",
];

/// An access through a member of a union may touch an object of the type of any member the
/// union holds, whatever member it names: GCC gives it the alias set of the union and
/// clang no type at all, and both read `u->i` again after `*f = 0`.  A binary that keeps
/// the value was proved (the rules compared the type of the member named with the other
/// lvalue's); it is rejected.  Where the union has no member of the other type the
/// compilers differ: GCC keeps the value, which is proved, GCC being known to have built
/// the unit; clang reads it again, and the binary that does not is rejected for clang.
#[test]
fn an_access_through_a_union_aliases_what_its_compiler_says() {
    let src = write("unions.c", UNIONS);
    if let Some(good) = compile(GCC, &[&src], "unions-gcc", &[]) {
        let r = check(&good, &[&src]);
        expect(&r, UNION_MEMBER, true, "GCC, built as written");
        expect(&r, UNION_OTHER, true, "GCC, built as written");
        expect(&r, NO_UNION, true, "GCC, built as written");
        let folded = compile(GCC, &[&src], "unions-gcc-folded", &["-DFOLDED"]).unwrap();
        let r = check(&folded, &[&src]);
        // (A union that holds an array of `char` stands for every type only from GCC 14.3:
        // an earlier GCC keeps the value itself, and what it keeps is proved.)
        let typeless = gcc_reads_char_arrays_as_typeless();
        let (by_array, rest): (Vec<&str>, Vec<&str>) = UNION_MEMBER.iter().partition(|n| **n == "char_array");
        expect(&r, &rest, false, "GCC, a member's object not read again");
        match typeless {
            Some(true) => expect(&r, &by_array, false, "GCC, a member's object not read again"),
            Some(false) => expect(&r, &by_array, true, "GCC before 14.3, a union with an array of char"),
            None => eprintln!("skipping char_array: the version of GCC does not tell how it reads it"),
        }
    }
    if let Some(good) = compile(CLANG, &[&src], "unions-clang", &[]) {
        let r = check(&good, &[&src]);
        expect(&r, UNION_MEMBER, true, "clang, built as written");
        expect(&r, UNION_OTHER, true, "clang, built as written");
        expect(&r, NO_UNION, true, "clang, built as written");
        let folded = compile(CLANG, &[&src], "unions-clang-folded", &["-DFOLDED", "-DOTHER_FOLDED"]).unwrap();
        let r = check(&folded, &[&src]);
        expect(&r, UNION_MEMBER, false, "clang, a member's object not read again");
        expect(
            &r,
            UNION_OTHER,
            false,
            "clang, an object of another type not read again",
        );
    }
}

const CHAR_ARRAYS: &str = r#"
#ifdef FOLDED
#define AGAIN(x, v) (v)
#else
#define AGAIN(x, v) (x)
#endif
typedef unsigned char u8;
typedef char name_t[4];
struct name { char c[4]; long z; };
struct padded { unsigned char pad[4]; char c; long z; };
struct named { name_t n; long z; };
struct wrap { struct name in; long w; };
struct flag { char c; long z; };
struct one { long m; };
struct octets { u8 pad[4]; char c; long z; };
struct points { char (*c)[4]; char k; long z; };
struct pair { char c[4]; long y; long z; };

/* A structure that holds an array of char: GCC reads the first object again. */
long element(struct name *u, int *p) { *p = 1; u->c[0] = 0; return AGAIN(*p, 1); }
long beside_array(struct padded *u, int *p) { *p = 1; u->c = 0; return AGAIN(*p, 1); }
long other_structure(struct name *u, struct one *p) { p->m = 1; u->z = 0; return AGAIN(p->m, 1); }
long array_typedef(struct named *u, struct one *p) { p->m = 1; u->z = 0; return AGAIN(p->m, 1); }
long held(struct wrap *u, struct flag *p) { u->w = 1; p->c = 0; return AGAIN(u->w, 1); }
long character(struct name *u, struct flag *p) { u->z = 1; p->c = 0; return AGAIN(u->z, 1); }
long same_type(struct pair *p, struct pair *q) { p->y = 1; q->z = 0; return AGAIN(p->y, 1); }
long element_beside(struct name *p, struct name *q) { p->z = 0x51525357; q->c[1] = 0; return AGAIN(p->z, 0x51525357); }

/* No array of char itself: an array of a typedef of one, a pointer to an array, a
   member of another type.  GCC keeps the value. */
long octet_array(struct octets *u, int *p) { *p = 1; u->c = 0; return *p; }
long array_pointer(struct points *u, int *p) { *p = 1; u->k = 0; return *p; }
long plain_member(struct flag *u, int *p) { *p = 1; u->c = 0; return *p; }
long other_type(struct name *u, int *p) { *p = 1; u->z = 0; return *p; }
"#;

const CHAR_ARRAY: &[&str] = &[
    "element",
    "beside_array",
    "other_structure",
    "array_typedef",
    "held",
    "character",
    "same_type",
    "element_beside",
];
const NO_CHAR_ARRAY: &[&str] = &["octet_array", "array_pointer", "plain_member", "other_type"];

/// GCC gives a structure that holds an array of `char`, `signed char` or `unsigned char`
/// (written so, not through a typedef of the element type) the alias set of a character
/// type: the structure's type then tells its members apart from nothing, and GCC reads an
/// `int` again after a store to a `char` member of it, or a `long` member of another
/// structure after a store to its own, or a member of such a structure after a store to
/// another member through a second pointer to the same type.  A binary that keeps the value
/// was proved as GCC's own rule; it is rejected.  A structure with no such array is read as
/// before.
///
/// So from GCC 14.3.  An earlier GCC tells such a structure from other types as it does
/// any structure, and keeps the value itself: what it builds is proved, and so is the
/// binary that keeps the value (CI's GCC 13 built `em_label` of `tests/corpus/joins.c` so,
/// and it was reported as different).
#[test]
fn a_structure_with_a_char_array_tells_nothing_apart_for_gcc() {
    let src = write("char-arrays.c", CHAR_ARRAYS);
    let Some(good) = compile(GCC, &[&src], "char-arrays-gcc", &[]) else {
        return;
    };
    let r = check(&good, &[&src]);
    expect(&r, CHAR_ARRAY, true, "GCC, built as written");
    expect(&r, NO_CHAR_ARRAY, true, "GCC, built as written");
    let folded = compile(GCC, &[&src], "char-arrays-gcc-folded", &["-DFOLDED"]).unwrap();
    let r = check(&folded, &[&src]);
    match gcc_reads_char_arrays_as_typeless() {
        Some(true) => expect(&r, CHAR_ARRAY, false, "GCC, an object not read again"),
        Some(false) => expect(&r, CHAR_ARRAY, true, "GCC before 14.3, an object not read again"),
        None => eprintln!("skipping: the version of GCC does not tell how it reads the structure"),
    }
}

/// The same binary under each version of GCC that `--compiler` may name, for an object
/// that records no compiler: the binary that keeps the value across the store is what GCC
/// 13.2 and 14.2 build, and is proved for them; for GCC 14.3 and 16 it is different.  A
/// snapshot of the 14 branch after 14.2 is told by its date, which `--compiler` does not
/// give: then neither reading is known to be the build's, and the function is neither
/// proved nor reported as different.  A union that holds such an array goes the same way.
#[test]
fn a_structure_with_a_char_array_is_read_as_the_version_of_gcc_does() {
    use cverif::c::target::Compiler;
    let src = write("char-arrays-versions.c", CHAR_ARRAYS);
    let unions = write("unions-versions.c", UNIONS);
    let flags = ["-g0", "-DFOLDED"];
    let Some(folded) = compile(GCC, &[&src], "char-arrays-versions-folded", &flags) else {
        return;
    };
    let folded_union = compile(GCC, &[&unions], "unions-versions-folded", &flags).unwrap();
    for (version, proved) in [
        ((13, 2, 1), Some(true)),
        ((14, 2, 0), Some(true)),
        ((14, 2, 1), None),
        ((14, 3, 0), Some(false)),
        ((15, 1, 0), Some(false)),
        ((16, 2, 1), Some(false)),
    ] {
        let compiler = Some(Compiler::Gcc(version.0, version.1, version.2));
        let what = format!("named GCC {version:?}, an object not read again");
        let r = check_as(&folded, &[&src], compiler);
        let u = check_as(&folded_union, &[&unions], compiler);
        match proved {
            Some(p) => {
                expect(&r, CHAR_ARRAY, p, &what);
                expect(&u, &["char_array"], p, &what);
            }
            None => {
                for (r, names) in [(&r, CHAR_ARRAY), (&u, &["char_array"][..])] {
                    for n in names {
                        let f = r.funcs.iter().find(|f| f.name == *n).unwrap();
                        assert!(
                            !matches!(f.status, Status::Proved | Status::Mismatch(_)),
                            "{what}: {n} is {}\n{}",
                            f.status.label(),
                            describe(r)
                        );
                    }
                }
            }
        }
        // (What needs no such array is read the same by all of them.)
        expect(&u, &["member_type", "nested_in_struct"], false, &what);
    }
}

const PATHS: &str = r#"
#ifdef FOLDED
#define AGAIN(x, v) (v)
#else
#define AGAIN(x, v) (x)
#endif
#ifdef OTHER_FOLDED
#define OTHER(x, v) (v)
#else
#define OTHER(x, v) (x)
#endif
#ifdef RULE_OFF
#define KEPT(x, v) (v)
#else
#define KEPT(x, v) (x)
#endif
#define ONE 0x51525357
typedef unsigned char u8;
struct one { long m; };
struct two { long a; long b; };
struct pair { int x; int y; };
struct mixed { int a; long m; };
struct in { int a; short b; };
struct out { int k; struct in in; long z; };
struct nest { struct one b; int t; };
struct bytes { u8 x; u8 c; };
struct word { short a; char c; };
struct flex { int n; long d[]; };
struct bits { u8 a : 3; u8 b : 5; short s; };
struct field { unsigned a : 3; unsigned w; };
struct list { long a[2]; long z; };
struct tail { long z; long a[2]; };
struct counts { int n; int a[4]; int m; };
struct rows { struct in v[2]; int t; };
struct flag { char c; long z; };
long g, ga[2], ga4[4];
int gi, gia[2];
short gsa[8];
char gca[8];
struct in gina[4];
struct mixed gmixed;
extern int sink;
void *lend(void *);

/* An object the source accesses by name, and a member reached through a pointer to a
   structure that fits in the object and has a member of its type: both compilers read
   the object again.  So do they after a store through a pointer to a member, whatever
   else the program reads through the structure. */
long declared(struct one *b) { g = ONE; b->m = 0; return AGAIN(g, ONE); }
long declared_load(struct one *b) { b->m = ONE; g = 0; return AGAIN(b->m, ONE); }
long declared_array(struct one *b) { ga[1] = ONE; b->m = 0; return AGAIN(ga[1], ONE); }
long declared_element(struct one *b, int i) { ga4[i] = ONE; b->m = 0; return AGAIN(ga4[i], ONE); }
long last_element(struct two *t) { ga4[3] = ONE; t->a = 0; return AGAIN(ga4[3], ONE); }
long local(void) { long x; struct one *b = lend(&x); x = ONE; b->m = 0; return AGAIN(x, ONE); }
long parameter(long x) { struct one *b = lend(&x); x = ONE; b->m = 0; return AGAIN(x, ONE); }
int bytes(struct bytes *s) { gca[5] = 0x57; s->c = 0; return AGAIN(gca[5], 0x57); }
int held(struct out *o) { gina[3].a = ONE; o->in.a = 0; return AGAIN(gina[3].a, ONE); }
int local_held(void) { struct in x[2]; struct out *o = lend(x); x[1].a = ONE; o->in.a = 0; return AGAIN(x[1].a, ONE); }
long nested(struct nest *n) { ga4[3] = ONE; n->b.m = 0; return AGAIN(ga4[3], ONE); }
long whole(struct one *b, struct one *v) { ga4[1] = ONE; *b = *v; return AGAIN(ga4[1], ONE); }
int flexible(struct flex *f) { gi = ONE; f->n = 0; return AGAIN(gi, ONE); }
int bit_field(struct bits *s) { gsa[1] = 0x5357; s->a = 0; return AGAIN(gsa[1], 0x5357); }
long member_address(struct two *p, struct two *q) { p->a = ONE; sink = q->a; long *r = &q->b; *r = 0; return AGAIN(p->a, ONE); }
long element_address(struct list *p, struct list *q) { p->z = ONE; long *r = &q->a[1]; *r = 0; return AGAIN(p->z, ONE); }
int formed(struct out *o) { gi = ONE; int *r = &o->k; *r = 0; return AGAIN(gi, ONE); }
int formed_local(void) { int x; struct out *o = lend(&x); x = ONE; o->z = 2; int *r = &o->k; *r = 0; return AGAIN(x, ONE); }
int other_structure(struct out *o, struct pair *q) { q->x = ONE; o->z = 2; int *r = &o->k; *r = 0; return AGAIN(q->x, ONE); }

/* What GCC keeps and clang reads again: an object smaller than the structure, an
   element of an array or a bit-field against another member of the same structure type,
   an element of an array of a structure against an object of its type, a whole structure
   stored against an object of a type it has no member of. */
int larger(struct pair *s) { gi = ONE; s->x = 0; return OTHER(gi, ONE); }
int larger_load(struct pair *s) { s->x = ONE; gi = 0; return OTHER(s->x, ONE); }
int larger_local(void) { int x; struct pair *s = lend(&x); x = ONE; s->x = 0; return OTHER(x, ONE); }
long element(struct list *p, struct list *q) { p->z = ONE; q->a[1] = 0; return OTHER(p->z, ONE); }
long element_index(struct list *p, struct list *q, int i) { p->z = ONE; q->a[i] = 0; return OTHER(p->z, ONE); }
long after_the_end(struct tail *p, struct tail *q, int i) { p->z = ONE; q->a[i] = 0; return OTHER(p->z, ONE); }
unsigned beside_bits(struct field *p, struct field *q) { p->w = ONE; q->a = 0; return OTHER(p->w, ONE); }
int element_object(struct counts *q, int i) { gi = ONE; q->a[i] = 0; return OTHER(gi, ONE); }
int whole_other(struct two *b, struct two *v) { gia[1] = ONE; *b = *v; return OTHER(gia[1], ONE); }
int whole_pointer(struct two *b, struct two *v, int *q) { *q = ONE; *b = *v; return OTHER(*q, ONE); }

/* What both keep: a member that does not fit in the object with what lies before it, a
   member of another type, an unrelated structure, two members of one structure type or
   of two elements of an array of it (also where one is assigned with `+=`, whose store
   comes after the reads of its operand), a member beside the structure the other pointer
   points to, and a pointer to a member that lies past the object. */
int beyond(struct pair *s) { gi = ONE; s->y = 0; return gi; }
int beyond_array(struct pair *s) { gia[0] = ONE; s->y = 0; return gia[0]; }
int beyond_local(void) { int x; struct pair *s = lend(&x); x = ONE; s->y = 0; return x; }
long second_member(struct mixed *s) { g = ONE; s->m = 0; return g; }
int other_type(struct one *b) { gi = ONE; b->m = 0; return gi; }
int character(struct word *s) { gi = ONE; s->c = 0; return gi; }
int unrelated(struct pair *s) { gmixed.a = ONE; s->x = 0; return gmixed.a; }
long two_members(struct two *p, struct two *q) { p->a = ONE; q->b = 0; return KEPT(p->a, ONE); }
long beside_character(struct flag *p, struct flag *q) { p->z = ONE; q->c = 5; return p->z; }
long two_elements(struct two *a, int i, int j) { a[i].a = ONE; a[j].b = 0; return a[i].a; }
int beside_held(struct out *o) { gina[3].a = ONE; o->k = 0; return gina[3].a; }
int other_member(struct out *o, struct in *i) { o->in.a = ONE; i->b = 0; return o->in.a; }
int beside_rows(struct rows *p, struct rows *q, int i) { p->v[i].a = ONE; q->t = 0; return p->v[i].a; }
long formed_beyond(struct two *q) { g = ONE; sink = q->a; long *r = &q->b; *r = 0; return g; }
int local_element(void) { struct pair x; struct counts *q = lend(&x); x.x = ONE; q->a[0] = 0; return x.x; }
void sums(struct two *a, const struct two *x) { a->b += x->b; a->a += x->a; a->a += a->b < x->b; }
"#;

const PATHS_BOTH: &[&str] = &[
    "declared",
    "declared_load",
    "declared_array",
    "declared_element",
    "last_element",
    "local",
    "parameter",
    "bytes",
    "held",
    "local_held",
    "nested",
    "whole",
    "flexible",
    "bit_field",
    "member_address",
    "element_address",
    "formed",
    "formed_local",
    "other_structure",
];
const PATHS_GCC_KEEPS: &[&str] = &[
    "larger",
    "larger_load",
    "larger_local",
    "element",
    "element_index",
    "after_the_end",
    "beside_bits",
    "element_object",
    "whole_other",
    "whole_pointer",
];
const PATHS_KEPT: &[&str] = &[
    "beyond",
    "beyond_array",
    "beyond_local",
    "second_member",
    "other_type",
    "character",
    "unrelated",
    "two_members",
    "beside_character",
    "two_elements",
    "beside_held",
    "other_member",
    "beside_rows",
    "formed_beyond",
    "local_element",
    "sums",
];

/// A member access through a pointer used to be taken to put a whole structure of that
/// type at the pointer, apart from every declared object of another type and from every
/// other structure it does not coincide with.  The compilers assume less, and only of two
/// accesses at a time.  Both read `g` again in `g = 1; b->m = 0; return g;` for a `long`
/// object and a structure of one `long`, and `p->a` again after a store through `&q->b`;
/// a binary that keeps the value was proved, and is rejected.  Where GCC alone keeps a
/// value (an object smaller than the structure, an element of an array beside a member of
/// the same structure type), the binary is proved where GCC is known to have built the
/// unit, and rejected for clang and where the compiler is not known.
///
/// That two structures of one type are one or apart is a rule of strict aliasing too: with
/// `-fno-strict-aliasing` both compilers read `p->a` again after `q->b = 0`, and a binary
/// that does not is rejected (it used to be proved whatever the options).
#[test]
fn a_member_access_says_what_the_compilers_take_of_it() {
    let src = write("paths.c", PATHS);
    if let Some(off) = compile(GCC, &[&src], "paths-gcc-off", &["-fno-strict-aliasing"]) {
        let r = check(&off, &[&src]);
        expect(&r, &["two_members"], true, "GCC, -fno-strict-aliasing");
        let kept = compile(
            GCC,
            &[&src],
            "paths-gcc-off-kept",
            &["-fno-strict-aliasing", "-DRULE_OFF"],
        )
        .unwrap();
        let r = check(&kept, &[&src]);
        expect(
            &r,
            &["two_members"],
            false,
            "GCC, -fno-strict-aliasing, a member not read again",
        );
    }
    if let Some(good) = compile(GCC, &[&src], "paths-gcc", &[]) {
        let r = check(&good, &[&src]);
        expect(&r, PATHS_BOTH, true, "GCC, built as written");
        expect(&r, PATHS_GCC_KEEPS, true, "GCC, built as written");
        expect(&r, PATHS_KEPT, true, "GCC, built as written");
        let folded = compile(GCC, &[&src], "paths-gcc-folded", &["-DFOLDED"]).unwrap();
        let r = check(&folded, &[&src]);
        expect(&r, PATHS_BOTH, false, "GCC, an object not read again");
        // The same build with no record of its compiler: what either compiler takes to
        // alias counts, so what GCC alone keeps is not proved.
        let unknown = compile(GCC, &[&src], "paths-unknown", &["-g0", "-fno-ident"]).unwrap();
        let r = check(&unknown, &[&src]);
        expect(&r, PATHS_BOTH, true, "compiler not known, built as written");
        // Without even a .comment, long may also alias int (Program::distinct_long).
        let kept: Vec<_> = PATHS_KEPT.iter().copied().filter(|&n| n != "other_type").collect();
        expect(&r, &kept, true, "compiler not known, built as written");
        expect(&r, &["other_type"], false, "compiler not known, long may alias int");
        expect(&r, PATHS_GCC_KEEPS, false, "compiler not known, what GCC alone keeps");
        let folded = compile(GCC, &[&src], "paths-unknown-folded", &["-g0", "-fno-ident", "-DFOLDED"]).unwrap();
        let r = check(&folded, &[&src]);
        expect(&r, PATHS_BOTH, false, "compiler not known, an object not read again");
    }
    if let Some(good) = compile(CLANG, &[&src], "paths-clang", &[]) {
        let r = check(&good, &[&src]);
        expect(&r, PATHS_BOTH, true, "clang, built as written");
        expect(&r, PATHS_GCC_KEEPS, true, "clang, built as written");
        expect(&r, PATHS_KEPT, true, "clang, built as written");
        let folded = compile(CLANG, &[&src], "paths-clang-folded", &["-DFOLDED", "-DOTHER_FOLDED"]).unwrap();
        let r = check(&folded, &[&src]);
        expect(&r, PATHS_BOTH, false, "clang, an object not read again");
        expect(&r, PATHS_GCC_KEEPS, false, "clang, what GCC alone keeps");
    }
}

/// (the pointed-to types of an object and of the lvalue of a store; whether `f`, which
/// stores through the second where the object has the first, and `g`, which stores through
/// the second where the object is a `const struct s *` member, are proved to keep the object.)
type PointerPair = (&'static str, &'static str, bool, bool);

/// Pointer types that are told apart: incompatible ones (C11 6.7.6.1p2) that GCC gives two
/// alias sets, whatever the options.
const POINTERS_APART: &[PointerPair] = &[
    ("struct s *", "unsigned char *", true, true),
    ("int *", "char *", true, true),
    ("int **", "int *", true, true),
    ("char **", "int **", true, true),
    ("int *", "float *", true, true),
    ("int *", "_Bool *", true, true),
    ("short *", "int *", true, true),
    ("arr4 *", "int **", true, true),
    ("struct s *", "struct t *", true, true),
    ("union u *", "struct s *", true, false),
    ("an1 *", "struct s *", true, false),
    ("an1 *", "int *", true, true),
    ("an1 *", "anu *", true, true),
];

/// Pointer types that are not: compatible ones, those GCC or the standard lets meet (a
/// pointer to `void`, qualifiers at any level, an array and its elements, an incomplete
/// structure, two structures without a tag), and those cverif does not look into (signed
/// and unsigned variants, functions).
const POINTERS_MEET: &[PointerPair] = &[
    ("int *", "int *", false, true),
    ("int *", "void *", false, false),
    ("int **", "void **", false, false),
    ("int *", "const int *", false, true),
    ("int *const *", "int **", false, true),
    ("arr4 *", "int *", false, true),
    ("int *", "unsigned *", false, true),
    ("char *", "signed char *", false, true),
    ("struct inc *", "int *", false, true),
    ("struct s *", "struct inc *", false, false),
    ("an1 *", "an2 *", false, true),
    ("fn0 *", "int *", false, true),
    ("fn0 *", "fn1 *", false, false),
    ("struct t *", "const struct s *", true, false),
];

/// One `f` and one `g` for each pair.  `folded`: as a compiler that takes the store not to
/// change the object makes them, with the value read before the store.
fn pointer_source(pairs: &[PointerPair], folded: bool, prefix: &str) -> String {
    let mut text = String::from(
        "struct s { int a; }; struct t { int a; }; struct inc; union u { int a; float f; };\n\
         typedef struct { int a; } an1; typedef struct { int a; } an2;\n\
         typedef union { int a; float f; } anu;\n\
         typedef int arr4[4]; typedef void fn0(void); typedef int fn1(int);\n\
         struct dev { const void *desc; const struct s *config; unsigned char *buf; };\n",
    );
    text.push_str(prefix);
    for (i, (object, lvalue, _, _)) in pairs.iter().enumerate() {
        let (kept, member) = if folded { ("0", "c") } else { ("*a", "d->config") };
        text.push_str(&format!(
            "typedef {object} A{i}; typedef {lvalue} B{i};\n\
             A{i} f{i}(A{i} *a, B{i} *b, B{i} v) {{ *a = 0; *b = v; return {kept}; }}\n\
             int g{i}(struct dev *d, B{i} *b, B{i} v) {{\n\
             \tconst struct s *c = d->config; *b = v; return {member} != 0 && c != 0; }}\n"
        ));
    }
    text
}

/// An object of a pointer type is not changed by a store through an lvalue of another
/// pointer type where the two are incompatible and the compilers tell them apart (issue
/// #190's follow-up: `*buf = dev->ctrl_buf` through a `uint8_t **`, after which GCC used
/// the `dev->config` it had read before, a `const struct usb_config_descriptor *`).  The
/// binaries here are what a compiler makes that relies on it: where the two types may
/// designate one object they differ from the source, and are a MISMATCH.
#[test]
fn a_pointer_object_is_told_from_one_of_another_pointer_type() {
    let pairs: Vec<PointerPair> = [POINTERS_APART, POINTERS_MEET].concat();
    let source = write("pointers.c", &pointer_source(&pairs, false, ""));
    let folded = write("pointers-folded.c", &pointer_source(&pairs, true, ""));
    for (cc, name) in [(GCC, "gcc"), (GCC_M4, "gcc-m4"), (CLANG, "clang")] {
        let Some(obj) = compile(cc, &[&folded], &format!("pointers-folded-{name}"), &[]) else {
            continue;
        };
        let r = check(&obj, &[&source]);
        for (i, (object, lvalue, f, g)) in pairs.iter().enumerate() {
            let what = format!("{name}: an object of type {object} and a store through {lvalue}");
            expect(&r, &[&format!("f{i}")], *f, &what);
            let what = format!("{name}: a const struct s * member and a store through {lvalue}");
            expect(&r, &[&format!("g{i}")], *g, &what);
        }
        // The compiler's own build of the source, which keeps what it takes to be apart.
        let Some(obj) = compile(cc, &[&source], &format!("pointers-{name}"), &[]) else {
            continue;
        };
        let r = check(&obj, &[&source]);
        let names: Vec<String> = (0..POINTERS_APART.len())
            .flat_map(|i| [format!("f{i}"), format!("g{i}")])
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        expect(&r, &names, true, &format!("{name}: its own build"));
    }
    // Where a type of the program is declared `may_alias`, no pointer type is told from
    // another (an lvalue of one may then be made to designate any object).
    let marked = "typedef int __attribute__((may_alias)) loose;\nint peek(loose *p) { return *p; }\n";
    let source = write("pointers-marked.c", &pointer_source(POINTERS_APART, false, marked));
    let folded = write(
        "pointers-marked-folded.c",
        &pointer_source(POINTERS_APART, true, marked),
    );
    let Some(obj) = compile(GCC, &[&folded], "pointers-marked-folded", &[]) else {
        return;
    };
    let r = check(&obj, &[&source]);
    for (i, (_, _, _, g)) in POINTERS_APART.iter().enumerate() {
        expect(&r, &[&format!("f{i}")], false, "a may_alias type in the program");
        if *g {
            expect(&r, &[&format!("g{i}")], false, "a may_alias type in the program");
        }
    }
}
