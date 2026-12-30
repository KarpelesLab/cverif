//! Cut points where paths join: a function proved segment by segment.
//!
//! Exploring a function path by path costs the product of its conditionals: ten `if`s one
//! after the other are a thousand paths, each asking the prover about its whole length.  Most
//! of those conditionals join again in the source (the next statement after the `if`, the
//! statement after a call to a function the source follows) and, at another place, in the
//! machine code.  This module cuts the function at such points, a statement of the source
//! paired with an address of the binary, and proves each stretch between consecutive cut
//! points separately, starting from any state that satisfies a relation between the two
//! sides at the cut.  The cost becomes the sum of the segments instead of their product.
//!
//! It is the proof of `loops` with cut points that are not loop heads, and its argument is
//! the same: every execution of the function is a sequence of segments, the first from the
//! entry, each of the others from an arrival at a cut point, and each ending at the function's
//! return or at the next arrival at a cut point (the source stops at its first arrival at any
//! cut statement, the binary at its first arrival at any cut address, and the two must be the
//! cut points of one pair, with the same events done).  The base case covers the first
//! segment from the entry state itself; every arrival is checked to satisfy the relation of its
//! cut point; the segment from a cut point starts from an arbitrary state satisfying that
//! relation (`start_state`).  By induction on the number of segments every execution is
//! covered.  Nothing in this depends on the cut points being joins, or on every path passing
//! them: a path that passes none is a path of the base case.  Joins are only where cutting pays.
//!
//! The relation is guessed (from paths through the function, `sample`) and checked, never
//! assumed: each fact of it is a candidate that every arrival must prove; a candidate some
//! arrival does not prove is dropped and every segment that started from a state the dropped
//! candidate constrained is explored again (`attempt`).  A segment whose relation cannot be
//! made to hold, or that fails from it, leaves the attempt without a proof: a failure here is
//! never a difference (`MISMATCH` comes only from a whole path explored from the entry).
//!
//! Pairing a statement with an address is a guess too, from the paths sampled: the two are
//! reached on the same paths, after the same events, in the same order with respect to the
//! other cut points, and the binary's registers there hold the source's variables.  A wrong
//! pair shows as a segment in which the two sides stop at different cut points, and costs the
//! proof, not soundness.
//!
//! The paths sampled are random at first, then directed (`sample`): the source is steered to
//! each point that too few of them reach, and to each way into a join that none came by.
//! Steering only chooses which path is run (`Ctx::steer`, `c::exec::Steer`); a sample's
//! branches are decided by an input that takes it (`Ctx::sample_model`), and its questions
//! go to a solver of its own.  None of that is part of a proof: a sample is a guess of where
//! to cut and what to relate, and a path no input takes, or a wrong answer of a solver that
//! gave up, only makes it a worse guess.  Everything the proof rests on is decided again by
//! the segments, from the entry state or from a relation, with the function's own solver.

use super::*;
use crate::c::exec::{point, point_parts};

/// Paths sampled to choose the cut points: at least, and at most (as the budget allows).
const SAMPLES: usize = 12;
const MAX_SAMPLES: usize = 160;

/// The solver's effort on one question while sampling (conflicts).
pub(super) const SAMPLE_CONFLICTS: u64 = 1_000;

/// Steps (source blocks and machine instructions) that all the paths sampled for one function
/// may take together, in paths as long as the step limit allows one path (`Limits::max_steps`).
///
/// The work limit alone does not bound sampling: a sample builds few or no new terms once
/// paths like it have been run (terms are shared, and the samples' solver keeps what it
/// learnt), yet each step costs time, evaluating and simplifying the terms it meets.  Where
/// every path runs to the step limit through terms of thousands of nodes (a mutant that
/// loops through a table read at an address read from the table), samples that cost nothing
/// in work took seconds each, and only the clock stopped the stage.  A count of steps is as
/// deterministic as the work: the samples taken, and so the verdict, depend on the inputs and
/// the options only.  (The MicroPython functions that sample take a few thousand steps in
/// all, at most about half of this.)
const SAMPLE_STEP_PATHS: u64 = 3;

/// Total write log entries copied into cut snapshots across the samples
/// (about 40 MiB). A loop clearing a display adds one store per iteration,
/// but recording every arrival copies all preceding stores at each step.
/// The step limit alone allowed 2.5 GiB for one such path. Stop looking for
/// more examples when that copying gets expensive. The proof still checks
/// every segment from the entry and from each chosen cut as usual.
const SAMPLE_WRITES: usize = 1 << 20;

/// Directed paths tried for one point.
const DIRECTED_TRIES: usize = 8;

/// Most paths of one segment.
const MAX_SEGMENT_PATHS: usize = 400;

/// Whether an expression calls a function of the source that is followed (not compared as a
/// call), whose paths then join where the call returns.
fn calls_followed(p: &Program, e: &Expr, opaque: &[bool]) -> bool {
    if let EK::Call(f, _) = &e.kind {
        let mut f: &Expr = f;
        while let EK::Addr(x) | EK::Cast(x) = &f.kind {
            f = x;
        }
        if let EK::Func(id) = &f.kind {
            let g = &p.funcs[*id as usize];
            if g.body.is_some() && !opaque.get(*id as usize).copied().unwrap_or(false) {
                return true;
            }
        }
    }
    e.children().into_iter().any(|c| calls_followed(p, c, opaque))
}

/// Points of the function body where paths meet: the start of a block with several
/// predecessors (loop heads among them), the statement after one that calls a function the
/// source follows, and the blocks a loop's head leads into (where a loop whose test the
/// compiler moved to its end has its head in the binary).  In the order of a depth-first
/// traversal from the entry, which is the order paths reach them in.
fn join_points(
    p: &Program,
    body: &Body,
    opaque: &[bool],
    inside: Option<&HashSet<usize>>,
) -> (Vec<usize>, HashSet<usize>) {
    use crate::c::ast::OpKind;
    let n = body.blocks.len();
    let succ: Vec<Vec<usize>> = body.blocks.iter().map(|b| successors(&b.term)).collect();
    // Reverse post-order from the entry.
    let mut seen = vec![false; n];
    let mut post: Vec<usize> = Vec::new();
    let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
    seen[0] = true;
    while let Some(&mut (b, ref mut i)) = stack.last_mut() {
        if *i < succ[b].len() {
            let s = succ[b][*i];
            *i += 1;
            if !seen[s] {
                seen[s] = true;
                stack.push((s, 0));
            }
        } else {
            post.push(b);
            stack.pop();
        }
    }
    let mut preds = vec![0usize; n];
    for (b, ss) in succ.iter().enumerate() {
        if seen[b] {
            for &s in ss {
                preds[s] += 1;
            }
        }
    }
    let heads: HashSet<usize> = c_loops(body).iter().flat_map(|l| l.cands.iter().copied()).collect();
    let mut out = Vec::new();
    let mut before_test = HashSet::new();
    for &b in post.iter().rev() {
        if b != 0 && (preds[b] >= 2 || heads.contains(&b)) {
            out.push(point(b, 0));
        }
        let ops = &body.blocks[b].ops;
        // When retrying a large loop, its inner tests can themselves
        // call inlined code. Sample the return from the last call
        // before such a test as another place to split the work.
        let guard = inside.is_some_and(|bs| bs.contains(&b))
            && matches!(&body.blocks[b].term, Term::Br(e, ..) if calls_followed(p, e, opaque));
        let mut last_call = None;
        fn has_call(e: &Expr) -> bool {
            matches!(e.kind, EK::Call(..)) || e.children().into_iter().any(has_call)
        }
        for (i, op) in ops.iter().enumerate() {
            let calls = match &op.kind {
                OpKind::Eval(e) => calls_followed(p, e, opaque),
                OpKind::Init { items, .. } => items.iter().any(|x| calls_followed(p, &x.1, opaque)),
            };
            if calls {
                out.push(point(b, i + 1));
                last_call = None;
            } else if guard
                && match &op.kind {
                    OpKind::Eval(e) => has_call(e),
                    OpKind::Init { items, .. } => items.iter().any(|x| has_call(&x.1)),
                }
            {
                last_call = Some(point(b, i + 1));
            }
        }
        // Split off the straight-line work between a call and the
        // next test. If the test immediately follows the call there
        // is no such work, and sampling the branch twice can displace
        // an existing join from the plan.
        if let Some(s) = last_call
            && point_parts(s).1 < ops.len()
        {
            before_test.insert(s);
            out.push(s);
        }
    }
    (out, before_test)
}

/// Locals of the function that the analyses below follow: scalars of at most a word whose
/// address is never taken, so that every access is a plain read or write of the variable.
fn plain_locals(p: &Program, f: &crate::c::ast::Func, body: &Body) -> Vec<bool> {
    use crate::c::ast::OpKind;
    fn taken(e: &Expr, out: &mut [bool]) {
        if let EK::Addr(x) = &e.kind
            && let EK::Local(i) = x.kind
            && let Some(o) = out.get_mut(i as usize)
        {
            *o = false;
        }
        e.children().into_iter().for_each(|c| taken(c, out));
    }
    let mut out: Vec<bool> = (f.locals.iter())
        .map(|l| p.is_scalar(l.ty) && !p.is_float(l.ty) && matches!(p.size_of(l.ty), Some(1 | 2 | 4)))
        .collect();
    for b in &body.blocks {
        for op in &b.ops {
            match &op.kind {
                OpKind::Eval(e) => taken(e, &mut out),
                OpKind::Init { items, .. } => items.iter().for_each(|x| taken(&x.1, &mut out)),
            }
        }
        if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term {
            taken(e, &mut out);
        }
    }
    out
}

/// Every local an expression mentions.
fn mentions(e: &Expr, out: &mut BTreeSet<u32>) {
    if let EK::Local(i) = e.kind {
        out.insert(i);
    }
    e.children().into_iter().for_each(|c| mentions(c, out));
}

/// What a statement reads, and the local it sets as a whole if it is an assignment to one.
fn op_effect(op: &crate::c::ast::Op) -> (BTreeSet<u32>, Option<u32>) {
    use crate::c::ast::OpKind;
    let mut uses = BTreeSet::new();
    match &op.kind {
        OpKind::Eval(e) => match &e.kind {
            EK::Assign(l, r) if matches!(l.kind, EK::Local(_)) => {
                let EK::Local(v) = l.kind else { unreachable!() };
                mentions(r, &mut uses);
                (uses, Some(v))
            }
            _ => {
                mentions(e, &mut uses);
                (uses, None)
            }
        },
        OpKind::Init { var, items, .. } => {
            items.iter().for_each(|x| mentions(&x.1, &mut uses));
            (uses, Some(*var))
        }
    }
}

/// The locals the code after each of `points` may read before it sets them.
fn live_at(body: &Body, points: &[usize]) -> HashMap<usize, BTreeSet<u32>> {
    let n = body.blocks.len();
    let term_uses = |b: usize| {
        let mut u = BTreeSet::new();
        if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &body.blocks[b].term {
            mentions(e, &mut u);
        }
        u
    };
    // Backwards through block `b` from `live` (live at its end) down to statement `stop`.
    let through = |b: usize, stop: usize, mut live: BTreeSet<u32>| {
        live.extend(term_uses(b));
        for op in body.blocks[b].ops[stop..].iter().rev() {
            let (uses, def) = op_effect(op);
            if let Some(d) = def {
                live.remove(&d);
            }
            live.extend(uses);
        }
        live
    };
    let succ: Vec<Vec<usize>> = body.blocks.iter().map(|b| successors(&b.term)).collect();
    let mut live_in: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); n];
    let mut changed = true;
    let mut rounds = 0;
    while changed && rounds < 1000 {
        changed = false;
        rounds += 1;
        for b in (0..n).rev() {
            let out: BTreeSet<u32> = succ[b].iter().flat_map(|&s| live_in[s].iter().copied()).collect();
            let inn = through(b, 0, out);
            if inn != live_in[b] {
                live_in[b] = inn;
                changed = true;
            }
        }
    }
    points
        .iter()
        .map(|&pt| {
            let (b, op) = point_parts(pt);
            let out: BTreeSet<u32> = succ[b].iter().flat_map(|&s| live_in[s].iter().copied()).collect();
            (pt, through(b, op, out))
        })
        .collect()
}

/// The locals set once, as a whole, to the value of an expression that reads only plain locals
/// and constants and cannot be undefined, with that expression: the facts `x == e` the
/// relation at a cut point may keep for them (a flag computed from an argument, which the
/// binary computes again where it tests it and keeps nowhere).
fn definitions(p: &Program, f: &crate::c::ast::Func, body: &Body, plain: &[bool]) -> Vec<(u32, Expr)> {
    use crate::c::ast::OpKind;
    fn pure(p: &Program, e: &Expr, plain: &[bool]) -> bool {
        match &e.kind {
            EK::Const(_) => true,
            EK::Load(x) => matches!(x.kind, EK::Local(i) if plain.get(i as usize).copied().unwrap_or(false)),
            EK::Cast(x) | EK::BitNot(x) | EK::LogNot(x) => !p.is_float(x.ty) && pure(p, x, plain),
            EK::Bin(op, a, b) => {
                !matches!(
                    op,
                    BinOp::Div | BinOp::Rem | BinOp::Shl | BinOp::Shr | BinOp::CheckedIndex { .. }
                ) && !(p.is_signed(e.ty) && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul))
                    && !p.is_float(a.ty)
                    && pure(p, a, plain)
                    && pure(p, b, plain)
            }
            _ => false,
        }
    }
    // How often each local is written, anywhere.
    fn writes(e: &Expr, count: &mut HashMap<u32, usize>) {
        if let EK::Assign(l, _) | EK::AssignOp(l, ..) = &e.kind
            && let EK::Local(v) = l.kind
        {
            *count.entry(v).or_default() += 1;
        }
        e.children().into_iter().for_each(|c| writes(c, count));
    }
    let mut count: HashMap<u32, usize> = HashMap::new();
    for b in &body.blocks {
        for op in &b.ops {
            match &op.kind {
                OpKind::Eval(e) => writes(e, &mut count),
                OpKind::Init { var, items, .. } => {
                    *count.entry(*var).or_default() += 1;
                    items.iter().for_each(|x| writes(&x.1, &mut count));
                }
            }
        }
        if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term {
            writes(e, &mut count);
        }
    }
    let mut found: Vec<(u32, Expr)> = Vec::new();
    for b in &body.blocks {
        for op in &b.ops {
            let (_, def) = op_effect(op);
            let Some(v) = def else { continue };
            let e = match &op.kind {
                OpKind::Eval(e) => match &e.kind {
                    EK::Assign(_, r) => (**r).clone(),
                    _ => continue,
                },
                OpKind::Init { items, .. } => match &items[..] {
                    [(0, e)] => e.clone(),
                    _ => continue,
                },
            };
            if plain.get(v as usize).copied().unwrap_or(false)
                && !matches!(e.kind, EK::Const(_))
                && pure(p, &e, plain)
                && !p.is_float(e.ty)
            {
                found.push((v, e));
            }
        }
    }
    found.retain(|(v, _)| count.get(v) == Some(&1));
    found
        .into_iter()
        .map(|(v, e)| {
            let ty = f.locals[v as usize].ty;
            let loc = e.loc;
            let lv = Expr {
                kind: EK::Local(v),
                ty,
                loc: e.loc,
            };
            let load = Expr {
                kind: EK::Load(Box::new(lv)),
                ty,
                loc: e.loc,
            };
            let rhs = if e.ty == ty {
                e
            } else {
                Expr {
                    loc: e.loc,
                    ty,
                    kind: EK::Cast(Box::new(e)),
                }
            };
            let eq = Expr {
                kind: EK::Bin(BinOp::Eq, Box::new(load), Box::new(rhs)),
                ty: crate::c::ast::INT,
                loc,
            };
            (v, eq)
        })
        .collect()
}

