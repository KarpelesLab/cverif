//! Differential test of the floating-point instructions against QEMU's Cortex-M7 (FPv5 with
//! double precision).
//!
//! Every form the decoder models is assembled into a small function that loads s0-s15, r2 and
//! r3 from an input vector (r2 and r3 are compared first, to give VSEL flags to look at), runs
//! the instruction and stores s0-s15, the condition flags, r2, r3 and two words of scratch
//! memory.  A firmware runs every function on every input vector under QEMU and prints the
//! results; the symbolic executor runs the same functions from the ELF file, once with the
//! inputs as constants and once as symbols pinned by the path condition, and the values its
//! terms evaluate to must be those QEMU printed.  NaN results only have to be NaNs: which NaN
//! an operation returns is left open by the model.
//!
//! The test skips itself when `arm-none-eabi-gcc` or `qemu-system-arm` is not installed.

#[path = "support/minilib.rs"]
mod minilib;
use cverif::image::Image;
use cverif::sym::{Ctx, Limits};
use cverif::term::{Env, Node, T};
use cverif::thumb::exec::{Callee, Exit, Machine};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: &str = "arm-none-eabi-gcc";
const QEMU: &str = "qemu-system-arm";
/// Words of an input vector: s0-s15, r2, r3.
const IN_WORDS: usize = 18;
/// Words of a result: s0-s15, flags (N Z C V as bits 3-0), r2, r3, two words of memory.
const OUT_WORDS: usize = 21;
const VECTORS: usize = 24;
const IN_ADDR: u32 = 0x2000_1000;
const OUT_ADDR: u32 = 0x2000_2000;
const SP: u32 = 0x2000_8000;

