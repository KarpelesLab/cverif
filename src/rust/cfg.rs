//! Conditional compilation on source items. A missing answer remains
//! unknown unless the caller supplied a complete configuration.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// Build inputs for a Rust crate. Unspecified flags are unknown by default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Options {
    /// The build's `--crate-name`, overriding the source file stem.
    pub crate_name: Option<String>,
    /// Predicates supplied by the build, e.g. `feature="fast"`.
    pub cfg: BTreeSet<String>,
    /// The supplied predicates describe all enabled configuration options.
    pub complete: bool,
    /// Ordinary integer arithmetic is checked for overflow by the build.
    pub overflow_checks: bool,
    pub(crate) char_empty: Option<u32>,
    pub(crate) enum_empty: std::collections::BTreeMap<String, u64>,
    pub(crate) option_arrays: BTreeSet<u32>,
    pub(crate) result_niches: BTreeMap<String, BTreeMap<TypeId, u32>>,
    pub(crate) layouts: std::collections::BTreeMap<String, layout::Layout>,
    pub(crate) returns: std::collections::BTreeMap<String, tagged::ReturnVariant>,
    pub(crate) rust_src: Option<standard::Sources>,
    pub(crate) cargo: bool,
    /// Cargo metadata gives all normal dependency edges. The manifest
    /// fallback can only identify individual local path dependencies.
    pub(crate) resolved_graph: bool,
    /// Original Cargo root when the checked text is a supplied rustc expansion.
    pub(crate) expanded_from: Option<std::path::PathBuf>,
    /// A same-named Cargo dependency supplies all runtime definitions.
    pub(crate) reexport_only: bool,
    pub(crate) dependencies: std::collections::BTreeMap<String, std::path::PathBuf>,
    /// Names the build gives to dependencies whose library was not read (a
    /// procedural macro crate). Such a name is taken: it is no standard crate.
    pub(crate) opaque_dependencies: BTreeSet<String>,
    /// Those of them that Cargo's messages show to be procedural macro
    /// crates. Some roots declare only explicit derive names. No body
    /// of a procedural macro is ever executed or translated.
    pub(crate) proc_macro_dependencies: std::collections::BTreeMap<String, Option<Arc<BTreeSet<String>>>>,
    /// The edition rustc compiled the crate with, where the build says:
    /// Cargo's messages, or `--edition`. Unknown otherwise, and then
    /// only what reads the same in every edition is read.
    pub(crate) edition: Option<u16>,
    /// The build links several packages under this crate's name. This is
    /// the name the items of this one go by here, unlike that of any crate.
    pub(crate) instance: Option<String>,
    /// The directory the build script of this package wrote to, which is
    /// what `env!("OUT_DIR")` gave the compiler. Cargo's messages record
    /// it. Unknown where they name none, or more than one for the package.
    pub(crate) out_dir: Option<String>,
}

impl Options {
    /// Add a single `--cfg` argument or line of `rustc --print cfg` output.
    pub fn add_cfg(&mut self, flag: &str) -> Result<()> {
        let tokens = lex::lex(flag)?;
        let mut c = cursor(&tokens);
        let name = c.ident()?;
        let key = key(name, &mut c)?;
        c.done()?;
        self.cfg.insert(key);
        Ok(())
    }

    /// The build's `--edition`: 2015, 2018, 2021 or 2024.
    pub fn set_edition(&mut self, year: &str) -> Result<()> {
        self.edition = Some(edition(year).ok_or_else(|| format!("unknown Rust edition '{year}'"))?);
        Ok(())
    }

    pub(crate) fn check(&self, key: &str) -> Option<bool> {
        if self.cfg.contains(key) {
            return Some(true);
        }
        if self.complete || self.cargo && (key.starts_with("feature=") || matches!(key, "test" | "debug_assertions")) {
            return Some(false);
        }
        // These properties hold for every target supported by cverif.
        let (name, value) = key.split_once('=')?;
        Some(
            value
                == match name {
                    "target_pointer_width" => "\"32\"",
                    "target_endian" => "\"little\"",
                    "target_arch" => "\"arm\"",
                    _ => return None,
                },
        )
    }

