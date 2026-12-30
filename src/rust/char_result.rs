//! A native `Result<u8, E>` can use invalid Unicode values in E's first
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
    ok == UCHAR && p.rust_result_niches.contains_key(&err)
}

pub(super) fn ok_tag(p: &Program, ty: TypeId) -> Option<u64> {
    let &(UCHAR, err) = p.rust_results.get(&ty)? else {
        return None;
    };
    Some(p.rust_result_niches.get(&err)?.0.into())
}

pub(super) fn layout(p: &mut Program, err: TypeId) -> Result<TypeId> {
    let mut record = types::fields_layout(p, vec![("<variant>".into(), UINT)], 0, None)?;
    let byte = types::fields_layout(p, vec![("value".into(), UCHAR)], 4, None)?;
    let index = types::fields_layout(p, vec![("index".into(), UINT)], 4, None)?;
    record.size = index.size;
    let ty = types::install_record(p, "<Rust Result>".into(), record);
    let (ok, path) = &p.rust_result_niches[&err];
    p.rust_layouts.insert(ty, format!(
        "Rust layout Result<u8,{path}> size=8 align=4, Ok={ok:#x} and u8@4, Err=char@0 and u32@4 or unit tags {FIRST:#x}, {SECOND:#x} in declaration order"
    ));
    p.rust_data_enums.insert(
        ty,
        variant::Layout {
            tag_ty: UINT,
            variants: vec![
                (Selector::Exact(u64::from(*ok)), byte.fields),
                (Selector::Exact(FIRST), vec![]),
                (Selector::Exact(SECOND), vec![]),
                (Selector::Character, index.fields),
            ],
            pair: None,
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