/// The value of a term for an input that takes the sampled path (a model of its condition;
/// what the model leaves open, a sample of the rest): terms equal on the path have the same
/// value, and terms with the same value are likely to be equal on it.
fn fingerprint(ctx: &Ctx, t: T, model: &crate::term::Env) -> u64 {
    ctx.tm.eval(t, model, &mut HashMap::new())
}

/// Targets from a read-only table of Thumb addresses. GCC can put one after
/// `adr rn, table; ldr pc, [rn, index, lsl #2]`. Use the ELF data range to
/// bound the scan. These addresses only suggest cut points.
fn absolute_table(image: &Image, range: Code, pc: u32, base_reg: u8) -> Option<Vec<u32>> {
    use crate::thumb::decode::{Op, decode};
    let table = [2, 4].into_iter().find_map(|len| {
        let at = pc.checked_sub(len).filter(|&a| range.contains(a))?;
        let adr = decode(image.read(at, len)?, at, false)?;
        if let Op::Adr { rd, target } = adr.op
            && rd == base_reg
            && u32::from(adr.len) == len
            && target >= pc.checked_add(4)?
        {
            Some(target)
        } else {
            None
        }
    })?;
    let &(_, end) = image.data_ranges.iter().find(|&&(start, _)| start == table)?;
    let mut targets = Vec::new();
    for at in (table..end).step_by(4).take(1024) {
        if end - at < 4 {
            break;
        }
        let word = u32::from_le_bytes(image.read_const(at, 4)?.try_into().ok()?);
        let target = word & !1;
        if word & 1 == 0 || !range.contains(target) || image.is_data_in_code(target) {
            break;
        }
        targets.push(target);
    }
    Some(targets)
}

/// Addresses of the function's instructions reached by following branches
/// from its entry. They can be candidates for points where the binary meets
/// the source after the same stores.
fn machine_points(image: &Image, range: Code) -> (Vec<u32>, HashSet<u32>) {
    use crate::thumb::decode::{Addr, Cond, Offset, Op, decode};
    let inside = |a: u32| range.contains(a);
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    let mut work = vec![range.start()];
    let mut back = HashSet::new();
    while let Some(a) = work.pop() {
        if !inside(a) || image.is_data_in_code(a) || seen.len() > 20_000 || !seen.insert(a) {
            continue;
        }
        let Some(insn) = image
            .read(a, 4)
            .or_else(|| image.read(a, 2))
            .and_then(|b| decode(b, a, false))
        else {
            continue;
        };
        let next = a.wrapping_add(insn.len as u32);
        if let Op::B { target, .. } | Op::Cbz { target, .. } = insn.op
            && target <= a
            && inside(target)
        {
            back.insert(target);
        }
        match insn.op {
            Op::B { cond: Cond::Al, target } => work.push(target),
            Op::B { target, .. } | Op::Cbz { target, .. } => work.extend([target, next]),
            Op::TableBranch { rn: 15, half, .. } => {
                work.extend(crate::thumb::exec::table_targets(image, a, half).into_iter().flatten());
            }
            Op::Load {
                rt: 15,
                size: 4,
                addr:
                    Addr::Base {
                        rn,
                        offset: Offset::Reg { shift: 2, .. },
                        index: true,
                        wback: false,
                    },
                ..
            } => {
                work.extend(absolute_table(image, range, a, rn).into_iter().flatten());
            }
            Op::Bx { .. } | Op::TableBranch { .. } | Op::Udf => {}
            Op::Load { rt: 15, .. } | Op::Dp { rd: Some(15), .. } => {}
            Op::LoadMulti { regs, .. } if regs & 0x8000 != 0 => {}
            _ => work.push(next),
        }
    }
    // (A segment starts with the flags unknown: not where the code still tests flags an earlier
    // instruction set.)
    (
        seen.into_iter().filter(|&a| !flags_live(image, a, range)).collect(),
        back,
    )
}

/// Immediately after an ordinary Thumb call.
fn after_call(image: &Image, pc: u32) -> bool {
    use crate::thumb::decode::{Op, decode};
    [2, 4].into_iter().any(|n| {
        let a = pc.wrapping_sub(n);
        image
            .read(a, n)
            .and_then(|b| decode(b, a, false))
            .is_some_and(|ins| u32::from(ins.len) == n && matches!(ins.op, Op::Bl { .. } | Op::Blx { .. }))
    })
}

/// Whether the instructions from `a` on may read a condition flag before setting it (followed
/// along the way the code falls through).
fn flags_live(image: &Image, mut a: u32, range: Code) -> bool {
    use crate::thumb::decode::{Cond, DpOp, Op, Operand, decode};
    const N: u8 = 1;
    const Z: u8 = 2;
    const C: u8 = 4;
    const V: u8 = 8;
    let mut set = 0u8;
    for _ in 0..24 {
        if set == N | Z | C | V {
            return false;
        }
        if !range.contains(a) || image.is_data_in_code(a) {
            return true;
        }
        let Some(insn) = image
            .read(a, 4)
            .or_else(|| image.read(a, 2))
            .and_then(|b| decode(b, a, false))
        else {
            return true;
        };
        let next = a.wrapping_add(insn.len as u32);
        match insn.op {
            Op::B { cond: Cond::Al, target } => {
                a = target;
                continue;
            }
            Op::B { cond, .. } | Op::It { cond, mask: 8 } => {
                let reads = match cond {
                    Cond::Eq | Cond::Ne => Z,
                    Cond::Mi | Cond::Pl => N,
                    Cond::Cs | Cond::Cc => C,
                    Cond::Vs | Cond::Vc => V,
                    Cond::Hi | Cond::Ls => C | Z,
                    Cond::Ge | Cond::Lt => N | V,
                    Cond::Gt | Cond::Le => N | Z | V,
                    Cond::Al => 0,
                };
                if reads & !set != 0 {
                    return true;
                }
                // A single conditional move can use the flags just set
                // and leave them for a following branch. Decode the slot in
                // IT state: a narrow MOV there does not set flags.
                if matches!(insn.op, Op::It { .. }) {
                    let Some(mov) = image
                        .read(next, 4)
                        .or_else(|| image.read(next, 2))
                        .and_then(|b| decode(b, next, true))
                    else {
                        return true;
                    };
                    if !matches!(
                        mov.op,
                        Op::Dp {
                            op: DpOp::Mov,
                            s: false,
                            rd: Some(0..=14),
                            src: Operand::Imm { .. },
                            ..
                        }
                    ) {
                        return true;
                    }
                    a = next.wrapping_add(u32::from(mov.len));
                    continue;
                }
            }
            Op::It { .. } => return true,
            Op::Dp {
                op: DpOp::Adc | DpOp::Sbc,
                ..
            } => return true,
            Op::Dp {
                op: DpOp::Add | DpOp::Sub | DpOp::Rsb,
                s: true,
                ..
            } => set |= N | Z | C | V,
            Op::Dp { s: true, .. } | Op::ShiftReg { s: true, .. } => set |= N | Z | C,
            Op::Mul { s: true, .. } => set |= N | Z,
            // (A call leaves them undefined; a return ends the function.)
            Op::Bl { .. } | Op::Blx { .. } | Op::Bx { .. } => return false,
            Op::Load { rt: 15, .. } | Op::Dp { rd: Some(15), .. } => return false,
            Op::LoadMulti { regs, .. } if regs & 0x8000 != 0 => return false,
            Op::TableBranch { .. } | Op::Udf | Op::Unsupported(_) => return true,
            _ => {}
        }
        a = next;
    }
    true
}

/// Branch decisions of the `i`-th sampled path: first every branch taken, then none, then
/// mixtures, so that each conditional is seen both ways.
fn pattern(i: usize, len: usize) -> Vec<bool> {
    match i {
        0 => Vec::new(),
        1 => vec![false; len],
        _ => {
            let mut x = 0x9e37_79b9_7f4a_7c15u64 ^ (i as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x & 1 == 1
                })
                .collect()
        }
    }
}

/// Distance of every block of a body (its successors `succ`) to the nearest of the blocks `to`,
/// along its edges (`u32::MAX`: none of them can be reached from it).
pub(super) fn distances(succ: &[Vec<usize>], to: &[usize]) -> Vec<u32> {
    let n = succ.len();
    let mut pred: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (b, ss) in succ.iter().enumerate() {
        for &x in ss.iter().filter(|&&x| x < n) {
            pred[x].push(b);
        }
    }
    let mut d = vec![u32::MAX; n];
    let mut queue = std::collections::VecDeque::new();
    for &t in to.iter().filter(|&&t| t < n) {
        if d[t] == u32::MAX {
            d[t] = 0;
            queue.push_back(t);
        }
    }
    while let Some(b) = queue.pop_front() {
        for &x in &pred[b] {
            if d[x] == u32::MAX {
                d[x] = d[b] + 1;
                queue.push_back(x);
            }
        }
    }
    d
}

/// Where the sampling of a function stands: the samples, the decisions of each, and how many
/// samples arrive at each point watched.
struct Sampling<'w> {
    sites: &'w [Vec<Site>],
    c_watch: &'w [usize],
    m_watch: &'w [u32],
    out: Vec<Sample>,
    seen: HashSet<Vec<bool>>,
    taken_all: Vec<Vec<bool>>,
    visits: HashMap<usize, usize>,
    /// (point, block before it) of the arrivals seen.
    froms: HashSet<(usize, usize)>,
    runs: u64,
    /// Steps the samples have taken, and that they may take in all (`SAMPLE_STEP_PATHS`).
    steps: u64,
    max_steps: u64,
}

