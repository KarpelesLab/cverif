//! Loops of the source that compute what a library function computes, as the compiler turns
//! them into calls of that function (GCC's loop-idiom recognition, `-ftree-loop-distribute-patterns`,
//! on at `-O2` and `-Os`: a byte-counting loop becomes a call of `strlen`).
//!
//! [`loops_as_calls`] rewrites such a loop into the call and the updates of the loop's
//! variables the call's value gives.  The verifier uses the rewritten program only when the
//! binary calls the function (see `verify::idiom_attempt`); otherwise the loop is compared as
//! the loop it is.
//!
//! # The `strlen` loop
//!
//! A loop of the control-flow graph made of
//!
//! * a head block with no operation of its own whose branch goes on into the body while the
//!   byte at address `A` is not zero (`*p`, `*p != '\0'`, `s[i] != 0`, `!(*p == 0)`), and
//!   otherwise leaves the loop;
//! * a body of straight-line blocks, each entered only from the one before it (the first
//!   from the head), the last of which jumps back to the head, whose operations do nothing
//!   but add one to locals: each of a set `S` of locals exactly once per round (`n++`,
//!   `++p`, `len += 1`, `x = x + 1`, a comma of such);
//!
//! where the locals of `S` are integers (not `_Bool`) or pointers, neither volatile nor ever
//! having their address taken in the function, and `A` is either `p` with `p` a pointer of
//! `S` stepped by one byte (possibly converted to another pointer type), or `B + i`
//! (`B[i]`) with `i` an integer of `S` at least 32 bits wide and `B` an expression that
//! mentions no local of `S` and has no effect and no volatile access.
//!
//! is rewritten to `t = strlen(A); v = v + t` for each `v` of `S` (in `v`'s type: modulo its
//! width for an integer, `t` elements on for a pointer), then the jump to where the loop
//! leaves.
//!
//! Why that is the loop's meaning.  The loop writes nothing but the locals of `S`, whose
//! addresses are never taken: no pointer reaches them, so no byte it reads is one of them
//! and memory is the same at every round; `B` reads only memory and locals outside `S`,
//! and has the same value at every round.  So the round `k` (from 0) tests the byte at
//! `A₀ + k` (`p` steps one byte, or `i` steps one and `B[i]` is one byte on, modulo 2³²
//! as addresses are, `i` being at least as wide as an address), and the loop stops at the
//! first `k` whose byte is zero: `k = strlen(A₀)` (C11 7.24.6.3), having added one `k`
//! times to each variable of `S`.  `v + 1` converted back to `v`'s type `k` times is
//! `v + k` modulo the width of the type (the conversion of an out-of-range value to a
//! narrower signed type is the same truncation, as GCC defines it; a signed `int` that would
//! overflow on the way is undefined in the loop, so any value will do), and a pointer `k`
//! elements on.  Where no byte is zero before the end of the object, the loop reads past
//! it, which is undefined, as is `strlen` there.  The test reads the byte once per round
//! and nothing observes reads of memory that is not volatile, so reading the bytes in
//! `strlen` instead is the same.  The call stands for the library's `strlen`: the verifier
//! does not rewrite where the program defines a function of that name, and says what the
//! result rests on where the C standard does not define the library (a freestanding
//! program, see `verify::idiom_attempt`).

use super::ast::{
    BinOp, Block, EK, Expr, Func, FuncType, INT, Local, Op, OpKind, Program, Term, Type, TypeId, UCHAR, UINT,
};
use std::collections::HashSet;
use std::sync::Arc as Rc;

/// The library functions loops are rewritten into.
pub const IDIOM_FUNCS: &[&str] = &["strlen", "memset"];

/// How a local of `S` steps: an integer by one, a pointer by one element of that size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Int,
    Ptr(u32),
}

/// A function called: its id, its type, the id of its type and of a pointer to it.
type Callee = (u32, Rc<FuncType>, TypeId, TypeId);

