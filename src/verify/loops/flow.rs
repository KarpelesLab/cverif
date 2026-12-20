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
use crate::thumb::decode::{Addr, Cond, Op, decode};

/// Instructions of the function's code followed at most.
const MAX_INSNS: usize = 4096;

/// Instructions of one strongly connected part of the code examined at most.
const MAX_PART: usize = 512;

/// Does the test block branch back into `body` on one outcome? This is only used
/// to rank a cut point after an observed forward entry into the test.
pub(super) fn branches_to_body(image: &Image, test: u32, body: u32) -> bool {
    // The body may be long. Bound the instructions inspected in the test,
    // including a reload of the loop bound from the stack.
    if test <= body {
        return false;
    }
    let mut at = test;
    for _ in 0..4 {
        let Some(insn) = image
            .read(at, 4)
            .or_else(|| image.read(at, 2))
            .and_then(|b| decode(b, at, false))
        else {
            break;
        };
        match insn.op {
            Op::B { cond, target } => return cond != Cond::Al && target == body,
            Op::Dp { rd: None, .. }
            | Op::Load {
                rt: 0..=12,
                addr: Addr::Base {
                    rn: 13, wback: false, ..
                },
                ..
            } => at = at.wrapping_add(u32::from(insn.len)),
            _ => break,
        }
    }
    false
}

/// The instructions of the function's code reachable from its entry, each with the
/// instructions it may go on to (calls go on to the next instruction).  None where that is not
/// known: a computed jump, or more than `MAX_INSNS` instructions.
pub(super) fn successors(image: &Image, range: Code) -> Option<BTreeMap<u32, Vec<u32>>> {
    graph(image, range, true).map(|(g, _)| g)
}

/// The unique address at which execution can enter cyclic code from
/// outside it, including an entry by fallthrough or a forward jump.
pub(super) fn sole_loop_entry(image: &Image, range: Code, acyclic: &[u32]) -> Option<u32> {
    if acyclic.binary_search(&range.start()).is_err() {
        return None;
    }
    let g = successors(image, range)?;
    let mut entries = acyclic
        .iter()
        .filter_map(|pc| g.get(pc))
        .flatten()
        .filter(|pc| g.contains_key(pc) && acyclic.binary_search(pc).is_err());
    let entry = *entries.next()?;
    entries.all(|&pc| pc == entry).then_some(entry)
}

/// Targets of backward branches whose instructions are reachable only through
/// the target. This separates loop entries from shared blocks laid out earlier.
pub(super) fn loop_headers(image: &Image, range: Code) -> BTreeSet<u32> {
    let Some((g, _)) = graph(image, range, true) else {
        return BTreeSet::new();
    };
    headers_in(&g, range.start())
}

/// How many loops the function's code has: its loop heads (`loop_headers`), or, where its
/// control flow cannot be read (a jump through a register, as some `switch` statements are
/// compiled; more than `MAX_INSNS` instructions), the addresses its branches go back to,
/// from its instructions read one after the other.  That count may be too large (a branch
/// back to shared code is no loop, a word of data may read as a branch) and is used only to
/// size the search (`stack_max`).
pub(super) fn loop_count(image: &Image, range: Code) -> usize {
    if let Some((g, _)) = graph(image, range, true) {
        return headers_in(&g, range.start()).len();
    }
    let mut back = BTreeSet::new();
    for &(start, end) in &range.spans[..range.n as usize] {
        let mut a = start;
        while a < end {
            if image.is_data_in_code(a) {
                a += 2;
                continue;
            }
            let Some(insn) = image
                .read(a, 4)
                .or_else(|| image.read(a, 2))
                .and_then(|b| decode(b, a, false))
            else {
                a += 2;
                continue;
            };
            if let Op::B { target, .. } | Op::Cbz { target, .. } = insn.op
                && target <= a
                && range.contains(target)
            {
                back.insert(target);
            }
            a += u32::from(insn.len);
        }
    }
    back.len()
}

