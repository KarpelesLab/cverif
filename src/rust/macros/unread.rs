//! Macros left in the text of an item once expansion is over. What such a
//! macro makes is not read. An item of a block has the reach rustc gives
//! it, and that can be the whole crate: an impl for a type of the crate, a
//! macro exported to the crate root. So a macro that stays must be one
//! that makes no item but those written in its own arguments, where they
//! are seen, or the crate is not the one rustc compiled.

use super::{KEYWORDS, Result, Token, cfg, cursor, opening};
use crate::rust::{Options, modules, modules::Names};
use std::collections::{HashMap, HashSet};

pub(super) fn refusal(name: &str, line: u32) -> String {
    format!("unexpanded Rust macro '{name}!' on line {line} may add items to the crate")
}

/// That the build has a crate of procedural macros under this name,
/// where the messages of Cargo say so. Such a macro is a program that
/// the compiler runs. Its output requires a separately supplied expansion.
pub(in crate::rust) fn procedural(opts: &Options, root: &str) -> Option<String> {
    opts.proc_macro_dependencies.contains_key(root).then(|| {
        format!(
            "the build has the procedural macro crate '{root}', and a procedural macro cannot be read{}",
            opts.expansion_hint()
        )
    })
}

/// What is known of a macro that was not found, for a refusal: the crate
/// its path starts in, and what would let it be read. A `macro_rules!`
/// macro is read where the source of its crate is given.
///
/// `root` is the name the path starts in once the imports are followed,
/// and `read` says whether the library of a dependency of that name was.
pub(super) fn origin(opts: &Options, root: Option<&str>, read: bool) -> Option<String> {
    let root = root?;
    if let Some(procedural) = procedural(opts, root) {
        return Some(procedural);
    }
    Some(if opts.opaque_dependencies.contains(root) {
        format!("the messages of the Cargo build name no library of the crate '{root}' to read")
    } else if opts.dependencies.contains_key(root) {
        if read {
            format!(
                "the crate '{root}' was read and has no macro_rules! macro under this path, and a procedural \
                 macro that it re-exports there could not be read"
            )
        } else {
            format!("the crate '{root}' could not be read: see the message for it")
        }
    } else if matches!(root, "core" | "std" | "alloc") {
        format!("it is not known to be a macro of the library '{root}' that adds no item")
    } else if matches!(root, "crate" | "self" | "super" | "") {
        return None;
    } else if opts.cargo {
        format!("the Cargo build has no dependency named '{root}'")
    } else {
        format!(
            "the source of the crate '{root}' is not given: a macro_rules! macro of a dependency is read \
             with the messages of the Cargo build (--cargo-messages, --cargo-metadata)"
        )
    })
}

/// A refusal with what is known of where the macro comes from.
pub(in crate::rust) fn refusal_from(names: &Names, opts: &Options, module: &str, path: &str, line: u32) -> String {
    let refusal = refusal(path, line);
    let root = names.path_root(module, path);
    let read = root.as_deref().is_some_and(|root| names.dependency_read(root));
    match origin(opts, root.as_deref(), read) {
        Some(origin) => format!("{refusal}: {origin}"),
        None => refusal,
    }
}

fn is_name(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && !KEYWORDS.contains(&text)
}

