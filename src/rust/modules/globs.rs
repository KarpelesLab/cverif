//! Expand module and enum globs after collecting named imports and
//! declarations. Imported names remain in the importing module, with
//! visibility restricted by both the item and the use declaration.

use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn inside(module: &str, ancestor: &str) -> bool {
    ancestor.is_empty() || module == ancestor || module.strip_prefix(ancestor).is_some_and(|s| s.starts_with("::"))
}

// Compared only when both scopes contain the same module. The less
// restrictive one comes first: Public, Local(""), Local("m"), Local("m::n").
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::rust) enum Visibility {
    Public,
    Local(String),
}

impl Visibility {
    pub(in crate::rust) fn contains(&self, module: &str) -> bool {
        match self {
            Self::Public => true,
            Self::Local(scope) => inside(module, scope),
        }
    }
}

pub(in crate::rust) fn visibility(src: &mut Cursor<'_>, module: &str) -> Result<Visibility> {
    if !src.eat("pub") {
        return Ok(Visibility::Local(module.into()));
    }
    if src.peek() != "(" {
        return Ok(Visibility::Public);
    }
    let mut group = src.group("(")?;
    group.eat("in");
    let mut path = group.ident()?.to_owned();
    while group.eat("::") {
        path = join(&path, group.ident()?);
    }
    group.done()?;
    let scope = absolute(module, &path)?;
    if !inside(module, &scope) {
        return Err("unsupported Rust visibility restriction".into());
    }
    Ok(Visibility::Local(scope))
}

#[derive(Clone, Default)]
pub(super) struct Globs {
    // module -> declared name -> visibility. Keep unsupported declarations
    // too since they still take precedence over an imported item.
    members: BTreeMap<String, BTreeMap<String, Visibility>>,
    // Delay named imports until the macro namespace has been collected.
    // A macro-only import must not displace an ordinary item or vice versa.
    pub(super) named: BTreeMap<String, Visibility>,
    pub(super) pending: Vec<(String, String, Visibility)>,
    traits: HashSet<String>,
    enums: HashSet<String>,
    pub(super) opaque: HashSet<String>,
    // Modules with an item whose own text is read in the module's scope:
    // anything but a nested module or an import through crate, self or
    // super. A glob of unknown extent could change what such text means.
    pub(super) populated: HashSet<String>,
}

impl Globs {
    pub(super) fn declare(&mut self, module: &str, name: &str, visibility: &Visibility) {
        if name == "_" {
            return;
        }
        let name = name.strip_prefix("r#").unwrap_or(name);
        self.members
            .entry(module.into())
            .or_default()
            .entry(name.into())
            .and_modify(|old| {
                if visibility < old {
                    *old = visibility.clone();
                }
            })
            .or_insert_with(|| visibility.clone());
    }

    /// Whether an item of this name is declared in the module.
    pub(super) fn declares(&self, module: &str, name: &str) -> bool {
        (self.members.get(module)).is_some_and(|names| names.contains_key(name))
    }

    // Imports precede type collection. Only collect variant names here, leaving
    // discriminants and payloads to the enum parser. A variant has its enum's
    // visibility, and a variant attribute can change which names exist.
    fn variants(&mut self, path: &str, visible: &Visibility, mut body: Cursor<'_>) -> Result<()> {
        while !body.t.is_empty() {
            self.declare(path, body.variant_item()?, visible);
        }
        Ok(())
    }

