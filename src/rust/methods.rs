//! Inherent and statically dispatched trait methods keep their enclosing module for name resolution and
//! use the defining type's full path as their associated-item namespace.
use super::*;

use std::collections::HashSet;

pub(super) fn qualified(c: &mut Tokens<'_, '_>, names: &Names, module: &str) -> Result<String> {
    let mut path = c.ident()?.to_owned();
    while c.eat("::") {
        path = modules::join(&path, c.ident()?);
    }
    names.resolve(module, &path)
}

fn members<'a>(
    d: &Decl<'a>,
    owner: TypeId,
    interface: Option<&str>,
    krate: &mut String,
) -> Result<Vec<(&'a str, Decl<'a>)>> {
    let mut body = d.body.ok_or("expected Rust impl or trait body")?;
    let mut result = Vec::new();
    while !body.t.is_empty() {
        let export = body.attributes(&d.module, krate)?;
        let loc = body.loc();
        if body.eat("pub") && body.peek() == "(" {
            body.group("(")?;
        }
        let (head, block) = body.item()?;
        let mut prefix = head;
        prefix.eat("const");
        prefix.eat("async");
        prefix.eat("unsafe");
        if prefix.eat("extern") && prefix.peek().starts_with('"') {
            prefix.next()?;
        }
        if prefix.eat("fn") {
            let name = prefix.ident()?;
            result.push((
                name,
                Decl {
                    bindings: vec![],
                    trait_default: d.head.t.iter().any(|t| t.text == "trait"),
                    owner: Some(owner),
                    interface: interface.map(str::to_owned),
                    module: d.module.clone(),
                    head,
                    body: block,
                    loc,
                    export,
                },
            ));
        }
    }
    Ok(result)
}

type Implementation<'a> = (Option<String>, Vec<(TypeId, impls::Bindings<'a>)>);

pub(super) fn implementation<'a>(d: &Decl<'a>, names: &Names) -> Option<Implementation<'a>> {
    let mut head = d.head;
    head.eat("unsafe");
    if !head.eat("impl") {
        return None;
    }
    let params = if head.peek() == "<" {
        Some(impls::parameters(&mut head).ok()?)
    } else {
        None
    };
    let interface = if head.t.iter().any(|t| t.text == "for") {
        let path = qualified(&mut head, names, &d.module).ok()?;
        head.expect("for").ok()?;
        Some(path)
    } else {
        None
    };
    let owners = impls::owners(head, names, &d.module, params.as_deref()).ok()?;
    Some((interface, owners))
}