    pub(crate) fn crate_id(&self, file: &str) -> Result<String> {
        let krate = match &self.crate_name {
            Some(k) => k.clone(),
            None => std::path::Path::new(file)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .replace('-', "_"),
        };
        if let Some(k) = &self.crate_name
            && (k.is_empty() || !k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
        {
            return Err(format!("invalid Rust crate name '{k}'"));
        }
        Ok(krate)
    }
}

pub(super) fn cursor<'a, 's>(tokens: &'a [Token<'s>]) -> Tokens<'a, 's> {
    Tokens {
        t: tokens,
        file: 0,
        end: tokens.last().map_or(1, |t| t.line),
    }
}

fn key(name: &str, c: &mut Tokens<'_, '_>) -> Result<String> {
    if !c.eat("=") {
        return Ok(name.to_string());
    }
    let s = c.next()?;
    if !s.starts_with('"') || !s.ends_with('"') || s.contains('\\') {
        return Err("expected an unescaped string in Rust cfg".into());
    }
    Ok(format!("{name}={s}"))
}

// Rust cfg lists can be empty or have a trailing comma. Keep an unknown
// predicate unless a known entry settles the entire conjunction/disjunction.
fn predicate(c: &mut Tokens<'_, '_>, opts: &Options, depth: u32) -> Result<Option<bool>> {
    if depth > 64 {
        return Err("Rust cfg nesting limit".into());
    }
    let name = c.ident()?;
    if c.peek() != "(" {
        return match name {
            "true" => Ok(Some(true)),
            "false" => Ok(Some(false)),
            _ => Ok(opts.check(&key(name, c)?)),
        };
    }
    let mut inner = c.group("(")?;
    if name == "not" {
        let value = predicate(&mut inner, opts, depth + 1)?;
        inner.eat(",");
        inner.done()?;
        return Ok(value.map(|b| !b));
    }
    if name != "any" && name != "all" {
        return Ok(None);
    }
    let all = name == "all";
    let mut ans = Some(all);
    while !inner.t.is_empty() {
        let x = predicate(&mut inner, opts, depth + 1)?;
        if x == Some(!all) || (x.is_none() && ans != Some(!all)) {
            ans = x;
        }
        if !inner.eat(",") {
            inner.done()?;
        }
    }
    Ok(ans)
}

/// An edition by the year rustc and Cargo write it with.
pub(crate) fn edition(year: &str) -> Option<u16> {
    match year {
        "2015" => Some(2015),
        "2018" => Some(2018),
        "2021" => Some(2021),
        "2024" => Some(2024),
        _ => None,
    }
}

/// What is known of the edition where the meaning of a text depends on it.
/// rustc reads two kinds of rule by it. The prelude is that of the crate,
/// whatever wrote the code. Every other rule goes by the edition of the
/// tokens it is written with, and a token a macro writes keeps the edition
/// of the crate that defines the macro (measured with rustc 1.101 for an
/// import path, a block and its tail, an `if let`, a closure and
/// `into_iter` on an array, each written by a macro of another edition).
/// So a crate that expands such a macro has tokens of more than one
/// edition. Which token is whose is not followed: every rule of the second
/// kind is then read only where the editions agree, as it is where no
/// edition was given at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Edition {
    /// The edition of the crate.
    pub krate: Option<u16>,
    /// The edition of every token of the crate, where they have one.
    pub tokens: Option<u16>,
}

impl Edition {
    const UNKNOWN: &str = "and the edition is not known: give --edition, or the messages of the Cargo build";
    const MIXED: &str = "and the crate expands a macro of a crate of another edition, whose tokens keep that edition:                          which edition each token has is not followed";

    /// `mixed`: a macro of a crate of another edition, or of one whose
    /// edition is not known, was expanded in the crate.
    pub(crate) fn new(krate: Option<u16>, mixed: bool) -> Self {
        Self {
            krate,
            tokens: krate.filter(|_| !mixed),
        }
    }

