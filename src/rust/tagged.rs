//! Native Rust tagged arguments and results. Small scalar pairs use a
//! private (payload, tag) record. Wider and mixed-width variants share
//! the native data enum layout and active-field checks.
use super::expr::{cast, expr};
use super::*;
use crate::term::{T, Terms};

/// A private function returning a single variant can have its constant
/// discriminant removed by the optimizer. This is a build input. The
/// source must still prove the discriminant on every returning path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReturnVariant {
    Ready,
    Some,
    Ok,
    Err,
}

impl ReturnVariant {
    pub(crate) fn tag(self) -> u64 {
        u64::from(matches!(self, Self::Some | Self::Err))
    }
}

impl Options {
    /// Declare a local symbol's payload-only result in r0, e.g.
    /// `app::read=Some`. The path is the full function name in the report.
    pub fn add_return(&mut self, spec: &str) -> Result<()> {
        let (name, variant) = spec.rsplit_once('=').ok_or("expected Rust path=variant")?;
        let variant = match variant {
            "Some" => ReturnVariant::Some,
            "Ready" => ReturnVariant::Ready,
            "Ok" => ReturnVariant::Ok,
            "Err" => ReturnVariant::Err,
            _ => return Err("expected a Rust payload variant (Some, Ready, Ok or Err)".into()),
        };
        if !name.contains("::") || name.split("::").any(str::is_empty) || self.returns.contains_key(name) {
            return Err(format!(
                "expected a unique crate-qualified Rust function name, found '{name}'"
            ));
        }
        self.returns.insert(name.into(), variant);
        Ok(())
    }

    pub(crate) fn apply_returns(&self, p: &mut Program) -> Result<()> {
        for (name, &variant) in &self.returns {
            let mut ids = p
                .rust
                .iter()
                .filter_map(|(&id, abi)| (abi.mangled && &*p.funcs[id as usize].name == name).then_some(id));
            let id = ids
                .next()
                .ok_or_else(|| format!("unknown Rust function '{name}' for --rust-return"))?;
            if ids.next().is_some() {
                return Err(format!("ambiguous Rust function '{name}' for --rust-return"));
            }
            let f = &p.funcs[id as usize];
            let ty = f.ty.ret;
            let active = match variant {
                ReturnVariant::Ready => p.rust_polls.get(&ty).copied(),
                ReturnVariant::Some => option::payload(p, ty),
                ReturnVariant::Ok => p.rust_results.get(&ty).map(|&(ok, _)| ok),
                ReturnVariant::Err => p.rust_results.get(&ty).map(|&(_, err)| err),
            };
            if !p.rust[&id].native_abi
                || !pair(p, ty)
                || !active.is_some_and(word)
                || f.opaque
                || f.unsupported.is_some()
            {
                return Err(format!(
                    "--rust-return requires a supported {variant:?} integer payload on '{name}'"
                ));
            }
            p.rust.get_mut(&id).unwrap().return_variant = Some(variant);
        }
        Ok(())
    }
}

/// Unit and named unit structs share a representation, but a conversion
/// between different error types can run arbitrary user code.
pub(crate) fn unit(p: &Program, ty: TypeId) -> bool {
    matches!(p.types.get(ty as usize), Some(Type::Void))
}

fn word(ty: TypeId) -> bool {
    matches!(ty, UCHAR | SCHAR | SHORT | USHORT | UINT | INT)
}

// Differing integer widths can put the tag and both alternatives into
// one word. Only share storage when the integer alternatives agree in
// width, or when one has no representation.
fn compatible(p: &Program, ok: TypeId, err: TypeId) -> bool {
    if unit(p, ok) {
        return word(err) || unit(p, err);
    }
    word(ok) && (unit(p, err) || word(err) && p.bits(ok) == p.bits(err))
}

/// With no payload on either path, the tag is the entire value.
pub(crate) fn tag_only(p: &Program, ty: TypeId) -> bool {
    option::payload(p, ty).is_some_and(|t| unit(p, t))
        || p.rust_polls.get(&ty).is_some_and(|&t| unit(p, t))
        || p.rust_results
            .get(&ty)
            .is_some_and(|&(ok, err)| unit(p, ok) && unit(p, err))
}

