//! Source expansion of declarative macros. Definitions are visible in
//! textual order until the end of their module. Macro invocations receive
//! unexpanded token trees. Only after substitution are nested macros read.
//!
//! Failure to expand an expression leaves the invocation in its function,
//! which the parser then reports as unsupported. Failure to expand an item
//! is a crate error, since the item could introduce a shadowing definition.

mod builtin;
mod extent;
mod external;
pub(super) use external::DERIVE;
mod include;
pub(super) use include::{Included, freeze};
mod item;
mod paths;
pub(super) use paths::Calls;
mod rules;
mod unread;
pub(super) use unread::check as check_unread;
pub(super) use unread::procedural;
pub(super) use unread::refusal_from as unread_macro;

/// Macro expansion distinguishes local variables and labels from
/// different invocations. Item, field and type names use their ordinary
/// spelling, as do function parameter names in user-facing output.
pub(super) fn spelling(name: &str) -> &str {
    name.split_once('$').map_or(name, |(source, _)| source)
}

pub(super) fn is_standard(path: &str) -> bool {
    builtin::standard(path.rsplit("::").next().unwrap())
}

use super::{
    Options, Result, Token, Tokens, cfg,
    cfg::cursor,
    lex::{EMPTY_VIS, split_before_2021},
    modules,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExpressionContext {
    Function,
    Operand,
    // The expansion of a complete macro statement, without its semicolon.
    Statement,
}

#[derive(Clone, Copy)]
enum Site {
    Module,
    Generated,
    Block,
    // An attribute could remove this definition, or its tokens came
    // from another expansion whose hygiene we cannot reconstruct.
    UnresolvedBlock,
}

#[derive(Clone)]
pub(super) enum Prelude {
    // The original export identifies the same macro across re-exports.
    Library(Arc<[String]>),
    // The standard alloc library exports vec! and format!.
    StandardAlloc,
}

#[derive(Clone)]
pub(super) struct Definition<'s> {
    name: &'s str,
    body: Arc<[Token<'s>]>,
    prelude: Option<Prelude>,
    // `#[macro_export(local_inner_macros)]`: the root of the macro's crate,
    // as `$crate` is written in its expansions. A name the macro writes
    // itself is looked up there when it names a macro.
    home: Option<&'s str>,
    site: Site,
    // A macro of another crate: the one edition of the tokens of that
    // crate, where they have one (see `cfg::Edition`). What the macro
    // writes keeps it, whatever the edition of the crate that invokes it.
    foreign: Option<Option<u16>>,
}

impl Definition<'_> {
    fn opaque(&self) -> bool {
        matches!(self.prelude, Some(Prelude::StandardAlloc))
    }
}

pub(super) type Scope<'s> = Vec<Definition<'s>>;
/// Exported bodies retain token boundaries independently of the defining
/// file's lifetime. No source text is spliced into the importing crate.
#[derive(Clone)]
pub(super) struct Export {
    pub tokens: Arc<[String]>,
    // Re-exporting a macro under another name preserves its definition.
    pub edition: Option<u16>,
}

pub(super) type Exports = HashMap<String, Export>;

pub(super) struct Sources<'s> {
    paths: paths::Paths<'s>,
    pub files: HashMap<&'s str, &'s str>,
    // The directory of each module's file, where its relative `include!`
    // paths start, and the texts read for those paths.
    dirs: HashMap<&'s str, &'s std::path::Path>,
    includes: HashMap<&'s std::path::Path, &'s str>,
    // The modules whose file is that of a module an attribute leaves out,
    // with what leaves each out.
    left_out: HashMap<&'s str, &'s str>,
    // Discovery can repeat with more files and dependencies. Only the
    // final expansion can report a missing item macro as an error.
    pub discovering: bool,
    pub libraries: Option<&'s super::Libraries>,
}

/// A child file inherits precisely the definitions visible at its mod
/// declaration. Siblings may see different definitions of the same name.
pub(super) struct Expansion<'s> {
    pub calls: Calls,
    pub tokens: Vec<Token<'s>>,
    pub exports: Exports,
    pub children: HashMap<String, Scope<'s>>,
    /// Expansion pauses at an external #[macro_use] whose text is still
    /// needed. No subsequent items can be expanded in the old scope.
    pub missing: Option<String>,
    /// An item may introduce a module once path imports are available.
    pub deferred: bool,
}

struct Expander<'o, 's> {
    opts: &'o Options,
    sources: &'o Sources<'s>,
    missing: Option<String>,
    deferred: bool,
    calls: Calls,
    defs: Scope<'s>,
    exports: Exports,
    module: String,
    children: HashMap<String, Scope<'s>>,
    remaining: usize,
    imports: external::Imports<'s>,
    block_imports: HashMap<String, String>,
    used_imports: HashSet<String>,
    context: u32,
    // The directory of the file whose text is being expanded.
    dir: std::path::PathBuf,
    // Nesting of the items a macro of the crate produced.
    generated: usize,
    // Nesting of the items an `include!` brought.
    included: usize,
    // Plain delimiters surrounding an expression, across macro calls.
    groups: usize,
    // The modules around the item that an attribute leaves out of the
    // crate that is read: what leaves each of them out.
    left_out: Vec<String>,
    // The expansions of macros with `local_inner_macros`, by context, and
    // the root of the crate each of those macros belongs to.
    homes: HashMap<u32, &'s str>,
}

