//! Option-valued and overflowing integer methods. Evaluate each operand
//! once, then compute both fields of the result from private locals.

use super::expr::{INFER, INFER_FLOAT, INFER_OPTION, expr, integer};
use super::*;

const OPTION: &str = "<Rust Option>";

/// Options usually use private logical records. A NonZero payload
/// instead uses a single scalar with zero encoding None.
pub(super) fn payload(prog: &Program, ty: TypeId) -> Option<TypeId> {
    prog.rust_options.get(&ty).copied()
}

pub(super) fn option_type(prog: &mut Program, inner: TypeId) -> Result<TypeId> {
    if !integer(inner)
        && nonzero::base(inner).is_none()
        && !prog.rust_non_null.contains_key(&inner)
        && !tagged::unit(prog, inner)
        && !matches!(inner, BOOL | RUST_CHAR | FLOAT | DOUBLE)
        && !memory::is_ref(prog, inner)
        && !tagged::raw_pointer(prog, inner)
        && memory::slice_elem(prog, inner).is_none()
        && !wide::is_wide(prog, inner)
        && !prog.rust_results.contains_key(&inner)
        // A local Option can use a logical payload and flag. The ABI
        // check independently rejects an unknown niche representation.
        && !prog.rust_enums.contains_key(&inner)
    {
        return Err("unsupported Rust Option payload".into());
    }
    if let Some((&ty, _)) = prog.rust_options.iter().find(|(_, t)| **t == inner) {
        return Ok(ty);
    }
    let ty = if prog.rust_non_null.contains_key(&inner) {
        let ty = prog.distinct_copy(UINT);
        prog.rust_layouts.insert(
            ty,
            "Rust Option<NonNull> uses one data pointer with null for None".into(),
        );
        ty
    } else {
        tagged::layout(prog, OPTION, [VOID, inner], "present")?
    };
    prog.rust_options.insert(ty, inner);
    Ok(ty)
}

