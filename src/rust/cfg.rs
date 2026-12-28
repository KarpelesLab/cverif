//! Conditional compilation on source items. A missing answer remains
//! unknown unless the caller supplied a complete configuration.
use super::*;
use std::collections::BTreeSet;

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
    pub(crate) layouts: std::collections::BTreeMap<String, layout::Layout>,
    pub(crate) returns: std::collections::BTreeMap<String, tagged::ReturnVariant>,
    pub(crate) rust_src: Option<standard::Sources>,
    pub(crate) cargo: bool,
    /// A same-named Cargo dependency supplies all runtime definitions.
    pub(crate) reexport_only: bool,
    pub(crate) dependencies: std::collections::BTreeMap<String, std::path::PathBuf>,
    /// Names the build gives to dependencies whose library was not read (a
    /// procedural macro crate). Such a name is taken: it is no standard crate.
    pub(crate) opaque_dependencies: BTreeSet<String>,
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
        let module = matches!(head.peek(), "mod" | "impl" | "trait");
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
        if (module || head.peek() == "enum")
            && let Some(b) = block
        {
            out.extend_from_slice(&tokens[..tokens.len() - b.t.len() - 1]);
            if module {
                items(b, opts, out, depth + 1)?;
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