/// Represent scalar alternatives at their native offsets.
/// The tag has the width of the narrower payload. Each variant aligns
/// its own field after the tag, so the two offsets can differ. A 64-bit
/// scalar pair also needs this layout for the caller's return buffer.
fn explicit_tag_layout(prog: &mut Program, name: &str, arms: [TypeId; 2]) -> Result<TypeId> {
    let width = arms
        .iter()
        .filter(|&&t| !unit(prog, t))
        .map(|&t| prog.bits(t))
        .min()
        .unwrap();
    let tag_ty = match width {
        8 => UCHAR,
        16 => USHORT,
        32 => UINT,
        64 => ULLONG,
        _ => return Err("unsupported Rust variant tag".into()),
    };
    let tag_ty = prog.distinct_copy(tag_ty);
    prog.rust_enums.insert(tag_ty, vec![0, 1]);
    let mut record = types::fields_layout(prog, vec![("<variant>".into(), tag_ty)], 0, None)?;
    let start = record.size;
    let mut variants = Vec::new();
    for (k, ty) in arms.into_iter().enumerate() {
        let fields = if unit(prog, ty) {
            vec![]
        } else {
            let alt = types::fields_layout(prog, vec![("value".into(), ty)], start, None)?;
            record.size = record.size.max(alt.size);
            record.align = record.align.max(alt.align);
            alt.fields
        };
        variants.push((variant::Selector::Exact(k as u64), fields));
    }
    let pair = variant::scalar_pair(
        prog,
        record.fields[0].clone(),
        variants.iter().map(|(_, fs)| fs.as_slice()),
    );
    let ty = types::install_record(prog, name.into(), record);
    prog.rust_data_enums.insert(
        ty,
        variant::Layout {
            tag_ty,
            variants,
            pair,
            core_paths: false,
        },
    );
    Ok(ty)
}

/// The declared byte-array layout has a leading byte tag. Keep the
/// array as one source value, but compare each active byte separately
/// at a native boundary. Even a one-byte array uses the aggregate ABI.
pub(super) fn byte_array_layout(prog: &mut Program, name: &str, n: u32) -> Result<TypeId> {
    let tag_ty = prog.distinct_copy(UCHAR);
    prog.rust_enums.insert(tag_ty, vec![0, 1]);
    let mut record = types::fields_layout(prog, vec![("<variant>".into(), tag_ty)], 0, None)?;
    record.size = n + 1;
    let fields = (0..n)
        .map(|i| Field {
            name: format!("value[{i}]").into(),
            ty: UCHAR,
            offset: i + 1,
            ..record.fields[0].clone()
        })
        .collect();
    let ty = types::install_record(prog, name.into(), record);
    prog.rust_data_enums.insert(
        ty,
        variant::Layout {
            tag_ty,
            variants: vec![
                (variant::Selector::Exact(0), vec![]),
                (variant::Selector::Exact(1), fields),
            ],
            pair: None,
            core_paths: false,
        },
    );
    prog.rust_layouts.insert(
        ty,
        format!("Rust layout Option<[u8;{n}]> size={} align=1 tag@0 some@1", n + 1),
    );
    Ok(ty)
}

/// A boolean and a unit alternative fit in one byte. Only the low
/// byte travels across the native ABI, with 2 for the empty arm.
pub(crate) const EMPTY_BOOL: u64 = 2;

fn single_payload(prog: &Program, a: TypeId, b: TypeId) -> Option<TypeId> {
    match (unit(prog, a), unit(prog, b)) {
        (true, false) => Some(b),
        (false, true) => Some(a),
        _ => None,
    }
}

fn payload(prog: &Program, ty: TypeId) -> Option<TypeId> {
    if let Some(&inner) = prog.rust_options.get(&ty).or_else(|| prog.rust_polls.get(&ty)) {
        Some(inner)
    } else {
        let &(a, b) = prog.rust_results.get(&ty)?;
        single_payload(prog, a, b)
    }
}

/// Raw storage and the invalid payload value used for the empty arm.
/// A second non-unit payload always requires an explicit tag here.
fn niche_arms(prog: &Program, a: TypeId, b: TypeId) -> Option<(TypeId, u64)> {
    let field = single_payload(prog, a, b)?;
    if field == BOOL {
        Some((UCHAR, EMPTY_BOOL))
    } else if field == RUST_CHAR {
        prog.rust_char_empty.map(|word| (UINT, u64::from(word)))
    } else if let Some(&(bits, _)) = prog.rust_enum_empty.get(&field) {
        let raw = match prog.bits(field) {
            8 => UCHAR,
            16 => USHORT,
            32 => UINT,
            64 => ULLONG,
            _ => return None,
        };
        Some((raw, bits))
    } else {
        nonzero::base(field).map(|raw| (raw, 0))
    }
}

pub(super) fn niche(prog: &Program, ty: TypeId) -> Option<(TypeId, u64)> {
    if non_null::niche(prog, ty) {
        return Some((UINT, 0));
    }
    niche_arms(prog, payload(prog, ty)?, VOID)
}

pub(crate) fn char_empty(prog: &Program, ty: TypeId) -> Option<u64> {
    let word = u64::from(prog.rust_char_empty?);
    (payload(prog, ty)? == RUST_CHAR).then_some(word)
}

pub(crate) fn bool_niche(prog: &Program, ty: TypeId) -> bool {
    payload(prog, ty) == Some(BOOL)
}