/// What a loop found computes.
enum Kind {
    /// `strlen` of the address.
    Strlen,
    /// `memset` of the address, for `count` (unsigned, evaluated where the loop is entered)
    /// elements of `elem` bytes, to the byte of `value`.
    Memset { elem: u32, value: Expr, count: Expr },
}

/// A loop found by [`strlen_loop`] or [`memset_loop`].
struct Found {
    kind: Kind,
    head: usize,
    exit: usize,
    /// The address of the first byte the loop reads or writes, evaluated at the head.
    addr: Expr,
    /// The locals of `S` and how each steps, with the coverage point of the operation that
    /// steps it.
    steps: Vec<(u32, Step)>,
    covs: Vec<u32>,
    /// The head's condition, and whether the loop goes on where it holds.
    cond: Expr,
    sense: bool,
}

/// Locals whose address the function takes somewhere.
fn addressed_locals(f: &Func) -> HashSet<u32> {
    fn root(e: &Expr) -> Option<u32> {
        match &e.kind {
            EK::Local(v) => Some(*v),
            EK::Member(x, _) | EK::BitField(x, ..) => root(x),
            _ => None,
        }
    }
    let mut out = HashSet::new();
    let Some(body) = &f.body else { return out };
    let mut stack: Vec<&Expr> = body.exprs().collect();
    while let Some(e) = stack.pop() {
        match &e.kind {
            EK::Addr(x) => out.extend(root(x)),
            // (An `asm` operand that is an lvalue may be given to the template as an address.)
            EK::Asm(a) => out.extend(a.outputs.iter().chain(&a.inputs).filter_map(|o| root(&o.expr))),
            EK::Compound { var, .. } => {
                out.insert(*var);
            }
            EK::Alloca(_, _, Some(v)) => {
                out.insert(*v);
            }
            _ => {}
        }
        stack.extend(e.children());
    }
    out
}

fn is_zero(e: &Expr) -> bool {
    match &e.kind {
        EK::Const(0) => true,
        EK::Cast(x) => is_zero(x),
        _ => false,
    }
}

fn is_one(p: &Program, e: &Expr) -> bool {
    match &e.kind {
        EK::Const(1) => true,
        EK::Cast(x) => p.is_integer(e.ty) && !matches!(p.ty(e.ty), Type::Bool) && is_one(p, x),
        _ => false,
    }
}

/// The byte tested by a branch condition: the address it is read from, and whether the
/// condition holds where the byte is not zero (`true`) or where it is (`false`).
fn byte_test<'e>(p: &Program, e: &'e Expr) -> Option<(&'e Expr, bool)> {
    match &e.kind {
        // (A conversion between integers keeps whether a byte is zero: it is widened.)
        EK::Cast(x) if p.is_integer(e.ty) && p.is_integer(x.ty) && p.bits(e.ty) >= p.bits(x.ty) => byte_test(p, x),
        EK::LogNot(x) => byte_test(p, x).map(|(a, s)| (a, !s)),
        EK::Bin(op @ (BinOp::Ne | BinOp::Eq), x, y) => {
            let (v, z) = if is_zero(y) { (x, y) } else { (y, x) };
            if !is_zero(z) || !p.is_integer(v.ty) {
                return None;
            }
            byte_test(p, v).map(|(a, s)| (a, if *op == BinOp::Ne { s } else { !s }))
        }
        EK::Load(l) => match &l.kind {
            EK::Deref(a)
                if !p.is_volatile(l.ty)
                    && p.is_integer(l.ty)
                    && !matches!(p.ty(l.ty), Type::Bool)
                    && p.size_of(l.ty) == Some(1) =>
            {
                Some((a, true))
            }
            _ => None,
        },
        _ => None,
    }
}

