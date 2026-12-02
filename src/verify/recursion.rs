//! Self-recursive tail calls, as the compiler turns them into a loop.
//!
//! A function whose recursive calls are tail calls (`return f(x, y);`), or tail calls combined
//! with an associative and commutative operation on an unsigned value (`return n * f(n - 1);`,
//! which compilers rewrite with an accumulator), computes the same as the function with each
//! such call replaced by a jump back to the start with the new parameter values.  The rewritten
//! function has a loop, which the proof by induction over loops handles; it is used only when
//! the binary does not make the recursive calls.
//!
//! Why the rewriting preserves the meaning of the source:
//!
//! * no local object has its address taken, so nothing can observe the frame of the caller
//!   once the tail call is made, and reusing it is invisible;
//! * the arguments are evaluated into fresh temporaries before any parameter is assigned, as
//!   the call evaluates them all before the callee starts;
//! * with an accumulator, the other operand reads only local variables and has no effect, so
//!   evaluating it before the call instead of after it changes nothing (the call cannot modify
//!   those variables), and `acc ⊕ (a ⊕ f(...))` = `(acc ⊕ a) ⊕ f(...)` holds for `+`, `*`
//!   modulo 2^n and for the bitwise operations; signed arithmetic, where regrouping could move
//!   an overflow, is not rewritten.

use crate::c::ast::{BinOp, Block, Body, EK, Expr, Local, Op, OpKind, Program, Term, TypeId};

fn mk(kind: EK, ty: TypeId, like: &Expr) -> Expr {
    Expr {
        kind,
        ty,
        loc: like.loc,
    }
}

/// Does the expression take the address of a local object?
fn takes_local_address(e: &Expr) -> bool {
    fn root_is_local(e: &Expr) -> bool {
        match &e.kind {
            EK::Local(_) | EK::Compound { .. } => true,
            EK::Member(x, _) | EK::BitField(x, ..) => root_is_local(x),
            _ => false,
        }
    }
    let mut stack = vec![e];
    while let Some(e) = stack.pop() {
        match &e.kind {
            EK::Addr(x) => {
                if root_is_local(x) {
                    return true;
                }
                stack.push(x);
            }
            EK::Deref(x)
            | EK::Member(x, _)
            | EK::BitField(x, ..)
            | EK::Bits(x, ..)
            | EK::Load(x)
            | EK::Cast(x)
            | EK::Neg(x)
            | EK::BitNot(x)
            | EK::LogNot(x)
            | EK::VaStart(x)
            | EK::VaArg(x) => stack.push(x),
            EK::Bin(_, a, b)
            | EK::PtrAdd(a, b, _)
            | EK::PtrDiff(a, b, _)
            | EK::LogAnd(a, b)
            | EK::LogOr(a, b)
            | EK::Comma(a, b)
            | EK::Assign(a, b)
            | EK::AssignOp(a, b, _) => {
                stack.push(a);
                stack.push(b);
            }
            EK::Cond(a, b, c) => {
                stack.push(a);
                stack.push(b);
                stack.push(c);
            }
            EK::Compound { items, .. } => stack.extend(items.iter().map(|i| &i.1)),
            EK::Call(f, args) => {
                stack.push(f);
                stack.extend(args.iter());
            }
            _ => {}
        }
    }
    false
}

/// An expression that reads only non-volatile local variables and has no effect.
fn pure_local(p: &Program, e: &Expr) -> bool {
    match &e.kind {
        EK::Const(_) => true,
        EK::Load(x) => matches!(x.kind, EK::Local(_)) && !p.is_volatile(x.ty),
        EK::Cast(x) | EK::Neg(x) | EK::BitNot(x) | EK::LogNot(x) => pure_local(p, x),
        EK::Bin(_, a, b) => pure_local(p, a) && pure_local(p, b),
        _ => false,
    }
}

