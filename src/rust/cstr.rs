//! A local CStr view remembers the original pointer and the length
//! *excluding* its first NUL. A native return adds the terminator back.
use super::{block_expr::sequence, expr::expr, *};
use crate::{sym::Ctx, term::T};

const VIEW: &str = "<Rust &CStr>";
const BORROWED: &str = "<Rust &&CStr>";
const ERROR: &str = "<Rust FromBytesWithNulError>";
const EXACT: &str = "<Rust Result<&CStr, FromBytesWithNulError>>";
const UNTIL: &str = "<Rust Result<&CStr, FromBytesUntilNulError>>";

pub(super) fn view(p: &Program, ty: TypeId) -> bool {
    matches!(p.types.get(ty as usize), Some(Type::Record(id)) if p.records[*id as usize].name.as_deref() == Some(VIEW))
}

/// Decode a native argument before rebuilding the private Option tag.
/// The pointer and the ABI length include the terminator. Only the
/// logical length stored in the source view excludes it.
pub(crate) fn assume_input(ctx: &mut Ctx, words: &mut [T], optional: bool, pre: &mut Vec<T>) {
    let (data, bytes) = (words[0], words[1]);
    let tm = &mut ctx.tm;
    let active = tm.nonzero(data);
    if !optional {
        pre.push(active);
    }
    let absent = tm.not(active);
    let end = tm.add(data, bytes);
    let forward = tm.ult(data, end);
    let limit = tm.konst(32, i32::MAX as u64);
    let fits = tm.ule(bytes, limit);
    let valid = tm.and(forward, fits);
    pre.push(tm.or(absent, valid));
    // Two valid strings may overlap only if they end at the same NUL.
    for &(other, next) in &ctx.cstr_inputs {
        let before = tm.ule(end, other);
        let after = tm.ule(next, data);
        let disjoint = tm.or(before, after);
        let shared = tm.eq(end, next);
        let possible = tm.or(disjoint, shared);
        let present = tm.nonzero(other);
        let both = tm.and(active, present);
        let missing = tm.not(both);
        pre.push(tm.or(missing, possible));
    }
    ctx.cstr_inputs.push((data, end));
    words[1] = tm.add_const(bytes, u64::MAX);
}

/// Instantiate the NUL invariant only at bytes actually read, without
/// unrolling a scan or assuming anything about another memory snapshot.
pub(crate) fn assume_read(ctx: &mut Ctx, addr: T, size: u8, value: T) {
    let tm = &mut ctx.tm;
    for &(data, end) in &ctx.cstr_inputs {
        let active = tm.nonzero(data);
        let last = tm.add_const(end, u64::MAX);
        for i in 0..size {
            let at = tm.add_const(addr, i.into());
            let lower = tm.ule(data, at);
            let upper = tm.ult(at, end);
            let inside = tm.and(lower, upper);
            let live = tm.and(active, inside);
            let outside = tm.not(live);
            let byte = tm.extract(value, i * 8, 8);
            let nonzero = tm.nonzero(byte);
            let nul = tm.not(nonzero);
            let terminal = tm.eq(at, last);
            let valid = tm.eq(nul, terminal);
            let fact = tm.or(outside, valid);
            if !tm.is_true(fact) && !ctx.pc.contains(&fact) {
                ctx.pc.push(fact);
            }
        }
    }
}

/// Recognize only a shared reference to the standard CStr type.
pub(super) fn reference(c: &mut Cursor<'_>, p: &mut Program, names: &Names, module: &str) -> Result<Option<TypeId>> {
    let mut tail = *c;
    if !tail.eat("&") {
        return Ok(None);
    }
    if tail.peek().starts_with('\'') {
        tail.next()?;
    }
    let Ok(path) = methods::qualified(&mut tail, names, module) else {
        return Ok(None);
    };
    if names.standard_item(&path) != Some("ffi::CStr") {
        return Ok(None);
    }
    *c = tail;
    Ok(Some(view_type(p)?))
}