pub(super) fn collect(prog: &Program, krate: &mut Crate<'_>) -> Result<()> {
    let mut methods = Vec::new();
    let mut traits = HashMap::new();
    let mut shadowed_drop = false;
    for d in &krate.decls {
        let mut head = d.head;
        let Some(body) = d.body else { continue };
        head.eat("unsafe");
        let is_trait = head.eat("trait");
        shadowed_drop |= is_trait && head.peek() == "Drop";
        if !is_trait && !(head.eat("impl") && head.t.iter().any(|t| t.text == "for")) {
            continue;
        }
        if !is_trait
            && head.t.iter().any(|t| t.text == "Drop")
            && !body.t.windows(2).any(|t| t[0].text == "fn" && t[1].text == "drop")
        {
            return Err("unresolved Rust destructor body".into());
        }
        for pair in body.t.windows(2) {
            if pair[0].text == "fn" {
                let name = pair[1].text;
                if name == "drop" && !is_trait {
                    let owner = drops::owner(prog, &krate.names, d)?;
                    let mut items = members(d, owner, Some(drops::TRAIT), &mut krate.name)?;
                    if items.len() != 1 || items[0].0 != "drop" || items[0].1.body.is_none() {
                        return Err("unsupported Rust Drop body".into());
                    }
                    let path = krate
                        .names
                        .item_path(Some(owner), Some(drops::TRAIT), &d.module, "drop");
                    if krate.names.destructors.insert(owner, path).is_some() {
                        return Err("duplicate Rust Drop implementation".into());
                    }
                    methods.push(items.pop().unwrap().1);
                }
                krate.names.trait_methods.insert(name.into());
            }
        }
        if is_trait {
            let name = head.ident()?;
            if head.t.is_empty() {
                traits.insert(modules::join(&d.module, name), d);
            }
        }
    }
    if !krate.names.destructors.is_empty() && shadowed_drop {
        return Err("ambiguous Rust Drop trait".into());
    }
    for d in &krate.decls {
        let Some((interface, owners)) = implementation(d, &krate.names) else {
            continue;
        };
        if interface.as_ref().is_some_and(|path| !traits.contains_key(path)) {
            continue;
        }
        for (owner, bindings) in owners {
            // A method with an unresolved cfg, attribute or signature
            // can still win method lookup. Never fall back to a different
            // trait just because that implementation is readable.
            let interface_decl = interface.as_ref().map(|path| traits[path]);
            if let Some(path) = &interface {
                krate.names.interfaces.entry(owner).or_default().push(path.clone());
            }
            for decl in std::iter::once(d).chain(interface_decl) {
                if let Some(body) = decl.body {
                    for pair in body.t.windows(2).filter(|p| p[0].text == "fn") {
                        let path = krate
                            .names
                            .item_path(Some(owner), interface.as_deref(), &decl.module, pair[1].text);
                        let base = krate.names.item_path(Some(owner), None, &decl.module, pair[1].text);
                        krate.names.associated.method(base, interface.clone());
                        krate.names.method_candidates.insert(path);
                    }
                }
            }
            if d.export.unsupported.is_some() || interface_decl.is_some_and(|t| t.export.unsupported.is_some()) {
                continue;
            }
            let concrete = members(d, owner, interface.as_deref(), &mut krate.name)?;
            if let Some(path) = &interface {
                // Specialize default methods in their declaring module. An
                // unreadable override still shadows the trait's default body.
                let overrides: HashSet<_> = concrete.iter().map(|(name, _)| *name).collect();
                for (name, item) in members(traits[path], owner, Some(path), &mut krate.name)? {
                    if !overrides.contains(name) && item.body.is_some() {
                        methods.push(item);
                    }
                }
            }
            for (_, mut item) in concrete {
                if !bindings.is_empty() {
                    if item.export.symbol.is_some() {
                        return Err("exported method in a generic Rust impl".into());
                    }
                    // A method on a type parameter may select a trait
                    // instead of the concrete type's inherent method.
                    // Keep the declaration to prevent a competing fallback.
                    if bindings.iter().any(|(_, arg)| arg.value.is_none())
                        && item
                            .body
                            .is_some_and(|body| body.t.windows(3).any(|t| t[0].text == "." && t[2].text == "("))
                    {
                        item.export.unsupported = Some("method lookup in a generic Rust impl".into());
                    }
                    item.bindings = bindings.clone();
                }
                methods.push(item);
            }
        }
    }
    krate.decls.extend(methods);
    Ok(())
}

