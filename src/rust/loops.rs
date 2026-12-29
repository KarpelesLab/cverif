//! Rust loop expressions. Each break that carries a value initializes
//! the same private local, immediately before leaving that loop.

use super::expr::expr;
use super::*;

pub(super) enum Target {
    Pending,
    Unit,
    Value(u32),
    Named(usize),
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn ordinary_loop_body(&mut self, body: Cursor<'a>, depth: usize) -> Result<Stmt> {
        let outer = self.control.target.take();
        let stmt = self.temporary_scope(|p| p.block(body, false, depth));
        self.control.target = outer;
        stmt
    }

    pub(super) fn loop_body(&mut self, body: Cursor<'a>, depth: usize) -> Result<(Stmt, Option<Expr>)> {
        let loc = body.loc();
        if self.control.value_depth >= 24 || depth >= 48 {
            return Err("Rust loop nesting limit".into());
        }
        self.control.value_depth += 1;
        let outer = self.control.target.replace(Target::Pending);
        let body = self.temporary_scope(|p| p.block(body, false, depth + 1))?;
        let target = std::mem::replace(&mut self.control.target, outer);
        self.control.value_depth -= 1;
        // A loop with no break can only diverge or transfer control to an
        // outer scope. It can occur in any result position.
        let result = match target.unwrap() {
            Target::Pending => Some(expr(loc, expr::NEVER, EK::Const(0))),
            target => target.read(self, loc),
        };
        let cond = expr(loc, BOOL, EK::Const(1));
        let stmt = Stmt {
            loc,
            kind: SK::While(cond, Box::new(body)),
        };
        Ok((stmt, result))
    }

    pub(super) fn loop_break(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<SK> {
        let loc = c.loc();
        if let Some(jump) = self.named_break(c, depth)? {
            return Ok(jump);
        }
        if matches!(c.peek(), "" | ";" | ",") {
            match self.control.target {
                Some(Target::Value(_)) => return Err("missing Rust loop result".into()),
                Some(_) => self.control.target = Some(Target::Unit),
                None => {}
            }
            return Ok(SK::Break);
        }
        let value = self.parse_expr(c, 1, depth)?;
        let mut target = self.control.target.take().ok_or("unexpected Rust break value")?;
        let init = target.write(self, value)?;
        self.control.target = Some(target);
        Ok(SK::Block(vec![Stmt { loc, kind: init }, Stmt { loc, kind: SK::Break }]))
    }
}

// Loop breaks and closure returns may reach the same destination
// from different branches. Assign the selected value before jumping.
impl Target {
    pub(super) fn read(&self, p: &Parser<'_, '_>, loc: Loc) -> Option<Expr> {
        let Self::Value(id) = *self else { return None };
        let ty = p.locals[id as usize].ty;
        let slot = expr(loc, ty, EK::Local(id));
        Some(expr(loc, ty, EK::Load(Box::new(slot))))
    }

    pub(super) fn write(&mut self, p: &mut Parser<'_, '_>, mut value: Expr) -> Result<SK> {
        if value.ty == VOID && !matches!(self, Self::Value(_)) {
            *self = Self::Unit;
            return Ok(SK::Expr(value));
        }
        let var = match *self {
            Self::Pending => {
                if !infer::untyped(value.ty)
                    && !infer::tagged(value.ty)
                    && p.prog.types.get(value.ty as usize).is_none()
                {
                    return Err("unresolved Rust exit value".into());
                }
                let id = p.locals.len() as u32;
                p.locals.push(Local {
                    name: "<exit value>".into(),
                    ty: value.ty,
                });
                *self = Self::Value(id);
                id
            }
            Self::Value(id) => {
                let ty = p.locals[id as usize].ty;
                if infer::untyped(ty) || infer::tagged(ty) {
                    let mut local = expr(value.loc, ty, EK::Local(id));
                    p.constrain(&mut local, value.ty)?;
                } else {
                    value = p.resolve(value, ty)?;
                }
                id
            }
            Self::Named(_) | Self::Unit => return Err("unexpected Rust exit value".into()),
        };
        Ok(SK::Init {
            var,
            zero: false,
            items: vec![(0, value)],
        })
    }
}