    /// The end of a refusal for a rule that goes by the tokens, where
    /// they have no one edition.
    pub(crate) fn untold(&self) -> &'static str {
        match self.krate {
            Some(_) => Self::MIXED,
            None => Self::UNKNOWN,
        }
    }

    /// The same for a rule that goes by the crate.
    pub(crate) fn untold_crate() -> &'static str {
        Self::UNKNOWN
    }
}

/// The predicates of a condition that the build options leave open. One
/// with arguments of its own, such as `version("1.80")`, is not evaluated
/// at all, and is given with them.
fn open(c: &mut Tokens<'_, '_>, opts: &Options, depth: u32, out: &mut BTreeSet<String>) -> Result<()> {
    if depth > 64 {
        return Err("Rust cfg nesting limit".into());
    }
    let name = c.ident()?;
    if c.peek() != "(" {
        if !matches!(name, "true" | "false") {
            let key = key(name, c)?;
            if opts.check(&key).is_none() {
                out.insert(key);
            }
        }
        return Ok(());
    }
    let mut inner = c.group("(")?;
    if !matches!(name, "not" | "any" | "all") {
        out.insert(format!("{name}({})", spell(inner.t)));
        return Ok(());
    }
    while !inner.t.is_empty() {
        open(&mut inner, opts, depth + 1, out)?;
        if !inner.eat(",") {
            inner.done()?;
        }
    }
    Ok(())
}