pub(super) fn headers_in(g: &BTreeMap<u32, Vec<u32>>, entry: u32) -> BTreeSet<u32> {
    let mut back = BTreeMap::<u32, Vec<u32>>::new();
    for (&from, next) in g {
        for &to in next.iter().filter(|&&to| to <= from && g.contains_key(&to)) {
            back.entry(to).or_default().push(from);
        }
    }
    back.into_iter()
        .filter_map(|(to, from)| {
            let mut seen = BTreeSet::from([to]);
            let mut work = vec![entry];
            while let Some(a) = work.pop() {
                if seen.insert(a) {
                    work.extend(g.get(&a).into_iter().flatten().copied());
                }
            }
            from.iter().any(|a| !seen.contains(a)).then_some(to)
        })
        .collect()
}

/// Addresses where machine paths meet or resume after a call.
pub(super) fn join_targets(image: &Image, range: Code) -> BTreeSet<u32> {
    let Some((g, _)) = graph(image, range, true) else {
        return BTreeSet::new();
    };
    let mut counts = BTreeMap::<u32, usize>::new();
    let mut targets = BTreeSet::new();
    for (&a, edges) in &g {
        if image
            .read(a, 4)
            .or_else(|| image.read(a, 2))
            .and_then(|b| decode(b, a, false))
            .is_some_and(|i| matches!(i.op, Op::Bl { .. } | Op::Blx { .. }))
        {
            targets.extend(edges.iter().copied());
        }
        for &to in edges {
            *counts.entry(to).or_default() += 1;
        }
    }
    targets.extend(counts.into_iter().filter_map(|(to, count)| (count > 1).then_some(to)));
    targets
}