pub(super) fn borrowed_view(p: &Program, ty: TypeId) -> Option<TypeId> {
    let Type::Record(id) = *p.types.get(ty as usize)? else {
        return None;
    };
    let record = &p.records[id as usize];
    (record.name.as_deref() == Some(BORROWED)).then(|| record.fields[0].ty)
}

pub(super) fn with_nul_error(p: &Program, ty: TypeId) -> bool {
    matches!(p.types.get(ty as usize), Some(Type::Record(id)) if p.records[*id as usize].name.as_deref() == Some(ERROR))
}

// Keep the two payloads separate. A map can change the size and
// alignment of the Ok field without changing the error or its position.
pub(super) fn with_nul_layout(p: &mut Program, ok: TypeId, err: TypeId) -> Result<TypeId> {
    let name = if view(p, ok) { EXACT } else { "<Rust Result>" };
    types::layout(
        p,
        name.into(),
        vec![("<ok>".into(), ok), ("<error>".into(), err), ("<failed>".into(), BOOL)],
    )
}

pub(super) fn with_nul_offsets(p: &Program, ty: TypeId) -> Option<(u32, u32)> {
    let &(_, err) = p.rust_results.get(&ty)?;
    if !with_nul_error(p, err) {
        return None;
    }
    // A unit success or identical arms use the ordinary single slot.
    let Type::Record(id) = *p.ty(ty) else { return None };
    let [_, error, failed] = p.records[id as usize].fields.as_slice() else {
        return None;
    };
    Some((error.offset, failed.offset))
}

/// Resolve the variant in the caller's namespace, including aliased
/// imports. The positive tag of this private enum denotes a missing NUL.
pub(super) fn error_variant(c: &mut Cursor<'_>, names: &Names, module: &str) -> Option<bool> {
    let path = methods::qualified(c, names, module).ok()?;
    match names.standard_item(&path)? {
        "ffi::FromBytesWithNulError::NotNulTerminated" => Some(true),
        "ffi::FromBytesWithNulError::InteriorNul" => Some(false),
        _ => None,
    }
}

fn view_type(p: &mut Program) -> Result<TypeId> {
    if let Some(id) = p.records.iter().position(|r| r.name.as_deref() == Some(VIEW)) {
        return Ok(p.intern(Type::Record(id as u32)));
    }
    let ptr = p.ptr_to(UCHAR);
    types::layout(p, VIEW.into(), vec![("data".into(), ptr), ("length".into(), UINT)])
}

fn result_type(p: &mut Program, exact: bool) -> Result<(TypeId, TypeId)> {
    let name = if exact { EXACT } else { UNTIL };
    if let Some((&result, &(ok, _))) = p
        .rust_results
        .iter()
        .find(|(ty, _)| matches!(p.ty(**ty), Type::Record(id) if p.records[*id as usize].name.as_deref() == Some(name)))
    {
        return Ok((result, ok));
    }
    // Both constructors return the same view. Their error types differ,
    // even when a caller inspects only the Result discriminant.
    let ok = view_type(p)?;
    let (result, err) = if exact {
        // Only InteriorNul (tag 0) exposes the offset.
        let err = types::layout(
            p,
            ERROR.into(),
            vec![("<missing>".into(), BOOL), ("position".into(), UINT)],
        )?;
        (with_nul_layout(p, ok, err)?, err)
    } else {
        let err = p.distinct_copy(VOID);
        (tagged::layout(p, name, [ok, err], "error")?, err)
    };
    p.rust_results.insert(result, (ok, err));
    Ok((result, ok))
}

impl Parser<'_, '_> {
    pub(super) fn cstr_literal(&mut self, loc: Loc, token: &str) -> Result<Expr> {
        let bytes = string::c_literal(token)?;
        // Store the terminator in the literal itself. The logical view
        // counts only the bytes before it, as for a checked conversion.
        let len = expr(loc, UINT, EK::Const((bytes.len() - 1) as u64));
        let literal = self.string_data(loc, bytes, true)?;
        let ptr = expr::cast(literal, self.prog.ptr_to(UCHAR));
        let view = view_type(self.prog)?;
        Ok(self.aggregate(loc, view, vec![(0, ptr), (4, len)]))
    }

