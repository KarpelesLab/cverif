//! Routines written in assembly are compared with their source instruction by instruction
//! (`cverif::thumb::asm`): assembly files given next to the C sources, and `naked` functions
//! made of assembly statements inside C files.  Every mutant of the binary (an instruction
//! changed, dropped, added or moved, a branch or a literal that goes elsewhere, data that
//! differs) must be a MISMATCH.
//!
//! The tests skip themselves when the cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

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

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/asm_src")
        .join(name)
}

/// Build an object from `text` (assembly, or C with `lang` "c").  Written under a name of
/// its own and read back, so that tests running at the same time do not share files.
fn build(text: &str, lang: &str, flags: &[&str]) -> Image {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("asm_src");
    std::fs::create_dir_all(&dir).unwrap();
    let n = SERIAL.fetch_add(1, Ordering::Relaxed);
    let stem = dir.join(format!("{}-{n}", std::process::id()));
    let (src, obj) = (
        stem.with_extension(if lang == "c" { "c" } else { "s" }),
        stem.with_extension("o"),
    );
    std::fs::write(&src, text).unwrap();
    let out = cc_cache::output(
        Command::new(GCC)
            .args(["-mthumb", "-ffreestanding", "-Os", "-c"])
            .args(flags)
            .arg(&src)
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&obj);
    image
}

fn check(image: &Image, c_sources: &[PathBuf], asm: &[(&str, &str)]) -> Report {
    let prog = cverif::c::parse_files(c_sources, &cverif::c::Options::for_image(image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.work_limit = 30_000;
        built.jobs = 2;
        built.asm_sources = asm.iter().map(|(n, t)| (n.to_string(), t.to_string())).collect();
        built
    };
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    let mut r = verify(&prog, image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

fn describe(r: &Report) -> String {
    r.funcs
        .iter()
        .map(|f| format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()))
        .collect()
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the report\n{}", describe(r)))
        .status
}

/// An empty C translation unit, for runs whose sources are all assembly.
fn no_c() -> Vec<PathBuf> {
    vec![corpus("empty.c")]
}

#[test]
fn command_line_accepts_assembly_as_the_only_source() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("asm-only");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("image.bin"), [0x07, 0x20, 0x70, 0x47]).unwrap();
    std::fs::write(dir.join("image.nm"), "00001000 00000004 T value\n").unwrap();
    std::fs::write(
        dir.join("value.s"),
        ".syntax unified\n.thumb\n.global value\n.type value, %function\nvalue:\n movs r0, #7\n bx lr\n.size value, .-value\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("compile_commands.json"),
        r#"[{"directory":".","file":"value.s","arguments":["arm-none-eabi-gcc","-c","value.s"]}]"#,
    )
    .unwrap();
    for args in [
        &["value.s"][..],
        &["--compile-commands", "compile_commands.json"],
        &["--discover", "--compile-commands", "compile_commands.json"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .current_dir(&dir)
            .args([
                "--base",
                "1000",
                "--cpu",
                "cortex-m3",
                "--symbols",
                "image.nm",
                "image.bin",
            ])
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            stdout.lines().any(|l| l.starts_with("PROVED") && l.contains("value")),
            "{stdout}"
        );
        assert_eq!(
            stdout.matches("discovery:\n").count(),
            usize::from(args.contains(&"--discover")),
            "{stdout}"
        );
    }
}

#[test]
fn assembly_files_are_proved_instruction_by_instruction() {
    if !have_gcc() {
        return;
    }
    for (file, cpu, routines) in [
        (
            "routines.s",
            "-mcpu=cortex-m3",
            &["save_ctx", "load_consts", "sum_bytes", "mixed", "system", "startup"][..],
        ),
        (
            "thumb1.s",
            "-mcpu=cortex-m0plus",
            &["save_ctx", "sum_bytes", "startup"][..],
        ),
    ] {
        let text = std::fs::read_to_string(corpus(file)).unwrap();
        let image = build(&text, "s", &[cpu]);
        let r = check(&image, &no_c(), &[(file, &text)]);
        for f in routines {
            assert_eq!(*status(&r, f), Status::Proved, "{file}: {f}\n{}", describe(&r));
        }
        assert!(r.funcs.iter().all(|f| f.assembly), "{}", describe(&r));
        assert_eq!(
            r.bin.0,
            r.bin.1,
            "{file}: every byte is accounted for\n{}",
            describe(&r)
        );
    }
}

/// (routine, text of the source, what the binary has instead)
const MUTANTS: &[(&str, &str, &str)] = &[
    ("save_ctx", "str     r7, [r0, #24]", "str     r6, [r0, #24]"),
    ("save_ctx", "        str     r9, [r0, #32]\n", ""),
    ("save_ctx", "str     r13, [r0, #44]", "str     r13, [r0, #48]"),
    (
        "save_ctx",
        "        str     r5, [r0, #16]\n        str     r6, [r0, #20]\n",
        "        str     r6, [r0, #20]\n        str     r5, [r0, #16]\n",
    ),
    ("save_ctx", "b       save_tail", "b       other_tail"),
    (
        "save_ctx",
        "str     lr, [r0, #8]",
        "str     lr, [r0, #8]\n        adds r0, #1",
    ),
    ("load_consts", "=0x12345678", "=0x12345679"),
    ("load_consts", "ldr     r1, =table", "ldr     r1, =table+4"),
    ("load_consts", "=ext_var+4", "=ext_var"),
    ("load_consts", "ldr     r3, =save_ctx", "ldr     r3, =sum_bytes"),
    ("load_consts", ".word   1, 2, 0xdeadbeef", ".word   1, 3, 0xdeadbeef"),
    ("load_consts", ".asciz  \"hi\"", ".asciz  \"ho\""),
    ("load_consts", "adds    r0, r0, r3", "add     r0, r0, r3"),
    ("sum_bytes", "bne     1b", "beq     1b"),
    ("sum_bytes", "cbz     r1, 2f", "cbz     r1, 1f"),
    ("sum_bytes", "ldrb    r3, [r0], #1", "ldrb    r3, [r0, #1]!"),
    ("sum_bytes", "add     r2, r3", "add     r2, r2"),
    (
        "mixed",
        "it      lt\n        movlt   r0, #10",
        "it      gt\n        movgt   r0, #10",
    ),
    (
        "mixed",
        "moveq   r1, #1\n        movne   r1, #2",
        "moveq   r1, #2\n        movne   r1, #1",
    ),
    ("mixed", "push    {r4-r7, lr}", "push    {r4-r6, lr}"),
    ("mixed", "orr     r0, r0, r4, lsl #3", "orr     r0, r0, r4, lsl #4"),
    ("mixed", "lsr     r6, r4, r5", "asr     r6, r4, r5"),
    ("mixed", "ldrh    r2, [r4, r5, lsl #1]", "ldrh    r2, [r4, r5]"),
    ("mixed", "ldrsb   r2, [r4, #3]", "ldrb    r2, [r4, #3]"),
    ("mixed", "bl      helper\n        blx", "bl      helper2\n        blx"),
    ("mixed", "blx     r4", "blx     r5"),
    ("mixed", "sub     sp, #12", "sub     sp, #16"),
    ("mixed", "udiv    r0, r0, r1", "sdiv    r0, r0, r1"),
    ("system", "cpsid   i", "cpsid   f"),
    ("system", "mrs     r0, primask", "mrs     r0, basepri"),
    ("system", "svc     3", "svc     4"),
    ("system", "        wfi\n", ""),
    ("startup", "ldr     sp, =stack_top", "ldr     sp, =stack_top+4"),
    ("startup", "b       hang", "b       startup"),
    ("startup", ".ascii  \"up\\n\"", ".ascii  \"uq\\n\""),
    ("startup", "adr     r0, message", "adr     r0, hang"),
];

#[test]
fn every_mutant_of_an_assembly_routine_is_a_mismatch() {
    if !have_gcc() {
        return;
    }
    let text = std::fs::read_to_string(corpus("routines.s")).unwrap();
    for (routine, from, to) in MUTANTS {
        assert_eq!(text.matches(from).count(), 1, "`{from}` must be unique in the corpus");
        let image = build(&text.replacen(from, to, 1), "s", &["-mcpu=cortex-m3"]);
        let r = check(&image, &no_c(), &[("routines.s", &text)]);
        assert!(
            matches!(status(&r, routine), Status::Mismatch(_)),
            "`{from}` -> `{to}`: {routine} is not a mismatch\n{}",
            describe(&r)
        );
        // (the other routines are unaffected, but for what moves with the change)
        assert!(r.score() < 100.0);
    }
}

#[test]
fn a_function_written_in_assembly_in_a_c_file() {
    if !have_gcc() {
        return;
    }
    let c = std::fs::read_to_string(corpus("naked.c")).unwrap();
    for cpu in ["-mcpu=cortex-m3", "-mcpu=cortex-m0plus"] {
        let image = build(&c, "c", &[cpu]);
        let r = check(&image, &[corpus("naked.c")], &[]);
        assert_eq!(*status(&r, "save_ctx"), Status::Proved, "{cpu}\n{}", describe(&r));
        // Its C caller is verified as before: the routine is a call to it.
        assert_eq!(*status(&r, "use"), Status::Proved, "{cpu}\n{}", describe(&r));
        for mutant in 1..=6 {
            let image = build(&c, "c", &[cpu, &format!("-DMUTANT={mutant}")]);
            let r = check(&image, &[corpus("naked.c")], &[]);
            assert!(
                matches!(status(&r, "save_ctx"), Status::Mismatch(_)),
                "{cpu} mutant {mutant}\n{}",
                describe(&r)
            );
        }
    }
}

/// A naked function can use a link-time address in a literal pool. Check
/// the exact value (including bit zero) and the preceding basic asm.
#[test]
fn linked_address_operands_in_naked_assembly() {
    if !have_gcc() {
        return;
    }
    let file = corpus("linked_operand.c");
    let c = std::fs::read_to_string(&file).unwrap();
    for mutant in 0..=3 {
        let mut image = build(&c, "c", &["-mcpu=cortex-m3", &format!("-DMUTANT={mutant}")]);
        let r = check(&image, std::slice::from_ref(&file), &[]);
        let s = status(&r, "load_addresses");
        if mutant == 0 {
            assert_eq!(*s, Status::Proved, "{}", describe(&r));
            image.symbols.retain(|s| s.name != "anchor");
            let r = check(&image, std::slice::from_ref(&file), &[]);
            assert!(
                matches!(status(&r, "load_addresses"), Status::Unsupported(_)),
                "{}",
                describe(&r)
            );
        } else {
            assert!(matches!(s, Status::Mismatch(_)), "mutant {mutant}\n{}", describe(&r));
        }
    }
}