/// The instruction sequences under test (registers: s0-s15 / d0-d7, r2, r3; r0 points to the
/// inputs, r1 to the outputs).
const CASES: &[&str] = &[
    // arithmetic
    "vadd.f32 s4, s0, s1",
    "vadd.f64 d2, d0, d1",
    "vsub.f32 s4, s0, s1",
    "vsub.f64 d2, d0, d1",
    "vmul.f32 s4, s0, s1",
    "vmul.f64 d2, d0, d1",
    "vdiv.f32 s4, s0, s1",
    "vdiv.f64 d2, d0, d1",
    "vnmul.f32 s4, s0, s1",
    "vnmul.f64 d2, d0, d1",
    "vmla.f32 s2, s0, s1",
    "vmla.f64 d2, d0, d1",
    "vmls.f32 s2, s0, s1",
    "vmls.f64 d2, d0, d1",
    "vnmla.f32 s2, s0, s1",
    "vnmla.f64 d2, d0, d1",
    "vnmls.f32 s2, s0, s1",
    "vnmls.f64 d2, d0, d1",
    "vfma.f32 s2, s0, s1",
    "vfma.f64 d2, d0, d1",
    "vfms.f32 s2, s0, s1",
    "vfms.f64 d2, d0, d1",
    "vfnma.f32 s2, s0, s1",
    "vfnma.f64 d2, d0, d1",
    "vfnms.f32 s2, s0, s1",
    "vfnms.f64 d2, d0, d1",
    "vmaxnm.f32 s4, s0, s1",
    "vmaxnm.f64 d2, d0, d1",
    "vminnm.f32 s4, s0, s1",
    "vminnm.f64 d2, d0, d1",
    "vmla.f32 s0, s0, s0",
    // one operand
    "vmov.f32 s4, s0",
    "vmov.f64 d2, d0",
    "vabs.f32 s4, s0",
    "vabs.f64 d2, d0",
    "vneg.f32 s4, s0",
    "vneg.f64 d2, d0",
    "vsqrt.f32 s4, s0",
    "vsqrt.f64 d2, d0",
    "vmov.f32 s3, #-1.5",
    "vmov.f32 s15, #31.0",
    "vmov.f64 d3, #0.125",
    // comparisons and selections
    "vcmp.f32 s0, s1\n vmrs APSR_nzcv, fpscr",
    "vcmpe.f32 s0, s1\n vmrs APSR_nzcv, fpscr",
    "vcmp.f32 s0, #0.0\n vmrs APSR_nzcv, fpscr",
    "vcmp.f64 d0, d1\n vmrs APSR_nzcv, fpscr",
    "vcmpe.f64 d1, #0.0\n vmrs APSR_nzcv, fpscr",
    "vcmp.f32 s0, s1\n vmrs APSR_nzcv, fpscr\n vselgt.f32 s4, s2, s3",
    "vcmp.f64 d0, d1\n vmrs APSR_nzcv, fpscr\n vselge.f64 d2, d0, d1",
    "vselgt.f32 s4, s0, s1",
    "vselge.f32 s4, s0, s1",
    "vseleq.f64 d2, d0, d1",
    "vselvs.f32 s4, s0, s1",
    "vcmp.f32 s0, s1\n vmrs APSR_nzcv, fpscr\n it hi\n vmovhi.f32 s5, s6",
    "vcmp.f64 d0, d1\n vmrs APSR_nzcv, fpscr\n ite lt\n vaddlt.f64 d2, d0, d1\n vsubge.f64 d2, d0, d1",
    // conversions
    "vcvt.s32.f32 s4, s0",
    "vcvt.u32.f32 s4, s0",
    "vcvtr.s32.f32 s4, s0",
    "vcvtr.u32.f32 s4, s0",
    "vcvt.s32.f64 s4, d0",
    "vcvt.u32.f64 s4, d0",
    "vcvtr.s32.f64 s4, d0",
    "vcvt.f32.s32 s4, s0",
    "vcvt.f32.u32 s4, s0",
    "vcvt.f64.s32 d2, s0",
    "vcvt.f64.u32 d2, s1",
    "vcvt.f64.f32 d2, s0",
    "vcvt.f32.f64 s4, d0",
    "vcvta.s32.f32 s4, s0",
    "vcvtn.s32.f32 s4, s0",
    "vcvtp.u32.f32 s4, s0",
    "vcvtm.s32.f32 s4, s0",
    "vcvta.u32.f64 s4, d0",
    "vcvtn.u32.f64 s4, d0",
    "vcvtp.s32.f64 s4, d0",
    "vcvtm.u32.f64 s4, d0",
    "vcvt.s32.f32 s0, s0, #16",
    "vcvt.u32.f32 s0, s0, #1",
    "vcvt.s16.f32 s0, s0, #8",
    "vcvt.u16.f32 s0, s0, #16",
    "vcvt.f32.s32 s0, s0, #3",
    "vcvt.f32.u32 s0, s0, #32",
    "vcvt.f32.s16 s0, s0, #1",
    "vcvt.f32.u16 s0, s0, #16",
    "vcvt.s32.f64 d0, d0, #20",
    "vcvt.u16.f64 d0, d0, #2",
    "vcvt.f64.u32 d0, d0, #32",
    "vcvt.f64.s16 d0, d0, #4",
    "vrintr.f32 s4, s0",
    "vrintx.f32 s4, s0",
    "vrintz.f32 s4, s0",
    "vrinta.f32 s4, s0",
    "vrintn.f32 s4, s0",
    "vrintp.f32 s4, s0",
    "vrintm.f32 s4, s0",
    "vrintr.f64 d2, d0",
    "vrintx.f64 d2, d0",
    "vrintz.f64 d2, d0",
    "vrinta.f64 d2, d0",
    "vrintn.f64 d2, d0",
    "vrintp.f64 d2, d0",
    "vrintm.f64 d2, d0",
    // transfers
    "vmov s4, r2",
    "vmov r2, s0",
    "vmov r2, r3, d0",
    "vmov d2, r2, r3",
    "vmov s4, s5, r2, r3",
    "vmov r2, r3, s14, s15",
    "vmov.32 r2, d0[1]",
    "vmov.32 d1[0], r3",
    // memory
    "vldr s4, [r0, #4]",
    "vldr d2, [r0, #8]",
    "vldr s5, [r0, #-0]",
    "vstr s0, [r1, #76]",
    "vstr d1, [r1, #76]",
    "add r2, r0, #16\n vldmdb r2!, {s8-s9}",
    "add r2, r1, #76\n vstmia r2!, {s3-s4}",
    "vldmia r0, {d4-d5}",
    "vpush {d0}\n vpush {s4}\n vpop {s0-s2}",
];

fn have(tool: &str, arg: &str) -> bool {
    Command::new(tool).arg(arg).output().is_ok_and(|o| o.status.success())
}