    /// The caller of this unsafe constructor promises a readable,
    /// NUL-terminated array. Its length is the C library operation,
    /// independent of what the program defines under the name strlen.
    /// A binary call still needs the routine's code checked against that
    /// contract, just like a C call to __builtin_strlen.
    pub(super) fn cstr_from_ptr(&mut self, ptr: Expr) -> Result<Expr> {
        let ptr = if ptr.ty == expr::INFER_RAW_PTR && self.names.types.arm_eabi {
            let target = self.prog.ptr_to(UCHAR);
            self.resolve(ptr, target)?
        } else {
            ptr
        };
        if !self.names.types.arm_eabi
            || !tagged::raw_pointer(self.prog, ptr.ty)
            || self.prog.pointee(ptr.ty) != Some(UCHAR)
        {
            return Err("CStr::from_ptr needs an ARM EABI pointer to c_char".into());
        }
        let loc = ptr.loc;
        self.prog.strict_aliasing_off = true;
        let ft = Arc::new(FuncType {
            ret: UINT,
            params: vec![ptr.ty],
            variadic: false,
            proto: true,
            nonsecure: false,
        });
        // Use a distinct built-in declaration, never a user definition.
        let id = self
            .prog
            .funcs
            .iter()
            .position(|f| f.builtin && &*f.name == "strlen" && f.ty == ft)
            .unwrap_or_else(|| {
                let id = self.prog.funcs.len();
                let mut f = Func::declaration("strlen".into(), ft.clone(), false, false, loc);
                f.builtin = true;
                self.prog.funcs.push(f);
                id
            });
        let (init, data) = self.save("<CStr pointer>", ptr);
        let len = self.call(loc, id as u32, ft, vec![data.clone()]);
        let view = view_type(self.prog)?;
        Ok(sequence(init, self.aggregate(loc, view, vec![(0, data), (4, len)])))
    }

    // inspect lends &&CStr. Keep the shared view in a private wrapper
    // so callbacks can copy it without observing a fictitious address
    // or the internal representation of &CStr.
    pub(super) fn lend_cstr(&mut self, view: Expr) -> Result<Expr> {
        let ty = if let Some(id) = self
            .prog
            .records
            .iter()
            .position(|r| r.name.as_deref() == Some(BORROWED))
        {
            self.prog.intern(Type::Record(id as u32))
        } else {
            types::layout(self.prog, BORROWED.into(), vec![("<view>".into(), view.ty)])?
        };
        Ok(self.aggregate(view.loc, ty, vec![(0, view)]))
    }

    pub(super) fn deref_cstr(&mut self, borrow: Expr, ty: TypeId) -> Expr {
        if let EK::Load(place) = &borrow.kind {
            return variant::member(place, ty, 0);
        }
        let (save, read) = self.save("<CStr borrow>", borrow);
        let EK::Load(place) = &read.kind else { unreachable!() };
        sequence(save, variant::member(place, ty, 0))
    }

