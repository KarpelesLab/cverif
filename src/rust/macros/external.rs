//! Legacy macro_use imports come from the source crate selected by
//! Cargo's dependency graph. Preserve $crate across public re-exports.

use super::*;

/// A binding for namespace resolution only. This token cannot occur in
/// a macro_rules! definition, even one containing no rules.
pub(in crate::rust) const DERIVE: &str = "<procedural derive>";

impl<'s> Expander<'_, 's> {
    pub(super) fn export(
        &mut self,
        name: &str,
        mut group: Tokens<'_, 's>,
        index: usize,
        local_inner: bool,
    ) -> Result<()> {
        // A module left out of the index by an unresolved cfg must
        // never contribute a macro to a dependent crate.
        if !self.sources.paths.local.contains_key(name) {
            return Err(format!("unresolved Rust macro export '{name}'"));
        }
        if group.t.iter().any(|t| t.fragment.is_some() || t.local.is_some()) {
            return Err("generated exported Rust macro requires foreign hygiene".into());
        }
        let mut body = Vec::new();
        if local_inner {
            // The root of this crate comes first, before the arms. No arm
            // begins with it, and the lexer never joins `@` and `$`.
            body.push(format!("@${index}"));
        }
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
        let def = Export {
            tokens: body.into(),
            edition: self.opts.edition,
        };
        if self.exports.insert(name.to_owned(), def).is_some() {
            return Err(format!("duplicate exported Rust macro '{name}'"));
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
        if let Some(Some(derives)) = self.opts.proc_macro_dependencies.get(name) {
            // Every imported name is a derive outside the supported
            // standard set. Using one still stops the entire crate.
            if selected.is_some_and(|names| names.iter().any(|n| !derives.contains(*n))) {
                return Err(format!("unknown macro in Rust dependency '{name}'"));
            }
            return Ok(());
        }
        let Some(path) = self.opts.dependencies.get(name) else {
            return self.import_standard(name, selected);
        };
        let Some(libraries) = self.sources.libraries else {
            // Carry the pending import into external child files during
            // discovery. The second pass must find the actual library.
            self.defs.push(Definition {
                name: "<pending import>",
                body: Arc::from([]),
                prelude: Some(Prelude::Library(Arc::from([]))),
                home: None,
                site: Site::Module,
                foreign: None,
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
            let (home, arms) = self.imports.get(&body.tokens, &mut self.remaining)?;
            self.defs.push(Definition {
                name,
                body: arms,
                prelude: Some(Prelude::Library(body.tokens.clone())),
                home,
                site: Site::Module,
                foreign: Some(body.edition),
            });
        }
        Ok(())
    }

    /// A crate that is no dependency of the build comes with the compiler.
    /// The standard alloc library exports `vec!` and `format!`. Their names
    /// are bound like those of any #[macro_use] crate, so a definition in
    /// the textual scope or a named import still comes first. Neither has
    /// an expansion here: what they build needs the allocator.
    fn import_standard(&mut self, name: &str, selected: Option<&[&str]>) -> Result<()> {
        if name != "alloc" || self.opts.opaque_dependencies.contains(name) {
            let refusal = format!("unknown Rust macro dependency '{name}'");
            // What is known of the crate, where it is not the library's.
            let known = !matches!(name, "core" | "std") || self.opts.opaque_dependencies.contains(name);
            return Err(match super::unread::origin(self.opts, known.then_some(name), false) {
                Some(origin) => format!("{refusal}: {origin}"),
                None => refusal,
            });
        }
        const EXPORTED: [&str; 2] = ["format", "vec"];
        if selected.is_some_and(|names| names.iter().any(|n| !EXPORTED.contains(n))) {
            return Err(format!("unknown macro in Rust dependency '{name}'"));
        }
        for exported in EXPORTED {
            if selected.is_some_and(|names| !names.contains(&exported)) {
                continue;
            }
            if self.defs.iter().any(|d| d.name == exported) {
                return Err(format!("ambiguous Rust macro import '{exported}'"));
            }
            self.defs.push(Definition {
                name: exported,
                body: Arc::from([]),
                prelude: Some(Prelude::StandardAlloc),
                home: None,
                site: Site::Module,
                foreign: None,
            });
        }
        self.calls.standard_alloc = true;
        Ok(())
    }

    /// The macros of a #[macro_use] crate are in scope in the whole crate,
    /// whatever the place of the declaration among the items of the root.
    pub(super) fn prelude_imports(&mut self, mut src: Tokens<'_, 's>) -> Result<()> {
        while !src.t.is_empty() {
            let mut imported = false;
            let mut selected = None;
            while src.eat("#") {
                src.eat("!");
                let mut attr = src.group("[")?;
                if attr.eat("macro_use") {
                    imported = true;
                    if attr.peek() == "(" {
                        let mut args = attr.group("(")?;
                        let mut names = Vec::new();
                        while !args.t.is_empty() {
                            names.push(args.ident()?);
                            if !args.eat(",") {
                                args.done()?;
                            }
                        }
                        selected = Some(names);
                    }
                }
            }
            if src.t.is_empty() {
                break;
            }
            let (mut head, _) = src.item()?;
            if head.eat("pub") && head.peek() == "(" {
                head.group("(")?;
            }
            if imported && head.peek() == "extern" && head.t.get(1).is_some_and(|t| t.text == "crate") {
                self.import_crate(head, selected.as_deref())?;
            }
        }
        Ok(())
    }
}

/// Libraries keep their immutable exports alive for the entire expansion.
/// A re-export shares the same allocation, even under a different name.
/// Cache only the tokens. Scope, edition and hygiene are still resolved
/// for each invocation, and matching and transcription keep their budgets.
#[derive(Default)]
pub(super) struct Imports<'s> {
    bodies: HashMap<*const [String], Arc<[Token<'s>]>>,
}

impl<'s> Imports<'s> {
    pub(super) fn get(
        &mut self,
        body: &'s [String],
        remaining: &mut usize,
    ) -> Result<(Option<&'s str>, Arc<[Token<'s>]>)> {
        if matches!(body, [name] if name == DERIVE) {
            return Err("a procedural macro cannot be read".into());
        }
        // With `local_inner_macros` the root of the crate precedes the arms.
        let (home, arms) = match body.split_first() {
            Some((home, arms)) if home.starts_with("@$") => (Some(home.as_str()), arms),
            _ => (None, body),
        };
        let entry = self.bodies.entry(std::ptr::from_ref(body));
        let cost = if matches!(entry, std::collections::hash_map::Entry::Vacant(_)) {
            body.len()
        } else {
            1
        };
        *remaining = remaining.checked_sub(cost).ok_or("Rust macro import limit")?;
        Ok((home, entry.or_insert_with(|| tokens(arms)).clone()))
    }
}

fn tokens(body: &[String]) -> Arc<[Token<'_>]> {
    body.iter()
        .map(|text| Token {
            text,
            line: 0,
            fragment: None,
            local: None,
        })
        .collect()
}
