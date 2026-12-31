//! Option-valued and overflowing integer methods. Evaluate each operand
//! once, then compute both fields of the result from private locals.

use super::expr::{INFER, INFER_FLOAT, INFER_OPTION, expr, integer};
use super::pattern::Interval;
use super::*;

const OPTION: &str = "<Rust Option>";

pub(super) fn slot_method(name: &str) -> bool {
    matches!(
        name,
        "as_ref" | "as_mut" | "take_if" | "insert" | "get_or_insert" | "get_or_insert_with" | "get_or_insert_default"
    )
}

/// Options usually use private logical records. A NonZero payload
/// instead uses a single scalar with zero encoding None.
pub(super) fn payload(prog: &Program, ty: TypeId) -> Option<TypeId> {
    prog.rust_options.get(&ty).copied()
}

// These local payloads have private layouts. Scalars and borrowed
// slices in a tuple cannot hide an owned guard.
fn local_payload(prog: &Program, ty: TypeId) -> bool {
    if string::utf8_error(prog, ty) || cstr::view(prog, ty) || cstr::with_nul_error(prog, ty) {
        return true;
    }
    if let Some(inner) = payload(prog, ty) {
        return payload(prog, inner).is_none() && (prog.is_scalar(inner) || tagged::unit(prog, inner));
    }
    let Some(Type::Record(id)) = prog.types.get(ty as usize) else {
        return false;
    };
    types::is_tuple(prog, ty)
        && prog.records[*id as usize]
            .fields
            .iter()
            .all(|f| prog.is_scalar(f.ty) || memory::slice_elem(prog, f.ty).is_some())
}

/// These arrays have no padding, invalid bit patterns or destructors.
pub(super) fn byte_array(prog: &Program, ty: TypeId) -> Option<u32> {
    match memory::fixed(prog, ty) {
        Some((UCHAR, n @ 1..=memory::MAX_ELEMENTS)) => Some(n),
        _ => None,
    }
}

pub(super) fn option_type(prog: &mut Program, inner: TypeId) -> Result<TypeId> {
    if prog.types.get(inner as usize).is_none() {
        return Err("expected a typed Rust Option payload".into());
    }
    if !integer(inner)
        && nonzero::base(inner).is_none()
        && !prog.rust_non_null.contains_key(&inner)
        && non_null::slice_pointer(prog, inner).is_none()
        && !tagged::unit(prog, inner)
        && !matches!(inner, BOOL | RUST_CHAR | FLOAT | DOUBLE)
        && !memory::is_ref(prog, inner)
        && !tagged::raw_pointer(prog, inner)
        && memory::slice_elem(prog, inner).is_none()
        && !wide::is_wide(prog, inner)
        && !prog.rust_results.contains_key(&inner)
        && !local_payload(prog, inner)
        && byte_array(prog, inner).is_none()
        // A local Option can use a logical payload and flag. The ABI
        // check independently rejects an unknown niche representation.
        && !prog.rust_enums.contains_key(&inner)
    {
        return Err("unsupported Rust Option payload".into());
    }
    if let Some((&ty, _)) = prog.rust_options.iter().find(|(_, t)| **t == inner) {
        return Ok(ty);
    }
    let ty = if let Some(n) = byte_array(prog, inner)
        && prog.rust_option_arrays.contains(&n)
    {
        tagged::byte_array_layout(prog, OPTION, n)?
    } else if prog.rust_non_null.contains_key(&inner) {
        let ty = prog.distinct_copy(UINT);
        prog.rust_layouts.insert(
            ty,
            "Rust Option<NonNull> uses one data pointer with null for None".into(),
        );
        ty
    } else if non_null::slice_pointer(prog, inner).is_some() {
        // Both words are unrestricted at entry. Only a nonzero
        // address makes the length part of an observable result.
        let ty = types::layout(
            prog,
            OPTION.into(),
            vec![("address".into(), UINT), ("len".into(), UINT)],
        )?;
        prog.rust_layouts.insert(
            ty,
            "Rust Option<NonNull<[T]>> uses a null address and unspecified length for None".into(),
        );
        ty
    } else {
        tagged::layout(prog, OPTION, [VOID, inner], "present")?
    };
    prog.rust_options.insert(ty, inner);
    Ok(ty)
}

fn local_place(x: &Expr) -> Result<Expr> {
    if let EK::Load(place) = &x.kind
        && matches!(place.kind, EK::Local(_))
    {
        return Ok(*place.clone());
    }
    Err("expected a Rust option local".into())
}

