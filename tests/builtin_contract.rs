//! An explicit `__builtin_NAME` call is a call of the compiler's built-in: the C library's
//! function of that name, with its contract (`__builtin_memcpy` is C11 7.24.2.1's `memcpy`,
//! undefined where the objects overlap), in a hosted program and in a freestanding one,
//! whatever the program defines under the plain name (#242).
//!
//! The source side: the call never means the body of the program's function of the name.  A
//! `memcpy` of the program's own that is a forward byte loop does not make the built-in a
//! forward byte loop, and one that copies a byte less does not make it a short copy.
//!
//! The binary side stays verified from its bytes.  Where the compiler expands the built-in,
//! the expansion is compared with the contract.  Where it calls the symbol of the plain name,
//! the code there is what the call does: the result is a proof only where that code is proved
//! to be the library's function (the program's definition against the reference routine or
//! the contract, a routine without source against the contract), never because of its name.
//! `memcmp`, `strcmp`, `strcpy` and `strchr` have reference routines too: a definition of the
//! program's that is the library's function is proved to be whatever code the compiler made
//! of it, and one that is not (a byte short, bytes compared as `signed char`, a terminator
//! left out or passed over) is never taken for it.
//!
//! An ordinary call `memcpy(d, s, n)` of a function the program defines keeps its meaning: in
//! a freestanding program, what the definition's body does.
//!
//! The tests skip themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
mod support;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use support::mutate;

const GCC: &[&str] = &["arm-none-eabi-gcc", "-mcpu=cortex-m3", "-mthumb"];
const CLANG: &[&str] = &["clang", "--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb"];
const LEVELS: &[&str] = &["-O1", "-Os", "-O2"];
/// The levels the definitions compared with a reference routine are built at: what is proved
/// of them is proved of their source, whatever code the compiler makes of it.
const ALL_LEVELS: &[&str] = &["-O0", "-O1", "-Os", "-O2"];

/// The function of issue #242: a copy of 32 bytes written with the built-in, which the
/// compilers expand (GCC) or hand to the run-time library (clang).
const TILE: &str = "
struct tile {
    unsigned shape;
    unsigned char pixels[32];
};

struct tile tiles[32];

int paint(unsigned i, unsigned char *out, unsigned len)
{
    if (i >= 32 || !out || len < 32)
        return 1;
    __builtin_memcpy(out, tiles[i].pixels, sizeof tiles[i].pixels);
    return 0;
}
";

/// A copy of a length the compiler does not know: it calls `memcpy`.
const VARIABLE: &str = "
int paint(unsigned char *out, const unsigned char *in, unsigned len)
{
    if (!out || !in)
        return 1;
    __builtin_memcpy(out, in, len);
    return 0;
}
";

/// A copy of a known length too long to expand: it calls `memcpy`.
const LONG: &str = "
struct big { unsigned char b[300]; };
void paint(struct big *d, const struct big *s) { __builtin_memcpy(d, s, sizeof *d); }
";

/// The same copy as an assignment: the compiler's own call of `memcpy`.
const ASSIGNED: &str = "
struct big { unsigned char b[300]; };
void paint(struct big *d, const struct big *s) { *d = *s; }
";

/// The program's own `memcpy`: a forward byte loop, as in the issue.
const FORWARD: &str = "
void *memcpy(void *dest, const void *src, __SIZE_TYPE__ len)
{
    unsigned char *d = dest;
    const unsigned char *s = src;
    for (__SIZE_TYPE__ i = 0; i != len; ++i)
        d[i] = s[i];
    return dest;
}
";

/// Another `memcpy` that is the library's: it copies from the last byte down.
const BACKWARD: &str = "
void *memcpy(void *dest, const void *src, __SIZE_TYPE__ len)
{
    unsigned char *d = dest;
    const unsigned char *s = src;
    while (len--)
        d[len] = s[len];
    return dest;
}
";

/// A `memcpy` that is not the library's: it leaves the last byte out.
const SHORT: &str = "
void *memcpy(void *dest, const void *src, __SIZE_TYPE__ len)
{
    unsigned char *d = dest;
    const unsigned char *s = src;
    for (__SIZE_TYPE__ i = 0; i + 1 < len; ++i)
        d[i] = s[i];
    return dest;
}
";

/// Another that is not: it copies from the last byte down, from one byte too far.
const SHIFTED: &str = "
void *memcpy(void *dest, const void *src, __SIZE_TYPE__ len)
{
    unsigned char *d = dest;
    const unsigned char *s = src;
    while (len--)
        d[len] = s[len + 1];
    return dest;
}
";

/// The scratch directory of one test.  The tests run at the same time: each has a directory
/// of its own, named after it, so that none writes a source or an object another reads.
struct Dir(PathBuf);

impl Dir {
    fn of(test: &str) -> Dir {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("builtin_contract")
            .join(test);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    /// Write `text` to the file `name` of the directory.
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }
}

/// A build: the compiler, the level, and whether the program is hosted.
#[derive(Clone, Copy)]
struct Build {
    cc: &'static [&'static str],
    level: &'static str,
    hosted: bool,
}

impl Build {
    fn tag(&self) -> String {
        format!(
            "{}{}-{}",
            self.cc[0],
            self.level,
            if self.hosted { "hosted" } else { "freestanding" }
        )
    }
}

/// The builds of `ccs` at every level, hosted and freestanding.
fn builds(ccs: &[&'static [&'static str]]) -> Vec<Build> {
    builds_at(ccs, LEVELS)
}

/// The builds of `ccs` at each of `levels`, hosted and freestanding.
fn builds_at(ccs: &[&'static [&'static str]], levels: &[&'static str]) -> Vec<Build> {
    let mut all = Vec::new();
    for &cc in ccs {
        for &level in levels {
            for hosted in [true, false] {
                all.push(Build { cc, level, hosted });
            }
        }
    }
    all
}

/// Compile `src` for `b`, into an object beside it (in the directory of its test); None
/// (after a `skipping` line) when the compiler is missing.
fn compile(b: Build, src: &Path) -> Option<PathBuf> {
    let obj = src.with_file_name(format!("{}-{}.o", src.file_stem().unwrap().to_string_lossy(), b.tag()));
    toolchain::compile_or_skip(
        Command::new(b.cc[0])
            .args(&b.cc[1..])
            .args([b.level, "-w", "-c"])
            .args((!b.hosted).then_some("-ffreestanding"))
            // (GCC would make the loop of a `memcpy` of the program's own a call of `memcpy`.)
            .args((!b.cc[0].contains("clang")).then_some("-fno-tree-loop-distribute-patterns"))
            .arg(src)
            .arg("-o")
            .arg(&obj),
        "the built-in tests",
    )?;
    Some(obj)
}

/// The units `srcs` compiled for `b` and linked into one object named after `tag`, beside
/// them; with the object of the first unit.
fn link(b: Build, tag: &str, srcs: &[&Path]) -> Option<(PathBuf, PathBuf)> {
    let mut objs = Vec::new();
    for src in srcs {
        objs.push(compile(b, src)?);
    }
    let out = srcs[0].with_file_name(format!("{tag}.linked-{}.o", b.tag()));
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-ld")
            .args(["--no-warn-mismatch", "-r", "-o"])
            .arg(&out)
            .args(&objs),
        "the built-in tests",
    )?;
    Some((out, objs.swap_remove(0)))
}