impl Sampling<'_> {
    /// Run one path with the decisions given (and the steering, from position 0), the source
    /// stopping at its `stop`-th arrival at a point watched (0: never by count), at most `cap`
    /// work.  The sample is kept if it is new and some input takes it.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        ctx: &mut Ctx,
        job: &Job,
        pre: &[T],
        decisions: (Vec<bool>, usize, Option<u64>),
        stop: usize,
        steer: Option<crate::c::exec::Steer>,
        depth: usize,
        cap: u64,
    ) -> Option<Directed> {
        let i = self.runs;
        self.runs += 1;
        let saved = (ctx.work_limit, ctx.max_terms, ctx.deadline);
        let cap = cap.min(saved.0.saturating_sub(ctx.work()));
        // A solver of its own: the function's holds the circuits of every term it was asked
        // about so far, and each question pays for propagating through all of them.  Nothing
        // a sample asks is part of a proof.  (A branch the solver cannot decide quickly is
        // taken as it comes: a sample may then follow a path no input takes, which only
        // makes it useless; one that some input takes keeps the model found at its end.)
        let own = super::sample_prover(ctx);
        let since = own.counters();
        let before = (ctx.tm.len() as u64, ctx.prover.counters().3);
        let main = std::mem::replace(&mut ctx.prover, own);
        if crate::workprof::enabled() {
            crate::workprof::rebase(before, (ctx.tm.len() as u64, ctx.prover.counters().3));
        }
        ctx.set_budget(ctx.work().saturating_add(cap), saved.1, saved.2);
        let (decisions, steer_from, replay_seed) = decisions;
        let seed = replay_seed.unwrap_or(0x5eed_0001 + i);
        let directed = steer.is_some();
        ctx.steer_from = if directed { steer_from } else { usize::MAX };
        ctx.limits.max_depth = depth;
        ctx.decisions = decisions;
        ctx.restart(pre);
        let start = crate::term::Env {
            seed,
            ..Default::default()
        };
        ctx.sample_model = Some((Box::new(start), 0));
        let ctl = SegCtl {
            c_cuts: self.c_watch,
            chains: self.sites,
            m_cuts: self.m_watch,
            stop,
            sample: true,
            steer,
            ..Default::default()
        };
        let (t0, p0, q0) = (ctx.tm.len(), ctx.prover.counters().3, ctx.prover.counters());
        // (No more steps than are left of the samples' allowance: a path cut short by it is
        // truncated, and not kept.)
        let max_steps = ctx.limits.max_steps;
        ctx.limits.max_steps = max_steps.min(self.max_steps.saturating_sub(self.steps));
        let follow_model = std::mem::replace(&mut ctx.follow_model, replay_seed.is_some());
        let r = run_seg(ctx, job, &ctl);
        ctx.follow_model = follow_model;
        ctx.limits.max_steps = max_steps;
        self.steps += ctx.steps;
        let last_model = ctx.sample_model.take();
        if std::env::var_os("CVERIF_DEBUG_JOINS").is_some() {
            eprintln!(
                "  sample {i}: {} terms, {} propagations, {:?} counters before {:?} after, {} decisions, {:?}",
                ctx.tm.len() - t0,
                ctx.prover.counters().3 - p0,
                q0,
                ctx.prover.counters(),
                ctx.pos,
                r.as_ref().err()
            );
        }
        ctx.steer_from = usize::MAX;
        ctx.steer = None;
        let taken = ctx.decisions[..ctx.pos.min(ctx.decisions.len())].to_vec();
        let mut kept = false;
        let info = match (&r, ctl.steer.is_some()) {
            (Ok(end), true) => end.cx.steer.as_ref().map(|st| Directed {
                reached: st.next == st.goals.len(),
                taken: taken.clone(),
                open: st.open.clone(),
            }),
            _ => None,
        };
        if std::env::var_os("CVERIF_DEBUG_JOINS").is_some()
            && let Ok(end) = &r
            && let Some(st) = &end.cx.steer
        {
            eprintln!(
                "  directed {i} to {:?}: reached {} of {}, stopped {}, new {}, {} decisions, arrivals {:?}",
                st.goals.first().map(|g| point_parts(g.0)),
                st.next,
                st.goals.len(),
                st.stopped,
                !self.seen.contains(&taken),
                taken.len(),
                end.cx
                    .cut_snaps
                    .iter()
                    .map(|x| point_parts(x.block).0)
                    .collect::<Vec<_>>()
            );
        }
        match r {
            Ok(end) if self.seen.insert(taken.clone()) => {
                let mut known = ctx.pc.clone();
                let pc_len = known.len();
                known.extend_from_slice(&ctx.ub);
                // (The input the sample went by, if it satisfies all that holds on the path.)
                let mut memo = HashMap::new();
                let found = match last_model {
                    Some((env, _)) if known.iter().all(|&c| ctx.tm.eval(c, &env, &mut memo) == 1) => Some(env),
                    _ => {
                        let never = ctx.tm.fals();
                        match ctx.prove_in("sample_model", &known, never) {
                            crate::bv::Verdict::Refuted(env) => Some(env),
                            _ => None,
                        }
                    }
                };
                if let Some(env) = found {
                    let mut model = *env;
                    model.seed = seed;
                    self.taken_all.push(taken);
                    let stopped = match &end.cx.steer {
                        Some(st) => st.stopped,
                        None => stop > 0 && end.cx.cut_snaps.len() >= stop,
                    };
                    let (mut c, mut m) = (end.cx.cut_snaps, end.m.cut_snaps);
                    if stopped {
                        // A prefix: where either side was after the source's last event, the
                        // other may not have got to yet.
                        let last = end.cx.events.len() as u32;
                        c.retain(|x| x.nev < last);
                        m.retain(|x| x.nev < last);
                    }
                    let points: BTreeSet<usize> = c.iter().map(|x| x.block).collect();
                    for p in points {
                        *self.visits.entry(p).or_default() += 1;
                    }
                    self.froms.extend(c.iter().filter_map(|x| Some((x.block, x.from?))));
                    self.out.push((
                        Explored {
                            c,
                            m,
                            m_lits: Vec::new(),
                            c_known: 0,
                            env: None,
                            back: Vec::new(),
                            known,
                            pc_len,
                            bound: end.bound,
                            bound_dyn: end.bound_dyn,
                            model: ctx.ub.iter().filter(|u| ctx.model.contains(u)).copied().collect(),
                            asked: Default::default(),
                            others: Vec::new(),
                            alt: None,
                        },
                        model,
                    ));
                    kept = true;
                }
            }
            Ok(_) => {}
            Err(e) => {
                if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                    eprintln!("join sample {i}{}: {e:?}", if directed { " (directed)" } else { "" });
                }
            }
        }
        let before = (ctx.tm.len() as u64, ctx.prover.counters().3);
        let own = std::mem::replace(&mut ctx.prover, main);
        super::keep_sample_prover(ctx, own, since);
        if crate::workprof::enabled() {
            crate::workprof::rebase(before, (ctx.tm.len() as u64, ctx.prover.counters().3));
        }
        ctx.set_budget(saved.0, saved.1, saved.2);
        if !directed {
            return kept.then(|| Directed {
                reached: false,
                taken: Vec::new(),
                open: Vec::new(),
            });
        }
        info
    }

    /// A path from the variations of the paths so far: every other one from a path already
    /// seen with one decision the other way (both sides of the conditionals the paths so far
    /// reach), the others random.  Prefixes of several lengths, whole paths too: in a large
    /// function a whole path costs much, and goes round its loops until the depth runs out.
    fn random(&mut self, ctx: &mut Ctx, job: &Job, pre: &[T], i: usize, cap: u64) -> bool {
        let decisions = match self.taken_all.len() {
            n if i >= 2 && i.is_multiple_of(2) && n > 0 => {
                let r = pattern(i, 64);
                let base = &self.taken_all[(i / 2) % n];
                if base.is_empty() {
                    r
                } else {
                    let at = r.iter().take(16).fold(0usize, |a, &b| a * 2 + usize::from(b)) % base.len();
                    let mut d = base[..at].to_vec();
                    d.push(!base[at]);
                    d.extend_from_slice(&r[d.len().min(r.len())..]);
                    d
                }
            }
            _ => pattern(i, 64),
        };
        let stop = [8, 16, 0, 32][i % 4];
        self.run(ctx, job, pre, (decisions, usize::MAX, None), stop, None, 64, cap)
            .is_some()
    }
}

/// What a directed path did: whether it got to its goals, its decisions, and those that were
/// open (`c::exec::Steer::open`).
struct Directed {
    reached: bool,
    taken: Vec<bool>,
    open: Vec<(usize, usize)>,
}

/// Paths of the function, with the state of both sides at every arrival at the points watched.
/// Like `explore`, they prove nothing; they only show where to cut and what to guess.
///
/// Random paths first (up to a sixth of the budget).  Then each point that fewer than two of
/// the paths so far arrive at is gone to on purpose, loop heads first: the source is steered
/// at each of its conditional branches towards the point (`c::exec::Steer`), and once there,
/// on to its next event; the binary's branches follow from the source's on the path (they test
/// the same conditions), and those that do not are random.  A loop's head is gone to twice,
/// which shows how its variables move.  Then each way into a join (a predecessor of its
/// block) that no path came by.  A path that does not get there (its way is ruled out by what
/// it did before) is tried again from its last open decision taken the other way, the
/// decisions before replayed, up to `DIRECTED_TRIES` paths per goal.
#[allow(clippy::too_many_arguments)]
fn sample(
    ctx: &mut Ctx,
    job: &Job,
    pre: &[T],
    body: &Body,
    heads: &HashSet<usize>,
    inlined: Option<&Chains>,
    c_watch: &[usize],
    m_watch: &[u32],
    seeds: &[Seed],
) -> Vec<Sample> {
    let debug = std::env::var_os("CVERIF_DEBUG_LOOPS").is_some();
    // Watch block entries inside the call too, so a short prefix
    // can sample the loop before the callee reaches its last call.
    let mut all = c_watch.to_vec();
    if let Some(chains) = inlined {
        for (k, frames) in chains.frames.iter().enumerate().skip(1) {
            let fid = frames.last().expect("an activation").fid;
            if let Some(body) = &job.prog.funcs[fid as usize].body {
                all.extend((0..body.blocks.len()).map(|b| b | k << CHAIN_SHIFT));
            }
        }
    }
    let mut st = Sampling {
        sites: inlined.map_or(&[], |c| &c.sites),
        c_watch: &all,
        m_watch,
        out: Vec::new(),
        seen: HashSet::new(),
        taken_all: Vec::new(),
        visits: HashMap::new(),
        froms: HashSet::new(),
        runs: 0,
        steps: 0,
        max_steps: ctx.limits.max_steps.saturating_mul(SAMPLE_STEP_PATHS),
    };
    let saved_writes = ctx.sample_writes_left.replace(SAMPLE_WRITES);
    let budget_left = |st: &Sampling, ctx: &Ctx| st.steps < st.max_steps && ctx.sample_writes_left != Some(0);
    // At most half of what is left of the budget; one path at most a tenth of that, or a
    // quarter for a directed one (it goes where the random ones did not get to).
    let w0 = ctx.work();
    let share = ctx.work_limit.saturating_sub(w0) / 2;
    let used = |ctx: &Ctx| ctx.work() - w0;
    // Replay a path already found through the loop and vary its later choices.
    // This gives the sampler paths through parts of the body that are hard to reach.
    'seeds: for (decisions, seed) in seeds {
        if !budget_left(&st, ctx) {
            break;
        }
        let _ = st.run(
            ctx,
            job,
            pre,
            (decisions.clone(), usize::MAX, *seed),
            0,
            None,
            160,
            share / 4,
        );
        for at in (decisions.len() / 2..decisions.len()).step_by(2).take(16) {
            if used(ctx) >= share / 3 || !budget_left(&st, ctx) {
                break 'seeds;
            }
            let mut other = decisions[..at].to_vec();
            other.push(!decisions[at]);
            let _ = st.run(ctx, job, pre, (other, usize::MAX, *seed), 0, None, 160, share / 4);
        }
    }
    let mut i = 0;
    while i < MAX_SAMPLES
        && st.out.len() < SAMPLES * 8
        && used(ctx) < share / 3
        && budget_left(&st, ctx)
        && ctx.check_deadline().is_ok()
    {
        st.random(ctx, job, pre, i, share / 4);
        i += 1;
    }
    let succ: Vec<Vec<usize>> = body.blocks.iter().map(|b| successors(&b.term)).collect();
    let rets: Vec<usize> = (0..body.blocks.len())
        .filter(|&b| matches!(body.blocks[b].term, Term::Ret(_)))
        .collect();
    let after = std::rc::Rc::new(distances(&succ, &rets));
    let mut maps: HashMap<usize, std::rc::Rc<Vec<u32>>> = HashMap::new();
    let mut map_to = |b: usize| -> std::rc::Rc<Vec<u32>> {
        maps.entry(b)
            .or_insert_with(|| std::rc::Rc::new(distances(&succ, &[b])))
            .clone()
    };
    // What to go to: (the point, by way of this block first, the goals).  Every loop needs a
    // cut point, so the points at loops' heads come first; then the others in the order paths
    // reach them; then each way into a join that no path came by yet (where the compiler
    // duplicated the code after the join, every way in must be seen to choose the addresses).
    let order: Vec<usize> = (c_watch.iter().copied())
        .filter(|&s| heads.contains(&point_parts(s).0))
        .chain(c_watch.iter().copied().filter(|&s| !heads.contains(&point_parts(s).0)))
        .collect();
    type Goals = Vec<(usize, std::rc::Rc<Vec<u32>>, bool)>;
    let mut jobs: Vec<(usize, Option<usize>, Goals)> = Vec::new();
    for &s in &order {
        let b = point_parts(s).0;
        let map = map_to(b);
        if map.first().is_none_or(|&d| d == u32::MAX) {
            continue;
        }
        let goals = if heads.contains(&b) {
            vec![(s, map.clone(), false), (s, map, false)]
        } else {
            vec![(s, map, false)]
        };
        jobs.push((s, None, goals));
    }
    for &s in &order {
        let (b, op) = point_parts(s);
        if op != 0 {
            continue;
        }
        let map = map_to(b);
        let preds: Vec<usize> = (0..succ.len())
            .filter(|&p| succ[p].contains(&b) && map_to(p).first().is_some_and(|&d| d != u32::MAX))
            .collect();
        if preds.len() < 2 {
            continue;
        }
        for &p in preds.iter().take(4) {
            jobs.push((s, Some(p), vec![(p, map_to(p), true), (s, map.clone(), false)]));
        }
    }
    let mut directed = 0;
    for (s, via, goals) in jobs {
        let done = |st: &Sampling| match via {
            None => st.visits.get(&s).copied().unwrap_or(0) >= 2,
            Some(p) => st.froms.contains(&(s, p)),
        };
        if done(&st) {
            continue;
        }
        // Depth first over the open decisions: a path that does not get there is tried again
        // from its last open decision taken the other way, the decisions before it replayed
        // (the paths share that prefix).
        let mut tries: Vec<(Vec<bool>, usize)> = vec![(pattern(0x1000 + directed, 256), 0)];
        // (Each branch is tried the other way once per goal: a path that goes round a loop
        // once more and then fails the same way is not worth trying again.)
        let mut flipped: HashSet<(usize, bool)> = HashSet::new();
        let mut runs = 0;
        while let Some((decisions, from)) = tries.pop() {
            if runs >= DIRECTED_TRIES || done(&st) {
                break;
            }
            if used(ctx) >= share || !budget_left(&st, ctx) || ctx.check_deadline().is_err() {
                break;
            }
            runs += 1;
            directed += 1;
            let steer = crate::c::exec::Steer::new(goals.clone(), after.clone());
            let cap = (share / 4).min(share.saturating_sub(used(ctx)));
            let Some(d) = st.run(ctx, job, pre, (decisions, from, None), 0, Some(steer), 256, cap) else {
                continue;
            };
            // Reached: another way there, for a second sample, from its last open decision.
            let open: Vec<(usize, usize)> = if d.reached {
                d.open.last().copied().into_iter().collect()
            } else {
                d.open.clone()
            };
            for (p, b) in open {
                if p < from || p >= d.taken.len() || !flipped.insert((b, !d.taken[p])) {
                    continue;
                }
                let mut again = d.taken[..p].to_vec();
                again.push(!d.taken[p]);
                again.extend(pattern(0x2000 + directed + p, 256));
                tries.push((again, p + 1));
            }
        }
    }
    let after_directed = used(ctx);
    if debug {
        eprintln!(
            "join samples: {} kept of {} run ({directed} directed), work {after_directed} to the end of the directed ones, {} in all",
            st.out.len(),
            st.runs,
            used(ctx)
        );
    }
    ctx.decisions.clear();
    ctx.sample_writes_left = saved_writes;
    st.out
}

/// What the pairing needs to know of the source's locals.
struct Locals {
    /// Calls preceding a test that itself calls into inlined code.
    before_test: HashSet<usize>,
    /// Live at each candidate point (`live_at`).
    live: HashMap<usize, BTreeSet<u32>>,
    plain: Vec<bool>,
    /// Locals with a definition fact (`definitions`): the relation keeps them without a
    /// machine location.
    derived: BTreeSet<u32>,
    /// Blocks at the head of loops (see `CLoop::cands`).
    heads: HashSet<usize>,
    body_entries: HashSet<usize>,
    /// The segment checker will also cut loops inside an inlined callee.
    nested: bool,
    /// Flag words: locals the function sets or clears bits of with a constant (`flags |=
    /// 16`), which alone may be kept in part (`MASKED`).
    flag_words: BTreeSet<u32>,
}