/// The local an operation adds one to, and how it steps; several for a comma.
fn increments(p: &Program, e: &Expr, out: &mut Vec<(u32, Step)>) -> bool {
    // `old + 1` in `ty`, the type of local `v`, with `old` the value before (`EK::Prev` or
    // a load of `v`).
    fn plus_one(p: &Program, e: &Expr, ty: TypeId, old: &dyn Fn(&Expr) -> bool) -> Option<Step> {
        let ty = p.unqual(ty);
        if p.is_ptr(ty) {
            return match &e.kind {
                EK::PtrAdd(x, one, size) if e.ty == ty && old(x) && is_one(p, one) => Some(Step::Ptr(*size)),
                _ => None,
            };
        }
        if !p.is_integer(ty) || matches!(p.ty(ty), Type::Bool) {
            return None;
        }
        // `(T)((W)old + 1)` with `W` at least as wide as `T`, or `old + 1` in `T`.
        let sum = match &e.kind {
            EK::Cast(x) if e.ty == ty => x,
            _ if e.ty == ty => e,
            _ => return None,
        };
        let w = sum.ty;
        if !p.is_integer(w) || matches!(p.ty(w), Type::Bool) || p.bits(w) < p.bits(ty) {
            return None;
        }
        let EK::Bin(BinOp::Add, x, y) = &sum.kind else {
            return None;
        };
        let (x, y) = if is_one(p, y) { (x, y) } else { (y, x) };
        if !is_one(p, y) {
            return None;
        }
        let x = match &x.kind {
            EK::Cast(z) if x.ty == w && z.ty == ty => &**z,
            _ if x.ty == ty => &**x,
            _ => return None,
        };
        old(x).then_some(Step::Int)
    }
    match &e.kind {
        EK::Comma(a, b) => increments(p, a, out) && increments(p, b, out),
        EK::Cast(x) if matches!(p.ty(e.ty), Type::Void) => increments(p, x, out),
        EK::AssignOp(l, r, _) => {
            let EK::Local(v) = l.kind else { return false };
            match plus_one(p, r, l.ty, &|x| matches!(x.kind, EK::Prev)) {
                Some(s) => {
                    out.push((v, s));
                    true
                }
                None => false,
            }
        }
        EK::Assign(l, r) => {
            let EK::Local(v) = l.kind else { return false };
            let old = |x: &Expr| matches!(&x.kind, EK::Load(y) if matches!(y.kind, EK::Local(w) if w == v));
            match plus_one(p, r, l.ty, &old) {
                Some(s) => {
                    out.push((v, s));
                    true
                }
                None => false,
            }
        }
        _ => false,
    }
}

/// Does `e` mention one of `locals`, have an effect or access something volatile?
fn varies(p: &Program, e: &Expr, locals: &HashSet<u32>) -> bool {
    match &e.kind {
        EK::Local(v) => locals.contains(v),
        EK::Assign(..)
        | EK::AssignOp(..)
        | EK::Prev
        | EK::Call(..)
        | EK::Compound { .. }
        | EK::VaStart(_)
        | EK::VaArg(_)
        | EK::Alloca(..)
        | EK::VlaLive(_)
        | EK::ScopeEnd(_)
        | EK::RoundEnd(_)
        | EK::Asm(_)
        | EK::AsmBlock(_) => true,
        EK::Load(x) if p.is_volatile(x.ty) => true,
        _ => e.children().into_iter().any(|c| varies(p, c, locals)),
    }
}

/// The body of a loop whose head is `head`, entered at `body`: straight-line blocks, each
/// entered only from the one before it, back to the head, whose operations add one to the
/// locals of `S`, each once, after one store (`lvalue = value`, with its coverage point) as
/// the body's first operation where `store` (and only then).  The locals of `S` are neither
/// volatile nor have their address taken.
#[allow(clippy::type_complexity)]
fn walk<'f>(
    p: &Program,
    f: &'f Func,
    preds: &[usize],
    addressed: &HashSet<u32>,
    (head, body): (usize, usize),
    store: bool,
) -> Option<(Vec<(u32, Step)>, Vec<u32>, Vec<usize>, Option<(&'f Expr, &'f Expr)>)> {
    let blocks = &f.body.as_ref()?.blocks;
    let mut steps: Vec<(u32, Step)> = Vec::new();
    let mut covs = Vec::new();
    let mut chain = Vec::new();
    let mut stored = None;
    let mut b = body;
    loop {
        if b == head || chain.contains(&b) || chain.len() > 8 || preds[b] != 1 {
            return None;
        }
        chain.push(b);
        for op in &blocks[b].ops {
            let OpKind::Eval(x) = &op.kind else { return None };
            if store && stored.is_none() {
                let EK::Assign(l, v) = &x.kind else { return None };
                stored = Some((&**l, &**v));
                continue;
            }
            if !increments(p, x, &mut steps) {
                return None;
            }
            covs.resize(steps.len(), op.cov);
        }
        match blocks[b].term {
            Term::Jump(n) if n == head => break,
            Term::Jump(n) => b = n,
            _ => return None,
        }
    }
    let set: HashSet<u32> = steps.iter().map(|s| s.0).collect();
    if steps.is_empty()
        || set.len() != steps.len()
        || store != stored.is_some()
        || set.iter().any(|&v| {
            (v as usize) >= f.locals.len() || addressed.contains(&v) || p.is_volatile(f.locals[v as usize].ty)
        })
    {
        return None;
    }
    Some((steps, covs, chain, stored))
}

