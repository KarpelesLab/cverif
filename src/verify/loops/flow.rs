//! The binary's own control flow, read from its instructions: where every cycle goes.
//!
//! gcc -O2 may split one loop of the source into two of the binary: the iterations that do
//! nothing but move on (a slot of a hash table that is empty, skipped) go round a small loop
//! of their own, inside the binary's loop and avoiding its head (`dict_update`'s
//! `while ((elem = dict_iter_next(d, &cur)) != NULL)`, whose callee's `for` skips the empty
//! slots).  An address the source's loop is paired with must be passed by every cycle the
//! binary may go round in that loop: otherwise a step from it goes round the small loop
//! without ever arriving and runs out of depth.  Where the address the paths favour is not
//! one, another address of the same loop of the binary that is (the head of the small loop,
//! which the binary's every iteration runs through) is tried there first (`cycle_cut`).
//!
//! This reads the code statically, following its branches from the function's entry, and is
//! only used to choose where to cut: a cut point is a guess like any other, every path of the
//! base case and of every step still has to arrive at a cut point with its relation holding
//! or leave the function as the source does.  An imprecise graph (a branch it cannot follow,
//! an IT block read loosely) costs a proof at most, never soundness.

use super::*;
use crate::thumb::decode::{Cond, Op, decode};

/// Instructions of the function's code followed at most.
const MAX_INSNS: usize = 4096;

/// Instructions of one strongly connected part of the code examined at most.
const MAX_PART: usize = 512;

/// The function's instructions reachable from its entry, each with the instructions it may
/// go to next (a call goes on after it; a return, or a jump the code does not name, goes
/// nowhere), and the addresses its branches go to.  None where the code cannot be followed.
#[allow(clippy::type_complexity)]
fn graph(image: &Image, range: Code) -> Option<(BTreeMap<u32, Vec<u32>>, BTreeSet<u32>)> {
    let mut out: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut targets: BTreeSet<u32> = BTreeSet::new();
    // (an address, and how many instructions of an IT block it still is in)
    let mut work: Vec<(u32, u8)> = vec![(range.start(), 0)];
    while let Some((a, it)) = work.pop() {
        if !range.contains(a) || image.is_data_in_code(a) || out.contains_key(&a) {
            continue;
        }
        if out.len() >= MAX_INSNS {
            return None;
        }
        let insn = image
            .read(a, 4)
            .or_else(|| image.read(a, 2))
            .and_then(|b| decode(b, a, it > 0))?;
        let next = a.wrapping_add(u32::from(insn.len));
        let mut succ: Vec<u32> = match insn.op {
            Op::It { mask, .. } => {
                let n = 4 - (mask & 15).trailing_zeros().min(3) as u8;
                work.push((next, n));
                out.insert(a, vec![next]);
                continue;
            }
            Op::B { cond: Cond::Al, target } => vec![target],
            Op::B { target, .. } | Op::Cbz { target, .. } => vec![target, next],
            Op::Bx { .. } | Op::Blx { .. } | Op::TableBranch { .. } | Op::Udf => Vec::new(),
            Op::Load { rt: 15, .. } | Op::Dp { rd: Some(15), .. } => Vec::new(),
            Op::LoadMulti { regs, .. } if regs & 0x8000 != 0 => Vec::new(),
            _ => vec![next],
        };
        // (inside an IT block every instruction may be skipped: it also goes on to the next)
        if it > 0 && !succ.contains(&next) {
            succ.push(next);
        }
        for &s in &succ {
            if s != next {
                targets.insert(s);
            }
            work.push((s, if s == next { it.saturating_sub(1) } else { 0 }));
        }
        out.insert(a, succ);
    }
    Some((out, targets))
}

/// The instructions `from` can reach (`fwd`), or that can reach it.
fn reach(g: &BTreeMap<u32, Vec<u32>>, preds: &BTreeMap<u32, Vec<u32>>, from: u32, fwd: bool) -> BTreeSet<u32> {
    let mut seen = BTreeSet::from([from]);
    let mut work = vec![from];
    while let Some(a) = work.pop() {
        let next = if fwd { g.get(&a) } else { preds.get(&a) };
        for &s in next.into_iter().flatten() {
            if g.contains_key(&s) && seen.insert(s) {
                work.push(s);
            }
        }
    }
    seen
}

/// Is there a cycle among `part` that avoids `without`?
fn cycle_without(g: &BTreeMap<u32, Vec<u32>>, part: &BTreeSet<u32>, without: u32) -> bool {
    // Kahn's algorithm: whatever cannot be peeled off lies on a cycle or leads into one.
    let nodes: Vec<u32> = part.iter().copied().filter(|&a| a != without).collect();
    let inside = |a: &u32| *a != without && part.contains(a);
    let mut indeg: BTreeMap<u32, usize> = nodes.iter().map(|&a| (a, 0)).collect();
    for a in &nodes {
        for s in g.get(a).into_iter().flatten().filter(|s| inside(s)) {
            *indeg.get_mut(s).expect("inside") += 1;
        }
    }
    let mut work: Vec<u32> = indeg.iter().filter(|e| *e.1 == 0).map(|e| *e.0).collect();
    let mut peeled = 0;
    while let Some(a) = work.pop() {
        peeled += 1;
        for s in g.get(&a).into_iter().flatten().filter(|s| inside(s)) {
            let d = indeg.get_mut(s).expect("inside");
            *d -= 1;
            if *d == 0 {
                work.push(*s);
            }
        }
    }
    peeled < nodes.len()
}

/// Where `pc` is on a cycle of the binary that some other cycle through the same part of the
/// code avoids (the binary's loop at `pc` has a smaller loop inside that does not pass `pc`):
/// the addresses of that part that every one of its cycles passes, that a branch of the code
/// goes to, in order.  Empty where every cycle passes `pc` already, where no address is passed
/// by every cycle (two loops of the source, one inside the other), or where the code cannot
/// be followed.  Only a choice of where to cut (see the module comment).
pub(super) fn cycle_cut(image: &Image, range: Code, pc: u32) -> Vec<u32> {
    let Some((g, targets)) = graph(image, range) else {
        return Vec::new();
    };
    if !g.contains_key(&pc) {
        return Vec::new();
    }
    let mut preds: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (&a, ss) in &g {
        for &s in ss {
            preds.entry(s).or_default().push(a);
        }
    }
    let fwd = reach(&g, &preds, pc, true);
    let bwd = reach(&g, &preds, pc, false);
    let part: BTreeSet<u32> = fwd.intersection(&bwd).copied().collect();
    if part.len() > MAX_PART || !cycle_without(&g, &part, pc) {
        return Vec::new();
    }
    // (an address some branch goes to: where a loop of the binary starts)
    (targets.into_iter())
        .filter(|a| part.contains(a))
        .filter(|&a| !cycle_without(&g, &part, a))
        .collect()
}