fn then(first: Expr, second: Expr) -> Expr {
    expr(first.loc, second.ty, EK::Comma(Box::new(first), Box::new(second)))
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn option_annotation(&mut self, c: &mut Cursor<'_>) -> Result<TypeId> {
        if !self.unshadowed_prelude("Option") {
            return Err("ambiguous Rust Option type".into());
        }
        if let Some(ty) = nonzero::optional(c, self.prog, &self.names, self.module, 0) {
            return Ok(ty);
        }
        c.expect("Option")?;
        if c.t.get(1).is_some_and(|t| t.text == "Result") {
            let inner = self.output_argument(c)?;
            return option_type(self.prog, inner);
        }
        c.expect("<")?;
        let inner = if c.peek() == "(" {
            c.group("(")?.done()?;
            VOID
        } else {
            c.ty(self.prog, &self.names, self.module)?
        };
        c.expect(">")?;
        option_type(self.prog, inner)
    }

    /// A placeholder is never a Rust reference. Initialize both words
    /// even though the inactive view is inaccessible to the source.
    pub(super) fn absent_payload(&mut self, loc: Loc, inner: TypeId) -> Expr {
        if let Some(tags) = self.prog.rust_enums.get(&inner) {
            // Reading a private temporary of the payload type checks
            // its validity, even before the inactive arm is discarded.
            return expr(loc, inner, EK::Const(tags[0]));
        }
        if self.prog.rust_results.contains_key(&inner) && !self.prog.is_scalar(inner) {
            return self.inactive_record(loc, inner);
        }
        if let Some(elem) = memory::slice_elem(self.prog, inner) {
            let data = expr(loc, self.prog.ptr_to(elem), EK::Const(0));
            let len = expr(loc, UINT, EK::Const(0));
            return self.aggregate(loc, inner, vec![(0, data), (4, len)]);
        }
        if self.names.types.is_wide(inner) {
            return self.wide_constant(loc, inner, 0);
        }
        expr(loc, inner, EK::Const(0))
    }

    pub(super) fn make_option(&mut self, loc: Loc, inner: TypeId, value: Option<Expr>) -> Result<Expr> {
        if nonzero::base(inner).is_some() || self.prog.rust_non_null.contains_key(&inner) {
            let ty = option_type(self.prog, inner)?;
            return Ok(match value {
                Some(value) => expr::cast(value, ty),
                None => expr(loc, ty, EK::Const(0)),
            });
        }
        let flag = expr(loc, BOOL, EK::Const(u64::from(value.is_some())));
        let value = match value {
            Some(value) => value,
            None => self.absent_payload(loc, inner),
        };
        self.wrap_option(value, flag)
    }

    pub(super) fn option_constructor(
        &mut self,
        name: &str,
        loc: Loc,
        c: &mut Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        if name == "None" {
            return Ok(expr(loc, INFER_OPTION, EK::Const(0)));
        }
        let mut args = c.group("(")?;
        let value = self.parse_expr(&mut args, 1, depth + 1)?;
        args.eat(",");
        args.done()?;
        if matches!(
            value.ty,
            INFER | INFER_FLOAT | expr::INFER_RESULT | expr::INFER_DEFAULT | expr::INFER_NON_NULL
        ) {
            // Keep the payload until an annotation or the other arm
            // provides its numeric type or the missing Result variant.
            return Ok(expr(loc, INFER_OPTION, EK::Cast(Box::new(value))));
        }
        self.make_option(loc, value.ty, Some(value))
    }

    pub(super) fn save(&mut self, name: &str, value: Expr) -> (Expr, Expr) {
        let id = self.locals.len() as u32;
        let (ty, loc) = (value.ty, value.loc);
        self.locals.push(Local { name: name.into(), ty });
        let local = expr(loc, ty, EK::Local(id));
        (
            expr(loc, ty, EK::Assign(Box::new(local.clone()), Box::new(value))),
            expr(loc, ty, EK::Load(Box::new(local))),
        )
    }

    /// A carry input is a boolean for addition and subtraction, a
    /// full word for multiplication. Evaluate the entire call once,
    /// even when only one component of the pair is read.
    pub(super) fn carrying(&mut self, x: Expr, method: &str, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let (loc, ty) = (x.loc, x.ty);
        let carry = if method.starts_with("carrying_mul") { ty } else { BOOL };
        let rhs = self.value_at(&mut args, Some(ty), depth + 1)?;
        args.expect(",")?;
        let input = self.value_at(&mut args, Some(carry), depth + 1)?;
        let mut values = vec![x, rhs, input];
        if method == "carrying_mul_add" {
            args.expect(",")?;
            values.push(self.value_at(&mut args, Some(ty), depth + 1)?);
        }
        args.eat(",");
        args.done()?;
        let (saves, reads): (Vec<_>, Vec<_>) = values.into_iter().map(|x| self.save("<carry operand>", x)).unzip();
        let mut low = self.builtin(format!("__builtin_rust.low.{method}"), ty, reads.clone());
        let high = self.builtin(format!("__builtin_rust.high.{method}"), carry, reads);
        for save in saves.into_iter().rev() {
            low = then(save, low);
        }
        self.tuple(loc, vec![low, high])
    }

    /// Compute the result and flag on primitive integers. A NonZero
    /// method gives its successful or wrapped value a narrower domain.
    pub(super) fn paired(&mut self, a: Expr, method: &str, b: Option<Expr>, output: TypeId) -> Result<Expr> {
        let (ty, loc) = (a.ty, a.loc);
        let (kind, op) = method.split_once('_').ok_or("expected an integer method")?;
        let checked = kind == "checked";
        let mut args = vec![a];
        match (op, b) {
            ("add" | "sub" | "mul" | "div" | "rem" | "div_euclid" | "rem_euclid", Some(b)) => {
                args.push(self.resolve(b, ty)?)
            }
            ("shl" | "shr", Some(b)) => args.push(self.resolve(b, UINT)?),
            ("next_multiple_of", Some(b)) if checked && !self.prog.is_signed(ty) => args.push(self.resolve(b, ty)?),
            ("next_power_of_two", None) if checked && !self.prog.is_signed(ty) => {}
            ("ilog2" | "ilog10", None) if checked => {}
            ("neg", None) => {}
            ("abs", None) if self.prog.is_signed(ty) => {}
            _ => return Err(format!("unsupported Rust method '{method}'")),
        }
        let (saves, reads): (Vec<_>, Vec<_>) = args.into_iter().map(|x| self.save("<operand>", x)).unzip();
        let (v, f) = if checked {
            ("value", "present")
        } else {
            ("wrapped", "overflow")
        };
        let result = nonzero::base(output).unwrap_or(output);
        let mut value = self.builtin(format!("__builtin_rust.{v}.{op}"), result, reads.clone());
        let flag = self.builtin(format!("__builtin_rust.{f}.{op}"), BOOL, reads);
        // Compound initializers evaluate their items in source order.
        for save in saves.into_iter().rev() {
            value = then(save, value);
        }
        let value = expr::cast(value, output);
        if checked {
            self.wrap_option(value, flag)
        } else {
            self.tuple(loc, vec![value, flag])
        }
    }

    /// Save the receiver before reading both fields, even when the
    /// receiver itself is a conditional or has side effects.
    pub(super) fn unpack(&mut self, x: Expr) -> Result<(Expr, Expr, Expr)> {
        let loc = x.loc;
        let poll = self.prog.rust_polls.contains_key(&x.ty);
        let inner = payload(self.prog, x.ty)
            .or_else(|| self.prog.rust_polls.get(&x.ty).copied())
            .or_else(|| {
                self.prog
                    .rust_results
                    .get(&x.ty)
                    .map(|&(ok, err)| tagged::storage(self.prog, ok, err))
            })
            .ok_or("expected Option, Poll or Result")?;
        let (save, local) = self.save("<receiver>", x);
        if let Some((raw, empty)) = tagged::niche(self.prog, local.ty) {
            // The flag is positive for Some, Ready and Err. Only
            // Result<T, ()> sets it for the empty encoding.
            let empty_error = self
                .prog
                .rust_results
                .get(&local.ty)
                .is_some_and(|&(_, err)| tagged::unit(self.prog, err));
            let flag = self.binary(
                if empty_error { "==" } else { "!=" },
                expr::cast(local.clone(), raw),
                expr(loc, raw, EK::Const(empty)),
            )?;
            return Ok((save, expr::cast(local, inner), flag));
        }
        let EK::Load(place) = local.kind else { unreachable!() };
        let read = |ty, offset| {
            let member = expr(loc, ty, EK::Member(place.clone(), offset));
            expr(loc, ty, EK::Load(Box::new(member)))
        };
        if let Some(layout) = self.prog.rust_data_enums.get(&local.ty) {
            let flag = expr::cast(read(layout.tag_ty, 0), BOOL);
            // Keep each load in its own branch. For mixed types the
            // common slot holds the raw bits of the active field.
            let field = |k: usize| layout.variants[k].1.first().map(|f| read(f.ty, f.offset));
            let arms = [field(0), field(1)];
            let [a, b] = arms.map(|v| {
                let Some(mut v) = v else {
                    return expr(loc, inner, EK::Const(0));
                };
                if self.prog.is_float(v.ty) && v.ty != inner {
                    v = self.builtin("__builtin_rust.to_bits".into(), expr::float_bits(v.ty), vec![v]);
                }
                expr::cast(v, inner)
            });
            let value = expr(loc, inner, EK::Cond(Box::new(flag.clone()), Box::new(b), Box::new(a)));
            let flag = if poll {
                Self::boolean(loc, EK::LogNot(Box::new(flag)))
            } else {
                flag
            };
            return Ok((save, value, flag));
        }
        let (value, offset) = if tagged::unit(self.prog, inner) {
            (expr(loc, inner, EK::Const(0)), 0)
        } else {
            (read(inner, 0), self.prog.size_of(inner).unwrap())
        };
        // Pattern matching and ready! use a positive Ready predicate.
        // Rust's discriminant is zero on that path.
        let flag = read(BOOL, offset);
        let flag = if poll {
            Self::boolean(loc, EK::LogNot(Box::new(flag)))
        } else {
            flag
        };
        Ok((save, value, flag))
    }

    pub(super) fn wrap_option(&mut self, value: Expr, present: Expr) -> Result<Expr> {
        let ty = option_type(self.prog, value.ty)?;
        if let Some((_, empty)) = tagged::niche(self.prog, ty) {
            // The value may initialize the receiver referenced by present.
            let loc = value.loc;
            let (init, word) = self.save("<optional word>", expr::cast(value, ty));
            let encoded = expr(
                loc,
                ty,
                EK::Cond(
                    Box::new(present),
                    Box::new(word),
                    Box::new(expr(loc, ty, EK::Const(empty))),
                ),
            );
            return Ok(then(init, encoded));
        }
        if tagged::unit(self.prog, value.ty) {
            return Ok(self.aggregate(value.loc, ty, vec![(0, then(value, present))]));
        }
        self.tagged_value(ty, value, present)
    }

    pub(super) fn tagged_value(&mut self, ty: TypeId, value: Expr, flag: Expr) -> Result<Expr> {
        let loc = value.loc;
        let width = self.prog.size_of(value.ty).ok_or("unsized Rust variant payload")?;
        let items = if let Some(layout) = self.prog.rust_data_enums.get(&ty) {
            vec![(width, value), (0, expr::cast(flag, layout.tag_ty))]
        } else {
            vec![(0, value), (width, flag)]
        };
        Ok(self.aggregate(loc, ty, items))
    }

    /// The receiver is already saved. Evaluate the message even on success
    /// and check the variant before loading the payload, including records
    /// such as a borrowed string which cannot be passed to a scalar builtin.
    pub(super) fn require_variant(&mut self, value: Expr, valid: Expr, message: Option<Expr>) -> Result<Expr> {
        let check = self.builtin("__builtin_rust.unwrap".into(), VOID, vec![valid]);
        let result = then(check, value);
        match message {
            Some(x) if memory::is_str(self.prog, x.ty) => Ok(then(x, result)),
            Some(x) if x.ty == expr::NEVER => Ok(then(self.resolve(x, VOID)?, result)),
            Some(_) => Err("expected a Rust string message".into()),
            None => Ok(result),
        }
    }

    /// A None never dereferences the private placeholder for the absent
    /// reference. Only built-in scalar Clone implementations copy by value.
    fn copied_payload(&mut self, value: Expr, present: Expr) -> Result<Expr> {
        let loc = value.loc;
        if !memory::is_ref(self.prog, value.ty) {
            return Err("expected an Option of a reference".into());
        }
        let ty = self.prog.pointee(value.ty).unwrap();
        if !self.prog.is_arith(ty) {
            return Err("expected scalar Option payload".into());
        }
        self.prog.strict_aliasing_off = true;
        let place = expr(loc, ty, EK::Deref(Box::new(value)));
        let item = expr(loc, ty, EK::Load(Box::new(place)));
        let absent = self.absent_payload(loc, ty);
        Ok(expr(
            loc,
            ty,
            EK::Cond(Box::new(present), Box::new(item), Box::new(absent)),
        ))
    }

    pub(super) fn option_method(&mut self, x: Expr, name: &str, arg: Option<Expr>) -> Result<Expr> {
        let (save, value, flag) = self.unpack(x)?;
        let (ty, loc) = (value.ty, value.loc);
        let result = match (name, arg) {
            ("copied" | "cloned", None) => {
                let copied = self.copied_payload(value, flag.clone())?;
                if name == "cloned" {
                    self.check_clone(copied.ty)?;
                }
                return self.wrap_option(then(save, copied), flag);
            }
            ("is_some", None) => flag,
            ("is_none", None) => Self::boolean(loc, EK::LogNot(Box::new(flag))),
            ("unwrap", arg @ None) | ("expect", arg @ Some(_)) => self.require_variant(value, flag, arg)?,
            ("unwrap_or_default", None) if ty == VOID => value,
            ("unwrap_or", Some(fallback)) if tagged::unit(self.prog, ty) => self.resolve(fallback, ty)?,
            ("unwrap_or_default", None) if tagged::unit(self.prog, ty) => {
                return Err("custom Rust Default implementation".into());
            }
            ("unwrap_or_default", None) if self.prog.rust_enums.contains_key(&ty) => {
                // A user enum's default can have a nonzero discriminant.
                // Run any user-supplied initializer only for None.
                let fallback = self.default_value(loc, ty)?;
                self.branch(loc, flag, value, fallback)?
            }
            ("unwrap_or_default", None) if self.prog.rust_non_null.contains_key(&ty) => {
                return Err("no default value for Rust NonNull".into());
            }
            ("unwrap_or_default", None) if nonzero::base(ty).is_some() => {
                return Err("no default value for Rust NonZero".into());
            }
            ("unwrap_or_default", None) if memory::is_ref(self.prog, ty) => {
                return Err("unsupported default reference".into());
            }
            ("unwrap_or_default", None) if self.prog.rust_results.contains_key(&ty) => {
                return Err("no default value for Rust Result".into());
            }
            ("unwrap_or_default", arg @ None) | ("unwrap_or", arg @ Some(_)) => {
                // Rust evaluates the default even for Some.
                let fallback = match arg {
                    Some(v) => self.resolve(v, ty)?,
                    None if memory::is_str(self.prog, ty) => self.string_data(loc, vec![], false)?,
                    None if memory::slice_elem(self.prog, ty).is_some() => {
                        return Err("unsupported default slice address".into());
                    }
                    None if self.names.types.is_wide(ty) => self.wide_constant(loc, ty, 0),
                    None => expr(loc, ty, EK::Const(0)),
                };
                if matches!(self.prog.ty(ty), Type::Record(_)) {
                    let (init, fallback) = self.save("<fallback>", fallback);
                    let choice = expr(loc, ty, EK::Cond(Box::new(flag), Box::new(value), Box::new(fallback)));
                    then(init, choice)
                } else {
                    self.builtin("__builtin_rust.unwrap_or".into(), ty, vec![value, flag, fallback])
                }
            }
            _ => return Err(format!("unsupported Option method '{name}'")),
        };
        Ok(then(save, result))
    }
}

