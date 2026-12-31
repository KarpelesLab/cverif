//! Inherent and statically dispatched trait methods keep their enclosing module for name resolution and
//! use the defining type's full path as their associated-item namespace.
use super::*;

use std::collections::HashSet;

pub(super) const AS_REF: &str = "core::convert::AsRef";
const AS_MUT: &str = "core::convert::AsMut";

pub(super) fn slice_conversion(path: &str) -> bool {
    matches!(path, AS_REF | AS_MUT)
}

fn conversion_trait(names: &Names, module: &str, first: &str, path: &str) -> Option<&'static str> {
    if names.core_shadowed {
        return None;
    }
    match names.standard_item(path) {
        Some("convert::AsRef") => Some(AS_REF),
        Some("convert::AsMut") => Some(AS_MUT),
        None if path == modules::join(module, first)
            && !names.prelude_shadows.contains(path)
            && !names.is_imported(path) =>
        {
            match first {
                "AsRef" => Some(AS_REF),
                "AsMut" => Some(AS_MUT),
                _ => None,
            }
        }
        _ => None,
    }
}

// Preserve the argument's Rust spelling. Two slices (e.g. [u32] and
// [usize]) can share a target representation and have different impls.
pub(super) fn slice_interface(c: &mut Tokens<'_, '_>, path: &str, outer: bool) -> Result<String> {
    c.expect("<")?;
    let mut slice = c.group("[")?;
    let elem = slice.ident()?;
    slice.done()?;
    if !primitive(elem).is_some_and(|ty| expr::integer(ty) || matches!(ty, FLOAT | DOUBLE)) {
        return Err("expected a numeric Rust slice element".into());
    }
    c.eat(",");
    if !(outer && c.eat(">>")) {
        c.expect(">")?;
        if outer {
            c.expect(">")?;
        }
    }
    Ok(format!("{path}<[{elem}]>"))
}

pub(super) fn trait_name(c: &mut Tokens<'_, '_>, names: &Names, module: &str) -> Result<String> {
    let first = c.peek();
    let path = qualified(c, names, module)?;
    if let Some(interface) = conversion_trait(names, module, first, &path) {
        return Ok(interface.into());
    }
    if let Some(op) = operators::import(names, &path) {
        return Ok(op.interface.into());
    }
    if operators::standard(&path).is_some() {
        return Err("expected the public Rust operator path".into());
    }
    Ok(names.derive_trait(module, first, &path).map_or(path, str::to_string))
}

/// Expanded code often names library items absolutely. Only recognize
/// complete paths where the root cannot name another crate or a local
/// binding. Canonicalize std re-exports to their core definitions.
fn absolute(path: &str, names: &Names) -> Option<&'static str> {
    let (root, item) = path.split_once("::")?;
    if !matches!(root, "core" | "std") || names.core_shadowed || names.standard_item(path) != Some(item) {
        return None;
    }
    match item {
        "default::Default" => Some(derive::DEFAULT),
        "default::Default::default" => Some(derive::DEFAULT_METHOD),
        "option::Option" => Some("core::option::Option"),
        "option::Option::Some" => Some("core::option::Option::Some"),
        "option::Option::None" => Some("core::option::Option::None"),
        "result::Result" => Some("core::result::Result"),
        "result::Result::Ok" => Some("core::result::Result::Ok"),
        "result::Result::Err" => Some("core::result::Result::Err"),
        _ => None,
    }
}

pub(super) fn qualified(c: &mut Tokens<'_, '_>, names: &Names, module: &str) -> Result<String> {
    let rooted = c.eat("::");
    let mut path = c.ident()?.to_owned();
    while c.eat("::") {
        path = modules::join(&path, c.ident()?);
    }
    if rooted {
        return absolute(&path, names)
            .map(str::to_owned)
            .ok_or_else(|| format!("unsupported absolute Rust path '::{path}'"));
    }
    names.resolve(module, &path)
}

impl Tokens<'_, '_> {
    pub(super) fn marker_type(&mut self, names: &Names, module: &str) -> Option<TypeId> {
        if names.types.markers.is_empty() {
            return None;
        }
        let mut head = *self;
        let path = qualified(&mut head, names, module).ok()?;
        let ty = *names.types.markers.get(&path)?;
        *self = head;
        Some(ty)
    }

    pub(super) fn owner_type(&mut self, names: &Names, module: &str) -> Result<TypeId> {
        match self.marker_type(names, module) {
            Some(ty) => Ok(ty),
            None => self.scalar_type(names, module),
        }
    }
}

struct Supertrait {
    path: String,
    args: Vec<String>,
}

// Keep arguments in source form until the child's parameter list and
// aliases in the declaring module have both been resolved.
fn simple_supertraits(mut head: Cursor<'_>) -> Result<Vec<Supertrait>> {
    head.expect(":")?;
    let mut traits = Vec::new();
    loop {
        let mut path = head.ident()?.to_owned();
        while head.eat("::") {
            path = modules::join(&path, head.ident()?);
        }
        let args = if head.peek() == "<" {
            impls::arguments(&mut head, false)?
        } else {
            Vec::new()
        };
        traits.push(Supertrait { path, args });
        if !head.eat("+") || head.t.is_empty() {
            head.done()?;
            return Ok(traits);
        }
    }
}

pub(super) fn members<'a>(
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

