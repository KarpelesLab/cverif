//! Crate-local paths in the source. An exported function keeps its Rust
//! identity for calls even if its linker symbol is different.

mod globs;
use super::{Cursor, Result, primitive, primitive_name, statics::Storage};
pub(super) use globs::{ImportPass, Visibility, visibility};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AllocMacro {
    Vec,
    Format,
}

impl AllocMacro {
    fn named(name: &str) -> Option<Self> {
        match name {
            "vec" => Some(Self::Vec),
            "format" => Some(Self::Format),
            _ => None,
        }
    }
}

type Function = (u32, Arc<super::FuncType>);
pub(crate) type Libraries = HashMap<PathBuf, Arc<Library>>;

/// Preserve the Rust path of each function separately from the spelling
/// of its linker symbol, including extern "C" functions with export_name.
pub(crate) struct Library {
    pub(super) macro_root: String,
    pub(super) exports: globs::Exports,
    pub(super) macros: super::macros::Exports,
    pub(super) names: Names,
    pub(super) functions: HashMap<String, Function>,
    pub(super) templates: super::generic::Saved,
    pub(super) krate: String,
    pub(super) root_file: u16,
    pub(super) overflow_checks: bool,
    pub(super) standard_alloc: bool,
}

#[derive(Clone)]
struct Alias {
    glob: bool,
    // A use tree ending in `self` imports only the type namespace.
    type_only: bool,
    module: String,
    path: String,
}

pub(super) fn join(module: &str, name: &str) -> String {
    if module.is_empty() {
        name.into()
    } else {
        format!("{module}::{name}")
    }
}

// Import trees record their own bindings. In the remaining item headers
// only an extern crate alias binds a name after `as`. A projection like
// `<Word as core::ops::Add>::Output` uses the standard crate name.
//
// `extern crate core;` binds `core` to the crate of that name, which is
// what the name means without the declaration: no_std puts the same
// declaration at the root itself. A Cargo dependency of that name shadows
// the library with or without it, and is recorded with the dependencies.
pub(super) fn shadows_root(head: Cursor<'_>, root: &str) -> bool {
    let extern_crate = head.peek() == "extern" && head.t.get(1).is_some_and(|t| t.text == "crate");
    if extern_crate && root == "core" {
        // Aliasing core as std in a no_std crate leaves core available
        // under its original name too. A Cargo dependency still shadows it.
        let tail = head.t.iter().skip(2).map(|t| t.text);
        if tail.clone().eq(["core"]) || tail.eq(["core", "as", "std"]) {
            return false;
        }
    }
    head.t.windows(2).any(|pair| {
        let keyword = pair[0].text;
        (matches!(keyword, "mod" | "enum" | "trait" | "struct" | "union" | "type")
            || extern_crate && keyword == "as"
            || root == "core" && keyword == "crate")
            && pair[1].text.trim_start_matches("r#") == root
    })
}

// Functions exported by core::hint, also re-exported by std::hint.
// Include unstable names in glob lookup too. A competing declaration
// can change what a name means even when the call is unsupported.
const HINT_FUNCTIONS: &[&str] = &[
    "assert_unchecked",
    "black_box",
    "cold_path",
    "likely",
    "must_use",
    "prefetch_read",
    "prefetch_read_instruction",
    "prefetch_read_non_temporal",
    "prefetch_write",
    "prefetch_write_non_temporal",
    "select_unpredictable",
    "spin_loop",
    "unlikely",
    "unreachable_unchecked",
];

#[derive(Clone, Default)]
pub(super) struct Names {
    pub constants: HashMap<String, super::constant::Item>,
    pub iterator_ranges: HashMap<String, Arc<super::iterator::Ranges>>,
    pub trait_count: usize,
    pub const_depth: usize,
    pub const_templates: HashMap<String, Arc<super::constant::Template>>,
    // Installed by generic::bind. A free item called from an impl or
    // specialization cannot see the caller's substitutions.
    pub generic_bindings: Vec<String>,
    pub const_functions: HashMap<String, super::constant::Function>,
    pub const_names: HashSet<String>,
    pub block: super::constant::Scope,
    pub statics: HashMap<String, Result<Storage>>,
    pub current_impl: Option<super::TypeId>,
    pub associated: super::associated::Scope,
    pub interfaces: HashMap<super::TypeId, Vec<String>>,
    pub legacy_single_impl: HashSet<String>,
    // Keep Rust spellings of primitive aliases and generic substitutions.
    // Some distinct Rust types share a TypeId on Thumb.
    pub primitive_names: HashMap<String, String>,
    // A substituted parameter can select trait items even when the
    // concrete primitive has an inherent item with the same name.
    pub primitive_params: HashSet<String>,
    pub trait_methods: HashSet<String>,
    // A local trait or type alias can share the name of a built-in derive. A use of
    // that name alone leaves the derive in the macro prelude.
    pub local_traits_and_aliases: Arc<HashSet<String>>,
    /// What decides which method a call with a receiver names.
    pub lookup: Arc<super::lookup::Facts>,
    // A local declaration can override an auto-borrowed standard method.
    // Implementing a standard trait on an unrelated type cannot.
    pub builtin_shadows: HashSet<String>,
    pub method_candidates: HashSet<String>,
    pub shared_methods: HashSet<String>,
    pub unresolved_operators: HashSet<(Option<super::TypeId>, &'static str)>,
    pub from_impls: HashMap<(super::TypeId, super::TypeId), Option<super::conversion::Implementation>>,
    pub derived_defaults: HashMap<String, super::TypeId>,
    pub enum_derives: HashMap<super::TypeId, super::derive::EnumDerives>,
    // Also record declarations whose types or bodies we cannot parse.
    // A name there can still shadow a standard prelude item.
    pub prelude_shadows: HashSet<String>,
    pub core_shadowed: bool,
    std_shadowed: bool,
    // The name `alloc` may be something else than the standard library:
    // a dependency, or any item or import of that name in the crate.
    pub alloc_shadowed: bool,
    // An import as _ binds no name, but its trait can affect method
    // lookup. Globs propagate it up to its widest visibility.
    anonymous_imports: HashMap<String, Visibility>,
    pub objects: super::dynamic::Objects,
    // A struct can need field cleanup without having a Drop impl
    // of its own. Only an explicit impl contributes a method path.
    pub destructors: HashMap<super::TypeId, Option<String>>,
    pub types: super::types::Types,
    // Module-level bindings are complete before we parse bodies. A block
    // import changes block.imports without copying the crate's tables.
    modules: Arc<HashSet<String>>,
    // Resolve aliases after all local declarations are known. An import
    // can itself name an alias, or refer to a dependency's extern name.
    aliases: Arc<HashMap<String, Alias>>,
    // Finalized after macro classification and glob expansion. Share the
    // index across body and block scopes, which have separate imports.
    aliases_by_module: Arc<HashMap<String, Vec<String>>>,
    globs: globs::Globs,
    // Modules that re-export the root of the standard core library with a
    // glob, each with the names it declares itself (see `core_reexports`).
    core_globs: Arc<HashMap<String, HashSet<String>>>,
    macro_bindings: globs::MacroMembers,
    dependencies: HashMap<String, Option<Arc<Library>>>,
    resolved_graph: bool,
    local_names: HashSet<String>,
    // The edition of the crate these are the names of, where the build
    // gave it, and the imports whose meaning depends on the edition.
    editions: Option<Editions>,
    /// The same for every other rule that an edition changes.
    pub edition: super::cfg::Edition,
}

/// In Rust 2015 the path of a `use` starts at the root of the crate. From
/// Rust 2018 on it starts in the scope of its module, and `::name` is the
/// crate of that name. Where the edition is not known, an import is read
/// only if both say the same.
#[derive(Clone, Default)]
struct Editions {
    // In every other module all use trees are original source.
    generated_imports: HashSet<String>,
    // Why they have none, for a refusal.
    untold: &'static str,
    // `::name` read as the crate `name`, with the edition not known.
    rooted: BTreeSet<String>,
    // `::core`, `::std` and `::alloc` read as the library, which a name
    // of the root must then not stand before.
    standard: BTreeSet<String>,
    // The module and the first segment of each other path, with the
    // edition not known.
    bare: BTreeSet<(String, String)>,
    // Those of them to compare once the glob imports are known, with
    // whether the module and the root declare the name themselves.
    compare: Vec<(String, String, bool, bool)>,
}

/// Where the path of an import starts: in the scope of its module, at the
/// root of the crate, or at the crate its first segment names.
enum Start {
    Here,
    Root,
    Crate,
}

impl Editions {
    fn rooted(&self, name: &str) -> String {
        format!(
            "'::{name}' is the '{name}' of the crate root in Rust 2015 and the crate '{name}' from Rust 2018 on, {}",
            self.untold
        )
    }