    pub(super) fn note(&mut self, module: &str, visible: &Visibility, mut head: Cursor<'_>, body: Option<Cursor<'_>>) {
        if head.peek() == "const" && head.t.get(2).is_some_and(|t| t.text == ":") {
            self.declare(module, head.t[1].text, visible);
            return;
        }
        head.eat("const");
        head.eat("async");
        head.eat("unsafe");
        if head.eat("extern") {
            if head.eat("crate") {
                if let Some(name) = head.t.last() {
                    self.declare(module, name.text, visible);
                }
                return;
            }
            if head.peek().starts_with('"') {
                let _ = head.next();
            }
            // Visibility inside a foreign block is per declaration.
            if head.t.is_empty() {
                if let Some(mut items) = body {
                    while !items.t.is_empty() {
                        let item = items
                            .attributes(module, &mut String::new())
                            .and_then(|_| visibility(&mut items, module))
                            .and_then(|vis| items.item().map(|(head, _)| (vis, head)));
                        let Ok((vis, head)) = item else {
                            self.opaque.insert(module.into());
                            break;
                        };
                        self.note(module, &vis, head, None);
                    }
                }
                return;
            }
        }
        if head.peek() == "trait"
            && let Some(name) = head.t.get(1)
        {
            self.traits
                .insert(join(module, name.text.strip_prefix("r#").unwrap_or(name.text)));
        }
        let is_enum = head.peek() == "enum";
        if head.eat("static") {
            head.eat("mut");
        } else if matches!(
            head.peek(),
            "fn" | "struct" | "mod" | "enum" | "type" | "union" | "trait"
        ) {
            let _ = head.next();
        } else {
            return;
        }
        if let Some(name) = head.t.first() {
            self.declare(module, name.text, visible);
            if is_enum {
                let path = join(module, name.text);
                if head.t.len() != 1
                    || !self.enums.insert(path.clone())
                    || !body.is_some_and(|b| self.variants(&path, visible, b).is_ok())
                {
                    self.opaque.insert(path);
                }
            }
        }
    }
}

/// A library exposes only unrestricted public items. A private module's
/// items may still be exported under other names by a public re-export.
pub(in crate::rust) struct Exports {
    modules: BTreeMap<String, BTreeSet<String>>,
    traits: HashSet<String>,
}

impl Exports {
    /// A root with an unresolved public import has no known set of names.
    pub(in crate::rust) fn root_may_have(&self, name: &str) -> bool {
        self.modules.get("").is_none_or(|names| names.contains(name))
    }
}

mod macros;
use macros::MacroBinding;
pub(super) use macros::MacroMembers;

type ExportedMembers = (BTreeMap<String, Visibility>, BTreeMap<String, MacroBinding>);

impl Names {
    fn dependency_glob(&self, path: &str) -> Result<ExportedMembers> {
        let (name, rest) = path.split_once("::").unwrap_or((path, ""));
        let mut lib = self
            .dependencies
            .get(name)
            .and_then(Option::as_deref)
            .ok_or_else(|| format!("unavailable Cargo dependency '{name}'"))?;
        let mut module = String::new();
        for segment in rest.split("::").filter(|s| !s.is_empty()) {
            if !lib
                .exports
                .modules
                .get(&module)
                .is_some_and(|exports| exports.contains(segment))
            {
                return Err(format!("unresolved or private Cargo glob import '{path}::*'"));
            }
            module = lib.names.resolve("", &join("crate", &join(&module, segment)))?;
            if let Some((owner, path)) = lib.names.dependency_item(&module)? {
                lib = owner;
                module = path;
            }
        }
        let exported = lib
            .exports
            .modules
            .get(&module)
            .ok_or_else(|| format!("unresolved Cargo glob import '{path}::*'"))?;
        let mut members = BTreeMap::new();
        for item in exported {
            let target = lib.names.resolve("", &join("crate", &join(&module, item)))?;
            let (owner, target) = lib.names.dependency_item(&target)?.unwrap_or((lib, target));
            // An imported trait can affect implicit method lookup. Only
            // admit names with a known non-trait definition, including
            // public aliases and re-exports through a private module.
            if primitive_name(item)
                || matches!(
                    item.as_str(),
                    "core" | "std" | "cfg" | "Drop" | "Option" | "Some" | "None" | "Result" | "Ok" | "Err"
                )
                || owner.exports.traits.contains(&target)
                || !(owner.functions.contains_key(&target)
                    || owner.names.modules.contains(&target)
                    || owner.names.constants.contains_key(&target)
                    || owner.names.primitive_names.contains_key(&target)
                    || owner.names.statics.contains_key(&target))
            {
                return Err(format!("unsupported Cargo glob item '{path}::{item}'"));
            }
            members.insert(item.clone(), Visibility::Public);
        }
        let mut macros = BTreeMap::new();
        for (item, body) in &lib.macros {
            let (parent, name) = item.rsplit_once("::").unwrap_or(("", item));
            if parent == module {
                macros.insert(name.to_owned(), MacroBinding::external(lib, item, body));
            }
        }
        Ok((members, macros))
    }

