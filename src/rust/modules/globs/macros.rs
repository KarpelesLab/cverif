//! Rust resolves a macro independently from a function or type of the
//! same name. The two namespaces share the module graph and visibility,
//! but a named import need not introduce anything in the other namespace.

use super::*;
use crate::rust::macros::{Export, Prelude};

pub(in crate::rust::modules) type MacroMembers = BTreeMap<String, BTreeMap<String, MacroBinding>>;

#[derive(Clone)]
pub(in crate::rust::modules) struct MacroBinding {
    target: String,
    visible: Visibility,
    glob: bool,
    body: Option<Export>,
}

impl MacroBinding {
    pub(super) fn external(lib: &Library, item: &str, body: &Export) -> Self {
        Self {
            target: format!("@${}::{item}", lib.macro_root),
            visible: Visibility::Public,
            glob: false,
            body: Some(body.clone()),
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.target == other.target
            || matches!((&self.body, &other.body), (Some(a), Some(b)) if Arc::ptr_eq(&a.tokens, &b.tokens))
    }
}

// A named import may itself name the result of a glob. Resolve the
// source module first, then give this import the usual named precedence.
pub(super) struct Deferred {
    pub(super) source: String,
    key: String,
    item: String,
    visible: Visibility,
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once("::").unwrap_or(("", path))
}

impl Globs {
    fn declare_named(&mut self, names: &Names) -> Result<()> {
        for (key, visible) in std::mem::take(&mut self.named) {
            self.declare_alias(names, &key, &visible)?;
        }
        Ok(())
    }

    fn declare_alias(&mut self, names: &Names, key: &str, visible: &Visibility) -> Result<()> {
        let (module, name) = split(key);
        if names.modules.contains(key) {
            // Accept a direct import of a known value beside a module.
            // An unknown target, another import, or a constructor may
            // also bind a type and would displace the module.
            let alias = &names.aliases[key];
            let target = names.qualify(&alias.module, &alias.path, Some(key))?;
            if alias.type_only
                || names.aliases.contains_key(&target)
                || self.kinds.get(&target) != Some(&(VALUE, VALUE))
            {
                return Err(format!("ambiguous Rust import '{key}'"));
            }
            self.kind(module, name, visible, VALUE, VALUE);
        } else {
            self.declare(module, name, visible);
        }
        Ok(())
    }
}

impl Library {
    pub(in crate::rust) fn has_macro_exports(&self) -> bool {
        !self.macros.is_empty() || self.exports.forwards_macros
    }

    /// An exported macro can invoke another dependency through a
    /// public module or crate re-export, as in `$crate::helpers::m!`.
    /// Keep the library for further $crate paths. The export carries its edition.
    pub(in crate::rust) fn exported_macro(&self, item: &str) -> Option<(&Library, &str, &Export)> {
        if let Some((name, body)) = self.macros.get_key_value(item) {
            return Some((self, name, body));
        }
        let (module, name) = item.rsplit_once("::")?;
        let (lib, prefix) = self.exported_module(module)?;
        let (key, body) = lib.macros.get_key_value(&join(&prefix, name))?;
        Some((lib, key, body))
    }
}

impl Names {
    pub(in crate::rust::modules) fn macro_binding(&self, key: &str) -> Option<&MacroBinding> {
        let (module, name) = split(key);
        self.macro_bindings.get(module)?.get(name)
    }

    pub(in crate::rust::modules) fn binds_macro(&self, name: &str) -> bool {
        self.macro_bindings.values().any(|module| module.contains_key(name))
    }

    /// An explicit macro import wins over #[macro_use]. A glob may
    /// repeat the very same export, but competing origins are ambiguous.
    /// Also reject a named import whose definition was never resolved.
    pub(in crate::rust) fn prelude_compatible(
        &self,
        module: &str,
        name: &str,
        origin: &Prelude,
        resolved: bool,
    ) -> bool {
        let key = join(module, name);
        if let Some(binding) = self.macro_binding(&key) {
            return resolved && !binding.glob
                || matches!((origin, &binding.body), (Prelude::Library(a), Some(b)) if Arc::ptr_eq(a, &b.tokens));
        }
        // An explicit `use alloc::vec` brings both a module and the
        // very same macro as `#[macro_use] extern crate alloc`. Resolve
        // the path first, including any crate or module shadowing alloc.
        self.aliases.get(&key).is_none_or(|alias| {
            alias.glob
                || matches!(origin, Prelude::StandardAlloc)
                    && self
                        .resolve(module, name)
                        .is_ok_and(|path| self.alloc_path(&path) == Some(name))
        })
    }

