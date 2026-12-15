//! Option and Result callbacks. Evaluate the receiver once, then all
//! argument expressions in order. Only the chosen callback runs.

use super::{block_expr::sequence, expr::expr, *};

/// Split the arguments of map_or_else. Each callback has at most one
/// parameter. Commas in blocks, calls or tuples belong to that callback.
fn first_callback<'a>(args: &mut Cursor<'a>) -> Result<Cursor<'a>> {
    let mut first = *args;
    while args.peek() != "," {
        if matches!(args.peek(), "(" | "[" | "{") {
            args.group(args.peek())?;
        } else {
            args.next()?;
        }
    }
    first.t = &first.t[..first.t.len() - args.t.len()];
    args.expect(",")?;
    Ok(first)
}

impl<'a> Parser<'_, 'a> {
    /// An eager method argument must run, even for unit. Do not assign
    /// a unit value to a temporary with storage.
    fn eager_argument(&mut self, arg: Expr) -> (Expr, Expr) {
        if tagged::unit(self.prog, arg.ty) {
            let unit = expr(arg.loc, arg.ty, EK::Const(0));
            (arg, unit)
        } else {
            self.save("<argument>", arg)
        }
    }

    /// The receiver has already been saved. Setup runs unconditionally,
    /// while the closure body (or the saved argument) belongs in one arm.
    fn value_or_call(&mut self, lazy: bool, mut args: Cursor<'a>, depth: usize) -> Result<(Expr, Expr)> {
        if lazy {
            let mut captures = vec![];
            let loc = args.loc();
            let call = self.callback(args, &mut captures)?;
            let setup = Self::capture_prefix(captures, expr(loc, VOID, EK::Const(0)))?;
            Ok((setup, self.invoke(call, vec![], depth)?))
        } else {
            let arg = self.parse_expr(&mut args, 1, depth + 1)?;
            args.eat(",");
            args.done()?;
            Ok(self.eager_argument(arg))
        }
    }

    /// Save the boolean before evaluating the argument. For then_some,
    /// the value itself is evaluated even when the boolean is false.
    pub(super) fn bool_option(&mut self, test: Expr, lazy: bool, args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let loc = test.loc;
        let (setup, test) = self.save("<condition>", test);
        let (init, value) = self.value_or_call(lazy, args, depth)?;
        let (some, none) = if infer::untyped(value.ty) {
            (
                expr(loc, expr::INFER_OPTION, EK::Cast(Box::new(value))),
                expr(loc, expr::INFER_OPTION, EK::Const(0)),
            )
        } else {
            let ty = value.ty;
            (
                self.make_option(loc, ty, Some(value))?,
                self.make_option(loc, ty, None)?,
            )
        };
        let result = self.branch(loc, test, some, none)?;
        Ok(sequence(setup, sequence(init, result)))
    }

    pub(super) fn option_result(&mut self, x: Expr, lazy: bool, args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let loc = x.loc;
        let (save, value, present) = self.unpack(x)?;
        let (init, error) = self.value_or_call(lazy, args, depth)?;
        let (ok, err) = if infer::untyped(error.ty) {
            // A surrounding Result annotation can supply the error width.
            (
                expr(loc, expr::INFER_RESULT, EK::Cast(Box::new(value))),
                expr(loc, expr::INFER_RESULT, EK::BitNot(Box::new(error))),
            )
        } else {
            let ty = tagged::result_type(self.prog, value.ty, error.ty)?;
            (self.make_result(ty, value, false)?, self.make_result(ty, error, true)?)
        };
        let choice = self.branch(loc, present, ok, err)?;
        Ok(sequence(save, sequence(init, choice)))
    }

    pub(super) fn map_default(&mut self, x: Expr, lazy: bool, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let loc = x.loc;
        let result = self.prog.rust_results.get(&x.ty).copied();
        let (save, value, flag) = self.unpack(x)?;
        let mut setup = vec![];
        let fallback = if lazy {
            let default = self.callback(first_callback(&mut args)?, &mut setup)?;
            let errors = result
                .map(|(_, err)| tagged::project(self.prog, value.clone(), err))
                .into_iter()
                .collect();
            self.invoke(default, errors, depth)?
        } else {
            let default = self.parse_expr(&mut args, 1, depth + 1)?;
            args.expect(",")?;
            default
        };
        let test = if result.is_some() {
            Self::boolean(loc, EK::LogNot(Box::new(flag)))
        } else {
            flag
        };
        let map = self.callback(args, &mut setup)?;
        let value = if let Some((ok, _)) = result {
            tagged::project(self.prog, value, ok)
        } else {
            value
        };
        let mapped = self.invoke(map, vec![value], depth)?;
        let out = if lazy {
            let choice = self.branch(loc, test, mapped, fallback)?;
            Self::capture_prefix(setup, choice)?
        } else {
            // Even on success a default expression can mutate a capture
            // or panic. Save it before constructing the map closure.
            let (mapped, fallback) = self.unify(mapped, fallback, expr::INFER)?;
            if self.prog.types.get(fallback.ty as usize).is_none() {
                return Err("expected a typed map_or default or result".into());
            }
            let (init, default) = self.eager_argument(fallback);
            let choice = self.branch(loc, test, mapped, default)?;
            sequence(init, Self::capture_prefix(setup, choice)?)
        };
        Ok(sequence(save, out))
    }

    pub(super) fn result_closure(&mut self, x: Expr, name: &str, args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let mut setup = vec![];
        let call = self.callback(args, &mut setup)?;
        self.result_callback(x, name, call, setup, depth)
    }

    pub(super) fn result_callback(
        &mut self,
        x: Expr,
        name: &str,
        call: closure::Callback<'a>,
        setup: Vec<Stmt>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = x.loc;
        let (ok, err) = self.prog.rust_results[&x.ty];
        let (save, value, failed) = self.unpack(x)?;
        let error = tagged::project(self.prog, value.clone(), err);
        let value = tagged::project(self.prog, value, ok);
        let on_error = matches!(name, "unwrap_or_else" | "is_err_and" | "map_err" | "or_else");
        let input = if on_error { error.clone() } else { value.clone() };
        let out = self.invoke(call, vec![input], depth)?;
        let (failure, success) = match name {
            "unwrap_or_else" => (self.resolve(out, ok)?, value),
            "is_ok_and" => (expr(loc, BOOL, EK::Const(0)), self.resolve(out, BOOL)?),
            "is_err_and" => (self.resolve(out, BOOL)?, expr(loc, BOOL, EK::Const(0))),
            "map" => {
                let ty = tagged::result_type(self.prog, out.ty, err)?;
                (self.make_result(ty, error, true)?, self.make_result(ty, out, false)?)
            }
            "map_err" => {
                let ty = tagged::result_type(self.prog, ok, out.ty)?;
                (self.make_result(ty, out, true)?, self.make_result(ty, value, false)?)
            }
            "and_then" => (expr(loc, expr::INFER_RESULT, EK::BitNot(Box::new(error))), out),
            "or_else" => (out, expr(loc, expr::INFER_RESULT, EK::Cast(Box::new(value)))),
            _ => return Err(format!("unsupported Rust Result callback '{name}'")),
        };
        let choice = self.branch(loc, failed, failure, success)?;
        Ok(sequence(save, Self::capture_prefix(setup, choice)?))
    }
}
