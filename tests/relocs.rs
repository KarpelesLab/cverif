//! A relocatable object does not say where its sections will be: cverif places them, and a
//! value of the object stands for an address only if a relocation computes it (or if it is
//! relative to the program counter within one section).  A constant that happens to equal
//! the address cverif gave a symbol is a constant, which the linker leaves as it is: an
//! object that has one where the source has the symbol's address is wrong once linked, and
//! must not be proved.  Each mutant here is built so that the constant does equal the
//! address in cverif's (first) placement, which the test checks before asking for a verdict.
//!
//! The tests skip themselves when the cross compiler is not installed.

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const GCC: &str = "arm-none-eabi-gcc";

fn have_gcc() -> bool {
    let ok = Command::new(GCC).arg("--version").output().is_ok();
    if !ok {
        eprintln!("skipping: {GCC} not installed");
    }
    ok
}

fn scratch(ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("relocs");
    std::fs::create_dir_all(&dir).unwrap();
    let n = SERIAL.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("{}-{n}.{ext}", std::process::id()))
}

fn run(cmd: &mut Command) {
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// The object assembled from `asm`.
fn assemble(asm: &str) -> Image {
    let (src, obj) = (scratch("s"), scratch("o"));
    std::fs::write(&src, asm).unwrap();
    run(Command::new(GCC)
        .args(["-mthumb", "-mcpu=cortex-m3", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&obj));
    let image = Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF");
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&obj);
    image
}

/// The assembly GCC makes of `c`.
fn compile(c: &str, flags: &[&str]) -> String {
    let (src, asm) = (scratch("c"), scratch("s"));
    std::fs::write(&src, c).unwrap();
    run(Command::new(GCC)
        .args([
            "-mthumb",
            "-mcpu=cortex-m3",
            "-Os",
            "-ffunction-sections",
            "-fdata-sections",
            "-S",
        ])
        .args(flags)
        .arg(&src)
        .arg("-o")
        .arg(&asm));
    let text = std::fs::read_to_string(&asm).unwrap();
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&asm);
    text
}

fn options(asm: &[(&str, &str)]) -> Options {
    let mut o = Options::default();
    o.work_limit = 30_000;
    o.jobs = 2;
    o.asm_sources = asm.iter().map(|(n, t)| (n.to_string(), t.to_string())).collect();
    o
}

/// The verdicts on `image` against assembly source `asm`.
fn check_asm(image: &Image, asm: &str) -> Report {
    let empty = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/asm_src/empty.c");
    let prog = cverif::c::parse_files(&[empty], &cverif::c::Options::for_image(image)).expect("parse C");
    verify(&prog, image, &options(&[("src.s", asm)]))
}

/// The verdicts on `image` against C source `c`.
fn check_c(image: &Image, c: &str) -> Report {
    let src = scratch("c");
    std::fs::write(&src, c).unwrap();
    let prog =
        cverif::c::parse_files(std::slice::from_ref(&src), &cverif::c::Options::for_image(image)).expect("parse C");
    let _ = std::fs::remove_file(&src);
    verify(&prog, image, &options(&[]))
}

fn describe(r: &Report) -> String {
    let mut s: String = (r.funcs.iter())
        .map(|f| format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()))
        .collect();
    for d in &r.data_issues {
        s += &format!("  data: {d}\n");
    }
    s
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &(r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the report\n{}", describe(r)))
        .status
}

fn proved(r: &Report, names: &[&str]) {
    for n in names {
        assert!(
            matches!(status(r, n), Status::Proved),
            "{n} not proved\n{}",
            describe(r)
        );
    }
    assert!(r.data_issues.is_empty(), "{}", describe(r));
}

fn mismatch(r: &Report, name: &str, what: &str) {
    assert!(
        matches!(status(r, name), Status::Mismatch(_)),
        "{what}: {name} is not a MISMATCH\n{}",
        describe(r)
    );
}

fn addr_of(image: &Image, name: &str) -> u32 {
    (image.symbols.iter())
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no symbol {name}"))
        .addr
}

/// Whether some aligned word of the image holds `v`.
fn holds_word(image: &Image, v: u32) -> bool {
    (image.segments.iter()).any(|s| s.data.as_chunks::<4>().0.iter().any(|w| u32::from_le_bytes(*w) == v))
}

/// The halfwords of a Thumb `bl` at `from` to `to`, as `.inst.w` takes them.
fn bl(from: u32, to: u32) -> u32 {
    let v = to.wrapping_sub(from + 4);
    let s = v >> 24 & 1;
    let (i1, i2) = (v >> 23 & 1, v >> 22 & 1);
    let (j1, j2) = (!(i1 ^ s) & 1, !(i2 ^ s) & 1);
    let hw1 = 0xf000 | s << 10 | (v >> 12 & 0x3ff);
    let hw2 = 0xd000 | j1 << 13 | j2 << 11 | (v >> 1 & 0x7ff);
    hw1 << 16 | hw2
}

