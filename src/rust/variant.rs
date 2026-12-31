//! Data enums with scalar or aggregate fields. An integer representation specifies the tag
//! and payload layout. Other enums get a private layout for local use only.

use super::{block_expr::sequence, expr::expr, pattern::Interval, *};
use crate::term::{T, Terms};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The tag is the only common field of the logical record. Keep all
/// alternatives in declaration order. Each contains scalar fields and
/// nested data enums with offsets relative to the enclosing enum. A nested
/// tag controls its own fields. Padding never appears here.
#[derive(Clone, Debug)]
pub(crate) struct Layout {
    pub tag_ty: TypeId,
    pub variants: Vec<Alternative>,
    pub core_paths: bool,
    /// Separate native scalar arguments, or None for a copy of the record.
    pub pair: Option<[Field; 2]>,
}

type Alternative = (Selector, Vec<Field>);

/// The result of a niche-encoded variant can use an entire value
/// domain as its tag. Input validity and output selection must agree.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Selector {
    Exact(u64),
    Character,
}

impl Selector {
    pub(crate) fn matches(self, tm: &mut Terms, tag: T) -> T {
        match self {
            Self::Character => character::valid(tm, tag),
            Self::Exact(n) => {
                let value = tm.konst(tm.width(tag), n);
                tm.eq(tag, value)
            }
        }
    }
}

/// The source keeps the aggregate for patterns and constructors. For
/// entry validity, return comparison and assignment through a reference,
/// enumerate the individual values without touching struct padding.
fn payload_fields(
    p: &Program,
    types: &types::Types,
    field: &Field,
    out: &mut Vec<Field>,
    remaining: &mut u32,
    depth: usize,
) -> Result<()> {
    if depth > 64 {
        return Err("Rust enum payload nesting limit".into());
    }
    let ty = field.ty;
    if p.is_arith(ty) {
        *remaining = remaining.checked_sub(1).ok_or("Rust enum payload expansion limit")?;
        out.push(field.clone());
    } else if p.rust_data_enums.contains_key(&ty) {
        out.push(field.clone());
    } else if let Some((elem, len)) = memory::fixed(p, ty) {
        if !p.is_arith(elem) || len == 0 || len > *remaining {
            return Err("unsupported Rust enum array field".into());
        }
        *remaining -= len;
        let stride = p.size_of(elem).unwrap();
        out.extend((0..len).map(|i| Field {
            name: format!("{}[{i}]", field.name).into(),
            ty: elem,
            offset: field.offset + i * stride,
            ..field.clone()
        }));
    } else if types.is_struct(ty) && p.align_of(ty) <= 8 {
        types.require_layout(ty)?;
        let Type::Record(id) = *p.ty(ty) else { unreachable!() };
        for child in &p.records[id as usize].fields {
            let nested = Field {
                name: format!("{}.{}", field.name, child.name).into(),
                offset: field.offset + child.offset,
                ..child.clone()
            };
            payload_fields(p, types, &nested, out, remaining, depth + 1)?;
        }
    } else {
        return Err("unsupported Rust enum payload".into());
    }
    Ok(())
}

/// A small declaration can describe exponentially many nested fields.
/// Charge each occurrence, including every branch and nested tag that a
/// copy through &mut would have to test.
fn charge_nested(p: &Program, layout: &Layout, remaining: &mut u32, depth: usize) -> Result<()> {
    let depth = depth + layout.variants.len();
    if depth > 96 {
        return Err("Rust enum branch nesting limit".into());
    }
    for (_, fields) in &layout.variants {
        *remaining = remaining
            .checked_sub(1 + fields.len() as u32)
            .ok_or("Rust enum payload expansion limit")?;
        for field in fields {
            if let Some(inner) = p.rust_data_enums.get(&field.ty) {
                charge_nested(p, inner, remaining, depth)?;
            }
        }
    }
    Ok(())
}

/// An array or repr(C) record stays an aggregate even with one scalar
/// leaf. Only repr(transparent) forwards its field's scalar ABI.
fn scalar_payload(p: &Program, fields: &[Field]) -> Option<Field> {
    let [field] = fields else { return None };
    let mut payload = field.clone();
    payload.ty = unwrap_transparent(p, payload.ty);
    (p.is_arith(payload.ty) || tagged::raw_pointer(p, payload.ty)).then_some(payload)
}

/// rustc can pass the payload independently of the tag if every
/// nonempty variant has just one scalar of the same width, position
/// and register class. Unit variants leave that scalar unspecified.
/// This is a Rust ABI assumption, independent of the specified layout.
pub(super) fn scalar_pair<'a>(
    p: &Program,
    mut tag: Field,
    variants: impl Iterator<Item = &'a [Field]>,
) -> Option<[Field; 2]> {
    let mut nonempty = variants.filter(|fs| !fs.is_empty());
    let mut first = scalar_payload(p, nonempty.next()?)?;
    for fields in nonempty {
        let f = scalar_payload(p, fields)?;
        if f.offset != first.offset || p.bits(f.ty) != p.bits(first.ty) || p.is_float(f.ty) != p.is_float(first.ty) {
            return None;
        }
    }
    // Only an unsigned byte tag with range 0..=1 becomes an i1.
    // In contrast, a bool payload remains an i8 even if every variant
    // contains one. Higher argument bits remain unconstrained.
    if tagged::boolean_scalar(p, tag.ty) {
        tag.ty = BOOL;
    }
    if first.ty == BOOL {
        first.ty = UCHAR;
    }
    Some([tag, first])
}

