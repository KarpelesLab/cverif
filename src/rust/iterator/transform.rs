//! Lazy single-item transformations. A rejected item follows the loop's
//! continue edge, so no later callback receives it.

use super::*;

pub(super) enum Transform<'a> {
    Map(closure::Closure<'a>),
    FilterMap(closure::Closure<'a>),
    Filter(closure::Closure<'a>),
    Inspect(closure::Closure<'a>),
    Copy(bool),
}

impl Transform<'_> {
    pub(super) fn filters(&self) -> bool {
        matches!(self, Self::Filter(_) | Self::FilterMap(_))
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn transforms(
        &mut self,
        suffix: &mut Cursor<'a>,
        setup: &mut Vec<Stmt>,
        span: &mut Span,
    ) -> Result<Vec<Transform<'a>>> {
        let mut stages = Vec::new();
        while let [dot, name, ..] = suffix.t {
            if dot.text != "."
                || !matches!(
                    name.text,
                    "map" | "filter" | "filter_map" | "inspect" | "rev" | "copied" | "cloned"
                )
            {
                break;
            }
            if stages.len() >= 32 {
                return Err("iterator callback limit".into());
            }
            suffix.next()?;
            let name = suffix.ident()?;
            let args = suffix.group("(")?;
            let stage = match name {
                "map" => Transform::Map(self.callback(args, setup)?),
                "filter" => Transform::Filter(self.callback(args, setup)?),
                "filter_map" => Transform::FilterMap(self.callback(args, setup)?),
                "inspect" => Transform::Inspect(self.callback(args, setup)?),
                "rev" => {
                    args.done()?;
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
        Ok(stages)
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

    pub(super) fn apply_transforms(
        &mut self,
        stages: Vec<Transform<'a>>,
        mut item: Expr,
        body: &mut Vec<Stmt>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = item.loc;
        let stmt = |kind| Stmt { loc, kind };
        let skip = |test: Expr| {
            let missing = Self::boolean(loc, EK::LogNot(Box::new(test)));
            stmt(SK::If(missing, Box::new(stmt(SK::Continue)), None))
        };
        for stage in stages {
            let filter = matches!(stage, Transform::Filter(_));
            match stage {
                Transform::Map(call) => {
                    let value = self.invoke(call, vec![item], depth)?;
                    if self.prog.types.get(value.ty as usize).is_none() || !self.prog.is_scalar(value.ty) {
                        return Err("map requires a typed scalar result".into());
                    }
                    // Preserve the mapper's effects even if count() or the
                    // body of the loop ignores the value.
                    item = self.iter_binding(body, "<mapped item>", value);
                }
                Transform::FilterMap(call) => {
                    let option = self.invoke(call, vec![item], depth)?;
                    let (save, value, flag) = self.unpack(option)?;
                    body.push(stmt(SK::Expr(save)));
                    body.push(skip(flag));
                    item = value;
                }
                Transform::Filter(call) | Transform::Inspect(call) => {
                    if self.prog.types.get(item.ty as usize).is_none() || !self.prog.is_scalar(item.ty) {
                        return Err("expected a scalar item for an iterator predicate".into());
                    }
                    item = self.iter_binding(body, "<predicate item>", item);
                    let EK::Load(place) = &item.kind else { unreachable!() };
                    // filter and inspect borrow the item. For a slice iter
                    // this points to the saved reference, not its pointee.
                    self.prog.strict_aliasing_off = true;
                    let arg = expr(loc, memory::reference(self.prog, item.ty), EK::Addr(place.clone()));
                    let value = self.invoke(call, vec![arg], depth)?;
                    if filter {
                        body.push(skip(self.resolve(value, BOOL)?));
                    } else if value.ty == VOID {
                        body.push(stmt(SK::Expr(value)));
                    } else {
                        return Err("inspect closure must return unit".into());
                    }
                }
                Transform::Copy(cloned) => item = self.copy_item(item, cloned)?,
            }
        }
        Ok(item)
    }
}