/// The address of the first `bl` in the code of function `f`.
fn first_bl(image: &Image, f: &str) -> u32 {
    let s = image.func(f).unwrap();
    let seg = image.segment_at(s.addr).unwrap();
    let mut a = s.addr;
    while a < s.addr + s.size {
        let o = (a - seg.addr) as usize;
        let hw1 = u16::from_le_bytes([seg.data[o], seg.data[o + 1]]);
        let hw2 = u16::from_le_bytes([seg.data[o + 2], seg.data[o + 3]]);
        if hw1 & 0xf800 == 0xf000 && hw2 & 0xd000 == 0xd000 {
            return a;
        }
        a += if hw1 >> 11 >= 0b11101 { 4 } else { 2 };
    }
    panic!("no bl in {f}")
}

const LIT: &str = "\
    .syntax unified
    .thumb
    .text
    .global get
    .type get, %function
    .thumb_func
get:
    ldr r0, =table
    ldr r0, [r0]
    bx lr
    .pool
    .section .rodata.other, \"a\"
    .global other
other:
    .word 7, 8
    .data
    .global table
table:
    .word 5
";

#[test]
fn a_literal_without_relocation_is_not_an_address() {
    if !have_gcc() {
        return;
    }
    let good = assemble(LIT);
    proved(&check_asm(&good, LIT), &["get"]);
    let table = addr_of(&good, "table");
    // The literal is the address of `table` where cverif placed it first, with no relocation.
    let bad = assemble(&LIT.replace("ldr r0, =table", &format!("ldr r0, ={table:#x}")));
    assert!(holds_word(&bad, table) && addr_of(&bad, "table") == table);
    mismatch(&check_asm(&bad, LIT), "get", "literal 0x... for =table");
    // Relocated against another symbol, of another section, whose address plus the addend
    // is the address of `table` where cverif placed them first.
    let k = table.wrapping_sub(addr_of(&good, "other")) as i32;
    let bad = assemble(&LIT.replace("ldr r0, =table", &format!("ldr r0, =other{k:+}")));
    assert!(holds_word(&bad, table));
    mismatch(&check_asm(&bad, LIT), "get", "=other+k for =table");
}

const MOV: &str = "\
    .syntax unified
    .thumb
    .text
    .global get
    .type get, %function
    .thumb_func
get:
    movw r0, #:lower16:table
    movt r0, #:upper16:table
    ldr r0, [r0]
    bx lr
    .data
    .global table
table:
    .word 5
";

#[test]
fn movw_and_movt_without_relocation_are_not_an_address() {
    if !have_gcc() {
        return;
    }
    let good = assemble(MOV);
    proved(&check_asm(&good, MOV), &["get"]);
    let table = addr_of(&good, "table");
    let (lo, hi) = (format!("#{:#x}", table & 0xffff), format!("#{:#x}", table >> 16));
    for (what, text) in [
        (
            "both halves",
            MOV.replace("#:lower16:table", &lo).replace("#:upper16:table", &hi),
        ),
        ("the low half", MOV.replace("#:lower16:table", &lo)),
        ("the high half", MOV.replace("#:upper16:table", &hi)),
    ] {
        let bad = assemble(&text);
        assert_eq!(addr_of(&bad, "table"), table);
        mismatch(&check_asm(&bad, MOV), "get", &format!("{what} without relocation"));
    }
}

const CALL: &str = "\
    .syntax unified
    .thumb
    .section .text.call, \"ax\", %progbits
    .global call
    .type call, %function
    .thumb_func
call:
    push {r3, lr}
    bl helper
    bl local
    adds r0, r0, #2
    pop {r3, pc}
    .thumb_func
local:
    adds r0, r0, #1
    bx lr
    .section .text.helper, \"ax\", %progbits
    .global helper
    .type helper, %function
    .thumb_func
helper:
    adds r0, r0, #3
    bx lr
";

