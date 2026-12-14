//! Primitive raw-pointer operations. A volatile or unaligned access
//! changes the place being read or written, never the value's type.

use super::expr::{cast, expr, integer};
use super::*;

impl Parser<'_, '_> {
    pub(super) fn pointer_cast(&self, from: TypeId, to: TypeId) -> bool {
        let ptr = |ty| matches!(self.prog.types.get(ty as usize), Some(Type::Ptr(_)));
        (ptr(to) && !memory::is_ref(self.prog, to) && (integer(from) || ptr(from)))
            || (integer(to) && ptr(from) && !memory::is_ref(self.prog, from))
    }

    pub(super) fn cast_pointee(&mut self, x: Expr, to: TypeId) -> Result<Expr> {
        if !self.prog.is_arith(to)
            || to == BOOL
            || !matches!(self.prog.types.get(x.ty as usize), Some(Type::Ptr(_)))
            || memory::is_ref(self.prog, x.ty)
        {
            return Err("expected a raw pointer cast to a scalar type".into());
        }
        Ok(cast(x, self.prog.ptr_to(to)))
    }

    pub(super) fn pointer_method(&mut self, ptr: Expr, elem: TypeId, name: &str, arg: Option<Expr>) -> Result<Expr> {
        let (loc, ty) = (ptr.loc, ptr.ty);
        // The shared representation erases *const versus *mut. A method
        // available on only one of them may resolve to a trait on the other.
        if self.array_traits && (name.starts_with("write") || matches!(name, "cast_mut" | "cast_const")) {
            return Err(format!("possible trait method '{name}'"));
        }
        match (name, arg) {
            ("add" | "sub" | "offset" | "byte_add" | "byte_sub" | "byte_offset", Some(i)) => {
                let size = if name.starts_with("byte_") {
                    1
                } else {
                    self.prog.size_of(elem).ok_or("unknown pointer element size")?
                };
                let i = self.resolve(i, if name.ends_with("offset") { INT } else { UINT })?;
                let i = if name.ends_with("sub") {
                    expr(loc, INT, EK::Neg(Box::new(cast(i, INT))))
                } else {
                    i
                };
                Ok(expr(loc, ty, EK::PtrAdd(Box::new(ptr), Box::new(i), size)))
            }
            ("cast_mut" | "cast_const", None) => Ok(ptr),
            ("addr" | "expose_provenance", None) => Ok(cast(ptr, UINT)),
            ("is_null", None) => self.binary("==", cast(ptr, UINT), expr(loc, UINT, EK::Const(0))),
            ("read" | "read_volatile" | "read_unaligned", arg @ None)
            | ("write" | "write_volatile" | "write_unaligned", arg @ Some(_))
                if self.prog.is_arith(elem) =>
            {
                let access = if name.ends_with("_volatile") {
                    if !integer(elem) {
                        return Err("expected an integer volatile access".into());
                    }
                    self.prog.volatile_of(elem)
                } else if name.ends_with("_unaligned") {
                    self.prog.aligned_of(elem, 1)
                } else {
                    elem
                };
                self.prog.strict_aliasing_off = true;
                let place = |p| Box::new(expr(loc, access, EK::Deref(Box::new(p))));
                if let Some(value) = arg {
                    // Rust evaluates the method receiver before the value.
                    let (init, ptr) = self.save("<write pointer>", ptr);
                    let value = self.resolve(value, elem)?;
                    let store = expr(loc, elem, EK::Assign(place(ptr), Box::new(value)));
                    Ok(expr(loc, VOID, EK::Comma(Box::new(init), Box::new(store))))
                } else {
                    Ok(expr(loc, elem, EK::Load(place(ptr))))
                }
            }
            _ => Err(format!("unsupported pointer method '{name}'")),
        }
    }
}