/// The tokens of a condition as one would write them.
fn spell(tokens: &[Token<'_>]) -> String {
    let mut text = String::new();
    for token in tokens {
        match token.text {
            "=" => text.push_str(" = "),
            "," => text.push_str(", "),
            other => text.push_str(other),
        }
    }
    // A comma may end the list.
    if let Some(list) = text.strip_suffix(", ") {
        text.truncate(list.len());
    }
    text
}

/// What to say of a `#[cfg]` that is not decided: the condition, the
/// predicates the build options leave open, and the options that settle
/// them. `--cfg` gives a predicate the build set. Only a complete list
/// (`--rust-cfg`), or Cargo's record of the features, says that one was
/// not set.
pub(super) fn remedy(condition: Tokens<'_, '_>, opts: &Options) -> String {
    undecided("cfg", condition, opts)
}

/// The same for the condition that begins the arguments of a `cfg_attr`.
/// Where the build options are not at hand, every predicate of it is
/// named but those that hold of any target read here.
pub(super) fn remedy_attr(args: Tokens<'_, '_>, opts: Option<&Options>) -> String {
    match opts {
        Some(opts) => undecided("cfg_attr", args, opts),
        None => undecided("cfg_attr", args, &Options::default()),
    }
}

fn undecided(attribute: &str, condition: Tokens<'_, '_>, opts: &Options) -> String {
    let mut predicates = BTreeSet::new();
    let mut c = condition;
    let read = open(&mut c, opts, 0, &mut predicates);
    // What follows the condition of a `cfg_attr` is the attributes.
    let spelled = match read {
        Ok(()) if c.t.first().is_some_and(|t| t.text == ",") && c.t.len() > 1 => {
            format!("{}, ...", spell(&condition.t[..condition.t.len() - c.t.len()]))
        }
        _ => spell(condition.t),
    };
    let mut text = format!("the condition #[{attribute}({spelled})] is not decided");
    if read.is_err() || predicates.is_empty() {
        return text;
    }
    let (evaluated, opaque): (Vec<_>, Vec<_>) = predicates.iter().partition(|p| !p.ends_with(')'));
    if let Some(first) = opaque.first() {
        text.push_str(&format!(": '{first}' is not evaluated"));
        return text;
    }
    let flags = evaluated
        .iter()
        .map(|p| format!("--cfg '{p}'"))
        .collect::<Vec<_>>()
        .join(", ");
    text.push_str(&if evaluated.len() == 1 {
        format!(
            ": {flags} says that the build set it, and only the complete list of the build (--rust-cfg) \
             says that it did not"
        )
    } else {
        format!(
            ": {flags} say which of them the build set, and only the complete list of the build \
             (--rust-cfg) says which it did not"
        )
    });
    let recorded = |p: &&String| p.starts_with("feature=") || matches!(p.as_str(), "test" | "debug_assertions");
    if !opts.cargo && evaluated.iter().any(recorded) {
        text.push_str("; --cargo-messages gives what a Cargo build set");
    }
    text
}

/// Whether the arguments of `#![feature(...)]` name only gates of rustdoc:
/// `doc_cfg`, `doc_auto_cfg` and `doc_cfg_hide`. Each lets attributes be
/// written that say how the documentation shows what an item is available
/// with (`#[doc(cfg(...))]`, `#[doc(auto_cfg)]`, `#[doc(cfg_hide(...))]`:
/// The Rust Unstable Book), which are `doc` attributes, read from nowhere.
/// No rule an item is compiled by changes with one of these gates (rustc
/// 1.101 emits the same code for a crate with and without `doc_cfg`), so
/// the crate reads the same with and without the attribute. Any other
/// gate may change what the items mean and is not accepted.
pub(super) fn documentation_gates(mut args: Tokens<'_, '_>) -> bool {
    while let Ok("doc_cfg" | "doc_auto_cfg" | "doc_cfg_hide") = args.ident() {
        if args.t.is_empty() {
            return true;
        }
        if !args.eat(",") {
            return false;
        }
        if args.t.is_empty() {
            return true;
        }
    }
    false
}

/// Whether every attribute that a `cfg_attr` with these arguments could
/// add is one the reader takes nothing from: a lint level, `doc`,
/// `inline`, `cold`, `must_use`, `deprecated`, at the head of a file
/// `no_std` or a `feature` of rustdoc's gates, or another `cfg_attr` of
/// only such. Each is built in, so no macro has its name, and an item
/// reads the same with and without it.
pub(super) fn adds_nothing(mut args: Tokens<'_, '_>, inner: bool, depth: u32) -> bool {
    if depth > 16 || predicate(&mut args, &Options::default(), 0).is_err() || args.t.is_empty() {
        return false;
    }
    while args.eat(",") && !args.t.is_empty() {
        let Ok(key) = args.ident() else { return false };
        if key == "feature" {
            if !inner || !args.group("(").is_ok_and(documentation_gates) {
                return false;
            }
            continue;
        }
        let nested = match key {
            "allow" | "expect" | "warn" | "deny" | "forbid" | "doc" | "inline" | "cold" | "must_use" | "deprecated" => {
                false
            }
            "no_std" if inner => false,
            "cfg_attr" => true,
            _ => return false,
        };
        // The value of the attribute: `= literal`, or one group.
        if args.eat("=") {
            if args.next().is_err() {
                return false;
            }
        } else if args.peek() == "(" {
            let Ok(group) = args.group("(") else { return false };
            if nested && !adds_nothing(group, inner, depth + 1) {
                return false;
            }
        } else if nested {
            return false;
        }
    }
    args.t.is_empty()
}

/// The condition that begins the arguments of a `cfg_attr`.
pub(super) fn condition(args: &mut Tokens<'_, '_>, opts: &Options) -> Result<Option<bool>> {
    predicate(args, opts, 0)
}

/// The cfg! expression uses exactly the same predicates as attributes.
pub(super) fn expression(mut args: Tokens<'_, '_>, opts: &Options) -> Result<Option<bool>> {
    let result = predicate(&mut args, opts, 0)?;
    args.eat(",");
    args.done()?;
    Ok(result)
}

fn attribute<'a>(
    attr: Tokens<'_, 'a>,
    outer: &[Token<'a>],
    opts: &Options,
    out: &mut Vec<Token<'a>>,
    depth: u32,
) -> Result<bool> {
    if depth > 64 {
        return Err("Rust cfg_attr nesting limit".into());
    }
    let mut c = attr;
    let kind = c.peek();
    if matches!(kind, "cfg" | "cfg_attr") && c.t.get(1).is_some_and(|t| t.text == "(") {
        c.next()?;
        let mut args = c.group("(")?;
        c.done()?;
        let enabled = predicate(&mut args, opts, 0)?;
        if kind == "cfg" {
            args.eat(",");
            args.done()?;
            if let Some(v) = enabled {
                return Ok(v);
            }
        } else if let Some(v) = enabled {
            args.expect(",")?;
            if !v {
                return Ok(true);
            }
            while !args.t.is_empty() {
                let tokens = args.t;
                while !args.t.is_empty() && args.peek() != "," {
                    match args.peek() {
                        g @ ("(" | "[" | "{") => {
                            args.group(g)?;
                        }
                        _ => {
                            args.next()?;
                        }
                    }
                }
                let sub = &tokens[..tokens.len() - args.t.len()];
                if !attribute(cursor(sub), outer, opts, out, depth + 1)? {
                    return Ok(false);
                }
                args.eat(",");
            }
            return Ok(true);
        }
    }
    // Preserve the actual attribute, including unresolved cfg. The parser
    // cannot prove a definition that the build may have selected differently.
    out.extend_from_slice(outer);
    out.extend_from_slice(attr.t);
    out.push(Token {
        fragment: None,
        local: None,
        text: "]",
        line: attr.end,
    });
    Ok(true)
}

// Filter a complete variant, including its discriminant and trailing comma.
// Unknown predicates remain as attributes and keep the enum unsupported.
fn variants<'a>(mut c: Tokens<'_, 'a>, opts: &Options, out: &mut Vec<Token<'a>>) -> Result<()> {
    while !c.t.is_empty() {
        let start = out.len();
        let mut enabled = true;
        while c.peek() == "#" {
            let outer = c.t;
            c.next()?;
            let attr = c.group("[")?;
            enabled &= attribute(attr, &outer[..2], opts, out, 0)?;
        }
        let tokens = c.t;
        c.variant_item()?;
        if enabled {
            out.extend_from_slice(&tokens[..tokens.len() - c.t.len()]);
        } else {
            out.truncate(start);
        }
    }
    Ok(())
}

