//! Division routines without a divide instruction (libgcc's `__udivsi3` and `__divsi3` for
//! ARMv6-M and ARMv8-M Baseline, and their `__aeabi_` entries), proved by their code against
//! the quotient and the remainder, one step of long division at a time.
//!
//! # The contract
//!
//! Inputs n (r0) and d (r1), unknown.  Domain: d != 0, and for the signed forms n / d is
//! representable (not `INT_MIN / -1`): what C leaves undefined (C11 6.5.5p5-6) is required of
//! no caller's division, so nothing is required of the routine there (a zero divisor makes
//! libgcc call `__aeabi_idiv0`, which is no part of the contract).  The routine returns, to
//! the caller's link register with the stack pointer, r4-r11 and (with a floating-point unit)
//! s16-s31 as at entry, `n / d` in r0 (C's division: unsigned, or signed truncating towards
//! zero), and for the `divmod` forms `n % d` in r1; it accesses no memory but its own stack
//! frame (and constants of its code).
//!
//! Signed division is the unsigned division of the magnitudes: with `N = |n|`, `D = |d|` as
//! unsigned 32-bit values (`|INT_MIN|` is 2^31), `n / d` is `U = N / D` with the sign of
//! `n ^ d` and `n % d` is `R = N % D` with the sign of n.  Below, N and D are n and d for the
//! unsigned forms.
//!
//! # The proof
//!
//! Long division keeps, after the steps down to level s, a partial remainder P and a quotient
//! so far Q with `N >> s = Q D + P` and `P < D`; a step to level s - 1 brings down the next bit
//! of N (`T = 2P + bit`), subtracts D once if `T >= D` and appends that bit to Q.  The code
//! keeps the partial remainder in place, `X = N - (Q D) 2^s` (P above bit s, the bits of N not
//! yet brought down below it), the divisor shifted (`D << k`), and Q shifted into a register
//! that may start with marker bits (libgcc's `0xff000000` counts the steps of a loop by the
//! carry out of the shift).
//!
//! The code is run from its entry with every input unknown and the domain as path condition,
//! forking at every branch, and cut at chosen points (`cut_points`: where paths join, moved on
//! along a straight line to the next instruction that sets the flags, so that a cut's state
//! need not hold them; where to cut is only a choice).  A run from a cut arrival is either
//! exact (the state as the path left it: nothing is abstracted yet), or, once a step has been
//! taken, *general*: N and D are unknowns ν and δ (standing for their values: everything below
//! is proved for every value of them, so for N and D), the remainder register an unknown X and
//! the quotient part of its register an unknown Q, with only these facts:
//!
//! * `X = ν (mod 2^s)` and `X <= ν`: X is N less a multiple of 2^s, `M 2^s` with
//!   `M = (N - X) >> s`;
//! * `X >> s < δ` and `δ != 0`;
//! * the quotient register is `(S0 << m) | Q` with `Q < 2^m` (S0 the marker bits, m the steps
//!   taken, or once no marker bit is left `S0 = 0` and `m = 32 - s`, a weaker bound as long
//!   as no more steps than levels were taken), the divisor register `δ << k`, not wrapping
//!   round where the path showed `D << k` does not;
//! * the domain, and for the signed forms that n and d are both non-negative where the path
//!   showed it (the code then divides them as they are);
//! * registers the run has not computed from the unknowns keep their terms, and copies of the
//!   remainder are X; the others, the flags and memory of the frame are as described or
//!   unknowns.
//!
//! and, not told to the solver, the ghost relation `M = Q D`.  (The other facts of the path are
//! left out: dropping a fact only weakens a state, and every way into the same step is then the
//! same state, proved once.)
//!
//! **Step.**  Every path from a cut arrival to the next is proved, for every X and Q the facts
//! allow, to be a run of Δ steps of long division (Δ = 0, 1, 2): the quotient register is
//! `(S0 << (m + Δ)) | Q'` with `Q' >> Δ = Q` (Δ new bits c), some register holds the
//! remainder `X' = X - c D 2^(s-Δ)` without wrapping (the last step may leave it in another
//! register), `X' >> (s - Δ) < D`.  Then `X' = N (mod 2^(s-Δ))` and `X' <= N` (X less a
//! multiple of 2^(s-Δ)), and `M' = (N - X') >> (s - Δ) = 2^Δ M + c D`, and with `M = Q D`,
//! `M' = (2^Δ Q + c) D = Q' D`: the ghost relation holds at the arrival, which is general with
//! level s - Δ and m + Δ steps (or exact again where no step was taken from an exact state;
//! at level 0, with no step left, the state is kept as the path left it, the template's facts
//! among its path condition).  The first general state comes from an exact one where `X = N`
//! (so M = 0 = Q D, with Q = 0), at a level s with `N >> s < D` on its path (every level from
//! the smallest one is tried: the code's steps say which it works at).

//! **Return.**  At a return from a state of level s, with U the value returned in r0 (for the
//! signed forms, made unsigned by the sign of `n ^ d`): `U >> s = Q` and `U` holds s more bits c,
//! and `R = X - c D` does not wrap and is below D.  Then `M 2^s + c D = (2^s Q + c) D = U D`, so
//! `N = U D + R` with `0 <= R < D`: U is the quotient and R the remainder of N by D (the
//! division theorem), which is what r0 must return; r1 is held to R (signed by n) where the
//! contract returns the remainder.
//!
//! By induction over the arrivals, every execution within the domain arrives at each cut in a
//! state its arrival's facts describe, with the ghost relation true; every path from each is
//! run, so every return is held to the contract.  Every question asked is about bits and sums
//! (no division, no product of unknowns: `c D` is a sum of shifted copies of D under the bits
//! of c); the theorem and the ghost relation are the arithmetic above.  Whatever is not proved
//! (a shape of code other than these steps, a budget) leaves the routine unproved.

