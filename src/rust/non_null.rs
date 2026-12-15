//! Thin NonNull pointers have the raw pointer's bits, but a different
//! validity domain. In particular they need not be aligned, dereferenceable
//! or backed by an allocation. A zero word encodes Option::None.

use super::expr::{INFER_NON_NULL, cast, expr, integer};
use super::*;

pub(super) fn niche(prog: &Program, ty: TypeId) -> bool {
    option::payload(prog, ty).is_some_and(|inner| prog.rust_non_null.contains_key(&inner))
}

/// Use a distinct scalar id for each target. A NonNull is neither a
/// reference nor a raw pointer on which an arbitrary cast is permitted.
fn pointer(prog: &mut Program, names: &Names, elem: TypeId) -> Result<TypeId> {
    if names.types.is_struct(elem) {
        names.types.require_layout(elem)?;
    } else if !(integer(elem)
        || matches!(elem, FLOAT | DOUBLE | BOOL | RUST_CHAR | VOID)
        || wide::is_wide(prog, elem)
        || memory::numeric_array(prog, elem))
    {
        return Err("unsupported NonNull target".into());
    }
    if let Some((&ty, _)) = prog.rust_non_null.iter().find(|(_, t)| **t == elem) {
        return Ok(ty);
    }
    let ty = prog.distinct_copy(UINT);
    prog.rust_non_null.insert(ty, elem);
    prog.rust_layouts
        .insert(ty, "Rust NonNull uses one non-null data pointer".into());
    Ok(ty)
}