    pub(in crate::rust) fn resolve_macro(&self, module: &str, path: &str) -> Result<String> {
        let key = self.resolve_until(module, path, &|name| self.macro_binding(name).is_some())?;
        if let Some(binding) = self.macro_binding(&key) {
            if !binding.visible.contains(module) {
                return Err(format!("private Rust macro '{path}'"));
            }
            return Ok(binding.target.clone());
        }
        Ok(key)
    }

    pub(in crate::rust) fn imported_macro(&self, module: &str, path: &str) -> Result<bool> {
        let key = self.resolve_until(module, path, &|name| self.macro_binding(name).is_some())?;
        Ok(self.macro_binding(&key).is_some())
    }

    /// Textual definitions have already expanded. Resolve a named
    /// import all the way to alloc::vec or alloc::format, stopping at a
    /// macro binding or a grouped self import (only the module).
    pub(in crate::rust) fn alloc_macro(
        &self,
        module: &str,
        spelling: &str,
        rooted: bool,
    ) -> Result<Option<AllocMacro>> {
        if rooted {
            return Ok(if self.alloc_shadowed {
                None
            } else {
                spelling.strip_prefix("alloc::").and_then(AllocMacro::named)
            });
        }
        if let Some(kind) = AllocMacro::named(spelling)
            && !self.is_imported(&join(module, spelling))
        {
            return Ok((!self.imported_macro(module, spelling)?).then_some(kind));
        }
        let path = self.resolve_until(module, spelling, &|key| {
            self.macro_binding(key).is_some() || self.aliases.get(key).is_some_and(|alias| alias.type_only)
        })?;
        Ok(self.alloc_path(&path).and_then(AllocMacro::named))
    }

    fn external_macro(&self, path: &str) -> Option<MacroBinding> {
        let (name, item) = path.strip_prefix('@')?.split_once("::")?;
        let lib = self.dependencies.get(name)?.as_deref()?;
        let (lib, item, body) = lib.exported_macro(item)?;
        Some(MacroBinding::external(lib, item, body))
    }

    /// The library that a path into a dependency ends in, and the module
    /// of it that the path names, through the re-exports on the way.
    pub(in crate::rust::modules) fn dependency_module(&self, path: &str) -> Option<(&Library, String)> {
        let mut names = self;
        let mut path = path.to_owned();
        for _ in 0..128 {
            let rest = path.strip_prefix('@')?;
            let (name, module) = rest.split_once("::").unwrap_or((rest, ""));
            let lib = names.dependencies.get(name)?.as_deref()?;
            if module.is_empty() {
                return Some((lib, String::new()));
            }
            names = &lib.names;
            path = names.resolve_module("", &join("crate", module)).ok()?;
            if !path.starts_with('@') {
                return Some((lib, path));
            }
        }
        None
    }

    /// The module that an import has to wait for, with the rest of its
    /// path: the first on the way whose globs are not done and can bring
    /// the next name. A module the crate declares is not brought by a glob.
    fn awaited<'p>(&self, target: &'p str, pending: &HashSet<&str>) -> Option<(&'p str, &'p str)> {
        if target.starts_with('@') {
            return None;
        }
        let mut end = 0;
        loop {
            let (module, rest) = (&target[..end], &target[end..]);
            let rest = rest.strip_prefix("::").unwrap_or(rest);
            let (next, more) = rest.split_once("::").unwrap_or((rest, ""));
            if pending.contains(module) && (more.is_empty() || !self.modules.contains(&join(module, next))) {
                return Some((module, rest));
            }
            if more.is_empty() {
                return None;
            }
            end = target.len() - more.len() - 2;
        }
    }

    /// Every library that the crate can reach: a macro of any of them can
    /// come to a name of the crate through the re-exports of the others.
    fn reachable(&self) -> Vec<&Library> {
        let mut pending: Vec<&Library> = self.dependencies.values().flatten().map(|lib| &**lib).collect();
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        while let Some(lib) = pending.pop() {
            if seen.insert(std::ptr::from_ref(lib)) {
                found.push(lib);
                pending.extend(lib.names.dependencies.values().flatten().map(|lib| &**lib));
            }
        }
        found
    }

    fn ordinary_target(&self, globs: &Globs, key: &str) -> bool {
        let Ok(target) = self.resolve("", &join("crate", key)) else {
            return false;
        };
        if let Some(path) = target.strip_prefix('@') {
            let Some((dep, item)) = path.split_once("::") else {
                return true;
            };
            let (module, name) = split(item);
            return self
                .dependencies
                .get(dep)
                .and_then(Option::as_deref)
                .and_then(|lib| lib.exports.modules.get(module))
                .is_some_and(|members| members.contains(name));
        }
        let (module, name) = split(&target);
        globs
            .members
            .get(module)
            .is_some_and(|members| members.contains_key(name))
    }

