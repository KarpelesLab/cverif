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
// when no two operands can have dependent effects. A call may also change
// a local variable that has been borrowed through a mutable reference.
fn check_order(prog: &Program, tree: &Stmt) -> Result<()> {
    use std::collections::HashSet;

    fn visit<'a>(tree: &'a Stmt, visitor: &mut impl FnMut(&'a Expr)) {
        match &tree.kind {
            SK::Block(stmts) => stmts.iter().for_each(|s| visit(s, visitor)),
            SK::Switch(x, body) | SK::While(x, body) | SK::For(None, Some(x), _, body) => {
                visitor(x);
                visit(body, visitor);
            }
            SK::If(x, yes, no) => {
                visitor(x);
                visit(yes, visitor);
                if let Some(no) = no {
                    visit(no, visitor);
                }
            }
            SK::Expr(x) | SK::Return(Some(x)) => visitor(x),
            SK::Init { items, .. } => items.iter().for_each(|(_, x)| visitor(x)),
            _ => {}
        }
    }

    fn local(mut place: &Expr) -> Option<u32> {
        while let EK::Member(parent, _) = &place.kind {
            place = parent;
        }
        match place.kind {
            EK::Local(id) => Some(id),
            _ => None,
        }
    }

    fn addresses(e: &Expr, borrowed: &mut HashSet<u32>) {
        if let EK::Addr(place) = &e.kind
            && let Some(id) = local(place)
        {
            borrowed.insert(id);
        }
        for x in e.children() {
            addresses(x, borrowed);
        }
    }

    fn effects(prog: &Program, borrowed: &HashSet<u32>, e: &Expr, reads: &mut bool, calls: &mut u32) {
        match &e.kind {
            // Volatile operations have a prescribed order like calls.
            EK::Deref(_) if prog.is_volatile(e.ty) => *calls += 1,
            EK::Deref(_) => *reads = true,
            EK::Load(lv) | EK::AssignOp(lv, ..) if local(lv).is_some_and(|i| borrowed.contains(&i)) => *reads = true,
            EK::Func(i) if !prog.funcs[*i as usize].name.starts_with("__builtin_") => *calls += 1,
            _ => {}
        }
        for x in e.children() {
            effects(prog, borrowed, x, reads, calls);
        }
    }

    let mut borrowed = HashSet::new();
    visit(tree, &mut |x| addresses(x, &mut borrowed));
    let mut result = Ok(());
    visit(tree, &mut |x| {
        let (mut reads, mut calls) = (false, 0);
        effects(prog, &borrowed, x, &mut reads, &mut calls);
        if calls > 1 || calls == 1 && reads {
            result = Err(format!("dependent effects in one expression on line {}", x.loc.line));
        }
    });
    result
}

