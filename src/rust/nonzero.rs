//! NonZero integers admit every bit pattern except zero. Their
//! Options use that spare pattern for None, including at ABI boundaries.

use super::{
    expr::{cast, expr},
    *,
};

use crate::term::{T, Terms};

pub(crate) fn base(ty: TypeId) -> Option<TypeId> {
    let index = ty.checked_sub(RUST_NONZERO_START)?;
    RUST_NONZERO_BASES.get(index as usize).copied()
}

fn from_raw(raw: TypeId) -> Option<TypeId> {
    let index = RUST_NONZERO_BASES.iter().position(|&base| base == raw)?;
    Some(RUST_NONZERO_START + index as TypeId)
}

pub(super) fn path(item: &str) -> Option<TypeId> {
    let raw = match item.strip_prefix("num::NonZero")? {
        "U8" => UCHAR,
        "I8" => SCHAR,
        "U16" => USHORT,
        "I16" => SHORT,
        "U32" | "Usize" => UINT,
        "I32" | "Isize" => INT,
        "U64" => ULLONG,
        "I64" => LLONG,
        _ => return None,
    };
    from_raw(raw)
}

pub(super) fn niche(p: &Program, ty: TypeId) -> bool {
    option::payload(p, ty).and_then(base).is_some()
}

/// Include the element type of borrowed or by-value storage when
/// reporting the layout assumptions used by a function.
pub(super) fn stored(p: &Program, ty: TypeId) -> TypeId {
    let ty = memory::slice_elem(p, ty).or_else(|| p.pointee(ty)).unwrap_or(ty);
    memory::fixed(p, ty).map_or(ty, |(elem, _)| elem)
}

/// Restrict the contents of a by-value array at entry. A caller-owned
/// copy lives in private memory, so a later load cannot introduce this
/// precondition. An optional element must still admit zero.
pub(crate) fn assume_array(p: &Program, ty: TypeId, tm: &mut Terms, words: &[T], pre: &mut Vec<T>) {
    let Some((elem, count)) = memory::fixed(p, ty) else {
        return;
    };
    if base(elem).is_none() {
        return;
    }
    let width = p.bits(elem);
    for i in 0..count as usize {
        let bits = i * width as usize;
        let index = bits / 32;
        let value = if width == 64 {
            tm.concat(words[index + 1], words[index])
        } else {
            tm.extract(words[index], (bits % 32) as u8, width)
        };
        pre.push(tm.nonzero(value));
    }
}

/// Close a known number of nested type arguments. The lexer joins two
/// adjacent closers, as in Option<NonZero<u32>>. Keep shift operators in
/// expressions untouched.
pub(super) fn finish(c: &mut Tokens<'_, '_>, mut levels: usize) -> Result<()> {
    while levels != 0 {
        c.eat(",");
        if levels >= 2 && c.eat(">>") {
            levels -= 2;
        } else {
            c.expect(">")?;
            levels -= 1;
        }
    }
    Ok(())
}

/// Resolve the primitive name before lowering to its Thumb width.
pub(super) fn generic(c: &mut Tokens<'_, '_>, names: &Names, module: &str, outer: usize) -> Result<TypeId> {
    c.expect("<")?;
    let mut name = c.ident()?.to_owned();
    while c.eat("::") {
        name = modules::join(&name, c.ident()?);
    }
    finish(c, outer + 1)?;
    names
        .primitive_name(module, &name)
        .and_then(primitive)
        .and_then(from_raw)
        .ok_or_else(|| "unsupported Rust NonZero type argument".into())
}

pub(super) fn word(c: &mut Tokens<'_, '_>, names: &Names, module: &str, outer: usize) -> Option<TypeId> {
    let mut scan = *c;
    let path = methods::qualified(&mut scan, names, module).ok()?;
    let ty = if names.standard_item(&path) == Some("num::NonZero") {
        generic(&mut scan, names, module, outer).ok()?
    } else {
        let ty = names.scalar_type(&path).ok()??;
        base(ty)?;
        finish(&mut scan, outer).ok()?;
        ty
    };
    *c = scan;
    Some(ty)
}