    fn same_glob_target(&self, left: &str, right: &str) -> Result<bool> {
        if left == right {
            return Ok(true);
        }
        // A transitive re-export can name the original item through a
        // different Cargo edge. The same source path in two versions of
        // a library still represents two distinct definitions.
        match (self.dependency_item(left)?, self.dependency_item(right)?) {
            (Some((a, p)), Some((b, q))) => Ok(std::ptr::eq(a, b) && p == q),
            _ => Ok(false),
        }
    }

    /// `use core::*` brings in whatever the root of core holds, which is not
    /// listed here. In a module with nothing else but nested modules and
    /// imports through crate, self or super, no text is read in a scope the
    /// glob could change, and a path through the module to a name the
    /// module does not declare can only be the item of core.
    fn core_reexports(&mut self, globs: &mut Globs) {
        if self.core_shadowed {
            return;
        }
        let mut found = HashMap::new();
        for (module, path, _) in &globs.pending {
            if path == "core" && !module.is_empty() && !globs.populated.contains(module) {
                let declared = globs.members.get(module).into_iter().flatten();
                found.insert(module.clone(), declared.map(|(name, _)| name.clone()).collect());
            }
        }
        for (module, path, _) in &globs.pending {
            if path != "core" {
                found.remove(module);
            }
        }
        // The names of the module are not a known set for anyone's glob.
        globs.opaque.extend(found.keys().cloned());
        self.core_globs = Arc::new(found);
    }