use crate::bv::Verdict;
use crate::image::Image;
use crate::sym::{Ctx, Limits, Mem, Stop};
use crate::term::T;
use crate::thumb::decode::{Cond, DpOp, Op, Operand, Shift, decode};
use crate::thumb::exec::{Callee, Exit, Machine};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Most states (cut arrivals) explored, and paths in all.
const MAX_STATES: usize = 600;
const MAX_PATHS: usize = 6000;
/// Most instructions of the code read to find the cut points.
const MAX_INSNS: usize = 4096;
/// Most steps of long division one path may take between two cuts.
const MAX_DELTA: u32 = 2;

/// The roles of the registers of a state, once a step can be related to it.
#[derive(Clone)]
struct Roles {
    rem: usize,
    /// The register holding the divisor shifted, if one does.
    div: Option<usize>,
    quo: usize,
    /// The level: the steps left to take.
    s: u32,
    /// The divisor register is `D << k`.
    k: u32,
    /// Steps taken (bits of Q), and the marker bits the quotient register started with.
    m: u32,
    s0: u32,
    /// The remainder and quotient so far (terms: unknowns in a general state, `N` and 0 in an
    /// exact one).
    x: T,
    q: T,
    /// What stands for D: the term of the inputs in an exact state, the unknown `δ` in a
    /// general one (see `E::delta`).
    dv: T,
}

#[derive(Clone)]
struct State {
    /// None: the routine's entry.
    pc: Option<u32>,
    regs: [T; 16],
    fregs: [T; 32],
    mem: Mem,
    /// The facts every run from here starts from.
    pre: Vec<T>,
    /// None in an exact state (found when needed); always some in a general one.
    roles: Option<Roles>,
    general: bool,
    /// The remainder and quotient are unknowns of this state's own (see `E::key`): another
    /// arrival with the same key is the same state.
    abstracted: bool,
}

struct End {
    ret: bool,
    at: u32,
    regs: [T; 16],
    fregs: [T; 32],
    mem: Mem,
    accesses: Vec<(T, u8, bool)>,
    pc: Vec<T>,
}

struct E<'a> {
    ctx: Ctx,
    image: &'a Image,
    entry: u32,
    signed: bool,
    rem: bool,
    cuts: Vec<u32>,
    regs0: [T; 16],
    fregs0: [T; 32],
    lr0: T,
    sp0: T,
    n: T,
    d: T,
    nn: T,
    dd: T,
    /// The divisor and the dividend of the long division (D and N) in the general states:
    /// unknowns of their own, which stand for those values.  (Every fact and obligation of a
    /// general state is proved for every value of them, so for D and N; the questions are then
    /// about plain unknowns instead of the magnitudes of signed inputs.)
    delta: T,
    nu: T,
    /// The unknowns of general states: a fact that mentions one is not about the inputs.
    fresh: HashSet<T>,
    nfresh: u32,
    paths: usize,
    /// (Questions asked and their time; time exploring; for the debugging output.)
    asked: (u32, std::time::Duration, std::time::Duration),
}

/// Is the code at `addr` proved to divide as the contract says (see the module's
/// documentation)?  `signed`: C's signed division; `rem`: the remainder is returned in r1.
pub(crate) fn prove(
    image: &Image,
    addr: u32,
    signed: bool,
    rem: bool,
    work: u64,
    deadline: Option<std::time::Instant>,
) -> Result<(), String> {
    if crate::timing::deadline_reached(deadline) {
        return Err("time limit".into());
    }
    let entry = addr & !1;
    if !image.segment_at(entry).is_some_and(|s| s.exec) {
        return Err("no code at the address".into());
    }
    if image.relocatable
        && image
            .func_at(entry)
            .is_some_and(|s| image.meta.weak_funcs.contains(&s.name))
    {
        return Err("a weak definition the link may replace".into());
    }
    let cuts = cut_points(image, entry).ok_or("code whose control flow cannot be read")?;
    if std::env::var_os("CVERIF_DEBUG_EUCLID").is_some() {
        eprintln!("euclid: cuts {cuts:x?}");
    }
    let _prof = crate::workprof::begin();
    let mut ctx = Ctx::new(Limits {
        max_depth: 64,
        max_steps: 20_000,
        ..Limits::default()
    });
    ctx.merge = false;
    ctx.set_budget(work, ctx.max_terms, deadline);
    let mut regs0 = [0 as T; 16];
    for (i, r) in regs0.iter_mut().enumerate().take(13) {
        *r = ctx.named_sym(&format!("e.r{i}"), 32);
    }
    regs0[13] = ctx.private_base("SP0");
    regs0[14] = ctx.named_sym("e.lr", 32);
    regs0[15] = ctx.tm.konst(32, 0);
    let fregs0 = std::array::from_fn(|i| ctx.named_sym(&format!("e.s{i}"), 32));
    let (n, d) = (regs0[0], regs0[1]);
    let (nn, dd) = if signed {
        (magnitude(&mut ctx, n), magnitude(&mut ctx, d))
    } else {
        (n, d)
    };
    let delta = ctx.named_sym("e.D", 32);
    let nu = ctx.named_sym("e.N", 32);
    let mut e = E {
        delta,
        nu,
        ctx,
        image,
        entry,
        signed,
        rem,
        cuts,
        regs0,
        fregs0,
        lr0: regs0[14],
        sp0: regs0[13],
        n,
        d,
        nn,
        dd,
        fresh: HashSet::new(),
        nfresh: 0,
        paths: 0,
        asked: (0, std::time::Duration::ZERO, std::time::Duration::ZERO),
    };
    let t0 = std::time::Instant::now();
    let r = e.run();
    if std::env::var_os("CVERIF_DEBUG_QUALIFY").is_some() {
        eprintln!(
            "euclid {addr:#x} signed {signed} rem {rem}: {r:?} ({} ms, work {}, {} paths, {} questions {} ms, exploring {} ms)",
            t0.elapsed().as_millis(),
            e.ctx.work(),
            e.paths,
            e.asked.0,
            e.asked.1.as_millis(),
            e.asked.2.as_millis()
        );
    }
    r
}

