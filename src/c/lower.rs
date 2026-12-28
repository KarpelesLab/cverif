//! Lowers the statement tree of a function into a control-flow graph.

use super::ast::*;
use super::lex::{Loc, Res, err};
use std::collections::{HashMap, HashSet};
use std::sync::Arc as Rc; // shared read-only between verification threads

pub const NO_COV: u32 = u32::MAX;

/// The target of `break` and `continue` while a controlling expression of a loop or a
/// `switch` (or the first clause of a `for`) is lowered: a jump out of a statement
/// expression there would bind to the statement (or not) depending on the compiler and its
/// version (GCC bug 44715), so it is not modelled.
const HEADER: usize = usize::MAX;

struct Switch {
    cases: Vec<(u64, u64, usize)>,
    default: Option<usize>,
    /// How many `cleanups` were in scope where the `switch` is.
    cleanups: usize,
}

/// A variable declared with the `cleanup` attribute in whose scope the statement being
/// lowered is (see `SK::Cleanup`).
#[derive(Clone)]
struct Cleanup {
    /// Which scope this is: the same statements placed twice are two.
    id: u32,
    /// The call of the attribute's function with the variable's address.
    call: Expr,
    /// The lengths of `breaks` and `conts` where the scope starts: a `break` (`continue`)
    /// leaves the scope if its target is one of those, not a later one.
    breaks: usize,
    conts: usize,
}

struct Lower<'a> {
    prog: &'a mut Program,
    fid: u32,
    blocks: Vec<Block>,
    done: Vec<bool>,
    cur: usize,
    breaks: Vec<usize>,
    conts: Vec<usize>,
    labels: HashMap<Rc<str>, usize>,
    switches: Vec<Switch>,
    /// In statement order, labels encountered and explicit jumps, with the locals
    /// whose scope each jump leaves. A forward jump can create its label's block
    /// before the declaration, so use label occurrences, not block numbers.
    targets: Vec<usize>,
    jumps: Vec<(usize, usize, Vec<u32>)>,
    /// The statement expressions with control flow not placed yet, by the local of their
    /// value (see [`StmtExpr`]), and those placed.
    pending: HashMap<u32, StmtExpr>,
    placed: HashSet<u32>,
    /// The variables with a cleanup function in whose scope the current statement is,
    /// outermost first, and how many scopes were entered so far.
    cleanups: Vec<Cleanup>,
    cleanup_count: u32,
    /// For each of `jumps`, the `cleanups` at the `goto`; for each label (its block), the
    /// scopes it stands in.
    jump_cleanups: Vec<Vec<Cleanup>>,
    label_cleanups: HashMap<usize, Vec<u32>>,
}