// Recognize a whole statement before removing any of it. In particular, a
// brace group inside a let initializer, a macro's input or a call argument
// does not end the statement. Leave more complex forms for the parser.
fn statement_end<'t, 's>(mut c: Tokens<'t, 's>) -> Option<Tokens<'t, 's>> {
    if c.peek() == "{" {
        c.group("{").ok()?;
        if matches!(c.peek(), "." | "?") {
            return None;
        }
        c.eat(";");
    } else if c.eat("let") {
        while !c.eat(";") {
            match c.peek() {
                g @ ("(" | "[" | "{") => {
                    c.group(g).ok()?;
                }
                _ => {
                    c.next().ok()?;
                }
            }
        }
    } else {
        c.eat("::");
        c.ident().ok()?;
        while c.eat("::") {
            c.ident().ok()?;
        }
        c.eat("!");
        c.group("(").ok()?;
        c.expect(";").ok()?;
    }
    Some(c)
}

/// Select statements at the outer level of a function before looking for
/// macros and impls. A disabled statement can name a crate absent from the
/// build. Never interpret attributes in arbitrary nested token trees.
pub(super) fn statements<'a>(mut c: Tokens<'_, 'a>, opts: &Options, out: &mut Vec<Token<'a>>) -> Result<()> {
    let mut boundary = true;
    while !c.t.is_empty() {
        let before = c.t;
        if boundary && c.peek() == "#" && c.t.get(1).is_some_and(|t| t.text == "[") {
            let start = out.len();
            let mut after = c;
            let mut enabled = true;
            while after.peek() == "#" && after.t.get(1).is_some_and(|t| t.text == "[") {
                let outer = after.t;
                after.next()?;
                let attr = after.group("[")?;
                enabled &= attribute(attr, &outer[..2], opts, out, 0)?;
            }
            if let Some(end) = statement_end(after) {
                if enabled {
                    out.extend_from_slice(&after.t[..after.t.len() - end.t.len()]);
                } else {
                    out.truncate(start);
                }
                c = end;
                continue;
            }
            out.truncate(start);
        }
        boundary = c.peek() == ";";
        match c.peek() {
            g @ ("(" | "[" | "{") => {
                c.group(g)?;
            }
            _ => {
                c.next()?;
            }
        }
        out.extend_from_slice(&before[..before.len() - c.t.len()]);
    }
    Ok(())
}

