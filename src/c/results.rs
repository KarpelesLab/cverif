//! Functions whose result is never zero, or is one of a few values.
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
//!
//! `result_ranges` does the same with sets of values (see the comment above it).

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

// ----- the values a function may return -----------------------------------------------------
//
// The same reasoning, with sets of values in place of "nonzero".  A compiler that sees a
// callee may work out the few values it can return and fit the caller's tests to them: GCC
// at `-Os` turns `if (r >= 0) return r;` after `r = readline_process_char(c)` into
// `r != -1`, the callee returning -1, 0 or one of the control characters 1 to 5; and
// `if (ret & 0x100) return ret;` after `ret = parse_compile_execute(...)` into `return
// 0x100`, the callee giving `ret` no other value with that bit.
//
// The facts are, for a plain local of integer type, a set of values it is known to hold
// one of (a must-analysis again: at a block the union of what holds on every edge in, a
// local known on only some of them is not known).  A constant assigned gives a set of one
// value, a plain local copied gives its set, a conversion keeps a set whose values the new
// type holds; a branch that compares a local with a constant (`c <= 5`, `c == 3`, `c`
// alone, through conversions that keep every value, and the operands of `&&` on its true
// side, of `||` on its false side) narrows the local's set on each side, and a side on
// which it is empty is not reached.  A local assigned anywhere in the condition is not
// narrowed by it.  The function's result is the union of the sets of the values its
// `return`s give from blocks reached; it is known when every `return` with a value gives a
// value with a known set. Addition and subtraction in a return expression use the ranges
// of their operands when all the results fit. The flow analysis keeps its existing rules
// for assignments, since following arithmetic assignments through loops needs widening.
//
// A call of a function that may return twice (`setjmp`, `nlr_push`) forgets every fact: on
// its second return the locals changed since the first hold indeterminate values (C11
// 7.13.2.1p3), and the facts after it must hold of that arrival too.  Every fact the
// analysis keeps is then one that holds on every way to the point, both returns included.

/// A set of values: sorted, disjoint, non-adjacent inclusive ranges of mathematical values.
pub type ValueSet = Vec<(i128, i128)>;

/// At most this many ranges in a set; more are joined into the range that spans them.
const MAX_RANGES: usize = 8;

/// For every function of integer result type: the values it may return (empty: not known,
/// or the whole range of its type).  Nothing is said of the functions marked in `unknown`,
/// of those that do not return, nor of those the front end could not read in full.
pub fn result_ranges(prog: &Program, unknown: &[bool], noreturn_lib: &[&str], twice_lib: &[&str]) -> Vec<ValueSet> {
    (0..prog.funcs.len())
        .map(|fid| {
            if unknown.get(fid).copied().unwrap_or(false) {
                return Vec::new();
            }
            let f = &prog.funcs[fid];
            if noreturn_lib.contains(&&*f.name) || prog.noreturn.contains(&*f.name) {
                return Vec::new();
            }
            let set = returned_values(prog, fid as u32, noreturn_lib, twice_lib).unwrap_or_default();
            match type_range(prog, f.ty.ret) {
                Some(all) if set != vec![all] => set,
                _ => Vec::new(),
            }
        })
        .collect()
}

/// The range of values of an integer type.
fn type_range(prog: &Program, t: TypeId) -> Option<(i128, i128)> {
    match prog.ty(prog.unqual(t)) {
        Type::Bool => Some((0, 1)),
        Type::Int { .. } if prog.bits(t) <= 64 => {
            let b = prog.bits(t) as u32;
            Some(if prog.is_signed(t) {
                (-(1i128 << (b - 1)), (1i128 << (b - 1)) - 1)
            } else {
                (0, (1i128 << b) - 1)
            })
        }
        _ => None,
    }
}

/// Sorts and merges ranges into a set, joining them into one past `MAX_RANGES`.
fn normalize(mut v: Vec<(i128, i128)>) -> ValueSet {
    v.retain(|&(lo, hi)| lo <= hi);
    v.sort_unstable();
    let mut out: ValueSet = Vec::with_capacity(v.len());
    for (lo, hi) in v {
        match out.last_mut() {
            Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
            _ => out.push((lo, hi)),
        }
    }
    if out.len() > MAX_RANGES {
        let (lo, hi) = (out[0].0, out[out.len() - 1].1);
        out = vec![(lo, hi)];
    }
    out
}

fn union(a: &ValueSet, b: &ValueSet) -> ValueSet {
    normalize(a.iter().chain(b).copied().collect())
}

