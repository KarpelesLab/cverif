//! A polling loop in an inline helper, used at many places of one function (issue #183).
//!
//! `static inline void drain(void) { while (BUSY & 1u) {} }` called after every write: the
//! binary has one loop per call, and the source has one call stack with a loop per call.
//! The call stacks looked at, and the cut points an attempt may have, grow with the number
//! of loops: 23, 24, 40 and 100 calls are proved, as is the same code with the loop written
//! out by a macro (the same binary), and with the loop three calls deep.  Not proved: a
//! binary in which one of the calls differs (another value written, another bit polled, no
//! wait, the wait before the write).  Where the source has more call stacks with loops than
//! are looked at, the result says so.
//!
//! Needs `arm-none-eabi-gcc`; skipped without it.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

use cverif::image::Image;
use cverif::verify::{Options, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const GCC: &str = "arm-none-eabi-gcc";

fn have_gcc() -> bool {
    Command::new(GCC)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

const HEAD: &str = "#define FIFO (*(volatile unsigned *)0x40001000u)
#define BUSY (*(volatile unsigned *)0x40001004u)
#define AI static inline __attribute__((always_inline))
";

/// How the wait after a write is written.
#[derive(Clone, Copy, Debug)]
enum Form {
    /// A call of an inline function.
    Inline,
    /// The loop itself, from a macro.
    Macro,
    /// A call of an inline function that calls one that calls the one with the loop.
    Deep,
}

/// What the third call from the end does in a binary that differs from the source.
#[derive(Clone, Copy, Debug)]
enum Mutant {
    Value,
    Test,
    NoWait,
    Order,
}

const MUTANTS: [Mutant; 4] = [Mutant::Value, Mutant::Test, Mutant::NoWait, Mutant::Order];

/// `draw` with `n` writes, each followed by a wait.
fn source(n: usize, form: Form, mutant: Option<Mutant>) -> String {
    let mut s = HEAD.to_string();
    s += match form {
        Form::Inline => "AI void drain(void) { while (BUSY & 1u) {} }\n",
        Form::Macro => "#define drain() do { while (BUSY & 1u) {} } while (0)\n",
        Form::Deep => {
            "AI void poll(void) { while (BUSY & 1u) {} }\nAI void wait(void) { poll(); }\nAI void drain(void) { wait(); }\n"
        }
    };
    s += "void draw(void)\n{\n";
    for i in 0..n {
        s += &match mutant.filter(|_| i + 3 == n) {
            None => format!("    FIFO = {i}; drain();\n"),
            Some(Mutant::Value) => format!("    FIFO = {}; drain();\n", i + 1000),
            Some(Mutant::Test) => format!("    FIFO = {i}; while (BUSY & 2u) {{}}\n"),
            Some(Mutant::NoWait) => format!("    FIFO = {i};\n"),
            Some(Mutant::Order) => format!("    drain(); FIFO = {i};\n"),
        };
    }
    s + "}\n"
}

/// More calls with a loop the compiler unrolls than call stacks are looked at, before two
/// calls with a loop it keeps.
const CROWDED: &str = "AI void drain(void) { while (BUSY & 1u) {} }
AI void twice(unsigned v) { for (int i = 0; i < 2; i++) FIFO = v + i; }
#define T4(v) twice(v); twice(v + 1); twice(v + 2); twice(v + 3)
#define T16(v) T4(v); T4(v + 4); T4(v + 8); T4(v + 12)
void draw(unsigned v)
{
    T16(v); T16(v + 16);
    drain();
    FIFO = v;
    drain();
}
";

fn write(text: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops29");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join(format!(
        "{}-{}.c",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&src, text).unwrap();
    src
}

fn build(src: &Path) -> Image {
    let obj = src.with_extension("o");
    let out = cc_cache::output(
        Command::new(GCC)
            .args([
                "-mthumb",
                "-mcpu=cortex-m0",
                "-Os",
                "-ffreestanding",
                "-std=gnu11",
                "-c",
            ])
            .arg(src)
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    image
}

/// The verdict on `draw` of `image` against `src`.
fn check(image: &Image, src: &Path) -> Status {
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &cverif::c::Options::for_image(image)).expect("parse C");
    let mut opts = Options::default();
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 240_000;
    opts.jobs = 1;
    let r = verify(&prog, image, &opts);
    let f = r.funcs.iter().find(|f| f.name == "draw").expect("draw");
    f.status.clone()
}

#[test]
fn a_polling_loop_inlined_at_many_places_is_proved() {
    if !have_gcc() {
        return;
    }
    let mut bad = Vec::new();
    for (n, built) in [
        (23, Form::Inline),
        (24, Form::Inline),
        (40, Form::Inline),
        (100, Form::Inline),
        (40, Form::Deep),
    ] {
        let image = build(&write(&source(n, built, None)));
        // (the binary is the same whichever way the source is written)
        for form in [built, Form::Macro] {
            let s = check(&image, &write(&source(n, form, None)));
            if s != Status::Proved {
                bad.push(format!("{n} calls, {form:?}: {} {}", s.label(), s.detail()));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn polling_mutants_are_not_proved() {
    if !have_gcc() {
        return;
    }
    let mut bad = Vec::new();
    for n in [24, 40] {
        for mutant in MUTANTS {
            let image = build(&write(&source(n, Form::Inline, Some(mutant))));
            for form in [Form::Inline, Form::Macro, Form::Deep] {
                let s = check(&image, &write(&source(n, form, None)));
                if s == Status::Proved {
                    bad.push(format!("{n} calls, {mutant:?}, {form:?}: proved"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn a_function_with_more_call_stacks_than_looked_at_says_so() {
    if !have_gcc() {
        return;
    }
    let src = write(&format!("{HEAD}{CROWDED}"));
    let s = check(&build(&src), &src);
    assert!(
        matches!(&s, Status::Bounded(why) if why.contains("induction loop-limit: ") && why.contains("call stacks")),
        "{} {}",
        s.label(),
        s.detail()
    );
}
