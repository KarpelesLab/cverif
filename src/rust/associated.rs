//! Constants and type projections on concrete local impls. Select a
//! declaration before reading its definition. An unresolved override
//! must never fall back to the trait's default or another impl.

use super::*;
use std::collections::HashSet;

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
pub(super) enum Kind {
    Type,
    Value,
}

#[derive(Clone, Default)]
pub(super) struct Scope {
    candidates: HashMap<(Kind, String), HashSet<Option<String>>>,
    pub concrete_methods: HashSet<String>,
    pub unresolved_alias_methods: HashSet<String>,
    pub defer_trait_lookup: bool,
    // Declarations identify possible method names. Dispatch uses the
    // concrete arguments on both ends of each supertrait edge.
    pub complete_traits: HashSet<String>,
    pub supertraits: HashMap<String, Vec<String>>,
    incomplete_impls: HashSet<(TypeId, String)>,
    // Generic methods and projections use only the traits declared on
    // the parameter. The concrete type may have unrelated inherent items.
    pub bounds: HashMap<String, Vec<String>>,
    // Field byte offset on this impl's Self -> declared impl parameter.
    pub receiver_fields: HashMap<u32, String>,
    // Default bodies resolve Self through the trait even when a concrete
    // impl has a same-named inherent item. Impl bodies see the owner.
    pub context: Option<(String, bool)>,
}

impl Scope {
    /// Select the declaring trait, even when a concrete owner has a
    /// same-named inherent item. Distinct declaring traits are ambiguous.
    pub(super) fn bound_item(&self, path: &str, kind: Kind, bounds: &[String]) -> Result<String> {
        let (base, name) = path.rsplit_once("::").ok_or("expected Rust associated item")?;
        let candidates = self
            .candidates
            .get(&(kind, path.to_owned()))
            .ok_or_else(|| format!("missing Rust trait item '{path}'"))?;
        let mut choices = candidates.iter().flatten().filter(|path| bounds.contains(path));
        if let Some(interface) = choices.next()
            && choices.next().is_none()
        {
            return Ok(format!("<{base} as {interface}>::{name}"));
        }
        Err(format!("unresolved Rust trait bound for '{path}'"))
    }

    pub(super) fn method(&mut self, base: String, interface: Option<String>) {
        self.candidates
            .entry((Kind::Value, base))
            .or_default()
            .insert(interface);
    }
}

impl Names {
    /// A diamond contributes its common ancestor once. Include only
    /// concrete local implementations, never a trait merely in scope.
    pub(super) fn bound_interfaces(&self, owner: TypeId, interface: &str) -> Result<Vec<String>> {
        let mut pending = vec![interface];
        let mut seen = HashSet::new();
        let mut bounds = Vec::new();
        while let Some(path) = pending.pop() {
            if !seen.insert(path) {
                continue;
            }
            let parents = self
                .associated
                .supertraits
                .get(path)
                .ok_or_else(|| format!("incomplete Rust trait '{path}'"))?;
            if !self
                .interfaces
                .get(&owner)
                .is_some_and(|items| items.iter().any(|s| s == path))
                || self.associated.incomplete_impls.contains(&(owner, path.to_owned()))
            {
                return Err(format!("unresolved Rust implementation of '{path}'"));
            }
            pending.extend(parents.iter().map(String::as_str));
            bounds.push(path.to_owned());
        }
        Ok(bounds)
    }

    pub(super) fn associated_path(&self, module: &str, spelling: &str, path: String, kind: Kind) -> Result<String> {
        let Some((base, name)) = path.rsplit_once("::") else {
            return Ok(path);
        };
        if let Some((param, _)) = spelling.split_once("::")
            && let Some(bounds) = self.associated.bounds.get(param)
        {
            return self.associated.bound_item(&path, kind, bounds);
        }
        let context = self
            .associated
            .context
            .as_ref()
            .filter(|_| self.current_impl.is_some() && spelling.starts_with("Self::"));
        if let Some((interface, default)) = context
            && (*default || kind == Kind::Type)
            && let Some(owner) = self.current_impl
        {
            let bounds = self.bound_interfaces(owner, interface)?;
            return self.associated.bound_item(&path, kind, &bounds);
        }
        let Some(candidates) = self.associated.candidates.get(&(kind, path.clone())) else {
            return Ok(path);
        };
        if kind == Kind::Value && !candidates.contains(&None) {
            if self.associated.unresolved_alias_methods.contains(name) {
                return Err(format!("unresolved Rust alias impl for '{name}'"));
            }
            if let Some(&owner) = self.types.named.get(base)
                && self.unresolved_operator(owner, name)
            {
                return Err(format!("unresolved Rust operator method '{name}'"));
            }
        }
        // A generic impl's bounds can make the inherent candidate
        // inapplicable to this instantiation. We don't solve bounds, so
        // don't guess between it and a trait with the same item.
        if base.contains('<')
            && candidates.contains(&None)
            && candidates.len() > 1
            && !(kind == Kind::Value && self.associated.concrete_methods.contains(&path))
        {
            return Err(format!("ambiguous Rust associated item '{path}'"));
        }
        if candidates.contains(&None)
            || kind == Kind::Value && (self.types.variants.contains_key(&path) || self.constants.contains_key(&path))
        {
            return Ok(path);
        }
        if self.associated.defer_trait_lookup {
            return Err(format!("pending Rust associated item '{path}'"));
        }
        let mut choices = candidates.iter().flatten().filter(|candidate| {
            context.is_some_and(|(active, _)| active == *candidate) || self.visible_trait(module, candidate)
        });
        let Some(interface) = choices.next() else {
            return Ok(path);
        };
        if choices.next().is_some() {
            return Err(format!("ambiguous Rust associated item '{path}'"));
        }
        self.lookup.check_conversion(base, interface)?;
        Ok(format!("<{base} as {interface}>::{name}"))
    }
}

