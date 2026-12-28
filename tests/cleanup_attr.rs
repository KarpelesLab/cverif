//! GNU C's `cleanup` attribute (issue #263): `__attribute__((cleanup(f)))` on a variable of a
//! block makes the compiler call `f` with the variable's address whenever control leaves the
//! variable's scope: at the end of its block, at a `return` (after the value returned is
//! computed), a `break`, a `continue` or a `goto` out of it; several variables are cleaned
//! in the reverse order of their declarations.  Firmware uses it to zero buffers of secrets
//! and to give locks back on every way out of a function.
//!
//! The functions of `corpus/cleanup_attr/cleanup.c` are proved with GCC and clang; binaries
//! built from a source that leaves the cleanup out on one way out, runs two in the other
//! order, or runs one before the value returned is taken are differences.  What the model
//! does not represent is reported unsupported, with the form named: nothing is verified as
//! if the attribute were not there.
//!
//! The tests that need a cross compiler skip themselves when it is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const CONFIGS: [&[&str]; 4] = [
    &["arm-none-eabi-gcc", "-mcpu=cortex-m3", "-mthumb"],
    &["arm-none-eabi-gcc", "-mcpu=cortex-m0plus", "-mthumb"],
    &["clang", "--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-mthumb"],
    &["clang", "--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb"],
];
const LEVELS: [&str; 3] = ["-O0", "-Os", "-O2"];

/// The functions of `cleanup.c` a binary has at every level (the cleanup functions, which
/// are `static`, are inlined where the compiler optimises).
const FUNCS: [&str; 15] = [
    "secret",
    "locked",
    "two",
    "value",
    "whole",
    "spellings",
    "rounds",
    "header",
    "jumps",
    "cases",
    "inner",
    "plain",
    "nothing",
    "leaves",
    "breaks",
];

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/cleanup_attr/cleanup.c")
}

fn dir(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cleanup_attr").join(test);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The object `config` makes of `src` at `level` with `MUTANT` defined as `mutant`, in the
/// directory of `test`; None (after a `skipping` line) when the compiler is missing.
fn build(test: &str, config: &[&str], level: &str, mutant: u32, src: &Path) -> Option<Image> {
    let obj = dir(test).join(format!(
        "{}{}{level}-{mutant}.o",
        config[0],
        config[1..].concat().replace(['=', '-'], "")
    ));
    toolchain::compile_or_skip(
        Command::new(config[0])
            .args(&config[1..])
            .args([level, "-w", "-ffreestanding", "-c"])
            .arg(format!("-DMUTANT={mutant}"))
            .arg(src)
            .arg("-o")
            .arg(&obj),
        "the cleanup tests",
    )?;
    Some(Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF"))
}

/// The results of the functions of `src` (read without `MUTANT`) in `image`.
fn check(image: &Image, src: &Path) -> Report {
    let srcs = [src.to_path_buf()];
    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    verify(&prog, image, &opts)
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()))
        .collect()
}

/// The program of `text`, read with the default options.
fn parse(test: &str, name: &str, text: &str) -> Result<cverif::c::ast::Program, String> {
    let path = dir(test).join(name);
    std::fs::write(&path, text).unwrap();
    cverif::c::parse_files(std::slice::from_ref(&path), &Default::default())
}

/// Every function of the corpus is proved, with both compilers, with and without
/// optimisation: the buffer zeroed and the lock given back on every way out (BitBox02's
/// `UTIL_CLEANUP_32` and its lock), two variables, the value returned taken first, every
/// spelling of the attribute, the body of a loop, the variable of a `for` statement, jumps
/// out of the scope and back before the declaration, a block of a `switch`, a statement
/// expression (also one that a `return` or a `break` leaves), a variable without an
/// initializer.  Before, each was unsupported.
#[test]
fn cleanups_are_proved() {
    let src = corpus();
    for config in CONFIGS {
        for level in LEVELS {
            let what = format!("{config:?} {level}");
            let Some(image) = build("proved", config, level, 0, &src) else {
                continue;
            };
            let r = check(&image, &src);
            for name in FUNCS {
                let f = (r.funcs.iter().find(|f| f.name == name))
                    .unwrap_or_else(|| panic!("{what}: no result for {name}\n{}", describe(&r)));
                assert_eq!(f.status, Status::Proved, "{what}: {name}\n{}", describe(&r));
            }
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(&r));
            }
        }
    }
}

