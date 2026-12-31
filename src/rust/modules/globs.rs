//! Expand module and enum globs after collecting named imports and
//! declarations. Imported names remain in the importing module, with
//! visibility restricted by both the item and the use declaration.

use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::rust) enum ImportPass {
    MacroIndex,
    Expanded,
}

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

/// The names that mean something without a declaration or an import: those
/// of the standard prelude of any edition, with the names of the crates of
/// the library. The primitive types and the crates of a build are the
/// others.
fn prelude_name(name: &str) -> bool {
    matches!(
        name,
        "Option"
            | "Some"
            | "None"
            | "Result"
            | "Ok"
            | "Err"
            | "Box"
            | "String"
            | "Vec"
            | "Copy"
            | "Send"
            | "Sized"
            | "Sync"
            | "Unpin"
            | "Drop"
            | "Fn"
            | "FnMut"
            | "FnOnce"
            | "AsyncFn"
            | "AsyncFnMut"
            | "AsyncFnOnce"
            | "AsMut"
            | "AsRef"
            | "From"
            | "Into"
            | "DoubleEndedIterator"
            | "ExactSizeIterator"
            | "Extend"
            | "IntoIterator"
            | "Iterator"
            | "Default"
            | "Eq"
            | "Ord"
            | "PartialEq"
            | "PartialOrd"
            | "Clone"
            | "ToOwned"
            | "ToString"
            | "TryFrom"
            | "TryInto"
            | "FromIterator"
            | "Future"
            | "IntoFuture"
            | "drop"
            | "size_of"
            | "size_of_val"
            | "align_of"
            | "align_of_val"
            | "core"
            | "std"
            | "alloc"
            | "cfg"
    )
}

/// The two kinds of names that a declaration gives: of a module, a type
/// or a trait, and of a function, a constant or a static. A name of one
/// kind stands before an imported name of that kind only.
const TYPE: u8 = 1;
const VALUE: u8 = 2;

#[derive(Clone, Default)]
pub(super) struct Globs {
    // module -> declared name -> visibility. Keep unsupported declarations
    // too since they still take precedence over an imported item.
    members: BTreeMap<String, BTreeMap<String, Visibility>>,
    // Delay named imports until the macro namespace has been collected.
    // A macro-only import must not displace an ordinary item or vice versa.
    pub(super) named: BTreeMap<String, Visibility>,
    pub(super) pending: Vec<(String, String, Visibility)>,
    // path -> the kinds that the declarations of the name are for sure,
    // and those that they may be. A named import is of no known kind.
    kinds: HashMap<String, (u8, u8)>,
    // A type and a value declared separately, unlike a tuple struct
    // whose constructor cannot contain nested items.
    legacy_ambiguous: Vec<String>,
    enums: HashSet<String>,
    pub(super) opaque: HashSet<String>,
    // Modules with an item whose own text is read in the module's scope:
    // anything but a nested module or an import through crate, self or
    // super. A glob of unknown extent could change what such text means.
    pub(super) populated: HashSet<String>,
    // path -> the narrower visibility and the kinds that have it, where a
    // name is of two kinds with two visibilities: a function beside a type
    // or a module, each declared or imported, or a tuple struct with a
    // field less visible than the struct, whose constructor is visible
    // where every field is. `members` keeps the wider one.
    narrow: HashMap<String, (Visibility, u8)>,
    // The variants that are values wherever they are visible: those
    // without named fields, of an enum whose variants were all read with
    // their attributes. A `#[non_exhaustive]` on a variant keeps its
    // constructor in its crate, and is no attribute that is read there.
    open: HashSet<String>,
}