impl Names {
    pub fn item_path(&self, owner: Option<TypeId>, interface: Option<&str>, module: &str, name: &str) -> String {
        let base = owner.map_or(module, |ty| &self.types.paths[&ty]);
        match interface {
            Some(path) => format!("<{base} as {path}>::{name}"),
            None => modules::join(base, name),
        }
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn trait_call(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let loc = c.loc();
        let path = c.qualified_item(self.names, self.module, associated::Kind::Value)?;
        if let Some((ty, n)) = self.names.constant(&path)? {
            return Ok(expr::expr(loc, ty, EK::Const(n)));
        }
        self.direct_call(loc, &path, None, c.group("(")?, depth)
    }

    pub(super) fn method_path(&self, owner: TypeId, name: &str, receiver: &Expr) -> Result<String> {
        let inherent = self.names.item_path(Some(owner), None, self.module, name);
        if !self.names.associated.bounds.is_empty() {
            let param = self
                .generics
                .as_ref()
                .and_then(|calls| calls.receiver(receiver))
                .filter(|param| self.names.associated.bounds.contains_key(*param))
                .ok_or("expected a direct Rust generic receiver")?;
            return self.names.associated_path(
                self.module,
                &modules::join(param, name),
                inherent,
                associated::Kind::Value,
            );
        }
        if !self.names.trait_methods.contains(name) {
            return Ok(inherent);
        }
        // Avoid picking a different method at an earlier auto-borrow
        // step. Only use a uniquely resolved concrete implementation.
        let mut candidates = self
            .names
            .interfaces
            .get(&owner)
            .into_iter()
            .flatten()
            .filter(|path| self.names.visible_trait(self.module, path))
            .map(|path| self.names.item_path(Some(owner), Some(path), self.module, name))
            .filter(|p| self.names.method_candidates.contains(p));
        if !self.names.method_candidates.contains(&inherent)
            && let Some(path) = candidates.next()
            && candidates.next().is_none()
        {
            return Ok(path);
        }
        Err(format!("potentially competing Rust trait method '{name}'"))
    }

    pub(super) fn direct_call(
        &mut self,
        loc: Loc,
        path: &str,
        receiver: Option<Expr>,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        // Trait::method(x, ...) names the trait, with Self inferred
        // from the explicit receiver. Parse x only once. Unlike dot
        // syntax, this form cannot implicitly borrow the first argument.
        if receiver.is_none()
            && !path.starts_with(['@', '<'])
            && !self.functions.contains_key(path)
            && let Some((interface, name)) = path.rsplit_once("::")
            && self.names.trait_methods.contains(name)
            && self.names.interfaces.values().flatten().any(|t| t == interface)
        {
            let x = self.parse_expr(&mut args, 1, depth + 1)?;
            if !args.eat(",") {
                args.done()?;
            }
            let owner = if memory::is_ref(self.prog, x.ty) {
                self.prog.pointee(x.ty).unwrap()
            } else {
                x.ty
            };
            if !self
                .names
                .interfaces
                .get(&owner)
                .is_some_and(|v| v.iter().any(|t| t == interface))
            {
                return Err(format!("unresolved Rust trait receiver for '{path}'"));
            }
            let method = self.names.item_path(Some(owner), Some(interface), self.module, name);
            if self.functions.get(&method).and_then(|(_, ft)| ft.params.first()) != Some(&x.ty) {
                return Err(format!("expected explicit Rust receiver for '{path}'"));
            }
            return self.direct_call(loc, &method, Some(x), args, depth);
        }
        let (id, ft) = if path.starts_with('@') {
            self.names.dependency_function(path)?
        } else {
            self.functions.get(path).cloned()
        }
        .ok_or_else(|| format!("unknown Rust name '{path}'"))?;
        let f = &self.prog.funcs[id as usize];
        if f.unsupported.is_some() || f.name.starts_with("__builtin_") {
            return Err(format!("unsupported Rust callee '{path}'"));
        }
        let mut values = Vec::new();
        if let Some(x) = receiver {
            if f.locals.first().is_none_or(|l| &*l.name != "self") {
                return Err(format!("'{path}' is not a Rust method"));
            }
            let ty = ft.params[0];
            let value = if x.ty != ty && memory::is_ref(self.prog, ty) {
                self.borrow(x)?
            } else {
                x
            };
            values.push(self.resolve(value, ty)?);
        }
        for (i, &ty) in ft.params[values.len()..].iter().enumerate() {
            if i > 0 {
                args.expect(",")?;
            }
            values.push(self.value_at(&mut args, Some(ty), depth + 1)?);
        }
        args.eat(",");
        args.done()?;
        Ok(self.call(loc, id, ft, values))
    }
}
