//! Equivalence driver: for every source function present in the binary, explores
//! all paths of the C function and of the machine code under the same symbolic
//! inputs and proves that every observable effect is identical.

use crate::c::ast::{Program, Type, VOID};
use crate::c::exec::{CEnv, CExec};
use crate::image::{Image, SymKind};
use crate::sym::{ArgLoc, Ctx, Event, Limits, R, Stop, WordLoc, Write, arg_locs, arg_words};
use crate::term::{Env, T};
use crate::thumb::exec::{Callee, Exit, Machine, image_init};
use std::collections::{BTreeSet, HashSet};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Options {
    pub limits: Limits,
    /// Verify only these functions (all when empty).
    pub only: Vec<String>,
    /// Wall-clock budget per function.
    pub time_limit: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            limits: Limits::default(),
            only: Vec::new(),
            time_limit: Duration::from_secs(60),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Every path of the function was explored and proved equivalent.
    Proved,
    /// No difference found, but exploration hit a limit (e.g. an unbounded loop).
    Bounded(String),
    /// The machine code provably behaves differently from the source.
    Mismatch(String),
    /// The prover gave up on some obligation.
    Inconclusive(String),
    /// The function uses something the tool does not model yet.
    Unsupported(String),
}

impl Status {
    pub fn label(&self) -> &'static str {
        match self {
            Status::Proved => "PROVED",
            Status::Bounded(_) => "BOUNDED",
            Status::Mismatch(_) => "MISMATCH",
            Status::Inconclusive(_) => "INCONCLUSIVE",
            Status::Unsupported(_) => "UNSUPPORTED",
        }
    }

    pub fn detail(&self) -> &str {
        match self {
            Status::Proved => "",
            Status::Bounded(s) | Status::Mismatch(s) | Status::Inconclusive(s) | Status::Unsupported(s) => s,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FuncReport {
    pub name: String,
    pub addr: u32,
    pub size: u32,
    pub status: Status,
    /// Paths proved equivalent.
    pub paths: usize,
    /// Paths on which the source has undefined behaviour (nothing to prove).
    pub undefined_paths: usize,
    pub millis: u128,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub funcs: Vec<FuncReport>,
    /// Source coverage points: (proved, total).
    pub src: (usize, usize),
    /// Code bytes of the binary: (proved, total).
    pub bin: (usize, usize),
    /// Binary functions that no verified path reaches: (name, size).
    pub unmatched: Vec<(String, u32)>,
    /// Source functions that have no symbol in the binary and were not reached through a caller.
    pub absent: Vec<String>,
    /// Initialised data that differs between source and binary.
    pub data_issues: Vec<String>,
    /// Number of source-defined objects whose initial contents were compared.
    pub data_checked: usize,
    /// Source lines never reached by a proved path: (file, line).
    pub uncovered_lines: Vec<(String, u32)>,
}

impl Report {
    pub fn src_coverage(&self) -> f64 {
        if self.src.1 == 0 {
            0.0
        } else {
            self.src.0 as f64 / self.src.1 as f64
        }
    }

    pub fn bin_coverage(&self) -> f64 {
        if self.bin.1 == 0 {
            0.0
        } else {
            self.bin.0 as f64 / self.bin.1 as f64
        }
    }

    pub fn has_mismatch(&self) -> bool {
        !self.data_issues.is_empty() || self.funcs.iter().any(|f| matches!(f.status, Status::Mismatch(_)))
    }

    /// 0..=100: how much of the source and of the binary is accounted for by proofs.
    /// Zero as soon as anything provably differs.
    pub fn score(&self) -> f64 {
        if self.has_mismatch() {
            return 0.0;
        }
        50.0 * (self.src_coverage() + self.bin_coverage())
    }
}

/// Strip GCC's function-clone suffixes (`.constprop.0`, `.isra.0`, `.part.0`, `.cold`).
fn base_name(name: &str) -> &str {
    match name.find('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

struct PathResult {
    cov: Vec<u32>,
    insns: Vec<(u32, u8)>,
    data: Vec<(u32, u8)>,
}

struct Job<'a> {
    prog: &'a Program,
    image: &'a Image,
    env: &'a CEnv<'a>,
    fid: u32,
    entry: u32,
    regs: [T; 16],
    args: Vec<T>,
    stack_args: Vec<(u32, T)>,
    /// Structure arguments: (the C-side object, the words the caller passed).
    struct_args: Vec<(T, Vec<T>)>,
    /// Caller-provided memory for a structure result.
    ret_slot: Option<T>,
    lr0: T,
}

fn witness(ctx: &Ctx, env: &Env) -> String {
    let mut items: Vec<(String, u64)> = env
        .syms
        .iter()
        .map(|(id, v)| (ctx.tm.sym_name(*id).to_string(), *v))
        .filter(|(n, _)| {
            let b = n.as_bytes();
            (b.len() == 2 && b[0] == b'r' && b[1] <= b'3') || n.starts_with("stk") || n.starts_with("ret")
        })
        .collect();
    items.sort();
    let mut parts: Vec<String> = items.iter().map(|(n, v)| format!("{n}={v:#x}")).collect();
    let mut mem: Vec<(u64, u8)> = env
        .mem
        .iter()
        .filter(|((m, _), _)| *m < 0x8000_0000)
        .map(|((_, a), v)| (*a, *v))
        .collect();
    mem.sort();
    for (a, v) in mem.iter().take(8) {
        parts.push(format!("mem[{a:#x}]={v:#04x}"));
    }
    if parts.is_empty() {
        "any input".into()
    } else {
        parts.join(" ")
    }
}

fn prove_eq(ctx: &mut Ctx, c: T, b: T, what: &str) -> R<()> {
    if c == b {
        return Ok(());
    }
    let e = ctx.tm.eq(c, b);
    match ctx.check(e) {
        Ok(()) => Ok(()),
        Err(Some(env)) => {
            if ctx.mentions_private(c) || ctx.mentions_private(b) {
                return Err(Stop::Unsupported(format!(
                    "{what}: the address of a local object escapes"
                )));
            }
            let mut memo = Default::default();
            let (cv, bv) = (ctx.tm.eval(c, &env, &mut memo), ctx.tm.eval(b, &env, &mut memo));
            Err(Stop::Mismatch(
                format!(
                    "{what}: source gives {cv:#x}, binary gives {bv:#x} for {}",
                    witness(ctx, &env)
                ),
                Some(env),
            ))
        }
        Err(None) => {
            if std::env::var_os("CVERIF_DEBUG").is_some() {
                eprintln!(
                    "inconclusive {what}:\n  source: {}\n  binary: {}",
                    ctx.tm.show(c),
                    ctx.tm.show(b)
                );
            }
            Err(Stop::Inconclusive(format!("{what}: prover gave up")))
        }
    }
}

/// Prove that world memory is the same on both sides for every location either side wrote.
fn compare_world(ctx: &mut Ctx, job: &Job, c_log: &[Write], c_epoch: u32, m: &Machine, what: &str) -> R<()> {
    let mut seen: HashSet<(T, u8)> = HashSet::new();
    let entries: Vec<(T, u8)> = c_log
        .iter()
        .chain(m.mem.world.iter())
        .map(|w| (w.addr, w.size))
        .collect();
    for (addr, size) in entries {
        if !seen.insert((addr, size)) || ctx.region(addr).is_some() {
            continue;
        }
        let env = job.env;
        let mut c_init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, c_epoch);
        let cv = ctx.read_world(c_log, addr, size, &mut c_init);
        let mut b_init = image_init(job.image, m.mem.epoch, None);
        let bv = ctx.mem_read(&m.mem, addr, size, &mut b_init);
        let at = ctx.tm.show(addr);
        prove_eq(ctx, cv, bv, &format!("{what}: {size}-byte value stored at {at}"))?;
    }
    Ok(())
}

fn match_call(ctx: &mut Ctx, job: &Job, m: &mut Machine, ev: &Event, k: usize) -> R<()> {
    let widths: Vec<u8> = ev.args.iter().map(|a| ctx.tm.width(a.0).max(32)).collect();
    let sp = m.regs[13];
    for (i, (&(val, signed), loc)) in ev.args.iter().zip(arg_locs(&widths)).enumerate() {
        let (expect, got) = match loc {
            ArgLoc::Reg(n) => (ctx.tm.resize(val, 32, signed), m.regs[n as usize]),
            ArgLoc::RegPair(n) => (val, ctx.tm.concat(m.regs[n as usize + 1], m.regs[n as usize])),
            ArgLoc::Stack(off) => {
                let a = ctx.tm.add_const(sp, off as u64);
                (ctx.tm.resize(val, 32, signed), m.read32(ctx, job.image, a))
            }
            ArgLoc::Stack64(off) => {
                let a = ctx.tm.add_const(sp, off as u64);
                let lo = m.read32(ctx, job.image, a);
                let a = ctx.tm.add_const(sp, off as u64 + 4);
                let hi = m.read32(ctx, job.image, a);
                (val, ctx.tm.concat(hi, lo))
            }
        };
        prove_eq(
            ctx,
            expect,
            got,
            &format!("argument {} of call #{} to {}", i + 1, k + 1, ev.name),
        )?;
    }
    compare_world(
        ctx,
        job,
        &ev.writes,
        ev.epoch,
        m,
        &format!("memory at call #{} to {}", k + 1, ev.name),
    )
}

/// The binary calls a memory helper the source does not call at this point (the compiler
/// turned a loop or an aggregate copy into a library call).  With a known length it is a
/// plain memory effect; apply it to the machine state.  Returns false if it cannot be modelled.
fn model_mem_call(ctx: &mut Ctx, job: &Job, m: &mut Machine, name: &str, count: &mut usize) -> bool {
    use crate::c::exec::{MAX_MEM_INLINE, mem_fill};
    let (r0, r1, r2) = (m.regs[0], m.regs[1], m.regs[2]);
    let zero = ctx.tm.konst(32, 0);
    // (destination, source or fill value, length, is a fill)
    let (dst, arg, len, fill) = match name {
        "memset" => (r0, r1, r2, true),
        "__aeabi_memset" | "__aeabi_memset4" | "__aeabi_memset8" => (r0, r2, r1, true),
        "__aeabi_memclr" | "__aeabi_memclr4" | "__aeabi_memclr8" => (r0, zero, r1, true),
        "memcpy" | "memmove" | "__aeabi_memcpy" | "__aeabi_memcpy4" | "__aeabi_memcpy8" | "__aeabi_memmove"
        | "__aeabi_memmove4" | "__aeabi_memmove8" => (r0, r1, r2, false),
        _ => return false,
    };
    let Some(n) = ctx.unique_value(len).filter(|&n| n <= MAX_MEM_INLINE) else {
        return false;
    };
    let n = n as u32;
    if fill {
        let byte = ctx.tm.trunc(arg, 8);
        mem_fill(ctx, &mut m.mem, dst, byte, n);
    } else {
        let mut chunks = Vec::new();
        let mut off = 0;
        while off < n {
            let sz = if n - off >= 4 { 4u8 } else { 1 };
            let a = ctx.tm.add_const(arg, off as u64);
            let mut init = image_init(job.image, m.mem.epoch, None);
            chunks.push((off, sz, ctx.mem_read(&m.mem, a, sz, &mut init)));
            off += sz as u32;
        }
        for (off, sz, v) in chunks {
            let a = ctx.tm.add_const(dst, off as u64);
            ctx.mem_write(&mut m.mem, a, sz, v);
        }
    }
    *count += 1;
    // mem* return the destination; the __aeabi_ variants return nothing.
    let ret = if name.starts_with("__aeabi") { None } else { Some(dst) };
    m.finish_call(ctx, 1000 + *count, ret, None);
    true
}

/// The machine code must have made exactly the volatile accesses the source makes before its
/// event number `k` (all of them when the path ends).
fn check_volatile(ctx: &Ctx, cx: &CExec, m: &Machine, k: usize) -> R<()> {
    let due = cx.volatile.iter().filter(|a| a.event <= k).count();
    if m.vol_pos == due {
        return Ok(());
    }
    let a = &cx.volatile[m.vol_pos.min(due)];
    let what = if a.write { "write to" } else { "read of" };
    let at = ctx.tm.show(a.addr);
    Err(Stop::Mismatch(
        if m.vol_pos < due {
            format!(
                "binary omits the source's {}-byte {what} the volatile object at {at}",
                a.size
            )
        } else {
            format!(
                "binary performs the {}-byte {what} the volatile object at {at} too early",
                a.size
            )
        },
        None,
    ))
}

fn run_path(ctx: &mut Ctx, job: &Job) -> R<PathResult> {
    let p = job.prog;
    let f = &p.funcs[job.fid as usize];
    // --- source side ---
    let mut cx = CExec::new(job.env);
    for (base, words) in &job.struct_args {
        for (i, &w) in words.iter().enumerate() {
            let a = ctx.tm.add_const(*base, 4 * i as u64);
            ctx.mem_write(&mut cx.mem, a, 4, w);
        }
    }
    let (ret, halted) = match cx.run_function(ctx, job.fid, &job.args) {
        Ok(r) => (r, false),
        Err(Stop::Halt) => (None, true),
        Err(e) => return Err(e),
    };
    // --- binary side ---
    let classify = |addr: u32| -> Callee {
        if let Some(name) = job.image.externals.get(&addr) {
            return Callee::External(name.clone());
        }
        match job.image.func_at(addr) {
            Some(s) => {
                let has_body = p
                    .funcs
                    .iter()
                    .any(|f| f.body.is_some() && *f.name == *base_name(&s.name));
                if has_body {
                    Callee::Internal
                } else {
                    Callee::External(s.name.clone())
                }
            }
            None => Callee::Internal,
        }
    };
    let mut m = Machine::new(ctx, job.entry, job.regs);
    m.targets = job.env.targets.iter().map(|t| t.0).collect();
    m.known_indirect = cx.indirect.iter().map(|t| t.1).collect();
    m.vol = cx.volatile.clone();
    for &(off, v) in &job.stack_args {
        let a = ctx.tm.add_const(job.regs[13], off as u64);
        ctx.mem_write(&mut m.mem, a, 4, v);
    }
    let mut k = 0usize;
    let mut helper_calls = 0usize;
    loop {
        match m.run(ctx, job.image, job.lr0, &classify)? {
            Exit::Call { name } => {
                if cx.events.get(k).is_none_or(|ev| ev.name != name)
                    && model_mem_call(ctx, job, &mut m, &name, &mut helper_calls)
                {
                    continue;
                }
                let Some(ev) = cx.events.get(k) else {
                    return Err(Stop::Mismatch(
                        format!("binary calls {name}, which the source does not call at this point"),
                        None,
                    ));
                };
                if ev.name != name {
                    return Err(Stop::Mismatch(
                        format!("binary calls {name} where the source calls {}", ev.name),
                        None,
                    ));
                }
                check_volatile(ctx, &cx, &m, k)?;
                if let Some(got) = m.indirect.take() {
                    let want = cx
                        .indirect
                        .iter()
                        .find(|t| t.0 == k)
                        .expect("indirect event has a target")
                        .1;
                    prove_eq(ctx, want, got, &format!("target of call #{} through a pointer", k + 1))?;
                }
                match_call(ctx, job, &mut m, ev, k)?;
                m.mem.world.clear();
                m.mem.epoch = ev.epoch + 1;
                k += 1;
                if ev.noreturn {
                    break;
                }
                let (lo, hi) = match ev.ret {
                    None => (None, None),
                    Some((sym, signed)) => {
                        if ctx.tm.width(sym) == 64 {
                            (Some(ctx.tm.extract(sym, 0, 32)), Some(ctx.tm.extract(sym, 32, 32)))
                        } else {
                            (Some(ctx.tm.resize(sym, 32, signed)), None)
                        }
                    }
                };
                m.finish_call(ctx, k - 1, lo, hi);
            }
            Exit::Trap => {
                let Some(ev) = cx.events.get(k) else {
                    return Err(Stop::Mismatch(
                        "binary traps (udf) where the source does not".into(),
                        None,
                    ));
                };
                if ev.name != "<trap>" {
                    return Err(Stop::Mismatch(
                        format!("binary traps (udf) where the source calls {}", ev.name),
                        None,
                    ));
                }
                check_volatile(ctx, &cx, &m, k)?;
                compare_world(ctx, job, &ev.writes, ev.epoch, &m, "memory at trap")?;
                k += 1;
                break;
            }
            Exit::Return => {
                if let Some(ev) = cx.events.get(k) {
                    return Err(Stop::Mismatch(
                        format!("binary returns without calling {}", ev.name),
                        None,
                    ));
                }
                if halted {
                    return Err(Stop::Mismatch(
                        "binary returns where the source does not return".into(),
                        None,
                    ));
                }
                check_volatile(ctx, &cx, &m, usize::MAX)?;
                if let Some(v) = ret
                    && matches!(p.ty(f.ty.ret), Type::Record(_))
                {
                    // `v` is the address of the C-side result.  Compare the bits that hold values
                    // (padding is unspecified) with r0, or with the memory the caller provided.
                    let size = p.size_of(f.ty.ret).unwrap_or(0);
                    let mask = p.value_mask(f.ty.ret);
                    let mut off = 0;
                    while off < size {
                        let n = (size - off).min(4);
                        let bits = (0..n).fold(0u64, |b, i| b | (mask[(off + i) as usize] as u64) << (8 * i));
                        let a = ctx.tm.add_const(v, off as u64);
                        let want = cx.read_bytes(ctx, a, n as u8);
                        let got = match job.ret_slot {
                            Some(slot) => {
                                let a = ctx.tm.add_const(slot, off as u64);
                                let mut init = image_init(job.image, m.mem.epoch, None);
                                ctx.mem_read(&m.mem, a, n as u8, &mut init)
                            }
                            None => ctx.tm.trunc(m.regs[0], n as u8 * 8),
                        };
                        let k = ctx.tm.konst(n as u8 * 8, bits);
                        let (want, got) = (ctx.tm.and(want, k), ctx.tm.and(got, k));
                        prove_eq(
                            ctx,
                            want,
                            got,
                            &format!("bytes {off}..{} of the returned structure", off + n),
                        )?;
                        off += n;
                    }
                    if let Some(slot) = job.ret_slot {
                        prove_eq(ctx, slot, m.regs[0], "address of the returned structure in r0")?;
                    }
                } else if let Some(v) = ret {
                    let w = ctx.tm.width(v);
                    if w == 64 {
                        let got = ctx.tm.concat(m.regs[1], m.regs[0]);
                        prove_eq(ctx, v, got, "return value")?;
                    } else {
                        let expect = ctx.tm.resize(v, 32, p.is_signed(f.ty.ret));
                        prove_eq(ctx, expect, m.regs[0], "return value")?;
                    }
                }
                compare_world(ctx, job, &cx.mem.world, cx.mem.epoch, &m, "memory at return")?;
                for r in (4..=11).chain([13]) {
                    let name = if r == 13 { "sp".to_string() } else { format!("r{r}") };
                    prove_eq(
                        ctx,
                        job.regs[r],
                        m.regs[r],
                        &format!("callee-saved register {name} at return"),
                    )?;
                }
                return Ok(PathResult {
                    cov: cx.cov,
                    insns: m.covered,
                    data: m.data_covered,
                });
            }
        }
    }
    // The path ended in a call that does not return.
    if k != cx.events.len() {
        return Err(Stop::Mismatch(
            "binary stops before the source's remaining calls".into(),
            None,
        ));
    }
    Ok(PathResult {
        cov: cx.cov,
        insns: m.covered,
        data: m.data_covered,
    })
}

struct FuncOutcome {
    report: FuncReport,
    cov: BTreeSet<u32>,
    bytes: BTreeSet<u32>,
}

fn verify_function(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    let f = &prog.funcs[fid as usize];
    let sym = image.func(&f.name).expect("entry has a symbol");
    let start = Instant::now();
    let mut out = FuncOutcome {
        report: FuncReport {
            name: f.name.to_string(),
            addr: sym.addr,
            size: sym.size,
            status: Status::Proved,
            paths: 0,
            undefined_paths: 0,
            millis: 0,
        },
        cov: BTreeSet::new(),
        bytes: BTreeSet::new(),
    };
    let mut ctx = Ctx::new(opts.limits);
    ctx.deadline = Some(start + opts.time_limit);
    ctx.prover.rom = image
        .segments
        .iter()
        .filter(|s| !s.writable)
        .map(|s| (s.addr, s.data.clone()))
        .collect();
    // Signature check.
    let scalar = |t| prog.is_scalar(t) && !prog.is_float(t);
    let record = |t| matches!(prog.ty(t), Type::Record(_)) && prog.size_of(t).is_some_and(|s| s > 0);
    let passable = |t| scalar(t) || record(t);
    if !(f.ty.ret == VOID || passable(f.ty.ret)) || !f.ty.params.iter().all(|&t| passable(t)) || f.ty.variadic {
        out.report.status = Status::Unsupported("non-integer parameter or return type".into());
        return out;
    }
    // Shared symbolic inputs.
    let mut regs = [0 as T; 16];
    for (i, r) in regs.iter_mut().enumerate().take(13) {
        *r = ctx.named_sym(&format!("r{i}"), 32);
    }
    regs[13] = ctx.private_base("SP0");
    regs[14] = ctx.named_sym("LR0", 32);
    regs[15] = ctx.tm.konst(32, 0);
    let lr0 = regs[14];
    let mut pre = Vec::new();
    // The public interface keeps the stack 8-byte aligned.
    let low = ctx.tm.extract(regs[13], 0, 3);
    let z3 = ctx.tm.konst(3, 0);
    pre.push(ctx.tm.eq(low, z3));
    // A structure larger than four bytes is returned in memory the caller provides: r0 holds
    // its address.  The caller guarantees that nothing else designates that memory, so it is
    // modelled as a private object.
    let ret_slot = if record(f.ty.ret) && prog.size_of(f.ty.ret).unwrap_or(0) > 4 {
        let slot = ctx.private_base("RET0");
        regs[0] = slot;
        let low = ctx.tm.extract(slot, 0, 2);
        let z2 = ctx.tm.konst(2, 0);
        pre.push(ctx.tm.eq(low, z2));
        Some(slot)
    } else {
        None
    };
    let shapes: Vec<(u32, bool)> =
        f.ty.params
            .iter()
            .map(|&t| (prog.size_of(t).unwrap_or(4), prog.align_of(t) == 8))
            .collect();
    let mut args = Vec::new();
    let mut stack_args = Vec::new();
    let mut struct_args = Vec::new();
    for (i, (&ty, locs)) in
        f.ty.params
            .iter()
            .zip(arg_words(&shapes, ret_slot.is_some() as u8))
            .enumerate()
    {
        let words: Vec<T> = locs
            .iter()
            .map(|loc| match *loc {
                WordLoc::Reg(n) => regs[n as usize],
                WordLoc::Stack(off) => {
                    let s = ctx.named_sym(&format!("stk{off}"), 32);
                    stack_args.push((off, s));
                    s
                }
            })
            .collect();
        if record(ty) {
            // Passed by value: the C side sees an object holding the words the caller passed.
            let base = ctx.private_base(&format!("&arg{i}"));
            struct_args.push((base, words));
            args.push(base);
            continue;
        }
        let raw = if words.len() == 2 {
            ctx.tm.concat(words[1], words[0])
        } else {
            words[0]
        };
        let w = prog.bits(ty);
        let v = ctx.tm.trunc(raw, w);
        if w < 32 {
            // The caller passes narrow arguments already extended to a full register.
            let ext = ctx.tm.resize(v, 32, prog.is_signed(ty));
            pre.push(ctx.tm.eq(raw, ext));
            if ty == crate::c::ast::BOOL {
                let two = ctx.tm.konst(8, 2);
                pre.push(ctx.tm.ult(v, two));
            }
        }
        args.push(v);
    }
    let job = Job {
        prog,
        image,
        env,
        fid,
        entry: sym.addr,
        regs,
        args,
        stack_args,
        struct_args,
        ret_slot,
        lr0,
    };
    let mut bounded: Option<String> = None;
    let mut inconclusive: Option<String> = None;
    let mut explored = 0usize;
    // Iterative deepening on the number of undetermined branches per path, so that loops with an
    // input-dependent trip count are proved for small counts first.
    let max_depth = opts.limits.max_depth;
    let mut schedule: Vec<usize> = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32]
        .into_iter()
        .filter(|&d| d < max_depth)
        .collect();
    schedule.push(max_depth);
    let mut best_paths = 0usize;
    'rounds: for (round, &depth) in schedule.iter().enumerate() {
        ctx.limits.max_depth = depth;
        ctx.decisions.clear();
        let mut depth_hit = false;
        inconclusive = None;
        out.report.paths = 0;
        out.report.undefined_paths = 0;
        loop {
            ctx.restart(&pre);
            explored += 1;
            match run_path(&mut ctx, &job) {
                Ok(r) => {
                    out.report.paths += 1;
                    out.cov.extend(r.cov);
                    for (a, n) in r.insns.into_iter().chain(r.data) {
                        out.bytes.extend(a..a + n as u32);
                    }
                }
                Err(Stop::Undefined) => out.report.undefined_paths += 1,
                Err(Stop::Halt) => unreachable!("Halt is handled by run_path"),
                Err(Stop::Truncated(why)) => {
                    if why == "branch depth limit" {
                        depth_hit = true;
                    } else {
                        bounded.get_or_insert(why);
                    }
                }
                Err(Stop::Inconclusive(why)) => {
                    inconclusive.get_or_insert(why);
                }
                Err(Stop::Mismatch(why, _)) => {
                    out.report.status = Status::Mismatch(why);
                    break 'rounds;
                }
                Err(Stop::Unsupported(why)) => {
                    out.report.status = Status::Unsupported(why);
                    break 'rounds;
                }
            }
            best_paths = best_paths.max(out.report.paths);
            if start.elapsed() > opts.time_limit {
                bounded.get_or_insert_with(|| "time limit".into());
                break 'rounds;
            }
            if explored >= opts.limits.max_paths {
                bounded.get_or_insert_with(|| "path limit".into());
                break 'rounds;
            }
            if !ctx.next_path() {
                break;
            }
        }
        if !depth_hit {
            break;
        }
        if round + 1 == schedule.len() {
            bounded.get_or_insert_with(|| format!("loop bound ({depth} branches per path)"));
        }
    }
    out.report.paths = out.report.paths.max(best_paths);
    if out.report.status == Status::Proved {
        if let Some(why) = inconclusive {
            out.report.status = Status::Inconclusive(why);
        } else if let Some(why) = bounded {
            out.report.status = Status::Bounded(format!("{why}; {} paths proved", out.report.paths));
        }
    }
    if matches!(out.report.status, Status::Mismatch(_) | Status::Unsupported(_)) {
        // Nothing about this function counts as verified.
        out.cov.clear();
        out.bytes.clear();
    }
    out.report.millis = start.elapsed().as_millis();
    out
}