    fn bare(&self, module: &str, name: &str) -> String {
        format!(
            "the import '{name}' in the module '{module}' starts at the crate root in Rust 2015 and in the module \
             from Rust 2018 on, {}",
            self.untold
        )
    }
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

impl super::Parser<'_, '_> {
    /// Block items are visible throughout the block, including to earlier
    /// declarations. Resolve their targets before installing any aliases.
    /// Never modify module aliases, which also serve qualified paths and
    /// code defined outside this block.
    pub(super) fn enter_imports(&mut self, mut scan: Cursor<'_>) -> Result<HashSet<String>> {
        let leading = if scan.peek() == "use" {
            Names::leading_imports(scan).unwrap_or_default()
        } else {
            HashMap::new()
        };
        let mut items = Names::default();
        let visible = Visibility::Local(self.module.into());
        while !scan.t.is_empty() {
            if scan.eat("use") {
                items.import(self.module, &visible, &mut scan)?;
            } else if matches!(scan.peek(), "{" | "(" | "[") {
                scan.group(scan.peek())?;
            } else {
                scan.next()?;
            }
        }
        if !items.globs.pending.is_empty() || !items.anonymous_imports.is_empty() {
            return Err("unsupported Rust block glob or anonymous import".into());
        }
        let mut resolved = Vec::new();
        for (key, alias) in Arc::unwrap_or_clone(items.aliases) {
            let name = key.rsplit("::").next().unwrap();
            let root = alias.path.split("::").next().unwrap();
            // A block may import a standard alloc macro under another name.
            let alloc_macro = !alias.type_only
                && matches!(alias.path.as_str(), "alloc::vec" | "alloc::format")
                && self.names.alloc_macro(self.module, &alias.path, false)?.is_some();
            if !alloc_macro && !matches!(root, "core" | "std" | "crate" | "self" | "super")
                || matches!(name, "core" | "std" | "Self" | "self" | "super" | "crate")
                || self.names.block.constants.contains_key(name)
                || self.names.primitive_params.contains(name)
                || self.names.imported_macro(self.module, name)?
                || self
                    .scope
                    .iter()
                    .any(|&id| super::macros::spelling(&self.locals[id as usize].name) == name)
            {
                return Err(format!("ambiguous or unsupported Rust block import '{name}'"));
            }
            let path = if alias.type_only {
                self.names.resolve_module(self.module, &alias.path)?
            } else {
                self.names.resolve(self.module, &alias.path)?
            };
            self.names.check_primitive_import(name, &path)?;
            if !alloc_macro
                && !self.names.known_import(&path)
                && !(self.names.modules.contains(&path) && leading.get(name) == Some(&alias.path))
                && !self.functions.contains_key(&path)
                && !self.names.constants.contains_key(&path)
                && self.names.const_function(&path)?.is_none()
                && self.names.const_template(&path)?.is_none()
                && !self.async_fns.is_some_and(|items| items.contains_key(&path))
            {
                return Err(format!("unresolved Rust block import '{}'", alias.path));
            }
            resolved.push((key, path));
        }
        let declared = resolved.iter().map(|(key, _)| key.clone()).collect();
        if !resolved.is_empty() {
            Arc::make_mut(&mut self.names.to_mut().block).imports.extend(resolved);
        }
        Ok(declared)
    }

    pub(super) fn unshadowed_prelude(&self, name: &str) -> bool {
        !self.names.prelude_shadows.contains(&join(self.module, name))
            && !self.names.may_be_pattern(self.module, name)
            && !self
                .scope
                .iter()
                .any(|&id| super::macros::spelling(&self.locals[id as usize].name) == name)
    }
}

impl Names {
    /// The token stream includes item macro expansions. Record potential
    /// shadows even on unsupported generic types and extern declarations.
    fn note_prelude_shadows(&mut self, module: &str, head: Cursor<'_>, body: Option<Cursor<'_>>) {
        let mut note = |src: Cursor<'_>| {
            for pair in src.t.windows(2) {
                let raw = pair[1].text;
                let name = raw.strip_prefix("r#").unwrap_or(raw);
                if matches!(
                    name,
                    "Some"
                        | "From"
                        | "Into"
                        | "TryFrom"
                        | "TryInto"
                        | "AsRef"
                        | "AsMut"
                        | "Sized"
                        | "Ord"
                        | "PartialOrd"
                        | "PartialEq"
                        | "Default"
                        | "Eq"
                        | "Clone"
                        | "Copy"
                        | "None"
                        | "Option"
                        | "Ok"
                        | "Err"
                        | "Result"
                        | "drop"
                        | "size_of"
                        | "align_of"
                        | "size_of_val"
                        | "align_of_val"
                ) && matches!(
                    pair[0].text,
                    "fn" | "type"
                        | "enum"
                        | "union"
                        | "struct"
                        | "trait"
                        | "mod"
                        | "const"
                        | "static"
                        | "mut"
                        | "as"
                        | "crate"
                ) {
                    self.prelude_shadows.insert(join(module, name));
                }
            }
        };
        note(head);
        if head.t.iter().any(|t| t.text == "extern")
            && !head.t.iter().any(|t| t.text == "fn")
            && let Some(body) = body
        {
            note(body);
        }
    }