pub fn lower(prog: &mut Program, fid: u32, body: &Stmt) -> Res<Body> {
    let pending = std::mem::take(&mut prog.stmt_exprs);
    let mut l = Lower {
        prog,
        fid,
        blocks: Vec::new(),
        done: Vec::new(),
        cur: 0,
        breaks: Vec::new(),
        conts: Vec::new(),
        labels: HashMap::new(),
        switches: Vec::new(),
        targets: Vec::new(),
        jumps: Vec::new(),
        pending,
        placed: HashSet::new(),
        cleanups: Vec::new(),
        cleanup_count: 0,
        jump_cleanups: Vec::new(),
        label_cleanups: HashMap::new(),
    };
    l.cur = l.new_block();
    l.stmt(body)?;
    // A `goto` runs the cleanup functions of the variables whose scope it leaves, the
    // last declared first, before their lifetimes end (below).  One into the scope of
    // such a variable from outside it (past its declaration: GCC then runs the function
    // on a variable nothing initialised, clang refuses the jump) is not modelled.
    for (k, from) in std::mem::take(&mut l.jump_cleanups).into_iter().enumerate() {
        let (b, target) = (l.jumps[k].0, l.jumps[k].1);
        let loc = l.blocks[b].term_loc;
        let to = match l.label_cleanups.get(&target) {
            Some(to) => to.as_slice(),
            None if from.is_empty() => continue,
            None => {
                return err(
                    loc,
                    "a goto out of the scope of a variable with the attribute cleanup, to a label that is not defined",
                );
            }
        };
        if to.len() > from.len() || to.iter().zip(&from).any(|(t, f)| *t != f.id) {
            return err(
                loc,
                "a goto into the scope of a variable with the attribute cleanup, past its declaration, is not modelled",
            );
        }
        for c in from[to.len()..].iter().rev() {
            l.blocks[b].ops.push(c.op());
        }
    }
    for (b, _, mut dead) in std::mem::take(&mut l.jumps) {
        if !dead.is_empty() {
            dead.sort_unstable();
            dead.dedup();
            let loc = l.blocks[b].term_loc;
            let kind = OpKind::Eval(Expr {
                kind: EK::ScopeEnd(dead.into()),
                ty: VOID,
                loc,
            });
            // Like the jump itself, its lifetime bookkeeping has no coverage point.
            l.blocks[b].ops.push(Op { kind, loc, cov: NO_COV });
        }
    }
    let cur = l.cur;
    l.finish(cur, Term::Ret(None), body.loc, false);
    // A statement expression not placed is one in an operand that is not evaluated
    // (`sizeof`, `typeof`): nothing of it is in the graph.  (Checked: `hoist` places every
    // one that an expression of the graph contains.)
    if !l.pending.is_empty() {
        let roots = l.blocks.iter().flat_map(|b| {
            let ops = b.ops.iter().flat_map(|op| -> Vec<&Expr> {
                match &op.kind {
                    OpKind::Eval(e) => vec![e],
                    OpKind::Init { items, .. } => items.iter().map(|x| &x.1).collect(),
                }
            });
            let term = match &b.term {
                Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => Some(e),
                Term::Jump(_) | Term::Ret(None) | Term::Unreachable => None,
            };
            ops.chain(term)
        });
        if let Some(e) = roots.into_iter().find(|e| l.contains(e, false)) {
            return err(
                e.loc,
                "a statement expression with control flow in this place is not modelled",
            );
        }
    }
    let blocks = l.blocks;
    // Statements no execution reaches because a condition that is an integer constant decides
    // against them (`if (MICROPY_FEATURE) ...` with the feature configured out): a compiler
    // emits no code for them, so there is nothing in the binary to compare them with.
    let mut live = vec![false; blocks.len()];
    let mut stack = vec![0usize];
    while let Some(b) = stack.pop() {
        if std::mem::replace(&mut live[b], true) {
            continue;
        }
        match &blocks[b].term {
            Term::Jump(t) => stack.push(*t),
            Term::Br(c, t, e) => match const_truth(c) {
                Some(true) => stack.push(*t),
                Some(false) => stack.push(*e),
                None => stack.extend([*t, *e]),
            },
            Term::Switch(_, cases, default) => {
                stack.extend(cases.iter().map(|c| c.2));
                stack.push(*default);
            }
            Term::Ret(_) | Term::Unreachable => {}
        }
    }
    prog.cov_dead.resize(prog.ncov as usize, false);
    for (b, blk) in blocks.iter().enumerate() {
        if live[b] {
            continue;
        }
        for c in blk.ops.iter().map(|o| o.cov).chain([blk.term_cov]) {
            if c != NO_COV {
                prog.cov_dead[c as usize] = true;
            }
        }
    }
    Ok(Body { blocks })
}

impl Cleanup {
    /// The call, as an operation.  It is no statement of the source: like the bookkeeping
    /// of lifetimes, it has no coverage point.
    fn op(&self) -> Op {
        Op {
            kind: OpKind::Eval(self.call.clone()),
            loc: self.call.loc,
            cov: NO_COV,
        }
    }
}

/// The truth value of a controlling expression that is an integer constant.
pub(crate) fn const_truth(e: &Expr) -> Option<bool> {
    match &e.kind {
        EK::Const(v) => Some(*v != 0),
        // A feature level check (LEVEL >= MIN) or a comparison of two
        // sizeof results. Only direct constants of the same integer type,
        // after the usual arithmetic conversions.
        EK::Bin(op, a, b)
            if a.ty == b.ty
                && let (EK::Const(x), EK::Const(y)) = (&a.kind, &b.kind) =>
        {
            let order = match a.ty {
                INT | LONG => (*x as i32).cmp(&(*y as i32)),
                UINT | ULONG => (*x as u32).cmp(&(*y as u32)),
                LLONG => (*x as i64).cmp(&(*y as i64)),
                ULLONG => x.cmp(y),
                _ => return None,
            };
            Some(match op {
                BinOp::Eq => order.is_eq(),
                BinOp::Ne => order.is_ne(),
                BinOp::Lt => order.is_lt(),
                BinOp::Le => order.is_le(),
                _ => return None,
            })
        }
        EK::LogNot(a) => const_truth(a).map(|v| !v),
        EK::LogAnd(a, b) => match (const_truth(a), const_truth(b)) {
            (Some(false), _) => Some(false),
            (Some(true), v) => v,
            _ => None,
        },
        EK::LogOr(a, b) => match (const_truth(a), const_truth(b)) {
            (Some(true), _) => Some(true),
            (Some(false), v) => v,
            _ => None,
        },
        _ => None,
    }
}