/// A binary built from a source that does something else than the attribute is a difference
/// in the function it changes, and only there: one that does not zero the buffer on the
/// first way out (1), one that cleans two variables in the order of their declarations (2),
/// one that runs the cleanup before the value returned is taken (3).
#[test]
fn other_cleanups_are_differences() {
    let src = corpus();
    for config in CONFIGS {
        for level in LEVELS {
            for (mutant, changed, says) in [
                (1, "secret", "wipe"),
                (2, "two", "binary calls first where the source is calling second"),
                (3, "value", "return value"),
            ] {
                let what = format!("{config:?} {level} mutant {mutant}");
                let Some(image) = build("differences", config, level, mutant, &src) else {
                    continue;
                };
                let r = check(&image, &src);
                assert!(r.funcs.iter().any(|f| f.name == changed), "{what}\n{}", describe(&r));
                for f in &r.funcs {
                    if f.name == changed {
                        assert!(
                            matches!(&f.status, Status::Mismatch(m) if m.contains(says)),
                            "{what}: {changed} should differ ({says})\n{}",
                            describe(&r)
                        );
                    } else {
                        assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(&r));
                    }
                }
            }
        }
    }
}

/// The reproducer of issue #263: the call of the cleanup function, inlined after the value
/// returned is computed, is proved; with the binary of the function without the attribute
/// (the lock never given back) it is a difference.
#[test]
fn the_reported_function_is_proved() {
    let text = "
#if MUTANT
#define CLEAN
#else
#define CLEAN __attribute__((__cleanup__(unlock)))
#endif
void unlock(int *p);
int locked_op(int x);
int run(int x)
{
    int token CLEAN = x;
    return locked_op(token);
}
volatile int hw;
void unlock(int *p) { hw = *p; }
int locked_op(int x) { return x + hw; }
";
    let src = dir("reported").join("cl.c");
    std::fs::write(&src, text).unwrap();
    for config in CONFIGS {
        for level in LEVELS {
            let what = format!("{config:?} {level}");
            let Some(image) = build("reported", config, level, 0, &src) else {
                continue;
            };
            let r = check(&image, &src);
            assert_eq!(r.funcs.len(), 3, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(&r));
            }
            let Some(image) = build("reported", config, level, 1, &src) else {
                continue;
            };
            let r = check(&image, &src);
            for f in &r.funcs {
                if f.name == "run" {
                    assert!(matches!(f.status, Status::Mismatch(_)), "{what}\n{}", describe(&r));
                } else {
                    assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(&r));
                }
            }
        }
    }
}

const DECLS: &str = "
void rel(int *);
void relv(void *);
void two_args(int *, int);
void by_value(int);
void many(int *, ...);
int g(int);
int notfn;
struct pair { int a, b; };
void relp(struct pair *);
";