/// The local `i` of `S` an index expression reads (through conversions that keep its low 32
/// bits), with `i` an integer at least 32 bits wide stepped by one.
fn index_local(p: &Program, f: &Func, steps: &[(u32, Step)], mut i: &Expr) -> Option<u32> {
    while let EK::Cast(x) = &i.kind
        && p.is_integer(i.ty)
        && p.is_integer(x.ty)
        && p.bits(i.ty) <= p.bits(x.ty)
    {
        i = x;
    }
    let EK::Load(l) = &i.kind else { return None };
    let EK::Local(v) = l.kind else { return None };
    (steps.contains(&(v, Step::Int)) && p.bits(p.unqual(f.locals[v as usize].ty)) >= 32).then_some(v)
}

/// The `strlen` loop (see the module documentation) whose head is block `head`, if it is one.
fn strlen_loop(p: &Program, f: &Func, preds: &[usize], addressed: &HashSet<u32>, head: usize) -> Option<Found> {
    let blocks = &f.body.as_ref()?.blocks;
    let h = &blocks[head];
    let Term::Br(c, t, e) = &h.term else { return None };
    if !h.ops.is_empty() {
        return None;
    }
    let (addr, sense) = byte_test(p, c)?;
    let (body, exit) = if sense { (*t, *e) } else { (*e, *t) };
    let (steps, covs, chain, _) = walk(p, f, preds, addressed, (head, body), false)?;
    if exit == head || chain.contains(&exit) {
        return None;
    }
    let set: HashSet<u32> = steps.iter().map(|s| s.0).collect();
    // The address tested advances one byte per round.
    let mut a = addr;
    while let EK::Cast(x) = &a.kind
        && p.is_ptr(a.ty)
        && p.is_ptr(x.ty)
    {
        a = x;
    }
    let ok = match &a.kind {
        EK::Load(l) => matches!(l.kind, EK::Local(v) if steps.contains(&(v, Step::Ptr(1)))),
        EK::PtrAdd(base, i, 1) => index_local(p, f, &steps, i).is_some() && !varies(p, base, &set),
        _ => false,
    };
    ok.then(|| Found {
        kind: Kind::Strlen,
        head,
        exit,
        addr: addr.clone(),
        steps,
        covs,
        cond: c.clone(),
        sense,
    })
}