/// Locals given a bitwise operation with a constant (`x |= k`, `x &= ~k`, `x ^= k`).
fn flag_words(body: &Body) -> BTreeSet<u32> {
    use crate::c::ast::BinOp;
    fn konst(e: &Expr) -> bool {
        match &e.kind {
            EK::Const(_) => true,
            EK::Cast(x) | EK::BitNot(x) => konst(x),
            _ => false,
        }
    }
    fn bitwise(e: &Expr) -> bool {
        match &e.kind {
            EK::Cast(x) => bitwise(x),
            EK::Bin(BinOp::Or | BinOp::And | BinOp::Xor, a, b) => konst(a) || konst(b),
            _ => false,
        }
    }
    fn walk(e: &Expr, out: &mut BTreeSet<u32>) {
        if let EK::AssignOp(l, r, _) = &e.kind
            && let EK::Local(v) = l.kind
            && bitwise(r)
        {
            out.insert(v);
        }
        e.children().into_iter().for_each(|c| walk(c, out));
    }
    let mut out = BTreeSet::new();
    for e in body.exprs() {
        walk(e, &mut out);
    }
    out
}

fn local_value(ctx: &mut Ctx, job: &Job, mem: &Mem, i: u32) -> T {
    let p = job.prog;
    let f = &p.funcs[job.fid as usize];
    let l = &f.locals[i as usize];
    let base = ctx.private_base(&format!("&{}.{}#{i}@1", f.name, l.name));
    let size = p.size_of(l.ty).unwrap_or(4) as u8;
    c_read(ctx, job, mem, Place::Mem { base, off: 0, size })
}

/// How well the state of the binary at an arrival at `a` matches the source's at `s`: the
/// world memory written the same number of times, the live locals the registers hold, and
/// those they do not hold (with their values).
type Sample = (Explored, crate::term::Env);

fn likeness(
    ctx: &mut Ctx,
    job: &Job,
    info: &Locals,
    model: &crate::term::Env,
    c: &CutSnap,
    m: &MachSnap,
) -> (bool, usize, Vec<(u32, T)>) {
    let regs: Vec<(T, u64)> = m.regs[..13].iter().map(|&r| (r, fingerprint(ctx, r, model))).collect();
    let mut held = 0;
    let mut missing = Vec::new();
    for &i in info.live.get(&c.block).into_iter().flatten() {
        if !info.plain.get(i as usize).copied().unwrap_or(false) || info.derived.contains(&i) {
            continue;
        }
        let v = local_value(ctx, job, &c.mem, i);
        if ctx.mentions_uninit(v) {
            continue;
        }
        let z = ctx.tm.resize(v, 32, false);
        let sx = ctx.tm.resize(v, 32, true);
        let (fz, fs) = (fingerprint(ctx, z, model), fingerprint(ctx, sx, model));
        if regs.iter().any(|&(r, fr)| r == z || r == sx || fr == fz || fr == fs) {
            held += 1;
        } else {
            missing.push((i, v));
        }
    }
    (c.mem.world.len() == m.mem.world.len(), held, missing)
}

/// Whether the binary at `a` keeps every live local of the source at `s`: one register holds
/// it at every arrival on the sampled paths (as a term, or equal to it on that path), or it has
/// the same constant value at every arrival, or a definition fact.  (One register for all
/// arrivals: a flag that is a constant on each path is equal on that path to any register the
/// path pins to the same constant.)
/// Where the binary keeps each live local found to be kept: (local, place, how: see `FORMS`).
/// (With the mask of a local kept in part, `MASKED`.)
type Kept = Vec<(u32, Place, usize, u32)>;

/// The form of a word that holds the bits of a mask of a 32-bit local, the others unrelated
/// (`View::Masked`): a flag word where the source set a bit the binary has yet to set.
const MASKED: usize = FORMS;

/// Most bits a word that holds a local in part may differ in.
const MASKED_BITS: u32 = 2;

/// How a register or a word of the frame may hold a local: zero-extended (or as it is),
/// sign-extended, or only its low byte or half-word, zero-extended (a `char` parameter kept
/// as `uxtb`: the rest of its bits are never used again).  As `View`s of the relation, in this
/// order, with the zero-extension decided by the widths (see `widen`).
const FORMS: usize = 4;

fn form_value(ctx: &mut Ctx, v: T, form: usize) -> Option<T> {
    let w = ctx.tm.width(v);
    match form {
        0 => Some(ctx.tm.resize(v, 32, false)),
        1 => Some(ctx.tm.resize(v, 32, true)),
        _ => {
            let bits = if form == 2 { 8 } else { 16 };
            (w > bits && w <= 32).then(|| {
                let lo = ctx.tm.extract(v, 0, bits);
                ctx.tm.zext(lo, 32)
            })
        }
    }
}

/// The addresses paired with one source point, with what each keeps where.
type Addresses = Vec<(u32, Kept)>;

fn kept(ctx: &mut Ctx, job: &Job, info: &Locals, samples: &[Sample], s: usize, a: u32) -> Option<Kept> {
    let live: Vec<u32> = (info.live.get(&s).into_iter().flatten())
        .copied()
        .filter(|&i| info.plain.get(i as usize).copied().unwrap_or(false) && !info.derived.contains(&i))
        .collect();
    if live.is_empty() {
        return Some(Vec::new());
    }
    // Where the binary may keep them: a register, or a word of its frame written at every
    // arrival.
    let sp0 = job.regs[13];
    let mut places: Option<Vec<Place>> = None;
    for (ex, _) in samples {
        for (_, m) in aligned(ex, s, a).unwrap_or_default() {
            let mut here: Vec<Place> = (0..13).map(Place::Reg).collect();
            // In an inlined loop the compiler can keep a caller's live
            // pointer in LR across the entire loop.
            if info.nested {
                here.push(Place::Reg(14));
            }
            for (base, off, size) in extents(ctx, &m.mem, &HashSet::new()).unwrap_or_default() {
                if base == sp0 {
                    let mut o = off & !3;
                    while o < off + size as i64 {
                        here.push(Place::Mem { base, off: o, size: 4 });
                        o += 4;
                    }
                }
            }
            places = Some(match places {
                None => here,
                Some(p) => p.into_iter().filter(|x| here.contains(x)).collect(),
            });
        }
    }
    let Some(places) = places else { return Some(Vec::new()) };
    // (Whether every arrival at `a` comes into the point the same way: a local the source
    // changed on that way may be kept in part, see `MASKED`.)
    let mut froms: BTreeSet<Option<usize>> = BTreeSet::new();
    for (ex, _) in samples {
        for (c, _) in aligned(ex, s, a).unwrap_or_default() {
            froms.insert(c.from);
        }
    }
    let one_way = froms.len() == 1;
    let mut found: Kept = Vec::new();
    let mut unkept = 0;
    for i in live {
        // First with samples of the inputs to choose what to ask the prover; where none of the
        // places is equal to the local that way, the prover for every place (a model of a
        // path condition says little about memory read on it).
        let mut held = false;
        let mut konst: Option<Option<u64>> = None;
        // (The same address of an object of the function at every arrival, such as a pointer
        // set back to the start of a local array: the relation keeps it as a value the
        // location has on every arrival, which the binary need not hold anywhere.)
        let mut fixed: Option<Option<T>> = None;
        // (per place: the bits in which it differed from the local, on the samples of the
        // inputs, where the local is a flag word: the same bits on every arrival where it
        // differed at all)
        let flag_word = info.flag_words.contains(&i);
        let mut differs: Vec<Option<u64>> = vec![if flag_word { Some(0) } else { None }; places.len()];
        for relaxed in [false, true] {
            // (per place: held in each of the `FORMS`)
            let mut held_at: Vec<[bool; FORMS]> = vec![[true; FORMS]; places.len()];
            konst = None;
            fixed = None;
            for (ex, model) in samples {
                for (c, m) in aligned(ex, s, a).unwrap_or_default() {
                    let v = local_value(ctx, job, &c.mem, i);
                    if ctx.mentions_uninit(v) {
                        continue;
                    }
                    let addr = (ctx.private_split(v))
                        .is_some_and(|(_, off)| ctx.tm.as_const(off).is_some())
                        .then_some(v);
                    fixed = Some(match fixed {
                        None => addr,
                        Some(prev) if prev == addr => addr,
                        Some(_) => None,
                    });
                    let k = ctx.tm.as_const(v);
                    konst = Some(match konst {
                        None => k,
                        Some(prev) if prev == k => k,
                        Some(_) => None,
                    });
                    let wants: Vec<Option<T>> = (0..FORMS).map(|f| form_value(ctx, v, f)).collect();
                    for (n, &place) in places.iter().enumerate() {
                        let got = m_read(ctx, job, (&m.regs, &m.fregs), &m.mem, place);
                        let both_const = ctx.tm.as_const(got).is_some() && k.is_some();
                        let fg = fingerprint(ctx, got, model);
                        if let Some(d) = differs[n] {
                            let x = (fg ^ fingerprint(ctx, v, model)) & 0xffff_ffff;
                            differs[n] = (ctx.tm.width(v) == 32 && ctx.tm.width(got) == 32)
                                .then_some(if x == 0 || d == 0 || x == d { d | x } else { u64::MAX })
                                .filter(|&d| d != u64::MAX);
                        }
                        for (form, want) in wants.iter().enumerate() {
                            let slot = &mut held_at[n][form];
                            if !*slot {
                                continue;
                            }
                            let Some(want) = *want else {
                                *slot = false;
                                continue;
                            };
                            let alike = relaxed || fg == fingerprint(ctx, want, model);
                            *slot = got == want || (!both_const && alike && same_on_path(ctx, ex, want, got));
                        }
                    }
                }
            }
            held = held_at.iter().any(|h| h.contains(&true));
            // A sample may make several locations look equal to a local. Keep each
            // candidate so that refuting one on another path does not lose the others.
            for (n, forms) in held_at.iter().enumerate() {
                if let Some(form) = forms.iter().position(|&matches| matches) {
                    found.push((i, places[n], form, 0));
                }
            }
            if held || matches!(konst, Some(Some(_)) | None) || matches!(fixed, Some(Some(_))) {
                break;
            }
        }
        if std::env::var_os("CVERIF_DEBUG_JOINS").is_some() {
            eprintln!(
                "  kept {:?}@{a:#x} local {i} {}: held {held} konst {konst:?}",
                point_parts(s),
                job.prog.funcs[job.fid as usize].locals[i as usize].name
            );
        }
        // A register that differs from a flag word in the same bit or two on every arrival
        // where it differs on the samples: kept in part (a guess like the others, which the
        // relation checks on the bits of the mask only).
        if !held
            && one_way
            && !matches!(konst, Some(Some(_)) | None)
            && let Some(n) = (0..places.len()).find(|&n| {
                differs[n].is_some_and(|d| d != 0 && d.count_ones() <= MASKED_BITS)
                    && matches!(places[n], Place::Reg(_))
            })
        {
            let mask = !(differs[n].unwrap_or(0) as u32);
            found.push((i, places[n], MASKED, mask));
            held = true;
        }
        if !held && !matches!(konst, Some(Some(_)) | None) && !matches!(fixed, Some(Some(_))) {
            // (At a loop's head one variable may be kept as a function of others: a count as
            // the distance between two pointers.  The relation may find that, from two arrivals.)
            if !info.heads.contains(&s) || unkept >= 1 {
                return None;
            }
            unkept += 1;
        }
    }
    Some(found)
}

/// The arrivals at `a` on a sampled path, each with the arrival at `s` after the same events.
fn aligned(ex: &Explored, s: usize, a: u32) -> Option<Vec<(&CutSnap, &MachSnap)>> {
    let mut cs: Vec<&CutSnap> = ex.c.iter().filter(|x| x.block == s).collect();
    let mut out = Vec::new();
    for m in ex.m.iter().filter(|x| x.pc == a) {
        let i = cs.iter().position(|c| c.nev == m.nev)?;
        out.push((cs.remove(i), m));
    }
    Some(out)
}

