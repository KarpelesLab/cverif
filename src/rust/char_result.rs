//! Native `Result<u8, E>` and `Result<(), E>` can use invalid Unicode values in E's first
//! word to encode three other variants. E itself stays a private enum.
//! Only an explicit build layout enables this representation.

use super::{
    block_expr::sequence,
    expr::{cast, expr},
    variant::{Selector, member},
    *,
};

const FIRST: u64 = 0x110000;
const SECOND: u64 = FIRST + 1;

pub(super) fn supported(p: &Program, ok: TypeId, err: TypeId) -> bool {
    p.rust_result_niches.contains_key(&(ok, err))
}

pub(super) fn ok_tag(p: &Program, ty: TypeId) -> Option<u64> {
    Some(p.rust_result_niches.get(p.rust_results.get(&ty)?)?.0.into())
}

pub(super) fn layout(p: &mut Program, payload: TypeId, err: TypeId) -> Result<TypeId> {
    let mut record = types::fields_layout(p, vec![("<variant>".into(), UINT)], 0, None)?;
    // A unit success leaves just one nonempty arm with a full word
    // index. Rust passes that pair in registers. With a success byte the
    // second field has different widths and the ABI uses a private buffer.
    let (success, abi, fields) = if payload == VOID {
        ("()", "register pair", Vec::new())
    } else {
        (
            "u8",
            "private buffer, u8@4 on success",
            types::fields_layout(p, vec![("value".into(), UCHAR)], 4, None)?.fields,
        )
    };
    let index = types::fields_layout(p, vec![("index".into(), UINT)], 4, None)?;
    record.size = index.size;
    let pair = variant::scalar_pair(
        p,
        record.fields[0].clone(),
        [fields.as_slice(), index.fields.as_slice()].into_iter(),
    );
    let ty = types::install_record(p, "<Rust Result>".into(), record);
    let (ok, path) = &p.rust_result_niches[&(payload, err)];
    p.rust_layouts.insert(ty, format!(
        "Rust layout Result<{success},{path}> size=8 align=4, {abi}, Ok={ok:#x}, Err=char@0 and u32@4 or unit tags {FIRST:#x}, {SECOND:#x} in declaration order"
    ));
    p.rust_data_enums.insert(
        ty,
        variant::Layout {
            tag_ty: UINT,
            variants: vec![
                (Selector::Exact(u64::from(*ok)), fields),
                (Selector::Exact(FIRST), vec![]),
                (Selector::Exact(SECOND), vec![]),
                (Selector::Character, index.fields),
            ],
            pair,
            core_paths: false,
        },
    );
    Ok(ty)
}

fn select(tag: Expr, op: BinOp, n: u64, yes: Expr, no: Expr) -> Expr {
    let loc = tag.loc;
    let key = expr(loc, UINT, EK::Const(n));
    let test = Parser::boolean(loc, EK::Bin(op, Box::new(tag), Box::new(key)));
    expr(loc, yes.ty, EK::Cond(Box::new(test), Box::new(yes), Box::new(no)))
}

impl Parser<'_, '_> {
    pub(super) fn make_char_result(&mut self, ty: TypeId, ok: u64, value: Expr) -> Expr {
        let loc = value.loc;
        let word = |n| expr(loc, UINT, EK::Const(n));
        if value.ty == VOID {
            return self.aggregate(loc, ty, vec![(0, sequence(value, word(ok)))]);
        }
        if value.ty == UCHAR {
            return self.aggregate(loc, ty, vec![(4, value), (0, word(ok))]);
        }
        // Evaluate the error just once. Read the character and index
        // only on the data arm, never from an empty variant.
        let (save, error) = self.save("<error>", value);
        let EK::Load(place) = &error.kind else { unreachable!() };
        let tag = member(place, UINT, 0);
        let ch = cast(member(place, RUST_CHAR, 4), UINT);
        let data = self.aggregate(loc, ty, vec![(0, ch), (4, member(place, UINT, 8))]);
        let empty = select(tag.clone(), BinOp::Eq, 1, word(FIRST), word(SECOND));
        let unit = self.aggregate(loc, ty, vec![(0, empty)]);
        sequence(save, select(tag, BinOp::Eq, 0, data, unit))
    }

    pub(super) fn project_char_result(&mut self, slot: Expr, ty: TypeId) -> Expr {
        let EK::Load(place) = &slot.kind else { unreachable!() };
        if ty == VOID {
            return expr(slot.loc, VOID, EK::Const(0));
        }
        if ty == UCHAR {
            return member(place, UCHAR, 4);
        }
        // Rebuild the private enum on the Err path. Entry validity
        // and the constructors exclude surrogate code points.
        let loc = slot.loc;
        let word = |n| expr(loc, UINT, EK::Const(n));
        let tag = member(place, UINT, 0);
        let ch = cast(tag.clone(), RUST_CHAR);
        let data = self.aggregate(loc, ty, vec![(0, word(0)), (4, ch), (8, member(place, UINT, 4))]);
        let empty = select(tag.clone(), BinOp::Eq, FIRST, word(1), word(2));
        let unit = self.aggregate(loc, ty, vec![(0, empty)]);
        select(tag, BinOp::Lt, FIRST, data, unit)
    }
}
