//! Blocks, bindings, assignments and structured control flow.

use super::*;

fn returns(s: &Stmt) -> bool {
    match &s.kind {
        SK::Return(_) => true,
        SK::Block(b) => b.last().is_some_and(returns),
        SK::If(_, a, Some(b)) => returns(a) && returns(b),
        _ => false,
    }
}

// Rust fixes evaluation order. Only use the shared unordered operand model
// when no two operands can have dependent effects. Locals never escape and
// compiler builtins here are pure. Separate statements are always sequenced.
fn check_order(prog: &Program, tree: &Stmt) -> Result<()> {
    fn effects(prog: &Program, e: &Expr, reads: &mut bool, calls: &mut u32) {
        match &e.kind {
            EK::Deref(_) => *reads = true,
            EK::Func(i) if !prog.funcs[*i as usize].name.starts_with("__builtin_") => *calls += 1,
            _ => {}
        }
        for x in e.children() {
            effects(prog, x, reads, calls);
        }
    }
    let x = match &tree.kind {
        SK::Block(stmts) => return stmts.iter().try_for_each(|s| check_order(prog, s)),
        SK::While(x, body) => {
            check_order(prog, body)?;
            x
        }
        SK::If(x, yes, no) => {
            check_order(prog, yes)?;
            if let Some(no) = no {
                check_order(prog, no)?;
            }
            x
        }
        SK::Expr(x) | SK::Return(Some(x)) => x,
        SK::Init { items, .. } => &items[0].1,
        _ => return Ok(()),
    };
    let (mut reads, mut calls) = (false, 0);
    effects(prog, x, &mut reads, &mut calls);
    if calls > 1 || calls == 1 && reads {
        return Err(format!("dependent effects in one expression on line {}", x.loc.line));
    }
    Ok(())
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn block(&mut self, mut c: Cursor<'a>, tail: bool, depth: usize) -> Result<Stmt> {
        if depth > 48 {
            return Err("block nesting limit".into());
        }
        let loc = c.loc();
        let start = self.scope.len();
        let mut stmts = Vec::new();
        while !c.t.is_empty() {
            let loc = c.loc();
            let kind = self.statement(&mut c, tail, depth).map_err(|why| {
                if depth == 0 {
                    format!("line {}: {why}", loc.line)
                } else {
                    why
                }
            })?;
            stmts.push(Stmt { kind, loc });
        }
        self.scope.truncate(start);
        let tree = Stmt {
            kind: SK::Block(stmts),
            loc,
        };
        if depth == 0 {
            if self.ret != VOID && !returns(&tree) {
                return Err("expected a Rust return value on every path".into());
            }
            check_order(self.prog, &tree)?;
        }
        Ok(tree)
    }

    fn statement(&mut self, c: &mut Cursor<'a>, tail: bool, depth: usize) -> Result<SK> {
        if c.eat(";") {
            return Ok(SK::Empty);
        }
        if c.eat("let") {
            c.eat("mut");
            let name = c.ident()?;
            let ty = if c.eat(":") { Some(c.ty(self.prog)?) } else { None };
            c.expect("=")?;
            let value = self.value(c, ty)?;
            c.expect(";")?;
            if name == "_" {
                return Ok(SK::Expr(value));
            }
            if value.ty == VOID {
                return Err("binding a unit value".into());
            }
            let var = self.locals.len() as u32;
            self.locals.push(Local {
                name: name.into(),
                ty: value.ty,
            });
            self.scope.push(var);
            return Ok(SK::Init {
                var,
                zero: false,
                items: vec![(0, value)],
            });
        }
        if c.eat("return") {
            let x = if c.t.is_empty() || c.peek() == ";" {
                if self.ret != VOID {
                    return Err("missing Rust return value".into());
                }
                None
            } else {
                Some(self.value(c, Some(self.ret))?)
            };
            if !c.t.is_empty() {
                c.expect(";")?;
            }
            return Ok(SK::Return(x));
        }
        if c.peek() == "if" {
            let mut arms = Vec::new();
            let other = loop {
                c.expect("if")?;
                let test = self.value(c, Some(BOOL))?;
                arms.push((test, c.group("{")?));
                if arms.len() + depth > 48 {
                    return Err("too many nested branches".into());
                }
                if !c.eat("else") {
                    break None;
                }
                if c.peek() != "if" {
                    break Some(c.group("{")?);
                }
            };
            let tail = tail && c.t.is_empty() && other.is_some();
            let depth = depth + arms.len();
            let mut no = other.map(|b| self.block(b, tail, depth).map(Box::new)).transpose()?;
            for (test, body) in arms.into_iter().rev() {
                let loc = test.loc;
                let yes = Box::new(self.block(body, tail, depth)?);
                no = Some(Box::new(Stmt {
                    kind: SK::If(test, yes, no),
                    loc,
                }));
            }
            return Ok(no.unwrap().kind);
        }
        if c.eat("while") {
            let test = self.value(c, Some(BOOL))?;
            let body = self.block(c.group("{")?, false, depth + 1)?;
            return Ok(SK::While(test, Box::new(body)));
        }
        if c.peek() == "break" || c.peek() == "continue" {
            let is_break = c.next()? == "break";
            if !c.t.is_empty() {
                c.expect(";")?;
            }
            return Ok(if is_break { SK::Break } else { SK::Continue });
        }
        if c.eat("unsafe") || c.peek() == "{" {
            let group = c.group("{")?;
            return Ok(self.block(group, tail && c.t.is_empty(), depth + 1)?.kind);
        }
        // Only a final expression without a semicolon returns from the function.
        let saved = *c;
        let left = self.parse_expr(c, 1, 0)?;
        if matches!(
            c.peek(),
            "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "^=" | "|=" | "&=" | "<<=" | ">>="
        ) {
            let EK::Load(lv) = left.kind else {
                return Err("unsupported assignment target".into());
            };
            let op = c.next()?;
            let rhs = if op == "<<=" || op == ">>=" {
                self.parse_expr(c, 1, 0)?
            } else {
                self.value(c, Some(lv.ty))?
            };
            if !c.t.is_empty() {
                c.expect(";")?;
            }
            let kind = if op == "=" {
                EK::Assign(lv, Box::new(rhs))
            } else {
                let prev = Expr {
                    kind: EK::Prev,
                    loc: lv.loc,
                    ty: lv.ty,
                };
                let value = self.binary(&op[..op.len() - 1], prev, rhs)?;
                EK::AssignOp(lv, Box::new(value), false)
            };
            return Ok(SK::Expr(Expr {
                kind,
                loc: saved.loc(),
                ty: left.ty,
            }));
        }
        if tail && c.t.is_empty() && self.ret != VOID {
            return Ok(SK::Return(Some(self.resolve(left, self.ret)?)));
        }
        if !c.t.is_empty() {
            c.expect(";")?;
        }
        if left.ty == VOID {
            return Ok(SK::Expr(left));
        }
        let ty = left.ty;
        Ok(SK::Expr(self.resolve(left, ty)?))
    }
}
