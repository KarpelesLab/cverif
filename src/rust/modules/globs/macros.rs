//! Rust resolves a macro independently from a function or type of the
//! same name. The two namespaces share the module graph and visibility,
//! but a named import need not introduce anything in the other namespace.

use super::*;

pub(in crate::rust::modules) type MacroMembers = BTreeMap<String, BTreeMap<String, MacroBinding>>;

#[derive(Clone)]
pub(in crate::rust::modules) struct MacroBinding {
    target: String,
    visible: Visibility,
    glob: bool,
    body: Option<Arc<[String]>>,
}

impl MacroBinding {
    pub(super) fn external(lib: &Library, item: &str, body: &Arc<[String]>) -> Self {
        Self {
            target: format!("@${}::{item}", lib.macro_root),
            visible: Visibility::Public,
            glob: false,
            body: Some(body.clone()),
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.target == other.target || matches!((&self.body, &other.body), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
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
    fn declare_named(&mut self) {
        for (key, visible) in std::mem::take(&mut self.named) {
            let (module, name) = split(&key);
            self.declare(module, name, &visible);
        }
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
        origin: &Arc<[String]>,
        resolved: bool,
    ) -> bool {
        let key = join(module, name);
        if let Some(binding) = self.macro_binding(&key) {
            return resolved && !binding.glob || binding.body.as_ref().is_some_and(|body| Arc::ptr_eq(body, origin));
        }
        self.aliases.get(&key).is_none_or(|alias| alias.glob)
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

    fn external_macro(&self, path: &str) -> Option<MacroBinding> {
        let (name, item) = path.strip_prefix('@')?.split_once("::")?;
        let lib = self.dependencies.get(name)?.as_deref()?;
        Some(MacroBinding::external(lib, item, lib.macros.get(item)?))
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
        if private.is_empty()
            && exported.is_empty()
            && !self.dependencies.values().flatten().any(|lib| !lib.macros.is_empty())
        {
            globs.declare_named();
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
                let (source, item) = split(&target);
                if pending.contains(source) {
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
        let mut libraries: Vec<&Library> = self.dependencies.values().flatten().map(|lib| &**lib).collect();
        let mut seen = HashSet::new();
        while let Some(lib) = libraries.pop() {
            if seen.insert(std::ptr::from_ref(lib)) {
                possible.extend(lib.macros.keys().map(|path| split(path).1.to_owned()));
                libraries.extend(lib.names.dependencies.values().flatten().map(|lib| &**lib));
            }
        }
        loop {
            let known = possible.len();
            for alias in &candidates {
                if possible.contains(&alias.item) {
                    possible.insert(split(&alias.key).1.to_owned());
                }
            }
            if possible.len() == known {
                break;
            }
        }
        for alias in candidates {
            if possible.contains(&alias.item) {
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
        globs.declare_named();
        Ok(deferred)
    }

    pub(super) fn import_deferred(
        &mut self,
        alias: &Deferred,
        globs: &mut Globs,
        sources: &[(String, Visibility)],
    ) -> Result<()> {
        let (module, name) = split(&alias.key);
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
        globs.declare(module, name, &alias.visible);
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

    pub(in crate::rust) fn reexport_macros(
        &self,
        exports: &Exports,
        macros: &mut crate::rust::macros::Exports,
    ) -> Result<()> {
        'modules: for (module, items) in &self.macro_bindings {
            let mut path = module.as_str();
            while !path.is_empty() {
                let (parent, name) = split(path);
                if !exports.modules.get(parent).is_some_and(|m| m.contains(name)) {
                    continue 'modules;
                }
                path = parent;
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