/// Where the constructor of a tuple struct is visible beyond the struct
/// itself: the least visibility among its fields. `None` for a struct
/// without a field list. A list that is not understood counts as private.
fn fields_visibility(mut head: Cursor<'_>, module: &str) -> Option<Visibility> {
    let step = |c: &mut Cursor<'_>| match c.peek() {
        open @ ("(" | "[" | "{") => c.group(open).is_ok(),
        _ => c.next().is_ok(),
    };
    let angle = |text: &str| match text {
        "<" => 1,
        ">" => -1,
        ">>" => -2,
        _ => 0,
    };
    let private = Visibility::Local(module.into());
    // The generic parameters come before the fields.
    let mut depth = 0;
    while !(head.peek() == "(" && depth <= 0) {
        if matches!(head.peek(), "" | "where") {
            return None;
        }
        depth += angle(head.peek());
        if !step(&mut head) {
            return Some(private);
        }
    }
    let Ok(mut fields) = head.group("(") else {
        return Some(private);
    };
    let mut least = Visibility::Public;
    while !fields.t.is_empty() {
        while fields.eat("#") {
            if fields.group("[").is_err() {
                return Some(private);
            }
        }
        let Ok(visible) = visibility(&mut fields, module) else {
            return Some(private);
        };
        least = least.max(visible);
        // The type, to the comma that ends it.
        let mut depth = 0;
        while !fields.t.is_empty() && !(fields.peek() == "," && depth <= 0) {
            depth += angle(fields.peek());
            if !step(&mut fields) {
                return Some(private);
            }
        }
        fields.eat(",");
    }
    Some(least)
}

impl Globs {
    pub(super) fn declare(&mut self, module: &str, name: &str, visibility: &Visibility) {
        self.declare_as(module, name, visibility, TYPE | VALUE);
    }

    /// Kinds of a name that are visible in `visibility` only, where the
    /// name has a wider one too.
    fn narrower(&mut self, path: String, visibility: &Visibility, kinds: u8) {
        let known = self.narrow.entry(path).or_insert_with(|| (visibility.clone(), 0));
        known.0 = known.0.clone().max(visibility.clone());
        known.1 |= kinds;
    }

    /// Declare a name that may be of these kinds.
    fn declare_as(&mut self, module: &str, name: &str, visibility: &Visibility, may: u8) {
        if name == "_" {
            return;
        }
        let name = name.strip_prefix("r#").unwrap_or(name);
        let path = join(module, name);
        let names = self.members.entry(module.into()).or_default();
        let Some(old) = names.get(name).cloned() else {
            names.insert(name.into(), visibility.clone());
            return;
        };
        if *visibility < old {
            // What was declared so far is the narrower one. A name that
            // an import declared is of no known kind.
            names.insert(name.into(), visibility.clone());
            let before = self.kinds.get(&path).map_or(TYPE | VALUE, |kinds| kinds.1);
            self.narrower(path, &old, before);
        } else if *visibility > old {
            self.narrower(path, visibility, may);
        }
    }

    fn kind(&mut self, module: &str, name: &str, visibility: &Visibility, sure: u8, may: u8) {
        if name == "_" {
            return;
        }
        self.declare_as(module, name, visibility, may);
        let name = name.strip_prefix("r#").unwrap_or(name);
        let kinds = self.kinds.entry(join(module, name)).or_default();
        if matches!((kinds.0, sure), (TYPE, VALUE) | (VALUE, TYPE)) {
            self.legacy_ambiguous.push(join(module, name));
        }
        kinds.0 |= sure;
        kinds.1 |= may;
    }

    /// Whether an item of this name is declared in the module.
    pub(super) fn declares(&self, module: &str, name: &str) -> bool {
        (self.members.get(module)).is_some_and(|names| names.contains_key(name))
    }

    // Imports precede type collection. Only collect variant names here, leaving
    // discriminants and payloads to the enum parser. A variant has its enum's
    // visibility, and a variant attribute can change which names exist.
    fn variants(&mut self, path: &str, visible: &Visibility, mut body: Cursor<'_>) -> Result<()> {
        let mut open = Vec::new();
        while !body.t.is_empty() {
            let mut variant = body;
            // One with named fields is no value under its name.
            let record = variant.variant_name().is_ok() && variant.peek() == "{";
            let name = body.variant_item()?;
            self.kind(path, name, visible, TYPE, TYPE | VALUE);
            if !record {
                open.push(join(path, name.strip_prefix("r#").unwrap_or(name)));
            }
        }
        // Only where every variant was read: an attribute that is not
        // may be on any of them.
        self.open.extend(open);
        Ok(())
    }