/// Does `e` compute a value without reading memory, without an effect and without a local of
/// `S` or one whose address is taken (whose value a store through a pointer could change)?
fn memory_free(p: &Program, e: &Expr, set: &HashSet<u32>, addressed: &HashSet<u32>, f: &Func) -> bool {
    // An address computed without reading memory: an object named, a member or element of
    // one, a pointer value dereferenced.
    fn place(p: &Program, e: &Expr, set: &HashSet<u32>, addressed: &HashSet<u32>, f: &Func) -> bool {
        match &e.kind {
            EK::Local(_) | EK::Global(_) | EK::Str(_) | EK::Func(_) => true,
            EK::Member(x, _) => place(p, x, set, addressed, f),
            EK::Deref(x) => memory_free(p, x, set, addressed, f),
            _ => false,
        }
    }
    match &e.kind {
        EK::Const(_) => true,
        EK::Load(x) => match x.kind {
            EK::Local(v) => {
                !set.contains(&v)
                    && !addressed.contains(&v)
                    && (v as usize) < f.locals.len()
                    && !p.is_volatile(f.locals[v as usize].ty)
            }
            _ => false,
        },
        EK::Addr(x) => place(p, x, set, addressed, f),
        EK::Cast(x) | EK::Neg(x) | EK::BitNot(x) | EK::LogNot(x) => memory_free(p, x, set, addressed, f),
        EK::Bin(_, x, y) | EK::PtrAdd(x, y, _) | EK::PtrDiff(x, y, _) | EK::LogAnd(x, y) | EK::LogOr(x, y) => {
            memory_free(p, x, set, addressed, f) && memory_free(p, y, set, addressed, f)
        }
        EK::Cond(x, y, z) => [x, y, z].iter().all(|e| memory_free(p, e, set, addressed, f)),
        _ => false,
    }
}

/// The `memset` loop whose head is block `head`, if it is one:
///
/// ```c
/// for (; i < n; i++)      /* or while (i < n) { ...; i++; } */
///     b[i] = v;
/// ```
///
/// with the head's test `i < n` (`i` an integer of `S` of 32 bits, possibly converted to the
/// other 32-bit type; `n` of 32 bits), one store `b[i] = v` first in the body (`b[i]` an
/// integer of `e` bytes, neither `_Bool` nor volatile; `v` zero where `e` is not 1), the
/// locals of `S` stepped after it, and `n`, `b` and `v` computed without reading memory and
/// without the locals of `S` or any local whose address is taken.
///
/// It is `if (i < n) { t = n - i; memset(&b[i], v, t * e); v = v + t for each v of S; }`
/// (`n - i` modulo 2³²).  Why: the stores are the loop's only writes to memory, and nothing
/// they can reach is read by the test, the address or the value, which stay as they were
/// (they read no memory, and no pointer reaches the locals they read, nor those of `S`).
/// Where `i < n` holds at the head, the round `k` (from 0) compares `i₀ + k` (stepped by one,
/// 32 bits wide, the same modulo 2³² whichever of the two 32-bit types it is compared in) with
/// `n`, and stops at the first `k` where it is not below `n` any more: `n - i₀` rounds, a
/// count from 1 to 2³² - 1, each storing `v` (as `b[i]`'s type: the byte of `v` for one
/// byte, zero bytes for zero) at `&b[i₀] + k * e` (modulo 2³² as addresses are), which is
/// what `memset` stores (C11 7.24.6.1: the byte `(unsigned char)v`).  The steps are as for
/// the `strlen` loop.  Where `i < n` does not hold, neither does anything run.
fn memset_loop(p: &Program, f: &Func, preds: &[usize], addressed: &HashSet<u32>, head: usize) -> Option<Found> {
    let blocks = &f.body.as_ref()?.blocks;
    let h = &blocks[head];
    let Term::Br(c, body, exit) = &h.term else { return None };
    if !h.ops.is_empty() {
        return None;
    }
    let EK::Bin(BinOp::Lt, x, n) = &c.kind else { return None };
    if !p.is_integer(x.ty) || p.bits(x.ty) != 32 || matches!(p.ty(x.ty), Type::Bool) {
        return None;
    }
    let (steps, covs, chain, stored) = walk(p, f, preds, addressed, (head, *body), true)?;
    if *exit == head || chain.contains(exit) {
        return None;
    }
    let (lv, value) = stored?;
    let set: HashSet<u32> = steps.iter().map(|s| s.0).collect();
    // The test compares `i` (32 bits) with `n`.
    let i = match &x.kind {
        EK::Cast(y) if p.is_integer(y.ty) && p.bits(y.ty) == 32 => &**y,
        _ => &**x,
    };
    let i = match &i.kind {
        EK::Load(l) => match l.kind {
            EK::Local(v) if steps.contains(&(v, Step::Int)) && p.bits(p.unqual(f.locals[v as usize].ty)) == 32 => v,
            _ => return None,
        },
        _ => return None,
    };
    if !memory_free(p, n, &set, addressed, f) {
        return None;
    }
    // The store `b[i] = v`.
    let EK::Deref(a) = &lv.kind else { return None };
    let EK::PtrAdd(base, idx, elem) = &a.kind else {
        return None;
    };
    let elem = *elem;
    if index_local(p, f, &steps, idx) != Some(i)
        || !memory_free(p, base, &set, addressed, f)
        || !memory_free(p, value, &set, addressed, f)
        || p.is_volatile(lv.ty)
        || !p.is_integer(lv.ty)
        || matches!(p.ty(lv.ty), Type::Bool)
        || p.size_of(lv.ty) != Some(elem)
        || (elem != 1 && !is_zero(value))
    {
        return None;
    }
    let loc = c.loc;
    let mk = |kind: EK, ty: TypeId| Expr { kind, ty, loc };
    let count = mk(
        EK::Bin(
            BinOp::Sub,
            Box::new(mk(EK::Cast(Box::new((**n).clone())), UINT)),
            Box::new(mk(EK::Cast(Box::new((**x).clone())), UINT)),
        ),
        UINT,
    );
    Some(Found {
        kind: Kind::Memset {
            elem,
            value: value.clone(),
            count,
        },
        head,
        exit: *exit,
        addr: (**a).clone(),
        steps,
        covs,
        cond: c.clone(),
        sense: true,
    })
}