/// `x < 0 ? -x : x`, as an unsigned value.
fn magnitude(ctx: &mut Ctx, x: T) -> T {
    let zero = ctx.tm.konst(32, 0);
    let neg = ctx.tm.slt(x, zero);
    let minus = ctx.tm.neg(x);
    ctx.tm.ite(neg, minus, x)
}

/// Does the instruction read the condition flags (a conditional branch, an IT block, an add
/// or subtract with carry, a shift through the carry)?  Only chooses where to cut.
fn reads_flags(op: &Op) -> bool {
    match op {
        Op::B { cond, .. } => *cond != Cond::Al,
        Op::It { .. } => true,
        Op::Dp { op, src, .. } => {
            matches!(op, DpOp::Adc | DpOp::Sbc) || matches!(src, Operand::Reg { shift: Shift::Rrx, .. })
        }
        _ => false,
    }
}

/// Does the instruction set the condition flags without reading them (a compare, a
/// flag-setting data-processing instruction other than with carry)?  Only chooses where to cut.
fn sets_flags(op: &Op) -> bool {
    matches!(op, Op::Dp { s: true, .. }) && !reads_flags(op)
}

/// Where to cut the code from `entry` (calls followed): the instructions where paths join
/// and the targets of backward jumps, each moved forward on its straight line to the first
/// instruction that sets the flags without reading them (the flags are not part of a cut's
/// state: there they are about to be set again).  None where the flow cannot be read.
fn cut_points(image: &Image, entry: u32) -> Option<Vec<u32>> {
    let mut succ: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut insns: HashMap<u32, (Op, u32)> = HashMap::new();
    let mut todo = vec![(entry, 0u8)];
    while let Some((a, it)) = todo.pop() {
        if succ.contains_key(&a) {
            continue;
        }
        if succ.len() >= MAX_INSNS || !image.segment_at(a).is_some_and(|s| s.exec) || image.is_data_in_code(a) {
            return None;
        }
        let bytes = image.read(a, 4).or_else(|| image.read(a, 2))?;
        let insn = decode(bytes, a, it != 0)?;
        let next = a.wrapping_add(insn.len as u32);
        let it_next = match insn.op {
            Op::It { mask, .. } => 4 - mask.trailing_zeros().min(3) as u8,
            _ => it.saturating_sub(1),
        };
        let conditional = it != 0;
        let mut out = Vec::new();
        match insn.op {
            Op::B { cond, target } => {
                out.push(target);
                if cond != Cond::Al || conditional {
                    out.push(next);
                }
            }
            Op::Cbz { target, .. } => out.extend([target, next]),
            Op::Bl { target } => out.extend([target & !1, next]),
            Op::Bx { rm: 14 } => {
                if conditional {
                    out.push(next);
                }
            }
            Op::LoadMulti { regs, .. } if regs >> 15 & 1 == 1 => {
                if conditional {
                    out.push(next);
                }
            }
            Op::Bx { .. } | Op::Blx { .. } | Op::TableBranch { .. } => return None,
            Op::Load { rt: 15, .. } => return None,
            Op::Dp { rd: Some(15), .. } => return None,
            _ => out.push(next),
        }
        for &s in &out {
            let s_it = if s == next { it_next } else { 0 };
            todo.push((s, s_it));
        }
        insns.insert(a, (insn.op, next));
        succ.insert(a, out);
    }
    let mut preds: HashMap<u32, usize> = HashMap::new();
    preds.insert(entry, 1);
    for s in succ.values().flatten() {
        *preds.entry(*s).or_default() += 1;
    }
    // Targets of backward edges (depth-first from the entry).
    let mut heads = BTreeSet::new();
    let mut state: HashMap<u32, u8> = HashMap::new();
    let mut stack: Vec<(u32, usize)> = vec![(entry, 0)];
    state.insert(entry, 1);
    while let Some(&mut (a, ref mut i)) = stack.last_mut() {
        let next = succ.get(&a).and_then(|s| s.get(*i)).copied();
        *i += 1;
        match next {
            Some(b) => match state.get(&b) {
                Some(1) => {
                    heads.insert(b);
                }
                Some(_) => {}
                None => {
                    state.insert(b, 1);
                    stack.push((b, 0));
                }
            },
            None => {
                state.insert(a, 2);
                stack.pop();
            }
        }
    }
    let mut cuts = BTreeSet::new();
    for (&a, &p) in &preds {
        if p < 2 && !heads.contains(&a) {
            continue;
        }
        // Forward to an instruction that sets the flags, on a straight line.
        let mut at = a;
        for _ in 0..8 {
            let Some((op, next)) = insns.get(&at) else { break };
            if sets_flags(op) {
                cuts.insert(at);
                break;
            }
            match succ.get(&at).map(|s| s.as_slice()) {
                Some([only]) if *only == *next => at = *next,
                // (A conditional branch: on to its fall-through, the taken way being a join
                // of its own.)
                Some([_, fall]) if *fall == *next && matches!(op, Op::B { .. }) => at = *next,
                _ => break,
            }
        }
    }
    cuts.remove(&entry);
    Some(cuts.into_iter().collect())
}

