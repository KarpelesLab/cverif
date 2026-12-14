//! Rust loop expressions. Each break that carries a value initializes
//! the same private local, immediately before leaving that loop.

use super::expr::expr;
use super::*;

pub(super) enum Target {
    Pending,
    Unit,
    Value(u32),
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn ordinary_loop_body(&mut self, body: Cursor<'a>, depth: usize) -> Result<Stmt> {
        let outer = self.control.target.take();
        let stmt = self.block(body, false, depth);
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
        let body = self.block(body, false, depth + 1)?;
        let target = std::mem::replace(&mut self.control.target, outer);
        self.control.value_depth -= 1;
        let result = if let Some(Target::Value(id)) = target {
            let ty = self.locals[id as usize].ty;
            let slot = expr(loc, ty, EK::Local(id));
            Some(expr(loc, ty, EK::Load(Box::new(slot))))
        } else {
            None
        };
        let cond = expr(loc, BOOL, EK::Const(1));
        let stmt = Stmt {
            loc,
            kind: SK::While(cond, Box::new(body)),
        };
        Ok((stmt, result))
    }

    pub(super) fn loop_break(&mut self, c: &mut Cursor<'a>) -> Result<SK> {
        let loc = c.loc();
        if c.t.is_empty() || c.eat(";") {
            match self.control.target {
                Some(Target::Value(_)) => return Err("missing Rust loop result".into()),
                Some(_) => self.control.target = Some(Target::Unit),
                None => {}
            }
            return Ok(SK::Break);
        }
        let mut value = self.parse_expr(c, 1, 0)?;
        if !c.t.is_empty() {
            c.expect(";")?;
        }
        let var = match self.control.target {
            Some(Target::Pending) => {
                if value.ty == VOID || (!infer::untyped(value.ty) && self.prog.types.get(value.ty as usize).is_none()) {
                    return Err("unresolved Rust loop result".into());
                }
                let id = self.locals.len() as u32;
                self.locals.push(Local {
                    name: "<loop result>".into(),
                    ty: value.ty,
                });
                self.control.target = Some(Target::Value(id));
                id
            }
            Some(Target::Value(id)) => {
                let ty = self.locals[id as usize].ty;
                if infer::untyped(ty) {
                    let mut local = expr(loc, ty, EK::Local(id));
                    self.constrain(&mut local, value.ty)?;
                } else {
                    value = self.resolve(value, ty)?;
                }
                id
            }
            _ => return Err("unexpected Rust break value".into()),
        };
        let init = SK::Init {
            var,
            zero: false,
            items: vec![(0, value)],
        };
        Ok(SK::Block(vec![Stmt { loc, kind: init }, Stmt { loc, kind: SK::Break }]))
    }
}
