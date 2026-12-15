//! 64-bit division routines (`__aeabi_uldivmod`, `__aeabi_ldivmod`), proved by their code
//! against the quotient and the remainder.
//!
//! # The contract
//!
//! Inputs: the dividend n in r1:r0 and the divisor d in r3:r2 (64-bit, unknown), memory
//! unknown.  Domain: d != 0, and for the signed form not `INT64_MIN / -1` (C leaves both
//! undefined, C11 6.5.5p5-6: no caller's division asks anything of the routine there).  The
//! routine returns, to the caller's link register with the stack pointer, r4-r11 and (with a
//! floating-point unit) s16-s31 as at entry, the quotient `q = n / d` in r1:r0 and the
//! remainder `r = n % d` in r3:r2 (C's division: unsigned, or signed truncating towards zero),
//! and it accesses no memory but its own stack frame (below the entry stack pointer) and
//! constants of the image (read-only segments: a table of `__clzsi2`).  As for every function
//! (`verify::verify_function`), the stack pointer is not within `FRAME_SPAN` of either end of
//! the address space.
//!
//! Unsigned, q and r are the quotient and remainder exactly where `n = q d + r` as integers
//! and `r < d` (the division theorem).  Signed, with n, d, q, r read as signed values, exactly
//! where `n = q d + r`, `|r| < |d|` and r is 0 or has the sign of n (C11 6.5.5p6).  The signed
//! form is proved case by case of the signs of n and d (each case is every input with those
//! signs: the high words are a constant sign bit and an unknown of 31 bits; a negative n is
//! two cases, `INT64_MIN` as constant words and every other n), each with a budget of its
//! own, with the magnitudes `|n|`, `|d|` in place of n and d below, and at a return
//! `|n| = Q |d| + R` for `Q = ±q`, `R = ±r` modulo 2^64 as the signs say (see `ret_signed`),
//! which gives `n = q d + r`.
//!
//! # The proof
//!
//! The code is run from its entry with every input unknown and the domain as path condition,
//! following its calls into code of the image, forking at every branch (`explore`).  While a
//! run finds its paths, the quotient of a divide instruction is an unknown of its own
//! (`Ctx::opaque_div`): each path then covers every execution its conditions allow whatever
//! the quotients are, so the paths cover every execution; the quotients are then put back
//! into each path's terms (substitution), which makes them exact.  At every return the
//! registers the callee keeps are proved equal to their entry values, every access of every
//! path is proved to be in the frame or in a read-only segment, and the relation above is
//! proved.
//!
//! **Normalized long division.** At a direct return from the unsigned entry, `digits`
//! can prove the relation by constructing the quotient and remainder one digit at a
//! time using the exact divide instructions. This check uses path literals to justify
//! each correction and requires term equality for all four result words. Other returns
//! use the general proof below.
//!
//! **Views.**  Every state carries a *view* of the division so far: terms Q and X (and a
//! scale `S = 2^s`) such that `n S = Q d + X` as integers on every execution that reaches the
//! state.  At the entry `S = 1, Q = 0, X = n`.  A path from a state with view V1 to a state (or
//! return) with view V2 *carries* the view when, on every input of its path condition,
//! `n S2 - Q2 d - X2 = λ (n S1 - Q1 d - X1)` with `λ = S2 / S1`: then the relation of V1 gives
//! that of V2.  That identity is proved as one of polynomials (`poly`): each term's exact
//! integer value is a polynomial over atoms, so the products the code forms (a quotient digit
//! times the divisor, with `umull` or `mul` and `mls`) are the same monomials on both sides;
//! what is left over is asked of the solver (`Conv::zero_with`).  At a return the view
//! `(S = 1, Q = q, X = r)` is required, with `r < d` proved by the solver: the contract.
//!
//! **Loops.**  Loops are cut at the targets of the backward edges (`loop_heads`: only a choice).
//! An arrival at a cut is the *base* of an instance of the loop, with a template guessed from
//! one iteration run from it (`roles`, `guesses`; the guesses are checked on a few models of
//! the arrival, and are only guesses):
//!
//! * T1, shifting the divisor right (compiler_builtins' `u64_div_rem`): a register
//!   `mask = 1 << j` and a register pair `ds = d << j` for an exponent j that goes down by one
//!   an iteration, a pair X (the remainder) and a register Q (the quotient so far, with a fixed
//!   high word H): view `n = (Q + H 2^32) d + X`; facts `j < 32`, `j <= j0`, `d << j` loses no
//!   bit, `X / 2 < ds`, Q zero at and below bit j; optional facts (kept where they hold at the
//!   base and after every step, Houdini): `d <= X`, `X < 2^63`, `ds < 2^63`, and that the
//!   sign of `X - ds` says how they compare.
//! * T2, shifting the dividend left (libgcc's `__udivmoddi4` without a divide instruction): a
//!   counter `i = k - κ` (κ the iteration count), a fixed pair `y = d << (k - 1)`, a pair r
//!   holding the partial remainder above bit κ and the quotient bits below it, and the quotient
//!   so far q0 in the frame: with `B = r mod 2^κ`, view `n 2^κ = (q0 2^κ + B 2^k) d + (r - B)`;
//!   facts `κ < k`, `r / 2 < y`, y zero below bit κ.
//!
//! The registers of the general state are the template's functions of a fresh variable (j or
//! κ) and fresh unknowns for those it leaves free; its facts are the base's path condition and
//! the template's facts.  Base: the arrival's registers are the general state's at the
//! variable's start, the facts hold there and the path carries the view to the template's.
//! Step: from the general state every path back to the head is in the general state at the
//! next value of the variable (registers, facts) and carries the view; it stores nothing and
//! leaves the floating-point registers alone.  By induction every arrival at the head on every
//! execution is in the general state for some value of the variable, with its view's relation
//! true; the facts bound the variable (`j < 32`, `κ < k <= 64`) and every step moves it one
//! way, so the loop ends.  The paths out of the general state are explored as any (to a
//! return or another loop), and where a path's condition fixes the variable (a counter that
//! reached zero), the view is taken at that value (`solved`).
//!
//! Every rule above is sufficient, not necessary: what is not proved (another shape of loop,
//! a residual the solver does not prove, a budget) leaves the routine unproved.

mod digits;

use super::poly::{Conv, Fail, Poly};
use crate::image::Image;
use crate::sym::{Ctx, Limits, Mem, Stop};
use crate::term::{Node, T};
use crate::thumb::decode::{Cond, Op, decode};
use crate::thumb::exec::{Callee, Exit, Machine};
use std::collections::HashMap;

/// Most paths in all, states, and instances of loops.
const MAX_PATHS: usize = 1500;
const MAX_STATES: usize = 200;
/// Most instructions of the code read to find its loops.
const MAX_INSNS: usize = 4096;
/// Most splits of a path condition for one check (see `poly::Fail::Split`).
const MAX_SPLITS: u32 = 64;
/// Most guesses of an invariant tried at one loop.
const MAX_GUESSES: usize = 24;

/// How `step_facts` says that a register taken as fixed is changed by an iteration (its
/// number follows).
const CHANGED: &str = "a register taken as fixed is changed: r";

/// The name `explore_paths` gives a call of a routine in `E::clz`.
const CLZ_CALL: &str = "div64.clz";

fn debug() -> bool {
    std::env::var_os("CVERIF_DEBUG_DIV64").is_some()
}

/// A part `c * value(t) * 2^value(e)` of a view.
#[derive(Clone, Copy, Debug)]
struct Part {
    t: T,
    e: Option<T>,
    c: i128,
}

/// What a state says of the division so far, its *view*: `n S = Q d + X` (as integers) on
/// every execution that reaches the state, with `S = 2^s` (1 where s is None) and Q and X sums
/// of parts.  Not told to the solver: carried from state to state by identities of
/// polynomials (see the module's documentation).
#[derive(Clone, Debug)]
struct View {
    s: Option<T>,
    q: Vec<Part>,
    x: Vec<Part>,
}

/// How a register of a loop changes with the iteration count κ (see `Inst`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    /// As at the base.
    Fixed,
    /// The base value shifted right by κ (32 bits).
    Shr,
    /// The low word of a pair (with the register given as the high word) shifted right by κ
    /// as one 64-bit value.
    PairLo(usize),
    PairHi,
    /// The base value less κ.
    Dec,
    /// Any value: an unknown of the general state.
    Free,
}

/// What a loop is guessed to keep (see the module's documentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tpl {
    /// Shifting the divisor right: `mask = 1 << j` and the pair `ds = d << j` move right a bit
    /// an iteration, the remainder X (a pair) loses `ds` where it can and the quotient
    /// register gains `mask`: `n = (Q + H 2^32) d + X`, `X < 2 ds`, Q zero at and below bit j.
    T1 {
        mask: usize,
        ds: (usize, usize),
        x: (usize, usize),
        q: usize,
        qhi: Option<usize>,
    },
    /// Shifting the dividend left (libgcc's `__udivmoddi4` without a divide instruction): a
    /// counter i from k down, a fixed `y = d << (k - 1)`, and one pair r holding the partial
    /// remainder above bit κ and the quotient bits below: with `B = r mod 2^κ`,
    /// `n 2^κ = (q0 2^κ + B 2^k) d + (r - B)`, `r - B < 2 y`, y zero below bit κ, κ < k.
    T2 {
        ctr: usize,
        r: (usize, usize),
        y: (usize, usize),
        q0: (T, T),
    },
}

