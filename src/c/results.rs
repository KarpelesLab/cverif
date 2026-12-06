//! Functions whose result is never zero.
//!
//! A compiler that sees a callee (same translation unit) may work out that it never returns
//! zero, and drop a test of the result in the caller: clang, seeing that
//! `mp_binary_get_size` raises an exception where its size would be zero, turns the
//! caller's `while (n--)` copy loop into a `do`-loop with no test before the first round.
//! Where the call is compared as an event, the source side has to know the same thing.
//!
//! The analysis is syntactic and errs towards "may be zero".  It follows, over the callee's
//! control-flow graph, which of its plain locals (scalar, not volatile, whose address is
//! never taken, so that nothing but an assignment to them changes them) are known to hold a
//! value other than zero: a nonzero constant was assigned, or a branch tested the local
//! against zero and this is the side on which it is not.  The facts that hold at a block
//! are those that hold on every edge into it (a must-analysis, solved as a greatest fixpoint
//! from the entry), and a call to a function that does not return ends the paths through it.
//! The function never returns zero if every `return` with a value returns a nonzero
//! constant or such a local.  (Falling off the end of the function gives no value the caller
//! may use, C11 6.9.1p12.)  The claim is about the source; a caller relying on it is
//! correct if the callee is, which is what comparing calls as events assumes in any case.

use super::ast::*;
use std::collections::HashSet;

/// For every function: is it known never to return zero?  Nothing is said of the functions
/// marked in `unknown` (those whose definition in the source may not be the one that runs),
/// nor of those whose name is in `noreturn_lib` or `prog.noreturn` (they do not return).
///
/// A function that calls one that may return twice (`setjmp`, listed in `twice_lib` or
/// `prog.returns_twice`) is left out: after the second return its locals changed since the
/// first hold indeterminate values (C11 7.13.2.1p3), which the analysis does not follow.
pub fn nonzero_results(prog: &Program, unknown: &[bool], noreturn_lib: &[&str], twice_lib: &[&str]) -> Vec<bool> {
    (0..prog.funcs.len())
        .map(|fid| !unknown.get(fid).copied().unwrap_or(false) && never_zero(prog, fid as u32, noreturn_lib, twice_lib))
        .collect()
}

fn never_zero(prog: &Program, fid: u32, noreturn_lib: &[&str], twice_lib: &[&str]) -> bool {
    let f = &prog.funcs[fid as usize];
    if !prog.is_scalar(f.ty.ret) || prog.is_float(f.ty.ret) {
        return false;
    }
    let Some(at) = nonzero_locals(prog, fid, noreturn_lib, twice_lib) else {
        return false;
    };
    let body = f.body.as_ref().expect("analysed");
    // Every return with a value, from a block reached, gives a nonzero value.
    let mut any = false;
    for (b, blk) in body.blocks.iter().enumerate() {
        let Some(facts) = at[b].last().and_then(|x| x.as_ref()) else {
            continue;
        };
        if let Term::Ret(Some(e)) = &blk.term {
            if !nonzero(prog, e, facts) {
                return false;
            }
            any = true;
        }
    }
    any
}

