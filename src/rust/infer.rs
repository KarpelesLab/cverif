//! An unsuffixed number bound by `let` can get its type from a later
//! return, assignment, function parameter or arithmetic operand. Record
//! those constraints on the local and finish its initializer before
//! lowering the function. Conflicting constraints always fail closed.

use super::expr::{INFER, INFER_FLOAT, integer};
use super::*;

pub(super) fn untyped(ty: TypeId) -> bool {
    matches!(ty, INFER | INFER_FLOAT)
}

pub(super) fn tagged(ty: TypeId) -> bool {
    matches!(ty, expr::INFER_OPTION | expr::INFER_POLL | expr::INFER_RESULT)
}

/// Locals whose initializer can take its concrete type from a later use.
pub(super) fn deferred_local(ty: TypeId) -> bool {
    matches!(
        ty,
        expr::INFER_ARRAY | expr::INFER_DEFAULT | expr::INFER_NON_NULL | expr::INFER_NON_NULL_PTR
    )
}

pub(super) fn reads_local(e: &Expr) -> bool {
    matches!(e.kind, EK::Local(_)) || e.children().into_iter().any(reads_local)
}

fn fallback(ty: TypeId) -> TypeId {
    match ty {
        INFER => INT,
        INFER_FLOAT => DOUBLE,
        ty => ty,
    }
}

// An unsuffixed array already has a length. Keep it separately until
// another use determines its stride, or numeric fallback applies.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Array {
    pub len: u32,
    pub default: TypeId,
}

impl Parser<'_, '_> {
    pub(super) fn inferred_array(&self, x: &Expr) -> Option<Array> {
        if x.ty != expr::INFER_ARRAY {
            return None;
        }
        match &x.kind {
            EK::Compound { items, .. } => Some(Array {
                len: items.iter().map(|(n, _)| *n).sum(),
                default: fallback(items.first()?.1.ty),
            }),
            EK::Load(place) => {
                let EK::Local(id) = place.kind else { return None };
                self.inferred_arrays.get(&id).copied()
            }
            EK::Comma(_, value) => self.inferred_array(value),
            EK::Cond(_, a, b) => {
                let shape = self.inferred_array(a)?;
                (shape == self.inferred_array(b)?).then_some(shape)
            }
            _ => None,
        }
    }

    fn local_type_or_default(&mut self, id: u32, value: &Expr) -> Result<TypeId> {
        let ty = self.locals[id as usize].ty;
        if ty == expr::INFER_ARRAY
            && let Some(array) = self.inferred_arrays.get(&id)
        {
            // A local copied before its source was constrained shares
            // that final element type, even when only its length is read.
            if let Some(ty) = self.hint(value).filter(|&ty| memory::fixed(self.prog, ty).is_some()) {
                return Ok(ty);
            }
            return memory::array_type(self.prog, array.default, array.len);
        }
        Ok(fallback(ty))
    }

    pub(super) fn constrain(&mut self, place: &mut Expr, ty: TypeId) -> Result<()> {
        let EK::Local(id) = place.kind else {
            return Err("expected an untyped local".into());
        };
        let current = &mut self.locals[id as usize].ty;
        if !((*current == INFER && (integer(ty) || self.names.types.is_wide(ty)))
            || (*current == INFER_FLOAT && matches!(ty, FLOAT | DOUBLE))
            || (*current == expr::INFER_NON_NULL
                && (self.prog.rust_non_null.contains_key(&ty) || non_null::slice_pointer(self.prog, ty).is_some()))
            || (*current == expr::INFER_NON_NULL_PTR && tagged::raw_pointer(self.prog, ty))
            || (*current == expr::INFER_DEFAULT && self.prog.types.get(ty as usize).is_some())
            || (*current == expr::INFER_ARRAY && memory::fixed(self.prog, ty).is_some())
            || (*current == expr::INFER_OPTION && option::payload(self.prog, ty).is_some())
            || (*current == expr::INFER_POLL && self.prog.rust_polls.contains_key(&ty))
            || (*current == expr::INFER_RESULT && self.prog.rust_results.contains_key(&ty))
            || *current == ty)
        {
            return Err("conflicting types for a Rust local".into());
        }
        *current = ty;
        place.ty = ty;
        Ok(())
    }

    // Read only operands constrained to the result's type. Conditions
    // and shift counts, for example, have independent types.
    fn hint(&self, e: &Expr) -> Option<TypeId> {
        match &e.kind {
            EK::Load(place) => self.hint(place),
            EK::Local(id) => {
                let ty = self.locals[*id as usize].ty;
                (!untyped(ty) && ty != expr::INFER_ARRAY).then_some(ty)
            }
            EK::Neg(x) | EK::BitNot(x) | EK::Comma(_, x) | EK::Bin(BinOp::Shl | BinOp::Shr, x, _) => self.hint(x),
            EK::Bin(_, x, y) | EK::Cond(_, x, y) => self.hint(x).or_else(|| self.hint(y)),
            _ => None,
        }
    }

