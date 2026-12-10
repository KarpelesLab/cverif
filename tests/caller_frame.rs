//! Functions that run in a frame their caller set up (issue #142): no prologue, loads and
//! stores at and above the entry stack pointer.  Without a declaration such a store is one
//! into the caller's frame, a difference; with `--caller-frame NAME:N` (or the mark
//! `caller-frame=N` of a symbol table) the `N` bytes there are the function's own while it
//! runs, which its result names.  The declaration covers those bytes and no more, makes the
//! caller's leftovers there no value of the source's, and does not let a caller rest on it.
//!
//! The tests skip themselves when the cross compiler is not installed.

use cverif::image::Image;
use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const GCC: &str = "arm-none-eabi-gcc";

const SOURCE: &str = "
int g_seed;

int framed(int a, int b)
{
    int t[2];
    t[0] = a + g_seed;
    t[1] = b;
    return t[0] * t[1];
}

int owner(int a, int b)
{
    return framed(a, b) + 1;
}
";

/// `framed` as the issue shows it: no prologue, its locals at offsets 100 and 104 from its
/// entry stack pointer, in the frame of its caller.
const FRAMED: &str = "
    ldr r3, =g_seed
    ldr r3, [r3]
    add r0, r0, r3
    str r0, [sp, #100]
    str r1, [sp, #104]
    ldr r0, [sp, #100]
    ldr r1, [sp, #104]
    mul r0, r0, r1
    bx lr
    .ltorg
";

/// `owner` sets up the frame `framed` runs in (112 bytes, the 8 above them its saved
/// registers) and calls it.
const OWNER: &str = "
    push {r4, lr}
    sub sp, sp, #112
    bl framed
    adds r0, r0, #1
    add sp, sp, #112
    pop {r4, pc}
";

fn have(cc: &str) -> bool {
    Command::new(cc)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("caller_frame");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A path of its own for each use (tests run at the same time).
fn fresh(stem: &str, ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    dir().join(format!(
        "{stem}-{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

fn source() -> PathBuf {
    let p = fresh("src", "c");
    std::fs::write(&p, SOURCE).unwrap();
    p
}

/// An object with `framed` and `owner` built from these bodies.
fn assemble(framed: &str, owner: &str) -> PathBuf {
    let mut text = String::from(" .syntax unified\n .thumb\n .text\n");
    for (name, body) in [("framed", framed), ("owner", owner)] {
        text.push_str(&format!(
            " .global {name}\n .type {name}, %function\n .p2align 2\n .thumb_func\n{name}:\n{body}\n .size {name}, . - {name}\n"
        ));
    }
    text.push_str(" .bss\n .global g_seed\n .p2align 2\n g_seed: .space 4\n .size g_seed, 4\n .type g_seed, %object\n");
    let (src, obj) = (fresh("asm", "S"), fresh("obj", "o"));
    std::fs::write(&src, text).unwrap();
    let out = Command::new(GCC)
        .args(["-mthumb", "-mcpu=cortex-m3", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "assembler failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    obj
}

fn check(obj: &Path, frames: &[(&str, u32)]) -> Report {
    let image = Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF");
    let src = source();
    let frames: Vec<(String, u32)> = frames.iter().map(|(n, s)| (n.to_string(), *s)).collect();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).expect("parse C");
            let mut opts = Options::default();
            opts.jobs = 1;
            opts.work_limit = 30_000;
            opts.caller_frames = frames;
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} was not verified"))
}

fn describe(r: &Report) -> String {
    let mut s = String::new();
    for f in &r.funcs {
        s.push_str(&format!(
            "  {} {}: {} (assumes: {:?})\n",
            f.status.label(),
            f.name,
            f.status.detail(),
            f.assumes
        ));
    }
    s
}

const ASSUMPTION: &str = "caller frame of 724 bytes for framed";

#[test]
fn undeclared_frame_is_a_store_into_the_callers() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let r = check(&assemble(FRAMED, OWNER), &[]);
    let f = func(&r, "framed");
    assert!(
        matches!(&f.status, Status::Mismatch(_)) && f.status.detail().contains("outside its own frame"),
        "{}",
        describe(&r)
    );
    // (`owner` gives it the room: followed there, its stores are into `owner`'s frame.)
    assert_eq!(func(&r, "owner").status, Status::Proved, "{}", describe(&r));
}

#[test]
fn declared_frame_proves_and_is_named() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let r = check(&assemble(FRAMED, OWNER), &[("framed", 0x2d4)]);
    let f = func(&r, "framed");
    assert_eq!(f.status, Status::Proved, "{}", describe(&r));
    assert!(f.assumes.iter().any(|a| a == ASSUMPTION), "{}", describe(&r));
    // The caller does not rest on the declaration: it follows the code, in its own frame.
    let o = func(&r, "owner");
    assert_eq!(o.status, Status::Proved, "{}", describe(&r));
    assert!(
        !o.assumes.iter().any(|a| a.contains("caller frame")),
        "{}",
        describe(&r)
    );
}

#[test]
fn store_beyond_declared_frame_is_still_a_mismatch() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    // 104 bytes declared: the store at 104 is one past them.
    let r = check(&assemble(FRAMED, OWNER), &[("framed", 104)]);
    let f = func(&r, "framed");
    assert!(
        matches!(&f.status, Status::Mismatch(_)) && f.status.detail().contains("offset 104"),
        "{}",
        describe(&r)
    );
    // A store far above, through an address computed at run time.
    let far = FRAMED.replace(
        "str r1, [sp, #104]",
        "add r2, sp, #1020\n str r1, [r2, #4]\n str r1, [sp, #104]",
    );
    let r = check(&assemble(&far, OWNER), &[("framed", 0x2d4)]);
    assert!(
        matches!(&func(&r, "framed").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

#[test]
fn wrong_body_in_declared_frame_is_a_mismatch() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    for (what, from, to) in [
        // Another computation.
        ("adds", "mul r0, r0, r1", "add r0, r0, r1"),
        // A slot of the caller's that the function never wrote: whatever the caller left
        // there, not the source's value.
        ("stale slot", "ldr r1, [sp, #104]", "ldr r1, [sp, #108]"),
        // The value of a slot overwritten before it is read back.
        (
            "overwritten",
            "ldr r0, [sp, #100]",
            "str r1, [sp, #100]\n ldr r0, [sp, #100]",
        ),
    ] {
        let body = FRAMED.replace(from, to);
        let r = check(&assemble(&body, OWNER), &[("framed", 0x2d4)]);
        assert!(
            matches!(&func(&r, "framed").status, Status::Mismatch(_)),
            "{what}: {}",
            describe(&r)
        );
    }
}

#[test]
fn caller_without_room_is_a_mismatch() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    // `owner` sets up 8 bytes only: the stores `framed` makes for it land in the frame of
    // `owner`'s own caller, which the declaration made for `framed` does not change.
    let small = OWNER.replace("#112", "#8");
    let r = check(&assemble(FRAMED, &small), &[("framed", 0x2d4)]);
    assert_eq!(func(&r, "framed").status, Status::Proved, "{}", describe(&r));
    assert!(
        matches!(&func(&r, "owner").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

fn run_cverif(args: &[&std::ffi::OsStr]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_cverif")).args(args).output().unwrap();
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

/// The mark of a symbol table and the command line's flag, through the tool.
#[test]
fn mark_and_flag() {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let obj = assemble(FRAMED, OWNER);
    let src = source();
    let line = |r: &str, name: &str| -> String {
        r.lines()
            .find(|l| l.split_whitespace().nth(1) == Some(name))
            .unwrap_or_else(|| panic!("no line for {name} in:\n{r}"))
            .to_string()
    };
    let go = |extra: &[&std::ffi::OsStr]| {
        let mut v: Vec<&std::ffi::OsStr> = vec!["--work-limit".as_ref(), "30000".as_ref(), "-j".as_ref(), "1".as_ref()];
        v.extend_from_slice(extra);
        v.push(obj.as_os_str());
        v.push(src.as_os_str());
        run_cverif(&v)
    };
    let (_, out) = go(&[]);
    assert!(line(&out, "framed").starts_with("MISMATCH"), "{out}");
    let (code, out) = go(&["--caller-frame".as_ref(), "framed:0x2d4".as_ref()]);
    assert!(line(&out, "framed").starts_with("PROVED"), "{out}");
    assert!(out.contains(ASSUMPTION), "{out}");
    assert_eq!(code, 0, "{out}");
    let table = fresh("table", "sym");
    std::fs::write(&table, "00000000 T framed caller-frame=0x2d4\n").unwrap();
    let (_, out) = go(&["--symbols".as_ref(), table.as_os_str()]);
    assert!(line(&out, "framed").starts_with("PROVED"), "{out}");
    assert!(out.contains(ASSUMPTION), "{out}");
    // What is refused.
    for (bad, why) in [
        ("00000000 T framed caller-frame=zz\n", "is not a size"),
        ("00000000 T framed caller-frame=0\n", "a caller frame is from 1"),
        ("00000000 T framed caller_frame=4\n", "unknown mark"),
        ("00000000 D g_seed caller-frame=4\n", "marks a function"),
    ] {
        std::fs::write(&table, bad).unwrap();
        let (code, out) = go(&["--symbols".as_ref(), table.as_os_str()]);
        assert_eq!(code, 2, "{bad}{out}");
        assert!(out.contains(why), "{bad}: {out}");
    }
    for (bad, why) in [
        ("framed", "give the frame's size"),
        ("framed:0x20000", "a caller frame is from 1"),
        ("nothing:16", "the source defines no function nothing"),
    ] {
        let (code, out) = go(&["--caller-frame".as_ref(), bad.as_ref()]);
        assert_eq!(code, 2, "{bad}: {out}");
        assert!(out.contains(why), "{bad}: {out}");
    }
}
