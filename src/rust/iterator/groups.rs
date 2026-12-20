//! Views produced by slice chunks and windows.

use super::*;

#[derive(PartialEq)]
pub(super) enum Kind {
    Windows,
    ArrayWindows(TypeId),
    Chunks { reverse: bool, exact: bool },
}

impl Kind {
    pub(super) fn parse(name: &str) -> Option<Self> {
        match name {
            "windows" => Some(Self::Windows),
            "chunks" | "chunks_mut" | "chunks_exact" | "chunks_exact_mut" | "rchunks" | "rchunks_mut"
            | "rchunks_exact" | "rchunks_exact_mut" => Some(Self::Chunks {
                reverse: name.starts_with('r'),
                exact: name.contains("_exact"),
            }),
            _ => None,
        }
    }

    pub(super) fn count(&self, parser: &mut Parser<'_, '_>, len: Expr, width: Expr) -> Result<Expr> {
        match self {
            Self::Chunks { exact: false, .. } => parser.step_count(len, width),
            Self::Chunks { exact: true, .. } => Ok(offset(len, BinOp::Div, width)),
            Self::Windows | Self::ArrayWindows(_) => {
                let loc = len.loc;
                let zero = expr(loc, UINT, EK::Const(0));
                let one = expr(loc, UINT, EK::Const(1));
                let small = parser.binary("<", len.clone(), width.clone())?;
                let count = offset(offset(len, BinOp::Sub, width), BinOp::Add, one);
                Ok(expr(
                    loc,
                    UINT,
                    EK::Cond(Box::new(small), Box::new(zero), Box::new(count)),
                ))
            }
        }
    }

    pub(super) fn view(&self, parser: &mut Parser<'_, '_>, source: Expr, pos: Expr, width: Expr) -> Result<Expr> {
        let (base, len) = parser.array_parts(source)?;
        let loc = pos.loc;
        // Compute the offset from the end for rchunks. A short final
        // group then occupies the beginning of the original storage.
        let distance = match self {
            Self::Windows | Self::ArrayWindows(_) => pos,
            Self::Chunks { .. } => offset(pos, BinOp::Mul, width.clone()),
        };
        let available = offset(len.clone(), BinOp::Sub, distance.clone());
        let size = if matches!(self, Self::Chunks { exact: false, .. }) {
            let short = parser.binary("<", available.clone(), width.clone())?;
            expr(
                loc,
                UINT,
                EK::Cond(Box::new(short), Box::new(available.clone()), Box::new(width)),
            )
        } else {
            width
        };
        let start = if matches!(self, Self::Chunks { reverse: true, .. }) {
            offset(available, BinOp::Sub, size.clone())
        } else {
            distance
        };
        // Each view must fit inside the original slice. Check the size
        // against the remaining length without computing start + size.
        let count = memory::checked(size, offset(len.clone(), BinOp::Sub, start.clone()), true);
        let index = memory::checked(start, len, false);
        let elem = parser.prog.pointee(base.ty).unwrap();
        let stride = parser.prog.size_of(elem).ok_or("unknown slice stride")?;
        let data = parser.offset(loc, base, index, stride);
        if let Self::ArrayWindows(ty) = *self {
            // A thin reference has no length word. Keep the full-width
            // bounds check before forming the reference to the input.
            parser.prog.strict_aliasing_off = true;
            let item = expr::cast(data, memory::reference(parser.prog, ty));
            return Ok(block_expr::sequence(count, item));
        }
        Ok(parser.slice_value(data, count))
    }
}
