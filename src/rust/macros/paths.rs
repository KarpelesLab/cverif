//! A macro invoked by path uses the module's imports, even those after
//! the call. Index declarations in the selected source files first, then
//! validate every path against the final imports after item expansion.

use super::*;
use crate::rust::{Cursor, Libraries, modules::Names};

#[derive(Default)]
pub(super) struct Paths<'s> {
    names: Names,
    pub(super) local: HashMap<String, Definition<'s>>,
    private: HashMap<String, (Definition<'s>, modules::Visibility)>,
    deps: HashMap<String, &'s modules::Library>,
}

#[derive(Default)]
pub(in crate::rust) struct Calls {
    resolved: HashMap<(String, String), String>,
    pub(super) prelude: HashMap<(String, String), Arc<[String]>>,
    pub(in crate::rust) private: HashSet<String>,
    // A bare pub use of an exported macro in its textual scope. The
    // path in its module and the root export carry the same definition.
    textual_exports: HashMap<String, String>,
    pub(in crate::rust) exported: HashSet<String>,
    /// The crate imports the macros of the standard alloc library.
    pub(in crate::rust) standard_alloc: bool,
    /// A macro definition has the attribute `rustfmt::skip`.
    pub(in crate::rust) formatting: bool,
    /// A file was read for the standard `include!`.
    pub(super) included: bool,
    /// The crate exports a macro under a name `include!` is written with.
    pub(super) include_shadow: bool,
    /// A `compile_error!` under a condition that is not decided was read
    /// as the standard one, which no build with an object went through.
    pub(super) unbuilt: bool,
    /// The crate defines a macro named `compile_error`.
    pub(super) error_shadow: bool,
    /// A macro of a crate of another edition was expanded in the crate,
    /// or one of a crate whose edition is not known.
    pub(in crate::rust) mixed: bool,
    /// Modules with a use tree that came from an expansion.
    pub(in crate::rust) generated_imports: HashSet<String>,
}

impl Calls {
    pub(in crate::rust) fn extend(&mut self, calls: Self) {
        self.resolved.extend(calls.resolved);
        self.prelude.extend(calls.prelude);
        self.private.extend(calls.private);
        self.textual_exports.extend(calls.textual_exports);
        self.exported.extend(calls.exported);
        self.standard_alloc |= calls.standard_alloc;
        self.formatting |= calls.formatting;
        self.included |= calls.included;
        self.include_shadow |= calls.include_shadow;
        self.unbuilt |= calls.unbuilt;
        self.error_shadow |= calls.error_shadow;
        self.mixed |= calls.mixed;
        self.generated_imports.extend(calls.generated_imports);
    }

    pub(in crate::rust) fn reexport(&self, macros: &mut Exports) -> Result<()> {
        for (alias, name) in &self.textual_exports {
            let body = macros
                .get(name)
                .ok_or_else(|| format!("missing Rust macro export '{name}'"))?
                .clone();
            if macros.insert(alias.clone(), body).is_some() {
                return Err(format!("ambiguous Rust macro re-export '{alias}'"));
            }
        }
        Ok(())
    }

    pub(in crate::rust) fn validate(&self, names: &Names) -> Result<()> {
        // The standard `include!`, `concat!` and `env!` come last in the
        // lookup of their names. With all imports known, none may bind one.
        if self.included && (self.include_shadow || ["include", "concat", "env"].iter().any(|name| names.binds(name))) {
            return Err("an import or an exported macro may shadow include!, concat! or env!".into());
        }
        // The same for the `compile_error!` that was taken for the standard
        // one: a macro of the crate or an import under that name could be
        // the one meant, and that one writes items.
        if self.unbuilt && (self.error_shadow || names.binds("compile_error")) {
            return Err("a macro of the crate or an import may shadow compile_error!".into());
        }
        for (key, origin) in &self.prelude {
            let (module, name) = key;
            if !names.prelude_compatible(module, name, origin, self.resolved.contains_key(key)) {
                return Err(format!("ambiguous Rust external macro import '{name}'"));
            }
        }
        for ((module, path), expected) in &self.resolved {
            if names.resolve_macro(module, path)? != *expected {
                return Err(format!("item expansion changed the Rust macro path '{path}'"));
            }
        }
        Ok(())
    }
}

