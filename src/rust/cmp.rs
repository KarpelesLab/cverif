//! Scalar Ord methods and the corresponding core::cmp functions.
use super::block_expr::sequence;
use super::expr::{INFER, cast, expr, float, integer};
use super::*;

impl<'a> Parser<'_, 'a> {
    pub(super) fn ordered_scalar(&self, ty: TypeId) -> bool {
        integer(ty)
            || ty == self.names.types.ordering
            || matches!(ty, BOOL | RUST_CHAR)
            || self.names.types.is_wide(ty)
            || nonzero::base(ty).is_some()
            || nonzero::niche(self.prog, ty)
            || self.prog.rust_non_null.contains_key(&ty)
            || non_null::niche(self.prog, ty)
    }

    /// A type-qualified or trait-qualified comparison takes both
    /// arguments by reference. A concrete receiver must agree with the
    /// type written at the call site.
    pub(super) fn cmp_refs(
        &mut self,
        method: &str,
        owner: Option<TypeId>,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let receiver = self.parse_expr(&mut args, 1, depth + 1)?;
        if !memory::is_ref(self.prog, receiver.ty) || owner.is_some_and(|ty| self.prog.pointee(receiver.ty) != Some(ty))
        {
            return Err("expected a Rust comparison reference".into());
        }
        args.expect(",")?;
        self.scalar_cmp(method, receiver, args, depth)
    }

    /// Compare typed scalars only. Handle the borrowed operand directly
    /// when the borrow is consumed here, including a promoted constant.
    pub(super) fn scalar_cmp(&mut self, method: &str, x: Expr, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        self.core_paths = true;
        let loc = x.loc;
        let x = if memory::is_ref(self.prog, x.ty) {
            self.load_pointee(loc, self.prog.pointee(x.ty).unwrap(), x)
        } else {
            x
        };
        let ty = x.ty;
        if !(self.ordered_scalar(ty) || self.names.enum_comparison(ty, method) || method == "partial_cmp" && float(ty))
        {
            return Err("unsupported Rust scalar comparison".into());
        }
        let y = if args.eat("&") {
            args.eat("mut");
            self.value_at(&mut args, Some(ty), depth + 1)?
        } else {
            let r = self.parse_expr(&mut args, 1, depth + 1)?;
            if !memory::is_ref(self.prog, r.ty) || self.prog.pointee(r.ty) != Some(ty) {
                return Err("expected a reference to the compared Rust type".into());
            }
            self.load_pointee(r.loc, ty, r)
        };
        args.eat(",");
        args.done()?;
        let (first, x) = self.save("<comparison receiver>", x);
        let (second, y) = self.save("<comparison operand>", y);
        let less = self.binary("<", x.clone(), y.clone())?;
        let more = self.binary(">", x.clone(), y.clone())?;
        let ordering = self.names.types.ordering;
        let tag = |bits| expr(loc, ordering, EK::Const(bits));
        let other = self.branch(loc, more, tag(1), tag(0))?;
        let mut value = self.branch(loc, less, tag(u64::MAX), other)?;
        if method == "partial_cmp" {
            let present = if float(ty) {
                let left = self.binary("==", x.clone(), x)?;
                let right = self.binary("==", y.clone(), y)?;
                self.binary("&&", left, right)?
            } else {
                expr(loc, BOOL, EK::Const(1))
            };
            value = self.wrap_option(value, present)?;
        }
        Ok(sequence(first, sequence(second, value)))
    }

    pub(super) fn ordering_method(&mut self, a: Expr, name: &str, args: Cursor<'a>, depth: usize) -> Result<Expr> {
        self.core_paths = true;
        let (loc, ty) = (a.loc, a.ty);
        if matches!(name, "then" | "then_with") {
            // Construct the callback even if the first comparison wins.
            // Only then_with defers computing the second ordering.
            let (save, first) = self.save("<first ordering>", a);
            let (setup, other) = self.value_or_call(name == "then_with", args, depth)?;
            let other = self.resolve(other, ty)?;
            let equal = self.binary("==", first.clone(), expr(loc, ty, EK::Const(0)))?;
            let value = self.branch(loc, equal, other, first)?;
            return Ok(sequence(save, sequence(setup, value)));
        }
        args.done()?;
        if name == "reverse" {
            return Ok(cast(expr(loc, SCHAR, EK::Neg(Box::new(cast(a, SCHAR)))), ty));
        }
        let op = match name {
            "is_lt" => "<",
            "is_le" => "<=",
            "is_eq" => "==",
            "is_ne" => "!=",
            "is_gt" => ">",
            "is_ge" => ">=",
            _ => return Err("unsupported Rust Ordering method".into()),
        };
        self.binary(op, cast(a, SCHAR), expr(loc, SCHAR, EK::Const(0)))
    }

    /// Evaluate the operands in order before comparing any of them. This
    /// matters even for clamp when the first bound determines the result.
    pub(super) fn ord_call(&mut self, method: &str, x: Expr, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let y = self.parse_expr(&mut args, 1, depth + 1)?;
        let (x, y) = self.unify(x, y, INFER)?;
        if !self.ordered_scalar(x.ty) {
            return Err("expected a supported, typed Rust Ord operand".into());
        }
        let (first, x) = self.save("<Ord receiver>", x);
        let (second, y) = self.save("<Ord operand>", y);
        let value = if method == "clamp" {
            args.expect(",")?;
            let upper = self.value_at(&mut args, Some(x.ty), depth + 1)?;
            let (third, z) = self.save("<upper bound>", upper);
            let ordered = self.binary("<=", y.clone(), z.clone())?;
            let check = self.builtin("__builtin_rust.assert".into(), VOID, vec![ordered]);
            let low = self.binary("<", x.clone(), y.clone())?;
            let high = self.binary(">", x.clone(), z.clone())?;
            let tail = self.branch(x.loc, high, z, x.clone())?;
            let result = self.branch(x.loc, low, y, tail)?;
            sequence(third, sequence(check, result))
        } else {
            // min keeps the first tied operand and max the last.
            let compare = if method == "min" { "<=" } else { ">" };
            let choose = self.binary(compare, x.clone(), y.clone())?;
            self.branch(x.loc, choose, x, y)?
        };
        args.eat(",");
        args.done()?;
        Ok(sequence(first, sequence(second, value)))
    }

    pub(super) fn cmp_item(&mut self, item: &str, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let method = item.strip_prefix("cmp::").ok_or("expected Rust cmp item")?;
        match method {
            "Ord::cmp" => return self.cmp_refs("cmp", None, c.group("(")?, depth),
            "PartialOrd::partial_cmp" => return self.cmp_refs("partial_cmp", None, c.group("(")?, depth),
            _ => {}
        }
        let method = method.strip_prefix("Ord::").unwrap_or(method);
        let args_type = if c.peek() == "<" && c.t.get(1).is_some_and(|t| t.text == "_") {
            c.expect("<")?;
            c.expect("_")?;
            c.eat(",");
            c.expect(">")?;
            None
        } else {
            c.type_argument(self.prog, &self.names, self.module, false)?
        };
        let mut args = c.group("(")?;
        let mut receiver = self.parse_expr(&mut args, 1, depth + 1)?;
        if let Some(ty) = args_type {
            receiver = self.resolve(receiver, ty)?;
        }
        args.expect(",")?;
        self.core_paths = true;
        self.ord_call(method, receiver, args, depth)
    }
}
