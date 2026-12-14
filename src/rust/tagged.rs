//! Native Rust word-pair arguments and results. Only accept the concrete
//! scalar layouts modeled here. The execution IR keeps its own logical
//! fields (payload, tag) independently of the register order (tag, payload).
use super::expr::{cast, expr};
use super::*;

pub(crate) fn pair(p: &Program, ty: TypeId) -> bool {
    matches!(option::payload(p, ty), Some(UINT | INT)) || p.rust_results.contains_key(&ty)
}

pub(super) fn signature_type(
    c: &mut Cursor<'_>,
    prog: &mut Program,
    names: &Names,
    module: &str,
    c_abi: bool,
) -> Result<TypeId> {
    if matches!(c.peek(), "Option" | "Result") && c.t.get(1).is_some_and(|t| t.text == "<") {
        let name = c.ident()?;
        if c_abi || names.may_be_pattern(module, name) || names.option_shadows.contains(&modules::join(module, name)) {
            return Err(format!("expected an unshadowed native Rust {name}"));
        }
        c.expect("<")?;
        let inner = c.scalar_type(names, module)?;
        if name == "Result" {
            c.expect(",")?;
            let err = c.scalar_type(names, module)?;
            c.eat(",");
            c.expect(">")?;
            if !matches!(inner, UINT | INT) || !matches!(err, UINT | INT) {
                return Err("unsupported Rust Result representation".into());
            }
            if let Some((&ty, _)) = prog.rust_results.iter().find(|(_, pair)| **pair == (inner, err)) {
                return Ok(ty);
            }
            let ty = types::layout(
                prog,
                "<Rust Result>".into(),
                vec![("value".into(), inner), ("error".into(), BOOL)],
            )?;
            prog.rust_results.insert(ty, (inner, err));
            return Ok(ty);
        }
        c.eat(",");
        c.expect(">")?;
        let ty = option::option_type(prog, inner)?;
        if !pair(prog, ty) {
            return Err("unsupported Rust Option calling convention".into());
        }
        return Ok(ty);
    }
    c.ty(prog, names, module)
}

impl Parser<'_, '_> {
    /// A let-initializer ending in ? evaluates its operand once. Its
    /// unsuccessful path returns from the enclosing function immediately.
    pub(super) fn propagate(&mut self, name: &str, want: Option<TypeId>, value: Expr) -> Result<SK> {
        let loc = value.loc;
        let ty = value.ty;
        let (save, payload, flag) = self.unpack(value)?;
        let (failure, missing) = if let Some(&(_, err)) = self.prog.rust_results.get(&ty) {
            if !self.prog.rust_results.get(&self.ret).is_some_and(|&(_, to)| to == err) {
                return Err("Rust ? requires a supported error conversion".into());
            }
            (self.make_result(self.ret, cast(payload.clone(), err), true)?, flag)
        } else {
            let inner = option::payload(self.prog, self.ret).ok_or("expected an Option return type for ?")?;
            (
                self.make_option(loc, inner, None)?,
                Self::boolean(loc, EK::LogNot(Box::new(flag))),
            )
        };
        let exit = Stmt {
            loc,
            kind: SK::Return(Some(failure)),
        };
        let mut stmts = vec![
            Stmt {
                loc,
                kind: SK::Expr(save),
            },
            Stmt {
                loc,
                kind: SK::If(missing, Box::new(exit), None),
            },
        ];
        if name != "_" {
            let ty = want.unwrap_or(payload.ty);
            let payload = self.resolve(payload, ty)?;
            stmts.push(Stmt {
                loc,
                kind: self.binding(name, payload),
            });
        }
        Ok(SK::Block(stmts))
    }
}

impl Parser<'_, '_> {
    pub(super) fn make_result(&mut self, ty: TypeId, x: Expr, error: bool) -> Result<Expr> {
        let &(ok, err) = self.prog.rust_results.get(&ty).ok_or("expected a Result type")?;
        let loc = x.loc;
        let value = self.resolve(x, if error { err } else { ok })?;
        let flag = expr(loc, BOOL, EK::Const(u64::from(error)));
        Ok(self.aggregate(loc, ty, vec![(0, cast(value, ok)), (4, flag)]))
    }

    pub(super) fn result_method(&mut self, x: Expr, name: &str, arg: Option<Expr>) -> Result<Expr> {
        let (ok, err) = self.prog.rust_results[&x.ty];
        let loc = x.loc;
        let (save, payload, failed) = self.unpack(x)?;
        let passed = Self::boolean(loc, EK::LogNot(Box::new(failed.clone())));
        let result = match (name, arg) {
            ("is_ok", None) => passed,
            ("is_err", None) => failed,
            ("ok", None) => self.wrap_option(payload, passed)?,
            ("err", None) => self.wrap_option(cast(payload, err), failed)?,
            ("unwrap", None) => self.builtin("__builtin_rust.unwrap".into(), ok, vec![payload, passed]),
            ("unwrap_err", None) => self.builtin("__builtin_rust.unwrap".into(), err, vec![cast(payload, err), failed]),
            ("unwrap_or", Some(fallback)) => {
                let v = self.resolve(fallback, ok)?;
                self.builtin("__builtin_rust.unwrap_or".into(), ok, vec![payload, passed, v])
            }
            _ => return Err(format!("unsupported Rust Result method '{name}'")),
        };
        Ok(expr(loc, result.ty, EK::Comma(Box::new(save), Box::new(result))))
    }
}