/// A copy of the object `obj` without its debug information, and so without the options
/// GCC records there of each unit: nothing in it says whether the program is hosted.
fn without_records(obj: &Path) -> Option<PathBuf> {
    let out = obj.with_extension("bare.o");
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-objcopy")
            .arg("--strip-debug")
            .arg(obj)
            .arg(&out),
        "the built-in tests",
    )?;
    Some(out)
}

/// Does the object `obj` refer to `name` without defining it (its code calls it)?
fn refers_to(obj: &Path, name: &str) -> bool {
    let out = Command::new("arm-none-eabi-nm")
        .arg("-u")
        .arg(obj)
        .output()
        .expect("arm-none-eabi-nm");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| l.split_whitespace().last() == Some(name))
}

/// The results of the functions of `srcs` in `obj` (linked with the routines of the small
/// library and of libgcc it calls, see `support/minilib.rs`), read as a hosted program or a
/// freestanding one.
fn check(obj: &Path, srcs: &[&Path], hosted: bool) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    check_image(image, srcs, Some(hosted))
}

/// The results of the functions of `srcs` in `image`, read as a hosted program, a
/// freestanding one, or (None) as the image says, if it says.
fn check_image(image: Image, srcs: &[&Path], hosted: Option<bool>) -> Report {
    let srcs: Vec<PathBuf> = srcs.iter().map(|s| s.to_path_buf()).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let prog = parse(&srcs, &image, hosted);
            let mut r = verify(&prog, &image, &options());
            r.funcs.retain(|f| f.library.is_none());
            r
        })
        .unwrap()
        .join()
        .unwrap()
}

/// The program of `srcs`, read for the target of `image` as a hosted program or a
/// freestanding one (None: as nothing says).
fn parse(srcs: &[PathBuf], image: &Image, hosted: Option<bool>) -> cverif::c::ast::Program {
    let copts = {
        let mut built = cverif::c::Options::default().with_target(image);
        built.short_enums = image.short_enums;
        built.hosted = hosted;
        built
    };
    cverif::c::parse_files(srcs, &copts).expect("parse C")
}

fn options() -> Options {
    let mut built = Options::default();
    built.jobs = 2;
    built.work_limit = 30_000;
    built.time_limit = Duration::from_secs(900);
    built
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| {
            format!(
                "  {} {}: {} modulo {:?}\n",
                f.status.label(),
                f.name,
                f.status.detail(),
                f.modulo
            )
        })
        .collect()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a cverif::verify::FuncReport {
    (r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} has no result\n{}", describe(r)))
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &func(r, name).status
}

/// Every function of the sources is proved.
fn all_proved(r: &Report, ctx: &str) {
    assert!(!r.funcs.is_empty(), "{ctx}: nothing verified");
    assert!(
        r.funcs.iter().all(|f| f.status == Status::Proved),
        "{ctx}: not proved\n{}",
        describe(r)
    );
}

/// `name` is proved.
fn proved(r: &Report, name: &str, ctx: &str) {
    assert!(
        *status(r, name) == Status::Proved,
        "{ctx}: {name} is not proved\n{}",
        describe(r)
    );
}

/// `name` is no proof: neither proved nor proved up to a bound.
fn not_proved(r: &Report, name: &str, ctx: &str) {
    assert!(
        !matches!(status(r, name), Status::Proved | Status::Bounded(_)),
        "{ctx}: {name} is taken for proved\n{}",
        describe(r)
    );
}

/// `name` is found to differ.
fn mismatch(r: &Report, name: &str, ctx: &str) {
    assert!(
        matches!(status(r, name), Status::Mismatch(_)),
        "{ctx}: {name} is not found to differ\n{}",
        describe(r)
    );
}

/// No difference is claimed of `name`.
fn no_mismatch(r: &Report, name: &str, ctx: &str) {
    assert!(
        !matches!(status(r, name), Status::Mismatch(_)),
        "{ctx}: a difference is claimed of {name}\n{}",
        describe(r)
    );
}

/// Issue #242: the built-in the compiler expands is proved with the program's own `memcpy`
/// among the sources as without it, hosted and freestanding.  That `memcpy` is a forward byte
/// loop, which on ranges that overlap (the destination one byte after the source) stores
/// something else than the expansion: the built-in leaves those inputs undefined, and the
/// program's function is not what the source calls.  Nor is one that copies a byte less.
///
/// A `paint` that copies 31 bytes, or from another offset, is found to differ either way.
#[test]
fn an_expanded_builtin_is_not_the_programs_function() {
    let dir = Dir::of("expanded");
    let tile = dir.write("tile.c", TILE);
    let short = dir.write("tile_31.c", &TILE.replace("sizeof tiles[i].pixels", "31"));
    let offset = dir.write(
        "tile_offset.c",
        &TILE.replace("tiles[i].pixels, sizeof", "tiles[i].pixels + 1, sizeof"),
    );
    for (which, text) in [("forward", FORWARD), ("short", SHORT)] {
        let copy = dir.write(&format!("tile_memcpy_{which}.c"), text);
        for b in builds(&[GCC, CLANG]) {
            let Some((obj, _)) = link(b, &format!("tile-{which}"), &[&tile, &copy]) else {
                continue;
            };
            let ctx = format!("{} with a {which} memcpy", b.tag());
            // With the program's `memcpy` among the sources, and without it (the routine is
            // then code without source, which `paint` does not call).
            let with_source = check(&obj, &[&tile, &copy], b.hosted);
            proved(&with_source, "paint", &ctx);
            // (The definition is verified against its own source, whatever that says.)
            no_mismatch(&with_source, "memcpy", &ctx);
            all_proved(&check(&obj, &[&tile], b.hosted), &ctx);
            for wrong in [&short, &offset] {
                mismatch(&check(&obj, &[wrong, &copy], b.hosted), "paint", &ctx);
                mismatch(&check(&obj, &[wrong], b.hosted), "paint", &ctx);
            }
        }
    }
}

/// Where the compiler calls `memcpy` for the built-in (a length it does not know, a long
/// one, an assignment of a structure), the routine called is the code at that address: the
/// program's own definition here.  One that is the library's function (the forward loop, a
/// backward one) is proved to be, and the caller with it; one that is not (a byte short,
/// from another base) is verified against its own source all the same, and the caller that
/// leaves the copy to it is no proof: the built-in is not what that code does.
///
/// The same with the routine as code without source: verified against the contract.
#[test]
fn a_called_builtin_rests_on_what_the_code_called_is_proved_to_do() {
    let dir = Dir::of("called");
    let users = [
        ("variable", dir.write("copy_variable.c", VARIABLE)),
        ("long", dir.write("copy_long.c", LONG)),
        ("assigned", dir.write("copy_assigned.c", ASSIGNED)),
    ];
    let right = [("forward", FORWARD), ("backward", BACKWARD)];
    let wrong = [("short", SHORT), ("shifted", SHIFTED)];
    for b in builds(&[GCC]) {
        for (use_tag, user) in &users {
            for (ok, (def_tag, text)) in (right.iter().map(|d| (true, d))).chain(wrong.iter().map(|d| (false, d))) {
                let def = dir.write(&format!("copy_memcpy_{def_tag}.c"), text);
                let Some((obj, user_obj)) = link(b, &format!("copy-{use_tag}-{def_tag}"), &[user, &def]) else {
                    continue;
                };
                let ctx = format!("{} {use_tag} copy with a {def_tag} memcpy", b.tag());
                assert!(refers_to(&user_obj, "memcpy"), "{ctx}: the compiler made no call");
                let with_source = check(&obj, &[user, &def], b.hosted);
                let without = check(&obj, &[user], b.hosted);
                if ok {
                    all_proved(&with_source, &ctx);
                    all_proved(&without, &ctx);
                } else {
                    not_proved(&with_source, "paint", &ctx);
                    not_proved(&without, "paint", &ctx);
                }
            }
        }
    }
}

