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
    pub defer_trait_lookup: bool,
    // Generic methods and projections use only the traits declared on
    // the parameter. The concrete type may have unrelated inherent items.
    pub bounds: HashMap<String, Vec<String>>,
    // Default bodies resolve Self through the trait even when a concrete
    // impl has a same-named inherent item. Impl bodies see the owner.
    pub context: Option<(String, bool)>,
}

impl Scope {
    pub(super) fn method(&mut self, base: String, interface: Option<String>) {
        self.candidates
            .entry((Kind::Value, base))
            .or_default()
            .insert(interface);
    }
}

impl Names {
    pub(super) fn associated_path(&self, module: &str, spelling: &str, path: String, kind: Kind) -> Result<String> {
        if self.associated.candidates.is_empty() || !path.contains("::") {
            return Ok(path);
        }
        let Some(candidates) = self.associated.candidates.get(&(kind, path.clone())) else {
            return Ok(path);
        };
        let (base, name) = path.rsplit_once("::").unwrap();
        let selected = |interface: &str| format!("<{base} as {interface}>::{name}");
        if let Some((param, _)) = spelling.split_once("::")
            && let Some(bounds) = self.associated.bounds.get(param)
        {
            let mut choices = candidates.iter().flatten().filter(|path| bounds.contains(path));
            if let Some(interface) = choices.next()
                && choices.next().is_none()
            {
                return Ok(selected(interface));
            }
            return Err(format!("unresolved Rust trait bound for '{spelling}'"));
        }
        let context = self
            .associated
            .context
            .as_ref()
            .filter(|_| self.current_impl.is_some() && spelling.starts_with("Self::"));
        if let Some((interface, default)) = context
            && (*default || kind == Kind::Type)
        {
            return Ok(selected(interface));
        }
        // A generic impl's bounds can make the inherent candidate
        // inapplicable to this instantiation. We don't solve bounds, so
        // don't guess between it and a trait with the same item.
        if base.contains('<') && candidates.contains(&None) && candidates.len() > 1 {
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
        Ok(selected(interface))
    }
}

impl Tokens<'_, '_> {
    pub(super) fn qualified_item(&mut self, names: &Names, module: &str, kind: Kind) -> Result<String> {
        self.expect("<")?;
        let spelling = format!("{}::", self.peek());
        if self.peek() == "<" {
            return Err("nested associated type projection".into());
        }
        let owner = self.scalar_type(names, module)?;
        if !names.types.paths.contains_key(&owner) {
            return Err("unsupported trait receiver".into());
        }
        let interface = if self.eat("as") {
            Some(methods::qualified(self, names, module)?)
        } else {
            None
        };
        self.expect(">")?;
        self.expect("::")?;
        let path = names.item_path(Some(owner), interface.as_deref(), module, self.ident()?);
        if interface.is_some() {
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
    bindings: impls::Bindings<'a>,
}

pub(super) fn collect<'a>(
    names: &mut Names,
    decls: &[Decl<'a>],
    seen: &mut HashSet<(usize, TypeId)>,
) -> Result<Vec<Pending<'a>>> {
    let mut traits = HashMap::new();
    for d in decls {
        let mut head = d.head;
        head.eat("unsafe");
        if head.eat("trait") {
            let name = head.ident()?;
            if head.t.is_empty() {
                let path = modules::join(&d.module, name);
                if traits.insert(path.clone(), d).is_some() {
                    return Err(format!("ambiguous Rust trait '{path}'"));
                }
            }
        }
    }
    let mut pending = Vec::new();
    for (index, d) in decls.iter().enumerate() {
        let Some((interface, owners)) = methods::implementation(d, names) else {
            continue;
        };
        let default = match &interface {
            Some(path) => {
                let Some(&declaration) = traits.get(path) else { continue };
                Some(declaration)
            }
            None => None,
        };
        for (owner, bindings) in owners {
            if !seen.insert((index, owner)) {
                continue;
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
                    if !def.supported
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
                        bindings: if from_trait { Vec::new() } else { bindings.clone() },
                    });
                }
            }
        }
    }
    Ok(pending)
}

pub(super) fn resolve(prog: &mut Program, names: &mut Names, pending: &mut Vec<Pending<'_>>) {
    pending.retain(|item| {
        let Ok(mut scoped) = impls::bind(names, &item.module, &item.bindings) else {
            return true;
        };
        scoped.current_impl = Some(item.owner);
        scoped.associated.context = item.interface.clone().map(|path| (path, item.default));
        let mut head = item.definition.head;
        let path = &item.path;
        match item.definition.kind {
            Kind::Value => {
                let Ok(value) = constant::definition(prog, &scoped, &item.module, head) else {
                    return true;
                };
                names.constants.insert(path.clone(), value);
            }
            Kind::Type => {
                if !head.eat("=") {
                    return true;
                }
                let target = head;
                let Ok(ty) = head.ty(prog, &scoped, &item.module) else {
                    return true;
                };
                if !head.t.is_empty() {
                    return true;
                }
                if let Some(name) = primitive_target(&scoped, &item.module, target) {
                    names.primitive_names.insert(path.clone(), name);
                }
                names.types.named.insert(path.clone(), ty);
            }
        }
        false
    });
}
