//! Static objects have addresses and persistent storage. A mutable
//! object's initializer belongs to the data comparison, never to a
//! function's assumptions about the value at entry.

use super::*;

fn scalar<'a>(prog: &mut Program, names: &Names, module: &'a str, ty: TypeId, src: &mut Cursor<'a>) -> Result<u64> {
    if prog.is_atomic(ty) {
        return atomic::initializer(prog, names, module, ty, src);
    }
    if matches!(ty, FLOAT | DOUBLE) {
        let negative = src.eat("-");
        let value = expr::literal(src.loc(), src.next()?, &names.types)?;
        let EK::Const(bits) = value.kind else {
            return Err("expected floating literal".into());
        };
        let bits = match (ty, value.ty) {
            (FLOAT, expr::INFER_FLOAT) => u64::from((f64::from_bits(bits) as f32).to_bits()),
            (DOUBLE, expr::INFER_FLOAT) => bits,
            _ if ty == value.ty => bits,
            _ => return Err("incompatible Rust float initializer".into()),
        };
        return Ok(bits ^ (u64::from(negative) << (prog.bits(ty) - 1)));
    }
    constant::evaluate(prog, names, module, ty, src).map(|v| v.bits)
}

/// A byte string can be copied into an array or borrowed as a thin
/// array reference or a slice. A string literal always carries a byte count.
fn literal(prog: &mut Program, ty: TypeId, mut src: Cursor<'_>) -> Result<Init> {
    let copy = src.eat("*");
    let (bytes, binary) = string::literal(src.next()?)?;
    src.done()?;
    let n = u32::try_from(bytes.len()).map_err(|_| "string is too long")?;
    if copy && binary && memory::fixed(prog, ty) == Some((UCHAR, n)) {
        return Ok(Init {
            bytes,
            relocs: Vec::new(),
        });
    }
    let slice = memory::slice_elem(prog, ty) == Some(UCHAR);
    let fixed = memory::is_ref(prog, ty) && prog.pointee(ty).and_then(|t| memory::fixed(prog, t)) == Some((UCHAR, n));
    if copy || !(slice || fixed) || memory::is_str(prog, ty) == binary {
        return Err("incompatible static string type".into());
    }
    if bytes.is_empty() {
        return Err("address of an empty static string".into());
    }
    let id = prog.strings.len() as u32;
    prog.strings.push(bytes.into());
    let mut init = Init {
        bytes: vec![0; 4],
        relocs: vec![(0, SymRef::Str(id), 0)],
    };
    if slice {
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
    if string::is_literal(src.peek()) || src.peek() == "*" && src.t.get(1).is_some_and(|t| string::is_literal(t.text)) {
        return literal(prog, ty, src);
    }
    let mut init = Init::default();
    if memory::is_ref(prog, ty) || memory::slice_elem(prog, ty).is_some() {
        src.expect("&")?;
        let mut name = src.ident()?.to_owned();
        while src.eat("::") {
            name = modules::join(&name, src.ident()?);
        }
        let path = names.resolve(module, &name)?;
        let id = names.static_id(&path)?.ok_or("unknown referenced static")?;
        let target = prog.globals[id as usize].ty;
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
    } else if let Some((elem, n)) = memory::fixed(prog, ty) {
        if n > memory::MAX_ELEMENTS || !prog.is_arith(elem) {
            return Err("unsupported static array size or element type".into());
        }
        let mut values = src.group("[")?;
        let stride = prog.size_of(elem).unwrap() as usize;
        while !values.t.is_empty() {
            let value = scalar(prog, names, module, elem, &mut values)?.to_le_bytes();
            if init.bytes.is_empty() && values.eat(";") {
                if memory::length(&mut values, names, module)? != n {
                    return Err("incorrect static array length".into());
                }
                values.done()?;
                init.bytes = value[..stride].repeat(n as usize);
                break;
            }
            init.bytes.extend_from_slice(&value[..stride]);
            if !values.eat(",") {
                values.done()?;
            }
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
        names.statics.insert(path, Ok(id));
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
    let id = externs.object(prog, object(link.unwrap_or(name).into(), ty, write, loc, None))?;
    names.statics.insert(path, Ok(id));
    Ok(())
}