impl Tokens<'_, '_> {
    pub(super) fn qualified_item(&mut self, names: &Names, module: &str, kind: Kind) -> Result<String> {
        self.expect("<")?;
        let parameter = self.peek();
        let spelling = format!("{parameter}::");
        if self.peek() == "<" {
            return Err("nested associated type projection".into());
        }
        let owner = self.owner_type(names, module)?;
        if !names.types.paths.contains_key(&owner) {
            return Err("unsupported trait receiver".into());
        }
        let interface = if self.eat("as") {
            let path = methods::trait_name(self, names, module)?;
            let interface = methods::application(self, names, module, path, true)?;
            Some(operators::normalize(interface, owner, names))
        } else {
            self.expect(">")?;
            None
        };
        self.expect("::")?;
        let path = names.item_path(Some(owner), interface.as_deref(), module, self.ident()?);
        if let Some(interface) = interface {
            if let Some(bounds) = names.associated.bounds.get(parameter)
                && !bounds.contains(&interface)
            {
                return Err(format!("Rust trait '{interface}' is not a bound of '{parameter}'"));
            }
            Ok(path)
        } else {
            names.associated_path(module, &spelling, path, kind)
        }
    }
}

// Type IDs alone cannot distinguish usize from u32 on Thumb. Preserve
// a projection's Rust spelling when it flows through aliases to generics.
pub(super) fn primitive_target(names: &Names, module: &str, mut target: Cursor<'_>) -> Option<String> {
    if target.peek() == "<" {
        let path = target.qualified_item(names, module, Kind::Type).ok()?;
        target.done().ok()?;
        return names.primitive_names.get(&path).cloned();
    }
    let spelling = target.t.iter().map(|t| t.text).collect::<String>();
    names.primitive_name(module, &spelling).map(str::to_owned)
}

struct Definition<'a> {
    kind: Kind,
    name: &'a str,
    head: Cursor<'a>,
    supported: bool,
}

fn definitions<'a>(d: &Decl<'a>) -> Result<Vec<Definition<'a>>> {
    let mut out = Vec::new();
    let Some(mut body) = d.body else { return Ok(out) };
    if !body.t.iter().any(|t| matches!(t.text, "type" | "const")) {
        return Ok(out);
    }
    while !body.t.is_empty() {
        let attrs = body.attributes(&d.module, &mut String::new())?;
        if body.eat("pub") && body.peek() == "(" {
            body.group("(")?;
        }
        let (mut head, block) = body.item()?;
        let kind = if head.eat("type") {
            Kind::Type
        } else if head.eat("const") && head.t.get(1).is_some_and(|t| t.text == ":") {
            Kind::Value
        } else {
            continue;
        };
        let name = head.ident()?;
        if name != "_" {
            out.push(Definition {
                kind,
                name,
                head,
                supported: block.is_none() && attrs.unsupported.is_none() && attrs.symbol.is_none(),
            });
        }
    }
    Ok(out)
}

pub(super) struct Pending<'a> {
    definition: Definition<'a>,
    owner: TypeId,
    interface: Option<String>,
    module: String,
    path: String,
    default: bool,
    // A trait default uses its own parameters but also requires the
    // enclosing impl's bounds to hold at this specialization.
    required_impl: Option<(String, impls::Bindings<'a>)>,
    bindings: impls::Bindings<'a>,
}

