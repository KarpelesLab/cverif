//! A UTF-8 predicate consumes one scalar per iteration, advancing
//! the byte index by the width of that scalar.

use super::{terminal::assign, *};

impl<'a> Parser<'_, 'a> {
    pub(super) fn chars_predicate(
        &mut self,
        value: Expr,
        c: &mut Cursor<'a>,
        depth: usize,
        setup: &mut Vec<Stmt>,
    ) -> Result<Expr> {
        c.expect(".")?;
        c.expect("chars")?;
        self.check_memory_method("chars")?;
        c.group("(")?.done()?;
        let loc = c.loc();
        c.expect(".")?;
        let name = c.ident()?;
        self.check_memory_method(name)?;
        if !matches!(name, "any" | "all") {
            return Err(format!("unsupported Rust character iterator method '{name}'"));
        }
        let args = c.group("(")?;

        // Freeze the view before evaluating the closure argument. Its
        // captures can include a local that supplied the original view.
        self.prog.strict_aliasing_off = true;
        let text = self.iter_binding(setup, "<chars>", value);
        let (data, len) = self.array_parts(text)?;
        let index = self.iter_binding(setup, "<byte index>", expr(loc, UINT, EK::Const(0)));
        let more = self.binary("<", index.clone(), len.clone())?;
        let next = self.builtin(
            "__builtin_rust.bytes.utf8_next".into(),
            ULLONG,
            vec![data, len, index.clone()],
        );
        let mut actions = Vec::new();
        let decoded = self.iter_binding(&mut actions, "<decoded char>", next);
        // Unpack the private state without adding a user arithmetic
        // operation that would depend on the overflow-check profile.
        let shift = expr(loc, UINT, EK::Const(32));
        let high = expr(
            loc,
            ULLONG,
            EK::Bin(BinOp::Shr, Box::new(decoded.clone()), Box::new(shift)),
        );
        let step = assign(&index, expr::cast(high, UINT));
        let item = expr::cast(decoded, RUST_CHAR);
        let (body, result) = self.iter_predicate(loc, name, args, item, setup, depth)?;
        let stmt = |kind| Stmt { loc, kind };
        actions.push(stmt(body));
        actions.push(stmt(SK::Expr(step)));
        setup.push(stmt(SK::While(more, Box::new(stmt(SK::Block(actions))))));
        Ok(result)
    }
}