/// An ordinary call of a function the program defines is a call of that function: in a
/// freestanding program, `memcpy(p + 1, p, 8)` with the program's forward loop is what the
/// loop does on those overlapping bytes (every one becomes the first).  Code that does so is
/// proved, and code that moves the bytes up as `memmove` would is found to differ.  The
/// built-in changes none of that.
#[test]
fn an_ordinary_call_of_the_programs_memcpy_is_its_body() {
    let dir = Dir::of("ordinary");
    let source = dir.write(
        "smear.c",
        &format!(
            "void *memcpy(void *, const void *, __SIZE_TYPE__);\nvoid smear(unsigned char *p) {{ memcpy(p + 1, p, 8); }}\n{FORWARD}"
        ),
    );
    let forward = dir.write(
        "smear_forward.c",
        &format!("void smear(unsigned char *p) {{ for (int i = 0; i < 8; i++) p[i + 1] = p[i]; }}\n{FORWARD}"),
    );
    let moved = dir.write(
        "smear_moved.c",
        &format!("void smear(unsigned char *p) {{ for (int i = 8; i > 0; i--) p[i] = p[i - 1]; }}\n{FORWARD}"),
    );
    for b in builds(&[GCC, CLANG]).into_iter().filter(|b| !b.hosted) {
        let ctx = b.tag();
        if let Some(obj) = compile(b, &forward) {
            all_proved(&check(&obj, &[&source], false), &ctx);
        }
        if let Some(obj) = compile(b, &moved) {
            mismatch(&check(&obj, &[&source], false), "smear", &ctx);
        }
    }
    // The function of the issue with an ordinary call, built hosted (the compiler expands
    // the call, or hands it to the run-time library) and read as a freestanding program
    // whose `memcpy` is the forward loop: the call is the loop, which the binary's code is
    // not where the ranges overlap.
    let plain = dir.write(
        "tile_plain.c",
        &format!(
            "void *memcpy(void *, const void *, __SIZE_TYPE__);\n{}",
            TILE.replace("__builtin_memcpy", "memcpy")
        ),
    );
    let copy = dir.write("tile_plain_memcpy.c", FORWARD);
    for b in builds(&[GCC, CLANG]).into_iter().filter(|b| b.hosted) {
        let Some((obj, _)) = link(b, "tile-plain", &[&plain, &copy]) else {
            continue;
        };
        mismatch(&check(&obj, &[&plain, &copy], false), "paint", &b.tag());
        // (Read as the hosted program it was built as, the call is the library's function.)
        all_proved(&check(&obj, &[&plain, &copy], true), &b.tag());
    }
    // And one that leaves the copy to a `memcpy` of the program's that is a byte short does
    // what the source says, in a freestanding program: a call of that function.
    let variable = dir.write(
        "plain_variable.c",
        &format!(
            "void *memcpy(void *, const void *, __SIZE_TYPE__);\n{}",
            VARIABLE.replace("__builtin_memcpy", "memcpy")
        ),
    );
    let short = dir.write("plain_memcpy_short.c", SHORT);
    for b in builds(&[GCC]).into_iter().filter(|b| !b.hosted) {
        let Some((obj, _)) = link(b, "plain-short", &[&variable, &short]) else {
            continue;
        };
        let r = check(&obj, &[&variable, &short], false);
        proved(&r, "paint", &b.tag());
        no_mismatch(&r, "memcpy", &b.tag());
    }
}

/// One built-in and a function of its name that the program defines: the use, the name, a
/// definition that is the library's function and one that is not.  The right one is proved
/// to be the library's function at every level: its source against a reference routine,
/// or, for `memchr`, its code against the contract.
struct Case {
    name: &'static str,
    user: &'static str,
    right: &'static str,
    wrong: &'static str,
}

const PROTOTYPES: &str = "
typedef __SIZE_TYPE__ size_t;
void *memcpy(void *, const void *, size_t);
void *memmove(void *, const void *, size_t);
void *memset(void *, int, size_t);
int memcmp(const void *, const void *, size_t);
void *memchr(const void *, int, size_t);
size_t strlen(const char *);
char *strcpy(char *, const char *);
char *strchr(const char *, int);
int strcmp(const char *, const char *);
";

