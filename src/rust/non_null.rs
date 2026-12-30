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

// NonNull<[T]> has a nonzero data word and an unrestricted length.
// It is not a slice reference. Even a dangling pointer with usize::MAX
// elements can be inspected, but accessing it would require a valid borrow.
const SLICE: &str = "<Rust NonNull slice>";
const RAW_SLICE: &str = "<Rust raw slice pointer>";

fn data_field(prog: &Program, ty: TypeId, name: &str) -> Option<TypeId> {
    let Type::Record(id) = *prog.types.get(ty as usize)? else {
        return None;
    };
    let record = &prog.records[id as usize];
    (record.name.as_deref() == Some(name)).then(|| record.fields[0].ty)
}

pub(super) fn slice_pointer(prog: &Program, ty: TypeId) -> Option<TypeId> {
    data_field(prog, ty, SLICE)
}

pub(super) fn raw_slice_pointer(prog: &Program, ty: TypeId) -> Option<TypeId> {
    data_field(prog, ty, RAW_SLICE)
}

fn slice_type(prog: &mut Program, thin: TypeId) -> Result<TypeId> {
    let Some(&elem) = prog.rust_non_null.get(&thin) else {
        return Err("expected a thin NonNull data pointer".into());
    };
    if !integer(elem) && !matches!(elem, FLOAT | DOUBLE) && !wide::is_wide(prog, elem) {
        return Err("unsupported NonNull slice element".into());
    }
    slice_record(prog, thin, SLICE)
}

fn slice_record(prog: &mut Program, data: TypeId, name: &str) -> Result<TypeId> {
    if let Some(&ty) = prog
        .rust_layouts
        .keys()
        .find(|&&ty| data_field(prog, ty, name) == Some(data))
    {
        return Ok(ty);
    }
    let ty = types::layout(prog, name.into(), vec![("data".into(), data), ("len".into(), UINT)])?;
    let assumption = if name == SLICE {
        "Rust NonNull<[T]> uses a non-null address and an element count"
    } else {
        "Rust raw slice pointers use an address and an element count"
    };
    prog.rust_layouts.insert(ty, assumption.into());
    Ok(ty)
}