fn tmpdir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("vfp_qemu");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A word biased towards the values floating-point instructions treat specially, as a
    /// single-precision value or as either half of a double.
    fn word(&mut self, k: usize) -> u32 {
        let r = self.next();
        let sign = (r >> 40) as u32 & 0x8000_0000;
        let v = match r % 23 {
            0 => 0,
            1 => 0x7f80_0000,                            // infinity
            2 => 0x7fc0_0000 | (r >> 20) as u32 & 0xff,  // quiet NaN
            3 => 0x7f80_0001 | (r >> 20) as u32 & 0xfff, // signalling NaN
            4 => (r >> 20) as u32 & 0x7f_ffff,           // subnormal
            5 => 0x3f80_0000,                            // 1.0
            6 => 0x3fc0_0000,                            // 1.5 (ties)
            7 => 0x4020_0000,                            // 2.5
            8 => 0x4f00_0000 + ((r >> 20) as u32 & 3),   // near 2^31
            9 => 0x4f80_0000,                            // 2^32
            10 => (1.0e-3f32 * ((r >> 16) % 4000) as f32).to_bits(),
            11 => ((((r >> 16) % 200) as f32) / 4.0).to_bits(),
            12 => (r >> 16) as u32 % 70000, // small integers (for int-to-float)
            13 => 0x7ff8_0000,              // high word of a quiet NaN double
            14 => 0x3ff8_0000,              // high word of 1.5
            15 => 0x4004_0000,              // high word of 2.5
            16 => 0x41e0_0000,              // high word of 2^31
            17 => 0x7ff0_0000,              // high word of infinity
            18 => 0x0008_0000,              // high word of a subnormal
            19 => 0x3fe0_0000,              // high word of 0.5
            _ => (r >> 16) as u32 & 0x7fff_ffff,
        };
        // Low words of doubles are mostly zero, so that the special high words mean something.
        if k.is_multiple_of(2) && k < 16 && r.is_multiple_of(3) {
            0
        } else {
            v | sign
        }
    }

    fn vector(&mut self) -> [u32; IN_WORDS] {
        let mut v = [0u32; IN_WORDS];
        for (k, w) in v.iter_mut().enumerate().take(16) {
            *w = self.word(k);
        }
        // r2 and r3: compared first, so equal, ordered both ways, and overflowing.
        let pairs = [
            (0, 0),
            (1, 2),
            (2, 1),
            (0x8000_0000, 1),
            (0x7fff_ffff, 0xffff_ffff),
            (5, 5),
        ];
        let (a, b) = pairs[(self.next() % pairs.len() as u64) as usize];
        v[16] = a ^ (self.next() as u32 & 0xf0);
        v[17] = b;
        v
    }
}

fn case_asm(k: usize, body: &str) -> String {
    format!(
        ".global case{k}\n.type case{k}, %function\n.thumb_func\ncase{k}:\n\
         ldr r2, [r0, #64]\n ldr r3, [r0, #68]\n cmp r2, r3\n vldmia r0, {{s0-s15}}\n\
         {body}\n\
         vstmia r1, {{s0-s15}}\n mov.w r12, #0\n\
         it mi\n orrmi r12, r12, #8\n it eq\n orreq r12, r12, #4\n\
         it cs\n orrcs r12, r12, #2\n it vs\n orrvs r12, r12, #1\n\
         str r12, [r1, #64]\n str r2, [r1, #68]\n str r3, [r1, #72]\n bx lr\n"
    )
}

const FIRMWARE: &str = r#"
typedef unsigned int u32;
void reset(void);
static void sh(int op, const void *arg) {
    register int r0 __asm__("r0") = op;
    register const void *r1 __asm__("r1") = arg;
    __asm__ volatile("bkpt 0xab" : "+r"(r0) : "r"(r1) : "memory");
}
static void quit(void) {
    static const u32 args[2] = {0x20026, 0};
    sh(0x18, args);
    for (;;) {
    }
}
static void fault(void) {
    sh(4, "FAULT\n");
    quit();
}
__attribute__((section(".vectors"), used)) const void *const vectors[16] = {
    (void *)0x20008000, reset, fault, fault, fault, fault, fault, 0, 0, 0, 0, fault, fault, 0, fault, fault};
typedef void case_fn(const u32 *in, u32 *out);
#include "cases.h"
static char line[16 + 9 * OUT_WORDS + 2];
void reset(void) {
    *(volatile u32 *)0xE000ED88 |= 0xFu << 20;
    __asm__ volatile("dsb\n isb");
    u32 *in = (u32 *)IN_ADDR, *out = (u32 *)OUT_ADDR;
    for (int c = 0; c < NCASES; c++) {
        for (int v = 0; v < NVECTORS; v++) {
            for (int i = 0; i < IN_WORDS; i++)
                in[i] = inputs[v][i];
            for (int i = 0; i < OUT_WORDS; i++)
                out[i] = 0;
            cases[c](in, out);
            char *p = line;
            for (int i = 0; i < OUT_WORDS; i++) {
                for (int k = 0; k < 8; k++)
                    *p++ = "0123456789abcdef"[(out[i] >> (28 - 4 * k)) & 15];
                *p++ = ' ';
            }
            *p++ = '\n';
            *p = 0;
            sh(4, line);
        }
    }
    quit();
}
"#;