const CASES: &[Case] = &[
    Case {
        name: "memset",
        user: "void paint(unsigned char *p, size_t n) { __builtin_memset(p, 0x5a, n); }",
        right: "void *memset(void *d, int c, size_t n) { unsigned char *p = d; while (n--) *p++ = (unsigned char)c; return d; }",
        wrong: "void *memset(void *d, int c, size_t n) { unsigned char *p = d; while (n-- > 1) *p++ = (unsigned char)c; return d; }",
    },
    // A fill of a known length.
    Case {
        name: "memset",
        user: "struct t { unsigned char b[24]; };\nvoid paint(struct t *p) { __builtin_memset(p->b, 0, sizeof p->b); }",
        right: "void *memset(void *d, int c, size_t n) { unsigned char *p = d; while (n--) *p++ = (unsigned char)c; return d; }",
        wrong: "void *memset(void *d, int c, size_t n) { unsigned char *p = d; while (n-- > 1) *p++ = (unsigned char)c; return d; }",
    },
    // A `memmove` that is really a forward loop is no `memmove`.
    Case {
        name: "memmove",
        user: "void paint(unsigned char *d, const unsigned char *s, size_t n) { __builtin_memmove(d, s, n); }",
        right: "void *memmove(void *d, const void *s, size_t n) {
            unsigned char *p = d; const unsigned char *q = s;
            if (p < q) { while (n--) *p++ = *q++; } else { p += n; q += n; while (n--) *--p = *--q; }
            return d; }",
        wrong: "void *memmove(void *d, const void *s, size_t n) {
            unsigned char *p = d; const unsigned char *q = s;
            while (n--) *p++ = *q++;
            return d; }",
    },
    // The same on ranges that do overlap, of a length the compiler knows.
    Case {
        name: "memmove",
        user: "void paint(unsigned char *d) { __builtin_memmove(d + 1, d, 16); }",
        right: "void *memmove(void *d, const void *s, size_t n) {
            unsigned char *p = d; const unsigned char *q = s;
            if (p < q) { while (n--) *p++ = *q++; } else { p += n; q += n; while (n--) *--p = *--q; }
            return d; }",
        wrong: "void *memmove(void *d, const void *s, size_t n) {
            unsigned char *p = d; const unsigned char *q = s;
            while (n--) *p++ = *q++;
            return d; }",
    },
    Case {
        name: "strlen",
        user: "size_t paint(const char *s) { return __builtin_strlen(s) + 1; }",
        right: "size_t strlen(const char *s) { const char *p = s; while (*p) p++; return (size_t)(p - s); }",
        wrong: "size_t strlen(const char *s) { const char *p = s; while (*p && *p != ' ') p++; return (size_t)(p - s); }",
    },
    // (The length of a string literal is a constant: the program's `strlen` is not called.)
    Case {
        name: "strlen",
        user: "size_t paint(void) { return __builtin_strlen(\"hello\"); }",
        right: "size_t strlen(const char *s) { const char *p = s; while (*p) p++; return (size_t)(p - s); }",
        wrong: "size_t strlen(const char *s) { const char *p = s; while (*p && *p != 'l') p++; return (size_t)(p - s); }",
    },
    Case {
        name: "memchr",
        user: "int paint(const unsigned char *a, size_t n) { return __builtin_memchr(a, 7, n) != 0; }",
        right: "void *memchr(const void *a, int c, size_t n) {
            const unsigned char *p = a;
            for (; n; n--, p++) if (*p == (unsigned char)c) return (void *)p;
            return 0; }",
        wrong: "void *memchr(const void *a, int c, size_t n) {
            const unsigned char *p = a;
            for (; n > 1; n--, p++) if (*p == (unsigned char)c) return (void *)p;
            return 0; }",
    },
    // (Its source against the reference routine: the proof of the code against the contract
    // follows only the loop GCC makes at `-Os`.)
    Case {
        name: "strchr",
        user: "int paint(const char *a) { return __builtin_strchr(a, ':') != 0; }",
        right: "char *strchr(const char *s, int c) { for (;; s++) { if (*s == (char)c) return (char *)s; if (!*s) return 0; } }",
        wrong: "char *strchr(const char *s, int c) { for (; *s; s++) { if (*s == (char)c && s[1]) return (char *)s; } return 0; }",
    },
    // The comparisons and the string copy, each against its reference routine.
    Case {
        name: "memcmp",
        user: "int paint(const unsigned char *a, const unsigned char *b, size_t n) { return __builtin_memcmp(a, b, n) == 0; }",
        right: "int memcmp(const void *a, const void *b, size_t n) {
            const unsigned char *p = a, *q = b;
            for (; n; n--, p++, q++) if (*p != *q) return *p < *q ? -1 : 1;
            return 0; }",
        wrong: "int memcmp(const void *a, const void *b, size_t n) {
            const unsigned char *p = a, *q = b;
            for (; n > 1; n--, p++, q++) if (*p != *q) return *p < *q ? -1 : 1;
            return 0; }",
    },
    Case {
        name: "strcpy",
        user: "void paint(char *d, const char *s) { __builtin_strcpy(d, s); }",
        right: "char *strcpy(char *d, const char *s) { char *p = d; while ((*p++ = *s++)) ; return d; }",
        wrong: "char *strcpy(char *d, const char *s) { char *p = d; while (*s) *p++ = *s++; return d; }",
    },
    // (Copies of a string literal, comparisons with one: the compiler may do them itself.)
    Case {
        name: "strcpy",
        user: "void paint(char *d) { __builtin_strcpy(d, \"hello\"); }",
        right: "char *strcpy(char *d, const char *s) { char *p = d; while ((*p++ = *s++)) ; return d; }",
        wrong: "char *strcpy(char *d, const char *s) { char *p = d; while (*s) *p++ = *s++; return d; }",
    },
    Case {
        name: "memcmp",
        user: "int paint(const char *a) { return __builtin_memcmp(a, \"ab\", 1) == 0; }",
        right: "int memcmp(const void *a, const void *b, size_t n) {
            const unsigned char *p = a, *q = b;
            for (; n; n--, p++, q++) if (*p != *q) return *p < *q ? -1 : 1;
            return 0; }",
        wrong: "int memcmp(const void *a, const void *b, size_t n) {
            const unsigned char *p = a, *q = b;
            for (; n > 1; n--, p++, q++) if (*p != *q) return *p < *q ? -1 : 1;
            return 0; }",
    },
    Case {
        name: "strcmp",
        user: "int paint(const char *a) { return __builtin_strcmp(a, \"\") != 0; }",
        right: "int strcmp(const char *a, const char *b) { while (*a && *a == *b) a++, b++; return (unsigned char)*a - (unsigned char)*b; }",
        wrong: "int strcmp(const char *a, const char *b) {
            while (*a && *b && *a == *b) a++, b++;
            return *a && *b ? (unsigned char)*a - (unsigned char)*b : 0; }",
    },
    Case {
        name: "strcmp",
        user: "int paint(const char *a, const char *b) { return __builtin_strcmp(a, b) == 0; }",
        right: "int strcmp(const char *a, const char *b) { while (*a && *a == *b) a++, b++; return (unsigned char)*a - (unsigned char)*b; }",
        wrong: "int strcmp(const char *a, const char *b) {
            while (*a && *b && *a == *b) a++, b++;
            return *a && *b ? (unsigned char)*a - (unsigned char)*b : 0; }",
    },
];

/// The class, not one name: each built-in the front end reads as the library's function of
/// its name, with a function of that name in the program.
///
/// Where the binary calls the program's function for the built-in, the result is a proof only
/// with a definition proved to be the library's function: one that is not (a fill or a
/// search a byte short, a `memmove` that is a forward loop, a `strlen` that stops at a
/// space) is no proof, and no difference is claimed of one that is.  Where the compiler
/// did the work itself (a constant length, a string literal), the program's function is not
/// called and what it does changes nothing.
#[test]
fn each_builtin_is_the_librarys_function_whatever_the_program_defines() {
    let dir = Dir::of("class");
    for (i, case) in CASES.iter().enumerate() {
        let user = dir.write(
            &format!("class_{i}_{}.c", case.name),
            &format!("{PROTOTYPES}{}\n", case.user),
        );
        for (ok, text) in [(true, case.right), (false, case.wrong)] {
            let which = if ok { "right" } else { "wrong" };
            let def = dir.write(
                &format!("class_{i}_{}_{which}.c", case.name),
                &format!("{PROTOTYPES}{text}\n"),
            );
            for b in builds(&[GCC]) {
                let Some((obj, user_obj)) = link(b, &format!("class-{i}-{which}"), &[&user, &def]) else {
                    continue;
                };
                let ctx = format!("{} `{}` with a {which} {}", b.tag(), case.user, case.name);
                let r = check(&obj, &[&user, &def], b.hosted);
                let called = refers_to(&user_obj, case.name);
                // (The definition is verified against its own source, whatever that says.)
                no_mismatch(&r, case.name, &ctx);
                if !called {
                    // The compiler did the work itself: the program's function, right or
                    // wrong, is not what the binary runs.
                    no_mismatch(&r, "paint", &ctx);
                    // (A freestanding program's calls are given the library's meaning for
                    // the three functions a compiler requires of it only.)
                    if b.hosted || matches!(case.name, "memcpy" | "memmove" | "memset") {
                        proved(&r, "paint", &ctx);
                    }
                } else if !ok {
                    not_proved(&r, "paint", &ctx);
                } else {
                    proved(&r, "paint", &ctx);
                }
            }
        }
    }
}

/// A definition of the program's that has a built-in's name as another name: `own`, with
/// `name` an alias of it (`weak`: a weak one).  `text` defines the function under the name.
fn aliased(text: &str, name: &str, own: &str, weak: bool) -> String {
    let (head, _) = text.split_once('{').expect("a definition");
    let at = head.find(&format!("{name}(")).expect("the definition's name");
    let (ret, params) = (&head[..at], &head[at + name.len()..]);
    assert_eq!(text.matches(&format!("{name}(")).count(), 1, "{text}");
    format!(
        "{}\n{ret}{name}{params} __attribute__(({}alias(\"{own}\")));\n",
        text.replacen(&format!("{name}("), &format!("{own}("), 1),
        if weak { "weak, " } else { "" },
        ret = ret.trim_start(),
        params = params.trim_end()
    )
}