// Parse only <[T]> here. The ordinary type argument parser handles
// arrays with lengths, such as NonNull<[T; 4]>.
pub(super) fn slice_argument(
    c: &mut Tokens<'_, '_>,
    prog: &mut Program,
    names: &Names,
    module: &str,
    outer: usize,
) -> Option<TypeId> {
    let mut scan = *c;
    scan.expect("<").ok()?;
    let mut array = scan.group("[").ok()?;
    let elem = array.scalar_type(names, module).ok()?;
    array.done().ok()?;
    nonzero::finish(&mut scan, outer + 1).ok()?;
    let thin = pointer(prog, names, elem).ok()?;
    let ty = slice_type(prog, thin).ok()?;
    *c = scan;
    Some(ty)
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
        if !prog.rust_non_null.contains_key(&ty) && slice_pointer(prog, ty).is_none() {
            return None;
        }
        nonzero::finish(&mut scan, outer).ok()?;
        *c = scan;
        return Some(ty);
    }
    if let Some(ty) = slice_argument(&mut scan, prog, names, module, outer) {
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
    pub(super) fn non_null_slice_value(&mut self, data: Expr, len: Expr, expected: Option<TypeId>) -> Result<Expr> {
        let ty = if let Some(ty) = expected {
            ty
        } else if data.ty == INFER_NON_NULL {
            // NonNull::slice_from_raw_parts(NonNull::dangling(), n)
            // can acquire its element type from the result.
            return Ok(expr(
                data.loc,
                INFER_NON_NULL,
                EK::Compound {
                    var: 0,
                    zero: false,
                    items: vec![(0, data), (4, len)],
                },
            ));
        } else {
            slice_type(self.prog, data.ty)?
        };
        let thin = slice_pointer(self.prog, ty).ok_or("expected a NonNull slice target")?;
        let data = self.resolve(data, thin)?;
        Ok(self.aggregate(data.loc, ty, vec![(0, data), (4, len)]))
    }

    // Save the receiver before taking either field, even if only one of
    // them is read. Both arguments of slice_from_raw_parts may have effects.
    pub(super) fn non_null_slice_parts(&mut self, value: Expr) -> Result<(Expr, Expr, Expr)> {
        let thin = slice_pointer(self.prog, value.ty)
            .or_else(|| raw_slice_pointer(self.prog, value.ty))
            .ok_or("expected a slice pointer")?;
        let loc = value.loc;
        let (save, read) = self.save("<non-null slice>", value);
        let EK::Load(place) = read.kind else { unreachable!() };
        let field = |ty, offset| {
            let member = expr(loc, ty, EK::Member(place.clone(), offset));
            expr(loc, ty, EK::Load(Box::new(member)))
        };
        Ok((save, field(thin, 0), field(UINT, 4)))
    }

    pub(super) fn raw_slice_data(&mut self, value: Expr) -> Result<Expr> {
        let (save, data, _) = self.non_null_slice_parts(value)?;
        Ok(block_expr::sequence(save, data))
    }

    pub(super) fn non_null_slice_method(
        &mut self,
        value: Expr,
        name: &str,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        self.core_paths = true;
        let ty = value.ty;
        let (save, data, len) = self.non_null_slice_parts(value)?;
        if matches!(name, "len" | "is_empty") {
            args.done()?;
            let result = if name == "len" {
                len
            } else {
                self.binary("==", len, expr(data.loc, UINT, EK::Const(0)))?
            };
            return Ok(block_expr::sequence(save, result));
        }
        if raw_slice_pointer(self.prog, ty).is_some() {
            args.done()?;
            if !matches!(name, "addr" | "expose_provenance" | "is_null") {
                return Err(format!("unsupported Rust raw slice pointer method '{name}'"));
            }
            let elem = self.prog.pointee(data.ty).unwrap();
            let result = self.pointer_method(data, elem, name, None)?;
            return Ok(block_expr::sequence(save, result));
        }
        let elem = self.prog.rust_non_null[&data.ty];
        let result = match name {
            "map_addr" => {
                let data = self.map_addr(data, args, depth)?;
                self.non_null_slice_value(data, len, Some(ty))?
            }
            "with_addr" | "byte_add" | "byte_sub" | "byte_offset" => {
                let address = self.parse_expr(&mut args, 1, depth + 1)?;
                args.eat(",");
                args.done()?;
                let data = self.non_null_method(data, elem, name, Some(address))?;
                self.non_null_slice_value(data, len, Some(ty))?
            }
            _ => {
                args.done()?;
                match name {
                    "as_ptr" => {
                        let raw = cast(data, self.prog.ptr_to(elem));
                        let ty = slice_record(self.prog, raw.ty, RAW_SLICE)?;
                        self.aggregate(raw.loc, ty, vec![(0, raw), (4, len)])
                    }
                    "as_ref" | "as_mut" => {
                        let raw = cast(data, self.prog.ptr_to(elem));
                        self.slice_value(raw, len)
                    }
                    "addr" | "expose_provenance" | "cast" => self.non_null_method(data, elem, name, None)?,
                    _ => return Err(format!("unsupported Rust NonNull slice method '{name}'")),
                }
            }
        };
        Ok(block_expr::sequence(save, result))
    }

    pub(super) fn non_null_reference(&mut self, value: Expr, expected: Option<TypeId>) -> Result<Expr> {
        if let Some(elem) = memory::slice_elem(self.prog, value.ty).filter(|_| !memory::is_str(self.prog, value.ty)) {
            let (data, len) = self.array_parts(value)?;
            let thin = pointer(self.prog, &self.names, elem)?;
            let data = self.builtin("__builtin_rust.non_null".into(), thin, vec![data]);
            return self.non_null_slice_value(data, len, expected);
        }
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
        if method == "slice_from_raw_parts" {
            args.expect(",")?;
            let len = self.value_at(&mut args, Some(UINT), depth + 1)?;
            args.eat(",");
            args.done()?;
            return self.non_null_slice_value(value, len, expected);
        }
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
        let target = pointer(self.prog, &self.names, to)?;
        if slice_pointer(self.prog, value.ty).is_some() {
            let (save, data, _) = self.non_null_slice_parts(value)?;
            return Ok(block_expr::sequence(save, cast(data, target)));
        }
        Ok(cast(value, target))
    }

    pub(super) fn inferred_non_null_ptr(&mut self, value: Expr, target: TypeId) -> Result<Expr> {
        if !tagged::raw_pointer(self.prog, target) {
            return Err("NonNull::as_ptr requires a raw pointer target".into());
        }
        let elem = self.prog.pointee(target).unwrap();
        let ty = pointer(self.prog, &self.names, elem)?;
        let value = self.resolve(value, ty)?;
        self.non_null_method(value, elem, "as_ptr", None)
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