/// `return c ? x : y;` as a branch to two returns, so that a recursive call in either arm is
/// in tail position.
fn split_conditional_returns(body: &Body) -> Body {
    let mut blocks = body.blocks.clone();
    let mut i = 0;
    while i < blocks.len() {
        if let Term::Ret(Some(e)) = &blocks[i].term
            && let EK::Cond(c, x, y) = &e.kind
        {
            let (c, ty) = ((**c).clone(), e.ty);
            let arm = |a: &Expr| {
                if a.ty == ty {
                    a.clone()
                } else {
                    mk(EK::Cast(Box::new(a.clone())), ty, a)
                }
            };
            let (x, y) = (arm(x), arm(y));
            let n = blocks.len();
            let (cov, loc) = (blocks[i].term_cov, blocks[i].term_loc);
            for v in [x, y] {
                blocks.push(Block {
                    ops: Vec::new(),
                    term: Term::Ret(Some(v)),
                    term_cov: cov,
                    term_loc: loc,
                });
            }
            blocks[i].term = Term::Br(c, n, n + 1);
            continue;
        }
        i += 1;
    }
    Body { blocks }
}

/// The arguments of `e` if it is a direct call of function `fid`.
fn self_call(e: &Expr, fid: u32) -> Option<&[Expr]> {
    match &e.kind {
        EK::Call(callee, args) => match &callee.kind {
            EK::Addr(f) if matches!(f.kind, EK::Func(id) if id == fid) => Some(args),
            _ => None,
        },
        _ => None,
    }
}