    pub(super) fn attach(
        &mut self,
        opts: &super::Options,
        edition: super::cfg::Edition,
        libraries: &Libraries,
        tokens: &[Vec<super::Token<'_>>],
        generated_imports: HashSet<String>,
    ) -> Result<()> {
        // A macro re-export may refer to a transitive dependency via
        // $crate. Only give its generated root a binding, never the
        // original crate name in the user's ordinary namespace.
        let roots: HashSet<_> = tokens
            .iter()
            .flatten()
            .filter_map(|t| t.text.strip_prefix("@$"))
            .collect();
        if !roots.is_empty() {
            for lib in libraries.values().filter(|l| roots.contains(l.macro_root.as_str())) {
                self.dependencies
                    .insert(format!("${}", lib.macro_root), Some(lib.clone()));
            }
        }
        self.resolved_graph = opts.resolved_graph;
        for (name, path) in &opts.dependencies {
            if primitive_name(name) {
                return Err(format!("Cargo dependency may shadow the primitive type '{name}'"));
            }
            self.core_shadowed |= name == "core";
            self.std_shadowed |= name == "std";
            self.alloc_shadowed |= name == "alloc";
            self.dependencies.insert(name.to_owned(), libraries.get(path).cloned());
        }
        for (name, exports) in &opts.proc_macro_dependencies {
            if let Some(exports) = exports {
                if primitive_name(name) || matches!(name.as_str(), "core" | "std" | "alloc") {
                    return Err(format!("ambiguous Rust procedural macro crate '{name}'"));
                }
                self.dependencies
                    .insert(name.clone(), Some(Arc::new(Library::derive_exports(name, exports))));
            }
        }
        self.core_shadowed |= opts.opaque_dependencies.contains("core");
        self.std_shadowed |= opts.opaque_dependencies.contains("std");
        self.alloc_shadowed |= opts.opaque_dependencies.contains("alloc");
        // The path of an import goes by the edition of its tokens: a macro
        // of a Rust 2015 crate writes an import that starts at the root of
        // the crate it is expanded in, whatever the edition of that crate.
        self.edition = edition;
        self.editions = Some(Editions {
            generated_imports,
            untold: edition.untold(),
            ..Editions::default()
        });
        Ok(())
    }

    /// Where the path of an import starts, by its first segment. `rooted`
    /// says that `::` stands before it.
    fn first_segment(&mut self, module: &str, name: &str, rooted: bool) -> Result<Start> {
        if matches!(name, "crate" | "self" | "super") && !rooted {
            return Ok(Start::Here);
        }
        // The names of a block are not those of a crate with an edition:
        // nothing is rooted there.
        let Some(editions) = &mut self.editions else {
            return if rooted {
                Err("expected a name, found '::'".into())
            } else {
                Ok(Start::Here)
            };
        };
        if rooted && matches!(name, "crate" | "self" | "super") {
            return Err(format!("unsupported Rust import '::{name}'"));
        }
        // An unrelated invocation of a foreign macro cannot change
        // where a use written in this crate starts. In a module with
        // generated use trees keep checking both possible readings.
        let known = if editions.generated_imports.contains(module) {
            self.edition.tokens
        } else {
            self.edition.krate
        };
        match (known, rooted) {
            // Every path of a `use` starts at the root.
            (Some(2015), _) => return Ok(Start::Root),
            (Some(_), false) => return Ok(Start::Here),
            (Some(_), true) => {}
            (None, false) => {
                if !module.is_empty() {
                    editions.bare.insert((module.to_owned(), name.to_owned()));
                }
                return Ok(Start::Here);
            }
            (None, true) => {
                editions.rooted.insert(name.to_owned());
            }
        }
        // The crate of that name: a dependency of the build, or the
        // library, whose name is read at the root, where nothing of the
        // crate may then stand before it.
        if !self.dependencies.contains_key(name) && matches!(name, "core" | "std" | "alloc") {
            editions.standard.insert(name.to_owned());
            Ok(Start::Root)
        } else {
            Ok(Start::Crate)
        }
    }

    /// Whether the module has this name by a declaration or a named
    /// import of its own.
    fn binds_here(&self, module: &str, name: &str) -> bool {
        let key = join(module, name);
        self.globs.declares(module, name) || self.modules.contains(&key) || self.aliases.contains_key(&key)
    }

    /// The imports whose meaning depends on the edition, with every
    /// declaration and named import of the crate known and before the
    /// glob imports are followed. What a glob may bring is compared
    /// after that.
    pub(super) fn check_editions(&mut self) -> Result<()> {
        let Some(mut editions) = self.editions.take() else {
            return Ok(());
        };
        for name in &editions.standard {
            let shadowed = match name.as_str() {
                "core" => self.core_shadowed,
                "std" => self.std_shadowed,
                _ => self.alloc_shadowed,
            };
            if shadowed {
                return Err(format!(
                    "a name of the crate may stand before the library in '::{name}'"
                ));
            }
        }
        // In Rust 2015 `::name` is the `name` of the root, which has to
        // exist. So where the root has none, only the crate is meant.
        for name in &editions.rooted {
            if self.binds_here("", name) {
                return Err(editions.rooted(name));
            }
        }
        // A path without `::` starts at the root in Rust 2015. Where the
        // root has no such name, no crate is compiled in that edition.
        for (module, name) in std::mem::take(&mut editions.bare) {
            let here = self.globs.declares(&module, &name) || self.modules.contains(&join(&module, &name));
            let root = self.binds_here("", &name);
            if here && root {
                return Err(editions.bare(&module, &name));
            }
            editions.compare.push((module, name, here, root));
        }
        self.editions = Some(editions);
        Ok(())
    }

    /// The rest of that check, with the glob imports followed.
    pub(super) fn compare_editions(&self) -> Result<()> {
        let Some(editions) = &self.editions else {
            return Ok(());
        };
        // What the root takes from the library by a glob is not listed.
        let unlisted = self.core_globs.contains_key("");
        for name in &editions.rooted {
            if self.aliases.contains_key(name) || unlisted {
                return Err(editions.rooted(name));
            }
        }
        for (module, name, here, root) in &editions.compare {
            if !(*root || self.aliases.contains_key(name) || unlisted) {
                continue;
            }
            // The module has a name of its own, or one it imports,
            // which has to be the one the root has. Without either the
            // name is a crate from Rust 2018 on: one of the build is
            // read as that, and is not what the root has unless the
            // root has it by `extern crate`.
            let same = if *here {
                false
            } else if self.aliases.contains_key(&join(module, name)) {
                matches!((self.resolve(module, name), self.resolve("", name)), (Ok(here), Ok(root)) if here == root)
            } else {
                !self.dependencies.contains_key(name)
                    || (self.aliases.get(name)).is_some_and(|alias| alias.path == format!("@{name}"))
            };
            if !same {
                return Err(editions.bare(module, name));
            }
        }
        Ok(())
    }

    pub(super) fn note_item(
        &mut self,
        module: &str,
        visible: &Visibility,
        mut head: Cursor<'_>,
        body: Option<Cursor<'_>>,
    ) -> Result<()> {
        self.globs.note(module, visible, head, body);
        if head.peek() != "mod" && !self.globs.populated.contains(module) {
            self.globs.populated.insert(module.into());
        }
        self.note_prelude_shadows(module, head, body);
        // no_std crates can import core as std. Any other local binding
        // of std might supply a type named str instead of a module.
        if head
            .t
            .iter()
            .map(|t| t.text)
            .eq(["extern", "crate", "core", "as", "std"])
        {
            self.std_shadowed |= self.dependencies.contains_key("core");
        } else {
            self.std_shadowed |= shadows_root(head, "std");
        }
        // An explicit extern crate also gives a library a name through
        // this module, even when there are no Cargo dependencies.
        if self.dependencies.is_empty() && head.peek() != "extern" {
            return Ok(());
        }
        if head.eat("extern") && head.eat("crate") {
            // A raw alias such as r#core shadows the ordinary name too.
            // Record its spelling just as shadows_root does, without
            // treating a raw identifier as a keyword in other paths.
            fn crate_name<'s>(head: &mut Cursor<'s>) -> Result<&'s str> {
                if let Some(name) = head.peek().strip_prefix("r#")
                    && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                {
                    head.next()?;
                    return Ok(name);
                }
                head.ident()
            }
            let name = crate_name(&mut head)?;
            let local = if head.eat("as") { crate_name(&mut head)? } else { name };
            if local != "_" {
                let key = join(module, local);
                self.local_names.insert(key.clone());
                if self.dependencies.contains_key(name) {
                    let alias = Alias {
                        glob: false,
                        type_only: false,
                        module: String::new(),
                        path: format!("@{name}"),
                    };
                    if self.modules.contains(&key)
                        || Arc::make_mut(&mut self.aliases).insert(key.clone(), alias).is_some()
                    {
                        return Err(format!("ambiguous extern crate '{key}'"));
                    }
                }
            }
        } else if matches!(head.peek(), "mod" | "struct" | "enum" | "type" | "trait" | "union")
            && let Some(token) = head.t.get(1)
        {
            self.local_names
                .insert(join(module, token.text.strip_prefix("r#").unwrap_or(token.text)));
        }
        Ok(())
    }

