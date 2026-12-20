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
//! The tests skip themselves when a cross compiler is not installed.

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
