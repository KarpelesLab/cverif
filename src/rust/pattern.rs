//! Scalar, string and byte string matches. Save the scrutinee once, then select the first arm
//! whose pattern and guard both succeed. Short circuiting matters for
//! guards that would panic outside their pattern.
use super::expr::expr;
use super::*;
use std::collections::HashSet;

/// Inclusive bounds in numeric order. An i128 can represent every supported
/// signed and unsigned scalar and the successor of u64::MAX.
#[derive(Clone, Copy)]
pub(super) struct Interval {
    pub low: i128,
    pub high: i128,
}

impl Interval {
    pub fn domain(p: &Program, ty: TypeId) -> Self {
        let width = 1i128 << p.bits(ty);
        let (low, high) = match ty {
            BOOL => (0, 1),
            RUST_CHAR => (0, char::MAX as i128),
            _ if p.is_signed(ty) => (-width / 2, width / 2 - 1),
            _ => (0, width - 1),
        };
        Self { low, high }
    }

    pub fn point(p: &Program, ty: TypeId, bits: u64) -> Self {
        let n = if p.is_signed(ty) {
            bits as i64 as i128
        } else {
            bits as i128
        };
        Self { low: n, high: n }
    }

    pub fn test(self, p: &Program, value: Expr) -> Expr {
        let (loc, ty) = (value.loc, value.ty);
        let bound = |n| Box::new(expr(loc, ty, EK::Const(n as u64)));
        let value = Box::new(value);
        if self.low == self.high {
            return Parser::boolean(loc, EK::Bin(BinOp::Eq, value, bound(self.low)));
        }
        let domain = Self::domain(p, ty);
        let low = Parser::boolean(loc, EK::Bin(BinOp::Le, bound(self.low), value.clone()));
        let high = Parser::boolean(loc, EK::Bin(BinOp::Le, value, bound(self.high)));
        if self.low == domain.low {
            high
        } else if self.high == domain.high {
            low
        } else {
            Parser::boolean(loc, EK::LogAnd(Box::new(low), Box::new(high)))
        }
    }
}

pub(super) struct Match<'a> {
    pub loc: Loc,
    pub source: Cursor<'a>,
    pub test: Expr,
    pub arms: Cursor<'a>,
}

impl<'a> Parser<'_, 'a> {
    fn pattern_bound(&mut self, src: &mut Cursor<'a>, ty: TypeId, depth: usize) -> Result<i128> {
        let value = self.atom(src, depth + 1, None)?;
        let value = self.resolve(value, ty)?;
        let bits = constant::fold(self.prog, &value).ok_or("expected constant Rust pattern")?;
        Ok(Interval::point(self.prog, ty, bits).low)
    }

    pub(super) fn scalar_pattern(&mut self, src: &mut Cursor<'a>, ty: TypeId, depth: usize) -> Result<Interval> {
        if !self.prog.is_integer(ty) {
            return Err("expected a Rust integer, bool, char or enum pattern".into());
        }
        let domain = Interval::domain(self.prog, ty);
        let left_open = matches!(src.peek(), ".." | "..=");
        let low = if left_open {
            domain.low
        } else {
            self.pattern_bound(src, ty, depth)?
        };
        if !matches!(src.peek(), ".." | "..=") {
            return Ok(Interval { low, high: low });
        }
        if !expr::integer(ty) && ty != RUST_CHAR {
            return Err("expected an integer or char range pattern".into());
        }
        let inclusive = src.next()? == "..=";
        let high = if !inclusive && matches!(src.peek(), "" | "," | "if" | "=>" | "|") {
            if left_open {
                return Err("empty range pattern".into());
            }
            domain.high
        } else {
            self.pattern_bound(src, ty, depth)? - i128::from(!inclusive)
        };
        if low > high {
            return Err("empty Rust pattern range".into());
        }
        Ok(Interval { low, high })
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
        let interval = self.scalar_pattern(src, ty, depth)?;
        if interval.low == interval.high {
            exact.push(interval.low as u64);
        }
        Ok(interval.test(self.prog, value.clone()))
    }

    pub(super) fn match_expr(&mut self, src: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let input = self.match_input(src, depth)?;
        self.match_value(input, depth)
    }

    pub(super) fn match_input(&mut self, src: &mut Cursor<'a>, depth: usize) -> Result<Match<'a>> {
        let loc = src.loc();
        src.expect("match")?;
        let mut source = *src;
        let test = self.parse_expr(src, 1, depth + 1)?;
        source.t = &source.t[..source.t.len() - src.t.len()];
        let ty = test.ty;
        let test = self.resolve(test, ty)?;
        let arms = src.group("{")?;
        Ok(Match {
            loc,
            source,
            test,
            arms,
        })
    }

    pub(super) fn match_value(&mut self, input: Match<'a>, depth: usize) -> Result<Expr> {
        let Match {
            loc,
            source,
            test,
            mut arms,
        } = input;
        let ty = test.ty;
        let matched = if memory::is_ref(self.prog, ty) {
            self.prog.pointee(ty).unwrap()
        } else {
            ty
        };
        if types::is_tuple(self.prog, matched) || self.names.types.variant_count.contains_key(&matched) {
            return self.aggregate_match(test, matched, source, arms, depth);
        }
        if option::payload(self.prog, ty).is_some()
            || self.prog.rust_results.contains_key(&ty)
            || self.prog.rust_polls.contains_key(&ty)
            || cstr::with_nul_error(self.prog, ty)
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
            let (body, block) = self.match_arm_body(&mut arms, depth)?;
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

    /// A block arm can omit its comma. In particular the next tuple
    /// pattern must not be parsed as a call on the preceding block.
    pub(super) fn match_arm_body(&mut self, arms: &mut Cursor<'a>, depth: usize) -> Result<(Expr, bool)> {
        if arms.peek() == "{" {
            let mut scan = *arms;
            let block = scan.group("{")?;
            if !matches!(scan.peek(), "." | "?") {
                *arms = scan;
                return Ok((self.value_block(block, depth + 2)?, true));
            }
        }
        Ok((self.parse_expr(arms, 1, depth + 1)?, false))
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
