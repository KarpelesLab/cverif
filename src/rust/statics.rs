//! Static objects have addresses and persistent storage. A mutable
//! object's initializer belongs to the data comparison, never to a
//! function's assumptions about the value at entry.

use super::*;

#[derive(Clone, Copy)]
pub(super) enum Storage {
    Object(u32, TypeId),
    Unit,
}

/// Only the constructor of the declared unit struct itself. A call, a
/// block, or a different value of this type still needs normal evaluation.
fn unit_constructor(prog: &Program, names: &Names, module: &str, ty: TypeId, mut src: Cursor<'_>) -> bool {
    if ty == VOID || !tagged::unit(prog, ty) {
        return false;
    }
    let Ok(path) = methods::qualified(&mut src, names, module) else {
        return false;
    };
    src.t.is_empty() && names.types.paths.get(&ty) == Some(&path) && names.types.named.get(&path) == Some(&ty)
}

fn scalar<'a>(prog: &mut Program, names: &Names, module: &'a str, ty: TypeId, src: &mut Cursor<'a>) -> Result<u64> {
    if prog.is_atomic(ty) {
        return atomic::initializer(prog, names, module, ty, src);
    }
    constant::evaluate(prog, names, module, ty, src).map(|v| v.bits)
}

/// Borrowed literals have a relocation and, for a slice, a byte count.
fn borrowed(prog: &mut Program, ty: TypeId, bytes: Arc<[u8]>) -> Result<Init> {
    let n = bytes.len() as u32;
    if n == 0 {
        return Err("address of an empty static string".into());
    }
    let id = prog.strings.len() as u32;
    prog.strings.push(bytes);
    let mut init = Init {
        bytes: vec![0; 4],
        relocs: vec![(0, SymRef::Str(id), 0)],
    };
    if memory::slice_elem(prog, ty).is_some() {
        init.bytes.extend(n.to_le_bytes());
    }
    Ok(init)
}

fn initializer<'a>(
    prog: &mut Program,
    names: &Names,
    module: &'a str,
    ty: TypeId,
    mut src: Cursor<'a>,
) -> Result<Init> {
    if src.peek() == "*" && src.t.get(1).is_some_and(|t| string::is_literal(t.text)) {
        src.expect("*")?;
        let token = src.next()?;
        src.done()?;
        let (bytes, binary) = string::literal(token)?;
        let n = u32::try_from(bytes.len()).map_err(|_| "string is too long")?;
        if !binary || memory::fixed(prog, ty) != Some((UCHAR, n)) {
            return Err("incompatible static string type".into());
        }
        return Ok(Init {
            bytes,
            relocs: Vec::new(),
        });
    }
    if string::byte_view(prog, ty) && src.peek() != "&" {
        let constant::Data::Literal(bytes) = constant::item(prog, names, module, ty, &mut src)?.bits else {
            return Err("expected a borrowed literal".into());
        };
        src.done()?;
        return borrowed(prog, ty, bytes);
    }
    let mut init = Init::default();
    if memory::is_ref(prog, ty) || memory::slice_elem(prog, ty).is_some() {
        src.expect("&")?;
        let mut name = src.ident()?.to_owned();
        while src.eat("::") {
            name = modules::join(&name, src.ident()?);
        }
        let path = names.resolve(module, &name)?;
        let (id, target) = names.static_object(&path)?.ok_or("unknown referenced static")?;
        init.relocs.push((0, SymRef::Global(id), 0));
        init.bytes.resize(4, 0);
        if let Some(elem) = memory::slice_elem(prog, ty) {
            let (_, count) = memory::fixed(prog, target)
                .filter(|&(t, _)| t == elem)
                .ok_or("expected an array for a static slice")?;
            init.bytes.extend(count.to_le_bytes());
        } else if prog.pointee(ty) != Some(target) {
            return Err("incompatible static reference".into());
        }
    } else if let Some((elem, _)) = memory::fixed(prog, ty) {
        let constant::Data::Array(values) = constant::item(prog, names, module, ty, &mut src)?.bits else {
            return Err("expected a static array initializer".into());
        };
        let stride = prog.size_of(elem).unwrap() as usize;
        for value in values.iter() {
            init.bytes.extend_from_slice(&value.to_le_bytes()[..stride]);
        }
    } else {
        let value = scalar(prog, names, module, ty, &mut src)?.to_le_bytes();
        init.bytes
            .extend_from_slice(&value[..prog.size_of(ty).unwrap() as usize]);
    }
    src.done()?;
    if Some(init.bytes.len() as u32) != prog.size_of(ty) {
        return Err("wrong number of elements in a static initializer".into());
    }
    Ok(init)
}

