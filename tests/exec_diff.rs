//! Differential test of the symbolic Thumb executor against an independent concrete
//! interpreter (`tests/support/armsim.rs`).
//!
//! Each case is one instruction (or a short IT block) placed in a code segment, run from a
//! random register / flag / memory state by both engines.  The terms the symbolic executor
//! produces are evaluated on that state and must agree with the interpreter on every register,
//! every flag (made observable by a trailing sequence of conditional moves), every memory
//! write and the path of executed instructions.

#![allow(clippy::needless_range_loop)]

#[path = "support/armsim.rs"]
mod armsim;

use armsim::{Bus, Cpu, SparseMem};
use cverif::image::{Image, Segment};
use cverif::sym::{Ctx, Limits, Mem, Stop, UNINIT_EPOCH};
use cverif::term::{Env, Node, T};
use cverif::thumb::arch;
use cverif::thumb::exec::{Callee, Exit, Machine};
use std::collections::{BTreeMap, HashMap};

const CODE: u32 = 0x0001_0000;
const CODE_LEN: usize = 0x800;
const AT: u32 = CODE + 0x400;
const RET: u32 = 0xf000_0001;
const SP: u32 = 0x2000_8000;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// A register value biased towards the cases instruction semantics distinguish.
    fn value(&mut self) -> u32 {
        match self.below(12) {
            0 => 0,
            1 => 1,
            2 => 0xffff_ffff,
            3 => 0x8000_0000,
            4 => 0x7fff_ffff,
            5 => self.below(40) as u32,
            6 => (self.below(64) as u32).wrapping_neg(),
            7 => 1 << self.below(32),
            8 => 0x2000_0000 + (self.below(0x1000) as u32) * 4,
            9 => self.next() as u32 & 0xffff,
            _ => self.next() as u32,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// Registers are constants.
    Concrete,
    /// Registers are symbols pinned by the path condition.
    Pinned,
    /// Like `Pinned`, with the stack pointer a private base as during verification.
    PrivateStack,
}

#[derive(Clone)]
struct State {
    r: [u32; 15],
    flags: [bool; 4], // n z c v
    /// The GE flags (DSP).
    ge: u8,
    seed: u64,
}

fn random_state(rng: &mut Rng) -> State {
    let mut r = [0u32; 15];
    for x in r.iter_mut() {
        *x = rng.value();
    }
    r[13] = SP;
    r[14] = RET;
    let f = rng.next();
    State {
        r,
        flags: [f & 1 != 0, f & 2 != 0, f & 4 != 0, f & 8 != 0],
        ge: (f >> 4) as u8 & 15,
        seed: rng.next(),
    }
}

fn image_for(code: &[u8]) -> Image {
    // Everything around the code under test returns to the caller.
    let mut data = Vec::with_capacity(CODE_LEN);
    while data.len() < CODE_LEN {
        data.extend_from_slice(&0x4770u16.to_le_bytes());
    }
    let o = (AT - CODE) as usize;
    data[o..o + code.len()].copy_from_slice(code);
    {
        let mut built = Image::default();
        built.segments = vec![{
            let mut seg = Segment::new(".text", CODE, data);
            seg.exec = true;
            seg
        }];
        built
    }
}

#[derive(Debug, PartialEq, Eq, Clone)]
enum End {
    Return,
    /// Control left the code segment (a call or jump to somewhere else).
    Left,
    Trap,
    /// Stopped before a system instruction (BKPT, SVC, CPS, WFI, MRS, ...), which both
    /// engines report by name.
    Event(String),
}

#[derive(Debug)]
struct Outcome {
    end: End,
    r: [u32; 15],
    trace: Vec<u32>,
    mem: BTreeMap<u32, u8>,
}

/// Reference run.  `Err` means the reference does not model the case.
fn run_reference(image: &Image, st: &State, mode: Mode) -> Result<(Outcome, HashMap<u32, u8>), String> {
    let mut mem = SparseMem::new(st.seed);
    mem.image.push((CODE, image.segments[0].data.clone()));
    let mut cpu = Cpu::new();
    cpu.r[..15].copy_from_slice(&st.r);
    (cpu.n, cpu.z, cpu.c, cpu.v) = (st.flags[0], st.flags[1], st.flags[2], st.flags[3]);
    cpu.ge = st.ge;
    cpu.pc = AT;
    let mut trace = Vec::new();
    let end = loop {
        if cpu.pc == RET & !1 {
            break End::Return;
        }
        if cpu.pc < CODE || cpu.pc >= CODE + CODE_LEN as u32 {
            break End::Left;
        }
        if trace.len() > 64 {
            return Err("loop".into());
        }
        trace.push(cpu.pc);
        match cpu.step(&mut mem) {
            Ok(()) => {}
            Err(armsim::Stop::Udf) => break End::Trap,
            Err(armsim::Stop::Event(name)) => break End::Event(name),
            // The executor decides alignment only for constant addresses.
            Err(armsim::Stop::Unaligned(_)) if mode == Mode::Concrete => break End::Trap,
            Err(armsim::Stop::Unaligned(_)) => return Err("alignment fault".into()),
            Err(e) => return Err(format!("{e:?}")),
        }
    };
    // Self-modifying code is outside what either engine models.
    if mem.written.keys().any(|a| (CODE..CODE + CODE_LEN as u32).contains(a)) {
        return Err("writes code".into());
    }
    let mut r = [0u32; 15];
    r.copy_from_slice(&cpu.r[..15]);
    Ok((
        Outcome {
            end,
            r,
            trace,
            mem: mem.written.into_iter().collect(),
        },
        mem.initial_reads,
    ))
}

fn sym_id(ctx: &Ctx, t: T) -> u32 {
    match ctx.tm.node(t) {
        Node::Sym(id) => *id,
        n => panic!("not a symbol: {n:?}"),
    }
}

/// Symbolic run evaluated on the state.  `Err` means the executor declined the case.
fn run_symbolic(image: &Image, st: &State, mode: Mode, reads: &HashMap<u32, u8>) -> Result<Outcome, String> {
    let mut ctx = Ctx::new(Limits::default());
    let mut env = Env::default();
    for (&a, &b) in reads {
        env.mem.insert((0, a as u64), b);
        env.mem.insert((UNINIT_EPOCH, a as u64), b);
    }
    let mut regs = [0 as T; 16];
    #[allow(clippy::needless_range_loop)]
    for i in 0..15 {
        let k = ctx.tm.konst(32, st.r[i] as u64);
        regs[i] = match mode {
            Mode::Concrete => k,
            _ if i == 14 => k,
            Mode::PrivateStack if i == 13 => {
                let s = ctx.private_base("SP0");
                env.syms.insert(sym_id(&ctx, s), st.r[i] as u64);
                let low = ctx.tm.extract(s, 0, 3);
                let zero = ctx.tm.konst(3, 0);
                let aligned = ctx.tm.eq(low, zero);
                ctx.pc.push(aligned);
                s
            }
            _ => {
                let s = ctx.named_sym(&format!("r{i}"), 32);
                env.syms.insert(sym_id(&ctx, s), st.r[i] as u64);
                let e = ctx.tm.eq(s, k);
                ctx.pc.push(e);
                s
            }
        };
    }
    regs[15] = ctx.tm.konst(32, 0);
    // The initial contents of every byte the reference read are facts of the path.
    for (&a, &b) in reads {
        let k = ctx.tm.konst(8, b as u64);
        let addr = ctx.tm.konst(32, a as u64);
        let l = ctx.tm.load(0, addr, 1);
        let e = ctx.tm.eq(l, k);
        ctx.pc.push(e);
        if mode == Mode::PrivateStack && a.wrapping_sub(SP).wrapping_add(0x1000) < 0x2000 {
            let addr = ctx.tm.add_const(regs[13], a.wrapping_sub(SP) as i32 as i64 as u64);
            let l = ctx.tm.load(UNINIT_EPOCH, addr, 1);
            let e = ctx.tm.eq(l, k);
            ctx.pc.push(e);
        }
    }
    let lr0 = regs[14];
    let mut m = Machine::new(&mut ctx, AT, regs);
    for (name, v) in ["flag.n", "flag.z", "flag.c", "flag.v"].iter().zip(st.flags) {
        let s = ctx.named_sym(name, 1);
        env.syms.insert(sym_id(&ctx, s), v as u64);
        let k = ctx.tm.konst(1, v as u64);
        let e = ctx.tm.eq(s, k);
        ctx.pc.push(e);
    }
    {
        let s = ctx.named_sym("flag.ge", 4);
        env.syms.insert(sym_id(&ctx, s), st.ge as u64);
        let k = ctx.tm.konst(4, st.ge as u64);
        let e = ctx.tm.eq(s, k);
        ctx.pc.push(e);
    }
    let classify = |addr: u32| {
        if (CODE..CODE + CODE_LEN as u32).contains(&addr) {
            Callee::Internal
        } else {
            Callee::External("elsewhere".into())
        }
    };
    let end = match m.run(&mut ctx, image, lr0, &classify) {
        Ok(Exit::Return) => End::Return,
        // A system instruction is an event (see thumb::sys), which the reference does not model.
        Ok(Exit::Call { name }) if name.starts_with("asm:") => return Err("system instruction".into()),
        Ok(Exit::Call { .. }) => End::Left,
        Ok(Exit::Trap) => End::Trap,
        Ok(Exit::Asm { name, .. }) => End::Event(name),
        Ok(Exit::Cut(_)) => return Err("loop cut point".into()),
        // A branch to itself: the reference would run until its step budget is gone.
        Ok(Exit::Hang) => return Err("endless loop".into()),
        Ok(_) => return Err("unmodelled exit".into()),
        Err(Stop::Unsupported(s)) => {
            let s = s.split(" at ").next().unwrap_or("");
            return Err(format!("unsupported: {}", s.split(" 0x").next().unwrap_or("")));
        }
        Err(e) => return Err(format!("{e:?}")),
    };
    if !ctx.decisions.is_empty() {
        // The state did not determine a branch: the comparison would follow an arbitrary path.
        return Err("forked".into());
    }
    let mut memo = HashMap::new();
    let mut r = [0u32; 15];
    #[allow(clippy::needless_range_loop)]
    for i in 0..15 {
        r[i] = ctx.tm.eval(m.regs[i], &env, &mut memo) as u32;
    }
    let mut mem = BTreeMap::new();
    let Mem { world, private, .. } = &m.mem;
    for log in std::iter::once(world).chain(private.values()) {
        for w in log {
            let a = ctx.tm.eval(w.addr, &env, &mut memo) as u32;
            let v = ctx.tm.eval(w.val, &env, &mut memo);
            for i in 0..w.size as u32 {
                mem.insert(a.wrapping_add(i), (v >> (8 * i)) as u8);
            }
        }
    }
    Ok(Outcome {
        end,
        r,
        trace: m.covered.iter().map(|c| c.0).collect(),
        mem,
    })
}

/// `ite <c>; mov<c> rX, #1; mov<!c> rX, #0` for Z, C, N, V into r8..r11.
fn flag_probe() -> Vec<u8> {
    let mut v = Vec::new();
    for (i, cond) in [0u16, 2, 4, 6].into_iter().enumerate() {
        let rd = 8 + i as u16;
        for hw in [0xbf0c | cond << 4, 0xf04f, rd << 8 | 1, 0xf04f, rd << 8] {
            v.extend_from_slice(&hw.to_le_bytes());
        }
    }
    v
}

#[derive(Default)]
struct Stats {
    cases: usize,
    compared: usize,
    declined: BTreeMap<String, usize>,
    gaps: BTreeMap<String, usize>,
    failures: Vec<String>,
}

fn disasm_hint(code: &[u8]) -> String {
    code.chunks(2)
        .map(|c| format!("{:04x}", u16::from_le_bytes([c[0], c[1]])))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Compare both engines on `code` (the instruction(s) under test, followed by whatever the
/// caller appended) from `st`.
fn compare(code: &[u8], st: &State, mode: Mode, stats: &mut Stats) {
    stats.cases += 1;
    // The reference models ARMv7-M; an encoding only ARMv8-M defines (load-acquire /
    // store-release, the stack limit registers) is refused by the profile check of a run for
    // an older core (see `thumb::arch`), not by the executor, so it is not compared here.
    // So is BXNS / BLXNS (16-bit, the security extension), whose encodings are BX / BLX with
    // should-be-zero bits set to ARMv7-M: the reference calls them unpredictable, and the
    // executor refuses them on a core older than ARMv8-M (`older_bx` in `thumb::exec`, tested
    // by `blxns_is_unpredictable_before_armv8m`).
    let hw1 = u16::from_le_bytes([code[0], code[1]]) as u32;
    let hw2 = is_wide(hw1 as u16).then(|| u16::from_le_bytes([code[2], code[3]]) as u32);
    if arch::need(hw1, hw2) == arch::Need::V8M {
        *stats.declined.entry("ARMv8-M only".into()).or_default() += 1;
        return;
    }
    // The reference has no floating-point unit: it stops at every coprocessor encoding.  The
    // floating-point extension's space (coprocessors 10 and 11, ARMv7-M ARM A5.3.18 and A6)
    // is compared elsewhere: the decoder against objdump and against the architecture's
    // encoding tables (`tests/thumb_decode.rs`), the executor against QEMU's Cortex-M7
    // (`tests/vfp_qemu.rs`), and a run for a core without the unit traps on it by the profile
    // check, as for the ARMv8-M encodings above.  (A bit flip of a compiled `tst.w` gives
    // `ee10 0b01`, `vnmls.f64 d0, d0, d1`: an FPv5-DP instruction, not an unsupported one.)
    if arch::need(hw1, hw2) == arch::Need::Fp {
        *stats.declined.entry("floating-point extension".into()).or_default() += 1;
        return;
    }
    let image = image_for(code);
    let (want, reads) = match run_reference(&image, st, mode) {
        Ok(x) => x,
        Err(why) => {
            // Which encodings does the executor accept that the reference does not model?
            // An encoding the architecture leaves unpredictable, or one the reference does not
            // know, must be refused: a core may do anything on it.
            let strict = why.starts_with("Un");
            if (strict || std::env::var_os("CVERIF_DIFF_GAPS").is_some())
                && run_symbolic(&image, st, mode, &HashMap::new()).is_ok()
            {
                let hw1 = u16::from_le_bytes([code[0], code[1]]);
                let class = if is_wide(hw1) {
                    format!("{:03x}x", hw1 >> 4)
                } else {
                    format!("{:02x}xx", hw1 >> 8)
                };
                let kind = why.split('(').next().unwrap_or("").to_string();
                let class = if kind.starts_with("Un") {
                    disasm_hint(&code[..if is_wide(hw1) { 4 } else { 2 }])
                } else {
                    class
                };
                if strict {
                    stats.failures.push(format!("executor accepts {kind} encoding {class}"));
                }
                *stats.gaps.entry(format!("{kind} {class}")).or_default() += 1;
            }
            return;
        }
    };
    let got = match run_symbolic(&image, st, mode, &reads) {
        Ok(x) => x,
        Err(why) => {
            *stats.declined.entry(why).or_default() += 1;
            return;
        }
    };
    stats.compared += 1;
    let mut diff = Vec::new();
    if want.end != got.end {
        diff.push(format!("end: reference {:?}, executor {:?}", want.end, got.end));
    }
    if want.trace != got.trace {
        diff.push(format!("path: reference {:x?}, executor {:x?}", want.trace, got.trace));
    }
    for i in 0..15 {
        // After control leaves through a call the callee-clobbered state is not compared.
        if want.r[i] != got.r[i] {
            diff.push(format!("r{i}: reference {:#x}, executor {:#x}", want.r[i], got.r[i]));
        }
    }
    if want.mem != got.mem {
        let keys: std::collections::BTreeSet<u32> = want.mem.keys().chain(got.mem.keys()).copied().collect();
        for a in keys.into_iter().filter(|a| want.mem.get(a) != got.mem.get(a)).take(4) {
            diff.push(format!(
                "mem[{a:#x}]: reference {:x?}, executor {:x?}",
                want.mem.get(&a),
                got.mem.get(&a)
            ));
        }
    }
    if !diff.is_empty() && stats.failures.len() < 40 {
        stats.failures.push(format!(
            "{} ({mode:?})\n    regs {:x?} nzcv {:?} seed {:#x}\n    {}",
            disasm_hint(code),
            st.r,
            st.flags,
            st.seed,
            diff.join("\n    ")
        ));
    }
}

/// One instruction: once alone and once followed by the flag probe.
fn check_insn(insn: &[u8], rng: &mut Rng, states: usize, modes: &[Mode], stats: &mut Stats) {
    let mut probed = insn.to_vec();
    probed.extend(flag_probe());
    for k in 0..states {
        let st = random_state(rng);
        let mode = modes[k % modes.len()];
        compare(insn, &st, mode, stats);
        compare(&probed, &st, mode, stats);
    }
}

fn is_wide(hw1: u16) -> bool {
    hw1 >> 11 >= 0b11101
}

fn report(name: &str, stats: &Stats) {
    eprintln!(
        "{name}: {} cases, {} compared, {} failures",
        stats.cases,
        stats.compared,
        stats.failures.len()
    );
    let mut declined: Vec<_> = stats.declined.iter().collect();
    declined.sort_by_key(|d| std::cmp::Reverse(*d.1));
    for (why, n) in declined.iter().take(12) {
        eprintln!("  declined {n:6}  {}", &why[..why.len().min(110)]);
    }
    if !stats.gaps.is_empty() {
        eprintln!(
            "  accepted by the executor but not modelled by the reference: {:?}",
            stats.gaps
        );
    }
    assert!(
        stats.failures.is_empty(),
        "{name}: executor disagrees with the reference:\n  {}",
        stats.failures.join("\n  ")
    );
    assert!(
        stats.compared * 6 > stats.cases,
        "{name}: too few cases were comparable"
    );
}

fn scale() -> usize {
    std::env::var("CVERIF_FUZZ_ITERS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
}

const MODES: &[Mode] = &[Mode::Concrete, Mode::Concrete, Mode::Pinned, Mode::PrivateStack];

/// Every 16-bit encoding.
#[test]
fn all_16bit_encodings() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let mut stats = Stats::default();
    for hw in 0..0xe800u32 {
        // IT is covered by `it_blocks`: the flag probe would land inside the block.
        if hw & 0xff00 == 0xbf00 && hw & 0xf != 0 {
            continue;
        }
        check_insn(&(hw as u16).to_le_bytes(), &mut rng, scale(), MODES, &mut stats);
    }
    report("16-bit", &stats);
}

/// Random 32-bit encodings, biased towards the integer instruction space.
/// BLXNS (`0x478c` r1, `0x47cc` r9, `0x47f4` lr), by the core: before ARMv8-M each is a BLX
/// with should-be-zero bits set, which the architecture leaves UNPREDICTABLE, and which
/// the executor refuses (it neither calls nor traps); on ARMv8-M BLXNS is a call.
#[test]
fn blxns_is_unpredictable_before_armv8m() {
    let run = |hw: u16, cpu: &str| {
        let image = image_for(&hw.to_le_bytes());
        let mut ctx = Ctx::new(Limits::default());
        let mut regs = [0 as T; 16];
        for (i, r) in regs.iter_mut().enumerate() {
            *r = ctx.tm.konst(32, if i == 1 { 0x2000_0001 } else { 0x100 + i as u64 });
        }
        let lr0 = ctx.tm.konst(32, RET as u64);
        regs[14] = lr0;
        let mut m = Machine::new(&mut ctx, AT, regs);
        m.profile = arch::Profile::from_cpu(cpu).unwrap();
        m.run(&mut ctx, &image, lr0, &|_| Callee::External("elsewhere".into()))
    };
    for cpu in ["cortex-m0", "cortex-m3", "cortex-m4"] {
        for hw in [0x478cu16, 0x47cc, 0x47f4] {
            match run(hw, cpu) {
                Err(Stop::Unsupported(why)) => assert!(why.contains("unpredictable"), "{hw:04x} on {cpu}: {why}"),
                Err(e) => panic!("{hw:04x} on {cpu}: {e:?}, want unpredictable"),
                Ok(_) => panic!("{hw:04x} on {cpu} is run, want unpredictable"),
            }
        }
    }
    match run(0x478c, "cortex-m33") {
        Ok(Exit::Call { .. }) => {}
        Err(e) => panic!("blxns r1 on cortex-m33: {e:?}, want a call"),
        Ok(_) => panic!("blxns r1 on cortex-m33: not a call"),
    }
}

/// Floating-point data processing (here `vnmls.f64 d0, d0, d1`, `ee10 0b01`, and
/// `vnmls.f32 s0, s0, s2`, `ee10 0a01`), by the core: run on a unit that has the precision,
/// a trap (UsageFault) on one without it or on a core without a unit, and not followed at all
/// when whether the core has a unit is not known.
#[test]
fn fp_data_processing_by_the_core() {
    let run = |code: [u16; 2], profile: arch::Profile| {
        let bytes: Vec<u8> = code.iter().flat_map(|h| h.to_le_bytes()).collect();
        let image = image_for(&bytes);
        let mut ctx = Ctx::new(Limits::default());
        let mut regs = [0 as T; 16];
        for (i, r) in regs.iter_mut().enumerate() {
            *r = ctx.tm.konst(32, 0x100 + i as u64);
        }
        let lr0 = ctx.tm.konst(32, RET as u64);
        regs[14] = lr0;
        let mut m = Machine::new(&mut ctx, AT, regs);
        m.profile = profile;
        m.run(&mut ctx, &image, lr0, &|_| Callee::External("elsewhere".into()))
    };
    let cpu = |c: &str, fpu: Option<&str>| {
        let p = arch::Profile::from_cpu(c).unwrap();
        fpu.map_or(p, |f| p.with_fpu(f).unwrap())
    };
    let double = [0xee10, 0x0b01];
    let single = [0xee10, 0x0a01];
    for (code, profile, want) in [
        (double, cpu("cortex-m7", Some("fpv5-d16")), "return"),
        (single, cpu("cortex-m7", Some("fpv5-d16")), "return"),
        (single, cpu("cortex-m4", Some("fpv4-sp-d16")), "return"),
        (double, cpu("cortex-m4", Some("fpv4-sp-d16")), "trap"),
        (double, cpu("cortex-m33", Some("fpv5-sp-d16")), "trap"),
        (double, cpu("cortex-m3", None), "trap"),
        (single, cpu("cortex-m3", None), "trap"),
        (double, cpu("cortex-m4", Some("none")), "trap"),
        (double, cpu("cortex-m7", None), "unsupported"),
        (single, cpu("cortex-m33", None), "unsupported"),
    ] {
        let what = format!("{:04x} {:04x} on {profile}", code[0], code[1]);
        let got = match run(code, profile) {
            Ok(Exit::Return) => "return",
            Ok(Exit::Trap) => "trap",
            Err(Stop::Unsupported(_)) => "unsupported",
            Ok(_) => panic!("{what}: another exit"),
            Err(e) => panic!("{what}: {e:?}"),
        };
        assert_eq!(got, want, "{what}");
    }
}

#[test]
fn random_32bit_encodings() {
    let mut rng = Rng(0x0fed_cba9_8765_4321);
    let mut stats = Stats::default();
    for _ in 0..60_000 * scale() {
        let x = rng.next();
        let mut hw1 = 0xe800 | (x as u16 & 0x1fff);
        if hw1 & 0x0400 != 0 && hw1 >> 11 == 0b11101 || hw1 >> 10 == 0b111111 {
            // coprocessor space: fold back into the integer encodings
            hw1 &= !0x0400;
        }
        let hw2 = (x >> 16) as u16;
        let mut code = hw1.to_le_bytes().to_vec();
        code.extend(hw2.to_le_bytes());
        check_insn(&code, &mut rng, 1, MODES, &mut stats);
    }
    report("32-bit", &stats);
}

#[test]
fn signed_saturating_dsp_arithmetic() {
    let mut rng = Rng(0x5e1e_c7ed_c001_beef);
    let mut stats = Stats::default();
    for op in [0x80u8, 0x90, 0xa0, 0xb0] {
        for rd in 0..3 {
            // QADD, QDADD, QSUB, QDSUB rd, r0, r1. Include overlap
            // with both inputs and force all three evaluation modes.
            let bytes = [0x81, 0xfa, op, 0xf0 | rd];
            check_insn(&bytes, &mut rng, 63 * scale(), MODES, &mut stats);
        }
    }
    report("signed saturating DSP arithmetic", &stats);
}

/// The parallel additions and subtractions of the DSP extension and SEL: each alone, each
/// followed by a SEL that shows the GE flags it set, and SEL of the flags the state starts
/// with (newlib's `strlen` and `strcmp` for ARMv7E-M test bytes so).
#[test]
fn parallel_add_sub_and_sel() {
    let mut rng = Rng(0x5e1e_c7ed_0bad_cafe);
    let mut stats = Stats::default();
    let reg = |rng: &mut Rng| loop {
        let r = rng.below(15) as u16;
        if r != 13 {
            return r;
        }
    };
    for _ in 0..400 * scale() {
        let op1 = [0u16, 1, 2, 4, 5, 6][rng.below(6) as usize];
        let unsigned = rng.below(2) as u16;
        let (rd, rn, rm) = (reg(&mut rng), reg(&mut rng), reg(&mut rng));
        let par = [0xfa80 | op1 << 4 | rn, 0xf000 | rd << 8 | unsigned << 6 | rm];
        let (sd, sn, sm) = (reg(&mut rng), reg(&mut rng), reg(&mut rng));
        let sel = [0xfaa0 | sn, 0xf080 | sd << 8 | sm];
        let bytes = |hws: &[u16]| -> Vec<u8> { hws.iter().flat_map(|h| h.to_le_bytes()).collect() };
        // Saturating forms preserve the incoming GE flags. The SEL
        // following each one makes any unexpected flag update visible.
        let sat = [par[0], par[1] | 0x10];
        check_insn(&bytes(&sat), &mut rng, 2, MODES, &mut stats);
        check_insn(
            &bytes(&[sat[0], sat[1], sel[0], sel[1]]),
            &mut rng,
            2,
            MODES,
            &mut stats,
        );
        check_insn(&bytes(&par), &mut rng, 2, MODES, &mut stats);
        check_insn(&bytes(&sel), &mut rng, 2, MODES, &mut stats);
        check_insn(
            &bytes(&[par[0], par[1], sel[0], sel[1]]),
            &mut rng,
            2,
            MODES,
            &mut stats,
        );
    }
    report("parallel add/sub and SEL", &stats);
}

/// 32-bit encodings one or two bits away from instructions compilers actually emit.
#[test]
fn near_compiler_32bit_encodings() {
    // A spread of real instructions (hw1, hw2) from compiled corpora.
    const SEEDS: &[(u16, u16)] = &[
        (0xf04f, 0x30ff),
        (0xf100, 0x0c01),
        (0xf1a0, 0x0210),
        (0xf5b0, 0x7f80),
        (0xf000, 0x0301),
        (0xf080, 0x0003),
        (0xf64c, 0x41cd),
        (0xf6cc, 0x41cc),
        (0xf2c0, 0x0100),
        (0xf240, 0x0100),
        (0xeb00, 0x0081),
        (0xeba0, 0x0043),
        (0xea4f, 0x1030),
        (0xea80, 0x0001),
        (0xea40, 0x2001),
        (0xea20, 0x0001),
        (0xea6f, 0x0000),
        (0xeb10, 0x0001),
        (0xeb41, 0x0103),
        (0xeb61, 0x0103),
        (0xebc0, 0x00c0),
        (0xebb0, 0x0f01),
        (0xea10, 0x0f01),
        (0xea90, 0x0f01),
        (0xfa00, 0xf001),
        (0xfa20, 0xf001),
        (0xfa40, 0xf001),
        (0xfa60, 0xf001),
        (0xfa01, 0xf000),
        (0xfa0f, 0xf080),
        (0xfa1f, 0xf080),
        (0xfa4f, 0xf080),
        (0xfa5f, 0xf080),
        (0xfa90, 0xf080),
        (0xfa90, 0xf0a0),
        (0xfab0, 0xf080),
        (0xfb00, 0xf001),
        (0xfb00, 0x2001),
        (0xfb00, 0x2011),
        (0xfb90, 0xf0f1),
        (0xfbb0, 0xf0f1),
        (0xfba0, 0x1201),
        (0xfb80, 0x0101),
        (0xfbe0, 0x1201),
        (0xfbc0, 0x0101),
        (0xfb10, 0xf001),
        (0xfb10, 0x2011),
        (0xfb50, 0xf001),
        (0xf8d0, 0x0004),
        (0xf8c0, 0x1004),
        (0xf890, 0x0001),
        (0xf880, 0x1001),
        (0xf8b0, 0x0002),
        (0xf8a0, 0x1002),
        (0xf990, 0x0001),
        (0xf9b0, 0x0002),
        (0xf850, 0x0021),
        (0xf840, 0x1022),
        (0xf850, 0x1b04),
        (0xf840, 0x1d04),
        (0xf85d, 0x7b04),
        (0xf84d, 0x7d04),
        (0xf810, 0x1f01),
        (0xf800, 0x1c01),
        (0xf8df, 0x0010),
        (0xf85f, 0x0004),
        (0xe9d0, 0x0102),
        (0xe9c0, 0x0102),
        (0xe8f0, 0x0102),
        (0xe9e0, 0x0102),
        (0xe8bd, 0x41f0),
        (0xe92d, 0x41f0),
        (0xe890, 0x000e),
        (0xe8a0, 0x000e),
        (0xe8b0, 0x000e),
        (0xe930, 0x000e),
        (0xe8df, 0xf001),
        (0xe8df, 0xf011),
        (0xf360, 0x0107),
        (0xf36f, 0x0107),
        (0xf3c0, 0x1003),
        (0xf340, 0x1003),
        (0xf300, 0x0007),
        (0xf380, 0x0008),
        (0xf000, 0x8002),
        (0xf000, 0xb802),
        (0xf000, 0xf802),
        (0xf43f, 0xaffe),
        (0xf1c0, 0x0000),
        (0xf140, 0x0000),
        (0xf160, 0x0000),
        (0xf110, 0x0f01),
        (0xf090, 0x0f01),
        (0xf010, 0x0f01),
        (0xf060, 0x0001),
        (0xf020, 0x0001),
        (0xf44f, 0x7080),
        (0xf04f, 0x4000),
        (0xf06f, 0x0001),
        (0xf20f, 0x0004),
        (0xf2af, 0x0004),
        (0xf200, 0x0001),
        (0xf2a0, 0x0001),
        (0xea5f, 0x0030),
        (0xea4f, 0x0070),
        (0xea5f, 0x0050),
        (0xf3af, 0x8000),
        (0xf7f0, 0xa000),
    ];
    let mut rng = Rng(0x7777_1111_3333_5555);
    let mut stats = Stats::default();
    for &(hw1, hw2) in SEEDS {
        assert!(is_wide(hw1));
        let word = (hw1 as u32) << 16 | hw2 as u32;
        let mut variants = vec![word];
        for b in 0..32 {
            variants.push(word ^ 1 << b);
        }
        for _ in 0..24 * scale() {
            variants.push(word ^ 1 << rng.below(32) ^ 1 << rng.below(32));
            // random registers and immediates in the low fields
            variants.push(word ^ (rng.next() as u32 & 0x000f_7fff));
        }
        for v in variants {
            if !is_wide((v >> 16) as u16) {
                continue;
            }
            let mut code = ((v >> 16) as u16).to_le_bytes().to_vec();
            code.extend((v as u16).to_le_bytes());
            check_insn(&code, &mut rng, 3, MODES, &mut stats);
        }
    }
    report("near-compiler 32-bit", &stats);
}

/// IT blocks of every shape over instructions whose behaviour depends on being inside one.
#[test]
fn it_blocks() {
    // 16-bit and 32-bit bodies: flag-setting ALU forms, compares, moves, loads, stores.
    const BODY: &[&[u16]] = &[
        &[0x1840],
        &[0x1a40],
        &[0x3001],
        &[0x3801],
        &[0x2105],
        &[0x4048],
        &[0x4008],
        &[0x4308],
        &[0x4388],
        &[0x43c8],
        &[0x4088],
        &[0x40c8],
        &[0x4108],
        &[0x41c8],
        &[0x4148],
        &[0x4188],
        &[0x4248],
        &[0x4348],
        &[0x0048],
        &[0x0848],
        &[0x1048],
        &[0x4288],
        &[0x42c8],
        &[0x4208],
        &[0x2800],
        &[0x4608],
        &[0x4440],
        &[0x6808],
        &[0x6008],
        &[0xb2c8],
        &[0xb248],
        &[0xf04f, 0x0801],
        &[0xf100, 0x0001],
        &[0xf110, 0x0001],
        &[0xeb00, 0x0041],
        &[0xeb10, 0x0041],
        &[0xfb00, 0xf001],
        &[0xf1b0, 0x0f05],
        &[0xea5f, 0x0040],
        &[0xf850, 0x1b04],
        &[0xbf00],
    ];
    let mut rng = Rng(0x2468_ace0_1357_9bdf);
    let mut stats = Stats::default();
    for cond in 0..14u16 {
        for mask in 1..16u16 {
            let len = 4 - mask.trailing_zeros() as usize;
            for _ in 0..6 * scale() {
                let mut code = (0xbf00 | cond << 4 | mask).to_le_bytes().to_vec();
                for _ in 0..len {
                    for hw in BODY[rng.below(BODY.len() as u64) as usize] {
                        code.extend(hw.to_le_bytes());
                    }
                }
                check_insn(&code, &mut rng, 2, MODES, &mut stats);
            }
        }
    }
    report("IT blocks", &stats);
}

/// Short straight-line sequences: flag producers feeding flag consumers.
#[test]
fn flag_chains() {
    const PRODUCERS: &[&[u16]] = &[
        &[0x1840],
        &[0x1a40],
        &[0x4288],
        &[0x42c8],
        &[0x4208],
        &[0x0048],
        &[0x0848],
        &[0x1048],
        &[0x4088],
        &[0x40c8],
        &[0x4108],
        &[0x41c8],
        &[0x4248],
        &[0x4348],
        &[0x2800],
        &[0xf110, 0x0f01],
        &[0xf1b0, 0x0f05],
        &[0xebb0, 0x0f41],
        &[0xea10, 0x7f01],
        &[0xea90, 0x0f31],
        &[0xea5f, 0x0031],
        &[0xea5f, 0x0071],
        &[0xfa10, 0xf001],
        &[0xfa30, 0xf001],
        &[0xfa50, 0xf001],
        &[0xfa70, 0xf001],
        &[0xf090, 0x4f00],
        &[0xf010, 0x0fff],
        &[0xf5b0, 0x3f80],
        &[0xeb50, 0x0001],
        &[0xeb70, 0x0001],
        &[0xf1d0, 0x0000],
        &[0xf150, 0x0000],
        &[0xf170, 0x0000],
        &[0xebd0, 0x0001],
    ];
    const CONSUMERS: &[&[u16]] = &[
        &[0x4148],
        &[0x4188],
        &[0xeb41, 0x0002],
        &[0xeb61, 0x0002],
        &[0xea4f, 0x0030],
        &[0xf141, 0x0100],
        &[0xf161, 0x0100],
        &[0xd000],
        &[0xd100],
        &[0xd200],
        &[0xd300],
        &[0xd400],
        &[0xd500],
        &[0xd600],
        &[0xd700],
        &[0xd800],
        &[0xd900],
        &[0xda00],
        &[0xdb00],
        &[0xdc00],
        &[0xdd00],
        &[0xf000, 0x8000],
        &[0xf040, 0x8000],
        &[0xf280, 0x8000],
        &[0xf2c0, 0x8000],
        &[0xf300, 0x8000],
        &[0xf340, 0x8000],
        &[0xf200, 0x8000],
        &[0xf240, 0x8000],
    ];
    let mut rng = Rng(0x0bad_cafe_dead_beef);
    let mut stats = Stats::default();
    for p in PRODUCERS {
        for c in CONSUMERS {
            let mut code = Vec::new();
            for hw in p.iter().chain(c.iter()) {
                code.extend(hw.to_le_bytes());
            }
            // A taken branch must skip something observable.
            code.extend(0x3701u16.to_le_bytes()); // adds r7, #1
            check_insn(&code, &mut rng, 4 * scale(), MODES, &mut stats);
        }
    }
    report("flag chains", &stats);
}

/// Executor bugs found by running the same cases on QEMU (`tests/qemu_diff.rs`).
#[test]
fn qemu_regressions() {
    let state = |regs: &[(usize, u32)]| {
        let mut st = State {
            r: [0x100; 15],
            flags: [false; 4],
            ge: 0,
            seed: 7,
        };
        st.r[13] = SP;
        st.r[14] = RET;
        for &(i, v) in regs {
            st.r[i] = v;
        }
        st
    };
    let bytes = |hws: &[u16]| hws.iter().flat_map(|h| h.to_le_bytes()).collect::<Vec<u8>>();
    // Writing a value with bits [1:0] set to SP is UNPREDICTABLE (ARMv7-M A5.1.3); cores ignore
    // the two bits, so the executor must not compute with them.
    type Case = (&'static [u16], &'static [(usize, u32)]);
    let unaligned_sp: &[Case] = &[
        (&[0x4685], &[(0, SP + 2)]),    // mov sp, r0
        (&[0x4485], &[(0, 6)]),         // add sp, r0
        (&[0xf85d, 0x7b06], &[]),       // ldr r7, [sp], #6
        (&[0xf84d, 0x7d07], &[]),       // str r7, [sp, #-7]!
        (&[0xebad, 0x0d00], &[(0, 1)]), // sub.w sp, sp, r0
    ];
    for (code, regs) in unaligned_sp {
        let image = image_for(&bytes(code));
        for &mode in MODES {
            let r = run_symbolic(&image, &state(regs), mode, &HashMap::new());
            assert!(r.is_err(), "{code:04x?} ({mode:?}) accepted: {r:x?}");
        }
        // Still accepted when SP stays word-aligned.
        let aligned: Vec<(usize, u32)> = regs.iter().map(|&(i, v)| (i, v & !3)).collect();
        if code.len() == 1 {
            let r = run_symbolic(&image, &state(&aligned), Mode::Concrete, &HashMap::new());
            assert!(r.is_ok(), "{code:04x?} refused with an aligned SP: {r:?}");
        }
    }
    // LDRH / LDRB / LDRSH / LDRSB with Rt=15 and writeback are UNPREDICTABLE, not memory
    // hints (ARMv7-M tables A5-19 and A5-20).
    for code in [
        [0xf833u16, 0xfb01],
        [0xf813, 0xfd01],
        [0xf933, 0xf902],
        [0xf913, 0xff01],
    ] {
        let image = image_for(&bytes(&code));
        let r = run_symbolic(&image, &state(&[(3, 0x2000_0100)]), Mode::Concrete, &HashMap::new());
        assert!(r.is_err(), "{code:04x?} accepted: {r:x?}");
    }
    // LDM / STM / LDRD / STRD at an address that is not word-aligned always fault (ARMv7-M
    // A3.2.1): a trap, not an access.
    for code in [
        &[0xc806u16][..],
        &[0xc006],
        &[0xe9d0, 0x2300],
        &[0xe9c0, 0x2300],
        &[0xe890, 0x0006],
    ] {
        let image = image_for(&bytes(code));
        let r = run_symbolic(&image, &state(&[(0, 0x2000_0102)]), Mode::Concrete, &HashMap::new());
        assert!(matches!(r, Ok(Outcome { end: End::Trap, .. })), "{code:04x?}: {r:x?}");
        let r = run_symbolic(&image, &state(&[(0, 0x2000_0100)]), Mode::Concrete, &HashMap::new());
        assert!(matches!(r, Ok(Outcome { end: End::Return, .. })), "{code:04x?}: {r:x?}");
    }
}

#[allow(dead_code)]
fn unused(bus: &mut dyn Bus) -> u8 {
    bus.read8(0)
}