/// Parse Option types whose first word uses zero for None. NonNull
/// slices have a second word, and their layout stays private to Rust.
pub(super) fn optional(
    c: &mut Tokens<'_, '_>,
    prog: &mut Program,
    names: &Names,
    module: &str,
    outer: usize,
) -> Option<TypeId> {
    if c.peek() != "::" && !c.t.get(1).is_some_and(|t| matches!(t.text, "<" | "::")) {
        return None;
    }
    let mut scan = *c;
    let prelude = c.peek() == "Option"
        && c.t[1].text == "<"
        && !names.may_be_pattern(module, "Option")
        && !names.prelude_shadows.contains(&modules::join(module, "Option"));
    let path = methods::qualified(&mut scan, names, module).ok()?;
    if !prelude && names.standard_item(&path) != Some("option::Option") {
        return None;
    }
    let ty = optional_argument(&mut scan, prog, names, module, outer)?;
    *c = scan;
    Some(ty)
}

/// The caller has resolved the Option name. Consume its argument only
/// when it is one of the pointer or integer types with a zero niche.
pub(super) fn optional_argument(
    c: &mut Tokens<'_, '_>,
    prog: &mut Program,
    names: &Names,
    module: &str,
    outer: usize,
) -> Option<TypeId> {
    let mut scan = *c;
    scan.expect("<").ok()?;
    let inner = word(&mut scan, names, module, outer + 1)
        .or_else(|| non_null::word(&mut scan, prog, names, module, outer + 1))?;
    let ty = option::option_type(prog, inner).ok()?;
    *c = scan;
    Some(ty)
}

/// The owner may be inferred from a typed argument to NonZero::new or
/// NonZero::get. A named or explicitly specialized owner fixes the type.
#[derive(Clone, Copy)]
pub(super) enum Item<'a> {
    New(Option<TypeId>),
    Get(Option<TypeId>),
    Method(Method<'a>),
    Constant(TypeId, u64),
}

impl Item<'_> {
    fn input(self) -> Option<TypeId> {
        match self {
            Self::New(ty) => ty.and_then(base),
            Self::Get(ty) => ty,
            Self::Method(m) => Some(m.owner),
            Self::Constant(..) => None,
        }
    }
}