/// A function that has the built-in's name only as another name (an alias) is tried against
/// the library's function of that name, by its source and its bytes, as a function named so
/// is: neither name says what it does.  With a `my_copy` that is `memcpy`, the call of a
/// length the compiler does not know is a proof that rests on it; with one that copies a
/// byte less it is none, and says what it rests on.  The expanded built-in is proved as
/// without the alias, and a long copy left to the function likewise only with the right one.
#[test]
fn a_function_under_the_builtins_name_is_tried_as_the_builtin() {
    let dir = Dir::of("alias");
    let right = dir.write("alias_right.c", &aliased(FORWARD, "memcpy", "my_copy", false));
    let wrong = dir.write("alias_wrong.c", &aliased(SHORT, "memcpy", "my_copy", false));
    let tile = dir.write("alias_tile.c", TILE);
    let variable = dir.write("alias_variable.c", VARIABLE);
    let long = dir.write("alias_long.c", LONG);
    for b in builds_at(&[GCC], ALL_LEVELS) {
        let ctx = b.tag();
        if let Some((obj, _)) = link(b, "alias-tile", &[&tile, &right]) {
            all_proved(&check(&obj, &[&tile, &right], b.hosted), &ctx);
        }
        if let Some((obj, _)) = link(b, "alias-long", &[&long, &right]) {
            all_proved(&check(&obj, &[&long, &right], b.hosted), &ctx);
        }
        if let Some((obj, _)) = link(b, "alias-long-wrong", &[&long, &wrong]) {
            not_proved(&check(&obj, &[&long, &wrong], b.hosted), "paint", &ctx);
        }
        if let Some((obj, user)) = link(b, "alias-variable", &[&variable, &right]) {
            assert!(refers_to(&user, "memcpy"), "{ctx}: no call of memcpy");
            let r = check(&obj, &[&variable, &right], b.hosted);
            all_proved(&r, &ctx);
            assert!(r.library_differs.is_empty(), "{ctx}: {:?}", r.library_differs);
            let paint = func(&r, "paint");
            assert!(
                paint.unconditional,
                "{ctx}: paint is proved on a condition\n{}",
                describe(&r)
            );
        }
        if let Some((obj, _)) = link(b, "alias-variable-wrong", &[&variable, &wrong]) {
            let r = check(&obj, &[&variable, &wrong], b.hosted);
            // (The definition is its own source all the same.)
            no_mismatch(&r, "my_copy", &ctx);
            rests_on_the_definition(&r, "paint", &ctx);
        }
    }
}

/// `name` is no proof, and says that it rests on a function of the program's being the
/// library's.
fn rests_on_the_definition(r: &Report, name: &str, ctx: &str) {
    not_proved(r, name, ctx);
    assert!(
        (status(r, name).detail()).contains("rests on the library's meaning for a function the program defines"),
        "{ctx}: {name} does not say what it rests on\n{}",
        describe(r)
    );
}

/// The same for the functions compared with a reference routine alone, with GCC and clang:
/// a `my_cmp` reached as `memcmp`, a `my_len` reached as `strlen`.  Their own names propose
/// nothing; each is the library's function of the name the built-in's call reaches it by
/// only where its source is proved to be.
#[test]
fn an_alias_is_tried_against_the_reference_of_the_name_it_is_reached_by() {
    const STRLEN_USER: &str = "size_t paint(const char *s) { return __builtin_strlen(s) + 1; }";
    const STRLEN: &str = "size_t strlen(const char *s) { const char *p = s; while (*p) p++; return p - s; }";
    const STRLEN_WRONG: &str =
        "size_t strlen(const char *s) { const char *p = s; while (*p && *p != ' ') p++; return p - s; }";
    let dir = Dir::of("alias_reference");
    let cases = [
        (
            "memcmp",
            "my_cmp",
            MEMCMP.user,
            MEMCMP.right[0],
            MEMCMP.wrong[1].1,
            None,
        ),
        (
            "strlen",
            "my_len",
            STRLEN_USER,
            STRLEN,
            STRLEN_WRONG,
            Some("the program's my_len differs from the library's strlen"),
        ),
    ];
    for (name, own, user, right, wrong, differs) in cases {
        let user = dir.write(&format!("{name}_user.c"), &format!("{PROTOTYPES}{user}\n"));
        for (ok, text) in [(true, right), (false, wrong)] {
            let which = if ok { "right" } else { "wrong" };
            let def = dir.write(
                &format!("{name}_{which}.c"),
                &format!("{PROTOTYPES}{}", aliased(text, name, own, false)),
            );
            for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
                let Some((obj, user_obj)) = link(b, &format!("{name}-{which}"), &[&user, &def]) else {
                    continue;
                };
                let ctx = format!("{} {name} as an alias of a {which} {own}", b.tag());
                assert!(refers_to(&user_obj, name), "{ctx}: no call of {name}");
                let r = check(&obj, &[&user, &def], b.hosted);
                no_mismatch(&r, own, &ctx);
                if ok {
                    proved(&r, "paint", &ctx);
                    assert!(r.library_differs.is_empty(), "{ctx}: {:?}", r.library_differs);
                    assert!(
                        func(&r, "paint").unconditional || *status(&r, own) != Status::Proved,
                        "{ctx}: paint is proved on a condition\n{}",
                        describe(&r)
                    );
                } else {
                    rests_on_the_definition(&r, "paint", &ctx);
                    match differs {
                        Some(how) => assert!(
                            r.library_differs.iter().any(|d| d.starts_with(how)),
                            "{ctx}: {:?}",
                            r.library_differs
                        ),
                        None => assert!(r.library_differs.is_empty(), "{ctx}: {:?}", r.library_differs),
                    }
                }
            }
        }
    }
}

/// What a function is under its own name says nothing of what it is under another: a
/// forward loop is the library's `memcpy`, and with `memmove` an alias of it, a call of
/// `__builtin_memmove` reaches a function that is not the library's `memmove` (the blocks
/// may overlap).  The caller of the one is proved, the caller of the other is not, and the
/// report says how the function differs from the `memmove` it is called as.
#[test]
fn an_alias_is_not_what_the_function_is_under_its_own_name() {
    const USER: &str = "
int paint(unsigned char *out, const unsigned char *in, unsigned len)
{
    if (!out || !in)
        return 1;
    __builtin_memmove(out, in, len);
    return 0;
}
int stamp(unsigned char *out, const unsigned char *in, unsigned len)
{
    if (!out || !in)
        return 1;
    __builtin_memcpy(out, in, len);
    return 0;
}
";
    let dir = Dir::of("alias_other");
    let user = dir.write("other_user.c", USER);
    let def = dir.write(
        "other_def.c",
        &format!("{FORWARD}\nvoid *memmove(void *, const void *, __SIZE_TYPE__) __attribute__((alias(\"memcpy\")));\n"),
    );
    for b in builds_at(&[GCC], ALL_LEVELS) {
        let Some((obj, user_obj)) = link(b, "other", &[&user, &def]) else {
            continue;
        };
        let ctx = b.tag();
        assert!(
            refers_to(&user_obj, "memmove") && refers_to(&user_obj, "memcpy"),
            "{ctx}: no call of memmove and memcpy"
        );
        let r = check(&obj, &[&user, &def], b.hosted);
        proved(&r, "memcpy", &ctx);
        proved(&r, "stamp", &ctx);
        rests_on_the_definition(&r, "paint", &ctx);
        assert!(
            (r.library_differs.iter())
                .any(|d| d.starts_with("the program's memcpy differs from the library's memmove")),
            "{ctx}: {:?}",
            r.library_differs
        );
    }
}