/// The roles of a loop's registers, and the pairs of registers that shift right as one.
/// The roles of the registers, the pairs that shift right, and the paths of the probe back
/// to the head (see `roles`).
type Roles = ([Role; 16], Vec<(usize, usize)>, Vec<(Vec<T>, [T; 16])>);

#[derive(Clone)]
struct Inst {
    head: u32,
    base: [T; 16],
    roles: [Role; 16],
    tpl: Tpl,
    /// Which of the template's optional facts the invariant has (see `facts`).
    keep: Vec<bool>,
    /// The value of the instance's variable at the base: the exponent j of `mask` for T1
    /// (which goes down by one an iteration), 0 for T2 (the iteration count, going up).
    v0: T,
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
    view: View,
    /// A general state of a loop: its instance and iteration count.
    inst: Option<(usize, T)>,
}

/// What `run_from` has left to do: a state whose paths are to be followed (those found
/// already with it), or an arrival from a state at the head of a loop.
enum Item {
    State(State, Option<Vec<End>>),
    Arrival(Box<State>, End),
}

struct End {
    /// The normalized unsigned digit proof discharged the arithmetic on this return.
    digits: bool,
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
    heads: Vec<u32>,
    regs0: [T; 16],
    fregs0: [T; 32],
    lr0: T,
    sp0: T,
    n: T,
    d: T,
    /// The dividend and divisor of the division the code does, in the views (see `View`):
    /// n and d, or for the signed form their magnitudes in the case at hand (`signs`).
    ng: T,
    dg: T,
    /// For the signed form, the case of the signs of n and d (negative) being proved.
    signs: (bool, bool),
    insts: Vec<Inst>,
    /// Routines the code calls that are proved to count the leading zeros of r1:r0 (see
    /// `clz_routine`): their calls are taken for the count.
    clz: Vec<u32>,
    nfresh: u32,
    paths: usize,
    splits: u32,
    /// The work budget (of each case of the signs, for the signed form).
    work: u64,
}

/// Is the code at `addr` proved to meet the 64-bit division contract (see the module's
/// documentation)?  `signed`: C's signed division.
pub(crate) fn prove(
    image: &Image,
    addr: u32,
    signed: bool,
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
    let (heads, calls, insns) = loop_heads(image, entry).ok_or("code whose control flow cannot be read")?;
    let key = key(image, entry, signed, work, &insns);
    let failed = FAILED.get_or_init(Default::default);
    if let Some(why) = key.as_ref().and_then(|k| failed.lock().unwrap().get(k).cloned()) {
        if std::env::var_os("CVERIF_DEBUG_QUALIFY").is_some() || debug() {
            eprintln!("div64 {addr:#x} signed {signed}: {why} (as the same code before)");
        }
        return Err(why);
    }
    let (r, clocked) = crate::timing::clocked(|| prove_code(image, addr, signed, work, heads, calls, deadline));
    if !clocked && let (Err(why), Some(k)) = (&r, key) {
        failed.lock().unwrap().insert(k, why.clone());
    }
    r
}

/// `prove` for the routine at `addr`, its loop heads and calls found.
fn prove_code(
    image: &Image,
    addr: u32,
    signed: bool,
    work: u64,
    heads: Vec<u32>,
    calls: Vec<u32>,
    deadline: Option<std::time::Instant>,
) -> Result<(), String> {
    let entry = addr & !1;
    let _prof = crate::workprof::begin();
    let mut ctx = Ctx::new(Limits {
        max_depth: 64,
        max_steps: 20_000,
        ..Limits::default()
    });
    ctx.merge = std::env::var_os("CVERIF_DIV64_MERGE").is_some();
    ctx.set_budget(work, ctx.max_terms, deadline);
    // (The bytes of memory that is not written are the image's: a table of constants read
    // at an address that is not a constant, as `__clzsi2` reads one.)
    ctx.prover.rom = (image.segments.iter())
        .filter(|s| !s.writable)
        .map(|s| (s.addr, s.data.clone()))
        .collect();
    let mut regs0 = [0 as T; 16];
    for (i, r) in regs0.iter_mut().enumerate().take(13) {
        *r = ctx.named_sym(&format!("l.r{i}"), 32);
    }
    regs0[13] = ctx.private_base("SP0");
    regs0[14] = ctx.named_sym("l.lr", 32);
    regs0[15] = ctx.tm.konst(32, 0);
    let fregs0 = std::array::from_fn(|i| ctx.named_sym(&format!("l.s{i}"), 32));
    let n = ctx.tm.concat(regs0[1], regs0[0]);
    let d = ctx.tm.concat(regs0[3], regs0[2]);
    let mut e = E {
        ctx,
        image,
        entry,
        signed,
        heads,
        regs0,
        fregs0,
        lr0: regs0[14],
        sp0: regs0[13],
        n,
        d,
        ng: n,
        dg: d,
        signs: (false, false),
        insts: Vec::new(),
        clz: Vec::new(),
        nfresh: 0,
        paths: 0,
        splits: 0,
        work,
    };
    let t0 = std::time::Instant::now();
    for c in calls {
        if e.clz_routine(c) {
            e.clz.push(c);
        }
    }
    let r = e.run();
    if std::env::var_os("CVERIF_DEBUG_QUALIFY").is_some() || debug() {
        eprintln!(
            "div64 {addr:#x} signed {signed}: {r:?} ({} ms, work {}, {} paths, terms {}, counters {:?})",
            t0.elapsed().as_millis(),
            e.ctx.work(),
            e.paths,
            e.ctx.tm.len(),
            e.ctx.prover.counters(),
        );
    }
    r
}

/// What `loop_heads` finds: loop heads, routines called, instructions (address, length).
type Flow = (Vec<u32>, Vec<u32>, Vec<(u32, u8)>);