pub(super) fn nonzero_niche(prog: &Program, ty: TypeId) -> bool {
    payload(prog, ty).and_then(nonzero::base).is_some()
}

pub(crate) fn enum_niche(prog: &Program, ty: TypeId) -> Option<(&[u64], u64)> {
    let field = payload(prog, ty)?;
    let &(empty, _) = prog.rust_enum_empty.get(&field)?;
    Some((&prog.rust_enums[&field], empty))
}

// Unlike a reference or a function pointer, a raw data pointer can be
// null. A variant containing one needs a separate discriminant.
pub(super) fn raw_pointer(prog: &Program, ty: TypeId) -> bool {
    matches!(prog.types.get(ty as usize), Some(Type::Ptr(elem)) if !matches!(prog.ty(*elem), Type::Func(_)))
        && !memory::is_ref(prog, ty)
}

fn explicit_tag_arms(prog: &Program, a: TypeId, b: TypeId) -> bool {
    let scalar = |t| numeric_scalar(t) || raw_pointer(prog, t);
    let data = |t| scalar(t) || matches!(t, BOOL | RUST_CHAR) || nonzero::base(t).is_some();
    // An empty arm can occupy an invalid bit pattern of a bool,
    // char or NonZero. Only explicit tags belong on this path.
    if unit(prog, a) || unit(prog, b) {
        [a, b].iter().all(|&t| unit(prog, t) || scalar(t))
    } else {
        data(a) && data(b)
    }
}

pub(super) fn native_tagged(prog: &Program, ty: TypeId) -> bool {
    prog.rust_data_enums.contains_key(&ty)
        && char_result::ok_tag(prog, ty).is_none()
        && (prog.rust_options.contains_key(&ty)
            || prog.rust_polls.contains_key(&ty)
            || prog.rust_results.contains_key(&ty))
}

pub(super) fn layout(prog: &mut Program, name: &str, arms: [TypeId; 2], tag: &str) -> Result<TypeId> {
    let [a, b] = arms;
    if let Some((raw, empty)) = niche_arms(prog, a, b) {
        let ty = prog.distinct_copy(raw);
        if arms.contains(&RUST_CHAR) {
            // Also keys the proof cache on the build's chosen encoding.
            prog.rust_layouts.insert(ty, format!(
                "Rust variants with a char and an empty arm use a Unicode scalar value or {empty:#x} for the empty arm"
            ));
        } else if let Some((_, path)) = arms.iter().find_map(|t| prog.rust_enum_empty.get(t)) {
            prog.rust_layouts.insert(ty, format!(
                "Rust variants with {path} and an empty arm use a declared discriminant or {empty:#x} for the empty arm"
            ));
        }
        return Ok(ty);
    }
    if explicit_tag_arms(prog, a, b) && !compatible(prog, a, b) {
        return explicit_tag_layout(prog, name, arms);
    }
    let slot = storage(prog, a, b);
    let mut fields = vec![];
    if !unit(prog, slot) {
        fields.push(("value".into(), slot));
    }
    fields.push((tag.into(), BOOL));
    types::layout(prog, name.into(), fields)
}

pub(crate) fn pair_bytes(p: &Program, ty: TypeId) -> Option<u8> {
    let payload = if let Some(&t) = p.rust_options.get(&ty).or_else(|| p.rust_polls.get(&ty)) {
        t
    } else {
        let &(ok, err) = p.rust_results.get(&ty)?;
        if !compatible(p, ok, err) {
            return None;
        }
        storage(p, ok, err)
    };
    word(payload).then(|| p.bits(payload) / 8)
}

pub(crate) fn pair(p: &Program, ty: TypeId) -> bool {
    pair_bytes(p, ty).is_some()
}

/// The logical slot preserves the bits of either alternative.
pub(super) fn storage(p: &Program, ok: TypeId, err: TypeId) -> TypeId {
    if unit(p, ok) {
        return err;
    }
    if unit(p, err) || ok == err || !explicit_tag_arms(p, ok, err) {
        return ok;
    }
    // A bool, char or NonZero is only valid on its own arm. Keep the common
    // slot unconstrained even for equal-width alternatives.
    match p.bits(ok).max(p.bits(err)) {
        8 => UCHAR,
        16 => USHORT,
        32 => UINT,
        _ => ULLONG,
    }
}

fn borrowed(p: &Program, ty: TypeId) -> bool {
    memory::is_ref(p, ty) || memory::slice_elem(p, ty).is_some()
}

fn borrowed_result(p: &Program, ok: TypeId, err: TypeId) -> Option<(TypeId, bool)> {
    if unit(p, err) && borrowed(p, ok) {
        Some((ok, false))
    } else if unit(p, ok) && borrowed(p, err) {
        Some((err, true))
    } else {
        None
    }
}

