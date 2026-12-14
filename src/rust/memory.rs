//! Rust references, array places, and checked indexing.

use super::*;

/// All inputs, including possible aliases, are checked. No type-based or
/// exclusivity assumptions are taken from the Rust borrow checker.
pub(super) fn reference(prog: &mut Program, elem: TypeId) -> TypeId {
    if let Some(&ty) = prog.rust_refs.get(&elem) {
        return ty;
    }
    let pointer = prog.ptr_to(elem);
    let ty = prog.distinct_copy(pointer);
    prog.rust_refs.insert(elem, ty);
    ty
}

pub(super) fn is_ref(prog: &Program, ty: TypeId) -> bool {
    matches!(prog.types.get(ty as usize), Some(Type::Ptr(elem)) if prog.rust_refs.get(elem) == Some(&ty))
}

// The layout of a slice reference differs from the layout of a thin
// pointer. A private record keeps the pointer and length together across
// copies, assignments, and parameter passing. Neither word is an input
// inferred from the binary. The layout assumption is named on the verdict.
const SLICE: &str = "<Rust slice>";

pub(super) fn slice_type(prog: &mut Program, elem: TypeId) -> TypeId {
    let slice = prog.intern(Type::Array(elem, None));
    if let Some(&ty) = prog.rust_refs.get(&slice) {
        return ty;
    }
    let ptr = prog.ptr_to(elem);
    let field = |name: &str, ty, offset| Field {
        name: name.into(),
        ty,
        offset,
        bits: None,
        public: false,
        pointee_public: false,
    };
    let id = prog.records.len() as u32;
    prog.records.push(Record {
        name: Some(SLICE.into()),
        is_union: false,
        fields: vec![field("data", ptr, 0), field("len", UINT, 4)],
        size: 8,
        align: 4,
        complete: true,
        zero_width: vec![],
        bit_runs: vec![],
        anon: vec![],
    });
    let ty = prog.intern(Type::Record(id));
    prog.rust_refs.insert(slice, ty);
    ty
}

pub(super) fn slice_elem(prog: &Program, ty: TypeId) -> Option<TypeId> {
    let Type::Record(id) = *prog.types.get(ty as usize)? else {
        return None;
    };
    let record = &prog.records[id as usize];
    if record.name.as_deref() != Some(SLICE) {
        return None;
    }
    prog.pointee(record.fields[0].ty)
}

pub(super) fn length(c: &mut Tokens<'_, '_>) -> Result<u32> {
    let n = super::expr::literal(c.loc(), c.next()?)?;
    let EK::Const(v) = n.kind else {
        return Err("expected array length".into());
    };
    u32::try_from(v).map_err(|_| "array length exceeds usize".into())
}

pub(super) fn array_type(prog: &mut Program, elem: TypeId, len: u32) -> Result<TypeId> {
    let ty = prog.intern(Type::Array(elem, Some(len)));
    if prog.size_of(ty).is_none_or(|n| n > i32::MAX as u32) {
        return Err("Rust array is too large".into());
    }
    Ok(ty)
}

fn expr(loc: Loc, ty: TypeId, kind: EK) -> Expr {
    Expr { loc, ty, kind }
}

impl Parser<'_, '_> {
    pub(super) fn borrow(&mut self, x: Expr) -> Result<Expr> {
        let EK::Load(place) = x.kind else {
            return Err("expected a place to borrow".into());
        };
        if self.prog.is_ptr(x.ty) || slice_elem(self.prog, x.ty).is_some() {
            return Err("nested Rust references".into());
        }
        self.names.types.require_layout(x.ty)?;
        let ty = reference(self.prog, x.ty);
        self.prog.strict_aliasing_off = true;
        Ok(expr(x.loc, ty, EK::Addr(place)))
    }

    pub(super) fn is_array(&self, ty: TypeId) -> bool {
        let ty = match self.prog.types.get(ty as usize) {
            Some(Type::Ptr(elem)) if is_ref(self.prog, ty) => *elem,
            _ => ty,
        };
        matches!(self.prog.types.get(ty as usize), Some(Type::Array(..))) || slice_elem(self.prog, ty).is_some()
    }

