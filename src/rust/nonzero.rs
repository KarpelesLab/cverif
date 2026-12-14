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
fn finish(c: &mut Tokens<'_, '_>, mut levels: usize) -> Result<()> {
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

/// Only expose Option<T> in aliases, layout queries and referenced
/// storage when its physical representation is the NonZero word.
pub(super) fn optional(
    c: &mut Tokens<'_, '_>,
    prog: &mut Program,
    names: &Names,
    module: &str,
    outer: usize,
) -> Option<TypeId> {
    if !c.t.get(1).is_some_and(|t| matches!(t.text, "<" | "::")) {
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
    scan.expect("<").ok()?;
    let inner = word(&mut scan, names, module, outer + 1)?;
    let ty = option::option_type(prog, inner).ok()?;
    *c = scan;
    Some(ty)
}

/// The owner may be inferred from a typed argument to NonZero::new or
/// NonZero::get. A named or explicitly specialized owner fixes the type.
#[derive(Clone, Copy)]
pub(super) enum Item {
    New(Option<TypeId>),
    Get(Option<TypeId>),
    Constant(TypeId, u64),
}

impl Item {
    fn input(self) -> Option<TypeId> {
        match self {
            Self::New(ty) => ty.and_then(base),
            Self::Get(ty) => ty,
            Self::Constant(..) => None,
        }
    }
}

impl<'a> Parser<'_, 'a> {
    /// Handle both expression paths and callbacks. Only commit to this
    /// parse after resolving the exact standard owner and associated item.
    pub(super) fn nonzero_member(&mut self, c: &mut Cursor<'a>) -> Option<Item> {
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
                    if !matches!(item, "new" | "get" | "MIN" | "MAX") {
                        return None;
                    }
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
            _ => return None,
        };
        *c = scan;
        self.core_paths = true;
        Some(resolved)
    }

    pub(super) fn nonzero_item(&mut self, loc: Loc, item: Item, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        if let Item::Constant(ty, n) = item {
            return Ok(expr(loc, ty, EK::Const(n)));
        }
        let mut args = c.group("(")?;
        let value = self.value_at(&mut args, item.input(), depth + 1)?;
        args.eat(",");
        args.done()?;
        self.convert_nonzero(item, value)
    }

    /// Both conversions preserve all bits. In particular, new accepts
    /// every raw input and maps zero directly to None.
    pub(super) fn convert_nonzero(&mut self, item: Item, value: Expr) -> Result<Expr> {
        let input = item.input().unwrap_or(value.ty);
        let to = match item {
            Item::New(_) => {
                let ty = from_raw(input).ok_or("expected a supported integer for NonZero::new")?;
                option::option_type(self.prog, ty)?
            }
            Item::Get(_) => base(input).ok_or("expected a NonZero word")?,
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