    /// Finish comparison operands that shared an unresolved local type.
    /// Walk only forms built by the Rust parser.
    fn comparisons(&mut self, e: &mut Expr) -> Result<()> {
        if self.generics.is_some()
            && let Some(value) = self.table_read(e)
        {
            *e = value;
        }
        if e.ty == expr::INFER_ARRAY
            && let EK::Assign(lv, rhs) = &e.kind
            && let EK::PtrAdd(array, index, 0) = &lv.kind
        {
            let EK::Load(place) = &array.kind else {
                return Err("expected a local array".into());
            };
            let EK::Local(id) = place.kind else {
                return Err("expected a local array".into());
            };
            let array = self.resolve((**array).clone(), self.locals[id as usize].ty)?;
            let target = self.index(array, (**index).clone())?;
            let EK::Load(place) = target.kind else { unreachable!() };
            let rhs = self.resolve((**rhs).clone(), target.ty)?;
            // The right operand is evaluated before the index expression.
            *e = self.ordered(rhs, *place, |value, place| {
                expr::expr(place.loc, place.ty, EK::Assign(Box::new(place), Box::new(value)))
            });
        }
        // Block expressions hold their local initializers as assignments.
        // Their tail or a later assignment may have fixed the local type.
        if (untyped(e.ty) || tagged(e.ty) || deferred_local(e.ty))
            && let EK::Assign(lv, rhs) | EK::AssignOp(lv, rhs, _) = &mut e.kind
            && let EK::Local(id) = lv.kind
        {
            let ty = self.local_type_or_default(id, rhs)?;
            self.constrain(lv, ty)?;
            **rhs = self.resolve((**rhs).clone(), ty)?;
            e.ty = ty;
        }
        if self.prog.types.get(e.ty as usize).is_none() {
            return Err("unresolved Rust expression type".into());
        }
        if let EK::Bin(BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le, a, b) = &mut e.kind
            && untyped(a.ty)
        {
            let ty = self.hint(a).or_else(|| self.hint(b)).unwrap_or_else(|| fallback(a.ty));
            if self.names.types.is_wide(ty) {
                return Err("deferred comparison of Rust 128-bit integers needs an explicit type".into());
            }
            **a = self.resolve((**a).clone(), ty)?;
            **b = self.resolve((**b).clone(), ty)?;
        }
        match &mut e.kind {
            EK::Addr(x)
            | EK::Load(x)
            | EK::Deref(x)
            | EK::Member(x, _)
            | EK::Cast(x)
            | EK::Neg(x)
            | EK::BitNot(x)
            | EK::LogNot(x) => self.comparisons(x)?,
            EK::Bin(_, x, y)
            | EK::PtrAdd(x, y, _)
            | EK::PtrDiff(x, y, _)
            | EK::LogAnd(x, y)
            | EK::LogOr(x, y)
            | EK::Assign(x, y)
            | EK::AssignOp(x, y, _) => {
                self.comparisons(x)?;
                self.comparisons(y)?;
            }
            EK::Comma(x, y) => {
                self.comparisons(y)?;
                self.comparisons(x)?;
            }
            EK::Cond(c, x, y) => {
                self.comparisons(c)?;
                self.comparisons(x)?;
                self.comparisons(y)?;
            }
            EK::Compound { items, .. } => {
                for (_, x) in items {
                    self.comparisons(x)?;
                }
            }
            EK::Asm(a) => {
                let asm = Arc::make_mut(a);
                for operand in asm.outputs.iter_mut().chain(&mut asm.inputs) {
                    self.comparisons(&mut operand.expr)?;
                }
            }
            EK::Call(_, args) => {
                for x in args {
                    self.comparisons(x)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Resolve assignments before initializers, so a constraint on a
    /// later binding propagates back to the locals it reads.
    pub(super) fn finish_numbers(&mut self, stmt: &mut Stmt) -> Result<()> {
        match &mut stmt.kind {
            SK::Block(stmts) => {
                for stmt in stmts.iter_mut().rev() {
                    self.finish_numbers(stmt)?;
                }
            }
            SK::If(test, yes, no) => {
                if let Some(no) = no {
                    self.finish_numbers(no)?;
                }
                self.finish_numbers(yes)?;
                self.comparisons(test)?;
            }
            SK::While(test, body) => {
                self.finish_numbers(body)?;
                self.comparisons(test)?;
            }
            SK::For(None, Some(test), Some(step), body) => {
                self.finish_numbers(body)?;
                self.comparisons(test)?;
                if untyped(step.ty) {
                    let EK::AssignOp(lv, next, _) = &step.kind else {
                        return Err("unexpected range step".into());
                    };
                    let EK::Local(id) = lv.kind else {
                        return Err("expected range induction variable".into());
                    };
                    let inclusive = matches!(next.kind, EK::Cond(..));
                    *step = stmt::range_step(id, self.locals[id as usize].ty, step.loc, inclusive);
                }
            }
            SK::Init { var, items, .. }
                if items
                    .first()
                    .is_some_and(|(_, x)| untyped(x.ty) || tagged(x.ty) || deferred_local(x.ty)) =>
            {
                let ty = self.local_type_or_default(*var, &items[0].1)?;
                self.locals[*var as usize].ty = ty;
                let value = &mut items[0].1;
                *value = self.resolve(value.clone(), ty)?;
            }
            SK::Expr(x) if x.ty == expr::NEVER => *x = self.resolve(x.clone(), VOID)?,
            SK::Expr(x) if untyped(x.ty) => match &mut x.kind {
                EK::Assign(lv, rhs) | EK::AssignOp(lv, rhs, _) => {
                    let EK::Local(id) = lv.kind else {
                        return Err("expected a local assignment".into());
                    };
                    let ty = fallback(self.locals[id as usize].ty);
                    self.constrain(lv, ty)?;
                    **rhs = self.resolve((**rhs).clone(), ty)?;
                    x.ty = ty;
                }
                _ => *x = self.resolve(x.clone(), fallback(x.ty))?,
            },
            _ => {}
        }
        match &mut stmt.kind {
            SK::Init { items, .. } => {
                for (_, value) in items {
                    self.comparisons(value)?;
                }
            }
            SK::Expr(value) | SK::Return(Some(value)) => self.comparisons(value)?,
            _ => {}
        }
        Ok(())
    }
}