/// Facts at each point of a function (see the module documentation): for every block, the
/// plain locals known to be nonzero before each of its operations and, last, before its
/// terminator (None: not reached, every fact holds).  None for a function the analysis does
/// not follow: no body, one the front end could not read in full, or one that calls a
/// function that may return twice.
pub(crate) fn nonzero_locals(
    prog: &Program,
    fid: u32,
    noreturn_lib: &[&str],
    twice_lib: &[&str],
) -> Option<Vec<Vec<Option<HashSet<u32>>>>> {
    let f = &prog.funcs[fid as usize];
    let body = f.body.as_ref()?;
    if f.opaque
        || f.unsupported.is_some()
        || f.asm.is_some()
        || !f.asm_blocks.is_empty()
        || f.variadic_def
        || body.blocks.is_empty()
    {
        return None;
    }
    let twice = |name: &str| twice_lib.contains(&name) || prog.returns_twice.contains(name);
    if body.exprs().any(|e| calls_any(e, &twice, prog)) {
        return None;
    }
    // The locals only ever read or assigned as a whole.
    let mut plain: Vec<bool> = f
        .locals
        .iter()
        .map(|l| prog.is_scalar(l.ty) && !prog.is_float(l.ty) && !prog.is_volatile(l.ty))
        .collect();
    for e in body.exprs() {
        disqualify(e, &mut plain);
    }
    for b in &body.blocks {
        for op in &b.ops {
            if let OpKind::Init { var, zero, items } = &op.kind
                && (*zero || items.len() != 1 || items[0].0 != 0)
            {
                plain[*var as usize] = false;
            }
        }
    }
    let noreturn = |name: &str| noreturn_lib.contains(&name) || prog.noreturn.contains(name);
    // The effect of one operation; false if it does not return.
    let op_step = |op: &Op, facts: &mut HashSet<u32>| match &op.kind {
        OpKind::Eval(e) => {
            step(prog, e, &plain, facts);
            !stops(e, &noreturn, prog)
        }
        OpKind::Init { var, items, .. } => {
            for it in items {
                kill_assigned(&it.1, facts);
            }
            facts.remove(var);
            if plain[*var as usize] && items.len() == 1 && nonzero(prog, &items[0].1, facts) {
                facts.insert(*var);
            }
            true
        }
    };
    // Facts at the entry of each block; None: not reached yet (every fact holds).
    let mut at: Vec<Option<HashSet<u32>>> = vec![None; body.blocks.len()];
    at[0] = Some(HashSet::new());
    let mut work = vec![0usize];
    while let Some(b) = work.pop() {
        let Some(mut facts) = at[b].clone() else { continue };
        let blk = &body.blocks[b];
        if !blk.ops.iter().all(|op| op_step(op, &mut facts)) {
            continue;
        }
        let mut flow = |to: usize, facts: HashSet<u32>, work: &mut Vec<usize>| {
            let new = match &at[to] {
                None => facts,
                Some(old) => old.intersection(&facts).copied().collect(),
            };
            if at[to].as_ref() != Some(&new) {
                at[to] = Some(new);
                work.push(to);
            }
        };
        match &blk.term {
            Term::Jump(t) => flow(*t, facts, &mut work),
            Term::Br(c, t, e) => {
                kill_assigned(c, &mut facts);
                let (mut yes, mut no) = (facts.clone(), facts);
                if let Some((l, when)) = tested(prog, c)
                    && plain[l as usize]
                {
                    if when { &mut yes } else { &mut no }.insert(l);
                }
                flow(*t, yes, &mut work);
                flow(*e, no, &mut work);
            }
            Term::Switch(c, cases, d) => {
                kill_assigned(c, &mut facts);
                for &(_, _, t) in cases {
                    flow(t, facts.clone(), &mut work);
                }
                flow(*d, facts, &mut work);
            }
            Term::Ret(_) | Term::Unreachable => {}
        }
    }
    // The same at each point inside the blocks.
    let points = (body.blocks.iter().zip(at))
        .map(|(blk, entry)| {
            let mut out = Vec::with_capacity(blk.ops.len() + 1);
            let mut cur = entry;
            for op in &blk.ops {
                out.push(cur.clone());
                if let Some(facts) = cur.as_mut()
                    && !op_step(op, facts)
                {
                    cur = None;
                }
            }
            out.push(cur);
            out
        })
        .collect();
    Some(points)
}

/// A local mentioned other than by reading its value or assigning it is not plain.
fn disqualify(e: &Expr, plain: &mut [bool]) {
    match &e.kind {
        EK::Local(l) => plain[*l as usize] = false,
        EK::Load(x) if matches!(x.kind, EK::Local(_)) => {}
        EK::Assign(a, v) | EK::AssignOp(a, v, _) if matches!(a.kind, EK::Local(_)) => disqualify(v, plain),
        EK::Compound { var, .. } => {
            plain[*var as usize] = false;
            e.children().into_iter().for_each(|c| disqualify(c, plain));
        }
        EK::Alloca(_, _, Some(v)) => {
            plain[*v as usize] = false;
            e.children().into_iter().for_each(|c| disqualify(c, plain));
        }
        _ => e.children().into_iter().for_each(|c| disqualify(c, plain)),
    }
}

/// Forget what is known of every local the expression assigns.
pub(crate) fn kill_assigned(e: &Expr, facts: &mut HashSet<u32>) {
    if let EK::Assign(a, _) | EK::AssignOp(a, _, _) = &e.kind
        && let EK::Local(l) = a.kind
    {
        facts.remove(&l);
    }
    e.children().into_iter().for_each(|c| kill_assigned(c, facts));
}

/// The effect of evaluating `e` as a statement.
fn step(prog: &Program, e: &Expr, plain: &[bool], facts: &mut HashSet<u32>) {
    let before = facts.clone();
    kill_assigned(e, facts);
    // A chain of plain assignments `a = b = 1` stores the same nonzero value in each.
    let mut x = e;
    loop {
        match &x.kind {
            EK::Cast(y) if x.ty == VOID => x = y,
            EK::Assign(a, v) => {
                if let EK::Local(l) = a.kind
                    && plain[l as usize]
                    && nonzero(prog, v, &before)
                    && only_assigns(v)
                {
                    facts.insert(l);
                }
                x = v;
            }
            _ => break,
        }
    }
}