fn items<'a>(mut c: Tokens<'_, 'a>, opts: &Options, out: &mut Vec<Token<'a>>, depth: u32) -> Result<()> {
    if depth > 64 {
        return Err("Rust module nesting limit".into());
    }
    while !c.t.is_empty() {
        let mut start = out.len();
        let mut enabled = true;
        while c.peek() == "#" {
            let outer = c.t;
            c.next()?;
            let inner = c.eat("!");
            let attr = c.group("[")?;
            let keep = attribute(attr, &outer[..if inner { 3 } else { 2 }], opts, out, 0)?;
            if inner {
                if !keep {
                    out.truncate(start);
                    return Ok(());
                }
                start = out.len();
            } else {
                enabled &= keep;
            }
        }
        if c.t.is_empty() {
            break;
        }
        let tokens = c.t;
        let mut head = c;
        // (The empty visibility of a macro's item: see `lex::EMPTY_VIS`.)
        if !head.eat(lex::EMPTY_VIS) && head.eat("pub") && head.peek() == "(" {
            head.group("(")?;
        }
        let mut associated = head;
        associated.eat("unsafe");
        let module = head.peek() == "mod" || matches!(associated.peek(), "impl" | "trait");
        let mut signature = head;
        signature.eat("const");
        signature.eat("async");
        signature.eat("unsafe");
        if signature.eat("extern") && signature.peek().starts_with('"') {
            signature.next()?;
        }
        let function = signature.peek() == "fn";
        let until_semi = matches!(head.peek(), "static" | "type" | "use")
            || (head.peek() == "const" && head.t.get(2).is_some_and(|t| t.text == ":"));
        let block = loop {
            match c.peek() {
                ";" => {
                    c.next()?;
                    break None;
                }
                // (Braces among generic arguments are no body: see `item`.)
                "{" if !until_semi && !c.generic_argument() => break Some(c.group("{")?),
                g @ ("(" | "[" | "{") => {
                    c.group(g)?;
                }
                "}" | ")" | "]" | "" => return Err(format!("incomplete Rust item on line {}", head.loc().line)),
                _ => {
                    c.next()?;
                }
            }
        };
        if !enabled {
            out.truncate(start);
            continue;
        }
        let tokens = &tokens[..tokens.len() - c.t.len()];
        if (module || head.peek() == "enum" || function)
            && let Some(b) = block
        {
            out.extend_from_slice(&tokens[..tokens.len() - b.t.len() - 1]);
            if module {
                items(b, opts, out, depth + 1)?;
            } else if function {
                statements(b, opts, out)?;
            } else {
                // A variant list we cannot split must stay intact. Its parser
                // can reject the enum without losing unrelated definitions.
                let before = out.len();
                if variants(b, opts, out).is_err() {
                    out.truncate(before);
                    out.extend_from_slice(b.t);
                }
            }
            out.push(tokens.last().unwrap().clone());
        } else {
            out.extend_from_slice(tokens);
        }
    }
    Ok(())
}

pub(super) fn select<'a>(tokens: Vec<Token<'a>>, opts: &Options) -> Result<Vec<Token<'a>>> {
    if !tokens.iter().any(|t| matches!(t.text, "cfg" | "cfg_attr")) {
        return Ok(tokens);
    }
    let mut out = Vec::with_capacity(tokens.len());
    items(cursor(&tokens), opts, &mut out, 0)?;
    Ok(out)
}
