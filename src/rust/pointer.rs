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
        if let Some(item) = self.names.memory_item(path) {
            return Some(item);
        }
        let item = match spelling {
            "drop" => "mem::drop",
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

    // Address operations need a known thin target, but need not read
    // or construct an instance. Keep memory access checks separate.
    fn address_target(&self, ty: TypeId) -> bool {
        self.prog.is_arith(ty)
            || wide::is_wide(self.prog, ty)
            || memory::numeric_array(self.prog, ty)
            || self.names.types.has_struct_fields(ty) && self.names.types.require_layout(ty).is_ok()
    }

    // A null pointer needs a concrete, thin raw pointer type. References
    // and NonNull can have the same representation but exclude zero.
    pub(super) fn null_pointer(&mut self, loc: Loc, ty: TypeId) -> Result<Expr> {
        if tagged::raw_pointer(self.prog, ty)
            && let Some(elem) = self.prog.pointee(ty)
            && self.address_target(elem)
            && self.prog.ptr_to(elem) == ty
        {
            return Ok(expr(loc, ty, EK::Const(0)));
        }
        Err("expected a known raw pointer target".into())
    }

    pub(super) fn cast_pointee(&mut self, x: Expr, to: TypeId) -> Result<Expr> {
        if self.prog.rust_non_null.contains_key(&x.ty) || non_null::slice_pointer(self.prog, x.ty).is_some() {
            return self.non_null_cast(x, to);
        }
        let x = if non_null::raw_slice_pointer(self.prog, x.ty).is_some() {
            self.raw_slice_data(x)?
        } else {
            x
        };
        if !self.address_target(to)
            || to == BOOL
            || !matches!(self.prog.types.get(x.ty as usize), Some(Type::Ptr(_)))
            || memory::is_ref(self.prog, x.ty)
        {
            return Err("expected a raw pointer cast to a known target".into());
        }
        Ok(cast(x, self.prog.ptr_to(to)))
    }

    /// Find the least number of elements needed to reach alignment a,
    /// or usize::MAX if no multiple of the stride can do so.
    fn align_offset(&mut self, ptr: Expr, elem: TypeId, align: Expr) -> Result<Expr> {
        let loc = ptr.loc;
        let stride = self.prog.size_of(elem).ok_or("unknown pointer element size")?;
        let align = self.resolve(align, UINT)?;
        let (base, addr) = self.save("<address>", cast(ptr, UINT));
        let (arg, align) = self.save("<alignment>", align);
        let valid = self.builtin("__builtin_rust.is_power_of_two".into(), BOOL, vec![align.clone()]);
        let check = self.builtin("__builtin_rust.assert".into(), VOID, vec![valid]);

        let word = |n: u32| expr(loc, UINT, EK::Const(n.into()));
        let op = |op, a, b| expr(loc, UINT, EK::Bin(op, Box::new(a), Box::new(b)));
        let mask = op(BinOp::Sub, align, word(1));
        if stride == 0 {
            // No element offset changes the address.
            let aligned = self.binary("==", op(BinOp::And, addr, mask), word(0))?;
            let result = self.branch(loc, aligned, word(0), word(u32::MAX))?;
            return Ok(sequence([base, arg, check], result));
        }

        // stride = 2^k * odd. The lowest min(k, log2(a)) bits of
        // the address cannot change modulo a, so they must be zero.
        let k = stride.trailing_zeros();
        let odd = stride >> k;
        let fixed = op(BinOp::And, mask.clone(), word((1 << k) - 1));
        let low = op(BinOp::And, addr.clone(), fixed);
        let possible = self.binary("==", low, word(0))?;

        // Solve odd * n = -addr / 2^k modulo a / 2^k. Each Newton
        // iteration doubles the correct low bits of the inverse, up to
        // the full 32-bit address width. If a <= 2^k the mask is zero.
        let mut inverse = 1u32;
        for _ in 0..5 {
            inverse = inverse.wrapping_mul(2u32.wrapping_sub(odd.wrapping_mul(inverse)));
        }
        let delta = op(BinOp::Sub, word(0), addr);
        let units = op(BinOp::Shr, delta, word(k));
        let scaled = op(BinOp::Mul, units, word(inverse));
        let result = op(BinOp::And, scaled, op(BinOp::Shr, mask, word(k)));
        let result = self.branch(loc, possible, result, word(u32::MAX))?;
        Ok(sequence([base, arg, check], result))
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
                if size == 0 {
                    // Even when the address stays put, both operands run in order.
                    return Ok(self.ordered(ptr, i, |base, index| sequence([index], base)));
                }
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
            ("align_offset", Some(align)) => self.align_offset(ptr, elem, align),
            ("is_aligned", None) => {
                let mask = expr(loc, UINT, EK::Const(u64::from(self.prog.align_of(elem) - 1)));
                let low = self.binary("&", cast(ptr, UINT), mask)?;
                self.binary("==", low, expr(loc, UINT, EK::Const(0)))
            }
            ("cast", None) if tagged::raw_pointer(self.prog, ptr.ty) => {
                Ok(expr(loc, expr::INFER_RAW_PTR, EK::Cast(Box::new(ptr))))
            }
            ("cast_mut" | "cast_const", None) => Ok(ptr),
            ("addr" | "expose_provenance", None) => Ok(cast(ptr, UINT)),
            ("is_null", None) => self.binary("==", cast(ptr, UINT), expr(loc, UINT, EK::Const(0))),
            ("swap", Some(other)) if self.prog.is_arith(elem) || wide::is_wide(self.prog, elem) => {
                let other = self.matching_pointer(other, elem)?;
                let one = expr(loc, UINT, EK::Const(1));
                self.prog.strict_aliasing_off = true;
                Ok(self.builtin(
                    "__builtin_rust.slice.swap_with_slice".into(),
                    VOID,
                    vec![ptr, one.clone(), other, one],
                ))
            }
            ("replace", Some(value)) if self.prog.is_arith(elem) || wide::is_wide(self.prog, elem) => {
                self.prog.strict_aliasing_off = true;
                let value = self.resolve(value, elem)?;
                let (a, ptr) = self.save("<replace pointer>", ptr);
                let (b, value) = self.save("<replace value>", value);
                let place = Box::new(expr(loc, elem, EK::Deref(Box::new(ptr))));
                let (read, old) = self.save("<old value>", expr(loc, elem, EK::Load(place.clone())));
                let write = expr(loc, elem, EK::Assign(place, Box::new(value)));
                Ok(sequence([a, b, read, write], old))
            }
            ("read_unaligned", arg @ None) | ("write_unaligned", arg @ Some(_)) if wide::is_wide(self.prog, elem) => {
                self.wide_unaligned(ptr, elem, arg)
            }
            ("read" | "read_volatile" | "read_unaligned", arg @ None)
            | ("write" | "write_volatile" | "write_unaligned", arg @ Some(_))
                if self.prog.is_arith(elem)
                    || (wide::is_wide(self.prog, elem) || memory::numeric_array(self.prog, elem))
                        && matches!(name, "read" | "write") =>
            {
                let access = if name.ends_with("_volatile") {
                    // A single f32 uses one word event. Rust compares the
                    // stored bits exactly, including the sign and payload of a NaN.
                    if !integer(elem) && elem != FLOAT {
                        return Err("expected an integer or f32 volatile access".into());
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
    /// A supplied layout permits borrowing a record through a raw handle.
    /// Recognize only `&*p.cast::<T>()` and its mutable counterpart so the
    /// intermediate pointer is never available for other operations.
    pub(super) fn borrow_layout_cast(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Option<Expr>> {
        let mut rest = *c;
        if self.prog.rust_layouts.is_empty() || !rest.eat("*") {
            return Ok(None);
        }
        let grouped = rest.peek() == "(";
        let mut operand = if grouped { rest.group("(")? } else { rest };
        let mut receiver = operand;
        if operand.ident().is_err() || ![".", "cast", "::", "<"].into_iter().all(|token| operand.eat(token)) {
            return Ok(None);
        }
        let Ok(ty) = operand.scalar_type(&self.names, self.module) else {
            return Ok(None);
        };
        if !self.names.types.is_struct(ty) || !self.prog.rust_layouts.contains_key(&ty) {
            return Ok(None);
        }
        operand.eat(",");
        operand.expect(">")?;
        operand.group("(")?.done()?;
        if grouped {
            operand.done()?;
        } else {
            rest = operand;
        }
        // Postfix operators bind to the cast, inside the dereference.
        if expr::precedence(rest.peek()) >= 11 {
            return Ok(None);
        }
        receiver.t = &receiver.t[..1];
        let ptr = self.parse_expr(&mut receiver, 1, depth + 1)?;
        if !tagged::raw_pointer(self.prog, ptr.ty) {
            return Err("expected a raw pointer to borrow through a cast".into());
        }
        let ptr = cast(ptr, self.prog.ptr_to(ty));
        let value = self.load_pointee(c.loc(), ty, ptr);
        *c = rest;
        self.borrow(value).map(Some)
    }

    /// A raw borrow and the addr_of macros evaluate the place, including
    /// any pointer or index expressions, without loading the referent.
    pub(super) fn raw_address(&mut self, c: &mut Cursor<'a>, min: u8, depth: usize) -> Result<Expr> {
        let mut source = *c;
        let loc = c.loc();
        let x = self.parse_expr(c, min, depth)?;
        source.t = &source.t[..source.t.len() - c.t.len()];
        if !memory::place_operand(source)? {
            return Err("expected a raw address of a place".into());
        }
        let EK::Load(place) = x.kind else {
            return Err("expected a raw address of a place".into());
        };
        if self.prog.types.get(x.ty as usize).is_none()
            || !(self.prog.is_arith(x.ty) || wide::is_wide(self.prog, x.ty) || memory::numeric_array(self.prog, x.ty))
        {
            return Err("expected a scalar or numeric array for a raw address".into());
        }
        self.prog.strict_aliasing_off = true;
        Ok(expr(loc, self.prog.ptr_to(x.ty), EK::Addr(place)))
    }

    /// map_addr evaluates its receiver before creating the closure,
    /// then calls it once on the saved address, even for a null pointer.
    pub(super) fn map_addr(&mut self, ptr: Expr, args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let ty = ptr.ty;
        let word = if self.prog.rust_non_null.contains_key(&ty) {
            nonzero::path("num::NonZeroUsize").unwrap()
        } else {
            UINT
        };
        let (base, addr) = self.save("<address>", cast(ptr, word));
        let mut captures = vec![];
        let call = self.callback(args, &mut captures)?;
        let out = self.invoke(call, vec![addr], depth)?;
        let out = cast(self.resolve(out, word)?, ty);
        Ok(sequence([base], Self::capture_prefix(captures, out)?))
    }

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
        if !self.prog.is_arith(elem) && !wide::is_wide(self.prog, elem) {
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
        if types::private_layout(self.prog, ty) {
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

    pub(super) fn cstr_as_ptr(&mut self, value: Expr) -> Result<Expr> {
        if !cstr::view(self.prog, value.ty) {
            return Err("CStr::as_ptr requires a CStr reference".into());
        }
        self.core_paths = true;
        self.cstr_method(value, "as_ptr")
    }

    /// The ordinary resolver has already followed imports and checked for
    /// source definitions. Keep the standard-library assumption explicit.
    pub(super) fn core_memory_call(&mut self, path: &str, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        self.core_paths = true;
        if matches!(path, "ffi::CStr::from_ptr" | "ffi::CStr::as_ptr") {
            let mut args = c.group("(")?;
            let value = self.parse_expr(&mut args, 1, depth + 1)?;
            args.eat(",");
            args.done()?;
            return if path == "ffi::CStr::as_ptr" {
                self.cstr_as_ptr(value)
            } else {
                self.cstr_from_ptr(value)
            };
        }
        if matches!(path, "mem::transmute" | "mem::transmute_copy") {
            return self.transmute_call(c, path == "mem::transmute_copy", depth);
        }
        if matches!(
            path,
            "ffi::CStr::from_bytes_until_nul"
                | "ffi::CStr::from_bytes_with_nul"
                | "str::from_utf8"
                | "str::from_utf8_mut"
                | "str::from_utf8_unchecked"
                | "str::from_utf8_unchecked_mut"
        ) {
            let mut args = c.group("(")?;
            let bytes = self.parse_expr(&mut args, 1, depth + 1)?;
            args.eat(",");
            args.done()?;
            if memory::is_str(self.prog, bytes.ty) || !string::byte_view(self.prog, bytes.ty) {
                return Err("expected a borrowed byte slice for string conversion".into());
            }
            let loc = bytes.loc;
            let (data, len) = self.array_parts(bytes)?;
            self.prog.strict_aliasing_off = true;
            if matches!(
                path,
                "ffi::CStr::from_bytes_until_nul" | "ffi::CStr::from_bytes_with_nul"
            ) {
                return self.cstr_from_bytes(loc, data, len, path == "ffi::CStr::from_bytes_with_nul");
            }
            if matches!(path, "str::from_utf8" | "str::from_utf8_mut") {
                return self.checked_utf8(loc, data, len);
            }
            // For unchecked conversions the caller guarantees valid UTF-8.
            let ty = memory::str_type(self.prog);
            return Ok(self.aggregate(loc, ty, vec![(0, data), (4, len)]));
        }
        let layout = matches!(path, "mem::size_of" | "mem::align_of");
        let of_value = matches!(path, "mem::size_of_val" | "mem::align_of_val");
        let expected = if path == "ptr::NonNull"
            && let Some(slice) = non_null::slice_argument(c, self.prog, &self.names, self.module, 0)
        {
            Some(slice)
        } else if matches!(path, "mem::drop" | "mem::forget")
            && let Some(ty) = self.guard_option_argument(c)?
        {
            Some(ty)
        } else {
            c.type_argument(self.prog, &self.names, self.module, of_value)?
        };
        let non_null = if path == "ptr::NonNull" {
            c.expect("::")?;
            Some(c.next()?)
        } else {
            path.strip_prefix("ptr::NonNull::")
        };
        if let Some(method) = non_null {
            return self.non_null_constructor(method, expected, c, depth);
        }
        let mut args = c.group("(")?;
        if matches!(path, "mem::drop" | "mem::forget") {
            let value = self.value_at(&mut args, expected, depth + 1)?;
            args.eat(",");
            args.done()?;
            return self.consume_value(value, path == "mem::forget");
        }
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
            let Some(elem) = expected else {
                // A map_or callback or the other branch can supply the pointee.
                return Ok(expr(args.loc(), expr::INFER_RAW_PTR, EK::Const(0)));
            };
            let ty = self.prog.ptr_to(elem);
            return self.null_pointer(args.loc(), ty);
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
                .filter(|&t| self.address_target(t))
                .ok_or("expected a known pointer target")?;
            return Ok(cast(self.resolve(ptr, UINT)?, self.prog.ptr_to(ty)));
        }
        let elem = self
            .prog
            .types
            .get(ptr.ty as usize)
            .and_then(|_| self.prog.pointee(ptr.ty));
        let Some(elem) = elem.filter(|&ty| {
            self.prog.is_arith(ty)
                || wide::is_wide(self.prog, ty)
                || memory::numeric_array(self.prog, ty)
                    && matches!(path, "ptr::read" | "ptr::write" | "ptr::from_ref" | "ptr::from_mut")
                || self.address_target(ty) && matches!(path, "ptr::eq" | "ptr::addr_eq")
        }) else {
            return Err("unsupported Rust pointer target".into());
        };
        if expected.is_some_and(|t| t != elem) {
            return Err("explicit type differs from the pointer element type".into());
        }
        if matches!(path, "slice::from_ref" | "slice::from_mut") {
            args.eat(",");
            args.done()?;
            if !memory::is_ref(self.prog, ptr.ty) {
                return Err("expected a Rust reference for a one-element slice".into());
            }
            let one = expr(ptr.loc, UINT, EK::Const(1));
            let data = cast(ptr, self.prog.ptr_to(elem));
            return Ok(self.slice_value(data, one));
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
