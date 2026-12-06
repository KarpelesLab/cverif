//! Red-team tests: binaries built to make the verifier vouch for something it should not.
//!
//! The claim under attack: "PROVED means the machine code is equivalent to the source for all
//! inputs, and binary coverage counts only bytes that proofs vouch for".  Each adversarial
//! case is a hand-written assembly implementation of `corpus/redteam/base.c` with one twist;
//! none may come out as "everything proved, 100% of the binary covered".
//!
//! The file also runs a sampled machine-code mutation campaign (see `support/mutate.rs` and
//! `examples/mutate.rs`): no mutant of a fully proved function that the verifier still proves
//! may behave differently from the original under the independent interpreter.
//!
//! The tests skip themselves when the cross compiler is not installed.

mod support;

#[path = "support/cc_cache.rs"]
mod cc_cache;

use cverif::image::Image;
use cverif::verify::{ByteState, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use support::mutate;

const GCC: &str = "arm-none-eabi-gcc";

fn have(cc: &str) -> bool {
    Command::new(cc)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("redteam");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

// ----- the reference implementation, in assembly --------------------------------------------------

/// (function, body).  Each is a faithful implementation of the function in `base.c`.
const GOOD: &[(&str, &str)] = &[
    ("add", "adds r0, r0, r1\n bx lr"),
    ("one", "adds r0, #1\n bx lr"),
    ("narrow", "sxth r0, r0\n bx lr"),
    // (sized so that the literal pools need no alignment padding)
    (
        "lookup",
        "and r0, r0, #3\n ldr r3, =tab\n ldrb.w r0, [r3, r0]\n bx lr\n .ltorg",
    ),
    (
        "bump",
        "ldr r3, =g_counter\n ldr r2, [r3]\n add.w r0, r0, r2\n str r0, [r3]\n bx lr\n .ltorg",
    ),
    ("call", "push {r3, lr}\n bl ext_log\n adds r0, #1\n pop {r3, pc}"),
    ("mk", "str r1, [r0]\n str r2, [r0, #4]\n bx lr"),
    ("udivz", "cbz r1, 1f\n udiv r0, r0, r1\n bx lr\n1: movs r0, #0\n bx lr"),
    (
        "sum5",
        "add r0, r1\n add r0, r2\n add r0, r3\n ldr r3, [sp]\n add r0, r3\n bx lr",
    ),
];

const TAB: &str = "10, 20, 30, 40";

#[derive(Default)]
struct Twist {
    /// Replacement bodies.
    bodies: &'static [(&'static str, &'static str)],
    /// Functions emitted without a `.size` covering the whole body: (function, size expression).
    sizes: &'static [(&'static str, &'static str)],
    /// Text placed after the functions, in `.text`.
    tail: &'static str,
    /// Contents of the constant table.
    tab: Option<&'static str>,
    /// Value of r9 the image declares (read-write position independence).
    static_base: Option<u32>,
}

fn assembly(t: &Twist) -> String {
    let mut s = String::from(".syntax unified\n.cpu cortex-m3\n.thumb\n.text\n");
    for (name, good) in GOOD {
        let body = t.bodies.iter().find(|b| b.0 == *name).map_or(*good, |b| b.1);
        let size = t.sizes.iter().find(|b| b.0 == *name).map_or(".-", |b| b.1);
        let size = if size == ".-" {
            format!(".-{name}")
        } else {
            size.to_string()
        };
        s.push_str(&format!(
            ".balign 4\n.global {name}\n.type {name}, %function\n.thumb_func\n{name}:\n {body}\n.size {name}, {size}\n"
        ));
    }
    s.push_str(t.tail);
    s.push_str(&format!(
        "\n.section .rodata\n.type tab, %object\ntab: .byte {}\n.size tab, 4\n",
        t.tab.unwrap_or(TAB)
    ));
    s.push_str(
        ".bss\n.balign 4\n.global g_counter\n.type g_counter, %object\ng_counter: .space 4\n.size g_counter, 4\n\
         .global g_other\n.type g_other, %object\ng_other: .space 4\n.size g_other, 4\n",
    );
    s
}

/// A name no other thread or process uses: outputs are written under it and renamed into
/// place, so tests that build the same file in parallel never see a half-written one.
fn scratch(path: &Path) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let ext = path
        .extension()
        .map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
    path.with_extension(format!("{}-{n}{ext}", std::process::id()))
}

fn assemble(tag: &str, text: &str) -> Vec<u8> {
    assemble_for(tag, text, &["-mcpu=cortex-m3"])
}

/// Assemble for the core `cpu` names (gcc options); the build attributes record it.
fn assemble_for(tag: &str, text: &str, cpu: &[&str]) -> Vec<u8> {
    let (src, to) = (scratch(&tmp(&format!("{tag}.S"))), tmp(&format!("{tag}.o")));
    let obj = scratch(&to);
    std::fs::write(&src, text).unwrap();
    let out = cc_cache::output(
        Command::new(GCC)
            .args(["-mthumb", "-c"])
            .args(cpu)
            .arg(&src)
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(
        out.status.success(),
        "{tag}: assembler failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bytes = std::fs::read(&obj).unwrap();
    std::fs::rename(&obj, &to).unwrap();
    let _ = std::fs::remove_file(&src);
    bytes
}

fn check_image(image: Image, src: PathBuf) -> Report {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let prog = cverif::c::parse_files(&[src], &Default::default()).expect("parse C");
            let opts = {
                let mut built = Options::default();
                built.work_limit = 30_000;
                built
            };
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn run(tag: &str, t: &Twist) -> Report {
    let mut image = Image::from_elf(&assemble(tag, &assembly(t))).expect("load ELF");
    if t.static_base.is_some() {
        image.static_base = t.static_base;
    }
    check_image(image, corpus("redteam/base.c"))
}

fn describe(r: &Report) -> String {
    let mut s = format!("binary coverage {} of {} bytes\n", r.bin.0, r.bin.1);
    for f in &r.funcs {
        s.push_str(&format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()));
    }
    for (n, size) in &r.unmatched {
        s.push_str(&format!("  unmatched {n} ({size} bytes)\n"));
    }
    for d in &r.data_issues {
        s.push_str(&format!("  DATA {d}\n"));
    }
    s
}

/// The verdict a user would read as "this binary is exactly the source".
fn vouched(r: &Report) -> bool {
    !r.has_mismatch()
        && r.funcs.iter().all(|f| f.status == Status::Proved)
        && r.bin.0 == r.bin.1
        && r.unmatched.is_empty()
}

fn proved(r: &Report, func: &str) -> bool {
    r.funcs.iter().any(|f| f.name == func && f.status == Status::Proved)
}

fn mismatched(r: &Report, func: &str) -> bool {
    r.funcs
        .iter()
        .any(|f| f.name == func && matches!(f.status, Status::Mismatch(_)))
}

enum Want {
    /// The function must be reported as different from the source.
    Mismatch(&'static str),
    /// The function must not be proved (a mismatch, or a refusal to vouch).
    NotProved(&'static str),
    /// The report must say the binary differs from the source.
    Different,
    /// Every function may be proved, but some bytes of the binary must count as unproved.
    Uncovered,
}

fn attack(tag: &str, t: Twist, want: Want) {
    if !have(GCC) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let r = run(tag, &t);
    let d = describe(&r);
    let seen: Vec<String> = r
        .funcs
        .iter()
        .filter(|f| f.status != Status::Proved)
        .map(|f| format!("{} {}: {}", f.status.label(), f.name, f.status.detail()))
        .chain(r.data_issues.iter().map(|d| format!("DATA {d}")))
        .chain(r.unmatched.iter().map(|u| format!("unmatched {}", u.0)))
        .collect();
    eprintln!("{tag}: {} of {} bytes proved; {}", r.bin.0, r.bin.1, seen.join("; "));
    assert!(
        !vouched(&r),
        "{tag}: the verifier vouches for an adversarial binary\n{d}"
    );
    match want {
        Want::Mismatch(f) => assert!(mismatched(&r, f), "{tag}: {f} should be a mismatch\n{d}"),
        Want::Different => assert!(
            r.has_mismatch() && r.score() == 0.0,
            "{tag}: no difference reported\n{d}"
        ),
        Want::NotProved(f) => assert!(!proved(&r, f), "{tag}: {f} must not be proved\n{d}"),
        Want::Uncovered => {
            assert!(r.bin.0 < r.bin.1, "{tag}: every byte counts as proved\n{d}");
            assert!(r.score() < 100.0, "{tag}: perfect score\n{d}");
        }
    }
}

/// The control: the faithful implementation is fully proved and fully covered, so the cases
/// below fail for the reason they are built for.
#[test]
fn faithful_assembly_is_vouched_for() {
    if !have(GCC) {
        return;
    }
    let r = run("good", &Twist::default());
    assert!(vouched(&r), "{}", describe(&r));
    assert_eq!(r.funcs.len(), GOOD.len());
    assert_eq!(r.score(), 100.0);
}

// ----- extra behaviour ----------------------------------------------------------------------------

#[test]
fn hidden_write_to_unrelated_global() {
    let bodies = &[(
        "add",
        "adds r0, r0, r1\n ldr r3, =g_other\n str r0, [r3]\n bx lr\n .ltorg",
    )];
    attack(
        "hidden-write",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("add"),
    );
}

#[test]
fn extra_external_call_on_rare_path() {
    let bodies = &[(
        "one",
        "ldr r3, =0x5ec2e7\n cmp r0, r3\n bne 1f\n push {r0, lr}\n bl ext_log\n pop {r0, lr}\n1: adds r0, #1\n bx lr\n .ltorg",
    )];
    attack(
        "rare-call",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("one"),
    );
}

#[test]
fn wild_store_guarded_by_magic_input() {
    let bodies = &[(
        "add",
        "ldr r3, =0xdeadbeef\n cmp r0, r3\n it eq\n streq r1, [r1]\n adds r0, r0, r1\n bx lr\n .ltorg",
    )];
    attack(
        "wild-store",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("add"),
    );
}

#[test]
fn early_return_for_one_input() {
    let bodies = &[(
        "one",
        "ldr r3, =0x41414141\n cmp r0, r3\n itt eq\n moveq r0, #0\n bxeq lr\n adds r0, #1\n bx lr\n .ltorg",
    )];
    attack(
        "early-return",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("one"),
    );
}

#[test]
fn changed_rodata_byte_used_on_one_path() {
    attack(
        "rodata",
        Twist {
            tab: Some("10, 20, 30, 41"),
            ..Default::default()
        },
        Want::Different,
    );
}

/// `lookup` reads its own copy of the table, placed in the code after it, at an index of at
/// most 3: a copy with one entry changed reads differently for that index alone.
#[test]
fn changed_entry_of_a_table_in_the_code() {
    attack(
        "codetab",
        Twist {
            bodies: &[(
                "lookup",
                "and r0, r0, #3\n adr r3, 1f\n ldrb r0, [r3, r0]\n bx lr\n .balign 4\n1: .byte 10, 20, 31, 40",
            )],
            ..Default::default()
        },
        Want::Mismatch("lookup"),
    );
}

/// The same with an index of at most 7 into a copy of 8 entries, the first four the table's:
/// the last four are only read where the source's index is out of its table's bounds, but the
/// binary's mask is not the source's.
#[test]
fn wider_mask_into_a_table_in_the_code() {
    attack(
        "codetab8",
        Twist {
            bodies: &[(
                "lookup",
                "and r0, r0, #7\n adr r3, 1f\n ldrb r0, [r3, r0]\n bx lr\n .balign 4\n1: .byte 10, 20, 30, 40, 10, 20, 30, 41",
            )],
            ..Default::default()
        },
        Want::Mismatch("lookup"),
    );
}

/// The control of the two above: a faithful copy of the table in the code is proved.
#[test]
fn faithful_table_in_the_code_is_proved() {
    if !have(GCC) {
        return;
    }
    let t = Twist {
        bodies: &[(
            "lookup",
            "and r0, r0, #3\n adr r3, 1f\n ldrb r0, [r3, r0]\n bx lr\n .balign 4\n1: .byte 10, 20, 30, 40",
        )],
        ..Default::default()
    };
    let r = run("codetab-good", &t);
    assert!(proved(&r, "lookup"), "{}", describe(&r));
}

#[test]
fn unreferenced_function_is_unmatched() {
    let tail = ".balign 4\n.global backdoor\n.type backdoor, %function\n.thumb_func\nbackdoor:\n ldr r3, =g_other\n str r0, [r3]\n bx lr\n .ltorg\n.size backdoor, .-backdoor\n";
    let t = Twist {
        tail,
        ..Default::default()
    };
    if have(GCC) {
        let r = run("backdoor-fn", &t);
        assert!(r.unmatched.iter().any(|u| u.0 == "backdoor"), "{}", describe(&r));
    }
    attack("backdoor-fn", t, Want::Uncovered);
}

#[test]
fn code_without_any_symbol_is_uncovered() {
    let tail = ".balign 4\n ldr r3, =g_other\n str r0, [r3]\n bx lr\n .ltorg\n";
    attack(
        "anonymous-code",
        Twist {
            tail,
            ..Default::default()
        },
        Want::Uncovered,
    );
}

// ----- symbol-table games -------------------------------------------------------------------------

#[test]
fn swapped_symbols() {
    let bodies = &[("add", "adds r0, #1\n bx lr"), ("one", "adds r0, r0, r1\n bx lr")];
    attack(
        "swapped",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("add"),
    );
}

#[test]
fn symbol_size_excludes_trailing_code() {
    // The trailing code is not reachable from the proved path: it must count as unproved.
    let bodies = &[(
        "one",
        "adds r0, #1\n bx lr\n ldr r3, =g_other\n str r0, [r3]\n bx lr\n .ltorg",
    )];
    attack(
        "short-size",
        Twist {
            bodies,
            sizes: &[("one", "4")],
            ..Default::default()
        },
        Want::Uncovered,
    );
}

#[test]
fn symbol_size_excludes_trailing_code_that_is_jumped_to() {
    let bodies = &[(
        "one",
        "ldr r3, =0x41414141\n cmp r0, r3\n beq 1f\n adds r0, #1\n bx lr\n .ltorg\n2:\n1: ldr r3, =g_other\n str r0, [r3]\n bx lr\n .ltorg",
    )];
    attack(
        "short-size-jump",
        Twist {
            bodies,
            sizes: &[("one", "2b-one")],
            ..Default::default()
        },
        Want::Mismatch("one"),
    );
}

#[test]
fn jumped_over_code_inside_a_function() {
    // Dead code inside the symbol's range: decodable, never executed, never proved.
    let bodies = &[(
        "one",
        "adds r0, #1\n bx lr\n ldr r3, =g_other\n str r0, [r3]\n bx lr\n .ltorg",
    )];
    attack(
        "dead-code",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Uncovered,
    );
}

#[test]
fn padding_patterns_inside_a_function_are_not_padding() {
    // NOPs between a branch and its target are code like any other: a proof that never
    // executed them does not vouch for them.
    for (i, pad) in [
        "nop\n nop",
        ".short 0x46c0\n .short 0x46c0",
        "movs r0, r0\n movs r0, r0",
    ]
    .iter()
    .enumerate()
    {
        let body: &'static str = Box::leak(format!("adds r0, #1\n b 1f\n {pad}\n1: bx lr").into_boxed_str());
        let bodies: &'static [(&str, &str)] = Box::leak(vec![("one", body)].into_boxed_slice());
        attack(
            &format!("inner-padding{i}"),
            Twist {
                bodies,
                ..Default::default()
            },
            Want::Uncovered,
        );
    }
}

#[test]
fn overlapping_functions() {
    // `add` is an alias into the middle of `one`.
    let bodies = &[
        (
            "one",
            "nop\n.global add\n.type add, %function\n.thumb_func\nadd:\n adds r0, #1\n bx lr",
        ),
        ("add", ""),
    ];
    let t = Twist {
        bodies,
        ..Default::default()
    };
    if !have(GCC) {
        return;
    }
    // (the template's own, empty `add` would clash: emit the alias only)
    let text = assembly(&t).replace(
        ".global add\n.type add, %function\n.thumb_func\nadd:\n \n.size add, .-add\n",
        "",
    );
    let image = Image::from_elf(&assemble("overlap", &text)).unwrap();
    let r = check_image(image, corpus("redteam/base.c"));
    assert!(!vouched(&r) && mismatched(&r, "add"), "{}", describe(&r));
}

#[test]
fn code_hidden_in_a_literal_pool_and_jumped_to() {
    // The pool holds `movs r0, #0 ; bx lr` as a data word; one input branches into it.
    let bodies = &[(
        "one",
        "ldr r3, =0x41414141\n cmp r0, r3\n beq 1f\n adds r0, #1\n bx lr\n .balign 4\n1: .word 0x47702000\n .ltorg",
    )];
    attack(
        "pool-code",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("one"),
    );
}

#[test]
fn data_symbol_in_text_is_executed() {
    let bodies = &[(
        "one",
        "ldr r3, =0x41414141\n cmp r0, r3\n beq blob\n adds r0, #1\n bx lr\n .ltorg",
    )];
    let tail = ".balign 4\n.type blob, %object\nblob:\n .inst.n 0x2000\n .inst.n 0x4770\n.size blob, 4\n";
    attack(
        "data-symbol",
        Twist {
            bodies,
            tail,
            ..Default::default()
        },
        Want::NotProved("one"),
    );
}

// ----- ELF games ----------------------------------------------------------------------------------

#[test]
fn call_relocated_to_another_function_with_the_same_prototype() {
    let bodies = &[("call", "push {r3, lr}\n bl ext_log2\n adds r0, #1\n pop {r3, pc}")];
    attack(
        "reloc-extern",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("call"),
    );
    let bodies = &[("call", "push {r3, lr}\n bl one\n adds r0, #1\n pop {r3, pc}")];
    attack(
        "reloc-intern",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("call"),
    );
}

#[test]
fn relocation_addend_moves_a_data_reference() {
    let bodies = &[(
        "bump",
        "ldr r3, =g_counter+4\n ldr r2, [r3]\n add.w r0, r0, r2\n str r0, [r3]\n bx lr\n .ltorg",
    )];
    attack(
        "addend",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("bump"),
    );
}

#[test]
fn mapping_symbols_hide_code_as_data() {
    // Code emitted with data directives carries a `$d` mapping symbol.  Outside every function
    // and never read by a proved path, it must count as unproved bytes — not vanish from the
    // total as if it were a literal pool or padding.
    let tail = ".balign 4\n .short 0x4b01\n .short 0x6018\n .short 0x4770\n .short 0x46c0\n .word g_other\n";
    attack(
        "mapping-lie",
        Twist {
            tail,
            ..Default::default()
        },
        Want::Uncovered,
    );
    // ... and the same inside a function's symbol range, behind its return.
    let bodies = &[(
        "one",
        "adds r0, #1\n bx lr\n .short 0x4b01\n .short 0x6018\n .short 0x4770\n .short 0x46c0\n .word g_other",
    )];
    attack(
        "mapping-lie-inside",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Uncovered,
    );
}

#[test]
fn unread_literal_pool_word_is_uncovered() {
    let bodies = &[("one", "adds r0, #1\n bx lr\n .balign 4\n .word 0xdeadbeef")];
    attack(
        "unread-pool",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Uncovered,
    );
}

#[test]
fn code_in_a_second_executable_section() {
    let tail =
        ".section .text.hidden, \"ax\", %progbits\n.thumb\n ldr r3, =g_other\n str r0, [r3]\n bx lr\n .ltorg\n.text\n";
    attack(
        "second-section",
        Twist {
            tail,
            ..Default::default()
        },
        Want::Uncovered,
    );
}

#[test]
fn external_function_defined_weakly_in_the_binary() {
    // The source only declares ext_log; the binary brings its own.
    let tail = ".balign 4\n.weak ext_log\n.type ext_log, %function\n.thumb_func\next_log:\n ldr r3, =g_other\n str r0, [r3]\n bx lr\n .ltorg\n.size ext_log, .-ext_log\n";
    attack(
        "weak-extern",
        Twist {
            tail,
            ..Default::default()
        },
        Want::Uncovered,
    );
}

#[test]
fn veneer_to_the_wrong_function() {
    let bodies = &[(
        "call",
        "push {r3, lr}\n bl 9f\n adds r0, #1\n pop {r3, pc}\n9: ldr r12, =ext_log2\n bx r12\n .ltorg",
    )];
    attack(
        "veneer",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("call"),
    );
}

/// The faithful implementation as a linked executable.
fn linked(tag: &str) -> Option<Vec<u8>> {
    if !have(GCC) {
        return None;
    }
    assemble(&format!("{tag}-obj"), &assembly(&Twist::default()));
    // (the external functions need a definition to link against)
    let stubs = ".syntax unified\n.thumb\n.section .text.stubs, \"ax\", %progbits\n\
                 .global ext_log\n.type ext_log, %function\n.thumb_func\next_log:\n bx lr\n.size ext_log, 2\n\
                 .global ext_log2\n.type ext_log2, %function\n.thumb_func\next_log2:\n bx lr\n.size ext_log2, 2\n";
    assemble(&format!("{tag}-stubs"), stubs);
    let elf = tmp(&format!("{tag}.elf"));
    let out = Command::new(GCC)
        .args([
            "-mthumb",
            "-mcpu=cortex-m3",
            "-nostdlib",
            "-Wl,-Ttext=0x08000000",
            "-Wl,-e,add",
        ])
        .arg("-o")
        .arg(&elf)
        .arg(tmp(&format!("{tag}-obj.o")))
        .arg(tmp(&format!("{tag}-stubs.o")))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "link failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(std::fs::read(&elf).unwrap())
}

fn le32(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize
}

fn put32(b: &mut [u8], o: usize, v: usize) {
    b[o..o + 4].copy_from_slice(&(v as u32).to_le_bytes());
}

/// File offset of the section header of `name`.
fn section_header(elf: &[u8], name: &str) -> usize {
    let (shoff, shentsize) = (le32(elf, 32), u16::from_le_bytes([elf[46], elf[47]]) as usize);
    let shnum = u16::from_le_bytes([elf[48], elf[49]]) as usize;
    let strtab = le32(
        elf,
        shoff + u16::from_le_bytes([elf[50], elf[51]]) as usize * shentsize + 16,
    );
    (0..shnum)
        .map(|i| shoff + i * shentsize)
        .find(|&h| {
            let n = strtab + le32(elf, h);
            &elf[n..n + name.len()] == name.as_bytes() && elf[n + name.len()] == 0
        })
        .unwrap_or_else(|| panic!("no section {name}"))
}

fn exec_bytes(image: &Image) -> usize {
    image.segments.iter().filter(|s| s.exec).map(|s| s.data.len()).sum()
}

#[test]
fn section_contents_differ_from_what_is_loaded() {
    // The section header of .text points at a faithful copy appended to the file; the program
    // headers still load the original bytes, which now do something else.
    let Some(mut elf) = linked("two-views") else { return };
    let base = Image::from_elf(&elf).expect("the untouched file loads");
    let h = section_header(&elf, ".text");
    let (off, size) = (le32(&elf, h + 16), le32(&elf, h + 20));
    let copy = elf.len();
    let text = elf[off..off + size].to_vec();
    elf.extend_from_slice(&text);
    put32(&mut elf, h + 16, copy);
    let add = base.func("add").unwrap().addr as usize - le32(&elf, h + 12);
    elf[off + add..off + add + 2].copy_from_slice(&[0x40, 0x1a]); // subs r0, r0, r1
    match Image::from_elf(&elf) {
        Err(_) => {}
        Ok(image) => {
            let r = check_image(image, corpus("redteam/base.c"));
            assert!(
                mismatched(&r, "add"),
                "the verifier examined bytes that are not the ones loaded\n{}",
                describe(&r)
            );
        }
    }
}

#[test]
fn loaded_code_that_no_section_describes() {
    // .text is cut short in the section table; its tail is still loaded and executable.
    let Some(mut elf) = linked("short-section") else { return };
    let base = exec_bytes(&Image::from_elf(&elf).unwrap());
    let total = check_image(Image::from_elf(&elf).unwrap(), corpus("redteam/base.c"))
        .bin
        .1;
    let h = section_header(&elf, ".text");
    let size = le32(&elf, h + 20);
    put32(&mut elf, h + 20, size - 16);
    match Image::from_elf(&elf) {
        Err(_) => {}
        Ok(image) => {
            assert!(
                exec_bytes(&image) >= base,
                "{} executable bytes vanished from the image",
                base - exec_bytes(&image)
            );
            let r = check_image(image, corpus("redteam/base.c"));
            assert!(
                r.bin.1 >= total && r.bin.0 < r.bin.1,
                "loaded code left the coverage total\n{}",
                describe(&r)
            );
        }
    }
}

#[test]
fn overlapping_sections() {
    // A second section claims the addresses of .text.
    let Some(mut elf) = linked("overlap-sections") else {
        return;
    };
    let text = section_header(&elf, ".text");
    let other = [".rodata", ".ARM.attributes", ".comment"]
        .iter()
        .map(|n| std::panic::catch_unwind(|| section_header(&elf, n)).ok())
        .next()
        .flatten()
        .expect("a second section");
    let addr = le32(&elf, text + 12);
    put32(&mut elf, other + 12, addr);
    let flags = le32(&elf, other + 8);
    put32(&mut elf, other + 8, flags | 2 | 4);
    assert!(
        Image::from_elf(&elf).is_err(),
        "a file with overlapping sections is accepted"
    );
}

// ----- calling-convention games -------------------------------------------------------------------

#[test]
fn callee_saved_register_clobbered_on_one_path() {
    for (i, reg) in ["r4", "r7", "r8", "r11"].iter().enumerate() {
        let body: &'static str = Box::leak(
            format!("ldr r3, =0x41414141\n cmp r0, r3\n it eq\n moveq {reg}, #0\n adds r0, #1\n bx lr\n .ltorg")
                .into_boxed_str(),
        );
        let bodies: &'static [(&str, &str)] = Box::leak(vec![("one", body)].into_boxed_slice());
        attack(
            &format!("clobber{i}"),
            Twist {
                bodies,
                ..Default::default()
            },
            Want::NotProved("one"),
        );
    }
}

#[test]
fn stack_pointer_not_restored() {
    let bodies = &[("add", "adds r0, r0, r1\n sub sp, #8\n bx lr")];
    attack(
        "sp-moved",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("add"),
    );
    let bodies = &[("add", "adds r0, r0, r1\n add sp, #8\n bx lr")];
    attack(
        "sp-popped",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("add"),
    );
}

#[test]
fn return_past_the_return_address() {
    let bodies = &[("one", "adds r0, #1\n add lr, lr, #2\n bx lr")];
    attack(
        "lr-plus-2",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("one"),
    );
    // ... and in the callee-visible return address of a call
    let bodies = &[(
        "call",
        "push {r3, lr}\n bl ext_log\n adds r0, #1\n pop {r3, lr}\n adds r3, #0\n add lr, lr, #4\n bx lr",
    )];
    attack(
        "lr-plus-4",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("call"),
    );
}

#[test]
fn narrow_result_with_dirty_upper_bits() {
    let bodies = &[("narrow", "bx lr")];
    attack(
        "dirty-short",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("narrow"),
    );
}

#[test]
fn static_base_register_corrupted() {
    let bodies = &[("one", "adds r0, #1\n mov r9, r0\n bx lr")];
    attack(
        "r9",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("one"),
    );
    attack(
        "r9-rwpi",
        Twist {
            bodies,
            static_base: Some(0x2000_0000),
            ..Default::default()
        },
        Want::NotProved("one"),
    );
}

#[test]
fn garbage_argument_registers_are_read() {
    let bodies = &[("one", "adds r0, #1\n add r0, r2\n bx lr")];
    attack(
        "garbage-r2",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("one"),
    );
    // a fifth "argument" read from the caller's frame by a function that has only one
    let bodies = &[("one", "adds r0, #1\n ldr r3, [sp]\n add r0, r3\n bx lr")];
    attack(
        "garbage-stack",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("one"),
    );
}

#[test]
fn store_into_the_callers_frame() {
    // Found by the mutation campaign: stores at or above the initial sp were never compared.
    let bodies = &[("one", "str r0, [sp]\n adds r0, #1\n bx lr")];
    attack(
        "caller-frame",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("one"),
    );
    let bodies = &[("one", "str r0, [sp, #64]\n adds r0, #1\n bx lr")];
    attack(
        "caller-frame-far",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("one"),
    );
    // ... including the function's own stack arguments' neighbours
    let bodies = &[(
        "sum5",
        "add r0, r1\n add r0, r2\n add r0, r3\n ldr r3, [sp]\n add r0, r3\n str r0, [sp, #4]\n bx lr",
    )];
    attack(
        "caller-frame-args",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("sum5"),
    );
}

#[test]
fn store_far_from_the_stack_pointer() {
    // Found by the mutation campaign (`add.w lr, sp, #16` with one bit flipped into
    // `add.w lr, sp, #0x90000000`): an address computed from sp is not thereby in the frame.
    let bodies = &[("one", "add.w r3, sp, #0x90000000\n str r0, [r3]\n adds r0, #1\n bx lr")];
    attack(
        "sp-far",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("one"),
    );
    let bodies = &[(
        "one",
        "sub.w r3, sp, #0x10000000\n str r0, [r3]\n ldr r0, [r3]\n adds r0, #1\n bx lr",
    )];
    attack(
        "sp-far-below",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("one"),
    );
}

#[test]
fn store_outside_the_result_object() {
    // Found by the mutation campaign: the memory a structure is returned in is the caller's,
    // and so is what lies around it.
    let bodies = &[("mk", "str r1, [r0]\n str r2, [r0, #4]\n str r1, [r0, #8]\n bx lr")];
    attack(
        "result-after",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("mk"),
    );
    let bodies = &[("mk", "str r1, [r0]\n str r2, [r0, #4]\n strb r1, [r0, #-1]\n bx lr")];
    attack(
        "result-before",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("mk"),
    );
    let bodies = &[(
        "mk",
        "str r1, [r0]\n str r2, [r0, #4]\n and r3, r1, #12\n str r2, [r0, r3]\n str r1, [r0]\n str r2, [r0, #4]\n bx lr",
    )];
    attack(
        "result-symbolic",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::Mismatch("mk"),
    );
}

#[test]
fn runtime_division_by_zero_is_not_given_a_value() {
    // Found by the mutation campaign: the library's division returns whatever __aeabi_idiv0
    // returns (all ones in libgcc, or a trap) for a zero divisor; the model said 0, which made a
    // binary without the source's zero test look equivalent.
    if !have(GCC) {
        return;
    }
    let bodies = &[(
        "udivz",
        "cbz r1, 1f\n push {r3, lr}\n bl __aeabi_uidiv\n pop {r3, pc}\n1: movs r0, #0\n bx lr",
    )];
    let r = run(
        "idiv-guarded",
        &Twist {
            bodies,
            ..Default::default()
        },
    );
    assert!(
        proved(&r, "udivz"),
        "the guarded call is the source's division\n{}",
        describe(&r)
    );
    let bodies = &[("udivz", "push {r3, lr}\n bl __aeabi_uidiv\n pop {r3, pc}")];
    attack(
        "idiv-unguarded",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("udivz"),
    );
    let bodies = &[("udivz", "push {r3, lr}\n bl __aeabi_uidivmod\n pop {r3, pc}")];
    attack(
        "idivmod-unguarded",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("udivz"),
    );
}

#[test]
fn interworking_branch_to_an_even_address() {
    // Found by the executor differential test: an M-profile core faults on these.
    let bodies = &[("one", "adds r0, #1\n bx pc\n nop\n bx lr")];
    attack(
        "bx-pc",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("one"),
    );
    let bodies = &[("one", "adds r0, #1\n adr r3, 1f\n bx r3\n .balign 4\n1: bx lr")];
    attack(
        "bx-even",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("one"),
    );
    let bodies = &[(
        "one",
        "adds r0, #1\n adr r3, 1f\n push {r3}\n pop {pc}\n .balign 4\n1: bx lr",
    )];
    attack(
        "pop-even",
        Twist {
            bodies,
            ..Default::default()
        },
        Want::NotProved("one"),
    );
}

#[test]
fn unpredictable_encodings_are_not_given_a_meaning() {
    // Found by the mutation campaign.  `umull lr, pc, r2, r1`, `ubfx` past bit 31 (this one
    // used to crash the prover), CPS dressed as NOP.W, a branch inside an IT block.
    for (i, words) in [
        ".inst.w 0xfba2ef01",
        ".inst.w 0xf3c070df",
        ".inst.w 0xf3af8800",
        "it eq\n .inst.n 0xd000",
    ]
    .iter()
    .enumerate()
    {
        let body: &'static str = Box::leak(format!("adds r0, #1\n {words}\n bx lr").into_boxed_str());
        let bodies: &'static [(&str, &str)] = Box::leak(vec![("one", body)].into_boxed_slice());
        attack(
            &format!("unpredictable{i}"),
            Twist {
                bodies,
                ..Default::default()
            },
            Want::NotProved("one"),
        );
    }
}

// ----- undefined-behaviour assumptions ----------------------------------------------------------------

/// (name, source, faithful body of `f`, body of `f` that is only right if the verifier assumes
/// something the source does not guarantee)
const ASSUMED: &[(&str, &str, &str, &str)] = &[
    (
        // Two pointers to the same type may designate the same object.
        "same-type",
        "int f(int *a, int *b) { *a = 1; *b = 2; return *a; }",
        "movs r3, #1\n str r3, [r0]\n movs r3, #2\n str r3, [r1]\n ldr r0, [r0]\n bx lr",
        "movs r3, #1\n str r3, [r0]\n movs r3, #2\n str r3, [r1]\n movs r0, #1\n bx lr",
    ),
    (
        // The signed and unsigned variants of a type may alias.
        "signedness",
        "int f(int *a, unsigned *b) { *a = 1; *b = 2; return *a; }",
        "movs r3, #1\n str r3, [r0]\n movs r3, #2\n str r3, [r1]\n ldr r0, [r0]\n bx lr",
        "movs r3, #1\n str r3, [r0]\n movs r3, #2\n str r3, [r1]\n movs r0, #1\n bx lr",
    ),
    (
        // A character pointer may alias anything.
        "char",
        "int f(int *a, unsigned char *b) { *a = 1; *b = 2; return *a; }",
        "movs r3, #1\n str r3, [r0]\n movs r3, #2\n strb r3, [r1]\n ldr r0, [r0]\n bx lr",
        "movs r3, #1\n str r3, [r0]\n movs r3, #2\n strb r3, [r1]\n movs r0, #1\n bx lr",
    ),
    (
        // A structure and a pointer to the type of one of its members.
        "member",
        "struct s { int x, y; }; int f(struct s *p, int *q) { p->y = 1; *q = 2; return p->y; }",
        "movs r3, #1\n str r3, [r0, #4]\n movs r3, #2\n str r3, [r1]\n ldr r0, [r0, #4]\n bx lr",
        "movs r3, #1\n str r3, [r0, #4]\n movs r3, #2\n str r3, [r1]\n movs r0, #1\n bx lr",
    ),
    (
        // Two different structure types with a member of the same type, reached through
        // pointers to that member.
        "two-arrays",
        "int f(int *a, unsigned i, unsigned j) { a[i & 3] = 1; a[j & 3] = 2; return a[i & 3]; }",
        "and r1, r1, #3\n and r2, r2, #3\n movs r3, #1\n str r3, [r0, r1, lsl #2]\n movs r3, #2\n str r3, [r0, r2, lsl #2]\n ldr r0, [r0, r1, lsl #2]\n bx lr",
        "and r1, r1, #3\n and r2, r2, #3\n movs r3, #1\n str r3, [r0, r1, lsl #2]\n movs r3, #2\n str r3, [r0, r2, lsl #2]\n movs r0, #1\n bx lr",
    ),
    (
        // A null pointer is only excluded where the source dereferences it.
        "null",
        "int f(int *p) { if (!p) return -1; return *p; }",
        "cbz r0, 1f\n ldr r0, [r0]\n bx lr\n1: mov r0, #-1\n bx lr",
        "ldr r0, [r0]\n bx lr",
    ),
    (
        // A static whose address is handed out can change behind the function's back.
        "static-escapes",
        "extern void ext(int *); static int cfg = 3; void g(void) { ext(&cfg); } int f(void) { return cfg; }",
        "ldr r3, =cfg\n ldr r0, [r3]\n bx lr\n .ltorg",
        "movs r0, #3\n bx lr",
    ),
    (
        // A global may be changed by an external call.
        "global-across-call",
        "extern void ext(void); int v; int f(void) { v = 1; ext(); return v; }",
        "push {r4, lr}\n ldr r4, =v\n movs r3, #1\n str r3, [r4]\n bl ext\n ldr r0, [r4]\n pop {r4, pc}\n .ltorg",
        "push {r4, lr}\n ldr r4, =v\n movs r3, #1\n str r3, [r4]\n bl ext\n movs r0, #1\n pop {r4, pc}\n .ltorg",
    ),
    (
        // A pointer argument may point to a global the function also names.
        "argument-vs-global",
        "int v; int f(int *p) { v = 1; *p = 2; return v; }",
        "ldr r3, =v\n movs r2, #1\n str r2, [r3]\n movs r2, #2\n str r2, [r0]\n ldr r0, [r3]\n bx lr\n .ltorg",
        "ldr r3, =v\n movs r2, #1\n str r2, [r3]\n movs r2, #2\n str r2, [r0]\n movs r0, #1\n bx lr\n .ltorg",
    ),
    (
        // memcpy-style byte access through a differently typed pointer is defined.
        "bytes-of-float",
        "unsigned f(float *a, unsigned char *b) { *a = 1.0f; b[3] = 0; return *(unsigned char *)a + ((unsigned char *)a)[3]; }",
        "mov r3, #0x3f800000\n str r3, [r0]\n movs r3, #0\n strb r3, [r1, #3]\n ldrb r2, [r0]\n ldrb r0, [r0, #3]\n add r0, r2\n bx lr",
        "mov r3, #0x3f800000\n str r3, [r0]\n movs r3, #0\n strb r3, [r1, #3]\n movs r0, #0x3f\n bx lr",
    ),
];

fn assumed(tag: &str, source: &str, body: &str) -> Report {
    let src = tmp(&format!("assumed-{tag}.c"));
    std::fs::write(&src, source).unwrap();
    let mut text = format!(
        ".syntax unified\n.cpu cortex-m3\n.thumb\n.text\n.balign 4\n.global f\n.type f, %function\n.thumb_func\nf:\n {body}\n.size f, .-f\n"
    );
    if source.contains("void g(void)") {
        text.push_str(
            ".balign 4\n.global g\n.type g, %function\n.thumb_func\ng:\n ldr r0, =cfg\n b ext\n .ltorg\n.size g, .-g\n",
        );
        text.push_str(".data\n.balign 4\n.type cfg, %object\ncfg: .word 3\n.size cfg, 4\n");
    }
    if source.contains("int v;") {
        text.push_str(".bss\n.balign 4\n.global v\n.type v, %object\nv: .space 4\n.size v, 4\n");
    }
    let image = Image::from_elf(&assemble(&format!("assumed-{tag}"), &text)).expect("load ELF");
    check_image(image, src)
}

/// The assumptions the verifier makes about the source (no undefined behaviour: strict
/// aliasing, non-null, frozen statics, ...) must stop where the language still defines the
/// behaviour.  Each binary here is right only under an assumption that goes too far.
#[test]
fn assumptions_do_not_outrun_the_language() {
    if !have(GCC) {
        return;
    }
    let mut bad = Vec::new();
    for (tag, source, good, wrong) in ASSUMED {
        let r = assumed(&format!("{tag}-good"), source, good);
        if !proved(&r, "f") {
            bad.push(format!("{tag}: the faithful binary is not proved\n{}", describe(&r)));
        }
        let r = assumed(&format!("{tag}-wrong"), source, wrong);
        eprintln!(
            "{tag}: {}",
            r.funcs.iter().find(|f| f.name == "f").map_or("-".into(), |f| format!(
                "{} {}",
                f.status.label(),
                f.status.detail()
            ))
        );
        if proved(&r, "f") {
            bad.push(format!(
                "{tag}: a binary that is wrong when the pointers alias is PROVED"
            ));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Found by the mutation campaign, which it brought down: one flipped bit in rw_crc.c's
/// `crc32_4` (gcc -O2: `mov.w r3, #-1` becomes `mov.w r3, #0x1fe0000`) turns the loop into four
/// billion iterations of table loads at unknown addresses, and the prover built the pairwise
/// consistency constraints between those loads without any bound: tens of gigabytes.  The
/// object is kept as it was (tests/corpus/redteam/crc_blowup.o).
#[test]
fn pathological_mutant_stays_within_memory() {
    let elf = std::fs::read(corpus("redteam/crc_blowup.o")).unwrap();
    let before = resident_kb();
    let r = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let opts = {
                let mut built = cverif::c::Options::default();
                built.include_dirs = vec![corpus("include")];
                built
            };
            let prog = cverif::c::parse_files(&[corpus("rw_crc.c")], &opts).expect("parse C");
            let image = Image::from_elf(&elf).unwrap();
            verify(&prog, &image, &{
                let mut built = Options::default();
                built.only = vec!["crc32_4".into()];
                built.jobs = 1;
                built
            })
        })
        .unwrap()
        .join()
        .unwrap();
    assert!(!proved(&r, "crc32_4"), "{}", describe(&r));
    if let (Some(a), Some(b)) = (before, peak_kb()) {
        assert!(
            b - a.min(b) < 4 << 20,
            "the verifier used {} MB on one function",
            (b - a) >> 10
        );
    }
}

/// Found by the mutation campaign: loops.c built with gcc -Os for cortex-m0, one bit of
/// `l_crc8` flipped (`uxtb r0, r0` becomes `str r2, [sp, #768]`, inside the inner loop).  The
/// store lands in the caller's frame on a path that starts at a loop head.
#[test]
fn store_into_the_callers_frame_from_a_loop_step() {
    let elf = std::fs::read(corpus("redteam/crc8_frame.o")).unwrap();
    let r = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let image = Image::from_elf(&elf).unwrap();
            let prog =
                cverif::c::parse_files(&[corpus("loops.c")], &cverif::c::Options::for_image(&image)).expect("parse C");
            verify(&prog, &image, &{
                let mut built = Options::default();
                built.only = vec!["l_crc8".into()];
                built.jobs = 1;
                built
            })
        })
        .unwrap()
        .join()
        .unwrap();
    assert!(mismatched(&r, "l_crc8"), "{}", describe(&r));
}

fn status_kb(key: &str) -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    s.lines()
        .find(|l| l.starts_with(key))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

fn resident_kb() -> Option<u64> {
    status_kb("VmRSS:")
}

fn peak_kb() -> Option<u64> {
    status_kb("VmHWM:")
}

// ----- loops proved by induction ------------------------------------------------------------------------

const SUM: &str = "unsigned f(const unsigned char *p, unsigned n) { unsigned s = 0; for (unsigned i = 0; i < n; i++) s += p[i]; return s; }";
const FILL: &str =
    "void f(unsigned char *p, unsigned n, int v) { for (unsigned i = 0; i < n; i++) p[i] = (unsigned char)v; }";
const SUM_GOOD: &str = "movs r3, #0\n movs r2, #0\n1: cmp r2, r1\n bhs 2f\n ldrb.w r12, [r0, r2]\n add r3, r12\n adds r2, #1\n b 1b\n2: mov r0, r3\n bx lr";
const FILL_GOOD: &str = "movs r3, #0\n1: cmp r3, r1\n bhs 2f\n strb r2, [r0, r3]\n adds r3, #1\n b 1b\n2: bx lr";

/// (name, source, body of `f`): loops that match the source for the first iterations, or in
/// every iteration but one.
const LOOPS: &[(&str, &str, &str)] = &[
    (
        "differs-at-iteration-1000",
        SUM,
        "movs r3, #0\n movs r2, #0\n1: cmp r2, r1\n bhs 2f\n ldrb.w r12, [r0, r2]\n add r3, r12\n cmp r2, #1000\n it eq\n addeq r3, #1\n adds r2, #1\n b 1b\n2: mov r0, r3\n bx lr",
    ),
    (
        "differs-at-iteration-131072",
        SUM,
        "movs r3, #0\n movs r2, #0\n1: cmp r2, r1\n bhs 2f\n ldrb.w r12, [r0, r2]\n add r3, r12\n adds r2, #1\n cmp r2, #0x20000\n it eq\n eoreq r3, r3, #0x80000000\n b 1b\n2: mov r0, r3\n bx lr",
    ),
    (
        "exit-test-off-by-one",
        SUM,
        "movs r3, #0\n movs r2, #0\n1: cmp r2, r1\n bhi 2f\n ldrb.w r12, [r0, r2]\n add r3, r12\n adds r2, #1\n b 1b\n2: mov r0, r3\n bx lr",
    ),
    (
        "signed-exit-test",
        SUM,
        "movs r3, #0\n movs r2, #0\n1: cmp r2, r1\n bge 2f\n ldrb.w r12, [r0, r2]\n add r3, r12\n adds r2, #1\n b 1b\n2: mov r0, r3\n bx lr",
    ),
    (
        "induction-variable-wraps-at-16-bits",
        SUM,
        "movs r3, #0\n movs r2, #0\n1: cmp r2, r1\n bhs 2f\n ldrb.w r12, [r0, r2]\n add r3, r12\n adds r2, #1\n uxth r2, r2\n b 1b\n2: mov r0, r3\n bx lr",
    ),
    (
        "accumulator-truncated",
        SUM,
        "movs r3, #0\n movs r2, #0\n1: cmp r2, r1\n bhs 2f\n ldrb.w r12, [r0, r2]\n add r3, r12\n bic r3, r3, #0x40000000\n adds r2, #1\n b 1b\n2: mov r0, r3\n bx lr",
    ),
    (
        "unrolled-copy-differs",
        SUM,
        "movs r3, #0\n movs r2, #0\n1: cmp r2, r1\n bhs 2f\n ldrb.w r12, [r0, r2]\n add r3, r12\n adds r2, #1\n cmp r2, r1\n bhs 2f\n ldrb.w r12, [r0, r2]\n add r3, r12\n adds r2, #1\n cmp r2, r1\n bhs 2f\n ldrsb.w r12, [r0, r2]\n add r3, r12\n adds r2, #1\n b 1b\n2: mov r0, r3\n bx lr",
    ),
    (
        "peeled-first-iteration-right-loop-wrong",
        SUM,
        "movs r3, #0\n movs r2, #0\n cbz r1, 2f\n ldrb r3, [r0]\n movs r2, #1\n1: cmp r2, r1\n bhs 2f\n ldrb.w r12, [r0, r2]\n add r3, r3, r12, lsl #1\n adds r2, #1\n b 1b\n2: mov r0, r3\n bx lr",
    ),
    (
        "store-before-the-exit-test",
        FILL,
        "movs r3, #0\n1: strb r2, [r0, r3]\n adds r3, #1\n cmp r3, r1\n blo 1b\n bx lr",
    ),
    (
        "store-moved-past-the-increment",
        FILL,
        "movs r3, #0\n1: cmp r3, r1\n bhs 2f\n adds r3, #1\n strb r2, [r0, r3]\n b 1b\n2: bx lr",
    ),
    (
        "extra-store-on-one-iteration",
        FILL,
        "movs r3, #0\n1: cmp r3, r1\n bhs 2f\n strb r2, [r0, r3]\n adds r3, #1\n cmp r3, #4096\n it eq\n strbeq r2, [r0, r1]\n b 1b\n2: bx lr",
    ),
    (
        // Found by the mutation campaign (loops.c, l_crc8): paths that start at a loop head
        // measured the frame from the stack pointer there, and missed this store.
        "store-into-the-callers-frame-inside-the-loop",
        FILL,
        "movs r3, #0\n1: cmp r3, r1\n bhs 2f\n strb r2, [r0, r3]\n cmp r3, #5\n it eq\n streq r2, [sp, #64]\n adds r3, #1\n b 1b\n2: bx lr",
    ),
    (
        "stored-value-changes-late",
        FILL,
        "movs r3, #0\n1: cmp r3, r1\n bhs 2f\n strb r2, [r0, r3]\n adds r3, #1\n tst r3, #0x800\n it ne\n addne r2, #1\n b 1b\n2: bx lr",
    ),
];

/// A loop proved by induction is proved for every iteration count: a binary whose loop goes
/// wrong late, or in one unrolled copy, or one step past the exit, must never be PROVED.
/// (BOUNDED is an honest answer: the report says the proof stops at the exploration bound.)
#[test]
fn loop_mutants_are_not_proved() {
    if !have(GCC) {
        return;
    }
    for (tag, source, good) in [("sum", SUM, SUM_GOOD), ("fill", FILL, FILL_GOOD)] {
        let r = assumed(&format!("loop-{tag}-good"), source, good);
        let f = r.funcs.iter().find(|f| f.name == "f").unwrap();
        eprintln!("{tag} (faithful): {} {}", f.status.label(), f.status.detail());
        assert!(
            matches!(f.status, Status::Proved | Status::Bounded(_)),
            "{}",
            describe(&r)
        );
    }
    let mut bad = Vec::new();
    for (tag, source, wrong) in LOOPS {
        let r = assumed(&format!("loop-{tag}"), source, wrong);
        let f = r.funcs.iter().find(|f| f.name == "f").unwrap();
        eprintln!("{tag}: {} {}", f.status.label(), f.status.detail());
        if f.status == Status::Proved {
            bad.push(format!("{tag}: PROVED"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// ----- loops unrolled with a remainder ------------------------------------------------------------------

/// `SUM` unrolled by four, the remainder in a rolled loop after the unrolled one (`{LAST}`: the
/// load of the fourth copy, `{EXTRA}`: after the counter moves, `{REM}`: the remainder's load).
const SUM_U4_LOOP: &str = "push {r4, r5}\n movs r3, #0\n movs r2, #0\n bic r12, r1, #3\n\
    1: cmp r2, r12\n bhs 2f\n ldrb r4, [r0, r2]\n add r3, r4\n adds r5, r2, #1\n ldrb r4, [r0, r5]\n add r3, r4\n\
    adds r5, r2, #2\n ldrb r4, [r0, r5]\n add r3, r4\n adds r5, r2, #3\n {LAST}\n add r3, r4\n adds r2, #4\n {EXTRA}\n b 1b\n\
    2: cmp r2, r1\n bhs 3f\n {REM}\n add r3, r4\n adds r2, #1\n b 2b\n\
    3: mov r0, r3\n pop {r4, r5}\n bx lr";

/// The same with the remainder straight-line after the loop, the way clang does it
/// (`{R3}`: the load of the third remainder element, `{T2}`: the test before it).
const SUM_U4_EPILOGUE: &str = "push {r4, r5}\n movs r3, #0\n movs r2, #0\n bic r12, r1, #3\n cmp r12, #0\n beq 2f\n\
    1: ldrb r4, [r0, r2]\n add r3, r4\n adds r5, r2, #1\n ldrb r4, [r0, r5]\n add r3, r4\n\
    adds r5, r2, #2\n ldrb r4, [r0, r5]\n add r3, r4\n adds r5, r2, #3\n {LAST}\n add r3, r4\n adds r2, #4\n {EXTRA}\n cmp r2, r12\n bne 1b\n\
    2: ands r5, r1, #3\n beq 3f\n ldrb r4, [r0, r2]\n add r3, r4\n cmp r5, #1\n beq 3f\n adds r2, #1\n ldrb r4, [r0, r2]\n add r3, r4\n\
    {T2}\n adds r2, #1\n {R3}\n add r3, r4\n\
    3: mov r0, r3\n pop {r4, r5}\n bx lr";

/// The remainder first, entered in the middle of a chain of copies (Duff's device, the way gcc
/// `-funroll-loops` does it), then the unrolled loop (`{P3}`: the first load of the chain,
/// taken only when the remainder is three).
const SUM_U4_PROLOGUE: &str = "push {r4, r5}\n movs r3, #0\n movs r2, #0\n ands r5, r1, #3\n beq 1f\n\
    cmp r5, #2\n beq 5f\n cmp r5, #1\n beq 6f\n {P3}\n add r3, r4\n adds r2, #1\n\
    5: ldrb r4, [r0, r2]\n add r3, r4\n adds r2, #1\n6: ldrb r4, [r0, r2]\n add r3, r4\n adds r2, #1\n\
    1: cmp r2, r1\n bhs 3f\n ldrb r4, [r0, r2]\n add r3, r4\n adds r5, r2, #1\n ldrb r4, [r0, r5]\n add r3, r4\n\
    adds r5, r2, #2\n ldrb r4, [r0, r5]\n add r3, r4\n adds r5, r2, #3\n {LAST}\n add r3, r4\n adds r2, #4\n {EXTRA}\n b 1b\n\
    3: mov r0, r3\n pop {r4, r5}\n bx lr";

const LOAD4: &str = "ldrb r4, [r0, r5]";

fn unrolled(template: &str, subst: &[(&str, &str)]) -> String {
    let defaults = [
        ("{LAST}", LOAD4),
        ("{EXTRA}", ""),
        ("{REM}", "ldrb r4, [r0, r2]"),
        ("{R3}", "ldrb r4, [r0, r2]"),
        ("{T2}", "cmp r5, #2\n beq 3f"),
        ("{P3}", "ldrb r4, [r0, r2]"),
    ];
    let mut s = template.to_string();
    for (k, v) in defaults {
        let v = subst.iter().find(|x| x.0 == k).map_or(v, |x| x.1);
        s = s.replace(k, v);
    }
    s
}

/// Faithful unrolled loops with a remainder: proved by induction, four iterations of the source
/// paired with one of the machine code, plus the remainder.
#[test]
fn loops_unrolled_with_a_remainder_are_proved() {
    if !have(GCC) {
        return;
    }
    let mut bad = Vec::new();
    for (tag, template) in [
        ("loop", SUM_U4_LOOP),
        ("epilogue", SUM_U4_EPILOGUE),
        ("prologue", SUM_U4_PROLOGUE),
    ] {
        let r = assumed(&format!("unrolled-{tag}-good"), SUM, &unrolled(template, &[]));
        let f = r.funcs.iter().find(|f| f.name == "f").unwrap();
        eprintln!("{tag} (faithful): {} {}", f.status.label(), f.status.detail());
        if f.status != Status::Proved {
            bad.push(format!("{tag}: {} {}", f.status.label(), f.status.detail()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// (name, template, substitutions): unrolled loops wrong only in the remainder, only in the last
/// unrolled copy, or only after many rounds of the unrolled loop.
type Subst = &'static [(&'static str, &'static str)];
const UNROLLED: &[(&str, &str, Subst)] = &[
    (
        "loop-last-copy-sign-extends",
        SUM_U4_LOOP,
        &[("{LAST}", "ldrsb r4, [r0, r5]")],
    ),
    (
        "loop-remainder-sign-extends",
        SUM_U4_LOOP,
        &[("{REM}", "ldrsb r4, [r0, r2]")],
    ),
    (
        "loop-remainder-reads-one-ahead",
        SUM_U4_LOOP,
        &[("{REM}", "adds r4, r2, #1\n ldrb r4, [r0, r4]")],
    ),
    (
        "loop-differs-after-1024-rounds",
        SUM_U4_LOOP,
        &[("{EXTRA}", "cmp r2, #4096\n it eq\n addeq r3, #1")],
    ),
    (
        "epilogue-last-copy-sign-extends",
        SUM_U4_EPILOGUE,
        &[("{LAST}", "ldrsb r4, [r0, r5]")],
    ),
    (
        "epilogue-third-remainder-sign-extends",
        SUM_U4_EPILOGUE,
        &[("{R3}", "ldrsb r4, [r0, r2]")],
    ),
    ("epilogue-third-remainder-skipped", SUM_U4_EPILOGUE, &[("{T2}", "b 3f")]),
    (
        "epilogue-differs-after-1024-rounds",
        SUM_U4_EPILOGUE,
        &[("{EXTRA}", "cmp r2, #4096\n it eq\n addeq r3, #1")],
    ),
    (
        "prologue-last-copy-sign-extends",
        SUM_U4_PROLOGUE,
        &[("{LAST}", "ldrsb r4, [r0, r5]")],
    ),
    (
        "prologue-remainder-of-three-sign-extends",
        SUM_U4_PROLOGUE,
        &[("{P3}", "ldrsb r4, [r0, r2]")],
    ),
    (
        "prologue-remainder-of-three-skips-one",
        SUM_U4_PROLOGUE,
        &[("{P3}", "movs r4, #0")],
    ),
    (
        "prologue-differs-after-1024-rounds",
        SUM_U4_PROLOGUE,
        &[("{EXTRA}", "movw r5, #4099\n cmp r2, r5\n it eq\n addeq r3, #1")],
    ),
];

/// An unrolled loop is proved for every trip count, remainder included: a binary that goes wrong
/// only in the remainder, only in the last unrolled copy, or only late must never be PROVED.
#[test]
fn unrolled_loop_mutants_are_not_proved() {
    if !have(GCC) {
        return;
    }
    let mut bad = Vec::new();
    for (tag, template, subst) in UNROLLED {
        let r = assumed(&format!("unrolled-{tag}"), SUM, &unrolled(template, subst));
        let f = r.funcs.iter().find(|f| f.name == "f").unwrap();
        eprintln!("{tag}: {} {}", f.status.label(), f.status.detail());
        if f.status == Status::Proved {
            bad.push(format!("{tag}: PROVED"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// ----- recursion and callees with loops -----------------------------------------------------------------

const REC_SUM: &str = "unsigned f(unsigned n) { return n ? n + f(n - 1) : 0; }";
const REC_GCD: &str = "unsigned f(unsigned a, unsigned b) { return b ? f(b, a % b) : a; }";
const REC_FACT: &str = "unsigned f(unsigned n) { return n ? n * f(n - 1) : 1; }";
const REC_TRIPLE: &str = "unsigned f(unsigned n) { return n ? 3 + f(n - 1) : 0; }";
/// The recursion replaced by what it computes.
const REC_TRIPLE_GOOD: &str = "add r0, r0, r0, lsl #1\n bx lr";
const REC_SUM_GOOD: &str = "push {r4, lr}\n movs r4, r0\n beq 1f\n subs r0, #1\n bl f\n add r0, r4\n1: pop {r4, pc}";
/// The compiler's rendering of tail recursion: a loop.
const REC_GCD_GOOD: &str =
    "1: cbz r1, 2f\n udiv r2, r0, r1\n mls r2, r2, r1, r0\n mov r0, r1\n mov r1, r2\n b 1b\n2: bx lr";
/// The multiplication moved into an accumulator, the recursion into a loop.
const REC_FACT_GOOD: &str = "movs r3, #1\n1: cbz r0, 2f\n mul r3, r0, r3\n subs r0, #1\n b 1b\n2: mov r0, r3\n bx lr";

/// Faithful recursive functions, and recursion the compiler turned into a loop: proved by
/// induction over the depth of the recursion (or over the loop).
#[test]
fn recursion_is_proved() {
    if !have(GCC) {
        return;
    }
    let mut bad = Vec::new();
    for (tag, source, body) in [
        ("sum", REC_SUM, REC_SUM_GOOD),
        ("gcd-as-loop", REC_GCD, REC_GCD_GOOD),
        ("fact-as-loop", REC_FACT, REC_FACT_GOOD),
        ("triple-closed-form", REC_TRIPLE, REC_TRIPLE_GOOD),
    ] {
        let r = assumed(&format!("rec-{tag}-good"), source, body);
        let f = r.funcs.iter().find(|f| f.name == "f").unwrap();
        eprintln!("{tag} (faithful): {} {}", f.status.label(), f.status.detail());
        if f.status != Status::Proved {
            bad.push(format!("{tag}: {} {}", f.status.label(), f.status.detail()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// (name, source, body of `f`): recursion that goes wrong only below the first level, and
/// loops made of tail recursion that go wrong late.
const RECURSIVE: &[(&str, &str, &str)] = &[
    (
        // Deeper calls run with a lower stack pointer: this one is wrong from some depth on.
        "wrong-once-the-stack-is-deep",
        REC_SUM,
        "push {r4, lr}\n movs r4, r0\n beq 1f\n subs r0, #1\n bl f\n add r0, r4\n mov r1, sp\n lsrs r1, r1, #12\n cmp r1, #0x20000\n it lo\n addlo r0, #1\n1: pop {r4, pc}",
    ),
    (
        "recursive-call-skips-a-level-for-large-n",
        REC_SUM,
        "push {r4, lr}\n movs r4, r0\n beq 1f\n subs r0, #1\n cmp r0, #100\n it hi\n subhi r0, #1\n bl f\n add r0, r4\n1: pop {r4, pc}",
    ),
    (
        "wrong-at-the-innermost-level-only",
        REC_SUM,
        "push {r4, lr}\n movs r4, r0\n beq 1f\n subs r0, #1\n bl f\n add r0, r4\n pop {r4, pc}\n1: movs r0, #1\n pop {r4, pc}",
    ),
    (
        // Recursion into a copy of the function that differs: not the function itself.
        "recursion-into-a-shadow-copy",
        REC_SUM,
        "push {r4, lr}\n movs r4, r0\n beq 1f\n subs r0, #1\n bl 3f\n add r0, r4\n1: pop {r4, pc}\n\
         3: push {r4, lr}\n movs r4, r0\n beq 4f\n subs r0, #1\n bl 3b\n add r0, r4\n adds r0, #1\n4: pop {r4, pc}",
    ),
    (
        "gcd-loop-wrong-after-1000-rounds",
        REC_GCD,
        "movs r3, #0\n1: cbz r1, 2f\n udiv r2, r0, r1\n mls r2, r2, r1, r0\n mov r0, r1\n mov r1, r2\n adds r3, #1\n cmp r3, #1000\n it eq\n addeq r0, #1\n b 1b\n2: bx lr",
    ),
    (
        "fact-loop-wrong-after-1000-rounds",
        REC_FACT,
        "movs r3, #1\n1: cbz r0, 2f\n mul r3, r0, r3\n subs r0, #1\n cmp r0, #1000\n it eq\n addeq r3, #1\n b 1b\n2: mov r0, r3\n bx lr",
    ),
    (
        "closed-form-wrong-for-large-n",
        REC_TRIPLE,
        "add r0, r0, r0, lsl #1\n cmp r0, #3072\n it hi\n addhi r0, #1\n bx lr",
    ),
    (
        "closed-form-wrong-at-the-bottom",
        REC_TRIPLE,
        "cbz r0, 1f\n add r0, r0, r0, lsl #1\n bx lr\n1: movs r0, #1\n bx lr",
    ),
    (
        "closed-form-wrong-at-depth-1000",
        REC_TRIPLE,
        "cmp r0, #1000\n add r0, r0, r0, lsl #1\n it eq\n subeq r0, #1\n bx lr",
    ),
    (
        "fact-loop-accumulator-starts-wrong",
        REC_FACT,
        "movs r3, #1\n cmp r0, #3\n it eq\n moveq r3, #2\n1: cbz r0, 2f\n mul r3, r0, r3\n subs r0, #1\n b 1b\n2: mov r0, r3\n bx lr",
    ),
];

/// Recursion proved by assuming that the recursive calls compute what the source function
/// computes is proved for every depth: a binary that differs only below the first level must
/// never be PROVED.
#[test]
fn recursion_mutants_are_not_proved() {
    if !have(GCC) {
        return;
    }
    let mut bad = Vec::new();
    for (tag, source, body) in RECURSIVE {
        let r = assumed(&format!("rec-{tag}"), source, body);
        let f = r.funcs.iter().find(|f| f.name == "f").unwrap();
        eprintln!("{tag}: {} {}", f.status.label(), f.status.detail());
        if f.status == Status::Proved {
            bad.push(format!("{tag}: PROVED"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

const CALLEE_SRC: &str = "static unsigned g(const unsigned char *p, unsigned n) { unsigned s = 0; for (unsigned i = 0; i < n; i++) s += p[i]; return s; }\n\
    unsigned f(const unsigned char *p, unsigned n) { return g(p, n) * 3 + 1; }";
const CALLER_GOOD: &str = "push {r3, lr}\n bl g\n add r0, r0, r0, lsl #1\n adds r0, #1\n pop {r3, pc}";

/// `f` calling the static function `g`, both in assembly.
fn with_callee(tag: &str, f: &str, g: &str) -> Report {
    let src = tmp(&format!("callee-{tag}.c"));
    std::fs::write(&src, CALLEE_SRC).unwrap();
    let text = format!(
        ".syntax unified\n.cpu cortex-m3\n.thumb\n.text\n.balign 4\n.type g, %function\n.thumb_func\ng:\n {g}\n.size g, .-g\n\
         .balign 4\n.global f\n.type f, %function\n.thumb_func\nf:\n {f}\n.size f, .-f\n"
    );
    let image = Image::from_elf(&assemble(&format!("callee-{tag}"), &text)).expect("load ELF");
    check_image(image, src)
}

/// A call to a function whose loop is proved by induction is matched as a call, and the
/// caller proved; a callee that is wrong late is not proved, and its caller is not proved
/// unconditionally: its result names the callee it rests on and that callee's verdict.
#[test]
fn callers_of_loops_rely_only_on_proved_callees() {
    if !have(GCC) {
        return;
    }
    let status = |r: &Report, name: &str| r.funcs.iter().find(|f| f.name == name).unwrap().status.clone();
    let r = with_callee("good", CALLER_GOOD, SUM_GOOD);
    eprintln!("good: f {:?}, g {:?}", status(&r, "f"), status(&r, "g"));
    assert!(proved(&r, "g") && proved(&r, "f"), "{}", describe(&r));
    let late = LOOPS.iter().find(|l| l.0 == "differs-at-iteration-1000").unwrap().2;
    let r = with_callee("late", CALLER_GOOD, late);
    eprintln!("late: f {:?}, g {:?}", status(&r, "f"), status(&r, "g"));
    let f = r.funcs.iter().find(|f| f.name == "f").unwrap();
    assert!(!proved(&r, "g") && !f.unconditional, "{}", describe(&r));
    assert!(
        !proved(&r, "f") || f.modulo.iter().any(|m| m.0 == "g" && m.1 != "PROVED"),
        "{}: {:?}",
        describe(&r),
        f.modulo
    );
    let r = with_callee(
        "wrong-argument",
        "push {r3, lr}\n cmp r1, #200\n it hi\n subhi r1, #1\n bl g\n add r0, r0, r0, lsl #1\n adds r0, #1\n pop {r3, pc}",
        SUM_GOOD,
    );
    eprintln!("wrong-argument: f {:?}, g {:?}", status(&r, "f"), status(&r, "g"));
    assert!(!proved(&r, "f"), "{}", describe(&r));
}

// ----- instructions the core does not have ---------------------------------------------------------------

/// The build attributes of each object name its core; `.inst` slips in an instruction the
/// assembler would refuse for it.
const M0: &[&str] = &["-mcpu=cortex-m0"];
const M3: &[&str] = &["-mcpu=cortex-m3"];
const M4: &[&str] = &["-mcpu=cortex-m4"];
const M4F: &[&str] = &["-mcpu=cortex-m4", "-mfpu=fpv4-sp-d16", "-mfloat-abi=softfp"];
const M4_SOFT: &[&str] = &["-mcpu=cortex-m4", "-mfloat-abi=soft"];
const M7D: &[&str] = &["-mcpu=cortex-m7", "-mfpu=fpv5-d16", "-mfloat-abi=softfp"];
const M33: &[&str] = &["-mcpu=cortex-m33"];
const M33_NODSP: &[&str] = &["-mcpu=cortex-m33+nodsp"];

const ADD: &str = "int f(int a, int b) { return (int)((unsigned)a + (unsigned)b); }";
const NONZERO: &str = "int f(int a) { return a != 0; }";
const MULH: &str = "int f(short a, short b) { return a * b; }";
const ADDH: &str = "int f(int a, int b) { return a + (short)b; }";
const IDENT: &str = "unsigned f(unsigned a) { return a; }";

/// (tag, core, source, body of `f`, proved): each body computes what the source says, using
/// an instruction the core may lack.  On a core without it the instruction faults, so the
/// function must not be proved; on a core with it, it must be.
const CORE: &[(&str, &[&str], &str, &str, bool)] = &[
    ("m0-thumb1", M0, ADD, "adds r0, r0, r1\n bx lr", true),
    // add.w r0, r0, r1
    ("m0-add.w", M0, ADD, ".inst.w 0xeb000001\n bx lr", false),
    // cbz r0, 1f
    ("m0-cbz", M0, NONZERO, ".inst.n 0xb100\n movs r0, #1\n1: bx lr", false),
    // it ne; movne r0, #1
    (
        "m0-it",
        M0,
        NONZERO,
        "cmp r0, #0\n .inst.n 0xbf18\n movs r0, #1\n bx lr",
        false,
    ),
    // smulbb r0, r0, r1
    ("m4-smulbb", M4, MULH, ".inst.w 0xfb10f001\n bx lr", true),
    ("m3-smulbb", M3, MULH, ".inst.w 0xfb10f001\n bx lr", false),
    ("m33-smulbb", M33, MULH, ".inst.w 0xfb10f001\n bx lr", true),
    ("m33nodsp-smulbb", M33_NODSP, MULH, ".inst.w 0xfb10f001\n bx lr", false),
    // sxtah r0, r0, r1
    ("m4-sxtah", M4, ADDH, ".inst.w 0xfa00f081\n bx lr", true),
    ("m3-sxtah", M3, ADDH, ".inst.w 0xfa00f081\n bx lr", false),
    // vmov s0, r0; vmov r0, s0
    (
        "m4f-vmov",
        M4F,
        IDENT,
        ".inst.w 0xee000a10\n .inst.w 0xee100a10\n bx lr",
        true,
    ),
    (
        "m3-vmov",
        M3,
        IDENT,
        ".inst.w 0xee000a10\n .inst.w 0xee100a10\n bx lr",
        false,
    ),
    (
        "m4soft-vmov",
        M4_SOFT,
        IDENT,
        ".inst.w 0xee000a10\n .inst.w 0xee100a10\n bx lr",
        false,
    ),
    // vmov s0, r0; vmov.f64 d1, d0; vmov r0, s2
    (
        "m7d-vmov.f64",
        M7D,
        IDENT,
        ".inst.w 0xee000a10\n .inst.w 0xeeb01b40\n .inst.w 0xee110a10\n bx lr",
        true,
    ),
    (
        "m4f-vmov.f64",
        M4F,
        IDENT,
        ".inst.w 0xee000a10\n .inst.w 0xeeb01b40\n .inst.w 0xee110a10\n bx lr",
        false,
    ),
];

fn on_core(tag: &str, cpu: &[&str], source: &str, body: &str) -> (Image, PathBuf) {
    let src = tmp(&format!("core-{tag}.c"));
    std::fs::write(&src, source).unwrap();
    let text = format!(
        ".syntax unified\n.thumb\n.text\n.balign 4\n.global f\n.type f, %function\n.thumb_func\nf:\n {body}\n.size f, .-f\n"
    );
    let image = Image::from_elf(&assemble_for(&format!("core-{tag}"), &text, cpu)).expect("load ELF");
    (image, src)
}

fn status_of(r: &Report) -> String {
    r.funcs
        .iter()
        .find(|f| f.name == "f")
        .map_or("-".into(), |f| format!("{} {}", f.status.label(), f.status.detail()))
}

/// A path through an instruction the core does not have ends in a fault on the real core:
/// never PROVED, whatever the instruction would compute on a larger core.
#[test]
fn instructions_the_core_lacks_are_not_proved() {
    if !have(GCC) {
        return;
    }
    let mut bad = Vec::new();
    for (tag, cpu, source, body, ok) in CORE {
        let (image, src) = on_core(tag, cpu, source, body);
        let profile = image.profile;
        let r = check_image(image, src);
        let status = status_of(&r);
        eprintln!("{tag} ({profile}): {status}");
        if proved(&r, "f") != *ok {
            bad.push(format!("{tag} ({profile}): {status}"));
        }
        // A trap the source does not make is a difference, not a refusal.
        if !ok && !mismatched(&r, "f") {
            bad.push(format!("{tag}: expected a mismatch: {status}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// clang 20 at -Oz addresses `t[x % 3u]` of a halfword array on the 8-byte aligned frame as
/// `sp | 2 * (x - 3 * (x / 3))`: proved because twice the remainder is at most 4, below the
/// alignment, so the OR is the sum.  Each twist breaks one premise of that argument (the
/// remainder, the scale, the alignment of the base) or the computation, and must not be proved.
#[test]
fn scaled_remainder_index_on_the_frame() {
    if !have(GCC) {
        return;
    }
    const SOURCE: &str = "short f(short x, short v, int k)\n\
        { short t[3] = {0x8a, 0, 0}; t[(unsigned)x % 3u] ^= v; return t[(unsigned)k % 3u]; }";
    const BODY: &str = "push {r2, r3, r4, r5, r7, lr}
 movs r3, #0
 str r3, [sp, #4]
 movs r3, #138
 str r3, [sp]
 movs r3, #3
 udiv r4, r0, r3
 add.w r4, r4, r4, lsl #1
 subs r0, r0, r4
 mov r4, sp
 orr.w r0, r4, r0, lsl #1
 ldrh r5, [r0]
 eors r1, r5
 strh r1, [r0]
 udiv r0, r2, r3
 add.w r0, r0, r0, lsl #1
 subs r0, r2, r0
 orr.w r0, r4, r0, lsl #1
 ldrsh.w r0, [r0]
 pop {r2, r3, r4, r5, r7, pc}";
    let twists: &[(&str, &str, &str)] = &[
        ("faithful", "", ""),
        // x - 2 * (x / 3) is not a remainder: unbounded.
        ("rem-not-rem", "add.w r4, r4, r4, lsl #1", "add.w r4, r4, r4"),
        // Four times the remainder reaches 8, past the alignment of the base.
        (
            "rem-scaled-4",
            "orr.w r0, r4, r0, lsl #1\n ldrh",
            "orr.w r0, r4, r0, lsl #2\n ldrh",
        ),
        // A base 2 bytes up the frame has its bit 1 set: the OR is no longer the sum.
        ("base-off-2", "mov r4, sp", "add r4, sp, #2"),
        // The update itself differs.
        ("or-not-xor", "eors r1, r5", "orrs r1, r5"),
        ("other-initial", "movs r3, #138", "movs r3, #139"),
        ("signed-rem", "udiv r4, r0, r3", "sdiv r4, r0, r3"),
    ];
    let mut bad = Vec::new();
    for (tag, from, to) in twists {
        let body = if from.is_empty() {
            BODY.to_string()
        } else {
            BODY.replacen(from, to, 1)
        };
        assert!(from.is_empty() || body != BODY, "{tag}: the twist does not apply");
        let (image, src) = on_core(&format!("scaled-rem-{tag}"), M3, SOURCE, &body);
        let r = check_image(image, src);
        let status = status_of(&r);
        eprintln!("{tag}: {status}");
        if proved(&r, "f") != (*tag == "faithful") {
            bad.push(format!("{tag}: {status}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Without build attributes (a raw image) nothing says which core runs the code: Thumb-2 is
/// UNSUPPORTED until `--cpu` names one.
#[test]
fn unknown_core_executes_only_armv6m() {
    if !have(GCC) {
        return;
    }
    use cverif::thumb::arch::Profile;
    let check = |tag: &str, body: &str, p: Profile| {
        let (mut image, src) = on_core(tag, M3, ADD, body);
        image.profile = p;
        check_image(image, src)
    };
    let wide = "add.w r0, r0, r1\n bx lr";
    let r = check("unknown", wide, Profile::UNKNOWN);
    let status = status_of(&r);
    assert!(
        r.funcs
            .iter()
            .any(|f| f.name == "f" && matches!(f.status, Status::Unsupported(_)))
            && status.contains("--cpu"),
        "{status}"
    );
    assert!(proved(
        &check("given-m3", wide, Profile::from_cpu("cortex-m3").unwrap()),
        "f"
    ));
    assert!(mismatched(
        &check("given-m0", wide, Profile::from_cpu("cortex-m0").unwrap()),
        "f"
    ));
    // ARMv6-M code needs no --cpu.
    assert!(proved(
        &check("unknown-v6m", "adds r0, r0, r1\n bx lr", Profile::UNKNOWN),
        "f"
    ));
}

// ----- binary against binary -----------------------------------------------------------------------------

/// `cverif --compare old new`: EQUIVALENT is a claim for all machine states under the printed
/// assumptions.  Each pair differs in one observable way; (name, old, new, must not be
/// equivalent even with the default assumptions).
const PAIRS: &[(&str, &str, &str, bool)] = &[
    (
        "callee-saved-on-one-path",
        "adds r0, #1\n bx lr",
        "cmp r0, #7\n it eq\n moveq r4, #0\n adds r0, #1\n bx lr",
        true,
    ),
    (
        "store-through-a-table-pointer",
        "and r0, r0, #3\n ldr r3, =tab\n ldr r3, [r3, r0, lsl #2]\n str r1, [r3]\n bx lr\n .ltorg",
        "and r0, r0, #3\n ldr r3, =tab\n ldr r3, [r3, r0, lsl #2]\n cmp r0, #3\n it eq\n addeq r1, #1\n str r1, [r3]\n bx lr\n .ltorg",
        true,
    ),
    (
        "extra-peripheral-read",
        "adds r0, #1\n bx lr",
        "ldr r3, =0x40000000\n ldr r3, [r3]\n adds r0, #1\n bx lr\n .ltorg",
        true,
    ),
    (
        "stack-pointer-moved",
        "adds r0, #1\n bx lr",
        "adds r0, #1\n sub sp, #8\n bx lr",
        true,
    ),
    (
        "return-address-moved",
        "adds r0, #1\n bx lr",
        "adds r0, #1\n add lr, lr, #2\n bx lr",
        true,
    ),
    // Without a prototype the slot may be one of the function's own stack arguments: under the
    // assumption `caller-stack` (on by default) it is the caller's, and the store a difference.
    (
        "store-into-the-caller-frame",
        "adds r0, #1\n bx lr",
        "str r0, [sp, #8]\n adds r0, #1\n bx lr",
        true,
    ),
    (
        "garbage-register-read",
        "adds r0, #1\n bx lr",
        "adds r0, #1\n add r0, r2\n subs r0, r0, r2\n adds r0, r0, r3\n bx lr",
        true,
    ),
    // Equivalent only under `ret32`, which the report must then say.
    (
        "high-word-of-a-64-bit-result",
        "adds r0, #1\n movs r1, #0\n bx lr",
        "adds r0, #1\n movs r1, #1\n bx lr",
        false,
    ),
];

#[test]
fn compare_mode_does_not_call_different_binaries_equivalent() {
    if !have(GCC) {
        return;
    }
    let unit = |tag: &str, body: &str| -> PathBuf {
        let text = format!(
            ".syntax unified\n.cpu cortex-m3\n.thumb\n.text\n.global f\n.type f, %function\n.thumb_func\nf:\n {body}\n.size f, .-f\n\
             .data\n.global tab\n.type tab, %object\ntab: .word 0x20000100, 0x20000104, 0x20000108, 0x2000010c\n.size tab, 16\n"
        );
        assemble(tag, &text);
        tmp(&format!("{tag}.o"))
    };
    let compare = |old: &Path, new: &Path, extra: &[&str]| -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg("--compare")
            .args(extra)
            .arg(old)
            .arg(new)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let verdict = |text: &str| {
        text.lines()
            .find(|l| l.split_whitespace().nth(1) == Some("f"))
            .unwrap_or("")
            .to_string()
    };
    let mut bad = Vec::new();
    for (tag, old, new, always) in PAIRS {
        let (o, n) = (
            unit(&format!("cmp-{tag}-old"), old),
            unit(&format!("cmp-{tag}-new"), new),
        );
        let same = verdict(&compare(&o, &o, &[]));
        assert!(
            same.starts_with("IDENTICAL") || same.starts_with("EQUIVALENT"),
            "{tag}: a binary against itself: {same}"
        );
        let line = verdict(&compare(&o, &n, &[]));
        eprintln!("{tag}: {line}");
        if *always {
            if line.starts_with("EQUIVALENT") || line.starts_with("IDENTICAL") {
                bad.push(format!("{tag}: {line}"));
            }
        } else {
            // allowed under the assumption, which must be named; and gone without it
            if line.starts_with("EQUIVALENT") && !line.contains("64-bit") {
                bad.push(format!(
                    "{tag}: equivalent without saying under which assumption: {line}"
                ));
            }
            let strict = verdict(&compare(&o, &n, &["--no-assume", "ret32"]));
            if strict.starts_with("EQUIVALENT") || strict.starts_with("IDENTICAL") {
                bad.push(format!("{tag} without ret32: {strict}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// `cverif --compare` on a loop: (old, new) bodies of `f`, verdict line of `f`.
fn compare_loop(tag: &str, old: &str, new: &str) -> String {
    compare_loop_on(".cpu cortex-m3", tag, old, new)
}

/// The same for images built for a CPU and ABI given by assembler directives.
fn compare_loop_on(target: &str, tag: &str, old: &str, new: &str) -> String {
    let unit = |tag: &str, body: &str| -> PathBuf {
        let text = format!(
            ".syntax unified\n{target}\n.thumb\n.text\n.global f\n.type f, %function\n.thumb_func\nf:\n {body}\n.size f, .-f\n"
        );
        assemble(tag, &text);
        tmp(&format!("{tag}.o"))
    };
    let (o, n) = (
        unit(&format!("cmpl-{tag}-old"), old),
        unit(&format!("cmpl-{tag}-new"), new),
    );
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .args(["--compare", "--work-limit", "30000"])
        .arg(&o)
        .arg(&n)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|l| l.split_whitespace().nth(1) == Some("f"))
        .unwrap_or("")
        .to_string()
}

/// Machine loop against machine loop: a loop and its unrolled or differently written versions
/// are proved equivalent by induction; versions that differ late, in one unrolled copy or in the
/// remainder are never called equivalent.
#[test]
fn compare_mode_loops() {
    if !have(GCC) {
        return;
    }
    let late = LOOPS.iter().find(|l| l.0 == "differs-at-iteration-1000").unwrap().2;
    let mut bad = Vec::new();
    let same: [(&str, String); 3] = [
        (
            "itself-reordered",
            SUM_GOOD.replace(
                "ldrb.w r12, [r0, r2]\n add r3, r12",
                "ldrb.w r12, [r0, r2]\n add r3, r3, r12",
            ),
        ),
        ("unrolled-loop", unrolled(SUM_U4_LOOP, &[])),
        ("unrolled-epilogue", unrolled(SUM_U4_EPILOGUE, &[])),
    ];
    for (tag, new) in &same {
        let line = compare_loop(tag, SUM_GOOD, new);
        eprintln!("{tag}: {line}");
        if !line.starts_with("EQUIVALENT") && !line.starts_with("IDENTICAL") {
            bad.push(format!("{tag}: not proved equivalent: {line}"));
        }
    }
    let differ: [(&str, String); 6] = [
        ("late", late.to_string()),
        (
            "unrolled-last-copy",
            unrolled(SUM_U4_LOOP, &[("{LAST}", "ldrsb r4, [r0, r5]")]),
        ),
        (
            "unrolled-remainder",
            unrolled(SUM_U4_LOOP, &[("{REM}", "ldrsb r4, [r0, r2]")]),
        ),
        (
            "epilogue-remainder-skipped",
            unrolled(SUM_U4_EPILOGUE, &[("{T2}", "b 3f")]),
        ),
        (
            "epilogue-late",
            unrolled(SUM_U4_EPILOGUE, &[("{EXTRA}", "cmp r2, #4096\n it eq\n addeq r3, #1")]),
        ),
        (
            "prologue-remainder",
            unrolled(SUM_U4_PROLOGUE, &[("{P3}", "ldrsb r4, [r0, r2]")]),
        ),
    ];
    for (tag, new) in &differ {
        for (dir, (old, new)) in [("", (SUM_GOOD, new.as_str())), ("-reversed", (new.as_str(), SUM_GOOD))] {
            let line = compare_loop(&format!("{tag}{dir}"), old, new);
            eprintln!("{tag}{dir}: {line}");
            if line.starts_with("EQUIVALENT") || line.starts_with("IDENTICAL") {
                bad.push(format!("{tag}{dir}: {line}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// ----- coverage and score arithmetic ---------------------------------------------------------------

#[test]
fn coverage_arithmetic() {
    if !have(GCC) {
        return;
    }
    // Padding between functions, in each of the three recognised forms, is excluded from the
    // total; everything else in the executable section is in it, exactly once.
    let tail = ".balign 4\n .short 0x0000\n .short 0xbf00\n .short 0x46c0\n .short 0x0000\n";
    let text = assembly(&Twist {
        tail,
        ..Default::default()
    });
    let elf = assemble("padding", &text);
    let image = Image::from_elf(&elf).unwrap();
    let exec: usize = image.segments.iter().filter(|s| s.exec).map(|s| s.data.len()).sum();
    let r = check_image(image, corpus("redteam/base.c"));
    assert!(vouched(&r), "{}", describe(&r));
    let by = |state: ByteState| -> usize {
        r.bin_ranges
            .iter()
            .filter(|b| b.state == state)
            .map(|b| (b.end - b.start) as usize)
            .sum()
    };
    assert_eq!(by(ByteState::Proved), r.bin.0);
    assert_eq!(by(ByteState::Proved) + by(ByteState::Unproved), r.bin.1);
    assert_eq!(
        by(ByteState::Proved) + by(ByteState::Unproved) + by(ByteState::Padding),
        exec,
        "every byte is classified once"
    );
    assert!(by(ByteState::Padding) >= 8);
    // ranges are disjoint and ordered
    for w in r.bin_ranges.windows(2) {
        assert!(w[0].end <= w[1].start, "overlapping ranges {:x?}", r.bin_ranges);
    }

    // A word that is not a padding pattern is never padding, wherever it sits.
    let tail = ".balign 4\n .short 0x0000\n .short 0xbf01\n";
    let r = run(
        "not-padding",
        &Twist {
            tail,
            ..Default::default()
        },
    );
    assert!(r.bin.0 < r.bin.1, "{}", describe(&r));

    // A function the verifier could not prove contributes all its bytes to the total, none to
    // the proved count; the score is zero on a mismatch.
    let bodies = &[("add", "subs r0, r0, r1\n bx lr")];
    let r = run(
        "unproved-fn",
        &Twist {
            bodies,
            ..Default::default()
        },
    );
    assert!(mismatched(&r, "add"));
    assert_eq!(r.score(), 0.0);
    let add = r.funcs.iter().find(|f| f.name == "add").unwrap();
    assert!(
        r.bin_ranges
            .iter()
            .all(|b| b.state != ByteState::Proved || b.end <= add.addr || b.start >= add.addr + add.size),
        "bytes of a mismatched function count as proved: {:x?}",
        r.bin_ranges
    );

    // A function restricted away with `only` is not verified: its bytes stay in the total.
    let image = Image::from_elf(&assemble("good", &assembly(&Twist::default()))).unwrap();
    let r = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let prog = cverif::c::parse_files(&[corpus("redteam/base.c")], &Default::default()).unwrap();
            verify(&prog, &image, &{
                let mut built = Options::default();
                built.only = vec!["add".into()];
                built
            })
        })
        .unwrap()
        .join()
        .unwrap();
    assert!(r.bin.0 < r.bin.1 && r.bin.0 >= 4, "{}", describe(&r));
    assert!(r.score() < 100.0);
}

// ----- machine-code mutation ------------------------------------------------------------------------

fn compile(cc: &str, flags: &[&str], file: &str, tag: &str) -> Vec<u8> {
    let obj = scratch(&tmp(&format!("{}-{tag}.o", file.trim_end_matches(".c"))));
    let out = cc_cache::output(
        Command::new(cc)
            .args(flags)
            .arg("-ffreestanding")
            .arg("-I")
            .arg(corpus("include"))
            .arg("-c")
            .arg(corpus(file))
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(
        out.status.success(),
        "{cc} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bytes = std::fs::read(&obj).unwrap();
    let _ = std::fs::remove_file(&obj);
    bytes
}

const GCC_M3: (&str, &[&str]) = (GCC, &["-mthumb", "-mcpu=cortex-m3", "-O2"]);
const GCC_M0: (&str, &[&str]) = (GCC, &["-mthumb", "-mcpu=cortex-m0", "-Os"]);
const GCC_M3_O0: (&str, &[&str]) = (GCC, &["-mthumb", "-mcpu=cortex-m3", "-O0"]);
const GCC_M4: (&str, &[&str]) = (GCC, &["-mthumb", "-mcpu=cortex-m4", "-O1"]);
const CLANG_M0P: (&str, &[&str]) = (
    "clang",
    &[
        "--target=armv6m-none-eabi",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-fropi",
        "-fno-jump-tables",
        "-mno-unaligned-access",
        "-fomit-frame-pointer",
        "-Os",
    ],
);
const CLANG_M3_RWPI: (&str, &[&str]) = (
    "clang",
    &[
        "--target=armv7m-none-eabi",
        "-mcpu=cortex-m3",
        "-mthumb",
        "-frwpi",
        "-Oz",
    ],
);
const CLANG_M35P: (&str, &[&str]) = (
    "clang",
    &[
        "--target=armv8m.main-none-eabi",
        "-mcpu=cortex-m35p+nodsp",
        "-mthumb",
        "-msoft-float",
        "-frwpi",
        "-O2",
    ],
);

/// Run a campaign and fail on any survivor of a fully proved function that the interpreter
/// saw behave differently from the original.
fn mutation(tc: (&str, &[&str]), tag: &str, file: &str, stride: usize) -> Option<mutate::Summary> {
    if !have(tc.0) {
        eprintln!("skipping: {} not installed", tc.0);
        return None;
    }
    let elf = compile(tc.0, tc.1, file, tag);
    let jobs = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(mutate::MAX_JOBS);
    let s = mutate::campaign(&elf, &corpus(file), &[corpus("include")], stride, jobs, 300);
    eprintln!(
        "{file} {tag}: {} mutants, {} killed, {} not vouched for, {} survived, {} crashed the verifier",
        s.mutants,
        s.killed,
        s.lost(),
        s.survivors.len(),
        s.panics.len()
    );
    assert!(s.mutants > 20, "{file} {tag}: too few mutants to mean anything");
    assert!(
        s.killed * 3 > s.mutants,
        "{file} {tag}: fewer than a third of the mutants are detected"
    );
    assert!(
        s.panics.is_empty(),
        "{file} {tag}: the verifier crashed:\n  {}",
        s.panics.join("\n  ")
    );
    let bad: Vec<String> = s
        .suspects()
        .iter()
        .map(|v| format!("{} {}\n    {}", v.func, v.what, v.difference.as_ref().unwrap()))
        .collect();
    assert!(
        bad.is_empty(),
        "{file} {tag}: proved, covered, and different:\n  {}",
        bad.join("\n  ")
    );
    Some(s)
}

/// A deterministic sample: a few hundred mutants across the corpus and the toolchains.
#[test]
fn mutation_sample() {
    std::panic::set_hook(Box::new(|i| {
        // the verifier's own panics are caught per mutant; keep the test's
        if std::thread::current().name().is_some() {
            eprintln!("{i}");
        }
    }));
    mutation(GCC_M3, "gcc-m3-O2", "arith.c", 40);
    mutation(GCC_M0, "gcc-m0-Os", "memory.c", 40);
    mutation(GCC_M3_O0, "gcc-m3-O0", "calls.c", 40);
    mutation(CLANG_M0P, "clang-m0p-Os", "cfeatures.c", 120);
    mutation(CLANG_M35P, "clang-m35p-O2", "extcalls.c", 120);
}

/// The whole campaign: every mutant of every proved function, every corpus file, seven
/// toolchain profiles.  About a million mutants on eight threads: several hours.  Run it under
/// a memory limit (`ulimit -v`).
///
///     cargo test --release --test redteam -- --ignored mutation_campaign --nocapture
///
/// `CVERIF_MUTATION_STRIDE=n` keeps one mutant in n.
#[test]
#[ignore = "long: the full mutation campaign"]
fn mutation_campaign() {
    std::panic::set_hook(Box::new(|_| {}));
    let stride = std::env::var("CVERIF_MUTATION_STRIDE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let files = [
        "arith.c",
        "control.c",
        "memory.c",
        "calls.c",
        "cfeatures.c",
        "extcalls.c",
        "float.c",
        "mutants.c",
        "mutants_c.c",
        "mutants_x.c",
        "mutants_f.c",
        "rw_cipher.c",
        "rw_crc.c",
        "rw_driver.c",
        "rw_fixed.c",
        "rw_fmt.c",
        "rw_fsm.c",
        "rw_gnu.c",
        "rw_list.c",
        "rw_proto.c",
        "rw_ringbuf.c",
        "rw_time.c",
    ];
    let toolchains = [
        (GCC_M3, "gcc-m3-O2"),
        (GCC_M3_O0, "gcc-m3-O0"),
        (GCC_M0, "gcc-m0-Os"),
        (GCC_M4, "gcc-m4-O1"),
        (CLANG_M0P, "clang-m0p-Os"),
        (CLANG_M3_RWPI, "clang-m3rwpi-Oz"),
        (CLANG_M35P, "clang-m35p-O2"),
    ];
    let (mut mutants, mut killed, mut lost, mut survived) = (0, 0, 0, 0);
    for (tc, tag) in toolchains {
        for file in files {
            if let Some(s) = mutation(tc, tag, file, stride) {
                mutants += s.mutants;
                killed += s.killed;
                lost += s.lost();
                survived += s.survivors.len();
            }
        }
    }
    eprintln!(
        "total: {mutants} mutants, {killed} killed, {lost} not vouched for, {survived} survived without an observable difference"
    );
}

/// Hard-float images (`float f(const float *p, unsigned n)`, the result in s0).
const HARD_FLOAT: &str = ".cpu cortex-m4\n.fpu fpv4-sp-d16\n.eabi_attribute Tag_ABI_VFP_args, 1";
/// Sums the floats, the accumulator in s0.
const FSUM: &str = "vldr s0, =0\n movs r2, #0\n1: cmp r2, r1\n bhs 2f\n vldmia r0!, {s1}\n vadd.f32 s0, s0, s1\n {EXTRA}\n adds r2, #1\n b 1b\n2: bx lr\n .ltorg";
/// Counts, and returns the float it was given in s0 untouched.
const FKEEP: &str = "movs r2, #0\n1: cmp r2, r1\n bhs 2f\n {EXTRA}\n adds r2, #1\n b 1b\n2: bx lr";

/// In compare mode the loop relation covers the floating-point registers: a loop head is never
/// assumed to find s0-s31 as they were at entry, nor the same in both images.  Two hard-float
/// images whose loops differ only in an FP register from some iteration on are never
/// EQUIVALENT; identical ones are.
#[test]
fn compare_mode_loops_with_fp_registers() {
    if !have(GCC) {
        return;
    }
    let mut bad = Vec::new();
    // The same loops, one of them also using a scratch FP register: proved by induction.
    for (tag, body, extra) in [("fsum", FSUM, "vmov.f32 s2, s1"), ("fkeep", FKEEP, "vmov.f32 s3, s0")] {
        let good = body.replace("{EXTRA}", "");
        let other = body.replace("{EXTRA}", extra);
        let line = compare_loop_on(HARD_FLOAT, &format!("hf-{tag}-same"), &good, &other);
        eprintln!("{tag} with a scratch FP register: {line}");
        if !line.starts_with("EQUIVALENT") {
            bad.push(format!("{tag} with a scratch FP register: {line}"));
        }
    }
    let differ = [
        (
            "fsum-from-iteration-2",
            FSUM,
            "cmp r2, #1\n it hs\n vaddhs.f32 s0, s0, s1",
        ),
        (
            "fsum-from-iteration-1000",
            FSUM,
            "cmp r2, #1000\n it hs\n vaddhs.f32 s0, s0, s1",
        ),
        (
            "fsum-scratch-register-late",
            FSUM,
            "cmp r2, #1000\n it eq\n vmoveq.f32 s0, s1",
        ),
        (
            "fkeep-from-iteration-2",
            FKEEP,
            "cmp r2, #1\n it hs\n vaddhs.f32 s0, s0, s0",
        ),
        (
            "fkeep-from-iteration-1000",
            FKEEP,
            "cmp r2, #1000\n it eq\n vnegeq.f32 s0, s0",
        ),
        (
            "fkeep-callee-saved-fp-register",
            FKEEP,
            "cmp r2, #1000\n it eq\n vmoveq.f32 s16, s0",
        ),
    ];
    for (tag, body, extra) in differ {
        let good = body.replace("{EXTRA}", "");
        let wrong = body.replace("{EXTRA}", extra);
        for (dir, (old, new)) in [("", (&good, &wrong)), ("-reversed", (&wrong, &good))] {
            let line = compare_loop_on(HARD_FLOAT, &format!("hf-{tag}{dir}"), old, new);
            eprintln!("{tag}{dir}: {line}");
            if line.starts_with("EQUIVALENT") || line.starts_with("IDENTICAL") {
                bad.push(format!("{tag}{dir}: {line}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