/// Unlike an optional reference, a present NonNull slice can carry
/// any element count, including when its address is dangling.
pub(crate) fn non_null_slice_option(p: &Program, ty: TypeId) -> bool {
    option::payload(p, ty)
        .and_then(|t| non_null::slice_pointer(p, t))
        .is_some()
}

/// A borrowed variant carries a pointer, plus the length for a slice.
/// Only the logical record includes a separate tag. The second component
/// says whether the reference is carried by tag one (Some or Err).
pub(crate) fn borrow_variant(p: &Program, ty: TypeId) -> Option<(TypeId, bool)> {
    if let Some(inner) = option::payload(p, ty) {
        return borrowed(p, inner).then_some((inner, true));
    }
    if let Some(&inner) = p.rust_polls.get(&ty) {
        return borrowed(p, inner).then_some((inner, false));
    }
    let &(ok, err) = p.rust_results.get(&ty)?;
    borrowed_result(p, ok, err)
}

pub(crate) fn slice_variant(p: &Program, ty: TypeId) -> Option<(TypeId, bool)> {
    if let Some(inner) = option::payload(p, ty)
        && cstr::view(p, inner)
    {
        return Some((inner, true));
    }
    borrow_variant(p, ty).filter(|&(inner, _)| memory::slice_elem(p, inner).is_some())
}

pub(crate) fn thin_variant(p: &Program, ty: TypeId) -> Option<(TypeId, bool)> {
    borrow_variant(p, ty).filter(|&(inner, _)| memory::is_ref(p, inner))
}

/// The second word of these native variants is a single data pointer
/// whenever it is live. A mixed Result has no unique pointee type.
pub(crate) fn raw_variant(p: &Program, ty: TypeId) -> Option<TypeId> {
    let t = if let Some(&t) = p.rust_options.get(&ty).or_else(|| p.rust_polls.get(&ty)) {
        t
    } else {
        let &(ok, err) = p.rust_results.get(&ty)?;
        if ok == err || unit(p, err) {
            ok
        } else if unit(p, ok) {
            err
        } else {
            return None;
        }
    };
    raw_pointer(p, t).then_some(t)
}

fn payload_type(c: &mut Cursor<'_>, prog: &mut Program, names: &Names, module: &str) -> Result<TypeId> {
    if c.peek() == "(" {
        c.group("(")?.done()?;
        Ok(VOID)
    } else if c.peek() == "[" {
        c.ty(prog, names, module)
    } else if matches!(c.peek(), "&" | "*") {
        let ty = c.ty(prog, names, module)?;
        if !borrowed(prog, ty) && !raw_pointer(prog, ty) {
            return Err("unsupported Rust pointer variant payload".into());
        }
        Ok(ty)
    } else {
        c.scalar_type(names, module)
    }
}

/// Parse the last argument and the enclosing closing angle, including
/// both closing angles of `Result<(), NonZero<u32>>`.
fn last_payload(c: &mut Cursor<'_>, prog: &mut Program, names: &Names, module: &str) -> Result<TypeId> {
    if let Some(inner) = nonzero::word(c, names, module, 1) {
        return Ok(inner);
    }
    let inner = payload_type(c, prog, names, module)?;
    c.eat(",");
    c.expect(">")?;
    Ok(inner)
}

/// rustc uses an i1 scalar for bool and for an unsigned
/// one-byte enum with exactly the two discriminants zero and one.
pub(crate) fn boolean_scalar(p: &Program, ty: TypeId) -> bool {
    ty == BOOL
        || p.bits(ty) == 8
            && !p.is_signed(ty)
            && p.rust_enums
                .get(&ty)
                .is_some_and(|tags| tags.len() == 2 && tags.iter().all(|&tag| tag <= 1))
}

fn numeric_scalar(ty: TypeId) -> bool {
    expr::integer(ty) || matches!(ty, FLOAT | DOUBLE)
}

// Fieldless enums have a scalar representation but retain their type
// identity. Keep this separate from arithmetic and variant ABI rules.
fn aggregate_scalar(p: &Program, ty: TypeId) -> bool {
    numeric_scalar(ty) || p.rust_enums.contains_key(&ty)
}

fn pair_field(p: &Program, ty: TypeId) -> bool {
    ty == BOOL || aggregate_scalar(p, ty)
}

/// Native tuples and repr(C) records with two scalar fields pass each
/// field separately. Private offsets describe the object the source
/// accesses, independently of register or argument-stack locations.
pub(super) fn scalar_pair(p: &Program, ty: TypeId) -> Option<&[Field; 2]> {
    let Type::Record(id) = *p.ty(ty) else { return None };
    let rec = &p.records[id as usize];
    if non_null::slice_pointer(p, ty).is_some() || non_null_slice_option(p, ty) {
        return rec.fields.as_slice().try_into().ok();
    }
    if !types::is_tuple(p, ty) && !rec.name.as_deref()?.starts_with("Rust::") {
        return None;
    }
    let pair: &[Field; 2] = rec.fields.as_slice().try_into().ok()?;
    pair.iter().all(|f| pair_field(p, f.ty)).then_some(pair)
}