    fn qualify(&self, module: &str, path: &str, alias: Option<&str>) -> Result<String> {
        if path.starts_with('@') {
            return Ok(path.into());
        }
        let first = path.split("::").next().unwrap();
        if (path.contains("::") || alias.is_some()) && self.dependencies.contains_key(first) {
            let key = join(module, first);
            if !self.local_names.contains(&key) && (!self.is_imported(&key) || alias == Some(&key)) {
                return Ok(format!("@{path}"));
            }
        }
        absolute(module, path)
    }

    pub(super) fn dependency_item(&self, path: &str) -> Result<Option<(&Library, String)>> {
        Ok(self.dependency_library(path)?.map(|(lib, item)| (lib.as_ref(), item)))
    }

    pub(super) fn dependency_library(&self, path: &str) -> Result<Option<(&Arc<Library>, String)>> {
        if !path.starts_with('@') {
            return Ok(None);
        }
        let mut names = self;
        let mut path = path.to_owned();
        for _ in 0..128 {
            let Some((name, item)) = path.strip_prefix('@').and_then(|p| p.split_once("::")) else {
                return Ok(None);
            };
            let lib = names
                .dependencies
                .get(name)
                .and_then(Option::as_ref)
                .ok_or_else(|| format!("unavailable Cargo dependency '{name}'"))?;
            names = &lib.names;
            path = names.resolve("", &format!("crate::{item}"))?;
            if !path.starts_with('@') {
                return Ok(Some((lib, path)));
            }
        }
        Err("Rust dependency re-export limit".into())
    }

    pub(super) fn dependency_function(&self, path: &str) -> Result<Option<Function>> {
        Ok(self
            .dependency_item(path)?
            .and_then(|(lib, item)| lib.functions.get(&item).cloned()))
    }

    /// Resolve an owned record by its defining type id. The caller may
    /// have imported or renamed it through any number of re-exports.
    pub(super) fn dependency_byte_view(&self, ty: super::TypeId) -> Result<String> {
        if !self.resolved_graph {
            return Err("AsRef on a Cargo record needs --cargo-metadata to exclude other implementations".into());
        }
        let (dep, lib) = self
            .dependencies
            .iter()
            .filter_map(|(dep, lib)| Some((dep, lib.as_ref()?)))
            .filter(|(_, lib)| lib.names.types.is_struct(ty))
            .min_by_key(|(dep, _)| *dep)
            .ok_or("missing Cargo record definition")?;
        let names = &lib.names;
        let owner = names.types.paths.get(&ty).ok_or("unknown Cargo record path")?;
        let interface = "core::convert::AsRef<[u8]>";
        let method = names.item_path(Some(ty), Some(interface), "", "as_ref");
        if names.core_shadowed
            || !names.shared_methods.contains(&method)
            || names.associated.unresolved_alias_methods.contains("as_ref")
            || names.method_candidates.contains(&join(owner, "as_ref"))
        {
            return Err(format!("unresolved AsRef<[u8]> for Cargo record '{owner}'"));
        }
        names.lookup.check_byte_view(owner)?;

        let record = format!("@{dep}::{owner}");
        self.check_other_views(ty, &record, &mut HashMap::new(), 0)?;
        Ok(format!("@{dep}::{method}"))
    }

    // Another crate can implement AsRef<Local> for this record only if
    // it can name the record. Include indirect dependencies through which
    // the type may be re-exported. Inspect each crate at most once.
    fn check_other_views(
        &self,
        ty: super::TypeId,
        record: &str,
        seen: &mut HashMap<*const Self, bool>,
        depth: u8,
    ) -> Result<bool> {
        if self.types.is_struct(ty) {
            return Ok(true);
        }
        let key = std::ptr::from_ref(self);
        if let Some(&visible) = seen.get(&key) {
            return Ok(visible);
        }
        if depth == 128 {
            return Err("Rust dependency re-export limit".into());
        }
        let mut visible = false;
        for lib in self.dependencies.values() {
            let lib = lib.as_ref().ok_or("unknown Cargo dependency may implement AsRef")?;
            visible |= lib.names.check_other_views(ty, record, seen, depth + 1)?;
        }
        if visible && self.lookup.foreign_as_ref(record) {
            return Err(format!("ambiguous Rust conversion 'AsRef' for Cargo record '{record}'"));
        }
        seen.insert(key, visible);
        Ok(visible)
    }

    pub(super) fn static_object(&self, path: &str) -> Result<Option<(u32, super::TypeId)>> {
        let result = if let Some((lib, item)) = self.dependency_item(path)? {
            lib.names.statics.get(&item)
        } else {
            self.statics.get(path)
        };
        match result {
            None => Ok(None),
            Some(Ok(Storage::Object(id, ty))) => Ok(Some((*id, *ty))),
            Some(Ok(Storage::Unit)) => Err(format!("access to zero-sized Rust static '{path}'")),
            Some(Err(why)) => Err(format!("Rust static '{path}': {why}")),
        }
    }

