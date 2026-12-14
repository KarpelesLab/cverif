//! Expand crate-local module and enum globs after collecting named imports and
//! declarations. Imported names remain in the importing module, with
//! visibility restricted by both the item and the use declaration.

use super::*;
use std::collections::BTreeMap;

fn inside(module: &str, ancestor: &str) -> bool {
    ancestor.is_empty() || module == ancestor || module.strip_prefix(ancestor).is_some_and(|s| s.starts_with("::"))
}

/// A crate-local visibility is the subtree rooted at this module. For
/// local globs, pub and pub(crate) have the same set of importers.
pub(in crate::rust) fn visibility(src: &mut Cursor<'_>, module: &str) -> Result<String> {
    if !src.eat("pub") {
        return Ok(module.into());
    }
    if src.peek() != "(" {
        return Ok(String::new());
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
    Ok(scope)
}

#[derive(Clone, Default)]
pub(super) struct Globs {
    // module -> declared name -> visibility. Keep unsupported declarations
    // too since they still take precedence over an imported item.
    members: BTreeMap<String, BTreeMap<String, String>>,
    pub(super) pending: Vec<(String, String, String)>,
    enums: HashSet<String>,
    opaque: HashSet<String>,
}

impl Globs {
    pub(super) fn declare(&mut self, module: &str, name: &str, visibility: &str) {
        if name == "_" {
            return;
        }
        let name = name.strip_prefix("r#").unwrap_or(name);
        self.members
            .entry(module.into())
            .or_default()
            .entry(name.into())
            .and_modify(|old| {
                if visibility.len() < old.len() {
                    *old = visibility.into();
                }
            })
            .or_insert_with(|| visibility.into());
    }

    // Imports precede type collection. Only collect variant names here, leaving
    // discriminants and payloads to the enum parser. A variant has its enum's
    // visibility, and a variant attribute can change which names exist.
    fn variants(&mut self, path: &str, visible: &str, mut body: Cursor<'_>) -> Result<()> {
        while !body.t.is_empty() {
            self.declare(path, body.ident()?, visible);
            if matches!(body.peek(), "(" | "{") {
                body.group(body.peek())?;
            }
            if body.eat("=") {
                while !body.t.is_empty() && body.peek() != "," {
                    match body.peek() {
                        group @ ("(" | "[" | "{") => {
                            body.group(group)?;
                        }
                        _ => {
                            body.next()?;
                        }
                    }
                }
            }
            if !body.eat(",") {
                body.done()?;
            }
        }
        Ok(())
    }

    pub(super) fn note(&mut self, module: &str, visible: &str, mut head: Cursor<'_>, body: Option<Cursor<'_>>) {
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

impl Names {
    pub(in crate::rust) fn finish_imports(&mut self) -> Result<()> {
        let Globs {
            mut members,
            pending,
            enums,
            opaque,
        } = std::mem::take(&mut self.globs);
        let mut imports = BTreeMap::<String, Vec<(String, String)>>::new();
        for (module, path, visible) in pending {
            let source = self.resolve(&module, &path)?;
            let mut parent = String::new();
            for name in source.split("::").filter(|s| !s.is_empty()) {
                if !members
                    .get(&parent)
                    .and_then(|m| m.get(name))
                    .is_some_and(|scope| inside(&module, scope))
                {
                    return Err(format!("unresolved or private Rust glob import '{path}::*'"));
                }
                parent = join(&parent, name);
            }
            if opaque.contains(&source)
                || !source.is_empty() && !self.modules.contains(&source) && !enums.contains(&source)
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
                .filter(|(_, sources)| sources.iter().all(|(src, _)| !imports.contains_key(src)))
                .map(|(module, _)| module.clone())
                .collect::<Vec<_>>();
            if ready.is_empty() {
                return Err("cyclic Rust glob imports".into());
            }
            for module in ready {
                let mut selected = BTreeMap::<String, (String, String)>::new();
                for (source, visible) in imports.remove(&module).unwrap() {
                    for (name, scope) in members.get(&source).into_iter().flatten() {
                        if !inside(&module, scope) || members.get(&module).is_some_and(|m| m.contains_key(name)) {
                            continue;
                        }
                        if primitive_name(name) {
                            return Err(format!("glob import may shadow primitive type '{name}'"));
                        }
                        let target = self.resolve("", &join("crate", &join(&source, name)))?;
                        let restriction = if scope.len() > visible.len() { scope } else { &visible };
                        if let Some((prior, old_scope)) = selected.get_mut(name) {
                            if *prior != target {
                                return Err(format!("ambiguous Rust glob import '{}'", join(&module, name)));
                            }
                            if restriction.len() < old_scope.len() {
                                *old_scope = restriction.clone();
                            }
                        } else {
                            selected.insert(name.clone(), (target, restriction.clone()));
                        }
                    }
                }
                for (name, (target, scope)) in selected {
                    self.core_shadowed |= name == "core";
                    let path = if target.starts_with('@') {
                        target
                    } else {
                        join("crate", &target)
                    };
                    let alias = Alias {
                        module: String::new(),
                        path,
                    };
                    self.aliases.insert(join(&module, &name), alias);
                    members.entry(module.clone()).or_default().insert(name, scope);
                }
            }
        }
        Ok(())
    }
}
