//! Type aliases and records. Resolve declarations before reading function
//! signatures, so the order of the items in a file does not matter.
use super::*;
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub(super) enum ReprAlign {
    Packed(u32),
    Aligned(u32),
}

#[derive(Clone, Default)]
pub(super) struct Types {
    pub aliases: HashMap<String, Arc<aliases::Definition>>,
    pub active_aliases: Vec<String>,
    pub alias_depth: usize,
    pub alias_budget: Option<Arc<std::sync::atomic::AtomicUsize>>,
    pub paths: HashMap<TypeId, String>,
    pub variants: HashMap<String, variant::Variant>,
    pub variant_count: HashMap<TypeId, usize>,
    pub enum_defaults: HashMap<TypeId, u64>,
    pub named: HashMap<String, TypeId>,
    // Empty enums serve as namespaces. They are deliberately absent
    // from ordinary type lookup: there is no value of such a type.
    pub markers: HashMap<String, TypeId>,
    pub instances: HashMap<String, Vec<(Vec<generic::Argument>, TypeId)>>,
    // For each specialized record, map fields declared directly as a
    // type parameter from their byte offset to their argument position.
    pub generic_fields: HashMap<TypeId, HashMap<u32, usize>>,
    // Rust only specifies field order for repr(C). A logical record is
    // sufficient for local construction and field access, but its layout
    // must never be exposed to code outside that function.
    local_only: HashSet<TypeId>,
    // These records have known field offsets but the ordinary aggregate
    // ABI rules need not apply, including when nested in another record.
    pub modified_layout: HashSet<TypeId>,
    structs: HashSet<TypeId>,
    // A dependency shares the program's record ids but owns its own
    // methods and traits. Only import the layout for ordinary FFI records.
    pub imported: Arc<HashSet<TypeId>>,
    pub wide: [TypeId; 2],
    pub ordering: TypeId,
    pub arm_eabi: bool,
    pub context_ref: TypeId,
}

impl Types {
    fn register_record(&mut self, prog: &Program, ty: TypeId, export: &Export<'_>) {
        if export.repr.is_none() {
            self.local_only.insert(ty);
        }
        let Type::Record(id) = *prog.ty(ty) else { unreachable!() };
        if export.repr_align.is_some()
            || prog.records[id as usize]
                .fields
                .iter()
                .any(|f| self.modified_layout.contains(&f.ty))
        {
            self.modified_layout.insert(ty);
        }
        self.structs.insert(ty);
    }

    pub fn is_struct(&self, ty: TypeId) -> bool {
        self.structs.contains(&ty)
    }

    pub fn has_struct_fields(&self, ty: TypeId) -> bool {
        self.is_struct(ty) || self.imported.contains(&ty)
    }

    pub fn wide_type(&self, name: &str) -> Option<TypeId> {
        match name {
            "u128" => Some(self.wide[0]),
            "i128" => Some(self.wide[1]),
            _ => None,
        }
    }

    pub fn is_wide(&self, ty: TypeId) -> bool {
        self.wide.contains(&ty)
    }

    pub fn require_borrow(&self, prog: &Program, ty: TypeId) -> Result<()> {
        // No typed access establishes a zero-sized referent's required
        // alignment and non-nullness. Only support raw handles for now.
        if self.has_struct_fields(ty) && prog.size_of(ty) == Some(0) {
            return Err("borrow of a zero-sized Rust struct".into());
        }
        if private_layout(prog, ty) {
            return Err("unspecified Rust aggregate layout".into());
        }
        if prog.rust_layouts.contains_key(&ty) {
            Ok(())
        } else {
            self.require_layout(ty)
        }
    }

    pub fn require_layout(&self, ty: TypeId) -> Result<()> {
        if self.local_only.contains(&ty) {
            if self.paths.get(&ty).is_some_and(|path| self.markers.contains_key(path)) {
                return Err("uninhabited Rust enum used as a value".into());
            }
            Err("externally visible Rust struct needs an explicit representation".into())
        } else {
            Ok(())
        }
    }
}

pub(super) fn align(n: u32, a: u32) -> Result<u32> {
    n.checked_next_multiple_of(a)
        .filter(|&v| v <= i32::MAX as u32)
        .ok_or_else(|| "Rust struct too large".to_string())
}

