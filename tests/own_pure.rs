//! Calls of a function of the program whose source changes nothing, made again with the same
//! arguments over the same memory (MicroPython's `mp_obj_str_format_helper`: GCC calls
//! `arg_looks_integer` twice where the source calls it three times, the third through
//! `arg_looks_numeric`).
//!
//! The callee's source (`results::writes_nothing`: no store but to its own locals, no volatile
//! access, no call but of such functions) makes its result a function of its arguments and of
//! the memory it reads, so the source's second call with the same arguments over unchanged
//! memory is read as the first's value, and a binary that calls again is given that value too.
//! Proved: `fmt` built with GCC's view of the callee (one call for three) and without it
//! (`-fno-ipa-pure-const -fno-ipa-modref`: three calls), the controls `fmt2` (a callee that
//! counts its calls: called twice), `fmt3` (a store between the calls: called twice) and
//! `fmt4` (other arguments).  Mutants that are not proved: one call where the callee counts
//! its calls, one call across the store, and the first call's value for another argument.
//!
//! Tests needing a cross compiler skip themselves when it is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{Options, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const PURE_C: &str = r#"struct obj {
    const void *type;
    int v;
    const struct obj *parent;
};
extern const int int_type;
extern void emit(int what, int how);
extern int counter;

__attribute__((noinline)) static int looks_int(const struct obj *o)
{
    int depth = 0;
    while (o != 0 && o->type != &int_type) {
        o = o->parent;
        depth += o->v;
    }
    return depth;
}

static int looks_num(const struct obj *o)
{
    return looks_int(o);
}

int fmt(const struct obj *o, int flags)
{
    int align = looks_int(o) ? '>' : '<';
    if (flags & 4) {
        align = '=';
    }
    if (looks_int(o) > 2) {
        emit(1, align);
        return 1;
    }
    if (looks_num(o) == 1) {
        emit(2, align);
        return 2;
    }
    emit(3, align);
    return 3;
}

__attribute__((noinline)) static int bump_int(const struct obj *o)
{
    counter++;
    return ((unsigned)o & 1) != 0 || o->type == &int_type;
}

int fmt2(const struct obj *o, int flags)
{
    int align = bump_int(o) ? '>' : '<';
    if (flags & 4) {
        align = '=';
    }
    if (bump_int(o)) {
        emit(1, align);
        return 1;
    }
    emit(3, align);
    return 3;
}

int fmt3(struct obj *o, int flags)
{
    int align = looks_int(o) ? '>' : '<';
    o->v = flags;
    if (looks_int(o)) {
        emit(1, align);
        return 1;
    }
    emit(3, align);
    return 3;
}

int fmt4(const struct obj *o, const struct obj *p)
{
    int a = looks_int(o);
    if (looks_int(p)) {
        emit(1, a);
        return 1;
    }
    emit(3, a);
    return 3;
}
"#;