/// Pair source join points with machine addresses, from the sampled paths.  An address pairs
/// with a point if it is only reached where the source is at the point (after the same events),
/// the binary has done as many stores as the source, and it keeps every live local there
/// (`kept`).  A point may need several addresses: where the compiler duplicated the code after
/// the join (a test placed at the end of each arm), the arms meet at no single address, and
/// every arrival of the source at the point is an arrival of the binary at one of them.
fn pairs(
    ctx: &mut Ctx,
    job: &Job,
    info: &Locals,
    samples: &[Sample],
    c_pts: &[usize],
    m_pts: &[u32],
    back: &HashSet<u32>,
) -> Vec<(usize, u32, Kept)> {
    let debug = std::env::var_os("CVERIF_DEBUG_LOOPS").is_some();
    // (score, source point, addresses)
    let mut ranked: Vec<(bool, usize, Addresses)> = Vec::new();
    for &s in c_pts {
        if ctx.check_deadline().is_err() {
            break;
        }
        let visits: Vec<usize> = samples
            .iter()
            .map(|(ex, _)| ex.c.iter().filter(|x| x.block == s).count())
            .collect();
        // (A point seen on one path only says too little about what the binary keeps there.)
        if visits.iter().filter(|&&v| v > 0).count() < 2 {
            continue;
        }
        // Cheaply first (terms and samples of the inputs), then with the prover for the few
        // best addresses: what one path pins down (a flag that is a constant on it) the
        // binary may hold as a term equal to it on that path only.
        // ((arrivals, loop target, progress, live locals held), address, arrivals per sample)
        type Rank = (i64, bool, i64, i64);
        let mut cheap: Vec<(Rank, u32, Vec<usize>)> = Vec::new();
        for &a in m_pts {
            let (mut n, mut progress_sum, mut held_sum) = (0i64, 0i64, 0i64);
            let mut whole = true;
            let mut covered = vec![0usize; samples.len()];
            for (k, (ex, model)) in samples.iter().enumerate() {
                let Some(pairs) = aligned(ex, s, a) else {
                    whole = false;
                    break;
                };
                covered[k] = pairs.len();
                for (c, m) in pairs {
                    let (_, held, _) = likeness(ctx, job, info, model, c, m);
                    // How far the binary got since the last event: of the addresses that keep
                    // what the source has, the one it reaches first (a later one may be past a
                    // branch the source has yet to take, or past the next point's work).
                    let progress = (ex.m.iter().take_while(|x| !std::ptr::eq(*x, m)))
                        .filter(|x| x.nev == m.nev)
                        .count() as i64;
                    n += 1;
                    progress_sum += progress;
                    held_sum += held as i64;
                }
            }
            if whole && n > 0 {
                let head_miss = info.heads.contains(&point_parts(s).0) && !back.contains(&a);
                cheap.push(((-n, head_miss, 16 * progress_sum / n, -held_sum), a, covered));
            }
        }
        cheap.sort();
        if std::env::var_os("CVERIF_DEBUG_JOINS").is_some() {
            let shown: Vec<String> = cheap
                .iter()
                .take(6)
                .map(|c| format!("{:#x}:{:?}:{:?}", c.1, c.0, c.2))
                .collect();
            eprintln!("  candidates for {:?}: {}", point_parts(s), shown.join(" "));
        }
        // Addresses that together take every arrival, best first.
        // Where the binary duplicated the code after the join, which copy an arrival reaches
        // depends on the way it came, not on where it goes next: every arrival from one
        // predecessor of the point must be at the same address (an address past a branch the
        // source takes after the point splits the arrivals by that branch instead).
        type Froms = BTreeSet<Option<usize>>;
        let froms = |a: u32| -> Option<(Froms, Froms)> {
            let (mut here, mut elsewhere) = (BTreeSet::new(), BTreeSet::new());
            for (ex, _) in samples {
                let pairs = aligned(ex, s, a)?;
                for c in ex.c.iter().filter(|x| x.block == s) {
                    if pairs.iter().any(|p| std::ptr::eq(p.0, c)) {
                        here.insert(c.from);
                    } else {
                        elsewhere.insert(c.from);
                    }
                }
            }
            Some((here, elsewhere))
        };
        let mut chosen: Vec<(u32, Kept)> = Vec::new();
        let mut left = visits.clone();
        // (Tries of addresses reached from every way into the point, and of those reached from
        // some only: the copies of the code after a join that the compiler duplicated come
        // after all the others in the order of `cheap`, and get tries of their own.)
        let mut tried = [0; 2];
        for (_, a, covered) in &cheap {
            if left.iter().all(|&l| l == 0) || tried.iter().all(|&t| t >= 8) || chosen.len() >= 4 {
                break;
            }
            if covered.iter().zip(&left).any(|(c, l)| c > l) || covered.iter().all(|&c| c == 0) {
                continue;
            }
            let class = match froms(*a) {
                Some((here, elsewhere)) if here.is_disjoint(&elsewhere) => usize::from(!elsewhere.is_empty()),
                _ => continue,
            };
            if tried[class] >= 8 {
                continue;
            }
            tried[class] += 1;
            let Some(places) = kept(ctx, job, info, samples, s, *a) else {
                continue;
            };
            for (l, c) in left.iter_mut().zip(covered) {
                *l -= c;
            }
            chosen.push((*a, places));
        }
        let complete = left.iter().all(|&l| l == 0);
        if debug {
            eprintln!(
                "join point {:?}: visits {visits:?}, addresses {:x?}{}",
                point_parts(s),
                chosen.iter().map(|c| c.0).collect::<Vec<u32>>(),
                if complete { "" } else { " (incomplete)" }
            );
        }
        if complete && !chosen.is_empty() {
            let rotated_entry =
                info.body_entries.contains(&point_parts(s).0) && chosen.iter().any(|(pc, _)| back.contains(pc));
            ranked.push((!rotated_entry, s, chosen));
        }
    }
    // In a large conditional arm, try splitting the work between calls.
    // A join reached at different returns is a good landmark even when
    // samples through the arm are scarce. Prefer those copies together
    // over earlier joins that happen to match one of the returns.
    if !info.before_test.is_empty() {
        let entries = |s: usize, addrs: &Addresses| {
            (info.before_test.contains(&s) || (addrs.len() > 1 && point_parts(s).1 == 0 && !info.heads.contains(&s)))
                && addrs.iter().all(|(a, _)| after_call(job.image, *a))
        };
        if ranked
            .iter()
            .any(|(_, s, a)| info.before_test.contains(s) && entries(*s, a))
            && ranked.iter().any(|(_, s, a)| a.len() > 1 && entries(*s, a))
        {
            ranked.retain(|(_, s, a)| entries(*s, a));
        } else {
            ranked.retain(|(_, s, _)| !info.before_test.contains(s));
        }
    }
    // One point per address, and the order of arrivals the same on both sides on every path.
    let mut chosen: Vec<(usize, u32, Kept)> = Vec::new();
    // Prefer a join reached from both arms to a test at the start
    // of one arm. At the test the binary can already have performed
    // that arm's stores before entering the inlined code.
    if info.nested {
        ranked.sort_by_cached_key(|&(_, s, _)| {
            let from: HashSet<_> = samples
                .iter()
                .flat_map(|(ex, _)| ex.c.iter())
                .filter(|c| c.block == s)
                .map(|c| c.from)
                .collect();
            from.len() < 2
        });
    }
    ranked.sort_by_key(|&(after, _, _)| after);
    for (_, s, addrs) in ranked {
        if chosen.iter().any(|c| addrs.iter().any(|a| a.0 == c.1)) {
            continue;
        }
        let before = chosen.len();
        chosen.extend(addrs.into_iter().map(|(a, k)| (s, a, k)));
        let consistent = samples.iter().all(|(ex, _)| {
            let cs: Vec<usize> = (ex.c.iter())
                .filter(|x| chosen.iter().any(|c| c.0 == x.block))
                .map(|x| x.block)
                .collect();
            let ms: Vec<usize> = (ex.m.iter())
                .filter_map(|x| chosen.iter().find(|c| c.1 == x.pc).map(|c| c.0))
                .collect();
            cs == ms
        });
        if !consistent {
            chosen.truncate(before);
        }
    }
    chosen
}

/// What the pairing found the binary to keep where (`kept`), as candidates of the relation
/// (`build_cut` asks the prover about a few registers and frame cells only), and the facts
/// that a local is the value it was defined as.  Candidates are only guesses, checked with the
/// rest of the relation.
fn widen(ctx: &mut Ctx, job: &Job, cut: &mut Cut, info: &Locals, places: &Kept, defs: &[(u32, Expr)]) {
    let p = job.prog;
    let f = &p.funcs[job.fid as usize];
    for &(i, place, form, mask) in places {
        let base = ctx.private_base(&format!("&{}.{}#{i}@1", f.name, f.locals[i as usize].name));
        let Some(j) = cut
            .c_locs
            .iter()
            .position(|l| matches!(l.place, Place::Mem { base: b, off: 0, .. } if b == base))
        else {
            continue;
        };
        let Some(l) = cut.m_locs.iter_mut().find(|l| l.place == place) else {
            continue;
        };
        let w = l.width();
        let view = match (cut.c_locs[j].width(), form) {
            (32, MASKED) if w == 32 => View::Masked(mask),
            (_, MASKED) => continue,
            (_, 2) => View::Low(8),
            (_, 3) => View::Low(16),
            (cw, _) if cw == w => View::Same,
            (cw, 1) if cw < w => View::Sext,
            (cw, _) if cw < w => View::Zext,
            _ => continue,
        };
        if !l
            .cands
            .iter()
            .any(|c| matches!(c, Cand::Rel(k, v) if *k == j && *v == view))
        {
            l.cands.push(Cand::Rel(j, view));
        }
    }
    let live: Vec<u32> = info.live.get(&cut.c_block).into_iter().flatten().copied().collect();
    // A plain local that will be overwritten before it is read need not carry
    // the value sampled on the preceding iteration across this join.
    for (i, local) in f.locals.iter().enumerate() {
        if info.plain[i] && !live.contains(&(i as u32)) {
            let base = ctx.private_base(&format!("&{}.{}#{i}@1", f.name, local.name));
            if let Some(l) = cut
                .c_locs
                .iter_mut()
                .find(|l| matches!(l.place, Place::Mem { base: b, .. } if b == base))
            {
                l.cands.clear();
            }
        }
    }
    for (v, e) in defs {
        if live.contains(v) {
            cut.facts.push((e.clone(), true, 0));
        }
    }
}

/// Locations for all the private memory either side writes on the sampled paths, not only
/// where the path the relation was guessed from had written it on arrival: a location found
/// later at an arrival makes every segment be explored again (see `attempt_dirty`).
fn cover_all(ctx: &mut Ctx, samples: &[Sample], cut: &mut Cut) {
    let mut c_cover = Cover::default();
    let mut m_cover = Cover::default();
    for l in &cut.c_locs {
        if let Place::Mem { base, off, size } = l.place {
            c_cover.0.entry(base).or_default().extend(off..off + size as i64);
        }
    }
    for l in &cut.m_locs {
        if let Place::Mem { base, off, size } = l.place {
            m_cover.0.entry(base).or_default().extend(off..off + size as i64);
        }
    }
    let none = HashSet::new();
    for (ex, _) in samples {
        if let Some(c) = ex.c.last() {
            for (base, off, size) in extents(ctx, &c.mem, &cut.c_full).unwrap_or_default() {
                c_cover.add(&mut cut.c_locs, base, off, size);
            }
        }
        if let Some(m) = ex.m.last() {
            for (base, off, size) in extents(ctx, &m.mem, &none).unwrap_or_default() {
                m_cover.add(&mut cut.m_locs, base, off, size);
            }
        }
    }
}

/// Frame cells that nothing relates to the source yet, next to cells that hold bytes of a
/// source location: the bytes of that location at the same distance, as candidates.  (A
/// local array the source fills a byte at a time and the binary keeps in its frame: the bytes
/// not written yet on the paths sampled matched nothing, and with nothing relating them the
/// step would start with the source's and the binary's differing there.  At an arrival a
/// byte the source never wrote holds for any value, see `loops::defined_bytes`.)  Only a
/// guess, checked with the rest of the relation.
fn neighbours(cut: &mut Cut) {
    let mut add: Vec<(usize, Cand)> = Vec::new();
    for (i, l) in cut.m_locs.iter().enumerate() {
        let Place::Mem { base, off, size } = l.place else {
            continue;
        };
        if !l.cands.is_empty() {
            continue;
        }
        let near = cut.m_locs.iter().find_map(|o| {
            let Place::Mem {
                base: b, off: o_off, ..
            } = o.place
            else {
                return None;
            };
            if b != base {
                return None;
            }
            o.cands.iter().find_map(|c| {
                let (j, lo) = match *c {
                    Cand::Rel(j, View::Part(lo)) => (j, lo as i64),
                    Cand::Rel(j, View::Same) if cut.c_locs[j].width() > 8 => (j, 0),
                    _ => return None,
                };
                let at = lo + 8 * (off - o_off);
                let cw = cut.c_locs[j].width() as i64;
                let w = size as i64 * 8;
                (at >= 0 && at % 8 == 0 && at + w <= cw).then(|| {
                    let view = if w == cw { View::Same } else { View::Part(at as u8) };
                    Cand::Rel(j, view)
                })
            })
        });
        if let Some(c) = near {
            add.push((i, c));
        }
    }
    for (i, c) in add {
        cut.m_locs[i].cands.push(c);
    }
}