fn intersect(a: &ValueSet, b: &ValueSet) -> ValueSet {
    let mut out = Vec::new();
    for &(alo, ahi) in a {
        for &(blo, bhi) in b {
            let (lo, hi) = (alo.max(blo), ahi.min(bhi));
            if lo <= hi {
                out.push((lo, hi));
            }
        }
    }
    normalize(out)
}

/// The value of the constant `c` of type `t`.
fn const_value(prog: &Program, c: u64, t: TypeId) -> Option<i128> {
    let (lo, _) = type_range(prog, t)?;
    let b = prog.bits(t) as u32;
    let v = (c as u128 & ((1u128 << b) - 1)) as i128;
    Some(if lo < 0 && v >= 1i128 << (b - 1) {
        v - (1i128 << b)
    } else {
        v
    })
}

/// Facts: for some plain locals, the set of values each holds one of.
type Facts = std::collections::HashMap<u32, ValueSet>;

/// The set of values `e` takes, given the facts (None: not known).
fn values(prog: &Program, e: &Expr, facts: &Facts, return_arithmetic: bool) -> Option<ValueSet> {
    let all = type_range(prog, e.ty)?;
    match &e.kind {
        EK::Const(c) => const_value(prog, *c, e.ty).map(|v| vec![(v, v)]),
        EK::Load(x) => match x.kind {
            EK::Local(l) => facts.get(&l).cloned(),
            _ => None,
        },
        EK::Cast(x) => {
            let s = values(prog, x, facts, return_arithmetic)?;
            if matches!(prog.ty(prog.unqual(e.ty)), Type::Bool) {
                let zero = s.iter().any(|&(lo, hi)| lo <= 0 && 0 <= hi);
                let other = s.iter().any(|&(lo, hi)| lo != 0 || hi != 0);
                return Some(normalize(
                    [(zero, (0, 0)), (other, (1, 1))]
                        .into_iter()
                        .filter(|x| x.0)
                        .map(|x| x.1)
                        .collect(),
                ));
            }
            // A conversion that keeps every value of the set keeps the set.
            (s.iter().all(|&(lo, hi)| all.0 <= lo && hi <= all.1)).then_some(s)
        }
        EK::Cond(_, a, b) => Some(union(
            &values(prog, a, facts, return_arithmetic)?,
            &values(prog, b, facts, return_arithmetic)?,
        )),
        // (Of a value of the same type, the negation if the type holds it.)
        EK::Neg(x) if x.ty == e.ty => {
            let s: ValueSet = values(prog, x, facts, return_arithmetic)?
                .iter()
                .rev()
                .map(|&(lo, hi)| (-hi, -lo))
                .collect();
            (s.iter().all(|&(lo, hi)| all.0 <= lo && hi <= all.1)).then_some(s)
        }
        EK::Bin(op @ (BinOp::Add | BinOp::Sub), a, b) if return_arithmetic => {
            let left = values(prog, a, facts, true)?;
            let right = values(prog, b, facts, true)?;
            let mut out = Vec::with_capacity(left.len() * right.len());
            for (al, ah) in left {
                for &(bl, bh) in &right {
                    let (lo, hi) = if *op == BinOp::Add {
                        (al + bl, ah + bh)
                    } else {
                        (al - bh, ah - bl)
                    };
                    if lo < all.0 || hi > all.1 {
                        return None;
                    }
                    out.push((lo, hi));
                }
            }
            Some(normalize(out))
        }
        _ => None,
    }
}

/// The plain local whose value `e` is, through conversions that keep every value of the
/// local's type.  `range`: for each local, the range of its type if it is plain.
fn local_through(prog: &Program, e: &Expr, range: &[Option<(i128, i128)>]) -> Option<u32> {
    match &e.kind {
        EK::Load(x) => match x.kind {
            EK::Local(l) if range[l as usize].is_some() => Some(l),
            _ => None,
        },
        EK::Cast(x) => {
            let (to, from) = (type_range(prog, e.ty)?, type_range(prog, x.ty)?);
            (to.0 <= from.0 && from.1 <= to.1).then_some(())?;
            local_through(prog, x, range)
        }
        _ => None,
    }
}

/// Every local `e` assigns.
fn assigned(e: &Expr, out: &mut Vec<u32>) {
    if let EK::Assign(a, _) | EK::AssignOp(a, _, _) = &e.kind
        && let EK::Local(l) = a.kind
    {
        out.push(l);
    }
    e.children().into_iter().for_each(|c| assigned(c, out));
}