/// Whether the `#` at `at` of a definition begins a built-in attribute
/// that is written out there: `[`, the name and what ends the name are
/// tokens of the definition, in that order. A transcription copies the
/// tokens of the definition in order and a group as a group, so in every
/// expansion this `#` stands before the same bracket, which begins with
/// the same name: a lint level, `inline`, `cold`, `must_use`, `doc`,
/// `deprecated` or `cfg`. None of them is a macro, and no import takes
/// the name of one. What the name is not followed by is `::` or a
/// captured token, which could go on to the path of a macro.
fn written_attribute(definition: &[Token<'_>], at: usize) -> bool {
    let text = |k: usize| definition.get(at + k).map_or("", |t| t.text);
    text(1) == "["
        && matches!(
            text(2),
            "allow"
                | "expect"
                | "warn"
                | "deny"
                | "forbid"
                | "inline"
                | "cold"
                | "must_use"
                | "doc"
                | "deprecated"
                | "cfg"
        )
        && matches!(text(3), "]" | "(" | "=")
}

/// Whether no expansion built from this definition and these arguments
/// holds an item that reaches outside its block. A `macro_rules!` macro
/// only arranges the tokens of its body and of its arguments. An impl
/// needs the keyword, a macro definition its own, an attribute a `#`, and
/// another macro, which could bring any of them, a `!` after a name. A
/// `#` of the definition is no concern where the attribute it begins is
/// written out and built in. One the arguments bring could be put before
/// any bracket.
pub(super) fn itemless(definition: &[Token<'_>], args: &[Token<'_>]) -> bool {
    let written = |t: &Token<'_>| matches!(t.text, "impl" | "macro_rules");
    if definition.iter().chain(args).any(written) || args.iter().any(|t| t.text == "#") {
        return false;
    }
    if (definition.iter().enumerate()).any(|(i, t)| t.text == "#" && !written_attribute(definition, i)) {
        return false;
    }
    // A `!` that the arguments bring can be put after any name.
    if args.iter().any(|t| t.text == "!") {
        return false;
    }
    // In the body it negates where the token before it, which no
    // expansion separates from it, ends no path and no repetition.
    definition.iter().enumerate().all(|(i, token)| {
        token.text != "!"
            || i.checked_sub(1).is_some_and(|before| {
                let before = definition[before].text;
                !is_name(before)
                    && !matches!(
                        before,
                        ")" | "]" | "}" | "*" | "+" | "?" | ">" | ">>" | "$" | "self" | "Self" | "super" | "crate"
                    )
            })
    })
}

/// The index of the token that closes the group opened at `open`.
fn closing(tokens: &[Token<'_>], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate().skip(open) {
        match token.text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// The standard macros that make nothing but an expression of their
/// arguments, a literal, or assembly: by their paths in core, and by the
/// names the prelude gives them. `include!` reads a file and is not one.
fn core_macro(item: &str) -> bool {
    matches!(
        item,
        "panic"
            | "assert"
            | "assert_eq"
            | "assert_ne"
            | "debug_assert"
            | "debug_assert_eq"
            | "debug_assert_ne"
            | "matches"
            | "unreachable"
            | "unimplemented"
            | "todo"
            | "write"
            | "writeln"
            | "format_args"
            | "concat"
            | "stringify"
            | "line"
            | "column"
            | "file"
            | "module_path"
            | "env"
            | "option_env"
            | "include_str"
            | "include_bytes"
            | "compile_error"
            | "cfg"
            | "try"
            | "r#try"
            | "pin::pin"
            | "task::ready"
            | "ptr::addr_of"
            | "ptr::addr_of_mut"
            | "mem::offset_of"
            | "arch::asm"
            | "arch::global_asm"
            | "arch::naked_asm"
    )
}

/// Those that alloc and std add: `vec!` and `format!`, and the printing
/// macros of std.
fn alloc_macro(item: &str) -> bool {
    matches!(item, "vec" | "format")
}

fn std_macro(item: &str) -> bool {
    alloc_macro(item) || matches!(item, "print" | "println" | "eprint" | "eprintln" | "dbg")
}

/// The traits a standard derive implements, for the type it stands on.
fn derive(item: &str) -> bool {
    matches!(
        item,
        "clone::Clone"
            | "marker::Copy"
            | "fmt::Debug"
            | "default::Default"
            | "cmp::Eq"
            | "cmp::Ord"
            | "cmp::PartialEq"
            | "cmp::PartialOrd"
            | "hash::Hash"
    )
}

/// Built-in attributes that leave an item as it is written and add none.
/// No import can take one of these names: rustc rejects a macro under the
/// name of a built-in attribute as ambiguous.
fn inert(key: &str) -> bool {
    matches!(
        key,
        "allow"
            | "expect"
            | "warn"
            | "deny"
            | "forbid"
            | "deprecated"
            | "must_use"
            | "doc"
            | "inline"
            | "cold"
            | "repr"
            | "non_exhaustive"
            | "track_caller"
            | "no_mangle"
            | "export_name"
            | "link_section"
            | "link_name"
            | "link"
            | "used"
            | "automatically_derived"
            | "target_feature"
            | "instruction_set"
            | "naked"
            | "ignore"
            | "should_panic"
            | "cfg"
    )
}

/// What a `use` declaration binds: each name with the path it stands for.
/// `tokens` are those between `use` and its `;`. A glob binds `*`.
fn use_bindings<'a>(tokens: &[Token<'a>], original: bool, out: &mut Bindings<'a>) {
    // Remember the source of a simple glob. A rooted path, a group or
    // two different globs keep the source unknown.
    if original
        && let [name, sep, star] = tokens
        && sep.text == "::"
        && star.text == "*"
        && is_ident(name.text)
        && name.fragment.is_none()
        && name.local.is_none()
    {
        bind(out, "*", Some(plain(name.text).to_owned()));
        return;
    }
    let mut stack: Vec<Vec<&'a str>> = Vec::new();
    let mut path: Vec<&'a str> = Vec::new();
    let mut alias = None;
    let mut renaming = false;
    // Whether a segment was read since the last separator.
    let mut leaf = false;
    let flush = |path: &[&'a str], alias: &mut Option<&'a str>, leaf: &mut bool, out: &mut Bindings<'a>| {
        if std::mem::take(leaf) {
            // `self` names the module that the group is in.
            let full = match path.split_last() {
                Some((&"self", module)) => module,
                _ => path,
            };
            if let Some(name) = alias.take().or(full.last().copied()) {
                bind(out, name, Some(full.join("::")));
            }
        }
        *alias = None;
    };
    for token in tokens {
        match token.text {
            "::" => {}
            "as" => renaming = true,
            "{" => {
                stack.push(path.clone());
                leaf = false;
            }
            "," => {
                flush(&path, &mut alias, &mut leaf, out);
                path = stack.last().cloned().unwrap_or_default();
            }
            "}" => {
                flush(&path, &mut alias, &mut leaf, out);
                path = stack.pop().unwrap_or_default();
            }
            "*" => {
                bind(out, "*", None);
                leaf = false;
            }
            name if renaming => {
                alias = Some(plain(name));
                renaming = false;
            }
            name => {
                path.push(plain(name));
                leaf = true;
            }
        }
    }
    flush(&path, &mut alias, &mut leaf, out);
}

fn plain(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// A name with the path a `use` gives it, or nothing where another kind
/// of declaration binds it, or two do.
pub(super) type Bindings<'a> = HashMap<&'a str, Option<String>>;

fn bind<'a>(out: &mut Bindings<'a>, name: &'a str, path: Option<String>) {
    out.entry(name)
        .and_modify(|known| {
            if *known != path {
                *known = None;
            }
        })
        .or_insert(path);
}

/// Names that a declaration inside a block gives a meaning of its own: an
/// import, an extern crate, a module or a type of the block, a macro
/// defined there. Groups deeper than `outside` are blocks: none for the
/// text of a body, one for an item with its head.
pub(super) fn block_bindings<'a>(tokens: &[Token<'a>], outside: usize) -> Bindings<'a> {
    let mut names = Bindings::new();
    let mut depth = 0usize;
    let mut i = 0;
    while i < tokens.len() {
        let text = tokens[i].text;
        let next = tokens.get(i + 1).map_or("", |t| t.text);
        match text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            _ if depth < outside => {}
            // `use<'a, T>` in a bound captures parameters and declares nothing.
            "use" if next != "<" => {
                let original = tokens[i].local.is_none() && tokens[i].fragment.is_none();
                let start = i + 1;
                while tokens.get(i + 1).is_some_and(|t| t.text != ";") {
                    i += 1;
                }
                use_bindings(&tokens[start..=i.max(start - 1)], original, &mut names);
            }
            "extern" if next == "crate" => {
                i += 1;
                while let Some(token) = tokens.get(i + 1).filter(|t| t.text != ";") {
                    bind(&mut names, plain(token.text), None);
                    i += 1;
                }
            }
            "mod" | "struct" | "enum" | "union" | "trait" | "type" => {
                if let Some(token) = tokens.get(i + 1) {
                    bind(&mut names, plain(token.text), None);
                }
            }
            "macro_rules" if next == "!" => {
                if let Some(token) = tokens.get(i + 2) {
                    bind(&mut names, plain(token.text), None);
                }
            }
            _ => {}
        }
        i += 1;
    }
    names
}

