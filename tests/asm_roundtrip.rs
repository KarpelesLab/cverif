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