/// The step edge runs after a continue too. Finish an inclusive range
/// at its last value, without having to represent MAX + 1.
pub(super) fn range_step(id: u32, ty: TypeId, loc: Loc, inclusive: bool) -> Expr {
    use super::expr::expr;
    let local = expr(loc, ty, EK::Local(id));
    let prev = expr(loc, ty, EK::Prev);
    let one = expr(loc, ty, EK::Const(1));
    let mut next = expr(loc, ty, EK::Bin(BinOp::Add, Box::new(prev.clone()), Box::new(one)));
    if inclusive {
        let end = expr(loc, ty, EK::Local(id + 1));
        let end = expr(loc, ty, EK::Load(Box::new(end)));
        let last = Parser::boolean(loc, EK::Bin(BinOp::Eq, Box::new(prev.clone()), Box::new(end)));
        let done = expr(loc, BOOL, EK::Local(id + 2));
        let yes = expr(loc, BOOL, EK::Const(1));
        let finish = expr(loc, BOOL, EK::Assign(Box::new(done), Box::new(yes)));
        let keep = expr(loc, ty, EK::Comma(Box::new(finish), Box::new(prev)));
        next = expr(loc, ty, EK::Cond(Box::new(last), Box::new(keep), Box::new(next)));
    }
    expr(loc, ty, EK::AssignOp(Box::new(local), Box::new(next), false))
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
        let mut tree = Stmt {
            kind: SK::Block(stmts),
            loc,
        };
        if depth == 0 {
            self.finish_numbers(&mut tree)?;
            if self
                .locals
                .iter()
                .any(|local| self.prog.types.get(local.ty as usize).is_none())
            {
                return Err("unresolved local type".into());
            }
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

    /// Determine how the loop obtains each item. Keep the data and length in
    /// one hidden binding, even if the source is reassigned during a loop.
    fn iterator(&mut self, mut src: Cursor<'a>, enumerate: bool, by_ref: bool) -> Result<(Expr, bool)> {
        fn take_method(src: &mut Cursor<'_>, name: &str) -> bool {
            if let [rest @ .., dot, method, open, close] = src.t
                && (dot.text, method.text, open.text, close.text) == (".", name, "(", ")")
            {
                src.t = rest;
                true
            } else {
                false
            }
        }

        if enumerate && !take_method(&mut src, "enumerate") {
            return Err("expected enumerate() for tuple loop binding".into());
        }
        let copied = take_method(&mut src, "copied");
        let iter = take_method(&mut src, "iter") || take_method(&mut src, "iter_mut");
        if iter && self.array_traits {
            return Err("possible trait method in Rust iterator".into());
        }
        if !iter && (copied || enumerate) {
            return Err("expected iter() or iter_mut()".into());
        }
        let mut value = self.value(&mut src, None)?;
        src.done()?;
        if !self.is_array(value.ty) {
            return Err("expected an array, slice or integer range".into());
        }
        if iter && super::memory::fixed(self.prog, value.ty).is_some() {
            value = self.borrow(value)?;
        }
        let refs = super::memory::fixed(self.prog, value.ty).is_none() && !copied;
        if by_ref && !refs {
            return Err("expected a reference item in Rust loop".into());
        }
        Ok((value, refs && !by_ref))
    }

    /// For both a range and a collection, evaluate the bounds once and use
    /// a private index. Use the CFG's step edge so continue advances once.
    fn for_loop(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<SK> {
        let loc = c.loc();
        let index_name = if c.eat("(") {
            c.eat("mut");
            let name = c.ident()?;
            c.expect(",")?;
            Some(name)
        } else {
            None
        };
        let by_ref = c.eat("&");
        c.eat("mut");
        let name = c.ident()?;
        if index_name.is_some() {
            c.eat(",");
            c.expect(")")?;
        }
        c.expect("in")?;

        let start = self.scope.len();
        let stmt = |kind| Stmt { kind, loc };
        let local = |i, ty| Expr {
            kind: EK::Local(i),
            loc,
            ty,
        };
        let read = |i, ty| Expr {
            kind: EK::Load(Box::new(local(i, ty))),
            loc,
            ty,
        };
        let mut setup = Vec::new();
        let mut scan = *c;
        while !matches!(scan.peek(), "" | "{" | ".." | "..=") {
            match scan.peek() {
                "(" | "[" => {
                    scan.group(scan.peek())?;
                }
                _ => {
                    scan.next()?;
                }
            }
        }
        let mut collection = None;
        let inclusive = scan.peek() == "..=";
        let (lo, hi) = if inclusive || scan.peek() == ".." {
            if by_ref || index_name.is_some() {
                return Err("expected a single integer range binding".into());
            }
            self.bounds(c, inclusive)?
        } else {
            let mut src = *c;
            src.t = &src.t[..src.t.len() - scan.t.len()];
            *c = scan;
            let (value, refs) = self.iterator(src, index_name.is_some(), by_ref)?;
            let src = read(self.locals.len() as u32, value.ty);
            setup.push(stmt(self.binding("<iterator>", value)));
            let (_, len) = self.array_parts(src.clone())?;
            collection = Some((src, refs));
            (
                Expr {
                    kind: EK::Const(0),
                    loc,
                    ty: UINT,
                },
                len,
            )
        };

        let ty = lo.ty;
        let id = self.locals.len() as u32;
        let mut body = Vec::new();
        setup.push(stmt(self.binding("<range start>", lo)));
        setup.push(stmt(self.binding("<range end>", hi)));
        let test = self.binary(if inclusive { "<=" } else { "<" }, read(id, ty), read(id + 1, ty))?;
        let test = if inclusive {
            setup.push(stmt(self.binding("<range done>", expr::expr(loc, BOOL, EK::Const(0)))));
            let more = Self::boolean(loc, EK::LogNot(Box::new(read(id + 2, BOOL))));
            self.binary("&&", more, test)?
        } else {
            test
        };
        let step = range_step(id, ty, loc, inclusive);

        if let Some(index_name) = index_name {
            body.push(stmt(self.binding(index_name, read(id, ty))));
        }
        let value = if let Some((src, refs)) = collection {
            let item = self.index(src, read(id, ty))?;
            if refs { self.borrow(item)? } else { item }
        } else {
            read(id, ty)
        };
        body.push(stmt(self.binding(name, value)));
        body.push(self.block(c.group("{")?, false, depth + 1)?);
        self.scope.truncate(start);
        setup.push(stmt(SK::For(
            None,
            Some(test),
            Some(step),
            Box::new(stmt(SK::Block(body))),
        )));
        Ok(SK::Block(setup))
    }

    fn tuple_binding(&mut self, c: &mut Cursor<'a>) -> Result<SK> {
        let loc = c.loc();
        let mut names = c.group("(")?;
        let mut bindings = Vec::new();
        while !names.t.is_empty() {
            names.eat("mut");
            bindings.push(names.ident()?);
            if !names.eat(",") {
                names.done()?;
            }
        }
        c.expect("=")?;
        let value = self.value(c, None)?;
        c.expect(";")?;
        if !types::is_tuple(self.prog, value.ty) {
            return Err("expected Rust tuple".into());
        }
        let ty = value.ty;
        let Type::Record(id) = *self.prog.ty(ty) else {
            unreachable!()
        };
        if self.prog.records[id as usize].fields.len() != bindings.len() {
            return Err("tuple pattern has different arity".into());
        }
        // Evaluate the RHS once, before any bindings shadow existing names.
        let var = self.locals.len() as u32;
        let mut stmts = vec![Stmt {
            loc,
            kind: self.binding("<tuple>", value),
        }];
        for (i, name) in bindings.into_iter().enumerate() {
            if name != "_" {
                let place = Expr {
                    loc,
                    ty,
                    kind: EK::Local(var),
                };
                let value = Expr {
                    loc,
                    ty,
                    kind: EK::Load(Box::new(place)),
                };
                let field = self.field(value, &i.to_string())?;
                stmts.push(Stmt {
                    loc,
                    kind: self.binding(name, field),
                });
            }
        }
        Ok(SK::Block(stmts))
    }

    fn statement(&mut self, c: &mut Cursor<'a>, tail: bool, depth: usize) -> Result<SK> {
        if c.eat(";") {
            return Ok(SK::Empty);
        }
        if c.eat("let") {
            if c.peek() == "(" {
                return self.tuple_binding(c);
            }
            c.eat("mut");
            let name = c.ident()?;
            let ty = if c.eat(":") {
                Some(if c.peek() == "Option" && c.t.get(1).is_some_and(|t| t.text == "<") {
                    self.option_annotation(c)?
                } else {
                    c.ty(self.prog, self.names, self.module)?
                })
            } else {
                None
            };
            c.expect("=")?;
            if ty.is_none() && closure::starts(*c) {
                return self.bind_closure(name, c);
            }
            let value = if ty.is_some() {
                self.value(c, ty)?
            } else {
                let value = self.parse_expr(c, 1, 0)?;
                let ty = value.ty;
                if infer::untyped(ty) || ty == VOID {
                    value
                } else {
                    self.resolve(value, ty)?
                }
            };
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
            return self.for_loop(c, depth);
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
                let (test, binding) = self.condition(c, 0)?;
                arms.push((test, binding, c.group("{")?));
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
            for (test, binding, body) in arms.into_iter().rev() {
                let loc = test.loc;
                let start = self.scope.len();
                self.scope.extend(binding);
                let yes = Box::new(self.block(body, tail, depth)?);
                self.scope.truncate(start);
                no = Some(Box::new(Stmt {
                    kind: SK::If(test, yes, no),
                    loc,
                }));
            }
            return Ok(no.unwrap().kind);
        }
        if c.eat("while") {
            let (test, binding) = self.condition(c, 0)?;
            let start = self.scope.len();
            self.scope.extend(binding);
            let body = self.block(c.group("{")?, false, depth + 1)?;
            self.scope.truncate(start);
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
            let EK::Load(mut lv) = left.kind else {
                return Err("unsupported assignment target".into());
            };
            let op = c.next()?;
            let shift = matches!(op, "<<=" | ">>=");
            let rhs = if shift || infer::untyped(lv.ty) {
                self.parse_expr(c, 1, 0)?
            } else {
                self.value(c, Some(lv.ty))?
            };
            if !shift && infer::untyped(lv.ty) && !infer::untyped(rhs.ty) {
                self.constrain(&mut lv, rhs.ty)?;
            }
            let ty = lv.ty;
            if !c.t.is_empty() {
                c.expect(";")?;
            }
            // Ordinary assignment and built-in compound assignment evaluate
            // the right operand before forming or reading the destination.
            // Sequence a call explicitly so its writes are visible there.
            fn calls(e: &Expr) -> bool {
                matches!(e.kind, EK::Call(..)) || e.children().into_iter().any(calls)
            }
            let (before, rhs) = if calls(&rhs) {
                let (save, read) = self.save("<rhs>", rhs);
                (Some(save), read)
            } else {
                (None, rhs)
            };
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
            let loc = saved.loc();
            let store = SK::Expr(Expr { kind, loc, ty });
            return Ok(if let Some(save) = before {
                SK::Block(vec![
                    Stmt {
                        loc,
                        kind: SK::Expr(save),
                    },
                    Stmt { loc, kind: store },
                ])
            } else {
                store
            });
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