/// Validate the by-value input in memory order, after any native scalar
/// arguments have been packed. A bool in one alternative must never
/// restrict a byte belonging to another alternative or to padding.
pub(crate) fn assume_input(p: &Program, ty: TypeId, tm: &mut Terms, words: &[T], pre: &mut Vec<T>) {
    let Some(layout) = p.rust_data_enums.get(&ty) else {
        return;
    };
    pre.push(valid_input(p, layout, tm, words, 0));
}

fn valid_input(p: &Program, layout: &Layout, tm: &mut Terms, words: &[T], base: u32) -> T {
    let read = |tm: &mut Terms, ty, off: u32| {
        let off = base + off;
        // A packed payload can straddle words even for a single scalar.
        let mut i = (off / 4) as usize;
        let width = p.bits(ty);
        let shift = (off % 4) as u8 * 8;
        let mut taken = width.min(32 - shift);
        let mut value = tm.extract(words[i], shift, taken);
        while taken < width {
            i += 1;
            let n = (width - taken).min(32);
            let high = tm.trunc(words[i], n);
            value = tm.concat(high, value);
            taken += n;
        }
        value
    };
    let tag = read(tm, layout.tag_ty, 0);
    let mut valid = tm.fals();
    for (k, fields) in &layout.variants {
        let mut arm = k.matches(tm, tag);
        for f in fields {
            let field = |tm: &mut Terms| read(tm, f.ty, f.offset);
            let ok = if let Some(inner) = p.rust_data_enums.get(&f.ty) {
                // A nested tag need only be valid when its parent
                // variant is active. Never push it as a global fact.
                valid_input(p, inner, tm, words, base + f.offset)
            } else if f.ty == BOOL {
                let b = field(tm);
                let one = tm.konst(8, 1);
                tm.ule(b, one)
            } else if f.ty == RUST_CHAR {
                let ch = field(tm);
                character::valid(tm, ch)
            } else if nonzero::base(f.ty).is_some() {
                let n = field(tm);
                tm.nonzero(n)
            } else if let Some(tags) = p.rust_enums.get(&f.ty) {
                let n = field(tm);
                let mut allowed = tm.fals();
                for &k in tags {
                    let v = tm.konst(p.bits(f.ty), k);
                    let is = tm.eq(n, v);
                    allowed = tm.or(allowed, is);
                }
                allowed
            } else {
                continue;
            };
            arm = tm.and(arm, ok);
        }
        valid = tm.or(valid, arm);
    }
    valid
}

impl<'s> Tokens<'_, 's> {
    pub(super) fn variant_name(&mut self) -> Result<&'s str> {
        Ok(self.variant_header()?.0)
    }

    pub(super) fn variant_header(&mut self) -> Result<(&'s str, bool)> {
        let mut default = false;
        while self.eat("#") {
            let mut attr = self.group("[")?;
            if attr.eat("default") {
                attr.done()?;
                if default {
                    return Err("duplicate Rust default variant attribute".into());
                }
                default = true;
                continue;
            }
            if !matches!(attr.next()?, "allow" | "deny" | "warn" | "forbid" | "expect" | "doc") || attr.peek() == "::" {
                return Err("unsupported Rust variant attribute".into());
            }
        }
        Ok((self.ident()?, default))
    }

    // The same boundary is used for cfg selection and collecting glob names.
    // Grouped commas belong to a field list or a discriminant expression.
    pub(super) fn variant_item(&mut self) -> Result<&'s str> {
        let name = self.variant_name()?;
        if matches!(self.peek(), "(" | "{") {
            self.group(self.peek())?;
        }
        if self.eat("=") {
            while !self.t.is_empty() && self.peek() != "," {
                match self.peek() {
                    group @ ("(" | "[" | "{") => {
                        self.group(group)?;
                    }
                    // A comma can also separate generic arguments.
                    "<" => return Err("unsupported Rust variant discriminant".into()),
                    _ => {
                        self.next()?;
                    }
                }
            }
        }
        if !self.eat(",") {
            self.done()?;
        }
        Ok(name)
    }
}

#[derive(Clone)]
pub(super) struct Variant {
    ty: TypeId,
    tag: u64,
    tag_ty: TypeId,
    core_paths: bool,
    style: &'static str,
    fields: Vec<Field>,
}

impl Variant {
    pub(super) fn contains(&self, ty: TypeId) -> bool {
        self.fields.iter().any(|f| f.ty == ty)
    }

    fn tag(&self, loc: Loc) -> Expr {
        expr(loc, self.tag_ty, EK::Const(self.tag))
    }

    fn test(&self, selector: Expr) -> Expr {
        let loc = selector.loc;
        Parser::boolean(loc, EK::Bin(BinOp::Eq, Box::new(selector), Box::new(self.tag(loc))))
    }
}