const LINKER: &str = "SECTIONS {\n . = 0;\n .vectors : { KEEP(*(.vectors)) }\n .text : { *(.text*) *(.rodata*) }\n . = 0x20000000;\n .data : { *(.data*) *(.bss*) *(COMMON) }\n}\n";

fn build(dir: &Path, inputs: &[[u32; IN_WORDS]]) -> PathBuf {
    let mut asm = String::from(".syntax unified\n.thumb\n.text\n");
    for (k, body) in CASES.iter().enumerate() {
        asm.push_str(&case_asm(k, body));
    }
    std::fs::write(dir.join("cases.s"), asm).unwrap();
    let mut h = format!(
        "#define NCASES {}\n#define NVECTORS {}\n#define IN_WORDS {IN_WORDS}\n#define OUT_WORDS {OUT_WORDS}\n#define IN_ADDR {IN_ADDR:#x}\n#define OUT_ADDR {OUT_ADDR:#x}\n",
        CASES.len(),
        inputs.len()
    );
    for k in 0..CASES.len() {
        h.push_str(&format!("case_fn case{k};\n"));
    }
    h.push_str("static case_fn *const cases[] = {");
    for k in 0..CASES.len() {
        h.push_str(&format!("case{k},"));
    }
    h.push_str("};\nstatic const u32 inputs[][IN_WORDS] = {\n");
    for v in inputs {
        let words: Vec<String> = v.iter().map(|w| format!("{w:#x}")).collect();
        h.push_str(&format!("{{{}}},\n", words.join(",")));
    }
    h.push_str("};\n");
    std::fs::write(dir.join("cases.h"), h).unwrap();
    std::fs::write(dir.join("fw.c"), FIRMWARE).unwrap();
    std::fs::write(dir.join("fw.ld"), LINKER).unwrap();
    let elf = dir.join("fw.elf");
    let out = Command::new(GCC)
        .args([
            "-mthumb",
            "-mcpu=cortex-m7",
            "-mfpu=fpv5-d16",
            "-mfloat-abi=hard",
            "-O1",
            "-nostdlib",
            "-ffreestanding",
            "-Wl,-e,reset",
            "-T",
        ])
        .arg(dir.join("fw.ld"))
        .arg("-I")
        .arg(dir)
        .arg(dir.join("fw.c"))
        .arg(dir.join("cases.s"))
        .arg("-o")
        .arg(&elf)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    elf
}

fn run_qemu(elf: &Path) -> Vec<Vec<u32>> {
    let out = Command::new(QEMU)
        .args([
            "-M",
            "mps2-an500",
            "-nographic",
            "-semihosting-config",
            "enable=on,target=native",
            "-kernel",
        ])
        .arg(elf)
        .output()
        .unwrap();
    // Semihosting writes to stderr when stdout is not a terminal.
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!text.contains("FAULT"), "the firmware faulted:\n{text}");
    text.lines()
        .filter(|l| l.split_whitespace().count() == OUT_WORDS)
        .map(|l| {
            l.split_whitespace()
                .map(|w| u32::from_str_radix(w, 16).unwrap())
                .collect()
        })
        .collect()
}

