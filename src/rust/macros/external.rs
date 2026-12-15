//! Legacy macro_use imports come from the source crate selected by
//! Cargo's dependency graph. Preserve $crate across public re-exports.

use super::*;

impl<'s> Expander<'_, 's> {
    pub(super) fn export(&mut self, name: &str, mut group: Tokens<'_, 's>, index: usize) -> Result<()> {
        // A module left out of the index by an unresolved cfg must
        // never contribute a macro to a dependent crate.
        if !self.sources.paths.local.contains_key(name) {
            return Err(format!("unresolved Rust macro export '{name}'"));
        }
        if group.t.iter().any(|t| t.fragment.is_some() || t.local.is_some()) {
            return Err("generated exported Rust macro requires foreign hygiene".into());
        }
        let mut body = Vec::new();
        while !group.t.is_empty() {
            let text = group.next()?;
            if text == "$" && group.eat("crate") {
                // This private root is only meaningful in this assembly.
                // The library table grows once per successful Cargo unit.
                body.push(format!("@${index}"));
            } else {
                body.push(text.to_owned());
            }
        }
        if self.exports.insert(name.to_owned(), body.into()).is_some() {
            return Err(format!("duplicate exported Rust macro '{name}'"));
        }
        Ok(())
    }

    // A named import or glob can take precedence over the external macro
    // prelude, even if declared after a call in the same module.
    pub(super) fn check_imports(&self) -> Result<()> {
        for (module, name) in &self.imported_calls {
            if self
                .imports
                .get(module)
                .is_some_and(|i| i.contains("*") || i.contains(name))
            {
                return Err(format!("ambiguous Rust external macro import '{name}'"));
            }
        }
        Ok(())
    }

    pub(super) fn import_crate(&mut self, mut head: Tokens<'_, 's>, selected: Option<&[&str]>) -> Result<()> {
        head.expect("extern")?;
        head.expect("crate")?;
        let name = head.ident()?;
        if head.eat("as") {
            head.ident()?;
        }
        head.done()?;
        let path = self
            .opts
            .dependencies
            .get(name)
            .ok_or_else(|| format!("unknown Rust macro dependency '{name}'"))?;
        let Some(libraries) = self.sources.libraries else {
            // Carry the pending import into external child files during
            // discovery. The second pass must find the actual library.
            self.defs.push(Definition {
                name: "<pending import>",
                body: Arc::from([]),
                imported: true,
            });
            return Ok(());
        };
        let lib = libraries
            .get(path)
            .ok_or_else(|| format!("unavailable Rust macro dependency '{name}'"))?;
        if selected.is_some_and(|names| names.iter().any(|n| !lib.macros.contains_key(*n))) {
            return Err(format!("unknown macro in Rust dependency '{name}'"));
        }
        for (name, body) in &lib.macros {
            if name.contains("::") || selected.is_some_and(|names| !names.contains(&name.as_str())) {
                continue;
            }
            if name == "cfg" || builtin::standard(name) || self.defs.iter().any(|d| d.name == name) {
                return Err(format!("ambiguous Rust macro import '{name}'"));
            }
            self.remaining = self
                .remaining
                .checked_sub(body.len())
                .ok_or("Rust macro import limit")?;
            let body = tokens(body);
            self.defs.push(Definition {
                name,
                body,
                imported: true,
            });
        }
        Ok(())
    }
}

pub(super) fn tokens(body: &[String]) -> Arc<[Token<'_>]> {
    body.iter()
        .map(|text| Token {
            text,
            line: 0,
            fragment: None,
            local: None,
        })
        .collect()
}