/// What the model does not represent of the attribute makes the function unsupported, and
/// the message says which form it is.  No function is verified as if the attribute were
/// not there.
#[test]
fn unmodelled_forms_are_unsupported() {
    let forms: &[(&str, &str)] = &[
        // A jump into the scope, past the declaration: GCC runs the function on a variable
        // nothing initialised, clang refuses the program.
        (
            "int f(int a) { if (a) goto in; { int x __attribute__((cleanup(rel))) = a; in: g(x); } return 0; }",
            "a goto into the scope of a variable with the attribute cleanup",
        ),
        (
            "int f(int a) { { int x __attribute__((cleanup(rel))) = a; { in: g(x); } } if (a) goto in; return 0; }",
            "a goto into the scope of a variable with the attribute cleanup",
        ),
        (
            "int f(int a) { switch (a) { case 0:; int x __attribute__((cleanup(rel))) = a; g(x); case 1: g(a); } return 0; }",
            "a case label in the scope of a variable with the attribute cleanup declared inside the switch",
        ),
        (
            "int f(int a) { switch (a) { case 0:; int x __attribute__((cleanup(rel))) = a; g(x); default: g(a); } return 0; }",
            "a case label in the scope of a variable with the attribute cleanup declared inside the switch",
        ),
        // Two on one variable: which one GCC calls depends on where they are written.
        (
            "int f(int a) { int x __attribute__((cleanup(rel), cleanup(rel))) = a; return g(x); }",
            "two attributes cleanup on one variable",
        ),
        (
            "int f(int a) { __attribute__((cleanup(rel))) int x __attribute__((cleanup(rel))) = a; return g(x); }",
            "two attributes cleanup on one variable",
        ),
        // Not a variable with automatic storage of a known size.
        (
            "int f(int a) { static int x __attribute__((cleanup(rel))); return g(x + a); }",
            "the attribute cleanup on a typedef, a function or a variable declared static or extern",
        ),
        (
            "int f(int a) { extern int x __attribute__((cleanup(rel))); return g(x + a); }",
            "the attribute cleanup on a typedef, a function or a variable declared static or extern",
        ),
        (
            "int f(int a) { typedef int T __attribute__((cleanup(rel))); T x = a; return g(x); }",
            "the attribute cleanup on a typedef, a function or a variable declared static or extern",
        ),
        (
            "int f(int a) { int x[a] __attribute__((cleanup(relv))); x[0] = a; return g(x[0]); }",
            "the attribute cleanup on a variable-length array",
        ),
        (
            "int f(int a) { __attribute__((cleanup(rel))); return g(a); }",
            "the attribute cleanup on no declaration",
        ),
        (
            "int f(int a) { __attribute__((cleanup(rel))) int; return g(a); }",
            "the attribute cleanup on a declaration that declares no variable",
        ),
        // Where GCC says the attribute does not apply to types, and ignores it.
        (
            "int f(int a) { int [[gnu::cleanup(rel)]] x = a; return g(x); }",
            "not the variable's",
        ),
        (
            "int f(int a) { int x[2] [[gnu::cleanup(relv)]] = {a, a}; return g(x[0]); }",
            "not the variable's",
        ),
        // Not in the declaration of the variable itself.
        (
            "int f(int a) { struct { int m __attribute__((cleanup(rel))); } s = {a}; return g(s.m); }",
            "not in the declaration of a variable of a block",
        ),
        (
            "int f(int a) { int x = (__attribute__((cleanup(rel))) int)a; return g(x); }",
            "not in the declaration of a variable of a block",
        ),
        (
            "int f(int a) { int (*h)(int b __attribute__((cleanup(rel)))) = g; return h(a); }",
            "not in the declaration of a variable of a block",
        ),
        // The argument.
        (
            "int f(int a) { int x __attribute__((cleanup(notfn))) = a; return g(x); }",
            "cleanup(notfn)",
        ),
        (
            "int f(int a) { int x __attribute__((cleanup(nowhere))) = a; return g(x); }",
            "cleanup(nowhere)",
        ),
        (
            "int f(int a) { int x __attribute__((cleanup(two_args))) = a; return g(x); }",
            "cleanup(two_args)",
        ),
        (
            "int f(int a) { int x __attribute__((cleanup(by_value))) = a; return g(x); }",
            "cleanup(by_value)",
        ),
        (
            "int f(int a) { int x __attribute__((cleanup(many))) = a; return g(x); }",
            "cleanup(many)",
        ),
        (
            "int f(int a) { int x __attribute__((cleanup(1))) = a; return g(x); }",
            "its argument is not the name of a function",
        ),
        (
            "int f(int a) { int x __attribute__((cleanup)) = a; return g(x); }",
            "its argument is not the name of a function",
        ),
        // A structure returned: GCC copies it before the cleanup function runs, clang may
        // return the variable itself.
        (
            "struct pair f(int a) { struct pair p __attribute__((cleanup(relp))) = {a, a}; return p; }",
            "a return of a structure or a union in the scope of a variable with the attribute cleanup",
        ),
        (
            "struct pair f(int a) { struct pair p = {a, a}; int x __attribute__((cleanup(rel))) = a; return p; }",
            "a return of a structure or a union in the scope of a variable with the attribute cleanup",
        ),
        // Jumps out of a statement expression in the first clause of a `for` statement.
        (
            "int f(int a) { for (int x __attribute__((cleanup(rel))) = ({ if (a) return 1; a; }); x < 3; x++) g(x); return 0; }",
            "a for statement that declares a variable with the attribute cleanup",
        ),
    ];
    for (i, (text, says)) in forms.iter().enumerate() {
        let text =
            format!("{DECLS}int before(int a) {{ return g(a); }}\n{text}\nint after(int a) {{ return g(a) + 1; }}\n");
        let prog = parse("unmodelled", &format!("form{i}.c"), &text).unwrap_or_else(|e| panic!("form {i}: {e}"));
        let f = |n: &str| prog.funcs.iter().find(|f| &*f.name == n).unwrap();
        let why = f("f")
            .unsupported
            .clone()
            .unwrap_or_else(|| panic!("form {i} is accepted: {text}"));
        assert!(why.contains(says) && why.contains("not modelled"), "form {i}: {why}");
        assert!(why.contains(&format!("form{i}.c:")), "form {i}: no location in {why}");
        // (Only the function that uses the form.)
        assert!(
            f("before").unsupported.is_none() && f("after").unsupported.is_none(),
            "form {i}"
        );
    }
}

