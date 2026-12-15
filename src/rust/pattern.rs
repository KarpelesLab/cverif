//! Scalar, string and byte string matches. Save the scrutinee once, then select the first arm
//! whose pattern and guard both succeed. Short circuiting matters for
//! guards that would panic outside their pattern.
use super::expr::expr;
use super::*;
use std::collections::HashSet;

impl<'a> Parser<'_, 'a> {
    fn pattern_bound(&mut self, src: &mut Cursor<'a>, ty: TypeId, depth: usize) -> Result<Expr> {
        let loc = src.loc();
        let value = self.atom(src, depth + 1)?;
        let value = self.resolve(value, ty)?;
        let bits = constant::fold(self.prog, &value).ok_or("expected constant Rust pattern")?;
        Ok(expr(loc, ty, EK::Const(bits)))
    }

    fn test_pattern(&mut self, src: &mut Cursor<'a>, value: &Expr, exact: &mut Vec<u64>, depth: usize) -> Result<Expr> {
        let ty = value.ty;
        if string::byte_view(self.prog, ty) {
            if !string::is_literal(src.peek()) {
                return Err("expected a string literal pattern".into());
            }
            let pattern = self.string_literal(src.loc(), src.next()?)?;
            return self.bytes_test(value.clone(), pattern, "eq");
        }
        let low = if matches!(src.peek(), ".." | "..=") {
            None
        } else {
            Some(self.pattern_bound(src, ty, depth)?)
        };
        if matches!(src.peek(), ".." | "..=") {
            let inclusive = src.next()? == "..=";
            let high = if !inclusive && matches!(src.peek(), "if" | "=>" | "|") {
                None
            } else {
                let bound = self.pattern_bound(src, ty, depth)?;
                Some(self.binary(if inclusive { "<=" } else { "<" }, value.clone(), bound)?)
            };
            let low = low.map(|l| self.binary(">=", value.clone(), l)).transpose()?;
            return match (low, high) {
                (Some(a), Some(b)) => self.binary("&&", a, b),
                (Some(a), None) | (None, Some(a)) => Ok(a),
                _ => Err("empty range pattern".into()),
            };
        }
        let bound = low.ok_or("expected a pattern")?;
        let EK::Const(n) = bound.kind else { unreachable!() };
        exact.push(n);
        Ok(Self::boolean(
            bound.loc,
            EK::Bin(BinOp::Eq, Box::new(value.clone()), Box::new(bound)),
        ))
    }

    pub(super) fn match_expr(&mut self, src: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let loc = src.loc();
        src.expect("match")?;
        let test = self.parse_expr(src, 1, depth + 1)?;
        let ty = test.ty;
        let test = self.resolve(test, ty)?;
        let mut arms = src.group("{")?;
        let matched = if memory::is_ref(self.prog, ty) {
            self.prog.pointee(ty).unwrap()
        } else {
            ty
        };
        if let Some(&count) = self.names.types.variant_count.get(&matched) {
            return self.variant_match(test, arms, depth, count);
        }
        if option::payload(self.prog, ty).is_some()
            || self.prog.rust_results.contains_key(&ty)
            || self.prog.rust_polls.contains_key(&ty)
        {
            return self.option_match(test, arms, depth);
        }
        if !self.prog.is_integer(ty) && !string::byte_view(self.prog, ty) {
            return Err("expected a scalar or string match".into());
        }
        let slot = self.locals.len() as u32;
        let (save, value) = self.save("<match>", test);
        let mut covered = HashSet::new();
        let mut branches = vec![];
        let result = loop {
            if branches.len() + depth > 64 || arms.t.is_empty() {
                return Err("expected an exhaustive Rust match within nesting limit".into());
            }
            arms.skip_lints()?;
            let start = self.scope.len();
            arms.eat("|");
            let local = arms.local_name();
            let name = arms.peek();
            let bind = !matches!(name, "true" | "false" | "_")
                && arms.t.get(1).is_some_and(|t| matches!(t.text, "if" | "=>" | "@"))
                && !self.names.may_be_pattern(self.module, name)
                && {
                    let mut check = arms;
                    check.ident().is_ok()
                };
            let mut exact = Vec::new();
            let binding_only = if bind {
                arms.ident()?;
                !arms.eat("@")
            } else {
                false
            };
            let catch_all = binding_only || arms.eat("_");
            let mut cond = if catch_all {
                expr(arms.loc(), BOOL, EK::Const(1))
            } else {
                let mut cond = self.test_pattern(&mut arms, &value, &mut exact, depth)?;
                let mut count = 1;
                while arms.eat("|") {
                    count += 1;
                    if bind || count + depth > 64 {
                        return Err("complex Rust or-pattern".into());
                    }
                    let alt = self.test_pattern(&mut arms, &value, &mut exact, depth)?;
                    cond = self.binary("||", cond, alt)?;
                }
                cond
            };
            if bind {
                self.locals[slot as usize].name = local.into();
                self.scope.push(slot);
            }
            let guarded = arms.eat("if");
            if guarded {
                let guard = self.parse_expr(&mut arms, 1, depth + 1)?;
                cond = self.binary("&&", cond, guard)?;
            } else {
                covered.extend(exact);
            }
            arms.expect("=>")?;
            let block = arms.peek() == "{";
            let body = self.parse_expr(&mut arms, 1, depth + 1)?;
            self.scope.truncate(start);
            self.locals[slot as usize].name = "<match>".into();
            if !arms.eat(",") && !block {
                arms.done()?;
            }
            let complete = match self.prog.rust_enums.get(&ty) {
                Some(tags) => tags.iter().all(|v| covered.contains(v)),
                None => ty == BOOL && covered.contains(&0) && covered.contains(&1),
            };
            if !guarded && (catch_all || complete) {
                arms.done()?;
                break body;
            }
            branches.push((cond, body));
        };
        self.finish_match(loc, save, branches, result)
    }

    pub(super) fn finish_match(
        &mut self,
        loc: Loc,
        save: Expr,
        branches: Vec<(Expr, Expr)>,
        mut result: Expr,
    ) -> Result<Expr> {
        for (test, yes) in branches.into_iter().rev() {
            result = self.branch(loc, test, yes, result)?;
        }
        Ok(expr(loc, result.ty, EK::Comma(Box::new(save), Box::new(result))))
    }
}
