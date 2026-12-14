//! Dynamic dispatch through a borrowed local trait. The object carries
//! the data address and a vtable address. Compare an indirect call loaded
//! from the assumed slot, without guessing a concrete implementation.

use super::{block_expr::sequence, expr::expr, *};
use std::collections::HashSet;

const OBJECT: &str = "<Rust trait object reference>";

#[derive(Clone, Default)]
pub(super) struct Objects {
    types: HashMap<String, TypeId>,
    methods: HashMap<TypeId, HashMap<String, (u32, Arc<FuncType>)>>,
    ambiguous: HashSet<String>,
}

pub(super) fn is_object(p: &Program, ty: TypeId) -> bool {
    matches!(p.types.get(ty as usize), Some(Type::Record(id)) if p.records[*id as usize].name.as_deref() == Some(OBJECT))
}

fn word(c: &mut Cursor<'_>, names: &Names, module: &str) -> Result<TypeId> {
    match c.scalar_type(names, module)? {
        ty @ (INT | UINT) => Ok(ty),
        _ => Err("unsupported Rust trait object method signature".into()),
    }
}

fn method(c: &mut Cursor<'_>, names: &Names, module: &str, receiver: TypeId) -> Result<(String, Arc<FuncType>)> {
    c.eat("unsafe");
    c.expect("fn")?;
    let method = c.ident()?.to_owned();
    let mut args = c.group("(")?;
    args.expect("&")?;
    args.eat("mut");
    args.expect("self")?;
    let mut params = vec![receiver];
    while args.eat(",") && !args.t.is_empty() {
        args.ident()?;
        args.expect(":")?;
        params.push(word(&mut args, names, module)?);
    }
    args.done()?;
    let ret = if c.eat("->") { word(c, names, module)? } else { VOID };
    c.done()?;
    let sig = FuncType {
        ret,
        params,
        proto: true,
        variadic: false,
        nonsecure: false,
    };
    Ok((method, Arc::new(sig)))
}

pub(super) fn collect(prog: &mut Program, krate: &mut Crate<'_>) -> Result<()> {
    let mut seen = HashSet::new();
    let receiver = prog.ptr_to(UCHAR);
    let table = prog.ptr_to(UINT);
    for d in &krate.decls {
        let mut head = d.head;
        head.eat("unsafe");
        if !head.eat("trait") {
            continue;
        }
        let Some(mut body) = d.body else { continue };
        for tokens in body.t.windows(2) {
            if tokens[0].text == "fn" && !seen.insert(tokens[1].text) {
                krate.names.objects.ambiguous.insert(tokens[1].text.to_owned());
            }
        }
        let Ok(name) = head.ident() else { continue };
        // Supertraits, generic bounds, cfg-selected methods and associated
        // items can change the slot order. Require a complete declaration.
        if !head.t.is_empty() || d.export.unsupported.is_some() {
            continue;
        }
        let mut slots = HashMap::new();
        while !body.t.is_empty() {
            let Ok((mut header, _)) = body.item() else {
                slots.clear();
                break;
            };
            let Ok((name, signature)) = method(&mut header, &krate.names, &d.module, receiver) else {
                slots.clear();
                break;
            };
            let index = slots.len() as u32 + 3;
            slots.insert(name, (index, signature));
        }
        if slots.is_empty() {
            continue;
        }
        let ty = types::layout(
            prog,
            OBJECT.into(),
            vec![("data".into(), receiver), ("vtable".into(), table)],
        )?;
        let path = modules::join(&d.module, name);
        krate.names.objects.types.insert(path, ty);
        krate.names.objects.methods.insert(ty, slots);
    }
    Ok(())
}

impl Tokens<'_, '_> {
    pub(super) fn dyn_type(&mut self, names: &Names, module: &str) -> Result<TypeId> {
        let mut path = self.ident()?.to_owned();
        while self.eat("::") {
            path = modules::join(&path, self.ident()?);
        }
        let path = names.resolve(module, &path)?;
        names
            .objects
            .types
            .get(&path)
            .copied()
            .ok_or_else(|| format!("unsupported Rust trait object '{path}'"))
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn dynamic_call(
        &mut self,
        object: Expr,
        name: &str,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = object.loc;
        let Some((index, ft)) = self
            .names
            .objects
            .methods
            .get(&object.ty)
            .and_then(|m| m.get(name))
            .cloned()
        else {
            return Err(format!("unknown Rust vtable method '{name}'"));
        };
        if self.names.objects.ambiguous.contains(name) || self.names.may_import_trait(self.module) {
            return Err("ambiguous Rust trait object method resolution".into());
        }
        let (save, read) = self.save("<receiver>", object);
        let EK::Load(place) = read.kind else { unreachable!() };
        let member = |ty, off| {
            let lv = expr(loc, ty, EK::Member(place.clone(), off));
            expr(loc, ty, EK::Load(Box::new(lv)))
        };
        let mut values = vec![member(ft.params[0], 0)];
        for (i, &ty) in ft.params[1..].iter().enumerate() {
            if i > 0 {
                args.expect(",")?;
            }
            let arg = self.parse_expr(&mut args, 1, depth + 1)?;
            values.push(self.resolve(arg, ty)?);
        }
        args.eat(",");
        args.done()?;
        self.prog.strict_aliasing_off = true;
        let table = member(self.prog.ptr_to(UINT), 4);
        let index = expr(loc, UINT, EK::Const(u64::from(index)));
        let slot = self.offset(loc, table, index, 4);
        let raw = expr(loc, UINT, EK::Deref(Box::new(slot)));
        let target = expr(loc, UINT, EK::Load(Box::new(raw)));
        let ty = self.prog.intern(Type::Func(ft.clone()));
        let ptr = expr::cast(target, self.prog.ptr_to(ty));
        let call = self.ordered_call(loc, ft.ret, ptr, values);
        Ok(sequence(save, call))
    }
}