/// Only the first variant carries fields. The private source record
/// has an explicit tag even though the native Result has no room for it.
pub(super) fn char_index_error(types: &types::Types, ty: TypeId) -> bool {
    let mut variants: Vec<_> = types.variants.values().filter(|v| v.ty == ty).collect();
    variants.sort_unstable_by_key(|v| v.tag);
    let [data, a, b] = variants.as_slice() else {
        return false;
    };
    types.variant_count.get(&ty) == Some(&3)
        && data.tag_ty == UINT
        && (data.tag, a.tag, b.tag) == (0, 1, 2)
        && a.style.is_empty()
        && b.style.is_empty()
        && matches!(&data.fields[..], [c, i] if (c.ty, c.offset, i.ty, i.offset) == (RUST_CHAR, 4, UINT, 8))
}

pub(super) fn member(place: &Expr, ty: TypeId, offset: u32) -> Expr {
    let item = expr(place.loc, ty, EK::Member(Box::new(place.clone()), offset));
    expr(place.loc, ty, EK::Load(Box::new(item)))
}

pub(super) fn collect(
    prog: &mut Program,
    names: &mut Names,
    d: &Decl<'_>,
    path: &str,
    short_tag: bool,
    borrowed_tag: Option<TypeId>,
) -> Result<TypeId> {
    let mut src = d.body.ok_or("missing Rust enum definition")?;
    // Plain repr(C) data enums have implicit discriminants. The variant
    // limit below keeps them in 0..=95, fitting one unsigned byte on
    // targets with the short-enum convention.
    let repr = if short_tag {
        Some(UCHAR)
    } else {
        d.export.repr.and_then(types::enum_repr)
    };
    let shared = short_tag || d.export.repr_c_tag;
    // A supplied layout fixes the width of a borrowed tag only. Keep
    // repr absent so this never enables a by-value calling convention
    // or an explicit discriminant interpreted at a guessed width.
    let tag_ty = repr.or(borrowed_tag).unwrap_or(UINT);
    let tag_size = prog.size_of(tag_ty).unwrap();
    let max = u64::MAX >> (64 - prog.bits(tag_ty) + u8::from(prog.is_signed(tag_ty)));
    let mut variants = vec![];
    let mut tags = HashSet::new();
    let mut next = Some(0);
    let mut core_paths = false;
    let mut field_count = 0;
    // repr(Int) is a union of structs that each begin with the tag.
    // repr(C, Int) places the tag before one union of payload structs.
    let start = if shared { 0 } else { tag_size };
    let mut payload_align = 1;
    let mut size = 0;
    while !src.t.is_empty() {
        let name = modules::join(path, src.variant_name()?);
        let mut members = Vec::new();
        let style = match src.peek() {
            "(" => "(",
            "{" => "{",
            _ => "",
        };
        if !style.is_empty() {
            let mut fields = src.group(style)?;
            while !fields.t.is_empty() {
                let field = if style == "(" {
                    members.len().to_string()
                } else {
                    let field = fields.ident()?;
                    fields.expect(":")?;
                    field.to_owned()
                };
                let ty = fields.ty(prog, names, &d.module)?;
                field_count += 1;
                if field_count > 96 {
                    return Err("Rust enum field limit".into());
                }
                members.push((field, ty));
                if !fields.eat(",") {
                    fields.done()?;
                }
            }
        }
        let tag = if src.eat("=") {
            if short_tag {
                return Err("explicit Rust data enum discriminant needs an integer representation".into());
            }
            let ty = repr.ok_or("expected integer representation on Rust data enum")?;
            let value = constant::evaluate(prog, names, &d.module, ty, &mut src)?;
            core_paths |= value.core_paths;
            value.bits
        } else {
            next.ok_or("Rust enum discriminant overflow")?
        };
        if !tags.insert(tag) {
            return Err("duplicate Rust enum discriminant".into());
        }
        next = (tag != max).then_some(tag.wrapping_add(1));
        let layout = types::fields_layout(prog, members, start, None)?;
        payload_align = payload_align.max(layout.align);
        size = size.max(layout.size);
        variants.push((name, style, tag, layout.fields));
        if !src.eat(",") {
            src.done()?;
        }
    }
    if variants.is_empty() || variants.len() > 96 {
        return Err("unsupported number of Rust variants".into());
    }
    if borrowed_tag.is_some() && (variants.len() < 2 || variants.iter().any(|v| !v.1.is_empty())) {
        return Err("expected two or more unit variants in a borrowed Rust enum".into());
    }
    if short_tag && field_count == 0 {
        return Err("expected a Rust data enum with fields".into());
    }
    let offset = if shared {
        types::align(tag_size, payload_align)?
    } else {
        0
    };
    let mut remaining = memory::MAX_ELEMENTS;
    let mut alternatives = Vec::new();
    for (_, _, tag, fields) in &mut variants {
        let mut leaves = Vec::new();
        for field in fields {
            field.offset += offset;
            payload_fields(prog, &names.types, field, &mut leaves, &mut remaining, 0)?;
        }
        alternatives.push((Selector::Exact(*tag), leaves));
    }
    let mut requires_short_tags = short_tag;
    for (_, fields) in &alternatives {
        for field in fields {
            if let Some(layout) = prog.rust_data_enums.get(&field.ty) {
                charge_nested(prog, layout, &mut remaining, variants.len())?;
                core_paths |= layout.core_paths;
                requires_short_tags |= prog.rust_layouts.contains_key(&field.ty);
            }
        }
    }
    let tag_ty = if let Some(repr) = repr.or(borrowed_tag) {
        let ty = prog.distinct_copy(repr);
        prog.rust_enums.insert(ty, variants.iter().map(|v| v.2).collect());
        ty
    } else {
        UINT
    };
    // Only the tag has a type common to all variants. Keep overlapping
    // payload fields on the individual variants, including their offsets.
    let mut record = types::fields_layout(prog, vec![(layout::TAG.into(), tag_ty)], 0, None)?;
    record.align = record.align.max(payload_align);
    record.size = types::align(size + offset, record.align)?;
    let tag_field = record.fields[0].clone();
    let ty = types::install_record(prog, format!("Rust enum::{path}"), record);
    // Empty tuple/record variants with no payload anywhere can instead
    // have a scalar calling convention. Keep those off this path.
    if repr.is_some() && field_count > 0 {
        if requires_short_tags {
            prog.rust_layouts.insert(
                ty,
                format!("Rust enum {path} assumes bare-metal ARM EABI short enum tags for repr(C) data enums"),
            );
        }
        let pair = scalar_pair(prog, tag_field, variants.iter().map(|v| v.3.as_slice()));
        prog.rust_data_enums.insert(
            ty,
            Layout {
                tag_ty,
                pair,
                variants: alternatives,
                core_paths,
            },
        );
    }
    names.types.variant_count.insert(ty, variants.len());
    for (path, style, tag, fields) in variants {
        names.types.variants.insert(
            path,
            Variant {
                ty,
                tag,
                tag_ty,
                core_paths,
                style,
                fields,
            },
        );
    }
    Ok(ty)
}