fn then(first: Expr, second: Expr) -> Expr {
    expr(first.loc, second.ty, EK::Comma(Box::new(first), Box::new(second)))
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn option_annotation(&mut self, c: &mut Cursor<'_>) -> Result<TypeId> {
        self.option_annotation_at(c, false)
    }

    fn option_annotation_at(&mut self, c: &mut Cursor<'_>, nested: bool) -> Result<TypeId> {
        if !self.unshadowed_prelude("Option") {
            return Err("ambiguous Rust Option type".into());
        }
        c.expect("Option")?;
        self.option_argument(c, nested)
    }

    pub(super) fn option_argument(&mut self, c: &mut Cursor<'_>, nested: bool) -> Result<TypeId> {
        if let Some(ty) = nonzero::optional_argument(c, self.prog, &self.names, self.module, 0) {
            return Ok(ty);
        }
        if !nested && c.t.get(1).is_some_and(|t| t.text == "Option") {
            let inner = future::parse_type_argument(c, |arg| self.option_annotation_at(arg, true))?;
            return option_type(self.prog, inner);
        }
        let mut arg = *c;
        let qualified_result = arg.eat("<")
            && methods::qualified(&mut arg, &self.names, self.module)
                .is_ok_and(|name| self.names.standard_item(&name) == Some("result::Result"));
        if qualified_result || c.t.get(1).is_some_and(|t| t.text == "Result") {
            self.core_paths |= qualified_result;
            let inner = self.output_argument(c)?;
            return option_type(self.prog, inner);
        }
        c.expect("<")?;
        let inner = if matches!(c.peek(), "(" | "&") {
            self.local_type(c)?
        } else {
            c.ty(self.prog, &self.names, self.module)?
        };
        c.expect(">")?;
        if self.names.destructors.contains_key(&inner) {
            return self.guard_option_type(inner);
        }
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
        if (self.prog.rust_results.contains_key(&inner)
            || local_payload(self.prog, inner)
            || byte_array(self.prog, inner).is_some())
            && !self.prog.is_scalar(inner)
        {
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
        if self.names.destructors.contains_key(&inner) {
            return self.guard_option_value(loc, inner, value);
        }
        if nonzero::base(inner).is_some() || self.prog.rust_non_null.contains_key(&inner) {
            let ty = option_type(self.prog, inner)?;
            return Ok(match value {
                Some(value) => expr::cast(value, ty),
                None => expr(loc, ty, EK::Const(0)),
            });
        }
        if value.is_none() && non_null::slice_pointer(self.prog, inner).is_some() {
            // Initialize both private words without manufacturing a
            // NonNull value for the absent payload.
            let ty = option_type(self.prog, inner)?;
            let zero = expr(loc, UINT, EK::Const(0));
            return Ok(self.aggregate(loc, ty, vec![(0, zero.clone()), (4, zero)]));
        }
        let flag = expr(loc, BOOL, EK::Const(u64::from(value.is_some())));
        let value = match value {
            Some(value) => value,
            None => self.absent_payload(loc, inner),
        };
        self.wrap_option(value, flag)
    }

    /// A type-qualified constructor names its owner, regardless of any
    /// local declaration of the variant's short name. For prelude owners
    /// require both the original spelling and an unshadowed resolved path.
    pub(super) fn standard_variant(&mut self, first: &str, path: &str) -> Option<&'static str> {
        let (owner, variant) = path.rsplit_once("::")?;
        let ty = match self.names.standard_item(owner) {
            Some("option::Option") => "Option",
            Some("result::Result") => "Result",
            None if matches!(first, "Option" | "Result")
                && owner == modules::join(self.module, first)
                && !self.names.types.named.contains_key(owner)
                && self.unshadowed_prelude(first) =>
            {
                first
            }
            _ => return None,
        };
        let name = match (ty, variant) {
            ("Option", "Some") => "Some",
            ("Option", "None") => "None",
            ("Result", "Ok") => "Ok",
            ("Result", "Err") => "Err",
            _ => return None,
        };
        self.core_paths = true;
        Some(name)
    }

    pub(super) fn standard_pattern<'b>(&mut self, c: &mut Cursor<'b>) -> Option<&'b str> {
        let first = c.peek();
        if matches!(first, "Some" | "None" | "Ok" | "Err") && self.unshadowed_prelude(first) {
            return c.next().ok();
        }
        if first != "::"
            && !c.t.get(1).is_some_and(|t| matches!(t.text, "::" | "("))
            && !self.names.is_imported(&modules::join(self.module, first))
        {
            return None;
        }
        let mut scan = *c;
        let path = methods::qualified(&mut scan, &self.names, self.module).ok()?;
        let name = self.standard_variant(first, &path)?;
        *c = scan;
        Some(name)
    }

    pub(super) fn option_constructor(
        &mut self,
        name: &str,
        inner: Option<TypeId>,
        loc: Loc,
        c: &mut Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        if name == "None" {
            return match inner {
                Some(ty) => self.make_option(loc, ty, None),
                None => Ok(expr(loc, INFER_OPTION, EK::Const(0))),
            };
        }
        if name != "Some" {
            return Err("unsupported Rust Option constructor".into());
        }
        let mut args = c.group("(")?;
        let value = match inner {
            Some(ty) => self.value_at(&mut args, Some(ty), depth + 1)?,
            None => self.parse_expr(&mut args, 1, depth + 1)?,
        };
        args.eat(",");
        args.done()?;
        if matches!(
            value.ty,
            INFER
                | INFER_FLOAT
                | INFER_OPTION
                | expr::INFER_TUPLE
                | expr::INFER_ARRAY
                | expr::INFER_RESULT
                | expr::INFER_DEFAULT
                | expr::INFER_NON_NULL
                | expr::INFER_RAW_PTR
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

    /// Strict operations check the same condition as checked and overflowing
    /// methods. Only the latter two return a flag or an optional result.
    pub(super) fn fallible_integer(&mut self, a: Expr, method: &str, b: Option<Expr>, output: TypeId) -> Result<Expr> {
        let (ty, loc) = (a.ty, a.loc);
        let (kind, op) = method.split_once('_').ok_or("expected an integer method")?;
        let checked = kind == "checked";
        let mut args = vec![a];
        match (op, b) {
            ("add" | "sub" | "mul" | "div" | "rem" | "div_euclid" | "rem_euclid", Some(b)) => {
                args.push(self.resolve(b, ty)?)
            }
            ("add_signed" | "sub_signed" | "add_unsigned" | "sub_unsigned", Some(b))
                if self.prog.is_signed(ty) == op.ends_with("_unsigned") =>
            {
                let rhs = self.prog.intern(Type::Int {
                    size: self.prog.bits(ty) / 8,
                    signed: !self.prog.is_signed(ty),
                    long: false,
                });
                args.push(self.resolve(b, rhs)?);
            }
            ("pow" | "shl" | "shr", Some(b)) => args.push(self.resolve(b, UINT)?),
            ("next_multiple_of", Some(b)) if checked && !self.prog.is_signed(ty) => args.push(self.resolve(b, ty)?),
            ("next_power_of_two", None) if checked && !self.prog.is_signed(ty) => {}
            ("ilog2" | "ilog10", None) if checked => {}
            ("neg", None) => {}
            ("abs", None) if self.prog.is_signed(ty) => {}
            _ => return Err(format!("unsupported Rust method '{method}'")),
        }
        if kind == "strict" {
            // The check is mandatory even with overflow-checks=off.
            return Ok(self.builtin(format!("__builtin_rust.strict.{op}"), ty, args));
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
        // Unpacking copies a payload. A guard can only move as part of
        // the whole binding until payload moves are tracked separately.
        if payload(self.prog, x.ty).is_some_and(|inner| self.names.destructors.contains_key(&inner)) {
            return Err("unpacking an optional Rust guard".into());
        }
        let loc = x.loc;
        let poll = self.prog.rust_polls.contains_key(&x.ty);
        if cstr::with_nul_error(self.prog, x.ty) {
            let (save, local) = self.save("<NUL error>", x);
            let EK::Load(place) = &local.kind else { unreachable!() };
            return Ok((save, variant::member(place, UINT, 4), variant::member(place, BOOL, 0)));
        }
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
        if let Some((_, flag_at)) = cstr::with_nul_offsets(self.prog, local.ty) {
            let EK::Load(place) = &local.kind else { unreachable!() };
            let failed = variant::member(place, BOOL, flag_at);
            return Ok((save, local, failed));
        }
        if string::utf8_result(self.prog, local.ty) {
            let EK::Load(place) = &local.kind else { unreachable!() };
            let status = variant::member(place, ULLONG, 8);
            let failed = self.binary(">", status, expr(loc, ULLONG, EK::Const(u32::MAX.into())))?;
            return Ok((save, local, failed));
        }
        if let Some(ok) = char_result::ok_tag(self.prog, local.ty) {
            let EK::Load(place) = &local.kind else { unreachable!() };
            let flag = self.binary("!=", variant::member(place, UINT, 0), expr(loc, UINT, EK::Const(ok)))?;
            // Defer reading the payload until the active arm is known.
            return Ok((save, local, flag));
        }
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
        if let Some(thin) = non_null::slice_pointer(self.prog, inner) {
            let address = read(UINT, 0);
            let len = read(UINT, 4);
            let present = self.binary("!=", address.clone(), expr(loc, UINT, EK::Const(0)))?;
            let view = self.aggregate(loc, inner, vec![(0, expr::cast(address, thin)), (4, len)]);
            return Ok((save, view, present));
        }
        if let Some(layout) = self.prog.rust_data_enums.get(&local.ty) {
            let flag = expr::cast(read(layout.tag_ty, 0), BOOL);
            if byte_array(self.prog, inner).is_some() {
                // Only the Some arm owns the bytes following the tag.
                let inactive = self.inactive_record(loc, inner);
                let value = self.branch(loc, flag.clone(), read(inner, 1), inactive)?;
                return Ok((save, value, flag));
            }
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
        if non_null::slice_pointer(self.prog, value.ty).is_some() {
            let loc = value.loc;
            let (init, data, len) = self.non_null_slice_parts(value)?;
            let address = self.branch(loc, present, expr::cast(data, UINT), expr(loc, UINT, EK::Const(0)))?;
            return Ok(then(init, self.aggregate(loc, ty, vec![(0, address), (4, len)])));
        }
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
            let offset = if byte_array(self.prog, value.ty).is_some() {
                1
            } else {
                width
            };
            vec![(offset, value), (0, expr::cast(flag, layout.tag_ty))]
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
    /// reference. Only scalars and fixed byte arrays can be copied here.
    fn copied_payload(&mut self, value: Expr, present: Expr) -> Result<Expr> {
        let loc = value.loc;
        if !memory::is_ref(self.prog, value.ty) {
            return Err("expected an Option of a reference".into());
        }
        let ty = self.prog.pointee(value.ty).unwrap();
        if !self.prog.is_arith(ty) && byte_array(self.prog, ty).is_none() {
            return Err("expected scalar or byte array Option payload".into());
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

    /// Borrow in place. Logical pairs put the value first, and a niche uses
    /// the entire slot. Explicitly tagged options have a separate Some field.
    fn option_reference(&mut self, x: &Expr, inner: TypeId) -> Result<Expr> {
        if !self.prog.is_scalar(inner) || drops::needs_drop(self.prog, &self.names, x.ty) {
            return Err("expected a scalar Rust option payload".into());
        }
        let off = match self.prog.rust_data_enums.get(&x.ty) {
            Some(layout) => layout.variants[1].1[0].offset,
            None => 0,
        };
        let field = expr(x.loc, inner, EK::Member(Box::new(local_place(x)?), off));
        self.borrow(expr(x.loc, inner, EK::Load(Box::new(field))))
    }

    pub(super) fn option_slot(&mut self, x: Expr, name: &str, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        self.check_memory_method(name)?;
        let loc = x.loc;
        let inner = payload(self.prog, x.ty);
        let (setup, value) = match name {
            "as_ref" | "as_mut" | "take_if" => {
                let inner = inner.ok_or("expected a typed Rust option")?;
                let reference = self.option_reference(&x, inner)?;
                let (read, _, present) = self.unpack(x.clone())?;
                if name != "take_if" {
                    args.done()?;
                    let none = self.make_option(loc, reference.ty, None)?;
                    let some = self.make_option(loc, reference.ty, Some(reference))?;
                    return Ok(then(read, self.branch(loc, present, some, none)?));
                }
                let mut setup = vec![];
                let call = self.callback(args, &mut setup)?;
                let test = self.invoke(call, vec![reference], depth)?;
                let test = self.resolve(test, BOOL)?;
                let take = self.binary("&&", present, test)?;
                // The predicate can modify the payload on either outcome.
                // Read the value to return only after it succeeds.
                let none = self.make_option(loc, inner, None)?;
                let clear = expr(
                    loc,
                    x.ty,
                    EK::Assign(Box::new(local_place(&x)?), Box::new(none.clone())),
                );
                let (save, old) = self.save("<taken option>", x);
                let choice = self.branch(loc, take, then(save, then(clear, old)), none)?;
                return Self::capture_prefix(setup, then(read, choice));
            }
            "insert" | "get_or_insert" => {
                // An eager argument runs even when the slot is already full.
                let arg = self.value_at(&mut args, inner, depth + 1)?;
                args.eat(",");
                args.done()?;
                self.save("<insert argument>", arg)
            }
            "get_or_insert_with" => self.value_or_call(true, args, depth)?,
            "get_or_insert_default" => {
                args.done()?;
                let inner = inner.ok_or("expected a typed Rust option")?;
                (expr(loc, VOID, EK::Const(0)), self.default_value(loc, inner)?)
            }
            _ => return Err("unsupported Rust option method".into()),
        };
        // A typed argument can determine the type of a local initialized to None.
        let inner = inner.unwrap_or(value.ty);
        let ty = option_type(self.prog, inner)?;
        let x = self.resolve(x, ty)?;
        let reference = self.option_reference(&x, inner)?;
        let value = self.resolve(value, inner)?;
        let some = self.make_option(loc, inner, Some(value))?;
        let put = expr(loc, ty, EK::Assign(Box::new(local_place(&x)?), Box::new(some)));
        let inserted = then(put, reference.clone());
        let result = if name == "insert" {
            inserted
        } else {
            let (read, _, present) = self.unpack(x)?;
            then(read, self.branch(loc, present, reference, inserted)?)
        };
        Ok(then(setup, result))
    }

    pub(super) fn option_method(&mut self, x: Expr, name: &str, arg: Option<Expr>) -> Result<Expr> {
        let exchange = matches!((name, &arg), ("take", None) | ("replace", Some(_)));
        let owns_guard = drops::needs_drop(self.prog, &self.names, x.ty);
        if exchange || owns_guard {
            let inner = payload(self.prog, x.ty).ok_or("expected a Rust Option")?;
            if owns_guard && name == "unwrap" && arg.is_none() {
                return self.unwrap_guard(x, inner);
            }
            let place = local_place(&x)?;
            if exchange {
                self.check_memory_method(name)?;
                if owns_guard {
                    return self.guard_option_exchange(x, inner, arg);
                }
                // The argument can read the current slot. Evaluate it
                // once before saving the old value and writing the new one.
                let arg = arg.map(|arg| self.resolve(arg, inner)).transpose()?;
                let replacement = self.make_option(x.loc, inner, arg)?;
                let (init, next) = self.save("<replacement>", replacement);
                let install = expr(x.loc, x.ty, EK::Assign(Box::new(place), Box::new(next)));
                let (save, old) = self.save("<previous option>", x);
                return Ok(then(init, then(save, then(install, old))));
            }
            // A tag query borrows a live local without moving its payload.
            if arg.is_some() || !matches!(name, "is_some" | "is_none") {
                return Err("unsupported optional Rust guard operation".into());
            }
            let flag = self.guard_present(place, inner)?;
            return Ok(if name == "is_some" {
                flag
            } else {
                Self::boolean(x.loc, EK::LogNot(Box::new(flag)))
            });
        }
        if matches!(name, "and" | "or" | "xor") {
            return self.option_eager(x, name, arg.ok_or("missing Option operand")?);
        }
        let (save, value, flag) = self.unpack(x)?;
        let (ty, loc) = (value.ty, value.loc);
        let result = match (name, arg) {
            ("flatten", None) => {
                let elem = payload(self.prog, ty).ok_or("expected a nested Rust Option")?;
                let none = self.make_option(loc, elem, None)?;
                self.branch(loc, flag, value, none)?
            }
            ("zip", Some(other)) => {
                if payload(self.prog, other.ty).is_none() {
                    return Err("expected another Rust Option".into());
                }
                let (init, y, present) = self.unpack(other)?;
                let both = self.binary("&&", flag, present)?;
                let tuple = self.tuple(loc, vec![value, y])?;
                let none = self.make_option(loc, tuple.ty, None)?;
                let some = self.make_option(loc, tuple.ty, Some(tuple))?;
                then(init, self.branch(loc, both, some, none)?)
            }
            ("unzip", None) if types::is_tuple(self.prog, ty) => {
                let Type::Record(id) = *self.prog.ty(ty) else {
                    unreachable!()
                };
                if self.prog.records[id as usize].fields.len() != 2 {
                    return Err("expected an optional Rust pair".into());
                }
                let mut parts = Vec::new();
                for field in ["0", "1"] {
                    let item = self.field(value.clone(), field)?;
                    let none = self.make_option(loc, item.ty, None)?;
                    let some = self.make_option(loc, item.ty, Some(item))?;
                    parts.push(self.branch(loc, flag.clone(), some, none)?);
                }
                self.tuple(loc, parts)?
            }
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
            ("unwrap_or_default", None) if self.prog.rust_enums.contains_key(&ty) || local_payload(self.prog, ty) => {
                // A user enum's default can have a nonzero discriminant.
                // Run any user-supplied initializer only for None.
                let fallback = self.default_value(loc, ty)?;
                self.branch(loc, flag, value, fallback)?
            }
            ("unwrap_or_default", None)
                if self.prog.rust_non_null.contains_key(&ty) || non_null::slice_pointer(self.prog, ty).is_some() =>
            {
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
    Wildcard,
    Tag(bool),
    Tuple(bool, Cursor<'a>),
    Nested(Box<Pattern<'a>>, TypeId),
    Alternatives(Vec<Pattern<'a>>),
    Payload {
        positive: bool,
        ty: TypeId,
        copy: bool,
        name: Option<&'a str>,
        ranges: Vec<Interval>,
    },
}

// Each level has one negative tag (Pending, None or Ok) and a positive
// tag (Ready, Some or Err). An unguarded binding covers its entire leaf.
// Scalar patterns contribute only the values they actually test.
#[derive(Default)]
struct Coverage {
    full: bool,
    ty: Option<TypeId>,
    ranges: Vec<Interval>,
}

impl Coverage {
    fn complete(&mut self, p: &Program) -> bool {
        if self.full {
            return true;
        }
        let Some(ty) = self.ty else { return false };
        if let Some(tags) = p.rust_enums.get(&ty) {
            // Enum patterns are points. Count only declared discriminants,
            // preserving the signed values of negative tags.
            return tags.len() <= self.ranges.len()
                && tags.iter().all(|&tag| {
                    let n = Interval::point(p, ty, tag).low;
                    self.ranges.iter().any(|range| range.low == n)
                });
        }
        self.ranges.sort_unstable_by_key(|r| r.low);
        let domain = Interval::domain(p, ty);
        let mut next = domain.low;
        for range in &self.ranges {
            if range.low > next {
                return false;
            }
            next = next.max(range.high + 1);
            if ty == RUST_CHAR && (0xd800..=0xdfff).contains(&next) {
                next = 0xe000;
            }
        }
        next > domain.high
    }
}

impl Pattern<'_> {
    // The deepest supported paths include Ready(Some(Ok(v))) and
    // Some(Err(InteriorNul { position })). A shallower positive leaf spans every
    // remaining slot, independently of how many nested arms preceded it.
    fn cover(&self, cases: &mut [Coverage]) {
        match self {
            Self::Wildcard => cases.iter_mut().for_each(|case| case.full = true),
            Self::Tag(false) | Self::Tuple(false, _) => cases[0].full = true,
            Self::Tag(true) | Self::Tuple(true, _) => cases[1..].iter_mut().for_each(|case| case.full = true),
            Self::Nested(inner, _) => inner.cover(&mut cases[1..]),
            Self::Alternatives(arms) => arms.iter().for_each(|arm| arm.cover(cases)),
            Self::Payload {
                positive, ty, ranges, ..
            } => {
                let slots = if *positive { &mut cases[1..] } else { &mut cases[..1] };
                for case in slots {
                    if ranges.is_empty() {
                        case.full = true;
                    } else {
                        case.ty = Some(*ty);
                        case.ranges.extend_from_slice(ranges);
                    }
                }
            }
        }
    }
}

/// A guard binding must have a lexical lifetime. An ordinary pattern
/// can instead initialize its scalar bindings inside the test.
pub(super) struct Condition {
    pub test: Expr,
    pub bindings: Vec<u32>,
    pub setup: Option<Stmt>,
    pub active: Option<Stmt>,
}

impl From<(Expr, Vec<u32>)> for Condition {
    fn from((test, bindings): (Expr, Vec<u32>)) -> Self {
        Self {
            test,
            bindings,
            setup: None,
            active: None,
        }
    }
}

impl<'a> Parser<'_, 'a> {
    fn tagged_pattern(
        &mut self,
        c: &mut Cursor<'a>,
        ty: TypeId,
        depth: usize,
        budget: &mut usize,
    ) -> Result<Pattern<'a>> {
        if depth > 2 {
            return Err("Rust pattern nesting limit".into());
        }
        c.eat("|");
        let first = self.tagged_variant(c, ty, depth, budget)?;
        if c.peek() != "|" {
            return Ok(first);
        }
        let mut arms = vec![first];
        while c.eat("|") {
            arms.push(self.tagged_variant(c, ty, depth, budget)?);
        }
        Ok(Pattern::Alternatives(arms))
    }

    fn tagged_variant(
        &mut self,
        c: &mut Cursor<'a>,
        ty: TypeId,
        depth: usize,
        budget: &mut usize,
    ) -> Result<Pattern<'a>> {
        *budget = budget.checked_sub(1).ok_or("Rust tagged pattern size limit")?;
        if c.eat("_") {
            return Ok(Pattern::Wildcard);
        }
        if cstr::with_nul_error(self.prog, ty) {
            let missing =
                cstr::error_variant(c, &self.names, self.module).ok_or("expected a FromBytesWithNulError variant")?;
            if missing {
                return Ok(Pattern::Tag(true));
            }
            let mut field = c.group("{")?;
            if field.t.last().is_some_and(|t| t.text == ",") {
                field.t = &field.t[..field.t.len() - 1];
            }
            let mut scan = field;
            if scan.eat("position") && scan.eat(":") {
                field = scan;
            } else if !matches!(field.peek(), "position" | "..") {
                return Err("expected the InteriorNul position".into());
            }
            return self.tagged_payload(false, UINT, field, depth, budget);
        }
        let (positive, inner_ty) = if let Some(&inner) = self.prog.rust_polls.get(&ty) {
            match self.poll_pattern(c) {
                Some(true) => (true, inner),
                Some(false) => return Ok(Pattern::Tag(false)),
                None => return Err("expected a Rust Poll variant".into()),
            }
        } else {
            let name = self.standard_pattern(c).ok_or("expected an unambiguous Rust variant")?;
            match (name, payload(self.prog, ty), self.prog.rust_results.get(&ty)) {
                ("Some", Some(inner), _) => (true, inner),
                ("None", Some(_), _) => return Ok(Pattern::Tag(false)),
                ("Ok", _, Some(&(ok, _))) => (false, ok),
                ("Err", _, Some(&(_, err))) => (true, err),
                _ => return Err("pattern and scrutinee types differ".into()),
            }
        };
        let mut inner = c.group("(")?;
        if inner.t.last().is_some_and(|t| t.text == ",") {
            inner.t = &inner.t[..inner.t.len() - 1];
        }
        let mut scan = inner;
        let nested = if cstr::with_nul_error(self.prog, inner_ty) {
            cstr::error_variant(&mut scan, &self.names, self.module).is_some()
        } else {
            !self.prog.rust_results.contains_key(&ty) && self.standard_pattern(&mut scan).is_some()
        };
        if positive && nested {
            let nested = self.tagged_pattern(&mut inner, inner_ty, depth + 1, budget)?;
            inner.done()?;
            return Ok(Pattern::Nested(Box::new(nested), inner_ty));
        }
        self.tagged_payload(positive, inner_ty, inner, depth, budget)
    }

    fn tagged_payload(
        &mut self,
        positive: bool,
        inner_ty: TypeId,
        mut inner: Cursor<'a>,
        depth: usize,
        budget: &mut usize,
    ) -> Result<Pattern<'a>> {
        if types::is_tuple(self.prog, inner_ty) && inner.peek() == "(" {
            *budget = budget
                .checked_sub(inner.t.len())
                .ok_or("Rust tuple pattern size limit")?;
            return Ok(Pattern::Tuple(positive, inner));
        }
        let copy = inner.eat("&");
        let selected = if copy {
            if !memory::is_ref(self.prog, inner_ty) {
                return Err("expected a reference payload".into());
            }
            let target = self.prog.pointee(inner_ty).unwrap();
            if !self.prog.is_arith(target) {
                return Err("unsupported Rust reference pattern".into());
            }
            target
        } else {
            inner_ty
        };
        if inner.t.len() == 1 && matches!(inner.peek(), "_" | "..") {
            return Ok(Pattern::Tag(positive));
        }
        if inner.peek() == "(" && inner.t.get(1).is_some_and(|t| t.text == ")") {
            inner.group("(")?.done()?;
            inner.done()?;
            if selected != VOID {
                return Err("expected a Rust unit payload".into());
            }
            return Ok(Pattern::Tag(positive));
        }
        let mut scan = inner;
        let mutable = scan.eat("mut");
        let name = scan.binding_name().ok().filter(|name| {
            matches!(scan.peek(), "" | "@")
                && !matches!(macros::spelling(name), "true" | "false" | "_" | "None")
                && !self.names.may_be_pattern(self.module, name)
        });
        if name.is_some() {
            inner = scan;
        } else if mutable {
            return Err("expected a Rust pattern binding".into());
        }
        let mut ranges = Vec::new();
        if name.is_none() || inner.eat("@") {
            if !(integer(selected)
                || matches!(selected, BOOL | RUST_CHAR)
                || self.prog.rust_enums.contains_key(&selected))
            {
                return Err("expected a scalar Rust pattern payload".into());
            }
            loop {
                *budget = budget.checked_sub(1).ok_or("Rust tagged pattern size limit")?;
                ranges.push(self.scalar_pattern(&mut inner, selected, depth)?);
                if !inner.eat("|") {
                    break;
                }
                if name.is_some() || copy || ranges.len() >= 64 {
                    return Err("complex Rust or-pattern".into());
                }
            }
            inner.done()?;
        }
        Ok(Pattern::Payload {
            positive,
            ty: selected,
            copy,
            name,
            ranges,
        })
    }

    // Unpack, project, and initialize each binding only on the active
    // branch. A typed read from an inactive payload can otherwise impose
    // invalid assumptions on the other variant's storage.
    fn bind_tagged(&mut self, pat: &Pattern<'a>, value: Expr, flag: Expr) -> Result<(Vec<Expr>, Vec<u32>)> {
        let loc = flag.loc;
        let success = || expr(loc, BOOL, EK::Const(1));
        let tag = |positive| {
            if positive {
                flag.clone()
            } else {
                Self::boolean(loc, EK::LogNot(Box::new(flag.clone())))
            }
        };
        let (positive, ty, copy, name, ranges) = match pat {
            Pattern::Wildcard => return Ok((vec![success()], vec![])),
            Pattern::Tag(positive) => return Ok((vec![tag(*positive)], vec![])),
            Pattern::Tuple(positive, pat) => {
                let mut test = tag(*positive);
                let mut scope = Vec::new();
                for (name, field) in self.payload_bindings(*pat, value)? {
                    scope.push(self.locals.len() as u32);
                    let (assign, _) = self.save(name, field);
                    test = self.binary("&&", test, then(assign, success()))?;
                }
                return Ok((vec![test], scope));
            }
            Pattern::Nested(inner, ty) => {
                // A Result can defer projecting its active payload,
                // whereas an Option already supplies the inner value.
                let value = self.project_result(value, *ty);
                let (init, payload, present) = self.unpack(value)?;
                let (tests, binding) = self.bind_tagged(inner, payload, present)?;
                let tests = tests
                    .into_iter()
                    .map(|test| self.binary("&&", flag.clone(), then(init.clone(), test)))
                    .collect::<Result<_>>()?;
                return Ok((tests, binding));
            }
            Pattern::Alternatives(arms) => {
                let mut tests = Vec::new();
                for arm in arms {
                    let (matches, binding) = self.bind_tagged(arm, value.clone(), flag.clone())?;
                    if !binding.is_empty() {
                        return Err("bindings in Rust tagged or-pattern".into());
                    }
                    tests.extend(matches);
                }
                return Ok((tests, vec![]));
            }
            Pattern::Payload {
                positive,
                ty,
                copy,
                name,
                ranges,
            } => (*positive, *ty, *copy, *name, ranges),
        };
        let value = if copy {
            self.load_pointee(loc, ty, value)
        } else {
            self.project_result(value, ty)
        };
        let mut tests = Vec::new();
        for range in ranges {
            tests.push(self.binary("&&", tag(positive), range.test(self.prog, value.clone()))?);
        }
        let Some(name) = name else { return Ok((tests, vec![])) };
        let test = tests.pop().unwrap_or_else(|| tag(positive));
        let id = self.locals.len() as u32;
        let test = if tagged::unit(self.prog, ty) {
            self.locals.push(Local { name: name.into(), ty });
            test
        } else {
            let (assign, _) = self.save(name, value);
            self.binary("&&", test, then(assign, success()))?
        };
        Ok((vec![test], vec![id]))
    }

    // A failed guard resumes at the next alternative. Overlapping
    // ranges can therefore execute one guard more than once.
    fn tagged_test(&mut self, tests: Vec<Expr>, guard: Option<Expr>) -> Result<Expr> {
        if tests.len() > 64 {
            return Err("complex Rust tagged or-pattern".into());
        }
        if tests.len() > 1
            && let Some(guard) = &guard
        {
            // Bound the expansion even for nested guarded matches.
            let mut pending = vec![guard];
            let mut budget = 4096 / tests.len();
            while let Some(node) = pending.pop() {
                budget = budget.checked_sub(1).ok_or("Rust pattern guard expansion limit")?;
                pending.extend(node.children());
            }
        }
        let mut condition = None;
        for mut test in tests {
            if let Some(guard) = &guard {
                test = self.binary("&&", test, guard.clone())?;
            }
            condition = Some(match condition {
                Some(prev) => self.binary("||", prev, test)?,
                None => test,
            });
        }
        condition.ok_or_else(|| "missing Rust tagged pattern".into())
    }

    /// Read a condition in an expression that cannot introduce
    /// a new guard owner on its successful edge.
    pub(super) fn condition(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<(Expr, Vec<u32>)> {
        let condition = self.statement_condition(c, depth)?;
        if condition.active.is_some() {
            return Err("unsupported Rust guard binding in an expression".into());
        }
        Ok((condition.test, condition.bindings))
    }

    fn guard_binding(&mut self, name: &str, value: Expr) -> (u32, Stmt) {
        let var = self.locals.len() as u32;
        self.locals.push(Local {
            name: name.into(),
            ty: value.ty,
        });
        let loc = value.loc;
        let kind = SK::Init {
            var,
            zero: false,
            items: vec![(0, value)],
        };
        (var, Stmt { loc, kind })
    }

    /// Matching a place borrows it for the tag check. Matching a value
    /// moves it into a temporary whose lifetime spans the selected arm.
    /// In particular, `{ slot }` and `slot` can both lower to a local load.
    fn guard_scrutinee(&mut self, x: Expr, source: Cursor<'a>) -> Result<(Option<Stmt>, Expr)> {
        if matches!(&x.kind, EK::Load(place) if matches!(place.kind, EK::Local(_))) && memory::place_operand(source)? {
            return Ok((None, x));
        }
        let (loc, ty) = (x.loc, x.ty);
        let (id, init) = self.guard_binding("<guard scrutinee>", x);
        let place = expr(loc, ty, EK::Local(id));
        Ok((Some(init), expr(loc, ty, EK::Load(Box::new(place)))))
    }

    pub(super) fn statement_condition(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Condition> {
        if !c.eat("let") {
            let cond = self.parse_expr(c, 1, depth)?;
            return Ok((self.resolve(cond, BOOL)?, vec![]).into());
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
            return self.tuple_condition(pattern, value, source).map(Into::into);
        }
        let mut scan = *c;
        if let Some((variant, deref)) = self.variant_path(&mut scan) {
            *c = scan;
            return self.variant_condition(c, &variant, deref, depth).map(Into::into);
        }
        let mut pattern = destructure::take_pattern(c, true)?;
        c.expect("=")?;
        let mut source = *c;
        let x = self.parse_expr(c, 1, depth)?;
        source.t = &source.t[..source.t.len() - c.t.len()];
        let pat = self.tagged_pattern(&mut pattern, x.ty, 0, &mut 192)?;
        pattern.done()?;
        if let Some(inner) = payload(self.prog, x.ty)
            && self.names.destructors.contains_key(&inner)
        {
            if let Pattern::Tag(some) = pat {
                // Some(_) and None only inspect the tag of a local.
                // A temporary would have its own cleanup scope.
                if !memory::place_operand(source)? {
                    return Err("expected an optional guard place".into());
                }
                let method = if some { "is_some" } else { "is_none" };
                return Ok((self.option_method(x, method, None)?, vec![]).into());
            }
            let Pattern::Payload {
                positive: true,
                copy: false,
                name: Some(name),
                ..
            } = pat
            else {
                return Err("expected a whole Rust guard binding in Some".into());
            };
            let (setup, source) = self.guard_scrutinee(x, source)?;
            let test = self.option_method(source.clone(), "is_some", None)?;
            let value = self.unwrap_guard(source, inner)?;
            let (id, active) = self.guard_binding(name, value);
            return Ok(Condition {
                test,
                bindings: vec![id],
                setup,
                active: Some(active),
            });
        }
        let (save, value, flag) = self.unpack(x)?;
        let (tests, binding) = self.bind_tagged(&pat, value, flag)?;
        Ok((then(save, self.tagged_test(tests, None)?), binding).into())
    }

    /// Preserve an arm as a statement block so guard cleanup can observe
    /// returns, assignments, breaks and the precise end of the arm.
    fn guard_arm_body(
        &mut self,
        arms: &mut Cursor<'a>,
        end: stmt::BlockTail,
        depth: usize,
        binding: Option<Stmt>,
    ) -> Result<Stmt> {
        let body = if arms.peek() == "{" {
            arms.group("{")?
        } else {
            let mut body = *arms;
            while !arms.t.is_empty() && arms.peek() != "," {
                match arms.peek() {
                    "(" | "[" | "{" => {
                        arms.group(arms.peek())?;
                    }
                    ";" => return Err("expected a single Rust match arm expression".into()),
                    _ => {
                        arms.next()?;
                    }
                }
            }
            body.t = &body.t[..body.t.len() - arms.t.len()];
            if body.t.is_empty() {
                return Err("missing Rust match arm".into());
            }
            body
        };
        arms.eat(",");
        self.temporary_scope(|p| p.block_body(body, end, depth + 1, binding))
    }

    /// A guard option has two cases. Each arm covers one tag, or a
    /// final catch-all covers all remaining cases. No guard or partial
    /// pattern may inspect a payload and then resume matching.
    ///
    /// `last`: the match is the last expression of its block. A scrutinee
    /// that is a temporary then lives as long as the edition says. That
    /// shows only where an arm leaves the guard in it: one that binds the
    /// payload, or the whole value, has moved the guard out, and a `None`
    /// has none.
    pub(super) fn guard_match(
        &mut self,
        input: pattern::Match<'a>,
        inner: TypeId,
        end: stmt::BlockTail,
        last: bool,
        depth: usize,
    ) -> Result<SK> {
        let pattern::Match {
            loc,
            source,
            test,
            mut arms,
        } = input;
        // `match { slot }` moves the variable into the temporary: it owns
        // nothing from then on.
        let moved = match source.t {
            [open, name, close] if open.text == "{" && close.text == "}" => self.scoped_id(name.text),
            _ => None,
        };
        let (setup, slot) = self.guard_scrutinee(test, source)?;
        let present = self.option_method(slot.clone(), "is_some", None)?;
        let mut steps = Vec::new();
        let temporary = setup.is_some();
        steps.extend(setup);
        let mut first: Option<(bool, Stmt)> = None;
        let mut kept = false;
        loop {
            arms.skip_lints()?;
            let mut scan = arms;
            scan.eat("mut");
            let (tag, binding) = if !matches!(scan.peek(), "Some" | "None" | "_" | "true" | "false")
                && scan.t.get(1).is_some_and(|t| t.text == "=>")
            {
                let name = scan.binding_name()?;
                if self.names.may_be_pattern(self.module, name) {
                    return Err("ambiguous Rust option binding".into());
                }
                arms = scan;
                (None, Some(self.guard_binding(name, slot.clone())))
            } else {
                match self.tagged_pattern(&mut arms, slot.ty, 0, &mut 192)? {
                    Pattern::Tag(some) => (Some(some), None),
                    Pattern::Wildcard => (None, None),
                    Pattern::Payload {
                        positive: true,
                        copy: false,
                        name: Some(name),
                        ..
                    } => {
                        let value = self.unwrap_guard(slot.clone(), inner)?;
                        (Some(true), Some(self.guard_binding(name, value)))
                    }
                    _ => return Err("expected a whole optional Rust guard pattern".into()),
                }
            };
            arms.expect("=>")?;
            // The arm is taken with a guard in the scrutinee: it names
            // `Some`, or it is the arm for whatever the first is not.
            let some = match (&first, tag) {
                (None, Some(some)) => some,
                (None, None) => true,
                (Some((earlier, _)), _) => !earlier,
            };
            kept |= some && binding.is_none();
            let start = self.scope.len();
            if let Some((id, _)) = &binding {
                self.scope.push(*id);
            }
            let body = self.guard_arm_body(&mut arms, end, depth, binding.map(|(_, init)| init))?;
            self.scope.truncate(start);
            if let Some((some, earlier)) = first {
                if tag == Some(some) {
                    return Err("duplicate Rust guard match arm".into());
                }
                let (yes, no) = if some { (earlier, body) } else { (body, earlier) };
                steps.push(Stmt {
                    loc,
                    kind: SK::If(present, Box::new(yes), Some(Box::new(no))),
                });
                break;
            }
            if let Some(some) = tag {
                first = Some((some, body));
            } else {
                // Even a wildcard must refer to a live owner.
                steps.push(Stmt {
                    loc,
                    kind: SK::Expr(present),
                });
                steps.push(body);
                break;
            }
        }
        arms.done()?;
        if last && temporary && kept {
            self.tail_temporary(moved)?;
        }
        Ok(SK::Block(steps))
    }

    pub(super) fn option_match(&mut self, test: Expr, mut arms: Cursor<'a>, depth: usize) -> Result<Expr> {
        let loc = test.loc;
        let ty = test.ty;
        let (save, value, flag) = self.unpack(test)?;
        let mut covered: [Coverage; 4] = Default::default();
        let mut budget = 192;
        let mut branches = Vec::new();
        let result = loop {
            if branches.len() + depth > 64 || arms.t.is_empty() {
                return Err("expected an exhaustive Option match within nesting limit".into());
            }
            arms.skip_lints()?;
            let pat = self.tagged_pattern(&mut arms, ty, 0, &mut budget)?;
            let (tests, binding) = self.bind_tagged(&pat, value.clone(), flag.clone())?;
            let start = self.scope.len();
            self.scope.extend(&binding);
            let guarded = arms.eat("if");
            let guard = if guarded {
                let pending = self.control.pending.len();
                let guard = self.parse_expr(&mut arms, 1, depth + 1)?;
                if tests.len() > 1 && self.control.pending.len() != pending {
                    return Err("control transfer in a Rust or-pattern guard".into());
                }
                Some(guard)
            } else {
                pat.cover(&mut covered);
                None
            };
            let cond = self.tagged_test(tests, guard)?;
            arms.expect("=>")?;
            let (body, block) = self.match_arm_body(&mut arms, depth)?;
            self.scope.truncate(start);
            if !arms.eat(",") && !block {
                arms.done()?;
            }
            if arms.t.is_empty() && !guarded && covered.iter_mut().all(|case| case.complete(self.prog)) {
                // The last test is known to succeed, but its binding
                // still needs to be initialized before evaluating the body.
                break if binding.is_empty() { body } else { then(cond, body) };
            }
            branches.push((cond, body));
        };
        self.finish_match(loc, save, branches, result)
    }
}