/// Native repr(C) structs other than scalar pairs follow the same
/// word-or-indirect rule as arrays, even for homogeneous floats under
/// AAPCS-VFP. Tuple field order is unspecified, so only assume
/// declaration order for three or more uniform widths.
pub(super) fn copy_record(p: &Program, ty: TypeId) -> bool {
    let Type::Record(id) = *p.ty(ty) else { return false };
    let rec = &p.records[id as usize];
    let fields = &rec.fields;
    if p.rust_transparent.contains_key(&ty)
        || matches!(fields.len(), 0 | 2)
        || !fields.iter().all(|f| aggregate_scalar(p, f.ty))
    {
        return false;
    }
    if types::is_tuple(p, ty) {
        let bits = p.bits(fields[0].ty);
        // rustc can reorder all but the final field according to the
        // available invalid bit patterns, even at equal alignment.
        // Retain declaration order only for ordinary numeric fields or
        // repetitions of one enum type in that prefix.
        let prefix = &fields[..fields.len() - 1];
        return fields.len() >= 3
            && fields.iter().all(|f| p.bits(f.ty) == bits)
            && (prefix.iter().all(|f| numeric_scalar(f.ty)) || prefix.iter().all(|f| f.ty == fields[0].ty));
    }
    rec.name.as_deref().is_some_and(|s| s.starts_with("Rust::"))
}

/// Direct enum components of supported native structs and tuples.
/// A data enum has separate rules for its active fields.
pub(super) fn enum_fields(p: &Program, ty: TypeId) -> impl Iterator<Item = &Field> {
    let fields = match *p.ty(ty) {
        Type::Record(id) if scalar_pair(p, ty).is_some() || copy_record(p, ty) => &p.records[id as usize].fields[..],
        _ => &[],
    };
    fields.iter().filter(|field| p.rust_enums.contains_key(&field.ty))
}

/// Validate every enum in the incoming copy, including when the body
/// returns that copy untouched. Pair arguments have already been packed
/// into source order. Only the field bits are constrained, never padding
/// or the unspecified high bits of a narrow argument register.
pub(crate) fn assume_enum_fields(p: &Program, fid: u32, ty: TypeId, tm: &mut Terms, words: &[T], pre: &mut Vec<T>) {
    if !p.rust.get(&fid).is_some_and(|abi| abi.native_abi && abi.enum_values) {
        return;
    }
    for field in enum_fields(p, ty) {
        let width = p.bits(field.ty);
        let index = (field.offset / 4) as usize;
        let value = if width == 64 {
            tm.concat(words[index + 1], words[index])
        } else {
            tm.extract(words[index], (field.offset % 4) as u8 * 8, width)
        };
        let mut valid = tm.fals();
        for &tag in &p.rust_enums[&field.ty] {
            let k = tm.konst(width, tag);
            let matches = tm.eq(value, k);
            valid = tm.or(valid, matches);
        }
        pre.push(valid);
    }
}

pub(crate) fn native_scalar_pair(p: &Program, fid: u32, ty: TypeId) -> Option<&[Field; 2]> {
    let abi = p.rust.get(&fid)?;
    if abi.native_enum_abi
        && let Some(layout) = p.rust_data_enums.get(&ty)
    {
        return layout.pair.as_ref();
    }
    if abi.int128_abi && wide::is_wide(p, ty) {
        // On Thumb each half starts on an even core register or an
        // 8-byte stack boundary. A result uses the same private buffer
        // as two u64 fields, low half first.
        let Type::Record(id) = *p.ty(ty) else { unreachable!() };
        return p.records[id as usize].fields.as_slice().try_into().ok();
    }
    if !abi.integer_pair_abi && !abi.float_pair_abi && !abi.bool_pair_abi {
        return None;
    }
    scalar_pair(p, ty)
}

/// Only pairs with both fields at most a word wide return in registers.
/// A pair containing a 64-bit field uses a caller-provided result slot.
pub(crate) fn native_word_pair(p: &Program, fid: u32, ty: TypeId) -> Option<&[Field; 2]> {
    native_scalar_pair(p, fid, ty).filter(|fields| fields.iter().all(|f| p.bits(f.ty) <= 32))
}

