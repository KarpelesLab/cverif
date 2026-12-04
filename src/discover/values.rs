//! The values a register may hold, as small sets of constants, over the code of one function.
//!
//! Discovery uses this to find where a jump through a computed register goes (`bx rX`,
//! `mov pc, rX`, `add pc, rX`): hand-written run-time routines form a code address from the
//! pc (`adr`) and subtract a bounded number of fixed steps from it, then jump into a table of
//! unrolled code (compiler-rt's ARMv6-M `__udivsi3` jumps into 32 blocks of 10 bytes).
//!
//! The analysis is a forward data-flow over the instructions found so far, from the entry and
//! every other start with nothing known.  A register holds either a set of at most
//! [`MAX_VALUES`] constants (with whether any of them was formed from the pc) or `Top`.
//! Branch conditions are ignored and paths join by union, so the set at a point holds every
//! value the register takes there on any path through the code found (and possibly values of
//! no feasible path): the caller treats a set as candidates to check, not as truth.  Only
//! immediates, the pc and a few arithmetic operations make constants; memory (literal pools
//! included), calls and everything else make `Top`.  The result does not depend on time:
//! a fixed budget of steps bounds the work, and exhausting it yields nothing.

use crate::thumb::decode::{DpOp, Op, Operand, Shift};
use std::collections::{BTreeMap, BTreeSet};

/// The largest set of values kept for one register.
pub(super) const MAX_VALUES: usize = 128;

/// Transfer steps before the analysis gives up (a deterministic bound on the work).
const BUDGET: usize = 200_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Vals {
    Top,
    /// The possible values, and whether one of them comes from the pc.
    Set(BTreeSet<u32>, bool),
}

impl Vals {
    fn one(v: u32, pc: bool) -> Vals {
        Vals::Set(BTreeSet::from([v]), pc)
    }

    fn join(&self, other: &Vals) -> Vals {
        match (self, other) {
            (Vals::Set(a, p), Vals::Set(b, q)) => {
                let u: BTreeSet<u32> = a.union(b).copied().collect();
                if u.len() > MAX_VALUES {
                    Vals::Top
                } else {
                    Vals::Set(u, *p || *q)
                }
            }
            _ => Vals::Top,
        }
    }

    fn map(&self, f: impl Fn(u32) -> u32) -> Vals {
        match self {
            Vals::Set(s, p) => Vals::Set(s.iter().map(|v| f(*v)).collect(), *p),
            Vals::Top => Vals::Top,
        }
    }

    fn combine(&self, other: &Vals, f: impl Fn(u32, u32) -> u32) -> Vals {
        match (self, other) {
            (Vals::Set(a, p), Vals::Set(b, q)) if a.len() * b.len() <= MAX_VALUES * 4 => {
                let s: BTreeSet<u32> = a.iter().flat_map(|x| b.iter().map(|y| f(*x, *y))).collect();
                if s.len() > MAX_VALUES {
                    Vals::Top
                } else {
                    Vals::Set(s, *p || *q)
                }
            }
            _ => Vals::Top,
        }
    }
}

pub(super) type Regs = [Vals; 16];

fn top() -> Regs {
    std::array::from_fn(|_| Vals::Top)
}

/// The register an instruction sets to a value this analysis follows, and that value.
fn eval(op: &Op, pc: u32, s: &Regs) -> Option<(u8, Vals)> {
    let get = |r: u8| {
        if r == 15 {
            Vals::one(pc + 4, true)
        } else {
            s[r as usize].clone()
        }
    };
    match *op {
        Op::Adr { rd, target } => Some((rd, Vals::one(target, true))),
        Op::Dp {
            op: dp,
            rd: Some(d),
            rn,
            src,
            ..
        } if d != 15 => {
            let m = match src {
                Operand::Imm { value, .. } => Vals::one(value, false),
                Operand::Reg {
                    rm,
                    shift: Shift::Lsl,
                    amount,
                } if amount < 32 => get(rm).map(|v| v << amount),
                Operand::Reg {
                    rm,
                    shift: Shift::Lsr,
                    amount,
                } if amount > 0 && amount < 32 => get(rm).map(|v| v >> amount),
                _ => Vals::Top,
            };
            let n = rn.map_or(Vals::Top, get);
            Some((
                d,
                match dp {
                    DpOp::Mov => m,
                    DpOp::Add => n.combine(&m, u32::wrapping_add),
                    DpOp::Sub => n.combine(&m, u32::wrapping_sub),
                    DpOp::Rsb => n.combine(&m, |x, y| y.wrapping_sub(x)),
                    DpOp::Orr => n.combine(&m, |x, y| x | y),
                    DpOp::And => n.combine(&m, |x, y| x & y),
                    _ => Vals::Top,
                },
            ))
        }
        _ => None,
    }
}

/// The registers before each instruction of `ops` (address -> instruction, and whether it is
/// conditional, inside an IT block), with control passing along `edges`, and nothing known at
/// the `roots`.  None when the budget runs out.
pub(super) fn values(
    ops: &BTreeMap<u32, (Op, bool)>,
    edges: &[(u32, u32)],
    roots: &[u32],
    written: impl Fn(&Op) -> u16,
) -> Option<BTreeMap<u32, Regs>> {
    let mut succ: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &(a, b) in edges {
        if ops.contains_key(&b) {
            succ.entry(a).or_default().push(b);
        }
    }
    let mut state: BTreeMap<u32, Regs> = BTreeMap::new();
    let mut work: BTreeSet<u32> = BTreeSet::new();
    for &r in roots {
        if ops.contains_key(&r) {
            state.insert(r, top());
            work.insert(r);
        }
    }
    let mut steps = 0usize;
    while let Some(pc) = work.pop_first() {
        steps += 1;
        if steps > BUDGET {
            return None;
        }
        let (op, cond) = &ops[&pc];
        let before = &state[&pc];
        let mut after = before.clone();
        let w = written(op);
        for (r, slot) in after.iter_mut().enumerate() {
            if w & (1 << r) != 0 {
                *slot = Vals::Top;
            }
        }
        if let Some((d, v)) = eval(op, pc, before) {
            after[d as usize] = v;
        }
        if *cond {
            // Under IT the instruction may not run: the old value stays possible.
            for r in 0..16 {
                if w & (1 << r) != 0 {
                    after[r] = after[r].join(&before[r]);
                }
            }
        }
        for t in succ.get(&pc).into_iter().flatten() {
            let joined = match state.get(t) {
                None => after.clone(),
                Some(old) => std::array::from_fn(|r| old[r].join(&after[r])),
            };
            if state.get(t) != Some(&joined) {
                state.insert(*t, joined);
                work.insert(*t);
            }
        }
    }
    Some(state)
}
