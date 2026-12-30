//! A procedural macro crate can only export macros, declared at the
//! crate root. Index literal derive declarations for name lookup. Never
//! run a procedural macro, interpret its body or skip an invocation.

use crate::rust::{Token, cfg::cursor, derive, lex};
use std::{collections::BTreeSet, io::Read, path::Path};

/// Bound the optional scan across the root and its direct modules.
/// An unreadable or unfamiliar crate stays opaque as before.
fn read(path: &Path, remaining: &mut u64) -> Option<String> {
    let mut source = String::new();
    if !path.is_file() {
        return None;
    }
    let len = std::fs::File::open(path)
        .ok()?
        .take(*remaining + 1)
        .read_to_string(&mut source)
        .ok()?;
    *remaining = remaining.checked_sub(len as u64)?;
    Some(source)
}

/// An inner attribute on a module or function can affect the enclosing
/// item. A module declared with `mod m;` has its inner attributes in
/// the other file. Items inside it cannot export procedural macros.
fn inner_attribute(tokens: &[Token<'_>]) -> bool {
    matches!(tokens, [a, b, ..] if a.text == "#" && b.text == "!")
}

pub(super) fn exports(path: &Path) -> Option<BTreeSet<String>> {
    if !path.is_absolute() || path.extension()? != "rs" {
        return None;
    }
    let mut remaining = 256 * 1024;
    let source = read(path, &mut remaining)?;
    let tokens = lex::lex(&source).ok()?;
    let mut src = cursor(&tokens);
    let mut names = BTreeSet::new();
    while !src.t.is_empty() {
        let mut exported = false;
        let mut conditional = false;
        while src.eat("#") {
            let inner = src.eat("!");
            let mut attr = src.group("[").ok()?;
            match attr.next().ok()? {
                "proc_macro_derive" if !inner && !exported => {
                    let mut args = attr.group("(").ok()?;
                    let name = args.ident().ok()?;
                    // Exclude the lowercase names of standard attributes
                    // and macros. A standard derive name could also hide
                    // the prelude derive through #[macro_use].
                    if !name.starts_with(|c: char| c.is_ascii_uppercase())
                        || derive::builtin(name)
                        || !names.insert(name.to_owned())
                    {
                        return None;
                    }
                    if args.eat(",") && args.eat("attributes") {
                        args.group("(").ok()?;
                        args.eat(",");
                    }
                    args.done().ok()?;
                    exported = true;
                }
                "cfg" if !inner => {
                    attr.group("(").ok()?;
                    conditional = true;
                }
                "doc" | "allow" | "deny" | "warn" | "forbid" | "expect" => {
                    attr.group("(").ok()?;
                }
                "recursion_limit" if inner => {
                    attr.expect("=").ok()?;
                    attr.next().ok()?;
                }
                _ => return None,
            }
            attr.done().ok()?;
        }
        if src.eat("pub") != exported || exported && src.peek() != "fn" || conditional && src.peek() != "mod" {
            return None;
        }
        if src.eat("use") {
            // A use tree can contain braces before the semicolon.
            while !src.eat(";") {
                if matches!(src.next().ok()?, "#" | "!") {
                    return None;
                }
            }
            continue;
        }
        if !matches!(src.peek(), "extern" | "mod" | "struct" | "impl" | "fn") {
            return None;
        }
        let (mut head, body) = src.item().ok()?;
        if head.t.iter().any(|t| matches!(t.text, "#" | "!")) {
            return None;
        }
        if let Some(body) = body {
            if inner_attribute(body.t) {
                return None;
            }
        } else if head.eat("mod") {
            let stem = path.parent()?.join(head.ident().ok()?);
            head.done().ok()?;
            let file = stem.with_extension("rs");
            let index = stem.join("mod.rs");
            let child = match (file.is_file(), index.is_file()) {
                (true, false) => file,
                (false, true) => index,
                _ => return None,
            };
            let source = read(&child, &mut remaining)?;
            if inner_attribute(&lex::lex(&source).ok()?) {
                return None;
            }
        }
    }
    (!names.is_empty()).then_some(names)
}