/// The program with the recursive tail calls of `fid` replaced by jumps, if it has any that
/// can be (see the module documentation).
pub(crate) fn tail_calls_as_loop(prog: &Program, fid: u32) -> Option<Program> {
    let f = &prog.funcs[fid as usize];
    let body = &split_conditional_returns(f.body.as_ref()?);
    if f.variadic_def || f.unsupported.is_some() {
        return None;
    }
    let ret = f.ty.ret;
    let params: Vec<TypeId> = f.locals[..f.nparams].iter().map(|l| l.ty).collect();
    if !params.iter().all(|&t| prog.is_scalar(t)) {
        return None;
    }
    let all_exprs = || {
        body.blocks.iter().flat_map(|b| {
            b.ops
                .iter()
                .flat_map(|op| match &op.kind {
                    OpKind::Eval(e) => vec![e],
                    OpKind::Init { items, .. } => items.iter().map(|i| &i.1).collect(),
                })
                .chain(match &b.term {
                    Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => Some(e),
                    _ => None,
                })
        })
    };
    if all_exprs().any(takes_local_address) {
        return None;
    }
    // Tail calls: (block, accumulated operation and its other operand, arguments).
    type Tail<'x> = (usize, Option<(BinOp, &'x Expr)>, &'x [Expr]);
    let mut tails: Vec<Tail> = Vec::new();
    let mut acc_op: Option<BinOp> = None;
    for (i, b) in body.blocks.iter().enumerate() {
        let Term::Ret(Some(e)) = &b.term else { continue };
        if let Some(args) = self_call(e, fid) {
            tails.push((i, None, args));
            continue;
        }
        let EK::Bin(op, x, y) = &e.kind else { continue };
        let unsigned_int = prog.is_scalar(ret) && !prog.is_ptr(ret) && !prog.is_float(ret) && !prog.is_signed(ret);
        let ok_op = match op {
            BinOp::Add | BinOp::Mul => unsigned_int,
            BinOp::And | BinOp::Or | BinOp::Xor => prog.is_scalar(ret) && !prog.is_ptr(ret) && !prog.is_float(ret),
            _ => false,
        };
        if !ok_op || e.ty != ret || acc_op.is_some_and(|o| o != *op) {
            continue;
        }
        let (other, args) = match (self_call(x, fid), self_call(y, fid)) {
            (Some(args), None) if x.ty == ret => (&**y, args),
            (None, Some(args)) if y.ty == ret => (&**x, args),
            _ => continue,
        };
        if other.ty != ret || !pure_local(prog, other) {
            continue;
        }
        acc_op = Some(*op);
        tails.push((i, Some((*op, other)), args));
    }
    if tails.is_empty() || tails.iter().any(|t| t.2.len() != f.nparams) {
        return None;
    }
    // Every return of a function with an accumulator must have a value.
    let mut reach = vec![false; body.blocks.len()];
    let mut work = vec![0usize];
    while let Some(b) = work.pop() {
        if std::mem::replace(&mut reach[b], true) {
            continue;
        }
        match &body.blocks[b].term {
            Term::Jump(t) => work.push(*t),
            Term::Br(_, t, e) => work.extend([*t, *e]),
            Term::Switch(_, cases, d) => work.extend(cases.iter().map(|c| c.2).chain([*d])),
            _ => {}
        }
    }
    if acc_op.is_some() && (0..body.blocks.len()).any(|b| reach[b] && matches!(body.blocks[b].term, Term::Ret(None))) {
        return None;
    }
    let cov = body.blocks[tails[0].0].term_cov;
    if cov == crate::c::lower::NO_COV {
        return None;
    }
    let mut locals: Vec<Local> = f.locals.clone();
    let temps: Vec<u32> = params
        .iter()
        .enumerate()
        .map(|(i, &ty)| {
            locals.push(Local {
                name: format!("<tail{i}>").into(),
                ty,
            });
            locals.len() as u32 - 1
        })
        .collect();
    let acc = acc_op.map(|_| {
        locals.push(Local {
            name: "<acc>".into(),
            ty: ret,
        });
        locals.len() as u32 - 1
    });
    let like = match &body.blocks[tails[0].0].term {
        Term::Ret(Some(e)) => e.clone(),
        _ => unreachable!("a tail call returns a value"),
    };
    let var = |i: u32| mk(EK::Local(i), locals[i as usize].ty, &like);
    let load = |i: u32| mk(EK::Load(Box::new(var(i))), locals[i as usize].ty, &like);
    let assign = |i: u32, v: Expr| Op {
        kind: OpKind::Eval(mk(
            EK::Assign(Box::new(var(i)), Box::new(v)),
            locals[i as usize].ty,
            &like,
        )),
        cov,
        loc: like.loc,
    };
    // The old entry block moves to the end; the new entry sets the accumulator and goes there.
    let mut blocks: Vec<Block> = body.blocks.clone();
    let start = blocks.len();
    let redirect = |t: &mut usize| {
        if *t == 0 {
            *t = start;
        }
    };
    for b in blocks.iter_mut() {
        match &mut b.term {
            Term::Jump(t) => redirect(t),
            Term::Br(_, t, e) => {
                redirect(t);
                redirect(e);
            }
            Term::Switch(_, cases, d) => {
                cases.iter_mut().for_each(|c| redirect(&mut c.2));
                redirect(d);
            }
            _ => {}
        }
    }
    let mut entry_ops = Vec::new();
    if let (Some(op), Some(a)) = (acc_op, acc) {
        let bits = prog.bits(ret);
        let identity = match op {
            BinOp::Mul => 1,
            BinOp::And => crate::term::mask(bits),
            _ => 0,
        };
        entry_ops.push(assign(a, mk(EK::Const(identity), ret, &like)));
    }
    let old_entry = std::mem::replace(
        &mut blocks[0],
        Block {
            ops: entry_ops,
            term: Term::Jump(start),
            term_cov: crate::c::lower::NO_COV,
            term_loc: like.loc,
        },
    );
    blocks.push(old_entry);
    let at = |i: usize| if i == 0 { start } else { i };
    for &(i, with, args) in &tails {
        let b = &mut blocks[at(i)];
        for (k, a) in args.iter().enumerate() {
            let ty = params[k];
            let v = if a.ty == ty {
                a.clone()
            } else {
                mk(EK::Cast(Box::new(a.clone())), ty, a)
            };
            b.ops.push(assign(temps[k], v));
        }
        if let (Some((op, other)), Some(a)) = (with, acc) {
            let v = mk(EK::Bin(op, Box::new(load(a)), Box::new(other.clone())), ret, other);
            b.ops.push(assign(a, v));
        }
        for (k, &t) in temps.iter().enumerate() {
            b.ops.push(assign(k as u32, load(t)));
        }
        b.term = Term::Jump(start);
    }
    // The value of every other return joins the accumulator.
    if let (Some(op), Some(a)) = (acc_op, acc) {
        let tail_blocks: Vec<usize> = tails.iter().map(|t| at(t.0)).collect();
        for (i, b) in blocks.iter_mut().enumerate() {
            if tail_blocks.contains(&i) {
                continue;
            }
            if let Term::Ret(Some(e)) = &mut b.term {
                let mut v = std::mem::replace(e, like.clone());
                if v.ty != ret {
                    v = mk(EK::Cast(Box::new(v.clone())), ret, &v);
                }
                *e = mk(EK::Bin(op, Box::new(load(a)), Box::new(v)), ret, &like);
            }
        }
    }
    let mut out = prog.clone();
    let g = &mut out.funcs[fid as usize];
    g.locals = locals;
    g.body = Some(Body { blocks });
    Some(out)
}