/// Words that no edition takes for the name of a macro.
const KEYWORDS: [&str; 47] = [
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in",
    "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
    "trait", "true", "type", "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "typeof", "unsized", "virtual", "yield",
];

fn opening(s: &str) -> bool {
    matches!(s, "(" | "[" | "{")
}

impl<'s> Sources<'s> {
    pub(super) fn new(
        sources: impl Iterator<Item = &'s super::files::Source>,
        libraries: Option<&'s super::Libraries>,
    ) -> Self {
        let mut files = HashMap::new();
        let mut dirs = HashMap::new();
        let mut includes = HashMap::new();
        let mut left_out = HashMap::new();
        for source in sources {
            if let Some(why) = source.left_out() {
                left_out.insert(source.module.as_str(), why);
            }
            files.insert(source.module.as_str(), source.text());
            dirs.insert(source.module.as_str(), source.directory());
            includes.extend(
                source
                    .includes()
                    .iter()
                    .map(|(path, text)| (path.as_path(), text.as_ref())),
            );
        }
        Self {
            files,
            dirs,
            includes,
            left_out,
            discovering: libraries.is_none(),
            libraries,
            paths: paths::Paths::default(),
        }
    }

    pub(super) fn index(
        &mut self,
        files: &[super::files::Source],
        tokens: &[Vec<Token<'s>>],
        opts: &Options,
    ) -> Result<()> {
        if let Some(libraries) = self.libraries {
            self.paths = paths::Paths::new(files, tokens, opts, libraries)?;
        }
        Ok(())
    }
}

// Consume the entire path or nothing. In particular a missing qualified
// definition must never fall back to a textual macro of the same name.
pub(super) fn invocation(src: &mut Tokens<'_, '_>) -> Option<String> {
    if !src.t.get(1).is_some_and(|t| matches!(t.text, "!" | "::")) {
        return None;
    }
    let mut c = *src;
    c.ident().ok()?;
    while c.eat("::") {
        c.ident().ok()?;
    }
    if c.peek() != "!" || !c.t.get(1).is_some_and(|t| opening(t.text)) {
        return None;
    }
    let path: String = src.t[..src.t.len() - c.t.len()].iter().map(|t| t.text).collect();
    // `if !(a)` invokes nothing: the group is read like any other, and a
    // macro inside it is expanded.
    if KEYWORDS.contains(&path.as_str()) {
        return None;
    }
    *src = c;
    Some(path)
}

/// A `macro_rules!` definition written where a statement stands. Its
/// scope runs from this point to the end of the enclosing group.
fn block_definition<'s>(src: &mut Tokens<'_, 's>, statement: bool) -> Option<Definition<'s>> {
    let mut c = *src;
    if !c.eat("macro_rules") || !c.eat("!") {
        return None;
    }
    let name = c.ident().ok()?;
    if !opening(c.peek()) {
        return None;
    }
    let open = c.peek();
    let group = c.group(open).ok()?;
    if open != "{" {
        c.eat(";");
    }
    *src = c;
    Some(Definition {
        name,
        body: group.t.into(),
        prelude: None,
        home: None,
        site: if statement && !group.t.iter().any(|t| t.local.is_some() || t.fragment.is_some()) {
            Site::Block
        } else {
            Site::UnresolvedBlock
        },
        foreign: None,
    })
}

/// Why an invocation is not expanded where the edition decides how its
/// tokens split. In an expression it also stands for the invocation, so
/// that the function it leaves unread says why.
const UNTOLD_TOKENS: &str = "a C string literal or a raw lifetime in a macro is one token from Rust 2021 on and \
                             several before, and the edition is not known: give --edition, or the messages of the \
                             Cargo build";

const UNTOLD_EXPR: &str = "an expr fragment matches _ or a const block from Rust 2024 on, and the edition is not \
                           known: give --edition, or the messages of the Cargo build";

/// An invocation whose original arguments are no longer present in the
/// expression token stream. It may have captured local variables.
pub(super) fn opaque_invocation(text: &str) -> bool {
    matches!(text, "<unexpanded>" | UNTOLD_TOKENS | UNTOLD_EXPR)
}

pub(super) fn expand<'s>(
    tokens: Vec<Token<'s>>,
    opts: &Options,
    module: &str,
    defs: Scope<'s>,
    sources: &Sources<'s>,
) -> Result<Expansion<'s>> {
    if defs.is_empty()
        && sources.paths.empty()
        && !tokens.windows(2).any(|t| {
            t[0].text == "macro_use"
                || t[1].text == "!"
                    && (sources.libraries.is_none()
                        || matches!(t[0].text, "macro_rules" | "cfg" | "include" | "compile_error")
                        || builtin::standard(t[0].text))
        })
    {
        return Ok(Expansion {
            calls: Calls::default(),
            tokens,
            exports: Exports::new(),
            children: HashMap::new(),
            missing: None,
            deferred: false,
        });
    }
    let mut expander = Expander {
        opts,
        sources,
        missing: None,
        deferred: false,
        calls: Calls::default(),
        defs,
        exports: Exports::new(),
        module: String::new(),
        children: HashMap::new(),
        remaining: 200_000,
        imports: external::Imports::default(),
        block_imports: HashMap::new(),
        used_imports: HashSet::new(),
        context: 0,
        dir: sources
            .dirs
            .get(module)
            .copied()
            .unwrap_or(std::path::Path::new(""))
            .to_owned(),
        generated: 0,
        included: 0,
        groups: 0,
        left_out: sources
            .left_out
            .get(module)
            .map(|why| (*why).to_owned())
            .into_iter()
            .collect(),
        homes: HashMap::new(),
    };
    let mut out = Vec::with_capacity(tokens.len());
    expander.items(cursor(&tokens), &mut out, module, 0)?;
    // Matching is over. An empty visibility is no token of the program.
    out.retain(|t| t.text != EMPTY_VIS);
    Ok(Expansion {
        calls: expander.calls,
        exports: expander.exports,
        tokens: out,
        children: expander.children,
        missing: expander.missing,
        deferred: expander.deferred,
    })
}