fn register_struct(
    prog: &mut Program,
    names: &mut Names,
    specialized: Option<(&Names, &[generic::Param<'_>])>,
    decl: &Decl<'_>,
    path: &str,
    head: Cursor<'_>,
    layout: Option<&layout::Layout>,
) -> Result<TypeId> {
    if head.t.is_empty() && decl.body.is_none() && decl.export.repr.is_none() {
        // A unit struct has one value and no storage. Give each concrete
        // owner its own identity for associated items, without exposing
        // the placeholder type at an ABI boundary.
        let ty = prog.distinct_copy(VOID);
        names.types.local_only.insert(ty);
        names.const_names.insert(path.into());
        return Ok(ty);
    }
    let (scope, params) = specialized.unwrap_or((names, &[]));
    let (ty, fields) = record(prog, scope, decl, path, head, params, layout)?;
    // Keep the normal ownership checks for records with collection
    // fields. These fields can be borrowed, but their drop is unsupported.
    if layout.is_some_and(|l| !l.deques.is_empty()) {
        let Type::Record(id) = *prog.ty(ty) else { unreachable!() };
        for f in &prog.records[id as usize].fields {
            if deque::is(prog, f.ty) {
                names.destructors.insert(f.ty, None);
            }
        }
    }
    if !params.is_empty() {
        names.types.generic_fields.insert(ty, fields);
    }
    names.types.register_record(prog, ty, &decl.export);
    Ok(ty)
}

fn record(
    prog: &mut Program,
    names: &Names,
    decl: &Decl<'_>,
    path: &str,
    mut head: Cursor<'_>,
    params: &[generic::Param<'_>],
    layout: Option<&layout::Layout>,
) -> Result<(TypeId, HashMap<u32, usize>)> {
    let mut formal_fields = Vec::new();
    if !matches!(decl.export.repr, None | Some("C" | "transparent"))
        || decl.export.repr_align.is_some() && decl.export.repr != Some("C")
    {
        return Err("unsupported Rust representation".into());
    }
    let tuple = head.peek() == "(";
    let mut src = if tuple {
        head.group("(")?
    } else {
        decl.body.ok_or("missing fields")?
    };
    head.done()?;
    let mut fields = Vec::new();
    while !src.t.is_empty() {
        if src.eat("pub") && src.peek() == "(" {
            src.group("(")?;
        }
        let name = if tuple {
            fields.len().to_string()
        } else {
            let n = src.ident()?;
            src.expect(":")?;
            n.to_owned()
        };
        let start = src;
        if let Some(offsets) = layout.and_then(|l| l.deques.get(&name)) {
            let ty = deque::read_type(prog, names, &decl.module, &mut src, offsets)?;
            fields.push((name, ty));
            if !src.eat(",") {
                src.done()?;
            }
            continue;
        }
        let ty = src.ty(prog, names, &decl.module)?;
        if start.t.len() == src.t.len() + 1
            && let Some(i) = params
                .iter()
                .position(|p| p.constant.is_none() && p.name == start.peek())
        {
            formal_fields.push((fields.len(), i));
        }
        if drops::needs_drop(prog, names, ty) {
            return Err("nested Rust destructor".into());
        }
        if !prog.is_scalar(ty)
            && !names.types.is_struct(ty)
            && !memory::fixed(prog, ty).is_some_and(|(_, n)| n <= memory::MAX_ELEMENTS)
        {
            return Err("unsupported Rust struct field".into());
        }
        names.types.require_layout(ty)?;
        fields.push((name, ty));
        if !src.eat(",") {
            src.done()?;
        }
    }
    if fields.is_empty() || decl.export.repr == Some("transparent") && fields.len() != 1 {
        return Err("unsupported Rust record layout".into());
    }
    let first = fields[0].1;
    // FFI handles commonly use a single [T; 0] field. Keep T's
    // alignment, but don't give it storage. Other zero-sized fields
    // could share an offset with another member, which is also the
    // identity of a field in record construction and generic lookup.
    if fields.iter().any(|&(_, ty)| prog.size_of(ty) == Some(0))
        && !(decl.export.repr == Some("C") && fields.len() == 1 && matches!(memory::fixed(prog, first), Some((_, 0))))
    {
        return Err("unsupported zero-sized Rust struct field".into());
    }
    let ty = layout_with_alignment(prog, format!("Rust::{path}"), fields, decl.export.repr_align)?;
    if decl.export.repr == Some("transparent") {
        // Field types have already been laid out. Follow only transparent
        // wrappers here, leaving the nested records intact for field access.
        let carrier = unwrap_transparent(prog, first);
        prog.rust_transparent.insert(ty, carrier);
    }
    let Type::Record(id) = *prog.ty(ty) else { unreachable!() };
    let fields = &prog.records[id as usize].fields;
    let parameters = formal_fields
        .into_iter()
        .map(|(field, index)| (fields[field].offset, index))
        .collect();
    Ok((ty, parameters))
}

const TUPLE: &str = "<Rust tuple>";

pub(super) fn is_tuple(prog: &Program, ty: TypeId) -> bool {
    matches!(prog.types.get(ty as usize), Some(Type::Record(id)) if prog.records[*id as usize].name.as_deref() == Some(TUPLE))
}

// A generic T may name a logical aggregate using a private record.
// Passing the value through a modeled ABI does not establish the record's
// field offsets, size or alignment in Rust memory.
pub(super) fn private_layout(prog: &Program, ty: TypeId) -> bool {
    is_tuple(prog, ty)
        || cstr::view(prog, ty)
        || cstr::borrowed_view(prog, ty).is_some()
        || cstr::with_nul_error(prog, ty)
        || string::utf8_error(prog, ty)
        || memory::slice_elem(prog, ty).is_some()
        || non_null::slice_pointer(prog, ty).is_some()
        || prog.rust_results.contains_key(&ty)
        || prog.rust_polls.contains_key(&ty)
        || option::payload(prog, ty).is_some() && !nonzero::niche(prog, ty) && !non_null::niche(prog, ty)
}

// This is the logical field order. Only the layouts accepted by
// tagged::signature_type can cross a native ABI boundary by value.
pub(super) fn tuple_type(prog: &mut Program, types: Vec<TypeId>) -> Result<TypeId> {
    if let Some(&ty) = prog.rust_tuples.get(&types) {
        return Ok(ty);
    }
    if types.is_empty()
        || types
            .iter()
            .any(|&t| prog.types.get(t as usize).is_none() || prog.size_of(t).is_none_or(|s| s == 0))
    {
        return Err("expected known, sized Rust tuple components".into());
    }
    let members = types.iter().enumerate().map(|(i, &ty)| (i.to_string(), ty)).collect();
    let ty = layout(prog, TUPLE.to_owned(), members)?;
    prog.rust_tuples.insert(types, ty);
    Ok(ty)
}

pub(super) fn layout(prog: &mut Program, name: String, members: Vec<(String, TypeId)>) -> Result<TypeId> {
    layout_with_alignment(prog, name, members, None)
}

fn layout_with_alignment(
    prog: &mut Program,
    name: String,
    members: Vec<(String, TypeId)>,
    modifier: Option<ReprAlign>,
) -> Result<TypeId> {
    let record = fields_layout(prog, members, 0, modifier)?;
    Ok(install_record(prog, name, record))
}

pub(super) fn install_record(prog: &mut Program, name: String, mut record: Record) -> TypeId {
    let id = prog.records.len() as u32;
    record.name = Some(name.into());
    prog.records.push(record);
    prog.intern(Type::Record(id))
}

pub(super) fn fields_layout(
    prog: &Program,
    members: Vec<(String, TypeId)>,
    mut size: u32,
    modifier: Option<ReprAlign>,
) -> Result<Record> {
    // Packing caps each field's alignment, without changing its size
    // or internal offsets. align(N) raises only the record alignment.
    let (mut alignment, cap) = match modifier {
        Some(ReprAlign::Packed(n)) => (1, n),
        Some(ReprAlign::Aligned(n)) => (n, u32::MAX),
        None => (1, u32::MAX),
    };
    let mut fields = Vec::new();
    for (name, ty) in members {
        let a = prog.align_of(ty).min(cap);
        alignment = alignment.max(a);
        size = align(size, a)?;
        fields.push(Field {
            name: name.into(),
            ty,
            offset: size,
            bits: None,
            public: false,
            pointee_public: false,
        });
        size = size
            .checked_add(prog.size_of(ty).ok_or("unsized Rust field")?)
            .ok_or("Rust struct too large")?;
    }
    let size = align(size, alignment)?;
    Ok(Record {
        name: None,
        is_union: false,
        vector: false,
        fields,
        size,
        align: alignment,
        complete: true,
        zero_width: Vec::new(),
        bit_runs: Vec::new(),
        anon: Vec::new(),
    })
}

pub(super) fn enum_repr(name: &str) -> Option<TypeId> {
    primitive(name).filter(|&ty| !matches!(ty, BOOL | RUST_CHAR | FLOAT | DOUBLE))
}

// Handle only fieldless enums with an explicit integer representation.
// Keep each enum distinct from other enums and from its underlying type.
fn enumeration(prog: &mut Program, names: &mut Names, d: &Decl<'_>, path: &str) -> Result<TypeId> {
    let repr = d
        .export
        .repr
        .and_then(enum_repr)
        .ok_or("expected integer repr on Rust enum")?;
    let mut variants = d.body.ok_or("expected Rust enum body")?;
    let mut values = Vec::new();
    let mut default = None;
    let mut tags = HashSet::new();
    let max = pattern::Interval::domain(prog, repr).high as u64;
    let mut next = Some(constant::Value {
        ty: repr,
        bits: 0,
        core_paths: false,
    });
    while !variants.t.is_empty() {
        let (name, marked) = variants.variant_header()?;
        let variant = modules::join(path, name);
        let value = if variants.eat("=") {
            constant::evaluate(prog, names, &d.module, repr, &mut variants)?
        } else {
            next.ok_or("Rust enum discriminant overflow")?
        };
        if !tags.insert(value.bits) {
            return Err("duplicate Rust enum discriminant".into());
        }
        if marked && default.replace(value.bits).is_some() {
            return Err("multiple Rust default variants".into());
        }
        if !variants.eat(",") {
            variants.done()?;
        }
        next = (value.bits != max).then_some(constant::Value {
            bits: value.bits.wrapping_add(1),
            ..value
        });
        values.push((variant, value));
    }
    if values.is_empty() {
        return Err("uninhabited Rust enum".into());
    }
    let ty = prog.distinct_copy(repr);
    if let Some(bits) = default {
        names.types.enum_defaults.insert(ty, bits);
    }
    prog.rust_enums.insert(ty, values.iter().map(|(_, v)| v.bits).collect());
    for (variant, value) in values {
        names
            .constants
            .insert(variant, constant::Item::new_scalar(ty, value.bits, value.core_paths));
    }
    Ok(ty)
}

fn plain_record(prog: &Program, names: &Names, ty: TypeId) -> bool {
    !names.types.local_only.contains(&ty)
        && !names.types.modified_layout.contains(&ty)
        && !prog.rust_transparent.contains_key(&ty)
        && !names.destructors.contains_key(&ty)
}

fn numeric(ty: TypeId) -> bool {
    expr::integer(ty) || matches!(ty, FLOAT | DOUBLE)
}

/// bindgen describes an opaque C object by its storage, including
/// alignment. Only arrays whose elements accept any bit pattern qualify.
pub(super) fn ffi_storage(prog: &Program, names: &Names, ty: TypeId) -> bool {
    let Type::Record(id) = *prog.ty(ty) else { return false };
    let [field] = prog.records[id as usize].fields.as_slice() else {
        return false;
    };
    names.types.has_struct_fields(ty)
        && plain_record(prog, names, ty)
        && memory::fixed(prog, field.ty).is_some_and(|(elem, _)| numeric(elem))
}

/// Only plain repr(C) records whose fields need no crate-specific
/// validity or ownership information. Raw pointers are not references.
pub(super) fn ffi_records<'a>(prog: &'a Program, names: &'a Names) -> impl Iterator<Item = TypeId> + 'a {
    names.types.structs.iter().copied().filter(move |&ty| {
        if ffi_storage(prog, names, ty) {
            return true;
        }
        if !plain_record(prog, names, ty) || names.types.generic_fields.contains_key(&ty) {
            return false;
        }
        let Type::Record(id) = *prog.ty(ty) else { return false };
        let fields = &prog.records[id as usize].fields;
        fields.iter().all(|field| {
            numeric(field.ty) || !memory::is_ref(prog, field.ty) && prog.pointee(field.ty).is_some_and(numeric)
        })
    })
}

pub(super) fn collect(prog: &mut Program, krate: &mut Crate<'_>, opts: &Options) -> Result<()> {
    let names = &mut krate.names;
    names.types.imported = Arc::new(names.record_imports(prog));
    // A plain repr(C) data enum and core::ffi::c_char both depend on
    // the target. Require the target cfg explicitly and never infer it
    // from the code being checked.
    let target = |prefix: &str| {
        let mut values = opts.cfg.iter().filter_map(|arg| arg.strip_prefix(prefix));
        let unique = values.next()?;
        values.next().is_none().then_some(unique)
    };
    names.types.arm_eabi = target("target_arch=") == Some("\"arm\"")
        && target("target_os=") == Some("\"none\"")
        && matches!(target("target_abi="), Some("\"eabi\"" | "\"eabihf\""));
    let short_tags = names.types.arm_eabi && !prog.int_enums;
    names.types.wide = wide::install(prog)?;
    // A polling context can only be passed through as an opaque pointer.
    let pointer = prog.ptr_to(VOID);
    names.types.context_ref = prog.distinct_copy(pointer);
    // core::cmp::Ordering is repr(i8). Keep its identity distinct
    // from i8 so that only its three discriminants are valid inputs.
    names.types.ordering = prog.distinct_copy(SCHAR);
    prog.rust_enums.insert(names.types.ordering, vec![u64::MAX, 0, 1]);
    let mut functions = constant::Functions::collect(names, &krate.decls)?;
    let mut unresolved = Vec::new();
    let mut claimed = HashSet::new();
    // Plain unit structs use a storage-free placeholder, which would lose
    // a guard's destructor. Keep such guards out of the type table from
    // the start, before aliases, signatures or generic instances can use
    // them. drops::owners still validates the impl and its owner.
    let guards: HashSet<_> = krate
        .decls
        .iter()
        .filter_map(|d| {
            let mut head = d.head;
            head.expect("impl").ok()?;
            if head.eat("core") {
                head.expect("::").ok()?;
                head.expect("ops").ok()?;
                head.expect("::").ok()?;
            }
            head.expect("Drop").ok()?;
            head.expect("for").ok()?;
            let path = methods::qualified(&mut head, names, &d.module).ok()?;
            head.t.is_empty().then_some(path)
        })
        .collect();
    for d in &krate.decls {
        let mut head = d.head;
        if head.peek() == "const" && head.t.get(2).is_some_and(|t| t.text == ":") {
            head.next()?;
            let name = head.ident()?;
            let path = modules::join(&d.module, name);
            if name != "_" {
                if names.may_be_pattern(&d.module, name) {
                    return Err(format!("ambiguous Rust constant '{path}'"));
                }
                names.const_names.insert(path.clone());
                if d.body.is_none() && d.export.unsupported.is_none() {
                    unresolved.push((d, "const", path, head));
                }
            }
            continue;
        }
        if !matches!(head.peek(), "type" | "struct" | "enum") || d.export.unsupported.is_some() {
            continue;
        }
        let kind = head.next()?;
        if d.export.repr_align.is_some() && (kind != "struct" || d.export.repr != Some("C")) {
            continue;
        }
        let path = modules::join(&d.module, head.ident()?);
        if !claimed.insert(path.clone()) || names.is_imported(&path) {
            return Err(format!("ambiguous Rust type '{path}'"));
        }
        // A record generic over lifetimes alone has a single nominal
        // type and symbol. Its field layout still needs the usual repr.
        if kind == "struct" {
            if head.t.is_empty() && d.body.is_none() && guards.contains(&path) {
                names.const_names.insert(path);
                continue;
            }
            generic::erase_lifetimes(&mut head);
        }
        if kind == "type" && head.peek() == "<" && d.body.is_none() {
            if let Ok(alias) = aliases::Definition::parse(&d.module, head, false) {
                names.types.aliases.insert(path, Arc::new(alias));
            }
            continue;
        }
        if kind == "enum" && head.t.is_empty() && d.body.is_some_and(|body| body.t.is_empty()) {
            // Reserve a unique identity for impl lookup only. Layout queries
            // (including an implicit self parameter) must always fail.
            let ty = prog.distinct_copy(VOID);
            names.types.local_only.insert(ty);
            names.types.paths.insert(ty, path.clone());
            names.types.markers.insert(path, ty);
        } else if !matches!(head.peek(), "<" | "where") {
            unresolved.push((d, kind, path, head));
        }
    }
    let layouts: HashMap<_, _> = opts
        .layouts
        .iter()
        .filter_map(|(full, layout)| {
            let (root, path) = full.split_once("::")?;
            (root == krate.name && !opts.reexport_only && (!layout.deques.is_empty() || layout.enum_tag().is_some()))
                .then_some((path, layout))
        })
        .collect();
    let mut pending = impls::requests(&krate.decls, names)?;
    let mut associated = Vec::new();
    let mut seen = HashSet::new();
    names.associated.defer_trait_lookup = true;
    // Each successful pass resolves at least one more name. Unresolved
    // dependencies remain unknown types and only fail bodies using them.
    for _ in 0..64 {
        let before = unresolved.len() + pending.len() + associated.len() + functions.len();
        functions.resolve(prog, names);
        pending.retain(|request| {
            let Some((path, args, scoped)) = request.resolve(names) else {
                return true;
            };
            if names.types.named.contains_key(&path) {
                return false;
            }
            let Ok(ty) = register_struct(
                prog,
                names,
                Some((&scoped, &request.params)),
                request.decl,
                &path,
                request.head,
                None,
            ) else {
                return true;
            };
            names
                .types
                .instances
                .entry(request.base.clone())
                .or_default()
                .push((args, ty));
            names.types.paths.insert(ty, path.clone());
            names.types.named.insert(path, ty);
            false
        });
        unresolved.retain(|(d, kind, path, initial)| {
            let mut head = *initial;
            if *kind == "const" {
                let Ok(value) = constant::definition(prog, names, &d.module, head) else {
                    return true;
                };
                names.constants.insert(path.clone(), value);
                return false;
            }
            let ty = if *kind == "enum" {
                if !head.t.is_empty() {
                    return true;
                }
                let short_tag = short_tags && d.export.repr == Some("C");
                let borrowed_tag = layouts.get(path.as_str()).and_then(|l| l.enum_tag());
                if let Ok(ty) = enumeration(prog, names, d, path) {
                    ty
                } else if let Ok(ty) = variant::collect(prog, names, d, path, short_tag, borrowed_tag) {
                    if !short_tag && d.export.repr.and_then(enum_repr).is_none() {
                        names.types.local_only.insert(ty);
                    }
                    ty
                } else {
                    return true;
                }
            } else if *kind == "type" {
                if !head.eat("=") {
                    return true;
                }
                let mut marker = head;
                if let Some(ty) = marker.marker_type(names, &d.module)
                    && marker.t.is_empty()
                {
                    names.types.markers.insert(path.clone(), ty);
                    return false;
                }
                let target = head;
                let Ok(ty) = head.ty(prog, names, &d.module) else {
                    return true;
                };
                if !head.t.is_empty() {
                    return true;
                }
                if let Some(name) = associated::primitive_target(names, &d.module, target) {
                    names.primitive_names.insert(path.clone(), name);
                }
                ty
            } else {
                let Ok(ty) = register_struct(prog, names, None, d, path, head, layouts.get(path.as_str()).copied())
                else {
                    return true;
                };
                ty
            };
            if *kind != "type" {
                names.types.paths.insert(ty, path.clone());
            }
            names.types.named.insert(path.clone(), ty);
            false
        });
        associated::resolve(prog, names, &mut associated);
        let remaining = unresolved.len() + pending.len() + associated.len() + functions.len();
        if before == remaining || remaining == 0 {
            // A projection can unlock a type alias used as an impl
            // owner. Discover those items before allowing implicit
            // trait lookup to select a competing default.
            let count = functions.len() + names.const_templates.len();
            let items = associated::collect(names, &krate.decls, &mut seen, &mut functions)?;
            if !items.is_empty() || count != functions.len() + names.const_templates.len() {
                associated.extend(items);
                continue;
            }
            if names.associated.defer_trait_lookup {
                names.associated.defer_trait_lookup = false;
                if remaining != 0 {
                    continue;
                }
            }
            return Ok(());
        }
    }
    Err("Rust type and constant dependency limit".into())
}

pub(super) struct BlockType<'a> {
    path: String,
    decl: Decl<'a>,
}

pub(super) fn block_type(mut scan: Cursor<'_>) -> Result<bool> {
    while scan.eat("#") {
        scan.group("[")?;
    }
    Ok(matches!(scan.peek(), "struct" | "type"))
}

impl<'a> Parser<'_, 'a> {
    /// Reserve names before reading the right hand sides. An alias in a
    /// nested block can hide a module item, import or outer block alias.
    /// Qualified paths through self, super and crate bypass these bindings.
    pub(super) fn block_types(
        &mut self,
        mut scan: Cursor<'a>,
        imports: &HashSet<String>,
    ) -> Result<Vec<BlockType<'a>>> {
        let mut items = Vec::new();
        let mut declared = HashSet::new();
        // Every resolved declaration installs one private name, including
        // aliases that allocate no new type. Closures retain the old paths.
        let scope = self.names.types.named.len() + self.names.types.markers.len() + self.names.types.aliases.len();
        while !scan.t.is_empty() {
            if matches!(scan.peek(), "(" | "{" | "[") {
                scan.group(scan.peek())?;
            } else if block_type(scan)? {
                let loc = scan.loc();
                let export = scan.attributes(self.module, &mut String::new())?;
                let (head, body) = scan.item()?;
                let mut tail = head;
                let kind = tail.next()?;
                let name = tail.ident()?;
                let key = modules::join(self.module, name);
                if export.unsupported.is_some()
                    || primitive_name(name)
                    || items.len() >= 128
                    || matches!(name, "core" | "std" | "Self" | "_")
                    || self.names.block.constants.contains_key(name)
                    || !declared.insert(key.clone())
                    || imports.contains(&key)
                    || self.names.primitive_params.contains(&key)
                    || self.names.associated.bounds.contains_key(name)
                    || self.names.imported_macro(self.module, name)?
                {
                    return Err(format!("ambiguous or unsupported Rust block type '{name}'"));
                }
                if kind == "type"
                    && (body.is_some()
                        || tail.peek() != "<" && !tail.eat("=")
                        || !export.derives.is_empty()
                        || export.repr.is_some()
                        || export.repr_align.is_some()
                        || export.symbol.is_some()
                        || tail.t.iter().any(|t| {
                            t.text == "Self"
                                || self
                                    .names
                                    .primitive_params
                                    .contains(&modules::join(self.module, t.text))
                                || self.names.associated.bounds.contains_key(t.text)
                        }))
                {
                    return Err(format!("unsupported Rust block alias '{name}'"));
                }
                let decl = Decl {
                    bindings: vec![],
                    trait_default: false,
                    owner: None,
                    interface: None,
                    module: self.module.into(),
                    head,
                    body,
                    loc,
                    export,
                };
                let path = format!("<block{scope}>::{name}");
                if kind == "type" && head.t.get(2).is_some_and(|t| t.text == "<") {
                    let alias = aliases::Definition::parse(self.module, tail, true)?;
                    self.names.to_mut().types.aliases.insert(path.clone(), Arc::new(alias));
                }
                Arc::make_mut(&mut self.names.to_mut().block)
                    .imports
                    .insert(key, path.clone());
                items.push(BlockType { decl, path });
            } else {
                scan.next()?;
            }
        }
        Ok(items)
    }

    pub(super) fn resolve_block_type(&mut self, item: &BlockType<'a>) -> Result<()> {
        let BlockType { decl, path } = item;
        let mut tail = decl.head;
        let kind = tail.next()?;
        tail.ident()?;
        if kind == "type" {
            if tail.peek() == "<" {
                return Ok(());
            }
            tail.expect("=")?;
            let mut marker = tail;
            if let Some(ty) = marker.marker_type(&self.names, self.module)
                && marker.t.is_empty()
            {
                self.names.to_mut().types.markers.insert(path.clone(), ty);
                return Ok(());
            }
            let spelling = tail;
            let ty = self.local_type(&mut tail)?;
            tail.done()?;
            let names = self.names.to_mut();
            if let Some(name) = associated::primitive_target(names, self.module, spelling) {
                names.primitive_names.insert(path.clone(), name);
            }
            // An alias preserves the original owner's method and ABI paths.
            names.types.named.insert(path.clone(), ty);
            return Ok(());
        }
        let names = self.names.to_mut();
        let traits = derive::traits(names, decl)?;
        let (ty, _) = record(self.prog, names, decl, path, tail, &[], None)?;
        names.types.register_record(self.prog, ty, &decl.export);
        names.types.paths.insert(ty, path.clone());
        names.types.named.insert(path.clone(), ty);
        if traits.contains(&"Default") && !names.core_shadowed {
            let interface = derive::DEFAULT;
            names.interfaces.entry(ty).or_default().push(interface.into());
            let base = names.item_path(Some(ty), None, self.module, "default");
            names.associated.method(base, Some(interface.into()));
            let method = names.item_path(Some(ty), Some(interface), self.module, "default");
            names.derived_defaults.insert(method, ty);
        }
        Ok(())
    }

    pub(super) fn construct(&mut self, loc: Loc, ty: TypeId, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let Type::Record(id) = *self.prog.ty(ty) else {
            return Err("expected Rust struct".into());
        };
        let tuple = c.peek() == "(";
        let mut src = c.group(if tuple { "(" } else { "{" })?;
        let fields = self.prog.records[id as usize].fields.clone();
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        while !src.t.is_empty() {
            if !tuple && src.eat("..") {
                if self.names.destructors.contains_key(&ty) {
                    return Err("Rust record update with Drop".into());
                }
                // The base expression runs after every explicit field,
                // exactly once, even if it contributes no fields.
                let base = self.value_at(&mut src, Some(ty), depth + 1)?;
                src.done()?;
                let (save, base) = self.save("<record update>", base);
                let mut init = Some(save);
                for field in fields.iter().filter(|f| !seen.contains(&f.offset)) {
                    let value = self.field(base.clone(), &field.name)?;
                    let value = if let Some(save) = init.take() {
                        block_expr::sequence(save, value)
                    } else {
                        value
                    };
                    items.push((field.offset, value));
                }
                if let Some(save) = init {
                    let (offset, last) = items.pop().ok_or("empty Rust record update")?;
                    let (before, last) = self.save("<last updated field>", last);
                    items.push((offset, block_expr::sequence(before, block_expr::sequence(save, last))));
                }
                break;
            }
            let name = if tuple {
                items.len().to_string()
            } else {
                src.peek().to_owned()
            };
            let field = fields
                .iter()
                .find(|f| *f.name == name)
                .ok_or_else(|| format!("unknown field '{name}'"))?;
            if !seen.insert(field.offset) {
                return Err(format!("duplicate field '{name}'"));
            }
            if !tuple && src.t.get(1).is_some_and(|t| t.text == ":") {
                src.ident()?;
                src.expect(":")?;
            }
            let v = self.value_at(&mut src, Some(field.ty), depth + 1)?;
            items.push((field.offset, v));
            if !src.eat(",") {
                src.done()?;
            }
        }
        if fields.len() != items.len() {
            return Err("missing Rust fields".into());
        }
        Ok(self.aggregate(loc, ty, items))
    }

    pub(super) fn tuple(&mut self, loc: Loc, items: Vec<Expr>) -> Result<Expr> {
        if items
            .iter()
            .any(|x| infer::untyped(x.ty) || x.ty == expr::INFER_DEFAULT)
        {
            // Only a parser marker until the destination supplies the
            // types and layout. No storage is allocated yet.
            let items = items.into_iter().map(|x| (0, x)).collect();
            return Ok(expr::expr(
                loc,
                expr::INFER_TUPLE,
                EK::Compound {
                    var: u32::MAX,
                    zero: false,
                    items,
                },
            ));
        }
        let ty = tuple_type(self.prog, items.iter().map(|x| x.ty).collect())?;
        let Type::Record(id) = *self.prog.ty(ty) else {
            unreachable!()
        };
        let fields = &self.prog.records[id as usize].fields;
        let items = fields.iter().zip(items).map(|(f, x)| (f.offset, x)).collect();
        Ok(self.aggregate(loc, ty, items))
    }

    pub(super) fn aggregate(&mut self, loc: Loc, ty: TypeId, mut items: Vec<(u32, Expr)>) -> Expr {
        self.snapshot_fields(&mut items);
        // Preserve Rust's evaluation order even with fields out of layout order.
        let var = self.locals.len() as u32;
        self.locals.push(Local {
            name: "<struct>".into(),
            ty,
        });
        let place = Expr {
            loc,
            ty,
            kind: EK::Compound {
                var,
                zero: false,
                items,
            },
        };
        Expr {
            loc,
            ty,
            kind: EK::Load(Box::new(place)),
        }
    }

    fn record_field(&self, ty: TypeId, name: &str) -> Result<&Field> {
        if !self.names.types.has_struct_fields(ty) && !is_tuple(self.prog, ty) {
            return Err("expected a struct".into());
        }
        let Type::Record(id) = *self.prog.ty(ty) else {
            return Err("expected a record".into());
        };
        self.prog.records[id as usize]
            .fields
            .iter()
            .find(|f| &*f.name == name)
            .ok_or_else(|| format!("unknown Rust field '{name}'"))
    }

    /// The offset_of! macro accepts nested fields, including numeric
    /// fields of tuple structs. Every parent must have a specified layout.
    pub(super) fn offset_of(&mut self, c: &mut Cursor<'a>) -> Result<Expr> {
        self.core_paths = true;
        let loc = c.loc();
        c.expect("!")?;
        let mut args = c.group(c.peek())?;
        let mut ty = args.ty(self.prog, &self.names, self.module)?;
        args.expect(",")?;
        let mut offset = 0u32;
        loop {
            // The lexer reads consecutive tuple indices like 1.0 as
            // one numeric token, but here each index selects a field.
            for name in args.next()?.split('.') {
                self.names.types.require_layout(ty)?;
                if !self.names.types.has_struct_fields(ty) {
                    return Err("offset_of! requires a Rust struct with known layout".into());
                }
                let field = self.record_field(ty, name)?;
                offset = offset.checked_add(field.offset).ok_or("Rust field offset overflow")?;
                ty = field.ty;
            }
            if !args.eat(".") {
                break;
            }
        }
        args.eat(",");
        args.done()?;
        Ok(expr::expr(loc, UINT, EK::Const(offset.into())))
    }

    pub(super) fn field(&mut self, x: Expr, name: &str) -> Result<Expr> {
        let loc = x.loc;
        // A value expression such as make_pair(x) or a conditional
        // creates a temporary before field projection. Keep its own
        // storage so a borrow of the field cannot mutate a copied input.
        let x = if !matches!(x.kind, EK::Load(_))
            && (self.names.types.has_struct_fields(x.ty) || is_tuple(self.prog, x.ty))
        {
            self.aggregate(loc, x.ty, vec![(0, x)])
        } else {
            x
        };
        let place = if memory::is_ref(self.prog, x.ty) {
            self.prog.strict_aliasing_off = true;
            Expr {
                loc,
                ty: self.prog.pointee(x.ty).unwrap(),
                kind: EK::Deref(Box::new(x)),
            }
        } else if let EK::Load(lv) = x.kind {
            *lv
        } else {
            return Err("expected Rust struct place".into());
        };
        let field = self.record_field(place.ty, name)?;
        let ty = field.ty;
        let lv = Expr {
            loc,
            ty,
            kind: EK::Member(Box::new(place), field.offset),
        };
        Ok(Expr {
            loc,
            ty,
            kind: EK::Load(Box::new(lv)),
        })
    }
}
