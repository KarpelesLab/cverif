//! Blocks, bindings, assignments and structured control flow.

use super::*;

fn returns(s: &Stmt) -> bool {
    match &s.kind {
        // The only switches we construct are exhaustive tail matches.
        SK::Return(_) | SK::Switch(..) => true,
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
        SK::Switch(x, body) | SK::While(x, body) => {
            check_order(prog, body)?;
            x
        }
        SK::For(None, Some(test), _, body) => {
            // Range step is a local increment.
            check_order(prog, body)?;
            test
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

    fn binding(&mut self, name: &str, value: Expr) -> SK {
        let var = self.locals.len() as u32;
        self.locals.push(Local {
            name: name.into(),
            ty: value.ty,
        });
        self.scope.push(var);
        SK::Init {
            var,
            zero: false,
            items: vec![(0, value)],
        }
    }

    /// A half-open integer range evaluates both bounds once, in order,
    /// even for an empty range. The iteration variable is immutable, and
    /// the step cannot overflow since it starts strictly below the end.
    fn range(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<SK> {
        let loc = c.loc();
        let name = c.ident()?;
        c.expect("in")?;
        let (lo, hi) = self.bounds(c)?;
        let ty = lo.ty;
        let start = self.scope.len();
        let id = self.locals.len() as u32;
        let a = Stmt {
            kind: self.binding(name, lo),
            loc,
        };
        let b = Stmt {
            kind: self.binding("<range end>", hi),
            loc,
        };
        let local = |i| Expr {
            kind: EK::Local(i),
            loc,
            ty,
        };
        let read = |i| Expr {
            kind: EK::Load(Box::new(local(i))),
            loc,
            ty,
        };
        let test = self.binary("<", read(id), read(id + 1))?;
        let prev = Expr {
            kind: EK::Prev,
            loc,
            ty,
        };
        let one = Expr {
            kind: EK::Const(1),
            loc,
            ty,
        };
        let next = Expr {
            kind: EK::Bin(BinOp::Add, Box::new(prev), Box::new(one)),
            loc,
            ty,
        };
        let step = Expr {
            kind: EK::AssignOp(Box::new(local(id)), Box::new(next), false),
            loc,
            ty,
        };
        let body = self.block(c.group("{")?, false, depth + 1)?;
        self.scope.truncate(start);
        let repeat = Stmt {
            kind: SK::For(None, Some(test), Some(step), Box::new(body)),
            loc,
        };
        Ok(SK::Block(vec![a, b, repeat]))
    }

    /// An exhaustive tail match on integer literals, with a final wildcard.
    /// Each arm returns so there is no C switch fallthrough, and we never
    /// put a Rust loop break under a switch.
    fn tail_match(&mut self, c: &mut Cursor<'a>) -> Result<SK> {
        let loc = c.loc();
        let test = self.value(c, None)?;
        if !self.prog.is_integer(test.ty) || test.ty == BOOL {
            return Err("expected an integer match".into());
        }
        let mut arms = c.group("{")?;
        c.done()?;
        let mut body = Vec::new();
        let mut values = std::collections::HashSet::new();
        loop {
            let at = arms.loc();
            let default = arms.eat("_");
            if default {
                body.push(Stmt {
                    kind: SK::Default,
                    loc: at,
                });
            } else {
                loop {
                    let n = super::expr::literal(arms.loc(), arms.next()?)?;
                    let n = self.resolve(n, test.ty)?;
                    let EK::Const(v) = n.kind else {
                        return Err("expected an integer pattern".into());
                    };
                    if v > u64::MAX >> (64 - self.prog.bits(test.ty)) || !values.insert(v) {
                        return Err("duplicate or out-of-range match pattern".into());
                    }
                    body.push(Stmt {
                        kind: SK::Case(v, v),
                        loc: n.loc,
                    });
                    if !arms.eat("|") {
                        break;
                    }
                }
            }
            arms.expect("=>")?;
            let value = self.value(&mut arms, Some(self.ret))?;
            body.push(Stmt {
                loc: value.loc,
                kind: SK::Return(Some(value)),
            });
            if default {
                arms.eat(",");
                arms.done()?;
                break;
            }
            arms.expect(",")?;
        }
        Ok(SK::Switch(
            test,
            Box::new(Stmt {
                kind: SK::Block(body),
                loc,
            }),
        ))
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
            return Ok(self.binding(name, value));
        }
        if c.eat("for") {
            return self.range(c, depth);
        }
        if tail && self.ret != VOID && c.eat("match") {
            return self.tail_match(c);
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