struct Scan<'n, 'a> {
    names: &'n Names,
    opts: &'n Options,
    enums: &'n HashSet<(&'n str, &'n str)>,
    module: &'n str,
    item: &'a [Token<'a>],
    // The depth of grouping from which the text is that of a block.
    outside: usize,
    declared: Option<Bindings<'a>>,
}

impl<'a> Scan<'_, 'a> {
    /// What a block of the item makes of this name, if anything.
    fn declared(&mut self, name: &str) -> Option<Option<String>> {
        let (item, outside) = (self.item, self.outside);
        self.declared
            .get_or_insert_with(|| block_bindings(item, outside))
            .get(plain(name))
            .cloned()
    }

    /// The path below the root of the standard library that a name or a
    /// path means here, with the library it is in.
    ///
    /// A glob in a block brings names that are not listed. rustc rejects
    /// one that would stand before a name of an outer scope in the lookup
    /// of a macro's path as ambiguous, so the names it brings are no
    /// concern here.
    fn standard(&mut self, path: &[&str], absolute: bool) -> Option<(&'static str, String)> {
        let first = *path.first()?;
        if path.iter().any(|s| s.starts_with(['@', '$'])) {
            return None;
        }
        let mut spelled = path.join("::");
        let mut imported = absolute;
        if !absolute {
            match self.declared(first) {
                // A `use` of a block gives the name a path, which is
                // looked up as any path of the module is. One that
                // begins with another name of a block is not followed.
                Some(Some(target)) => {
                    if self.declared(target.split("::").next()?).is_some() {
                        return None;
                    }
                    spelled = format!("{target}{}", &spelled[first.len()..]);
                    imported = true;
                }
                Some(None) => return None,
                None => {}
            }
        }
        let resolved = if absolute {
            spelled
        } else {
            if !imported && let [name] = path {
                // The textual scope and the imports of the module had no
                // macro of this name, or the invocation would be expanded.
                if self.names.imported_macro(self.module, name).ok()? {
                    return None;
                }
                if !self.names.is_imported(&modules::join(self.module, name)) {
                    return Some(("prelude", (*name).to_owned()));
                }
            }
            let resolved = self.names.resolve(self.module, &spelled).ok()?;
            // The text of a module that an attribute leaves out is looked
            // at as one block, and the names of the crate have no such
            // module: a path that begins with a name comes back under the
            // module's own path. Nothing of the module's text declares
            // the name (see above), so it is what it is at the root of a
            // crate without an item of the name: a library, or nothing. A
            // path through `self`, `super` or `crate` names an item, which
            // a glob of the module could bring.
            let lexical = !matches!(spelled.split("::").next(), Some("self" | "super" | "crate"));
            let inside = resolved
                .strip_prefix(self.module)
                .and_then(|rest| rest.strip_prefix("::"));
            match inside {
                Some(rest)
                    if self.outside == 0
                        && lexical
                        && !self.module.is_empty()
                        && !self.names.is_module("", self.module) =>
                {
                    rest.to_owned()
                }
                _ => resolved,
            }
        };
        if let Some(item) = self.names.core_path(&resolved) {
            return Some(("core", item.to_owned()));
        }
        if let Some(item) = self.names.standard_item(&resolved) {
            return Some(("std", item.to_owned()));
        }
        let item = self.names.alloc_path(&resolved)?;
        Some(("alloc", item.to_owned()))
    }

    fn invocation(&mut self, path: &[&str], absolute: bool) -> bool {
        let Some((library, item)) = self.standard(path, absolute) else {
            return false;
        };
        // A glob in a block brings names that are not listed. Where an
        // outer scope has the name too, rustc rejects the use as
        // ambiguous, and `core` with its macros is always there. `std`,
        // `alloc` and their macros are not, in a crate without std: there
        // the glob could be what gives the name.
        let always = library == "core" || library == "prelude" && core_macro(&item);
        if !always
            && !absolute
            && let Some(glob) = self.declared("*")
        {
            // A local enum gives the block no macros. In 2015 a bare
            // use starts at the root, and in a nested module the same
            // spelling can refer to another declaration. Only an
            // original use and name reach here, so their edition is
            // that of the crate even in a mixed expansion.
            let Some(name) = glob else { return false };
            if self.outside == 0
                || !self.module.is_empty() && self.names.edition.krate.is_none_or(|year| year < 2018)
                || !self.enums.contains(&(self.module, name.as_str()))
                || self.names.is_imported(&modules::join(self.module, &name))
                || self.declared(&name).is_some()
                || self.item.iter().any(|t| t.text == "mod")
            {
                return false;
            }
        }
        match library {
            "alloc" => alloc_macro(&item),
            "core" => core_macro(&item),
            _ => core_macro(&item) || std_macro(&item),
        }
    }

    /// An attribute inside an item could be a macro that rewrites what it
    /// stands on, into anything. A built-in one is not, and a standard
    /// derive implements its trait for a type the block declares.
    fn attribute(&mut self, attr: &'a [Token<'a>], depth: usize) -> Result<bool> {
        if depth > 16 {
            return Ok(false);
        }
        let mut c = cursor(attr);
        if c.eat("unsafe") {
            let inner = c.group("(")?;
            return Ok(c.t.is_empty() && self.attribute(inner.t, depth + 1)?);
        }
        let key = c.next()?;
        if c.peek() == "::" {
            // The tools, whose names are checked against those of the
            // crate once it is read, and here against those of a block.
            return Ok(matches!(key, "rustfmt" | "diagnostic") && self.declared(key).is_none());
        }
        match key {
            "cfg_attr" => {
                let mut args = c.group("(")?;
                let enabled = cfg::condition(&mut args, self.opts)?;
                if enabled == Some(false) {
                    return Ok(true);
                }
                while args.eat(",") && !args.t.is_empty() {
                    let start = args.t;
                    while !matches!(args.peek(), "" | ",") {
                        if opening(args.peek()) {
                            args.group(args.peek())?;
                        } else {
                            args.next()?;
                        }
                    }
                    if !self.attribute(&start[..start.len() - args.t.len()], depth + 1)? {
                        return Ok(false);
                    }
                }
                Ok(args.t.is_empty())
            }
            "derive" => {
                // An import in a block can take the name of the attribute.
                if self.declared("derive").is_some() {
                    return Ok(false);
                }
                let mut args = c.group("(")?;
                while !args.t.is_empty() {
                    let absolute = args.eat("::");
                    let mut path = vec![args.ident()?];
                    while args.eat("::") {
                        path.push(args.ident()?);
                    }
                    let standard = match self.standard(&path, absolute) {
                        Some(("prelude", name)) => matches!(
                            name.as_str(),
                            "Clone" | "Copy" | "Debug" | "Default" | "Eq" | "Ord" | "PartialEq" | "PartialOrd" | "Hash"
                        ),
                        Some(("core" | "std", item)) => derive(&item),
                        _ => false,
                    };
                    if !standard {
                        return Ok(false);
                    }
                    if !args.eat(",") {
                        args.done()?;
                    }
                }
                Ok(true)
            }
            // The attribute of the standard prelude, unless a name of the
            // block is the same. An import of the crate under that name
            // is refused wherever the attribute is used.
            "test" => Ok(c.t.is_empty() && self.declared("test").is_none()),
            // Emitted by rustc on derived methods such as Eq's assertion.
            "coverage" => Ok(c.eat("(") && c.eat("off") && c.eat(")") && c.t.is_empty()),
            _ => Ok(inert(key)),
        }
    }
}