/// The function of the program called `name`, declared with `ty` where the program does not
/// declare it (`None` if the program defines it, or declares it otherwise than `ok` accepts).
fn library_function(
    p: &mut Program,
    name: &str,
    ty: FuncType,
    ok: impl Fn(&Program, &FuncType) -> bool,
    loc: crate::c::lex::Loc,
    unit: u16,
) -> Option<u32> {
    if let Some(d) = p.funcs.iter().position(|f| &*f.name == name) {
        let f = &p.funcs[d];
        return (f.body.is_none() && !f.opaque && ok(p, &f.ty)).then_some(d as u32);
    }
    p.funcs.push(Func {
        name: name.into(),
        ty: Rc::new(ty),
        is_static: false,
        is_inline: false,
        nparams: 0,
        locals: Vec::new(),
        body: None,
        loc,
        unsupported: None,
        variadic_def: false,
        opaque: false,
        asm: None,
        asm_blocks: Vec::new(),
        naked: false,
        auto_filled: Vec::new(),
        nested: Vec::new(),
        end: super::lex::Loc::default(),
    });
    p.func_unit.push(unit);
    Some(p.funcs.len() as u32 - 1)
}

/// Those of `want` the program does not define (nor has in assembly): the ones loops may be
/// rewritten into calls of (see `library_function`).
pub fn rewritable<'a>(prog: &Program, want: &[&'a str]) -> Vec<&'a str> {
    (want.iter().copied())
        .filter(|&w| {
            !prog
                .funcs
                .iter()
                .any(|f| &*f.name == w && (f.body.is_some() || f.opaque))
        })
        .collect()
}