/// Narrows the facts by the condition `c` having the truth value `truth`; false if that
/// cannot happen.  `skip`: locals assigned in the condition, which are not narrowed.
fn narrow(
    prog: &Program,
    c: &Expr,
    truth: bool,
    range: &[Option<(i128, i128)>],
    skip: &[u32],
    facts: &mut Facts,
) -> bool {
    // The local `l` holds a value of `allowed`.
    let restrict = |l: u32, allowed: ValueSet, facts: &mut Facts| {
        if skip.contains(&l) {
            return true;
        }
        let Some(all) = range[l as usize] else { return true };
        let now = facts.get(&l).cloned().unwrap_or_else(|| vec![all]);
        let new = intersect(&now, &allowed);
        if new.is_empty() {
            return false;
        }
        facts.insert(l, new);
        true
    };
    match &c.kind {
        EK::LogNot(a) => narrow(prog, a, !truth, range, skip, facts),
        EK::LogAnd(a, b) if truth => {
            narrow(prog, a, true, range, skip, facts) && narrow(prog, b, true, range, skip, facts)
        }
        EK::LogOr(a, b) if !truth => {
            narrow(prog, a, false, range, skip, facts) && narrow(prog, b, false, range, skip, facts)
        }
        EK::Bin(op @ (BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le), a, b) => {
            // The local on the left, the constant on the right, `flip` if they were the
            // other way round.
            let konst = |e: &Expr| match values(prog, e, &Facts::new(), false).as_deref() {
                Some(&[(lo, hi)]) if lo == hi => Some(lo),
                _ => None,
            };
            let (l, k, flip) = match (local_through(prog, a, range), local_through(prog, b, range)) {
                (Some(l), _) if let Some(k) = konst(b) => (l, k, false),
                (_, Some(l)) if let Some(k) = konst(a) => (l, k, true),
                _ => return true,
            };
            // (The comparison is of values of the operands' common type, which holds every
            // value of the local's type and the constant's value.)
            let (min, max) = (i128::MIN / 2, i128::MAX / 2);
            let allowed: ValueSet = match (op, truth, flip) {
                (BinOp::Eq, true, _) | (BinOp::Ne, false, _) => vec![(k, k)],
                (BinOp::Eq, false, _) | (BinOp::Ne, true, _) => vec![(min, k - 1), (k + 1, max)],
                // l < k, or not k < l
                (BinOp::Lt, true, false) | (BinOp::Le, false, true) => vec![(min, k - 1)],
                // l <= k, or not k <= l... is l < k: no; not (k <= l) is l < k
                (BinOp::Le, true, false) | (BinOp::Lt, false, true) => vec![(min, k)],
                // not l < k, or k <= l
                (BinOp::Lt, false, false) | (BinOp::Le, true, true) => vec![(k, max)],
                // not l <= k, or k < l
                (BinOp::Le, false, false) | (BinOp::Lt, true, true) => vec![(k + 1, max)],
                _ => return true,
            };
            restrict(l, allowed, facts)
        }
        _ => match local_through(prog, c, range) {
            Some(l) if truth => restrict(l, vec![(i128::MIN / 2, -1), (1, i128::MAX / 2)], facts),
            Some(l) => restrict(l, vec![(0, 0)], facts),
            None => true,
        },
    }
}

