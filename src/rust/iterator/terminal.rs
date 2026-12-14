//! Consuming iterator methods, including short-circuiting predicates.

use super::*;

fn assign(target: &Expr, value: Expr) -> Expr {
    let EK::Load(place) = &target.kind else { unreachable!() };
    expr(target.loc, target.ty, EK::Assign(place.clone(), Box::new(value)))
}

impl<'a> Parser<'_, 'a> {
    pub(in crate::rust) fn iterator_method(&self, ty: TypeId, c: Cursor<'a>) -> bool {
        let [dot, name, open, ..] = c.t else {
            return false;
        };
        dot.text == "."
            && open.text == "("
            && ((name.text == "bytes" && memory::is_str(self.prog, ty))
                || ((matches!(name.text, "iter" | "iter_mut" | "into_iter")
                    || groups::Kind::parse(name.text).is_some())
                    && self.is_array(ty)))
    }

    fn iter_closure(&mut self, mut args: Cursor<'a>, setup: &mut Vec<Stmt>) -> Result<closure::Closure<'a>> {
        if let [rest @ .., last] = args.t
            && last.text == ","
        {
            args.t = rest;
        }
        if !closure::starts(args) {
            let name = args.ident()?;
            args.done()?;
            return self
                .scope
                .iter()
                .rev()
                .find(|&&id| &*self.locals[id as usize].name == name)
                .and_then(|id| self.closures.get(id))
                .cloned()
                .ok_or("expected a local Rust iterator closure".into());
        }
        let loc = args.loc();
        let moved = args.eat("move");
        let mut call = self.closure(args)?;
        setup.extend(self.capture(&mut call, moved, loc)?);
        Ok(call)
    }

    pub(in crate::rust) fn iterator_terminal(&mut self, value: Expr, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        if self.control.value_depth >= 24 {
            return Err("iterator expression nesting limit".into());
        }
        self.control.value_depth += 1;
        let start = self.scope.len();
        let mut setup = Vec::new();
        let input = self.array_receiver(value, *c, &mut setup)?;
        let (collection, suffix) = self.adapters(input, &mut setup, false)?;
        *c = suffix;
        let result = self.consume(collection, c, depth, &mut setup)?;
        self.scope.truncate(start);
        self.control.value_depth -= 1;
        Ok(self.control_value(setup, result))
    }

    fn consume(
        &mut self,
        mut iter: Collection,
        c: &mut Cursor<'a>,
        depth: usize,
        setup: &mut Vec<Stmt>,
    ) -> Result<Expr> {
        let loc = c.loc();
        let stmt = |kind| Stmt { loc, kind };
        c.expect(".")?;
        let name = c.ident()?;
        let requested = if matches!(name, "sum" | "product") && c.eat("::") {
            c.expect("<")?;
            let ty = c.ty(self.prog, self.names, self.module)?;
            c.eat(",");
            c.expect(">")?;
            Some(ty)
        } else {
            None
        };
        let mut args = c.group("(")?;
        if name == "count" {
            // None of the supported adapters runs user code per item.
            args.done()?;
            return Ok(iter.len());
        }
        if name == "rfold" {
            iter.span.reversed = !iter.span.reversed;
        }
        let id = self.locals.len() as u32;
        let i = self.iter_binding(setup, "<iterator step>", expr(loc, UINT, EK::Const(0)));
        let test = self.binary("<", i.clone(), iter.len())?;
        let step = stmt::range_step(id, UINT, loc, false);
        let copy = matches!(name, "sum" | "product") && matches!(iter.item, Item::Reference);
        let item = iter.element(self, iter.span.position(i), copy)?;
        let (body, result) = match name {
            "sum" | "product" => {
                args.done()?;
                if !expr::integer(item.ty) || requested.is_some_and(|ty| ty != item.ty) {
                    return Err("unsupported Rust iterator reduction type".into());
                }
                let product = name == "product";
                let init = expr(loc, item.ty, EK::Const(u64::from(product)));
                let acc = self.iter_binding(setup, "<iterator result>", init);
                let next = self.binary(if product { "*" } else { "+" }, acc.clone(), item)?;
                (SK::Expr(assign(&acc, next)), acc)
            }
            "fold" | "rfold" => {
                let init = self.parse_expr(&mut args, 1, depth + 1)?;
                args.expect(",")?;
                if self.prog.types.get(init.ty as usize).is_none() || !self.prog.is_arith(init.ty) {
                    return Err("fold requires a typed scalar initializer".into());
                }
                let acc = self.iter_binding(setup, "<iterator result>", init);
                let call = self.iter_closure(args, setup)?;
                let next = self.invoke(call, vec![acc.clone(), item], depth)?;
                let next = self.resolve(next, acc.ty)?;
                (SK::Expr(assign(&acc, next)), acc)
            }
            "any" | "all" => {
                let all = name == "all";
                let init = expr(loc, BOOL, EK::Const(u64::from(all)));
                let acc = self.iter_binding(setup, "<iterator result>", init);
                let call = self.iter_closure(args, setup)?;
                let cond = self.invoke(call, vec![item], depth)?;
                let cond = self.resolve(cond, BOOL)?;
                let stop = if all {
                    Self::boolean(loc, EK::LogNot(Box::new(cond)))
                } else {
                    cond
                };
                let done = expr(loc, BOOL, EK::Const(u64::from(!all)));
                let body = stmt(SK::Block(vec![stmt(SK::Expr(assign(&acc, done))), stmt(SK::Break)]));
                (SK::If(stop, Box::new(body), None), acc)
            }
            "for_each" => {
                let call = self.iter_closure(args, setup)?;
                let body = self.invoke(call, vec![item], depth)?;
                if body.ty != VOID {
                    return Err("for_each closure must return unit".into());
                }
                (SK::Expr(body), expr(loc, VOID, EK::Const(0)))
            }
            _ => return Err(format!("unsupported consuming iterator method '{name}'")),
        };
        setup.push(stmt(SK::For(None, Some(test), Some(step), Box::new(stmt(body)))));
        Ok(result)
    }
}
