//! Fallible iterator consumers. Keep the most recent Option or Result
//! intact, so a failure exits with the precise error from the callback.

use super::{terminal::assign, *};

/// An unannotated closure can provide the error type through a typed
/// Err arm. Only look at the returned operands. The resolver checks every
/// arm against the resulting type, including the successful payload.
fn error_hint(x: &Expr) -> Option<TypeId> {
    match &x.kind {
        EK::BitNot(v) if x.ty == expr::INFER_RESULT && !infer::untyped(v.ty) => Some(v.ty),
        EK::Comma(_, tail) => error_hint(tail),
        EK::Cond(_, yes, no) => error_hint(yes).or_else(|| error_hint(no)),
        _ => None,
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn try_fold(
        &mut self,
        name: &str,
        mut args: Cursor<'a>,
        item: Expr,
        setup: &mut Vec<Stmt>,
        depth: usize,
    ) -> Result<(SK, Expr)> {
        let loc = item.loc;
        let stmt = |kind| Stmt { loc, kind };
        let unit = || expr(loc, VOID, EK::Const(0));
        let each = name == "try_for_each";
        let acc = if each {
            unit()
        } else {
            let init = self.parse_expr(&mut args, 1, depth + 1)?;
            args.expect(",")?;
            if init.ty == VOID {
                setup.push(stmt(SK::Expr(init)));
                unit()
            } else if self.prog.types.get(init.ty as usize).is_some() && self.prog.is_arith(init.ty) {
                self.iter_binding(setup, "<try accumulator>", init)
            } else {
                return Err("try_fold requires a typed scalar or unit initializer".into());
            }
        };
        let call = self.callback(args, setup)?;
        let inputs = if each { vec![item] } else { vec![acc.clone(), item] };
        let next = self.invoke(call, inputs, depth)?;
        let ty = match next.ty {
            expr::INFER_OPTION => option::option_type(self.prog, acc.ty)?,
            expr::INFER_RESULT => {
                let err = error_hint(&next).ok_or("try_fold needs a Result error type")?;
                tagged::result_type(self.prog, acc.ty, err)?
            }
            ty => ty,
        };
        let result = self.prog.rust_results.get(&ty).copied();
        let success = result.map(|(ok, _)| ok).or_else(|| option::payload(self.prog, ty));
        if success != Some(acc.ty) {
            return Err("expected Option or Result with the iterator accumulator type".into());
        }
        let next = self.resolve(next, ty)?;
        // Empty inputs succeed without invoking the closure. A unit
        // accumulator has no storage and still evaluates its initializer.
        let initial = if result.is_some() {
            self.make_result(ty, acc.clone(), false)?
        } else {
            self.make_option(loc, acc.ty, Some(acc.clone()))?
        };
        let outcome = self.iter_binding(setup, "<try outcome>", initial);
        let (save, slot, flag) = self.unpack(outcome.clone())?;
        let failed = if result.is_some() {
            flag
        } else {
            Self::boolean(loc, EK::LogNot(Box::new(flag)))
        };
        let mut body = vec![
            stmt(SK::Expr(assign(&outcome, next))),
            stmt(SK::Expr(save)),
            stmt(SK::If(failed, Box::new(stmt(SK::Break)), None)),
        ];
        if acc.ty != VOID {
            body.push(stmt(SK::Expr(assign(&acc, tagged::project(self.prog, slot, acc.ty)))));
        }
        Ok((SK::Block(body), outcome))
    }
}