    pub(super) fn cstr_from_bytes(&mut self, loc: Loc, data: Expr, len: Expr, exact: bool) -> Result<Expr> {
        let (ty, ok) = result_type(self.prog, exact)?;
        let (init_data, data) = self.save("<CStr data>", data);
        let (init_len, len) = self.save("<CStr limit>", len);
        let (init_index, index) = self.save("<CStr index>", expr(loc, UINT, EK::Const(0)));
        let stmt = |kind| Stmt { loc, kind };
        let more = self.binary("<", index.clone(), len.clone())?;
        let address = self.offset(loc, data.clone(), index.clone(), 1);
        let byte = self.load_pointee(loc, UCHAR, address);
        let nul = self.binary("==", byte, expr(loc, UCHAR, EK::Const(0)))?;
        let stop = stmt(SK::If(nul, Box::new(stmt(SK::Break)), None));
        // The index advances only below the slice length.
        let next = expr(
            loc,
            UINT,
            EK::Bin(
                BinOp::Add,
                Box::new(index.clone()),
                Box::new(expr(loc, UINT, EK::Const(1))),
            ),
        );
        let EK::Load(place) = &index.kind else { unreachable!() };
        let advance = stmt(SK::Expr(expr(
            loc,
            UINT,
            EK::Assign(place.clone(), Box::new(next.clone())),
        )));
        let scan = stmt(SK::While(more, Box::new(stmt(SK::Block(vec![stop, advance])))));
        let missing = self.binary("==", index.clone(), len.clone())?;
        let view = self.aggregate(loc, ok, vec![(0, data), (4, index.clone())]);
        let result = if exact {
            // On the non-missing arm index < len, so index + 1 fits.
            let trailing = self.binary("!=", next, len)?;
            let failed = self.binary("||", missing.clone(), trailing)?;
            let err = self.prog.rust_results[&ty].1;
            let error = self.aggregate(loc, err, vec![(0, missing), (4, index)]);
            let (err_at, flag_at) = with_nul_offsets(self.prog, ty).unwrap();
            self.aggregate(loc, ty, vec![(0, view), (err_at, error), (flag_at, failed)])
        } else {
            self.aggregate(loc, ty, vec![(0, view), (8, missing)])
        };
        let setup = vec![
            stmt(SK::Expr(init_data)),
            stmt(SK::Expr(init_len)),
            stmt(SK::Expr(init_index)),
            scan,
        ];
        Ok(self.control_value(setup, result))
    }

    pub(super) fn cstr_method(&mut self, x: Expr, name: &str) -> Result<Expr> {
        self.check_memory_method(name)?;
        let loc = x.loc;
        let (save, value) = self.save("<CStr>", x);
        let EK::Load(place) = &value.kind else { unreachable!() };
        let data = variant::member(place, self.prog.ptr_to(UCHAR), 0);
        let len = variant::member(place, UINT, 4);
        let result = match name {
            "count_bytes" => len,
            // c_char has the sign of the compilation target, which is
            // independent of the flags used for any C translation unit.
            "as_ptr" if self.names.types.arm_eabi => {
                self.prog.strict_aliasing_off = true;
                data
            }
            "is_empty" => self.binary("==", len, expr(loc, UINT, EK::Const(0)))?,
            "to_bytes" => self.slice_value(data, len),
            "to_bytes_with_nul" => {
                // A successful scan already found the terminator within the input.
                let n = expr(
                    loc,
                    UINT,
                    EK::Bin(BinOp::Add, Box::new(len), Box::new(expr(loc, UINT, EK::Const(1)))),
                );
                self.slice_value(data, n)
            }
            "to_str" => self.checked_utf8(loc, data, len)?,
            _ => return Err(format!("unsupported Rust CStr method '{name}'")),
        };
        Ok(sequence(save, result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_bytes_only_constrain_the_initial_string() {
        let mut ctx = Ctx::new(Default::default());
        let start = ctx.tm.konst(32, 0x1001);
        let n = ctx.tm.konst(32, 2);
        let mut pre = Vec::new();
        assume_input(&mut ctx, &mut [start, n], false, &mut pre);
        ctx.restart(&pre);
        // One wide load spans both ends of the input string.
        let base = ctx.tm.konst(32, 0x1000);
        let word = ctx.input_load(0, base, 4);
        for off in 0..4 {
            let byte = ctx.tm.extract(word, off * 8, 8);
            let nonzero = ctx.tm.nonzero(byte);
            let zero = ctx.tm.not(nonzero);
            assert_eq!(ctx.implied(nonzero), off == 1);
            assert_eq!(ctx.implied(zero), off == 2);
        }
        let later = ctx.input_load(1, start, 1);
        let nonzero = ctx.tm.nonzero(later);
        assert!(!ctx.implied(nonzero));
        let zero = ctx.tm.not(nonzero);
        assert!(!ctx.implied(zero));
    }
}
