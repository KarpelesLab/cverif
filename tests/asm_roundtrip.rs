//! The inline-assembly assembler against GNU as: for every instruction of a list, in unified
//! syntax for Thumb-2 (Cortex-M3) and Thumb-1 (Cortex-M0, as clang uses it) and in divided
//! syntax for Thumb-1 (as GCC passes inline assembly for Cortex-M0), the bytes GNU as produces
//! must be one of the encodings cverif's assembler gives, and every encoding cverif gives must
//! decode to the same operation as the one GNU as chose.
//!
//! Skips itself when `arm-none-eabi-as` is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;

use cverif::thumb::assembler::{Stmt, Syntax, Target, encode, parse};
use cverif::thumb::decode::decode;
use std::path::Path;
use std::process::Command;

const AS: &str = "arm-none-eabi-as";

fn have_as() -> bool {
    Command::new(AS)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn tmpdir() -> std::path::PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("asm_roundtrip");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Assemble `text` with GNU as; the bytes of `.text`, or None if GNU as rejects it.
fn gas(text: &str, cpu: &str, syntax: &str, tag: &str) -> Option<Vec<u8>> {
    let d = tmpdir();
    let s = d.join(format!("{tag}.s"));
    let o = d.join(format!("{tag}.o"));
    let b = d.join(format!("{tag}.bin"));
    std::fs::write(&s, format!("\t.syntax {syntax}\n\t.thumb\n{text}\n")).unwrap();
    let out = cc_cache::output(Command::new(AS).args([&format!("-mcpu={cpu}"), "-o"]).arg(&o).arg(&s)).unwrap();
    if !out.status.success() {
        return None;
    }
    let st = Command::new("arm-none-eabi-objcopy")
        .args(["-O", "binary", "-j", ".text"])
        .arg(&o)
        .arg(&b)
        .status()
        .unwrap();
    assert!(st.success());
    Some(std::fs::read(&b).unwrap())
}

const LINES: &[&str] = &[
    "nop",
    "wfi",
    "wfe",
    "sev",
    "yield",
    "wfi.w",
    "cpsid i",
    "cpsie i",
    "cpsid f",
    "cpsie f",
    "dsb",
    "dsb sy",
    "dsb 0xf",
    "dmb",
    "dmb ish",
    "isb",
    "isb 0xF",
    "mrs r0, primask",
    "mrs r3, basepri",
    "mrs r1, control",
    "mrs r2, psp",
    "mrs r2, msp",
    "mrs r4, ipsr",
    "mrs r5, faultmask",
    "msr primask, r0",
    "msr basepri, r1",
    "msr basepri_max, r2",
    "msr control, r3",
    "msr psp, r0",
    "msr msp, r0",
    "msr faultmask, r4",
    "svc 0",
    "svc #3",
    "svc 255",
    "bkpt",
    "bkpt 0",
    "bkpt #0xab",
    "mov r0, #1",
    "movs r0, #1",
    "movs r0, #255",
    "mov r0, #0x1000",
    "mov r1, #0xff00ff00",
    "mov r2, #0xabab",
    "mvn r0, #0",
    "mov r0, r1",
    "movs r0, r1",
    "mov r8, r1",
    "mov r1, r9",
    "mov r0, r1, lsl #3",
    "movw r0, #0x1234",
    "movt r0, #0x5678",
    "mov.w r0, r1",
    "mvn r0, r1",
    "mvns r0, r1",
    "add r0, r1",
    "add r0, r0, r1",
    "adds r0, r0, r1",
    "add r0, r1, r2",
    "adds r0, r1, r2",
    "add r8, r1",
    "add r0, r8",
    "add r0, #1",
    "adds r0, #1",
    "adds r0, r1, #7",
    "add r0, r1, #7",
    "add r0, r1, #0x100",
    "add r0, r1, #4095",
    "addw r0, r1, #4095",
    "add r0, r1, r2, lsl #2",
    "sub r0, r1",
    "subs r0, r1, r2",
    "sub r0, r1, #1",
    "subs r0, #200",
    "sub r0, r1, #4000",
    "subw r0, r1, #4000",
    "rsb r0, r1, #0",
    "rsbs r0, r1, #0",
    "rsb r0, r1, #10",
    "neg r0, r1",
    "negs r0, r1",
    "adc r0, r1",
    "adcs r0, r1",
    "adc r0, r1, r2",
    "sbc r0, r0, r1",
    "sbcs r0, r1",
    "and r0, r1",
    "ands r0, r1",
    "and r0, r1, #0xff",
    "and r0, r1, r2",
    "ands r0, r0, r1",
    "orr r0, r1",
    "orrs r0, r1",
    "orr r0, r0, #0x80000000",
    "eor r0, r1",
    "eors r0, r0, r1",
    "eor r0, r1, r2, ror #8",
    "bic r0, r1",
    "bics r0, r1",
    "bic r0, r1, #3",
    "orn r0, r1, r2",
    "orn r0, r1, #1",
    "cmp r0, #1",
    "cmp r0, r1",
    "cmp r8, r1",
    "cmp r0, #0x1000",
    "cmp r0, r1, lsl #2",
    "cmn r0, r1",
    "cmn r0, #5",
    "tst r0, r1",
    "tst r0, #0x10",
    "teq r0, r1",
    "teq r0, #1",
    "lsl r0, r1, #2",
    "lsls r0, r1, #2",
    "lsr r0, r1, #31",
    "lsrs r0, r1, #32",
    "asr r0, r1, #1",
    "asrs r0, r1, #32",
    "ror r0, r1, #8",
    "rors r0, r1",
    "lsls r0, r1",
    "lsl r0, r1, r2",
    "lsrs r0, r0, r1",
    "asrs r0, r1",
    "rrx r0, r1",
    "rrxs r0, r1",
    "mul r0, r1",
    "muls r0, r1, r0",
    "mul r0, r1, r2",
    "mla r0, r1, r2, r3",
    "mls r0, r1, r2, r3",
    "umull r0, r1, r2, r3",
    "smull r0, r1, r2, r3",
    "umlal r0, r1, r2, r3",
    "smlal r0, r1, r2, r3",
    "udiv r0, r1, r2",
    "sdiv r0, r1, r2",
    "clz r0, r1",
    "rbit r0, r1",
    "rev r0, r1",
    "rev r8, r1",
    "rev16 r0, r1",
    "revsh r0, r1",
    "rev.w r0, r1",
    "sxtb r0, r1",
    "sxth r0, r1",
    "uxtb r0, r1",
    "uxth r0, r1",
    "uxtb r0, r1, ror #8",
    "uxtb r8, r1",
    "sxtab r0, r1, r2",
    "uxtah r0, r1, r2, ror #16",
    "ubfx r0, r1, #4, #8",
    "sbfx r0, r1, #0, #1",
    "bfi r0, r1, #8, #4",
    "bfc r0, #0, #16",
    "ssat r0, #8, r1",
    "ssat r0, #16, r1, asr #2",
    "usat r0, #8, r1",
    "usat r0, #31, r1, lsl #1",
    "ldr r0, [r1]",
    "ldr r0, [r1, #4]",
    "ldr r0, [r1, #124]",
    "ldr r0, [r1, #128]",
    "ldr r0, [r1, #-4]",
    "ldr r0, [r1, #4]!",
    "ldr r0, [r1], #4",
    "ldr r0, [r1, r2]",
    "ldr r0, [r1, r2, lsl #2]",
    "ldr r0, [sp, #8]",
    "ldr r8, [r1]",
    "ldrb r0, [r1, #31]",
    "ldrb r0, [r1, #32]",
    "ldrh r0, [r1, #62]",
    "ldrsb r0, [r1, r2]",
    "ldrsh r0, [r1, #2]",
    "ldrsb r0, [r1]",
    "str r0, [r1]",
    "str r0, [r1, #4]",
    "str r0, [sp, #1020]",
    "str r0, [r1, #-8]!",
    "str r0, [r1], #-8",
    "strb r0, [r1, r2]",
    "strh r0, [r1, #2]",
    "ldrd r0, r1, [r2]",
    "ldrd r0, r1, [r2, #8]",
    "strd r0, r1, [r2, #-8]!",
    "ldm r0, {r1, r2}",
    "ldm r0!, {r1, r2}",
    "ldmia r0!, {r4-r11}",
    "stmdb r0!, {r4-r11}",
    "stmia r0!, {r1, r2}",
    "stm r0!, {r1-r3}",
    "stmdb sp!, {r3, r14}",
    "ldmia sp!, {r3, r14}",
    "push {r4, lr}",
    "push {r4-r11, lr}",
    "pop {r4, pc}",
    "pop {r8}",
    "push {r8}",
    "bx lr",
    "bx r0",
    "blx r3",
    "mov r0, sp",
    "add r0, sp, #8",
    "add sp, #16",
    "sub sp, sp, #16",
    "add r0, r1, #-4",
    "sub r0, r1, #-4",
    "and r0, r1, #0xffffff00",
    "bic r0, r1, #0xffffff00",
    "orr r0, r1, #0xfffffffe",
    "cmp r0, #-1",
    "cmn r0, #-1",
    "mov r0, #-1",
    "mvn r0, #-2",
    "movs r0, #0x100",
    "movs r0, #-1",
    "ldrb r0, [r1, #-1]",
    "ldrh r0, [r1, #4000]",
    "ldr r0, [r1, #255]!",
    "strb r0, [r1], #1",
    "ldrsh r0, [r1, r2, lsl #1]",
    "adc r0, r1, #1",
    "sbc r0, r1, #0xff",
    "rsb r0, r1, r2",
    "rsbs r0, r1, r2, lsl #1",
    "teq r0, r1, lsl #1",
    "tst r0, #0x80000000",
    "lsr r0, r1, r2",
    "asr r0, r1, r2",
    "ror r0, r1, r2",
    "rev16 r8, r9",
    "sxth r0, r1, ror #16",
    "mrs r0, apsr",
    "mrs r0, xpsr",
    "mrs r0, msplim",
    "msr psplim, r0",
    "isb sy",
    "dmb sy",
    "dsb ish",
    "sev.w",
    "nop.w",
    "udf #0",
    "udf.w #300",
];

const LABELS: &[&str] = &[
    "1: subs r0, #1\n bne 1b",
    "1: b 1b",
    " b 2f\n nop\n2: nop",
    " cbz r0, 1f\n nop\n1: nop",
    " cbnz r3, 1f\n nop\n nop\n1: nop",
    " beq.w 1f\n nop\n1: nop",
    " b.w 1f\n nop\n1: nop",
    " ldr r0, 1f\n nop\n .align 2\n1: .word 0x12345678",
    " ldr r3, lit\n bx lr\n .align 4\nlit: .word 7",
    " cmp r0, #0\n it eq\n moveq r0, #1",
    " cmp r0, r1\n ite lt\n movlt r0, r1\n movge r0, #0",
    " cmp r0, r1\n itt ne\n addne r0, r1\n subne r0, #1",
    " adr r0, 1f\n nop\n .align 2\n1: .word 1",
    " ldr r0, =0x12345678",
    " ldr r1, =5",
    " ldr r1, =0xff00ff00",
    // A table branch over entries given by expressions over labels, and the address of a
    // label of the text in a literal (random_delays.c of the Trezor firmware, issue #45).
    " tbb [r1, r0]\nt: .byte (a - t)/2, (b - t)/2\na: nop\nb: nop",
    " ldr r0, [r2];loop:subs r0, $3;bhs loop;add r0, $3;and r0, r0, $3;ldr r1, =table;tbb [r1, r0];\
     base:table:.byte (wait_0 - base)/2;.byte (wait_1 - base)/2;.byte (wait_2 - base)/2;\
     .byte (wait_2 - base)/2;wait_2:add r0, $1;wait_1:add r0, $1;wait_0:",
    " .short (2f - 1f) * 3 + 1\n1: nop\n2: nop",
];

fn ours(text: &str, t: Target) -> Result<Vec<Vec<u8>>, String> {
    let stmts = parse(text)?;
    let a = cverif::thumb::assembler::assemble(&stmts, 0, t, &|_| None)?;
    Ok(vec![a.bytes])
}

#[test]
fn umaal_matches_gnu_as() {
    if !have_as() {
        return;
    }
    let line = "umaal r2, r3, r1, r0";
    let bytes = gas(line, "cortex-m4", "unified", "umaal").unwrap();
    assert!(ours(line, Target::V7M).unwrap().contains(&bytes));
    let insn = decode(&bytes, 0, false).unwrap();
    assert_eq!(insn.to_string(), line);
    assert_eq!(cverif::thumb::assembler::regs_of(&insn.op), Some((15, 12)));
}

#[test]
fn single_instructions_match_gnu_as() {
    if !have_as() {
        eprintln!("skipping: {AS} not installed");
        return;
    }
    let configs = [
        ("cortex-m3", "unified", Target::V7M),
        ("cortex-m0", "unified", Target::V6M),
        ("cortex-m0", "divided", Target::V6M.with_syntax(Syntax::Divided)),
    ];
    let mut failures = Vec::new();
    let mut checked = 0;
    for (ci, (cpu, syn, t)) in configs.iter().enumerate() {
        for (li, line) in LINES.iter().enumerate() {
            let tag = format!("l{ci}_{li}");
            let gas_bytes = gas(line, cpu, syn, &tag);
            let stmts = match parse(line) {
                Ok(s) => s,
                Err(e) => {
                    if gas_bytes.is_some() {
                        failures.push(format!("{cpu}/{syn}: `{line}`: we cannot parse: {e}"));
                    }
                    continue;
                }
            };
            let Stmt::Insn(insn) = &stmts[0] else { panic!() };
            let cands = encode(insn, 0, false, *t, &|_| None, Some(8));
            match (gas_bytes, cands) {
                (None, Ok(c)) => {
                    // GNU as refuses it for this target; we may be more liberal only where the
                    // encoding exists in the architecture (checked for Thumb-1 by the filter).
                    let _ = c;
                }
                (Some(g), Err(e)) => failures.push(format!("{cpu}/{syn}: `{line}`: gas {g:02x?}, ours: {e}")),
                (None, Err(_)) => {}
                (Some(g), Ok(c)) => {
                    checked += 1;
                    let bytes: Vec<Vec<u8>> = c
                        .iter()
                        .map(|e| e.iter().flat_map(|h| h.to_le_bytes()).collect())
                        .collect();
                    // `ldr rX, =v` with a pool: compare the instruction only.
                    let g_insn = if line.contains('=') {
                        g[..bytes[0].len().min(g.len())].to_vec()
                    } else {
                        g.clone()
                    };
                    if !bytes.contains(&g_insn) && !line.contains('=') {
                        failures.push(format!(
                            "{cpu}/{syn}: `{line}`: gas {g:02x?} not among ours {bytes:02x?}"
                        ));
                        continue;
                    }
                    // The encoding we execute must be the operation GNU as chose.
                    let gop = decode(&g, 0, false).map(|i| i.op);
                    let b = &bytes[0];
                    let op = decode(b, 0, false).map(|i| i.op);
                    if b.len() == g.len() && op != gop && !line.contains('=') && *line != "nop" {
                        failures.push(format!(
                            "{cpu}/{syn}: `{line}`: our {b:02x?} decodes to {op:?}, gas's to {gop:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(checked > 300, "only {checked} checked");
}

#[test]
fn texts_with_labels_match_gnu_as() {
    if !have_as() {
        return;
    }
    let mut failures = Vec::new();
    for (k, text) in LABELS.iter().enumerate() {
        for (cpu, syn, t) in [
            ("cortex-m3", "unified", Target::V7M),
            ("cortex-m0", "divided", Target::V6M.with_syntax(Syntax::Divided)),
        ] {
            let Some(g) = gas(text, cpu, syn, &format!("t{k}{cpu}{syn}")) else {
                continue;
            };
            match ours(text, t) {
                Ok(v) => {
                    if !v.contains(&g) {
                        failures.push(format!("{cpu}/{syn}: `{text}`: gas {g:02x?}, ours {:02x?}", v[0]));
                    }
                }
                Err(e) => failures.push(format!("{cpu}/{syn}: `{text}`: {e}")),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Is the GNU as installed the one these comparisons were made with?  What GNU as accepts,
/// what it refuses and the bytes it makes are said of that version (2.47, built for a
/// 64-bit host): another may take a spelling this one refuses, refuse one it takes, or
/// compute an expression in fewer bits, which is no fault of cverif's.
fn reference_gas() -> bool {
    let out = Command::new(AS).arg("--version").output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().last())
        .is_some_and(|v| v == "2.47" || v.starts_with("2.47."))
}

/// The end of a comparison with GNU as: `failures` are what cverif does that it must not
/// whatever GNU as does, `drift` the differences with GNU as, which are failures with the
/// reference version and printed with another (see `reference_gas`).
fn conclude(mut failures: Vec<String>, drift: Vec<String>) {
    if reference_gas() {
        failures.extend(drift);
    } else if !drift.is_empty() {
        eprintln!(
            "{} differences with a GNU as that is not the reference one:\n{}",
            drift.len(),
            drift.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
        );
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.iter().take(120).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// Assemble each of `texts` on its own with GNU as, in one run of it: the bytes GNU as makes
/// of each, or None for one it refuses.  Each text is given a place of its own (`SLOT` bytes,
/// the text at a multiple of four) and its length is read from the object; the texts GNU as
/// reports an error in are left out and the rest assembled again.
fn gas_each(texts: &[String], cpu: &str, syntax: &str, tag: &str) -> Vec<Option<Vec<u8>>> {
    const SLOT: usize = 64;
    let d = tmpdir();
    let s = d.join(format!("{tag}.s"));
    let o = d.join(format!("{tag}.o"));
    let b = d.join(format!("{tag}.bin"));
    let mut refused = vec![false; texts.len()];
    for _ in 0..8 {
        let mut src = format!("\t.syntax {syntax}\n\t.thumb\n");
        // The first line of each text in the file, counted from 1.
        let mut first = Vec::new();
        let mut line = 3;
        for (k, t) in texts.iter().enumerate() {
            src += &format!("\t.org {}\n\t.short .Le{k} - .Ls{k}, 0\n.Ls{k}:\n", k * SLOT);
            line += 3;
            first.push(line);
            if !refused[k] {
                src += t;
                src.push('\n');
                line += t.split('\n').count();
            }
            src += &format!(".Le{k}:\n");
            line += 1;
        }
        std::fs::write(&s, src).unwrap();
        let out = cc_cache::output(Command::new(AS).args([&format!("-mcpu={cpu}"), "-o"]).arg(&o).arg(&s)).unwrap();
        if out.status.success() {
            let st = Command::new("arm-none-eabi-objcopy")
                .args(["-O", "binary", "-j", ".text"])
                .arg(&o)
                .arg(&b)
                .status()
                .unwrap();
            assert!(st.success());
            let bin = std::fs::read(&b).unwrap();
            return (0..texts.len())
                .map(|k| {
                    let at = k * SLOT;
                    let len = usize::from(u16::from_le_bytes([bin[at], bin[at + 1]]));
                    assert!(len <= SLOT - 4, "`{}` is too long for its place", texts[k]);
                    (!refused[k]).then(|| bin[at + 4..at + 4 + len].to_vec())
                })
                .collect();
        }
        // `<file>:<line>: Error: <why>`
        let stderr = String::from_utf8_lossy(&out.stderr);
        let mut found = false;
        for l in stderr.lines() {
            let Some((head, _)) = l.split_once(": Error:") else {
                continue;
            };
            // (An error without a line is of a text that has one with its line as well: a
            // local label that is not defined, in a statement refused for what follows it.
            // A run that has only such errors fails below.)
            let Some(n) = head.rsplit(':').next().and_then(|n| n.trim().parse::<usize>().ok()) else {
                continue;
            };
            let k = first.partition_point(|&f| f <= n) - 1;
            assert!(
                n < first[k] + texts[k].split('\n').count(),
                "an error outside the texts: {l}"
            );
            found |= !refused[k];
            refused[k] = true;
        }
        assert!(found, "GNU as failed without an error in a text:\n{stderr}");
    }
    panic!("GNU as still reports errors after eight runs");
}

/// What cverif's assembler makes of `text` alone: the bytes of each encoding of an
/// instruction, preferred first, or the bytes of the whole text when it is more than one
/// statement.  Of a literal load and its pool (`ldr r0, =5` / `.ltorg`): the text with its
/// pool, and each encoding of the instruction (GNU as moves the value where it can, and
/// then has no pool).
fn ours_each(text: &str, t: Target) -> Result<Vec<Vec<u8>>, String> {
    let stmts = parse(text)?;
    let bytes = |all: Vec<Vec<u16>>| -> Vec<Vec<u8>> {
        all.iter()
            .map(|e| e.iter().flat_map(|h| h.to_le_bytes()).collect())
            .collect()
    };
    match stmts.as_slice() {
        [Stmt::Insn(insn)] => Ok(bytes(encode(insn, 0, false, t, &|_| None, None)?)),
        [Stmt::Insn(insn), Stmt::Ltorg] => {
            let a = cverif::thumb::assembler::assemble(&stmts, 0, t, &|_| None)?;
            let mut all = vec![a.bytes];
            all.extend(bytes(encode(insn, 0, false, t, &|_| None, Some(4))?));
            Ok(all)
        }
        _ => {
            let a = cverif::thumb::assembler::assemble(&stmts, 0, t, &|_| None)?;
            Ok(vec![a.bytes])
        }
    }
}

/// The two places where cverif is stricter than GNU as 2.47 on a load or store of several
/// registers, both where the statement names nothing a binary can be compared with:
/// - `stmia` whose base is in the list and is not its lowest register, in the 16-bit
///   encoding: the value stored for the base is UNKNOWN (GNU as warns);
/// - `ldmia sp, {rt}` / `stmia sp, {rt}` of a register above r7: GNU as 2.47 puts the
///   register's number in a field of three bits, and `stmia sp, {r8}` comes out as `ldr r0,
///   [sp]`.
fn stricter_than_gas(case: &Case, syntax: Syntax) -> bool {
    let Case {
        store,
        before,
        base,
        wback,
        list,
        wide,
        ..
    } = *case;
    let low = list & !0xff == 0;
    let sixteen = !before && base < 8 && low && wide != Some(true) && (syntax == Syntax::Divided || wback);
    let unknown = store && sixteen && list & (1 << base) != 0 && list & ((1 << base) - 1) != 0;
    let high_at_sp = !before && base == 13 && !wback && list.count_ones() == 1 && !low;
    unknown || (high_at_sp && syntax == Syntax::Unified)
}

/// A load or store of several registers: the statement, and what it says.  `list` is 0 for
/// a statement that is only assembled (another spelling of a list, a list that is none).
struct Case {
    text: String,
    store: bool,
    /// `ldmdb`, `stmdb` and their other names (not `push`, which is written without a base).
    before: bool,
    base: u16,
    wback: bool,
    list: u16,
    wide: Option<bool>,
}

/// The loads and stores of several registers (`ldm`, `stm`, `push`, `pop` and every other
/// name they have), with every kind of base and of list, with `!` and without, with `.n`,
/// with `.w` and with neither: cverif's assembler accepts what GNU as accepts, refuses what
/// it refuses, and the first encoding it gives is, byte for byte, the one GNU as makes.  Its
/// other encodings are the ones GNU as makes of the statement with `.n` and with `.w`.
#[test]
fn multi_register_transfers_match_gnu_as() {
    if !have_as() {
        eprintln!("skipping: {AS} not installed");
        return;
    }
    const REGS: [&str; 16] = [
        "r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12", "sp", "lr", "pc",
    ];
    const LISTS: [u16; 26] = [
        0x0001, 0x0002, 0x0010, 0x0080, 0x0100, 0x1000, 0x2000, 0x4000, 0x8000, 0x0003, 0x0006, 0x00ff, 0x0110, 0x4010,
        0x8010, 0xc010, 0xc000, 0x2010, 0x4003, 0x0300, 0x4ff0, 0x5fff, 0x8080, 0x4100, 0x00f0, 0x0012,
    ];
    let spell = |list: u16| -> String {
        let names: Vec<&str> = (0..16).filter(|r| list >> r & 1 != 0).map(|r| REGS[r]).collect();
        format!("{{{}}}", names.join(", "))
    };
    let mut cases: Vec<Case> = Vec::new();
    let widths = [("", None), (".n", Some(false)), (".w", Some(true))];
    for (m, store, before) in [
        ("ldm", false, false),
        ("ldmia", false, false),
        ("ldmfd", false, false),
        ("ldmdb", false, true),
        ("ldmea", false, true),
        ("stm", true, false),
        ("stmia", true, false),
        ("stmea", true, false),
        ("stmdb", true, true),
        ("stmfd", true, true),
    ] {
        for (suffix, wide) in widths {
            for base in [0u16, 1, 4, 7, 8, 12, 13, 14, 15] {
                for wback in [false, true] {
                    for list in LISTS {
                        let bang = if wback { "!" } else { "" };
                        cases.push(Case {
                            text: format!("\t{m}{suffix} {}{bang}, {}", REGS[base as usize], spell(list)),
                            store,
                            before,
                            base,
                            wback,
                            list,
                            wide,
                        });
                    }
                }
            }
        }
    }
    for (m, store) in [("push", true), ("pop", false)] {
        for (suffix, wide) in widths {
            for list in LISTS {
                cases.push(Case {
                    text: format!("\t{m}{suffix} {}", spell(list)),
                    store,
                    before: false,
                    base: 13,
                    wback: true,
                    list,
                    wide,
                });
            }
        }
    }
    // Other spellings of a list, and lists that are none.
    for text in [
        "push {r4-r6}",
        "push {r4 - r6, lr}",
        "push { r4 , r5 }",
        "push {r6, r4}",
        "push {r4, r4}",
        "push {r4-r6, r5-r7}",
        "push {R4, LR}",
        "PUSH {r4, lr}",
        "push {r4-r12, lr}",
        "push {r4-ip}",
        "push {fp, ip}",
        "push {}",
        "push {r4,}",
        "push {,r4}",
        "push {r4-r4}",
        "push {r6-r4}",
        "push {r16}",
        "push {r04}",
        "push r4",
        "push {r4",
        "ldmia r0, {}",
        "ldmia r0 !, {r1, r2}",
        "ldmia r0, {r1, r2}^",
        "ldmia r0, r1",
        "ldmia {r1, r2}",
        "ldmib r0, {r1, r2}",
        "ldmda r0, {r1, r2}",
        "stmib r0, {r1, r2}",
        "stmda r0, {r1, r2}",
        "ldmed r0, {r1, r2}",
        "stmfa r0, {r1, r2}",
    ] {
        cases.push(Case {
            text: format!("\t{text}"),
            store: false,
            before: false,
            base: 0,
            wback: false,
            list: 0,
            wide: None,
        });
    }
    let texts: Vec<String> = cases.iter().map(|c| c.text.clone()).collect();
    let place: std::collections::HashMap<&str, usize> =
        texts.iter().enumerate().map(|(k, t)| (t.as_str(), k)).collect();
    let (mut failures, mut drift) = (Vec::new(), Vec::new());
    let mut checked = 0;
    for (cpu, syn, t) in [
        ("cortex-m3", "unified", Target::V7M),
        ("cortex-m0", "unified", Target::V6M),
        ("cortex-m3", "divided", Target::V7M.with_syntax(Syntax::Divided)),
        ("cortex-m0", "divided", Target::V6M.with_syntax(Syntax::Divided)),
    ] {
        let gas = gas_each(&texts, cpu, syn, &format!("multi-{cpu}-{syn}"));
        // What GNU as makes of the same statement with a width suffix: the statement is
        // generated with each, so the answer is in `gas`.
        let with_width = |text: &str, wide: bool| -> Option<&Vec<u8>> {
            let (m, rest) = text.trim_start().split_once(' ')?;
            let want = format!("\t{m}{} {rest}", if wide { ".w" } else { ".n" });
            gas[*place.get(want.as_str())?].as_ref()
        };
        for (k, case) in cases.iter().enumerate() {
            let Case { text, list, wide, .. } = case;
            let ours = ours_each(text, t);
            let strict = *list != 0 && stricter_than_gas(case, t.syntax);
            match (&gas[k], ours) {
                (None, Err(_)) => {}
                (None, Ok(o)) => drift.push(format!("{cpu}/{syn}: `{text}`: GNU as refuses it, ours: {o:02x?}")),
                (Some(_), Err(_)) if strict => {}
                (Some(g), Err(e)) => drift.push(format!("{cpu}/{syn}: `{text}`: GNU as {g:02x?}, ours: {e}")),
                (Some(g), Ok(o)) => {
                    checked += 1;
                    if strict {
                        failures.push(format!("{cpu}/{syn}: `{text}`: accepted, {o:02x?} (GNU as {g:02x?})"));
                    } else if o[0] != *g {
                        drift.push(format!("{cpu}/{syn}: `{text}`: GNU as {g:02x?}, ours {o:02x?}"));
                    } else if *list == 0 {
                        // (another spelling of a list: the first encoding is what is compared)
                    } else if wide.is_none() {
                        // The other encodings: GNU as's with `.n` and with `.w`, no other.
                        let others: Vec<&Vec<u8>> = [false, true].iter().filter_map(|&w| with_width(text, w)).collect();
                        if syn == "unified" && !others.iter().all(|x| o.contains(x)) {
                            drift.push(format!(
                                "{cpu}/{syn}: `{text}`: ours {o:02x?} lack one of {others:02x?}"
                            ));
                        }
                        if !o[1..].iter().all(|x| others.contains(&x)) {
                            drift.push(format!("{cpu}/{syn}: `{text}`: ours {o:02x?}, GNU as's {others:02x?}"));
                        }
                    } else if o.len() != 1 {
                        drift.push(format!("{cpu}/{syn}: `{text}`: more than one encoding: {o:02x?}"));
                    }
                }
            }
        }
    }
    conclude(failures, drift);
    assert!(checked > 4000, "only {checked} checked");
}

/// The same inside an IT block, where a load of PC is a branch: GNU as wants it last, and
/// so does cverif (also the 16-bit `pop`, which GNU as lets through).
#[test]
fn multi_register_transfers_in_it_blocks_match_gnu_as() {
    if !have_as() {
        return;
    }
    let texts: Vec<String> = [
        "\tit eq\n\tldmiaeq r0, {r4, lr}",
        "\tit eq\n\tldmiaeq r0, {r4, pc}",
        "\tit ne\n\tldmiane r0!, {r1, r2}",
        "\tit eq\n\tldmiaeq r0, {r4}",
        "\tit eq\n\tldmiaeq r0, {pc}",
        "\tit eq\n\tpopeq {r4, pc}",
        "\tit eq\n\tpopeq {r4, lr}",
        "\tit eq\n\tpusheq {r4, lr}",
        "\tit eq\n\tstmdbeq r0!, {r4, lr}",
        "\tit eq\n\tldmdbeq r0, {r4, pc}",
        "\titt eq\n\tldmiaeq r0, {r4, lr}\n\tldmiaeq r1, {r4, pc}",
        "\titt eq\n\tmoveq r0, #1\n\tpopeq {r4, pc}",
        "\tite eq\n\tldmiaeq r0, {r4, lr}\n\tldmiane r0, {r4, pc}",
        // not the last: refused
        "\titt eq\n\tldmiaeq r0, {r4, pc}\n\tmoveq r0, #1",
        "\titt eq\n\tldmiaeq r0, {pc}\n\tmoveq r0, #1",
        "\titt eq\n\tldmdbeq r0, {r4, pc}\n\tmoveq r0, #1",
        "\titt eq\n\tpopeq.w {r4, pc}\n\tmoveq r0, #1",
        "\titt eq\n\tpopeq.w {pc}\n\tmoveq r0, #1",
        "\tite eq\n\tpopeq {r4, r8, pc}\n\tmovne r0, #1",
        "\titt eq\n\tbxeq lr\n\tmoveq r0, #1",
        "\tite eq\n\tmoveq pc, lr\n\tmovne r0, #1",
    ]
    .iter()
    .map(|t| t.to_string())
    .collect();
    let gas = gas_each(&texts, "cortex-m3", "unified", "multi-it");
    let mut drift = Vec::new();
    for (text, g) in texts.iter().zip(&gas) {
        match (g, ours_each(text, Target::V7M)) {
            (None, Err(_)) => {}
            (Some(g), Ok(o)) if o[0] == *g => {}
            (g, o) => drift.push(format!("`{text}`: GNU as {g:02x?}, ours {o:02x?}")),
        }
    }
    if gas.iter().filter(|g| g.is_some()).count() != 13 {
        drift.push(format!(
            "GNU as takes {} of them",
            gas.iter().filter(|g| g.is_some()).count()
        ));
    }
    // The one statement GNU as takes and cverif does not: the 16-bit `pop` of PC that is
    // not the last of its block, which is as UNPREDICTABLE as the 32-bit one.
    let text = "\titt eq\n\tpopeq {r4, pc}\n\tmoveq r0, #1".to_string();
    if gas_each(std::slice::from_ref(&text), "cortex-m3", "unified", "multi-it-pop")[0].is_none() {
        drift.push(format!("GNU as refuses `{text}`"));
    }
    conclude(Vec::new(), drift);
    assert!(ours_each(&text, Target::V7M).is_err());
}

/// Integers in every place an assembly text has one, in every spelling: cverif reads the
/// value GNU as reads, and reads none where GNU as refuses the spelling.
#[test]
fn integers_match_gnu_as() {
    if !have_as() {
        eprintln!("skipping: {AS} not installed");
        return;
    }
    // Spellings of a number, and things that look like one.
    const NUMBERS: &[&str] = &[
        "0",
        "5",
        "255",
        "0x12",
        "0X1F",
        "0x1b",
        "0x1f",
        "0xbu",
        "0b101",
        "0B11",
        "010",
        "0777",
        "00",
        "08",
        "09",
        "019",
        "0b2",
        "0xg",
        // C suffixes, and what is none
        "5u",
        "5U",
        "5l",
        "5L",
        "5ul",
        "5UL",
        "5uL",
        "5Ul",
        "5lu",
        "5LU",
        "5ll",
        "5LL",
        "5lL",
        "5ull",
        "5ULL",
        "5llu",
        "5LLU",
        "0x12u",
        "0x12UL",
        "0x12ull",
        "0x12lu",
        "010u",
        "010UL",
        "0b101u",
        "0b101ul",
        "0u",
        "5uu",
        "5lll",
        "5lul",
        "5ulu",
        "5ulll",
        "5z",
        "5uz",
        "5i64",
        "5h",
        "5d",
        "5e",
        "5 u",
        "5_0",
        "0x12h",
        // local labels where there is none, and what is neither a label nor a number
        "1B",
        "1F",
        "1bu",
        "1ub",
        "1lb",
        "1fu",
        "01b",
        "010f",
        "0b1f",
        "0f1",
        "0d10",
        "0e10",
        "1.5",
        "1e3",
        // characters
        "'a'",
        "'0'",
        // expressions: GNU as's ranks are not C's
        "1 + 2 << 3",
        "4 + 2 & 3",
        "16 >> 2 * 2",
        "1 << 2 + 1",
        "1 | 2 ^ 3",
        "6 & 3 | 8",
        "1 ! ~4",
        "2 * 3 + 4 * 5",
        "(1 + 2) * 3",
        "~0xf0 & 0xff",
        "- 3 + 5",
        "0x12u + 1UL",
        "(2ul << 4u) | 010",
        "100 / 7u",
        "100 % 7",
        "5 5",
    ];
    // What GNU as takes and cverif does not read: `0x` without a digit (0 for GNU as), a
    // character without its closing quote or before a suffix, a character written with a
    // backslash (`'\''` is 0x27), a division by zero (GNU as warns, and the result is the
    // dividend), a number of more than 64 bits (GNU as warns and truncates it).
    const NOT_READ: &[&str] = &[
        "0x",
        "'a",
        "'a'u",
        "'\\''",
        "'\\n'",
        "1 / 0",
        "1 % 0",
        "0x10000000000000000",
        "18446744073709551616",
    ];
    // The places: `{}` is the number.
    const PLACES: &[&str] = &[
        "\t.byte {}",
        "\t.short {}",
        "\t.hword {}",
        "\t.2byte {}",
        "\t.word {}",
        "\t.long {}",
        "\t.int {}",
        "\t.4byte {}",
        "\t.word 1, {}, 2",
        "\tmovs r0, #{}",
        "\tmov r0, #{}",
        "\tcmp r1, #{}",
        "\tadd r0, r1, #{}",
        "\tldr r0, [r1, #{}]",
        "\tlsl r0, r1, #{}",
        "\tsvc {}",
        "\tsvc #{}",
        "\tbkpt {}",
        "\tldr r0, ={}\n\t.ltorg",
    ];
    // Spellings of the unified syntax only (the divided one has `add` and `lsl` for the
    // instructions that set the flags, and wants its `#`).
    const UNIFIED_PLACES: &[&str] = &["\tadds r0, r1, #{}", "\tlsls r0, r1, #{}", "\tldr r0, [r1, {}]"];
    let mut texts: Vec<String> = Vec::new();
    for place in PLACES {
        for n in NUMBERS {
            texts.push(place.replace("{}", n));
        }
    }
    let not_read: Vec<String> = NOT_READ.iter().map(|n| format!("\t.word {n}")).collect();
    // Whole texts: values of 64 bits, of which each place takes what it holds, and what is
    // more than a number.
    for text in [
        "\t.word 0xffffffff",
        "\t.word 4294967295u",
        "\t.word 0xffffffffffffffff >> 40",
        "\t.word -1 >> 40",
        "\t.word -8 / 3",
        "\t.word -7 % 3",
        "\t.word 1 << 31",
        "\t.word 1 << 32 >> 32",
        "\t.word (1 << 40) >> 36",
        "\t.word 0xffffffffffffffffu / 0x100000000u",
        "\t.word 1 << 64",
        "\t.word 0x80000000 >> 64",
        "\t.byte 0x80, -1, 255",
        "\tmov r0, #0xff000000",
        "\tmov r0, #0xff000000UL",
        "\tmvn r0, #0x0ff0u",
        "\tldr r0, =0x12345678u\n\t.ltorg",
        "\tldr r0, =0x12345678UL\n\t.ltorg",
        "\tldr r0, =0x12345678ull\n\t.ltorg",
        "\tldr r0, =0x12345678\n\t.ltorg",
        "\tldr r0, =0x12345678uu\n\t.ltorg",
        "\tldr r0, =0x12345678lul\n\t.ltorg",
        "\tldr r0, [pc, #0]\n\tbx lr\n\t.word 0x12345678UL",
        "1:\tcmp r0, #1u\n\tbne 1b",
        "1:\tcmp r0, #1\n\tbne 1B",
        "1:\tcmp r0, #1\n\tbne 1bu",
        "\tb 1f\n\tnop\n1:\tnop",
        "\tb 1F\n\tnop\n1:\tnop",
        "0:\tnop\n\tb 0b",
        "0:\tnop\n\tb 0B",
    ] {
        texts.push(text.to_string());
    }
    let (mut failures, mut drift) = (Vec::new(), Vec::new());
    let mut checked = 0;
    for (cpu, syn, t) in [
        ("cortex-m3", "unified", Target::V7M),
        ("cortex-m0", "divided", Target::V6M.with_syntax(Syntax::Divided)),
    ] {
        let mut texts = texts.clone();
        if syn == "unified" {
            for place in UNIFIED_PLACES {
                texts.extend(NUMBERS.iter().map(|n| place.replace("{}", n)));
            }
        }
        let gas = gas_each(&texts, cpu, syn, &format!("integers-{cpu}-{syn}"));
        for (text, g) in texts.iter().zip(&gas) {
            let ours = ours_each(text, t);
            match (g, ours) {
                (None, Err(_)) => {}
                (None, Ok(o)) => drift.push(format!("{cpu}/{syn}: `{text}`: GNU as refuses it, ours: {o:02x?}")),
                (Some(g), Err(e)) => drift.push(format!("{cpu}/{syn}: `{text}`: GNU as {g:02x?}, ours: {e}")),
                (Some(g), Ok(o)) => {
                    checked += 1;
                    if !o.contains(g) {
                        drift.push(format!("{cpu}/{syn}: `{text}`: GNU as {g:02x?}, ours {o:02x?}"));
                    }
                }
            }
        }
        // What cverif does not read, GNU as assembles: each of them is a statement the
        // source has and cverif answers UNSUPPORTED for, not a value read otherwise.
        let gas = gas_each(&not_read, cpu, syn, &format!("not-read-{cpu}-{syn}"));
        for (text, g) in not_read.iter().zip(&gas) {
            if g.is_none() {
                drift.push(format!("{cpu}/{syn}: `{text}`: GNU as refuses it too"));
            }
            if let Ok(o) = ours_each(text, t) {
                failures.push(format!("{cpu}/{syn}: `{text}`: ours {o:02x?}, GNU as {g:02x?}"));
            }
        }
    }
    conclude(failures, drift);
    assert!(checked > 1500, "only {checked} checked");
}