pub(super) struct Trait<'d, 'a> {
    declaration: &'d Decl<'a>,
    params: Vec<generic::Param<'a>>,
    supertraits: Option<Vec<Supertrait>>,
}

pub(super) type Traits<'d, 'a> = HashMap<String, Trait<'d, 'a>>;

pub(super) fn traits<'d, 'a>(decls: &'d [Decl<'a>]) -> Result<Traits<'d, 'a>> {
    let mut traits = HashMap::new();
    for d in decls {
        let mut head = d.head;
        head.eat("unsafe");
        if !head.eat("trait") {
            continue;
        }
        let path = modules::join(&d.module, head.ident()?);
        let params = if head.peek() == "<" {
            let Ok(params) = generic::parameters(&mut head) else {
                continue;
            };
            if params.iter().any(|p| p.constant.is_some()) {
                continue;
            }
            params
        } else {
            Vec::new()
        };
        // Even a trait with unsupported bounds can contribute a competing
        // method or associated item. Keep its names and omit its definitions.
        let item = Trait {
            declaration: d,
            supertraits: if head.t.is_empty() {
                Some(Vec::new())
            } else {
                simple_supertraits(head).ok()
            },
            params,
        };
        if traits.insert(path.clone(), item).is_some() {
            return Err(format!("ambiguous Rust trait '{path}'"));
        }
    }
    Ok(traits)
}

pub(super) fn base(path: &str) -> &str {
    path.split_once('<').map_or(path, |(prefix, _)| prefix)
}

fn trait_args(
    names: &Names,
    module: &str,
    args: &[String],
    bindings: &[(impls::Parameter<'_>, generic::Argument)],
) -> Option<Vec<generic::Argument>> {
    args.iter()
        .map(|arg| {
            if let Some((_, item)) = bindings.iter().find(|(p, _)| p.param.name == arg) {
                return item.value.is_none().then(|| item.clone());
            }
            impls::concrete(names, module, arg, false)
        })
        .collect()
}

pub(super) fn trait_path(names: &Names, module: &str, path: &str, raw: &[String]) -> Result<String> {
    let args = trait_args(names, module, raw, &[]).ok_or("unsupported Rust trait argument")?;
    Ok(impls::path(path, &args))
}

pub(super) fn application(
    c: &mut Tokens<'_, '_>,
    names: &Names,
    module: &str,
    path: String,
    outer: bool,
) -> Result<String> {
    if slice_conversion(&path) {
        slice_interface(c, &path, outer)
    } else if c.peek() == "<" {
        trait_path(names, module, &path, &impls::arguments(c, outer)?)
    } else {
        if outer {
            c.expect(">")?;
        }
        Ok(path)
    }
}

pub(super) struct Implementation<'d, 'a> {
    pub owner: TypeId,
    pub bindings: impls::Bindings<'a>,
    pub interface: Option<String>,
    pub declaration: Option<&'d Decl<'a>>,
    pub trait_bindings: impls::Bindings<'a>,
    pub unresolved: bool,
}

pub(super) fn implementations<'d, 'a>(
    d: &Decl<'a>,
    names: &Names,
    traits: &Traits<'d, 'a>,
) -> Option<Vec<Implementation<'d, 'a>>> {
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
        let first = head.peek();
        let path = qualified(&mut head, names, &d.module).ok()?;
        if let Some(interface) = conversion_trait(names, &d.module, first, &path) {
            let interface = slice_interface(&mut head, interface, false).ok()?;
            head.expect("for").ok()?;
            let owner = head.owner_type(names, &d.module).ok()?;
            if params.is_some() || !head.t.is_empty() || !names.types.is_struct(owner) {
                return None;
            }
            return Some(vec![Implementation {
                owner,
                bindings: Vec::new(),
                interface: Some(interface),
                declaration: None,
                trait_bindings: Vec::new(),
                unresolved: d.export.unsupported.is_some() || declared_members(d).is_err(),
            }]);
        }
        if names.derive_trait(&d.module, first, &path) == Some(derive::DEFAULT) {
            head.expect("for").ok()?;
            let owners = impls::owners(head, names, &d.module, params.as_deref()).ok()?;
            return Some(
                owners
                    .into_iter()
                    .map(|(owner, bindings)| Implementation {
                        owner,
                        bindings,
                        interface: Some(derive::DEFAULT.into()),
                        declaration: None,
                        trait_bindings: Vec::new(),
                        unresolved: d.export.unsupported.is_some() || declared_members(d).is_err(),
                    })
                    .collect(),
            );
        }
        if let Some(op) = operators::import(names, &path) {
            return op.implementations(d, names, head, params.as_deref());
        }
        let item = traits.get(&path)?;
        let raw = if head.peek() == "<" {
            impls::arguments(&mut head, false).ok()?
        } else {
            Vec::new()
        };
        head.expect("for").ok()?;
        if item.params.len() != raw.len() {
            return None;
        }
        Some((path, item, raw))
    } else {
        None
    };
    let owners = impls::owners(head, names, &d.module, params.as_deref()).ok()?;
    let mut result = Vec::new();
    for (owner, bindings) in owners {
        let mut item = Implementation {
            owner,
            bindings,
            interface: None,
            declaration: None,
            trait_bindings: Vec::new(),
            unresolved: false,
        };
        if let Some((path, source, raw)) = &interface {
            item.declaration = Some(source.declaration);
            item.unresolved = source.supertraits.is_none();
            let Some(args) = trait_args(names, &d.module, raw, &item.bindings) else {
                // An unresolved argument can hide a competing impl.
                // Reserve its candidates without installing any bodies.
                item.interface = Some(format!("{path}<?{}>", raw.join(",")));
                item.unresolved = true;
                result.push(item);
                continue;
            };
            item.interface = Some(if args.is_empty() {
                path.clone()
            } else {
                impls::path(path, &args)
            });
            item.trait_bindings = source
                .params
                .iter()
                .zip(args)
                .map(|(p, a)| (impls::Parameter::new(*p, Vec::new()), a))
                .collect();
        }
        result.push(item);
    }
    Some(result)
}

pub(super) fn specialize<'a>(item: &mut Decl<'a>, bindings: &impls::Bindings<'a>, names: &Names) -> Result<()> {
    if bindings.is_empty() {
        return Ok(());
    }
    if item.export.symbol.is_some() {
        return Err("exported method in a generic Rust impl".into());
    }
    // A primitive specialization must not substitute a builtin operation
    // for a trait method. Permit a local trait name on a record receiver
    // only where builtin lookup is blocked by that same declaration.
    let record = bindings.iter().any(|(_, arg)| names.types.is_struct(arg.ty));
    if bindings
        .iter()
        .any(|(_, arg)| arg.value.is_none() && !names.types.is_struct(arg.ty))
        && item.body.is_some_and(|body| {
            body.t.iter().enumerate().any(|(i, t)| {
                t.text == "."
                    && body.t.get(i + 2).is_some_and(|t| t.text == "(")
                    && !(record && names.builtin_shadows.contains(body.t[i + 1].text))
                    && !(item.trait_default && i > 0 && body.t[i - 1].text == "self")
            })
        })
    {
        item.export.unsupported = Some("method lookup in a generic Rust impl".into());
    }
    item.bindings = bindings.clone();
    if let Some(i) = item.head.t.iter().position(|t| t.text == "where") {
        let clause = Cursor::new(&item.head.t[i..], item.head.file);
        match impls::method_bounds(clause, names, bindings) {
            Ok(()) => {
                item.head.t = &item.head.t[..i];
                for (p, _) in &mut item.bindings {
                    p.method_bounds = Some(clause);
                }
            }
            Err(why) => item.export.unsupported = Some(why),
        }
    }
    Ok(())
}