/// Under a weak symbol of an object file the linker may still put other code: a call of the
/// built-in that reaches a function by a weak alias is not compared, right or wrong the
/// function.
#[test]
fn a_weak_alias_of_an_object_file_is_not_the_builtin() {
    let dir = Dir::of("alias_weak");
    let variable = dir.write("weak_variable.c", VARIABLE);
    let right = dir.write("weak_right.c", &aliased(FORWARD, "memcpy", "my_copy", true));
    let wrong = dir.write("weak_wrong.c", &aliased(SHORT, "memcpy", "my_copy", true));
    for b in builds(&[GCC]) {
        for (which, def) in [("weak-right", &right), ("weak-wrong", &wrong)] {
            let Some((obj, _)) = link(b, which, &[&variable, def]) else {
                continue;
            };
            let r = check(&obj, &[&variable, def], b.hosted);
            assert!(
                matches!(status(&r, "paint"), Status::Unsupported(why) if why.contains("under the name memcpy")),
                "{} {which}: paint\n{}",
                b.tag(),
                describe(&r)
            );
        }
    }
}

/// An ordinary call of a `strcmp` or a `memcmp` the program defines, in a program known to be
/// hosted: the compilers take it for a call of their built-in (`strcmp("a", "c")` is -1
/// whatever the program's `strcmp` returns for it, `memcmp(a, b, 1)` the difference of the
/// two bytes), so it is read as the library's function, as a call of the program's `memcpy`
/// is.  With definitions that are the library's functions (one returns the difference of the
/// bytes, the other -1 and 1) the callers are proved, where the program's functions read as
/// what their bodies return gave a difference; with a `strcmp` on signed bytes and a `memcmp`
/// over `n - 1` bytes they are not, and say what they rest on, wherever the call was read as
/// the library's: the compiler computed it, or the binary's call was given the library's
/// meaning.  (Where the compiler left `memcmp(a, b, 1)` to the function and the source's call
/// is followed into the same function, the two agree whatever the function does: that caller
/// is proved, with nothing of the library in it.  It is compared with the function the
/// binary has: the binary of the other definitions is not proved.)
///
/// In a freestanding program the call is a call of the program's function, whatever that
/// does: built so, the callers are proved with the wrong definitions as with the right ones,
/// and the hosted program's binary, read as a freestanding one, is found to differ.  Where
/// nothing says which the program is, the call stays the program's function, and the hosted
/// program's binary is not proved.
#[test]
fn a_hosted_programs_call_of_its_own_comparison_is_the_librarys() {
    const USER: &str = "
int lit(void) { return strcmp(\"a\", \"c\"); }
int one(const unsigned char *a, const unsigned char *b) { return memcmp(a, b, 1); }
int same(const char *a, const char *b) { return strcmp(a, b) == 0; }
";
    let dir = Dir::of("ordinary_comparison");
    let user = dir.write("ordinary_user.c", &format!("{PROTOTYPES}{USER}"));
    let right = dir.write(
        "ordinary_right.c",
        &format!("{PROTOTYPES}{}\n{}\n", STRCMP.right[0], MEMCMP.right[0]),
    );
    let wrong = dir.write(
        "ordinary_wrong.c",
        &format!("{PROTOTYPES}{}\n{}\n", STRCMP.wrong[0].1, MEMCMP.wrong[0].1),
    );
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        for (ok, def, other) in [(true, &right, &wrong), (false, &wrong, &right)] {
            let which = if ok { "right" } else { "wrong" };
            let Some((obj, user_obj)) = link(b, &format!("ordinary-{which}"), &[&user, def]) else {
                continue;
            };
            let ctx = format!("{} with the {which} definitions", b.tag());
            let r = check(&obj, &[&user, def], b.hosted);
            assert!(r.library_differs.is_empty(), "{ctx}: {:?}", r.library_differs);
            // (The compiler left the comparison of one byte to the function.)
            let called = refers_to(&user_obj, "memcmp");
            for name in ["lit", "one", "same"] {
                if ok || !b.hosted {
                    proved(&r, name, &ctx);
                } else if name == "one" && called && *status(&r, name) == Status::Proved {
                    // Followed on both sides: the function's own source against its code.
                    proved(&r, "memcmp", &ctx);
                } else {
                    rests_on_the_definition(&r, name, &ctx);
                }
            }
            // The same binary against the sources with the other definitions: where `one`
            // calls the function, what it returns is what the `memcmp` of the binary returns,
            // which is not theirs, and nothing is claimed of it outright.
            if called {
                let r = check(&obj, &[&user, other], b.hosted);
                assert!(
                    !func(&r, "one").unconditional,
                    "{ctx}, against the other sources: one is proved outright\n{}",
                    describe(&r)
                );
            }
            if ok && b.hosted {
                // The same binary, as that of a freestanding program: `strcmp("a", "c")`
                // is then what the program's function returns, which is not -1.
                mismatch(&check(&obj, &[&user, def], false), "lit", &ctx);
                // Read as the image says, which GCC's units do (they record their
                // options), it is the hosted program's again.
                if !b.cc[0].contains("clang") {
                    let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
                    proved(&check_image(image, &[&user, def], None), "lit", &ctx);
                }
                // And as that of a program nothing is said of: the object without the
                // options it records, and cverif told nothing.
                let Some(bare) = without_records(&obj) else {
                    continue;
                };
                let image = Image::from_elf(&minilib::read(&bare)).expect("load ELF");
                not_proved(&check_image(image, &[&user, def], None), "lit", &ctx);
            }
        }
    }
}

/// What decides is what the options of the unit the call is written in say, not what those
/// of another unit do.  A program with a unit built hosted, which defines `strcmp` (the
/// difference of the bytes) and calls it, and a unit built `-ffreestanding`, both recording
/// their options: `strcmp("a", "c")` in the second is a call of the program's function, -2.
/// Code that returns the -1 a hosted compiler would have computed is found to differ there,
/// as it was before the hosted program's calls were read as the library's, and no
/// difference is claimed of the code GCC makes of it, which calls the function.  (That code
/// is not proved either: in a program with a hosted unit the source computes `strcmp` of two
/// literals itself, and the binary's call is then one the source does not make.)
#[test]
fn a_freestanding_units_call_of_its_own_comparison_is_the_programs() {
    let dir = Dir::of("ordinary_unit");
    let hosted = dir.write(
        "unit_hosted.c",
        &format!(
            "{PROTOTYPES}{}\nint same(const char *a, const char *b) {{ return strcmp(a, b) == 0; }}\n",
            STRCMP.right[0]
        ),
    );
    for &level in ALL_LEVELS {
        let (in_hosted, in_free) = (
            Build {
                cc: GCC,
                level,
                hosted: true,
            },
            Build {
                cc: GCC,
                level,
                hosted: false,
            },
        );
        let ctx = in_free.tag();
        let Some(hosted_obj) = compile(in_hosted, &hosted) else {
            continue;
        };
        // The freestanding unit as a hosted compiler would have made it, then as it is: the
        // same file, so that the records of both name the source that is read.
        let mut objs = Vec::new();
        for (tag, body) in [("folded", "return -1;"), ("called", "return strcmp(\"a\", \"c\");")] {
            let free = dir.write("unit_free.c", &format!("{PROTOTYPES}int lit(void) {{ {body} }}\n"));
            let Some(obj) = compile(in_free, &free) else {
                return;
            };
            let kept = obj.with_extension(format!("{tag}.o"));
            std::fs::rename(&obj, &kept).unwrap();
            let out = dir.0.join(format!("unit-{tag}.linked-{}.o", in_free.tag()));
            let linked = toolchain::run_or_skip(
                Command::new("arm-none-eabi-ld")
                    .args(["--no-warn-mismatch", "-r", "-o"])
                    .arg(&out)
                    .args([&hosted_obj, &kept]),
                "the built-in tests",
            );
            if linked.is_none() {
                return;
            }
            objs.push((out, free));
        }
        // (Read as the image says: cverif is told nothing of the build.)
        let read = |obj: &Path, free: &Path| {
            let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
            check_image(image, &[&hosted, free], None)
        };
        let (folded, called) = (&objs[0], &objs[1]);
        let r = read(&called.0, &called.1);
        no_mismatch(&r, "lit", &ctx);
        proved(&r, "same", &ctx);
        let r = read(&folded.0, &called.1);
        mismatch(&r, "lit", &ctx);
        proved(&r, "same", &ctx);
    }
}

/// One of the functions whose definition is compared with a reference routine of the
/// library's function (`memcmp`, `strcmp`, `strcpy`, `strchr`, #242): a `paint` that leaves
/// the work to the built-in, definitions that are the library's function, written in several
/// ways, and definitions that are not, each with what is wrong with it.
struct Routine {
    name: &'static str,
    user: &'static str,
    right: &'static [&'static str],
    wrong: &'static [(&'static str, &'static str)],
}