/// `PURE_C` as gcc 16 -Os makes it for a Cortex-M4: `fmt` calls `looks_int` once.
const PURE_S: &str = "\t.cpu cortex-m4
\t.text
\t.align\t1
\t.syntax unified
\t.thumb
\t.thumb_func
\t.type\tlooks_int, %function
looks_int:
\tmov\tr3, r0
\tcbnz\tr0, .L5
\tbx\tlr
.L4:
\tldr\tr3, [r3, #8]
\tldr\tr1, [r3, #4]
\tadd\tr0, r0, r1
.L2:
\tldr\tr1, [r3]
\tcmp\tr1, r2
\tbne\t.L4
\tbx\tlr
.L5:
\tldr\tr2, .L6
\tmovs\tr0, #0
\tb\t.L2
.L7:
\t.align\t2
.L6:
\t.word\tint_type
\t.size\tlooks_int, .-looks_int
\t.align\t1
\t.syntax unified
\t.thumb
\t.thumb_func
\t.type\tbump_int, %function
bump_int:
\tldr\tr2, .L11
\tldr\tr3, [r2]
\tadds\tr3, r3, #1
\tstr\tr3, [r2]
\tlsls\tr2, r0, #31
\tbmi\t.L10
\tldr\tr0, [r0]
\tldr\tr3, .L11+4
\tsubs\tr3, r0, r3
\trsbs\tr0, r3, #0
\tadcs\tr0, r0, r3
\tbx\tlr
.L10:
\tmovs\tr0, #1
\tbx\tlr
.L12:
\t.align\t2
.L11:
\t.word\tcounter
\t.word\tint_type
\t.size\tbump_int, .-bump_int
\t.align\t1
\t.global\tfmt
\t.syntax unified
\t.thumb
\t.thumb_func
\t.type\tfmt, %function
fmt:
\tpush\t{r4, lr}
\tmov\tr4, r1
\tbl\tlooks_int
\tcmp\tr0, #0
\tite\teq
\tmoveq\tr1, #60
\tmovne\tr1, #62
\ttst\tr4, #4
\tit\tne
\tmovne\tr1, #61
\tcmp\tr0, #2
\tble\t.L16
\tmovs\tr0, #1
\tbl\temit
\tmovs\tr0, #1
.L13:
\tpop\t{r4, pc}
.L16:
\tcmp\tr0, #1
\tbne\t.L18
\tmovs\tr0, #2
\tbl\temit
\tmovs\tr0, #2
\tb\t.L13
.L18:
\tmovs\tr0, #3
\tbl\temit
\tmovs\tr0, #3
\tb\t.L13
\t.size\tfmt, .-fmt
\t.align\t1
\t.global\tfmt2
\t.syntax unified
\t.thumb
\t.thumb_func
\t.type\tfmt2, %function
fmt2:
\tpush\t{r3, r4, r5, lr}
\tmov\tr4, r0
\tbl\tbump_int
\tmov\tr5, r1
\tcmp\tr0, #0
\tite\teq
\tmoveq\tr1, #60
\tmovne\tr1, #62
\tmov\tr0, r4
\ttst\tr5, #4
\tit\tne
\tmovne\tr1, #61
\tbl\tbump_int
\tmov\tr4, r0
\tcbz\tr0, .L24
\tmovs\tr0, #1
\tbl\temit
.L21:
\tmov\tr0, r4
\tpop\t{r3, r4, r5, pc}
.L24:
\tmovs\tr0, #3
\tbl\temit
\tmovs\tr4, #3
\tb\t.L21
\t.size\tfmt2, .-fmt2
\t.align\t1
\t.global\tfmt3
\t.syntax unified
\t.thumb
\t.thumb_func
\t.type\tfmt3, %function
fmt3:
\tpush\t{r4, r5, r6, lr}
\tmov\tr6, r1
\tmov\tr5, r0
\tbl\tlooks_int
\tstr\tr6, [r5, #4]
\tcmp\tr0, #0
\tmov\tr0, r5
\tite\teq
\tmoveq\tr4, #60
\tmovne\tr4, #62
\tbl\tlooks_int
\tmov\tr1, r4
\tcbz\tr0, .L30
\tmovs\tr0, #1
\tbl\temit
\tmovs\tr0, #1
.L28:
\tpop\t{r4, r5, r6, pc}
.L30:
\tmovs\tr0, #3
\tbl\temit
\tmovs\tr0, #3
\tb\t.L28
\t.size\tfmt3, .-fmt3
\t.align\t1
\t.global\tfmt4
\t.syntax unified
\t.thumb
\t.thumb_func
\t.type\tfmt4, %function
fmt4:
\tpush\t{r3, r4, r5, lr}
\tmov\tr5, r1
\tbl\tlooks_int
\tmov\tr4, r0
\tmov\tr0, r5
\tbl\tlooks_int
\tmov\tr1, r4
\tcbz\tr0, .L34
\tmovs\tr0, #1
\tbl\temit
\tmovs\tr0, #1
.L33:
\tpop\t{r3, r4, r5, pc}
.L34:
\tmovs\tr0, #3
\tbl\temit
\tmovs\tr0, #3
\tb\t.L33
\t.size\tfmt4, .-fmt4
";

/// `fmt` as gcc 16 -Os makes it without its view of `looks_int` (`-fno-ipa-pure-const
/// -fno-ipa-modref`): three calls, as the source makes them.
const FMT_THREE_CALLS: &str = "fmt:
\tpush\t{r4, r5, r6, lr}
\tmov\tr6, r1
\tmov\tr5, r0
\tbl\tlooks_int
\tcmp\tr0, #0
\tite\teq
\tmoveq\tr4, #60
\tmovne\tr4, #62
\tmov\tr0, r5
\ttst\tr6, #4
\tit\tne
\tmovne\tr4, #61
\tbl\tlooks_int
\tcmp\tr0, #2
\tble\t.L16
\tmovs\tr0, #1
\tmov\tr1, r4
\tbl\temit
\tmovs\tr0, #1
.L13:
\tpop\t{r4, r5, r6, pc}
.L16:
\tmov\tr0, r5
\tbl\tlooks_int
\tcmp\tr0, #1
\tmov\tr1, r4
\tbne\t.L18
\tmovs\tr0, #2
\tbl\temit
\tmovs\tr0, #2
\tb\t.L13
.L18:
\tmovs\tr0, #3
\tbl\temit
\tmovs\tr0, #3
\tb\t.L13
\t.size\tfmt, .-fmt
";

/// A mutant: what it changes, the function changed, the replacements made in turn.
type Mutant = (&'static str, &'static str, &'static [(&'static str, &'static str)]);

/// Changes to `PURE_S` that make it differ from the source.
const PURE_MUTANTS: &[Mutant] = &[
    (
        "one call of a callee that counts its calls",
        "fmt2",
        &[(
            "\tmov\tr0, r4\n\ttst\tr5, #4\n\tit\tne\n\tmovne\tr1, #61\n\tbl\tbump_int\n",
            "\ttst\tr5, #4\n\tit\tne\n\tmovne\tr1, #61\n",
        )],
    ),
    (
        "one call across a store",
        "fmt3",
        &[(
            "\tcmp\tr0, #0\n\tmov\tr0, r5\n\tite\teq\n\tmoveq\tr4, #60\n\tmovne\tr4, #62\n\tbl\tlooks_int\n",
            "\tcmp\tr0, #0\n\tite\teq\n\tmoveq\tr4, #60\n\tmovne\tr4, #62\n",
        )],
    ),
    (
        "the first call's value for another argument",
        "fmt4",
        &[(
            "\tmov\tr4, r0\n\tmov\tr0, r5\n\tbl\tlooks_int\n\tmov\tr1, r4\n",
            "\tmov\tr4, r0\n\tmov\tr1, r4\n",
        )],
    ),
];

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("own_pure");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Assemble `asm` with its source `c`; `None` when the toolchain is missing.
fn build(tag: &str, c: &str, asm: &str) -> Option<(PathBuf, PathBuf)> {
    let tag = format!("{tag}-{}", std::process::id());
    let src = dir().join(format!("{tag}.c"));
    let s = dir().join(format!("{tag}.s"));
    let obj = s.with_extension("o");
    std::fs::write(&src, c).unwrap();
    std::fs::write(&s, asm).unwrap();
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m4", "-mthumb", "-c", "-o"])
            .arg(&obj)
            .arg(&s),
        "arm-none-eabi-gcc",
    )?;
    Some((src, obj))
}

/// The verdict on each function of `obj` against `src`.
fn check(obj: &Path, src: &Path) -> Vec<(String, Status)> {
    let image = cverif::inputs::load(&minilib::read(obj), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts).expect("parse C");
    let mut opts = Options::default();
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    opts.jobs = 1;
    let mut r = verify(&prog, &image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r.funcs.into_iter().map(|f| (f.name, f.status)).collect()
}

fn status<'a>(r: &'a [(String, Status)], name: &str) -> &'a Status {
    &r.iter().find(|f| f.0 == name).expect("verified").1
}

/// GCC 16 -O2 keeps all three calls on the path x == y (#305). The source
/// reuses the pre-loop call in the first pass, then swaps x and y. The second
/// pass must see that same value, even though the register now holds y.
#[test]
fn a_repeated_call_after_swapping_equal_arguments() {
    let source = r#"
        struct item { unsigned flags, active; };
        typedef const struct item * const *key;
        __attribute__((noipa)) const struct item *lookup(key x) { return *x; }
        int same(key x, key y) {
            if (x == y && !(lookup(x)->flags & 4)) return 1;
            for (unsigned i = 0; i < 2; ++i) {
                const struct item *a = lookup(x);
                if (a->active) return 0;
                key t = x; x = y; y = t;
            }
            return x == y;
        }
    "#;
    let mut code: [u16; 34] = [
        0x6800, 0x4770, 0x4288, 0xb570, 0x4604, 0x460d, 0xd011, 0x2602, 0x4620, 0xf7ff, 0xfff5, 0x6843, 0x4622, 0xb98b,
        0x2e01, 0xd104, 0x1b60, 0xfab0, 0xf080, 0x0940, 0xbd70, 0x462c, 0x2601, 0x4615, 0xe7ee, 0xf7ff, 0xffe5, 0x6803,
        0x075b, 0xd4e8, 0x2001, 0xbd70, 0x2000, 0xbd70,
    ];
    let run = |code: &[u16], only: bool| {
        let bytes: Vec<_> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut image = cverif::image::Image::from_raw(&bytes, 0x10000, "10000 4 T lookup\n10004 40 T same\n").unwrap();
        image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
        let copts = cverif::c::Options::for_image(&image);
        let prog = cverif::c::parse_text("same.c", source, &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 1;
        opts.work_limit = 10_000;
        if only {
            opts.only.push("same".into());
        }
        let r = verify(&prog, &image, &opts);
        r.funcs.into_iter().find(|f| f.name == "same").unwrap()
    };
    for only in [true, false] {
        let f = run(&code, only);
        assert_eq!(f.status, Status::Proved);
        // The caller must verify modularly, without retrying by inlining lookup.
        assert!(f.modulo.iter().any(|m| m.0 == "lookup"), "{:?}", f.modulo);
        assert_eq!(f.unconditional, !only);
    }
    // Shift by six instead of five after clz: return zero even on the path
    // where the arguments are equal and both passes reached the end.
    code[19] = 0x0980;
    assert!(matches!(run(&code, false).status, Status::Mismatch(_)));
}

/// Ten divisions by ten exhaust a word, but nine can leave a nonzero
/// quotient. Keep the real out-of-bounds path and the call checks (#227).
#[test]
fn repeated_quotients_across_units_bound_the_loop() {
    let root = dir().join(format!("quotient-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let src = [root.join("divide.c"), root.join("median.c")];
    let elf = root.join("demo.elf");
    let caller = r#"
        unsigned divide(unsigned x, unsigned d);
        unsigned median(unsigned x) {
            unsigned values[10], n = 0;
            do {
                values[n++] = x;
                x = divide(x, 10);
            } while (x);
            return values[n / 2];
        }
    "#;
    std::fs::write(&src[0], "unsigned divide(unsigned x, unsigned d) { return x / d; }").unwrap();
    std::fs::write(&src[1], caller).unwrap();
    if toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args([
                "-mcpu=cortex-m4",
                "-mthumb",
                "-g",
                "-Os",
                "-ffreestanding",
                "-nostdlib",
                "-Wl,-e,median",
            ])
            .args(&src)
            .arg("-o")
            .arg(&elf),
        "arm-none-eabi-gcc",
    )
    .is_none()
    {
        return;
    }
    let image = cverif::image::Image::from_elf(&std::fs::read(elf).unwrap()).unwrap();
    let check = |text: &str| {
        std::fs::write(&src[1], text).unwrap();
        let prog = cverif::c::parse_files(&src, &cverif::c::Options::for_image(&image)).unwrap();
        let r = verify(&prog, &image, &Options::default());
        r.funcs.into_iter().find(|f| f.name == "median").unwrap()
    };
    for (len, undefined) in [(10, 0), (9, 1)] {
        let f = check(&caller.replace("[10]", &format!("[{len}]")));
        assert!(matches!(f.status, Status::Proved), "{f:?}");
        assert_eq!((f.paths, f.undefined_paths), (len, undefined));
        assert!(
            f.modulo
                .iter()
                .any(|(name, status)| name == "divide" && status == "PROVED")
        );
    }
    let changed = check(&caller.replace("divide(x, 10)", "divide(x, 11)"));
    assert!(matches!(changed.status, Status::Mismatch(_)), "{changed:?}");
    std::fs::write(&src[0], "unsigned divide(unsigned x, unsigned d) { return x / d + 1; }").unwrap();
    let wrong_callee = check(caller);
    assert!(!wrong_callee.unconditional);
    assert!(
        wrong_callee
            .modulo
            .iter()
            .any(|(name, status)| name == "divide" && status == "MISMATCH")
    );
}

#[test]
fn a_pure_call_made_once_or_three_times_is_proved() {
    let fmt = PURE_S.find("fmt:\n").expect("fmt");
    let end = PURE_S.find("\t.size\tfmt, .-fmt\n").expect("fmt's end") + "\t.size\tfmt, .-fmt\n".len();
    let three = format!("{}{}{}", &PURE_S[..fmt], FMT_THREE_CALLS, &PURE_S[end..]);
    for (tag, asm) in [("once", PURE_S.to_string()), ("three", three)] {
        let Some((src, obj)) = build(tag, PURE_C, &asm) else {
            return;
        };
        let r = check(&obj, &src);
        for f in ["looks_int", "fmt", "fmt2", "fmt3", "fmt4"] {
            let s = status(&r, f);
            assert!(matches!(s, Status::Proved), "{tag}: {f}: {} {}", s.label(), s.detail());
        }
    }
}

#[test]
fn pure_call_mutants_are_not_proved() {
    let mut bad = Vec::new();
    for (k, &(what, f, edits)) in PURE_MUTANTS.iter().enumerate() {
        let mut asm = PURE_S.to_string();
        for &(from, to) in edits {
            assert_eq!(asm.matches(from).count(), 1, "{what}: not once in the code");
            asm = asm.replacen(from, to, 1);
        }
        let Some((src, obj)) = build(&format!("m{k}"), PURE_C, &asm) else {
            return;
        };
        let r = check(&obj, &src);
        let s = status(&r, f);
        if matches!(s, Status::Proved) {
            bad.push(format!("{what}: {} {}", s.label(), s.detail()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

const GCC: &[&str] = &["arm-none-eabi-gcc", "-mcpu=cortex-m3", "-mthumb"];
const CLANG: &[&str] = &["clang", "--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb"];
const LEVELS: &[&str] = &["-O0", "-O1", "-Os", "-O2"];

/// The units `units` (name, text) compiled by `cc` at `level` and linked into one object,
/// which still refers to what none of them defines; with the sources as written to disk.
/// `built` replaces the text a unit is compiled from (the source the result is compared
/// with stays the one of `units`).  None when the toolchain is missing.
fn build_units(
    tag: &str,
    cc: &[&str],
    level: &str,
    units: &[(&str, &str)],
    built: &[(&str, &str)],
) -> Option<(Vec<PathBuf>, PathBuf)> {
    let root = dir().join(format!("{tag}-{}{level}-{}", cc[0], std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let (mut srcs, mut objs) = (Vec::new(), Vec::new());
    for &(name, text) in units {
        let src = root.join(name);
        std::fs::write(&src, text).unwrap();
        let from = match built.iter().find(|b| b.0 == name) {
            Some(&(_, other)) => {
                let p = root.join(format!("built-{name}"));
                std::fs::write(&p, other).unwrap();
                p
            }
            None => src.clone(),
        };
        let obj = src.with_extension("o");
        toolchain::run_or_skip(
            Command::new(cc[0])
                .args(&cc[1..])
                .args([level, "-w", "-c", "-o"])
                .arg(&obj)
                .arg(&from),
            cc[0],
        )?;
        srcs.push(src);
        objs.push(obj);
    }
    let out = root.join("all.o");
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-ld")
            .args(["--no-warn-mismatch", "-r", "-o"])
            .arg(&out)
            .args(&objs),
        "arm-none-eabi-ld",
    )?;
    Some((srcs, out))
}

/// The verdict on each function of the object `obj` (as it is: what it only refers to has
/// no code in the input) against the units `srcs`.
fn check_units(obj: &Path, srcs: &[PathBuf]) -> Vec<(String, Status)> {
    let image = cverif::image::Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF");
    let prog = cverif::c::parse_files(srcs, &cverif::c::Options::for_image(&image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 1;
    let r = verify(&prog, &image, &opts);
    r.funcs.into_iter().map(|f| (f.name, f.status)).collect()
}

/// A unit that calls a function `probe` it only declares: one the input has no code of.
const CALLS_UNKNOWN: &str = "extern int probe(const int *o);
int g(const int *a) { return probe(a); }
";

/// The same, calling it twice.
const CALLS_UNKNOWN_TWICE: &str = "extern int probe(const int *o);
int g(const int *a) { probe(a); return probe(a); }
";

/// Another unit, with a function of its own that is also named `probe`, and changes nothing.
const OWN_PROBE: &str = "__attribute__((noinline)) static int probe(const int *o)
{
    int depth = 0;
    while (*o != 0) {
        depth += *o;
        o++;
    }
    return depth;
}
int user(const int *o) { return probe(o) + 1; }
";

/// Which function a call is of is read from where the call goes, never from its name
/// (#242).  `g` calls a `probe` that is not in the input; another unit has a `static`
/// function of that name whose source changes nothing.  A binary that calls the unknown
/// `probe` twice where the source calls it once was PROVED: the callee was looked up by
/// name, the first function called `probe` with a body was the other unit's, and the second
/// call was taken for the value of the first.  It is a call of a function nothing is known
/// of, which the source does not make: a difference, in whichever order the units come.
#[test]
fn a_call_is_of_the_function_it_reaches_not_of_another_of_its_name() {
    for cc in [GCC, CLANG] {
        for level in LEVELS {
            for (tag, order) in [("unknown-first", [0, 1]), ("unknown-last", [1, 0])] {
                let all = [("calls.c", CALLS_UNKNOWN), ("own.c", OWN_PROBE)];
                let units = [all[order[0]], all[order[1]]];
                let ctx = format!("{} {level} {tag}", cc[0]);
                // As written: one call.
                let Some((srcs, obj)) = build_units(tag, cc, level, &units, &[]) else {
                    return;
                };
                let r = check_units(&obj, &srcs);
                for f in ["g", "probe", "user"] {
                    let s = status(&r, f);
                    assert!(matches!(s, Status::Proved), "{ctx}: {f}: {} {}", s.label(), s.detail());
                }
                // Built with a second call of the unknown function.
                let twice = [("calls.c", CALLS_UNKNOWN_TWICE)];
                let Some((srcs, obj)) = build_units(&format!("{tag}-twice"), cc, level, &units, &twice) else {
                    return;
                };
                let r = check_units(&obj, &srcs);
                let s = status(&r, "g");
                assert!(
                    matches!(s, Status::Mismatch(_)),
                    "{ctx}, called twice: g: {} {}",
                    s.label(),
                    s.detail()
                );
            }
        }
    }
}

/// A unit with a function `looks_int` of its own that counts its calls, which the compiler
/// has inline wherever it is called.
const COUNTING_LOOKS: &str = "extern int counter;
__attribute__((always_inline)) static inline int looks_int(const int *o)
{
    counter++;
    return *o > 2;
}
int other(const int *o) { return looks_int(o); }
";

/// Another unit, whose `looks_int` changes nothing and is called by another name, `looks`,
/// an alias of it.
const ALIASED_LOOKS: &str = "struct obj {
    const void *type;
    int v;
    const struct obj *parent;
};
extern const int int_type;
extern void emit(int what, int how);
__attribute__((noinline)) int looks_int(const struct obj *o)
{
    int depth = 0;
    while (o != 0 && o->type != &int_type) {
        o = o->parent;
        depth += o->v;
    }
    return depth;
}
int looks(const struct obj *o) __attribute__((alias(\"looks_int\")));

int fmt(const struct obj *o, int flags)
{
    int align = looks(o) ? '>' : '<';
    if (flags & 4) {
        align = '=';
    }
    if (looks(o) > 2) {
        emit(1, align);
        return 1;
    }
    emit(3, align);
    return 3;
}
";

/// `ALIASED_LOOKS` with a `looks_int` that counts its calls, called once by `fmt`.
const ALIASED_COUNTS: &str = "struct obj {
    const void *type;
    int v;
    const struct obj *parent;
};
extern const int int_type;
extern void emit(int what, int how);
extern int counter;
__attribute__((noinline)) int looks_int(const struct obj *o)
{
    counter++;
    return ((unsigned)o & 1) != 0 || o->type == &int_type;
}
int looks(const struct obj *o) __attribute__((alias(\"looks_int\")));

int fmt(const struct obj *o, int flags)
{
    int is = looks(o);
    int align = is ? '>' : '<';
    if (flags & 4) {
        align = '=';
    }
    if (is) {
        emit(1, align);
        return 1;
    }
    emit(3, align);
    return 3;
}
";

/// The same reached through an alias: `fmt` calls `looks`, another name of the unit's
/// `looks_int`, twice with the same argument, and the binary calls it twice (`-O0`) or once.
/// The function called changes nothing, so the second call is the value of the first on
/// both sides.  With another unit's `looks_int` first in the program (one that counts its
/// calls, and has no code of its own in the binary), the lookup by name took that one, and
/// `fmt` was explored through the callee's loop to a bound instead of being proved.
///
/// And where the function reached does count its calls, a binary that calls it twice for
/// the source's one call is found to differ, whatever the other unit's function is.
#[test]
fn an_alias_is_the_function_its_code_is_not_another_of_that_name() {
    let mut twice = 0;
    for cc in [GCC, CLANG] {
        for level in LEVELS {
            let ctx = format!("{} {level}", cc[0]);
            let units = [("count.c", COUNTING_LOOKS), ("fmt.c", ALIASED_LOOKS)];
            let Some((srcs, obj)) = build_units("alias", cc, level, &units, &[]) else {
                return;
            };
            let relocs = Command::new("arm-none-eabi-objdump")
                .arg("-r")
                .arg(&obj)
                .output()
                .unwrap();
            let calls = String::from_utf8_lossy(&relocs.stdout)
                .lines()
                .filter(|l| l.contains("R_ARM_THM_") && l.split_whitespace().last() == Some("looks"))
                .count();
            twice += usize::from(calls == 2);
            let r = check_units(&obj, &srcs);
            for f in ["other", "looks_int", "fmt"] {
                let s = status(&r, f);
                assert!(matches!(s, Status::Proved), "{ctx}: {f}: {} {}", s.label(), s.detail());
            }
            // A callee that counts its calls, called twice where the source calls it once.
            let units = [("count.c", COUNTING_LOOKS), ("fmt.c", ALIASED_COUNTS)];
            let built = [("fmt.c", ALIASED_COUNTS.replace("if (is) {", "if (looks(o)) {"))];
            let built = [(built[0].0, built[0].1.as_str())];
            let Some((srcs, obj)) = build_units("alias-counts", cc, level, &units, &built) else {
                return;
            };
            let r = check_units(&obj, &srcs);
            let s = status(&r, "fmt");
            assert!(
                !matches!(s, Status::Proved | Status::Bounded(_)),
                "{ctx}, a counting callee called twice: fmt: {} {}",
                s.label(),
                s.detail()
            );
        }
    }
    assert!(twice > 0, "no build calls the alias twice");
}