    pub(in crate::rust) fn finish_imports(
        &mut self,
        exported: &HashSet<String>,
        private: &HashSet<String>,
    ) -> Result<Exports> {
        let mut globs = std::mem::take(&mut self.globs);
        self.core_reexports(&mut globs);
        let mut deferred = self.classify_imports(&mut globs, exported, private)?;
        let mut imports = BTreeMap::<String, Vec<(String, Visibility)>>::new();
        for module in deferred.keys() {
            imports.entry(module.clone()).or_default();
        }
        for (module, path, visible) in std::mem::take(&mut globs.pending) {
            if self.core_globs.contains_key(&module) {
                continue;
            }
            // Even a single segment can designate a crate in a use path.
            let mut source = self.qualify(&module, &path, Some("*"))?;
            if !source.starts_with('@') {
                source = self.resolve(&module, &path)?;
            }
            if self.core_globs.contains_key(&source) {
                return Err(format!(
                    "unsupported Rust glob import '{path}::*' of a module that re-exports core"
                ));
            }
            if self.standard_item(&source) == Some("cmp::Ordering") {
                for variant in ["Less", "Equal", "Greater"] {
                    globs.declare(&source, variant, &Visibility::Public);
                }
                imports.entry(module).or_default().push((source, visible));
                continue;
            }
            if let Some(dependency) = source.strip_prefix('@') {
                if !globs.members.contains_key(&source) {
                    let (items, macros) = self.dependency_glob(dependency)?;
                    self.macro_bindings.insert(source.clone(), macros);
                    globs.members.insert(source.clone(), items);
                }
                imports.entry(module).or_default().push((source, visible));
                continue;
            }
            let mut parent = String::new();
            for name in source.split("::").filter(|s| !s.is_empty()) {
                if !globs
                    .members
                    .get(&parent)
                    .and_then(|m| m.get(name))
                    .is_some_and(|scope| scope.contains(&module))
                {
                    return Err(format!("unresolved or private Rust glob import '{path}::*'"));
                }
                parent = join(&parent, name);
            }
            if globs.opaque.contains(&source)
                || !source.is_empty() && !self.modules.contains(&source) && !globs.enums.contains(&source)
            {
                return Err(format!("unresolved Rust glob import '{path}::*'"));
            }
            imports.entry(module).or_default().push((source, visible));
        }
        // A source module must have a complete export set before its
        // importers run. Reject cycles instead of choosing by source order.
        while !imports.is_empty() {
            let ready = imports
                .iter()
                .filter(|(module, sources)| {
                    sources.iter().all(|(src, _)| !imports.contains_key(src))
                        && deferred
                            .get(*module)
                            .into_iter()
                            .flatten()
                            .all(|d| d.source == module.as_str() || !imports.contains_key(&d.source))
                })
                .map(|(module, _)| module.clone())
                .collect::<Vec<_>>();
            if ready.is_empty() {
                return Err("cyclic Rust glob imports".into());
            }
            for module in ready {
                let sources = imports.remove(&module).unwrap();
                let aliases = deferred.remove(&module).unwrap_or_default();
                for alias in aliases.iter().filter(|a| a.source != module) {
                    self.import_deferred(alias, &mut globs, &sources)?;
                }
                self.import_macros(&module, &sources)?;
                for alias in aliases.iter().filter(|a| a.source == module) {
                    self.import_deferred(alias, &mut globs, &sources)?;
                }
                let mut selected = BTreeMap::<String, (String, Visibility)>::new();
                for (source, visible) in sources {
                    for (name, scope) in globs.members.get(&source).into_iter().flatten() {
                        if !scope.contains(&module) || globs.members.get(&module).is_some_and(|m| m.contains_key(name))
                        {
                            continue;
                        }
                        if primitive_name(name) {
                            return Err(format!("glob import may shadow primitive type '{name}'"));
                        }
                        // Glob sources were resolved before importing any names.
                        // A newly imported crate name could change that choice.
                        if self.dependencies.contains_key(name) {
                            return Err(format!("glob import may shadow Cargo dependency '{name}'"));
                        }
                        let target = self.resolve("", &join("crate", &join(&source, name)))?;
                        let restriction = scope.max(&visible);
                        if let Some((prior, old_scope)) = selected.get_mut(name) {
                            if !self.same_glob_target(prior, &target)? {
                                return Err(format!("ambiguous Rust glob import '{}'", join(&module, name)));
                            }
                            if restriction < old_scope {
                                *old_scope = restriction.clone();
                            }
                        } else {
                            selected.insert(name.clone(), (target, restriction.clone()));
                        }
                    }
                }
                for (name, (target, scope)) in selected {
                    self.core_shadowed |= name == "core";
                    self.std_shadowed |= name == "std";
                    self.alloc_shadowed |= name == "alloc";
                    let path = if target.starts_with('@') {
                        target
                    } else {
                        join("crate", &target)
                    };
                    let alias = Alias {
                        glob: true,
                        module: String::new(),
                        path,
                    };
                    Arc::make_mut(&mut self.aliases).insert(join(&module, &name), alias);
                    globs.members.entry(module.clone()).or_default().insert(name, scope);
                }
            }
        }
        let aliases = Arc::make_mut(&mut self.aliases_by_module);
        for (key, alias) in self.aliases.iter() {
            // For a glob, alias.module is the base for resolving its
            // target. Only the key identifies the importing scope.
            let (module, name) = key.rsplit_once("::").unwrap_or(("", key));
            aliases.entry(module.into()).or_default().push(key.clone());
            if name == "str"
                && ((alias.path == "core::str" && self.core_shadowed)
                    || (alias.path == "std::str" && self.std_shadowed))
            {
                return Err(format!("ambiguous Rust string module '{}'", alias.path));
            }
        }
        // A glob elsewhere can have brought in another `core` since.
        if self.core_shadowed && !self.core_globs.is_empty() {
            return Err("ambiguous Rust glob import 'core::*'".into());
        }
        let mut exports = Exports {
            modules: BTreeMap::new(),
            traits: globs.traits,
        };
        for module in self.modules.iter().map(String::as_str).chain([""]) {
            if !globs.opaque.contains(module) {
                let names = globs
                    .members
                    .remove(module)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|(name, visibility)| (visibility == Visibility::Public).then_some(name))
                    .collect();
                exports.modules.insert(module.into(), names);
            }
        }
        Ok(exports)
    }
}