/// `memcmp` (C11 7.24.4.1): the first `n` bytes, compared as `unsigned char`; the value has
/// the sign of the first difference and is otherwise the definition's to choose.
const MEMCMP: Routine = Routine {
    name: "memcmp",
    user: "int paint(const unsigned char *a, const unsigned char *b, size_t n) { return __builtin_memcmp(a, b, n) < 0; }",
    right: &[
        // -1 and 1.
        "int memcmp(const void *a, const void *b, size_t n) {
            const unsigned char *p = a, *q = b;
            for (; n; n--, p++, q++) if (*p != *q) return *p < *q ? -1 : 1;
            return 0; }",
        // The difference of the two bytes.
        "int memcmp(const void *a, const void *b, size_t n) {
            const unsigned char *p = a, *q = b;
            while (n--) { int d = *p++ - *q++; if (d) return d; }
            return 0; }",
        // Other values of the same sign, by index.
        "int memcmp(const void *a, const void *b, size_t n) {
            const unsigned char *p = a, *q = b;
            for (size_t i = 0; i < n; i++) if (p[i] != q[i]) return p[i] < q[i] ? -5 : 7;
            return 0; }",
    ],
    wrong: &[
        (
            "over n - 1 bytes",
            "int memcmp(const void *a, const void *b, size_t n) {
                const unsigned char *p = a, *q = b;
                for (; n > 1; n--, p++, q++) if (*p != *q) return *p < *q ? -1 : 1;
                return 0; }",
        ),
        (
            "bytes compared as signed char",
            "int memcmp(const void *a, const void *b, size_t n) {
                const signed char *p = a, *q = b;
                for (; n; n--, p++, q++) if (*p != *q) return *p < *q ? -1 : 1;
                return 0; }",
        ),
        (
            "the sign the other way round",
            "int memcmp(const void *a, const void *b, size_t n) {
                const unsigned char *p = a, *q = b;
                for (; n; n--, p++, q++) if (*p != *q) return *p < *q ? 1 : -1;
                return 0; }",
        ),
    ],
};

/// `strcmp` (C11 7.24.4.2): the two strings up to the first difference or the terminator
/// both have at the same place, compared as `unsigned char`; the sign alone, as for `memcmp`.
const STRCMP: Routine = Routine {
    name: "strcmp",
    user: "int paint(const char *a, const char *b) { return __builtin_strcmp(a, b) > 0; }",
    right: &[
        // The difference of the two bytes.
        "int strcmp(const char *a, const char *b) {
            while (*a && *a == *b) a++, b++;
            return (unsigned char)*a - (unsigned char)*b; }",
        // -1 and 1.
        "int strcmp(const char *a, const char *b) {
            for (;; a++, b++) {
                unsigned char x = *a, y = *b;
                if (x != y) return x < y ? -1 : 1;
                if (!x) return 0;
            } }",
        // By index.
        "int strcmp(const char *a, const char *b) {
            size_t i = 0;
            while (a[i] == b[i]) { if (a[i] == 0) return 0; i++; }
            return (unsigned char)a[i] < (unsigned char)b[i] ? -3 : 3; }",
    ],
    wrong: &[
        (
            "bytes compared as signed char",
            "int strcmp(const char *a, const char *b) {
                while (*a && *a == *b) a++, b++;
                return (signed char)*a - (signed char)*b; }",
        ),
        (
            "past a terminator that another byte follows",
            "int strcmp(const char *a, const char *b) {
                for (;; a++, b++) {
                    unsigned char x = *a, y = *b;
                    if (x != y) return x < y ? -1 : 1;
                    if (!x && !a[1]) return 0;
                } }",
        ),
        (
            "equal where one string is the start of the other",
            "int strcmp(const char *a, const char *b) {
                while (*a && *b && *a == *b) a++, b++;
                return *a && *b ? (unsigned char)*a - (unsigned char)*b : 0; }",
        ),
    ],
};

/// `strcpy` (C11 7.24.2.3): the string with its terminator, and the destination returned.
const STRCPY: Routine = Routine {
    name: "strcpy",
    user: "char *paint(char *d, const char *s) { return __builtin_strcpy(d, s); }",
    right: &[
        "char *strcpy(char *d, const char *s) { char *p = d; while ((*p++ = *s++)) ; return d; }",
        // By index.
        "char *strcpy(char *d, const char *s) { size_t i = 0; do { d[i] = s[i]; } while (s[i++]); return d; }",
        "char *strcpy(char *d, const char *s) {
            char *p = d;
            for (;;) { char c = *s++; *p++ = c; if (c == 0) break; }
            return d; }",
    ],
    wrong: &[
        (
            "the terminator left out",
            "char *strcpy(char *d, const char *s) { char *p = d; while (*s) *p++ = *s++; return d; }",
        ),
        (
            "the end returned",
            "char *strcpy(char *d, const char *s) { char *p = d; while ((*p++ = *s++)) ; return p; }",
        ),
    ],
};

/// `strchr` (C11 7.24.5.2): the first byte that is `c` converted to `char`, the terminator
/// being one of the bytes searched.
const STRCHR: Routine = Routine {
    name: "strchr",
    user: "const char *paint(const char *s, int c) { return __builtin_strchr(s, c); }",
    right: &[
        "char *strchr(const char *s, int c) {
            for (;; s++) { if (*s == (char)c) return (char *)s; if (!*s) return 0; } }",
        "char *strchr(const char *s, int c) {
            char ch = (char)c;
            while (*s != ch) { if (*s == 0) return 0; s++; }
            return (char *)s; }",
        "char *strchr(const char *s, int c) {
            do { if (*s == (char)c) return (char *)s; } while (*s++);
            return 0; }",
    ],
    wrong: &[
        (
            "the terminator not found",
            "char *strchr(const char *s, int c) {
                for (; *s; s++) if (*s == (char)c) return (char *)s;
                return 0; }",
        ),
        (
            "the argument not converted to char",
            "char *strchr(const char *s, int c) {
                for (;; s++) { if (*s == c) return (char *)s; if (!*s) return 0; } }",
        ),
    ],
};