/// A private Result record can use narrower fields than the ABI pair.
/// Its payload slot must preserve all bits of either variant.
pub(super) fn result_type(prog: &mut Program, ok: TypeId, err: TypeId) -> Result<TypeId> {
    let exact = cstr::with_nul_error(prog, err)
        && (numeric_scalar(ok)
            || matches!(ok, BOOL | RUST_CHAR | VOID)
            || memory::slice_elem(prog, ok).is_some()
            || cstr::view(prog, ok));
    if [ok, err].iter().any(|&t| prog.types.get(t as usize).is_none())
        || ok != err
            && !exact
            && !(cstr::view(prog, ok) && err == VOID)
            && !char_result::supported(prog, ok, err)
            && !explicit_tag_arms(prog, ok, err)
            && niche_arms(prog, ok, err).is_none()
            && borrowed_result(prog, ok, err).is_none()
    {
        return Err("unsupported Rust Result payload types".into());
    }
    if let Some((&ty, _)) = prog.rust_results.iter().find(|(_, pair)| **pair == (ok, err)) {
        return Ok(ty);
    }
    let ty = if exact && ok != VOID {
        cstr::with_nul_layout(prog, ok, err)?
    } else if char_result::supported(prog, ok, err) {
        char_result::layout(prog, ok, err)?
    } else {
        layout(prog, "<Rust Result>", [ok, err], "error")?
    };
    prog.rust_results.insert(ty, (ok, err));
    Ok(ty)
}

pub(super) fn signature_type(
    c: &mut Cursor<'_>,
    prog: &mut Program,
    names: &Names,
    module: &str,
    c_abi: bool,
) -> Result<TypeId> {
    signature_slot(c, prog, names, module, c_abi, false)
}

pub(super) fn signature_slot(
    c: &mut Cursor<'_>,
    prog: &mut Program,
    names: &Names,
    module: &str,
    c_abi: bool,
    result: bool,
) -> Result<TypeId> {
    let native_result = result && !c_abi;
    if native_result && let Some(view) = cstr::reference(c, prog, names, module)? {
        return Ok(view);
    }
    let mut path = *c;
    let name = methods::qualified(&mut path, names, module).ok();
    let item = name.as_deref().and_then(|s| names.standard_item(s));
    if !c_abi && item == Some("task::Poll") {
        path.expect("<")?;
        let inner = last_payload(&mut path, prog, names, module)?;
        if !numeric_scalar(inner)
            && !unit(prog, inner)
            && niche_arms(prog, inner, VOID).is_none()
            && !borrowed(prog, inner)
            && !raw_pointer(prog, inner)
        {
            return Err("unsupported Rust Poll calling convention".into());
        }
        *c = path;
        return future::poll_type(prog, inner);
    }
    if c.peek() == "(" && !c_abi {
        let mut elements = c.group("(")?;
        let mut fields = Vec::new();
        while !elements.t.is_empty() {
            let field = elements.scalar_type(names, module)?;
            if !pair_field(prog, field) {
                return Err("unsupported Rust tuple calling convention".into());
            }
            fields.push(field);
            if !elements.eat(",") {
                elements.done()?;
            }
        }
        let ty = types::tuple_type(prog, fields)?;
        if scalar_pair(prog, ty).is_none() && !copy_record(prog, ty) {
            return Err("unsupported Rust tuple calling convention".into());
        }
        return Ok(ty);
    }
    let qualified = match item {
        Some("option::Option") => Some("Option"),
        Some("result::Result") => Some("Result"),
        _ => None,
    };
    if qualified.is_some() || matches!(c.peek(), "Option" | "Result") && c.t.get(1).is_some_and(|t| t.text == "<") {
        let name = if let Some(name) = qualified {
            *c = path;
            name
        } else {
            let name = c.ident()?;
            if names.may_be_pattern(module, name) || names.prelude_shadows.contains(&modules::join(module, name)) {
                return Err(format!("expected an unshadowed native Rust {name}"));
            }
            name
        };
        if name == "Option"
            && let Some(ty) = nonzero::optional_argument(c, prog, names, module, 0)
        {
            return Ok(ty);
        }
        c.expect("<")?;
        if native_result
            && name == "Option"
            && let Some(view) = cstr::reference(c, prog, names, module)?
        {
            c.eat(",");
            c.expect(">")?;
            return option::option_type(prog, view);
        }
        let inner = payload_type(c, prog, names, module)?;
        if c_abi && (name != "Option" || nonzero::base(inner).is_none()) {
            return Err("unsupported Rust variant in C calling convention".into());
        }
        if name == "Result" {
            c.expect(",")?;
            let err = last_payload(c, prog, names, module)?;
            if !char_result::supported(prog, inner, err)
                && !explicit_tag_arms(prog, inner, err)
                && niche_arms(prog, inner, err).is_none()
                && borrowed_result(prog, inner, err).is_none()
            {
                return Err("unsupported Rust Result representation".into());
            }
            return result_type(prog, inner, err);
        }
        c.eat(",");
        c.expect(">")?;
        if let Some(n) = option::byte_array(prog, inner)
            && !prog.rust_option_arrays.contains(&n)
        {
            return Err(format!(
                "native Rust Option<[u8;{n}]> requires --rust-layout 'Option<[u8;{n}]> size={} align=1 tag@0 some@1'",
                n + 1
            ));
        }
        let ty = option::option_type(prog, inner)?;
        if !pair(prog, ty)
            && niche(prog, ty).is_none()
            && !native_tagged(prog, ty)
            && !tag_only(prog, ty)
            && borrow_variant(prog, ty).is_none()
        {
            return Err("unsupported Rust Option calling convention".into());
        }
        return Ok(ty);
    }
    c.ty(prog, names, module)
}