    pub(super) fn classify_imports(
        &mut self,
        globs: &mut Globs,
        exported: &HashSet<String>,
        private: &HashSet<String>,
    ) -> Result<BTreeMap<String, Vec<Deferred>>> {
        let mut deferred = BTreeMap::<String, Vec<Deferred>>::new();
        for name in exported {
            self.macro_bindings.entry(String::new()).or_default().insert(
                name.clone(),
                MacroBinding {
                    target: name.clone(),
                    visible: Visibility::Public,
                    glob: false,
                    body: None,
                },
            );
        }
        // Without a macro in the crate or in any library it can reach, no
        // import names one. A direct dependency that has none can still
        // re-export a module of its own dependency that has.
        let reachable: HashSet<String> = self
            .reachable()
            .iter()
            .flat_map(|lib| lib.macros.keys().map(|path| split(path).1.to_owned()))
            .collect();
        if private.is_empty() && exported.is_empty() && reachable.is_empty() {
            globs.declare_named(self)?;
            return Ok(deferred);
        }
        let mut macro_only = Vec::new();
        let mut candidates = Vec::new();
        let pending = globs
            .pending
            .iter()
            .map(|(module, _, _)| module.as_str())
            .collect::<HashSet<_>>();
        for (key, visible) in &globs.named {
            let (module, name) = split(key);
            if exported.contains(key) {
                continue;
            }
            let Ok(target) = self.resolve_until("", &join("crate", key), &|p| {
                private.contains(p) || exported.contains(p)
            }) else {
                continue;
            };
            let mut binding = if private.contains(&target) || exported.contains(&target) {
                MacroBinding {
                    visible: if private.contains(&target) {
                        globs
                            .named
                            .get(&target)
                            .ok_or("missing private macro declaration")?
                            .clone()
                    } else {
                        Visibility::Public
                    },
                    target,
                    glob: false,
                    body: None,
                }
            } else if let Some(binding) = self.external_macro(&target) {
                binding
            } else {
                if let Some((source, item)) = self.awaited(&target, &pending) {
                    candidates.push(Deferred {
                        source: source.into(),
                        key: key.clone(),
                        item: item.into(),
                        visible: visible.clone(),
                    });
                }
                continue;
            };
            if !binding.visible.contains(module) {
                return Err(format!("private Rust macro import '{key}'"));
            }
            binding.visible = binding.visible.max(visible.clone());
            if !self.ordinary_target(globs, key) {
                macro_only.push(key.clone());
            }
            self.macro_bindings
                .entry(module.into())
                .or_default()
                .insert(name.into(), binding);
        }
        // An import that names an item of a module with glob imports waits
        // for that module only where the name could be a macro there: the
        // globs of the module can bring one in. A glob gives a macro the
        // name it has, and an import waiting here gives its own name to
        // what it finds under the name it asks for. So a name that no
        // macro has now, in this crate or in a dependency, and that no
        // waiting import could make of such a name, is no macro anywhere
        // when the globs are done. An import of it is an ordinary one,
        // declared with the others: making it wait would turn a module
        // that imports from its child, which globs it back, into a cycle.
        let mut possible: HashSet<String> = self
            .macro_bindings
            .values()
            .flat_map(|names| names.keys().cloned())
            .collect();
        possible.extend(private.iter().chain(exported).map(|path| split(path).1.to_owned()));
        // A glob of a dependency can reach a module that the dependency
        // re-exports from one of its own.
        possible.extend(reachable);
        loop {
            let known = possible.len();
            for alias in &candidates {
                if possible.contains(split(&alias.item).1) {
                    possible.insert(split(&alias.key).1.to_owned());
                }
            }
            if possible.len() == known {
                break;
            }
        }
        for alias in candidates {
            if possible.contains(split(&alias.item).1) {
                let module = split(&alias.key).0.to_owned();
                deferred.entry(module).or_default().push(alias);
            }
        }
        for key in macro_only {
            Arc::make_mut(&mut self.aliases).remove(&key);
            globs.named.remove(&key);
        }
        for alias in deferred.values().flatten() {
            globs.named.remove(&alias.key);
        }
        globs.declare_named(self)?;
        Ok(deferred)
    }