/// Tuples have one constructor with no tag in memory. Their fields
/// use the same tests, bindings and exhaustiveness checks as variants.
#[derive(Clone, Copy)]
enum Constructor<'v> {
    Variant(&'v Variant),
    Tuple(TypeId),
}

fn check_tuple(p: &Program, names: &Names, ty: TypeId, remaining: &mut usize, depth: usize) -> Result<()> {
    if depth > 32 {
        return Err("Rust tuple pattern nesting limit".into());
    }
    let Type::Record(id) = *p.ty(ty) else { unreachable!() };
    let fields = &p.records[id as usize].fields;
    *remaining = remaining
        .checked_sub(fields.len())
        .ok_or("Rust tuple pattern size limit")?;
    for field in fields {
        let ty = field.ty;
        if types::is_tuple(p, ty) {
            check_tuple(p, names, ty, remaining, depth + 1)?;
        } else if names.destructors.contains_key(&ty) || !p.is_arith(ty) && !p.rust_data_enums.contains_key(&ty) {
            return Err("unsupported Rust tuple match field".into());
        }
    }
    Ok(())
}

struct Binding<'a> {
    name: &'a str,
    field: Field,
    mutable: bool,
    explicit: bool,
}

#[derive(Clone)]
struct FieldTest {
    offset: u32,
    ty: TypeId,
    alternatives: Vec<Interval>,
}

impl FieldTest {
    fn key(&self) -> (u32, TypeId) {
        (self.offset, self.ty)
    }

    fn matches(&self, n: i128) -> bool {
        self.alternatives.iter().any(|r| r.low <= n && n <= r.high)
    }
}

#[derive(Default)]
struct Pattern<'a> {
    tests: Vec<FieldTest>,
    bindings: Vec<Binding<'a>>,
}

impl Pattern<'_> {
    fn size(&self) -> usize {
        self.bindings.len() + self.tests.iter().map(|t| t.alternatives.len()).sum::<usize>()
    }
}

/// All rows have matched the same outer variant. Partition unguarded
/// patterns by one field at a time. A wildcard for that field covers
/// every value and continues to constrain any remaining siblings.
fn covers_nested(p: &Program, rows: &[&[FieldTest]], budget: &mut usize) -> bool {
    if rows.is_empty() || *budget == 0 {
        return false;
    }
    *budget -= 1;
    if rows.iter().any(|row| row.is_empty()) {
        return true;
    }
    // A parent tag is always at a lower offset than its children.
    let first = rows.iter().map(|row| row[0].key()).min().unwrap();
    let ty = first.1;
    let mut points = BTreeSet::new();
    if let Some(tags) = p.rust_enums.get(&ty) {
        if tags.len() > *budget {
            return false;
        }
        points.extend(tags.iter().map(|&tag| Interval::point(p, ty, tag).low));
    } else {
        // Between consecutive endpoints every pattern has the same
        // truth value. Check just the first value of each such interval.
        let domain = Interval::domain(p, ty);
        points.insert(domain.low);
        for row in rows.iter().filter(|r| r[0].key() == first) {
            for range in &row[0].alternatives {
                points.insert(range.low);
                if range.high < domain.high {
                    points.insert(range.high + 1);
                }
            }
        }
        if ty == RUST_CHAR {
            points.retain(|&n| !(0xd800..=0xdfff).contains(&n));
            points.insert(0xe000);
        }
    }
    points.into_iter().all(|n| {
        let mut branch = Vec::new();
        for &row in rows {
            if row[0].key() != first {
                branch.push(row);
            } else if row[0].matches(n) {
                branch.push(&row[1..]);
            }
        }
        covers_nested(p, &branch, budget)
    })
}