enum Pattern<'a> {
    Some(&'a str, bool),
    Ready(&'a str, bool),
    Nested { poll: bool, inner: Box<Pattern<'a>> },
    Pending,
    Ok(&'a str),
    Err(&'a str),
    None,
    Wildcard,
}

impl Pattern<'_> {
    fn test(&self, flag: Expr) -> Expr {
        match self {
            Self::Some(..) | Self::Ready(..) | Self::Nested { .. } | Self::Err(..) => flag,
            Self::None | Self::Pending | Self::Ok(..) => Parser::boolean(flag.loc, EK::LogNot(Box::new(flag))),
            Self::Wildcard => expr(flag.loc, BOOL, EK::Const(1)),
        }
    }

    fn boolean_literal(&self) -> Option<bool> {
        match self {
            Self::Some(name, false) | Self::Ready(name, false) | Self::Ok(name) | Self::Err(name) => match *name {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    // Each level distinguishes one absent variant from all the cases
    // inside the present variant. The deepest supported pattern is
    // Ready(Some(Ok(v))) or Ready(Some(Err(e))).
    // Track false and true separately. An irrefutable binding covers both.
    fn cover(&self, cases: &mut [u8]) {
        let mask = self.boolean_literal().map_or(3, |b| 1 << u8::from(b));
        match self {
            Self::Wildcard => cases.fill(3),
            Self::None | Self::Pending | Self::Ok(..) => cases[0] |= mask,
            Self::Some(..) | Self::Ready(..) | Self::Err(..) => {
                for case in &mut cases[1..] {
                    *case |= mask;
                }
            }
            Self::Nested { inner, .. } => inner.cover(&mut cases[1..]),
        }
    }
}

impl<'a> Parser<'_, 'a> {
    fn option_pattern(&self, c: &mut Cursor<'a>) -> Result<Pattern<'a>> {
        self.tagged_pattern(c, 0)
    }

    fn tagged_pattern(&self, c: &mut Cursor<'a>, depth: usize) -> Result<Pattern<'a>> {
        if depth > 2 {
            return Err("Rust pattern nesting limit".into());
        }
        let poll = self.poll_pattern(c);
        let name = match poll {
            Some(true) => "Ready",
            Some(false) => return Ok(Pattern::Pending),
            None => c.next()?,
        };
        if poll.is_none() && name != "_" && !self.unshadowed_prelude(name) {
            return Err(format!("ambiguous Option variant '{name}'"));
        }
        match name {
            "Some" | "Ok" | "Err" | "Ready" => {
                let mut inner = c.group("(")?;
                if (poll.is_some() && matches!(inner.peek(), "Some" | "None" | "Ok" | "Err")
                    || name == "Some" && matches!(inner.peek(), "Ok" | "Err"))
                    && self.unshadowed_prelude(inner.peek())
                {
                    let nested = self.tagged_pattern(&mut inner, depth + 1)?;
                    inner.eat(",");
                    inner.done()?;
                    return Ok(Pattern::Nested {
                        poll: poll.is_some(),
                        inner: Box::new(nested),
                    });
                }
                let copy = inner.eat("&");
                let mutable = inner.eat("mut");
                let binding = if !copy && !mutable && matches!(inner.peek(), "true" | "false") {
                    inner.next()?
                } else if inner.eat("..") {
                    "_"
                } else if inner.peek() == "(" {
                    inner.group("(")?.done()?;
                    "()"
                } else {
                    inner.binding_name()?
                };
                inner.eat(",");
                inner.done()?;
                if self.names.may_be_pattern(self.module, binding)
                    || matches!(macros::spelling(binding), "true" | "false")
                        && (copy || mutable || binding != macros::spelling(binding))
                {
                    return Err(format!("unsupported constant pattern '{binding}'"));
                }
                match name {
                    "Some" => Ok(Pattern::Some(binding, copy)),
                    "Ready" if poll.is_some() => Ok(Pattern::Ready(binding, copy)),
                    "Ok" if !copy => Ok(Pattern::Ok(binding)),
                    "Err" if !copy => Ok(Pattern::Err(binding)),
                    _ => Err("unsupported reference pattern".into()),
                }
            }
            "None" => Ok(Pattern::None),
            "_" => Ok(Pattern::Wildcard),
            _ => Err("expected Some or None".into()),
        }
    }

    /// Only put the payload's binding in scope in its own arm. Assign
    /// the private payload when evaluating the condition, so an inferred
    /// arm can still get its type from the surrounding expression.
    fn bind_option(
        &mut self,
        ty: TypeId,
        pat: &Pattern<'a>,
        save: Expr,
        value: Expr,
        flag: &Expr,
    ) -> Result<(Expr, Option<u32>)> {
        if !matches!(pat, Pattern::Wildcard)
            && self.prog.rust_polls.contains_key(&ty) != matches!(pat, Pattern::Ready(..) | Pattern::Pending)
        {
            return Err("pattern and scrutinee types differ".into());
        }
        let (name, copy, value) = match (pat, self.prog.rust_results.get(&ty)) {
            (Pattern::Ready(n, copy), None) => (*n, *copy, value),
            (Pattern::Pending, None) => return Ok((save, None)),
            (Pattern::Some(n, copy), None) => (*n, *copy, value),
            (Pattern::Ok(n), Some(&(ok, _))) => (*n, false, self.project_result(value, ok)),
            (Pattern::Err(n), Some(&(_, err))) => (*n, false, self.project_result(value, err)),
            (Pattern::None, None) | (Pattern::Wildcard, _) => return Ok((save, None)),
            _ => return Err("pattern and scrutinee types differ".into()),
        };
        if pat.boolean_literal().is_some() {
            if value.ty != BOOL {
                return Err("expected a Rust bool payload".into());
            }
        } else if name == "()" {
            if value.ty != VOID || copy {
                return Err("expected Rust unit payload".into());
            }
        } else if name != "_" {
            let value = if copy {
                self.copied_payload(value, flag.clone())?
            } else {
                value
            };
            let id = self.locals.len() as u32;
            if tagged::unit(self.prog, value.ty) {
                self.locals.push(Local {
                    name: name.into(),
                    ty: value.ty,
                });
                return Ok((save, Some(id)));
            }
            let (mut assign, _) = self.save(name, value);
            if matches!(pat, Pattern::Ready(..)) {
                // Only Ready carries a valid value. Reading an inactive
                // enum field can otherwise exclude the Pending path when
                // the placeholder is not a valid discriminant.
                let skip = expr(assign.loc, VOID, EK::Const(0));
                assign = expr(
                    assign.loc,
                    VOID,
                    EK::Cond(
                        Box::new(flag.clone()),
                        Box::new(expr::cast(assign, VOID)),
                        Box::new(skip),
                    ),
                );
            }
            return Ok((then(save, assign), Some(id)));
        }
        Ok((save, None))
    }

    // Keep the inner tag and its binding inside the Ready branch.
    // This also makes a guard run only when both patterns matched.
    fn bind_tagged(
        &mut self,
        ty: TypeId,
        pat: &Pattern<'a>,
        save: Expr,
        value: Expr,
        flag: &Expr,
    ) -> Result<(Expr, Option<u32>, Expr)> {
        if let Pattern::Nested { poll, inner } = pat {
            if *poll && !self.prog.rust_polls.contains_key(&ty) || !*poll && payload(self.prog, ty).is_none() {
                return Err("wrong outer variant in nested Rust pattern".into());
            }
            let ty = value.ty;
            let (init, payload, present) = self.unpack(value)?;
            let (init, binding, matches) = self.bind_tagged(ty, inner, init, payload, &present)?;
            let skip = expr(flag.loc, VOID, EK::Const(0));
            let guarded = self.branch(flag.loc, flag.clone(), expr::cast(init, VOID), skip)?;
            let cond = self.binary("&&", flag.clone(), matches)?;
            return Ok((then(save, guarded), binding, cond));
        }
        let predicate = pat.test(flag.clone());
        if let Some(literal) = pat.boolean_literal() {
            let (save, _) = self.bind_option(ty, pat, save, value.clone(), flag)?;
            // bind_option validated the selected field. A mixed Result
            // stores it in the common integer slot until this projection.
            let value = expr::cast(value, BOOL);
            let matches = if literal {
                value
            } else {
                Self::boolean(value.loc, EK::LogNot(Box::new(value)))
            };
            return Ok((save, None, self.binary("&&", predicate, matches)?));
        }
        let (save, binding) = self.bind_option(ty, pat, save, value, flag)?;
        Ok((save, binding, predicate))
    }

    /// Read the condition after `if` or `while`. A let pattern can
    /// introduce a binding for the successful branch.
    pub(super) fn condition(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<(Expr, Vec<u32>)> {
        if !c.eat("let") {
            let cond = self.parse_expr(c, 1, depth)?;
            return Ok((self.resolve(cond, BOOL)?, vec![]));
        }
        let mut scan = *c;
        if scan.eat("&") {
            scan.eat("mut");
        }
        if scan.peek() == "(" {
            let pattern = destructure::take_pattern(c, true)?;
            c.expect("=")?;
            let mut source = *c;
            let value = self.value_at(c, None, depth + 1)?;
            source.t = &source.t[..source.t.len() - c.t.len()];
            return self.tuple_condition(pattern, value, source);
        }
        let mut scan = *c;
        if let Some((variant, deref)) = self.variant_path(&mut scan) {
            *c = scan;
            return self.variant_condition(c, &variant, deref, depth);
        }
        let pat = self.option_pattern(c)?;
        c.expect("=")?;
        let x = self.parse_expr(c, 1, depth)?;
        let ty = x.ty;
        let (save, value, flag) = self.unpack(x)?;
        let (save, binding, test) = self.bind_tagged(ty, &pat, save, value, &flag)?;
        Ok((then(save, test), binding.into_iter().collect()))
    }

    pub(super) fn option_match(&mut self, test: Expr, mut arms: Cursor<'a>, depth: usize) -> Result<Expr> {
        let loc = test.loc;
        let ty = test.ty;
        let (mut save, value, flag) = self.unpack(test)?;
        let mut covered = [0; 4];
        let mut branches = Vec::new();
        let result = loop {
            if branches.len() + depth > 64 || arms.t.is_empty() {
                return Err("expected an exhaustive Option match within nesting limit".into());
            }
            arms.skip_lints()?;
            arms.eat("|");
            let pat = self.option_pattern(&mut arms)?;
            let (binding, mut cond);
            (save, binding, cond) = self.bind_tagged(ty, &pat, save, value.clone(), &flag)?;
            let start = self.scope.len();
            self.scope.extend(binding);
            if arms.eat("if") {
                let guard = self.parse_expr(&mut arms, 1, depth + 1)?;
                cond = self.binary("&&", cond, guard)?;
            } else {
                pat.cover(&mut covered);
            }
            arms.expect("=>")?;
            let block = arms.peek() == "{";
            let body = self.parse_expr(&mut arms, 1, depth + 1)?;
            self.scope.truncate(start);
            if !arms.eat(",") && !block {
                arms.done()?;
            }
            if covered.iter().all(|&case| case == 3) {
                arms.done()?;
                break body;
            }
            branches.push((cond, body));
        };
        self.finish_match(loc, save, branches, result)
    }
}
