//! Primitive raw-pointer operations. A volatile or unaligned access
//! changes the place being read or written, never the value's type.

use super::expr::{cast, expr, integer};
use super::*;

fn sequence<const N: usize>(steps: [Expr; N], mut result: Expr) -> Expr {
    for step in steps.into_iter().rev() {
        result = expr(step.loc, result.ty, EK::Comma(Box::new(step), Box::new(result)));
    }
    result
}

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
        let loc = ptr.loc;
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
                Ok(self.offset(loc, ptr, i, size))
            }
            ("cast_mut" | "cast_const", None) => Ok(ptr),
            ("addr" | "expose_provenance", None) => Ok(cast(ptr, UINT)),
            ("is_null", None) => self.binary("==", cast(ptr, UINT), expr(loc, UINT, EK::Const(0))),
            ("swap", Some(other)) if self.prog.is_arith(elem) => {
                let other = self.matching_pointer(other, elem)?;
                let one = expr(loc, UINT, EK::Const(1));
                self.prog.strict_aliasing_off = true;
                Ok(self.builtin(
                    "__builtin_rust.slice.swap_with_slice".into(),
                    VOID,
                    vec![ptr, one.clone(), other, one],
                ))
            }
            ("replace", Some(value)) if self.prog.is_arith(elem) => {
                self.prog.strict_aliasing_off = true;
                let value = self.resolve(value, elem)?;
                let (a, ptr) = self.save("<replace pointer>", ptr);
                let (b, value) = self.save("<replace value>", value);
                let place = Box::new(expr(loc, elem, EK::Deref(Box::new(ptr))));
                let (read, old) = self.save("<old value>", expr(loc, elem, EK::Load(place.clone())));
                let write = expr(loc, elem, EK::Assign(place, Box::new(value)));
                Ok(sequence([a, b, read, write], old))
            }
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

impl<'a> Parser<'_, 'a> {
    fn matching_pointer(&mut self, value: Expr, elem: TypeId) -> Result<Expr> {
        if !matches!(self.prog.types.get(value.ty as usize), Some(Type::Ptr(t)) if *t == elem) {
            return Err("expected a pointer with the same element type".into());
        }
        Ok(cast(value, self.prog.ptr_to(elem)))
    }

    /// All transfer operands are evaluated once before accessing memory.
    /// Reuse the corresponding slice effects, including a snapshot of the
    /// entire source for possibly overlapping copies.
    pub(super) fn pointer_transfer(
        &mut self,
        ptr: Expr,
        elem: TypeId,
        name: &str,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        if !self.prog.is_arith(elem) {
            return Err("expected a scalar pointer operation".into());
        }
        let arg = self.parse_expr(&mut args, 1, depth + 1)?;
        args.expect(",")?;
        let count = self.parse_expr(&mut args, 1, depth + 1)?;
        args.eat(",");
        args.done()?;
        let count = self.resolve(count, UINT)?;
        let arg = if name == "write_bytes" {
            self.resolve(arg, UCHAR)?
        } else {
            self.matching_pointer(arg, elem)?
        };
        let (a, ptr) = self.save("<transfer pointer>", ptr);
        let (b, arg) = self.save("<transfer operand>", arg);
        let (n, count) = self.save("<transfer count>", count);
        let (method, values) = match name {
            "write_bytes" => ("write_bytes", vec![ptr, count, arg]),
            "swap_nonoverlapping" => ("swap_nonoverlapping", vec![ptr, count.clone(), arg, count]),
            _ => {
                let (src, dst) = if name.starts_with("copy_from") {
                    (arg, ptr)
                } else {
                    (ptr, arg)
                };
                let op = if name.ends_with("nonoverlapping") {
                    "copy_nonoverlapping"
                } else {
                    "move"
                };
                (op, vec![dst, count.clone(), src, count])
            }
        };
        self.prog.strict_aliasing_off = true;
        let call = self.builtin(format!("__builtin_rust.slice.{method}"), VOID, values);
        Ok(sequence([a, b, n], call))
    }

    /// The ordinary resolver has already followed imports and checked for
    /// source definitions. Keep the standard-library assumption explicit.
    pub(super) fn core_memory_call(&mut self, path: &str, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let ptr = self.parse_expr(&mut args, 1, depth + 1)?;
        let elem = self
            .prog
            .types
            .get(ptr.ty as usize)
            .and_then(|_| self.prog.pointee(ptr.ty));
        let Some(elem) = elem.filter(|&ty| self.prog.is_arith(ty)) else {
            return Err("expected a pointer to a Rust scalar".into());
        };
        let ptr = cast(ptr, self.prog.ptr_to(elem));
        self.core_paths = true;
        if matches!(
            path,
            "ptr::copy" | "ptr::copy_nonoverlapping" | "ptr::swap_nonoverlapping" | "ptr::write_bytes"
        ) {
            args.expect(",")?;
            return self.pointer_transfer(ptr, elem, &path[5..], args, depth);
        }
        let arg = if args.eat(",") && !args.t.is_empty() {
            let value = self.parse_expr(&mut args, 1, depth + 1)?;
            args.eat(",");
            Some(value)
        } else {
            None
        };
        args.done()?;
        match path {
            "ptr::swap"
            | "mem::swap"
            | "ptr::replace"
            | "mem::replace"
            | "ptr::read"
            | "ptr::read_volatile"
            | "ptr::read_unaligned"
            | "ptr::write"
            | "ptr::write_volatile"
            | "ptr::write_unaligned" => self.pointer_method(ptr, elem, &path[5..], arg),
            "slice::from_raw_parts" | "slice::from_raw_parts_mut" => {
                let len = self.resolve(arg.ok_or("expected a slice length")?, UINT)?;
                Ok(self.slice_value(ptr, len))
            }
            _ => Err(format!("unsupported Rust core::{path} operation")),
        }
    }
}
