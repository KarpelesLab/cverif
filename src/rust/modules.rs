//! Crate-local paths in the source. An exported function keeps its Rust
//! identity for calls even if its linker symbol is different.

use super::{Cursor, Result, primitive, primitive_name};
use std::collections::{HashMap, HashSet};

pub(super) fn join(module: &str, name: &str) -> String {
    if module.is_empty() {
        name.into()
    } else {
        format!("{module}::{name}")
    }
}

#[derive(Clone, Default)]
pub(super) struct Names {
    pub constants: HashMap<String, (super::TypeId, u64)>,
    pub const_names: HashSet<String>,
    pub current_impl: Option<super::TypeId>,
    pub interfaces: HashMap<super::TypeId, Vec<String>>,
    // Keep Rust spellings of primitive aliases and generic substitutions.
    // Some distinct Rust types share a TypeId on Thumb.
    pub primitive_names: HashMap<String, String>,
    pub trait_methods: HashSet<String>,
    // Also record declarations whose types or bodies we cannot parse.
    // A name there can still shadow a standard prelude item.
    pub option_shadows: HashSet<String>,
    pub core_shadowed: bool,
    anonymous_import: bool,
    pub types: super::types::Types,
    modules: HashSet<String>,
    // Both sides are relative to the crate root. An alias can itself name
    // another alias, even one declared later in the file.
    aliases: HashMap<String, String>,
}

/// Resolve only the initial crate, self or super segments. A bare first
/// segment starts in this module, as in Rust 2018 and later.
fn absolute(module: &str, path: &str) -> Result<String> {
    let mut parts = path.split("::").peekable();
    let mut base = module;
    match parts.peek() {
        Some(&"crate") => {
            parts.next();
            base = "";
        }
        Some(&"self") => {
            parts.next();
        }
        _ => {
            while parts.peek() == Some(&"super") {
                parts.next();
                if base.is_empty() {
                    return Err("super beyond the crate root".into());
                }
                base = base.rsplit_once("::").map_or("", |(parent, _)| parent);
            }
        }
    }
    let mut result = base.to_owned();
    for segment in parts {
        if !result.is_empty() {
            result.push_str("::");
        }
        result.push_str(segment);
    }
    Ok(result)
}