impl Parser<'_, '_> {
    /// A mixed Result holds integer bits in its logical slot. Recover
    /// the selected value without rounding a float or quieting a NaN.
    pub(super) fn project_result(&mut self, slot: Expr, ty: TypeId) -> Expr {
        let error_offset = cstr::with_nul_offsets(self.prog, slot.ty)
            .map(|(offset, _)| offset)
            .or_else(|| string::utf8_result(self.prog, slot.ty).then_some(8));
        if slot.ty != ty
            && let Some(offset) = error_offset
        {
            // Private results with separate fields forward the whole
            // record until the active payload is selected.
            let EK::Load(place) = &slot.kind else { unreachable!() };
            let err = self.prog.rust_results[&slot.ty].1;
            variant::member(place, ty, if ty == err { offset } else { 0 })
        } else if slot.ty != ty && char_result::ok_tag(self.prog, slot.ty).is_some() {
            self.project_char_result(slot, ty)
        } else if unit(self.prog, ty) {
            expr(slot.loc, ty, EK::Const(0))
        } else if self.prog.is_float(ty) && slot.ty != ty {
            let bits = cast(slot, expr::float_bits(ty));
            self.builtin("__builtin_rust.from_bits".into(), ty, vec![bits])
        } else {
            cast(slot, ty)
        }
    }

    /// Evaluate the operand once, and leave the surrounding function on
    /// its failure path. Closures have a different return destination.
    pub(super) fn propagate(&mut self, value: Expr) -> Result<Expr> {
        if self.generics.is_none() {
            return Err("unsupported Rust ? return destination".into());
        }
        if self.prog.rust_polls.contains_key(&value.ty) {
            return self.poll_try(value);
        }
        let ret = self.return_type();
        let loc = value.loc;
        let ty = value.ty;
        let (save, mut payload, flag) = self.unpack(value)?;
        // An unannotated closure may only reveal its output type in
        // the tail or at the call site. Keep an inferred Err or None
        // until then, just like a literal constructor. In particular
        // the successful payload type can change across a question mark.
        let (failure, missing) = if let Some(&(ok, err)) = self.prog.rust_results.get(&ty) {
            // The residual converts the error through From only on the
            // returning path. An explicit Err constructor never converts.
            let error = conversion::defer(self.project_result(payload.clone(), err));
            payload = self.project_result(payload, ok);
            let failure = match ret {
                Some(ret) if self.prog.rust_polls.contains_key(&ret) => {
                    let inner = self.prog.rust_polls[&ret];
                    let result = if let Some(item) = option::payload(self.prog, inner) {
                        let err = self.make_result(item, error, true)?;
                        self.make_option(loc, item, Some(err))?
                    } else {
                        self.make_result(inner, error, true)?
                    };
                    self.poll_value(loc, inner, Some(result))?
                }
                Some(ret) => self.make_result(ret, error, true)?,
                None => expr(loc, expr::INFER_RESULT, EK::BitNot(Box::new(error))),
            };
            (failure, flag)
        } else {
            let failure = if let Some(ret) = ret {
                let inner = option::payload(self.prog, ret).ok_or("expected an Option return type for ?")?;
                self.make_option(loc, inner, None)?
            } else {
                expr(loc, expr::INFER_OPTION, EK::Const(0))
            };
            (failure, Self::boolean(loc, EK::LogNot(Box::new(flag))))
        };
        self.exit_if(save, missing, failure, payload)
    }

    pub(super) fn exit_if(&mut self, save: Expr, missing: Expr, failure: Expr, payload: Expr) -> Result<Expr> {
        let loc = save.loc;
        let exit = Stmt {
            loc,
            kind: self.return_to_caller(loc, Some(failure))?,
        };
        let stmts = vec![
            Stmt {
                loc,
                kind: SK::Expr(save),
            },
            Stmt {
                loc,
                kind: SK::If(missing, Box::new(exit), None),
            },
        ];
        Ok(self.control_value(stmts, payload))
    }