/// The machine locations that nothing of the relation relates to the source yet (a flag the
/// binary spilled, a value it computed from a variable): the source's variables and
/// expressions equal to them at every arrival at the pair on the sampled paths, as candidates.
fn machine_side(ctx: &mut Ctx, job: &Job, samples: &[Sample], cut: &mut Cut) {
    let arrivals: Vec<(&Explored, &crate::term::Env, &CutSnap, &MachSnap)> = (samples.iter())
        .flat_map(|(ex, model)| {
            (aligned(ex, cut.c_block, cut.m_pc).unwrap_or_default())
                .into_iter()
                .map(move |(c, m)| (ex, model, c, m))
        })
        .collect();
    if arrivals.is_empty() {
        return;
    }
    let mut asks = 0;
    for i in 0..cut.m_locs.len() {
        let l = &cut.m_locs[i];
        // In a callee the first match may be a local of the caller
        // that coincided with a parameter on the first sample.
        let open = cut.frames.len() > 1 || !l.cands.iter().any(|c| !matches!(c, Cand::Inv(_)));
        let place = l.place;
        let w = l.width();
        if !open || !matches!(place, Place::Reg(0..=12) | Place::Mem { .. }) || w != 32 {
            continue;
        }
        let got: Vec<T> = (arrivals.iter())
            .map(|&(_, _, _, m)| m_read(ctx, job, (&m.regs, &m.fregs), &m.mem, place))
            .collect();
        // (the same constant everywhere is kept as that, but may be a flag the samples
        // happened to set the same way: what else it equals is tried too)
        // Source variables, a source variable plus a constant (a pointer the binary advances
        // later or earlier than the source does), then expressions of the source.
        let mut tries: Vec<Cand> = Vec::new();
        let first = arrivals[0].2;
        for (j, cl) in cut.c_locs.iter().enumerate() {
            if let Place::Mem { off: 0, size, .. } = cl.place {
                if size == 4 {
                    tries.push(Cand::Rel(j, View::Same));
                    let cv = c_read(ctx, job, &first.mem, cl.place);
                    if let Some(d) = ctx.tm.const_diff(got[0], cv)
                        && d != 0
                        && ctx.tm.as_const(cv).is_none()
                    {
                        let d = ctx.tm.konst(32, d);
                        tries.push(Cand::Lin(j, View::Same, 1, d));
                    }
                } else if size < 4 {
                    tries.push(Cand::Rel(j, View::Zext));
                    tries.push(Cand::Rel(j, View::Sext));
                }
            }
        }
        for k in 0..cut.exprs.len() {
            tries.push(Cand::Val(k, View::Same));
            tries.push(Cand::Val(k, View::Zext));
            tries.push(Cand::Val(k, View::Sext));
        }
        let mut found = 0;
        for cand in tries {
            if asks > 400 || ctx.check_deadline().is_err() {
                return;
            }
            let mut ok = true;
            for (n, &(ex, model, c, _)) in arrivals.iter().enumerate() {
                let cvals: Vec<T> = (cut.c_locs.iter())
                    .map(|cl| c_read(ctx, job, &c.mem, cl.place))
                    .collect();
                let evals: Vec<Option<T>> = match cand {
                    Cand::Val(k, _) => (0..cut.exprs.len())
                        .map(|x| {
                            if x == k {
                                value_of(ctx, job, cut.expression_frame(x), &c.mem, &cut.exprs[x])
                            } else {
                                None
                            }
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let Some(want) = expected(ctx, &cand, &cvals, &evals, &[], w) else {
                    ok = false;
                    break;
                };
                if want == got[n] {
                    continue;
                }
                if ctx.mentions_uninit(want)
                    || (ctx.tm.as_const(want).is_some() && ctx.tm.as_const(got[n]).is_some())
                    || fingerprint(ctx, want, model) != fingerprint(ctx, got[n], model)
                {
                    ok = false;
                    break;
                }
                asks += 1;
                if !same_on_path(ctx, ex, want, got[n]) {
                    ok = false;
                    break;
                }
            }
            if ok {
                cut.m_locs[i].cands.push(cand);
                found += 1;
                if found >= 4 {
                    break;
                }
            }
        }
    }
}

/// Try to prove the function with cut points at joins.  Err: no proof.
pub(in crate::verify) fn prove(
    ctx: &mut Ctx,
    job: &Job,
    pre: &[T],
    range: Code,
    retry: Option<super::JoinRetry>,
) -> Result<Proof, Failure> {
    // Use the same allowance as the ordinary joins attempt. The saved
    // cut points are guesses. Recheck all arrivals and all segments.
    let mut seeds = Vec::new();
    if let Some(super::JoinRetry(retry)) = retry {
        // Keep the answers and work counters, but avoid propagating
        // through circuits built while exploring the whole function.
        ctx.prover.renew();
        ctx.sample_prover = None;
        match retry {
            super::JoinGuesses::Plans(chains) => {
                if let Ok(proof) = super::retry_inner(ctx, job, pre, &chains) {
                    return Ok(proof);
                }
            }
            super::JoinGuesses::Paths(paths) => seeds = paths,
        }
    }
    let saved = (ctx.limits, ctx.seg);
    let mut chains = Chains::new(job.fid);
    chains.range = range;
    // The ordinary segment checker can only stop inside the caller.
    // For small plans containing nested loops in a callee, try the loop
    // checker first. It can add both loop bodies during a step.
    let mut inlined = Vec::new();
    if lazy_ok(job, &chains) && !job.rt_fn {
        callee_loops(job, &mut chains, 0, &mut inlined);
        let own = (job.prog.funcs[job.fid as usize].body.as_ref()).map_or(0, |b| c_loops(b).len());
        chains.cut_max = super::cut_max(own + inlined.len());
        for inner in &inlined {
            if let Some(outer) = inlined
                .iter()
                .filter(|o| o.head != inner.head && o.inside.contains(&inner.head))
                .min_by_key(|o| o.inside.len())
                && inner.cands[0] != inner.head
                && outer.cands[0] != outer.head
            {
                chains.enclosing.insert(inner.cands[0], outer.cands[0]);
            }
        }
    }
    let mut result = join_cuts(ctx, job, pre, &chains, None, &seeds, &[]).and_then(|cuts| {
        if !chains.enclosing.is_empty() && cuts.len() <= 12 {
            let mut nested = cuts.clone();
            if let Ok(proof) = super::attempt(ctx, job, &chains, pre, &mut nested, 24) {
                return Ok(proof);
            }
        }
        attempt(ctx, job, pre, cuts, &[])
    });
    // A call can contain a loop whose first test has been copied into
    // several back edges. Sample inside that call on a retry, and try
    // cutting the two arms after the test instead.
    if result.is_err() && ctx.check_deadline().is_ok() && inlined.iter().any(|l| arms(job.prog, &chains, l).is_some()) {
        // This sample starts at the function entry, even if the last
        // attempt stopped while checking a step from an inner cut.
        ctx.seg = saved.1;
        ctx.prover.renew();
        // Many samples revisit the same paths. Keep the answers to
        // their questions while releasing the earlier circuits.
        if let Some(prover) = &mut ctx.sample_prover {
            prover.renew();
        }
        if let Ok(cuts) = join_cuts(ctx, job, pre, &chains, None, &[], &inlined) {
            result = attempt(ctx, job, pre, cuts, &chains.sites);
        }
    }
    ctx.limits = saved.0;
    ctx.seg = saved.1;
    ctx.decisions.clear();
    result
}

/// A path through the function: its branch decisions and the seed of its input.
pub(super) type Seed = (Vec<bool>, Option<u64>);

/// Joins reached equally often on every sample can have the same
/// apparent pairing. Avoid building relations for every point along
/// such a stretch. Prefer points reached from more predecessors. Keep
/// both ends of a run of genuine merges to split the paths between them.
fn representative_joins(points: impl Iterator<Item = (usize, Vec<usize>, usize)>) -> HashSet<usize> {
    let mut groups = HashMap::new();
    for (point, visits, predecessors) in points {
        let entry = groups.entry(visits).or_insert((0, point, point));
        if predecessors > entry.0 {
            *entry = (predecessors, point, point);
        } else if predecessors == entry.0 && predecessors > 1 {
            entry.2 = point;
        }
    }
    groups.values().flat_map(|&(_, first, last)| [first, last]).collect()
}

/// At the first branch in a loop body the compiler can have threaded
/// several copies of the guard into different predecessors. Use the
/// entries of both arms as cuts if both are inside the loop.
fn arms(p: &Program, chains: &Chains, l: &CLoop) -> Option<[usize; 2]> {
    let body = *l.cands.first()?;
    let (_, b) = chains.body(p, body)?;
    let blk = &b.blocks[body & BLOCK_MASK];
    let Term::Br(_, yes, no) = blk.term else {
        return None;
    };
    let ids = [yes, no].map(|i| i | (body & !BLOCK_MASK));
    (body != l.head && blk.ops.is_empty() && ids.iter().all(|i| *i != l.head && l.inside.contains(i))).then_some(ids)
}

/// On a retry with inlined loops, match the entire sequence of calls
/// at the arrivals in every sample, including samples missing the point.
fn loop_pairs<'a>(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    info: &Locals,
    samples: &[Sample],
    loops: impl Iterator<Item = &'a CLoop>,
    m_pts: &[u32],
) -> Vec<(usize, u32, Kept)> {
    // The same addresses can all appear to match on a short sample.
    // Prefer the earliest since the preceding event. At a loop head,
    // first prefer addresses on a cycle over those just before it.
    let (acyclic, _) = flow::acyclic(job.image, chains.range);
    let mut arrivals: HashMap<u32, Vec<(usize, u32)>> = HashMap::new();
    let mut progress: HashMap<u32, usize> = HashMap::new();
    for (i, (ex, _)) in samples.iter().enumerate() {
        let mut prev = None;
        let mut n = 0;
        for m in &ex.m {
            if prev != Some(m.nev) {
                n = 0;
                prev = Some(m.nev);
            }
            arrivals.entry(m.pc).or_default().push((i, m.nev));
            *progress.entry(m.pc).or_default() += n;
            n += 1;
        }
    }
    let mut out = Vec::new();
    for l in loops {
        if ctx.check_deadline().is_err() {
            break;
        }
        let find = |s: usize| {
            let mut visits = vec![];
            for (i, (ex, _)) in samples.iter().enumerate() {
                visits.extend(ex.c.iter().filter(|c| c.block == s).map(|c| (i, c.nev)));
            }
            if visits.len() < 2 {
                return None;
            }
            let pc = m_pts
                .iter()
                .filter(|a| arrivals.get(a) == Some(&visits))
                .min_by_key(|a| (s == l.head && acyclic.binary_search(a).is_ok(), progress[a]))?;
            Some((s, *pc, vec![]))
        };
        if (cut_chain(l.head) != 0 || find(l.head).is_none())
            && let Some([a, b]) = arms(job.prog, chains, l)
            && let (Some(x), Some(y)) = (find(a), find(b))
            && x.1 != y.1
        {
            out.extend([x, y]);
        } else if cut_chain(l.head) != 0 {
            // The inlined guard may still be shared even when only
            // one arm was sampled. Try it before the body, which
            // can be reached through other copies of the guard.
            if let Some(p) = find(l.head).or_else(|| l.cands.first().and_then(|&b| find(b))) {
                out.push(p);
            }
        } else if let Some((_, body)) = chains.body(job.prog, l.head) {
            // For a do-while loop the guard at the bottom can be the
            // only part shared by all copies of the loop body.
            let latch = l.cands.iter().copied().find(|&b| {
                !body.blocks[l.head].ops.is_empty()
                    && matches!(body.blocks[b].term, Term::Br(..))
                    && successors(&body.blocks[b].term).contains(&l.head)
            });
            if let Some(p) = latch
                .and_then(find)
                .or_else(|| find(l.cands[0]))
                .or_else(|| find(l.head))
            {
                out.push(p);
            }
        }
    }
    for (s, a, places) in &mut out {
        if cut_chain(*s) == 0 {
            *places = kept(ctx, job, info, samples, *s, *a).unwrap_or_default();
        }
    }
    out
}

/// A copied compare followed by the opposite branch can jump to the
/// original fall-through. It may be invisible on every sampled path.
fn copied_guard(job: &Job, pc: u32, points: &[u32]) -> Option<u32> {
    use crate::thumb::decode::{Cond, Op, decode};
    let get = |a| decode(job.image.read(a, 4)?, a, false);
    let cmp = get(pc)?;
    if !matches!(cmp.op, Op::Dp { rd: None, .. }) {
        return None;
    }
    let b = pc.checked_add(u32::from(cmp.len))?;
    let branch = get(b)?;
    let Op::B { cond, .. } = branch.op else { return None };
    if cond == Cond::Al {
        return None;
    }
    let next = b.checked_add(u32::from(branch.len))?;
    points.iter().copied().find(|&a| {
        if a == pc || get(a) != Some(cmp) {
            return false;
        }
        let Some(other) = a.checked_add(u32::from(cmp.len)).and_then(get) else {
            return false;
        };
        matches!(other.op, Op::B { cond: c, target } if c == cond.invert() && target == next)
    })
}

/// An inlined loop can choose a fixed bound on each incoming path.
/// Try both sampled constants together before dropping either one.
fn arm_facts(ctx: &mut Ctx, job: &Job, samples: &[Sample], cut: &mut Cut) {
    let arrivals: Vec<_> = samples
        .iter()
        .flat_map(|(ex, _)| &ex.c)
        .filter(|c| c.block == cut.c_block)
        .collect();
    for (k, l) in cut.c_locs.iter().enumerate() {
        if l.width() != 32 {
            continue;
        }
        let mut values = BTreeSet::new();
        for c in &arrivals {
            values.insert(c_read(ctx, job, &c.mem, l.place));
            if values.len() > 2 {
                break;
            }
        }
        if values.len() == 2 && values.iter().all(|v| ctx.tm.as_const(*v).is_some()) {
            cut.vfacts.push(VFact::Either(
                VRef::C(k),
                *values.first().unwrap(),
                *values.last().unwrap(),
            ));
        }
    }
}

/// The cut points at the joins of the function, with their relations guessed from paths
/// sampled from the entry (see the module comment).  With `inside`, for an induction whose
/// step from a loop head has too many paths (see `loops::attempt`): only the points inside
/// one of those blocks of the function's own body, and every loop need not have one.
pub(super) fn join_cuts(
    ctx: &mut Ctx,
    job: &Job,
    pre: &[T],
    context: &Chains,
    inside: Option<&HashSet<usize>>,
    seeds: &[Seed],
    split: &[CLoop],
) -> Result<Vec<Cut>, Failure> {
    let debug = std::env::var_os("CVERIF_DEBUG_LOOPS").is_some();
    let body = (job.prog.funcs[job.fid as usize].body.as_ref())
        .ok_or_else(|| Failure::new("no-join", "the function has no body", 0))?;
    let range = context.range;
    let loops = c_loops(body);
    let (c_pts, before_test) = join_points(job.prog, body, &job.opaque, inside);
    if c_pts.is_empty() {
        return Err(Failure::new("no-join", "no point of the source where paths join", 0));
    }
    if std::env::var_os("CVERIF_DEBUG_JOINS").is_some() {
        for (i, b) in body.blocks.iter().enumerate() {
            let line = b.ops.first().map_or(b.term_loc.line, |o| o.loc.line);
            eprintln!(
                "  block {i} (line {line}, {} ops) -> {:?}",
                b.ops.len(),
                successors(&b.term)
            );
        }
    }
    let (m_pts, back) = machine_points(job.image, range);
    let f = &job.prog.funcs[job.fid as usize];
    let plain = plain_locals(job.prog, f, body);
    let defs = definitions(job.prog, f, body, &plain);
    let info = Locals {
        before_test,
        nested: !context.enclosing.is_empty(),
        live: live_at(body, &c_pts),
        plain,
        derived: defs.iter().map(|d| d.0).collect(),
        heads: loops.iter().flat_map(|l| l.cands.iter().copied()).collect(),
        body_entries: loops
            .iter()
            .filter_map(|l| l.cands.first().copied().filter(|&b| b != l.head))
            .collect(),
        flag_words: flag_words(body),
    };
    let saved = (ctx.limits, ctx.seg);
    let result = (|| {
        let w0 = ctx.work();
        let samples = sample(
            ctx,
            job,
            pre,
            body,
            &info.heads,
            (!split.is_empty()).then_some(context),
            &c_pts,
            &m_pts,
            seeds,
        );
        let w1 = ctx.work();
        if samples.is_empty() {
            return Err(Failure::new(
                "no-join",
                "no whole path through the function was found",
                1,
            ));
        }
        let mut chosen = if split.is_empty() {
            pairs(ctx, job, &info, &samples, &c_pts, &m_pts, &back)
        } else {
            loop_pairs(ctx, job, context, &info, &samples, loops.iter().chain(split), &m_pts)
        };
        if let Some(blocks) = inside {
            chosen.retain(|&(s, _, _)| blocks.contains(&point_parts(s).0));
            let targets = flow::join_targets(job.image, range);
            if !targets.is_empty() {
                let ignored: HashSet<usize> = chosen
                    .iter()
                    .filter_map(|&(s, a, _)| (!targets.contains(&a)).then_some(s))
                    .collect();
                chosen.retain(|&(s, _, _)| !ignored.contains(&s));
            }
        }
        // In a large proof retried from sampled paths, spend the
        // remaining work on segments instead of speculative relations.
        let compact = inside.is_none() && !seeds.is_empty() && chosen.len() >= 16;
        if compact {
            let keep = representative_joins(chosen.iter().map(|&(s, _, _)| {
                let mut from = HashSet::new();
                let visits = samples
                    .iter()
                    .map(|(ex, _)| {
                        let mut count = 0;
                        for c in ex.c.iter().filter(|c| c.block == s) {
                            from.insert(c.from);
                            count += 1;
                        }
                        count
                    })
                    .collect();
                (s, visits, from.len())
            }));
            // Keep all the addresses of a selected point together.
            chosen.retain(|&(s, _, _)| keep.contains(&s));
        }
        if let Ok(only) = std::env::var("CVERIF_DEBUG_JOIN_ONLY") {
            chosen.retain(|c| {
                only.split(',')
                    .any(|a| u32::from_str_radix(a.trim_start_matches("0x"), 16) == Ok(c.1))
            });
        }
        // In the order paths reach them, so that a segment is explored once the relation it
        // starts from has been checked at the arrivals of the segments before it.
        chosen.sort_by_key(|c| c_pts.iter().position(|&x| x == c.0));
        if debug {
            let shown: Vec<String> = (chosen.iter())
                .map(|&(s, a, _)| {
                    let (b, op) = point_parts(s);
                    if cut_chain(b) != 0 {
                        return format!("{b:x}@{a:#x}");
                    }
                    let blk = &body.blocks[b];
                    let line = blk.ops.get(op).map_or(blk.term_loc.line, |o| o.loc.line);
                    format!("{b}.{op}(line {line})@{a:#x}")
                })
                .collect();
            eprintln!(
                "join cuts: {} (of {} points, {} samples; work {} sampling, {} pairing, {} left)",
                shown.join(" "),
                c_pts.len(),
                samples.len(),
                w1 - w0,
                ctx.work() - w1,
                ctx.work_limit.saturating_sub(ctx.work())
            );
        }
        if chosen.is_empty() {
            return Err(Failure::new(
                "no-cut-pair",
                "no address of the binary pairs with a join of the source",
                2,
            ));
        }
        // Every loop needs a cut point inside it, or the segments through it are unbounded.
        if let Some(l) = (loops.iter())
            .filter(|_| inside.is_none())
            .find(|l| !chosen.iter().any(|c| l.inside.contains(&point_parts(c.0).0)))
        {
            if debug {
                let blk = &body.blocks[l.head];
                let line = blk.ops.first().map_or(blk.term_loc.line, |o| o.loc.line);
                eprintln!("join cuts: no cut in the loop at block {} (line {line})", l.head);
            }
            return Err(Failure::new("no-cut-pair", "a loop of the source has no cut point", 2));
        }
        let mut cuts: Vec<Cut> = Vec::new();
        for (id, (s, a, places)) in chosen.iter().enumerate() {
            let (s, a) = (*s, *a);
            // Two arrivals show how the loop variables move. For nested
            // loops prefer the longest run, where short inner paths can
            // otherwise leave loads looking constant.
            let Some((ex, _)) = samples
                .iter()
                .filter(|(ex, _)| aligned(ex, s, a).is_some_and(|v| !v.is_empty()))
                .max_by_key(|(ex, _)| {
                    aligned(ex, s, a).map_or(0, |v| if info.nested { v.len() } else { v.len().min(2) })
                })
            else {
                continue;
            };
            // The arrivals at the pair on that path, each side's after the same events.
            let both = aligned(ex, s, a).unwrap_or_default();
            let ex = Explored {
                c: both.iter().map(|p| p.0.clone()).collect(),
                m: both.iter().map(|p| p.1.clone()).collect(),
                m_lits: Vec::new(),
                c_known: 0,
                env: None,
                back: Vec::new(),
                known: ex.known.clone(),
                pc_len: ex.pc_len,
                bound: ex.bound.clone(),
                bound_dyn: ex.bound_dyn.clone(),
                model: ex.model.clone(),
                asked: Default::default(),
                others: Vec::new(),
                alt: None,
            };
            let ex = &ex;
            let pair = Pair {
                block: s,
                pc: a,
                lead: 1,
                ratio: 1,
                sync: false,
            };
            let mut chains = Chains::new(job.fid);

            chains.direct_only = compact;
            chains.enclosing.clone_from(&context.enclosing);
            let plan = if cut_chain(s) == 0 { &chains } else { context };
            if let Some(mut cut) = build_cut(ctx, job, plan, ex, id, pair, &[]) {
                cut.id = cuts.len();
                cover_all(ctx, &samples, &mut cut);
                if cut_chain(s) == 0 {
                    widen(ctx, job, &mut cut, &info, places, &defs);
                } else {
                    arm_facts(ctx, job, &samples, &mut cut);
                }
                machine_side(ctx, job, &samples, &mut cut);
                neighbours(&mut cut);
                if debug {
                    eprintln!(
                        "join cut {:?}@{:#x}: world_same {}",
                        point_parts(cut.c_block),
                        cut.m_pc,
                        cut.world_same
                    );
                    for (i, l) in cut.m_locs.iter().enumerate() {
                        let shown: Vec<String> = (l.cands.iter())
                            .map(|c| match c {
                                Cand::Inv(v) => format!("= {}", ctx.tm.show(*v)),
                                Cand::Rel(j, view) => format!("= {view:?}(source {j} {:?})", cut.c_locs[*j].place),
                                c => format!("{c:?}"),
                            })
                            .collect();
                        eprintln!("  machine {i} {:?}: {}", l.place, shown.join(" | "));
                    }
                }
                cuts.push(cut);
            }
        }
        // A copied guard gets its own relation. The path into it can
        // pin a flag to zero even if the original guard accepts both
        // values. The new guesses must hold at every incoming edge.
        for i in 0..cuts.len() {
            if cut_chain(cuts[i].c_block) != 0
                && let Some(pc) = copied_guard(job, cuts[i].m_pc, &m_pts)
                && !cuts.iter().any(|c| c.m_pc == pc)
            {
                let mut copy = cuts[i].clone();
                copy.id = cuts.len();
                copy.m_pc = pc;
                for l in &mut copy.c_locs {
                    if l.width() == 8 {
                        l.cands.insert(0, Cand::Inv(ctx.tm.konst(8, 0)));
                    }
                }
                cuts.push(copy);
            }
        }
        if cuts.is_empty() {
            return Err(Failure::new(
                "no-cut-pair",
                "no relation can be set up at the join points",
                3,
            ));
        }
        Ok(cuts)
    })();
    ctx.limits = saved.0;
    ctx.seg = saved.1;
    ctx.decisions.clear();
    result
}

/// What one segment showed: its paths and coverage, or why it failed.
#[derive(Default)]
struct SegResult {
    paths: usize,
    cov: Vec<u32>,
    bytes: Vec<(u32, u8)>,
    failed: Option<Stop>,
    /// The failure was a path on which the two sides did not arrive at the same cut point
    /// (see `attempt_dirty`): the source's point and the binary's address.
    miss: Option<(Option<usize>, Option<u32>)>,
    /// Constant time: an obligation of the segment (from a cut point) that failed.
    ct_failed: Option<String>,
}

/// Prove every segment, weakening the relations until each holds at every arrival.  Unlike
/// `attempt_in`, which explores everything again whenever something was refuted, only the
/// segments that start at a cut point whose relation changed are explored again: an arrival
/// checked each candidate of the relation it arrived at, so a candidate that survives was
/// proved at every arrival seen, and the segments from other cut points started from states
/// that have not changed.  (When a cut point grows a location, which adds a fact the earlier
/// arrivals were not asked about, everything is explored again.)  At the end every segment has
/// been explored from the final relation of its cut point, and every arrival in those
/// explorations proved every final candidate: the induction of the module comment.
///
/// A pair of cut points the two sides do not arrive at together (one side stops at it where the
/// other goes on, or stops at another) was a wrong guess: the attempt starts again without it.
pub(super) fn attempt(
    ctx: &mut Ctx,
    job: &Job,
    pre: &[T],
    mut cuts: Vec<Cut>,
    chains: &[Vec<Site>],
) -> Result<Proof, Failure> {
    let debug = std::env::var_os("CVERIF_DEBUG_LOOPS").is_some();
    // Segments whose failure has cost a cut point already: (source point, address).
    let mut blamed: Vec<(usize, u32)> = Vec::new();
    // The pairs (source point, address) the two sides arrived at instead of arriving together.
    let mut missed: Vec<(usize, u32)> = Vec::new();
    loop {
        let fresh = cuts.clone();
        let mut failed = FailedSegment::default();
        let e = match attempt_dirty(ctx, job, pre, &mut cuts, chains, &mut failed) {
            Ok(proof) => return Ok(proof),
            Err(e) => e,
        };
        let FailedSegment { step, miss, from } = failed;
        // The pair the two sides did not arrive at together; once the segment from one cut
        // point has failed that way several times, that cut point (its relation may be what
        // lets the two sides go different ways).
        let again = from.is_some_and(|f| blamed.iter().filter(|&&b| b == f).count() >= 3);
        if let Some(f) = from {
            blamed.push(f);
        }
        // Of the source's cut point and the binary's, the one implicated in more misses (the
        // source's on a tie): an address paired wrongly is reached by the binary wherever the
        // source is at one of several other points, and dropping those points one after the
        // other would leave it to the last.  (A miss of the source's point counts only while
        // its partner stands: once that address is gone, it says nothing of the point.)
        let by_block = (miss.0).and_then(|b| fresh.iter().position(|c| c.c_block == b));
        let by_pc = (miss.1).and_then(|pc| fresh.iter().position(|c| c.m_pc == pc));
        if let (Some(b), Some(pc)) = miss
            && by_block.is_some()
            && by_pc.is_some()
        {
            missed.push((b, pc));
        }
        let n_block = (missed.iter())
            .filter(|m| Some(m.0) == miss.0 && fresh.iter().any(|c| c.m_pc == m.1))
            .count();
        let n_pc = missed.iter().filter(|m| Some(m.1) == miss.1).count();
        let culprit = match from {
            _ if n_pc > n_block && n_pc >= 2 => by_pc,
            Some(f) if again => fresh.iter().position(|c| (c.c_block, c.m_pc) == f),
            _ => by_block.or(by_pc),
        };
        match culprit {
            Some(j) if fresh.len() > 1 && ctx.check_deadline().is_ok() => {
                if debug {
                    eprintln!(
                        "join cut {:#x} dropped (misses: source {n_block}, binary {n_pc}, again {again}): {e:?}",
                        fresh[j].m_pc
                    );
                }
                let b = fresh[j].c_block;
                // (The relations as weakened so far: a candidate refuted at an arrival is only
                // a fact less, and every segment is explored again from the relations left.)
                for c in cuts.iter_mut() {
                    settle(c);
                }
                cuts.retain(|c| c.c_block != b);
                if cuts.is_empty() {
                    return Err(Failure::of(&e, step, &cuts));
                }
            }
            _ => return Err(Failure::of(&e, step, &cuts)),
        }
    }
}

/// Forget what the last round found refuted or grown without acting on it.
fn settle(c: &mut Cut) {
    c.fail_c.clear();
    c.fail_m.clear();
    c.fail_facts.clear();
    c.fail_vfacts.clear();
    c.fail_inputs.clear();
    c.fail_pred = false;
    c.fail_world = false;
    c.grew = false;
}

#[derive(Default)]
struct FailedSegment {
    step: bool,
    miss: (Option<usize>, Option<u32>),
    from: Option<(usize, u32)>,
}

fn attempt_dirty(
    ctx: &mut Ctx,
    job: &Job,
    pre: &[T],
    cuts: &mut [Cut],
    chains: &[Vec<Site>],
    failed: &mut FailedSegment,
) -> R<Proof> {
    let blocks: Vec<usize> = cuts.iter().map(|c| c.c_block).collect();
    let pcs: Vec<u32> = cuts.iter().map(|c| c.m_pc).collect();
    let starts = cuts.len() + 1;
    let mut results: Vec<SegResult> = (0..starts).map(|_| SegResult::default()).collect();
    let mut dirty = vec![true; starts];
    let mut runs = 0usize;
    let mut next = 0;
    // Let every dirty segment propagate its refutations before revisiting a segment.
    while let Some(s) = (next..starts).chain(0..next).find(|&s| dirty[s]) {
        next = (s + 1) % starts;
        dirty[s] = false;
        runs += 1;
        if runs > 16 * starts {
            return Err(Stop::Truncated(
                "the relation at the join points did not stabilise".into(),
            ));
        }
        let start = s.checked_sub(1);
        failed.from = start.map(|j| (cuts[j].c_block, cuts[j].m_pc));
        // Cuts discovered from a step can refer to that step's numbered
        // symbols. Keep the numbers when a different cut is discarded.
        ctx.seg = start.map_or(0, |j| (cuts[j].id + 1) as u32);
        failed.step = start.is_some();
        // (with nothing known but what every path starts with, see `loops::attempt_in`)
        if start.is_some() {
            ctx.restart(pre);
        }
        let init = match start {
            Some(j) => Some(start_state(ctx, job, &cuts[j]).ok_or_else(|| fail("no start state"))?),
            None => None,
        };
        // Conditions of the current block refer to its innermost activation.
        let mut exprs: Vec<(Expr, bool, usize)> = Vec::new();
        if let Some(j) = start {
            let inner = cuts[j].frames.len() - 1;
            if cuts[j].pred.is_some() {
                exprs.extend(cuts[j].pred_exprs.iter().map(|(e, w)| (e.clone(), *w, inner)));
            }
            exprs.extend(cuts[j].facts.iter().cloned());
            exprs.extend(cuts[j].assumed.iter().map(|(e, _)| (e.clone(), true, inner)));
        }
        // A call can separate two long chains of decisions without
        // an intermediate join. Keep exploring a segment resumed there
        // while the paths are cheap, under the same work and time limits.
        let segment_work = ctx.work();
        let resumed = start.is_some_and(|j| after_call(job.image, cuts[j].m_pc));
        let mut res = SegResult::default();
        ctx.decisions.clear();
        ctx.limits.max_depth = 40;
        // Constant time: a segment from a cut point starts from an arbitrary state of its
        // relation, as a loop step does (`loops::ct_step`): its unknowns secret where an
        // arrival showed they may be, and what the arrivals took as secret.  Its failures are
        // collected for the segment (`ct::Checker::begin_round`), not violations.
        if let Some(ct) = &job.ct
            && let Some(j) = start
        {
            cuts[j].ct_start = cuts[j].ct_seen.clone();
            ct.borrow_mut().begin_round();
        }
        loop {
            ctx.restart(pre);
            if let Some(j) = start {
                super::ct_step(ctx, job, &cuts[j]);
            }
            let ctl = SegCtl {
                call_copies: None,
                init: init.as_ref(),
                assume: exprs.iter().map(|(e, w, at)| (*at, e, *w)).collect(),
                c_cuts: &blocks,
                chains,
                m_cuts: &pcs,
                // (cut points at joins count every arrival)
                m_from: &[],
                stop: 1,
                m_stop: 1,
                prefix: None,
                halt_avoid: &[],
                halt_graph: None,
                to_cut: false,
                finish: 0,
                sync: None,
                visits: false,
                revisit: &[],
                pending: &[],
                probe: false,
                sample: false,
                steer: None,
                pass_on_return: false,
                dyn_copies: &[],
                split: false,
                leads: &[],
            };
            match run_seg(ctx, job, &ctl) {
                Ok(mut end) => {
                    if let Some(j) = start
                        && (end.m.first_reads.get() & cuts[j].stale != 0
                            || !cuts[j].stale_mem.is_empty() && stale_cell_read(&end.m, &cuts[j].stale_mem))
                    {
                        return Err(fail(
                            "a stack address changes in the loop in a way that is not understood",
                        ));
                    }
                    if let Some((b, pc)) = end.cut {
                        let Some(k) = cuts.iter().position(|c| c.c_block == b && c.m_pc == pc) else {
                            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                                eprintln!(
                                    "join segment from {start:?}: source at {:?}, binary at {pc:#x}",
                                    point_parts(b)
                                );
                            }
                            // (From a cut point, the start state may be one a candidate not
                            // refuted yet allows: as a mismatch, it counts once the relations
                            // are settled, see below.)
                            if start.is_some() {
                                res.failed
                                    .get_or_insert(fail("the two sides arrive at different loops"));
                                res.miss.get_or_insert((Some(b), Some(pc)));
                                if !ctx.next_path() {
                                    break;
                                }
                                continue;
                            }
                            failed.miss = (Some(b), Some(pc));
                            return Err(fail("the two sides arrive at different loops"));
                        };
                        match arrive(ctx, job, &mut cuts[k], &mut end) {
                            Err(e @ (Stop::Mismatch(..) | Stop::Inconclusive(_))) => {
                                res.failed.get_or_insert(e);
                            }
                            r => r?,
                        }
                    }
                    res.paths += 1;
                    res.cov.extend(end.res.cov);
                    res.bytes.extend(end.res.insns);
                    res.bytes.extend(end.res.data);
                }
                Err(Stop::Undefined) => {}
                Err(e @ (Stop::Unsupported(_) | Stop::Mismatch(..)))
                    if job.cut_miss.get() != (None, None) && start.is_some() =>
                {
                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        eprintln!("join segment from {start:?}: {e:?} at {:?}", job.cut_miss.get());
                    }
                    res.failed.get_or_insert(e);
                    res.miss.get_or_insert(job.cut_miss.get());
                }
                Err(e @ Stop::Unsupported(_)) if job.cut_miss.get() != (None, None) => {
                    failed.miss = job.cut_miss.get();
                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        eprintln!(
                            "join segment from {:?}: {e:?} at {:?}",
                            start.map(|j| (point_parts(cuts[j].c_block), cuts[j].m_pc)),
                            failed.miss
                        );
                        if let Some(j) = start {
                            for (i, l) in cuts[j].m_locs.iter().enumerate() {
                                eprintln!("    machine {i} {:?}: {:?}", l.place, l.cands);
                            }
                            for (i, l) in cuts[j].c_locs.iter().enumerate() {
                                eprintln!("    source {i} {:?}: {:?}", l.place, l.cands);
                            }
                            eprintln!("    facts {:?}", cuts[j].facts.len());
                        }
                    }
                    return Err(e);
                }
                Err(e @ (Stop::Mismatch(..) | Stop::Inconclusive(_) | Stop::Unsupported(_))) => {
                    if start.is_none() && !matches!(e, Stop::Unsupported(_)) {
                        // From the entry state itself: nothing to weaken.
                        return Err(e);
                    }
                    res.failed.get_or_insert(e);
                }
                // More incoming paths may still refute a relation or a pairing
                // that led to the truncated step.
                Err(e @ Stop::Truncated(_)) if start.is_some() && ctx.check_deadline().is_ok() => {
                    res.failed.get_or_insert(e);
                    break;
                }
                Err(e) => return Err(e),
            }
            if res.paths > MAX_SEGMENT_PATHS
                && (!resumed || res.paths > 8 * MAX_SEGMENT_PATHS || ctx.work().saturating_sub(segment_work) > 40_000)
            {
                if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                    eprintln!(
                        "join segment from {:?}: more than {MAX_SEGMENT_PATHS} paths",
                        start.map(|j| (point_parts(cuts[j].c_block), cuts[j].m_pc))
                    );
                }
                let e = Stop::Truncated("too many paths through a loop body".into());
                if start.is_none() {
                    return Err(e);
                }
                res.failed.get_or_insert(e);
                break;
            }
            if !ctx.next_path() {
                break;
            }
        }
        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
            eprintln!("  segment {s} ran: {} paths, work {}", res.paths, ctx.work());
        }
        if let Some(ct) = &job.ct
            && start.is_some()
        {
            res.ct_failed = ct.borrow().prov_fail.clone();
        }
        results[s] = res;
        // Drop what was refuted, and explore again from the cut points whose relation changed.
        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
            for cut in cuts.iter() {
                if cut.refuted() {
                    eprintln!(
                        "  segment {s}: cut ({:?}, {:#x}) refuted source {:?} machine {:?} facts {:?} pred {} world {} grew {}",
                        point_parts(cut.c_block),
                        cut.m_pc,
                        cut.fail_c,
                        cut.fail_m,
                        cut.fail_facts,
                        cut.fail_pred,
                        cut.fail_world,
                        cut.grew
                    );
                }
            }
        }
        if std::env::var_os("CVERIF_DEBUG_JOINS").is_some() {
            for cut in cuts.iter() {
                for &(i, n) in &cut.fail_m {
                    if let Some(c @ (Cand::Rel(..) | Cand::Val(..))) = cut.m_locs[i].cands.get(n) {
                        eprintln!(
                            "  segment {s} refutes at ({:?}, {:#x}) machine {:?} {c:?}",
                            point_parts(cut.c_block),
                            cut.m_pc,
                            cut.m_locs[i].place
                        );
                    }
                }
            }
        }
        for (j, cut) in cuts.iter_mut().enumerate() {
            let mut changed = false;
            for (i, n) in std::mem::take(&mut cut.fail_c).into_iter().rev() {
                cut.c_locs[i].cands.remove(n);
                changed = true;
            }
            for (i, n) in std::mem::take(&mut cut.fail_m).into_iter().rev() {
                cut.m_locs[i].cands.remove(n);
                changed = true;
            }
            let dead = std::mem::take(&mut cut.fail_facts);
            if !dead.is_empty() {
                let mut k = 0;
                cut.facts.retain(|_| {
                    k += 1;
                    !dead.contains(&(k - 1))
                });
                changed = true;
            }
            let dead = std::mem::take(&mut cut.fail_vfacts);
            if !dead.is_empty() {
                let mut k = 0;
                cut.vfacts.retain(|_| {
                    k += 1;
                    !dead.contains(&(k - 1))
                });
                changed = true;
            }
            let dead = std::mem::take(&mut cut.fail_inputs);
            if !dead.is_empty() {
                let mut k = 0;
                cut.inputs.retain(|_| {
                    k += 1;
                    !dead.contains(&(k - 1))
                });
                changed = true;
            }
            // (A pure call's value an arrival refuted, and a value an arrival showed may point
            // into a local visible to external code: as in `loops::rounds`.  Kept, the
            // segment from the cut went on starting from a relation an arrival had refuted,
            // and proved what no execution reaching the cut need do.)
            let dead = std::mem::take(&mut cut.fail_pures);
            if !dead.is_empty() {
                let mut k = 0;
                cut.pures.retain(|_| {
                    k += 1;
                    !dead.contains(&(k - 1))
                });
                changed = true;
            }
            for k in std::mem::take(&mut cut.fail_stable_cells).into_iter().rev() {
                cut.stable_cells.remove(k);
                changed = true;
            }
            let dead = std::mem::take(&mut cut.fail_old);
            if !dead.is_empty() {
                cut.not_old.extend(dead);
                changed = true;
            }
            if std::mem::take(&mut cut.fail_pred) {
                cut.pred = None;
                changed = true;
            }
            if std::mem::take(&mut cut.fail_world) {
                cut.world_same = false;
                changed = true;
            }
            if std::mem::take(&mut cut.grew) {
                dirty.iter_mut().for_each(|d| *d = true);
            }
            // Constant time: locations an arrival showed may hold secrets, world memory that
            // may, and more taken as secret at an arrival than the segment from the cut point
            // started with (see `loops::attempt_in`).
            let (fc, fm) = (std::mem::take(&mut cut.ct_fail_c), std::mem::take(&mut cut.ct_fail_m));
            changed |= !fc.is_empty() || !fm.is_empty();
            cut.ct_c.extend(fc);
            cut.ct_m.extend(fm);
            if std::mem::take(&mut cut.ct_fail_world) {
                cut.ct_world = true;
                changed = true;
            }
            if job.ct.is_some() && !cut.ct_start.covers(&cut.ct_seen) {
                changed = true;
            }
            if changed {
                dirty[j + 1] = true;
            }
        }
    }
    // (Every refutation an arrival recorded was acted on above, and the segments it concerns
    // run again: one still pending is a relation no execution was shown to keep, and no
    // proof rests on it.)
    if cuts.iter().any(|c| c.refuted() || !c.fail_old.is_empty()) {
        return Err(fail("a refuted relation at a join point was not dropped"));
    }
    let mut proof = Proof { ..Proof::default() };
    for (s, r) in results.into_iter().enumerate() {
        if let Some(e) = r.failed {
            // (The segment from this cut point fails from its relation: without the cut,
            // the paths through it are those of the segment before.)
            if s > 0 {
                (failed.miss, failed.from) = match r.miss {
                    // (A path of the segment on which the two sides went different ways, with
                    // the relations as weak as they get: the pairing is wrong.)
                    Some(m) => (m, Some((cuts[s - 1].c_block, cuts[s - 1].m_pc))),
                    None => ((Some(cuts[s - 1].c_block), None), None),
                };
            }
            return Err(e);
        }
        if let Some(why) = r.ct_failed {
            // Constant time: an obligation of a segment from a cut point failed, from the
            // final relation (a state no execution may reach: no violation, and no proof).
            return Err(fail(&format!("constant time in a segment from a join: {why}")));
        }
        proof.paths += r.paths;
        proof.cov.extend(r.cov);
        proof.bytes.extend(r.bytes);
    }
    Ok(proof)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampled_join_representatives() {
        // Points 1 and 2 are seen from only one predecessor. At 3,
        // 5 and 6 we see both arms join. Point 4 is visited equally
        // often in total but by a different path.
        let points = [
            (1, vec![1, 1], 1),
            (2, vec![1, 1], 1),
            (3, vec![1, 1], 2),
            (4, vec![0, 2], 1),
            (5, vec![1, 1], 2),
            (6, vec![1, 1], 2),
            (7, vec![0, 2], 1),
        ];
        assert_eq!(representative_joins(points.into_iter()), HashSet::from([3, 4, 6]));
    }

    #[test]
    fn conditional_move_reuses_local_flags() {
        let start = 0x10000;
        let code: [u16; 6] = [
            0x4008, // ands r0, r1
            0xbf08, // it eq
            0x226c, // moveq r2, #108
            0xd000, // beq +0
            0x4770, // bx lr
            0x4770, // bx lr
        ];
        let bytes: Vec<u8> = code.into_iter().flat_map(u16::to_le_bytes).collect();
        let image = Image::from_raw(&bytes, start, "00010001 0000000c T choose").unwrap();
        let range = Code::span(start, start + bytes.len() as u32);
        // At the AND the segment will establish Z. Starting at the IT
        // instead would read a flag set by its predecessor.
        assert!(!flags_live(&image, start, range));
        assert!(flags_live(&image, start + 2, range));
    }

    #[test]
    fn machine_points_follow_absolute_jump_table() {
        let start = 0x10000;
        let code: [u16; 16] = [
            0x2801, // cmp r0, #1
            0xd80b, // bhi to the default at 0x1c
            0xa301, // adr r3, table at 0x0c
            0xf853, 0xf020, // ldr.w pc, [r3, r0, lsl #2]
            0xbf00, // alignment padding
            0x0015, 0x0001, 0x0019, 0x0001, // two Thumb addresses
            0x200a, 0x4770, // case 0
            0x2014, 0x4770, // case 1
            0x2000, 0x4770, // default
        ];
        let bytes: Vec<u8> = code.into_iter().flat_map(u16::to_le_bytes).collect();
        let mut image = Image::from_raw(&bytes, start, "00010001 00000020 T sw").unwrap();
        image.data_ranges.push((start + 0xc, start + 0x14));
        let (points, _) = machine_points(&image, Code::span(start, start + bytes.len() as u32));
        assert!(points.contains(&(start + 0x14)));
        assert!(points.contains(&(start + 0x18)));
        assert!(!points.iter().any(|&pc| image.is_data_in_code(pc)));
    }
}