impl<'a> Parser<'_, 'a> {
    /// Handle both expression paths and callbacks. Only commit to this
    /// parse after resolving the exact standard owner and associated item.
    pub(super) fn nonzero_member(&mut self, c: &mut Cursor<'a>) -> Option<Item<'a>> {
        let mut scan = *c;
        let (owner, item) = if scan.eat("<") {
            let ty = word(&mut scan, &self.names, self.module, 1)?;
            scan.expect("::").ok()?;
            (Some(ty), scan.ident().ok()?)
        } else {
            if scan.t.get(1)?.text != "::" {
                return None;
            }
            let mut name = scan.ident().ok()?.to_owned();
            loop {
                scan.expect("::").ok()?;
                if scan.peek() == "<" {
                    let path = self.names.resolve(self.module, &name).ok()?;
                    if self.names.standard_item(&path)? != "num::NonZero" {
                        return None;
                    }
                    let ty = generic(&mut scan, &self.names, self.module, 0).ok()?;
                    scan.expect("::").ok()?;
                    break (Some(ty), scan.ident().ok()?);
                }
                let item = scan.ident().ok()?;
                name.push_str("::");
                name.push_str(item);
                if scan.peek() != "::" {
                    let path = self.names.resolve(self.module, &name).ok()?;
                    if self.functions.contains_key(&path) {
                        return None;
                    }
                    let (owner, _) = path.rsplit_once("::")?;
                    if self.names.standard_item(owner) == Some("num::NonZero") {
                        break (None, item);
                    }
                    let ty = self.names.scalar_type(owner).ok()??;
                    base(ty)?;
                    break (Some(ty), item);
                }
            }
        };
        let resolved = match (item, owner) {
            ("new", _) => Item::New(owner),
            ("get", _) => Item::Get(owner),
            ("BITS", Some(ty)) => Item::Constant(UINT, u64::from(self.prog.bits(ty))),
            ("MIN" | "MAX", Some(ty)) => {
                let width = self.prog.bits(ty);
                let signed = self.prog.is_signed(ty);
                let n = match item {
                    "MIN" if signed => 1 << (width - 1),
                    "MIN" => 1,
                    _ => u64::MAX >> (64 - width + u8::from(signed)),
                };
                Item::Constant(ty, n)
            }
            (name, Some(ty)) => Item::Method(Method::resolve(self.prog, ty, name)?),
            _ => return None,
        };
        *c = scan;
        self.core_paths = true;
        Some(resolved)
    }

    pub(super) fn nonzero_item(&mut self, loc: Loc, item: Item<'_>, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        if let Item::Constant(ty, n) = item {
            return Ok(expr(loc, ty, EK::Const(n)));
        }
        let mut args = c.group("(")?;
        let value = self.value_at(&mut args, item.input(), depth + 1)?;
        if let Item::Method(method) = item {
            if method.rhs.is_some() {
                args.expect(",")?;
            } else {
                args.eat(",");
            }
            return self.nonzero_method(method, value, args, depth);
        }
        args.eat(",");
        args.done()?;
        self.convert_nonzero(item, value)
    }

    /// Both conversions preserve all bits. In particular, new accepts
    /// every raw input and maps zero directly to None.
    pub(super) fn convert_nonzero(&mut self, item: Item<'_>, value: Expr) -> Result<Expr> {
        let input = item.input().unwrap_or(value.ty);
        let to = match item {
            Item::New(_) => {
                let ty = from_raw(input).ok_or("expected a supported integer for NonZero::new")?;
                option::option_type(self.prog, ty)?
            }
            Item::Get(_) => base(input).ok_or("expected a NonZero word")?,
            Item::Method(method) => {
                let value = self.resolve(value, input)?;
                if method.rhs.is_some() {
                    return Err("expected a unary NonZero callback".into());
                }
                return self.apply_nonzero_method(method, value, None);
            }
            Item::Constant(..) => return Err("NonZero constant is not callable".into()),
        };
        Ok(cast(self.resolve(value, input)?, to))
    }

    /// Order None before every Some, including the signed minimum. Save
    /// both operands in source order before swapping for > or >=. This
    /// needs no extra sentinel value, even when all 64 bits are in use.
    pub(super) fn signed_niche_compare(&mut self, s: &str, a: Expr, b: Expr, raw: TypeId) -> Result<Expr> {
        let zero = expr(a.loc, raw, EK::Const(0));
        let (first, a) = self.save("<optional lhs>", cast(a, raw));
        let (second, b) = self.save("<optional rhs>", cast(b, raw));
        let (a, b) = if s.starts_with('>') { (b, a) } else { (a, b) };
        let left_none = self.binary("==", a.clone(), zero.clone())?;
        let right_some = self.binary("!=", b.clone(), zero)?;
        let result = if s.ends_with('=') {
            let le = self.binary("<=", a, b)?;
            let both = self.binary("&", right_some, le)?;
            self.binary("|", left_none, both)?
        } else {
            let lt = self.binary("<", a, b)?;
            let either = self.binary("|", left_none, lt)?;
            self.binary("&", right_some, either)?
        };
        Ok(block_expr::sequence(first, block_expr::sequence(second, result)))
    }
}

/// Resolve the exact argument and result types before lowering anything
/// to primitive arithmetic. Addition accepts a possibly zero rhs.
/// Multiplication and division require two NonZero operands.
#[derive(Clone, Copy)]
pub(super) struct Method<'a> {
    owner: TypeId,
    name: &'a str,
    rhs: Option<TypeId>,
    output: TypeId,
}