struct Arm {
    test: Expr,
    init: Option<Expr>,
    scope: Vec<u32>,
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn variant_value(
        &mut self,
        variant: &Variant,
        loc: Loc,
        src: &mut Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        self.core_paths |= variant.core_paths;
        let mut items = vec![(0, variant.tag(loc))];
        let mut seen = HashSet::new();
        if !variant.style.is_empty() {
            let mut fields = src.group(variant.style)?;
            while !fields.t.is_empty() {
                let field = if variant.style == "(" {
                    variant.fields.get(seen.len())
                } else {
                    let name = fields.peek();
                    if fields.t.get(1).is_some_and(|t| t.text == ":") {
                        fields.next()?;
                        fields.next()?;
                    }
                    variant.fields.iter().find(|f| &*f.name == name)
                }
                .ok_or("unknown Rust variant field")?;
                if !seen.insert(field.offset) {
                    return Err("duplicate variant field".into());
                }
                let value = self.value_at(&mut fields, Some(field.ty), depth + 1)?;
                items.push((field.offset, value));
                if !fields.eat(",") {
                    fields.done()?;
                }
            }
        }
        if seen.len() != variant.fields.len() {
            return Err("missing Rust variant field".into());
        }
        Ok(self.aggregate(loc, variant.ty, items))
    }

    /// Copy the selected alternative of a nested enum into a fresh
    /// temporary. Evaluating a typed load for an inactive alternative
    /// would incorrectly restrict the value of another variant.
    fn active_field(&mut self, base: &Expr, ty: TypeId, offset: u32) -> Expr {
        let Some(layout) = self.prog.rust_data_enums.get(&ty).cloned() else {
            return member(base, ty, offset);
        };
        let loc = base.loc;
        let (save, tag) = self.save("<nested enum tag>", member(base, layout.tag_ty, offset));
        let mut result = None;
        for (k, fields) in layout.variants.into_iter().rev() {
            let key = match k {
                Selector::Exact(n) => expr(loc, layout.tag_ty, EK::Const(n)),
                // A character selector is the final fallback after the
                // finite tags. Keep the character itself in the copy.
                Selector::Character => {
                    debug_assert!(result.is_none());
                    tag.clone()
                }
            };
            let mut items = vec![(0, key.clone())];
            for f in fields {
                items.push((f.offset, self.active_field(base, f.ty, offset + f.offset)));
            }
            let value = self.aggregate(loc, ty, items);
            result = Some(if let Some(other) = result {
                let test = Self::boolean(loc, EK::Bin(BinOp::Eq, Box::new(tag.clone()), Box::new(key)));
                expr(loc, ty, EK::Cond(Box::new(test), Box::new(value), Box::new(other)))
            } else {
                value
            });
        }
        sequence(save, result.unwrap())
    }

    /// Assignment through &mut E specifies the new tag and active fields.
    /// Rebuild the selected variant in fresh storage so the ordinary
    /// aggregate copy leaves padding and inactive bytes indeterminate, even
    /// when the RHS came from memory containing old payload bytes.
    pub(super) fn variant_store(&mut self, destination: Expr, value: Expr) -> Result<SK> {
        let (loc, ty) = (destination.loc, destination.ty);
        let EK::Deref(pointer) = destination.kind else {
            return Err("expected a borrowed Rust enum destination".into());
        };
        if !memory::is_ref(self.prog, pointer.ty) || self.names.destructors.contains_key(&ty) {
            return Err("unsupported Rust enum replacement".into());
        }
        self.names.types.require_borrow(self.prog, ty)?;
        // A direct scalar or array constructor already has fresh storage.
        // An embedded struct or enum can still contain copied padding or
        // inactive fields from its source.
        let fresh = if let EK::Load(place) = &value.kind
            && let EK::Compound { zero: false, items, .. } = &place.kind
            && let Some((0, tag)) = items.first()
        {
            self.prog.rust_enums.contains_key(&tag.ty)
                && matches!(tag.kind, EK::Const(_))
                && !items.iter().any(|(_, item)| {
                    self.names.types.is_struct(item.ty) || self.prog.rust_data_enums.contains_key(&item.ty)
                })
        } else {
            false
        };
        // Evaluate the whole RHS before the destination, once each.
        let (save, read) = self.save("<enum value>", value);
        let (address, pointer) = self.save("<enum destination>", *pointer);
        let place = expr(loc, ty, EK::Deref(Box::new(pointer)));
        let EK::Load(base) = &read.kind else { unreachable!() };
        let statement = |value| Stmt {
            loc,
            kind: SK::Expr(value),
        };
        let store = |value| statement(expr(loc, ty, EK::Assign(Box::new(place.clone()), Box::new(value))));
        let mut steps = vec![statement(save), statement(address)];
        if fresh {
            steps.push(store(read));
            return Ok(SK::Block(steps));
        }
        let mut variants: Vec<_> = self
            .names
            .types
            .variants
            .values()
            .filter(|v| v.ty == ty)
            .cloned()
            .collect();
        if variants.len() != self.names.types.variant_count[&ty] {
            return Err("incomplete Rust enum layout".into());
        }
        variants.sort_unstable_by_key(|v| v.tag);
        let last = variants.pop().ok_or("empty Rust enum layout")?;
        self.core_paths |= last.core_paths;
        // A typed selector load restricts the input to declared tags,
        // including an enum with just one variant.
        let (init, selector) = self.save("<enum tag>", member(base, last.tag_ty, 0));
        steps.push(statement(init));
        let mut rebuild = |variant: &Variant| {
            let mut items = vec![(0, variant.tag(loc))];
            let fields = self
                .prog
                .rust_data_enums
                .get(&ty)
                .and_then(|layout| {
                    layout
                        .variants
                        .iter()
                        .find(|(tag, _)| *tag == Selector::Exact(variant.tag))
                })
                .map_or(&variant.fields, |(_, leaves)| leaves)
                .clone();
            for f in fields {
                items.push((f.offset, self.active_field(base, f.ty, f.offset)));
            }
            store(self.aggregate(loc, ty, items))
        };
        let mut result = rebuild(&last);
        for variant in variants.iter().rev() {
            result = Stmt {
                loc,
                kind: SK::If(
                    variant.test(selector.clone()),
                    Box::new(rebuild(variant)),
                    Some(Box::new(result)),
                ),
            };
        }
        steps.push(result);
        Ok(SK::Block(steps))
    }