/// A sequence of direct calls ending in a noreturn call is checked as
/// C. Compare both calls, even though there is no return instruction.
#[test]
fn naked_calls_without_a_return_sequence() {
    if !have_gcc() {
        return;
    }
    let file = corpus("naked_calls.c");
    let c = std::fs::read_to_string(&file).unwrap();
    for mutant in 0..=3 {
        let image = build(&c, "c", &["-mcpu=cortex-m3", &format!("-DMUTANT={mutant}")]);
        let r = check(&image, std::slice::from_ref(&file), &[]);
        let s = status(&r, "handoff");
        match mutant {
            0 => {
                assert_eq!(*s, Status::Proved, "{}", describe(&r));
                for name in ["falls_off", "mixed", "partial"] {
                    assert!(matches!(status(&r, name), Status::Unsupported(_)), "{}", describe(&r));
                }
            }
            1 | 2 => assert!(matches!(s, Status::Mismatch(_)), "mutant {mutant}\n{}", describe(&r)),
            _ => assert!(matches!(s, Status::Unsupported(_)), "{}", describe(&r)),
        }
    }
}

/// A literal load written `ldr rX, [pc, #n]` is the load of the word at Align(pc + 4, 4) + n,
/// which is how the binary's instruction reads.
#[test]
fn literal_loads_written_with_their_offset() {
    if !have_gcc() {
        return;
    }
    let c = std::fs::read_to_string(corpus("litload.c")).unwrap();
    for cpu in ["-march=armv6-m", "-mcpu=cortex-m3"] {
        let image = build(&c, "c", &[cpu]);
        let r = check(&image, &[corpus("litload.c")], &[]);
        for f in ["litload", "litload_odd"] {
            assert_eq!(*status(&r, f), Status::Proved, "{cpu}\n{}", describe(&r));
        }
        for (mutant, f) in [(1, "litload"), (2, "litload"), (3, "litload"), (4, "litload_odd")] {
            let image = build(&c, "c", &[cpu, &format!("-DMUTANT={mutant}")]);
            let r = check(&image, &[corpus("litload.c")], &[]);
            assert!(
                matches!(status(&r, f), Status::Mismatch(_)),
                "{cpu} mutant {mutant}\n{}",
                describe(&r)
            );
        }
    }
}

/// Inline assembly in the middle of C: a statement that never falls through is the end of
/// the path, reached with the operand and the memory the source says; `ldr sp, =symbol` at
/// the start of a naked function switches stacks and the C that follows is verified.
#[test]
fn assembly_statements_inside_c_functions() {
    if !have_gcc() {
        return;
    }
    let c = std::fs::read_to_string(corpus("blocks.c")).unwrap();
    for cpu in ["-mcpu=cortex-m3", "-mcpu=cortex-m0plus"] {
        let image = build(&c, "c", &[cpu]);
        let r = check(&image, &[corpus("blocks.c")], &[]);
        let m3 = cpu.ends_with("m3");
        for f in ["jump", "reset"] {
            if m3 || f == "jump" {
                assert_eq!(*status(&r, f), Status::Proved, "{cpu}: {f}\n{}", describe(&r));
            }
        }
        for (mutant, f, mismatch) in [
            (1, "jump", false),
            (2, "jump", true),
            (3, "jump", true),
            (4, "jump", true),
            (5, "reset", false),
            (6, "reset", true),
            (7, "reset", true),
            (8, "jump", false),
        ] {
            if !m3 && f == "reset" {
                continue;
            }
            let image = build(&c, "c", &[cpu, &format!("-DMUTANT={mutant}")]);
            let r = check(&image, &[corpus("blocks.c")], &[]);
            let s = status(&r, f);
            // (A block that is not in the binary is not found there: unsupported, not proved.)
            let ok = if mismatch {
                matches!(s, Status::Mismatch(_))
            } else {
                matches!(s, Status::Unsupported(_))
            };
            assert!(ok, "{cpu} mutant {mutant}: {f}\n{}", describe(&r));
        }
    }
}

#[test]
fn what_the_front_end_does_not_know_is_unsupported() {
    if !have_gcc() {
        return;
    }
    // An instruction outside the supported set: never equal, never different.
    let text = ".syntax unified\n.cpu cortex-m4\n.thumb\n.text\n.global f\n.type f,%function\n.thumb_func\nf: ldrex r0, [r1]\n bx lr\n";
    let image = build(text, "s", &[]);
    let r = check(&image, &no_c(), &[("f.s", text)]);
    assert!(
        r.funcs
            .iter()
            .all(|f| f.name != "f" || !matches!(f.status, Status::Proved)),
        "{}",
        describe(&r)
    );
}