    pub(super) fn import_deferred(
        &mut self,
        alias: &Deferred,
        globs: &mut Globs,
        sources: &[(String, Visibility)],
    ) -> Result<()> {
        let (module, name) = split(&alias.key);
        if alias.item.contains("::") {
            // The globs of the source brought the module that the path
            // goes on through. It is followed from there, now.
            let path = join(&alias.source, &alias.item);
            let known = |p: &str| self.macro_binding(p).is_some();
            let target = self.resolve_until("", &join("crate", &path), &known)?;
            let found = self
                .macro_binding(&target)
                .cloned()
                .or_else(|| self.external_macro(&target));
            let Some(mut binding) = found else {
                // What a module of the crate holds under the name, once
                // every glob is done, is not worked out from here.
                if !target.starts_with('@') {
                    return Err(format!("unsupported Rust import '{}' through a glob", alias.key));
                }
                globs.declare_alias(self, &alias.key, &alias.visible)?;
                return Ok(());
            };
            if !binding.visible.contains(module) {
                return Err(format!("private Rust macro import '{}'", alias.key));
            }
            binding.glob = false;
            binding.visible = binding.visible.max(alias.visible.clone());
            self.macro_bindings
                .entry(module.into())
                .or_default()
                .insert(name.into(), binding);
            if self.ordinary_target(globs, &alias.key) {
                globs.declare_alias(self, &alias.key, &alias.visible)?;
            } else {
                Arc::make_mut(&mut self.aliases).remove(&alias.key);
            }
            return Ok(());
        }
        if let Some(mut binding) = self
            .macro_bindings
            .get(&alias.source)
            .and_then(|m| m.get(&alias.item))
            .cloned()
        {
            if !binding.visible.contains(module) {
                return Err(format!("private Rust macro import '{}'", alias.key));
            }
            binding.glob = false;
            binding.visible = binding.visible.max(alias.visible.clone());
            self.macro_bindings
                .entry(module.into())
                .or_default()
                .insert(name.into(), binding);
            // A same-module alias can also name a value brought in by the
            // current globs. Those ordinary bindings are collected next.
            let ordinary = |source: &str| {
                globs
                    .members
                    .get(source)
                    .and_then(|m| m.get(&alias.item))
                    .is_some_and(|visible| visible.contains(module))
            };
            if !ordinary(&alias.source) && !(alias.source == module && sources.iter().any(|(src, _)| ordinary(src))) {
                Arc::make_mut(&mut self.aliases).remove(&alias.key);
                return Ok(());
            }
        }
        globs.declare_alias(self, &alias.key, &alias.visible)?;
        Ok(())
    }

    pub(super) fn import_macros(&mut self, module: &str, sources: &[(String, Visibility)]) -> Result<()> {
        let mut selected = BTreeMap::<String, MacroBinding>::new();
        for (source, visible) in sources {
            for (name, binding) in self.macro_bindings.get(source).into_iter().flatten() {
                if !binding.visible.contains(module)
                    || self.macro_bindings.get(module).is_some_and(|m| m.contains_key(name))
                {
                    continue;
                }
                if name == "cfg" {
                    return Err("a Rust glob may shadow cfg!".into());
                }
                let mut binding = binding.clone();
                binding.glob = true;
                binding.visible = binding.visible.max(visible.clone());
                if let Some(prior) = selected.get_mut(name) {
                    if !prior.same(&binding) {
                        return Err(format!("ambiguous Rust glob import of macro '{}'", join(module, name)));
                    }
                    if binding.visible < prior.visible {
                        prior.visible = binding.visible;
                    }
                } else {
                    selected.insert(name.clone(), binding);
                }
            }
        }
        if !selected.is_empty() {
            self.macro_bindings.entry(module.into()).or_default().extend(selected);
        }
        Ok(())
    }

    /// The macros that another crate can name in this one, by the path
    /// of the module that holds each. A public module inside a private
    /// one counts: the crate can re-export it under another path, and
    /// that path is followed to this one. A path that rustc keeps private
    /// names nothing in a crate that compiles.
    pub(in crate::rust) fn reexport_macros(&self, macros: &mut crate::rust::macros::Exports) -> Result<()> {
        for (module, items) in &self.macro_bindings {
            // The macros a glob took from a dependency are that crate's.
            if module.starts_with('@') {
                continue;
            }
            for (item, binding) in items {
                if binding.visible != Visibility::Public {
                    continue;
                }
                let name = join(module, item);
                if name == binding.target {
                    continue;
                }
                if let Some(body) = binding.body.as_ref().or_else(|| macros.get(&binding.target)).cloned()
                    && macros.insert(name.clone(), body).is_some()
                {
                    return Err(format!("ambiguous Rust macro re-export '{name}'"));
                }
            }
        }
        Ok(())
    }
}