fn object(name: Arc<str>, ty: TypeId, write: bool, loc: Loc, init: Option<Init>) -> Global {
    Global {
        name,
        ty,
        // Even private statics may be modified by code outside the
        // supported source subset. Do not infer C internal linkage.
        is_static: false,
        is_local_static: false,
        is_const: !write,
        is_volatile: false,
        defined: init.is_some(),
        init,
        loc,
        literal: false,
    }
}

pub(super) fn collect(prog: &mut Program, externs: &mut Externs, krate: &mut Crate<'_>) -> Result<()> {
    let names = &mut krate.names;
    let mut pending = Vec::new();
    for d in &krate.decls {
        let mut src = d.head;
        if !src.eat("static") {
            continue;
        }
        let write = src.eat("mut");
        let name = src.ident()?;
        let path = modules::join(&d.module, name);
        if names.may_be_pattern(&d.module, name) || names.statics.contains_key(&path) {
            return Err(format!("ambiguous Rust static '{path}'"));
        }
        let mut ty = || {
            if d.body.is_some() || d.export.unsupported.is_some() {
                return Err("unsupported Rust static declaration".to_string());
            }
            src.expect(":")?;
            let ty = match atomic::atomic_type(&mut src, prog, names, &d.module) {
                Some(ty) => ty,
                None => src.ty(prog, names, &d.module)?,
            };
            src.expect("=")?;
            Ok(ty)
        };
        match ty() {
            Ok(ty) => {
                let reference = memory::is_ref(prog, ty) || memory::slice_elem(prog, ty).is_some();
                // Atomic objects have interior mutability even in an
                // immutable static binding.
                let mutable = write || prog.is_atomic(ty);
                pending.push((reference, d, name, path.clone(), mutable, ty, src));
                names.statics.insert(path, Err("unresolved Rust static".into()));
            }
            Err(why) => {
                names.statics.insert(path, Err(why));
            }
        }
    }
    // References may name arrays or scalars defined later in the file.
    pending.sort_by_key(|item| item.0);
    for (_, d, name, path, write, ty, src) in pending {
        // A unit struct has no bytes to compare. Keep its name reserved
        // without creating a global, since the C model gives our Type::Void
        // placeholder one byte of storage and an address.
        if !write && d.export.symbol.is_none() && unit_constructor(prog, names, &d.module, ty, src) {
            names.statics.insert(path, Ok(Storage::Unit));
            continue;
        }
        let init = match initializer(prog, names, &d.module, ty, src) {
            Ok(init) => init,
            Err(why) => {
                names.statics.insert(path, Err(why));
                continue;
            }
        };
        let symbol: Arc<str> = match d.export.symbol {
            Some("") => name.into(),
            Some(symbol) => symbol.into(),
            None => format!("{}::{path}", krate.name).into(),
        };
        let g = object(symbol, ty, write, d.loc, Some(init));
        let id = if d.export.symbol.is_some() {
            externs.object(prog, g)?
        } else {
            let id = prog.globals.len() as u32;
            prog.globals.push(g);
            prog.rust_statics.insert(id);
            id
        };
        names.statics.insert(path, Ok(Storage::Object(id, ty)));
    }
    let mut missing: Vec<_> = names
        .statics
        .iter()
        .filter_map(|(path, id)| {
            id.as_ref()
                .err()
                .map(|why| format!("{}::{path}: Rust static initializer unverified ({why})", krate.name))
        })
        .collect();
    missing.sort_unstable();
    prog.rust_unverified_statics.extend(missing);
    Ok(())
}

pub(super) fn external(
    prog: &mut Program,
    externs: &mut Externs,
    names: &mut Names,
    module: &str,
    link: Option<&str>,
    mut src: Cursor<'_>,
) -> Result<()> {
    let loc = src.loc();
    let write = src.eat("mut");
    let name = src.ident()?;
    let path = modules::join(module, name);
    if names.may_be_pattern(module, name) || names.statics.contains_key(&path) {
        return Err(format!("ambiguous Rust static '{path}'"));
    }
    src.expect(":")?;
    let ty = match src.ty(prog, names, module).and_then(|ty| src.done().map(|()| ty)) {
        Ok(ty) => ty,
        Err(why) => {
            names.statics.insert(path, Err(why));
            return Ok(());
        }
    };
    let storage = !write && types::ffi_storage(prog, names, ty);
    let global = object(link.unwrap_or(name).into(), ty, write, loc, None);
    let id = externs.rust_import(prog, global, storage)?;
    names.statics.insert(path, Ok(Storage::Object(id, ty)));
    Ok(())
}
