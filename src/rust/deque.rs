//! VecDeque fields of a borrowed record. The buffer stays opaque, including
//! its pointer and capacity. No choice of offsets comes from the binary.
use super::{block_expr::sequence, expr::expr, *};
use std::collections::BTreeMap;

const DEQUE: &str = "<Rust VecDeque>";

pub(super) fn is(prog: &Program, ty: TypeId) -> bool {
    matches!(prog.types.get(ty as usize), Some(Type::Record(id)) if prog.records[*id as usize].name.as_deref() == Some(DEQUE))
}

/// Support the four-word implementation with a two-word RawVec. Only
/// the defining build supplies the relative order of buf, head and len.
pub(super) fn valid(offsets: &BTreeMap<String, u32>) -> bool {
    let (Some(&buf), Some(&head), Some(&len)) = (offsets.get("buf"), offsets.get("head"), offsets.get("len")) else {
        return false;
    };
    let mut words = [buf, buf + 4, head, len];
    words.sort_unstable();
    words == [0, 4, 8, 12]
}

pub(super) fn read_type(
    prog: &mut Program,
    names: &Names,
    module: &str,
    src: &mut Cursor<'_>,
    offsets: &BTreeMap<String, u32>,
) -> Result<TypeId> {
    let path = methods::qualified(src, names, module)?;
    if names.library_item(&path) != Some("collections::VecDeque") {
        return Err("expected a standard VecDeque field".into());
    }
    src.expect("<")?;
    let elem = src.ty(prog, names, module)?;
    src.eat(",");
    src.expect(">")?;
    let numeric = |ty| expr::integer(ty) || matches!(ty, FLOAT | DOUBLE);
    if !(numeric(elem) || memory::fixed(prog, elem).is_some_and(|(e, n)| n != 0 && numeric(e))) {
        return Err("unsupported VecDeque element".into());
    }
    let mut record = types::fields_layout(
        prog,
        ["head", "len", "buf0", "buf1"].map(|name| (name.into(), UINT)).into(),
        0,
        None,
    )?;
    let buf = offsets["buf"];
    for (field, offset) in record
        .fields
        .iter_mut()
        .zip([offsets["head"], offsets["len"], buf, buf + 4])
    {
        field.offset = offset;
    }
    Ok(types::install_record(prog, DEQUE.into(), record))
}

impl Parser<'_, '_> {
    pub(super) fn deque_method(&mut self, receiver: Expr, name: &str, args: Cursor<'_>) -> Result<Expr> {
        self.check_memory_method(name)?;
        args.done()?;
        let (ty, loc) = (receiver.ty, receiver.loc);
        let Type::Record(id) = *self.prog.ty(ty) else {
            unreachable!()
        };
        let fields = &self.prog.records[id as usize].fields;
        let (head, len) = (fields[0].offset, fields[1].offset);
        self.core_paths = true;
        let zero = expr(loc, UINT, EK::Const(0));
        match name {
            "len" | "is_empty" => {
                let EK::Load(place) = receiver.kind else {
                    return Err("expected a borrowed VecDeque field".into());
                };
                let count = variant::member(&place, UINT, len);
                if name == "len" {
                    Ok(count)
                } else {
                    self.binary("==", count, zero)
                }
            }
            "clear" => {
                // The supported element types have no drop glue. Evaluate
                // the receiver once and leave the allocation untouched.
                let ptr = self.borrow(receiver)?;
                let (save, ptr) = self.save("<VecDeque address>", ptr);
                let queue = expr(loc, ty, EK::Deref(Box::new(ptr)));
                let reset = |offset| {
                    let field = expr(loc, UINT, EK::Member(Box::new(queue.clone()), offset));
                    expr(loc, UINT, EK::Assign(Box::new(field), Box::new(zero.clone())))
                };
                let done = expr(loc, VOID, EK::Const(0));
                Ok(sequence(save, sequence(reset(len), sequence(reset(head), done))))
            }
            _ => Err(format!("unsupported VecDeque method '{name}'")),
        }
    }
}
