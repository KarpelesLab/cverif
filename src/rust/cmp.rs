//! Scalar Ord methods and the corresponding core::cmp functions.
use super::block_expr::sequence;
use super::expr::{INFER, cast, expr, float, integer};
use super::*;

pub(super) fn comparison_op(method: &str) -> Option<&'static str> {
    Some(match method {
        "eq" => "==",
        "ne" => "!=",
        "lt" => "<",
        "le" => "<=",
        "gt" => ">",
        "ge" => ">=",
        _ => return None,
    })
}

pub(super) fn comparison_trait(method: &str) -> Option<&'static str> {
    match method {
        "cmp" => Some(derive::ORD),
        "eq" | "ne" => Some(derive::PARTIAL_EQ),
        "partial_cmp" | "lt" | "le" | "gt" | "ge" => Some(derive::PARTIAL_ORD),
        _ => None,
    }
}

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

    pub(super) fn compare_scalar_refs(&mut self, op: &str, ty: TypeId, a: Expr, b: Expr) -> Result<Expr> {
        let (left, a) = self.save("<comparison lhs>", a);
        let (right, b) = self.save("<comparison rhs>", b);
        let a = self.load_pointee(a.loc, ty, a);
        let b = self.load_pointee(b.loc, ty, b);
        Ok(sequence(left, sequence(right, self.binary(op, a, b)?)))
    }

    fn comparison_path(&self, spelling: &str, path: &str, method: &str) -> bool {
        let Some(interface) = comparison_trait(method) else {
            return false;
        };
        self.names.derive_trait(self.module, spelling, path) == Some(interface)
            && (self.names.standard_item(path).is_some() || self.unshadowed_prelude(spelling))
    }

    /// Type-qualified calls on a type parameter use its bounds even
    /// when two parameters specialize to the same scalar.
    fn check_comparison_bound(&self, param: &str, method: &str) -> Result<()> {
        if self.names.primitive_params.contains(&modules::join(self.module, param))
            && !self
                .names
                .associated
                .bounds
                .get(param)
                .is_some_and(|bounds| bounds.iter().any(|b| Some(b.as_str()) == comparison_trait(method)))
        {
            return Err(format!("unresolved Rust comparison '{param}::{method}'"));
        }
        Ok(())
    }

    /// Resolve a fully qualified scalar method before nominal methods.
    pub(super) fn qualified_cmp(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Option<Expr>> {
        let mut scan = *c;
        scan.expect("<")?;
        let owner = scan.peek();
        if owner == "Self" {
            return Ok(None);
        }
        let Ok(ty) = scan.scalar_type(&self.names, self.module) else {
            return Ok(None);
        };
        if !scan.eat("as") {
            return Ok(None);
        }
        let spelling = scan.peek();
        let Ok(path) = methods::qualified(&mut scan, &self.names, self.module) else {
            return Ok(None);
        };
        if !scan.eat(">") || !scan.eat("::") || !self.comparison_path(spelling, &path, scan.peek()) {
            return Ok(None);
        }
        let method = scan.next()?;
        self.check_comparison_bound(owner, method)?;
        if !(self.ordered_scalar(ty)
            || float(ty)
            || self.names.enum_comparison(ty, comparison_op(method).unwrap_or(method)))
        {
            return Ok(None);
        }
        *c = scan;
        self.cmp_refs(method, Some(ty), c.group("(")?, depth).map(Some)
    }

    pub(super) fn comparison_item(
        &mut self,
        spelling: &str,
        path: &str,
        c: &mut Cursor<'a>,
        depth: usize,
    ) -> Result<Option<Expr>> {
        let Some((owner, method)) = path.rsplit_once("::") else {
            return Ok(None);
        };
        let prefix = spelling.rsplit_once("::").map_or("", |(prefix, _)| prefix);
        if self.comparison_path(prefix, owner, method) {
            return self.cmp_refs(method, None, c.group("(")?, depth).map(Some);
        }
        if self.names.primitive_params.contains(owner)
            && owner == modules::join(self.module, prefix)
            && comparison_trait(method).is_some()
        {
            self.check_comparison_bound(prefix, method)?;
            let ty = self.names.types.named[owner];
            return self.cmp_refs(method, Some(ty), c.group("(")?, depth).map(Some);
        }
        let ty = self.names.types.ordering;
        if self.names.standard_item(owner) != Some("cmp::Ordering") && self.names.types.named.get(owner) != Some(&ty) {
            return Ok(None);
        }
        let mut args = c.group("(")?;
        if comparison_trait(method).is_some() {
            self.check_memory_method(method)?;
            return self.cmp_refs(method, Some(ty), args, depth).map(Some);
        }
        let x = if method == "clone" {
            self.comparison_operand(&mut args, Some(ty), depth)?
        } else {
            self.value_at(&mut args, Some(ty), depth + 1)?
        };
        if !args.t.is_empty() {
            args.expect(",")?;
        }
        if matches!(method, "min" | "max" | "clamp") {
            self.check_memory_method(method)?;
            return self.ord_call(method, x, args, depth).map(Some);
        }
        self.ordering_method(x, method, args, depth).map(Some)
    }

    /// Consume an explicit borrow directly, including promoted constants.
    /// An existing reference must point to the expected type.
    pub(super) fn comparison_operand(
        &mut self,
        args: &mut Cursor<'a>,
        owner: Option<TypeId>,
        depth: usize,
    ) -> Result<Expr> {
        if args.eat("&") {
            args.eat("mut");
            return self.value_at(args, owner, depth + 1);
        }
        let r = self.parse_expr(args, 1, depth + 1)?;
        if !memory::is_ref(self.prog, r.ty) || owner.is_some_and(|ty| self.prog.pointee(r.ty) != Some(ty)) {
            return Err("expected a reference to the compared Rust type".into());
        }
        Ok(self.load_pointee(r.loc, self.prog.pointee(r.ty).unwrap(), r))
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
        let receiver = self.comparison_operand(&mut args, owner, depth)?;
        args.expect(",")?;
        self.scalar_cmp(method, receiver, args, depth)
    }

    /// Compare the receiver with one borrowed operand, in source order.
    pub(super) fn scalar_cmp(&mut self, method: &str, x: Expr, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        self.core_paths = true;
        let loc = x.loc;
        let x = if memory::is_ref(self.prog, x.ty) {
            self.load_pointee(loc, self.prog.pointee(x.ty).unwrap(), x)
        } else {
            x
        };
        let ty = x.ty;
        let op = comparison_op(method);
        if !(self.ordered_scalar(ty)
            || self.names.enum_comparison(ty, op.unwrap_or(method))
            || method != "cmp" && float(ty)
            || matches!(method, "eq" | "ne") && self.derived_equality(ty))
        {
            return Err("unsupported Rust scalar comparison".into());
        }
        let y = self.comparison_operand(&mut args, Some(ty), depth)?;
        args.eat(",");
        args.done()?;
        let (first, x) = self.save("<comparison receiver>", x);
        let (second, y) = self.save("<comparison operand>", y);
        if let Some(op) = op {
            return Ok(sequence(first, sequence(second, self.binary(op, x, y)?)));
        }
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
        if name == "clone" {
            self.check_memory_method(name)?;
            return Ok(a);
        }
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
