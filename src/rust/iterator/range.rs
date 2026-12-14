//! Range sources for iterator adapters. The ordinary range loop in
//! stmt.rs can also traverse ranges too large to have a usize length.

use super::*;
use crate::rust::expr::{INFER, cast};

/// A range operator inside another expression, for example a slice
/// subscript, does not introduce a range iterator.
pub(super) fn operator(mut src: Cursor<'_>) -> Result<Option<bool>> {
    while !src.t.is_empty() {
        match src.peek() {
            "(" | "[" | "{" => {
                src.group(src.peek())?;
            }
            ".." | "..=" => return Ok(Some(src.peek() == "..=")),
            _ => {
                src.next()?;
            }
        }
    }
    Ok(None)
}

fn arithmetic(a: Expr, op: BinOp, b: Expr) -> Expr {
    expr(a.loc, a.ty, EK::Bin(op, Box::new(a), Box::new(b)))
}

// Ordinals of char ranges omit the UTF-16 surrogate interval.
fn unicode(x: Expr, encode: bool) -> Expr {
    let loc = x.loc;
    let boundary = expr(loc, UINT, EK::Const(0xd800));
    let gap = expr(loc, UINT, EK::Const(0x800));
    let earlier = Parser::boolean(loc, EK::Bin(BinOp::Lt, Box::new(x.clone()), Box::new(boundary)));
    let after = offset(x.clone(), if encode { BinOp::Sub } else { BinOp::Add }, gap);
    expr(loc, UINT, EK::Cond(Box::new(earlier), Box::new(x), Box::new(after)))
}

pub(super) fn element(base: Expr, pos: Expr, ty: TypeId) -> Expr {
    let pos = cast(pos, base.ty);
    let x = arithmetic(base, BinOp::Add, pos);
    let x = if ty == RUST_CHAR { unicode(x, false) } else { x };
    cast(x, ty)
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn range_source(
        &mut self,
        src: Cursor<'a>,
        setup: &mut Vec<Stmt>,
    ) -> Result<Option<(Expr, TypeId, Expr, Cursor<'a>)>> {
        let mut suffix = src;
        let (mut range, inclusive) = if let Some(inclusive) = operator(src)? {
            // A bare range used as the second input to zip.
            suffix.t = &[];
            (src, inclusive)
        } else if src.peek() == "(" {
            let inner = suffix.group("(")?;
            let Some(inclusive) = operator(inner)? else {
                return Ok(None);
            };
            if !suffix.t.is_empty() {
                self.check_memory_method("range iterator")?;
            }
            (inner, inclusive)
        } else {
            return Ok(None);
        };
        let (lo, hi) = self.bounds(&mut range, inclusive)?;
        range.done()?;
        let loc = lo.loc;
        let ty = lo.ty;
        // For small unsuffixed literals every integer type agrees on the
        // ordinal sequence. Leave the item type open to uses in the body.
        if ty == INFER && ![&lo, &hi].iter().all(|x| matches!(x.kind, EK::Const(0..=127))) {
            return Err("range adapters need typed bounds".into());
        }
        let (lo, hi) = self.unify(lo, hi, UINT)?;
        let lo = self.iter_binding(setup, "<range lower>", lo);
        let hi = self.iter_binding(setup, "<range upper>", hi);
        let nonempty = self.binary(if inclusive { "<=" } else { "<" }, lo.clone(), hi.clone())?;
        let word = if matches!(ty, ULLONG | LLONG) { ULLONG } else { UINT };
        let encode = |bound: Expr| {
            let x = cast(bound, word);
            if ty == RUST_CHAR { unicode(x, true) } else { x }
        };
        let lo = encode(lo);
        // Subtract and add in the corresponding unsigned type. Signed
        // ranges spanning zero have the same distance modulo the width.
        let distance = arithmetic(encode(hi), BinOp::Sub, lo.clone());
        if inclusive || word == ULLONG {
            let max = expr(loc, word, EK::Const(u64::from(u32::MAX) - u64::from(inclusive)));
            let fits = self.binary("<=", distance.clone(), max)?;
            let empty = Self::boolean(loc, EK::LogNot(Box::new(nonempty.clone())));
            let valid = self.binary("||", empty, fits)?;
            let guard = self.builtin("__builtin_rust.assert".into(), VOID, vec![valid]);
            setup.push(Stmt {
                loc,
                kind: SK::Expr(guard),
            });
        }
        let count = cast(distance, UINT);
        let count = if inclusive {
            offset(count, BinOp::Add, expr(loc, UINT, EK::Const(1)))
        } else {
            count
        };
        let zero = expr(loc, UINT, EK::Const(0));
        let n = expr(loc, UINT, EK::Cond(Box::new(nonempty), Box::new(count), Box::new(zero)));
        let n = self.iter_binding(setup, "<range length>", n);
        Ok(Some((lo, ty, n, suffix)))
    }
}