    pub(super) fn variant_path(&self, src: &mut Cursor<'a>) -> Option<(Variant, bool)> {
        let deref = src.eat("&");
        if deref {
            src.eat("mut");
        }
        let mut path = src.ident().ok()?.to_owned();
        while src.eat("::") {
            path = modules::join(&path, src.ident().ok()?);
        }
        let path = self.names.resolve(self.module, &path).ok()?;
        Some((self.names.types.variants.get(&path)?.clone(), deref))
    }

    fn aggregate_pattern(&mut self, shape: Constructor<'_>, src: &mut Cursor<'a>) -> Result<Pattern<'a>> {
        let mut pattern = Pattern::default();
        self.pattern_fields(shape, src, 0, &mut pattern, 0)?;
        Ok(pattern)
    }

    fn pattern_fields(
        &mut self,
        shape: Constructor<'_>,
        src: &mut Cursor<'a>,
        base: u32,
        pattern: &mut Pattern<'a>,
        depth: usize,
    ) -> Result<()> {
        if depth > 64 {
            return Err("Rust pattern nesting limit".into());
        }
        let tuple;
        let (style, fields) = match shape {
            Constructor::Variant(v) => (v.style, &v.fields),
            Constructor::Tuple(ty) => {
                let Type::Record(id) = *self.prog.ty(ty) else {
                    unreachable!()
                };
                tuple = self.prog.records[id as usize].fields.clone();
                ("(", &tuple)
            }
        };
        if style.is_empty() {
            return Ok(());
        }
        let list = src.group(style)?;
        let parts = destructure::fields(list)?;
        let rest = parts.iter().filter(|part| destructure::rest(part)).count();
        // (x) is a grouped pattern for the whole value. Only (x,)
        // projects a single tuple element.
        if matches!(shape, Constructor::Tuple(_))
            && parts.len() == 1
            && rest == 0
            && list.t.last().is_some_and(|t| t.text != ",")
        {
            return Err("expected a comma in a single-element Rust tuple pattern".into());
        }
        let used = parts.len() - rest;
        if rest > 1 || used > fields.len() || rest == 0 && used != fields.len() {
            return Err("incomplete Rust aggregate pattern".into());
        }
        let mut seen = HashSet::new();
        let mut position = 0;
        for (i, mut part) in parts.into_iter().enumerate() {
            if destructure::rest(&part) {
                if style == "{" && i != used {
                    return Err("expected a trailing Rust record rest".into());
                }
                position += fields.len() - used;
                continue;
            }
            let field = if style == "(" {
                let field = &fields[position];
                position += 1;
                field
            } else {
                let mut scan = part;
                scan.eat("ref");
                scan.eat("mut");
                let name = scan.ident()?;
                if scan.eat(":") {
                    part = scan;
                }
                fields
                    .iter()
                    .find(|f| &*f.name == name)
                    .ok_or("unknown Rust variant pattern field")?
            };
            if !seen.insert(field.offset) {
                return Err("duplicate Rust pattern field".into());
            }
            let mut field = field.clone();
            field.offset += base;
            let mut nested = part;
            if types::is_tuple(self.prog, field.ty) && part.peek() == "(" {
                self.pattern_fields(
                    Constructor::Tuple(field.ty),
                    &mut part,
                    field.offset,
                    pattern,
                    depth + 1,
                )?;
            } else if self.prog.rust_data_enums.contains_key(&field.ty)
                && let Some((inner, deref)) = self.variant_path(&mut nested)
            {
                if deref || inner.ty != field.ty {
                    return Err("Rust nested variant pattern type mismatch".into());
                }
                pattern.tests.push(FieldTest {
                    offset: field.offset,
                    ty: inner.tag_ty,
                    alternatives: vec![Interval::point(self.prog, inner.tag_ty, inner.tag)],
                });
                part = nested;
                self.pattern_fields(
                    Constructor::Variant(&inner),
                    &mut part,
                    field.offset,
                    pattern,
                    depth + 1,
                )?;
            } else {
                self.pattern_field(&mut part, field, pattern, depth)?;
            }
            part.done()?;
            if pattern.size() > 96 {
                return Err("Rust pattern binding limit".into());
            }
        }
        Ok(())
    }

    fn pattern_field(
        &mut self,
        fields: &mut Cursor<'a>,
        field: Field,
        pattern: &mut Pattern<'a>,
        depth: usize,
    ) -> Result<()> {
        if fields.eat("_") {
            return Ok(());
        }
        let mut scan = *fields;
        let explicit = scan.eat("ref");
        let mutable = scan.eat("mut");
        let binding = scan.binding_name().ok().filter(|name| {
            matches!(scan.peek(), "" | "@")
                && !matches!(macros::spelling(name), "true" | "false" | "None" | "_")
                && !self.names.may_be_pattern(self.module, name)
        });
        if let Some(name) = binding {
            if pattern.bindings.iter().any(|b| b.name == name) {
                return Err("duplicate Rust pattern binding".into());
            }
            pattern.bindings.push(Binding {
                name,
                field: field.clone(),
                mutable,
                explicit,
            });
            *fields = scan;
            if !fields.eat("@") {
                return Ok(());
            }
        } else if explicit || mutable {
            return Err("expected a Rust pattern binding".into());
        }
        let mut alternatives = vec![self.scalar_pattern(fields, field.ty, depth)?];
        while fields.eat("|") {
            if binding.is_some() || alternatives.len() >= 64 {
                return Err("complex Rust or-pattern".into());
            }
            alternatives.push(self.scalar_pattern(fields, field.ty, depth)?);
        }
        pattern.tests.push(FieldTest {
            offset: field.offset,
            ty: field.ty,
            alternatives,
        });
        Ok(())
    }

    // A failed guard can change a place before the next arm reads it.
    // Preserve that identity and evaluate any computed address just once.
    // A block such as { p } yields a separate temporary,
    // even when lowering it leaves a load of the local p.
    fn aggregate_scrutinee(&mut self, value: Expr, source: Cursor<'a>) -> Result<(Expr, Expr)> {
        let (loc, ty) = (value.loc, value.ty);
        if (types::is_tuple(self.prog, ty) || self.names.types.variant_count.contains_key(&ty))
            && let EK::Load(place) = &value.kind
            && !matches!(place.kind, EK::Compound { .. })
            && memory::place_operand(source)?
        {
            let mut base = &**place;
            while let EK::Member(parent, _) = &base.kind {
                base = parent;
            }
            if matches!(base.kind, EK::Local(_)) {
                return Ok((expr(loc, VOID, EK::Const(0)), value));
            }
            let pointer = self.borrow(value)?;
            let (save, read) = self.save("<match>", pointer);
            let place = expr(loc, ty, EK::Deref(Box::new(read)));
            return Ok((save, expr(loc, ty, EK::Load(Box::new(place)))));
        }
        Ok(self.save("<match>", value))
    }

    fn test_fields(&mut self, read: &Expr, shape: Constructor<'_>, deref: bool, pattern: Pattern<'_>) -> Result<Arm> {
        let loc = read.loc;
        let ty = match shape {
            Constructor::Variant(v) => v.ty,
            Constructor::Tuple(ty) => ty,
        };
        let borrowed = memory::is_ref(self.prog, read.ty);
        let place = if borrowed && self.prog.pointee(read.ty) == Some(ty) {
            self.prog.strict_aliasing_off = true;
            Box::new(expr(loc, ty, EK::Deref(Box::new(read.clone()))))
        } else if !deref
            && read.ty == ty
            && let EK::Load(place) = &read.kind
        {
            place.clone()
        } else {
            return Err("Rust variant pattern type mismatch".into());
        };
        let mut scope = vec![];
        let mut saves = vec![];
        for binding in pattern.bindings {
            let f = binding.field;
            let mut value = member(&place, f.ty, f.offset);
            let implicit = borrowed && !deref;
            if implicit && (binding.explicit || binding.mutable) {
                return Err("edition-dependent Rust variant binding".into());
            }
            if implicit || binding.explicit {
                self.local_borrow_layout(ty)?;
                value = self.borrow(value)?;
            }
            scope.push(self.locals.len() as u32);
            let (assign, _) = self.save(binding.name, value);
            saves.push(assign);
        }
        let mut test = match shape {
            Constructor::Variant(v) => {
                self.core_paths |= v.core_paths;
                v.test(member(&place, v.tag_ty, 0))
            }
            Constructor::Tuple(_) => expr(loc, BOOL, EK::Const(1)),
        };
        // Read a typed field only if its parent matched. Bindings
        // are initialized after every field test succeeds.
        for field in pattern.tests {
            let value = member(&place, field.ty, field.offset);
            let mut ranges = field.alternatives.into_iter();
            let mut check = ranges.next().unwrap().test(self.prog, value.clone());
            for range in ranges {
                check = self.binary("||", check, range.test(self.prog, value.clone()))?;
            }
            test = self.binary("&&", test, check)?;
        }
        Ok(Arm {
            test,
            init: saves.into_iter().reduce(sequence),
            scope,
        })
    }

    pub(super) fn variant_condition(
        &mut self,
        src: &mut Cursor<'a>,
        variant: &Variant,
        deref: bool,
        depth: usize,
    ) -> Result<(Expr, Vec<u32>)> {
        let shape = Constructor::Variant(variant);
        let pattern = self.aggregate_pattern(shape, src)?;
        src.expect("=")?;
        let mut source = *src;
        let value = self.parse_expr(src, 1, depth + 1)?;
        source.t = &source.t[..source.t.len() - src.t.len()];
        self.aggregate_condition(shape, deref, pattern, value, source)
    }

    pub(super) fn tuple_condition(
        &mut self,
        mut pat: Cursor<'a>,
        value: Expr,
        source: Cursor<'a>,
    ) -> Result<(Expr, Vec<u32>)> {
        let deref = pat.eat("&");
        if deref {
            pat.eat("mut");
        }
        let ty = if memory::is_ref(self.prog, value.ty) {
            self.prog.pointee(value.ty).unwrap()
        } else {
            value.ty
        };
        if !types::is_tuple(self.prog, ty) {
            return Err("expected a tuple in a Rust let pattern".into());
        }
        check_tuple(self.prog, &self.names, ty, &mut 96, 0)?;
        let shape = Constructor::Tuple(ty);
        let pattern = self.aggregate_pattern(shape, &mut pat)?;
        pat.done()?;
        if pattern.bindings.iter().any(|b| b.explicit) {
            self.check_tuple_temporary(&value)?;
        }
        self.aggregate_condition(shape, deref, pattern, value, source)
    }

    fn aggregate_condition(
        &mut self,
        shape: Constructor<'_>,
        deref: bool,
        pattern: Pattern<'a>,
        value: Expr,
        source: Cursor<'a>,
    ) -> Result<(Expr, Vec<u32>)> {
        let (save, read) = self.aggregate_scrutinee(value, source)?;
        let Arm { mut test, init, scope } = self.test_fields(&read, shape, deref, pattern)?;
        if let Some(init) = init {
            let yes = expr(read.loc, BOOL, EK::Const(1));
            test = self.binary("&&", test, sequence(init, yes))?;
        }
        Ok((sequence(save, test), scope))
    }

    pub(super) fn aggregate_match(
        &mut self,
        value: Expr,
        matched: TypeId,
        source: Cursor<'a>,
        mut arms: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = value.loc;
        let tuple = types::is_tuple(self.prog, matched);
        let count = if tuple {
            check_tuple(self.prog, &self.names, matched, &mut 96, 0)?;
            1
        } else {
            self.names.types.variant_count[&matched]
        };
        if tuple && arms.t.iter().any(|t| t.text == "ref") {
            self.check_tuple_temporary(&value)?;
        }
        let (save, read) = self.aggregate_scrutinee(value, source)?;
        let mut binding_count = 0;
        let mut covered = BTreeMap::<u64, Vec<Vec<FieldTest>>>::new();
        let mut branches = Vec::new();
        let result = loop {
            if branches.len() + depth > 64 || arms.t.is_empty() {
                return Err("expected an exhaustive Rust aggregate match within nesting limit".into());
            }
            arms.skip_lints()?;
            let start = self.scope.len();
            let mut tag = None;
            let mut nested = Vec::new();
            let mut init = None;
            let mut test = if arms.eat("_") {
                expr(loc, BOOL, EK::Const(1))
            } else {
                let variant;
                let (shape, deref) = if tuple {
                    tag = Some(0);
                    let deref = arms.eat("&");
                    if deref {
                        arms.eat("mut");
                    }
                    (Constructor::Tuple(matched), deref)
                } else {
                    let (v, deref) = self.variant_path(&mut arms).ok_or("unknown Rust variant")?;
                    variant = v;
                    tag = Some(variant.tag);
                    (Constructor::Variant(&variant), deref)
                };
                let pattern = self.aggregate_pattern(shape, &mut arms)?;
                binding_count += pattern.size();
                nested = pattern.tests.clone();
                if binding_count > 96 {
                    return Err("Rust variant binding limit".into());
                }
                let arm = self.test_fields(&read, shape, deref, pattern)?;
                self.scope.extend(arm.scope);
                init = arm.init;
                arm.test
            };
            // A typed load from an inactive field (e.g. bool) can impose a
            // false validity constraint on another variant's payload. Bind
            // only after the tag matches, before either guard or body.
            let guarded = arms.eat("if");
            if guarded {
                let mut guard = self.parse_expr(&mut arms, 1, depth + 1)?;
                if let Some(init) = init.take() {
                    guard = sequence(init, guard);
                }
                test = self.binary("&&", test, guard)?;
            } else if let Some(tag) = tag {
                nested.sort_unstable_by_key(FieldTest::key);
                covered.entry(tag).or_default().push(nested);
            }
            arms.expect("=>")?;
            let (mut body, block) = self.match_arm_body(&mut arms, depth)?;
            if let Some(init) = init {
                body = sequence(init, body);
            }
            self.scope.truncate(start);
            if !arms.eat(",") && !block {
                arms.done()?;
            }
            let mut budget = 4096;
            if !guarded
                && (tag.is_none()
                    || arms.t.is_empty()
                        && covered.len() == count
                        && covered.values().all(|rows| {
                            let rows: Vec<_> = rows.iter().map(Vec::as_slice).collect();
                            covers_nested(self.prog, &rows, &mut budget)
                        }))
            {
                arms.done()?;
                break body;
            }
            branches.push((test, body));
        };
        self.finish_match(loc, save, branches, result)
    }
}
