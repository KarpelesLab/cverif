//! Consuming iterator methods, including short-circuiting predicates.

use super::*;

pub(super) fn assign(target: &Expr, value: Expr) -> Expr {
    let EK::Load(place) = &target.kind else { unreachable!() };
    expr(target.loc, target.ty, EK::Assign(place.clone(), Box::new(value)))
}

// A filter_map may itself produce a tuple. Preserve the same shape
// restriction as the enumerate and zip adapters.
fn lookup_pair(prog: &Program, ty: TypeId) -> bool {
    let Some(Type::Record(id)) = prog.types.get(ty as usize) else {
        return false;
    };
    let fields = &prog.records[*id as usize].fields;
    types::is_tuple(prog, ty) && fields.len() == 2 && fields.iter().all(|field| prog.is_scalar(field.ty))
}

fn slice_method(name: &str) -> bool {
    matches!(name, "is_sorted" | "is_sorted_by" | "is_sorted_by_key" | "contains") || search::method(name)
}

impl<'a> Parser<'_, 'a> {
    pub(in crate::rust) fn iterator_method(&self, ty: TypeId, c: Cursor<'a>) -> bool {
        let [dot, name, open, ..] = c.t else {
            return false;
        };
        dot.text == "."
            && ((matches!(name.text, "bytes" | "chars") && open.text == "(" && memory::is_str(self.prog, ty))
                || ((array_source_method(name.text, open.text) || open.text == "(" && slice_method(name.text))
                    && self.is_array(ty)))
    }

    pub(in crate::rust) fn iterator_terminal(&mut self, value: Expr, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        self.reduce(|parser, setup| {
            if c.t.get(1).is_some_and(|name| name.text == "chars") {
                return parser.chars_predicate(value, c, depth, setup);
            }
            let input = if c.t.get(1).is_some_and(|name| slice_method(name.text)) {
                let value = if memory::fixed(parser.prog, value.ty).is_some() {
                    parser.borrow(value)?
                } else {
                    value
                };
                let source = parser.iter_binding(setup, "<slice>", value);
                let (_, hi) = parser.array_parts(source.clone())?;
                (source, Item::SliceElement, hi, *c)
            } else {
                parser.array_receiver(value, *c, setup)?
            };
            parser.consume(input, c, depth, setup)
        })
    }

    pub(in crate::rust) fn range_terminal(
        &mut self,
        range: Cursor<'a>,
        c: &mut Cursor<'a>,
        depth: usize,
    ) -> Result<Option<Expr>> {
        if c.peek() != "." || range::operator(range)?.is_none() {
            return Ok(None);
        }
        self.reduce(|parser, setup| {
            let (lo, ty, hi, end) = parser.range_source(range, setup)?.ok_or("expected a range")?;
            end.done()?;
            parser.consume((lo, Item::Range(ty), hi, *c), c, depth, setup)
        })
        .map(Some)
    }

    fn reduce(&mut self, build: impl FnOnce(&mut Self, &mut Vec<Stmt>) -> Result<Expr>) -> Result<Expr> {
        if self.control.value_depth >= 24 {
            return Err("iterator expression nesting limit".into());
        }
        self.control.value_depth += 1;
        let start = self.scope.len();
        let mut setup = Vec::new();
        let result = build(self, &mut setup);
        self.scope.truncate(start);
        self.control.value_depth -= 1;
        Ok(self.control_value(setup, result?))
    }

    /// The supported chains can skip items without running user code.
    /// Select only inside the Some branch so an absent item never loads
    /// memory or computes a reversed position past an empty range.
    fn iter_lookup(
        &mut self,
        iter: Collection<'a>,
        name: &str,
        mut args: Cursor<'a>,
        setup: &mut Vec<Stmt>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = args.loc();
        let n = if matches!(name, "nth" | "nth_back") {
            let n = self.value_at(&mut args, Some(UINT), depth + 1)?;
            args.eat(",");
            self.iter_binding(setup, "<iterator lookup>", n)
        } else {
            expr(loc, UINT, EK::Const(0))
        };
        args.done()?;
        let present = self.binary("<", n.clone(), iter.len())?;
        let pos = iter.span.position(n);
        let value = iter.element(self, pos.clone(), false)?;
        if let Some(pair) = iter.pair {
            // Construct both fields only in the present arm. In particular,
            // a short zip must not read either input past the common end.
            let value = pair.tuple(self, pos, value)?;
            if !lookup_pair(self.prog, value.ty) {
                return Err("unsupported nested Rust iterator lookup".into());
            }
            let none = self.make_option(loc, value.ty, None)?;
            let some = self.make_option(loc, value.ty, Some(value))?;
            return self.branch(loc, present, some, none);
        }
        if self.prog.types.get(value.ty as usize).is_none()
            || !(self.prog.is_arith(value.ty) || memory::is_ref(self.prog, value.ty))
        {
            return Err("unsupported Rust iterator lookup item".into());
        }
        let empty = expr(loc, value.ty, EK::Const(0));
        let value = expr(
            loc,
            value.ty,
            EK::Cond(Box::new(present.clone()), Box::new(value), Box::new(empty)),
        );
        self.wrap_option(value, present)
    }

    /// Select an item from the stream after all filters and maps. This
    /// path visits skipped items too, preserving observable callback effects.
    fn select_item(
        &mut self,
        name: &str,
        mut args: Cursor<'a>,
        item: Expr,
        setup: &mut Vec<Stmt>,
        depth: usize,
    ) -> Result<(SK, Expr)> {
        let loc = item.loc;
        let stmt = |kind| Stmt { loc, kind };
        let ty = item.ty;
        let lookup = matches!(
            name,
            "next" | "next_back" | "nth" | "nth_back" | "last" | "find" | "rfind" | "find_map"
        );
        let pair = lookup && lookup_pair(self.prog, ty);
        if self.prog.types.get(ty as usize).is_none()
            || !(pair || self.prog.is_arith(ty) || memory::is_ref(self.prog, ty))
        {
            return Err("unsupported Rust iterator selection item".into());
        }
        let found = self.iter_binding(setup, "<found>", expr(loc, BOOL, EK::Const(0)));
        let empty = self.absent_payload(loc, ty);
        let best = self.iter_binding(setup, "<selected>", empty);
        let mut body = Vec::new();
        let item = self.iter_binding(&mut body, "<candidate>", item);
        let mut store = vec![
            stmt(SK::Expr(assign(&found, expr(loc, BOOL, EK::Const(1))))),
            stmt(SK::Expr(assign(&best, item.clone()))),
        ];
        match name {
            "reduce" => {
                let call = self.callback(args, setup)?;
                args.t = &[];
                let next = self.invoke(call, vec![best.clone(), item], depth)?;
                let next = self.resolve(next, ty)?;
                // The first accepted item seeds the accumulator, and the
                // reducer runs only for subsequent items.
                body.push(stmt(SK::If(
                    found.clone(),
                    Box::new(stmt(SK::Expr(assign(&best, next)))),
                    Some(Box::new(stmt(SK::Block(store)))),
                )));
            }
            "min" | "max" | "min_by" | "max_by" | "min_by_key" | "max_by_key" => {
                let (x, y) = if matches!(name, "min_by" | "max_by") {
                    // core::cmp compares the running selection with the new
                    // item, in that order. The comparator may have effects.
                    let call = self.callback(args, setup)?;
                    args.t = &[];
                    let current = self.item_reference(&best);
                    let candidate = self.item_reference(&item);
                    let order = self.invoke(call, vec![current, candidate], depth)?;
                    if order.ty != self.names.types.ordering {
                        return Err("expected an iterator comparator returning Ordering".into());
                    }
                    let equal = expr(loc, order.ty, EK::Const(0));
                    (order, equal)
                } else if matches!(name, "min_by_key" | "max_by_key") {
                    let call = self.callback(args, setup)?;
                    args.t = &[];
                    let arg = self.item_reference(&item);
                    let key = self.invoke(call, vec![arg], depth)?;
                    if !expr::integer(key.ty) && !matches!(key.ty, BOOL | RUST_CHAR) {
                        return Err("expected a typed integer, boolean or character ordering key".into());
                    }
                    // Compute each key once, even on the first item or a
                    // tie. Keep it alongside the item until both are replaced.
                    let empty = expr(loc, key.ty, EK::Const(0));
                    let saved = self.iter_binding(setup, "<best key>", empty);
                    let key = self.iter_binding(&mut body, "<current key>", key);
                    store.push(stmt(SK::Expr(assign(&saved, key.clone()))));
                    (saved, key)
                } else if memory::is_ref(self.prog, ty) {
                    (self.copy_item(best.clone(), false)?, self.copy_item(item, false)?)
                } else {
                    (best.clone(), item)
                };
                if !expr::integer(x.ty) && !matches!(x.ty, BOOL | RUST_CHAR) && x.ty != self.names.types.ordering {
                    return Err("unsupported iterator ordering".into());
                }
                // Rust min retains the first equal item, max the last.
                // Seed from the first item without running a comparator.
                let min = matches!(name, "min" | "min_by" | "min_by_key");
                let beats = self.binary(if min { ">" } else { "<=" }, x, y)?;
                let empty = Self::boolean(loc, EK::LogNot(Box::new(found.clone())));
                let better = self.binary("||", empty, beats)?;
                body.push(stmt(SK::If(better, Box::new(stmt(SK::Block(store))), None)));
            }
            "nth" | "nth_back" => {
                let n = self.value_at(&mut args, Some(UINT), depth + 1)?;
                args.eat(",");
                let n = self.iter_binding(setup, "<remaining>", n);
                let zero = expr(loc, UINT, EK::Const(0));
                let ready = self.binary("==", n.clone(), zero)?;
                store.push(stmt(SK::Break));
                body.push(stmt(SK::If(ready, Box::new(stmt(SK::Block(store))), None)));
                let next = offset(n.clone(), BinOp::Sub, expr(loc, UINT, EK::Const(1)));
                body.push(stmt(SK::Expr(assign(&n, next))));
            }
            _ => {
                body.extend(store);
                if name != "last" {
                    body.push(stmt(SK::Break));
                }
            }
        }
        args.done()?;
        Ok((SK::Block(body), self.wrap_option(best, found)?))
    }

    /// The first item seeds the pair. A failed comparison stops all
    /// further pulls, including any earlier map, filter or key callback.
    fn sorted(
        &mut self,
        compare: Option<closure::Callback<'a>>,
        slice: bool,
        item: Expr,
        setup: &mut Vec<Stmt>,
        depth: usize,
    ) -> Result<(SK, Expr)> {
        let loc = item.loc;
        let ty = item.ty;
        if self.prog.types.get(ty as usize).is_none() || !(self.prog.is_arith(ty) || memory::is_ref(self.prog, ty)) {
            return Err("expected scalar items or references for Rust sortedness".into());
        }
        let stmt = |kind| Stmt { loc, kind };
        let flag = |b| expr(loc, BOOL, EK::Const(u64::from(b)));
        let sorted = self.iter_binding(setup, "<sorted>", flag(true));
        let seen = self.iter_binding(setup, "<has previous>", flag(false));
        let empty = self.absent_payload(loc, ty);
        let prev = self.iter_binding(setup, "<previous>", empty);
        let mut body = Vec::new();
        let curr = self.iter_binding(&mut body, "<current>", item);
        let ordered = if let Some(call) = compare {
            // slice::is_sorted_by takes &T directly. Iterator::is_sorted_by
            // borrows each item, so a slice iterator instead passes &&T.
            let args = if slice {
                vec![prev.clone(), curr.clone()]
            } else {
                vec![self.item_reference(&prev), self.item_reference(&curr)]
            };
            let test = self.invoke(call, args, depth)?;
            self.resolve(test, BOOL)?
        } else {
            self.binary("<=", prev.clone(), curr.clone())?
        };
        let fails = Self::boolean(loc, EK::LogNot(Box::new(ordered)));
        let stop = self.binary("&&", seen.clone(), fails)?;
        let exit = stmt(SK::Block(vec![
            stmt(SK::Expr(assign(&sorted, flag(false)))),
            stmt(SK::Break),
        ]));
        body.push(stmt(SK::If(stop, Box::new(exit), None)));
        body.push(stmt(SK::Expr(assign(&prev, curr))));
        body.push(stmt(SK::Expr(assign(&seen, flag(true)))));
        Ok((SK::Block(body), sorted))
    }

    pub(super) fn iter_predicate(
        &mut self,
        loc: Loc,
        name: &str,
        mut args: Cursor<'a>,
        item: Expr,
        setup: &mut Vec<Stmt>,
        depth: usize,
    ) -> Result<(SK, Expr)> {
        let stmt = |kind| Stmt { loc, kind };
        let all = name == "all";
        let init = expr(loc, BOOL, EK::Const(u64::from(all)));
        let acc = self.iter_binding(setup, "<iterator result>", init);
        let cond = if name == "contains" {
            let value = self.copy_item(item, false)?;
            let needle = self.comparison_operand(&mut args, Some(value.ty), depth)?;
            args.eat(",");
            args.done()?;
            let needle = self.iter_binding(setup, "<needle>", needle);
            self.binary("==", value, needle)?
        } else {
            let call = self.callback(args, setup)?;
            let cond = self.invoke(call, vec![item], depth)?;
            self.resolve(cond, BOOL)?
        };
        let stop = if all {
            Self::boolean(loc, EK::LogNot(Box::new(cond)))
        } else {
            cond
        };
        let done = expr(loc, BOOL, EK::Const(u64::from(!all)));
        let body = stmt(SK::Block(vec![stmt(SK::Expr(assign(&acc, done))), stmt(SK::Break)]));
        Ok((SK::If(stop, Box::new(body), None), acc))
    }

    fn consume(
        &mut self,
        input: (Expr, Item, Expr, Cursor<'a>),
        c: &mut Cursor<'a>,
        depth: usize,
        setup: &mut Vec<Stmt>,
    ) -> Result<Expr> {
        let (mut iter, suffix) = self.adapters(input, setup, Pairing::Nested)?;
        *c = suffix;
        let loc = c.loc();
        let stmt = |kind| Stmt { loc, kind };
        c.expect(".")?;
        let name = c.ident()?;
        self.check_memory_method(name)?;
        let requested = if matches!(name, "sum" | "product") && c.eat("::") {
            c.expect("<")?;
            let ty = c.ty(self.prog, &self.names, self.module)?;
            c.eat(",");
            c.expect(">")?;
            Some(ty)
        } else {
            None
        };
        let mut args = c.group("(")?;
        if matches!(iter.item, Item::SliceElement) && search::method(name) {
            return self.slice_search(iter, name, args, setup, depth);
        }
        if name == "count" && iter.stages.is_empty() {
            // No callback can run on this chain.
            args.done()?;
            return Ok(iter.len());
        }
        // last() must run all intervening callbacks in forward order.
        if matches!(
            name,
            "rfold" | "try_rfold" | "rposition" | "rfind" | "next_back" | "nth_back"
        ) || name == "last" && iter.stages.is_empty()
        {
            if iter.stages.iter().any(transform::Transform::forward_only) {
                return Err("reverse consumption after a limited iterator callback".into());
            }
            iter.span.reversed = !iter.span.reversed;
        }
        if matches!(name, "next" | "next_back" | "nth" | "nth_back" | "last") && iter.stages.is_empty() {
            return self.iter_lookup(iter, name, args, setup, depth);
        }
        // Materialize a pair inside the loop only when user code might
        // run for skipped or rejected items.
        iter.materialize_pair();
        if name == "is_sorted_by_key" {
            // Each key is computed once, even for a singleton.
            iter.stages.push(transform::Transform::Map(self.callback(args, setup)?));
            args.t = &[];
        }
        if matches!(name, "find" | "rfind" | "find_map") {
            let call = self.callback(args, setup)?;
            iter.stages.push(if name == "find_map" {
                transform::Transform::FilterMap(call)
            } else {
                transform::Transform::Predicate(transform::Predicate::Filter, call)
            });
            args.t = &[];
        }
        let id = self.locals.len() as u32;
        let i = self.iter_binding(setup, "<iterator step>", expr(loc, UINT, EK::Const(0)));
        let test = self.binary("<", i.clone(), iter.len())?;
        let step = stmt::range_step(id, UINT, loc, false);
        let pos = iter.span.position(i.clone());
        let item = iter.element(self, pos.clone(), false)?;
        let filtered = iter.stages.iter().any(transform::Transform::filters);
        let mut actions = Vec::new();
        let stages = std::mem::take(&mut iter.stages);
        let mut iteration = Iteration {
            setup,
            body: &mut actions,
            depth,
            reversed: iter.span.reversed,
        };
        let item = self.apply_transforms(stages, pos, item, &mut iteration)?;
        let (body, result) = match name {
            "is_sorted" | "is_sorted_by" | "is_sorted_by_key" => {
                let compare = if name == "is_sorted_by" {
                    Some(self.callback(args, setup)?)
                } else {
                    args.done()?;
                    None
                };
                self.sorted(compare, matches!(iter.item, Item::SliceElement), item, setup, depth)?
            }
            "next" | "next_back" | "nth" | "nth_back" | "last" | "find" | "find_map" | "rfind" | "min" | "max"
            | "min_by" | "max_by" | "min_by_key" | "max_by_key" | "reduce" => {
                self.select_item(name, args, item, setup, depth)?
            }
            "count" => {
                args.done()?;
                let n = self.iter_binding(setup, "<iterator count>", expr(loc, UINT, EK::Const(0)));
                let next = offset(n.clone(), BinOp::Add, expr(loc, UINT, EK::Const(1)));
                (SK::Expr(assign(&n, next)), n)
            }
            "sum" | "product" => {
                args.done()?;
                let item = if memory::is_ref(self.prog, item.ty) {
                    self.copy_item(item, false)?
                } else {
                    item
                };
                let item = if let Some(ty) = requested {
                    self.resolve(item, ty)?
                } else {
                    item
                };
                if !expr::integer(item.ty) {
                    return Err("unsupported Rust iterator reduction type".into());
                }
                let product = name == "product";
                let init = expr(loc, item.ty, EK::Const(u64::from(product)));
                let acc = self.iter_binding(setup, "<iterator result>", init);
                let next = self.binary(if product { "*" } else { "+" }, acc.clone(), item)?;
                (SK::Expr(assign(&acc, next)), acc)
            }
            "try_fold" | "try_rfold" | "try_for_each" => self.try_fold(name, args, item, setup, depth)?,
            "fold" | "rfold" => {
                let init = self.parse_expr(&mut args, 1, depth + 1)?;
                args.expect(",")?;
                if self.prog.types.get(init.ty as usize).is_none() || !self.prog.is_arith(init.ty) {
                    return Err("fold requires a typed scalar initializer".into());
                }
                let acc = self.iter_binding(setup, "<iterator result>", init);
                let call = self.callback(args, setup)?;
                let next = self.invoke(call, vec![acc.clone(), item], depth)?;
                let next = self.resolve(next, acc.ty)?;
                (SK::Expr(assign(&acc, next)), acc)
            }
            "position" | "rposition" => {
                let found = self.iter_binding(setup, "<found>", expr(loc, BOOL, EK::Const(0)));
                let pos = self.iter_binding(setup, "<position>", expr(loc, UINT, EK::Const(0)));
                let call = self.callback(args, setup)?;
                let cond = self.invoke(call, vec![item], depth)?;
                let cond = self.resolve(cond, BOOL)?;
                // The returned position is in the original traversal order,
                // even when rposition starts searching at the back.
                let ordinal = if filtered {
                    if name == "rposition" {
                        return Err("rposition requires a known item count".into());
                    }
                    let n = self.iter_binding(setup, "<accepted count>", expr(loc, UINT, EK::Const(0)));
                    let ordinal = self.iter_binding(&mut actions, "<accepted position>", n.clone());
                    let next = offset(n.clone(), BinOp::Add, expr(loc, UINT, EK::Const(1)));
                    actions.push(stmt(SK::Expr(assign(&n, next))));
                    ordinal
                } else if name == "rposition" {
                    let last = offset(iter.len(), BinOp::Sub, expr(loc, UINT, EK::Const(1)));
                    offset(last, BinOp::Sub, i)
                } else {
                    i
                };
                let yes = expr(loc, BOOL, EK::Const(1));
                let body = stmt(SK::Block(vec![
                    stmt(SK::Expr(assign(&found, yes))),
                    stmt(SK::Expr(assign(&pos, ordinal))),
                    stmt(SK::Break),
                ]));
                (SK::If(cond, Box::new(body), None), self.wrap_option(pos, found)?)
            }
            "any" | "all" | "contains" => {
                if name == "contains" && !matches!(iter.item, Item::SliceElement) {
                    return Err("expected an array or slice for contains".into());
                }
                self.iter_predicate(loc, name, args, item, setup, depth)?
            }
            "for_each" => {
                let call = self.callback(args, setup)?;
                let body = self.invoke(call, vec![item], depth)?;
                if body.ty != VOID {
                    return Err("for_each closure must return unit".into());
                }
                (SK::Expr(body), expr(loc, VOID, EK::Const(0)))
            }
            _ => return Err(format!("unsupported consuming iterator method '{name}'")),
        };
        actions.push(stmt(body));
        setup.push(stmt(SK::For(
            None,
            Some(test),
            Some(step),
            Box::new(stmt(SK::Block(actions))),
        )));
        Ok(result)
    }
}