/// The program with the loops of the functions `funcs` that compute what a function of
/// `want` (among [`IDIOM_FUNCS`]) computes rewritten into calls of it (see the module
/// documentation; a declaration of the function is added where the program has none);
/// `None` if there is no such loop.  Not into a function the program defines.
///
/// With `peel`, the loop's first round is kept as the loop makes it, the head testing the
/// first byte, and the call made from the second byte on, where that byte was not zero
/// (compilers copy the head's test in front of the loop, then make the rest of it a call:
/// `s[0] == 0 ? 0 : strlen(s + 1) + 1`).  That is one round of the loop followed by the
/// loop, which is what the loop is.
pub fn loops_as_calls(prog: &Program, want: &[&str], peel: bool, funcs: &[u32]) -> Option<Program> {
    let want = rewritable(prog, want);
    let mut found: Vec<(usize, Vec<Found>)> = Vec::new();
    for &i in funcs {
        let i = i as usize;
        let f = &prog.funcs[i];
        let Some(body) = &f.body else { continue };
        if f.opaque || f.unsupported.is_some() {
            continue;
        }
        let mut preds = vec![0usize; body.blocks.len()];
        for b in &body.blocks {
            match &b.term {
                Term::Jump(t) => preds[*t] += 1,
                Term::Br(_, t, e) => {
                    preds[*t] += 1;
                    preds[*e] += 1;
                }
                Term::Switch(_, cases, d) => {
                    for c in cases {
                        preds[c.2] += 1;
                    }
                    preds[*d] += 1;
                }
                Term::Ret(_) | Term::Unreachable => {}
            }
        }
        let mut addressed = None;
        let mut loops = Vec::new();
        for (h, b) in body.blocks.iter().enumerate() {
            if !matches!(b.term, Term::Br(..)) {
                continue;
            }
            let addressed = addressed.get_or_insert_with(|| addressed_locals(f));
            if want.contains(&"strlen") {
                loops.extend(strlen_loop(prog, f, &preds, addressed, h));
            }
            if want.contains(&"memset") {
                loops.extend(memset_loop(prog, f, &preds, addressed, h));
            }
        }
        if !loops.is_empty() {
            found.push((i, loops));
        }
    }
    // (Peeling changes only `strlen` loops.)
    if found.is_empty() || (peel && !found.iter().any(|l| l.1.iter().any(|l| matches!(l.kind, Kind::Strlen)))) {
        return None;
    }
    let mut p = prog.clone();
    let (loc, unit) = (
        p.funcs[found[0].0].loc,
        p.func_unit.get(found[0].0).copied().unwrap_or(0),
    );
    let mut ids = [None, None];
    if found.iter().any(|l| l.1.iter().any(|l| matches!(l.kind, Kind::Strlen))) {
        let cs = p.ptr_to(UCHAR);
        let ty = FuncType {
            ret: UINT,
            params: vec![cs],
            variadic: false,
            proto: true,
            nonsecure: false,
        };
        let ok = |p: &Program, t: &FuncType| {
            t.params.len() == 1 && p.is_ptr(t.params[0]) && p.is_integer(t.ret) && p.bits(t.ret) == 32 && !t.variadic
        };
        ids[0] = Some(library_function(&mut p, "strlen", ty, ok, loc, unit)?);
    }
    if found
        .iter()
        .any(|l| l.1.iter().any(|l| matches!(l.kind, Kind::Memset { .. })))
    {
        let vp = p.ptr_to(super::ast::VOID);
        let ty = FuncType {
            ret: vp,
            params: vec![vp, INT, UINT],
            variadic: false,
            proto: true,
            nonsecure: false,
        };
        let ok = |p: &Program, t: &FuncType| {
            t.params.len() == 3
                && p.is_ptr(t.params[0])
                && t.params[1..].iter().all(|&x| p.is_integer(x) && p.bits(x) == 32)
                && !t.variadic
        };
        ids[1] = Some(library_function(&mut p, "memset", ty, ok, loc, unit)?);
    }
    for (fi, loops) in found {
        let tmp = p.funcs[fi].locals.len() as u32;
        p.funcs[fi].locals.push(Local {
            name: "__cverif_count".into(),
            ty: UINT,
        });
        let locals_ty: Vec<TypeId> = p.funcs[fi].locals.iter().map(|l| p.unqual(l.ty)).collect();
        let bits: Vec<u8> = locals_ty.iter().map(|&t| p.bits(t)).collect();
        // The callee, its type, and a pointer to it.
        let callee: Vec<Option<Callee>> = ids
            .iter()
            .map(|id| {
                id.map(|id| {
                    let fty = p.funcs[id as usize].ty.clone();
                    let fty_id = p.intern(Type::Func(fty.clone()));
                    (id, fty, fty_id, p.ptr_to(fty_id))
                })
            })
            .collect();
        let body = p.funcs[fi].body.as_mut().expect("a body");
        for l in loops {
            let h = &body.blocks[l.head];
            let (cov, loc) = (h.term_cov, h.term_loc);
            let mk = |kind: EK, ty: TypeId| Expr { kind, ty, loc };
            let load = |v: u32, ty: TypeId| mk(EK::Load(Box::new(mk(EK::Local(v), ty))), ty);
            let call = |which: usize, args: Vec<Expr>| -> Expr {
                let (id, fty, fty_id, fptr) = callee[which].clone().expect("declared");
                let args = args
                    .into_iter()
                    .zip(&fty.params)
                    .map(|(a, &t)| mk(EK::Cast(Box::new(a)), t))
                    .collect();
                let f = mk(EK::Addr(Box::new(mk(EK::Func(id), fty_id))), fptr);
                mk(EK::Call(Box::new(f), args), fty.ret)
            };
            // `v = v + t` in `v`'s type (see the module documentation).
            let add = |v: u32, t: Expr, cov: u32| -> Op {
                let ty = locals_ty[v as usize];
                let value = match l.steps.iter().find(|s| s.0 == v).expect("a step").1 {
                    Step::Ptr(size) => mk(
                        EK::PtrAdd(Box::new(load(v, ty)), Box::new(mk(EK::Cast(Box::new(t)), INT)), size),
                        ty,
                    ),
                    Step::Int => {
                        let wide = if bits[v as usize] > 32 {
                            super::ast::ULLONG
                        } else {
                            UINT
                        };
                        let x = mk(EK::Cast(Box::new(load(v, ty))), wide);
                        let y = mk(EK::Cast(Box::new(t)), wide);
                        let sum = mk(EK::Bin(BinOp::Add, Box::new(x), Box::new(y)), wide);
                        mk(EK::Cast(Box::new(sum)), ty)
                    }
                };
                Op {
                    kind: OpKind::Eval(mk(EK::Assign(Box::new(mk(EK::Local(v), ty)), Box::new(value)), ty)),
                    cov,
                    loc,
                }
            };
            let set = |e: Expr| Op {
                kind: OpKind::Eval(mk(EK::Assign(Box::new(mk(EK::Local(tmp), UINT)), Box::new(e)), UINT)),
                cov,
                loc,
            };
            let mut ops = Vec::new();
            let mut tested = false;
            match &l.kind {
                Kind::Strlen => {
                    // A first round made as the loop makes it (see above).
                    if peel {
                        for (&(v, _), &c) in l.steps.iter().zip(&l.covs) {
                            ops.push(add(v, mk(EK::Const(1), UINT), c));
                        }
                        tested = true;
                    }
                    let n = call(0, vec![l.addr.clone()]);
                    ops.push(set(mk(EK::Cast(Box::new(n)), UINT)));
                }
                Kind::Memset { elem, value, count } => {
                    ops.push(set(count.clone()));
                    let bytes = mk(
                        EK::Bin(
                            BinOp::Mul,
                            Box::new(load(tmp, UINT)),
                            Box::new(mk(EK::Const(*elem as u64), UINT)),
                        ),
                        UINT,
                    );
                    let c = call(
                        1,
                        vec![l.addr.clone(), mk(EK::Cast(Box::new(value.clone())), INT), bytes],
                    );
                    ops.push(Op {
                        kind: OpKind::Eval(c),
                        cov,
                        loc,
                    });
                    tested = true;
                }
            }
            for (&(v, _), &c) in l.steps.iter().zip(&l.covs) {
                ops.push(add(v, load(tmp, UINT), c));
            }
            let summary = Block {
                ops,
                term: Term::Jump(l.exit),
                term_cov: u32::MAX,
                term_loc: loc,
            };
            if tested {
                let at = body.blocks.len();
                body.blocks.push(summary);
                let (t, e) = if l.sense { (at, l.exit) } else { (l.exit, at) };
                body.blocks[l.head].term = Term::Br(l.cond.clone(), t, e);
            } else {
                body.blocks[l.head] = summary;
            }
        }
    }
    Some(p)
}