/// Routines and a table made by macros (`.macro` with required, default and keyword
/// parameters, `\@`, `.irp`) as the GNU assembler expands them; a binary built from a source
/// whose macros differ is not proved.
#[test]
fn routines_made_by_macros() {
    if !have_gcc() {
        return;
    }
    let text = r".syntax unified
.thumb
.text
.macro func name:req
  .global \name
  .type \name, %function
  .thumb_func
\name:
.endm
.macro handler name, n:req, reg=r0
  func \name
  cbz r2, .Lskip\@
  movs \reg, #\n
.Lskip\@:
  b common
.endm
.macro entry sym:req
  .word \sym
.endm

  func common
  adds r0, #1
  bx lr

  handler h1, 1
  handler h2, 2, r1
  HANDLER h3 n=3

  func dispatch
  adr r1, 1f
  ldr r0, [r1, r0, lsl #2]
  bx r0
  .p2align 2
1:
  .irp h, h1, h2, h3
  entry \h
  .endr
";
    let image = build(text, "s", &["-mcpu=cortex-m3"]);
    let r = check(&image, &no_c(), &[("macros.s", text)]);
    for f in ["common", "h1", "h2", "h3", "dispatch"] {
        assert_eq!(*status(&r, f), Status::Proved, "{f}\n{}", describe(&r));
    }
    for (from, to, routines) in [
        ("movs \\reg, #\\n", "movs \\reg, #\\n+1", &["h1", "h2", "h3"][..]),
        ("cbz r2, .Lskip\\@", "cbnz r2, .Lskip\\@", &["h1", "h2", "h3"][..]),
        ("reg=r0", "reg=r2", &["h1", "h3"][..]),
        ("h2, 2, r1", "h2, 2, r3", &["h2"][..]),
        (".irp h, h1, h2, h3", ".irp h, h1, h3, h2", &["dispatch"][..]),
    ] {
        assert_eq!(text.matches(from).count(), 1, "`{from}`");
        let image = build(&text.replacen(from, to, 1), "s", &["-mcpu=cortex-m3"]);
        let r = check(&image, &no_c(), &[("macros.s", text)]);
        for f in routines {
            assert!(
                matches!(status(&r, f), Status::Mismatch(_)),
                "`{from}` -> `{to}`: {f}\n{}",
                describe(&r)
            );
        }
    }
}

/// `.` is the location counter: the address of the instruction or datum it is written in.
/// `b .` (OneKey's `shutdown_privileged`, a default handler that hangs), `bl .`, `bne . + 4`,
/// `.word . - start` (a difference of places of the routine) and `ldr rX, =.` are what GNU as
/// makes of them; a binary that goes, calls or holds anything else is a mismatch.
#[test]
fn the_location_counter() {
    if !have_gcc() {
        return;
    }
    let text = r".syntax unified
.thumb
.text
  .global shutdown_privileged
  .type shutdown_privileged, %function
  .thumb_func
shutdown_privileged:
  cpsid f
  movs r0, #0
  ldr r1, =0x20000000
  str r0, [r1]
  b .
  .size shutdown_privileged, . - shutdown_privileged

  .global Default_Handler
  .type Default_Handler, %function
  .thumb_func
Default_Handler:
  b .

  .global hops
  .type hops, %function
  .thumb_func
hops:
  cmp r0, #0
  beq .
  bne . + 4
  nop
1: subs r0, #1
  bne 1b
  bl .
  b 2f
  nop
2: bx lr

  .global table
  .type table, %function
  .thumb_func
table:
  ldr r0, 3f
  ldr r1, =.
  bx lr
  .align 2
3: .word . - table, . - 3b + 8
  .short . - table
  .byte 0, . - table
  .align 2
";
    let names = ["shutdown_privileged", "Default_Handler", "hops", "table"];
    let image = build(text, "s", &["-mcpu=cortex-m3"]);
    let r = check(&image, &no_c(), &[("dot.s", text)]);
    for f in names {
        assert_eq!(*status(&r, f), Status::Proved, "{f}\n{}", describe(&r));
    }
    assert_eq!(r.bin.0, r.bin.1, "every byte is accounted for\n{}", describe(&r));
    for (from, to, f) in [
        (
            "str r0, [r1]\n  b .",
            "str r0, [r1]\n  b shutdown_privileged",
            "shutdown_privileged",
        ),
        (
            "str r0, [r1]\n  b .",
            "str r0, [r1]\n  b . + 2\n  nop",
            "shutdown_privileged",
        ),
        (
            "Default_Handler:\n  b .",
            "Default_Handler:\n  b hops",
            "Default_Handler",
        ),
        ("beq .", "beq . + 2", "hops"),
        ("bne . + 4", "bne . + 2", "hops"),
        ("bl .", "bl hops", "hops"),
        ("ldr r1, =.", "ldr r1, =. + 1", "table"),
        ("ldr r1, =.", "ldr r1, =table", "table"),
        (
            ".word . - table, . - 3b + 8",
            ".word . - table + 2, . - 3b + 8",
            "table",
        ),
        (".word . - table, . - 3b + 8", ".word . - table, . - 3b + 4", "table"),
        (".short . - table", ".short . - table - 1", "table"),
        (".byte 0, . - table", ".byte 0, . - table + 1", "table"),
    ] {
        assert_eq!(text.matches(from).count(), 1, "`{from}`");
        let image = build(&text.replacen(from, to, 1), "s", &["-mcpu=cortex-m3"]);
        let r = check(&image, &no_c(), &[("dot.s", text)]);
        assert!(
            matches!(status(&r, f), Status::Mismatch(_)),
            "`{from}` -> `{to}`: {f}\n{}",
            describe(&r)
        );
    }
    // A difference with a symbol of another routine is not compared.
    let other = text.replacen(".short . - table", ".short . - hops", 1);
    let image = build(&other, "s", &["-mcpu=cortex-m3"]);
    let r = check(&image, &no_c(), &[("dot.s", &other)]);
    assert!(
        matches!(status(&r, "table"), Status::Unsupported(_)),
        "{}",
        describe(&r)
    );
}

/// An immediate GNU as cannot encode in the instruction written is encoded in the opposite
/// one (`and r0, r0, #~7` is `bic r0, r0, #7`; `add r0, r0, #-4` is `sub r0, r0, #4`), as in
/// libsecp256k1's field arithmetic and Trezor's header (issue #21); `. = . + n` is n zero
/// bytes.  The opposite instruction where as keeps the written one (both immediates
/// encodable), another value, or non-zero bytes are differences.
#[test]
fn immediates_as_substitutes_and_location_assignments() {
    if !have_gcc() {
        return;
    }
    let ops = [
        "and r0, r0, #~7",
        "ands r0, r0, #~7",
        "orr r0, r0, #~7",
        "bic r0, r0, #~7",
        "mov r0, #~7",
        "mvn r0, #~7",
        "add r0, r0, #-4",
        "adds r0, #-4",
        "sub r0, r0, #-4",
        "subs r0, #-4",
        "cmp r0, #-4",
        "cmn r0, #-4",
        "adc r0, r0, #~7",
        "sbc r0, r0, #~7",
        "add r0, r0, #-0xfff",
        "sub sp, sp, #-8",
        "ldr r0, [r1, #2*4]",
        "and r0, r0, #0x00ff00ff",
    ];
    let mut text = String::from(".syntax unified\n.thumb\n.text\n");
    for (i, op) in ops.iter().enumerate() {
        text.push_str(&format!(
            "  .global f{i}\n  .type f{i}, %function\nf{i}:\n  {op}\n  bx lr\n  . = . + 2\n  .size f{i}, . - f{i}\n"
        ));
    }
    let image = build(&text, "s", &["-mcpu=cortex-m3"]);
    let r = check(&image, &no_c(), &[("subst.s", &text)]);
    for (i, op) in ops.iter().enumerate() {
        assert_eq!(*status(&r, &format!("f{i}")), Status::Proved, "{op}\n{}", describe(&r));
    }
    assert_eq!(r.bin.0, r.bin.1, "every byte is accounted for\n{}", describe(&r));
    for (from, to, f) in [
        ("and r0, r0, #~7", "bic r0, r0, #3", "f0"),
        ("and r0, r0, #~7", "and r0, r0, #7", "f0"),
        ("ands r0, r0, #~7", "bic r0, r0, #7", "f1"),
        ("orr r0, r0, #~7", "orn r0, r0, #6", "f2"),
        ("mov r0, #~7", "mov r0, #7", "f4"),
        ("add r0, r0, #-4", "sub r0, r0, #-4", "f6"),
        ("cmp r0, #-4", "cmp r0, #4", "f10"),
        ("adc r0, r0, #~7", "sbc r0, r0, #6", "f12"),
        ("adc r0, r0, #~7", "adc r0, r0, #7", "f12"),
        ("sub sp, sp, #-8", "sub sp, sp, #8", "f15"),
        ("ldr r0, [r1, #2*4]", "ldr r0, [r1, #4]", "f16"),
        // (Both encodable: as keeps the `and`, a `bic` is not what it makes of the source.)
        ("and r0, r0, #0x00ff00ff", "bic r0, r0, #0xff00ff00", "f17"),
    ] {
        assert_eq!(text.matches(from).count(), 1, "`{from}`");
        let image = build(&text.replacen(from, to, 1), "s", &["-mcpu=cortex-m3"]);
        let r = check(&image, &no_c(), &[("subst.s", &text)]);
        assert!(
            matches!(status(&r, f), Status::Mismatch(_)),
            "`{from}` -> `{to}`: {f}\n{}",
            describe(&r)
        );
    }
    // Bytes other than zeros where the location counter moves on.
    let image = build(&text.replacen(". = . + 2", ".byte 0, 1", 1), "s", &["-mcpu=cortex-m3"]);
    let r = check(&image, &no_c(), &[("subst.s", &text)]);
    assert!(matches!(status(&r, "f0"), Status::Mismatch(_)), "{}", describe(&r));
}

#[test]
fn rotated_extends_compare_the_rotation() {
    use cverif::thumb::asm::{Fail, compare, parse};
    // The four extends of #204, including a high register and a narrow
    // instruction. Changing just the rotation must be observable.
    let code = [
        0x5f, 0xfa, 0x90, 0xf1, 0x5f, 0xfa, 0xa0, 0xf2, 0x5f, 0xfa, 0xb9, 0xfa, 0xc3, 0xb2,
    ];
    let image = Image::from_raw(&code, 0x800c, "0000800c T ext\n").unwrap();
    let text = "uxtb r1, r0, ror #8\nuxtb r2, r0, ror #16\nuxtb r10, r9, ror #24\nuxtb r3, r0";
    let check = |s: &str| compare(&image, &parse(s).unwrap().lines, 0x800c, false);
    check(text).unwrap();
    check(&text.replace("ror #8", "ROR#8").replace("ror #24", "ror #(3*8)")).unwrap();
    for (old, new) in [
        (", ror #8", ""),
        ("#16", "#24"),
        ("#24", "#8"),
        ("r3, r0", "r3, r0, ror #8"),
    ] {
        assert!(matches!(check(&text.replace(old, new)), Err(Fail::Differs(_))), "{old}");
    }
    for invalid in [
        "uxtb r1, r0, lsl #8",
        "sxtb r1, r0, ror #1",
        "uxth r1, r0, ror #32",
        "sxth r1, r0, ror r2",
        "uxtb r1, r0, ror #8, r1",
        "uxtb r1, r0, ror #8,",
        "uxtab r1, r0",
        "sxtah r1, pc, r0",
        "uxtab16 r0, r1, r2, ror",
    ] {
        assert!(parse(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn rotated_extends_match_gnu_as() {
    if !have_gcc() {
        return;
    }
    let mut text = String::from(".syntax unified\n.thumb\n.text\n.global ext\n.type ext, %function\next:\n");
    for m in [
        "sxtb", "sxth", "uxtb", "uxth", "sxtab", "sxtah", "uxtab", "uxtah", "sxtb16", "uxtb16", "sxtab16", "uxtab16",
    ] {
        let regs = if m.contains("xta") { "r1, r2, r0" } else { "r1, r0" };
        for rot in ["", ", ror #0", ", ror #8", ", ror #16", ", ror #24"] {
            text.push_str(&format!("  {m} {regs}{rot}\n"));
        }
    }
    text.push_str("  bx lr\n.size ext, .-ext\n");
    let image = build(&text, "s", &["-mcpu=cortex-m4"]);
    let result = |s: &str| check(&image, &no_c(), &[("extend.s", s)]);
    let r = result(&text);
    assert_eq!(*status(&r, "ext"), Status::Proved, "{}", describe(&r));
    for (old, new) in [
        ("sxtah r1, r2, r0, ror #8", "sxtah r1, r3, r0, ror #8"),
        ("uxtb16 r1, r0, ror #16", "uxtb16 r1, r0, ror #8"),
        ("uxtab16", "sxtab16"),
        ("sxtab ", "sxtah "),
    ] {
        let r = result(&text.replacen(old, new, 1));
        assert!(
            matches!(status(&r, "ext"), Status::Mismatch(_)),
            "{old}\n{}",
            describe(&r)
        );
    }
}

/// Long multiplies and bit-field instructions (libsecp256k1's `field_10x26_arm.s`, issue
/// #21): compared operand by operand.
#[test]
fn long_multiplies_and_bit_fields() {
    if !have_gcc() {
        return;
    }
    let text = ".syntax unified\n.thumb\n.text\n  .global mulf\n  .type mulf, %function\nmulf:\n\
                \x20 umull r2, r3, r0, r1\n  umlal r2, r3, r0, r1\n  smull r0, r1, r2, r3\n  smlal r0, r1, r2, r3\n\
                \x20 ubfx r2, r3, #0, #22\n  sbfx r2, r3, #4, #8\n  bfi r0, r1, #3, #5\n  bfc r0, #8, #24\n  bx lr\n";
    let image = build(text, "s", &["-mcpu=cortex-m3"]);
    let r = check(&image, &no_c(), &[("mul.s", text)]);
    assert_eq!(*status(&r, "mulf"), Status::Proved, "{}", describe(&r));
    assert_eq!(r.bin.0, r.bin.1, "every byte is accounted for\n{}", describe(&r));
    for (from, to) in [
        ("umull r2, r3, r0, r1", "umull r3, r2, r0, r1"),
        ("umlal r2, r3, r0, r1", "umull r2, r3, r0, r1"),
        ("smull r0, r1, r2, r3", "umull r0, r1, r2, r3"),
        ("smlal r0, r1, r2, r3", "smlal r0, r1, r2, r4"),
        ("ubfx r2, r3, #0, #22", "ubfx r2, r3, #0, #21"),
        ("sbfx r2, r3, #4, #8", "ubfx r2, r3, #4, #8"),
        ("bfi r0, r1, #3, #5", "bfi r0, r1, #4, #5"),
        ("bfc r0, #8, #24", "bfc r0, #8, #23"),
    ] {
        assert_eq!(text.matches(from).count(), 1, "`{from}`");
        let image = build(&text.replacen(from, to, 1), "s", &["-mcpu=cortex-m3"]);
        let r = check(&image, &no_c(), &[("mul.s", text)]);
        assert!(
            matches!(status(&r, "mulf"), Status::Mismatch(_)),
            "`{from}` -> `{to}`\n{}",
            describe(&r)
        );
    }
}

/// An assembly routine defined by a plain global label (`.global f` and `f:`, no `.type`):
/// its symbol has no type, and a call to it from C is still the call the source makes, not
/// code of the caller (issue #75).  The C and the assembly are built apart and linked
/// together (`ld -r`, and a linked image), as a firmware's `.S` files are.
#[test]
fn a_routine_whose_label_has_no_type() {
    if !have_gcc() {
        return;
    }
    let fill = |store: &str| {
        format!(
            "        .text\n        .syntax unified\n        .thumb\n\
             \x20       .global asc_fill\nasc_fill:\n        movs    r2, #0\n.asc_fill.loop:\n\
             \x20       {store}\n        adds    r2, #1\n        cmp     r1, r2\n        bne     .asc_fill.loop\n        bx      lr\n\
             \x20       .global zero_fill\nzero_fill:\n        movs    r2, #0\n.zero_fill.loop:\n\
             \x20       strb    r2, [r0, r2]\n        adds    r2, #1\n        cmp     r1, r2\n        bne     .zero_fill.loop\n        bx      lr\n"
        )
    };
    let user = |call: &str| {
        format!(
            "void asc_fill(char *permute, unsigned len);\nvoid zero_fill(char *permute, unsigned len);\n\
             void shuffle(char *p, unsigned len);\nstatic unsigned char permute[10];\n\
             void use(void) {{ {call}; shuffle((char *)permute, 10); }}\n"
        )
    };
    let good_call = "asc_fill((char *)permute, 10)";
    let good_store = "strb    r2, [r0, r2]";
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("asm_src");
    std::fs::create_dir_all(&dir).unwrap();
    let build = |c: &str, s: &str, linked: bool| -> Option<Image> {
        let n = SERIAL.fetch_add(1, Ordering::Relaxed);
        let stem = dir.join(format!("untyped-{}-{n}", std::process::id()));
        let (cs, ss, co, so, out) = (
            stem.with_extension("c"),
            stem.with_extension("S"),
            stem.with_extension("c.o"),
            stem.with_extension("S.o"),
            stem.with_extension("o"),
        );
        std::fs::write(&cs, c).unwrap();
        std::fs::write(&ss, s).unwrap();
        for (src, obj, opt) in [(&cs, &co, "-Os"), (&ss, &so, "-O0")] {
            let o = cc_cache::output(
                Command::new(GCC)
                    .args(["-mcpu=cortex-m3", "-mthumb", "-ffreestanding", opt, "-c"])
                    .arg(src)
                    .arg("-o")
                    .arg(obj),
            )
            .unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
        let mut ld = Command::new("arm-none-eabi-ld");
        if linked {
            ld.args(["-e", "use", "-Ttext=0x8000", "--defsym=shuffle=0x9001"]);
        } else {
            ld.arg("-r");
        }
        let o = ld.arg(&co).arg(&so).arg("-o").arg(&out).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        // (Recent binutils refuse to link a `bl` to a label of unknown state; older ones,
        // that built the firmware of the issue, link it as a Thumb call.)
        if linked && !o.status.success() && err.contains("Unknown destination type") {
            return None;
        }
        assert!(o.status.success(), "{err}");
        let image = Image::from_elf(&minilib::read(&out)).expect("load ELF");
        for f in [&cs, &ss, &co, &so, &out] {
            let _ = std::fs::remove_file(f);
        }
        Some(image)
    };
    let src_dir = dir.join(format!("untyped-src-{}", std::process::id()));
    std::fs::create_dir_all(&src_dir).unwrap();
    let source = src_dir.join("u.c");
    std::fs::write(&source, user(good_call)).unwrap();
    let asm_text = fill(good_store);
    for linked in [false, true] {
        let Some(image) = build(&user(good_call), &asm_text, linked) else {
            eprintln!("skipping the linked image: the linker refuses the call");
            continue;
        };
        assert!(image.func("asc_fill").is_none(), "the label has no type in the image");
        let r = check(&image, std::slice::from_ref(&source), &[("fill.S", &asm_text)]);
        let what = if linked { "linked" } else { "relocatable" };
        assert_eq!(*status(&r, "use"), Status::Proved, "{what}\n{}", describe(&r));
        assert_eq!(*status(&r, "asc_fill"), Status::Proved, "{what}\n{}", describe(&r));
        assert!(
            r.funcs.iter().any(|f| f.name == "asc_fill" && f.assembly),
            "{}",
            describe(&r)
        );
        // Mutants: the binary calls another routine, passes another argument, or the routine
        // is not the source's.
        for (call, store, wrong) in [
            ("zero_fill((char *)permute, 10)", good_store, "use"),
            ("asc_fill((char *)permute, 9)", good_store, "use"),
            ("asc_fill((char *)permute + 1, 10)", good_store, "use"),
            (good_call, "strb    r1, [r0, r2]", "asc_fill"),
        ] {
            let image = build(&user(call), &fill(store), linked).unwrap();
            let r = check(&image, std::slice::from_ref(&source), &[("fill.S", &asm_text)]);
            assert!(
                matches!(status(&r, wrong), Status::Mismatch(_)),
                "{what}: `{call}` / `{store}`: {wrong} is not a mismatch\n{}",
                describe(&r)
            );
        }
    }
    // A plain global label that no `bl` reaches (a marker such as a linker script's) stays
    // what it is.
    let image = build(
        &user(good_call),
        &format!("{asm_text}        .global marker\nmarker:\n        nop\n"),
        false,
    )
    .unwrap();
    assert!(image.with_untyped_entries(&["marker"]).is_none());
    let with = image
        .with_untyped_entries(&["asc_fill", "marker"])
        .expect("asc_fill is an entry");
    assert!(with.func("asc_fill").is_some() && with.func("marker").is_none());
    let _ = std::fs::remove_dir_all(&src_dir);
}

/// A routine that ends in a `bl` (to a routine that may not return) as the last code of its
/// section is followed by the section's literal pool: the words of every `ldr rX, =value` of
/// the section not placed yet, those of the routines before it included.  They are the
/// source's, where the assembler puts them, and the routine is proved; a word the source
/// does not have there, or code after the `bl`, is still a mismatch (issue #96).
#[test]
fn a_routine_that_falls_into_the_section_pool() {
    if !have_gcc() {
        return;
    }
    let at_end = "  .syntax unified\n  .thumb\n  .text\n\n  .global first\n  .type first, %function\nfirst:\n\
                  \x20 ldr r0, =0xE000ED08\n  ldr r1, =0x08060C00\n  str r1, [r0]\n  bx lr\n\n\
                  \x20 .global last\n  .type last, %function\nlast:\n  ldr r0, =0x20020000\n  msr msp, r0\n\
                  \x20 bl first\n\n  .end\n";
    // (the pool placed by `.ltorg` in the middle of the section, a routine after it)
    let mid = at_end.replace(
        "  .end\n",
        "  .ltorg\n\n  .global third\n  .type third, %function\nthird:\n  ldr r0, =0x12345678\n  bx lr\n",
    );
    for (text, routines) in [
        (at_end, &["first", "last"][..]),
        (&mid[..], &["first", "last", "third"][..]),
    ] {
        for cpu in ["-mcpu=cortex-m7", "-mcpu=cortex-m0", "-mcpu=cortex-m3"] {
            let image = build(text, "s", &[cpu]);
            let r = check(&image, &no_c(), &[("t.S", text)]);
            for f in routines {
                assert_eq!(*status(&r, f), Status::Proved, "{cpu}: {f}\n{}", describe(&r));
            }
            // (the pool is the source's also when only the last routine is reported)
            let only = {
                let prog = cverif::c::parse_files(&no_c(), &cverif::c::Options::for_image(&image)).unwrap();
                let mut o = Options::default();
                o.work_limit = 30_000;
                o.jobs = 2;
                o.asm_sources = vec![("t.S".to_string(), text.to_string())];
                o.only = vec!["last".to_string()];
                verify(&prog, &image, &o)
            };
            assert_eq!(
                *status(&only, "last"),
                Status::Proved,
                "{cpu} --only\n{}",
                describe(&only)
            );
            for (from, to) in [
                // a word of the pool that is not the source's
                ("=0x08060C00", "=0x08060C04"),
                ("=0x20020000", "=0x20020004"),
                // an instruction between the `bl` and the pool
                ("  bl first\n", "  bl first\n  adds r0, #1\n  adds r0, #1\n"),
                ("  bl first\n", "  bl first\n  b last\n"),
                // a word the source does not have
                ("  bl first\n", "  bl first\n  .word 0xE000ED08\n"),
                // the call goes elsewhere
                ("  bl first\n", "  bl last\n"),
                // a literal of the earlier routine is not loaded from the pool
                ("  ldr r1, =0x08060C00\n", "  movs r1, #0\n"),
            ] {
                assert_eq!(text.matches(from).count(), 1, "`{from}`");
                let image = build(&text.replacen(from, to, 1), "s", &[cpu]);
                let r = check(&image, &no_c(), &[("t.S", text)]);
                assert!(
                    matches!(status(&r, "last"), Status::Mismatch(_)),
                    "{cpu}: `{from}` -> `{to}`: last is not a mismatch\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// KeepKey's assembly (issue #115): ST's masked AES passes field offsets the C preprocessor
/// expanded as parenthesised macro arguments (`fld r3, 0, (((8) + (16*16)) + ...)`, one
/// argument as GNU as takes it, blanks and all) and loads table addresses with `movw` /
/// `movt` of `:lower16:` / `:upper16:`; the bootloader's SVC handler tests a name its `.set`
/// gives a value only further on (`teq r3, svc_firmware_unpriv`, then `.set
/// svc_firmware_unpriv, 9`), which GNU as resolves once the file is read.  A binary whose
/// instruction holds another value, another offset or another half is a mismatch; a name
/// used before two definitions is not read at all.
#[test]
fn parenthesised_arguments_names_set_later_and_halves() {
    if !have_gcc() {
        return;
    }
    let text = r".syntax unified
.thumb
.text
.macro fld reg, off, field
    ldr \reg, [sp, #\off]
    add \reg, #\field
.endm
.global fields
.type fields, %function
.thumb_func
fields:
    sub sp, #8
    str r0, [sp]
    fld r3, 0, (((((8) + (16*16)) + (16*16)) + (16)) + (4))
    fld r2, 4, (4)
    mov r0, r3
    add sp, #8
    bx lr

.global handler
.type handler, %function
.thumb_func
handler:
    teq r3, unpriv
    bne 1f
    movs r3, #0x01
    msr control, r3
1:
    ldr r1, =fwreset
    ldr lr, =tmpsp
    movw r2, #:lower16:table
    movt r2, #:upper16:table
    movw r0, #:lower16:big
    movt r0, #:upper16:big
    bx lr
    .set unpriv, 9
    .set fwreset, 0x08060104
    .set tmpsp, 0xFFFFFFFD
    big = 0x12345678
    .ltorg

.section .rodata
table: .word 1, 2, 3
";
    let image = build(text, "s", &["-mcpu=cortex-m3"]);
    let r = check(&image, &no_c(), &[("kk.s", text)]);
    for f in ["fields", "handler"] {
        assert_eq!(*status(&r, f), Status::Proved, "{f}\n{}", describe(&r));
    }
    for (from, to, routine) in [
        (".set unpriv, 9", ".set unpriv, 8", "handler"),
        ("teq r3, unpriv", "teq r3, #8", "handler"),
        (".set fwreset, 0x08060104", ".set fwreset, 0x08060108", "handler"),
        (".set tmpsp, 0xFFFFFFFD", ".set tmpsp, 0xFFFFFFFC", "handler"),
        ("#:lower16:table", "#:lower16:table+4", "handler"),
        ("#:upper16:table", "#2", "handler"),
        ("big = 0x12345678", "big = 0x12355678", "handler"),
        ("big = 0x12345678", "big = 0x12345679", "handler"),
        ("movt r0, #:upper16:big", "movt r0, #0x5678", "handler"),
        ("(16*16)) + (16))", "(16*15)) + (16))", "fields"),
        ("fld r2, 4, (4)", "fld r2, 4, (5)", "fields"),
        ("fld r2, 4, (4)", "fld r2, 4, 4+1", "fields"),
    ] {
        assert_eq!(text.matches(from).count(), 1, "`{from}`");
        let image = build(&text.replacen(from, to, 1), "s", &["-mcpu=cortex-m3"]);
        let r = check(&image, &no_c(), &[("kk.s", text)]);
        assert!(
            matches!(status(&r, routine), Status::Mismatch(_)),
            "`{from}` -> `{to}`: {routine}\n{}",
            describe(&r)
        );
    }
    // A name used before two definitions: GNU as takes the first for the use; the source is
    // not read, nothing is proved.
    let twice = text.replacen(".set unpriv, 9", ".set unpriv, 9\n    .set unpriv, 8", 1);
    let image = build(&twice, "s", &["-mcpu=cortex-m3"]);
    let r = check(&image, &no_c(), &[("kk.s", &twice)]);
    assert!(
        r.funcs.iter().all(|f| !matches!(f.status, Status::Proved)),
        "{}",
        describe(&r)
    );
}

#[test]
fn dual_transfers_and_jump_tables_compare_each_operand_and_entry() {
    if !have_gcc() {
        return;
    }
    let src = r#"
        .syntax unified
        .thumb
        .text
        .global pairs
        .type pairs, %function
    pairs:
        add r1, r0, #8
        ldrd r0, [r1]
        strd r2, [r4, #-8]!
        ldrd r5, r3, [r4], #8
        strd r5, r3, [sp, #12]
        ldmdb r3!, {r0-r2}
        ldmdb r3, {r1}
        ldrd r2, r4, .Lpair
        bx lr
        .balign 4
    .Lpair:
        .word 17, 89
        .size pairs, .-pairs
        .global choose
        .type choose, %function
    choose:
        cmp r0, #1
        bhi .Ldefault
        tbb [pc, r0]
    .Lbase:
        .byte (.Lfirst-.Lbase)/2
        .byte (.Lother-.Lbase)/2
        .p2align 1
    .Lfirst:
        movs r0, #13
        bx lr
    .Lother:
        movs r0, #24
        bx lr
    .Ldefault:
        movs r0, #0
        bx lr
        .size choose, .-choose
        .global half
        .type half, %function
    half:
        tbh [r4, r3, lsl #1]
    2:
        .hword (3f - 2b) / 2, (4f - 2b)/2
    3:
        movs r0, #1
    4:
        bx lr
        .size half, .-half
    "#;
    let image = build(src, "s", &["-mcpu=cortex-m3"]);
    let compare = |text: &str| check(&image, &no_c(), &[("tables.s", text)]);
    for text in [
        src.to_owned(),
        src.replace("ldrd r0,", "ldrd r0, r1,")
            .replace("strd r2,", "strd r2, r3,")
            .replace("ldmdb", "ldmea")
            .replace(", lsl #1", ""),
    ] {
        let r = compare(&text);
        for name in ["pairs", "choose", "half"] {
            assert_eq!(status(&r, name), &Status::Proved, "{}", describe(&r));
        }
    }
    for (name, from, to) in [
        ("pairs", "ldrd r0, [r1]", "ldrd r0, [r1, #4]"),
        ("pairs", "ldrd r0, [r1]", "ldrd r0, r2, [r1]"),
        ("pairs", "#-8]!", "#-8]"),
        ("pairs", "[r4], #8", "[r4, #8]!"),
        ("pairs", "strd r5, r3", "strd r3, r5"),
        ("pairs", "ldmdb r3!", "ldmia r3!"),
        ("pairs", "r0-r2", "r0-r1"),
        ("pairs", "r4, .Lpair", "r4, .Lpair+4"),
        ("pairs", "17, 89", "17, 90"),
        ("choose", "tbb [pc, r0]", "tbb [pc, r1]"),
        ("choose", "tbb [pc, r0]", "tbb [r1, r0]"),
        ("choose", "(.Lother-", "(.Lfirst-"),
        ("half", "tbh [r4, r3, lsl #1]", "tbb [r4, r3]"),
        ("half", "(4f -", "(3f -"),
    ] {
        let r = compare(&src.replace(from, to));
        assert!(
            matches!(status(&r, name), Status::Mismatch(_)),
            "{from} -> {to}\n{}",
            describe(&r)
        );
    }
}

#[test]
fn dual_and_table_operand_errors_fail_closed() {
    use cverif::thumb::asm::{Fail, compare, parse};
    for invalid in [
        "ldrd r0, r0, [r3]",
        "ldrd r12, [r2]",
        "strd r3, pc, [r0]",
        "strd r0, [pc]",
        "ldrd r0, [r1], #4",
        "ldrd r0, [r3, r2]",
        "ldrd r0, [r3, #2]",
        "strd r1, [r3, #1024]",
        "ldmdb r1!, {r0-r2}",
        "tbb [r1, r2, lsl #1]",
        "tbh [r1, r2, lsl #2]",
        "tbh [r1, pc]",
        "tbb [r1, #7]",
        "tbb [r1, r2]!",
        "tbb [r1, r2], #4",
        ".byte (a-b)/4",
        ".byte a-b/2",
    ] {
        assert!(parse(invalid).is_err(), "{invalid}");
    }
    let src = parse("ldrd r0, [pc, #4]").unwrap();
    let load = [0xdf, 0xe9, 0x01, 0x01];
    let raw = |code: &[u8]| Image::from_raw(code, 0x1002, "00001002 T f\n").unwrap();
    let mut image = raw(&load);
    compare(&image, &src.lines, 0x1002, false).unwrap();
    let altered = parse("ldrd r0, [pc, #8]").unwrap();
    assert!(matches!(
        compare(&image, &altered.lines, 0x1002, false),
        Err(Fail::Differs(_))
    ));
    assert!(matches!(
        compare(&raw(&load[..2]), &src.lines, 0x1002, false),
        Err(Fail::Differs(_))
    ));
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m0").unwrap();
    assert!(matches!(
        compare(&image, &src.lines, 0x1002, false),
        Err(Fail::Unsupported(_))
    ));
}

#[test]
fn raw_assembly_copies_are_compared_at_each_distinct_address() {
    let source = ".syntax unified\n.thumb\n.global first\nfirst:\n adds r0, #3\n bx lr\n";
    let nm = "00010004 4 T first\n00010000 4 T first\n00010000 4 T first\n";
    let mut code = [3, 0x30, 0x70, 0x47, 3, 0x30, 0x70, 0x47];
    for bad in [false, true] {
        if bad {
            code[4] = 4;
        }
        let image = Image::from_raw(&code, 0x10000, nm).unwrap();
        let r = check(&image, &no_c(), &[("twice.s", source)]);
        assert_eq!(r.funcs.len(), 2, "{}", describe(&r));
        assert_eq!(status(&r, "first"), &Status::Proved);
        let other = status(&r, "first @ 0x10004");
        if bad {
            assert!(matches!(other, Status::Mismatch(_)), "{}", describe(&r));
            assert_eq!(r.bin, (4, 8));
        } else {
            assert_eq!(other, &Status::Proved);
            assert_eq!(r.bin, (8, 8));
        }
    }
}

#[test]
fn a_unique_caller_binds_its_own_local_helper_in_either_link_order() {
    // GCC's saved assembly in #215. Both objects have a local increment,
    // only one also has transform. Neither order of the input files is
    // evidence of the link order.
    let extra = ".syntax unified\n.text\nincrement:\n adds r0, r0, #1\n bx lr\n";
    let pair = format!("{extra}.align 1\n.global transform\ntransform:\n adds r0, r0, #2\n b increment\n");
    let files = [("pair.s", pair.as_str()), ("extra.s", extra)];
    for first in [true, false] {
        let (nm, mut code, branch, wrong) = if first {
            (
                "8000 4 t increment\n8004 4 T transform\n8008 4 t increment\n",
                [1, 0x30, 0x70, 0x47, 2, 0x30, 0xfb, 0xe7, 1, 0x30, 0x70, 0x47],
                6,
                0xff,
            )
        } else {
            (
                "8000 4 t increment\n8004 4 t increment\n8008 4 T transform\n",
                [1, 0x30, 0x70, 0x47, 1, 0x30, 0x70, 0x47, 2, 0x30, 0xfb, 0xe7],
                10,
                0xf9,
            )
        };
        for redirected in [false, true] {
            if redirected {
                code[branch] = wrong;
            }
            let image = Image::from_raw(&code, 0x8000, nm).unwrap();
            for inputs in [files, [files[1], files[0]]] {
                let r = check(&image, &no_c(), &inputs);
                assert_eq!(r.funcs.len(), 3, "{}", describe(&r));
                if redirected {
                    assert!(
                        matches!(status(&r, "transform"), Status::Mismatch(_)),
                        "{}",
                        describe(&r)
                    );
                    assert_eq!(r.bin, (8, 12));
                } else {
                    assert!(r.funcs.iter().all(|f| f.status == Status::Proved), "{}", describe(&r));
                    assert_eq!(r.bin, (12, 12));
                }
            }
        }
    }
}

#[test]
fn a_located_local_definition_cannot_be_replaced_by_one_from_another_file() {
    // The forward branch goes to the second helper. The two definitions
    // differ. Substituting either for the other must be a mismatch.
    let extra = ".syntax unified\nhelper:\n adds r0, #1\n bx lr\n";
    let pair = ".syntax unified\ncaller:\nalias:\n b helper\n.align 2\nhelper:\n adds r0, #2\n bx lr\n";
    let nm = "8000 4 t helper\n8004 2 T caller\n8004 2 T alias\n8008 4 t helper\n";
    for (first, second) in [(1, 2), (1, 1), (2, 2)] {
        let code = [first, 0x30, 0x70, 0x47, 0, 0xe0, 0, 0xbf, second, 0x30, 0x70, 0x47];
        let image = Image::from_raw(&code, 0x8000, nm).unwrap();
        let r = check(&image, &no_c(), &[("extra.s", extra), ("pair.s", pair)]);
        assert_eq!(status(&r, "caller"), &Status::Proved, "{}", describe(&r));
        assert_eq!(
            matches!(status(&r, "helper"), Status::Mismatch(_)),
            first != 1,
            "{}",
            describe(&r)
        );
        assert_eq!(
            matches!(status(&r, "helper @ 0x8008"), Status::Mismatch(_)),
            second != 2,
            "{}",
            describe(&r)
        );
    }
}

#[test]
fn a_local_helper_in_a_separate_section_can_be_ambiguous() {
    let source = ".syntax unified\nhelper:\n bx lr\n.section .text.caller\ncaller:\n adds r0, #1\n b helper\n";
    let nm = "8000 2 t helper\n8002 2 t helper\n8004 4 T caller\n";
    for branch in [0xfb, 0xfc] {
        let code = [0x70, 0x47, 0x70, 0x47, 1, 0x30, branch, 0xe7];
        let image = Image::from_raw(&code, 0x8000, nm).unwrap();
        let r = check(&image, &no_c(), &[("pair.s", source)]);
        assert!(
            matches!(status(&r, "caller"), Status::Inconclusive(why) if why.contains("ambiguous")),
            "{}",
            describe(&r)
        );
        assert_eq!(r.bin, (4, 8));
    }
}

#[test]
fn a_unique_tail_uses_the_literal_pool_from_its_own_section_with_only() {
    let source = ".syntax unified\n.thumb\nhead:\n ldr r0, =0x12345678\n bx lr\ntail:\n bl head\n.ltorg\n";
    let nm = "10000 4 t head\n10004 4 t head\n10008 8 T tail\n";
    let mut code = [
        1, 0x30, 0x70, 0x47, 1, 0x48, 0x70, 0x47, 0xff, 0xf7, 0xfc, 0xff, 0x78, 0x56, 0x34, 0x12,
    ];
    for changed in [false, true] {
        if changed {
            code[12] = 0x79;
        }
        let image = Image::from_raw(&code, 0x10000, nm).unwrap();
        let p = cverif::c::parse_files(&no_c(), &cverif::c::Options::for_image(&image)).unwrap();
        let mut opts = Options::default();
        opts.asm_sources.push(("pair.s".into(), source.into()));
        opts.only.push("tail".into());
        let r = verify(&p, &image, &opts);
        assert_eq!(r.funcs.len(), 1);
        if changed {
            assert!(matches!(status(&r, "tail"), Status::Mismatch(_)), "{}", describe(&r));
        } else {
            assert_eq!(status(&r, "tail"), &Status::Proved, "{}", describe(&r));
        }
    }
}

#[test]
fn repeated_assembly_sections_have_separate_branch_targets_and_pools() {
    let source = ".syntax unified\n.thumb\nhead:\n ldr r0, =0x12345678\n bx lr\ntail:\n bl head\n.ltorg\n";
    let nm = "10000 4 T head\n10004 8 T tail\n1000c 4 T head\n10010 8 T tail\n";
    // Each tail runs on into the pool used by the preceding head. Even
    // with --only tail the word there must be checked in that same copy.
    let section = [1, 0x48, 0x70, 0x47, 0xff, 0xf7, 0xfc, 0xff, 0x78, 0x56, 0x34, 0x12];
    for (pos, byte) in [(None, 0), (Some(20), 0x79), (Some(18), 0xf6)] {
        let mut code = section.repeat(2);
        if let Some(k) = pos {
            // Change the second literal, or redirect the second branch to the first head.
            code[k] = byte;
        }
        let image = Image::from_raw(&code, 0x10000, nm).unwrap();
        let p = cverif::c::parse_files(&no_c(), &cverif::c::Options::for_image(&image)).unwrap();
        let mut opts = Options::default();
        opts.asm_sources.push(("copies.s".into(), source.into()));
        for filtered in [false, true] {
            if filtered {
                opts.only.push("tail".into());
            }
            let r = verify(&p, &image, &opts);
            assert_eq!(r.funcs.len(), if filtered { 2 } else { 4 }, "{}", describe(&r));
            assert_eq!(status(&r, "tail"), &Status::Proved, "{}", describe(&r));
            let second = status(&r, "tail @ 0x10010");
            if pos.is_some() {
                assert!(matches!(second, Status::Mismatch(_)), "{}", describe(&r));
            } else {
                assert_eq!(second, &Status::Proved, "{}", describe(&r));
            }
            if !filtered {
                assert_eq!(status(&r, "head"), &Status::Proved, "{}", describe(&r));
                let second_head = status(&r, "head @ 0x1000c");
                if pos == Some(20) {
                    assert!(matches!(second_head, Status::Mismatch(_)));
                } else {
                    assert_eq!(second_head, &Status::Proved, "{}", describe(&r));
                }
            }
        }
    }
}

/// `check` of one assembly file, which the build is known not to preprocess with `plain`.
fn check_file(image: &Image, text: &str, plain: bool) -> Report {
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    opts.asm_sources = vec![("f.s".to_string(), text.to_string())];
    if plain {
        opts.asm_plain.insert("f.s".to_string());
    }
    let prog = cverif::c::parse_files(&no_c(), &cverif::c::Options::for_image(image)).expect("parse C");
    verify(&prog, image, &opts)
}

/// A line that starts with `#` is a comment for GNU `as` (#192), as is what follows a `#`
/// after a label or a `;`.  The routine is still compared instruction by instruction.
#[test]
fn hash_comments_of_a_file_that_is_not_preprocessed() {
    if !have_gcc() {
        return;
    }
    let text = "# a comment line, as GNU as allows in a .s file\n\
                \x20 # 5 \"other.s\"\n\
                .syntax unified\n.thumb\n.text\n.global add1\n.type add1, %function\n\
                add1: # after a label\n\
                \x20   adds r0, r0, #1 ; # after a separator: adds r0, r0, #9\n\
                \x20   /* c */ # after a comment: adds r0, r0, #9\n\
                # a ; adds r0, r0, #9\n\
                \x20   bx lr\n\
                .size add1, .-add1\n";
    let image = build(text, "s", &["-mcpu=cortex-m4"]);
    for plain in [false, true] {
        let r = check_file(&image, text, plain);
        assert_eq!(*status(&r, "add1"), Status::Proved, "{}", describe(&r));
    }
    // A binary with another instruction is not the source's, comments or not.
    let other = build(&text.replace("r0, #1 ;", "r0, #2 ;"), "s", &["-mcpu=cortex-m4"]);
    for plain in [false, true] {
        let r = check_file(&other, text, plain);
        assert!(matches!(status(&r, "add1"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// What the C preprocessor would act on is a comment only in a file the build does not
/// preprocess: the two builds of this text differ, each is the source read its own way,
/// and a text of which the build is not known is not read at all.
#[test]
fn a_directive_is_a_comment_only_without_the_preprocessor() {
    if !have_gcc() {
        return;
    }
    let text = ".syntax unified\n.thumb\n.text\n.global keep\n.type keep, %function\n\
                keep:\n\
                #if 0\n\
                \x20   adds r0, r0, #1\n\
                #endif\n\
                \x20   bx lr\n\
                .size keep, .-keep\n";
    // As GNU `as` reads it, the addition is there.
    let as_it_is = build(text, "s", &["-mcpu=cortex-m4"]);
    let r = check_file(&as_it_is, text, true);
    assert_eq!(*status(&r, "keep"), Status::Proved, "{}", describe(&r));
    // Preprocessed, it is not: that binary is not the text read without the preprocessor.
    let preprocessed = build(text, "s", &["-mcpu=cortex-m4", "-x", "assembler-with-cpp"]);
    let r = check_file(&preprocessed, text, true);
    assert!(matches!(status(&r, "keep"), Status::Mismatch(_)), "{}", describe(&r));
    // Where the build is not known, neither binary is taken for the source.
    for image in [&as_it_is, &preprocessed] {
        let r = check_file(image, text, false);
        assert!(r.funcs.iter().all(|f| f.name != "keep"), "{}", describe(&r));
    }
}

/// The compile command says whether a file is preprocessed: `-x assembler-with-cpp` makes a
/// `.s` file one that is, and a file named on the command line alone is not known.
#[test]
fn command_line_reads_hash_lines_as_the_build_does() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("asm-hash");
    std::fs::create_dir_all(&dir).unwrap();
    // `value: movs r0, #7; bx lr`, as GNU `as` makes it of the text below.
    std::fs::write(dir.join("image.bin"), [0x07, 0x20, 0x70, 0x47]).unwrap();
    std::fs::write(dir.join("image.nm"), "00001000 00000004 T value\n").unwrap();
    std::fs::write(
        dir.join("value.s"),
        "# if this were preprocessed, the line would be a directive\n.syntax unified\n.thumb\n.global value\n\
         .type value, %function\nvalue:\n movs r0, #7\n bx lr\n.size value, .-value\n",
    )
    .unwrap();
    let db = |args: &str| {
        format!(r#"[{{"directory":".","file":"value.s","arguments":["arm-none-eabi-gcc",{args}"-c","value.s"]}}]"#)
    };
    std::fs::write(dir.join("plain.json"), db("")).unwrap();
    std::fs::write(dir.join("cpp.json"), db(r#""-x","assembler-with-cpp","#)).unwrap();
    for (args, proved) in [
        (&["--compile-commands", "plain.json"][..], true),
        (&["--compile-commands", "cpp.json"], false),
        (&["value.s"], false),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .current_dir(&dir)
            .args([
                "--base",
                "1000",
                "--cpu",
                "cortex-m3",
                "--symbols",
                "image.nm",
                "image.bin",
            ])
            .args(args)
            .output()
            .unwrap();
        let (stdout, stderr) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert_eq!(
            stdout.lines().any(|l| l.starts_with("PROVED") && l.contains("value")),
            proved,
            "{args:?}\n{stdout}\n{stderr}"
        );
        assert_eq!(
            stderr.contains("preprocessor directives are not interpreted"),
            !proved,
            "{args:?}\n{stderr}"
        );
    }
}

/// Link the assembly texts `files` (in this order) into an executable whose entry is
/// `Reset_Handler`, keeping only what the vector table reaches.
fn link_files(files: &[&str]) -> Image {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("asm_src");
    std::fs::create_dir_all(&dir).unwrap();
    let stem = format!("{}-link{}", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed));
    let mut made = Vec::new();
    for (n, text) in files.iter().enumerate() {
        let src = dir.join(format!("{stem}-{n}.s"));
        std::fs::write(&src, text).unwrap();
        let obj = src.with_extension("o");
        let out = Command::new(GCC)
            .args(["-mcpu=cortex-m4", "-mthumb", "-c"])
            .arg(&src)
            .arg("-o")
            .arg(&obj)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        made.extend([src, obj]);
    }
    let elf = dir.join(format!("{stem}.elf"));
    let out = Command::new(GCC)
        .args(["-mcpu=cortex-m4", "-mthumb", "-nostdlib", "-Wl,--gc-sections"])
        .args(["-Wl,-e,Reset_Handler", "-Wl,-u,vectors", "-o"])
        .arg(&elf)
        .args(made.iter().filter(|f| f.extension().is_some_and(|e| e == "o")))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&std::fs::read(&elf).unwrap()).expect("load ELF");
    made.push(elf);
    for f in made {
        let _ = std::fs::remove_file(f);
    }
    image
}

/// Two assembly files define a routine, one `.weak` (a startup file's default handler) and
/// one `.global`: the linker keeps the global one, and so is the binary compared with it,
/// whatever the order of the files (#196).  A binary with the weak one's code, or with any
/// other, is not the source's.
#[test]
fn a_weak_definition_gives_way_to_the_global_one() {
    if !have_gcc() {
        return;
    }
    let routine = |binding: &str, value: u32| {
        format!(
            ".syntax unified\n.thumb\n.section .text.Reset_Handler,\"ax\",%progbits\n{binding}\n\
             .type Reset_Handler, %function\nReset_Handler:\n movs r0, #{value}\n bx lr\n\
             .size Reset_Handler, .-Reset_Handler\n"
        )
    };
    let table = ".section .isr_vector,\"a\",%progbits\n.global vectors\nvectors:\n .word 0x20001000\n \
                 .word Reset_Handler\n";
    let weak = routine(".weak Reset_Handler", 1) + table;
    let global = routine(".global Reset_Handler", 2);
    // (`.weak` makes the symbol weak whatever `.global` says before or after it.)
    let both = routine(".global Reset_Handler\n.weak Reset_Handler\n.globl Reset_Handler", 3);
    let run = |image: &Image, files: &[(&str, &str)]| check(image, &no_c(), files);
    let orders = |a: (&'static str, &str), b: (&'static str, &str)| {
        [vec![a, b], vec![b, a]].map(|v| v.into_iter().map(|(n, t)| (n, t.to_string())).collect::<Vec<_>>())
    };
    let each = |image: &Image, a: (&'static str, &str), b: (&'static str, &str), proved: bool, what: &str| {
        for files in orders(a, b) {
            let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
            let r = run(image, &files);
            let s = status(&r, "Reset_Handler");
            assert_eq!(*s == Status::Proved, proved, "{what}\n{}", describe(&r));
            assert!(proved || matches!(s, Status::Mismatch(_)), "{what}\n{}", describe(&r));
            assert_eq!(
                r.funcs.iter().filter(|f| f.name == "Reset_Handler").count(),
                1,
                "{what}"
            );
        }
    };
    let (w, g, b) = (
        ("weak.s", weak.as_str()),
        ("global.s", global.as_str()),
        ("both.s", both.as_str()),
    );
    // The link keeps the global definition, in either order of the objects.
    for image in [link_files(&[&weak, &global]), link_files(&[&global, &weak])] {
        let entry = image.symbols.iter().find(|s| s.name == "Reset_Handler").unwrap().addr;
        assert_eq!(image.read(entry, 2), Some(&[0x02, 0x20][..]));
        each(&image, w, g, true, "the global definition is the binary's");
    }
    // A binary that has the weak definition's code where the sources have a global one.
    let only_weak = link_files(&[&weak]);
    each(
        &only_weak,
        w,
        g,
        false,
        "the weak definition's code, with a global one in the sources",
    );
    // A binary whose routine is neither.
    let other = link_files(&[&weak, &routine(".global Reset_Handler", 5)]);
    each(&other, w, g, false, "another routine");
    // Two weak definitions: the first object linked is kept, which the sources do not say,
    // so the binary must be one of them.
    for image in [link_files(&[&weak, &both]), link_files(&[&both, &weak])] {
        each(&image, w, b, true, "one of two weak definitions");
    }
    each(&other, w, b, false, "neither of two weak definitions");
    // `.weak` after `.global` is weak: the global definition of the other file is kept.
    let image = link_files(&[&both, &global, table]);
    each(&image, b, g, true, "a definition that is weak after all");
    let image = link_files(&[&both, table]);
    each(&image, b, g, false, "the weak definition's code");
}

/// Three halfwords of padding before a literal in a naked function
/// (#229). The literal starts with the second half of a wide NOP.
#[test]
fn thumb_alignment_accepts_only_complete_nops() {
    let compare = |directive: &str, padding: [u16; 3], literal: u16| {
        let source = format!(
            r#"__attribute__((naked)) void dispatch(void) {{
                __asm__ volatile(".syntax unified\n bx lr\n {directive}\n .word 0x12348000\n");
            }}"#
        );
        let [a, b, c] = padding;
        let code: Vec<_> = [0x4770, a, b, c, literal, 0x1234]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut image = Image::from_raw(&code, 0x8000, "8000 0000000c T dispatch\n").unwrap();
        image.profile = image.profile.declared(Some("cortex-m33"), None).unwrap();
        let prog = cverif::c::parse_text("dispatch.c", &source, &cverif::c::Options::for_image(&image)).unwrap();
        let r = verify(&prog, &image, &Options::default());
        assert_eq!(r.funcs.len(), 1);
        assert!(r.funcs[0].assembly);
        r.funcs.into_iter().next().unwrap().status
    };
    let mixed = [0xbf00, 0xf3af, 0x8000];
    for directive in [".align 3", ".balign 8", ".p2align 3"] {
        assert_eq!(compare(directive, mixed, 0x8000), Status::Proved);
        for bad in [
            [0xbf00, 0xf3af, 0x8003],
            [0xf3af, 0x8000, 0xf3af],
            [0x2001, 0xf3af, 0x8000],
        ] {
            assert!(matches!(compare(directive, bad, 0x8000), Status::Mismatch(_)));
        }
        assert!(matches!(compare(directive, mixed, 0x8001), Status::Mismatch(_)));
    }
    assert_eq!(compare(".p2align 3,0", [0; 3], 0x8000), Status::Proved);
    assert!(matches!(compare(".p2align 3,0", mixed, 0x8000), Status::Mismatch(_)));
}

#[test]
fn naked_c_copies_include_changed_instructions() {
    let source = r#"__attribute__((naked)) unsigned answer(void) {
        __asm__ volatile("movs r0, #7\n\tbx lr");
    }"#;
    let nm = "8004 4 T answer\n8000 4 T answer\n8000 4 T answer\n";
    for (a, b) in [(7, 7), (7, 9), (8, 7), (8, 9)] {
        let code = [a, 0x20, 0x70, 0x47, b, 0x20, 0x70, 0x47];
        let mut image = Image::from_raw(&code, 0x8000, nm).unwrap();
        image.profile = image.profile.declared(Some("cortex-m0"), None).unwrap();
        let prog = cverif::c::parse_text("naked.c", source, &cverif::c::Options::for_image(&image)).unwrap();
        let mut opts = Options::default();
        opts.only.push("answer".into());
        let r = verify(&prog, &image, &opts);
        assert!(r.absent.is_empty() && r.unmatched_only.is_empty());
        assert_eq!(r.funcs.len(), 2, "{}", describe(&r));
        for (f, (addr, value)) in r.funcs.iter().zip([(0x8000, a), (0x8004, b)]) {
            assert_eq!(f.addr, addr);
            assert!(f.assembly);
            if value == 7 {
                assert_eq!(f.status, Status::Proved);
            } else {
                assert!(matches!(f.status, Status::Mismatch(_)));
            }
        }
        assert_eq!(r.bin, (4 * (usize::from(a == 7) + usize::from(b == 7)), 8));
    }
}

/// The comparison of a naked function `answer` made of the assembly `body` (written as
/// in a C string) with `code`, of which the function is the first `size` bytes.
fn naked_status(body: &str, code: &[u8], size: usize, cpu: &str) -> Status {
    let source = format!("__attribute__((naked)) unsigned answer(void) {{ __asm__ volatile(\"{body}\"); }}");
    let mut image = Image::from_raw(code, 0x8000, &format!("8000 {size:08x} T answer\n")).unwrap();
    image.profile = image.profile.declared(Some(cpu), None).unwrap();
    let prog = cverif::c::parse_text("answer.c", &source, &cverif::c::Options::for_image(&image)).unwrap();
    let r = verify(&prog, &image, &Options::default());
    assert_eq!(r.funcs.len(), 1, "{body}\n{}", describe(&r));
    assert!(r.funcs[0].assembly, "{body}\n{}", describe(&r));
    r.funcs.into_iter().next().unwrap().status
}

/// Issue #255. An integer of an assembly text may carry a C suffix (`0x12345678u`, as a
/// macro of a C header gives it): GNU as reads the number and ignores the suffix.  A
/// spelling GNU as refuses is not read, and a binary with another value is a difference.
#[test]
fn integers_with_a_c_suffix_are_the_integer() {
    // ldr r0, [pc, #0]; bx lr; .word 0x12345678
    let code = [0x00, 0x48, 0x70, 0x47, 0x78, 0x56, 0x34, 0x12];
    let mut other = code;
    other[4] = 0x79;
    for cpu in ["cortex-m3", "cortex-m0"] {
        // The value in the literal pool the assembler puts after the function, and the value
        // as a word of the function.
        let bodies = |suffix: &str| {
            [
                (format!(r"ldr r0, =0x12345678{suffix}\n\tbx lr"), 4),
                (format!(r"ldr r0, [pc, #0]\n\tbx lr\n\t.word 0x12345678{suffix}"), 8),
            ]
        };
        for suffix in [
            "", "u", "U", "ul", "UL", "uL", "ull", "ULL", "l", "L", "ll", "lL", "lu", "LU", "llu",
        ] {
            for (body, size) in bodies(suffix) {
                assert_eq!(naked_status(&body, &code, size, cpu), Status::Proved, "{cpu}: {body}");
                assert!(
                    matches!(naked_status(&body, &other, size, cpu), Status::Mismatch(_)),
                    "{cpu}: {body}"
                );
            }
        }
        for suffix in ["uu", "lul", "lll", "ulu", "z", "i64", "h", "_u", " u"] {
            for (body, size) in bodies(suffix) {
                assert!(
                    matches!(naked_status(&body, &code, size, cpu), Status::Unsupported(_)),
                    "{cpu}: {body}"
                );
            }
        }
    }
    // Other spellings of a number, each with its value for GNU as: a leading 0 is octal,
    // and the operators have GNU as's ranks, which are not C's.
    let word = |text: &str, value: u32| {
        let mut code = vec![0x00, 0x48, 0x70, 0x47];
        code.extend_from_slice(&value.to_le_bytes());
        naked_status(
            &format!(r"ldr r0, [pc, #0]\n\tbx lr\n\t.word {text}"),
            &code,
            8,
            "cortex-m0",
        )
    };
    for (text, value) in [
        ("010", 8),
        ("010u", 8),
        ("0777UL", 0o777),
        ("0b101ull", 5),
        ("0B11", 3),
        ("0x1b", 0x1b),
        ("0x1f", 0x1f),
        ("0xbu", 0xb),
        ("'a'", 97),
        ("1 + 2 << 3", 17),
        ("4 + 2 & 3", 6),
        ("(2ul << 4u) | 010", 40),
        ("-8 / 3", 0xffff_fffe),
        ("-1 >> 40", 0x00ff_ffff),
    ] {
        assert_eq!(word(text, value), Status::Proved, "{text}");
        assert!(matches!(word(text, value ^ 2), Status::Mismatch(_)), "{text}");
    }
    assert!(matches!(word("010", 10), Status::Mismatch(_)));
    assert!(matches!(word("1 + 2 << 3", 24), Status::Mismatch(_)));
    for text in ["08", "019", "0x", "1B", "1bu", "0f1", "'\\\\''", "0x100000000"] {
        assert!(matches!(word(text, 0), Status::Unsupported(_)), "{text}");
    }
}

/// The numbers of an assembly file in the spellings GNU as has for one: the file is proved
/// against its own object, against the object of the same file with the same value written
/// otherwise, and against no object of a file with another value.
#[test]
fn numbers_of_an_assembly_file_are_read_as_gnu_as_reads_them() {
    if !have_gcc() {
        return;
    }
    let text = |word: &str| {
        format!(
            ".syntax unified\n.cpu cortex-m3\n.thumb\n.text\n.global f\n.type f,%function\n.thumb_func\n\
             f: movs r0, #0x10u\n movs r1, #020\n adds r0, #(1UL << 2) | 1\n ldr r2, =0x12345678u\n \
             ldr r3, [r2, #4UL]\n bx lr\n .ltorg\n .word {word}\n .word 0x12345678UL, 0b101ull, 010, 'a'\n \
             .equ N, -4\n .word N / 2\n .size f, .-f\n"
        )
    };
    let source = text("0x1bu");
    for same in ["0x1bu", "033", "27", "0b11011L", "0X1B", "3 + 3 << 3", "033ull"] {
        let image = build(&text(same), "s", &[]);
        let r = check(&image, &no_c(), &[("f.s", &source)]);
        assert_eq!(*status(&r, "f"), Status::Proved, "{same}\n{}", describe(&r));
    }
    for other in ["0x1cu", "33", "0b11010", "(3 + 3) << 3"] {
        let image = build(&text(other), "s", &[]);
        let r = check(&image, &no_c(), &[("f.s", &source)]);
        assert!(
            matches!(status(&r, "f"), Status::Mismatch(_)),
            "{other}\n{}",
            describe(&r)
        );
    }
}

/// Issue #253, for a function written in assembly: a load or store of several registers is
/// the instruction GNU as makes of it (of one register, a `ldr` or `str`), with LR or PC in
/// the list as with any other register; another list, base, direction or a write-back the
/// source does not have is a difference, and what GNU as has no instruction for is not read.
#[test]
fn multi_register_transfers_of_a_naked_function() {
    let status = |body: &str, code: &[u16]| {
        let bytes: Vec<u8> = code.iter().flat_map(|h| h.to_le_bytes()).collect();
        naked_status(body, &bytes, bytes.len(), "cortex-m3")
    };
    for (body, code) in [
        (r"ldmia r0, {r4, lr}\n\tbx lr", &[0xe890, 0x4010, 0x4770][..]),
        (r"ldmia r0, {r4, pc}", &[0xe890, 0x8010]),
        (r"ldmfd r0!, {r4, lr}\n\tbx lr", &[0xe8b0, 0x4010, 0x4770]),
        (r"ldmdb r0, {r4, lr}\n\tbx lr", &[0xe910, 0x4010, 0x4770]),
        (r"stmia r0, {r4, lr}\n\tbx lr", &[0xe880, 0x4010, 0x4770]),
        (r"stmea r0, {r4, lr}\n\tbx lr", &[0xe880, 0x4010, 0x4770]),
        (r"stmdb r0!, {r1, r2}\n\tbx lr", &[0xe920, 0x0006, 0x4770]),
        (r"ldmia r0!, {r1, r2}\n\tbx lr", &[0xc806, 0x4770]),
        (r"push {r4, lr}\n\tpop {r4, pc}", &[0xb510, 0xbd10]),
        (r"stmfd sp!, {r4, lr}\n\tldmia sp!, {r4, pc}", &[0xb510, 0xbd10]),
        (
            r"push {r4-r11, lr}\n\tpop {r4-r11, pc}",
            &[0xe92d, 0x4ff0, 0xe8bd, 0x8ff0],
        ),
        // One register: the `ldr` or `str` GNU as makes of it.
        (r"ldmia r0, {r4}\n\tbx lr", &[0x6804, 0x4770]),
        (r"ldmia r0, {r8}\n\tbx lr", &[0xf8d0, 0x8000, 0x4770]),
        (r"ldmia r0, {lr}\n\tbx lr", &[0xf8d0, 0xe000, 0x4770]),
        (r"ldmia r0!, {r8}\n\tbx lr", &[0xf850, 0x8b04, 0x4770]),
        (r"ldmdb r0, {r4}\n\tbx lr", &[0xf850, 0x4c04, 0x4770]),
        (r"ldmia sp, {r4}\n\tbx lr", &[0x9c00, 0x4770]),
        (r"stmia r0, {r4}\n\tbx lr", &[0x6004, 0x4770]),
        (r"stmdb r0!, {r8}\n\tbx lr", &[0xf840, 0x8d04, 0x4770]),
        (
            r"push {r8}\n\tpop {r8}\n\tbx lr",
            &[0xf84d, 0x8d04, 0xf85d, 0x8b04, 0x4770],
        ),
    ] {
        assert_eq!(status(body, code), Status::Proved, "{body}");
    }
    for (body, code) in [
        // another list, another base, a write-back, PC for LR, the other direction, a store
        (r"ldmia r0, {r4, lr}\n\tbx lr", &[0xe890, 0x4020, 0x4770][..]),
        (r"ldmia r0, {r4, lr}\n\tbx lr", &[0xe890, 0x4030, 0x4770]),
        (r"ldmia r0, {r4, lr}\n\tbx lr", &[0xe890, 0x0110, 0x4770]),
        (r"ldmia r0, {r4, lr}\n\tbx lr", &[0xe891, 0x4010, 0x4770]),
        (r"ldmia r0, {r4, lr}\n\tbx lr", &[0xe8b0, 0x4010, 0x4770]),
        (r"ldmia r0, {r4, lr}\n\tbx lr", &[0xe890, 0x8010, 0x4770]),
        (r"ldmia r0, {r4, lr}\n\tbx lr", &[0xe910, 0x4010, 0x4770]),
        (r"ldmia r0, {r4, lr}\n\tbx lr", &[0xe880, 0x4010, 0x4770]),
        (r"ldmia r0!, {r1, r2}\n\tbx lr", &[0xc906, 0x4770]),
        (r"ldmia r0!, {r1, r2}\n\tbx lr", &[0xc80a, 0x4770]),
        (r"ldmia r0!, {r1, r2}\n\tbx lr", &[0xc006, 0x4770]),
        // one register: another register, base, offset, size, a write-back
        (r"ldmia r0, {r4}\n\tbx lr", &[0x6805, 0x4770]),
        (r"ldmia r0, {r4}\n\tbx lr", &[0x680c, 0x4770]),
        (r"ldmia r0, {r4}\n\tbx lr", &[0x6844, 0x4770]),
        (r"ldmia r0, {r4}\n\tbx lr", &[0x7804, 0x4770]),
        (r"ldmia r0, {r4}\n\tbx lr", &[0xc810, 0x4770]),
        (r"ldmia r0, {r4}\n\tbx lr", &[0x6004, 0x4770]),
        (r"ldmia r0!, {r8}\n\tbx lr", &[0xf8d0, 0x8000, 0x4770]),
        (r"push {r8}\n\tbx lr", &[0xf84d, 0x8c04, 0x4770]),
        // the 32-bit `ldm` / `stm` of one register, which is UNPREDICTABLE and which no
        // assembler makes of the statement, nor of the `ldr` that does the same
        (r"ldmia r0, {r4}\n\tbx lr", &[0xe890, 0x0010, 0x4770]),
        (r"ldr r4, [r0]\n\tbx lr", &[0xe890, 0x0010, 0x4770]),
        (r"ldmia r0!, {r8}\n\tbx lr", &[0xe8b0, 0x0100, 0x4770]),
        (r"push {r8}\n\tbx lr", &[0xe92d, 0x0100, 0x4770]),
        (r"pop {r8}\n\tbx lr", &[0xe8bd, 0x0100, 0x4770]),
        // the base loaded and written back
        (r"ldmia r0!, {r1, r2}\n\tbx lr", &[0xe8b0, 0x0007, 0x4770]),
    ] {
        assert!(matches!(status(body, code), Status::Mismatch(_)), "{body}: {code:04x?}");
    }
    for body in [
        r"ldmia r0, {r4, sp}\n\tbx lr",
        r"ldmia r0, {r4, lr, pc}",
        r"stmia r0, {r4, pc}\n\tbx lr",
        r"ldmia r0!, {r0, r1}\n\tbx lr",
        r"ldmia pc, {r0, r1}\n\tbx lr",
        r"push {pc}\n\tbx lr",
        r"pop {r4, lr, pc}",
        r"ldmia.n r0, {r4, lr}\n\tbx lr",
        r"ldmib r0, {r4, lr}\n\tbx lr",
    ] {
        assert!(
            matches!(status(body, &[0xe890, 0x4010, 0x4770]), Status::Unsupported(_)),
            "{body}"
        );
    }
}

/// The same for an assembly file, as GNU as assembles it (the compiled reproducer): every
/// form of the family in one routine, and builds in which one statement is another.
#[test]
fn multi_register_transfers_of_an_assembly_file() {
    if !have_gcc() {
        return;
    }
    let text = |a: &str, b: &str| {
        format!(
            ".syntax unified\n.cpu cortex-m3\n.thumb\n.text\n.global f\n.type f,%function\n.thumb_func\n\
             f: push {{r4-r8, lr}}\n {a}\n ldmia r0!, {{r1, r2}}\n ldm r0, {{r0, r1}}\n ldmia r1, {{r4}}\n \
             {b}\n ldmia r1!, {{r8}}\n ldmdb r1, {{r5, r6}}\n ldmea r1!, {{r7}}\n stmia r1, {{r4, r5}}\n \
             stmia r1!, {{r4, r5}}\n stmia.w r1!, {{r4, r5}}\n stmdb r1!, {{r4, lr}}\n stmfd r1, {{r4}}\n \
             stmea r1, {{r8}}\n push {{r8}}\n pop {{r8}}\n push {{lr}}\n pop {{lr}}\n it eq\n ldmiaeq r1, {{r4, lr}}\n \
             pop {{r4-r8, pc}}\n .size f, .-f\n"
        )
    };
    let source = text("ldmia r0, {r4, lr}", "ldmia r1, {r8}");
    let image = build(&source, "s", &[]);
    let r = check(&image, &no_c(), &[("f.s", &source)]);
    assert_eq!(*status(&r, "f"), Status::Proved, "{}", describe(&r));
    for (a, b) in [
        ("ldmia r0, {r5, lr}", "ldmia r1, {r8}"),
        ("ldmia r0, {r4, r12}", "ldmia r1, {r8}"),
        ("ldmia r1, {r4, lr}", "ldmia r1, {r8}"),
        ("ldmia r0!, {r4, lr}", "ldmia r1, {r8}"),
        ("ldmdb r0, {r4, lr}", "ldmia r1, {r8}"),
        ("stmia r0, {r4, lr}", "ldmia r1, {r8}"),
        ("ldmia r0, {r4, lr}", "ldmia r1, {r7}"),
        ("ldmia r0, {r4, lr}", "ldmia r1!, {r8}"),
        ("ldmia r0, {r4, lr}", "ldmia r2, {r8}"),
        ("ldmia r0, {r4, lr}", "ldr r8, [r1, #4]"),
    ] {
        let image = build(&text(a, b), "s", &[]);
        let r = check(&image, &no_c(), &[("f.s", &source)]);
        assert!(
            matches!(status(&r, "f"), Status::Mismatch(_)),
            "{a} / {b}\n{}",
            describe(&r)
        );
    }
}