/// Statement expressions with control flow (see [`StmtExpr`]).
///
/// An expression that contains one is evaluated in two parts: first, in the blocks before the
/// operation that evaluates it, the statements of each statement expression it contains (with
/// the operands that must come before them, below); then the rest of the expression, in which
/// each statement expression is the local that holds its value.  This is one of the orders of
/// evaluation the C standard allows, so a binary that behaves as the graph does behaves as
/// the source may (a binary that chose another order where the difference shows is reported
/// as different, never proved):
///
/// - The operands of an operator other than `&&`, `||`, `?:` and `,`, and the arguments of a
///   call, are evaluated in no particular order (C11 6.5p3, 6.5.2.2p10; the evaluations that
///   are function calls, as the statements of a statement expression are evaluated like the
///   body of a function, are indeterminately sequenced, 6.5.2.2p10): evaluating the
///   statement expressions inside them first, then the rest, is one such order.  A call is made
///   after its arguments are evaluated either way.
/// - The left operand of `,`, `&&`, `||` and the condition of `?:` are evaluated before
///   the other operands (6.5.13-6.5.17): when the other operands contain a statement
///   expression, the operator itself becomes control flow (`a && b`: `if (a) r = !!b; else r
///   = 0;`), each operand evaluated in its turn and only if it is evaluated in C, and the
///   value is a new local `r` (none for `void`).
/// - An initializer list's items are indeterminately sequenced (6.7.9p23); statement
///   expressions in them run before the object is initialized, which the parser accepts only
///   when they do not name the object.
///
/// The statements of each statement expression are placed once: an expression that the
/// parser copied would evaluate them twice, so a second occurrence is refused.
impl Lower<'_> {
    /// Whether `e` contains a statement expression not placed yet (or, with `placed`, one
    /// placed already).
    fn contains(&self, e: &Expr, placed: bool) -> bool {
        if self.pending.is_empty() && (!placed || self.placed.is_empty()) {
            return false;
        }
        match &e.kind {
            EK::Local(t) => self.pending.contains_key(t) || (placed && self.placed.contains(t)),
            _ => e.children().into_iter().any(|c| self.contains(c, placed)),
        }
    }

    /// A new hidden local of type `ty`, for the value of an operator made control flow.
    fn temp(&mut self, ty: TypeId) -> u32 {
        let locals = &mut self.prog.funcs[self.fid as usize].locals;
        locals.push(Local {
            name: "<stmt-expr>".into(),
            ty,
        });
        locals.len() as u32 - 1
    }

    /// Place the statements of statement expression `t` in the current block.
    fn place(&mut self, t: u32, loc: Loc) -> Res<()> {
        let Some(se) = self.pending.remove(&t) else {
            return err(loc, "a statement expression evaluated twice is not modelled");
        };
        // (Inside, the local is an ordinary one: the last statement assigns the value to it.)
        for s in &se.stmts {
            self.stmt(s)?;
        }
        self.placed.insert(t);
        Ok(())
    }

    /// `hoist` for a controlling expression of a loop or a `switch`, where a `break` or
    /// `continue` out of a statement expression is not modelled (see `HEADER`).
    fn header(&mut self, e: &Expr) -> Res<Expr> {
        if !self.contains(e, true) {
            return Ok(e.clone());
        }
        self.breaks.push(HEADER);
        self.conts.push(HEADER);
        let r = self.hoist(e);
        self.breaks.pop();
        self.conts.pop();
        r
    }

    /// Place the statements of the statement expressions `e` contains before what follows in
    /// the current block (in blocks of their own where they contain control flow, or `e` an
    /// operator that is), and return the rest of `e`, which evaluates what remains.
    fn hoist(&mut self, e: &Expr) -> Res<Expr> {
        if !self.contains(e, true) {
            return Ok(e.clone());
        }
        let (ty, loc) = (e.ty, e.loc);
        let mk = |kind| Expr { kind, ty, loc };
        let local = |t: u32, ty: TypeId| Expr {
            kind: EK::Local(t),
            ty,
            loc,
        };
        let load = |t: u32, ty: TypeId| Expr {
            kind: EK::Load(Box::new(local(t, ty))),
            ty,
            loc,
        };
        // (An operation of its own: the value is what remains of an operand, which `hoist`
        // must not see again.)
        let assign = |t: u32, v: Expr| {
            OpKind::Eval(Expr {
                ty: v.ty,
                loc: v.loc,
                kind: EK::Assign(Box::new(local(t, v.ty)), Box::new(v)),
            })
        };
        match &e.kind {
            // A statement expression of type `void`.
            EK::Cast(x) if ty == VOID => {
                if let EK::Load(l) = &x.kind
                    && let EK::Local(t) = l.kind
                    && (self.pending.get(&t).is_some_and(|s| s.void) || self.placed.contains(&t))
                {
                    self.place(t, loc)?;
                    return Ok(mk(EK::Const(0)));
                }
                let x = self.hoist(x)?;
                Ok(mk(EK::Cast(Box::new(x))))
            }
            EK::Local(t) => {
                self.place(*t, loc)?;
                Ok(e.clone())
            }
            EK::Comma(a, b) => {
                let a = self.hoist(a)?;
                self.op(OpKind::Eval(a), loc);
                self.hoist(b)
            }
            EK::LogAnd(a, b) | EK::LogOr(a, b) => {
                let a = self.hoist(a)?;
                if !self.contains(b, true) {
                    return Ok(mk(match e.kind {
                        EK::LogAnd(..) => EK::LogAnd(Box::new(a), b.clone()),
                        _ => EK::LogOr(Box::new(a), b.clone()),
                    }));
                }
                // `a && b`: if (a) r = !!b; else r = 0;  `a || b`: if (a) r = 1; else r = !!b;
                let and = matches!(e.kind, EK::LogAnd(..));
                let r = self.temp(INT);
                let (bt, bf, end) = (self.new_block(), self.new_block(), self.new_block());
                let cur = self.cur;
                self.finish(cur, Term::Br(a, bt, bf), loc, false);
                let (eval, known, v) = if and { (bt, bf, 0) } else { (bf, bt, 1) };
                self.cur = eval;
                let b = self.hoist(b)?;
                let not = |x: Expr| Expr {
                    kind: EK::LogNot(Box::new(x)),
                    ty: INT,
                    loc,
                };
                self.op(assign(r, not(not(b))), loc);
                self.goto(end, known, loc);
                self.op(
                    assign(
                        r,
                        Expr {
                            kind: EK::Const(v),
                            ty: INT,
                            loc,
                        },
                    ),
                    loc,
                );
                self.goto(end, end, loc);
                Ok(load(r, INT))
            }
            EK::Cond(c, x, y) => {
                let c = self.hoist(c)?;
                if !self.contains(x, true) && !self.contains(y, true) {
                    return Ok(mk(EK::Cond(Box::new(c), x.clone(), y.clone())));
                }
                // if (c) r = x; else r = y;
                let r = (ty != VOID).then(|| self.temp(ty));
                let (bt, bf, end) = (self.new_block(), self.new_block(), self.new_block());
                let cur = self.cur;
                self.finish(cur, Term::Br(c, bt, bf), loc, false);
                self.cur = bt;
                for (arm, next) in [(x, bf), (y, end)] {
                    let v = self.hoist(arm)?;
                    match r {
                        Some(r) => {
                            let v = if v.ty == ty {
                                v
                            } else {
                                Expr {
                                    kind: EK::Cast(Box::new(v)),
                                    ty,
                                    loc,
                                }
                            };
                            self.op(assign(r, v), loc)
                        }
                        None => self.op(OpKind::Eval(v), loc),
                    }
                    self.goto(end, next, loc);
                }
                Ok(match r {
                    Some(r) => load(r, ty),
                    None => mk(EK::Const(0)),
                })
            }
            _ => self.hoist_operands(e),
        }
    }

    /// Whether evaluating `e` does more than compute a value: a call, a store, a volatile
    /// access.
    fn effects(&self, e: &Expr) -> bool {
        match &e.kind {
            EK::Call(..)
            | EK::Assign(..)
            | EK::AssignOp(..)
            | EK::VaStart(_)
            | EK::VaArg(_)
            | EK::Asm(_)
            | EK::AsmBlock(_)
            | EK::Alloca(..)
            | EK::Compound { .. } => true,
            EK::Load(x) if self.prog.is_volatile(x.ty) => true,
            _ => e.children().into_iter().any(|c| self.effects(c)),
        }
    }

    fn snapshot(&mut self, v: Expr) -> Expr {
        let (ty, loc) = (v.ty, v.loc);
        let t = self.temp(ty);
        let local = Expr {
            kind: EK::Local(t),
            ty,
            loc,
        };
        let set = Expr {
            kind: EK::Assign(Box::new(local.clone()), Box::new(v)),
            ty,
            loc,
        };
        self.op(OpKind::Eval(set), loc);
        Expr {
            kind: EK::Load(Box::new(local)),
            ty,
            loc,
        }
    }

    /// The operands `ops` of an operator or a call (values, not lvalues), evaluated in no
    /// particular order, with what remains of each after `hoist`.  An operand that does more
    /// than compute a value and comes before one that contains a statement expression is
    /// evaluated first, into a new local, the way GCC and clang order such operands (left to
    /// right): `h(x) + ({...})` calls `h` before the statements run.  Any order is the
    /// source's (see above); this one is the compilers' where they keep to it.
    fn hoist_values(&mut self, ops: &[&Expr]) -> Res<Vec<Expr>> {
        let mut out = Vec::with_capacity(ops.len());
        for (i, x) in ops.iter().enumerate() {
            let v = self.hoist(x)?;
            let later = ops[i + 1..].iter().any(|y| self.contains(y, false));
            if later && self.effects(&v) && v.ty != VOID {
                out.push(self.snapshot(v));
            } else {
                out.push(v);
            }
        }
        Ok(out)
    }

    /// `hoist` for an expression whose operands are evaluated in no particular order: each
    /// operand's statement expressions, in turn, then the rest.
    fn hoist_operands(&mut self, e: &Expr) -> Res<Expr> {
        match &e.kind {
            EK::Bin(op, a, b) => {
                let [a, b]: [Expr; 2] = self.hoist_values(&[a, b])?.try_into().expect("two operands");
                return Ok(Expr {
                    kind: EK::Bin(*op, Box::new(a), Box::new(b)),
                    ty: e.ty,
                    loc: e.loc,
                });
            }
            EK::Call(f, args) => {
                let ops: Vec<&Expr> = std::iter::once(&**f).chain(args.iter()).collect();
                let mut v = self.hoist_values(&ops)?.into_iter();
                let f = v.next().expect("the function");
                return Ok(Expr {
                    kind: EK::Call(Box::new(f), v.collect()),
                    ty: e.ty,
                    loc: e.loc,
                });
            }
            _ => {}
        }
        let mut h = |x: &Expr| self.hoist(x).map(Box::new);
        let kind = match &e.kind {
            EK::Const(_)
            | EK::FConst(_)
            | EK::EntryReg(_)
            | EK::LabelAddr(_)
            | EK::Str(_)
            | EK::Local(_)
            | EK::Global(_)
            | EK::Func(_)
            | EK::Prev
            | EK::VlaLive(_)
            | EK::ScopeEnd(_)
            | EK::RoundEnd(_) => e.kind.clone(),
            EK::Deref(a) => EK::Deref(h(a)?),
            EK::Member(a, o) => EK::Member(h(a)?, *o),
            EK::BitField(a, o, b, w) => EK::BitField(h(a)?, *o, *b, *w),
            EK::Bits(a, b, w) => EK::Bits(h(a)?, *b, *w),
            EK::Addr(a) => EK::Addr(h(a)?),
            EK::Load(a) => EK::Load(h(a)?),
            EK::Cast(a) => EK::Cast(h(a)?),
            EK::Neg(a) => EK::Neg(h(a)?),
            EK::BitNot(a) => EK::BitNot(h(a)?),
            EK::LogNot(a) => EK::LogNot(h(a)?),
            EK::VaStart(a) => EK::VaStart(h(a)?),
            EK::VaArg(a) => EK::VaArg(h(a)?),
            EK::Alloca(a, n, v) => EK::Alloca(h(a)?, *n, *v),
            EK::Bin(op, a, b) => EK::Bin(*op, h(a)?, h(b)?),
            EK::PtrAdd(a, b, n) => EK::PtrAdd(h(a)?, h(b)?, *n),
            EK::PtrDiff(a, b, n) => EK::PtrDiff(h(a)?, h(b)?, *n),
            EK::Assign(a, b) => EK::Assign(h(a)?, h(b)?),
            EK::AssignOp(a, b, post) => EK::AssignOp(h(a)?, h(b)?, *post),
            EK::Call(f, args) => {
                let f = h(f)?;
                let mut out = Vec::with_capacity(args.len());
                for a in args {
                    out.push(*h(a)?);
                }
                EK::Call(f, out)
            }
            EK::Compound { var, zero, items } => {
                let mut out = Vec::with_capacity(items.len());
                for (index, (off, x)) in items.iter().enumerate() {
                    let mut v = self.hoist(x)?;
                    // In a Rust tuple or record, evaluate this field before
                    // advancing into a later field's early return or loop.
                    // Even a pure read can change across that boundary.
                    if self.prog.rust.contains_key(&self.fid)
                        && items[index + 1..].iter().any(|(_, y)| self.contains(y, false))
                    {
                        v = self.snapshot(v);
                    }
                    out.push((*off, v));
                }
                EK::Compound {
                    var: *var,
                    zero: *zero,
                    items: out,
                }
            }
            EK::Asm(a) => {
                let mut a2 = (**a).clone();
                for o in a2.outputs.iter_mut().chain(a2.inputs.iter_mut()) {
                    o.expr = *h(&o.expr)?;
                }
                EK::Asm(Rc::new(a2))
            }
            EK::AsmBlock(a) => {
                let mut a2 = (**a).clone();
                if let Some(x) = &a2.input {
                    a2.input = Some(*h(x)?);
                }
                EK::AsmBlock(Box::new(a2))
            }
            // (Handled by `hoist`.)
            EK::LogAnd(..) | EK::LogOr(..) | EK::Cond(..) | EK::Comma(..) => {
                return err(e.loc, "statement expression: unexpected operator");
            }
        };
        Ok(Expr {
            kind,
            ty: e.ty,
            loc: e.loc,
        })
    }

    fn new_block(&mut self) -> usize {
        self.blocks.push(Block {
            ops: Vec::new(),
            term: Term::Unreachable,
            term_cov: NO_COV,
            term_loc: Loc::default(),
        });
        self.done.push(false);
        self.blocks.len() - 1
    }

    fn cov(&mut self, loc: Loc) -> u32 {
        let id = self.prog.ncov;
        self.prog.ncov += 1;
        self.prog.cov_info.push((self.fid, loc));
        id
    }

    fn finish(&mut self, b: usize, term: Term, loc: Loc, counted: bool) {
        if self.done[b] {
            return;
        }
        self.done[b] = true;
        let cov = if counted { self.cov(loc) } else { NO_COV };
        let blk = &mut self.blocks[b];
        blk.term = term;
        blk.term_cov = cov;
        blk.term_loc = loc;
    }

    /// Terminate the current block and continue in `next`.
    fn goto(&mut self, target: usize, next: usize, loc: Loc) {
        let cur = self.cur;
        self.finish(cur, Term::Jump(target), loc, false);
        self.cur = next;
    }

    fn label(&mut self, name: &Rc<str>) -> usize {
        if let Some(&b) = self.labels.get(name) {
            return b;
        }
        let b = self.new_block();
        self.labels.insert(name.clone(), b);
        b
    }

    fn op(&mut self, kind: OpKind, loc: Loc) {
        let cov = self.cov(loc);
        self.blocks[self.cur].ops.push(Op { kind, cov, loc });
    }

    fn stmt(&mut self, s: &Stmt) -> Res<()> {
        let loc = s.loc;
        match &s.kind {
            SK::Empty => {}
            SK::Expr(e) => {
                let e = self.hoist(e)?;
                self.op(OpKind::Eval(e), loc)
            }
            SK::Init { var, zero, items } => {
                let mut placed = Vec::with_capacity(items.len());
                for (off, e) in items {
                    placed.push((*off, self.hoist(e)?));
                }
                self.op(
                    OpKind::Init {
                        var: *var,
                        zero: *zero,
                        items: placed,
                    },
                    loc,
                )
            }
            SK::Block(v) => {
                let (labels, jumps) = (self.targets.len(), self.jumps.len());
                for s in v {
                    self.stmt(s)?;
                }
                // An explicit goto out of the scope bypasses the fallthrough marker
                // the parser put at its end. Only jumps to labels outside this scope
                // end its objects' lifetimes (C11 6.2.4p6).
                if let Some(Stmt { kind: SK::Expr(e), .. }) = v.last()
                    && let EK::ScopeEnd(dead) | EK::RoundEnd(dead) = &e.kind
                {
                    for (_, target, ended) in &mut self.jumps[jumps..] {
                        if !self.targets[labels..].contains(target) {
                            ended.extend_from_slice(dead);
                        }
                    }
                }
            }
            SK::If(c, t, e) => {
                let c = self.hoist(c)?;
                let (bt, be, end) = (self.new_block(), self.new_block(), self.new_block());
                let cur = self.cur;
                self.finish(cur, Term::Br(c, bt, be), loc, true);
                self.cur = bt;
                self.stmt(t)?;
                self.goto(end, be, loc);
                if let Some(e) = e {
                    self.stmt(e)?;
                }
                self.goto(end, end, loc);
            }
            SK::While(c, body) => {
                let (head, bb, end) = (self.new_block(), self.new_block(), self.new_block());
                self.goto(head, head, loc);
                let c = self.header(c)?;
                let cur = self.cur;
                self.finish(cur, Term::Br(c, bb, end), loc, true);
                self.cur = bb;
                self.breaks.push(end);
                self.conts.push(head);
                self.stmt(body)?;
                self.breaks.pop();
                self.conts.pop();
                self.goto(head, end, loc);
            }
            SK::DoWhile(body, c) => {
                let (bb, cond, end) = (self.new_block(), self.new_block(), self.new_block());
                self.goto(bb, bb, loc);
                self.breaks.push(end);
                self.conts.push(cond);
                self.stmt(body)?;
                self.breaks.pop();
                self.conts.pop();
                self.goto(cond, cond, loc);
                let c2 = self.header(c)?;
                let cur = self.cur;
                self.finish(cur, Term::Br(c2, bb, end), c.loc, true);
                self.cur = end;
            }
            SK::For(init, c, step, body) => {
                if let Some(i) = init {
                    self.breaks.push(HEADER);
                    self.conts.push(HEADER);
                    let r = self.stmt(i);
                    self.breaks.pop();
                    self.conts.pop();
                    r?;
                }
                let (head, bb, st, end) = (self.new_block(), self.new_block(), self.new_block(), self.new_block());
                self.goto(head, head, loc);
                match c {
                    Some(c) => {
                        let c = self.header(c)?;
                        let cur = self.cur;
                        self.finish(cur, Term::Br(c, bb, end), loc, true)
                    }
                    None => self.finish(head, Term::Jump(bb), loc, false),
                }
                self.cur = bb;
                self.breaks.push(end);
                self.conts.push(st);
                self.stmt(body)?;
                self.breaks.pop();
                self.conts.pop();
                self.goto(st, st, loc);
                if let Some(e) = step {
                    let e2 = self.header(e)?;
                    self.op(OpKind::Eval(e2), e.loc);
                }
                self.goto(head, end, loc);
            }
            SK::Switch(e, body) => {
                let e = &self.header(e)?;
                let head = self.cur;
                let end = self.new_block();
                self.cur = self.new_block();
                self.switches.push(Switch {
                    cases: Vec::new(),
                    default: None,
                    cleanups: self.cleanups.len(),
                });
                self.breaks.push(end);
                self.stmt(body)?;
                self.breaks.pop();
                let sw = self.switches.pop().unwrap();
                self.goto(end, end, loc);
                self.finish(
                    head,
                    Term::Switch(e.clone(), sw.cases, sw.default.unwrap_or(end)),
                    loc,
                    true,
                );
            }
            SK::Case(..) | SK::Default => {
                let b = self.new_block();
                self.goto(b, b, loc);
                let Some(sw) = self.switches.last_mut() else {
                    return err(loc, "case label outside switch");
                };
                // (The `switch` would jump past the declaration, into the variable's scope.)
                if sw.cleanups != self.cleanups.len() {
                    return err(
                        loc,
                        "a case label in the scope of a variable with the attribute cleanup declared inside the switch is not modelled",
                    );
                }
                match &s.kind {
                    SK::Case(lo, hi) => sw.cases.push((*lo, *hi, b)),
                    _ => sw.default = Some(b),
                }
            }
            SK::Break => {
                let Some(&t) = self.breaks.last() else {
                    return err(loc, "break outside loop or switch");
                };
                if t == HEADER {
                    return err(
                        loc,
                        "a break out of a statement expression in the controlling expression of a loop or switch is not modelled",
                    );
                }
                self.leave_cleanups(|c, l| c.breaks == l.breaks.len());
                let n = self.new_block();
                self.goto(t, n, loc);
            }
            SK::Continue => {
                let Some(&t) = self.conts.last() else {
                    return err(loc, "continue outside loop");
                };
                if t == HEADER {
                    return err(
                        loc,
                        "a continue out of a statement expression in the controlling expression of a loop or switch is not modelled",
                    );
                }
                self.leave_cleanups(|c, l| c.conts == l.conts.len());
                let n = self.new_block();
                self.goto(t, n, loc);
            }
            SK::Return(e) => {
                let e = match e {
                    Some(e) => Some(self.hoist(e)?),
                    None => None,
                };
                // The value is computed first, then the cleanup functions run: what they do
                // to the variables does not change it.  So do GCC and clang for a scalar.
                // For a structure or a union GCC copies the value first too, where clang
                // may make the variable returned the function's result itself, which the
                // cleanup functions then change: one meaning for each compiler.
                let e = match e {
                    Some(e) if !self.cleanups.is_empty() && matches!(self.prog.ty(e.ty), Type::Record(_)) => {
                        return err(
                            e.loc,
                            "a return of a structure or a union in the scope of a variable with the attribute cleanup is not modelled (GCC copies the value before the cleanup function runs, clang may not)",
                        );
                    }
                    Some(e) if !self.cleanups.is_empty() && e.ty != VOID => {
                        let (ty, loc) = (e.ty, e.loc);
                        let local = Expr {
                            kind: EK::Local(self.temp(ty)),
                            ty,
                            loc,
                        };
                        let set = Expr {
                            kind: EK::Assign(Box::new(local.clone()), Box::new(e)),
                            ty,
                            loc,
                        };
                        self.blocks[self.cur].ops.push(Op {
                            kind: OpKind::Eval(set),
                            loc,
                            cov: NO_COV,
                        });
                        Some(Expr {
                            kind: EK::Load(Box::new(local)),
                            ty,
                            loc,
                        })
                    }
                    e => e,
                };
                self.leave_cleanups(|_, _| true);
                let cur = self.cur;
                self.finish(cur, Term::Ret(e), loc, true);
                self.cur = self.new_block();
            }
            SK::Goto(name) => {
                let t = self.label(name);
                self.jumps.push((self.cur, t, Vec::new()));
                self.jump_cleanups.push(self.cleanups.clone());
                let n = self.new_block();
                self.goto(t, n, loc);
            }
            SK::Label(name) => {
                let b = self.label(name);
                self.targets.push(b);
                self.label_cleanups
                    .insert(b, self.cleanups.iter().map(|c| c.id).collect());
                self.goto(b, b, loc);
            }
            SK::Cleanup { call, body } => {
                let c = Cleanup {
                    id: self.cleanup_count,
                    call: call.clone(),
                    breaks: self.breaks.len(),
                    conts: self.conts.len(),
                };
                self.cleanup_count += 1;
                self.cleanups.push(c);
                for s in body {
                    self.stmt(s)?;
                }
                // Control falls out of the scope.
                let c = self.cleanups.pop().expect("pushed above");
                self.blocks[self.cur].ops.push(c.op());
            }
        }
        Ok(())
    }

    /// Before a jump out of the current statement: the calls of the cleanup functions of
    /// the variables whose scope it leaves (the innermost ones, as far as `leaves` says),
    /// the last declared first.
    fn leave_cleanups(&mut self, leaves: impl Fn(&Cleanup, &Self) -> bool) {
        let ops: Vec<Op> = (self.cleanups.iter().rev())
            .take_while(|c| leaves(c, self))
            .map(Cleanup::op)
            .collect();
        self.blocks[self.cur].ops.extend(ops);
    }
}