pub(super) fn word(
    c: &mut Tokens<'_, '_>,
    prog: &mut Program,
    names: &Names,
    module: &str,
    outer: usize,
) -> Option<TypeId> {
    if outer == 0 && !c.t.get(1).is_some_and(|t| matches!(t.text, "<" | "::")) {
        return None;
    }
    let mut scan = *c;
    let path = methods::qualified(&mut scan, names, module).ok()?;
    if names.memory_item(&path) != Some("ptr::NonNull") {
        // Option<Handle> where Handle aliases a concrete NonNull.
        let ty = names.scalar_type(&path).ok()??;
        prog.rust_non_null.get(&ty)?;
        nonzero::finish(&mut scan, outer).ok()?;
        *c = scan;
        return Some(ty);
    }
    scan.expect("<").ok()?;
    let elem = if scan.peek() == "(" {
        scan.group("(").ok()?.done().ok()?;
        VOID
    } else if scan.peek() == "[" {
        scan.ty(prog, names, module).ok()?
    } else {
        scan.scalar_type(names, module).ok()?
    };
    nonzero::finish(&mut scan, outer + 1).ok()?;
    let ty = pointer(prog, names, elem).ok()?;
    *c = scan;
    Some(ty)
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn non_null_reference(&mut self, value: Expr, expected: Option<TypeId>) -> Result<Expr> {
        if !memory::is_ref(self.prog, value.ty) {
            return Err("expected a thin reference for NonNull".into());
        }
        let elem = self.prog.pointee(value.ty).unwrap();
        if expected.is_some_and(|ty| ty != elem) {
            return Err("incompatible NonNull reference conversion".into());
        }
        let ty = pointer(self.prog, &self.names, elem)?;
        // A valid reference is already non-null. Preserve its address
        // and evaluate the source expression, including any effects, once.
        Ok(self.builtin("__builtin_rust.non_null".into(), ty, vec![value]))
    }

    // The return type, a local annotation, or a call can determine T.
    // Keep address operands intact until then, including any effects.
    pub(super) fn non_null_address(&mut self, loc: Loc, ty: TypeId, address: Option<Expr>) -> Result<Expr> {
        let Some(&elem) = self.prog.rust_non_null.get(&ty) else {
            return Err("expected a thin NonNull target".into());
        };
        match address {
            None => {
                let align = expr(loc, UINT, EK::Const(self.prog.align_of(elem).into()));
                Ok(self.builtin("__builtin_rust.non_null.dangling".into(), ty, vec![align]))
            }
            Some(word) => Ok(cast(word, ty)),
        }
    }

    pub(super) fn non_null_constructor(
        &mut self,
        method: &str,
        expected: Option<TypeId>,
        c: &mut Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        if method == "from" {
            self.check_memory_method("from")?;
        }
        let mut args = c.group("(")?;
        if matches!(method, "dangling" | "without_provenance" | "with_exposed_provenance") {
            let loc = args.loc();
            let address = if method == "dangling" {
                None
            } else {
                let word = self.value_at(&mut args, nonzero::path("num::NonZeroUsize"), depth + 1)?;
                args.eat(",");
                Some(word)
            };
            args.done()?;
            if let Some(elem) = expected {
                let ty = pointer(self.prog, &self.names, elem)?;
                return self.non_null_address(loc, ty, address);
            }
            // Zero marks the pending dangling constructor, never an
            // address. Resolution must replace this before execution.
            let kind = address.map_or(EK::Const(0), |word| EK::Cast(Box::new(word)));
            return Ok(expr(loc, INFER_NON_NULL, kind));
        }
        let value = self.parse_expr(&mut args, 1, depth + 1)?;
        args.eat(",");
        args.done()?;
        match method {
            "from"
                if expected.is_none()
                    && memory::is_ref(self.prog, value.ty)
                    && self.names.types.is_struct(self.prog.pointee(value.ty).unwrap()) =>
            {
                // The return context could select a user-defined From
                // on a reference to a local type.
                Err("expected an explicit NonNull target for this reference".into())
            }
            "from" | "from_ref" | "from_mut" => self.non_null_reference(value, expected),
            "new" | "new_unchecked" if tagged::raw_pointer(self.prog, value.ty) => {
                let elem = self.prog.pointee(value.ty).unwrap();
                if expected.is_some_and(|ty| ty != elem) {
                    return Err("incompatible NonNull pointer conversion".into());
                }
                let ty = pointer(self.prog, &self.names, elem)?;
                if method == "new" {
                    // The null input must stay live as the None path.
                    Ok(cast(value, option::option_type(self.prog, ty)?))
                } else {
                    Ok(self.builtin("__builtin_rust.non_null".into(), ty, vec![value]))
                }
            }
            _ => Err("unsupported NonNull constructor".into()),
        }
    }

    pub(super) fn non_null_cast(&mut self, value: Expr, to: TypeId) -> Result<Expr> {
        self.core_paths = true;
        Ok(cast(value, pointer(self.prog, &self.names, to)?))
    }

    pub(super) fn non_null_method(&mut self, value: Expr, elem: TypeId, name: &str, arg: Option<Expr>) -> Result<Expr> {
        self.core_paths = true;
        let ty = value.ty;
        let raw = cast(value, self.prog.ptr_to(elem));
        match (name, arg) {
            ("as_ptr", None) => Ok(raw),
            ("addr" | "expose_provenance", None) => Ok(cast(raw, nonzero::path("num::NonZeroUsize").unwrap())),
            ("cast", None) => Ok(expr(raw.loc, INFER_NON_NULL, EK::Cast(Box::new(raw)))),
            ("with_addr", Some(address)) => {
                let word = self.resolve(address, nonzero::path("num::NonZeroUsize").unwrap())?;
                let result = self.pointer_method(raw, elem, name, Some(cast(word, UINT)))?;
                Ok(cast(result, ty))
            }
            _ if elem == VOID => Err("unsupported method for NonNull<()>".into()),
            ("as_ref" | "as_mut", None) => Ok(cast(raw, memory::reference(self.prog, elem))),
            (
                "offset_from" | "byte_offset_from" | "offset_from_unsigned" | "byte_offset_from_unsigned",
                Some(other),
            ) => {
                let &origin = self
                    .prog
                    .rust_non_null
                    .get(&other.ty)
                    .ok_or("expected a NonNull origin")?;
                let other = cast(other, self.prog.ptr_to(origin));
                self.pointer_method(raw, elem, name, Some(other))
            }
            ("add" | "sub" | "offset" | "byte_add" | "byte_sub" | "byte_offset", Some(index)) => {
                let next = self.pointer_method(raw, elem, name, Some(index))?;
                Ok(self.builtin("__builtin_rust.non_null".into(), ty, vec![next]))
            }
            (
                "is_aligned" | "align_offset" | "read" | "read_unaligned" | "read_volatile" | "write"
                | "write_unaligned" | "write_volatile" | "replace",
                arg,
            ) => self.pointer_method(raw, elem, name, arg),
            _ => Err(format!("unsupported Rust NonNull method '{name}'")),
        }
    }
}