// An item macro may introduce arbitrary methods, while a macro in a
// default method's body cannot change the trait's declarations. Accept
// inert attributes and keep unresolved cfgs or item macros conservative.
pub(super) fn declared_members(d: &Decl<'_>) -> Result<()> {
    let mut body = d.body.ok_or("missing trait body")?;
    while !body.t.is_empty() {
        let attr = body.attributes(&d.module, &mut String::new())?;
        let (head, _) = body.item()?;
        if attr.unsupported.is_some() || head.t.iter().any(|t| matches!(t.text, "#" | "!")) {
            return Err("unknown Rust trait members".into());
        }
    }
    Ok(())
}

enum ParentArg {
    Parameter(usize),
    Fixed(generic::Argument),
}

/// A parent can reorder, repeat or omit the child's type parameters.
/// Resolve fixed arguments once in the trait's own module, then fill the
/// remaining positions from each implementation's concrete bindings.
pub(super) struct Parent {
    path: String,
    args: Vec<ParentArg>,
}

impl Parent {
    pub(super) fn specialize(&self, bindings: &impls::Bindings<'_>) -> Option<String> {
        if self.args.is_empty() {
            return Some(self.path.clone());
        }
        let args = self
            .args
            .iter()
            .map(|arg| match arg {
                ParentArg::Parameter(i) => Some(bindings.get(*i)?.1.clone()),
                ParentArg::Fixed(a) => Some(a.clone()),
            })
            .collect::<Option<Vec<_>>>()?;
        Some(impls::path(&self.path, &args))
    }
}