    pub(super) fn make_result(&mut self, ty: TypeId, x: Expr, error: bool) -> Result<Expr> {
        let &(ok, err) = self.prog.rust_results.get(&ty).ok_or("expected a Result type")?;
        let loc = x.loc;
        let value = self.resolve(x, if error { err } else { ok })?;
        if let Some((err_at, flag_at)) = cstr::with_nul_offsets(self.prog, ty) {
            let (success, payload) = if error {
                (self.absent_payload(loc, ok), value)
            } else {
                (value, self.absent_payload(loc, err))
            };
            let failed = expr(loc, BOOL, EK::Const(u64::from(error)));
            return Ok(self.aggregate(loc, ty, vec![(0, success), (err_at, payload), (flag_at, failed)]));
        }
        if string::utf8_result(self.prog, ty) {
            let (view, status) = if error {
                (self.absent_payload(loc, ok), value)
            } else {
                let success = expr(loc, ULLONG, EK::Const(0));
                (value, self.aggregate(loc, err, vec![(0, success)]))
            };
            return Ok(self.aggregate(loc, ty, vec![(0, view), (8, status)]));
        }
        if let Some(tag) = char_result::ok_tag(self.prog, ty) {
            return Ok(self.make_char_result(ty, tag, value));
        }
        if let Some((_, empty)) = niche(self.prog, ty) {
            return Ok(if !unit(self.prog, value.ty) {
                cast(value, ty)
            } else {
                block_expr::sequence(value, expr(loc, ty, EK::Const(empty)))
            });
        }
        let flag = expr(loc, BOOL, EK::Const(u64::from(error)));
        if let Some(layout) = self.prog.rust_data_enums.get(&ty) {
            let flag = cast(flag, layout.tag_ty);
            let fields = &layout.variants[usize::from(error)].1;
            let items = if let Some(field) = fields.first() {
                vec![(field.offset, value), (0, flag)]
            } else {
                vec![(0, block_expr::sequence(value, flag))]
            };
            return Ok(self.aggregate(loc, ty, items));
        }
        let slot = storage(self.prog, ok, err);
        if unit(self.prog, slot) {
            return Ok(self.aggregate(loc, ty, vec![(0, block_expr::sequence(value, flag))]));
        }
        let width = self.prog.size_of(slot).ok_or("unsized Rust Result payload")?;
        let stored = if unit(self.prog, value.ty) {
            block_expr::sequence(value, self.absent_payload(loc, slot))
        } else {
            cast(value, slot)
        };
        Ok(self.aggregate(loc, ty, vec![(0, stored), (width, flag)]))
    }

    pub(super) fn result_method(&mut self, x: Expr, name: &str, arg: Option<Expr>) -> Result<Expr> {
        if matches!(name, "and" | "or") {
            return self.result_eager(x, name, arg.ok_or("missing Result operand")?);
        }
        let (ok, err) = self.prog.rust_results[&x.ty];
        let loc = x.loc;
        let (save, slot, failed) = self.unpack(x)?;
        let payload = self.project_result(slot.clone(), ok);
        let error = self.project_result(slot, err);
        let passed = Self::boolean(loc, EK::LogNot(Box::new(failed.clone())));
        let result = match (name, arg) {
            ("is_ok", None) => passed,
            ("is_err", None) => failed,
            ("ok", None) => self.wrap_option(payload, passed)?,
            ("err", None) => self.wrap_option(error, failed)?,
            ("unwrap", arg @ None) | ("expect", arg @ Some(_)) => self.require_variant(payload, passed, arg)?,
            ("unwrap_err", arg @ None) | ("expect_err", arg @ Some(_)) => self.require_variant(error, failed, arg)?,
            ("unwrap_or_default", None) if ok == VOID => payload,
            ("unwrap_or", Some(fallback)) if unit(self.prog, ok) => self.resolve(fallback, ok)?,
            ("unwrap_or_default", None) if self.prog.rust_enums.contains_key(&ok) => {
                let fallback = self.default_value(loc, ok)?;
                self.branch(loc, passed, payload, fallback)?
            }
            ("unwrap_or_default", None) if self.prog.is_arith(ok) => {
                let fallback = expr(loc, ok, EK::Const(0));
                self.builtin("__builtin_rust.unwrap_or".into(), ok, vec![payload, passed, fallback])
            }
            ("unwrap_or", Some(fallback)) if matches!(self.prog.ty(ok), Type::Record(_)) => {
                // Like Option, evaluate the fallback even for success,
                // then select the whole record, including both words of &CStr.
                let v = self.resolve(fallback, ok)?;
                let (init, fallback) = self.save("<fallback>", v);
                block_expr::sequence(init, self.branch(loc, passed, payload, fallback)?)
            }
            ("unwrap_or", Some(fallback)) => {
                let v = self.resolve(fallback, ok)?;
                self.builtin("__builtin_rust.unwrap_or".into(), ok, vec![payload, passed, v])
            }
            _ => return Err(format!("unsupported Rust Result method '{name}'")),
        };
        Ok(expr(loc, result.ty, EK::Comma(Box::new(save), Box::new(result))))
    }
}