/// The values the function's `return`s give (see above); None if not known.
fn returned_values(prog: &Program, fid: u32, noreturn_lib: &[&str], twice_lib: &[&str]) -> Option<ValueSet> {
    let f = &prog.funcs[fid as usize];
    type_range(prog, f.ty.ret)?;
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
    let noreturn = |name: &str| noreturn_lib.contains(&name) || prog.noreturn.contains(name);
    // The locals only ever read or assigned as a whole, of integer type, with the range
    // of their type.
    let mut plain: Vec<bool> = f
        .locals
        .iter()
        .map(|l| prog.is_integer(l.ty) && !prog.is_volatile(l.ty))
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
    let range: Vec<Option<(i128, i128)>> = (f.locals.iter().zip(&plain))
        .map(|(l, &p)| if p { type_range(prog, l.ty) } else { None })
        .collect();
    // Evaluating `e`: forget what it assigns, everything after a call that may return twice.
    let forget = |e: &Expr, facts: &mut Facts| {
        if calls_any(e, &twice, prog) {
            facts.clear();
        } else {
            let mut a = Vec::new();
            assigned(e, &mut a);
            for l in a {
                facts.remove(&l);
            }
        }
    };
    // The effect of one operation; false if it does not return.
    let op_step = |op: &Op, facts: &mut Facts| match &op.kind {
        OpKind::Eval(e) => {
            let before = facts.clone();
            forget(e, facts);
            // A chain of plain assignments `a = b = 1` stores the same value in each.
            let mut x = e;
            loop {
                match &x.kind {
                    EK::Cast(y) if x.ty == VOID => x = y,
                    EK::Assign(a, v) => {
                        if let EK::Local(l) = a.kind
                            && range[l as usize].is_some()
                            && only_reads(v)
                            && let Some(s) = values(prog, v, &before, false)
                        {
                            facts.insert(l, s);
                        }
                        x = v;
                    }
                    _ => break,
                }
            }
            !stops(e, &noreturn, prog)
        }
        OpKind::Init { var, items, .. } => {
            for it in items {
                forget(&it.1, facts);
            }
            facts.remove(var);
            if range[*var as usize].is_some()
                && items.len() == 1
                && only_reads(&items[0].1)
                && let Some(s) = values(prog, &items[0].1, facts, false)
            {
                facts.insert(*var, s);
            }
            true
        }
    };
    // Facts at the entry of each block; None: not reached yet (every fact holds).
    let mut at: Vec<Option<Facts>> = vec![None; body.blocks.len()];
    at[0] = Some(Facts::new());
    let mut work = vec![0usize];
    let mut budget = 200 * body.blocks.len() + 1000;
    while let Some(b) = work.pop() {
        budget = budget.checked_sub(1)?;
        let Some(mut facts) = at[b].clone() else { continue };
        let blk = &body.blocks[b];
        if !blk.ops.iter().all(|op| op_step(op, &mut facts)) {
            continue;
        }
        let mut flow = |to: usize, facts: Facts, work: &mut Vec<usize>| {
            let new = match &at[to] {
                None => facts,
                Some(old) => (old.iter())
                    .filter_map(|(l, s)| facts.get(l).map(|t| (*l, union(s, t))))
                    .collect(),
            };
            if at[to].as_ref() != Some(&new) {
                at[to] = Some(new);
                work.push(to);
            }
        };
        match &blk.term {
            Term::Jump(t) => flow(*t, facts, &mut work),
            Term::Br(c, t, e) => {
                forget(c, &mut facts);
                let mut skip = Vec::new();
                assigned(c, &mut skip);
                let (mut yes, mut no) = (facts.clone(), facts);
                if narrow(prog, c, true, &range, &skip, &mut yes) {
                    flow(*t, yes, &mut work);
                }
                if narrow(prog, c, false, &range, &skip, &mut no) {
                    flow(*e, no, &mut work);
                }
            }
            Term::Switch(c, cases, d) => {
                forget(c, &mut facts);
                for &(_, _, t) in cases {
                    flow(t, facts.clone(), &mut work);
                }
                flow(*d, facts, &mut work);
            }
            Term::Ret(_) | Term::Unreachable => {}
        }
    }
    // The values of the returns from the blocks reached.
    let mut out: Option<ValueSet> = None;
    for (b, blk) in body.blocks.iter().enumerate() {
        let Some(mut facts) = at[b].clone() else { continue };
        if !blk.ops.iter().all(|op| op_step(op, &mut facts)) {
            continue;
        }
        if let Term::Ret(Some(e)) = &blk.term {
            if !only_reads(e) {
                return None;
            }
            let s = values(prog, e, &facts, true)?;
            out = Some(match out {
                None => s,
                Some(o) => union(&o, &s),
            });
        }
    }
    out
}

/// `e` reads constants and locals only, and assigns nothing: its value is the same read
/// from the facts before it as after.
fn only_reads(e: &Expr) -> bool {
    match &e.kind {
        EK::Const(_) => true,
        EK::Load(x) => matches!(x.kind, EK::Local(_)),
        EK::Cast(x) | EK::Neg(x) | EK::LogNot(x) => only_reads(x),
        EK::Bin(_, a, b) | EK::LogAnd(a, b) | EK::LogOr(a, b) => only_reads(a) && only_reads(b),
        EK::Cond(c, a, b) => only_reads(c) && only_reads(a) && only_reads(b),
        _ => false,
    }
}

