//! A macro invoked by path uses the module's imports, even those after
//! the call. Index declarations in the selected source files first, then
//! validate every path against the final imports after item expansion.

use super::*;
use crate::rust::{Cursor, Libraries, modules::Names};

#[derive(Default)]
pub(super) struct Paths<'s> {
    names: Names,
    pub(super) local: HashMap<String, Definition<'s>>,
    deps: HashMap<String, &'s modules::Library>,
}

#[derive(Default)]
pub(in crate::rust) struct Calls(HashMap<(String, String), String>);

impl Calls {
    pub(in crate::rust) fn extend(&mut self, calls: Self) {
        self.0.extend(calls.0);
    }

    pub(in crate::rust) fn validate(&self, names: &Names) -> Result<()> {
        for ((module, path), expected) in &self.0 {
            if names.resolve(module, path)? != *expected {
                return Err(format!("item expansion changed the Rust macro path '{path}'"));
            }
        }
        Ok(())
    }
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
        if paths.deps.is_empty() && !tokens.iter().flatten().any(|t| t.text == "macro_export") {
            return Ok(paths);
        }
        paths.names.attach(opts, libraries, tokens)?;
        // A macro forwarded by a dependency can refer to a macro of
        // its own crate. Only the exporter can generate this prefix.
        for lib in libraries.values().filter(|lib| !lib.macros.is_empty()) {
            paths.deps.insert(format!("${}", lib.macro_root), lib);
        }
        for (file, tokens) in files.iter().zip(tokens) {
            paths.index(&file.module, cursor(tokens), 0)?;
        }
        Ok(paths)
    }

    fn index(&mut self, module: &str, mut src: Tokens<'_, 's>, depth: usize) -> Result<()> {
        if depth > 48 {
            return Err("Rust module nesting limit".into());
        }
        while !src.t.is_empty() {
            let mut exported = false;
            let mut uncertain = false;
            while src.eat("#") {
                src.eat("!");
                let attr = src.group("[")?;
                exported |= attr.peek() == "macro_export";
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
                self.names.import(module, &visible, &mut head)?;
                src.t = &src.t[src.t.len() - head.t.len()..];
                continue;
            }
            src.t = &src.t[src.t.len() - head.t.len()..];
            if exported && src.eat("macro_rules") {
                src.expect("!")?;
                let name = src.ident()?;
                let group = src.group(src.peek())?;
                let def = Definition {
                    name,
                    imported: false,
                    body: group.t.into(),
                };
                if self.local.insert(name.to_owned(), def).is_some() {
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

    pub(super) fn empty(&self) -> bool {
        self.local.is_empty() && self.deps.is_empty()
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
        let target = self.names.resolve(module, path)?;
        let def = if let Some((dep, item)) = target.strip_prefix('@').and_then(|p| p.split_once("::")) {
            let Some((name, body)) = self.deps.get(dep).and_then(|lib| lib.macros.get_key_value(item)) else {
                return Ok(None);
            };
            *remaining = remaining.checked_sub(body.len()).ok_or("Rust macro import limit")?;
            Definition {
                name,
                imported: false,
                body: external::tokens(body),
            }
        } else if let Some(def) = self.local.get(&target) {
            def.clone()
        } else {
            return Ok(None);
        };
        calls.0.insert((module.into(), path.into()), target);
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