    /// Each compile-time call resolves its own nested calls against the
    /// defining crate, including when a dependency re-exports the function.
    pub(super) fn const_function(&self, path: &str) -> Result<Option<(&Names, &super::constant::Function)>> {
        if let Some((lib, item)) = self.dependency_item(path)? {
            return Ok(lib.names.const_functions.get(&item).map(|f| (&lib.names, f)));
        }
        Ok(self.const_functions.get(path).map(|f| (self, f)))
    }

    pub(super) fn const_template(&self, path: &str) -> Result<Option<Arc<super::constant::Template>>> {
        if let Some((lib, item)) = self.dependency_item(path)? {
            return Ok(lib.names.const_templates.get(&item).cloned());
        }
        Ok(self.const_templates.get(path).cloned())
    }

    pub(super) fn constant(&self, path: &str) -> Result<Option<super::constant::Item>> {
        if let Some(item) = self.standard_item(path).and_then(|s| s.strip_prefix("cmp::Ordering::")) {
            let bits = match item {
                "Less" => u64::MAX,
                "Equal" => 0,
                "Greater" => 1,
                _ => return Ok(None),
            };
            return Ok(Some(super::constant::Item::new_scalar(self.types.ordering, bits, true)));
        }
        if let Some((lib, item)) = self.dependency_item(path)? {
            return Ok(lib.names.constants.get(&item).cloned());
        }
        Ok(self.constants.get(path).cloned())
    }

