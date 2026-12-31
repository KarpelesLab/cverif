//! Lazy single-item transformations. A rejected item follows the loop's
//! continue edge, so no later callback receives it.

use super::{terminal::assign, *};

pub(super) enum Transform<'a> {
    Pair(Box<Pair<'a>>),
    Zip(Box<zip::Mapped<'a>>),
    Map(closure::Callback<'a>),
    FilterMap(closure::Callback<'a>),
    MapWhile(closure::Callback<'a>),
    Predicate(Predicate, closure::Callback<'a>),
    Copy(bool),
    // A step_by starts with no skipped items. Each yielded item
    // resets the counter to stride - 1.
    Skip { remaining: Expr, repeat: Option<Expr> },
    Take(Expr),
    Advance(Expr),
}

pub(super) enum Predicate {
    Filter,
    Inspect,
    TakeWhile,
    SkipWhile(Expr),
}

impl<'a> Transform<'a> {
    pub(super) fn filters(&self) -> bool {
        !matches!(
            self,
            Self::Pair(_) | Self::Zip(_) | Self::Map(_) | Self::Copy(_) | Self::Predicate(Predicate::Inspect, _)
        )
    }

    pub(super) fn forward_only(&self) -> bool {
        matches!(
            self,
            Self::Skip { .. }
                | Self::Take(_)
                | Self::Advance(_)
                | Self::MapWhile(_)
                | Self::Predicate(Predicate::TakeWhile | Predicate::SkipWhile(_), _)
        )
    }

    // Constructing the private pair does not itself have an effect.
    // If the pair is an input to another zip, keep the discard check
    // from the two callbacks that supplied its fields.
    pub(super) fn paired_item(
        self,
        parser: &mut Parser<'_, 'a>,
        pos: Expr,
        item: Expr,
        iter: &mut Iteration<'_>,
    ) -> Result<(Expr, bool)> {
        let (tuple, pure) = match self {
            Self::Zip(zip) => zip.tuple(parser, pos, item, iter)?,
            Self::Pair(pair) => (pair.tuple(parser, pos, item)?, true),
            _ => unreachable!(),
        };
        Ok((parser.iter_binding(iter.body, "<iterator pair>", tuple), pure))
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn transforms(
        &mut self,
        suffix: &mut Cursor<'a>,
        setup: &mut Vec<Stmt>,
        span: &mut Span,
        pairing: Pairing,
        pair: &mut Option<Pair<'a>>,
        stages: &mut Vec<Transform<'a>>,
    ) -> Result<()> {
        let mut allow_pair = pairing != Pairing::Single && pair.is_none() && stages.is_empty();
        while let [dot, name, ..] = suffix.t {
            if dot.text != "."
                || !matches!(
                    name.text,
                    "map"
                        | "filter"
                        | "filter_map"
                        | "inspect"
                        | "rev"
                        | "enumerate"
                        | "zip"
                        | "copied"
                        | "cloned"
                        | "map_while"
                        | "skip_while"
                        | "take_while"
                        | "skip"
                        | "step_by"
                        | "take"
                )
            {
                break;
            }
            if stages.len() >= 32 {
                return Err("iterator callback limit".into());
            }
            suffix.next()?;
            let name = suffix.ident()?;
            self.check_memory_method(name)?;
            let mut args = suffix.group("(")?;
            if !matches!(name, "rev" | "take" | "skip" | "step_by")
                && let Some(value) = pair.take()
            {
                stages.push(Transform::Pair(Box::new(value)));
            }
            let stage = match name {
                "zip" => {
                    if !allow_pair {
                        return Err("unsupported nested iterator pair".into());
                    }
                    allow_pair = false;
                    *pair = self.zip_input(args, setup, span, stages, pairing == Pairing::Nested)?;
                    continue;
                }
                "enumerate" => {
                    args.done()?;
                    if !allow_pair {
                        return Err("unsupported nested iterator pair".into());
                    }
                    allow_pair = false;
                    if !stages.iter().any(Transform::filters) {
                        *pair = Some(Pair::Enumerate(span.clone()));
                        continue;
                    }
                    // Increment after the predicates but before any subsequent
                    // skip or continue. The loop sees this item's zero-based index.
                    let loc = args.loc();
                    let n = self.iter_binding(setup, "<accepted count>", expr(loc, UINT, EK::Const(0)));
                    *pair = Some(Pair::Counted(offset(
                        n.clone(),
                        BinOp::Sub,
                        expr(loc, UINT, EK::Const(1)),
                    )));
                    Transform::Advance(n)
                }
                "map" => Transform::Map(self.callback(args, setup)?),
                "filter_map" => Transform::FilterMap(self.callback(args, setup)?),
                "map_while" => Transform::MapWhile(self.callback(args, setup)?),
                "filter" | "inspect" | "take_while" | "skip_while" => {
                    let behavior = match name {
                        "filter" => Predicate::Filter,
                        "inspect" => Predicate::Inspect,
                        "take_while" => Predicate::TakeWhile,
                        _ => {
                            let yes = expr(args.loc(), BOOL, EK::Const(1));
                            Predicate::SkipWhile(self.iter_binding(setup, "<skipping>", yes))
                        }
                    };
                    Transform::Predicate(behavior, self.callback(args, setup)?)
                }
                "skip" | "take" | "step_by" => {
                    let n = self.value(&mut args, Some(UINT))?;
                    args.eat(",");
                    args.done()?;
                    let n = self.iter_binding(setup, "<iterator count>", n);
                    match name {
                        "step_by" => {
                            self.nonzero(&n, setup)?;
                            let zero = expr(n.loc, UINT, EK::Const(0));
                            let one = expr(n.loc, UINT, EK::Const(1));
                            Transform::Skip {
                                remaining: self.iter_binding(setup, "<remaining items>", zero),
                                repeat: Some(offset(n, BinOp::Sub, one)),
                            }
                        }
                        "skip" => Transform::Skip {
                            remaining: n,
                            repeat: None,
                        },
                        _ => Transform::Take(n),
                    }
                }
                "rev" => {
                    args.done()?;
                    if stages.iter().any(Transform::forward_only) {
                        return Err("reversing a limited iterator after callbacks".into());
                    }
                    span.reversed = !span.reversed;
                    continue;
                }
                "copied" | "cloned" => {
                    args.done()?;
                    Transform::Copy(name == "cloned")
                }
                _ => unreachable!(),
            };
            stages.push(stage);
        }
        Ok(())
    }

    pub(super) fn copy_item(&mut self, item: Expr, cloned: bool) -> Result<Expr> {
        if !memory::is_ref(self.prog, item.ty) {
            return Err("expected a reference iterator item".into());
        }
        let ty = self.prog.pointee(item.ty).unwrap();
        if cloned {
            self.check_clone(ty)?;
        }
        if !self.prog.is_arith(ty) || self.prog.is_atomic(ty) {
            return Err("unsupported iterator copy".into());
        }
        self.prog.strict_aliasing_off = true;
        let place = expr(item.loc, ty, EK::Deref(Box::new(item)));
        Ok(expr(place.loc, ty, EK::Load(Box::new(place))))
    }

    /// Predicates and key selectors borrow the saved item. For a slice
    /// iterator this means a reference to the reference in the item slot.
    pub(super) fn item_reference(&mut self, item: &Expr) -> Expr {
        let EK::Load(place) = &item.kind else { unreachable!() };
        self.prog.strict_aliasing_off = true;
        expr(item.loc, memory::reference(self.prog, item.ty), EK::Addr(place.clone()))
    }

    pub(super) fn apply_transforms(
        &mut self,
        stages: Vec<Transform<'a>>,
        pos: Expr,
        mut item: Expr,
        iter: &mut Iteration<'_>,
    ) -> Result<Expr> {
        let depth = iter.depth;
        let loc = item.loc;
        let stmt = |kind| Stmt { loc, kind };
        let unless = |test: Expr, jump: SK| {
            let missing = Self::boolean(loc, EK::LogNot(Box::new(test)));
            stmt(SK::If(missing, Box::new(stmt(jump)), None))
        };
        let decrement = |n: &Expr| {
            let left = offset(n.clone(), BinOp::Sub, expr(loc, UINT, EK::Const(1)));
            stmt(SK::Expr(assign(n, left)))
        };
        // An exhausted take must not pull another item from any earlier
        // adapter, including a mapper or predicate with side effects.
        for stage in &stages {
            if let Transform::Take(n) = stage {
                let done = self.binary("==", n.clone(), expr(loc, UINT, EK::Const(0)))?;
                iter.body.push(stmt(SK::If(done, Box::new(stmt(SK::Break)), None)));
            }
        }
        for stage in stages {
            let stop = matches!(stage, Transform::MapWhile(_));
            match stage {
                Transform::Zip(_) | Transform::Pair(_) => {
                    item = stage.paired_item(self, pos.clone(), item, iter)?.0;
                }
                Transform::Map(call) => {
                    let value = self.invoke(call, vec![item], depth)?;
                    if self.prog.types.get(value.ty as usize).is_none() || !self.prog.is_scalar(value.ty) {
                        return Err("map requires a typed scalar result".into());
                    }
                    // Preserve the mapper's effects even if count() or the
                    // body of the loop ignores the value.
                    item = self.iter_binding(iter.body, "<mapped item>", value);
                }
                Transform::FilterMap(call) | Transform::MapWhile(call) => {
                    let option = self.invoke(call, vec![item], depth)?;
                    let (save, value, flag) = self.unpack(option)?;
                    iter.body.push(stmt(SK::Expr(save)));
                    iter.body
                        .push(unless(flag, if stop { SK::Break } else { SK::Continue }));
                    item = value;
                }
                Transform::Predicate(behavior, call) => {
                    if self.prog.types.get(item.ty as usize).is_none()
                        || !(self.prog.is_scalar(item.ty)
                            || types::is_tuple(self.prog, item.ty) && call.destructures_borrowed_pair())
                    {
                        return Err("expected a scalar or destructured pair for an iterator predicate".into());
                    }
                    item = self.iter_binding(iter.body, "<predicate item>", item);
                    let arg = self.item_reference(&item);
                    let value = self.invoke(call, vec![arg], depth)?;
                    match behavior {
                        Predicate::Filter => iter.body.push(unless(self.resolve(value, BOOL)?, SK::Continue)),
                        Predicate::TakeWhile => iter.body.push(unless(self.resolve(value, BOOL)?, SK::Break)),
                        Predicate::SkipWhile(skipping) => {
                            let test = self.binary("&&", skipping.clone(), value)?;
                            iter.body.push(stmt(SK::If(test, Box::new(stmt(SK::Continue)), None)));
                            iter.body
                                .push(stmt(SK::Expr(assign(&skipping, expr(loc, BOOL, EK::Const(0))))));
                        }
                        Predicate::Inspect if value.ty == VOID => iter.body.push(stmt(SK::Expr(value))),
                        Predicate::Inspect => return Err("inspect closure must return unit".into()),
                    }
                }
                Transform::Copy(cloned) => item = self.copy_item(item, cloned)?,
                Transform::Take(n) => iter.body.push(decrement(&n)),
                Transform::Advance(n) => {
                    let next = offset(n.clone(), BinOp::Add, expr(loc, UINT, EK::Const(1)));
                    iter.body.push(stmt(SK::Expr(assign(&n, next))));
                }
                Transform::Skip { remaining, repeat } => {
                    let skip = self.binary("!=", remaining.clone(), expr(loc, UINT, EK::Const(0)))?;
                    let next = stmt(SK::Block(vec![decrement(&remaining), stmt(SK::Continue)]));
                    iter.body.push(stmt(SK::If(skip, Box::new(next), None)));
                    if let Some(n) = repeat {
                        iter.body.push(stmt(SK::Expr(assign(&remaining, n))));
                    }
                }
            }
        }
        Ok(item)
    }
}
