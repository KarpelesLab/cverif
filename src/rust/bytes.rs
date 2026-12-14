//! Numeric byte order and fixed-size byte arrays on little-endian Thumb.

use super::block_expr::sequence;
use super::expr::{expr, integer};
use super::*;

impl<'a> Parser<'_, 'a> {
    pub(super) fn byte_number(&self, ty: TypeId) -> bool {
        integer(ty) || matches!(ty, FLOAT | DOUBLE) || self.names.types.is_wide(ty)
    }

    fn byte_array(&mut self, ty: TypeId) -> Result<TypeId> {
        let size = self.prog.size_of(ty).ok_or("unknown Rust numeric width")?;
        memory::array_type(self.prog, UCHAR, size)
    }

    pub(super) fn encode_bytes(&mut self, x: Expr, big: bool) -> Result<Expr> {
        let array = self.byte_array(x.ty)?;
        Ok(self.copy_bytes(x, array, big))
    }

    pub(super) fn byte_item(&mut self, ty: TypeId, c: &mut Cursor<'a>, depth: usize) -> Result<Option<Expr>> {
        let name = c.peek();
        let (input, output, big) = match name {
            "from_le_bytes" | "from_be_bytes" | "from_ne_bytes" => (self.byte_array(ty)?, ty, name == "from_be_bytes"),
            "to_le_bytes" | "to_be_bytes" | "to_ne_bytes" => (ty, self.byte_array(ty)?, name == "to_be_bytes"),
            "from_be" | "from_le" if !matches!(ty, FLOAT | DOUBLE) => (ty, ty, name == "from_be"),
            _ => return Ok(None),
        };
        c.next()?;
        let mut args = c.group("(")?;
        let x = self.value_at(&mut args, Some(input), depth + 1)?;
        args.eat(",");
        args.done()?;
        Ok(Some(self.copy_bytes(x, output, big)))
    }

    /// The two private halves of wide integers are stored low first. This
    /// gives every supported number a contiguous, padding-free representation
    /// and preserves the exact bit pattern of floating values, including NaNs.
    fn copy_bytes(&mut self, x: Expr, output: TypeId, reverse: bool) -> Expr {
        let loc = x.loc;
        let size = self.prog.size_of(output).unwrap();
        debug_assert_eq!(self.prog.size_of(x.ty), Some(size));
        let (save, read) = self.save("<byte conversion>", x);
        let EK::Load(place) = read.kind else { unreachable!() };
        let byte = |i| {
            let offset = if reverse { size - 1 - i } else { i };
            let member = expr(loc, UCHAR, EK::Member(place.clone(), offset));
            expr(loc, UCHAR, EK::Load(Box::new(member)))
        };
        // Initialize the source once before reading the first byte. Keep
        // the result a place so an array can be indexed or borrowed directly.
        let mut items = vec![(0, sequence(save, byte(0)))];
        items.extend((1..size).map(|i| (i, byte(i))));
        self.aggregate(loc, output, items)
    }
}
