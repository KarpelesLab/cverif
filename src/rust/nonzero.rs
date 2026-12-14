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

impl<'a> Parser<'_, 'a> {
    pub(super) fn nonzero_item(
        &mut self,
        loc: Loc,
        path: &str,
        c: &mut Cursor<'a>,
        depth: usize,
    ) -> Result<Option<Expr>> {
        let Some((owner, item)) = path.rsplit_once("::") else {
            return Ok(None);
        };
        if !matches!(item, "new" | "get" | "MIN" | "MAX") || self.functions.contains_key(path) {
            return Ok(None);
        }
        let Some(ty) = self.names.scalar_type(owner)? else {
            return Ok(None);
        };
        let Some(raw) = base(ty) else { return Ok(None) };
        self.core_paths = true;
        let result = match item {
            "MIN" => expr(loc, ty, EK::Const(if raw == INT { i32::MIN as u32 as u64 } else { 1 })),
            "MAX" => expr(
                loc,
                ty,
                EK::Const(if raw == INT { i32::MAX as u64 } else { u32::MAX as u64 }),
            ),
            _ => {
                let mut args = c.group("(")?;
                let arg_ty = if item == "new" { raw } else { ty };
                let value = self.value_at(&mut args, Some(arg_ty), depth + 1)?;
                args.eat(",");
                args.done()?;
                if item == "new" {
                    // Every input is valid. Zero maps directly to None.
                    cast(value, option::option_type(self.prog, ty)?)
                } else {
                    cast(value, raw)
                }
            }
        };
        Ok(Some(result))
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