impl Names {
    /// A leading core path may be relative to the current module in our
    /// resolver. Only strip such a prefix when it is a known local module.
    /// Never recognize an arbitrary external path by its suffix.
    fn core_path<'a>(&self, path: &'a str) -> Option<&'a str> {
        if self.core_shadowed {
            return None;
        }
        let item = if let Some(item) = path.strip_prefix("core::") {
            item
        } else {
            let (prefix, item) = path.rsplit_once("::core::")?;
            if !self.modules.contains(prefix) {
                return None;
            }
            item
        };
        Some(item)
    }

    pub(super) fn core_memory_path<'a>(&self, path: &'a str) -> Option<&'a str> {
        let item = self.core_path(path)?;
        (item.starts_with("ptr::") || item.starts_with("slice::") || item.starts_with("mem::")).then_some(item)
    }

    /// Keep the check for possible trait imports except for named modules
    /// and functions known to be in the standard core library. In particular
    /// a path under core::ptr could itself name a trait (e.g. Pointee).
    pub(super) fn may_import_trait(&self) -> bool {
        self.anonymous_import
            || self.aliases.keys().any(|name| {
                let Ok(path) = self.resolve("", name) else { return true };
                !matches!(
                    self.core_path(&path),
                    Some(
                        "ptr"
                            | "slice"
                            | "mem"
                            | "mem::size_of"
                            | "mem::size_of_val"
                            | "mem::align_of"
                            | "mem::align_of_val"
                            | "mem::swap"
                            | "mem::replace"
                            | "slice::from_raw_parts"
                            | "slice::from_raw_parts_mut"
                            | "ptr::read"
                            | "ptr::read_unaligned"
                            | "ptr::read_volatile"
                            | "ptr::write"
                            | "ptr::write_unaligned"
                            | "ptr::write_volatile"
                            | "ptr::copy"
                            | "ptr::copy_nonoverlapping"
                            | "ptr::write_bytes"
                            | "ptr::swap"
                            | "ptr::swap_nonoverlapping"
                            | "ptr::replace"
                            | "ptr::from_ref"
                            | "ptr::from_mut"
                            | "ptr::null"
                            | "ptr::null_mut"
                            | "ptr::eq"
                            | "ptr::addr_eq"
                            | "ptr::with_exposed_provenance"
                            | "ptr::with_exposed_provenance_mut"
                            | "ptr::without_provenance"
                            | "ptr::without_provenance_mut"
                    )
                )
            })
    }

    pub(super) fn has_imports(&self) -> bool {
        self.anonymous_import || !self.aliases.is_empty()
    }

    pub(super) fn primitive_name<'a>(&'a self, module: &str, name: &'a str) -> Option<&'a str> {
        if primitive(name).is_some() {
            return Some(name);
        }
        self.primitive_names
            .get(&self.resolve(module, name).ok()?)
            .map(String::as_str)
    }

    pub(super) fn add_module(&mut self, path: &str) -> Result<()> {
        if self.aliases.contains_key(path) || !self.modules.insert(path.into()) {
            return Err(format!("ambiguous Rust module '{path}'"));
        }
        Ok(())
    }

    // A binding in a refutable pattern may instead designate a constant.
    // Keep names even when we could not evaluate the definition.
    pub(super) fn may_be_pattern(&self, module: &str, name: &str) -> bool {
        let path = join(module, name);
        self.is_imported(&path) || self.const_names.contains(&path)
    }

    // Implicit method lookup can only select a trait in scope. An alias
    // in a different module does not bring the trait into this scope.
    pub(super) fn visible_trait(&self, module: &str, definition: &str) -> bool {
        fn parent(s: &str) -> &str {
            s.rsplit_once("::").map_or("", |(m, _)| m)
        }
        parent(definition) == module
            || self
                .aliases
                .keys()
                .any(|alias| parent(alias) == module && self.resolve("", alias).as_deref() == Ok(definition))
    }

    pub(super) fn is_imported(&self, path: &str) -> bool {
        self.aliases.contains_key(path)
    }

    /// Substitute aliases one segment at a time. Re-exports work across
    /// modules without granting a name visibility in every module.
    pub(super) fn resolve(&self, module: &str, path: &str) -> Result<String> {
        let mut full = if let Some(ty) = self.current_impl
            && (path == "Self" || path.starts_with("Self::"))
        {
            format!("{}{}", self.types.paths[&ty], &path[4..])
        } else {
            absolute(module, path)?
        };
        let mut followed = HashSet::new();
        loop {
            let mut prefix = String::new();
            let mut next = None;
            for segment in full.split("::") {
                if !prefix.is_empty() {
                    prefix.push_str("::");
                }
                prefix.push_str(segment);
                if let Some(alias) = self.aliases.get(&prefix) {
                    if !followed.insert(prefix.clone()) {
                        return Err(format!("cyclic Rust import of '{prefix}'"));
                    }
                    next = Some(match full[prefix.len()..].strip_prefix("::") {
                        Some(rest) => join(alias, rest),
                        None => alias.clone(),
                    });
                    break;
                }
            }
            match next {
                Some(name) => full = name,
                None => {
                    if let Some((base, name)) = full.rsplit_once("::")
                        && let Some(ty) = self.types.named.get(base)
                        && let Some(original) = self.types.paths.get(ty)
                    {
                        return Ok(join(original, name));
                    }
                    return Ok(full);
                }
            }
        }
    }

    /// Parse a use tree including nested groups, self and renaming.
    /// Never ignore a glob that might introduce a shadowing type.
    pub(super) fn import(&mut self, module: &str, c: &mut Cursor<'_>) -> Result<()> {
        self.use_tree(module, c, "", 0)?;
        c.expect(";")
    }

    fn use_tree(&mut self, module: &str, c: &mut Cursor<'_>, start: &str, depth: usize) -> Result<()> {
        if depth > 48 {
            return Err("Rust use nesting limit".into());
        }
        let mut path = start.to_owned();
        let leaf = loop {
            if c.peek() == "{" {
                let mut group = c.group("{")?;
                while !group.t.is_empty() {
                    self.use_tree(module, &mut group, &path, depth + 1)?;
                    if !group.eat(",") {
                        group.done()?;
                    }
                }
                return Ok(());
            }
            if c.eat("*") {
                return Err("a glob import may shadow a primitive type".into());
            }
            let next = c.ident()?;
            if next == "self" && !path.is_empty() {
                break path.rsplit("::").next().unwrap();
            }
            path = join(&path, next);
            if !c.eat("::") {
                break next;
            }
        };
        let local = if c.eat("as") { c.ident()? } else { leaf };
        if local == "_" {
            self.anonymous_import = true;
            return Ok(());
        }
        if primitive_name(local) {
            return Err(format!("import may shadow the primitive type '{local}'"));
        }
        self.core_shadowed |= local == "core";
        let key = join(module, local);
        if self.modules.contains(&key) || self.aliases.insert(key.clone(), absolute(module, &path)?).is_some() {
            return Err(format!("ambiguous Rust import '{key}'"));
        }
        Ok(())
    }
}