/// Compare the initial contents of every source-defined object with the binary.
fn check_data(prog: &Program, image: &Image, env: &CEnv, report: &mut Report) {
    for (i, g) in prog.globals.iter().enumerate() {
        if !g.defined {
            continue;
        }
        let Some(addr) = env.global_addr[i] else { continue };
        let Some(expect) = env.init_bytes(i as u32) else {
            continue;
        };
        let Some(got) = image.read(addr, expect.len() as u32) else {
            if image.segments.iter().all(|s| !s.writable) {
                // Raw image: RAM contents are not part of the file.
                continue;
            }
            report
                .data_issues
                .push(format!("{}: object at {addr:#x} is outside the image", g.name));
            continue;
        };
        report.data_checked += 1;
        if let Some(off) = expect.iter().zip(got).position(|(a, b)| a != b) {
            report.data_issues.push(format!(
                "{}: initial value differs at offset {off}: source has {:#04x}, binary has {:#04x}",
                g.name, expect[off], got[off]
            ));
        }
    }
}

pub fn verify(prog: &Program, image: &Image, opts: &Options) -> Report {
    let env = CEnv::new(prog, image);
    let mut report = Report::default();
    let mut cov: BTreeSet<u32> = BTreeSet::new();
    let mut bytes: BTreeSet<u32> = BTreeSet::new();
    for (fid, f) in prog.funcs.iter().enumerate() {
        if f.body.is_none() || image.func(&f.name).is_none() {
            continue;
        }
        if !opts.only.is_empty() && !opts.only.iter().any(|n| **n == *f.name) {
            continue;
        }
        let o = verify_function(prog, image, &env, fid as u32, opts);
        cov.extend(o.cov);
        bytes.extend(o.bytes);
        report.funcs.push(o.report);
    }
    check_data(prog, image, &env, &mut report);

    // Source coverage.
    report.src = (cov.len(), prog.ncov as usize);
    let mut lines: BTreeSet<(String, u32)> = BTreeSet::new();
    let mut hit: HashSet<(u16, u32)> = HashSet::new();
    for &c in &cov {
        let loc = prog.cov_info[c as usize].1;
        hit.insert((loc.file, loc.line));
    }
    for (c, (_, loc)) in prog.cov_info.iter().enumerate() {
        if !cov.contains(&(c as u32)) && !hit.contains(&(loc.file, loc.line)) {
            lines.insert((prog.files.get(loc.file as usize).cloned().unwrap_or_default(), loc.line));
        }
    }
    report.uncovered_lines = lines.into_iter().collect();
    let reached_funcs: HashSet<u32> = cov.iter().map(|&c| prog.cov_info[c as usize].0).collect();
    for (fid, f) in prog.funcs.iter().enumerate() {
        if f.body.is_some() && image.func(&f.name).is_none() && !reached_funcs.contains(&(fid as u32)) {
            report.absent.push(f.name.to_string());
        }
    }

    // Binary coverage: code bytes are everything in executable segments except alignment padding.
    let mut total = 0usize;
    let mut proved = 0usize;
    for seg in image.segments.iter().filter(|s| s.exec) {
        let in_func = |a: u32| {
            image
                .symbols
                .iter()
                .any(|s| s.kind == SymKind::Func && a >= s.addr && a - s.addr < s.size)
        };
        let mut o = 0usize;
        while o < seg.data.len() {
            let a = seg.addr + o as u32;
            let n = if o + 1 < seg.data.len() { 2 } else { 1 };
            let hw = if n == 2 {
                u16::from_le_bytes([seg.data[o], seg.data[o + 1]])
            } else {
                seg.data[o] as u16
            };
            let covered = (0..n as u32).filter(|i| bytes.contains(&(a + i))).count();
            let padding = covered == 0 && !in_func(a) && matches!(hw, 0 | 0xbf00 | 0x46c0);
            if !padding {
                total += n;
                proved += covered;
            }
            o += n;
        }
    }
    report.bin = (proved, total);
    for s in image.symbols.iter().filter(|s| s.kind == SymKind::Func && s.size > 0) {
        if image.segment_at(s.addr).is_some() && !(s.addr..s.addr + s.size).any(|a| bytes.contains(&a)) {
            let verified = report.funcs.iter().any(|f| f.name == s.name);
            if !verified {
                report.unmatched.push((s.name.clone(), s.size));
            }
        }
    }
    report
}