#[test]
fn a_call_across_sections_without_relocation_is_not_a_call() {
    if !have_gcc() {
        return;
    }
    // (`bl local`, in the section of the call, needs no relocation: the assembler resolves it.)
    let good = assemble(CALL);
    proved(&check_asm(&good, CALL), &["call", "helper"]);
    let (at, helper) = (first_bl(&good, "call"), addr_of(&good, "helper"));
    let text = CALL.replacen("bl helper", &format!(".inst.w {:#x}", bl(at, helper)), 1);
    let bad = assemble(&text);
    assert_eq!((first_bl(&bad, "call"), addr_of(&bad, "helper")), (at, helper));
    let r = check_asm(&bad, CALL);
    assert!(!matches!(status(&r, "call"), Status::Proved), "{}", describe(&r));
    // A call to an undefined function, with the offset of the slot cverif gave it.
    let ext = CALL.replace("bl helper", "bl ext");
    let good = assemble(&ext);
    proved(&check_asm(&good, &ext), &["call"]);
    let (at, slot) = (
        first_bl(&good, "call"),
        *good.externals.iter().find(|e| e.1 == "ext").unwrap().0,
    );
    let bad = assemble(&ext.replacen("bl ext", &format!(".inst.w {:#x}", bl(at, slot)), 1));
    assert!(bad.externals.values().all(|n| n != "ext"));
    assert!(!matches!(status(&check_asm(&bad, &ext), "call"), Status::Proved));
}

const C: &str = "\
int table[4] = {1, 2, 3, 4};
int *ptr = &table[1];
int get(int i) { return table[i & 3]; }
__attribute__((noinline)) int helper(int x) { return x * 3 + 1; }
int call(int x) { return helper(x) + 2; }
";

#[test]
fn compiled_code_without_relocations_is_not_proved() {
    if !have_gcc() {
        return;
    }
    let asm = compile(C, &[]);
    let good = assemble(&asm);
    proved(&check_c(&good, C), &["get", "helper", "call"]);
    let table = addr_of(&good, "table");
    // The literal pool of `get`.
    assert!(asm.contains("\t.word\ttable\n"), "{asm}");
    let bad = assemble(&asm.replacen("\t.word\ttable\n", &format!("\t.word\t{table:#x}\n"), 1));
    assert!(holds_word(&bad, table));
    mismatch(&check_c(&bad, C), "get", "literal pool");
    // The initial value of `ptr`.
    assert!(asm.contains("\t.word\ttable+4\n"), "{asm}");
    let bad = assemble(&asm.replacen("\t.word\ttable+4\n", &format!("\t.word\t{:#x}\n", table + 4), 1));
    assert!(holds_word(&bad, table + 4));
    let r = check_c(&bad, C);
    assert!(r.data_issues.iter().any(|d| d.starts_with("ptr:")), "{}", describe(&r));
    // The call of `helper`, in a section of its own.
    let (at, helper) = (first_bl(&good, "call"), addr_of(&good, "helper"));
    assert!(asm.contains("\tbl\thelper\n"), "{asm}");
    let bad = assemble(&asm.replacen("\tbl\thelper\n", &format!("\t.inst.w\t{:#x}\n", bl(at, helper)), 1));
    assert_eq!(first_bl(&bad, "call"), at);
    let r = check_c(&bad, C);
    assert!(!matches!(status(&r, "call"), Status::Proved), "{}", describe(&r));
    // The address of `table` made with movw and movt (no literal pools).
    let asm = compile(C, &["-mslow-flash-data"]);
    let good = assemble(&asm);
    proved(&check_c(&good, C), &["get"]);
    let table = addr_of(&good, "table");
    assert!(asm.contains("#:lower16:table"), "{asm}");
    let bad = assemble(&asm.replacen("#:lower16:table", &format!("#{:#x}", table & 0xffff), 1));
    assert_eq!(addr_of(&bad, "table"), table);
    mismatch(&check_c(&bad, C), "get", "movw without relocation");
    let bad = assemble(
        &asm.replacen("#:lower16:table", &format!("#{:#x}", table & 0xffff), 1)
            .replacen("#:upper16:table", &format!("#{:#x}", table >> 16), 1),
    );
    mismatch(&check_c(&bad, C), "get", "movw and movt without relocation");
}

/// An object whose last allocated section is not one cverif loads as bytes (an unwinding
/// table `.ARM.exidx` as clang 18 puts it after the code, here a note) and that calls an
/// undefined function: the slot cverif gives the undefined symbol is past every section,
/// so that the second placement can move each on its own, and the code is proved.  (The slot
/// lay inside the section, and every function was INCONCLUSIVE, "its sections could not be
/// placed a second time".)
const AFTER: &str = "\
    .syntax unified
    .thumb
    .text
    .global get
    .type get, %function
    .thumb_func
get:
    push {r4, lr}
    adds r0, r0, #1
    bl ext
    adds r0, r0, #2
    pop {r4, pc}
    .section .note.tail, \"a\", %note
    .space 0x400
";

#[test]
fn undefined_symbols_lie_past_a_section_that_is_not_loaded() {
    if !have_gcc() {
        return;
    }
    let image = assemble(AFTER);
    assert!(image.externals.values().any(|n| n == "ext"), "no slot for ext");
    let c = "int ext(int); int get(int x) { return ext(x + 1) + 2; }";
    proved(&check_c(&image, c), &["get"]);
}
