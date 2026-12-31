//! A local CStr view remembers the original pointer and the length
//! *excluding* its first NUL. It has no public ABI or slice indexing.
use super::{block_expr::sequence, expr::expr, *};

const VIEW: &str = "<Rust &CStr>";

pub(super) fn view(p: &Program, ty: TypeId) -> bool {
    matches!(p.types.get(ty as usize), Some(Type::Record(id)) if p.records[*id as usize].name.as_deref() == Some(VIEW))
}

fn result_type(p: &mut Program) -> Result<(TypeId, TypeId)> {
    const RESULT: &str = "<Rust Result<&CStr, FromBytesUntilNulError>>";
    if let Some((&result, &(ok, _))) = p.rust_results.iter().find(
        |(ty, _)| matches!(p.ty(**ty), Type::Record(id) if p.records[*id as usize].name.as_deref() == Some(RESULT)),
    ) {
        return Ok((result, ok));
    }
    let ptr = p.ptr_to(UCHAR);
    let ok = types::layout(p, VIEW.into(), vec![("data".into(), ptr), ("length".into(), UINT)])?;
    // FromBytesUntilNulError carries no payload but is not ().
    let err = p.distinct_copy(VOID);
    let result = tagged::layout(p, RESULT, [ok, err], "error")?;
    p.rust_results.insert(result, (ok, err));
    Ok((result, ok))
}

impl Parser<'_, '_> {
    pub(super) fn cstr_until_nul(&mut self, loc: Loc, data: Expr, len: Expr) -> Result<Expr> {
        let (ty, ok) = result_type(self.prog)?;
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
        let advance = stmt(SK::Expr(expr(loc, UINT, EK::Assign(place.clone(), Box::new(next)))));
        let scan = stmt(SK::While(more, Box::new(stmt(SK::Block(vec![stop, advance])))));
        let missing = self.binary("==", index.clone(), len)?;
        let view = self.aggregate(loc, ok, vec![(0, data), (4, index)]);
        let result = self.aggregate(loc, ty, vec![(0, view), (8, missing)]);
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