// Local declarations contribute all their method names to builtin_shadows.
// Follow their supertraits too, since an unresolved ancestor could add a
// competing method. Recognize prelude names only if they remain unaliased.
pub(super) fn complete_traits(names: &Names, traits: &Traits<'_, '_>) -> HashMap<String, Vec<Parent>> {
    let mut known = HashMap::new();
    let mut waiting = Vec::new();
    'item: for (path, item) in traits {
        let Some(parents) = &item.supertraits else { continue };
        let d = item.declaration;
        if d.export.unsupported.is_some() || declared_members(d).is_err() {
            continue;
        }
        let mut local = Vec::new();
        for Supertrait { path: spelling, args } in parents {
            let Ok(parent) = names.resolve(&d.module, spelling) else {
                continue 'item;
            };
            if let Some(decl) = traits.get(&parent) {
                if args.len() != decl.params.len() {
                    continue 'item;
                }
                let mut resolved = Vec::new();
                for arg in args {
                    if let Some(i) = item.params.iter().position(|p| p.name == arg) {
                        resolved.push(ParentArg::Parameter(i));
                    } else {
                        // A projection on a parameter needs a trait solver.
                        // A module with the same spelling cannot supply it.
                        if let Some((base, _)) = arg.split_once("::")
                            && item.params.iter().any(|p| p.name == base)
                        {
                            continue 'item;
                        }
                        let Some(arg) = impls::concrete(names, &d.module, arg, false) else {
                            continue 'item;
                        };
                        resolved.push(ParentArg::Fixed(arg));
                    }
                }
                local.push(Parent {
                    path: parent,
                    args: resolved,
                });
                continue;
            }
            if !args.is_empty() {
                continue 'item;
            }
            let prelude = matches!(
                spelling.as_str(),
                "Clone"
                    | "Copy"
                    | "Default"
                    | "Eq"
                    | "PartialEq"
                    | "Ord"
                    | "PartialOrd"
                    | "Sized"
                    | "Send"
                    | "Sync"
                    | "Unpin"
            ) && parent == modules::join(&d.module, spelling);
            if !prelude && !names.standard_trait(&parent) {
                continue 'item;
            }
        }
        if local.is_empty() {
            known.insert(path.clone(), local);
        } else {
            waiting.push((path, local));
        }
    }
    // Each round resolves one more level of local supertraits. Cycles and
    // excessive nesting stay incomplete.
    for _ in 0..64 {
        let mut ready = Vec::new();
        waiting.retain_mut(|(path, parents)| {
            if parents.iter().all(|t| known.contains_key(&t.path)) {
                ready.push(((*path).clone(), std::mem::take(parents)));
                false
            } else {
                true
            }
        });
        if ready.is_empty() {
            break;
        }
        known.extend(ready);
    }
    known
}

/// Builtin lookup also runs while resolving constant expressions,
/// before impl collection can rely on completed record layouts.
pub(super) fn record_trait_names(krate: &mut Crate<'_>) {
    for d in &krate.decls {
        let mut head = d.head;
        head.eat("unsafe");
        if matches!(head.peek(), "trait" | "type")
            && d.export.left_out(krate.opts).is_none()
            && let Some(name) = head.t.get(1)
        {
            Arc::make_mut(&mut krate.names.local_traits_and_aliases).insert(modules::join(&d.module, name.text));
        }
        if !head.eat("trait") {
            continue;
        }
        let Some(body) = d.body else { continue };
        for name in method_names(body) {
            krate
                .names
                .builtin_shadows
                .insert(name.strip_prefix("r#").unwrap_or(name).into());
        }
    }
}

/// Whether `Drop` is written in the place of the trait of an impl, whose
/// head is given after `impl`: between the generics and the `for` that
/// no `<` follows. Among the bounds of the generics, or in the type the
/// impl is for, the name does not make the impl one of `Drop`.
fn names_drop(head: Cursor<'_>) -> bool {
    let (mut angles, mut groups) = (0usize, 0usize);
    let mut generics = head.peek() == "<";
    for (i, token) in head.t.iter().enumerate() {
        match token.text {
            "(" | "[" | "{" => groups += 1,
            ")" | "]" | "}" => groups = groups.saturating_sub(1),
            _ if groups > 0 => {}
            "<" => angles += 1,
            "<<" => angles += 2,
            ">" => angles = angles.saturating_sub(1),
            ">>" => angles = angles.saturating_sub(2),
            "for" if head.t.get(i + 1).is_none_or(|t| t.text != "<") => return false,
            "Drop" if !generics => return true,
            _ => {}
        }
        generics &= angles > 0 || groups > 0;
    }
    false
}

/// Methods of a trait or impl, excluding functions inside a method. A
/// method may declare a local guard with its own Drop impl (#264). The
/// crate-wide check in impl_in_block still rejects impls for outer types.
fn method_names(body: Cursor<'_>) -> impl Iterator<Item = &str> + Clone {
    let mut depth = 0usize;
    body.t.windows(2).filter_map(move |pair| {
        match pair[0].text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            "fn" if depth == 0 => return Some(pair[1].text),
            _ => {}
        }
        None
    })
}