pub(super) fn collect<'a>(
    names: &mut Names,
    decls: &[Decl<'a>],
    seen: &mut HashSet<(usize, TypeId)>,
    functions: &mut constant::Functions<'a>,
) -> Result<Vec<Pending<'a>>> {
    let traits = methods::traits(decls)?;
    let parents = methods::complete_traits(names, &traits);
    names.associated.complete_traits = parents.keys().cloned().collect();
    names.associated.supertraits.clear();
    // A projection can resolve an alias used in a trait argument on a
    // later pass. Rebuild the impl index before reusing its declarations.
    names.interfaces.clear();
    names.associated.incomplete_impls.clear();
    let mut pending = Vec::new();
    for (index, d) in decls.iter().enumerate() {
        let Some(items) = methods::implementations(d, names, &traits) else {
            continue;
        };
        let incomplete = items.first().is_some_and(|item| item.interface.is_some())
            && (d.export.unsupported.is_some() || methods::declared_members(d).is_err());
        for methods::Implementation {
            owner,
            bindings,
            interface,
            declaration: default,
            trait_bindings,
            unresolved,
        } in items
        {
            if let Some(path) = &interface {
                // Reserve all candidate names, including unreadable impls,
                // before evaluating defaults such as Self::PARENT_CONST.
                let known = names.interfaces.entry(owner).or_default();
                if unresolved || incomplete || known.contains(path) {
                    names.associated.incomplete_impls.insert((owner, path.clone()));
                }
                known.push(path.clone());
                if operators::standard(methods::base(path)).is_some() {
                    if unresolved {
                        // A projection can supply the missing RHS on a
                        // later pass. Reserve the impl without marking
                        // this owner's Output as already collected.
                        continue;
                    }
                    names.associated.supertraits.entry(path.clone()).or_default();
                }
                if !unresolved
                    && !names.associated.supertraits.contains_key(path)
                    && let Some(edges) = parents.get(methods::base(path))
                    && let Some(concrete) = edges
                        .iter()
                        .map(|p| p.specialize(&trait_bindings))
                        .collect::<Option<_>>()
                {
                    names.associated.supertraits.insert(path.clone(), concrete);
                }
            }
            if !seen.insert((index, owner)) {
                continue;
            }
            if interface.is_none() && !unresolved && d.export.unsupported.is_none() {
                functions.inherent(names, d, owner, &bindings)?;
            }
            let mut overridden = HashSet::new();
            for (i, decl) in std::iter::once(d).chain(default).enumerate() {
                let from_trait = i != 0;
                for def in definitions(decl)? {
                    let key = (def.kind, def.name);
                    if from_trait && overridden.contains(&key) {
                        continue;
                    }
                    if !from_trait {
                        overridden.insert(key);
                    }
                    let base = names.item_path(Some(owner), None, &decl.module, def.name);
                    let path = names.item_path(Some(owner), interface.as_deref(), &decl.module, def.name);
                    let candidates = names.associated.candidates.entry((def.kind, base)).or_default();
                    // Once implicit lookups are allowed, a newly discovered
                    // competing impl could change an already evaluated item.
                    if !names.associated.defer_trait_lookup && !candidates.is_empty()
                        || !candidates.insert(interface.clone())
                    {
                        return Err(format!("ambiguous Rust associated item '{path}'"));
                    }
                    if def.kind == Kind::Value {
                        names.const_names.insert(path.clone());
                    }
                    if unresolved
                        || !def.supported
                        || d.export.unsupported.is_some()
                        || default.is_some_and(|t| t.export.unsupported.is_some())
                    {
                        continue;
                    }
                    pending.push(Pending {
                        definition: def,
                        owner,
                        interface: interface.clone(),
                        module: decl.module.clone(),
                        path,
                        default: from_trait,
                        required_impl: (from_trait && bindings.iter().any(|(_, arg)| names.types.is_struct(arg.ty)))
                            .then(|| (d.module.clone(), bindings.clone())),
                        bindings: if from_trait {
                            trait_bindings.clone()
                        } else {
                            bindings.clone()
                        },
                    });
                }
            }
        }
    }
    Ok(pending)
}

enum Resolved {
    Value(constant::Item),
    Type(TypeId, Option<String>),
}

impl Pending<'_> {
    fn read(&self, prog: &mut Program, names: &Names) -> Result<Resolved> {
        let mut head = self.definition.head;
        match self.definition.kind {
            Kind::Value => constant::definition(prog, names, &self.module, head).map(Resolved::Value),
            Kind::Type => {
                head.expect("=")?;
                let target = head;
                let ty = head.ty(prog, names, &self.module)?;
                head.done()?;
                Ok(Resolved::Type(ty, primitive_target(names, &self.module, target)))
            }
        }
    }
}

pub(super) fn resolve(prog: &mut Program, names: &mut Names, pending: &mut Vec<Pending<'_>>) {
    pending.retain(|item| {
        if let Some((module, bindings)) = &item.required_impl
            && impls::bind(names, module, bindings).is_err()
        {
            return true;
        }
        let context = item.interface.clone().map(|path| (path, item.default));
        let result = impls::with_scope(names, &item.module, &item.bindings, item.owner, context, |scoped| {
            item.read(prog, scoped)
        });
        match result {
            Err(_) => return true,
            Ok(Resolved::Value(value)) => {
                names.constants.insert(item.path.clone(), value);
            }
            Ok(Resolved::Type(ty, spelling)) => {
                if let Some(name) = spelling {
                    names.primitive_names.insert(item.path.clone(), name);
                }
                names.types.named.insert(item.path.clone(), ty);
            }
        }
        false
    });
}