    pub(super) fn note(&mut self, module: &str, visible: &Visibility, mut head: Cursor<'_>, body: Option<Cursor<'_>>) {
        if head.peek() == "const" && head.t.get(2).is_some_and(|t| t.text == ":") {
            self.kind(module, head.t[1].text, visible, VALUE, VALUE);
            return;
        }
        head.eat("const");
        head.eat("async");
        head.eat("unsafe");
        if head.eat("extern") {
            if head.eat("crate") {
                if let Some(name) = head.t.last() {
                    self.kind(module, name.text, visible, TYPE, TYPE);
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
        let is_enum = head.peek() == "enum";
        let tuple = head.peek() == "struct" && body.is_none();
        let (sure, may) = if head.eat("static") {
            head.eat("mut");
            (VALUE, VALUE)
        } else {
            let kinds = match head.peek() {
                "fn" => (VALUE, VALUE),
                // One that ends without a block has a constructor too.
                "struct" if body.is_none() => (TYPE | VALUE, TYPE | VALUE),
                "struct" | "mod" | "enum" | "type" | "union" | "trait" => (TYPE, TYPE),
                _ => return,
            };
            let _ = head.next();
            kinds
        };
        if let Some(name) = head.t.first() {
            self.kind(module, name.text, visible, sure, may);
            if tuple
                && let Some(least) = fields_visibility(head, module)
                && least > *visible
            {
                let name = name.text.strip_prefix("r#").unwrap_or(name.text);
                self.narrower(join(module, name), &least, VALUE);
            }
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
#[derive(Default)]
pub(in crate::rust) struct Exports {
    modules: BTreeMap<String, BTreeSet<String>>,
    // A public module or crate alias can expose a dependency's macros
    // without introducing any of them in this crate's own namespace.
    forwards_macros: bool,
    kinds: HashMap<String, (u8, u8)>,
    // The names of two kinds of which one is not exported.
    narrow: HashMap<String, (Visibility, u8)>,
    // The variants whose constructor is exported with them.
    open: HashSet<String>,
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

type ExportedMembers = (BTreeMap<String, Visibility>, BTreeMap<String, MacroBinding>, bool);

impl Library {
    /// A procedural macro crate has no ordinary item exports. Carry
    /// all derive names through globs and renames so a re-export as
    /// Clone cannot be mistaken for the standard derive.
    pub(super) fn derive_exports(name: &str, derives: &BTreeSet<String>) -> Self {
        let mut exports = Exports::default();
        exports.modules.insert(String::new(), BTreeSet::new());
        Self {
            macro_root: format!("<derive {name}>"),
            exports,
            macros: derives
                .iter()
                .map(|n| {
                    (
                        n.clone(),
                        crate::rust::macros::Export {
                            tokens: Arc::from([crate::rust::macros::DERIVE.to_owned()]),
                            edition: None,
                        },
                    )
                })
                .collect(),
            names: Names::default(),
            functions: HashMap::new(),
            templates: HashMap::new(),
            krate: name.into(),
            root_file: u16::MAX, // No source root or callable templates.
            overflow_checks: false,
            standard_alloc: false,
        }
    }

    /// Each segment named by another crate must be public. Resolving
    /// one such segment can lead through private implementation modules
    /// or to a re-export of an entire dependency.
    fn exported_module(&self, path: &str) -> Option<(&Library, String)> {
        let mut lib = self;
        let mut module = String::new();
        for segment in path.split("::").filter(|s| !s.is_empty()) {
            if !lib.exports.modules.get(&module)?.contains(segment) {
                return None;
            }
            module = lib
                .names
                .resolve_module("", &join("crate", &join(&module, segment)))
                .ok()?;
            if module.starts_with('@') {
                (lib, module) = lib.names.dependency_module(&module)?;
            }
        }
        Some((lib, module))
    }
}

impl Names {
    pub(in crate::rust) fn legacy_ambiguous(&self) -> &[String] {
        &self.globs.legacy_ambiguous
    }

    fn dependency_glob(&self, path: &str) -> Result<ExportedMembers> {
        let (name, rest) = path.split_once("::").unwrap_or((path, ""));
        let lib = self
            .dependencies
            .get(name)
            .and_then(Option::as_deref)
            .ok_or_else(|| format!("unavailable Cargo dependency '{name}'"))?;
        let (lib, module) = lib
            .exported_module(rest)
            .ok_or_else(|| format!("unresolved or private Cargo glob import '{path}::*'"))?;
        let exported = lib
            .exports
            .modules
            .get(&module)
            .ok_or_else(|| format!("unresolved Cargo glob import '{path}::*'"))?;
        let mut members = BTreeMap::new();
        for item in exported {
            let target = lib.names.resolve("", &join("crate", &join(&module, item)))?;
            let (owner, target) = lib.names.dependency_item(&target)?.unwrap_or((lib, target));
            // Only admit names with a known definition, including public
            // aliases and re-exports through a private module: one that
            // is modelled, one that the crate declares, or an item of the
            // standard library by its path there, as `pub use
            // core::cmp::max;` gives. Each is then what a named import of
            // it is. A trait among them can affect implicit method lookup
            // in the module, as one imported by name does: the module may
            // have a trait in scope.
            if primitive_name(item) && owner.names.primitive_module(&target) != Some(item)
                || matches!(
                    item.as_str(),
                    "core" | "std" | "cfg" | "Drop" | "Option" | "Some" | "None" | "Result" | "Ok" | "Err"
                )
                || !(owner.exports.kinds.contains_key(&target)
                    || owner.functions.contains_key(&target)
                    || owner.names.modules.contains(&target)
                    || owner.names.constants.contains_key(&target)
                    || owner.names.primitive_names.contains_key(&target)
                    || owner.names.statics.contains_key(&target)
                    || owner.names.library_item(&target).is_some())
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
        let anonymous = lib.names.anonymous_imports.get(&module) == Some(&Visibility::Public);
        Ok((members, macros, anonymous))
    }

    /// The kinds of what a module gives under a name: those of the item
    /// that the imports lead to, where it is a declared one, and those of
    /// every item declared under a name on the way, which comes with it.
    fn glob_kinds(&self, own: &HashMap<String, (u8, u8)>, source: &str, name: &str) -> Result<(Option<(u8, u8)>, u8)> {
        let (mut names, mut kinds) = (self, own);
        let mut path = join(source, name);
        let mut passed = 0;
        for _ in 0..128 {
            if let Some(rest) = path.strip_prefix('@') {
                let Some((krate, item)) = rest.split_once("::") else {
                    return Ok((None, passed));
                };
                let lib = (names.dependencies.get(krate))
                    .and_then(Option::as_deref)
                    .ok_or_else(|| format!("unavailable Cargo dependency '{krate}'"))?;
                (names, kinds) = (&lib.names, &lib.exports.kinds);
                path = item.to_owned();
            }
            let seen = std::cell::Cell::new(0);
            let target = names.resolve_until("", &join("crate", &path), &|key| {
                seen.set(seen.get() | kinds.get(key).map_or(0, |k| k.1));
                false
            })?;
            passed |= seen.get();
            if !target.starts_with('@') {
                let declared = kinds.get(&target).copied();
                let module = names.primitive_module(&target).map(|_| (TYPE, TYPE));
                return Ok((declared.or(module), passed));
            }
            path = target;
        }
        Err("Rust dependency re-export limit".into())
    }

    /// A name of the module stands before the one that a glob gives where
    /// the two are of one kind. A function or a constant does not stand
    /// before a type or a trait of its name: the glob still brings that
    /// one, and nothing here reads one name as two items. This says
    /// whether the name of the module is of every kind that the other
    /// may be, or a named import of the very same item. A named import
    /// is of the kinds of the item it leads to.
    fn stands_before(&self, globs: &Globs, module: &str, source: &str, name: &str) -> bool {
        let key = join(module, name);
        let given = self.glob_kinds(&globs.kinds, source, name);
        let (sure, same) = if self.aliases.contains_key(&key) {
            let same = match (
                self.resolve("", &join("crate", &key)),
                self.resolve("", &join("crate", &join(source, name))),
            ) {
                (Ok(here), Ok(there)) => self.same_glob_target(&here, &there).unwrap_or(false),
                _ => false,
            };
            let sure = match self.glob_kinds(&globs.kinds, module, name) {
                Ok((Some(kinds), _)) => kinds.0,
                _ => 0,
            };
            (sure, same && !globs.kinds.contains_key(&key))
        } else {
            (globs.kinds.get(&key).map_or(0, |k| k.0), false)
        };
        match given {
            Ok((_, 0)) if same => true,
            Ok((Some(kinds), passed)) => (kinds.1 | passed) & !sure == 0,
            _ => false,
        }
    }

    /// What a glob gives under a name that the module has too, of another
    /// kind or of one that is not known: both are then in scope under the
    /// one name. Read as the item of the module, the name fails wherever
    /// the other is meant, since a name means nothing without a
    /// declaration or an import. Two things do not fail that way. A name
    /// of the standard prelude, a primitive type or a crate means
    /// something by itself, so one of those is refused. And a trait is in
    /// scope whatever its name: the module may have one.
    fn beside(&mut self, module: &str, source: &str, name: &str) -> Result<()> {
        if !(prelude_name(name) || primitive_name(name) || self.dependencies.contains_key(name)) {
            self.import_anonymous(module, &Visibility::Local(module.into()));
            return Ok(());
        }
        let shown = |path: &str| match path.strip_prefix('@') {
            Some(krate) => krate.to_owned(),
            None if path.is_empty() => "crate".to_owned(),
            None => join("crate", path),
        };
        Err(format!(
            "the glob import '{}::*' gives a '{name}' beside the '{name}' of the module '{}', and the two may \
             be of different kinds",
            shown(source),
            shown(module)
        ))
    }

    /// The kinds that the import `module::name` does not bring although
    /// its path has them. A name can be of two kinds with two
    /// visibilities: `pub mod size_of` beside a private `fn size_of`, or
    /// `pub struct Wrapper(u32)`, whose constructor is as private as its
    /// field. An import from where only one of the two is visible brings
    /// that one, and here it is a path that leads to both. From another
    /// crate, a struct without named fields may also be one with
    /// `non_exhaustive`, whose constructor stays in its crate. A variant
    /// of an enum is a value wherever it is visible, unless it has named
    /// fields or is `non_exhaustive` itself: one that was read as neither
    /// (`open`) hides nothing.
    fn hidden(&self, globs: &Globs, module: &str, name: &str) -> u8 {
        let hidden = std::cell::Cell::new(0);
        let (mut names, mut narrow, mut kinds) = (self, &globs.narrow, None::<&HashMap<String, (u8, u8)>>);
        let mut open = None::<&HashSet<String>>;
        let mut path = join(module, name);
        for _ in 0..128 {
            if let Some(rest) = path.strip_prefix('@') {
                let Some((krate, item)) = rest.split_once("::") else {
                    break;
                };
                let Some(lib) = names.dependencies.get(krate).and_then(Option::as_deref) else {
                    break;
                };
                (names, narrow, kinds) = (&lib.names, &lib.exports.narrow, Some(&lib.exports.kinds));
                open = Some(&lib.exports.open);
                path = item.to_owned();
            }
            let see = |hop: &str| {
                let unseen = match (narrow.get(hop), kinds) {
                    (Some((least, _)), None) if least.contains(module) => 0,
                    (Some((_, unseen)), _) => *unseen,
                    (None, _) => 0,
                };
                let both = kinds.is_some_and(|kinds| kinds.get(hop).is_some_and(|k| k.1 == TYPE | VALUE))
                    && !open.is_some_and(|open| open.contains(hop));
                hidden.set(hidden.get() | unseen | if both { VALUE } else { 0 });
            };
            let target = names.resolve_until("", &join("crate", &path), &|hop| {
                see(hop);
                false
            });
            let Ok(target) = target else { break };
            see(&target);
            if !target.starts_with('@') {
                break;
            }
            path = target;
        }
        hidden.get()
    }

    /// Read as the hidden item, the name of such an import fails in rustc
    /// wherever nothing else is meant. A name of the standard prelude, a
    /// primitive type or a crate means something by itself (rustc 1.101
    /// calls `core::mem::size_of` there, not the private function), so an
    /// import under one of those is refused where the kind it hides is
    /// the kind of that name.
    fn hidden_beside(&self, globs: &Globs) -> Result<()> {
        for key in self.aliases.keys() {
            let (module, name) = key.rsplit_once("::").unwrap_or(("", key));
            let value = matches!(
                name,
                "Some" | "None" | "Ok" | "Err" | "drop" | "size_of" | "size_of_val" | "align_of" | "align_of_val"
            );
            let either = matches!(name, "Some" | "None" | "Ok" | "Err" | "cfg");
            let kinds = match prelude_name(name) || primitive_name(name) || self.dependencies.contains_key(name) {
                true if either => TYPE | VALUE,
                true if value => VALUE,
                true => TYPE,
                false => continue,
            };
            if self.hidden(globs, module, name) & kinds != 0 {
                return Err(format!(
                    "the import '{key}' leads to a name of two kinds, one of them not visible here, and \
                     '{name}' means something without an import"
                ));
            }
        }
        Ok(())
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

    // Only expand standard library globs with a known set of names.
    // The kind of each name decides which local items can shadow it.
    fn standard_glob(&self, globs: &mut Globs, source: &str) -> bool {
        match self.standard_item(source) {
            Some("hint") => {
                for name in HINT_FUNCTIONS {
                    globs.kind(source, name, &Visibility::Public, VALUE, VALUE);
                }
                globs.kind(source, "Locality", &Visibility::Public, TYPE, TYPE);
            }
            Some("cmp::Ordering") => {
                for variant in ["Less", "Equal", "Greater"] {
                    globs.declare(source, variant, &Visibility::Public);
                }
            }
            // Legacy integer modules publicly export just their bounds.
            Some(_) if self.integer_module(source).is_some() => {
                for item in ["MIN", "MAX"] {
                    globs.kind(source, item, &Visibility::Public, VALUE, VALUE);
                }
            }
            _ => return false,
        }
        true
    }

    pub(in crate::rust) fn finish_imports(
        &mut self,
        pass: ImportPass,
        exported: &HashSet<String>,
        private: &HashSet<String>,
    ) -> Result<Exports> {
        let mut globs = std::mem::take(&mut self.globs);
        self.core_reexports(&mut globs);
        // Preserve every dependency lookup made while forming the
        // import graph, including through named aliases. A rooted use
        // names the external crate directly in Rust 2018 and later.
        let lookups: HashSet<_> = self
            .aliases
            .values()
            .map(|a| (&a.module, &a.path))
            .chain(globs.pending.iter().map(|(module, path, _)| (module, path)))
            .filter_map(|(module, path)| {
                let first = path.split("::").next()?;
                self.dependencies.contains_key(first).then(|| join(module, first))
            })
            .collect();
        let mut deferred = self.classify_imports(&mut globs, exported, private)?;
        let mut imports = BTreeMap::<String, Vec<(String, Visibility)>>::new();
        let mut standard_globs = BTreeSet::new();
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
                source = self.resolve_module(&module, &path)?;
            }
            if self.core_globs.contains_key(&source) {
                return Err(format!(
                    "unsupported Rust glob import '{path}::*' of a module that re-exports core"
                ));
            }
            if self.standard_glob(&mut globs, &source) {
                standard_globs.insert(source.clone());
                imports.entry(module).or_default().push((source, visible));
                continue;
            }
            if let Some(dependency) = source.strip_prefix('@') {
                if !globs.members.contains_key(&source) {
                    let (items, macros, anonymous) = self.dependency_glob(dependency)?;
                    if anonymous {
                        self.import_anonymous(&source, &Visibility::Public);
                    }
                    self.macro_bindings.insert(source.clone(), macros);
                    globs.members.insert(source.clone(), items);
                }
                imports.entry(module).or_default().push((source, visible));
                continue;
            }
            // An item macro can declare the module or enum this glob
            // imports. Leave an absent source out of the preliminary
            // macro index. After expansion the entire import tree is
            // rebuilt, and every macro path used is checked against it.
            if pass == ImportPass::MacroIndex
                && !source.is_empty()
                && !self.modules.contains(&source)
                && !globs.enums.contains(&source)
            {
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
                    if let Some(scope) = self.anonymous_imports.get(&source)
                        && scope.contains(&module)
                    {
                        let restriction = scope.max(&visible).clone();
                        self.import_anonymous(&module, &restriction);
                    }
                    for (name, scope) in globs.members.get(&source).into_iter().flatten() {
                        if !scope.contains(&module) {
                            continue;
                        }
                        if globs.members.get(&module).is_some_and(|m| m.contains_key(name)) {
                            // The import of the module does not bring a
                            // kind that is hidden from it, and the glob
                            // may: the name would be read as the hidden
                            // item where rustc takes the one of the glob.
                            // A glob that leads to the same item brings
                            // nothing else.
                            let key = join(&module, name);
                            let hidden = match self.aliases.contains_key(&key) {
                                true => self.hidden(&globs, &module, name),
                                false => 0,
                            };
                            if hidden != 0 {
                                let there = self.resolve("", &join("crate", &join(&source, name)));
                                let same = match (self.resolve("", &join("crate", &key)), there) {
                                    (Ok(here), Ok(there)) => self.same_glob_target(&here, &there).unwrap_or(false),
                                    _ => false,
                                };
                                let given = match self.glob_kinds(&globs.kinds, &source, name) {
                                    Ok((Some(kinds), passed)) => kinds.1 | passed,
                                    _ => TYPE | VALUE,
                                };
                                if !same && hidden & given != 0 {
                                    return Err(format!(
                                        "the import '{key}' leads to a name of two kinds, one of them not visible \
                                         here, and a glob import gives a '{name}' that may be of that kind"
                                    ));
                                }
                            }
                            if !self.stands_before(&globs, &module, &source, name) {
                                self.beside(&module, &source, name)?;
                            }
                            continue;
                        }
                        // Glob sources were resolved before importing any names.
                        // A newly imported crate name could change that choice.
                        if self.dependencies.contains_key(name) {
                            let path = join(&source, name);
                            if !self.modules.contains(&path)
                                || globs.kinds.get(&path) != Some(&(TYPE, TYPE))
                                || self.aliases.contains_key(&path)
                                || lookups.contains(&join(&module, name))
                            {
                                return Err(format!("glob import may shadow Cargo dependency '{name}'"));
                            }
                        }
                        // Keep the source path, including grouped `self`
                        // imports and the visibility at each re-export. A
                        // module can also import a value of its name.
                        let path = join(&source, name);
                        let target = self.resolve_module("", &join("crate", &path))?;
                        let restriction = scope.max(&visible);
                        if let Some((prior, old_scope)) = selected.get_mut(name) {
                            let previous = self.resolve_module("", &join("crate", prior))?;
                            if !self.same_glob_target(&previous, &target)? {
                                return Err(format!("ambiguous Rust glob import '{}'", join(&module, name)));
                            }
                            if restriction < old_scope {
                                *old_scope = restriction.clone();
                            }
                        } else {
                            selected.insert(name.clone(), (path, restriction.clone()));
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
                        type_only: false,
                        module: String::new(),
                        path,
                    };
                    Arc::make_mut(&mut self.aliases).insert(join(&module, &name), alias);
                    globs.members.entry(module.clone()).or_default().insert(name, scope);
                }
            }
        }
        // Only now are all the aliases and glob imports known, including
        // those which could change what core or std names in any module.
        if let Some(path) = standard_globs.iter().find(|path| self.standard_item(path).is_none()) {
            return Err(format!("ambiguous Rust standard library glob import '{path}::*'"));
        }
        for key in self.aliases.keys() {
            let name = key.rsplit("::").next().unwrap();
            if primitive_name(name) {
                let path = self.resolve("", &join("crate", key))?;
                // A local bool module can coexist with the primitive type.
                // An associated path then starts in that module.
                // An item macro can still supply it in the first pass.
                if name == "bool"
                    && path.rsplit("::").next() == Some(name)
                    && (pass == ImportPass::MacroIndex || self.modules.contains(&path))
                {
                    continue;
                }
                self.check_primitive_import(name, &path)?;
            }
        }
        let aliases = Arc::make_mut(&mut self.aliases_by_module);
        for key in self.aliases.keys() {
            // For a glob, alias.module is the base for resolving its
            // target. Only the key identifies the importing scope.
            let module = key.rsplit_once("::").map_or("", |(m, _)| m);
            aliases.entry(module.into()).or_default().push(key.clone());
        }
        // A glob elsewhere can have brought in another `core` since.
        if self.core_shadowed && !self.core_globs.is_empty() {
            return Err("ambiguous Rust glob import 'core::*'".into());
        }
        self.hidden_beside(&globs)?;
        // A variant of an enum that was declared twice, or whose variants
        // were not all read, is not known to be one of these.
        let open = (globs.open.iter())
            .filter(|path| {
                path.rsplit_once("::")
                    .is_some_and(|(owner, _)| !globs.opaque.contains(owner))
            })
            .cloned()
            .collect();
        let mut exports = Exports {
            modules: BTreeMap::new(),
            forwards_macros: false,
            kinds: globs.kinds,
            narrow: globs.narrow,
            open,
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
        // Keep this bit with the exports so callers need not traverse
        // the dependency graph to decide whether to index macro paths.
        exports.forwards_macros = self.dependencies.values().flatten().any(|lib| lib.has_macro_exports())
            && self.aliases.keys().any(|key| {
                let (module, name) = key.rsplit_once("::").unwrap_or(("", key));
                exports.modules.get(module).is_some_and(|names| names.contains(name))
            });
        Ok(exports)
    }
}