    // The standard FFI aliases use the 32-bit Thumb target's C widths.
    // Plain c_char varies by target even on ARM. Its sign comes from
    // rustc's target specification, independently of any C flags.
    fn ffi_primitive(&self, path: &str) -> Option<&'static str> {
        Some(match self.standard_item(path)? {
            "ffi::c_char" if self.types.arm_eabi => "u8",
            "ffi::c_schar" => "i8",
            "ffi::c_uchar" => "u8",
            "ffi::c_short" => "i16",
            "ffi::c_ushort" => "u16",
            "ffi::c_int" | "ffi::c_long" => "i32",
            "ffi::c_uint" | "ffi::c_ulong" => "u32",
            "ffi::c_longlong" => "i64",
            "ffi::c_ulonglong" => "u64",
            "ffi::c_float" => "f32",
            "ffi::c_double" => "f64",
            _ => return None,
        })
    }

    pub(super) fn record_imports(&self, prog: &super::Program) -> HashSet<super::TypeId> {
        self.dependencies
            .values()
            .flatten()
            .flat_map(|lib| super::types::ffi_records(prog, &lib.names))
            .collect()
    }

    pub(super) fn scalar_type(&self, path: &str) -> Result<Option<super::TypeId>> {
        if let Some(name) = self.ffi_primitive(path) {
            return Ok(primitive(name));
        }
        if self.standard_item(path) == Some("cmp::Ordering") {
            return Ok(Some(self.types.ordering));
        }
        if let Some(ty) = self.standard_item(path).and_then(super::nonzero::path) {
            return Ok(Some(ty));
        }
        if let Some((lib, item)) = self.dependency_item(path)? {
            if let Some(&ty) = lib.names.types.named.get(&item)
                && self.types.imported.contains(&ty)
            {
                return Ok(Some(ty));
            }
            return Ok(lib.names.primitive_names.get(&item).and_then(|name| primitive(name)));
        }
        Ok(self.types.named.get(path).copied())
    }

    /// A standard path may be relative to the current module in our
    /// resolver. Only strip such a prefix when it is a known local module.
    /// Never recognize an arbitrary external path by its suffix.
    fn standard_path<'a>(&self, path: &'a str, root: &str) -> Option<&'a str> {
        let (prefix, item) = path.rsplit_once(root)?;
        (prefix.is_empty() || prefix.strip_suffix("::").is_some_and(|m| self.modules.contains(m))).then_some(item)
    }

    pub(super) fn core_path<'a>(&self, path: &'a str) -> Option<&'a str> {
        if self.core_shadowed {
            return None;
        }
        self.standard_path(path, "core::")
    }

    /// A path of the standard alloc library, which a crate names with
    /// `extern crate alloc;`. That declaration gives the name to the crate
    /// it names already. Anything else that binds it could be another.
    pub(super) fn alloc_path<'a>(&self, path: &'a str) -> Option<&'a str> {
        if self.alloc_shadowed {
            return None;
        }
        self.standard_path(path, "alloc::")
    }

    pub(super) fn standard_item<'a>(&self, path: &'a str) -> Option<&'a str> {
        self.core_path(path).or_else(|| {
            if self.std_shadowed {
                None
            } else {
                self.standard_path(path, "std::")
            }
        })
    }

    // Debug and Hash define only fmt, hash, and hash_slice, none of
    // which are built-ins here. TryFrom and TryInto name the standard
    // conversions themselves. Other traits may supply competing methods.
    pub(super) fn standard_trait(&self, path: &str) -> bool {
        let item = self.standard_item(path);
        matches!(
            item,
            Some(
                "fmt::Debug"
                    | "hash::Hash"
                    | "convert::From"
                    | "convert::Into"
                    | "convert::TryInto"
                    | "convert::TryFrom"
                    | "cmp::PartialEq"
                    | "default::Default"
                    | "cmp::Eq"
                    | "clone::Clone"
                    | "marker::Copy"
            )
        )
    }

    /// std re-exports these core modules. Accept either root only when
    /// it has no competing local declaration, import or dependency.
    pub(super) fn memory_item<'a>(&self, path: &'a str) -> Option<&'a str> {
        let item = self.standard_item(path)?;
        (matches!(item.split("::").next()?, "mem" | "ptr" | "slice")
            || matches!(
                item,
                "ffi::CStr::from_ptr"
                    | "ffi::CStr::as_ptr"
                    | "ffi::CStr::from_bytes_until_nul"
                    | "ffi::CStr::from_bytes_with_nul"
                    | "str::from_utf8"
                    | "str::from_utf8_mut"
                    | "str::from_utf8_unchecked"
                    | "str::from_utf8_unchecked_mut"
            ))
        .then_some(item)
    }

    pub(super) fn cmp_path<'a>(&self, path: &'a str) -> Option<&'a str> {
        let item = self.standard_item(path)?;
        matches!(
            item,
            "cmp::min" | "cmp::max" | "cmp::Ord::min" | "cmp::Ord::max" | "cmp::Ord::clamp"
        )
        .then_some(item)
    }

    fn module_aliases(&self, module: &str) -> impl Iterator<Item = &String> {
        self.aliases_by_module.get(module).into_iter().flatten()
    }

    /// Whether an import of the module may bring this item of the library
    /// into scope, under any name: one that names it, one without a name
    /// of its own, or one that does not resolve.
    pub(super) fn imports_standard(&self, module: &str, item: &str) -> bool {
        self.anonymous_imports.contains_key(module)
            || self.module_aliases(module).any(|name| match self.resolve("", name) {
                Ok(path) => self.standard_item(&path) == Some(item),
                Err(_) => true,
            })
    }

    /// The path that each named import of the module resolves to, with
    /// those of the block being read, `None` for one that does not
    /// resolve. And whether an import of the module binds no name.
    pub(super) fn imported(&self, module: &str) -> (Vec<Option<String>>, bool) {
        let paths = self
            .module_aliases(module)
            .map(|name| self.resolve("", name).ok())
            .chain(self.block.imports.values().cloned().map(Some))
            .collect();
        (paths, self.anonymous_imports.contains_key(module))
    }

    /// Keep the check for possible trait imports except for known items
    /// from the standard library. In particular
    /// a path under core::ptr could itself name a trait (e.g. Pointee).
    pub(super) fn may_import_trait(&self, module: &str) -> bool {
        self.may_import_trait_except(module, |_| false)
    }

    pub(super) fn may_import_trait_except(&self, module: &str, known: impl Fn(&str) -> bool) -> bool {
        self.anonymous_imports.contains_key(module)
            || self.module_aliases(module).any(|name| {
                let Ok(path) = self.resolve("", name) else { return true };
                !self.known_import(&path) && !known(&path)
            })
    }

    // The public modules of core and std named after primitive types
    // coexist with those types. Only the matching name is safe: a
    // renamed module might give usize::MAX a different meaning.
    fn primitive_module<'a>(&self, path: &'a str) -> Option<&'a str> {
        self.standard_item(path)
            .filter(|&name| name != "bool" && primitive_name(name))
    }

    fn integer_module<'a>(&self, path: &'a str) -> Option<&'a str> {
        self.primitive_module(path)
            .filter(|&name| !matches!(name, "str" | "char" | "f32" | "f64"))
    }

    pub(super) fn integer_limit(&self, path: &str) -> Option<(super::TypeId, &'static str)> {
        // A re-export can also rename the bound. Check the standard
        // library root in the crate that named it.
        if let Some((lib, item)) = self.dependency_item(path).ok()? {
            return lib.names.integer_limit(&item);
        }
        let (base, item) = path.rsplit_once("::")?;
        let limit = match item {
            "MIN" => "MIN",
            "MAX" => "MAX",
            _ => return None,
        };
        let name = self.integer_module(base)?;
        let ty = primitive(name).or_else(|| self.types.wide_type(name))?;
        Some((ty, limit))
    }

    fn check_primitive_import(&self, name: &str, path: &str) -> Result<()> {
        if !primitive_name(name) {
            return Ok(());
        }
        let same = match self.dependency_item(path)? {
            Some((lib, item)) => lib.names.primitive_module(&item) == Some(name),
            None => self.primitive_module(path) == Some(name),
        };
        if !same {
            return Err(format!("import may shadow the primitive type '{name}'"));
        }
        Ok(())
    }

    pub(super) fn spin_loop(&self, path: &str) -> bool {
        if let Ok(Some((lib, item))) = self.dependency_item(path) {
            return lib.names.spin_loop(&item);
        }
        matches!(
            self.standard_item(path),
            Some("hint::spin_loop" | "sync::atomic::spin_loop_hint")
        )
    }

    pub(super) fn known_import(&self, path: &str) -> bool {
        if self.primitive_module(path).is_some()
            || self.integer_limit(path).is_some()
            || self.types.named.contains_key(path)
            || self.constants.get(path).is_some_and(|c| {
                path.rsplit_once("::")
                    .is_some_and(|(owner, _)| self.types.named.get(owner) == Some(&c.ty))
            })
            || self.types.aliases.contains_key(path)
            || self.standard_trait(path)
            || self
                .standard_item(path)
                .and_then(|s| s.strip_prefix("hint::"))
                .is_some_and(|name| HINT_FUNCTIONS.contains(&name))
            || super::operators::import(self, path).is_some()
            || self.standard_item(path).and_then(super::nonzero::path).is_some()
            || matches!(
                self.standard_item(path),
                Some(
                    "ffi::CStr"
                        | "hint"
                        | "hint::Locality"
                        | "sync::atomic::spin_loop_hint"
                        | "cmp"
                        | "cmp::min"
                        | "cmp::max"
                        | "cmp::Ord"
                        | "cmp::PartialOrd"
                        | "cmp::Ordering"
                        | "cmp::Ordering::Less"
                        | "cmp::Ordering::Equal"
                        | "cmp::Ordering::Greater"
                        | "num"
                        | "num::NonZero"
                        | "option::Option"
                        | "option::Option::Some"
                        | "option::Option::None"
                        | "result::Result"
                        | "result::Result::Ok"
                        | "result::Result::Err"
                        | "future"
                        | "future::Future"
                        | "future::ready"
                        | "future::pending"
                        | "future::poll_fn"
                        | "pin"
                        | "pin::Pin"
                        | "pin::pin"
                        | "task"
                        | "task::Context"
                        | "task::Waker"
                        | "task::ready"
                        | "task::Poll"
                        | "task::Poll::Ready"
                        | "task::Poll::Pending"
                )
            )
        {
            return true;
        }
        matches!(
            self.core_path(path).or_else(|| self.memory_item(path)),
            Some(
                "ptr"
                    | "str::Utf8Error"
                    | "str::from_utf8"
                    | "str::from_utf8_mut"
                    | "str::from_utf8_unchecked"
                    | "str::from_utf8_unchecked_mut"
                    | "slice::from_ref"
                    | "slice::from_mut"
                    | "slice"
                    | "mem"
                    | "arch"
                    | "arch::asm"
                    | "arch::naked_asm"
                    | "mem::drop"
                    | "mem::forget"
                    | "mem::offset_of"
                    | "mem::size_of"
                    | "mem::size_of_val"
                    | "mem::align_of"
                    | "mem::align_of_val"
                    | "mem::transmute"
                    | "mem::transmute_copy"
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
                    | "ptr::NonNull"
                    | "ptr::from_ref"
                    | "ptr::from_mut"
                    | "ptr::null"
                    | "ptr::null_mut"
                    | "ptr::eq"
                    | "ptr::addr_eq"
                    | "ptr::addr_of"
                    | "ptr::addr_of_mut"
                    | "ptr::with_exposed_provenance"
                    | "ptr::with_exposed_provenance_mut"
                    | "ptr::without_provenance"
                    | "ptr::without_provenance_mut"
            )
        )
    }

    /// Whether a named import or a #[macro_use] crate may bind this name
    /// before the standard prelude does. Only libraries that were read can
    /// be imported with #[macro_use], and a glob admits known items only.
    pub(super) fn may_import_macro(&self, name: &str) -> bool {
        self.aliases.keys().any(|key| key.rsplit("::").next() == Some(name))
            || self
                .dependencies
                .values()
                .flatten()
                .any(|lib| lib.macros.contains_key(name) || lib.exports.root_may_have(name))
    }

    /// Whether an import of any module, named or by glob, binds this name
    /// as an item or as a macro.
    pub(super) fn binds(&self, name: &str) -> bool {
        self.aliases.keys().any(|key| key.rsplit("::").next() == Some(name)) || self.binds_macro(name)
    }

    pub(super) fn has_imports(&self) -> bool {
        !self.anonymous_imports.is_empty() || !self.aliases.is_empty() || !self.block.imports.is_empty()
    }

    pub(super) fn primitive_name<'a>(&'a self, module: &str, name: &'a str) -> Option<&'a str> {
        if primitive(name).is_some() {
            return Some(name);
        }
        let path = self.resolve(module, name).ok()?;
        let path = self
            .associated_path(module, name, path, super::associated::Kind::Type)
            .ok()?;
        if let Some((lib, item)) = self.dependency_item(&path).ok()? {
            return lib.names.primitive_names.get(&item).map(String::as_str);
        }
        self.ffi_primitive(&path)
            .or_else(|| self.primitive_names.get(&path).map(String::as_str))
    }

    pub(super) fn add_module(&mut self, path: &str) -> Result<()> {
        // A named import may be a value. Check that once the target
        // declarations have been read, in either source order.
        if self.aliases.contains_key(path) && !self.globs.named.contains_key(path)
            || !Arc::make_mut(&mut self.modules).insert(path.into())
        {
            return Err(format!("ambiguous Rust module '{path}'"));
        }
        Ok(())
    }

    pub(super) fn is_module(&self, module: &str, name: &str) -> bool {
        self.modules.contains(&join(module, name))
            || name == "bool"
                && self
                    .resolve_module(module, name)
                    .is_ok_and(|path| self.modules.contains(&path))
    }

    // A binding in a refutable pattern may instead designate a constant.
    // Keep names even when we could not evaluate the definition.
    pub(super) fn may_be_pattern(&self, module: &str, name: &str) -> bool {
        let path = join(module, super::macros::spelling(name));
        self.is_imported(&path)
            || self.const_names.contains(&path)
            || self.block.constants.contains_key(super::macros::spelling(name))
    }

    // Implicit method lookup can only select a trait in scope. An alias
    // in a different module does not bring the trait into this scope.
    pub(super) fn visible_trait(&self, module: &str, definition: &str) -> bool {
        let definition = super::methods::base(definition);
        (super::derive::standard(definition) || super::methods::slice_conversion(definition)) && !self.core_shadowed
            || definition.rsplit_once("::").map_or("", |(m, _)| m) == module
            || self
                .block
                .imports
                .values()
                .any(|path| super::operators::import(self, path).is_some_and(|op| op.interface == definition))
            || self.module_aliases(module).any(|alias| {
                self.resolve("", alias).is_ok_and(|path| {
                    path == definition
                        || super::operators::import(self, &path).is_some_and(|op| op.interface == definition)
                })
            })
    }

    pub(super) fn is_imported(&self, path: &str) -> bool {
        self.aliases.contains_key(path) || self.block.imports.contains_key(path)
    }

    /// The name a path starts in once the named imports of the module are
    /// followed: a crate, or `crate`, `self` or `super`. None for a bare
    /// name that no import of the module binds. For a message only, where
    /// the path did not resolve to something that is read.
    pub(super) fn path_root(&self, module: &str, path: &str) -> Option<String> {
        let mut module = module.to_owned();
        let mut path = path.to_owned();
        let mut imported = false;
        for _ in 0..32 {
            let first = path.split("::").next().unwrap_or_default();
            let Some(alias) = self.aliases.get(&join(&module, first)) else {
                break;
            };
            imported = true;
            if alias.path.starts_with('@') {
                path.clone_from(&alias.path);
                break;
            }
            path = format!("{}{}", alias.path, &path[first.len()..]);
            module.clone_from(&alias.module);
        }
        let (first, rest) = path.split_once("::").unwrap_or((&path, ""));
        (imported || !rest.is_empty()).then(|| first.trim_start_matches('@').to_owned())
    }

    /// Whether the library of a dependency of this name was read.
    pub(super) fn dependency_read(&self, name: &str) -> bool {
        self.dependencies.get(name).is_some_and(Option::is_some)
    }

    /// Substitute aliases one segment at a time. Re-exports work across
    /// modules without granting a name visibility in every module.
    pub(super) fn resolve(&self, module: &str, path: &str) -> Result<String> {
        self.resolve_until(module, path, &|_| false)
    }

    /// A glob takes its names from the module, even where the same
    /// spelling also names a function.
    fn resolve_module(&self, module: &str, path: &str) -> Result<String> {
        self.resolve_path(module, path, true, &|_| false)
    }

    /// A use of a textual macro introduces a path in the macro namespace.
    /// Its last segment names that definition, even when the use looks
    /// like a self-reference in the ordinary item namespace.
    pub(super) fn resolve_until(&self, module: &str, path: &str, terminal: &dyn Fn(&str) -> bool) -> Result<String> {
        self.resolve_path(module, path, false, terminal)
    }

    fn resolve_path(
        &self,
        module: &str,
        path: &str,
        module_only: bool,
        terminal: &dyn Fn(&str) -> bool,
    ) -> Result<String> {
        // A block import applies only to a bare first segment. A path
        // through crate, self or super still names the module item.
        let first = path.split("::").next().unwrap();
        // Resolving bare core in module m prefixes it with m, just as
        // writing m::core at the root does. Only the latter requires
        // m to bind core. Keep that distinction through aliases.
        let library = |first: &str| match first {
            "core" => !self.core_shadowed,
            "std" => !self.std_shadowed,
            _ => false,
        };
        let mut bare_library = library(first);
        let mut full = if !self.block.imports.is_empty()
            && let Some(target) = self.block.imports.get(&join(module, first))
        {
            bare_library = self.standard_item(target).is_some();
            format!("{}{}", target, &path[first.len()..])
        } else if let Some(ty) = self.current_impl
            && (path == "Self" || path.starts_with("Self::"))
        {
            format!("{}{}", self.types.paths[&ty], &path[4..])
        } else {
            self.qualify(module, path, None)?
        };
        let mut followed = HashSet::new();
        let mut type_only = module_only;
        loop {
            let mut prefix = String::new();
            let mut next = None;
            for segment in full.split("::") {
                if !prefix.is_empty() {
                    prefix.push_str("::");
                }
                prefix.push_str(segment);
                // Generated variant and FFI paths can name the library
                // through a module only if it imported the library. In
                // Rust 2015 the root can have an implicit extern crate.
                // Standard globs (hint, Ordering and integer modules)
                // build their own absolute paths after resolution.
                if !bare_library
                    && matches!(segment, "core" | "std")
                    && (prefix != segment || self.edition.krate != Some(2015))
                    && !self.local_names.contains(&prefix)
                    && let Some(rest) = full[prefix.len()..].strip_prefix("::")
                    && matches!(rest.split("::").next(), Some("option" | "result" | "ffi"))
                    && self.standard_item(&full) == Some(rest)
                {
                    return Err(format!("unresolved Rust library path '{prefix}'"));
                }
                if let Some(alias) = self.aliases.get(&prefix) {
                    // A module and an imported value can share a name.
                    // Only the last segment can refer to the value.
                    if prefix != full {
                        if self.modules.contains(&prefix) {
                            continue;
                        }
                    } else {
                        if terminal(&prefix) || type_only && self.modules.contains(&prefix) {
                            return Ok(full);
                        }
                        type_only |= alias.type_only;
                    }
                    if !followed.insert(prefix.clone()) {
                        return Err(format!("cyclic Rust import of '{prefix}'"));
                    }
                    let target = self.qualify(&alias.module, &alias.path, Some(&prefix))?;
                    bare_library = library(alias.path.split("::").next().unwrap());
                    next = Some(match full[prefix.len()..].strip_prefix("::") {
                        Some(rest) => join(&target, rest),
                        None => target,
                    });
                    break;
                }
                if let Some(rest) = self.core_reexport(&prefix) {
                    bare_library = true;
                    next = Some(format!("core::{rest}{}", &full[prefix.len()..]));
                    break;
                }
            }
            match next {
                Some(name) => full = name,
                None => {
                    // A dependency path is looked up again by the caller.
                    // Do not let that lookup recover a function excluded
                    // by a grouped `self` import.
                    if type_only
                        && !module_only
                        && full.starts_with('@')
                        && let Some((lib, item)) = self.dependency_module(&full)
                        && lib.names.modules.contains(&item)
                        && lib.names.aliases.contains_key(&item)
                    {
                        return Err(format!("Rust import of '{path}' binds only a module"));
                    }
                    if let Some((base, name)) = full.rsplit_once("::")
                        && let Some(ty) = self.types.named.get(base).or_else(|| self.types.markers.get(base))
                        && let Some(original) = self.types.paths.get(ty)
                    {
                        return Ok(join(original, name));
                    }
                    return Ok(full);
                }
            }
        }
    }

    /// The name a path reaches through a module that re-exports the root of
    /// core, when the module has no item, import or macro of that name: by
    /// elimination the glob supplies it. The path is that of the core item.
    fn core_reexport<'a>(&self, prefix: &'a str) -> Option<&'a str> {
        if self.core_globs.is_empty() {
            return None;
        }
        let (module, name) = prefix.rsplit_once("::")?;
        let declared = self.core_globs.get(module)?;
        (!declared.contains(name.strip_prefix("r#").unwrap_or(name)) && self.macro_binding(prefix).is_none())
            .then_some(name)
    }

    fn import_anonymous(&mut self, module: &str, visible: &Visibility) {
        let scope = self
            .anonymous_imports
            .entry(module.into())
            .or_insert_with(|| visible.clone());
        if visible < scope {
            scope.clone_from(visible);
        }
    }

    /// Leading, unconditional imports of a function body. Only a
    /// crate-rooted import has a target independent of the other names
    /// in the block. Resolve a qualified macro through that module path
    /// before expansion, then validate it against the final crate.
    pub(super) fn leading_imports(mut body: Cursor<'_>) -> Result<HashMap<String, String>> {
        let mut names = Self::default();
        while body.eat("use") {
            names.import("", &Visibility::Local(String::new()), &mut body)?;
        }
        Ok(Arc::unwrap_or_clone(names.aliases)
            .into_iter()
            .filter(|(_, alias)| alias.path.starts_with("crate::"))
            .map(|(name, alias)| (name, alias.path))
            .collect())
    }

    /// Parse a use tree including nested groups, self and renaming.
    /// Never ignore a glob that might introduce a shadowing type.
    pub(super) fn import(&mut self, module: &str, visible: &Visibility, c: &mut Cursor<'_>) -> Result<()> {
        self.use_tree(module, visible, c, "", false, 0)?;
        c.expect(";")
    }

    /// `root` says that the path so far starts at the root of the crate
    /// and not in this module.
    fn use_tree(
        &mut self,
        module: &str,
        visible: &Visibility,
        c: &mut Cursor<'_>,
        start: &str,
        mut root: bool,
        depth: usize,
    ) -> Result<()> {
        if depth > 48 {
            return Err("Rust use nesting limit".into());
        }
        let mut path = start.to_owned();
        // `::name` at the head of the declaration.
        let rooted = depth == 0 && c.eat("::");
        if rooted && c.peek() == "{" {
            return Err("unsupported Rust import '::{'".into());
        }
        let mut type_only = false;
        let leaf = loop {
            if c.peek() == "{" {
                let mut group = c.group("{")?;
                while !group.t.is_empty() {
                    self.use_tree(module, visible, &mut group, &path, root, depth + 1)?;
                    if !group.eat(",") {
                        group.done()?;
                    }
                }
                return Ok(());
            }
            if c.eat("*") {
                if path.is_empty() {
                    return Err("missing Rust glob import path".into());
                }
                // The names are bound in this module, wherever the path starts.
                if root && !module.is_empty() {
                    path = format!("crate::{path}");
                }
                self.globs.pending.push((module.into(), path, visible.clone()));
                return Ok(());
            }
            let next = c.ident()?;
            if next == "self" && !path.is_empty() {
                type_only = true;
                break path.rsplit("::").next().unwrap();
            }
            if path.is_empty() {
                (path, root) = match self.first_segment(module, next, rooted)? {
                    Start::Here => (next.to_owned(), false),
                    Start::Root => (next.to_owned(), true),
                    Start::Crate => (format!("@{next}"), false),
                };
            } else {
                path = join(&path, next);
            }
            if !c.eat("::") {
                break next;
            }
        };
        // The module the path is resolved from.
        let base = if root { "" } else { module };
        let local = if c.eat("as") { c.ident()? } else { leaf };
        // A bare first segment is looked up in the scope of this module.
        if !root && !matches!(path.split("::").next(), Some("crate" | "self" | "super")) {
            self.globs.populated.insert(module.into());
        }
        if local == "_" {
            self.import_anonymous(module, visible);
            return Ok(());
        }
        // `use core;` and `use core::{self, fmt};` give the name to the
        // crate it names already, here and where a glob takes it: nothing
        // is declared. Anything else that binds the name, in this module
        // or elsewhere, marks the library as shadowed on its own.
        if path == local && matches!(local, "core" | "std") {
            if !self.dependencies.contains_key(local) {
                self.local_names.insert(join(module, local));
            }
            return Ok(());
        }
        self.core_shadowed |= local == "core";
        self.std_shadowed |= local == "std";
        self.alloc_shadowed |= local == "alloc";
        let key = join(module, local);
        self.globs.named.insert(key.clone(), visible.clone());
        // Check invalid super paths even if the import is never used.
        absolute(base, &path)?;
        let alias = Alias {
            glob: false,
            type_only,
            module: base.to_owned(),
            path,
        };
        if Arc::make_mut(&mut self.aliases).insert(key.clone(), alias).is_some() {
            return Err(format!("ambiguous Rust import '{key}'"));
        }
        Ok(())
    }
}