/// The definitions of `routine` with a caller that leaves the work to the built-in, built
/// by GCC and clang at four levels, hosted and freestanding: the compiler calls the
/// program's function, and the caller is proved with each definition that is the library's
/// function, which its source is proved to be against the reference routine whatever code
/// the compiler made of it, and never with one that is not.  No difference is claimed of
/// any: each is verified against its own source, and what a caller rests on is said.
fn compared_with_its_reference(routine: &Routine) {
    let dir = Dir::of(&format!("reference_{}", routine.name));
    let user = dir.write("user.c", &format!("{PROTOTYPES}{}\n", routine.user));
    let right = routine.right.iter().map(|text| (None, *text));
    let wrong = routine.wrong.iter().map(|(what, text)| (Some(*what), *text));
    for (i, (wrong, text)) in right.chain(wrong).enumerate() {
        let def = dir.write(&format!("def_{i}.c"), &format!("{PROTOTYPES}{text}\n"));
        for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
            let Some((obj, user_obj)) = link(b, &format!("linked-{i}"), &[&user, &def]) else {
                continue;
            };
            let ctx = format!(
                "{} with {} definition {i} of {}",
                b.tag(),
                wrong.map_or("the right".to_string(), |what| format!("the wrong ({what})")),
                routine.name
            );
            assert!(refers_to(&user_obj, routine.name), "{ctx}: the compiler made no call");
            let r = check(&obj, &[&user, &def], b.hosted);
            no_mismatch(&r, routine.name, &ctx);
            assert!(r.library_differs.is_empty(), "{ctx}: {:?}", r.library_differs);
            if wrong.is_some() {
                not_proved(&r, "paint", &ctx);
                assert!(
                    (status(&r, "paint").detail())
                        .contains("rests on the library's meaning for a function the program defines"),
                    "{ctx}: the caller does not say what it rests on\n{}",
                    describe(&r)
                );
            } else {
                proved(&r, "paint", &ctx);
                // (Where the definition's own code is proved against its source, nothing is
                // left that the caller rests on.)
                assert!(
                    func(&r, "paint").unconditional || *status(&r, routine.name) != Status::Proved,
                    "{ctx}: the caller rests on something unproved\n{}",
                    describe(&r)
                );
            }
        }
    }
}

#[test]
fn a_memcmp_of_the_programs_is_compared_with_the_reference() {
    compared_with_its_reference(&MEMCMP);
}

#[test]
fn a_strcmp_of_the_programs_is_compared_with_the_reference() {
    compared_with_its_reference(&STRCMP);
}

#[test]
fn a_strcpy_of_the_programs_is_compared_with_the_reference() {
    compared_with_its_reference(&STRCPY);
}

#[test]
fn a_strchr_of_the_programs_is_compared_with_the_reference() {
    compared_with_its_reference(&STRCHR);
}

/// What the reference routine does where C leaves the library's function free is not held
/// against a definition: a `strcpy` that copies from the terminator down (another result
/// than a forward copy where the two overlap, which is undefined), a `strcmp` that tests
/// its arguments for a null pointer (for which the function is not defined).  Neither is
/// proved to be the library's function, so the caller is no proof, and no difference from
/// the library's function is claimed of either.
///
/// (Freestanding builds: a hosted GCC knows the arguments of its built-in `strcmp` to be
/// non-null and drops the tests from the definition, whose code is then not its source.)
#[test]
fn no_difference_is_claimed_where_c_leaves_the_function_free() {
    let dir = Dir::of("free");
    let cases = [
        (
            &STRCPY,
            "char *strcpy(char *d, const char *s) {
                size_t n = 0;
                while (s[n]) n++;
                do { d[n] = s[n]; } while (n--);
                return d; }",
        ),
        (
            &STRCMP,
            "int strcmp(const char *a, const char *b) {
                if (!a || !b) return a ? 1 : b ? -1 : 0;
                while (*a && *a == *b) a++, b++;
                return (unsigned char)*a - (unsigned char)*b; }",
        ),
    ];
    for (routine, text) in cases {
        let user = dir.write(
            &format!("{}_user.c", routine.name),
            &format!("{PROTOTYPES}{}\n", routine.user),
        );
        let def = dir.write(&format!("{}.c", routine.name), &format!("{PROTOTYPES}{text}\n"));
        for b in builds_at(&[GCC, CLANG], &["-O1", "-Os"])
            .into_iter()
            .filter(|b| !b.hosted)
        {
            let Some((obj, _)) = link(b, routine.name, &[&user, &def]) else {
                continue;
            };
            let ctx = format!("{} with a {} of its own kind", b.tag(), routine.name);
            let r = check(&obj, &[&user, &def], b.hosted);
            assert!(r.library_differs.is_empty(), "{ctx}: {:?}", r.library_differs);
            assert!(!r.has_mismatch(), "{ctx}: a difference is claimed\n{}", describe(&r));
            not_proved(&r, "paint", &ctx);
        }
    }
}

/// One mutant of the code of each definition (`support/mutate.rs`): the first changed
/// instruction with which the routine is seen, by an interpreter that shares nothing with
/// cverif, to return or store something else than the original.  The source is still the
/// library's function; the code is no longer the source, which the routine's own result
/// says, and the caller that rests on it is not proved without that reservation.
#[test]
fn a_mutated_definition_is_not_what_its_source_says() {
    let dir = Dir::of("mutants");
    for routine in [&MEMCMP, &STRCMP, &STRCPY, &STRCHR] {
        let user = dir.write(
            &format!("{}_user.c", routine.name),
            &format!("{PROTOTYPES}{}\n", routine.user),
        );
        let def = dir.write(
            &format!("{}.c", routine.name),
            &format!("{PROTOTYPES}{}\n", routine.right[0]),
        );
        for b in [
            Build {
                cc: GCC,
                level: "-Os",
                hosted: true,
            },
            Build {
                cc: CLANG,
                level: "-O1",
                hosted: false,
            },
        ] {
            let Some((obj, _)) = link(b, routine.name, &[&user, &def]) else {
                continue;
            };
            let ctx = format!("{} {}", b.tag(), routine.name);
            let elf = minilib::read(&obj);
            let srcs = vec![user.clone(), def.clone()];
            let name = routine.name.to_string();
            let (what, r) = std::thread::Builder::new()
                .stack_size(32 << 20)
                .spawn(move || {
                    let image = Image::from_elf(&elf).expect("load ELF");
                    let prog = parse(&srcs, &image, Some(b.hosted));
                    let sigs = mutate::signatures(&prog);
                    let sites = mutate::sites(&image, &elf, std::slice::from_ref(&name));
                    let (what, mutant) = (mutate::mutants(&elf, &sites).iter())
                        .find_map(|m| {
                            let mutant = Image::from_elf(&mutate::apply(&elf, m)).ok()?;
                            let seen = mutate::concrete_diff(&image, &mutant, &name, &sigs, 64, 0x242)?;
                            // (What it was seen to do, without the memory it left behind.)
                            let seen: String = seen.chars().take(160).collect();
                            Some((format!("{}, {seen}", m.what), mutant))
                        })
                        .expect("no mutant of the routine is seen to differ");
                    let mut opts = options();
                    opts.time_limit = Duration::from_secs(120);
                    let mut r = verify(&prog, &mutant, &opts);
                    r.funcs.retain(|f| f.library.is_none());
                    (what, r)
                })
                .unwrap()
                .join()
                .unwrap();
            let ctx = format!("{ctx} ({what})");
            assert!(
                *status(&r, routine.name) != Status::Proved,
                "{ctx}: the mutant is proved\n{}",
                describe(&r)
            );
            assert!(
                !func(&r, "paint").unconditional,
                "{ctx}: the caller rests on nothing unproved\n{}",
                describe(&r)
            );
        }
    }
}