/// Outside a function the attribute is of no variable of a block (GCC ignores it there,
/// with a warning): the unit is not read, as for the other attributes that are not modelled.
#[test]
fn the_attribute_outside_a_block_is_refused() {
    let forms = [
        "int x __attribute__((cleanup(rel)));\n",
        "int f(int a __attribute__((cleanup(rel)))) { return a; }\n",
        "struct s { int m __attribute__((cleanup(rel))); };\n",
        "typedef int T __attribute__((cleanup(rel)));\n",
        "[[gnu::cleanup(rel)]] int x;\n",
    ];
    for (i, text) in forms.iter().enumerate() {
        let Err(e) = parse("outside", &format!("form{i}.c"), &format!("{DECLS}{text}")) else {
            panic!("accepted: {text}");
        };
        assert!(e.contains("cleanup") && e.contains("is not modelled"), "form {i}: {e}");
    }
}

/// Other arrangements of the forms that are modelled are read: variables of nested blocks,
/// of the bodies of loops and of statement expressions (one of a structure too: both
/// compilers copy its value before the cleanup function runs), each of several declarators
/// after one attribute, the attribute after a `*` or inside the parentheses of a declarator,
/// arrays, structures, jumps out of the scope and back before the declaration.
#[test]
fn modelled_forms_are_read() {
    let accepted = "
int nested(int a) { { int x __attribute__((cleanup(rel))) = a; { int y __attribute__((cleanup(rel))) = a; if (a) return g(y); } g(x); } return 0; }
int looped(int a) { while (a) { int x __attribute__((cleanup(rel))) = a; if (g(x)) break; a--; } do { int y __attribute__((cleanup(rel))) = a; if (g(y)) continue; } while (a++ < 3); return a; }
int several(int a) { __attribute__((cleanup(rel))) int x = a, y = a + 1; int z = a, w __attribute__((cleanup(rel))) = a; return g(x + y + z + w); }
int pointer(int a) { int *p __attribute__((cleanup(relv))) = &a; int * __attribute__((cleanup(relv))) q = &a; int (__attribute__((cleanup(relv))) *r) = &a; return g(*p + *q + *r); }
int array(int a) { int v[2] __attribute__((cleanup(relv))) = {a, a}; return g(v[0]); }
int record(int a) { struct pair p __attribute__((cleanup(relp))) = {a, a}; return g(p.a); }
int expr(int a) { return ({ int x __attribute__((cleanup(rel))) = a; g(x); }) + ({ struct pair p __attribute__((cleanup(relp))) = {a, a}; p; }).b; }
int backward(int a) { again:; int x __attribute__((cleanup(rel))) = a; if (g(x)) { a--; goto again; } return a; }
int labelled(int a) { { int x __attribute__((cleanup(rel))) = a; if (g(x)) goto out; g(a); } out: return a; }
";
    let prog = parse("accepted", "accepted.c", &format!("{DECLS}{accepted}")).unwrap();
    for f in &prog.funcs {
        assert!(f.unsupported.is_none(), "{}: {:?}", f.name, f.unsupported);
    }
}