// ----- functions that write no memory -------------------------------------------------------
//
// A compiler that sees a callee may work out that it writes no memory at all (GCC's
// `ipa-pure-const` makes such a function `pure`), and keep a value it loaded before the call
// in a register across it: MicroPython's `scope_check_to_close_over` keeps `scope->parent`
// across its calls of `scope_find`, a search that only reads, where the source reads it again.
// Where the call is compared as an event, the source side has to know the same thing.
//
// The analysis is syntactic and errs towards "may write".  A function writes no memory when
// its body stores only to its own locals as a whole or member by member (never through a
// pointer, not even one to its own local), reads nothing volatile, has no inline assembly,
// no variable-length array, `alloca`, compound literal or variable arguments, and calls only
// functions that write no memory by the same rule (directly: a call through a pointer may
// reach anything).  That is a greatest fixpoint over the calls, so that recursion is allowed.
// A store to the function's own local is no store the caller can see: the local lives in the
// callee's frame, whose address nothing outside learns (no pointer to it is stored, all
// stores being to locals, and a pointer returned to a dead local is no pointer the caller
// may use).  The claim is about the source; a caller relying on it is correct if the callee
// is, which is what comparing calls as events assumes in any case.

/// For every function: does its source write no memory (see above)?  Nothing is said of the
/// functions marked in `unknown`, nor of those the front end could not read in full.
pub fn writes_nothing(prog: &Program, unknown: &[bool]) -> Vec<bool> {
    let n = prog.funcs.len();
    // (whether the body alone writes nothing, and the functions it calls)
    let mut callees: Vec<Vec<u32>> = vec![Vec::new(); n];
    let mut pure: Vec<bool> = (0..n)
        .map(|fid| {
            !unknown.get(fid).copied().unwrap_or(false)
                && match own_writes_nothing(prog, fid as u32) {
                    Some(c) => {
                        callees[fid] = c;
                        true
                    }
                    None => false,
                }
        })
        .collect();
    loop {
        let mut changed = false;
        for fid in 0..n {
            if pure[fid] && callees[fid].iter().any(|&c| !pure[c as usize]) {
                pure[fid] = false;
                changed = true;
            }
        }
        if !changed {
            return pure;
        }
    }
}

/// The functions `fid` calls, if its body writes nothing itself (see above).
fn own_writes_nothing(prog: &Program, fid: u32) -> Option<Vec<u32>> {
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
    // An lvalue that is a local of the function or a member of one.
    fn local_place(e: &Expr) -> bool {
        match &e.kind {
            EK::Local(_) => true,
            EK::Member(x, _) | EK::BitField(x, ..) => local_place(x),
            _ => false,
        }
    }
    fn walk(prog: &Program, e: &Expr, calls: &mut Vec<u32>) -> bool {
        let ok = match &e.kind {
            EK::Const(_)
            | EK::FConst(_)
            | EK::Str(_)
            | EK::Local(_)
            | EK::Global(_)
            | EK::Func(_)
            | EK::Prev
            | EK::VlaLive(_)
            | EK::ScopeEnd(_)
            | EK::RoundEnd(_)
            | EK::Deref(_)
            | EK::Member(..)
            | EK::BitField(..)
            | EK::Addr(_)
            | EK::Cast(_)
            | EK::Neg(_)
            | EK::BitNot(_)
            | EK::LogNot(_)
            | EK::Bin(..)
            | EK::PtrAdd(..)
            | EK::PtrDiff(..)
            | EK::LogAnd(..)
            | EK::LogOr(..)
            | EK::Cond(..)
            | EK::Comma(..) => true,
            EK::Load(x) => !prog.is_volatile(x.ty) && !prog.is_volatile(e.ty),
            EK::Assign(l, _) | EK::AssignOp(l, _, _) => local_place(l) && !prog.is_volatile(l.ty),
            EK::Call(f, _) => match direct(f) {
                Some(c) => {
                    calls.push(c);
                    true
                }
                None => false,
            },
            _ => false,
        };
        ok && e.children().into_iter().all(|c| walk(prog, c, calls))
    }
    let mut calls = Vec::new();
    for b in &body.blocks {
        for op in &b.ops {
            let ok = match &op.kind {
                OpKind::Eval(e) => walk(prog, e, &mut calls),
                OpKind::Init { var, items, .. } => {
                    !prog.is_volatile(f.locals[*var as usize].ty) && items.iter().all(|i| walk(prog, &i.1, &mut calls))
                }
            };
            if !ok {
                return None;
            }
        }
        let ok = match &b.term {
            Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => walk(prog, e, &mut calls),
            Term::Jump(_) | Term::Ret(None) | Term::Unreachable => true,
        };
        if !ok {
            return None;
        }
    }
    calls.sort_unstable();
    calls.dedup();
    Some(calls)
}