/// `e` assigns nothing but locals with constants (`a = b = 1`): reading the facts from before
/// it is the same as reading them from after.
fn only_assigns(e: &Expr) -> bool {
    match &e.kind {
        EK::Assign(a, v) => matches!(a.kind, EK::Local(_)) && only_assigns(v),
        EK::Cast(v) => only_assigns(v),
        EK::Const(_) => true,
        _ => false,
    }
}

/// Is the value of `e` known to be nonzero, given the facts?
pub(crate) fn nonzero(prog: &Program, e: &Expr, facts: &HashSet<u32>) -> bool {
    if !prog.is_scalar(e.ty) || prog.is_float(e.ty) {
        return false;
    }
    let mask = |w: u8| if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
    match &e.kind {
        EK::Const(c) => c & mask(prog.bits(e.ty)) != 0,
        EK::Load(x) => matches!(x.kind, EK::Local(l) if facts.contains(&l)),
        // (-x is zero only where x is.)
        EK::Neg(x) => x.ty == e.ty && nonzero(prog, x, facts),
        // A conversion that keeps every bit of an integer keeps it nonzero, and one to `_Bool`
        // makes it 1.
        EK::Cast(x) => {
            prog.is_scalar(x.ty)
                && !prog.is_float(x.ty)
                && (matches!(prog.ty(prog.unqual(e.ty)), Type::Bool) || prog.bits(e.ty) >= prog.bits(x.ty))
                && nonzero(prog, x, facts)
        }
        EK::Assign(a, v) => {
            prog.bits(e.ty) >= prog.bits(v.ty)
                && matches!(a.kind, EK::Local(_))
                && only_assigns(v)
                && nonzero(prog, v, facts)
        }
        _ => false,
    }
}

/// A branch on `c` that tells a plain local from zero: (the local, whether it is nonzero on
/// the true side).
fn tested(prog: &Program, c: &Expr) -> Option<(u32, bool)> {
    fn is_zero(e: &Expr) -> bool {
        match &e.kind {
            EK::Const(0) => true,
            EK::Cast(x) => is_zero(x),
            _ => false,
        }
    }
    match &c.kind {
        EK::Bin(BinOp::Eq, a, b) if is_zero(b) => local_of(prog, a).map(|l| (l, false)),
        EK::Bin(BinOp::Eq, a, b) if is_zero(a) => local_of(prog, b).map(|l| (l, false)),
        EK::Bin(BinOp::Ne, a, b) if is_zero(b) => local_of(prog, a).map(|l| (l, true)),
        EK::Bin(BinOp::Ne, a, b) if is_zero(a) => local_of(prog, b).map(|l| (l, true)),
        EK::LogNot(a) => tested(prog, a).map(|(l, w)| (l, !w)),
        _ => local_of(prog, c).map(|l| (l, true)),
    }
}

/// The local whose value `e` is, through conversions that keep zero and only zero zero.
fn local_of(prog: &Program, e: &Expr) -> Option<u32> {
    match &e.kind {
        EK::Load(x) => match x.kind {
            EK::Local(l) => Some(l),
            _ => None,
        },
        EK::Cast(x)
            if prog.is_scalar(e.ty)
                && prog.is_scalar(x.ty)
                && !prog.is_float(e.ty)
                && !prog.is_float(x.ty)
                && (matches!(prog.ty(prog.unqual(e.ty)), Type::Bool) || prog.bits(e.ty) >= prog.bits(x.ty)) =>
        {
            local_of(prog, x)
        }
        _ => None,
    }
}

/// Does evaluating `e` as a statement end in a call that does not return?
fn stops(e: &Expr, noreturn: &dyn Fn(&str) -> bool, prog: &Program) -> bool {
    match &e.kind {
        EK::Cast(x) => stops(x, noreturn, prog),
        EK::Call(f, _) => direct(f).is_some_and(|f| noreturn(&prog.funcs[f as usize].name)),
        _ => false,
    }
}

/// Does `e` call a function `which` accepts?
fn calls_any(e: &Expr, which: &dyn Fn(&str) -> bool, prog: &Program) -> bool {
    if let EK::Call(f, _) = &e.kind
        && direct(f).is_some_and(|f| which(&prog.funcs[f as usize].name))
    {
        return true;
    }
    e.children().into_iter().any(|c| calls_any(c, which, prog))
}

fn direct(e: &Expr) -> Option<u32> {
    match &e.kind {
        EK::Func(f) => Some(*f),
        EK::Addr(f) | EK::Cast(f) => direct(f),
        _ => None,
    }
}