    pub(super) fn as_slice_value(&mut self, array: Expr) -> Result<Expr> {
        let loc = array.loc;
        let (data, len) = self.array_parts(array)?;
        let elem = self.prog.pointee(data.ty).unwrap();
        let ty = slice_type(self.prog, elem);
        let var = self.locals.len() as u32;
        self.locals.push(Local {
            name: "<slice>".into(),
            ty,
        });
        let place = expr(
            loc,
            ty,
            EK::Compound {
                var,
                zero: false,
                items: vec![(0, data), (4, len)],
            },
        );
        Ok(expr(loc, ty, EK::Load(Box::new(place))))
    }

    /// Get the pointer to element 0 and the length. Array expressions
    /// still name places here. Loading them as scalars would lose bytes.
    fn array_parts(&mut self, x: Expr) -> Result<(Expr, Expr)> {
        let loc = x.loc;
        if let Some(elem) = slice_elem(self.prog, x.ty) {
            let EK::Load(place) = x.kind else {
                return Err("expected a slice place".into());
            };
            // Taking the two fields separately cannot evaluate the receiver
            // twice if it is a local. Reject other expressions for now.
            if !matches!(place.kind, EK::Local(_)) {
                return Err("expected a slice local or parameter".into());
            }
            let field = |ty, offset| {
                let lv = expr(loc, ty, EK::Member(place.clone(), offset));
                expr(loc, ty, EK::Load(Box::new(lv)))
            };
            return Ok((field(self.prog.ptr_to(elem), 0), field(UINT, 4)));
        }
        let (array, base) = if is_ref(self.prog, x.ty) {
            (self.prog.pointee(x.ty).unwrap(), x)
        } else if let EK::Load(place) = x.kind {
            let ptr = self.prog.ptr_to(x.ty);
            (x.ty, expr(loc, ptr, EK::Addr(place)))
        } else {
            return Err("expected array place".into());
        };
        let Type::Array(elem, Some(len)) = *self.prog.ty(array) else {
            return Err("expected fixed-size array".into());
        };
        let ptr = self.prog.ptr_to(elem);
        let data = expr(loc, ptr, EK::Cast(Box::new(base)));
        let count = expr(loc, UINT, EK::Const(u64::from(len)));
        Ok((data, count))
    }

    pub(super) fn index(&mut self, x: Expr, index: Expr) -> Result<Expr> {
        let loc = x.loc;
        if !self.is_array(x.ty) {
            return Err("expected an array or slice".into());
        }
        let (base, len) = self.array_parts(x)?;
        let ty = self.prog.pointee(base.ty).unwrap();
        let stride = self.prog.size_of(ty).ok_or("unknown array stride")?;
        let index = self.resolve(index, UINT)?;
        let index = match (&index.kind, &len.kind) {
            (EK::Const(i), EK::Const(n)) if i < n => index,
            (EK::Const(_), EK::Const(_)) => return Err("array index out of bounds".into()),
            _ => expr(
                index.loc,
                UINT,
                EK::Bin(BinOp::CheckedIndex, Box::new(index), Box::new(len)),
            ),
        };
        self.prog.strict_aliasing_off = true;
        let offset = expr(loc, base.ty, EK::PtrAdd(Box::new(base), Box::new(index), stride));
        let place = expr(loc, ty, EK::Deref(Box::new(offset)));
        Ok(expr(loc, ty, EK::Load(Box::new(place))))
    }

    pub(super) fn array_method(&mut self, x: Expr, name: &str) -> Result<Expr> {
        if self.array_traits {
            return Err(format!("possible trait method '{name}'"));
        }
        let loc = x.loc;
        if matches!(name, "as_slice" | "as_mut_slice") && slice_elem(self.prog, x.ty).is_none() {
            return self.as_slice_value(x);
        }
        let (base, len) = self.array_parts(x)?;
        match name {
            "as_ptr" | "as_mut_ptr" => Ok(base),
            "len" | "is_empty" => {
                // Evaluate the place even when the length is statically
                // known. The receiver could be the result of a call.
                let len = expr(loc, UINT, EK::Comma(Box::new(base), Box::new(len)));
                if name == "len" {
                    Ok(len)
                } else {
                    self.binary("==", len, expr(loc, UINT, EK::Const(0)))
                }
            }
            _ => Err(format!("unsupported array method '{name}'")),
        }
    }
}
