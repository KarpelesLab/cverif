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

/// Issue #248: a routine the image has and the sources do not (`strlen`, verified against
/// the library's text as part of the caller's result) is read as the program is, hosted or
/// freestanding, and where nothing says which, both ways.  No row of the report names a
/// reading of the build that was guessed: the mark of one is the verifier's own, and was
/// reported as what the routine's result assumed, whatever the command line said.  A
/// routine that is not `strlen` (it stops at a space) is not proved to be under any of the
/// three, nor is its caller.
#[test]
fn a_routine_of_the_image_is_read_as_the_program_is() {
    const CALLER: &str = "size_t width(const char *s) { return strlen(s) + 1; }\n";
    const RIGHT: &str = "size_t strlen(const char *s) { size_t n = 0; while (s[n]) n++; return n; }\n";
    const WRONG: &str = "size_t strlen(const char *s) { size_t n = 0; while (s[n] && s[n] != ' ') n++; return n; }\n";
    let dir = Dir::of("routine_of_the_image");
    let caller = dir.write("caller.c", &format!("{PROTOTYPES}{CALLER}"));
    let right = dir.write("length.c", &format!("{PROTOTYPES}{RIGHT}"));
    let wrong = dir.write("length_wrong.c", &format!("{PROTOTYPES}{WRONG}"));
    // (Every row, the routine's too.)
    let rows = |obj: &Path, said: Option<bool>| -> Report {
        let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
        let srcs = vec![caller.clone()];
        std::thread::Builder::new()
            .stack_size(32 << 20)
            .spawn(move || verify(&parse(&srcs, &image, said), &image, &options()))
            .unwrap()
            .join()
            .unwrap()
    };
    let (mut ran, mut routines) = (0, 0);
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        for (ok, def) in [(true, &right), (false, &wrong)] {
            let which = if ok { "right" } else { "wrong" };
            let Some((obj, _)) = link(b, &format!("routine-{which}"), &[&caller, def]) else {
                continue;
            };
            // (And the object without what it records of its build.)
            let objs: Vec<PathBuf> = [Some(obj.clone()), without_records(&obj)]
                .into_iter()
                .flatten()
                .collect();
            for (obj, said) in objs
                .iter()
                .flat_map(|o| [Some(true), Some(false), None].map(|s| (o, s)))
            {
                let ctx = format!("{} with the {which} strlen, {}, told {said:?}", b.tag(), obj.display());
                let r = rows(obj, said);
                ran += 1;
                for f in &r.funcs {
                    assert!(
                        !f.assumes.iter().any(|a| a.contains("which nothing says")),
                        "{ctx}: {} names a guess: {:?}\n{}",
                        f.name,
                        f.assumes,
                        describe(&r)
                    );
                }
                let routine = r.funcs.iter().find(|f| f.name == "strlen" && f.library.is_some());
                routines += usize::from(routine.is_some());
                if ok {
                    if let Some(f) = routine {
                        assert!(f.status == Status::Proved, "{ctx}: the routine\n{}", describe(&r));
                    }
                    no_mismatch(&r, "width", &ctx);
                } else {
                    if let Some(f) = routine {
                        assert!(
                            !matches!(f.status, Status::Proved | Status::Bounded(_)),
                            "{ctx}: the routine is taken for strlen\n{}",
                            describe(&r)
                        );
                    }
                    assert!(
                        !func(&r, "width").unconditional,
                        "{ctx}: width is proved outright\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
    assert!(
        ran == 0 || routines > 0,
        "no routine was verified against the library's text"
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

/// OneKey Pro (#278) copies a packet over its header. With a known
/// overlap, expanding the source call as a memmove put the binary's
/// memcpy opposite the next source event. An ordinary freestanding call
/// still has to match, even on the branch the built-in leaves undefined.
#[test]
fn an_overlapping_copy_before_another_call() {
    let dir = Dir::of("packet");
    let text = "
        void *memcpy(void *, const void *, __SIZE_TYPE__);
        void start(unsigned char *);
        void finish(unsigned char *, unsigned);
        void packet(unsigned char *p, unsigned n) {
            start(p);
            if (n == 55)
                memcpy(p, p + 9, 55);
            else
                memcpy(p, p + 9, 9);
            finish(p, n);
        }";
    let user = dir.write("packet.c", text);
    let copy = dir.write("forward.c", FORWARD);
    let b = Build {
        cc: GCC,
        level: "-Os",
        hosted: false,
    };
    let Some((obj, _)) = link(b, "packet", &[&user, &copy]) else {
        return;
    };
    let run = |src: &Path| check(&obj, &[src], false);
    let r = run(&user);
    proved(&r, "packet", "ordinary call");
    assert_eq!(func(&r, "packet").paths, 2, "{}", describe(&r));

    let short = dir.write("short.c", &text.replace("+ 9, 9", "+ 9, 8"));
    mismatch(&run(&short), "packet", "last byte of adjacent copy");
    let overlap = dir.write("overlap.c", &text.replace("+ 9, 55", "+ 9, 54"));
    let r = run(&overlap);
    not_proved(&r, "packet", "length of overlapping copy");
    assert!(status(&r, "packet").detail().contains("argument 3"), "{}", describe(&r));

    let builtin = text.replace("memcpy(p,", "__builtin_memcpy(p,");
    let r = run(&dir.write("builtin.c", &builtin));
    proved(&r, "packet", "built-in");
    assert_eq!(func(&r, "packet").paths, 1, "{}", describe(&r));
    assert_eq!(func(&r, "packet").undefined_paths, 1, "{}", describe(&r));
    let prefix = dir.write("prefix.c", &builtin.replace("start(p);", "start(p + (n == 55));"));
    mismatch(&run(&prefix), "packet", "call before the undefined copy");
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
                    // (In a freestanding program too: the built-in is the library's
                    // function there.)
                    proved(&r, "paint", &ctx);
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

/// `name` rests on nothing of what the library's function of a name is, for a function the
/// program defines under that name.
fn rests_on_nothing_of_the_library(r: &Report, name: &str, ctx: &str) {
    let f = func(r, name);
    assert!(
        !f.assumes.iter().any(|a| a.contains("a function the program defines")),
        "{ctx}: {name} rests on {:?}\n{}",
        f.assumes,
        describe(r)
    );
}

/// `name` is proved by a call of the program's function `callee` compared as a call: what
/// it rests on is that function's own code against its own source, which it names.
fn rests_on_the_call(r: &Report, name: &str, callee: &str, ctx: &str) {
    let f = func(r, name);
    assert!(
        f.modulo.iter().any(|m| m.0 == callee),
        "{ctx}: {name} does not name {callee} among {:?}\n{}",
        f.modulo,
        describe(r)
    );
}

/// Does the code of the function `func` of the object `obj` call `name` (a relocation
/// against the symbol among the function's instructions)?
fn calls_in(obj: &Path, func: &str, name: &str) -> bool {
    let out = Command::new("arm-none-eabi-objdump")
        .args(["-d", "-r"])
        .arg(obj)
        .output()
        .expect("arm-none-eabi-objdump");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout);
    let label = format!("<{func}>:");
    let mut inside = false;
    for l in text.lines() {
        if l.ends_with(">:") {
            inside = l.ends_with(&label);
        } else if inside && l.contains("R_ARM_THM_") && l.split_whitespace().last() == Some(name) {
            return true;
        }
    }
    false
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

/// The units `srcs` compiled for `b` and linked into an image at fixed addresses, beside
/// them: every binding is final there.
fn link_image(b: Build, tag: &str, srcs: &[&Path]) -> Option<PathBuf> {
    let mut objs = Vec::new();
    for src in srcs {
        objs.push(compile(b, src)?);
    }
    let out = srcs[0].with_file_name(format!("{tag}.image-{}.elf", b.tag()));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/lib/link.ld");
    toolchain::run_or_skip(
        Command::new(GCC[0])
            .args(&GCC[1..])
            .arg("-nostdlib")
            .arg(format!("-Wl,-T,{}", script.display()))
            .args(&objs)
            .arg("-o")
            .arg(&out)
            .arg("-lgcc"),
        "the built-in tests",
    )?;
    Some(out)
}

/// The results of the functions of `srcs` in the linked image `elf`.
fn check_linked(elf: &Path, srcs: &[&Path], hosted: bool) -> Report {
    let image = Image::from_elf(&std::fs::read(elf).expect("read the image")).expect("load ELF");
    check_image(image, srcs, Some(hosted))
}

/// `text`, which defines `memcpy`, with that definition a weak one.
fn weakly(text: &str) -> String {
    assert_eq!(text.matches("void *memcpy(").count(), 1, "{text}");
    text.replacen("void *memcpy(", "__attribute__((weak)) void *memcpy(", 1)
}

/// Does the result of `name` rest on the code of `callee` (a callee compared as a call)?
fn rests_on_the_code_of(r: &Report, name: &str, callee: &str) -> bool {
    func(r, name).modulo.iter().any(|m| m.0 == callee)
}

/// In an object file the linker may still put other code behind a weak symbol, so a call
/// by one is a call of code the link chooses: compared as a call, never followed into the
/// definition the object has there, which is what the call reaches only where the link
/// keeps it.  A call of the built-in that reaches a weak `memcpy` of the program's, or a
/// `my_copy` by a weak alias `memcpy`, is a proof that rests on that definition (its code,
/// and its being the library's function) where it is the library's `memcpy`, and none,
/// saying what it rests on, where it copies a byte less: the same for the definition and
/// for the alias, a length the compiler knows or not, hosted or freestanding.  In the image
/// linked from the same objects the binding is final, and the result is the one of any
/// definition: a proof on no condition with the right one, none with the other.
///
/// An ordinary call `memcpy(out, in, len)` of such a symbol is the source's call of it, in
/// the object as in the image: with the right definition a proof, and one with the wrong
/// definition too in a freestanding program, and where `memcpy` is declared an alias of
/// `my_copy` (the call is of that function, whatever it does, and of whatever the link puts
/// there).  A hosted program's call of a `memcpy` it defines rests on that being the
/// library's.
#[test]
fn a_builtin_that_reaches_a_weak_symbol_of_an_object_file() {
    let dir = Dir::of("weak");
    let users = [
        ("variable", dir.write("weak_variable.c", VARIABLE)),
        ("long", dir.write("weak_long.c", LONG)),
        (
            "ordinary",
            dir.write(
                "weak_ordinary.c",
                &format!("{PROTOTYPES}{}", VARIABLE.replace("__builtin_memcpy", "memcpy")),
            ),
        ),
    ];
    let defs = [
        ("definition-right", "memcpy", true, weakly(FORWARD)),
        ("definition-wrong", "memcpy", false, weakly(SHORT)),
        (
            "alias-right",
            "my_copy",
            true,
            aliased(FORWARD, "memcpy", "my_copy", true),
        ),
        (
            "alias-wrong",
            "my_copy",
            false,
            aliased(SHORT, "memcpy", "my_copy", true),
        ),
    ];
    for b in builds(&[GCC]) {
        for (kind, own, right, text) in &defs {
            let def = dir.write(&format!("weak_{kind}.c"), text);
            for (form, user) in &users {
                let which = format!("weak-{kind}-{form}");
                let srcs: [&Path; 2] = [user, &def];
                // (An ordinary call is the call of the function of that name the program
                // has: of whatever that function does, in a freestanding program, and
                // where the name is declared an alias of another function.)
                let ordinary = *form == "ordinary";
                let right = *right || (ordinary && (!b.hosted || *own != "memcpy"));
                let Some((obj, user_obj)) = link(b, &which, &srcs) else {
                    continue;
                };
                let Some(elf) = link_image(b, &which, &srcs) else {
                    continue;
                };
                let ctx = format!("{} {which}", b.tag());
                assert!(
                    *form == "long" || refers_to(&user_obj, "memcpy"),
                    "{ctx}: no call of memcpy"
                );
                let object = check(&obj, &srcs, b.hosted);
                let linked = check_linked(&elf, &srcs, b.hosted);
                for (r, place) in [(&object, "object"), (&linked, "image")] {
                    let ctx = format!("{ctx}, the {place}");
                    // (The definition is its own source all the same.)
                    no_mismatch(r, own, &ctx);
                    if right {
                        proved(r, "paint", &ctx);
                        assert!(
                            func(r, "paint").unconditional,
                            "{ctx}: paint is proved on a condition\n{}",
                            describe(r)
                        );
                    } else {
                        not_proved(r, "paint", &ctx);
                    }
                }
                if right {
                    assert!(
                        rests_on_the_code_of(&object, "paint", own),
                        "{ctx}: paint does not rest on {own}\n{}",
                        describe(&object)
                    );
                } else {
                    rests_on_the_definition(&object, "paint", &ctx);
                }
            }
        }
    }
}

/// A function with a weak alias, and the alias: `copy` is `my_copy` where the link keeps it.
const WEAK_COPY: &str = "
void *my_copy(void *dest, const void *src, __SIZE_TYPE__ len)
{
    unsigned char *d = dest;
    const unsigned char *s = src;
    for (__SIZE_TYPE__ i = 0; i != len; ++i)
        d[i] = s[i];
    return dest;
}
void *copy(void *, const void *, __SIZE_TYPE__) __attribute__((weak, alias(\"my_copy\")));
";

/// Two callers of `callee` (`copy` or `my_copy`): `paint` makes the call, and `kept` returns
/// its first argument, which is what the function returns: as the call's value (`relies`)
/// or as its own argument.
fn copy_user(callee: &str, relies: bool) -> String {
    let kept = if relies {
        format!("return {callee}(out, in, len);")
    } else {
        format!("{callee}(out, in, len); return out;")
    };
    format!(
        "
void *my_copy(void *, const void *, __SIZE_TYPE__);
void *copy(void *, const void *, __SIZE_TYPE__);
int paint(unsigned char *out, const unsigned char *in, unsigned len)
{{
    if (!out || !in)
        return 1;
    {callee}(out, in, len);
    return 0;
}}
void *kept(unsigned char *out, const unsigned char *in, unsigned len) {{ {kept} }}
"
    )
}

/// Which call of an object file is a call by a weak symbol is what its relocation says, and
/// nothing else: `copy`, a weak alias of `my_copy`, is at the address of `my_copy`, and a
/// call of either goes there as the object is laid out.  The call the object binds to
/// `copy` is the source's call of `copy` (it was the call of `my_copy`, and so a
/// difference from a source that calls `copy`), and it is not the source's call of
/// `my_copy`, nor the other way round: a link that puts another `copy` in makes them two
/// functions.  What the object's `my_copy` returns is not what a call of `copy` returns
/// there either: code that returns the call's value where the source returns its own
/// argument is not proved, and says that the call is not followed.  A call bound to
/// `my_copy` itself reaches that code in every link, and may rely on it.
///
/// In the image linked from the same objects all of these are one function, and every
/// combination is proved.
#[test]
fn a_call_by_a_weak_alias_is_a_call_of_that_symbol() {
    let dir = Dir::of("weak_call");
    let def = dir.write("call_def.c", WEAK_COPY);
    // (The binary's source, and the source it is verified against.)
    let text = |callee: &str, relies: bool| {
        let name = format!("call_{callee}{}", if relies { "_relies" } else { "" });
        std::fs::create_dir_all(dir.0.join(&name)).unwrap();
        dir.write(&format!("{name}/user.c"), &copy_user(callee, relies))
    };
    let (weak, own) = (text("copy", false), text("my_copy", false));
    let (weak_relies, own_relies) = (text("copy", true), text("my_copy", true));
    // (binary, source, whether the object's `paint` and `kept` are proved)
    let cases = [
        ("copy", &weak, &weak, true, true),
        ("copy for my_copy", &weak, &own, false, false),
        ("my_copy for copy", &own, &weak, false, false),
        ("my_copy", &own, &own, true, true),
        ("the value of copy", &weak_relies, &weak, true, false),
        ("the value of my_copy", &own_relies, &own, true, true),
    ];
    for b in builds_at(&[GCC, CLANG], &["-O0", "-O2"]) {
        if b.hosted {
            continue;
        }
        for (what, binary, source, paint, kept) in &cases {
            let tag = format!("call-{}", what.replace(' ', "-"));
            let Some((obj, _)) = link(b, &tag, &[binary, &def]) else {
                continue;
            };
            let Some(elf) = link_image(b, &tag, &[binary, &def]) else {
                continue;
            };
            let ctx = format!("{} {what}", b.tag());
            let srcs: [&Path; 2] = [source, &def];
            let object = check(&obj, &srcs, b.hosted);
            for (name, ok) in [("paint", *paint), ("kept", *kept)] {
                let ctx = format!("{ctx}, the object");
                if ok {
                    proved(&object, name, &ctx);
                    assert!(
                        func(&object, name).unconditional && rests_on_the_code_of(&object, name, "my_copy")
                            || what.starts_with("the value of my_copy"),
                        "{ctx}: {name} does not rest on my_copy alone\n{}",
                        describe(&object)
                    );
                } else {
                    not_proved(&object, name, &ctx);
                }
            }
            if *what == "the value of copy" {
                let note = func(&object, "kept").note.as_deref().unwrap_or("");
                assert!(
                    note.contains("a call of `copy` is not followed"),
                    "{ctx}: kept does not say why: {note:?}\n{}",
                    describe(&object)
                );
            }
            all_proved(&check_linked(&elf, &srcs, b.hosted), &format!("{ctx}, the image"));
        }
    }
}

/// A piece of code without source that only jumps to `copy`: a stub, as a linker makes them.
const STUB: &str = "
\t.syntax unified
\t.cpu cortex-m3
\t.thumb
\t.text
\t.global tramp
\t.type tramp, %function
tramp:
\tb copy
\t.size tramp, .-tramp
";

/// A call to a stub is a call to where the stub jumps, which its code says.  A stub of an
/// object file that jumps by a weak symbol has no such place before the link: a call of
/// `tramp`, which jumps to the weak `copy`, is not a call of the `my_copy` that `copy` is
/// an alias of here, and code that calls it is not proved against a source that calls
/// `my_copy`.  It is in the linked image, where the stub goes to `my_copy` for good.
#[test]
fn a_stub_that_jumps_by_a_weak_symbol_goes_nowhere_fixed() {
    const BINARY: &str = "
void *tramp(void *, const void *, __SIZE_TYPE__);
int paint(unsigned char *out, const unsigned char *in, unsigned len)
{
    if (!out || !in)
        return 1;
    tramp(out, in, len);
    return 0;
}
";
    let dir = Dir::of("weak_stub");
    let stub = dir.write("stub_tramp.S", STUB);
    let def = dir.write("stub_def.c", WEAK_COPY);
    let binary = dir.write("stub_paint.c", BINARY);
    std::fs::create_dir_all(dir.0.join("source")).unwrap();
    let source = dir.write("source/stub_paint.c", &BINARY.replace("tramp", "my_copy"));
    for b in builds_at(&[GCC], &["-O0", "-O2"]) {
        if b.hosted {
            continue;
        }
        let units: [&Path; 3] = [&binary, &def, &stub];
        let Some((obj, _)) = link(b, "stub", &units) else {
            continue;
        };
        let Some(elf) = link_image(b, "stub", &units) else {
            continue;
        };
        let ctx = b.tag();
        not_proved(&check(&obj, &[&source, &def], b.hosted), "paint", &ctx);
        proved(
            &check_linked(&elf, &[&source, &def], b.hosted),
            "paint",
            &format!("{ctx}, the image"),
        );
    }
}

/// What GCC makes of `__builtin_memcpy(out, in, len); return out;` in a hosted program: a
/// jump to `memcpy`, whose value is the function's.
const TAIL: &str = "
\t.syntax unified
\t.cpu cortex-m3
\t.thumb
\t.text
\t.global paint
\t.type paint, %function
paint:
\tb memcpy
\t.size paint, .-paint
";

/// The source of `TAIL`.
const TAIL_SOURCE: &str = "
void *paint(void *out, const void *in, unsigned len)
{
    __builtin_memcpy(out, in, len);
    return out;
}
";

/// Code that relies on what the library's `memcpy` returns (it returns the call's value where
/// the source returns its own argument) is proved where the call reaches a definition
/// proved to be the library's function in every link: one the object binds for good.  Under
/// a weak symbol of an object file the same definition is only what the call reaches where
/// the link keeps it, like a `memcpy` the object does not define at all: the result is no
/// proof, and says that the link may replace the code (a weak definition, or a weak alias
/// of a function of another name).  Linked into an image, where the weak definition is the
/// one that stays, it is a proof again.
///
/// The same for a call the source does not make at all: the compiler's own call of `memcpy`
/// for a structure assignment has the library's meaning where the code it reaches is
/// proved to have it, which a weak symbol's is not before the link.
#[test]
fn a_weak_definition_is_not_relied_on_before_the_link() {
    let dir = Dir::of("weak_relied");
    let binary = dir.write("relied_paint.S", TAIL);
    let source = dir.write("relied_paint.c", TAIL_SOURCE);
    let ordinary = dir.write(
        "relied_ordinary.c",
        &format!("{PROTOTYPES}{}", TAIL_SOURCE.replace("__builtin_memcpy", "memcpy")),
    );
    let assigned = dir.write("relied_assigned.c", ASSIGNED);
    let defs = [
        ("strong", false, FORWARD.to_string()),
        ("weak", true, weakly(FORWARD)),
        ("weak-alias", true, aliased(FORWARD, "memcpy", "my_copy", true)),
    ];
    for b in builds_at(&[GCC], &["-Os"]) {
        for (kind, weak, text) in &defs {
            let def = dir.write(&format!("relied_{kind}.c"), text);
            let tag = format!("relied-{kind}");
            let Some((obj, _)) = link(b, &tag, &[&binary, &def]) else {
                continue;
            };
            let Some(elf) = link_image(b, &tag, &[&binary, &def]) else {
                continue;
            };
            let ctx = format!("{} {kind}", b.tag());
            let srcs: [&Path; 2] = [&source, &def];
            let object = check(&obj, &srcs, b.hosted);
            if *weak {
                not_proved(&object, "paint", &ctx);
                let why = status(&object, "paint").detail();
                assert!(
                    why.contains("the binary may rely on what the C library promises of memcpy")
                        && (!b.hosted
                            || why.contains("whose code the link may replace (a weak symbol of the object file)")),
                    "{ctx}: paint does not say what it may rely on\n{}",
                    describe(&object)
                );
            } else {
                proved(&object, "paint", &ctx);
            }
            proved(
                &check_linked(&elf, &srcs, b.hosted),
                "paint",
                &format!("{ctx}, the image"),
            );
            // (The same code against a source that calls `memcpy` by its name: the call
            // of a function the hosted program defines is not given the library's
            // meaning either where the link may put another function there.)
            if *kind != "weak-alias" {
                let srcs: [&Path; 2] = [&ordinary, &def];
                let object = check(&obj, &srcs, b.hosted);
                let ctx = format!("{ctx}, an ordinary call");
                if *weak {
                    not_proved(&object, "paint", &ctx);
                } else {
                    proved(&object, "paint", &ctx);
                }
                proved(
                    &check_linked(&elf, &srcs, b.hosted),
                    "paint",
                    &format!("{ctx}, the image"),
                );
            }
            // (The structure assignment, of a hosted program: a freestanding one's copy
            // left to the program's function is compared with what that function does.)
            if !b.hosted || *kind == "weak-alias" {
                continue;
            }
            let tag = format!("assigned-{kind}");
            let srcs: [&Path; 2] = [&assigned, &def];
            let Some((obj, user)) = link(b, &tag, &srcs) else {
                continue;
            };
            let Some(elf) = link_image(b, &tag, &srcs) else {
                continue;
            };
            assert!(refers_to(&user, "memcpy"), "{ctx}: no call of memcpy");
            let object = check(&obj, &srcs, b.hosted);
            if *weak {
                not_proved(&object, "paint", &format!("{ctx}, assigned"));
            } else {
                proved(&object, "paint", &format!("{ctx}, assigned"));
            }
            proved(
                &check_linked(&elf, &srcs, b.hosted),
                "paint",
                &format!("{ctx}, assigned, the image"),
            );
        }
    }
}

/// What a compiler makes of `twice` where it puts one of the two additions in line: the
/// other is left to `my_add`, by that name or (`BY_WEAK`) by its weak alias `add`.
const TWICE: &str = "
\t.syntax unified
\t.cpu cortex-m3
\t.thumb
\t.text
\t.global twice
\t.type twice, %function
twice:
\tadds r0, r0, #1
\tmovs r1, #2
#ifdef BY_WEAK
\tb add
#else
\tb my_add
#endif
\t.size twice, .-twice
";

/// The source of `TWICE`.
const TWICE_SOURCE: &str = "
int my_add(int, int);
int twice(int x) { return my_add(my_add(x, 1), 2); }
";

/// The function `TWICE` calls, with its weak alias.
const WEAK_ADD: &str = "
int my_add(int a, int b) { return a + b; }
int add(int, int) __attribute__((weak, alias(\"my_add\")));
";

/// A weak symbol at a function's address takes nothing from the calls of that function by
/// its own name, which no link sends elsewhere: where the compiler put one call of `my_add`
/// in line and left the other, the call that is left is followed into `my_add`, with `add`
/// a weak alias of it or not, and `twice` is proved.  The same code jumping to `add` calls
/// what the link puts there, which the source does not: not proved in the object, and
/// proved in the image linked from it.
#[test]
fn a_call_by_the_functions_own_name_is_followed_beside_a_weak_alias() {
    let dir = Dir::of("weak_followed");
    let source = dir.write("followed.c", TWICE_SOURCE);
    let def = dir.write("followed_def.c", WEAK_ADD);
    let own = dir.write("followed_own.S", TWICE);
    let weak = dir.write("followed_weak.S", &format!("#define BY_WEAK 1\n{TWICE}"));
    for b in builds_at(&[GCC], &["-O0", "-Os"]) {
        if b.hosted {
            continue;
        }
        for (what, binary, followed) in [("my_add", &own, true), ("add", &weak, false)] {
            let tag = format!("followed-{what}");
            let Some((obj, _)) = link(b, &tag, &[binary, &def]) else {
                continue;
            };
            let Some(elf) = link_image(b, &tag, &[binary, &def]) else {
                continue;
            };
            let ctx = format!("{} a jump to {what}", b.tag());
            let srcs: [&Path; 2] = [&source, &def];
            let object = check(&obj, &srcs, b.hosted);
            if followed {
                proved(&object, "twice", &ctx);
            } else {
                not_proved(&object, "twice", &ctx);
            }
            proved(
                &check_linked(&elf, &srcs, b.hosted),
                "twice",
                &format!("{ctx}, the image"),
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
/// over `n - 1` bytes they are not, and say what they rest on, wherever the compiler used
/// the library's meaning: it computed the call (`strcmp(\"a\", \"c\")` made -1,
/// `memcmp(a, b, 1)` the difference of two bytes).
///
/// Where the compiler left the call to the function (`strcmp(a, b) == 0`), the binary makes
/// the call the source writes, and the two agree whatever the function does: that caller is
/// proved, with nothing of the library in it, resting on the function's own verdict like on
/// any callee's.  It is compared with the function the binary has (the binary of the other
/// definitions is not proved outright), and with the call the source makes: code that
/// passes the two strings the other way round is another call, which nothing proves where
/// the definition is not the library's function.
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
    // (The same unit with one argument of one call a byte further, under the same name in
    // a directory of its own.)
    let moved = USER.replace("strcmp(a, b) == 0", "strcmp(a, b + 1) == 0");
    assert_ne!(moved, USER);
    let moved = Dir::of("ordinary_comparison_moved").write("ordinary_user.c", &format!("{PROTOTYPES}{moved}"));
    // (The builds, those whose compiler left a call to the function, and those where it
    // used the library's meaning.)
    let (mut ran, mut left, mut used) = (0, 0, 0);
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        for (ok, def, other) in [(true, &right, &wrong), (false, &wrong, &right)] {
            let which = if ok { "right" } else { "wrong" };
            let Some((obj, user_obj)) = link(b, &format!("ordinary-{which}"), &[&user, def]) else {
                continue;
            };
            let ctx = format!("{} with the {which} definitions", b.tag());
            let r = check(&obj, &[&user, def], b.hosted);
            assert!(r.library_differs.is_empty(), "{ctx}: {:?}", r.library_differs);
            ran += 1;
            // (The compiler left the comparison of one byte to the function.)
            let called = refers_to(&user_obj, "memcmp");
            for (name, routine) in [("lit", "strcmp"), ("one", "memcmp"), ("same", "strcmp")] {
                if ok || !b.hosted {
                    proved(&r, name, &ctx);
                } else if calls_in(&user_obj, name, routine) {
                    // The call the source writes, of the function the program has: its
                    // own source against its code, and nothing of the library's.
                    left += 1;
                    proved(&r, name, &ctx);
                    rests_on_the_call(&r, name, routine, &ctx);
                    rests_on_nothing_of_the_library(&r, name, &ctx);
                } else {
                    used += 1;
                    rests_on_the_definition(&r, name, &ctx);
                }
            }
            // The call with another argument is another call of the program's function:
            // proved against the source that makes it, and a difference from the one that
            // does not, where the definition is not the library's function.
            if !ok
                && b.hosted
                && let Some((other_obj, other_user)) = link(b, "ordinary-moved", &[&moved, def])
                && calls_in(&other_user, "same", "strcmp")
            {
                proved(
                    &check(&other_obj, &[&moved, def], true),
                    "same",
                    &format!("{ctx}, another argument"),
                );
                mismatch(
                    &check(&other_obj, &[&user, def], true),
                    "same",
                    &format!("{ctx}, another argument, against the source without it"),
                );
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
    // (With no compiler installed nothing was built, and there is nothing to say.)
    assert!(
        ran == 0 || (left > 0 && used > 0),
        "{left} calls left to a function that is not the library's, {used} computed by the compiler"
    );
}

/// MicroPython's `strchr` (`shared/libc/string0.c`) is not the library's: it compares the
/// byte it stopped at with the `int` it was given, where the library's function converts
/// its argument to `char` first, so it finds nothing for an argument outside the range of
/// `char`.  Its callers (`py/objstr.c`: is a character one of those of a format
/// specification?) are compiled as calls of it, and are proved whatever the function is: a
/// call the binary makes with the source's arguments is a call of the program's function,
/// which is verified against its own source, and nothing of the library's `strchr` is in the
/// proof.  (Read as the library's function alone, a hosted program's callers rested on a
/// definition that is not the library's: `mp_obj_str_format_helper` was INCONCLUSIVE.)
///
/// Code that searches another string than the source does is not proved.
#[test]
fn a_call_left_to_the_programs_strchr_is_a_call_of_it() {
    const OWN: &str = "
char *strchr(const char *s, int c)
{
    while (*s != '\\0' && *s != (char)c)
        s++;
    return (*s == c) ? (char *)s : 0;
}
";
    const USER: &str = "
int isalignment(char ch) { return ch && strchr(\"<>=^\", ch) != 0; }
int istype(char ch) { return ch && strchr(\"bcdeEfFgGnosxX%\", ch) != 0; }
";
    let dir = Dir::of("own_strchr");
    let own = dir.write("string0.c", &format!("{PROTOTYPES}{OWN}"));
    let user = dir.write("objstr.c", &format!("{PROTOTYPES}{USER}"));
    let other = USER.replace("<>=^", "<>=");
    assert_ne!(other, USER);
    let other = Dir::of("own_strchr_other").write("objstr.c", &format!("{PROTOTYPES}{other}"));
    let (mut ran, mut left) = (0, 0);
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        let Some((obj, user_obj)) = link(b, "own-strchr", &[&user, &own]) else {
            continue;
        };
        ran += 1;
        let ctx = b.tag();
        let r = check(&obj, &[&user, &own], b.hosted);
        // (The definition is its own source.)
        proved(&r, "strchr", &ctx);
        for name in ["isalignment", "istype"] {
            no_mismatch(&r, name, &ctx);
            if calls_in(&user_obj, name, "strchr") {
                left += usize::from(b.hosted);
                proved(&r, name, &ctx);
                rests_on_nothing_of_the_library(&r, name, &ctx);
            }
        }
        // The code that searches a shorter string, against the sources that do not.
        if let Some((obj, other_obj)) = link(b, "own-strchr-other", &[&other, &own])
            && calls_in(&other_obj, "isalignment", "strchr")
        {
            let r = check(&obj, &[&user, &own], b.hosted);
            not_proved(&r, "isalignment", &format!("{ctx}, another string"));
            if calls_in(&other_obj, "istype", "strchr") {
                proved(&r, "istype", &format!("{ctx}, another string"));
            }
        }
    }
    // (With no compiler installed nothing was built, and there is nothing to say.)
    assert!(
        ran == 0 || left > 0,
        "no hosted compiler left the search to the program's function"
    );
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

/// Built-ins a compiler computes itself rather than leave them to the routine: a copy of a
/// string literal, comparisons with literals and of one byte, the length of a literal and a
/// test of a length against zero, a search of a literal.
const COMPUTED: &str = "
void hello(char *d) { __builtin_strcpy(d, \"hello\"); }
int cmp_empty(const char *a) { return __builtin_strcmp(a, \"\") != 0; }
size_t len3(void) { return __builtin_strlen(\"abc\"); }
int is_empty(const char *s) { return __builtin_strlen(s) == 0; }
int cmp1(const unsigned char *a, const unsigned char *b) { return __builtin_memcmp(a, b, 1) == 0; }
int diff1(const unsigned char *a, const unsigned char *b) { return __builtin_memcmp(a, b, 1); }
int cmp_ab(const char *a) { return __builtin_memcmp(a, \"ab\", 2) == 0; }
const char *colon(void) { return __builtin_strchr(\"a:b\", ':'); }
int lit_cmp(void) { return __builtin_strcmp(\"a\", \"c\") < 0; }
int lit_mem(void) { return __builtin_memcmp(\"ab\", \"ac\", 2) < 0; }
";

/// The same functions, each doing something else: another string stored, a test inverted,
/// another length, a byte too many compared, the operands exchanged, another character
/// searched.
const MISCOMPUTED: &str = "
void hello(char *d) { __builtin_strcpy(d, \"hellp\"); }
int cmp_empty(const char *a) { return __builtin_strcmp(a, \"\") == 0; }
size_t len3(void) { return __builtin_strlen(\"abcd\"); }
int is_empty(const char *s) { return __builtin_strlen(s) == 1; }
int cmp1(const unsigned char *a, const unsigned char *b) { return __builtin_memcmp(a, b, 2) == 0; }
int diff1(const unsigned char *a, const unsigned char *b) { return __builtin_memcmp(b, a, 1); }
int cmp_ab(const char *a) { return __builtin_memcmp(a, \"ac\", 2) == 0; }
const char *colon(void) { return __builtin_strchr(\"a:b\", 'b'); }
int lit_cmp(void) { return __builtin_strcmp(\"c\", \"a\") < 0; }
int lit_mem(void) { return __builtin_memcmp(\"ac\", \"ab\", 2) < 0; }
";

/// The object `obj` as it is: the routines it refers to have no code in it.
fn alone(obj: &Path) -> Image {
    Image::from_elf(&std::fs::read(obj).expect("read the object")).expect("load ELF")
}

/// Does the code of the object `obj` call `name` (a function it defines or not)?
fn refers_to_or_calls(obj: &Path, name: &str) -> bool {
    calls_of(obj, name) > 0
}

/// The number of calls of `name` the code of the object `obj` makes (its relocations
/// against the symbol).
fn calls_of(obj: &Path, name: &str) -> usize {
    let out = Command::new("arm-none-eabi-objdump")
        .arg("-r")
        .arg(obj)
        .output()
        .expect("arm-none-eabi-objdump");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.contains("R_ARM_THM_") && l.split_whitespace().last() == Some(name))
        .count()
}

/// A built-in the compiler computes is the library's function in a freestanding program as
/// in a hosted one (#242): `__builtin_strcpy(d, "hello")` is the six bytes stored,
/// `__builtin_strlen("abc")` is 3, whatever the program was built as and whatever it is read
/// as.  GCC computes them under `-ffreestanding` too, and clang at least the constant ones.
///
/// Read as the object alone (the routines the code calls have no code in the input: a call
/// of one is a call, and a built-in computed in one function is still computed where another
/// function leaves it to the routine) and linked with the library's routines (a call the
/// binary makes for what the source computes rests on the routine's code).
#[test]
fn a_computed_builtin_is_the_librarys_function_in_a_freestanding_program() {
    let dir = Dir::of("computed");
    let src = dir.write("computed.c", &format!("{PROTOTYPES}{COMPUTED}"));
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        let Some(obj) = compile(b, &src) else {
            continue;
        };
        // (As the program it was built as, and as the other: the built-in is the same.)
        for read in [b.hosted, !b.hosted] {
            let ctx = format!("{} read as {}", b.tag(), if read { "hosted" } else { "freestanding" });
            all_proved(&check_image(alone(&obj), &[&src], Some(read)), &format!("{ctx}, alone"));
            all_proved(&check(&obj, &[&src], read), &format!("{ctx}, linked"));
        }
    }
}

/// Code that computes something else than the built-in is found to differ, in a freestanding
/// program as in a hosted one: another string stored, another length, a byte too many
/// compared, the result of the other order.  Never a proof.
#[test]
fn code_that_computes_another_builtin_is_found_to_differ() {
    let dir = Dir::of("miscomputed");
    let src = dir.write("computed.c", &format!("{PROTOTYPES}{COMPUTED}"));
    let wrong = dir.write("miscomputed.c", &format!("{PROTOTYPES}{MISCOMPUTED}"));
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        let Some(obj) = compile(b, &wrong) else {
            continue;
        };
        for read in [b.hosted, !b.hosted] {
            let ctx = format!("{} read as {}", b.tag(), if read { "hosted" } else { "freestanding" });
            for (how, r) in [
                ("alone", check_image(alone(&obj), &[&src], Some(read))),
                ("linked", check(&obj, &[&src], read)),
            ] {
                let ctx = format!("{ctx}, {how}");
                for f in [
                    "hello",
                    "cmp_empty",
                    "len3",
                    "is_empty",
                    "cmp1",
                    "diff1",
                    "cmp_ab",
                    "colon",
                ] {
                    mismatch(&r, f, &ctx);
                }
                // (A result of the wrong sign for two literals: not compared yet where the
                // value is one the library chooses, and never proved.)
                for f in ["lit_cmp", "lit_mem"] {
                    not_proved(&r, f, &ctx);
                }
            }
        }
    }
}

/// The value of a pure built-in called twice is the value of one call, in a freestanding
/// program too.  Where the binary makes one call of `strlen` for the two, the result rests
/// on the code that call reaches: proved with the library's routine linked, and no proof
/// (and no difference) with the object alone, where nothing says what the call does.  A
/// binary that adds one is found to differ either way.
#[test]
fn a_pure_builtin_called_once_rests_on_the_code_it_reaches() {
    let dir = Dir::of("pure-once");
    let twice = "size_t twice(const char *s) { return __builtin_strlen(s) + __builtin_strlen(s); }\n";
    let src = dir.write("twice.c", &format!("{PROTOTYPES}{twice}"));
    let wrong = dir.write(
        "twice_wrong.c",
        &format!("{PROTOTYPES}{}", twice.replace("; }", " + 1; }")),
    );
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        let Some(obj) = compile(b, &src) else {
            continue;
        };
        let ctx = b.tag();
        let once = calls_of(&obj, "strlen") == 1;
        all_proved(&check(&obj, &[&src], b.hosted), &format!("{ctx}, linked"));
        let r = check_image(alone(&obj), &[&src], Some(b.hosted));
        if once {
            not_proved(&r, "twice", &format!("{ctx}, alone"));
            no_mismatch(&r, "twice", &format!("{ctx}, alone"));
        } else {
            all_proved(&r, &format!("{ctx}, alone"));
        }
        let Some(obj) = compile(b, &wrong) else {
            continue;
        };
        mismatch(&check(&obj, &[&src], b.hosted), "twice", &format!("{ctx}, linked"));
        not_proved(
            &check_image(alone(&obj), &[&src], Some(b.hosted)),
            "twice",
            &format!("{ctx}, alone"),
        );
    }
}

/// An ordinary call is not the built-in: in a freestanding program `strlen("abc")` is a
/// call of whatever function the program has under that name, and code that returns 3
/// without calling it has not done what the source says.  So the functions above written
/// with ordinary calls, built as a hosted program (the compiler computes them) and read as
/// a freestanding one, are not proved: nothing is claimed of them, the binary may rely on
/// what the library promises.  Built as a freestanding program, the code makes the calls and
/// is proved, read either way; built and read as a hosted one, the calls are the library's.
#[test]
fn an_ordinary_call_of_a_freestanding_program_is_not_the_builtin() {
    let dir = Dir::of("ordinary-computed");
    // (And functions with one of each, in either order: only the ordinary call is not the
    // built-in.)
    const MIXED: &str = "size_t mixed(char *d) { __builtin_strcpy(d, \"hi\"); return strlen(\"abc\"); }
size_t mixed2(char *d) { size_t n = strlen(\"abc\"); __builtin_strcpy(d, \"hi\"); return n; }
";
    let src = dir.write(
        "ordinary.c",
        &format!("{PROTOTYPES}{}{MIXED}", COMPUTED.replace("__builtin_", "")),
    );
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        let Some(obj) = compile(b, &src) else {
            continue;
        };
        for read in [true, false] {
            let ctx = format!("{} read as {}", b.tag(), if read { "hosted" } else { "freestanding" });
            for (how, r) in [
                ("alone", check_image(alone(&obj), &[&src], Some(read))),
                ("linked", check(&obj, &[&src], read)),
            ] {
                let ctx = format!("{ctx}, {how}");
                if !b.hosted || read {
                    // (Alone, a hosted build's function that leaves its built-in to the
                    // routine and computes its ordinary call is proved by no reading of the
                    // routines that are not here: all calls, the built-ins alone the
                    // library's, or all the library's.  No difference is claimed of it.  A
                    // freestanding build's, which calls for the ordinary call, is proved by
                    // the second.)
                    let unlinked = how == "alone" && read && b.hosted;
                    for f in &r.funcs {
                        if unlinked && f.name.starts_with("mixed") {
                            no_mismatch(&r, &f.name, &ctx);
                        } else {
                            proved(&r, &f.name, &ctx);
                        }
                    }
                    continue;
                }
                // Built hosted, read freestanding: a function whose code makes the call the
                // source makes is proved; one whose code computes the call is not, and no
                // difference is claimed of it.
                let mut computed = 0;
                for f in &r.funcs {
                    match &f.status {
                        Status::Proved => {}
                        Status::Inconclusive(why) => {
                            assert!(
                                why.contains("which a freestanding program's call is not given"),
                                "{ctx}: {} {why}",
                                f.name
                            );
                            computed += 1;
                        }
                        _ => panic!("{ctx}: {}\n{}", f.name, describe(&r)),
                    }
                }
                // (Every compiler computes the length of a literal and the comparisons of
                // two.)
                for f in ["len3", "lit_cmp", "lit_mem", "mixed", "mixed2"] {
                    not_proved(&r, f, &ctx);
                }
                assert!(computed >= 3, "{ctx}\n{}", describe(&r));
                // (What the result names is the ordinary call, not the built-in beside it:
                // with the routines linked, the built-in lacks nothing.)
                for f in ["mixed", "mixed2"] {
                    let why = status(&r, f).detail();
                    let of = why
                        .split("promises of ")
                        .nth(1)
                        .unwrap_or_else(|| panic!("{ctx}: {f}: {why}"));
                    assert!(of.contains("strlen"), "{ctx}: {f}: {why}");
                    assert!(how != "linked" || !of.contains("strcpy"), "{ctx}: {f}: {why}");
                }
            }
        }
    }
}

/// What the compilers rely on of a built-in they leave to the routine: it returns its
/// destination, writes the bytes of its range and no others (so a value loaded before it is
/// the same after it, and a store it overwrites may go), reads no more of a fill's `int`
/// argument than its byte, and (`strlen`) writes nothing at all.
const KEPT: &str = "
char *strncpy(char *, const char *, size_t);
int sprintf(char *, const char *, ...);
extern int g;
void use(char *);
void *ret_dest(void *d, const void *s, size_t n) { return __builtin_memcpy(d, s, n); }
int keeps(size_t n) { char b[16]; int v = g; if (n - 1 > 15) return 0; __builtin_memset(b, 0, n); return v + g + b[0]; }
void fill(char *p, int c, size_t n) { __builtin_memset(p, c, n); }
void fill100(char *p, size_t n) { __builtin_memset(p, 0x100, n); }
void over(const char *s) { char b[16]; b[0] = 'a'; b[3] = ':'; b[4] = 0; b[11] = 1; b[12] = 2; __builtin_strncpy(b + 4, s, 8); use(b); }
void fmt(char *d) { __builtin_sprintf(d, \"ab\"); }
int cpy_local(const char *s) { char b[16]; int v = g; __builtin_strcpy(b, s); int w = g; use(b); return v + w; }
size_t len_kept(const char *s) { int v = g; size_t n = __builtin_strlen(s); return n + v + g; }
char gb[8];
int beside;
int inside(const char *s, size_t n) { beside = 5; __builtin_memcpy(gb, s, n); return beside; }
int cpy_world(const char *s) { int v = beside; __builtin_strcpy(gb, s); return v + beside; }
";

/// The same functions, each doing something else: the source returned, a value one off,
/// another fill byte, a store next to the copied range left out, another text, another
/// value for the object beside the one copied into.
const MISKEPT: &str = "
char *strncpy(char *, const char *, size_t);
int sprintf(char *, const char *, ...);
extern int g;
void use(char *);
void *ret_dest(void *d, const void *s, size_t n) { __builtin_memcpy(d, s, n); return (void *)s; }
int keeps(size_t n) { char b[16]; int v = g; if (n - 1 > 15) return 0; __builtin_memset(b, 0, n); return v + g + b[0] + 1; }
void fill(char *p, int c, size_t n) { __builtin_memset(p, c + 1, n); }
void fill100(char *p, size_t n) { __builtin_memset(p, 0x101, n); }
void over(const char *s) { char b[16]; b[0] = 'a'; b[4] = 0; b[11] = 1; b[12] = 2; __builtin_strncpy(b + 4, s, 8); use(b); }
void fmt(char *d) { __builtin_sprintf(d, \"ac\"); }
int cpy_local(const char *s) { char b[16]; int v = g; __builtin_strcpy(b, s); int w = g; use(b); return v + w + 1; }
size_t len_kept(const char *s) { int v = g; size_t n = __builtin_strlen(s); return n + v + g + 1; }
char gb[8];
int beside;
int inside(const char *s, size_t n) { beside = 5; __builtin_memcpy(gb, s, n); return beside + 1; }
int cpy_world(const char *s) { int v = beside; __builtin_strcpy(gb, s); return v + beside + 1; }
";

/// What a built-in the binary leaves to the routine promises holds in a freestanding
/// program as in a hosted one (#242): code that relies on it (a value kept in a register
/// across a fill of a local, a dropped store, a fill byte passed as a byte, GCC's stores for
/// `__builtin_sprintf(d, "ab")`, a variable kept across a copy of unknown length or of a
/// string into the object beside it: the copy lies in its object, C11 7.24.1p1) is proved, with the routine
/// the call reaches verified to be the library's.  Nothing is taken from the name: the built-in's destination is returned by
/// what the built-in is, not under the assumption a freestanding program's ordinary
/// `memcpy` is given.  Code that does something else is found to differ.
#[test]
fn what_a_called_builtin_promises_holds_in_a_freestanding_program() {
    let dir = Dir::of("kept");
    let src = dir.write("kept.c", &format!("{PROTOTYPES}{KEPT}"));
    let wrong = dir.write("miskept.c", &format!("{PROTOTYPES}{MISKEPT}"));
    for b in builds(&[GCC, CLANG]) {
        let ctx = b.tag();
        if let Some(obj) = compile(b, &src) {
            let r = check(&obj, &[&src], b.hosted);
            all_proved(&r, &ctx);
            assert!(
                !func(&r, "ret_dest")
                    .assumes
                    .iter()
                    .any(|a| a.contains("(freestanding)")),
                "{ctx}: {:?}",
                func(&r, "ret_dest").assumes
            );
        }
        if let Some(obj) = compile(b, &wrong) {
            let r = check(&obj, &[&src], b.hosted);
            for f in [
                "ret_dest",
                "keeps",
                "fill",
                "fill100",
                "over",
                "fmt",
                "cpy_local",
                "len_kept",
                "inside",
                "cpy_world",
            ] {
                mismatch(&r, f, &ctx);
            }
        }
    }
}

/// Searches of a few bytes with `memchr`, ordinary calls and the built-in.
const SEARCHED: &str = "
void *chr1(const char *s) { return memchr(s, 'a', 1); }
int has1(const char *s) { return memchr(s, 'a', 1) != 0; }
void *bchr1(const char *s) { return __builtin_memchr(s, 'a', 1); }
int has4(const char *s) { return memchr(s, 'a', 4) != 0; }
";

/// `SEARCHED` with each search changed: another character, the answer turned round, a
/// search that starts one byte further, and one that reads a byte more.
const MISSEARCHED: &str = "
void *chr1(const char *s) { return memchr(s, 'b', 1); }
int has1(const char *s) { return memchr(s, 'a', 1) == 0; }
void *bchr1(const char *s) { return __builtin_memchr(s + 1, 'a', 1); }
int has4(const char *s) { return memchr(s, 'a', 5) != 0; }
";

/// `memchr(s, c, 1)` is `s` where `s[0]` is `c` and a null pointer where it is not (C11
/// 7.24.5.1: a pointer to the located character, or a null pointer if the character does
/// not occur in the object), which is what clang makes of it from `-O1`: a test of the one
/// byte, without a call.  The null result was given no meaning (any byte could be there),
/// so that code was a false `MISMATCH` (#242).  Proved as the compilers make it, at every
/// level, with a call (GCC, `-O0`, the longer search) and without.
#[test]
fn a_search_of_one_byte_is_a_test_of_that_byte() {
    let dir = Dir::of("searched");
    let src = dir.write("searched.c", &format!("{PROTOTYPES}{SEARCHED}"));
    let (mut ran, mut inlined) = (0, 0);
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        let Some(obj) = compile(b, &src) else {
            continue;
        };
        ran += 1;
        inlined += usize::from(calls_of(&obj, "memchr") < 4);
        // (An ordinary call of a freestanding program is the program's function: read as
        // what it was built as.  The built-in is the library's either way.)
        all_proved(&check(&obj, &[&src], b.hosted), &b.tag());
        proved(
            &check(&obj, &[&src], !b.hosted),
            "bchr1",
            &format!("{} read the other way", b.tag()),
        );
    }
    // (With no compiler installed nothing was built, and there is nothing to say.)
    assert!(
        ran == 0 || inlined > 0,
        "no compiler made the search a test of the byte"
    );
}

/// A search for another character, an answer turned round, a search one byte further and
/// one of a byte more are each found to differ, however the compiler made them.
#[test]
fn another_search_is_found_to_differ() {
    let dir = Dir::of("missearched");
    let src = dir.write("searched.c", &format!("{PROTOTYPES}{SEARCHED}"));
    let wrong = dir.write("missearched.c", &format!("{PROTOTYPES}{MISSEARCHED}"));
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        let Some(obj) = compile(b, &wrong) else {
            continue;
        };
        let r = check(&obj, &[&src], b.hosted);
        for f in ["chr1", "has1", "bchr1", "has4"] {
            mismatch(&r, f, &b.tag());
        }
        not_proved(
            &check(&obj, &[&src], !b.hosted),
            "bchr1",
            &format!("{} read the other way", b.tag()),
        );
    }
}

/// What a definition reached under a built-in's name is against the reference routines of
/// that name is kept in the cache like what a definition is under its own name (#242): a
/// second run with the cache gives the same results, of a `my_len` that is `strlen` and of
/// one that is not, and finds the comparison done (it was made again on every run: the
/// store had no place for a definition under another name).
#[test]
fn the_cache_keeps_what_a_definition_is_under_another_name() {
    const USER: &str = "size_t paint(const char *s) { return __builtin_strlen(s) + 1; }";
    const RIGHT: &str = "size_t strlen(const char *s) { const char *p = s; while (*p) p++; return p - s; }";
    const WRONG: &str =
        "size_t strlen(const char *s) { const char *p = s; while (*p && *p != ' ') p++; return p - s; }";
    let dir = Dir::of("alias_cache");
    let user = dir.write("user.c", &format!("{PROTOTYPES}{USER}\n"));
    let said = |r: &Report| {
        let mut v: Vec<String> = (r.funcs.iter())
            .map(|f| format!("{} {:?} {:?} {:?}", f.name, f.status, f.assumes, f.modulo))
            .collect();
        v.sort();
        v.push(format!("{:?}", r.library_differs));
        v
    };
    for (which, text) in [("right", RIGHT), ("wrong", WRONG)] {
        let def = dir.write(
            &format!("{which}.c"),
            &format!("{PROTOTYPES}{}", aliased(text, "strlen", "my_len", false)),
        );
        for b in builds_at(&[GCC, CLANG], &["-O0", "-O2"]) {
            let Some((obj, user_obj)) = link(b, which, &[&user, &def]) else {
                continue;
            };
            let ctx = format!("{} an alias of a {which} my_len", b.tag());
            assert!(refers_to(&user_obj, "strlen"), "{ctx}: no call of strlen");
            let fresh = check(&obj, &[&user, &def], b.hosted);
            assert_eq!(
                *status(&fresh, "paint") == Status::Proved,
                which == "right",
                "{ctx}\n{}",
                describe(&fresh)
            );
            let cache = dir.0.join(format!("cache-{which}-{}", b.tag()));
            let _ = std::fs::remove_dir_all(&cache);
            let contracts = || {
                std::fs::read_dir(&cache)
                    .map(|d| {
                        d.filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "contract"))
                            .count()
                    })
                    .unwrap_or(0)
            };
            for round in 0..3 {
                let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
                let prog = parse(&[user.clone(), def.clone()], &image, Some(b.hosted));
                let mut opts = options();
                opts.cache = Some(cache.clone());
                let mut r = verify(&prog, &image, &opts);
                r.funcs.retain(|f| f.library.is_none());
                assert_eq!(said(&fresh), said(&r), "{ctx}, round {round}");
                // (The one comparison this program has: `my_len` against `strlen`.)
                assert_eq!(contracts(), 1, "{ctx}, round {round}: the outcome is not kept once");
            }
        }
    }
}

/// A `strlen` and a `strcmp` of the program's own that test their arguments for null, and
/// callers of them.
const NULL_TESTED: &str = "
size_t strlen(const char *s) { if (!s) return 0; size_t n = 0; while (s[n]) n++; return n; }
int strcmp(const char *a, const char *b)
{
    if (!a || !b)
        return 0;
    while (*a && *a == *b) {
        a++;
        b++;
    }
    return (unsigned char)*a - (unsigned char)*b;
}
size_t use_len(const char *s) { return strlen(s) + 1; }
int use_cmp(const char *s) { return strcmp(s, \"x\") == 0; }
";

/// A null pointer is no argument of a library function (C11 7.1.4p1, 7.24.1p2), and in a
/// hosted program `strlen` and `strcmp` are the library's functions whoever defines them
/// (7.1.3).  GCC compiles a hosted program's own definition so: the test `if (!s) return 0;`
/// is not in the code, nor in the callers it has the body inline in.  That is no difference
/// (#242: the definition was a `MISMATCH` against its own source for a null pointer), and
/// such a `strlen` is the library's `strlen` (the reference comparison claimed that it
/// differs, for a null pointer, of which C says nothing).
///
/// In a freestanding program the functions are the program's own and a null pointer is an
/// argument like another: the code GCC made for a hosted program is found to differ there,
/// and a freestanding build, which keeps the tests, is proved.
#[test]
fn a_null_argument_of_a_library_function_is_no_difference() {
    let dir = Dir::of("null_tested");
    let src = dir.write("null_tested.c", &format!("{PROTOTYPES}{NULL_TESTED}"));
    let (mut ran, mut dropped) = (0, 0);
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        let Some(obj) = compile(b, &src) else {
            continue;
        };
        ran += 1;
        let ctx = b.tag();
        let r = check(&obj, &[&src], b.hosted);
        for f in ["strlen", "strcmp", "use_len", "use_cmp"] {
            no_mismatch(&r, f, &ctx);
        }
        assert!(r.library_differs.is_empty(), "{ctx}: {:?}", r.library_differs);
        // (In a freestanding program, where a null pointer is an argument like another, such
        // a function is not the library's, and its callers are not given the library's
        // meaning: `no_difference_is_claimed_where_c_leaves_the_function_free`.)
        // (Proved where no loop of the compiler's stands in the way: GCC's code.)
        if !b.cc[0].contains("clang") {
            all_proved(&r, &ctx);
        }
        if b.hosted {
            // Read as a freestanding program: the program's own functions, for every
            // argument.  Where the compiler dropped the tests, the code differs.
            let other = check(&obj, &[&src], false);
            if matches!(status(&other, "strlen"), Status::Mismatch(_)) {
                dropped += 1;
                // Nor is it proved where nothing says that the program is hosted (the
                // object without the options it records, and cverif told nothing): the
                // reading that makes the dropped test no difference is a hosted program's
                // alone.
                if let Some(bare) = without_records(&obj) {
                    let image = Image::from_elf(&minilib::read(&bare)).expect("load ELF");
                    let unsaid = check_image(image, &[&src], None);
                    not_proved(&unsaid, "strlen", &format!("{ctx}, which nothing says is hosted"));
                }
            }
            // And as the image says, where it says: GCC's units record their options, and a
            // build recorded so is known to be a hosted program's.
            if !b.cc[0].contains("clang") {
                let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
                all_proved(&check_image(image, &[&src], None), &format!("{ctx}, as the image says"));
            }
        }
    }
    // (With no compiler installed nothing was built, and there is nothing to say.)
    assert!(
        ran == 0 || dropped > 0,
        "no compiler dropped the test of a hosted program's strlen"
    );
}

/// What is not a difference is only the null pointer.  A `strlen` that also stops at a space
/// is not the library's, with or without the test: the report says that it differs, for a
/// string, not for a null pointer, and no caller is proved on the library's meaning (where
/// the call is in the code, the result rests on the function that differs).  And code that
/// stops at a space where the source does not is found to differ from it.
#[test]
fn a_null_test_excuses_nothing_else() {
    let dir = Dir::of("null_tested_wrong");
    let spaced = NULL_TESTED.replace("while (s[n]) n++;", "while (s[n] && s[n] != ' ') n++;");
    assert_ne!(spaced, NULL_TESTED);
    let src = dir.write("null_tested.c", &format!("{PROTOTYPES}{NULL_TESTED}"));
    let wrong = dir.write("spaced.c", &format!("{PROTOTYPES}{spaced}"));
    for b in builds_at(&[GCC, CLANG], ALL_LEVELS) {
        if !b.hosted {
            continue;
        }
        let Some(obj) = compile(b, &wrong) else {
            continue;
        };
        let ctx = b.tag();
        // Against its own source: the function is what its source says, and is not `strlen`.
        let r = check(&obj, &[&wrong], true);
        no_mismatch(&r, "strlen", &ctx);
        if refers_to_or_calls(&obj, "strlen") {
            not_proved(&r, "use_len", &ctx);
        }
        let differs: Vec<&String> = (r.library_differs.iter())
            .filter(|d| d.starts_with("the program's strlen differs from the library's"))
            .collect();
        assert!(!differs.is_empty(), "{ctx}: {:?}", r.library_differs);
        assert!(
            differs.iter().all(|d| !d.contains("r0=0x0 ")),
            "{ctx}: a difference is claimed for a null pointer: {differs:?}"
        );
        // Against the source that does not stop at a space.
        let r = check(&obj, &[&src], true);
        mismatch(&r, "strlen", &format!("{ctx}, against the other source"));
    }
}

/// A program with a `memcpy` and a `strlen` of its own (a forward copy, which has one result
/// where the blocks overlap), and functions a hosted compiler compiles by what the library's
/// functions do: a copy onto itself one byte up, the length of a literal, a test for the
/// empty string, a length taken twice.
const UNSAID_OWN: &str = "
void *memcpy(void *dest, const void *src, size_t len)
{
    unsigned char *d = dest;
    const unsigned char *s = src;
    for (size_t i = 0; i != len; ++i)
        d[i] = s[i];
    return dest;
}
size_t strlen(const char *s) { size_t n = 0; while (s[n]) n++; return n; }
";
const UNSAID_USE: &str = "
void shift(unsigned char *p) { memcpy(p + 1, p, 8); }
int three(void) { return strlen(\"abc\"); }
int empty(const char *s) { return strlen(s) == 0; }
unsigned twice(const char *s, int *o) { unsigned a = strlen(s); *o = 1; return a + strlen(s); }
";

/// `UNSAID_USE` with each function doing something else: a byte less copied, another
/// length, the test of another character, one length too many.
const UNSAID_MISUSE: &str = "
void shift(unsigned char *p) { memcpy(p + 1, p, 7); }
int three(void) { return strlen(\"abcd\"); }
int empty(const char *s) { return strlen(s + 1) == 0; }
unsigned twice(const char *s, int *o) { unsigned a = strlen(s); *o = 1; return a + strlen(s) + 1; }
";

/// What says that nothing says which program this is, in a result: the two readings and the
/// options that decide between them.
const NOT_SURE: [&str; 4] = ["not_sure", "-fhosted", "-ffreestanding", "--options"];

/// The image of `obj` without the options it records, read three ways: as nothing says, as a
/// hosted program and as a freestanding one.
fn three_readings(obj: &Path, srcs: &[&Path]) -> Option<[Report; 3]> {
    let bare = without_records(obj)?;
    let read = |hosted| check_image(Image::from_elf(&minilib::read(&bare)).expect("load ELF"), srcs, hosted);
    Some([read(None), read(Some(true)), read(Some(false))])
}

/// What must hold of a result got where nothing says whether the program is hosted
/// (`unsaid`), given the results of the two readings: it is a proof only where both are, a
/// difference only where both find one, and anything else says that cverif is not sure,
/// with the options that decide.
fn held_under_both(unsaid: &Report, hosted: &Report, freestanding: &Report, ctx: &str) {
    assert!(!unsaid.funcs.is_empty(), "{ctx}: nothing verified");
    for f in &unsaid.funcs {
        let (h, fr) = (status(hosted, &f.name), status(freestanding, &f.name));
        let ok = |s: &Status| matches!(s, Status::Proved | Status::Bounded(_));
        let ctx = format!(
            "{ctx}: {}: {} {}\n  hosted: {} {}\n  freestanding: {} {}",
            f.name,
            f.status.label(),
            f.status.detail(),
            h.label(),
            h.detail(),
            fr.label(),
            fr.detail()
        );
        match &f.status {
            s if ok(s) => assert!(ok(h) && ok(fr), "proved, and not under both readings\n{ctx}"),
            Status::Mismatch(_) => assert!(
                matches!(h, Status::Mismatch(_)) && matches!(fr, Status::Mismatch(_)),
                "a difference of one reading alone\n{ctx}"
            ),
            s => {
                // (Not sure, where the readings disagree; where neither proves it, what
                // either says.)
                if ok(h) != ok(fr) {
                    let why = s.detail();
                    assert!(
                        NOT_SURE.iter().all(|w| why.contains(w)),
                        "does not say what to tell cverif\n{ctx}"
                    );
                }
            }
        }
        // (And a proof under both readings is a proof.)
        if *h == Status::Proved && *fr == Status::Proved {
            assert!(
                f.status == Status::Proved,
                "proved under both readings, and not proved\n{ctx}"
            );
        }
    }
}

/// A build that does not say whether it is hosted (no options recorded, none given) is not
/// taken for a hosted one: a function whose result depends on it is verified as a hosted
/// program's and as a freestanding one's, and is proved only if it is proved both ways
/// (#242).  A hosted compiler's code for these functions is right only in a hosted program
/// (the copy onto itself is not the forward copy the program's `memcpy` makes; no call is
/// made for the length of a literal): `INCONCLUSIVE`, with the options that decide.  A
/// freestanding build calls the program's functions and is proved without being told.
#[test]
fn a_build_that_does_not_say_is_verified_under_both_readings() {
    let dir = Dir::of("unsaid");
    let own = dir.write("own.c", &format!("{PROTOTYPES}{UNSAID_OWN}"));
    let user = dir.write("use.c", &format!("{PROTOTYPES}{UNSAID_USE}"));
    let (mut ran, mut unsure) = (0, 0);
    for b in builds(&[GCC, CLANG]) {
        let Some((obj, _)) = link(b, "unsaid", &[&user, &own]) else {
            continue;
        };
        let Some([unsaid, hosted, freestanding]) = three_readings(&obj, &[&user, &own]) else {
            continue;
        };
        ran += usize::from(b.hosted);
        let ctx = b.tag();
        held_under_both(&unsaid, &hosted, &freestanding, &ctx);
        // (Of `shift` nothing more is asked: a copy onto itself has no defined behaviour in
        // a hosted program, C11 7.24.2.1p2, and what the code does there is the compiler's
        // choice.)
        if b.hosted {
            // Told that it is hosted, which it is, the code is the source's.
            for f in ["three", "empty"] {
                proved(&hosted, f, &format!("{ctx}, told that it is hosted"));
            }
            unsure += (unsaid.funcs.iter())
                .filter(|f| NOT_SURE.iter().all(|w| f.status.detail().contains(w)))
                .count();
        } else {
            // (The calls are in the code, and the definitions are the library's functions:
            // the same under both readings.)
            for f in ["three", "empty"] {
                proved(&unsaid, f, &format!("{ctx}, told nothing"));
            }
        }
    }
    // (With no compiler installed nothing was built, and there is nothing to say.)
    assert!(
        ran == 0 || unsure > 0,
        "no hosted build's function depends on the program being hosted"
    );
    // The same of calls of the library's functions where the program defines none of them:
    // a hosted compiler computes the length of a literal and the comparison of two, and no
    // call is left in the code to say that it did.
    let calls = dir.write(
        "ordinary.c",
        &format!("{PROTOTYPES}{}", COMPUTED.replace("__builtin_", "")),
    );
    for b in builds(&[GCC, CLANG]) {
        if !b.hosted {
            continue;
        }
        let Some(obj) = compile(b, &calls) else {
            continue;
        };
        let Some([unsaid, hosted, freestanding]) = three_readings(&obj, &[&calls]) else {
            continue;
        };
        let ctx = format!("{}, ordinary calls", b.tag());
        held_under_both(&unsaid, &hosted, &freestanding, &ctx);
        for f in ["len3", "lit_cmp", "lit_mem"] {
            proved(&hosted, f, &format!("{ctx}, told that it is hosted"));
            not_proved(&unsaid, f, &ctx);
            let why = status(&unsaid, f).detail();
            assert!(NOT_SURE.iter().all(|w| why.contains(w)), "{ctx}: {f}: {why}");
        }
    }
    // And the other way round: a freestanding build that calls its own `memcmp`, one that
    // returns -5 and 7.  The call is the source's, whatever the function returns; read as a
    // hosted program's, the source's `memcmp` of one byte is the difference of the two
    // bytes.  What the hosted reading alone finds is not reported as a difference.
    let own = dir.write(
        "own_cmp.c",
        &format!(
            "{PROTOTYPES}
int memcmp(const void *a, const void *b, size_t n)
{{
    const unsigned char *x = a, *y = b;
    for (size_t i = 0; i != n; i++)
        if (x[i] != y[i])
            return x[i] < y[i] ? -5 : 7;
    return 0;
}}
int cmp1(const char *a, const char *b) {{ return memcmp(a, b, 1); }}
"
        ),
    );
    for b in builds(&[GCC, CLANG]) {
        if b.hosted {
            continue;
        }
        let Some(obj) = compile(b, &own) else {
            continue;
        };
        let Some([unsaid, hosted, freestanding]) = three_readings(&obj, &[&own]) else {
            continue;
        };
        let ctx = format!("{}, its own memcmp", b.tag());
        held_under_both(&unsaid, &hosted, &freestanding, &ctx);
        proved(&freestanding, "cmp1", &format!("{ctx}, told that it is freestanding"));
        no_mismatch(&unsaid, "cmp1", &ctx);
    }
}

/// Code that does something else is not proved by being read both ways: never where one
/// reading finds the difference, and a difference both find is reported as one.
#[test]
fn another_function_is_proved_under_neither_reading() {
    let dir = Dir::of("unsaid_wrong");
    let own = dir.write("own.c", &format!("{PROTOTYPES}{UNSAID_OWN}"));
    let user = dir.write("use.c", &format!("{PROTOTYPES}{UNSAID_USE}"));
    let wrong = dir.write("misuse.c", &format!("{PROTOTYPES}{UNSAID_MISUSE}"));
    for b in builds(&[GCC, CLANG]) {
        let Some((obj, _)) = link(b, "unsaid_wrong", &[&wrong, &own]) else {
            continue;
        };
        let Some([unsaid, hosted, freestanding]) = three_readings(&obj, &[&user, &own]) else {
            continue;
        };
        let ctx = b.tag();
        held_under_both(&unsaid, &hosted, &freestanding, &ctx);
        for f in ["shift", "three", "empty", "twice"] {
            not_proved(&unsaid, f, &ctx);
            not_proved(&freestanding, f, &format!("{ctx}, told that it is freestanding"));
            // (A copy onto itself has no defined behaviour in a hosted program, C11
            // 7.24.2.1p2: nothing is claimed of `shift` there, whatever the code does.)
            if f != "shift" {
                not_proved(&hosted, f, &format!("{ctx}, told that it is hosted"));
            }
        }
    }
}