/// Check one item of a module, as it stands after expansion, for a macro
/// that was left in it: an invocation or an attribute. Called once the
/// imports of the crate are known.
pub(in crate::rust) fn check(
    names: &Names,
    opts: &Options,
    enums: &HashSet<(&str, &str)>,
    module: &str,
    item: &[Token<'_>],
    outside: usize,
) -> Result<()> {
    if !item.iter().any(|t| matches!(t.text, "!" | "#")) {
        return Ok(());
    }
    // Each associated item has its own blocks. A use or a local
    // definition in one method cannot bind a macro in another. Check
    // the header separately so its const arguments are still covered.
    let mut start = cursor(item);
    start.eat("unsafe");
    if outside == 1
        && matches!(start.peek(), "impl" | "trait")
        && let (head, Some(mut members)) = cursor(item).item()?
    {
        check_scope(names, opts, enums, module, head.t, outside)?;
        while !members.t.is_empty() {
            let before = members.t;
            while members.eat("#") {
                members.eat("!");
                members.group("[")?;
            }
            if members.eat("pub") && members.peek() == "(" {
                members.group("(")?;
            }
            members.item()?;
            check_scope(
                names,
                opts,
                enums,
                module,
                &before[..before.len() - members.t.len()],
                outside,
            )?;
        }
        return Ok(());
    }
    check_scope(names, opts, enums, module, item, outside)
}

fn check_scope(
    names: &Names,
    opts: &Options,
    enums: &HashSet<(&str, &str)>,
    module: &str,
    item: &[Token<'_>],
    outside: usize,
) -> Result<()> {
    let mut scan = Scan {
        names,
        opts,
        enums,
        module,
        item,
        outside,
        declared: None,
    };
    // The fields of a struct and the variants of an enum take no macro
    // attribute: one there is built in, or the helper of a derive.
    let record = matches!(item.first().map_or("", |t| t.text), "struct" | "enum" | "union");
    let mut depth = 0usize;
    let mut i = 0;
    while i < item.len() {
        let token = &item[i];
        let next = item.get(i + 1).map_or("", |t| t.text);
        match token.text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            "#" if next == "[" || next == "!" && item.get(i + 2).is_some_and(|t| t.text == "[") => {
                let open = if next == "[" { i + 1 } else { i + 2 };
                let Some(close) = closing(item, open) else {
                    return Err(format!("incomplete Rust attribute on line {}", token.line));
                };
                let attr = &item[open + 1..close];
                if !(record && depth == 1) && !scan.attribute(attr, 0).unwrap_or(false) {
                    let at = attr.iter().position(|t| t.text != "unsafe" && t.text != "(");
                    let key = at.map_or("", |at| attr[at].text);
                    let refusal = format!(
                        "unexpanded Rust attribute '{key}' inside an item on line {}",
                        token.line
                    );
                    // The crate a path starts in, or an import leads to.
                    let path = at.and_then(|at| attr.get(at + 1)).is_some_and(|t| t.text == "::");
                    let root = names.path_root(module, &if path { format!("{key}::_") } else { key.to_owned() });
                    return Err(match root.and_then(|root| procedural(opts, &root)) {
                        Some(why) => format!("{refusal}: {why}"),
                        None => refusal,
                    });
                }
                // The value of an attribute is a literal once expanded.
                i = close;
            }
            "macro_rules" if next == "!" && item.get(i + 3).is_some_and(|t| opening(t.text)) => {
                // A definition in a block. Its uses were told from it.
                let Some(close) = closing(item, i + 3) else {
                    return Err(format!("incomplete Rust macro on line {}", token.line));
                };
                i = close;
            }
            "!" if i > 0 && is_name(item[i - 1].text) && opening(next) => {
                let mut start = i - 1;
                while start >= 2 && item[start - 1].text == "::" && is_ident(item[start - 2].text) {
                    start -= 2;
                }
                let absolute = start >= 1 && item[start - 1].text == "::";
                let before = usize::from(absolute);
                let rooted = start > before && item[start - 1 - before].text == "$";
                let path: Vec<&str> = item[start..i].iter().step_by(2).map(|t| t.text).collect();
                if rooted || !scan.invocation(&path, absolute) {
                    let path = path.join("::");
                    return Err(if rooted || absolute {
                        refusal(&path, token.line)
                    } else {
                        refusal_from(names, opts, module, &path, token.line)
                    });
                }
            }
            _ => {}
        }
        i += 1;
    }
    Ok(())
}

/// A segment of a path: a name, or one of the keywords a path begins with.
fn is_ident(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '@')
}
