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
/* A member next to a vector, and accesses that have nothing to do with one. */
int beside(struct both *b, int *q) { b->h = 1; *q = 0; return b->h; }
unsigned unrelated(unsigned *counter, unsigned short *status)
{
    *counter = 9;
    *status = 1;
    return *counter;
}
"#;

const LANE_TYPED: &[&str] = &["lane_type", "other_sign", "member", "whole", "lane_read", "in_union"];
const OTHER_TYPED: &[&str] = &["other_type", "other_member"];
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
