//! NonZeroU32 and NonZeroI32 have every bit pattern except zero. Their
//! Options use that spare pattern for None, including at ABI boundaries.

use super::{
    expr::{cast, expr},
    *,
};

pub(crate) fn base(ty: TypeId) -> Option<TypeId> {
    match ty {
        RUST_NONZERO_U32 => Some(UINT),
        RUST_NONZERO_I32 => Some(INT),
        _ => None,
    }
}

pub(super) fn path(item: &str) -> Option<TypeId> {
    match item {
        "num::NonZeroU32" => Some(RUST_NONZERO_U32),
        "num::NonZeroI32" => Some(RUST_NONZERO_I32),
        _ => None,
    }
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
pub(crate) fn array(p: &Program, ty: TypeId) -> bool {
    memory::fixed(p, ty).is_some_and(|(elem, _)| base(elem).is_some())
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

/// The primitive's spelling matters. usize and isize share their Thumb
/// widths with u32 and i32, but are different Rust type arguments.
pub(super) fn generic(c: &mut Tokens<'_, '_>, names: &Names, module: &str, outer: usize) -> Result<TypeId> {
    c.expect("<")?;
    let mut name = c.ident()?.to_owned();
    while c.eat("::") {
        name = modules::join(&name, c.ident()?);
    }
    finish(c, outer + 1)?;
    match names.primitive_name(module, &name) {
        Some("u32") => Ok(RUST_NONZERO_U32),
        Some("i32") => Ok(RUST_NONZERO_I32),
        _ => Err("unsupported Rust NonZero type argument".into()),
    }
}

pub(super) fn word(c: &mut Tokens<'_, '_>, names: &Names, module: &str, outer: usize) -> Option<TypeId> {
    let mut scan = *c;
    let path = methods::qualified(&mut scan, names, module).ok()?;
    let ty = if names.core_path(&path) == Some("num::NonZero") {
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
    if !prelude && names.core_path(&path) != Some("option::Option") {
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
                    if self.names.core_path(&path)? != "num::NonZero" {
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
                    if self.names.core_path(owner) == Some("num::NonZero") {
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
            ("MIN", Some(ty)) => Item::Constant(
                ty,
                if ty == RUST_NONZERO_I32 {
                    i32::MIN as u32 as u64
                } else {
                    1
                },
            ),
            ("MAX", Some(ty)) => Item::Constant(
                ty,
                if ty == RUST_NONZERO_I32 {
                    i32::MAX as u64
                } else {
                    u32::MAX as u64
                },
            ),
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
                let ty = match input {
                    UINT => RUST_NONZERO_U32,
                    INT => RUST_NONZERO_I32,
                    _ => return Err("expected a typed 32-bit NonZero input".into()),
                };
                option::option_type(self.prog, ty)?
            }
            Item::Get(_) => base(input).ok_or("expected a NonZero word")?,
            Item::Constant(..) => return Err("NonZero constant is not callable".into()),
        };
        Ok(cast(self.resolve(value, input)?, to))
    }

    /// Option orders None before every Some. For a signed payload zero
    /// is in the middle of the raw domain. Give None a rank below i32::MIN.
    pub(super) fn signed_niche_rank(&mut self, x: Expr) -> Result<Expr> {
        let loc = x.loc;
        let (save, word) = self.save("<optional word>", cast(x, INT));
        let present = self.binary("!=", word.clone(), expr(loc, INT, EK::Const(0)))?;
        let rank = expr(
            loc,
            LLONG,
            EK::Cond(
                Box::new(present),
                Box::new(cast(word, LLONG)),
                Box::new(expr(loc, LLONG, EK::Const(i64::MIN as u64))),
            ),
        );
        Ok(block_expr::sequence(save, rank))
    }
}