/// Count all trait declarations and record the modules where supertraits,
/// attributes or unexpanded macros can introduce additional methods.
pub(super) fn collect(prog: &Program, krate: &mut Crate<'_>, impl_count: usize) -> Result<(usize, HashSet<String>)> {
    let mut declared = 0;
    let mut incomplete = HashSet::new();
    let mut methods = Vec::new();
    let traits = traits(&krate.decls)?;
    // A legacy symbol for a default method names the trait alone. If
    // even one trait impl is unreadable it could supply another owner.
    let mut complete_impls = true;
    let mut impls_seen = 0;
    let mut owners = HashMap::<String, usize>::new();
    let mut shadowed_drop = false;
    for d in &krate.decls {
        let mut head = d.head;
        let Some(body) = d.body else { continue };
        head.eat("unsafe");
        let is_trait = head.eat("trait");
        if is_trait {
            declared += 1;
            let path = modules::join(&d.module, head.peek());
            if !krate.names.associated.complete_traits.contains(&path) {
                incomplete.insert(d.module.clone());
            }
        }
        shadowed_drop |= is_trait && head.peek() == "Drop";
        if !is_trait && !(head.eat("impl") && head.t.iter().any(|t| t.text == "for")) {
            continue;
        }
        let names = method_names(body);
        if !is_trait && names_drop(head) && !names.clone().any(|name| name == "drop") {
            return Err("unresolved Rust destructor body".into());
        }
        for name in names {
            // `r#drop` is the same name. The trait may be written
            // with any path, so the method is what tells its impl.
            if name == "r#drop" && !is_trait {
                return Err("unresolved Rust destructor body".into());
            }
            if name == "drop" && !is_trait {
                for (owner, bindings) in drops::owners(krate, d)? {
                    let mut items = members(d, owner, Some(drops::TRAIT), &mut krate.name)?;
                    if items.len() != 1 || items[0].0 != "drop" || items[0].1.body.is_none() {
                        return Err("unsupported Rust Drop body".into());
                    }
                    let path = krate
                        .names
                        .item_path(Some(owner), Some(drops::TRAIT), &d.module, "drop");
                    if krate.names.destructors.insert(owner, Some(path)).is_some() {
                        return Err("duplicate Rust Drop implementation".into());
                    }
                    let mut item = items.pop().unwrap().1;
                    specialize(&mut item, &bindings, &krate.names)?;
                    methods.push(item);
                }
            }
            krate.names.trait_methods.insert(name.into());
        }
    }
    drops::nested_owners(prog, &mut krate.names)?;
    if !krate.names.destructors.is_empty() && shadowed_drop {
        return Err("ambiguous Rust Drop trait".into());
    }
    for d in &krate.decls {
        let mut header = d.head;
        header.eat("unsafe");
        let implementation = header.eat("impl");
        impls_seen += usize::from(implementation);
        let trait_impl = implementation && header.t.iter().any(|t| t.text == "for");
        let Some(items) = implementations(d, &krate.names, &traits) else {
            complete_impls &= !trait_impl;
            // Even an unsupported alias application in an inherent impl
            // can hide a trait method on the original record. We cannot
            // narrow the owner, so reserve those names for implicit calls.
            let names = &mut krate.names;
            if let Some(op) = operators::unresolved(d, names) {
                names.unresolved_operators.insert(op);
            }
            if d.head.peek() == "impl"
                // A higher-ranked bound such as `where for<'a> ...`
                // can appear in an inherent impl too.
                && !d.head.t.windows(2).any(|p| p[0].text == "for" && p[1].text != "<")
                && let Some(body) = d.body
            {
                let alias = !names.types.aliases.is_empty()
                    && d.head.t.iter().enumerate().any(|(i, t)| {
                        let mut probe = Cursor::new(&d.head.t[i..], d.head.file);
                        t.text != "::"
                            && (i == 0 || d.head.t[i - 1].text != "::")
                            && qualified(&mut probe, names, &d.module)
                                .is_ok_and(|path| names.types.aliases.contains_key(&path))
                    });
                for pair in body.t.windows(2).filter(|p| p[0].text == "fn") {
                    let name = pair[1].text.strip_prefix("r#").unwrap_or(pair[1].text);
                    names.objects.unresolved_inherent(name);
                    // A comparison method on an unresolved owner could
                    // override implicit dispatch to a derived enum method.
                    if alias || matches!(name, "cmp" | "partial_cmp") {
                        names.associated.unresolved_alias_methods.insert(name.into());
                    }
                }
            }
            continue;
        };
        if trait_impl {
            if let [item] = items.as_slice()
                && !item.unresolved
                && header.peek() != "<"
                && d.export.left_out(krate.opts).is_none()
                && let Some(path) = &item.interface
            {
                *owners.entry(base(path).to_owned()).or_default() += 1;
            } else {
                complete_impls = false;
            }
        }
        for Implementation {
            owner,
            bindings,
            interface,
            declaration: interface_decl,
            trait_bindings,
            unresolved,
        } in items
        {
            // A method with an unresolved cfg, attribute or signature
            // can still win method lookup. Never fall back to a different
            // trait just because that implementation is readable.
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
            if unresolved
                && let Some(path) = &interface
                && let Some(op) = operators::standard(base(path))
            {
                krate.names.unresolved_operators.insert((Some(owner), op.method));
            }
            if unresolved
                || d.export.unsupported.is_some()
                || interface_decl.is_some_and(|t| t.export.unsupported.is_some())
                // A trait default has different bindings from its impl.
                // Never expose it through an unsatisfied specialization.
                || interface_decl.is_some()
                    && bindings.iter().any(|(_, arg)| krate.names.types.is_struct(arg.ty))
                    && impls::bind(&krate.names, &d.module, &bindings).is_err()
            {
                continue;
            }
            let mut concrete = members(d, owner, interface.as_deref(), &mut krate.name)?;
            if let (Some(path), Some(decl)) = (&interface, interface_decl) {
                // Specialize default methods in their declaring module. An
                // unreadable override still shadows the trait's default body.
                let overrides: HashMap<_, _> = concrete.iter().enumerate().map(|(i, (name, _))| (*name, i)).collect();
                for (name, mut item) in members(decl, owner, Some(path), &mut krate.name)? {
                    if let Some(&i) = overrides.get(name) {
                        // The compiler propagates the trait method's hidden
                        // caller location to its implementations.
                        concrete[i].1.export.track_caller |= item.export.track_caller;
                    } else if item.body.is_some() {
                        specialize(&mut item, &trait_bindings, &krate.names)?;
                        methods.push(item);
                    }
                }
            }
            for (name, mut item) in concrete {
                // An unconditional impl on a concrete specialization can
                // be named through a generic alias. Its inherent methods
                // take precedence over trait candidates on that owner.
                if interface.is_none()
                    && bindings.is_empty()
                    && !d.head.t.iter().any(|t| t.text == "where")
                    && item.export.unsupported.is_none()
                    && krate.names.types.paths[&owner].contains('<')
                {
                    let path = krate.names.item_path(Some(owner), None, &item.module, name);
                    krate.names.associated.concrete_methods.insert(path);
                }
                // An explicit &self competes at the same auto-borrow
                // step as another &self. Primitive generic constraints
                // and method-specific bounds may not be resolved.
                if bindings.iter().all(|(_, arg)| krate.names.types.is_struct(arg.ty))
                    && item.export.unsupported.is_none()
                    && (bindings.is_empty() || !d.head.t.iter().any(|t| t.text == "where"))
                    && !item.head.t.iter().any(|t| t.text == "where")
                    && item
                        .head
                        .t
                        .windows(5)
                        .any(|head| head.iter().map(|t| t.text).eq(["fn", name, "(", "&", "self"]))
                {
                    let path = krate
                        .names
                        .item_path(Some(owner), interface.as_deref(), &item.module, name);
                    krate.names.shared_methods.insert(path);
                }
                specialize(&mut item, &bindings, &krate.names)?;
                methods.push(item);
            }
        }
    }
    // A block-local type can implement an outer trait without ever
    // reaching this pass. Count even `impl Trait` as a possible omission.
    if complete_impls && impls_seen == impl_count && declared == krate.names.trait_count {
        krate.names.legacy_single_impl = owners.into_iter().filter_map(|(k, n)| (n == 1).then_some(k)).collect();
    }
    krate.decls.extend(methods);
    Ok((declared, incomplete))
}