/// Run `case<k>` on one input vector: constant inputs, or symbols pinned by the path condition.
fn run_symbolic(image: &Image, entry: u32, input: &[u32; IN_WORDS], pinned: bool) -> Result<Vec<u32>, String> {
    let mut ctx = Ctx::new(Limits::default());
    let mut env = Env::default();
    let mut regs = [0 as T; 16];
    for (i, r) in regs.iter_mut().enumerate() {
        *r = ctx.tm.konst(32, 0);
        if i == 0 {
            *r = ctx.tm.konst(32, IN_ADDR as u64);
        } else if i == 1 {
            *r = ctx.tm.konst(32, OUT_ADDR as u64);
        } else if i == 13 {
            *r = ctx.tm.konst(32, SP as u64);
        }
    }
    let lr0 = ctx.named_sym("LR0", 32);
    regs[14] = lr0;
    let mut m = Machine::new(&mut ctx, entry, regs);
    m.set_profile(image);
    for (i, &w) in input.iter().enumerate() {
        let k = ctx.tm.konst(32, w as u64);
        let v = if pinned {
            let s = ctx.named_sym(&format!("in{i}"), 32);
            let Node::Sym(id) = *ctx.tm.node(s) else { unreachable!() };
            env.syms.insert(id, w as u64);
            let e = ctx.tm.eq(s, k);
            ctx.pc.push(e);
            s
        } else {
            k
        };
        let a = ctx.tm.konst(32, (IN_ADDR + 4 * i as u32) as u64);
        ctx.mem_write(&mut m.mem, a, 4, v);
    }
    for i in 0..OUT_WORDS {
        let a = ctx.tm.konst(32, (OUT_ADDR + 4 * i as u32) as u64);
        let z = ctx.tm.konst(32, 0);
        ctx.mem_write(&mut m.mem, a, 4, z);
    }
    match m.run(&mut ctx, image, lr0, &|_| Callee::Internal) {
        Ok(Exit::Return) => {}
        Ok(_) => return Err("did not return".into()),
        Err(e) => return Err(format!("{e:?}")),
    }
    if !ctx.decisions.is_empty() {
        return Err("forked".into());
    }
    let mut memo = HashMap::new();
    let mut out = Vec::new();
    for i in 0..OUT_WORDS {
        let a = ctx.tm.konst(32, (OUT_ADDR + 4 * i as u32) as u64);
        let mut init = |ctx: &mut Ctx, a: T, s: u8| ctx.tm.load(0, a, s);
        let t = ctx.mem_read(&m.mem, a, 4, &mut init);
        out.push(ctx.tm.eval(t, &env, &mut memo) as u32);
    }
    Ok(out)
}

/// Equal, or NaN on both sides as a single (word `i`) or as a double (words `i & !1`, `i | 1`).
fn same(got: &[u32], want: &[u32], i: usize) -> bool {
    if got[i] == want[i] {
        return true;
    }
    if i >= 16 {
        return false;
    }
    let nan32 = |w: u32| w & 0x7fff_ffff > 0x7f80_0000;
    let nan64 = |v: &[u32]| {
        let (lo, hi) = (v[i & !1] as u64, v[i | 1] as u64);
        (hi << 32 | lo) & 0x7fff_ffff_ffff_ffff > 0x7ff0_0000_0000_0000
    };
    (nan32(got[i]) && nan32(want[i])) || (nan64(got) && nan64(want))
}

#[test]
fn vfp_semantics_match_qemu() {
    if !have(GCC, "--version") || !have(QEMU, "--version") {
        eprintln!("skipping: {GCC} or {QEMU} is not installed");
        return;
    }
    let dir = tmpdir();
    let mut rng = Rng(0x0123_4567_89ab_cdef);
    let inputs: Vec<[u32; IN_WORDS]> = (0..VECTORS).map(|_| rng.vector()).collect();
    let elf = build(&dir, &inputs);
    let results = run_qemu(&elf);
    assert_eq!(results.len(), CASES.len() * VECTORS, "QEMU printed too little");
    let image = Image::from_elf(&minilib::read(&elf)).unwrap();
    let mut failures = Vec::new();
    for (k, body) in CASES.iter().enumerate() {
        let entry = image
            .symbols
            .iter()
            .find(|s| s.name == format!("case{k}"))
            .map(|s| s.addr)
            .expect("case symbol");
        for (v, input) in inputs.iter().enumerate() {
            let want = &results[k * VECTORS + v];
            for pinned in [false, true] {
                let mode = if pinned { "symbolic" } else { "constant" };
                match run_symbolic(&image, entry, input, pinned) {
                    Ok(got) => {
                        if let Some(i) = (0..OUT_WORDS).find(|&i| !same(&got, want, i)) {
                            failures.push(format!(
                                "`{}` ({mode}) word {i}: cverif {:#010x}, QEMU {:#010x}\n    in:  {input:08x?}\n    cverif: {got:08x?}\n    qemu:   {want:08x?}",
                                body.replace('\n', ";"),
                                got[i],
                                want[i]
                            ));
                        }
                    }
                    Err(e) => failures.push(format!("`{}` ({mode}): {e}", body.replace('\n', ";"))),
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} differences:\n{}",
        failures.len(),
        failures.iter().take(20).cloned().collect::<Vec<_>>().join("\n")
    );
}