impl<'s> Expander<'_, 's> {
    /// Definitions produced by an invocation or a #[macro_use] module
    /// remain visible to subsequent items in this module.
    fn items(&mut self, mut src: Tokens<'_, 's>, out: &mut Vec<Token<'s>>, module: &str, depth: usize) -> Result<()> {
        if depth > 40 {
            return Err("Rust item macro expansion limit".into());
        }
        // #[macro_use] extern crate imports are visible in the whole crate,
        // also before their declaration. Collect those the root file itself
        // declares before the first item is expanded.
        let root = depth == 0 && module.is_empty();
        if root {
            self.prelude_imports(src)?;
        }
        // Resume the caller after all items of its expansion, including
        // any definitions that later calls in the caller will see. Keep
        // these token buffers and offsets off the call stack. The depth
        // of modules, impls and included files is a separate limit.
        let mut pending: Vec<(Vec<Token<'s>>, usize)> = Vec::new();
        loop {
            let next = if let Some((tokens, offset)) = pending.last_mut() {
                let mut expansion = cursor(&tokens[*offset..]);
                let next = self.item_run(&mut expansion, out, module, depth, false)?;
                *offset = tokens.len() - expansion.t.len();
                next
            } else {
                self.item_run(&mut src, out, module, depth, root)?
            };
            if let Some(tokens) = next {
                self.generated += 1;
                pending.push((tokens, 0));
            } else if pending.pop().is_some() {
                self.generated -= 1;
            } else {
                return Ok(());
            }
        }
    }

    /// Read up to and including the next item macro and leave `src`
    /// at the first item after it. Only the original crate root can
    /// introduce a prelude import with `#[macro_use] extern crate`.
    fn item_run(
        &mut self,
        src: &mut Tokens<'_, 's>,
        out: &mut Vec<Token<'s>>,
        module: &str,
        depth: usize,
        root: bool,
    ) -> Result<Option<Vec<Token<'s>>>> {
        while !src.t.is_empty() && self.missing.is_none() {
            self.module.clear();
            self.module.push_str(module);
            // Inner attributes belong to the surrounding file/module.
            while src.peek() == "#" && src.t.get(1).is_some_and(|t| t.text == "!") {
                let start = src.t;
                src.next()?;
                src.next()?;
                src.group("[")?;
                out.extend_from_slice(&start[..start.len() - src.t.len()]);
            }
            let start = src.t;
            let mut unknown = false;
            let mut macro_use = None;
            let mut selected = None;
            let mut exported = false;
            let mut local_inner = false;
            let mut formatting = false;
            let mut test = false;
            while src.eat("#") {
                let offset = start.len() - src.t.len() - 1;
                let mut attr = src.group("[")?;
                exported |= attr.peek() == "macro_export";
                test |= attr.peek() == "test" && attr.t.len() == 1;
                if attr.eat("macro_use") {
                    if macro_use.is_some() {
                        return Err("unsupported Rust #[macro_use] attribute".into());
                    }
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
                    attr.done()?;
                    macro_use = Some(offset..start.len() - src.t.len());
                }
                let words = attr.t.iter().map(|t| t.text);
                if words.clone().eq(["macro_export", "(", "local_inner_macros", ")"]) {
                    local_inner = true;
                } else if words.eq(["rustfmt", "::", "skip"]) {
                    // Formatting only. The name is checked at the end.
                    formatting = true;
                } else if !matches!(
                    attr.peek(),
                    "macro_export" | "allow" | "deny" | "warn" | "forbid" | "expect" | "doc" | "deprecated"
                ) || attr.t.get(1).is_some_and(|t| t.text == "::")
                    || (attr.peek() == "macro_export" && attr.t.len() > 1)
                {
                    unknown = true;
                }
            }
            if src.t.is_empty() {
                out.extend_from_slice(start);
                break;
            }
            let attributes = &start[..start.len() - src.t.len()];
            // An item made by a macro can begin with an empty visibility.
            // It stays among the attributes copied below until the end.
            let visibility = src.eat(EMPTY_VIS);
            if src.peek() == "macro_rules" && src.t.get(1).is_some_and(|t| t.text == "!") {
                src.next()?;
                src.next()?;
                let name = src.ident()?;
                if visibility {
                    return Err(format!("unsupported visibility on macro '{name}'"));
                }
                if name == "cfg" {
                    return Err("a macro definition shadows cfg!".into());
                }
                // Whether rustc compiled a module that an attribute leaves
                // out here is not known, and neither is whether the root
                // of the crate has the macro it exports.
                if exported && let Some(why) = self.left_out.last() {
                    return Err(format!(
                        "the exported macro '{name}' is in a module that an attribute leaves out: {why}"
                    ));
                }
                // Exported macros can be visible at the crate root
                // outside their textual scope, even from a child file.
                if exported
                    && (builtin::standard(name) || self.defs.iter().any(|d| d.prelude.is_some() && d.name == name))
                {
                    return Err(format!("an exported macro may shadow {name}!"));
                }
                // At the root an exported macro is found by name before a
                // standard one, wherever it is defined.
                self.calls.include_shadow |= exported && include::names(name);
                self.calls.error_shadow |= name == "compile_error";
                let open = src.peek();
                if !opening(open) {
                    return Err("invalid macro_rules definition".into());
                }
                let group = src.group(open)?;
                if open != "{" {
                    src.expect(";")?;
                }
                self.calls.formatting |= formatting;
                if unknown {
                    // An unresolved cfg or custom attribute may change what
                    // name it defines, or expand into other items.
                    return Err(format!(
                        "unresolved attribute on macro '{name}'{}",
                        self.undecided(attributes, module)
                    ));
                }
                // Captured items and visibilities stay opaque in a macro
                // they help to define. A body is read as plain text.
                if group.t.iter().any(rules::opaque_in_definition) {
                    return Err(format!("opaque Rust macro fragment in macro '{name}'"));
                }
                // A name written by a macro with `local_inner_macros` keeps
                // its crate root. The body of a definition is read as plain
                // text, which would lose it.
                if group.t.iter().any(|t| self.home(t).is_some()) {
                    return Err(format!(
                        "unsupported Rust macro '{name}' defined with local_inner_macros"
                    ));
                }
                if exported && self.sources.paths.local.contains_key(name) {
                    self.calls.exported.insert(name.to_owned());
                }
                if exported
                    && self.opts.cargo
                    && let Some(libraries) = self.sources.libraries
                {
                    self.export(name, group, libraries.len(), local_inner)?;
                }
                self.defs.push(Definition {
                    name,
                    prelude: None,
                    home: local_inner.then_some("crate"),
                    site: if self.generated == 0 {
                        Site::Module
                    } else {
                        Site::Generated
                    },
                    foreign: None,
                    body: group.t.into(),
                });
                continue;
            }
            let attrs = &start[..start.len() - src.t.len()];
            let line = src.loc().line;
            let first = src.t.first();
            if let Some(name) = invocation(src) {
                src.expect("!")?;
                let open = src.peek();
                let args = src.group(open)?;
                if open != "{" {
                    src.expect(";")?;
                }
                // An attribute on an invocation is an attribute of the
                // invocation: rustc does not hand it on to the items that
                // come out. A lint level, documentation, `deprecated` and
                // the formatter's `skip` are read as nothing there. Any
                // other could be a macro that rewrites the invocation.
                let inert = !unknown && !exported && !local_inner && !visibility;
                // The standard `compile_error!` under a condition that is
                // not decided: a build in which the condition holds stops
                // there and leaves no object, so in the build that left
                // one the invocation is not there. Nothing is taken from
                // that about the condition anywhere else.
                if name == "compile_error"
                    && !visibility
                    && first.is_some_and(|t| self.home(t).is_none())
                    && !self.defs.iter().any(|d| d.name == name)
                    && self.conditional(cursor(attributes))
                {
                    self.calls.unbuilt = true;
                    continue;
                }
                if !attrs.is_empty() && !inert {
                    return Err(format!(
                        "unsupported attributes on item macro '{name}!'{}",
                        self.undecided(attributes, module)
                    ));
                }
                // rustc's default recursion limit. Matching and
                // transcription still share the per-file work budget.
                if self.generated >= 128 {
                    return Err("Rust item macro expansion limit (128 nested invocations)".into());
                }
                self.calls.formatting |= formatting;
                let home = first.and_then(|t| self.home_of(t, &name));
                let invocation = self.invoke(home, &name, args, line).map_err(|why| {
                    let scope = if module.is_empty() {
                        "crate".into()
                    } else {
                        format!("crate::{module}")
                    };
                    // A $crate path carries a numeric library index internally.
                    let name = match name.split_once("::") {
                        Some((root, path)) if root.starts_with("@$") => format!("$crate::{path}"),
                        _ => name.clone(),
                    };
                    format!("{why} while expanding '{name}!' on line {line} in {scope}")
                })?;
                let Some(generated) = invocation else {
                    if name == "include" && home.is_none() {
                        // Where the file is looked for is only known of an
                        // invocation that is written bare.
                        if !attrs.is_empty() {
                            return Err("unsupported attributes on item macro 'include!'".into());
                        }
                        // No macro of the crate has this name here: it is
                        // the standard one, which reads a file as items.
                        let (items, dir) = self.include(args, line)?;
                        let items = cfg::select(items, self.opts)?;
                        let outer = std::mem::replace(&mut self.dir, dir);
                        self.included += 1;
                        self.items(cursor(&items), out, module, depth + 1)?;
                        self.included -= 1;
                        self.dir = outer;
                        continue;
                    }
                    // An imported macro may itself declare the file
                    // exporting this definition.
                    if self.sources.discovering {
                        self.deferred = true;
                        continue;
                    }
                    let refusal = format!("unsupported Rust item macro '{name}!'");
                    let root = self.sources.paths.root(module, &name);
                    let read = root.as_ref().is_some_and(|root| {
                        let path = self.opts.dependencies.get(root);
                        path.is_some_and(|path| self.sources.libraries.is_some_and(|read| read.contains_key(path)))
                    });
                    return Err(match unread::origin(self.opts, root.as_deref(), read) {
                        Some(origin) => format!("{refusal}: {origin}"),
                        None => refusal,
                    });
                };
                return cfg::select(generated, self.opts).map(Some);
            }
            let before = src.t;
            let (mut head, body) = src.item()?;
            let whole = &before[..before.len() - src.t.len()];
            if head.eat("pub") && head.peek() == "(" {
                head.group("(")?;
            }
            if head.peek() == "use" {
                if self.generated != 0 || self.included != 0 {
                    self.calls.generated_imports.insert(module.into());
                }
                if self.sources.libraries.is_some() {
                    let mut import = head;
                    import.next()?;
                    if import.t.is_empty()
                        && let Some(group) = body
                    {
                        import = group;
                    }
                    self.sources
                        .paths
                        .check_import(&mut self.calls, module, import, &self.defs)?;
                }
                if whole.iter().any(|t| matches!(t.text, "cfg" | "r#cfg")) {
                    return Err("a Rust import may shadow cfg!".into());
                }
            }
            let import = macro_use.is_some();
            if let Some(range) = macro_use {
                if head.peek() == "extern" && head.t.get(1).is_some_and(|t| t.text == "crate") {
                    // The root file's own declarations were imported before
                    // its first item. One that an expansion produced, or a
                    // module holds, comes after uses that did not see it.
                    if !root {
                        return Err("unsupported Rust #[macro_use] import".into());
                    }
                } else if head.peek() != "mod" || selected.is_some() {
                    return Err("unsupported Rust #[macro_use] import".into());
                }
                let start = out.len();
                out.extend_from_slice(&attrs[..range.start]);
                out.extend_from_slice(&attrs[range.end..]);
                // In particular, an unresolved cfg must not expose definitions.
                let export = cursor(&out[start..]).attributes(module, &mut String::new())?;
                if let Some(why) = export.left_out(self.opts) {
                    return Err(format!("unresolved attribute on Rust #[macro_use] module: {why}"));
                }
            } else {
                out.extend_from_slice(attrs);
            }
            if test && head.peek() == "fn" && self.opts.check("test") == Some(false) {
                // Keep the attributes for the shadowing check. The item
                // reader leaves this function out, body and all.
                out.extend_from_slice(whole);
            } else if head.eat("mod") {
                let child = modules::join(module, head.ident()?);
                if let Some(body) = body {
                    // With #[macro_use] the attributes were looked at above.
                    let left_out = if import {
                        None
                    } else {
                        cursor(attrs)
                            .attributes(module, &mut String::new())?
                            .left_out(self.opts)
                    };
                    out.extend_from_slice(&whole[..whole.len() - body.t.len() - 1]);
                    let mark = self.defs.len();
                    let outside = self.left_out.len();
                    self.left_out.extend(left_out);
                    self.items(body, out, &child, depth + 1)?;
                    self.left_out.truncate(outside);
                    if !import {
                        self.defs.truncate(mark);
                    }
                    out.push(whole.last().unwrap().clone());
                } else {
                    // Where the file of a module declared in an included
                    // file is looked for is not the including file's rule.
                    if self.included > 0 {
                        return Err(format!("the file of module '{child}' is declared in an included file"));
                    }
                    out.extend_from_slice(whole);
                    self.remaining = self
                        .remaining
                        .checked_sub(self.defs.len())
                        .ok_or("Rust macro scope limit")?;
                    self.children.insert(child.clone(), self.defs.clone());
                    if import {
                        let Some(text) = self.sources.files.get(child.as_str()) else {
                            self.missing = Some(child);
                            break;
                        };
                        // Only the definitions escape. The loader keeps the
                        // child's own items and descendants in its source file.
                        let tokens = cfg::select(super::lex::lex_as(text, self.opts.edition)?, self.opts)?;
                        let children = std::mem::take(&mut self.children);
                        let exports = std::mem::take(&mut self.exports);
                        let dir = self
                            .sources
                            .dirs
                            .get(child.as_str())
                            .copied()
                            .unwrap_or(std::path::Path::new(""));
                        let outer = std::mem::replace(&mut self.dir, dir.to_owned());
                        self.items(cursor(&tokens), &mut Vec::new(), &child, depth + 1)?;
                        self.dir = outer;
                        self.children = children;
                        self.exports = exports;
                    }
                }
            } else if let Some(body) = body {
                out.extend_from_slice(&whole[..whole.len() - body.t.len() - 1]);
                // Unsafe traits and impls contain associated items too.
                // Keep the original header in the expanded source.
                head.eat("unsafe");
                if matches!(head.peek(), "impl" | "trait") {
                    let mark = self.defs.len();
                    self.items(body, out, module, depth + 1)?;
                    self.defs.truncate(mark);
                } else if head.peek() == "enum" || head.t.iter().any(|t| t.text == "fn") {
                    let mark = self.defs.len();
                    let context = if head.peek() != "enum" && self.generated == 0 {
                        ExpressionContext::Function
                    } else {
                        ExpressionContext::Operand
                    };
                    if head.peek() != "enum" && body.peek() == "use" {
                        self.block_imports = modules::Names::leading_imports(body).unwrap_or_default();
                    }
                    let start = out.len();
                    self.expression_tokens(body, out, depth + 1, context)?;
                    if !self.used_imports.is_empty() {
                        // Include any names generated by expansions. A nested
                        // module does not inherit the block's use statements.
                        let expanded = &out[start..];
                        let names = unread::block_bindings(expanded, 0);
                        let nested = expanded.iter().any(|t| t.text == "mod");
                        for name in self.used_imports.drain() {
                            let binding = names.get(name.as_str());
                            let expected = self.block_imports.get(&name);
                            if binding.is_some_and(Option::is_none)
                                || binding.and_then(Option::as_ref) != expected
                                || nested && expected.is_some()
                            {
                                return Err(format!("ambiguous Rust block macro path through '{name}'"));
                            }
                        }
                    }
                    self.block_imports.clear();
                    self.defs.truncate(mark);
                } else {
                    out.extend_from_slice(body.t);
                }
                out.push(whole.last().unwrap().clone());
            } else if matches!(head.peek(), "const" | "static")
                && let Some(pos) = whole.iter().position(|t| t.text == "=")
            {
                // A textual macro can hide an imported offset_of! even
                // when the invocation occurs in a constant initializer.
                out.extend_from_slice(&whole[..=pos]);
                let mark = self.defs.len();
                self.expressions(cursor(&whole[pos + 1..]), out, depth + 1)?;
                self.defs.truncate(mark);
            } else {
                out.extend_from_slice(whole);
            }
        }
        Ok(None)
    }

    /// Whether the attributes of an item are conditions, of which one at
    /// least is not decided and none is known to fail, beside lint
    /// levels: the item is there in some builds only. `cfg` is built in,
    /// and no macro can have its name.
    fn conditional(&self, mut attrs: Tokens<'_, 's>) -> bool {
        let mut open = false;
        while attrs.eat("#") {
            let Ok(mut attr) = attrs.group("[") else {
                return false;
            };
            let key = attr.peek();
            let args = attr.next().and_then(|_| attr.group("("));
            match key {
                "cfg" if attr.t.is_empty() => match args.and_then(|args| cfg::expression(args, self.opts)) {
                    Ok(None) => open = true,
                    Ok(Some(true)) => {}
                    _ => return false,
                },
                "allow" | "deny" | "warn" | "forbid" | "expect" if args.is_ok() && attr.t.is_empty() => {}
                _ => return false,
            }
        }
        open && attrs.t.is_empty()
    }

    /// What to add to a refusal that the attributes of an item cause,
    /// where one of them is a condition that is not decided.
    fn undecided(&self, attrs: &[Token<'s>], module: &str) -> String {
        let read = cursor(attrs).attributes_with(module, &mut String::new(), Some(self.opts));
        let why = match read {
            Ok(export) => export.undecided(self.opts),
            Err(why) => why.split_once("'cfg_attr': ").map(|(_, rest)| rest.to_owned()),
        };
        why.map(|why| format!(": {why}")).unwrap_or_default()
    }

    /// The crate root of the macro that wrote this name, where that macro
    /// has `local_inner_macros`. Only a name in the transcriber of the macro
    /// carries the context of its expansion: a captured one keeps its own.
    fn home(&self, name: &Token<'s>) -> Option<&'s str> {
        let (text, context) = name.local.as_deref()?.rsplit_once('$')?;
        if text != name.text {
            return None;
        }
        self.homes.get(&context.parse().ok()?).copied()
    }

    /// The same for the first token of an invocation. A path is looked up
    /// as written.
    fn home_of(&self, first: &Token<'s>, name: &str) -> Option<&'s str> {
        if name.contains("::") {
            return None;
        }
        self.home(first)
    }

    /// With `home`, the name is one a macro with `local_inner_macros` wrote:
    /// it is `$crate::name!` of that macro's crate, a path. Neither the
    /// textual scope nor a #[macro_use] import nor the standard library
    /// supplies such a macro.
    fn invoke(
        &mut self,
        home: Option<&'s str>,
        name: &str,
        args: Tokens<'_, 's>,
        line: u32,
    ) -> Result<Option<Vec<Token<'s>>>> {
        if home.is_none() && name == "cfg" {
            return Ok(cfg::expression(args, self.opts)?.map(|b| {
                vec![Token {
                    fragment: None,
                    local: None,
                    text: if b { "true" } else { "false" },
                    line,
                }]
            }));
        }
        let Some(def) = self.definition(home, name)?.filter(|def| !def.opaque()) else {
            return Ok(None);
        };
        if matches!(def.site, Site::UnresolvedBlock)
            || matches!(def.site, Site::Block)
                && def
                    .body
                    .iter()
                    .chain(args.t)
                    .any(|t| matches!(t.text, "impl" | "macro_rules" | "#" | "mod"))
        {
            return Err(format!("the Rust macro '{name}!' is defined in a block"));
        }
        self.transcribe(&def, args, line).map(Some)
    }

    /// The definition a name has where it is invoked: the one in the
    /// textual scope, then the one its path or an import gives, then one
    /// that #[macro_use] brought.
    fn definition(&mut self, home: Option<&'s str>, name: &str) -> Result<Option<Definition<'s>>> {
        if let Some(home) = home {
            let path = format!("{home}::{name}");
            return self.sources.paths.definition(
                &mut self.calls,
                &self.module,
                &path,
                &mut self.imports,
                &mut self.remaining,
            );
        }
        let lexical = self.defs.iter().rev().find(|d| d.name == name);
        if let Some(origin) = lexical.and_then(|d| d.prelude.as_ref()) {
            self.calls
                .prelude
                .insert((self.module.clone(), name.into()), origin.clone());
        }
        if let Some(def) = lexical.filter(|d| d.prelude.is_none()) {
            return Ok(Some(def.clone()));
        }
        let lexical = lexical.cloned();
        let found = self.sources.paths.definition(
            &mut self.calls,
            &self.module,
            name,
            &mut self.imports,
            &mut self.remaining,
        )?;
        Ok(found.or(lexical))
    }

    /// An invocation in a block that is not expanded leaves its function
    /// unread, and the crate is read without what the macro makes. That
    /// is the crate rustc compiled only where the macro can make no item
    /// that reaches outside the block: its definition is in hand, and
    /// neither it nor the arguments hold what such an item is written with.
    fn unread(&mut self, home: Option<&'s str>, name: &str, args: Tokens<'_, 's>, line: u32) -> Result<()> {
        if self.sources.discovering {
            return Ok(());
        }
        match self.definition(home, name) {
            Ok(Some(def)) if !def.opaque() && unread::itemless(&def.body, args.t) => Ok(()),
            // The definition is in hand, and an expansion of it could
            // still hold an item that is not read.
            Ok(Some(def)) if !def.opaque() => Err(format!(
                "{}: its expansion is not read, and its definition or its arguments hold `impl`, \
                 `macro_rules`, an attribute or another macro",
                unread::refusal(name, line)
            )),
            _ => Err(unread::refusal(name, line)),
        }
    }

    fn transcribe(&mut self, def: &Definition<'s>, args: Tokens<'_, 's>, line: u32) -> Result<Vec<Token<'s>>> {
        self.context = self.context.checked_add(1).ok_or("Rust macro invocation limit")?;
        if let Some(home) = def.home {
            self.homes.insert(self.context, home);
        }
        // What a macro of a crate of another edition writes keeps that
        // edition. From here on the crate has tokens of more than one.
        let ours = self.opts.edition;
        if def.foreign.is_some_and(|theirs| theirs.is_none() || theirs != ours) {
            self.calls.mixed = true;
        }
        // How a C string literal and a raw lifetime split into tokens goes
        // by the edition of the crate that wrote them. Where that is not
        // known they were lexed as one token, which is not what an arm
        // counts or compares before Rust 2021.
        let untold = |known: bool, tokens: &[Token<'s>]| !known && tokens.iter().any(|t| split_before_2021(t.text));
        if untold(def.foreign.unwrap_or(ours).is_some(), &def.body) || untold(ours.is_some(), args.t) {
            return Err(UNTOLD_TOKENS.into());
        }
        // Generated definitions can mix captured tokens with the
        // generator's own tokens. Their spans are unavailable here.
        let edition = match def.site {
            Site::Generated => None,
            Site::Block if self.calls.mixed => None,
            _ => def.foreign.unwrap_or(ours),
        };
        rules::expand(
            cursor(&def.body),
            args,
            edition,
            line,
            self.context,
            &mut self.remaining,
        )
    }

    fn expressions(&mut self, src: Tokens<'_, 's>, out: &mut Vec<Token<'s>>, depth: usize) -> Result<()> {
        self.expression_tokens(src, out, depth, ExpressionContext::Operand)
    }

    // Only a leading :: in a source statement is known here to start an
    // absolute path. In particular it cannot follow a qualified type or
    // come from another edition's macro. From 2018 it bypasses local names.
    fn rooted_call(&self, src: &mut Tokens<'_, 's>) -> Option<String> {
        let mut call = *src;
        if !call.eat("::") || self.opts.edition? < 2018 || !self.opts.dependencies.contains_key(call.peek()) {
            return None;
        }
        let path = invocation(&mut call)?;
        if !path.contains("::") {
            return None;
        }
        *src = call;
        Some(format!("@{path}"))
    }

    fn expression_tokens(
        &mut self,
        mut src: Tokens<'_, 's>,
        out: &mut Vec<Token<'s>>,
        depth: usize,
        context: ExpressionContext,
    ) -> Result<()> {
        if depth > 40 {
            return Err("Rust expression macro expansion limit".into());
        }
        let mut qualified = false;
        let statements = context == ExpressionContext::Function;
        let mut boundary = statements;
        let original_len = src.t.len();
        // Walk delimiter groups iteratively. Parentheses and blocks in
        // a transcribed expression cost no macro recursion, and leaving
        // each group must restore the definitions visible on entry.
        let mut pending = Vec::new();
        loop {
            if src.t.is_empty() {
                let Some((rest, close, mark)) = pending.pop() else {
                    return Ok(());
                };
                self.groups -= 1;
                self.defs.truncate(mark);
                out.push(close);
                src = rest;
                qualified = false;
                boundary = false;
                continue;
            }
            let block_statement = boundary;
            let statement = boundary && pending.is_empty();
            boundary = statements && src.peek() == ";" && pending.last().is_none_or(|(_, close, _)| close.text == "}");
            let start = src.t;
            let line = src.loc().line;
            if let Some(def) = block_definition(&mut src, statement) {
                if def.name == "cfg" {
                    return Err("a macro definition shadows cfg!".into());
                }
                // A local from the definition site could have been
                // shadowed at the call. Keep the definition in that case:
                // its function remains unread, while its expansions are
                // still checked for items reaching outside the block.
                if !matches!(def.site, Site::Block) || !rules::independent(cursor(&def.body)) {
                    out.extend_from_slice(&start[..start.len() - src.t.len()]);
                }
                self.defs.push(def);
                boundary = statement;
                qualified = false;
            } else if let Some(name) =
                invocation(&mut src).or_else(|| if statement { self.rooted_call(&mut src) } else { None })
            {
                let len = start.len() - src.t.len();
                let leaf = name.rsplit("::").next().unwrap();
                src.expect("!")?;
                let args = src.group(src.peek())?;
                let home = if qualified {
                    None
                } else {
                    self.home_of(&start[0], &name)
                };
                let target = name
                    .split_once("::")
                    .and_then(|(first, rest)| self.block_imports.get(first).map(|path| modules::join(path, rest)));
                let path = target.as_deref().unwrap_or(&name);
                let expansion = if qualified {
                    Ok(None)
                } else {
                    self.invoke(home, path, args, line)
                };
                // A path expanded from module scope must not be shadowed
                // by an import of a nested block, even one declared later.
                if !matches!(expansion, Ok(None))
                    && let Some((first, _)) = name.split_once("::")
                    && !matches!(first, "crate" | "self" | "super")
                    && !first.starts_with('@')
                {
                    self.used_imports.insert(first.into());
                }
                if let Ok(Some(generated)) = expansion {
                    // A macro used as an expression contributes one operand.
                    // Parentheses preserve that boundary in a larger expression.
                    out.push(Token {
                        fragment: None,
                        local: None,
                        text: "(",
                        line,
                    });
                    // A statement macro may produce a conditional block.
                    // Its cfg belongs to the invoking crate. Only evaluate
                    // it after matching, before expanding nested calls.
                    // A wrapper can forward the entire statement to
                    // another macro, leaving the semicolon at the call.
                    // Never propagate this into an operand of an expression.
                    let complete = block_statement && src.peek() == ";"
                        || context == ExpressionContext::Statement && start.len() == original_len && src.t.is_empty();
                    let mut selected = Vec::new();
                    let body = if complete && generated.first().is_some_and(|t| t.text == "#") {
                        cfg::statements(cursor(&generated), self.opts, &mut selected)?;
                        cursor(&selected)
                    } else {
                        cursor(&generated)
                    };
                    let next = if complete {
                        ExpressionContext::Statement
                    } else {
                        ExpressionContext::Operand
                    };
                    self.expression_tokens(body, out, depth + 1, next)?;
                    out.push(Token {
                        fragment: None,
                        local: None,
                        text: ")",
                        line,
                    });
                } else if home.is_some() || expansion.is_err() && name != "cfg" {
                    // A textual definition has precedence over every
                    // imported and prelude macro. Never let a failed
                    // expansion be recognized later as a builtin.
                    let untold = match expansion.as_ref().err().map(String::as_str) {
                        Some(UNTOLD_TOKENS) => Some(UNTOLD_TOKENS),
                        Some(UNTOLD_EXPR) => Some(UNTOLD_EXPR),
                        _ => None,
                    };
                    self.unread(home, path, args, line).map_err(|why| match untold {
                        Some(rule) => format!("{why}: {rule}"),
                        None => why,
                    })?;
                    let text = untold.unwrap_or("<unexpanded>");
                    out.push(Token {
                        text,
                        ..start[0].clone()
                    });
                } else if builtin::standard(leaf) {
                    out.extend_from_slice(&start[..len + 2]);
                    self.standard_args(leaf, args, line, out, depth + 1)?;
                    out.push(start[args.t.len() + len + 2].clone());
                } else {
                    out.extend_from_slice(&start[..start.len() - src.t.len()]);
                }
                qualified = false;
            } else if opening(src.peek()) {
                if self.groups >= 64 {
                    return Err("Rust expression group nesting limit".into());
                }
                boundary = statements && src.peek() == "{";
                let body = src.group(src.peek())?;
                out.push(start[0].clone());
                pending.push((src, start[body.t.len() + 1].clone(), self.defs.len()));
                self.groups += 1;
                src = body;
                qualified = false;
            } else {
                qualified = src.peek() == "::";
                out.push(start[0].clone());
                src.next()?;
            }
        }
    }
}