impl<'a> Method<'a> {
    pub(super) fn resolve(p: &Program, owner: TypeId, name: &'a str) -> Option<Self> {
        let signed = p.is_signed(owner);
        let other_sign = || {
            let raw = RUST_NONZERO_BASES
                .into_iter()
                .find(|&t| p.bits(t) == p.bits(owner) && p.is_signed(t) != signed)?;
            from_raw(raw)
        };
        let (rhs, output) = match name {
            "leading_zeros" | "trailing_zeros" | "highest_one" | "lowest_one" => (None, UINT),
            "isolate_highest_one" | "isolate_lowest_one" => (None, owner),
            "count_ones" => (None, from_raw(UINT)?),
            "checked_mul" | "saturating_mul" => (Some(owner), owner),
            "checked_pow" | "saturating_pow" => (Some(UINT), owner),
            "checked_add" | "saturating_add" if !signed => (Some(base(owner)?), owner),
            "midpoint" | "div_ceil" if !signed => (Some(owner), owner),
            "is_power_of_two" if !signed => (None, BOOL),
            "bit_width" if !signed => (None, from_raw(UINT)?),
            "cast_signed" if !signed => (None, other_sign()?),
            "cast_unsigned" | "unsigned_abs" if signed => (None, other_sign()?),
            "is_negative" | "is_positive" if signed => (None, BOOL),
            "abs" | "checked_abs" | "checked_neg" | "saturating_abs" | "saturating_neg" | "wrapping_abs"
            | "wrapping_neg" | "overflowing_abs" | "overflowing_neg"
                if signed =>
            {
                (None, owner)
            }
            _ => return None,
        };
        Some(Self {
            owner,
            name,
            rhs,
            output,
        })
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn nonzero_method(
        &mut self,
        method: Method<'_>,
        a: Expr,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let rhs = if let Some(ty) = method.rhs {
            let x = self.value_at(&mut args, Some(ty), depth + 1)?;
            args.eat(",");
            Some(cast(x, base(ty).unwrap_or(ty)))
        } else {
            None
        };
        args.done()?;
        self.apply_nonzero_method(method, a, rhs)
    }

    fn apply_nonzero_method(&mut self, method: Method<'_>, a: Expr, b: Option<Expr>) -> Result<Expr> {
        let Method {
            owner, name, output, ..
        } = method;
        let loc = a.loc;
        let ty = base(owner).unwrap();
        let a = cast(a, ty);
        let one = || expr(loc, ty, EK::Const(1));
        let width = u64::from(self.prog.bits(ty));
        let bits = |n| expr(loc, UINT, EK::Const(n));
        let value = match name {
            "cast_unsigned" | "cast_signed" => a,
            "div_ceil" => {
                // For positive integers this identity avoids overflowing
                // x + y - 1. Both adjustments are in range.
                let prev = self.integer_method(a, "wrapping_sub", Some(one()))?;
                let q = self.integer_method(prev, "wrapping_div", b)?;
                self.integer_method(q, "wrapping_add", Some(one()))?
            }
            "lowest_one" => self.integer_method(a, "trailing_zeros", None)?,
            "isolate_lowest_one" => {
                let n = self.integer_method(a, "trailing_zeros", None)?;
                self.integer_method(one(), "wrapping_shl", Some(n))?
            }
            "highest_one" | "isolate_highest_one" | "bit_width" => {
                let n = self.integer_method(a, "leading_zeros", None)?;
                let end = if name == "bit_width" { width } else { width - 1 };
                let n = self.integer_method(bits(end), "wrapping_sub", Some(n))?;
                if name == "isolate_highest_one" {
                    self.integer_method(one(), "wrapping_shl", Some(n))?
                } else {
                    n
                }
            }
            _ if name.starts_with("checked_") || name.starts_with("overflowing_") => {
                return self.fallible_integer(a, name, b, output);
            }
            _ => self.integer_method(a, name, b)?,
        };
        Ok(cast(value, output))
    }
}