/// The targets of the backward edges of the control flow from `entry` (calls followed):
/// where loops are cut (only a choice); the routines called; and every instruction reached
/// (address and length).  None where the flow cannot be read.
fn loop_heads(image: &Image, entry: u32) -> Option<Flow> {
    let mut succ: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut insns: Vec<(u32, u8)> = Vec::new();
    // (Instructions inside an IT block: a run cut there would lose the block's condition.)
    let mut in_it = std::collections::HashSet::new();
    let mut calls: Vec<u32> = Vec::new();
    let mut todo = vec![(entry, 0u8)];
    while let Some((a, it)) = todo.pop() {
        if it != 0 {
            in_it.insert(a);
        }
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
            Op::Bl { target } => {
                if !calls.contains(&(target & !1)) {
                    calls.push(target & !1);
                }
                out.extend([target & !1, next])
            }
            // (A return, or a jump through a register loaded from the stack: the end of a
            // path here; the run finds where it goes.)
            Op::Bx { .. } | Op::Load { rt: 15, .. } => {
                if conditional {
                    out.push(next);
                }
            }
            Op::LoadMulti { regs, .. } if regs >> 15 & 1 == 1 => {
                if conditional {
                    out.push(next);
                }
            }
            Op::Blx { .. } | Op::TableBranch { .. } => return None,
            Op::Dp { rd: Some(15), .. } => return None,
            _ => out.push(next),
        }
        for &s in &out {
            let s_it = if s == next { it_next } else { 0 };
            todo.push((s, s_it));
        }
        succ.insert(a, out);
        insns.push((a, insn.len));
    }
    let mut heads = Vec::new();
    let mut state: HashMap<u32, u8> = HashMap::new();
    let mut stack: Vec<(u32, usize)> = vec![(entry, 0)];
    state.insert(entry, 1);
    while let Some(&mut (a, ref mut i)) = stack.last_mut() {
        let next = succ.get(&a).and_then(|s| s.get(*i)).copied();
        *i += 1;
        match next {
            Some(b) => match state.get(&b) {
                Some(1) => {
                    if !heads.contains(&b) {
                        heads.push(b);
                    }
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
    heads.sort_unstable();
    if heads.iter().any(|h| in_it.contains(h)) {
        return None;
    }
    calls.sort_unstable();
    insns.sort_unstable();
    Some((heads, calls, insns))
}

/// Bytes past the last instruction of a routine that its key holds (see `key`): constants
/// it reads after its code (a table of `__clzsi2`).
const KEY_SLACK: u32 = 256;

/// What a run of `prove` for the routine at `entry` is told of the image, the routine's
/// code taken relative to its entry: the contract and budget, the core, and every
/// instruction reached (its offset from the entry and its bytes) with the bytes from the
/// lowest of them to `KEY_SLACK` past the highest (the constants it reads with them).  See
/// `FAILED`.
fn key(image: &Image, entry: u32, signed: bool, work: u64, insns: &[(u32, u8)]) -> Option<Vec<u8>> {
    let mut k = Vec::new();
    k.extend(format!("{signed} {work} {:?} {}|", image.profile, image.hard_float).bytes());
    for &(a, len) in insns {
        k.extend(a.wrapping_sub(entry).to_le_bytes());
        k.extend(image.read(a, len as u32)?);
    }
    let lo = insns.first()?.0;
    let (last, len) = *insns.last()?;
    let seg = image.segment_at(lo)?;
    let end = (seg.addr as u64 + seg.data.len() as u64).min(last as u64 + len as u64 + KEY_SLACK as u64);
    if (end as u32) < lo || image.segment_at(last).map(|s| s.addr) != Some(seg.addr) {
        return None;
    }
    k.extend(lo.wrapping_sub(entry).to_le_bytes());
    k.extend(image.read(lo, end as u32 - lo)?);
    Some(k)
}

/// Routines `prove` did not prove, for the rest of the process, by their `key`: a routine
/// with the same code at another address (the same library routine linked into each image
/// of a test suite) is not tried again, and is not proved.  Only failures are kept, so this
/// never makes a routine proved: a routine is proved only by a run of its own on its image.
/// What a kept failure can do is keep a proof from a routine whose run would have gone
/// otherwise, which the run of the same instructions and constants at another address does
/// not: the run follows the code relative to where it is (branches, calls, loads of
/// constants by `pc` are relative to the instruction), and the budget is the same.  (Where
/// it would anyway, a constant of the code used as an absolute address, the worst a kept
/// failure does is withhold a proof: it never gives one.)
static FAILED: std::sync::OnceLock<std::sync::Mutex<HashMap<Vec<u8>, String>>> = std::sync::OnceLock::new();

/// The value of `t` under `env`.
fn val(ctx: &Ctx, t: T, env: &crate::term::Env) -> u64 {
    ctx.tm.eval(t, env, &mut HashMap::new())
}

impl E<'_> {
    fn k32(&mut self, v: u64) -> T {
        self.ctx.tm.konst(32, v)
    }

    fn fresh(&mut self, what: &str, w: u8) -> T {
        self.nfresh += 1;
        self.ctx.named_sym(&format!("l.{what}#{}", self.nfresh), w)
    }

    fn prove(&mut self, pc: &[T], goal: T) -> bool {
        if self.ctx.tm.is_true(goal) {
            return true;
        }
        let mut pc = pc.to_vec();
        pc.extend(super::poly::quotient_facts(&mut self.ctx, goal));
        let v = self.ctx.prove_in("div64", &pc, goal);
        if debug() && !matches!(v, crate::bv::Verdict::Proved) {
            eprintln!(
                "div64: not proved ({}): {}",
                if matches!(v, crate::bv::Verdict::Unknown) {
                    "unknown"
                } else {
                    "refuted"
                },
                self.ctx.tm.show(goal).chars().take(400).collect::<String>()
            );
        }
        matches!(v, crate::bv::Verdict::Proved)
    }

    /// A model of `pc`, if the solver finds one.
    fn model(&mut self, pc: &[T]) -> Option<Box<crate::term::Env>> {
        let f = self.ctx.tm.fals();
        match self.ctx.prove_in("div64", pc, f) {
            crate::bv::Verdict::Refuted(env) => Some(env),
            _ => None,
        }
    }

    fn pair(&mut self, regs: &[T; 16], (lo, hi): (usize, usize)) -> T {
        self.ctx.tm.concat(regs[hi], regs[lo])
    }

    /// The contract's domain: d != 0, and for the signed form not `INT64_MIN / -1`.
    fn domain(&mut self) -> Vec<T> {
        let mut pre = Vec::new();
        let zero = self.ctx.tm.konst(64, 0);
        let dz = self.ctx.tm.eq(self.d, zero);
        pre.push(self.ctx.tm.not(dz));
        // The stack is not at the very bottom or top of the address space (as for every
        // function, see `verify::verify_function`): no address in the frame is null or wraps.
        let floor = self.ctx.tm.konst(32, 2 * super::FRAME_SPAN as u64);
        let ceil = self
            .ctx
            .tm
            .konst(32, (super::FRAME_SPAN as u64).wrapping_neg() & 0xffff_ffff);
        pre.push(self.ctx.tm.ule(floor, self.sp0));
        pre.push(self.ctx.tm.ule(self.sp0, ceil));
        if self.signed {
            let min = self.ctx.tm.konst(64, 1 << 63);
            let m1 = self.ctx.tm.konst(64, u64::MAX);
            let a = self.ctx.tm.eq(self.n, min);
            let b = self.ctx.tm.eq(self.d, m1);
            let both = self.ctx.tm.and(a, b);
            pre.push(self.ctx.tm.not(both));
        }
        pre
    }

    fn run(&mut self) -> Result<(), String> {
        if !self.signed {
            let pre = self.domain();
            return self.run_from(pre);
        }
        // Signed: each case of the signs of n and d, the division the code does being that
        // of their magnitudes.
        // (In each case the high words are their sign bit, a constant, and an unknown of 31
        // bits: the case is every input with those signs, and the code's sign tests and
        // masks fold away.  A negative n is two cases: `INT64_MIN`, the one n whose
        // magnitude is 2^63, as constant words, and every other, whose magnitude is below
        // 2^63, which a loop's invariant may need.)
        let h1 = self.ctx.named_sym("l.r1.low", 31);
        let h3 = self.ctx.named_sym("l.r3.low", 31);
        let r0 = self.regs0[0];
        let min = self.ctx.tm.konst(64, 1 << 63);
        for (sn, sd, is_min) in [
            (false, false, false),
            (false, true, false),
            (true, false, false),
            (true, false, true),
            (true, true, false),
            (true, true, true),
        ] {
            for (r, low, neg) in [(1, h1, sn), (3, h3, sd)] {
                let top = self.ctx.tm.konst(1, neg as u64);
                self.regs0[r] = self.ctx.tm.concat(top, low);
            }
            self.regs0[0] = r0;
            if is_min {
                self.regs0[0] = self.k32(0);
                self.regs0[1] = self.k32(1 << 31);
            }
            self.n = self.ctx.tm.concat(self.regs0[1], self.regs0[0]);
            self.d = self.ctx.tm.concat(self.regs0[3], self.regs0[2]);
            let mut pre = self.domain();
            if sn && !is_min {
                let m = self.ctx.tm.eq(self.n, min);
                pre.push(self.ctx.tm.not(m));
            }
            self.signs = (sn, sd);
            // (Each case is a division of magnitudes, as the unsigned form's, with a budget
            // of its own.)
            let (base, mt) = (self.ctx.work(), self.ctx.max_terms);
            self.ctx
                .set_budget(base.saturating_add(self.work), mt, self.ctx.deadline);
            self.ng = if sn { self.ctx.tm.neg(self.n) } else { self.n };
            self.dg = if sd { self.ctx.tm.neg(self.d) } else { self.d };
            self.run_from(pre)?;
        }
        Ok(())
    }

    /// `run` from the entry with the facts `pre`.
    fn run_from(&mut self, pre: Vec<T>) -> Result<(), String> {
        let view = View {
            s: None,
            q: Vec::new(),
            x: vec![Part {
                t: self.ng,
                e: None,
                c: 1,
            }],
        };
        let start = State {
            pc: None,
            regs: self.regs0,
            fregs: self.fregs0,
            mem: Mem::default(),
            pre,
            view,
            inst: None,
        };
        // (Depth first: an arrival at a loop is made a state of its own, and that state's
        // paths are followed, before the next arrival's: where some path fails, it is found
        // before the loops of every other path are proved.)
        let mut todo = vec![Item::State(start, None)];
        let mut states = 0;
        while let Some(item) = todo.pop() {
            let (st, known) = match item {
                Item::State(st, known) => (st, known),
                Item::Arrival(from, e) => {
                    let (next, ends) = self.base(&from, &e)?;
                    todo.push(Item::State(next, ends));
                    continue;
                }
            };
            states += 1;
            if states > MAX_STATES {
                return Err("too many states".into());
            }
            self.ctx.check_deadline().map_err(|e| format!("{e:?}"))?;
            if debug() {
                eprintln!(
                    "div64: state at {:x?} inst {:?} (work {})",
                    st.pc,
                    st.inst.map(|i| i.0),
                    self.ctx.work()
                );
            }
            let ends = match known {
                Some(e) => e,
                None => self.explore(&st)?,
            };
            for e in ends {
                self.accesses(&e)?;
                if e.ret {
                    self.ret(&st, &e)?;
                    continue;
                }
                if let Some((i, kappa)) = st.inst
                    && self.insts[i].head == e.at
                {
                    self.step(&st, i, kappa, &e)?;
                    continue;
                }
                todo.push(Item::Arrival(Box::new(st.clone()), e));
            }
        }
        Ok(())
    }

    /// Every path from `st` to its next cut arrival or return.  (The quotients of divide
    /// instructions are unknowns while the paths are found: each path then covers every
    /// execution its conditions allow whatever the quotients are, so the paths cover every
    /// execution, and their conditions are cheap to decide; the quotients are then put back
    /// into each path's terms, which makes them exact.)
    fn explore(&mut self, st: &State) -> Result<Vec<End>, String> {
        self.ctx.opaque_div = Some(Vec::new());
        let r = self.explore_paths(st);
        let tab = self.ctx.opaque_div.take().unwrap_or_default();
        let mut ends = r?;
        if !self.signed && st.pc.is_none() && !tab.is_empty() {
            for e in ends.iter_mut().filter(|e| e.ret) {
                e.digits = digits::matches(&mut self.ctx.tm, &self.regs0, &tab, &e.pc, &e.regs);
            }
            if debug() {
                eprintln!(
                    "digit: matched {} of {}",
                    ends.iter().filter(|e| e.digits).count(),
                    ends.len()
                );
            }
        }
        let mut map: HashMap<T, T> = HashMap::new();
        for &(q, a, b) in &tab {
            let mut memo = HashMap::new();
            let a = self.ctx.tm.subst(a, &map, &mut memo);
            let b = self.ctx.tm.subst(b, &map, &mut memo);
            let v = self.ctx.tm.udiv(a, b);
            map.insert(q, v);
        }
        if !map.is_empty() {
            for e in ends.iter_mut() {
                let mut memo = HashMap::new();
                for r in e.regs.iter_mut().chain(e.fregs.iter_mut()).chain(e.pc.iter_mut()) {
                    *r = self.ctx.tm.subst(*r, &map, &mut memo);
                }
                for a in e.accesses.iter_mut() {
                    a.0 = self.ctx.tm.subst(a.0, &map, &mut memo);
                }
                // (Memory a path wrote: its values, and addresses.)
                for log in e.mem.private.values_mut().chain(std::iter::once(&mut e.mem.world)) {
                    for w in log.iter_mut() {
                        w.addr = self.ctx.tm.subst(w.addr, &map, &mut memo);
                        w.val = self.ctx.tm.subst(w.val, &map, &mut memo);
                    }
                }
            }
        }
        Ok(ends)
    }

    fn explore_paths(&mut self, st: &State) -> Result<Vec<End>, String> {
        let mut out = Vec::new();
        self.ctx.decisions.clear();
        self.ctx.prover.renew();
        let image = self.image;
        let clz = self.clz.clone();
        let classify = |a: u32| {
            if clz.contains(&(a & !1)) {
                Callee::External(CLZ_CALL.into())
            } else if image.segment_at(a & !1).is_some_and(|s| s.exec) {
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
            m.cuts = self.heads.clone();
            m.cut_stop = 1;
            m.accesses = Some(Vec::new());
            match st.pc {
                None => m.fregs = self.fregs0,
                Some(h) => {
                    self.nfresh += 1;
                    let tag = format!("l.h{}", self.nfresh);
                    m.enter_generalised(&mut self.ctx, h, st.regs, st.mem.clone(), &tag);
                    m.fregs = st.fregs;
                    m.at_start = true;
                }
            }
            let r = loop {
                let r = m.run(&mut self.ctx, image, self.lr0, &classify);
                // A call of a routine proved to count leading zeros, of a value the path
                // shows is not zero: the count (`clz_routine`).
                if let Ok(Exit::Call { name }) = &r
                    && name == CLZ_CALL
                {
                    let arg = self.ctx.tm.concat(m.regs[1], m.regs[0]);
                    let z = self.ctx.tm.konst(64, 0);
                    let isz = self.ctx.tm.eq(arg, z);
                    let nz = self.ctx.tm.not(isz);
                    if !self.ctx.implied(nz) {
                        return Err("the code counts the leading zeros of a value that may be zero".into());
                    }
                    let c = self.ctx.tm.clz(arg);
                    let v = self.ctx.tm.trunc(c, 32);
                    self.nfresh += 1;
                    m.finish_call(&mut self.ctx, 9000 + self.nfresh as usize, Some(v), None);
                    continue;
                }
                break r;
            };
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
                digits: false,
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

    /// Is the routine at `at` proved to count the leading zeros of the 64-bit value r1:r0
    /// (libgcc's `__clzdi2`), for every non-zero value: on every path from its entry with r1:r0
    /// unknown and not zero (and the stack where every function has it), it returns to its
    /// caller with r0 the count, the stack pointer and r4-r11 as at entry, having accessed only
    /// its own frame and read-only data and stored nothing elsewhere?  Then a call of it with a
    /// value not zero leaves r0 the count, the registers a callee may change unknown and memory
    /// as it was (`Machine::finish_call`), which is how `explore_paths` takes it.  (Its name is
    /// not looked at: every routine the code calls is tried.)
    fn clz_routine(&mut self, at: u32) -> bool {
        let arg = self.ctx.tm.concat(self.regs0[1], self.regs0[0]);
        let z = self.ctx.tm.konst(64, 0);
        let isz = self.ctx.tm.eq(arg, z);
        let mut pre = vec![self.ctx.tm.not(isz)];
        let floor = self.ctx.tm.konst(32, 2 * super::FRAME_SPAN as u64);
        let ceil = self
            .ctx
            .tm
            .konst(32, (super::FRAME_SPAN as u64).wrapping_neg() & 0xffff_ffff);
        pre.push(self.ctx.tm.ule(floor, self.sp0));
        pre.push(self.ctx.tm.ule(self.sp0, ceil));
        let c = self.ctx.tm.clz(arg);
        let want = self.ctx.tm.trunc(c, 32);
        let image = self.image;
        let classify = |a: u32| {
            if image.segment_at(a & !1).is_some_and(|s| s.exec) {
                Callee::Internal
            } else {
                Callee::External(format!("{a:#x}"))
            }
        };
        self.ctx.decisions.clear();
        self.ctx.prover.renew();
        let mut ends = Vec::new();
        for _ in 0..64 {
            self.ctx.restart(&pre);
            self.ctx.hazards.clear();
            let mut m = Machine::new(&mut self.ctx, at, self.regs0);
            m.set_profile(image);
            m.accesses = Some(Vec::new());
            m.fregs = self.fregs0;
            let r = m.run(&mut self.ctx, image, self.lr0, &classify);
            if !matches!(r, Ok(Exit::Return))
                || !self.ctx.hazards.is_empty()
                || !m.mem.exposed.is_empty()
                || !m.plain_state()
            {
                return false;
            }
            ends.push(End {
                digits: false,
                ret: true,
                at: 0,
                regs: m.regs,
                fregs: m.fregs,
                mem: m.mem.clone(),
                accesses: m.accesses.take().unwrap_or_default(),
                pc: self.ctx.pc.clone(),
            });
            if !self.ctx.next_path() {
                for e in &ends {
                    if self.accesses(e).is_err() {
                        return false;
                    }
                    let mut goals = vec![self.ctx.tm.eq(e.regs[0], want), self.ctx.tm.eq(e.regs[13], self.sp0)];
                    for i in 4..12 {
                        goals.push(self.ctx.tm.eq(e.regs[i], self.regs0[i]));
                    }
                    for g in goals {
                        if !self.prove(&e.pc, g) {
                            return false;
                        }
                    }
                }
                if debug() {
                    eprintln!("div64: {at:#x} counts leading zeros");
                }
                return true;
            }
        }
        false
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
            // (A read at an address that is not a constant, proved inside a segment of the
            // image that is not written: a table of constants, as `__clzsi2` reads.)
            if !write && self.in_constants(&e.pc, a, size) {
                continue;
            }
            if debug() {
                eprintln!(
                    "div64: access outside the frame: {} size {size} write {write}",
                    self.ctx.tm.show(a).chars().take(300).collect::<String>()
                );
            }
            return Err("the code accesses memory outside its stack frame".into());
        }
        if !e.mem.world.is_empty() {
            return Err("the code stores to memory".into());
        }
        Ok(())
    }

    /// Is the read of `size` bytes at `a` inside one read-only segment of the image, on every
    /// input of `pc`?  (The segment is the one a model of `pc` reads in; then proved.)
    fn in_constants(&mut self, pc: &[T], a: T, size: u8) -> bool {
        let Some(env) = self.model(pc) else { return false };
        let at = val(&self.ctx, a, &env) as u32;
        let Some(seg) = self
            .image
            .segments
            .iter()
            .find(|s| !s.writable && s.addr <= at && (at as u64) < s.addr as u64 + s.data.len() as u64)
        else {
            return false;
        };
        let (lo, hi) = (seg.addr as u64, seg.addr as u64 + seg.data.len() as u64);
        if hi > u32::MAX as u64 || hi < size as u64 {
            return false;
        }
        let lo_t = self.ctx.tm.konst(32, lo);
        let top = self.ctx.tm.konst(32, hi - size as u64);
        let a1 = self.ctx.tm.ule(lo_t, a);
        let a2 = self.ctx.tm.ule(a, top);
        let g = self.ctx.tm.and(a1, a2);
        self.prove(pc, g)
    }

    /// The polynomial of a view's parts.
    fn parts_poly(cv: &mut Conv, parts: &[Part]) -> Result<Poly, Fail> {
        let ovf = || Fail::No("overflow".into());
        let mut acc = Poly::default();
        for p in parts {
            let mut x = cv.poly(p.t)?;
            if let Some(e) = p.e {
                let p2 = cv.pow2(e)?;
                x = x.mul(&p2).ok_or_else(ovf)?;
            }
            let x = x.scale_int(p.c).ok_or_else(ovf)?;
            acc = acc.add(&x).ok_or_else(ovf)?;
        }
        Ok(acc)
    }

    /// On every input of `pc`, if `n S1 = Q1 d + X1` then `n S2 = Q2 d + X2`: as the identity
    /// of polynomials `n S2 - Q2 d - X2 = λ (n S1 - Q1 d - X1)` with `λ = S2 / S1` (a power
    /// of two; `n S1 - Q1 d - X1` is then zero, so is λ times it).  Where the polynomials
    /// leave something over, it is asked of the solver (`Conv::zero_with`), the path
    /// condition split where a value depends on a condition it does not decide.
    fn transport(&mut self, pc: Vec<T>, from: &View, to: &View) -> Result<(), String> {
        let (n, d) = (self.ng, self.dg);
        self.splits = 0;
        // (A solver with no circuit of earlier questions, see `Prover::renew`: the questions of
        // one return or step, asked of terms of their own, are cheaper so.)
        self.ctx.prover.renew();
        let mut todo = vec![pc];
        while let Some(pc) = todo.pop() {
            let mut cv = Conv::new(&mut self.ctx, pc.clone());
            let r = (|| -> Result<bool, Fail> {
                let ovf = || Fail::No("overflow".into());
                let pn = cv.poly(n)?;
                let pd = cv.poly(d)?;
                let side = |cv: &mut Conv, v: &View| -> Result<(Poly, Poly), Fail> {
                    let s = match v.s {
                        Some(s) => cv.pow2(s)?,
                        None => Poly::konst(1),
                    };
                    let q = Self::parts_poly(cv, &v.q)?;
                    let x = Self::parts_poly(cv, &v.x)?;
                    let g = s
                        .mul(&pn)
                        .and_then(|a| q.mul(&pd).and_then(|b| a.sub(&b)))
                        .and_then(|a| a.sub(&x))
                        .ok_or_else(ovf)?;
                    Ok((s, g))
                };
                let (s1, g1) = side(&mut cv, from)?;
                let (s2, g2) = side(&mut cv, to)?;
                let inv = s1
                    .inverse_pow2()
                    .ok_or_else(|| Fail::No("a scale that is not a power of two".into()))?;
                let lambda = s2.mul(&inv).ok_or_else(ovf)?;
                let res = g2.sub(&lambda.mul(&g1).ok_or_else(ovf)?).ok_or_else(ovf)?;
                if debug() && !res.is_zero() {
                    eprintln!("div64: residual {res:?}");
                    for p in to.q.iter().chain(&to.x) {
                        let pp = cv.poly(p.t);
                        eprintln!(
                            "    to part {} (e {:?}, c {}) = {pp:?}",
                            cv.ctx.tm.show(p.t).chars().take(300).collect::<String>(),
                            p.e.map(|e| cv.ctx.tm.show(e)),
                            p.c
                        );
                    }
                }
                // (The divisor's atoms as coefficients: its words, or what the path condition
                // says they are.)
                let coef: Vec<T> = (pd.atoms())
                    .filter_map(|a| match a {
                        super::poly::Atom::Term(t) => Some(t),
                        _ => None,
                    })
                    .collect();
                cv.zero_with(&res, &coef)
            })();
            match r {
                Ok(true) => {}
                Ok(false) => return Err("the quotient and remainder are not carried".into()),
                Err(Fail::Split(c)) => {
                    self.splits += 1;
                    if self.splits > MAX_SPLITS {
                        return Err("too many cases".into());
                    }
                    let nc = self.ctx.tm.not(c);
                    let mut a = pc.clone();
                    a.push(c);
                    let mut b = pc;
                    b.push(nc);
                    todo.push(a);
                    todo.push(b);
                }
                Err(Fail::No(why)) => return Err(why),
            }
        }
        Ok(())
    }

    /// The contract at a return `e` from `st`.
    fn ret(&mut self, st: &State, e: &End) -> Result<(), String> {
        let pc = e.pc.clone();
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
        if e.digits {
            return Ok(());
        }
        let q = self.ctx.tm.concat(e.regs[1], e.regs[0]);
        let r = self.ctx.tm.concat(e.regs[3], e.regs[2]);
        if self.signed {
            return self.ret_signed(st, e, q, r);
        }
        let lt = self.ctx.tm.ult(r, self.d);
        if !self.prove(&pc, lt) {
            return Err("the remainder returned is not below the divisor".into());
        }
        let to = View {
            s: None,
            q: vec![Part { t: q, e: None, c: 1 }],
            x: vec![Part { t: r, e: None, c: 1 }],
        };
        let (pc, from) = self.solved(st, pc);
        self.transport(pc, &from, &to)
    }

    /// The signed contract at a return `e` from `st` with quotient `q` and remainder `r`, in
    /// the case `signs` of the signs of n and d (see `run`): with q, r read as signed values,
    /// r is zero or has the sign of n, `|r| < |d|`, and `n = q d + r`, which with the two
    /// conditions is C's truncating division (C11 6.5.5p6).
    ///
    /// With `Q = -q` (modulo 2^64) where exactly one of n and d is negative, else q, and
    /// `R = -r` where n is, else r, read as unsigned values, it is proved that r is zero or
    /// has n's sign, that `R < |d|`, and that `|n| = Q |d| + R` as integers (the view
    /// `(S = 1, Q, R)` carried).  Then `Q <= |n| / |d| <= 2^63`, and `Q = 2^63` only for
    /// `|n| = 2^63, |d| = 1`, which with n's and d's signs equal is `INT64_MIN / -1`, outside
    /// the domain; so the signed reading of q, congruent to `±Q`, is `±Q` (in `[-2^63, 0]`
    /// where negated, in `[0, 2^63)` where not), and likewise r is `±R` (`R < |d| <= 2^63`).
    /// Multiplying `|n| = Q |d| + R` by n's sign gives `n = q d + r`.
    fn ret_signed(&mut self, st: &State, e: &End, q: T, r: T) -> Result<(), String> {
        let pc = e.pc.clone();
        let (sn, sd) = self.signs;
        let z = self.ctx.tm.konst(64, 0);
        let rz = self.ctx.tm.eq(r, z);
        let rneg = self.ctx.tm.slt(r, z);
        let same = if sn { rneg } else { self.ctx.tm.not(rneg) };
        let sign_ok = self.ctx.tm.or(rz, same);
        if !self.prove(&pc, sign_ok) {
            return Err("the remainder returned does not have the dividend's sign".into());
        }
        let ra = if sn { self.ctx.tm.neg(r) } else { r };
        let lt = self.ctx.tm.ult(ra, self.dg);
        if !self.prove(&pc, lt) {
            if !sn {
                return Err("the remainder returned is not below the divisor".into());
            }
            // Moving the negation to the divisor can avoid a carry chain
            // through a shifted subtraction. Keep the sign proof, work
            // budget and deadline when starting the alternative circuit.
            self.ctx.prover.renew();
            let bounded = negated_remainder_bound(&mut self.ctx.tm, r, rz, self.dg);
            let mut facts = pc.clone();
            facts.push(sign_ok);
            if !self.prove(&facts, bounded) {
                return Err("the remainder returned is not below the divisor".into());
            }
        }
        let qa = if sn != sd { self.ctx.tm.neg(q) } else { q };
        let (pc, from) = self.solved(st, pc);
        let to = View {
            s: None,
            q: vec![Part { t: qa, e: None, c: 1 }],
            x: vec![Part { t: ra, e: None, c: 1 }],
        };
        self.transport(pc, &from, &to)
    }

    /// Where the path condition fixes the iteration count of a general state (a linear
    /// equation in it), the state's view with the count replaced by its value, which the path
    /// condition then also says.
    fn solved(&mut self, st: &State, pc: Vec<T>) -> (Vec<T>, View) {
        let Some((_, kappa)) = st.inst else {
            return (pc, st.view.clone());
        };
        for &c in &pc {
            let Node::Eq(a, b) = *self.ctx.tm.node(c) else { continue };
            if self.ctx.tm.width(a) != 32 {
                continue;
            }
            let diff = self.ctx.tm.sub(a, b);
            let (ts, k) = self.ctx.tm.linear(diff);
            let Some(&(_, ck)) = ts.iter().find(|x| x.0 == kappa) else {
                continue;
            };
            if ck != 1 && ck != 0xffff_ffff {
                continue;
            }
            // kappa * ck + rest + k == 0
            let rest: Vec<(T, u64)> = ts.iter().copied().filter(|x| x.0 != kappa).collect();
            let rest = self.ctx.tm.mk_sum(32, rest, k);
            let v = if ck == 1 { self.ctx.tm.neg(rest) } else { rest };
            let map: HashMap<T, T> = [(kappa, v)].into();
            let mut memo = HashMap::new();
            let mut sub = |tm: &mut crate::term::Terms, t: T| tm.subst(t, &map, &mut memo);
            let mut view = st.view.clone();
            view.s = view.s.map(|s| sub(&mut self.ctx.tm, s));
            for p in view.q.iter_mut().chain(view.x.iter_mut()) {
                p.t = sub(&mut self.ctx.tm, p.t);
                p.e = p.e.map(|e| sub(&mut self.ctx.tm, e));
            }
            return (pc, view);
        }
        (pc, st.view.clone())
    }

    // ----- loops ------------------------------------------------------------------------

    /// The iteration count at the instance's variable `v`.
    fn count(&mut self, inst: &Inst, v: T) -> T {
        match inst.tpl {
            Tpl::T1 { .. } => self.ctx.tm.sub(inst.v0, v),
            Tpl::T2 { .. } => v,
        }
    }

    /// The instance's variable after one more iteration than at `v`.
    fn next_var(&mut self, inst: &Inst, v: T) -> T {
        match inst.tpl {
            Tpl::T1 { .. } => self.ctx.tm.add_const(v, 0xffff_ffff),
            Tpl::T2 { .. } => self.ctx.tm.add_const(v, 1),
        }
    }

    /// The registers of instance `inst` at its variable `v`, the free ones `free`.
    fn regs_at(&mut self, inst: &Inst, v: T, free: &[T; 16]) -> [T; 16] {
        let kappa = self.count(inst, v);
        let mut regs = inst.base;
        for i in 0..16 {
            regs[i] = match inst.roles[i] {
                Role::Fixed => inst.base[i],
                Role::Shr => self.ctx.tm.lshr(inst.base[i], kappa),
                Role::Dec => self.ctx.tm.sub(inst.base[i], kappa),
                Role::Free => free[i],
                Role::PairLo(hi) => {
                    let v = self.ctx.tm.concat(inst.base[hi], inst.base[i]);
                    let k64 = self.ctx.tm.zext(kappa, 64);
                    let s = self.ctx.tm.lshr(v, k64);
                    self.ctx.tm.extract(s, 0, 32)
                }
                Role::PairHi => {
                    let lo = (0..16).find(|&j| inst.roles[j] == Role::PairLo(i)).expect("a pair");
                    let v = self.ctx.tm.concat(inst.base[i], inst.base[lo]);
                    let k64 = self.ctx.tm.zext(kappa, 64);
                    let s = self.ctx.tm.lshr(v, k64);
                    self.ctx.tm.extract(s, 32, 32)
                }
            };
        }
        // T1: `mask = 1 << j` and `ds = d << j`, in terms of j itself.
        if let Tpl::T1 { mask, ds, .. } = inst.tpl {
            let one = self.k32(1);
            regs[mask] = self.ctx.tm.shl(one, v);
            let j64 = self.ctx.tm.zext(v, 64);
            let dv = self.ctx.tm.shl(self.dg, j64);
            regs[ds.0] = self.ctx.tm.extract(dv, 0, 32);
            regs[ds.1] = self.ctx.tm.extract(dv, 32, 32);
        }
        regs
    }

    /// `(1 << kappa) - 1`, 64 bits.
    fn low_mask64(&mut self, kappa: T) -> T {
        let one = self.ctx.tm.konst(64, 1);
        let k = self.ctx.tm.zext(kappa, 64);
        let p = self.ctx.tm.shl(one, k);
        self.ctx.tm.add_const(p, u64::MAX)
    }

    /// The facts of the instance at count `kappa` with registers `regs`: those of its
    /// template, and the optional ones it keeps (see `facts_all`).
    fn facts(&mut self, inst: &Inst, kappa: T, regs: &[T; 16]) -> Vec<T> {
        let (mut out, opt) = self.facts_all(inst, kappa, regs);
        out.extend(opt.into_iter().zip(&inst.keep).filter(|x| *x.1).map(|x| x.0));
        out
    }

    /// The facts of the template at count `kappa` with registers `regs`, and its optional
    /// facts (kept where they hold at the base and after every step: Houdini).
    fn facts_all(&mut self, inst: &Inst, kappa: T, regs: &[T; 16]) -> (Vec<T>, Vec<T>) {
        let mut out = Vec::new();
        let mut opt = Vec::new();
        match inst.tpl {
            Tpl::T1 { mask, ds, x, q, .. } => {
                let m = regs[mask];
                let z = self.k32(0);
                let lim = self.k32(32);
                out.push(self.ctx.tm.ult(kappa, lim));
                out.push(self.ctx.tm.ule(kappa, inst.v0));
                // (`d << j` does not lose bits.)
                let j64 = self.ctx.tm.zext(kappa, 64);
                let dj = self.ctx.tm.shl(self.dg, j64);
                let back = self.ctx.tm.lshr(dj, j64);
                out.push(self.ctx.tm.eq(back, self.dg));
                let xv = self.pair(regs, x);
                let dsv = self.pair(regs, ds);
                let one = self.ctx.tm.konst(64, 1);
                let half = self.ctx.tm.lshr(xv, one);
                out.push(self.ctx.tm.ult(half, dsv));
                let m2 = self.ctx.tm.scale(m, 2);
                let below = self.ctx.tm.add_const(m2, 0xffff_ffff);
                let a = self.ctx.tm.and(regs[q], below);
                out.push(self.ctx.tm.eq(a, z));
                // (Optional: the remainder not below the divisor, a loop that ends where it
                // falls below; the remainder and the shifted divisor below 2^63.)
                opt.push(self.ctx.tm.ule(self.dg, xv));
                let top = self.ctx.tm.konst(64, 1 << 63);
                opt.push(self.ctx.tm.ult(xv, top));
                opt.push(self.ctx.tm.ult(dsv, top));
                // (The sign of `X - ds` says how they compare: a loop that tests it.)
                let diff = self.ctx.tm.sub(xv, dsv);
                let z64 = self.ctx.tm.konst(64, 0);
                let neg = self.ctx.tm.slt(diff, z64);
                let below = self.ctx.tm.ult(xv, dsv);
                opt.push(self.ctx.tm.eq(neg, below));
            }
            Tpl::T2 { ctr, r, y, .. } => {
                let i0 = inst.base[ctr];
                out.push(self.ctx.tm.ult(kappa, i0));
                // (`r < 2 y`: with y zero below bit κ and the quotient bits below it, the same
                // as `r - B < 2 y`.)
                let rv = self.pair(regs, r);
                let yv = self.pair(regs, y);
                let lm = self.low_mask64(kappa);
                let one = self.ctx.tm.konst(64, 1);
                let half = self.ctx.tm.lshr(rv, one);
                out.push(self.ctx.tm.ult(half, yv));
                let a = self.ctx.tm.and(yv, lm);
                let z = self.ctx.tm.konst(64, 0);
                out.push(self.ctx.tm.eq(a, z));
            }
        }
        (out, opt)
    }

    /// The view of the instance at count `kappa` with registers `regs`.
    fn view_at(&mut self, inst: &Inst, kappa: T, regs: &[T; 16]) -> View {
        match inst.tpl {
            Tpl::T1 { x, q, qhi, .. } => {
                let mut qs = vec![Part {
                    t: regs[q],
                    e: None,
                    c: 1,
                }];
                if let Some(h) = qhi {
                    let k = self.k32(32);
                    qs.push(Part {
                        t: regs[h],
                        e: Some(k),
                        c: 1,
                    });
                }
                let xv = self.pair(regs, x);
                View {
                    s: None,
                    q: qs,
                    x: vec![Part { t: xv, e: None, c: 1 }],
                }
            }
            Tpl::T2 { ctr, r, q0, .. } => {
                let i0 = inst.base[ctr];
                let rv = self.pair(regs, r);
                let lm = self.low_mask64(kappa);
                let b = self.ctx.tm.and(rv, lm);
                let q0v = self.ctx.tm.concat(q0.1, q0.0);
                View {
                    s: Some(kappa),
                    q: vec![
                        Part {
                            t: q0v,
                            e: Some(kappa),
                            c: 1,
                        },
                        Part {
                            t: b,
                            e: Some(i0),
                            c: 1,
                        },
                    ],
                    x: vec![Part { t: rv, e: None, c: 1 }, Part { t: b, e: None, c: -1 }],
                }
            }
        }
    }

    /// The roles of the registers of a loop from the arrival `e` at its head: from one run of
    /// every path from the arrival back to the head.  None where no path comes back.
    fn roles(&mut self, e: &End, from: &State) -> Result<Option<Roles>, String> {
        let probe = State {
            pc: Some(e.at),
            regs: e.regs,
            fregs: e.fregs,
            mem: e.mem.clone(),
            pre: e.pc.clone(),
            view: from.view.clone(),
            inst: None,
        };
        let ends = self.explore(&probe)?;
        let back: Vec<&End> = ends.iter().filter(|a| !a.ret && a.at == e.at).collect();
        if back.is_empty() {
            return Ok(None);
        }
        let base = e.regs;
        let mut roles = [Role::Free; 16];
        for i in 0..15 {
            if back.iter().all(|a| a.regs[i] == base[i]) {
                roles[i] = Role::Fixed;
            }
        }
        let one = self.k32(1);
        let shr: Vec<T> = (0..16).map(|i| self.ctx.tm.lshr(base[i], one)).collect();
        let dec: Vec<T> = (0..16).map(|i| self.ctx.tm.sub(base[i], one)).collect();
        let is = |me: &mut Self, i: usize, want: T| {
            back.iter().all(|a| {
                let g = me.ctx.tm.eq(a.regs[i], want);
                a.regs[i] == want || me.prove(&a.pc, g)
            })
        };
        let open: Vec<usize> = (0..13).filter(|&i| roles[i] == Role::Free).collect();
        let shr_ok: Vec<usize> = open.iter().copied().filter(|&i| is(self, i, shr[i])).collect();
        // Pairs: a high word shifted right, its low word taking the bit it loses.  (Every
        // pair that does so on these paths: which one the loop shifts is for the guesses.)
        let mut pairs = Vec::new();
        for &hi in &shr_ok {
            for &lo in &open {
                if lo == hi {
                    continue;
                }
                let v = self.ctx.tm.concat(base[hi], base[lo]);
                let one64 = self.ctx.tm.konst(64, 1);
                let s = self.ctx.tm.lshr(v, one64);
                let want = self.ctx.tm.extract(s, 0, 32);
                if is(self, lo, want) {
                    pairs.push((lo, hi));
                }
            }
        }
        // (A counter that is 1 is also its own half: a counter, which a template of a
        // shifting mask accepts too.)
        for &i in &open {
            if is(self, i, dec[i]) {
                roles[i] = Role::Dec;
            } else if shr_ok.contains(&i) {
                roles[i] = Role::Shr;
            }
        }
        if back.iter().any(|a| a.fregs != e.fregs) {
            return Err("a loop changes the floating-point registers".into());
        }
        let back = back.into_iter().map(|a| (a.pc.clone(), a.regs)).collect();
        Ok(Some((roles, pairs, back)))
    }

    /// The guesses of a template for the loop at the arrival `e` (roles `roles`), the most
    /// likely first: those whose facts and view hold on a model of the arrival.
    fn guesses(
        &mut self,
        e: &End,
        roles: &[Role; 16],
        pairs: &[(usize, usize)],
        back: &[(Vec<T>, [T; 16])],
    ) -> Vec<(Tpl, [Role; 16])> {
        // (On a few models of the arrival, each one with another dividend than the ones
        // before: a guess must hold on all.)
        let mut pc = e.pc.clone();
        let mut out: Option<Vec<(Tpl, [Role; 16])>> = None;
        // (Guesses that do not hold again after the probe's iteration on a model: tried last.)
        let mut late: Vec<Tpl> = Vec::new();
        for _ in 0..3 {
            let Some(env) = self.model(&pc) else { break };
            let got = self.guesses_on(&env, e, roles, pairs);
            if let Some((_, regs)) = back
                .iter()
                .find(|a| a.0.iter().all(|&c| val(&self.ctx, c, &env) & 1 == 1))
            {
                for g in &got {
                    if !late.contains(&g.0) && !self.again(&env, regs, g.0) {
                        late.push(g.0);
                    }
                }
            }
            if debug() {
                eprintln!(
                    "div64: {} guesses on this model: {:?}",
                    got.len(),
                    got.iter().map(|g| g.0).collect::<Vec<_>>()
                );
            }
            out = Some(match out {
                None => got,
                Some(o) => o.into_iter().filter(|g| got.iter().any(|h| h.0 == g.0)).collect(),
            });
            let nv = val(&self.ctx, self.n, &env);
            let k = self.ctx.tm.konst(64, nv);
            let same = self.ctx.tm.eq(self.n, k);
            pc.push(self.ctx.tm.not(same));
        }
        let mut out = out.unwrap_or_default();
        // (The likeliest first: registers the probe saw change in the roles of values that
        // change, a quotient so far that is not a register's value at entry.)
        let regs0 = self.regs0;
        let tm = &self.ctx.tm;
        let odd = |t: T| regs0[..15].contains(&t) || matches!(tm.node(t), Node::Load(..));
        let score = |g: &(Tpl, [Role; 16])| -> u32 {
            let moved = |i: usize| match roles[i] {
                Role::Free => 0,
                Role::Fixed => 2,
                _ => 1,
            };
            match g.0 {
                Tpl::T1 { x, q, qhi, .. } => moved(x.0) + moved(x.1) + moved(q) + u32::from(qhi.is_some()),
                Tpl::T2 { r, q0, .. } => moved(r.0) + moved(r.1) + 2 * u32::from(odd(q0.0) || odd(q0.1)),
            }
        };
        out.sort_by_key(|g| (late.contains(&g.0), score(g)));
        out.truncate(MAX_GUESSES);
        out
    }

    /// Does the T1 guess `tpl` hold of the registers `regs` one iteration on, on the model
    /// `env` (the mask a power of two, `ds = d * mask`, Q zero at and below the mask's bit,
    /// `X / 2 < ds`, `n = Q d + X`)?  Only an order of the guesses: T2 guesses are not looked at.
    fn again(&self, env: &crate::term::Env, regs: &[T; 16], tpl: Tpl) -> bool {
        let Tpl::T1 { mask, ds, x, q, qhi } = tpl else {
            return true;
        };
        let r = |i: usize| val(&self.ctx, regs[i], env) as u128;
        let rp = |(lo, hi): (usize, usize)| r(hi) << 32 | r(lo);
        let (nv, dv) = (
            val(&self.ctx, self.ng, env) as u128,
            val(&self.ctx, self.dg, env) as u128,
        );
        let mv = r(mask);
        let qq = r(q) + qhi.map_or(0, |h| r(h) << 32);
        mv.is_power_of_two()
            && rp(ds) == dv * mv
            && r(q) & (2 * mv - 1) == 0
            && rp(x) / 2 < rp(ds)
            && qq.checked_mul(dv).and_then(|p| p.checked_add(rp(x))) == Some(nv)
    }

    /// The guesses that hold on the model `env` (see `guesses`).
    fn guesses_on(
        &mut self,
        env: &crate::term::Env,
        e: &End,
        roles: &[Role; 16],
        pairs: &[(usize, usize)],
    ) -> Vec<(Tpl, [Role; 16])> {
        let v = |me: &Self, t: T| val(&me.ctx, t, env) as u128;
        let (nv, dv) = (v(self, self.ng), v(self, self.dg));
        // (A register one iteration from the base left alone may be one the loop changes: the
        // registers taken as fixed are candidates too, made free where chosen.)
        let free: Vec<usize> = (0..13).collect();
        let fixed: Vec<usize> = (0..13).filter(|&i| roles[i] == Role::Fixed).collect();
        let regs = e.regs;
        let r = |me: &Self, i: usize| v(me, regs[i]);
        let rp = |me: &Self, (lo, hi): (usize, usize)| r(me, hi) << 32 | r(me, lo);
        let mut out = Vec::new();
        if debug() {
            eprintln!(
                "div64: model n {nv:#x} d {dv:#x} regs {:x?}",
                (0..13).map(|i| r(self, i)).collect::<Vec<_>>()
            );
        }
        // T1.
        for mask in (0..13).filter(|&i| matches!(roles[i], Role::Shr | Role::Dec)) {
            let mv = r(self, mask);
            if !mv.is_power_of_two() {
                continue;
            }
            for &ds in pairs {
                let (lo, hi) = ds;
                if lo == mask || hi == mask || rp(self, ds) != dv * mv {
                    continue;
                }
                let mut rs = *roles;
                rs[lo] = Role::PairLo(hi);
                rs[hi] = Role::PairHi;
                rs[mask] = Role::Shr;
                let free: Vec<usize> = (0..13).filter(|&i| ![mask, lo, hi].contains(&i)).collect();
                for &q in &free {
                    for &xl in &free {
                        for &xh in &free {
                            if xl == xh || q == xl || q == xh {
                                continue;
                            }
                            let xv = rp(self, (xl, xh));
                            let qv = r(self, q);
                            if qv & (2 * mv - 1) != 0 || xv / 2 >= rp(self, ds) {
                                continue;
                            }
                            for qhi in std::iter::once(None).chain(fixed.iter().map(|&f| Some(f))) {
                                if qhi.is_some_and(|h| [q, xl, xh].contains(&h)) {
                                    continue;
                                }
                                let qq = qv + qhi.map_or(0, |h| r(self, h) << 32);
                                if qq.checked_mul(dv).and_then(|p| p.checked_add(xv)) == Some(nv) {
                                    let mut rs = rs;
                                    for i in [q, xl, xh] {
                                        rs[i] = Role::Free;
                                    }
                                    out.push((
                                        Tpl::T1 {
                                            mask,
                                            ds,
                                            x: (xl, xh),
                                            q,
                                            qhi,
                                        },
                                        rs,
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        // T2: the quotient so far in the frame (a doubleword stored there) or 0.
        let mut q0s: Vec<(T, T)> = Vec::new();
        let z = self.k32(0);
        q0s.push((z, z));
        let stores: Vec<T> = e
            .mem
            .private
            .values()
            .flatten()
            .filter(|w| w.size == 4 && w.havoc.is_none())
            .map(|w| w.addr)
            .collect();
        let image = self.image;
        for a in stores {
            let a4 = self.ctx.tm.add_const(a, 4);
            let mut init = crate::thumb::exec::image_init(image, e.mem.epoch, None);
            let lo = self.ctx.mem_read(&e.mem, a, 4, &mut init);
            let hi = self.ctx.mem_read(&e.mem, a4, 4, &mut init);
            if !q0s.contains(&(lo, hi)) {
                q0s.push((lo, hi));
            }
        }
        if debug() {
            for &(ql, qh) in &q0s {
                eprintln!(
                    "div64: q0 candidate {} : {} = {:#x}",
                    self.ctx.tm.show(qh).chars().take(80).collect::<String>(),
                    self.ctx.tm.show(ql).chars().take(80).collect::<String>(),
                    v(self, qh) << 32 | v(self, ql)
                );
            }
        }
        for ctr in (0..13).filter(|&i| roles[i] == Role::Dec) {
            let k = r(self, ctr);
            if k == 0 || k > 64 {
                continue;
            }
            for &rl in &free {
                for &rh in &free {
                    if rl == rh || rl == ctr || rh == ctr {
                        continue;
                    }
                    let rv = rp(self, (rl, rh));
                    for &yl in &fixed {
                        for &yh in &fixed {
                            if yl == yh || [rl, rh].contains(&yl) || [rl, rh].contains(&yh) {
                                continue;
                            }
                            let yv = rp(self, (yl, yh));
                            if (dv << k) >> 1 != yv || rv / 2 >= yv {
                                continue;
                            }
                            for &(ql, qh) in &q0s {
                                let qv = v(self, qh) << 32 | v(self, ql);
                                if qv.checked_mul(dv).and_then(|p| p.checked_add(rv)) == Some(nv) {
                                    let mut rs = *roles;
                                    rs[rl] = Role::Free;
                                    rs[rh] = Role::Free;
                                    out.push((
                                        Tpl::T2 {
                                            ctr,
                                            r: (rl, rh),
                                            y: (yl, yh),
                                            q0: (ql, qh),
                                        },
                                        rs,
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// The state from the arrival `e` (from `st`) at the head of a loop: a general state of
    /// an instance of the loop proved to hold there (base) and from every path back (step),
    /// with the paths from it found; or, where no path comes back, the arrival as it is.
    fn base(&mut self, st: &State, e: &End) -> Result<(State, Option<Vec<End>>), String> {
        let exact = State {
            pc: Some(e.at),
            regs: e.regs,
            fregs: e.fregs,
            mem: e.mem.clone(),
            pre: e.pc.clone(),
            view: st.view.clone(),
            inst: None,
        };
        let Some((mut roles, pairs, back)) = self.roles(e, st)? else {
            return Ok((exact, None));
        };
        let mut last = format!("no invariant guessed for the loop at {:#x}", e.at);
        // (A register the first iteration from the base left alone may be changed by a later
        // one: taken as any value then, and the guesses made again.)
        for _round in 0..4 {
            if debug() {
                eprintln!("div64: loop at {:#x} roles {roles:?}", e.at);
            }
            let guesses = self.guesses(e, &roles, &pairs, &back);
            if debug() {
                eprintln!("div64: guesses {guesses:?}");
            }
            let mut demote = Vec::new();
            for (tpl, rs) in guesses {
                let inst = Inst {
                    head: e.at,
                    base: e.regs,
                    roles: rs,
                    tpl,
                    keep: Vec::new(),
                    v0: 0,
                };
                match self.instance(st, e, inst) {
                    Ok(x) => return Ok(x),
                    Err(why) => {
                        if debug() {
                            eprintln!("div64: guess {tpl:?} fails: {why}");
                        }
                        if let Some(r) = why.strip_prefix(CHANGED).and_then(|r| r.parse::<usize>().ok())
                            && roles[r] == Role::Fixed
                        {
                            demote.push(r);
                        }
                        last = why;
                    }
                }
            }
            if demote.is_empty() {
                break;
            }
            for r in demote {
                roles[r] = Role::Free;
            }
        }
        Err(last)
    }

    /// The general state of `inst` from the arrival `e`, proved (see `base`).
    fn instance(&mut self, st: &State, e: &End, mut inst: Inst) -> Result<(State, Option<Vec<End>>), String> {
        // The variable at the base: for T1 the exponent of `mask` (`1 << j` as the code
        // computes it, or the position of its one bit), for T2 the count 0.
        inst.v0 = match inst.tpl {
            Tpl::T1 { mask, .. } => match *self.ctx.tm.node(e.regs[mask]) {
                Node::Shl(one, a) if self.ctx.tm.as_const(one) == Some(1) => a,
                _ => {
                    let c = self.ctx.tm.clz(e.regs[mask]);
                    let k = self.k32(31);
                    self.ctx.tm.sub(k, c)
                }
            },
            Tpl::T2 { .. } => self.k32(0),
        };
        // Base: the registers, the facts and the view at the base; the optional facts that
        // hold there.
        let zero = inst.v0;
        let regs0 = self.regs_at(&inst, zero, &e.regs);
        for r in 0..16 {
            if regs0[r] != e.regs[r] {
                let g = self.ctx.tm.eq(regs0[r], e.regs[r]);
                if !self.prove(&e.pc, g) {
                    return Err(format!(
                        "at {:#x}: r{r} is not as the loop's invariant has it at its start",
                        e.at
                    ));
                }
            }
        }
        let (must, opt) = self.facts_all(&inst, zero, &regs0);
        for f in must {
            if !self.prove(&e.pc, f) {
                return Err(format!("at {:#x}: a fact of the loop does not hold at its start", e.at));
            }
        }
        inst.keep = opt.into_iter().map(|f| self.prove(&e.pc, f)).collect();
        let v0 = self.view_at(&inst, zero, &regs0);
        self.transport(e.pc.clone(), &st.view, &v0)?;
        // The general state, with the optional facts that are kept by every step.
        for _round in 0..4 {
            let kappa = self.fresh("k", 32);
            let mut free = inst.base;
            for i in 0..16 {
                if inst.roles[i] == Role::Free {
                    free[i] = self.fresh(&format!("r{i}"), 32);
                }
            }
            let regs = self.regs_at(&inst, kappa, &free);
            let mut pre = e.pc.clone();
            pre.extend(self.facts(&inst, kappa, &regs));
            // (The facts bound the count: every arrival is at a count below that, and the
            // step proves the next one at the count plus one, so the loop ends.)
            let lim = self.k32(128);
            let count = self.count(&inst, kappa);
            let bounded = self.ctx.tm.ult(count, lim);
            if !self.prove(&pre, bounded) {
                return Err(format!("at {:#x}: the loop is not shown to end", e.at));
            }
            let view = self.view_at(&inst, kappa, &regs);
            let idx = self.insts.len();
            self.insts.push(inst.clone());
            let g = State {
                pc: Some(e.at),
                regs,
                fregs: e.fregs,
                mem: e.mem.clone(),
                pre,
                view,
                inst: Some((idx, kappa)),
            };
            // Step: every path back.
            let r = (|| -> Result<(Vec<End>, Vec<usize>), String> {
                let ends = self.explore(&g)?;
                let mut dropped = Vec::new();
                for a in ends.iter().filter(|a| !a.ret && a.at == e.at) {
                    dropped.extend(self.step_facts(&g, idx, kappa, a)?);
                }
                Ok((ends, dropped))
            })();
            match r {
                Err(why) => {
                    self.insts.pop();
                    return Err(why);
                }
                Ok((ends, dropped)) if dropped.is_empty() => {
                    // (Proved: the steps are not checked again when the state is explored.)
                    let rest: Vec<End> = ends.into_iter().filter(|a| a.ret || a.at != e.at).collect();
                    return Ok((g, Some(rest)));
                }
                Ok((_, dropped)) => {
                    self.insts.pop();
                    for j in dropped {
                        inst.keep[j] = false;
                    }
                }
            }
        }
        Err(format!("at {:#x}: no invariant of the loop is kept", e.at))
    }

    /// A path `e` from the general state `st` of instance `i` (count `kappa`) back to its
    /// head: in the instance's state at count `kappa + 1`.
    fn step(&mut self, st: &State, i: usize, kappa: T, e: &End) -> Result<(), String> {
        match self.step_facts(st, i, kappa, e)? {
            d if d.is_empty() => Ok(()),
            _ => Err(format!("at {:#x}: a fact of the loop is not kept", e.at)),
        }
    }

    /// `step`, with the indices of the optional facts the instance keeps that are not kept
    /// by this path (none: the step is proved).
    fn step_facts(&mut self, st: &State, i: usize, kappa: T, e: &End) -> Result<Vec<usize>, String> {
        if e.accesses.iter().any(|a| a.2) {
            return Err(format!("the loop at {:#x} stores to memory", e.at));
        }
        if e.fregs != st.fregs {
            return Err(format!("the loop at {:#x} changes the floating-point registers", e.at));
        }
        let inst = self.insts[i].clone();
        let k1 = self.next_var(&inst, kappa);
        let want = self.regs_at(&inst, k1, &e.regs);
        for r in 0..16 {
            if inst.roles[r] == Role::Free || want[r] == e.regs[r] {
                continue;
            }
            let g = self.ctx.tm.eq(want[r], e.regs[r]);
            if !self.prove(&e.pc, g) {
                if inst.roles[r] == Role::Fixed {
                    return Err(format!("{CHANGED}{r}"));
                }
                return Err(format!("at {:#x}: r{r} is not as the loop's invariant has it", e.at));
            }
        }
        let (must, opt) = self.facts_all(&inst, k1, &want);
        // (The same facts of the path's own registers: equal to the template's under the
        // path condition, every register the template fixes having just been proved equal
        // to it, the others being the path's in both.  Asked where the template's form is
        // not proved: the path's shifts its divisor by one place where the template's
        // shifts d by the count again, which can keep the solver from an answer.)
        let mut own = None;
        for (j, f) in must.into_iter().enumerate() {
            if self.prove(&e.pc, f) {
                continue;
            }
            let g = own.get_or_insert_with(|| self.facts_all(&inst, k1, &e.regs).0)[j];
            if !self.prove(&e.pc, g) {
                if debug() {
                    eprintln!("div64: fact {j} not kept; path:");
                    for &c in &e.pc {
                        eprintln!("    {}", self.ctx.tm.show(c).chars().take(300).collect::<String>());
                    }
                }
                return Err(format!("at {:#x}: fact {j} of the loop is not kept", e.at));
            }
        }
        let mut dropped = Vec::new();
        for (j, f) in opt.into_iter().enumerate() {
            if inst.keep[j] && !self.prove(&e.pc, f) {
                dropped.push(j);
            }
        }
        if !dropped.is_empty() {
            return Ok(dropped);
        }
        let v1 = self.view_at(&inst, k1, &want);
        self.transport(e.pc.clone(), &st.view, &v1)?;
        Ok(Vec::new())
    }
}

/// For a negative dividend, compare the magnitude of the remainder
/// against the nonzero magnitude d. Unsigned negation reverses order
/// on nonzero words. Zero is its own negation and always below d.
fn negated_remainder_bound(tm: &mut crate::term::Terms, r: T, rz: T, d: T) -> T {
    let bound = tm.neg(d);
    let above = tm.ult(bound, r);
    tm.or(rz, above)
}

#[test]
fn both_remainder_bounds_agree_for_every_nonzero_divisor() {
    use crate::bv::{Prover, Verdict};
    let mut tm = crate::term::Terms::new();
    let r = tm.sym("r", 64);
    let d = tm.sym("d", 64);
    let z = tm.konst(64, 0);
    let rz = tm.eq(r, z);
    let nonzero = tm.nonzero(d);
    let magnitude = tm.neg(r);
    let direct = tm.ult(magnitude, d);
    let alternate = negated_remainder_bound(&mut tm, r, rz, d);
    let same = tm.eq(direct, alternate);
    assert!(matches!(
        Prover::new().prove(&mut tm, &[nonzero], same),
        Verdict::Proved
    ));
}