impl E<'_> {
    fn k32(&mut self, v: u64) -> T {
        self.ctx.tm.konst(32, v)
    }

    fn z64(&mut self, t: T) -> T {
        self.ctx.tm.zext(t, 64)
    }

    fn fresh_sym(&mut self, what: &str) -> T {
        self.nfresh += 1;
        let t = self.ctx.named_sym(&format!("e.{what}#{}", self.nfresh), 32);
        self.fresh.insert(t);
        t
    }

    /// Does `t` mention an unknown of a general state?
    fn mentions_fresh(&self, t: T) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if self.fresh.contains(&x) {
                return true;
            }
            stack.extend(crate::bv::Prover::children_of(self.ctx.tm.node(x)));
        }
        false
    }

    fn prove(&mut self, assumptions: &[T], goal: T) -> bool {
        if self.ctx.tm.is_true(goal) {
            return true;
        }
        let t0 = std::time::Instant::now();
        self.asked.0 += 1;
        // (A solver that fills up is renewed by `Prover::prove` itself.)
        let v = self.ctx.prove_in("euclid", assumptions, goal);
        self.asked.1 += t0.elapsed();
        if std::env::var_os("CVERIF_DEBUG_EUCLID_SLOW").is_some() {
            eprintln!(
                "euclid: question {} us {:?}: {}",
                t0.elapsed().as_micros(),
                matches!(v, Verdict::Proved),
                self.ctx.tm.show(goal).chars().take(160).collect::<String>()
            );
        }
        if std::env::var_os("CVERIF_DEBUG_EUCLID").is_some() && !matches!(v, Verdict::Proved) {
            eprintln!(
                "euclid: not proved: {}",
                self.ctx.tm.show(goal).chars().take(600).collect::<String>()
            );
        }
        matches!(v, Verdict::Proved)
    }

    /// A model of `assumptions`, if the solver finds one.
    fn model(&mut self, assumptions: &[T]) -> Option<Box<crate::term::Env>> {
        let f = self.ctx.tm.fals();
        match self.ctx.prove_in("euclid", assumptions, f) {
            Verdict::Refuted(env) => Some(env),
            _ => None,
        }
    }

    fn eval(&self, t: T, env: &crate::term::Env) -> u64 {
        self.ctx.tm.eval(t, env, &mut HashMap::new())
    }

    fn run(&mut self) -> Result<(), String> {
        let pre = self.domain();
        let start = State {
            pc: None,
            regs: self.regs0,
            fregs: self.fregs0,
            mem: Mem::default(),
            pre,
            roles: None,
            general: false,
            abstracted: false,
        };
        self.states(start)
    }

    /// The contract's domain: d != 0, and for the signed forms not `INT_MIN / -1`.
    fn domain(&mut self) -> Vec<T> {
        let mut pre = Vec::new();
        let zero = self.k32(0);
        let dz = self.ctx.tm.eq(self.d, zero);
        pre.push(self.ctx.tm.not(dz));
        if self.signed {
            let min = self.k32(0x8000_0000);
            let m1 = self.k32(0xffff_ffff);
            let a = self.ctx.tm.eq(self.n, min);
            let b = self.ctx.tm.eq(self.d, m1);
            let both = self.ctx.tm.and(a, b);
            pre.push(self.ctx.tm.not(both));
        }
        pre
    }

    /// Prove every state from `start` on.
    fn states(&mut self, start: State) -> Result<(), String> {
        let mut todo = vec![start];
        let mut seen: HashSet<String> = HashSet::new();
        let mut states = 0;
        while let Some(st) = todo.pop() {
            states += 1;
            if states > MAX_STATES {
                return Err("too many states".into());
            }
            self.ctx.check_deadline().map_err(|e| format!("{e:?}"))?;
            if std::env::var_os("CVERIF_DEBUG_EUCLID").is_some() {
                let r = st.roles.as_ref().map(|r| (r.rem, r.div, r.quo, r.s, r.k, r.m, r.s0));
                eprintln!("euclid: state at {:x?} general {} roles {r:?}", st.pc, st.general);
            }
            let t0 = std::time::Instant::now();
            let ends = self.explore(&st)?;
            self.asked.2 += t0.elapsed();
            for e in ends {
                self.accesses(&e)?;
                if e.ret {
                    self.ret(&st, &e)?;
                    continue;
                }
                let next = self.arrive(&st, &e)?;
                if next.abstracted {
                    let key = self.key(&next);
                    if !seen.insert(key) {
                        continue;
                    }
                }
                todo.push(next);
            }
        }
        Ok(())
    }

    /// What identifies a general state but for its unknowns.
    fn key(&self, st: &State) -> String {
        let r = st.roles.as_ref().expect("a general state has roles");
        let mut k = format!(
            "{:?} s{} k{} m{} s0{:#x} r{}{:?}{} ",
            st.pc, r.s, r.k, r.m, r.s0, r.rem, r.div, r.quo
        );
        for (i, &v) in st.regs.iter().enumerate() {
            if i != r.rem && i != r.quo && !self.fresh.contains(&v) {
                k.push_str(&format!("{i}:{v} "));
            }
        }
        // (The template's facts are about the state's own unknowns, and follow from the rest.)
        let mut pre: Vec<T> = st.pre.iter().copied().filter(|&t| !self.mentions_fresh(t)).collect();
        pre.sort_unstable();
        k.push_str(&format!("{pre:?}"));
        k
    }

    /// Every path from `st` to its next cut arrival or return.
    fn explore(&mut self, st: &State) -> Result<Vec<End>, String> {
        let mut out = Vec::new();
        self.ctx.decisions.clear();
        self.ctx.prover.renew();
        let image = self.image;
        let classify = |a: u32| {
            if image.segment_at(a & !1).is_some_and(|s| s.exec) {
                Callee::Internal
            } else {
                Callee::External(format!("{a:#x}"))
            }
        };
        loop {
            self.ctx.check_deadline().map_err(|e| format!("{e:?}"))?;
            self.paths += 1;
            if self.paths > MAX_PATHS {
                return Err("too many paths".into());
            }
            self.ctx.restart(&st.pre);
            self.ctx.hazards.clear();
            let at = st.pc.unwrap_or(self.entry);
            let mut m = Machine::new(&mut self.ctx, at, self.regs0);
            m.set_profile(image);
            m.cuts = self.cuts.clone();
            m.cut_stop = 1;
            m.accesses = Some(Vec::new());
            match st.pc {
                None => {
                    m.fregs = self.fregs0;
                }
                Some(h) => {
                    self.nfresh += 1;
                    let tag = format!("e.h{}", self.nfresh);
                    m.enter_generalised(&mut self.ctx, h, st.regs, st.mem.clone(), &tag);
                    m.fregs = st.fregs;
                    m.at_start = true;
                }
            }
            let r = m.run(&mut self.ctx, image, self.lr0, &classify);
            let (ret, cut) = match r {
                Ok(Exit::Return) => (true, 0),
                Ok(Exit::Cut(t)) => (false, t),
                Ok(Exit::Trap) => return Err("the code traps".into()),
                Ok(Exit::Hang) => return Err("the code stays in a loop for ever".into()),
                Ok(Exit::Call { name }) => return Err(format!("the code calls {name}")),
                Ok(Exit::Asm { name, .. }) => return Err(format!("the code executes {name}")),
                Err(Stop::Undefined) | Err(Stop::Halt) => return Err("the path stops".into()),
                Err(Stop::Unsupported(why) | Stop::Mismatch(why, _)) => return Err(why),
                Err(e) => return Err(format!("{e:?}")),
            };
            if !self.ctx.hazards.is_empty() {
                return Err("the code accesses its stack below the stack pointer".into());
            }
            if !m.mem.exposed.is_empty() || !m.plain_state() {
                return Err("a state the proof does not follow".into());
            }
            out.push(End {
                ret,
                at: cut,
                regs: m.regs,
                fregs: m.fregs,
                mem: m.mem.clone(),
                accesses: m.accesses.take().unwrap_or_default(),
                pc: self.ctx.pc.clone(),
            });
            if !self.ctx.next_path() {
                break;
            }
        }
        Ok(out)
    }

    /// The path accessed only its own stack frame and constants of the code.
    fn accesses(&mut self, e: &End) -> Result<(), String> {
        for &(a, size, write) in &e.accesses {
            if self.ctx.region(a).is_some() {
                continue;
            }
            if !write
                && (self.ctx.tm.as_const(a)).is_some_and(|c| self.image.read_const(c as u32, size as u32).is_some())
            {
                continue;
            }
            return Err("the code accesses memory outside its stack frame".into());
        }
        Ok(())
    }

    /// The roles of an exact state's registers: the remainder is N itself, the divisor
    /// `D << k`, the quotient register a constant; the level the smallest s with `N >> s < D`
    /// on its path.
    fn exact_roles(&mut self, st: &State) -> Option<Roles> {
        let pre = st.pre.clone();
        let env = self.model(&pre)?;
        let (nv, dv) = (self.eval(self.nn, &env), self.eval(self.dd, &env));
        let mut rem = None;
        for (i, &v) in st.regs.iter().enumerate().take(13) {
            if self.eval(v, &env) == nv {
                let g = self.ctx.tm.eq(v, self.nn);
                if self.prove(&pre, g) {
                    rem = Some(i);
                    break;
                }
            }
        }
        let rem = rem?;
        let mut div = None;
        for i in (0..13).filter(|&i| i != rem) {
            let v = self.eval(st.regs[i], &env);
            if dv == 0 || !v.is_multiple_of(dv) || !(v / dv).is_power_of_two() {
                continue;
            }
            let k = (v / dv).trailing_zeros();
            let shifted = self.shifted(self.dd, k);
            let g = self.ctx.tm.eq(st.regs[i], shifted);
            if self.prove(&pre, g) {
                div = Some((i, k));
                break;
            }
        }
        let (div, k) = div?;
        let quo = (0..13).find(|&i| i != rem && i != div && self.ctx.tm.as_const(st.regs[i]).is_some())?;
        let s0 = self.ctx.tm.as_const(st.regs[quo])? as u32;
        // The smallest level the path leaves the remainder below the divisor at.
        let mut lo = 0u32;
        let mut hi = 32u32;
        while lo < hi {
            let mid = (lo + hi) / 2;
            let g = self.below(self.nn, mid, self.dd);
            if self.prove(&pre, g) {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        let zero = self.k32(0);
        Some(Roles {
            rem,
            div: Some(div),
            quo,
            s: lo,
            k,
            m: 0,
            s0,
            x: self.nn,
            q: zero,
            dv: self.dd,
        })
    }

    /// `D << k` as the code computes it (32 bits).
    fn shifted(&mut self, v: T, k: u32) -> T {
        let kk = self.k32(k as u64);
        self.ctx.tm.shl(v, kk)
    }

    /// `x >> s < dv` (32 bits: x and the divisor are).
    fn below(&mut self, x: T, s: u32, dv: T) -> T {
        if s >= 32 {
            return self.ctx.tm.tru();
        }
        let sh = self.k32(s as u64);
        let top = self.ctx.tm.lshr(x, sh);
        self.ctx.tm.ult(top, dv)
    }

    /// The low `bits` bits of `t` (32 bits; all of it from 32 on).
    fn low(&mut self, t: T, bits: u32) -> T {
        if bits >= 32 {
            return t;
        }
        let m = self.k32((1u64 << bits) - 1);
        self.ctx.tm.and(t, m)
    }

    /// The marker bits `s0` shifted by `m` (32 bits).
    fn marker(&mut self, s0: u32, m: u32) -> T {
        let v = if m >= 32 { 0 } else { (s0 as u64) << m };
        self.k32(v & 0xffff_ffff)
    }

    /// `c dv << sh` in 64 bits, for the `bits` low bits of c: a sum of shifted copies of dv.
    fn c_times_d(&mut self, c: T, bits: u32, sh: u32, dv: T) -> T {
        let dd = self.z64(dv);
        let mut acc = self.ctx.tm.konst(64, 0);
        for b in 0..bits {
            let bit = self.ctx.tm.extract(c, b as u8, 1);
            let sh = self.ctx.tm.konst(64, (b + sh) as u64);
            let part = self.ctx.tm.shl(dd, sh);
            let zero = self.ctx.tm.konst(64, 0);
            let v = self.ctx.tm.ite(bit, part, zero);
            acc = self.ctx.tm.add(acc, v);
        }
        acc
    }

    /// The number of steps the path took from `r` to the quotient register's value `got`:
    /// `got = (s0 << (m + Δ)) | Q'` with `Q' >> Δ = Q`; and `Q'`.
    fn steps(&mut self, pc: &[T], r: &Roles, got: T, most: u32) -> Option<(u32, T)> {
        for delta in [1, 0, 2].into_iter().filter(|&d| d <= most) {
            let m1 = r.m + delta;
            let q1 = self.low(got, m1);
            let hi = self.marker(r.s0, m1);
            let whole = self.ctx.tm.or(hi, q1);
            let g1 = self.ctx.tm.eq(got, whole);
            let sh = self.k32(delta as u64);
            let up = self.ctx.tm.lshr(q1, sh);
            let g2 = self.ctx.tm.eq(up, r.q);
            let g = self.ctx.tm.and(g1, g2);
            if self.prove(pc, g) {
                return Some((delta, q1));
            }
        }
        None
    }

    /// The levels to try a state's roles at: its own for a general state; for an exact one
    /// every level from the smallest its path allows (`N >> s < D` holds at all of them, and
    /// the code's steps show which it works at).
    fn levels(&mut self, st: &State) -> Option<(Roles, Vec<u32>)> {
        match &st.roles {
            Some(r) => Some((r.clone(), vec![r.s])),
            None => {
                let r = self.exact_roles(st)?;
                let all = (r.s..=32).collect();
                Some((r, all))
            }
        }
    }

    /// The state at a cut arrival `e` from `st`.
    fn arrive(&mut self, st: &State, e: &End) -> Result<State, String> {
        if !e.mem.world.is_empty() {
            return Err("the code stores to memory".into());
        }
        let exact = State {
            pc: Some(e.at),
            regs: e.regs,
            fregs: e.fregs,
            mem: e.mem.clone(),
            pre: e.pc.clone(),
            roles: None,
            general: false,
            abstracted: false,
        };
        let Some((r0, levels)) = self.levels(st) else {
            // (An exact state without the roles of long division yet: exact again.)
            return if st.general {
                Err(format!("the path to {:#x} is no step of long division", e.at))
            } else {
                Ok(exact)
            };
        };
        // A step taken from the roles?
        let mut last = format!("the path to {:#x} is no step of long division", e.at);
        for s in levels {
            let r = Roles { s, ..r0.clone() };
            let most = MAX_DELTA.min(r.s);
            let step = self.steps(&e.pc, &r, e.regs[r.quo], most);
            match step {
                None | Some((0, _)) if !st.general => return Ok(exact),
                None => return Err(last),
                Some((delta, q1)) => match self.stepped(&r, &st.pre, e, delta, q1) {
                    Ok(next) => return Ok(next),
                    Err(why) => last = why,
                },
            }
        }
        Err(last)
    }

    /// The general state after `delta` steps from `r` to the arrival `e` (the quotient so far
    /// `q1`), proved to be one (see the module's documentation).
    fn stepped(&mut self, r: &Roles, st_pre: &[T], e: &End, delta: u32, q1: T) -> Result<State, String> {
        let s1 = r.s - delta;
        let pc = e.pc.clone();
        // The remainder: X' = X - c D 2^s1, no wrap; below D at level s1; N's low bits.  (In
        // whichever register: the last step may leave it in another.)
        let c = self.low(q1, delta);
        let cd = self.c_times_d(c, delta, s1, r.dv);
        let xw = self.z64(r.x);
        let order: Vec<usize> = std::iter::once(r.rem).chain((0..13).filter(|&i| i != r.rem)).collect();
        let mut rem = None;
        for i in order {
            if i == r.quo {
                continue;
            }
            let x1 = e.regs[i];
            let x1w = self.z64(x1);
            let sum = self.ctx.tm.add(x1w, cd);
            let g = self.ctx.tm.eq(sum, xw);
            if self.prove(&pc, g) {
                rem = Some(i);
                break;
            }
        }
        let Some(rem) = rem else {
            return Err(format!("at {:#x}: no register holds the step's remainder", e.at));
        };
        let x1 = e.regs[rem];
        let g = self.below(x1, s1, r.dv);
        if !self.prove(&pc, g) {
            return Err(format!("at {:#x}: the remainder is not below the divisor", e.at));
        }
        // (The low bits of X' below level s1 are N's: X has N's below level s >= s1, a fact,
        // and X' is X less a multiple of 2^s1.)
        // The divisor register, if one still holds it: the same as before, or found again.
        let same = r.div.filter(|&i| i != rem && e.regs[i] == self.shifted(r.dv, r.k));
        let mut div = same.map(|i| (i, r.k, e.regs[i]));
        let env = match div {
            Some(_) => None,
            None => self.model(&pc),
        };
        let dv = env.as_ref().map_or(0, |env| self.eval(r.dv, env));
        let order: Vec<usize> = (r.div.into_iter())
            .chain((0..13).filter(|&i| Some(i) != r.div))
            .collect();
        for i in order.into_iter().filter(|&i| div.is_none() && i != rem && i != r.quo) {
            let Some(env) = &env else { break };
            let v = self.eval(e.regs[i], env);
            if dv == 0 || !v.is_multiple_of(dv) || !(v / dv).is_power_of_two() {
                continue;
            }
            let k = (v / dv).trailing_zeros();
            let shifted = self.shifted(r.dv, k);
            let g = self.ctx.tm.eq(e.regs[i], shifted);
            if self.prove(&pc, g) {
                div = Some((i, k, shifted));
                break;
            }
        }
        if !e.mem.private.is_empty() {
            return Err("the code stores to memory".into());
        }
        // No step left: the state as the path left it (its facts hold the template's), which
        // keeps whatever the code has already made of the quotient and the remainder.
        if s1 == 0 {
            return Ok(State {
                pc: Some(e.at),
                regs: e.regs,
                fregs: e.fregs,
                mem: e.mem.clone(),
                pre: pc,
                roles: Some(Roles {
                    rem,
                    div: div.map(|d| d.0),
                    quo: r.quo,
                    s: 0,
                    k: div.map_or(0, |d| d.1),
                    m: r.m + delta,
                    s0: r.s0,
                    x: x1,
                    q: q1,
                    dv: r.dv,
                }),
                general: true,
                abstracted: false,
            });
        }
        // The general state: fresh X and Q with their facts.
        let x = self.fresh_sym("x");
        let q = self.fresh_sym("q");
        // (Once no marker bit is left, the bits of Q are bounded by the level instead of the
        // steps taken: `m <= 32 - s` as long as the first level was at most 32, so the bound is
        // weaker, and the states of every way into the same step are one.)
        let (mut m1, mut s0) = (r.m + delta, r.s0);
        if m1 >= 32 || (s0 as u64) << m1 & 0xffff_ffff == 0 {
            if m1 > 32 - s1 {
                return Err(format!("at {:#x}: more steps than levels", e.at));
            }
            (m1, s0) = (32 - s1, 0);
        }
        // (The other registers the path computed from unknowns are unknowns, but for copies
        // of the remainder.)
        let mut regs = e.regs;
        for i in (0..15).filter(|&i| i != rem && i != r.quo && div.is_none_or(|d| d.0 != i)) {
            if regs[i] == x1 {
                regs[i] = x;
            } else if self.mentions_fresh(regs[i]) {
                regs[i] = self.fresh_sym(&format!("r{i}"));
            }
        }
        regs[rem] = x;
        let hi = self.marker(s0, m1);
        regs[r.quo] = self.ctx.tm.or(hi, q);
        if let Some((i, k, _)) = div {
            regs[i] = self.shifted(self.delta, k);
        }
        // The facts: the domain, the signs of the inputs where the path fixes them, the
        // divisor register not wrapping round, and the template's.  (Not the rest of the
        // path's facts about the inputs, which would make the states of every way into the
        // steps different: a state's facts only weaken what is known.)
        let mut pre = self.domain();
        let zero = self.k32(0);
        let dz = self.ctx.tm.eq(self.delta, zero);
        pre.push(self.ctx.tm.not(dz));
        if self.signed {
            // (Both non-negative: where the code divides without the magnitudes' signs.)
            let zero = self.k32(0);
            let or = self.ctx.tm.or(self.n, self.d);
            let neg = self.ctx.tm.slt(or, zero);
            let f = self.ctx.tm.not(neg);
            if st_pre.contains(&f) || self.prove(&pc, f) {
                pre.push(f);
            }
        }
        if let Some((_, k, _)) = div {
            let fits = |e: &mut Self, v: T| {
                let dw = e.z64(v);
                let sh = e.ctx.tm.konst(64, k as u64);
                let wide = e.ctx.tm.shl(dw, sh);
                let top = e.ctx.tm.konst(64, 1 << 32);
                e.ctx.tm.ult(wide, top)
            };
            let (was, now) = (fits(self, r.dv), fits(self, self.delta));
            if st_pre.contains(&was) || self.prove(&pc, was) {
                pre.push(now);
            }
        }
        let (a, b) = (self.low(x, s1), self.low(self.nu, s1));
        pre.push(self.ctx.tm.eq(a, b));
        let (xw, nw) = (self.z64(x), self.z64(self.nu));
        pre.push(self.ctx.tm.ule(xw, nw));
        pre.push(self.below(x, s1, self.delta));
        if m1 < 32 {
            let lim = self.k32(1u64 << m1);
            pre.push(self.ctx.tm.ult(q, lim));
        }
        let mut fregs = e.fregs;
        for (i, f) in fregs.iter_mut().enumerate() {
            if self.mentions_fresh(*f) {
                *f = self.fresh_sym(&format!("s{i}"));
            }
        }
        Ok(State {
            pc: Some(e.at),
            regs,
            fregs,
            mem: e.mem.clone(),
            pre,
            roles: Some(Roles {
                rem,
                div: div.map(|d| d.0),
                quo: r.quo,
                s: s1,
                k: div.map_or(0, |d| d.1),
                m: m1,
                s0,
                x,
                q,
                dv: self.delta,
            }),
            general: true,
            abstracted: true,
        })
    }

    /// The contract at a return from `st`.
    fn ret(&mut self, st: &State, e: &End) -> Result<(), String> {
        let (r0, levels) = self.levels(st).ok_or("a return before any step of long division")?;
        let mut last = String::new();
        for s in levels.into_iter().filter(|&s| s <= MAX_DELTA + 1) {
            match self.returned(&Roles { s, ..r0.clone() }, e) {
                Ok(()) => return Ok(()),
                Err(why) => last = why,
            }
        }
        Err(if last.is_empty() {
            format!("{} steps of long division left at the return", r0.s)
        } else {
            last
        })
    }

    /// The contract at a return `e` from a state of roles `roles`.
    fn returned(&mut self, roles: &Roles, e: &End) -> Result<(), String> {
        let pc = e.pc.clone();
        // Registers the callee keeps.
        let mut keep: Vec<(T, T, String)> = vec![(e.regs[13], self.sp0, "the stack pointer".into())];
        for i in 4..12 {
            keep.push((e.regs[i], self.regs0[i], format!("r{i}")));
        }
        if !crate::thumb::exec::fp_absent(self.image) {
            for i in 16..32 {
                keep.push((e.fregs[i], self.fregs0[i], format!("s{i}")));
            }
        }
        for (got, want, what) in keep {
            if got != want {
                let g = self.ctx.tm.eq(got, want);
                if !self.prove(&pc, g) {
                    return Err(format!("{what} is not kept"));
                }
            }
        }
        if !e.mem.world.is_empty() {
            return Err("the code stores to memory".into());
        }
        // The quotient, unsigned.
        let s = roles.s;
        let r0 = e.regs[0];
        let zero = self.k32(0);
        let sign = if self.signed {
            let x = self.ctx.tm.xor(self.n, self.d);
            Some(self.ctx.tm.slt(x, zero))
        } else {
            None
        };
        let u = match sign {
            Some(neg) => {
                let minus = self.ctx.tm.neg(r0);
                self.ctx.tm.ite(neg, minus, r0)
            }
            None => r0,
        };
        let sh = self.k32(s as u64);
        let up = self.ctx.tm.lshr(u, sh);
        let g = self.ctx.tm.eq(up, roles.q);
        if !self.prove(&pc, g) {
            return Err("the value returned is not the quotient".into());
        }
        // The remainder R = X - c D: no wrap, below D.
        let c = self.low(u, s);
        let cd = self.c_times_d(c, s, 0, roles.dv);
        let xw = self.z64(roles.x);
        let fits = self.ctx.tm.ule(cd, xw);
        let rr = self.ctx.tm.sub(xw, cd);
        let dw = self.z64(roles.dv);
        let lt = self.ctx.tm.ult(rr, dw);
        let g = self.ctx.tm.and(fits, lt);
        if !self.prove(&pc, g) {
            return Err("the value returned is not the quotient (the remainder is not below the divisor)".into());
        }
        if self.rem {
            let r32 = self.ctx.tm.trunc(rr, 32);
            let want = if self.signed {
                let neg = self.ctx.tm.slt(self.n, zero);
                let minus = self.ctx.tm.neg(r32);
                self.ctx.tm.ite(neg, minus, r32)
            } else {
                r32
            };
            let g = self.ctx.tm.eq(e.regs[1], want);
            if !self.prove(&pc, g) {
                return Err("r1 at the return is not the remainder".into());
            }
        }
        Ok(())
    }
}