impl Names {
    pub(super) fn known_trait(&self, path: &str) -> bool {
        self.objects.contains_trait(path) || self.interfaces.values().flatten().any(|t| t == path || base(t) == path)
    }

    pub fn item_path(&self, owner: Option<TypeId>, interface: Option<&str>, module: &str, name: &str) -> String {
        let base = owner.map_or(module, |ty| &self.types.paths[&ty]);
        match interface {
            Some(path) => format!("<{base} as {path}>::{name}"),
            None => modules::join(base, name),
        }
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn trait_call(&mut self, c: &mut Cursor<'a>, depth: usize, want: Option<TypeId>) -> Result<Expr> {
        let loc = c.loc();
        let path = c.qualified_item(&self.names, self.module, associated::Kind::Value)?;
        if self.generics.is_none()
            && let Some(def) = self.names.const_template(&path)?
        {
            if c.peek() != "(" {
                c.expect("::")?;
            }
            return self.generic_const_call(loc, &path, &def, c, depth, want);
        }
        if let Some(value) = self.named_constant(loc, &path)? {
            return Ok(value);
        }
        self.direct_call(loc, &path, None, c.group("(")?, depth)
    }

    pub(super) fn method_path(&self, owner: TypeId, name: &str, receiver: &Expr) -> Result<String> {
        let inherent = self.names.item_path(Some(owner), None, self.module, name);
        let on_self = self.names.current_impl == Some(owner)
            && matches!(&receiver.kind, EK::Load(lv) if matches!(lv.kind, EK::Local(0)))
            && self.locals.first().is_some_and(|l| macros::spelling(&l.name) == "self");
        if on_self && matches!(self.names.associated.context, Some((_, true))) {
            return self.names.associated_path(
                self.module,
                &modules::join("Self", name),
                inherent,
                associated::Kind::Value,
            );
        }
        if !on_self && !self.names.associated.bounds.is_empty() {
            let param = self
                .generic_receiver(receiver)
                .ok_or("unresolved Rust generic receiver")?;
            return self.names.associated_path(
                self.module,
                &modules::join(param, name),
                inherent,
                associated::Kind::Value,
            );
        }
        if self.names.derived_method(owner, name) {
            // At the same &self auto-borrow step an inherent method
            // wins. Never use this rule for a by-value or &mut receiver.
            if self.names.shared_methods.contains(&inherent) {
                return Ok(inherent);
            }
        } else if !self.names.trait_methods.contains(name) {
            return Ok(inherent);
        }
        if self.names.associated.unresolved_alias_methods.contains(name) {
            return Err(format!("unresolved Rust alias impl for '{name}'"));
        }
        if self.names.unresolved_operator(owner, name) {
            return Err(format!("unresolved Rust operator method '{name}'"));
        }
        // A concrete, by-value inherent method sees the receiver before
        // auto-borrowing, and wins at that step even over a visible Add.
        if receiver.ty == owner
            && self.names.associated.bounds.is_empty()
            && !self.names.types.paths[&owner].contains('<')
            && self.names.interfaces.get(&owner).is_some_and(|items| {
                items
                    .iter()
                    .any(|item| operators::standard(base(item)).is_some_and(|op| op.method == name))
            })
            && let Some((id, ft)) = self.functions.get(&inherent)
            && ft.params.first() == Some(&owner)
            && self.prog.funcs[*id as usize]
                .locals
                .first()
                .is_some_and(|l| macros::spelling(&l.name) == "self")
        {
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
            .map(|path| {
                (
                    base(path),
                    self.names.item_path(Some(owner), Some(path), self.module, name),
                )
            })
            .filter(|(_, p)| self.names.method_candidates.contains(p));
        // Calls through a generic parameter were handled above. A
        // concrete inherent method wins when all competing receivers
        // use exactly the same shared borrow. Keep generic Self
        // conservative: a more specialized impl might not apply there.
        // When only imports make the scope uncertain, check each for
        // this name. An unrelated import cannot make a trait from a
        // different module visible. Earlier auto-borrow steps are still
        // checked by earlier_method at the call.
        if (!self.array_traits || self.imports_alone && self.imports_lack(name))
            && self.names.shared_methods.contains(&inherent)
            && (!on_self || self.names.associated.bounds.is_empty() || candidates.clone().next().is_none())
            && candidates
                .clone()
                .all(|(_, path)| self.names.shared_methods.contains(&path))
        {
            return Ok(inherent);
        }
        if !self.names.method_candidates.contains(&inherent)
            && let Some((interface, path)) = candidates.next()
            && candidates.next().is_none()
        {
            self.names
                .lookup
                .check_conversion(&self.names.types.paths[&owner], interface)?;
            return Ok(path);
        }
        Err(format!("potentially competing Rust trait method '{name}'"))
    }

    /// Whether a trait of the library is in scope here without an import
    /// that names it: by the prelude of the crate's edition, which has
    /// the trait from Rust `since` on. `Err` where the edition is needed
    /// and not known. An import of the trait, under any name, puts it in
    /// scope in every edition, and so may one that is not followed.
    pub(super) fn prelude_has(&self, since: u16, item: &str) -> std::result::Result<bool, &'static str> {
        let imported = |path: &str| self.names.standard_item(path) == Some(item);
        if self.names.imports_standard(self.module, item) || self.names.block.imports.values().any(|p| imported(p)) {
            return Ok(true);
        }
        match self.names.edition.krate {
            Some(year) => Ok(year >= since),
            None => Err(cfg::Edition::untold_crate()),
        }
    }

    /// The rule of `lookup` for a receiver whose type is a parameter, or
    /// `Self` in the body a trait gives a method: what such a type
    /// implements is what its bounds say, which are not followed here, so
    /// the name and the number of arguments decide alone. `path` is a
    /// method that borrows its receiver, with `params` parameters, and a
    /// trait of the prelude that has a method of that name may be found
    /// at an earlier step.
    ///
    /// `borrowed`: the receiver is not a reference, and is borrowed for
    /// the call.
    pub(super) fn earlier_by_name(&self, path: &str, borrowed: bool, params: usize) -> Result<()> {
        let name = path.rsplit("::").next().unwrap();
        let name = name.strip_prefix("r#").unwrap_or(name);
        // Taken as it is, by a trait every type implements, or one it may.
        let (interface, since, item) = match (name, params) {
            ("into", 1) => ("Into", 0, ""),
            ("try_into", 1) => ("TryInto", 2021, "convert::TryInto"),
            ("into_future", 1) => ("IntoFuture", 2024, "future::IntoFuture"),
            ("into_iter", 1) => ("IntoIterator", 0, ""),
            ("max" | "min", 2) | ("clamp", 3) => ("Ord", 0, ""),
            // Borrowed, which comes before mutably borrowed.
            ("eq" | "ne", 2) if borrowed && !self.names.shared_methods.contains(path) => ("PartialEq", 0, ""),
            ("partial_cmp" | "lt" | "le" | "gt" | "ge", 2) if borrowed && !self.names.shared_methods.contains(path) => {
                ("PartialOrd", 0, "")
            }
            ("cmp", 2) if borrowed && !self.names.shared_methods.contains(path) => ("Ord", 0, ""),
            ("clone", 1) if borrowed && !self.names.shared_methods.contains(path) => ("Clone", 0, ""),
            ("as_ref", 1) if borrowed && !self.names.shared_methods.contains(path) => ("AsRef", 0, ""),
            _ => return Ok(()),
        };
        if since == 0 {
            return Err(format!(
                "the method '{name}' of the crate borrows its receiver, and `{interface}::{name}` of the prelude \
                 is found before it where the receiver's type implements `{interface}`"
            ));
        }
        match self.prelude_has(since, item) {
            Ok(false) => Ok(()),
            Ok(true) => Err(format!(
                "the method '{name}' of the crate borrows its receiver, and `{interface}::{name}` is found before \
                 it: `{interface}` is in scope by an import, or by the prelude from Rust {since} on"
            )),
            Err(untold) => Err(format!(
                "the method '{name}' of the crate borrows its receiver, and `{interface}::{name}` is found before \
                 it from Rust {since} on, where `{interface}` is in the prelude, {untold}"
            )),
        }
    }

    /// An owned record can borrow itself via the defining crate's
    /// AsRef<[u8]>. Exclude a competing trait in the caller, in particular
    /// one that takes the receiver by value before the shared borrow.
    pub(super) fn imported_as_ref(
        &mut self,
        x: Expr,
        source: Cursor<'_>,
        args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        if self.names.core_shadowed
            || !self.names.generic_bindings.is_empty()
            || !self.names.associated.bounds.is_empty()
            || self.generics.is_none()
            || !memory::place_operand(source)?
        {
            return Err("unsupported AsRef receiver from a Cargo dependency".into());
        }
        self.check_memory_method("as_ref")?;
        let path = self.names.dependency_byte_view(x.ty)?;
        self.core_paths = true;
        self.direct_call(x.loc, &path, Some(x), args, depth)
    }

    pub(super) fn direct_function(&self, path: &str) -> Result<(u32, Arc<FuncType>)> {
        let (id, ft) = if path.starts_with('@') {
            self.names.dependency_function(path)?
        } else {
            self.functions.get(path).cloned()
        }
        .ok_or_else(|| format!("unknown Rust name '{path}'"))?;
        let f = &self.prog.funcs[id as usize];
        if let Some(why) = &f.unsupported {
            // The callee can be inlined and have no report row of its own.
            // Bound the detail copied up a chain of unsupported wrappers.
            let why = why.strip_prefix("Rust: ").unwrap_or(why);
            let end = why.floor_char_boundary(512);
            let suffix = if end == why.len() { "" } else { "..." };
            return Err(format!("unsupported Rust callee '{path}': {}{suffix}", &why[..end]));
        }
        if f.name.starts_with("__builtin_") {
            return Err(format!("unsupported Rust callee '{path}'"));
        }
        Ok((id, ft))
    }

    pub(super) fn direct_call(
        &mut self,
        loc: Loc,
        path: &str,
        receiver: Option<Expr>,
        args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        self.receiver_call(loc, path, receiver, false, args, depth)
    }

    /// `direct_call`, with `named`: the receiver stands before the name of
    /// the method (`x.name(..)`), which rustc then looks up by that name.
    pub(super) fn receiver_call(
        &mut self,
        loc: Loc,
        path: &str,
        receiver: Option<Expr>,
        named: bool,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        if self.generics.is_none()
            && receiver.is_none()
            && let Some((_, function)) = self.names.const_function(path)?
        {
            return self.const_call(loc, path, function.ty.clone(), args, depth);
        }
        if receiver.is_none() && !self.names.core_shadowed {
            if path == derive::DEFAULT_METHOD {
                args.done()?;
                // No receiver supplies the type. Wait until the enclosing
                // return, annotation, argument or record field is known.
                return Ok(expr::expr(loc, expr::INFER_DEFAULT, EK::Const(0)));
            }
            if let Some(&owner) = self.names.derived_defaults.get(path) {
                args.done()?;
                return self.default_value(loc, owner);
            }
        }
        // Trait::method(x, ...) names the trait, with Self inferred
        // from the explicit receiver. Parse x only once. Unlike dot
        // syntax, this form cannot implicitly borrow the first argument.
        if receiver.is_none()
            && !path.starts_with(['@', '<'])
            && !self.functions.contains_key(path)
            && let Some((interface, name)) = path.rsplit_once("::")
            && operators::standard(interface).is_none()
            && (self.names.trait_methods.contains(name) || derive::standard(interface))
            && self.names.known_trait(interface)
        {
            let x = self.parse_expr(&mut args, 1, depth + 1)?;
            if !args.eat(",") {
                args.done()?;
            }
            if dynamic::is_object(self.prog, x.ty) {
                return self.dynamic_call(x, Some(interface), name, args, depth);
            }
            let owner = if memory::is_ref(self.prog, x.ty) {
                self.prog.pointee(x.ty).unwrap()
            } else {
                x.ty
            };
            let bounds = self
                .generic_receiver(&x)
                .and_then(|p| self.names.associated.bounds.get(p));
            let mut candidates = self
                .names
                .interfaces
                .get(&owner)
                .into_iter()
                .flatten()
                .filter(|t| *t == interface || base(t) == interface)
                .filter(|t| bounds.is_none_or(|allowed| allowed.contains(t)));
            let Some(selected) = candidates.next() else {
                return Err(format!("unresolved Rust trait receiver for '{path}'"));
            };
            if candidates.next().is_some() {
                return Err(format!("ambiguous Rust trait receiver for '{path}'"));
            }
            self.names
                .lookup
                .check_conversion(&self.names.types.paths[&owner], selected)?;
            let method = self.names.item_path(Some(owner), Some(selected), self.module, name);
            if self.functions.get(&method).and_then(|(_, ft)| ft.params.first()) != Some(&x.ty) {
                return Err(format!("expected explicit Rust receiver for '{path}'"));
            }
            return self.direct_call(loc, &method, Some(x), args, depth);
        }
        let (id, ft) = self.direct_function(path)?;
        let f = &self.prog.funcs[id as usize];
        let mut values = Vec::new();
        if let Some(x) = receiver {
            if f.locals.first().is_none_or(|l| macros::spelling(&l.name) != "self") {
                return Err(format!("'{path}' is not a Rust method"));
            }
            let ty = ft.params[0];
            if named {
                let generic = !self.names.associated.bounds.is_empty()
                    || matches!(self.names.associated.context, Some((_, true)));
                if generic && memory::is_ref(self.prog, ty) {
                    self.earlier_by_name(path, x.ty != ty, ft.params.len())?;
                }
                self.earlier_method(path, &x, ty, ft.params.len())?;
            }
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
            let expected = self.parameter_type(id, path, values.len(), ty);
            values.push(self.typed_value(&mut args, Some(expected), depth + 1)?);
        }
        args.eat(",");
        args.done()?;
        Ok(self.call(loc, id, ft, values))
    }
}
