//! Slice binary search. The sequence of probes is observable through
//! a mutable callback, even when an earlier probe already compared equal.

use super::terminal::assign;
use super::*;

pub(super) fn method(name: &str) -> bool {
    matches!(
        name,
        "binary_search" | "binary_search_by" | "binary_search_by_key" | "partition_point"
    )
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn slice_search(
        &mut self,
        iter: Collection<'a>,
        name: &str,
        mut args: Cursor<'a>,
        setup: &mut Vec<Stmt>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = iter.source.loc;
        let stmt = |kind| Stmt { loc, kind };
        let num = |n| expr(loc, UINT, EK::Const(n));
        let size = self.iter_binding(setup, "<search size>", iter.len());
        let base = self.iter_binding(setup, "<search base>", num(0));
        let found = (name != "partition_point")
            .then(|| self.iter_binding(setup, "<search found>", expr(loc, BOOL, EK::Const(0))));

        // At size == 1, mid is base. Do the final comparison in the
        // same loop so there is a single callback with one environment.
        // At size == 0, neither the element nor the callback is touched.
        let mut body = Vec::new();
        let half = offset(size.clone(), BinOp::Shr, num(1));
        let half = self.iter_binding(&mut body, "<search half>", half);
        let mid = offset(base.clone(), BinOp::Add, half.clone());
        let mid = self.iter_binding(&mut body, "<search index>", mid);
        let item = iter.element(self, mid.clone(), false)?;
        let (less, greater) = match name {
            "partition_point" => {
                let call = self.callback(args, setup)?;
                let test = self.invoke(call, vec![item], depth)?;
                let test = self.resolve(test, BOOL)?;
                let test = self.iter_binding(&mut body, "<partition predicate>", test);
                let greater = Self::boolean(loc, EK::LogNot(Box::new(test.clone())));
                (test, greater)
            }
            "binary_search_by" => {
                let call = self.callback(args, setup)?;
                let order = self.invoke(call, vec![item], depth)?;
                if order.ty != self.names.types.ordering {
                    return Err("expected a search comparator returning Ordering".into());
                }
                let zero = expr(loc, order.ty, EK::Const(0));
                let order = self.iter_binding(&mut body, "<search comparison>", order);
                (
                    self.binary("<", order.clone(), zero.clone())?,
                    self.binary(">", order, zero)?,
                )
            }
            "binary_search" | "binary_search_by_key" => {
                // The borrowed key is evaluated before capturing the
                // closure, even if no comparisons will be made.
                let mut captures = Vec::new();
                let (key, operand) = if name == "binary_search_by_key" {
                    // An unsuffixed literal on either side can take
                    // its type from the other side of the comparison.
                    let operand = if args.eat("&") {
                        args.eat("mut");
                        self.parse_expr(&mut args, 1, depth + 1)?
                    } else {
                        self.comparison_operand(&mut args, None, depth)?
                    };
                    args.expect(",")?;
                    let call = self.callback(args, &mut captures)?;
                    let key = self.invoke(call, vec![item], depth)?;
                    self.unify(key, operand, expr::INFER)?
                } else {
                    let key = self.copy_item(item, false)?;
                    let operand = self.comparison_operand(&mut args, Some(key.ty), depth)?;
                    args.eat(",");
                    args.done()?;
                    (key, operand)
                };
                if !expr::integer(key.ty) && !matches!(key.ty, BOOL | RUST_CHAR) && key.ty != self.names.types.ordering
                {
                    return Err("expected a typed scalar ordering key".into());
                }
                let needle = self.iter_binding(setup, "<search target>", operand);
                setup.extend(captures);
                let key = self.iter_binding(&mut body, "<search key>", key);
                (
                    self.binary("<", key.clone(), needle.clone())?,
                    self.binary(">", key, needle)?,
                )
            }
            _ => unreachable!(),
        };
        // The final comparison distinguishes a match from the insertion
        // index. For partition_point a true predicate means Less and a
        // false predicate means Greater, so equality cannot occur.
        let mut finish = Vec::new();
        if let Some(found) = &found {
            let unequal = self.binary("||", less.clone(), greater.clone())?;
            let equal = Self::boolean(loc, EK::LogNot(Box::new(unequal)));
            finish.push(stmt(SK::Expr(assign(found, equal))));
        }
        let delta = expr::cast(less, UINT);
        let index = offset(base.clone(), BinOp::Add, delta);
        finish.push(stmt(SK::Expr(assign(&base, index))));
        finish.push(stmt(SK::Break));
        let last = self.binary("==", half.clone(), num(0))?;
        body.push(stmt(SK::If(last, Box::new(stmt(SK::Block(finish))), None)));

        // Equality chooses mid too. Shrink by half on either branch,
        // including for odd sizes, exactly as in core::slice.
        let next = self.branch(loc, greater, base.clone(), mid)?;
        body.push(stmt(SK::Expr(assign(&base, next))));
        let remaining = offset(size.clone(), BinOp::Sub, half);
        body.push(stmt(SK::Expr(assign(&size, remaining))));
        let test = self.binary("!=", size, num(0))?;
        setup.push(stmt(SK::For(None, Some(test), None, Box::new(stmt(SK::Block(body))))));
        let Some(found) = found else { return Ok(base) };
        let result = tagged::result_type(self.prog, UINT, UINT)?;
        let ok = self.make_result(result, base.clone(), false)?;
        let err = self.make_result(result, base, true)?;
        self.branch(loc, found, ok, err)
    }
}
