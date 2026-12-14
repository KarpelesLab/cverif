//! Scalar Ord methods and the corresponding core::cmp functions.
use super::block_expr::sequence;
use super::expr::{INFER, integer};
use super::*;

impl<'a> Parser<'_, 'a> {
    pub(super) fn ordered_scalar(&self, ty: TypeId) -> bool {
        integer(ty)
            || matches!(ty, BOOL | RUST_CHAR)
            || self.names.types.is_wide(ty)
            || nonzero::base(ty).is_some()
            || nonzero::niche(self.prog, ty)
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
