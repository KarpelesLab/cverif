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
    pub(super) fn memory_path<'a>(&self, spelling: &str, path: &'a str) -> Option<&'a str> {
        if let Some(item) = self.names.core_path(path) {
            return (item.starts_with("ptr::") || item.starts_with("slice::") || item.starts_with("mem::"))
                .then_some(item);
        }
        let item = match spelling {
            "size_of" => "mem::size_of",
            "align_of" => "mem::align_of",
            "size_of_val" => "mem::size_of_val",
            "align_of_val" => "mem::align_of_val",
            _ => return None,
        };
        self.unshadowed_prelude(spelling).then_some(item)
    }

    pub(super) fn pointer_cast(&self, from: TypeId, to: TypeId) -> bool {
        let ptr = |ty| matches!(self.prog.types.get(ty as usize), Some(Type::Ptr(_)));
        (ptr(to) && !memory::is_ref(self.prog, to) && (integer(from) || ptr(from)))
            || (integer(to) && ptr(from) && !memory::is_ref(self.prog, from))
    }

    pub(super) fn cast_pointee(&mut self, x: Expr, to: TypeId) -> Result<Expr> {
        if !(self.prog.is_arith(to) || wide::is_wide(self.prog, to) || memory::numeric_array(self.prog, to))
            || to == BOOL
            || !matches!(self.prog.types.get(x.ty as usize), Some(Type::Ptr(_)))
            || memory::is_ref(self.prog, x.ty)
        {
            return Err("expected a raw pointer cast to a scalar or numeric array".into());
        }
        Ok(cast(x, self.prog.ptr_to(to)))
    }

    pub(super) fn pointer_method(&mut self, ptr: Expr, elem: TypeId, name: &str, arg: Option<Expr>) -> Result<Expr> {
        let loc = ptr.loc;
        match (name, arg) {
            (
                "add"
                | "sub"
                | "offset"
                | "byte_add"
                | "byte_sub"
                | "byte_offset"
                | "wrapping_add"
                | "wrapping_sub"
                | "wrapping_offset"
                | "wrapping_byte_add"
                | "wrapping_byte_sub"
                | "wrapping_byte_offset",
                Some(i),
            ) => {
                let size = if name.contains("byte_") {
                    1
                } else {
                    self.prog.size_of(elem).ok_or("unknown pointer element size")?
                };
                let i = self.resolve(i, if name.ends_with("offset") { INT } else { UINT })?;
                if name.starts_with("wrapping_") {
                    // Wrapping arithmetic may leave an allocation and even
                    // wrap through zero. PtrAdd assumes in-bounds formation.
                    let op = if name.ends_with("sub") { BinOp::Sub } else { BinOp::Add };
                    let ty = ptr.ty;
                    let size = expr(loc, UINT, EK::Const(u64::from(size)));
                    let delta = expr(loc, UINT, EK::Bin(BinOp::Mul, Box::new(cast(i, UINT)), Box::new(size)));
                    let address = self.ordered(cast(ptr, UINT), delta, |a, b| {
                        expr(loc, UINT, EK::Bin(op, Box::new(a), Box::new(b)))
                    });
                    return Ok(cast(address, ty));
                }
                let i = if name.ends_with("sub") {
                    expr(loc, INT, EK::Neg(Box::new(cast(i, INT))))
                } else {
                    i
                };
                Ok(self.offset(loc, ptr, i, size))
            }
            (
                "offset_from" | "byte_offset_from" | "offset_from_unsigned" | "byte_offset_from_unsigned",
                Some(other),
            ) => {
                let size = if name.starts_with("byte_") {
                    if !matches!(self.prog.types.get(other.ty as usize), Some(Type::Ptr(_))) {
                        return Err("expected a pointer origin".into());
                    }
                    1
                } else {
                    self.prog.size_of(elem).ok_or("unknown pointer element size")?
                };
                if size == 0 {
                    return Err("offset_from panics for zero-sized elements".into());
                }
                let other = if name.starts_with("byte_") {
                    other
                } else {
                    self.matching_pointer(other, elem)?
                };
                Ok(self.ordered(ptr, other, |a, b| {
                    if name.ends_with("_unsigned") {
                        let diff = expr(
                            loc,
                            UINT,
                            EK::Bin(BinOp::Sub, Box::new(cast(a, UINT)), Box::new(cast(b, UINT))),
                        );
                        let stride = expr(loc, UINT, EK::Const(u64::from(size)));
                        expr(loc, UINT, EK::Bin(BinOp::Div, Box::new(diff), Box::new(stride)))
                    } else {
                        expr(loc, INT, EK::PtrDiff(Box::new(a), Box::new(b), size))
                    }
                }))
            }
            ("with_addr", Some(address)) => {
                let ty = ptr.ty;
                Ok(sequence([ptr], cast(self.resolve(address, UINT)?, ty)))
            }
            ("is_aligned", None) => {
                let mask = expr(loc, UINT, EK::Const(u64::from(self.prog.align_of(elem) - 1)));
                let low = self.binary("&", cast(ptr, UINT), mask)?;
                self.binary("==", low, expr(loc, UINT, EK::Const(0)))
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
                if self.prog.is_arith(elem)
                    || (wide::is_wide(self.prog, elem) || memory::numeric_array(self.prog, elem))
                        && matches!(name, "read" | "write") =>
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

    fn layout_value(&self, loc: Loc, ty: TypeId, align: bool) -> Result<Expr> {
        self.names.types.require_layout(ty)?;
        if memory::slice_elem(self.prog, ty).is_some() || types::is_tuple(self.prog, ty) {
            return Err("unspecified Rust aggregate layout".into());
        }
        let n = if ty == VOID {
            // The Rust unit type has size zero and alignment one.
            u32::from(align)
        } else if align {
            self.prog.align_of(ty)
        } else {
            self.prog.size_of(ty).ok_or("unknown Rust object size")?
        };
        Ok(expr(loc, UINT, EK::Const(u64::from(n))))
    }

    /// Evaluate a receiver once, even for a type of constant size. A
    /// dynamically sized slice has a count of elements rather than bytes.
    fn layout_of_val(&mut self, value: Expr, align: bool) -> Result<Expr> {
        let loc = value.loc;
        if let Some(elem) = memory::slice_elem(self.prog, value.ty) {
            let (base, length) = self.array_parts(value)?;
            let n = self.layout_value(loc, elem, align)?;
            let result = if align {
                n
            } else {
                expr(loc, UINT, EK::Bin(BinOp::Mul, Box::new(length), Box::new(n)))
            };
            return Ok(sequence([base], result));
        }
        if !memory::is_ref(self.prog, value.ty) {
            return Err("expected reference for layout query".into());
        }
        let ty = self.prog.pointee(value.ty).unwrap();
        Ok(sequence([value], self.layout_value(loc, ty, align)?))
    }

    /// The ordinary resolver has already followed imports and checked for
    /// source definitions. Keep the standard-library assumption explicit.
    pub(super) fn core_memory_call(&mut self, path: &str, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        self.core_paths = true;
        if matches!(path, "mem::transmute" | "mem::transmute_copy") {
            return self.transmute_call(c, path == "mem::transmute_copy", depth);
        }
        let layout = matches!(path, "mem::size_of" | "mem::align_of");
        let of_value = matches!(path, "mem::size_of_val" | "mem::align_of_val");
        let expected = c.type_argument(self.prog, &self.names, self.module, of_value)?;
        let mut args = c.group("(")?;
        if layout {
            args.done()?;
            let ty = expected.ok_or("expected an explicit Rust type for layout query")?;
            return self.layout_value(args.loc(), ty, path == "mem::align_of");
        }
        if of_value {
            let value = self.value_at(&mut args, expected, depth + 1)?;
            args.eat(",");
            args.done()?;
            return self.layout_of_val(value, path == "mem::align_of_val");
        }
        if matches!(path, "ptr::null" | "ptr::null_mut") {
            args.done()?;
            let ty = expected
                .filter(|&t| self.prog.is_arith(t))
                .ok_or("expected a scalar pointer target")?;
            return Ok(expr(args.loc(), self.prog.ptr_to(ty), EK::Const(0)));
        }
        let ptr = self.parse_expr(&mut args, 1, depth + 1)?;
        if matches!(
            path,
            "ptr::without_provenance"
                | "ptr::without_provenance_mut"
                | "ptr::with_exposed_provenance"
                | "ptr::with_exposed_provenance_mut"
        ) {
            args.eat(",");
            args.done()?;
            let ty = expected
                .filter(|&t| self.prog.is_arith(t))
                .ok_or("expected a scalar pointer target")?;
            return Ok(cast(self.resolve(ptr, UINT)?, self.prog.ptr_to(ty)));
        }
        let elem = self
            .prog
            .types
            .get(ptr.ty as usize)
            .and_then(|_| self.prog.pointee(ptr.ty));
        let Some(elem) = elem.filter(|&ty| {
            self.prog.is_arith(ty)
                || wide::is_wide(self.prog, ty) && matches!(path, "slice::from_raw_parts" | "slice::from_raw_parts_mut")
                || (memory::numeric_array(self.prog, ty) || wide::is_wide(self.prog, ty))
                    && matches!(
                        path,
                        "ptr::read" | "ptr::write" | "ptr::from_ref" | "ptr::from_mut" | "ptr::eq" | "ptr::addr_eq"
                    )
        }) else {
            return Err("unsupported Rust pointer target".into());
        };
        if expected.is_some_and(|t| t != elem) {
            return Err("explicit type differs from the pointer element type".into());
        }
        let ptr = cast(ptr, self.prog.ptr_to(elem));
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
            "ptr::eq" | "ptr::addr_eq" => {
                let other = arg.ok_or("expected two pointers")?;
                if !matches!(self.prog.types.get(other.ty as usize), Some(Type::Ptr(t)) if path == "ptr::addr_eq" || *t == elem)
                {
                    return Err("unexpected pointer element type".into());
                }
                self.binary("==", cast(ptr, UINT), cast(other, UINT))
            }
            "ptr::from_ref" | "ptr::from_mut" if arg.is_none() => Ok(ptr),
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