/// The function's instructions reachable from its entry, each with the instructions it may
/// go to next (a call goes on after it; a return, or a jump the code does not name, goes
/// nowhere), and the addresses its branches go to.  None where the code cannot be followed.
/// With `whole`, every way the code may go is in the graph, or None: an indirect call goes
/// on after it, a table branch after the instruction (`tbb [pc, rm]`) to the addresses of
/// its table, and any other jump the code does not name (to a register, a load of the pc
/// that is not a return) gives None.
#[allow(clippy::type_complexity)]
fn graph(image: &Image, range: Code, whole: bool) -> Option<(BTreeMap<u32, Vec<u32>>, BTreeSet<u32>)> {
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
            Op::Blx { .. } if whole => vec![next],
            Op::Bx { rm: 14 } => Vec::new(),
            Op::TableBranch { rn: 15, half, .. } if whole => crate::thumb::exec::table_targets(image, a, half)?,
            Op::Bx { .. } | Op::TableBranch { .. } | Op::Load { rt: 15, .. } | Op::Dp { rd: Some(15), .. } if whole => {
                return None;
            }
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

/// The instructions of the function's code that lie on no cycle of it, in order,
/// and whether the entire graph is known to be acyclic.  A jump
/// backwards from one of them to another goes round no loop (`Machine::acyclic`).  gcc -Os
/// places code shared by several arms (the tail that boxes a result and returns, in
/// MicroPython's `mp_binary_op`) or the preheader of a loop tested once before it is entered
/// (`while (rhs_val > 0)`, where the binary's loop tests only at its bottom) before the code
/// that jumps there, so that a jump backwards may go from code outside every loop to code
/// outside every loop.  Taken for the binary going round, such a jump ended the path prefix
/// a cut point is guessed from (`explore_prefix`, `Lazy::add`) before the binary's loop was
/// reached, its target was paired with the source's loop head, and every attempt with that
/// cut point failed: no execution arrives there again.  Such a jump no longer ends a path
/// prefix.  (A jump that leaves a loop backwards still does: the paths that halt there are
/// the ones that have gone round.  And the target of such a jump is still noted as one for
/// the pairings, which rank it as before: an exit of a rotated loop is paired there.)
///
/// The cycles are those of the whole graph read from the instructions (`graph`), with every
/// way the code may go: an instruction on no cycle of it is on no cycle of the code.  Where
/// the code cannot be followed so (a jump to a register, say), nothing is returned, and every
/// jump backwards counts.  Only a choice of where to cut (see the module comment): no cut
/// point is assumed, and a wrong graph costs a proof at most.
pub(super) fn acyclic(image: &Image, range: Code) -> (Vec<u32>, bool) {
    let Some((g, _)) = graph(image, range, true) else {
        return (Vec::new(), false);
    };
    let cyclic = on_cycles(&g);
    let addresses = g.keys().copied().filter(|a| !cyclic.contains(a)).collect();
    (addresses, cyclic.is_empty())
}

/// The instructions of `g` that lie on a cycle: those of its strongly connected parts with
/// more than one instruction, or with an instruction that goes to itself (Tarjan's algorithm,
/// without recursion).
fn on_cycles(g: &BTreeMap<u32, Vec<u32>>) -> BTreeSet<u32> {
    let mut index: BTreeMap<u32, (usize, usize)> = BTreeMap::new(); // (index, lowlink)
    let mut stack: Vec<u32> = Vec::new();
    let mut on_stack: BTreeSet<u32> = BTreeSet::new();
    let mut out: BTreeSet<u32> = BTreeSet::new();
    let mut next = 0usize;
    let succ = |a: u32| -> Vec<u32> {
        (g.get(&a).into_iter().flatten())
            .copied()
            .filter(|s| g.contains_key(s))
            .collect()
    };
    for &root in g.keys() {
        if index.contains_key(&root) {
            continue;
        }
        // (an instruction, its successors, and how many of them were visited)
        let mut work: Vec<(u32, Vec<u32>, usize)> = vec![(root, succ(root), 0)];
        index.insert(root, (next, next));
        next += 1;
        stack.push(root);
        on_stack.insert(root);
        while let Some((a, ss, i)) = work.last_mut() {
            let a = *a;
            if let Some(&s) = ss.get(*i) {
                *i += 1;
                if let Some(&(si, _)) = index.get(&s) {
                    if on_stack.contains(&s) {
                        let e = index.get_mut(&a).expect("visited");
                        e.1 = e.1.min(si);
                    }
                } else {
                    index.insert(s, (next, next));
                    next += 1;
                    stack.push(s);
                    on_stack.insert(s);
                    work.push((s, succ(s), 0));
                }
                continue;
            }
            work.pop();
            let (ai, al) = index[&a];
            if let Some((p, _, _)) = work.last() {
                let e = index.get_mut(p).expect("visited");
                e.1 = e.1.min(al);
            }
            if al == ai {
                let mut part = Vec::new();
                while let Some(x) = stack.pop() {
                    on_stack.remove(&x);
                    part.push(x);
                    if x == a {
                        break;
                    }
                }
                if part.len() > 1 || succ(a).contains(&a) {
                    out.extend(part);
                }
            }
        }
    }
    out
}

/// Where `pc` is on a cycle of the binary that some other cycle through the same part of the
/// code avoids (the binary's loop at `pc` has a smaller loop inside that does not pass `pc`):
/// the addresses of that part that every one of its cycles passes, that a branch of the code
/// goes to, in order.  Empty where every cycle passes `pc` already, where no address is passed
/// by every cycle (two loops of the source, one inside the other), or where the code cannot
/// be followed.  Only a choice of where to cut (see the module comment).
pub(super) fn cycle_cut(image: &Image, range: Code, pc: u32) -> Vec<u32> {
    let Some((g, targets)) = graph(image, range, false) else {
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

/// Does some cycle of the binary through `pc`'s part of the code avoid `pc`: may the binary go
/// round a loop of its own there without ever arriving at `pc` (gcc -O2's digit loop split in
/// two, one copy for the iterations without a separator, each going round without the other's
/// head), with no address of that part passed by every cycle (where one is, `cycle_cut` names
/// it)?  A cut point at `pc` alone then cannot end the segments of every execution, and its
/// segments end where the binary has made the source's decisions instead (see `verify::loops`,
/// "One loop of the source, several of the binary").  False where the code cannot be followed.
/// Only a choice of where segments end: every path still has to arrive with the relation
/// holding or leave as the source does.
pub(super) fn cycle_avoids(image: &Image, range: Code, pc: u32) -> bool {
    let Some((g, _)) = graph(image, range, false) else {
        return false;
    };
    if !g.contains_key(&pc) {
        return false;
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
    // (And no other address is passed by every cycle either: where one is, a cut point there
    // cuts them all, see `cycle_cut`.)
    part.len() <= MAX_PART && part.len() > 1 && part.iter().all(|&a| cycle_without(&g, &part, a))
}

/// An observed conditional jump back into the loop body.
pub(super) fn conditional_back(image: &Image, from: u32, to: u32) -> bool {
    from >= to
        && image
            .read(from, 4)
            .or_else(|| image.read(from, 2))
            .and_then(|b| decode(b, from, false))
            .is_some_and(|i| matches!(i.op, Op::B { cond, target } if cond != Cond::Al && target == to))
}
