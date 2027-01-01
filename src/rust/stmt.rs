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

/// The step edge runs after a continue too. Finish an inclusive range
/// at its last value, without having to represent MAX + 1.
pub(super) fn range_step(id: u32, ty: TypeId, loc: Loc, inclusive: bool) -> Expr {
    use super::expr::expr;
    let local = expr(loc, ty, EK::Local(id));
    let prev = expr(loc, ty, EK::Prev);
    let one = expr(loc, ty, EK::Const(1));
    let mut next = expr(loc, ty, EK::Bin(BinOp::Add, Box::new(prev.clone()), Box::new(one)));
    if ty == RUST_CHAR {
        // Rust Step for char skips the UTF-16 surrogate interval.
        let before = expr(loc, ty, EK::Const(0xd7ff));
        let after = expr(loc, ty, EK::Const(0xe000));
        let skip = Parser::boolean(loc, EK::Bin(BinOp::Eq, Box::new(prev.clone()), Box::new(before)));
        next = expr(loc, ty, EK::Cond(Box::new(skip), Box::new(after), Box::new(next)));
    }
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

/// A semicolon after the entire expression discards its result outside
/// the block. A semicolon on its last statement drops that value inside.
#[derive(Clone, Copy)]
pub(super) enum BlockTail {
    Return,
    Unit,
    Discard,
}

impl BlockTail {
    fn statement(tail: bool) -> Self {
        if tail { Self::Return } else { Self::Unit }
    }

    fn after_block(rest: &Cursor<'_>, tail: bool) -> Self {
        if rest.peek() == ";" {
            Self::Discard
        } else {
            Self::statement(tail && rest.t.is_empty())
        }
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn block(&mut self, c: Cursor<'a>, tail: bool, depth: usize) -> Result<Stmt> {
        self.block_body(c, BlockTail::statement(tail), depth, None)
    }

    /// Read what is a scope for temporaries in every edition: the body of
    /// an `if` or of a loop, an `else` block, the body of a `match` arm, a
    /// statement. A temporary of its last expression lives no longer than
    /// it, so only what is declared from here on can be dropped between the
    /// two places an edition drops that temporary at (`tail_temporary`).
    pub(super) fn temporary_scope<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        let outer = std::mem::replace(&mut self.control.tail_scope, self.locals.len());
        let result = read(self);
        self.control.tail_scope = outer;
        result
    }

    /// A temporary with a destructor in the last expression of a block,
    /// one that has no `;` after it. From Rust 2024 on it is dropped at the
    /// end of that expression, before the variables of the block, and this
    /// is the order the block is read with. Before, it is dropped at the
    /// end of the enclosing scope for temporaries: after the variables of
    /// the block, and of each block around it that this one is the last
    /// expression of (rustc 1.101 prints `local temp` for Rust 2021 and
    /// `temp local` for Rust 2024, also where an arm of the `match`
    /// returns). The two orders are the same program only where no such
    /// variable has a destructor. `moved`: a variable the temporary took
    /// the value of.
    pub(super) fn tail_temporary(&self, moved: Option<u32>) -> Result<()> {
        let edition = self.names.edition;
        if edition.tokens.is_some_and(|year| year >= 2024) {
            return Ok(());
        }
        let between = |&&id: &&u32| {
            id as usize >= self.control.tail_scope
                && Some(id) != moved
                && drops::needs_drop(self.prog, &self.names, self.locals[id as usize].ty)
        };
        let Some(&id) = self.scope.iter().find(between) else {
            return Ok(());
        };
        let name = macros::spelling(&self.locals[id as usize].name);
        Err(match edition.tokens {
            Some(year) => format!(
                "a temporary of the last expression of a block is dropped after '{name}' in Rust {year}, an order \
                 that is not read"
            ),
            None => format!(
                "a temporary of the last expression of a block is dropped before '{name}' from Rust 2024 on and \
                 after it before, {}",
                edition.untold()
            ),
        })
    }

    pub(super) fn block_body(
        &mut self,
        mut c: Cursor<'a>,
        end: BlockTail,
        depth: usize,
        binding: Option<Stmt>,
    ) -> Result<Stmt> {
        if depth > 48 {
            return Err("block nesting limit".into());
        }
        let loc = c.loc();
        let start = self.scope.len();
        let items = self.enter_block_items(c)?;
        // Include an arm's binding in the block's cleanup order before
        // a discarded tail moves its result out of the arm.
        let mut stmts = Vec::new();
        stmts.extend(binding);
        while !c.t.is_empty() {
            let loc = c.loc();
            let kind = self
                .block_statement(&mut c, end, depth, Some(&mut stmts))
                .map_err(|why| {
                    if depth == 0 {
                        format!("line {}: {why}", loc.line)
                    } else {
                        why
                    }
                })?;
            stmts.push(Stmt { kind, loc });
        }
        self.restore_block_items(items);
        self.scope.truncate(start);
        let mut tree = Stmt {
            kind: SK::Block(stmts),
            loc,
        };
        if depth == 0 {
            // Inspect the tail before type inference converts never
            // expressions to statements with no result.
            if self.control.nonreturning && !block_expr::jumps(&tree) {
                return Err("expected a diverging Rust body for an uninhabited result".into());
            }
            self.finish_futures(&mut tree)?;
            self.finish_numbers(&mut tree)?;
            self.finish_control()?;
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
            self.elaborate_drops(&mut tree)?;
        }
        Ok(tree)
    }

    pub(super) fn binding(&mut self, name: &str, value: Expr) -> SK {
        let var = self.locals.len() as u32;
        if !self.names.associated.bounds.is_empty()
            && let Some(param) = self.generic_receiver(&value).map(str::to_owned)
            && let Some(calls) = &mut self.generics
        {
            calls.receivers.insert(var, param);
        }
        if let Some(shape) = self.inferred_array(&value) {
            self.inferred_arrays.insert(var, shape);
        }
        self.locals.push(Local {
            name: name.into(),
            ty: value.ty,
        });
        self.scope.push(var);
        // The name participates in shadowing. Unit has one possible
        // value and needs no storage, but its initializer still runs.
        if tagged::unit(self.prog, value.ty) {
            return SK::Expr(value);
        }
        SK::Init {
            var,
            zero: false,
            items: vec![(0, value)],
        }
    }

    /// For both a range and a collection, evaluate the bounds once and use
    /// a private index. Use the CFG's step edge so continue advances once.
    fn for_loop(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<SK> {
        let loc = c.loc();
        let first = if c.eat("(") {
            let by_ref = c.eat("&");
            c.eat("mut");
            let name = c.binding_name()?;
            c.expect(",")?;
            Some((name, by_ref))
        } else {
            None
        };
        let mut pattern = *c;
        let by_ref = c.eat("&");
        let nested = first.is_some() && !by_ref && c.peek() == "(";
        let (name, by_ref, array_pattern) = if nested {
            c.group("(")?;
            pattern.t = &pattern.t[..pattern.t.len() - c.t.len()];
            ("<pair pattern>", false, Some(pattern))
        } else if first.is_none() && c.peek() == "[" {
            c.group("[")?;
            pattern.t = &pattern.t[..pattern.t.len() - c.t.len()];
            // Pass the reference intact. The pattern decides whether
            // the fields are borrowed ([x, y]) or copied (&[x, y]).
            ("<array pattern>", false, Some(pattern))
        } else {
            c.eat("mut");
            (c.binding_name()?, by_ref, None)
        };
        if first.is_some() {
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
            // A braced const argument such as array_windows::<{ N + 1 }>()
            // belongs to the iterator expression, before the loop body.
            if let [path, open, brace, ..] = scan.t
                && (path.text, open.text, brace.text) == ("::", "<", "{")
            {
                scan.next()?;
                scan.next()?;
                scan.group("{")?;
                continue;
            }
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
            if by_ref || first.is_some() {
                return Err("expected a single integer range binding".into());
            }
            self.bounds(c, inclusive)?
        } else {
            let mut src = *c;
            src.t = &src.t[..src.t.len() - scan.t.len()];
            *c = scan;
            let iter = self.loop_iterator(src, &mut setup)?;
            // Always parse the full body below, including all type and
            // trait checks. This only annotates the loop's private bound.
            let mut look = *c;
            let body = look.group("{")?;
            let len = match first {
                Some((left, false)) if !by_ref && !nested => iter.copy_bound(self, left, name, body),
                _ => None,
            }
            .unwrap_or_else(|| iter.len());
            collection = Some(iter);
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

        let value = if let Some(iter) = collection {
            let (left, item) = iter.items(
                self,
                read(id, ty),
                (first.map(|(_, r)| r), by_ref),
                &mut setup,
                &mut body,
                depth + 1,
            )?;
            if let (Some((name, _)), Some(left)) = (first, left) {
                // A mapper after the inner zip may have reduced the pair
                // to one scalar. Match the value after the callbacks.
                if nested != types::is_tuple(self.prog, item.ty) {
                    return Err("expected a nested Rust zip and matching pair pattern".into());
                }
                body.push(stmt(self.binding(name, left)));
            }
            item
        } else {
            read(id, ty)
        };
        let binding = if let Some(pat) = array_pattern {
            if !nested
                && (!memory::is_ref(self.prog, value.ty)
                    || !memory::numeric_array(self.prog, self.prog.pointee(value.ty).unwrap()))
            {
                return Err("expected a borrowed numeric Rust array in a loop pattern".into());
            }
            self.bind_pattern(pat, value, false)?
        } else {
            self.binding(name, value)
        };
        body.push(stmt(binding));
        body.push(self.ordinary_loop_body(c.group("{")?, depth + 1)?);
        self.scope.truncate(start);
        setup.push(stmt(SK::For(
            None,
            Some(test),
            Some(step),
            Box::new(stmt(SK::Block(body))),
        )));
        Ok(SK::Block(setup))
    }

    pub(super) fn local_type(&mut self, c: &mut Cursor<'_>) -> Result<TypeId> {
        if let Some(view) = cstr::reference(c, self.prog, &self.names, self.module)? {
            self.core_paths = true;
            return Ok(view);
        }
        let mut path = *c;
        if let Ok(name) = methods::qualified(&mut path, &self.names, self.module) {
            match self.names.standard_item(&name) {
                Some("task::Poll") => {
                    *c = path;
                    return self.poll_annotation(c);
                }
                Some("option::Option") => {
                    self.core_paths = true;
                    *c = path;
                    return self.option_argument(c, false);
                }
                Some("result::Result") => {
                    self.core_paths = true;
                    return tagged::signature_type(c, self.prog, &self.names, self.module, false);
                }
                _ => {}
            }
        }
        if c.peek() == "Option" && c.t.get(1).is_some_and(|t| t.text == "<") {
            self.option_annotation(c)
        } else if c.peek() == "(" {
            // A local tuple needs no register layout, including when a
            // closure destructures an annotated tuple of references.
            let mut fields = c.group("(")?;
            if fields.t.is_empty() {
                return Ok(VOID);
            }
            let mut parts = Vec::new();
            while !fields.t.is_empty() {
                let ty = fields.ty(self.prog, &self.names, self.module)?;
                if !self.prog.is_scalar(ty) {
                    return Err("expected a scalar Rust tuple field".into());
                }
                parts.push(ty);
                if !fields.eat(",") {
                    fields.done()?;
                }
            }
            if parts.len() < 2 {
                return Err("expected multiple Rust tuple fields".into());
            }
            types::tuple_type(self.prog, parts)
        } else if c.peek() == "Result" && self.unshadowed_prelude("Result") {
            tagged::signature_type(c, self.prog, &self.names, self.module, false)
        } else {
            c.ty(self.prog, &self.names, self.module)
        }
    }

    // Rust lexes a closing angle adjacent to the initializer as >=
    // or >>=, e.g. let x:Option<u8>=None. Separate the equals only in a
    // type annotation, preserving comparisons and shifts inside groups.
    fn binding_type(&mut self, c: &mut Cursor<'_>) -> Result<(TypeId, bool)> {
        let mut scan = *c;
        while !matches!(scan.peek(), "=" | ";" | "") {
            match scan.peek() {
                ">=" | ">>=" => {
                    let mut tokens = c.t[..c.t.len() - scan.t.len() + 1].to_vec();
                    tokens.last_mut().unwrap().text = scan.next()?.strip_suffix('=').unwrap();
                    let mut annotation = Cursor::new(&tokens, c.file);
                    let ty = self.local_type(&mut annotation)?;
                    annotation.done()?;
                    *c = scan;
                    return Ok((ty, true));
                }
                "(" | "[" | "{" => {
                    scan.group(scan.peek())?;
                }
                _ => {
                    scan.next()?;
                }
            }
        }
        Ok((self.local_type(c)?, false))
    }

    pub(super) fn return_statement(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<SK> {
        let loc = c.loc();
        let expected = self.return_type();
        let value = if matches!(c.peek(), "" | ";" | ",") {
            if expected.is_some_and(|ty| ty != VOID) {
                return Err("missing Rust return value".into());
            }
            None
        } else if let Some(ty) = expected {
            Some(self.typed_value(c, Some(self.result_type(ty, false)), depth)?)
        } else {
            Some(self.parse_expr(c, 1, depth)?)
        };
        self.return_to_caller(loc, value)
    }

    pub(super) fn let_else(&mut self, c: &mut Cursor<'a>, test: Expr, bindings: Vec<u32>, depth: usize) -> Result<SK> {
        c.expect("else")?;
        let failure = self.block(c.group("{")?, false, depth + 1)?;
        c.expect(";")?;
        // The pattern names are invisible in the else block. Reaching
        // the next statement requires successful initialization.
        if !block_expr::jumps(&failure) {
            return Err("expected a diverging Rust let-else block".into());
        }
        self.scope.extend(bindings);
        let missing = Self::boolean(test.loc, EK::LogNot(Box::new(test)));
        Ok(SK::If(missing, Box::new(failure), None))
    }

    pub(super) fn statement(&mut self, c: &mut Cursor<'a>, tail: bool, depth: usize) -> Result<SK> {
        self.block_statement(c, BlockTail::statement(tail), depth, None)
    }

    fn block_statement(
        &mut self,
        c: &mut Cursor<'a>,
        end: BlockTail,
        depth: usize,
        prefix: Option<&mut Vec<Stmt>>,
    ) -> Result<SK> {
        let tail = matches!(end, BlockTail::Return);
        c.skip_lints()?;
        if c.eat(";") {
            return Ok(SK::Empty);
        }
        if types::block_type(*c)? || constant::block_function(*c) {
            // enter_block_items has registered the complete declaration.
            c.item()?;
            return Ok(SK::Empty);
        }
        if c.eat("use") {
            // enter_block_items parsed and checked the full use tree.
            while !c.eat(";") {
                if c.peek() == "{" {
                    c.group("{")?;
                } else {
                    c.next()?;
                }
            }
            return Ok(SK::Empty);
        }
        if constant::block_item(c)?.is_some() {
            return Ok(SK::Empty);
        }
        let mut scan = *c;
        if scan.eat("let")
            && (matches!(scan.peek(), "Some" | "None" | "Ok" | "Err")
                || self.standard_pattern(&mut scan).is_some()
                || self.poll_pattern(&mut scan).is_some()
                || self.variant_path(&mut scan).is_some())
        {
            let condition = self.statement_condition(c, 0)?;
            let loc = condition.test.loc;
            let branch = self.let_else(c, condition.test, condition.bindings, depth)?;
            if let Some(active) = condition.active {
                // After a diverging else the guard lives in the enclosing
                // block, just like a guard introduced by an ordinary let.
                let prefix = prefix.ok_or("Rust guard let-else requires a statement block")?;
                prefix.extend(condition.setup);
                prefix.push(Stmt { loc, kind: branch });
                return Ok(active.kind);
            }
            return Ok(branch);
        }
        if c.eat("let") {
            if destructure::starts(*c) {
                return self.destructure(c, depth);
            }
            let mutable = c.eat("mut");
            let name = c.binding_name()?;
            if !mutable && let Some(init) = self.bind_owned_length(name, c)? {
                return Ok(init);
            }
            let (ty, joint, spelling) = if c.eat(":") {
                let mut annotation = *c;
                let (ty, joint) = self.binding_type(c)?;
                annotation.t = &annotation.t[..annotation.t.len() - c.t.len()];
                (Some(ty), joint, (!joint).then_some(annotation))
            } else {
                (None, false, None)
            };
            if let Some(ty @ (UINT | INT)) = ty
                && !joint
                && c.eat(";")
            {
                // Rust checks definite initialization. An asm output can
                // perform the first write to this local.
                let id = self.locals.len() as u32;
                self.locals.push(Local { name: name.into(), ty });
                self.scope.push(id);
                return Ok(SK::Empty);
            }
            if !joint {
                c.expect("=")?;
            }
            if ty.is_none()
                && let Some(init) = self.bind_future(name, c, depth)?
            {
                return Ok(init);
            }
            if ty.is_none() && closure::starts(*c) {
                return self.bind_closure(name, c);
            }
            let value = if let Some(ty) = ty {
                self.typed_value(c, Some(generic::Expected::binding(ty, spelling)), 0)?
            } else {
                let value = self.parse_expr(c, 1, 0)?;
                let ty = value.ty;
                // A later replace call can constrain an empty option.
                if infer::untyped(ty)
                    || ty == expr::INFER_OPTION && matches!(value.kind, EK::Const(0))
                    || ty == VOID
                    || infer::deferred_local(ty)
                {
                    value
                } else {
                    self.resolve(value, ty)?
                }
            };
            c.expect(";")?;
            if name == "_" {
                return Ok(SK::Expr(value));
            }
            if (memory::slice_elem(self.prog, value.ty).is_some() || string::byte_view(self.prog, value.ty))
                && let Some(calls) = &mut self.generics
                && let Some(source) = spelling
                    .map(generic::Spelling::Written)
                    .or_else(|| calls.spelling(self.prog, &value))
            {
                calls.slices.insert(self.locals.len() as u32, source);
            }
            return Ok(self.binding(name, value));
        }
        if labels::starts(*c) && c.t.get(2).is_some_and(|t| matches!(t.text, "for" | "while")) {
            return self.named_statement(c, depth);
        }
        if c.eat("for") {
            return self.for_loop(c, depth);
        }
        if c.eat("return") {
            let kind = self.return_statement(c, 0)?;
            if !c.t.is_empty() {
                c.expect(";")?;
            }
            return Ok(kind);
        }
        if c.peek() == "if" {
            let mut arms = Vec::new();
            let other = loop {
                c.expect("if")?;
                let condition = self.statement_condition(c, 0)?;
                arms.push((condition, c.group("{")?));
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
            let end = if other.is_some() {
                BlockTail::after_block(c, tail)
            } else {
                BlockTail::Unit
            };
            let depth = depth + arms.len();
            let mut no = other
                .map(|b| self.temporary_scope(|p| p.block_body(b, end, depth, None).map(Box::new)))
                .transpose()?;
            for (condition, body) in arms.into_iter().rev() {
                let loc = condition.test.loc;
                let start = self.scope.len();
                self.scope.extend(condition.bindings);
                let yes = self.temporary_scope(|p| p.block_body(body, end, depth, condition.active))?;
                self.scope.truncate(start);
                let branch = Stmt {
                    kind: SK::If(condition.test, Box::new(yes), no),
                    loc,
                };
                no = Some(Box::new(match condition.setup {
                    Some(init) => Stmt {
                        kind: SK::Block(vec![init, branch]),
                        loc,
                    },
                    None => branch,
                }));
            }
            return Ok(no.unwrap().kind);
        }
        if c.peek() == "loop" {
            let mut after = *c;
            after.next()?;
            let body = after.group("{")?;
            // A loop value used by another operator is an ordinary operand.
            if !after.t.is_empty() && expr::precedence(after.peek()) == 0 {
                let (stmt, value) = self.loop_body(body, depth)?;
                if value.is_some_and(|v| v.ty != expr::NEVER) && after.peek() != ";" {
                    return Err("unused Rust loop result".into());
                }
                *c = after;
                return Ok(stmt.kind);
            }
            if after.t.is_empty() && (!tail || self.ret == VOID) {
                *c = after;
                return Ok(self.loop_body(body, depth)?.0.kind);
            }
        }
        if c.eat("while") {
            let condition = self.statement_condition(c, 0)?;
            let start = self.scope.len();
            self.scope.extend(condition.bindings);
            let body = self.ordinary_loop_body(c.group("{")?, depth + 1)?;
            self.scope.truncate(start);
            if let Some(active) = condition.active {
                // Each evaluation of slot.take() introduces a fresh owner.
                // Leave the loop before binding it on the None path.
                let loc = condition.test.loc;
                let missing = Self::boolean(loc, EK::LogNot(Box::new(condition.test)));
                let exit = Stmt { loc, kind: SK::Break };
                let mut steps = Vec::new();
                steps.extend(condition.setup);
                steps.push(Stmt {
                    loc,
                    kind: SK::If(missing, Box::new(exit), None),
                });
                steps.push(active);
                steps.push(body);
                let iteration = Stmt {
                    loc,
                    kind: SK::Block(steps),
                };
                return Ok(SK::While(expr::expr(loc, BOOL, EK::Const(1)), Box::new(iteration)));
            }
            return Ok(SK::While(condition.test, Box::new(body)));
        }
        if c.eat("break") {
            let kind = self.loop_break(c, 0)?;
            if !c.t.is_empty() {
                c.expect(";")?;
            }
            return Ok(kind);
        }
        if c.eat("continue") {
            let kind = self.loop_continue(c)?;
            if !c.t.is_empty() {
                c.expect(";")?;
            }
            return Ok(kind);
        }
        if matches!(c.peek(), "unsafe" | "{") {
            let mut after = *c;
            after.eat("unsafe");
            let group = after.group("{")?;
            // A postfix method or ? applies to the block's value.
            if !matches!(after.peek(), "." | "?") {
                *c = after;
                let end = BlockTail::after_block(c, tail);
                // A block that something follows is a statement. One that
                // ends the block around it is the last expression of that
                // block: its own last expression has the scope of that one.
                let body = if c.t.is_empty() {
                    self.block_body(group, end, depth + 1, None)
                } else {
                    self.temporary_scope(|p| p.block_body(group, end, depth + 1, None))
                };
                return Ok(body?.kind);
            }
        }
        // Only a final expression without a semicolon returns from the function.
        let saved = *c;
        let left = if c.peek() == "match" && !self.names.destructors.is_empty() {
            let input = self.match_input(c, 0)?;
            if let Some(inner) = option::payload(self.prog, input.test.ty)
                && self.names.destructors.contains_key(&inner)
            {
                if matches!(c.peek(), "." | "?" | "as") {
                    return Err("unsupported use of a Rust guard match value".into());
                }
                let end = BlockTail::after_block(c, tail && self.ret != VOID);
                // With nothing after it, not even `;`, the match is the
                // last expression of the block.
                let last = c.t.is_empty();
                c.eat(";");
                return self.guard_match(input, inner, end, last, depth);
            }
            let value = self.match_value(input, 0)?;
            self.expression_tail(c, (saved, value), 1, 0, None, tail.then_some(self.ret))?
        } else if tail && let Some(literal) = self.expected_array(c, self.ret, 0, true)? {
            literal
        } else if tail && let Some(record) = self.contextual_record(c, self.ret, 0, true)? {
            record
        } else {
            self.expression(c, 1, 0, None, tail.then(|| self.result_type(self.ret, true)))?
        };
        if Self::assignment_op(c) {
            return self.assignment(c, left, saved.loc());
        }
        if tail && c.t.is_empty() && self.ret != VOID {
            return Ok(SK::Return(Some(self.resolve(left, self.ret)?)));
        }
        if drops::needs_drop(self.prog, &self.names, left.ty) {
            if c.t.is_empty() {
                if !matches!(end, BlockTail::Discard) {
                    return Err("unsupported guard-valued Rust block tail".into());
                }
                // Move the result out first. Its cleanup as a temporary must
                // follow all locals left behind, even for a bare local tail.
                let body = std::mem::take(prefix.ok_or("missing Rust guard block")?);
                let ty = left.ty;
                let value = self.resolve(left, ty)?;
                return Ok(SK::Expr(self.guard_block(body, value)));
            }
            // A path statement `g;` consumes g immediately, just like
            // `drop(g);`. The wildcard binding `let _ = g;` does not.
            if matches!(&left.kind, EK::Load(place) if matches!(place.kind, EK::Local(_))) && c.eat(";") {
                return Ok(SK::Expr(self.consume_value(left, false)?));
            }
        }
        let block_statement = labels::starts(saved) || matches!(saved.peek(), "match" | "const");
        if !c.t.is_empty() && !(block_statement && left.ty == VOID && c.peek() != ";") {
            c.expect(";")?;
        }
        if matches!(left.ty, VOID | expr::NEVER) {
            return Ok(SK::Expr(left));
        }
        let ty = left.ty;
        Ok(SK::Expr(self.resolve(left, ty)?))
    }

    fn assignment_op(c: &Cursor<'_>) -> bool {
        matches!(
            c.peek(),
            "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "^=" | "|=" | "&=" | "<<=" | ">>="
        )
    }

    /// In a closure or value block a final assignment has type ().
    /// Lower it just as in a statement, then discard the stored value.
    pub(super) fn tail_value(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let loc = c.loc();
        let left = self.parse_expr(c, 1, depth)?;
        if !Self::assignment_op(c) {
            return Ok(left);
        }
        let kind = self.assignment(c, left, loc)?;
        Self::capture_prefix(vec![Stmt { loc, kind }], expr::expr(loc, VOID, EK::Const(0)))
    }

    fn assignment(&mut self, c: &mut Cursor<'a>, left: Expr, loc: Loc) -> Result<SK> {
        // An overloaded compound assignment is a method call. Evaluate
        // the destination's address once before the RHS. The operator
        // body reads and writes that place through its mutable receiver.
        if self.names.types.is_struct(left.ty)
            && let Some(op) = operators::assignment(c.peek())
        {
            c.next()?;
            let receiver = self.borrow(left)?;
            let right = self.parse_expr(c, 1, 0)?;
            if !c.t.is_empty() {
                c.expect(";")?;
            }
            return Ok(SK::Expr(self.operator_call(op, receiver, Some(right))?));
        }
        let EK::Load(mut lv) = left.kind else {
            return Err("unsupported assignment target".into());
        };
        let op = c.next()?;
        if op == "=" && lv.ty == expr::INFER_ARRAY {
            let rhs = self.parse_expr(c, 1, 0)?;
            if !c.t.is_empty() {
                c.expect(";")?;
            }
            let store = expr::expr(lv.loc, expr::INFER_ARRAY, EK::Assign(lv, Box::new(rhs)));
            return Ok(SK::Expr(store));
        }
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
        if self.names.types.variant_count.contains_key(&ty) && !matches!(lv.kind, EK::Local(_)) {
            if op != "=" {
                return Err("compound assignment to a Rust enum".into());
            }
            return self.variant_store(*lv, rhs);
        }
        // Ordinary assignment and built-in compound assignment evaluate
        // the right operand before forming or reading the destination.
        // A call in the destination index may itself change the RHS.
        let rhs = if shift && rhs.ty == super::expr::INFER {
            self.resolve(rhs, INT)?
        } else {
            rhs
        };
        let wide_place = op != "=" && self.names.types.is_wide(ty) && matches!(lv.kind, EK::Deref(_));
        // Drop elaboration saves a replacement value before destroying
        // the destination. Keep its ownership transfer visible there.
        let guard = op == "=" && drops::needs_drop(self.prog, &self.names, ty);
        let (mut before, rhs) = if !guard && (wide_place || self.effects(&rhs) || self.effects(&lv)) {
            let (save, read) = self.save("<rhs>", rhs);
            (Some(save), read)
        } else {
            (None, rhs)
        };
        let kind = if op == "=" {
            EK::Assign(lv, Box::new(rhs))
        } else if self.names.types.is_wide(ty) {
            // A scalar compound assignment asks the executor to load
            // EK::Prev as a single term. A 128-bit value needs both
            // limbs. Snapshot a computed address once, after the RHS.
            match &mut lv.kind {
                EK::Local(_) => {}
                EK::Deref(ptr) => {
                    let (save, read) = self.save("<wide destination>", *ptr.clone());
                    before = Some(block_expr::sequence(before.unwrap(), save));
                    **ptr = read;
                }
                _ => return Err("unsupported 128-bit assignment target".into()),
            }
            let prev = expr::expr(lv.loc, ty, EK::Load(lv.clone()));
            let value = self.binary(&op[..op.len() - 1], prev, rhs)?;
            EK::Assign(lv, Box::new(value))
        } else {
            let prev = Expr {
                kind: EK::Prev,
                loc: lv.loc,
                ty: lv.ty,
            };
            let value = self.binary(&op[..op.len() - 1], prev, rhs)?;
            EK::AssignOp(lv, Box::new(value), false)
        };
        let store = SK::Expr(Expr { kind, loc, ty });
        Ok(if let Some(save) = before {
            SK::Block(vec![
                Stmt {
                    loc,
                    kind: SK::Expr(save),
                },
                Stmt { loc, kind: store },
            ])
        } else {
            store
        })
    }
}