// Only a bare name in a use declaration can name a textual definition.
// A self:: prefix already requires a path-based binding.
fn bare_imports<'s>(mut head: Tokens<'_, 's>) -> Result<Vec<(&'s str, &'s str)>> {
    let mut imports = Vec::new();
    if head.peek() == "::" {
        return Ok(imports);
    }
    // Descend through unqualified groups. A group after a path prefix
    // belongs entirely to that path, so skip its balanced tokens.
    while !matches!(head.peek(), "" | ";") {
        if head.eat("{") || head.eat("}") || head.eat(",") {
            continue;
        }
        let name = head.ident()?;
        let alias = if head.eat("as") { head.ident()? } else { name };
        if alias != "_" && matches!(head.peek(), "" | ";" | "," | "}") {
            imports.push((name, alias));
        }
        while !matches!(head.peek(), "" | ";" | "," | "}") {
            if opening(head.peek()) {
                head.group(head.peek())?;
            } else {
                head.next()?;
            }
        }
    }
    Ok(imports)
}

impl<'s> Paths<'s> {
    pub(super) fn new(
        files: &[super::super::files::Source],
        tokens: &[Vec<Token<'s>>],
        opts: &Options,
        libraries: &'s Libraries,
    ) -> Result<Self> {
        let mut paths = Self::default();
        for (alias, root) in &opts.dependencies {
            if let Some(lib) = libraries.get(root)
                && !lib.macros.is_empty()
            {
                paths.deps.insert(alias.clone(), lib);
            }
        }
        if paths.deps.is_empty() && !tokens.iter().flatten().any(|t| t.text == "macro_rules") {
            return Ok(paths);
        }
        // Nothing is expanded yet: every token is of the crate's own text.
        paths.names.attach(
            opts,
            super::cfg::Edition::new(opts.edition, false),
            libraries,
            tokens,
            HashSet::new(),
        )?;
        // A macro forwarded by a dependency can refer to a macro of
        // its own crate. Only the exporter can generate this prefix.
        for lib in libraries.values().filter(|lib| !lib.macros.is_empty()) {
            paths.deps.insert(format!("${}", lib.macro_root), lib);
        }
        for (file, tokens) in files.iter().zip(tokens) {
            // A module that an attribute leaves out is not indexed, in a
            // file of its own as where it is written inline.
            if file.left_out().is_none() {
                paths.index(&file.module, cursor(tokens), 0)?;
            }
        }
        if !paths.empty() {
            paths.names.finish_imports(
                modules::ImportPass::MacroIndex,
                &paths.local.keys().cloned().collect(),
                &paths.private.keys().cloned().collect(),
            )?;
        }
        Ok(paths)
    }

    fn index(&mut self, module: &str, mut src: Tokens<'_, 's>, depth: usize) -> Result<()> {
        if depth > 48 {
            return Err("Rust module nesting limit".into());
        }
        let mut textual = HashMap::<&str, Definition<'s>>::new();
        while !src.t.is_empty() {
            let mut exported = false;
            let mut local_inner = false;
            let mut uncertain = false;
            while src.eat("#") {
                src.eat("!");
                let attr = src.group("[")?;
                exported |= attr.peek() == "macro_export";
                local_inner |= attr.peek() == "macro_export" && attr.t.iter().any(|t| t.text == "local_inner_macros");
                uncertain |= matches!(
                    attr.peek(),
                    "cfg" | "cfg_attr" | "test" | "target_feature" | "panic_handler"
                );
            }
            if src.t.is_empty() {
                break;
            }
            let mut head = Cursor::new(src.t, src.file);
            let visible = modules::visibility(&mut head, module)?;
            if head.eat("use") {
                for (name, alias) in bare_imports(head)? {
                    if let Some(def) = textual.get(name)
                        && (visible != modules::Visibility::Public
                            || self.local.get(name).is_some_and(|d| std::ptr::eq(d.name, def.name)))
                    {
                        self.private
                            .insert(modules::join(module, alias), (def.clone(), visible.clone()));
                    }
                }
                self.names.import(module, &visible, &mut head)?;
                src.t = &src.t[src.t.len() - head.t.len()..];
                continue;
            }
            src.t = &src.t[src.t.len() - head.t.len()..];
            if src.t.get(1).is_some_and(|t| t.text == "!") && src.eat("macro_rules") {
                src.expect("!")?;
                let name = src.ident()?;
                let group = src.group(src.peek())?;
                let def = Definition {
                    name,
                    prelude: None,
                    opaque: false,
                    home: local_inner.then_some("crate"),
                    site: Site::Module,
                    foreign: None,
                    body: group.t.into(),
                };
                textual.insert(name, def.clone());
                if exported && self.local.insert(name.to_owned(), def).is_some() {
                    return Err(format!("duplicate exported Rust macro '{name}'"));
                }
                continue;
            }
            let (mut head, body) = src.item()?;
            self.names.note_item(module, &visible, head, body)?;
            if head.eat("mod") && !uncertain {
                let child = modules::join(module, head.ident()?);
                self.names.add_module(&child)?;
                if let Some(body) = body {
                    self.index(&child, body, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    /// The name a path starts in, once the imports that are indexed
    /// are followed: for a message.
    pub(super) fn root(&self, module: &str, path: &str) -> Option<String> {
        self.names.path_root(module, path)
    }

    pub(super) fn empty(&self) -> bool {
        self.local.is_empty() && self.private.is_empty() && self.deps.is_empty()
    }

    /// Confirm the indexed binding at the declaration, after expanding
    /// preceding items. A generated definition or #[macro_use] can shadow
    /// it. Compare the original token in the frozen source, since a later
    /// definition can have exactly the same spelling.
    pub(super) fn check_import(
        &self,
        calls: &mut Calls,
        module: &str,
        head: Tokens<'_, 's>,
        defs: &Scope<'s>,
    ) -> Result<()> {
        for (name, alias) in bare_imports(head)? {
            let key = modules::join(module, alias);
            let actual = defs.iter().rev().find(|d| d.prelude.is_none() && d.name == name);
            if let Some((def, visible)) = self.private.get(&key) {
                if !actual.is_some_and(|d| std::ptr::eq(d.name, def.name)) {
                    return Err(format!("item expansion changed the Rust macro import '{key}'"));
                }
                if *visible == modules::Visibility::Public {
                    calls.textual_exports.insert(key.clone(), name.into());
                }
                calls.private.insert(key);
            } else if let Some(actual) = actual
                && !self.local.get(name).is_some_and(|d| std::ptr::eq(d.name, actual.name))
            {
                return Err(format!("unresolved textual Rust macro import '{key}'"));
            }
        }
        Ok(())
    }

    pub(super) fn definition(
        &self,
        calls: &mut Calls,
        module: &str,
        path: &str,
        remaining: &mut usize,
    ) -> Result<Option<Definition<'s>>> {
        if self.empty() {
            return Ok(None);
        }
        let target = self.names.resolve_macro(module, path)?;
        let def = if let Some((dep, item)) = target.strip_prefix('@').and_then(|p| p.split_once("::")) {
            let Some(lib) = self.deps.get(dep) else {
                return Ok(None);
            };
            let Some((name, body)) = lib.macros.get_key_value(item) else {
                return Ok(None);
            };
            *remaining = remaining.checked_sub(body.len()).ok_or("Rust macro import limit")?;
            let (home, body) = external::imported(body);
            Definition {
                name,
                prelude: None,
                opaque: false,
                home,
                site: Site::Module,
                foreign: Some(lib.edition().tokens),
                body,
            }
        } else if let Some((def, visible)) = self.private.get(&target) {
            if !visible.contains(module) {
                return Err(format!("private Rust macro '{path}'"));
            }
            def.clone()
        } else if let Some(def) = self.local.get(&target) {
            def.clone()
        } else {
            return Ok(None);
        };
        calls.resolved.insert((module.into(), path.into()), target);
        Ok(Some(def))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust::{files, lex};
    use std::path::Path;

    #[test]
    fn preserve_unresolved_expression_macro_paths_and_arguments() {
        let body = "use core::pin::pin; fn f() { pin!(a()); core::pin::pin!(b()); }";
        let src = format!("#[macro_export] macro_rules! other {{ () => {{ 0 }} }} {body}");
        let files = [files::Source::root(Path::new("app.rs"), &src)];
        let libraries = Libraries::new();
        let (tokens, _, _) = files::tokens(&files, &Options::default(), &libraries).unwrap();
        assert!(
            tokens[0]
                .iter()
                .map(|t| t.text)
                .eq(lex::lex(body).unwrap().iter().map(|t| t.text))
        );
    }
}
