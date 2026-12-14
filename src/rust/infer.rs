//! An unsuffixed number bound by `let` can get its type from a later
//! return, assignment, function parameter or arithmetic operand. Record
//! those constraints on the local and finish its initializer before
//! lowering the function. Conflicting constraints always fail closed.

use super::expr::{INFER, INFER_FLOAT, integer};
use super::*;

pub(super) fn untyped(ty: TypeId) -> bool {
    matches!(ty, INFER | INFER_FLOAT)
}

fn fallback(ty: TypeId) -> TypeId {
    match ty {
        INFER => INT,
        INFER_FLOAT => DOUBLE,
        ty => ty,
    }
}

impl Parser<'_, '_> {
    pub(super) fn constrain(&mut self, place: &mut Expr, ty: TypeId) -> Result<()> {
        let EK::Local(id) = place.kind else {
            return Err("expected an untyped local".into());
        };
        let current = &mut self.locals[id as usize].ty;
        if !((*current == INFER && integer(ty))
            || (*current == INFER_FLOAT && matches!(ty, FLOAT | DOUBLE))
            || *current == ty)
        {
            return Err("conflicting types for a Rust local".into());
        }
        *current = ty;
        place.ty = ty;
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
            SK::If(_, yes, no) => {
                if let Some(no) = no {
                    self.finish_numbers(no)?;
                }
                self.finish_numbers(yes)?;
            }
            SK::While(_, body) | SK::For(_, _, _, body) => self.finish_numbers(body)?,
            SK::Init { var, items, .. } if items.first().is_some_and(|(_, x)| untyped(x.ty)) => {
                let ty = fallback(self.locals[*var as usize].ty);
                self.locals[*var as usize].ty = ty;
                let value = &mut items[0].1;
                *value = self.resolve(value.clone(), ty)?;
            }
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
        Ok(())
    }
}
