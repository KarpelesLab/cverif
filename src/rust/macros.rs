//! Source expansion of declarative macros. Definitions are visible in
//! textual order until the end of their module. Macro invocations receive
//! unexpanded token trees. Only after substitution are nested macros read.
//!
//! Failure to expand an expression leaves the invocation in its function,
//! which the parser then reports as unsupported. Failure to expand an item
//! is a crate error, since the item could introduce a shadowing definition.

mod rules;

use super::{Options, Result, Token, Tokens, cfg, cfg::cursor};

struct Definition<'s> {
    name: &'s str,
    body: Vec<Token<'s>>,
}

struct Expander<'o, 's> {
    opts: &'o Options,
    defs: Vec<Definition<'s>>,
    remaining: usize,
    context: u32,
}

fn opening(s: &str) -> bool {
    matches!(s, "(" | "[" | "{")
}

fn invocation(c: Tokens<'_, '_>) -> bool {
    c.t.len() >= 3
        && c.t[1].text == "!"
        && opening(c.t[2].text)
        && c.peek().starts_with(|ch: char| ch == '_' || ch.is_ascii_alphabetic())
}

pub(super) fn expand<'s>(tokens: Vec<Token<'s>>, opts: &Options) -> Result<Vec<Token<'s>>> {
    if !tokens
        .windows(2)
        .any(|t| matches!(t[0].text, "macro_rules" | "cfg") && t[1].text == "!")
    {
        return Ok(tokens);
    }
    let mut expander = Expander {
        opts,
        defs: Vec::new(),
        remaining: 200_000,
        context: 0,
    };
    let mut out = Vec::with_capacity(tokens.len());
    expander.items(cursor(&tokens), &mut out, 0)?;
    Ok(out)
}

impl<'s> Expander<'_, 's> {
    /// Process a module or item expansion. The caller of an inline module
    /// restores the old scope. In contrast, definitions produced by an
    /// invocation in this module remain visible to its following items.
    fn items(&mut self, mut src: Tokens<'_, 's>, out: &mut Vec<Token<'s>>, depth: usize) -> Result<()> {
        if depth > 40 {
            return Err("Rust item macro expansion limit".into());
        }
        while !src.t.is_empty() {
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
            while src.eat("#") {
                let attr = src.group("[")?;
                if !matches!(
                    attr.peek(),
                    "macro_export" | "allow" | "deny" | "warn" | "forbid" | "doc"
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
            if src.peek() == "macro_rules" && src.t.get(1).is_some_and(|t| t.text == "!") {
                src.next()?;
                src.next()?;
                let name = src.ident()?;
                if name == "cfg" {
                    return Err("a macro definition shadows cfg!".into());
                }
                let open = src.peek();
                if !opening(open) {
                    return Err("invalid macro_rules definition".into());
                }
                let group = src.group(open)?;
                if open != "{" {
                    src.expect(";")?;
                }
                if unknown {
                    // An unresolved cfg or custom attribute may change what
                    // name it defines, or expand into other items.
                    return Err(format!("unresolved attribute on macro '{name}'"));
                }
                self.defs.push(Definition {
                    name,
                    body: group.t.to_owned(),
                });
                continue;
            }
            let attrs = &start[..start.len() - src.t.len()];
            if invocation(src) {
                let line = src.loc().line;
                let name = src.ident()?;
                src.expect("!")?;
                let open = src.peek();
                let args = src.group(open)?;
                if open != "{" {
                    src.expect(";")?;
                }
                if !attrs.is_empty() {
                    return Err(format!("unsupported attributes on item macro '{name}!'"));
                }
                let generated = self
                    .invoke(name, args, line)?
                    .ok_or_else(|| format!("unsupported Rust item macro '{name}!'"))?;
                let generated = cfg::select(generated, self.opts)?;
                self.items(cursor(&generated), out, depth + 1)?;
                continue;
            }
            out.extend_from_slice(attrs);
            let before = src.t;
            let (mut head, body) = src.item()?;
            let whole = &before[..before.len() - src.t.len()];
            if head.eat("pub") && head.peek() == "(" {
                head.group("(")?;
            }
            if head.peek() == "use" && whole.iter().any(|t| matches!(t.text, "cfg" | "r#cfg")) {
                return Err("a Rust import may shadow cfg!".into());
            }
            if let Some(body) = body {
                out.extend_from_slice(&whole[..whole.len() - body.t.len() - 1]);
                if head.peek() == "mod" {
                    let mark = self.defs.len();
                    self.items(body, out, depth + 1)?;
                    self.defs.truncate(mark);
                } else if head.t.iter().any(|t| t.text == "fn") {
                    self.expressions(body, out, depth + 1)?;
                } else {
                    out.extend_from_slice(body.t);
                }
                out.push(whole.last().unwrap().clone());
            } else {
                out.extend_from_slice(whole);
            }
        }
        Ok(())
    }

    fn invoke(&mut self, name: &str, args: Tokens<'_, 's>, line: u32) -> Result<Option<Vec<Token<'s>>>> {
        if name == "cfg" {
            return Ok(cfg::expression(args, self.opts)?.map(|b| {
                vec![Token {
                    fragment: 0,
                    context: 0,
                    text: if b { "true" } else { "false" },
                    line,
                }]
            }));
        }
        let Some(def) = self.defs.iter().rev().find(|d| d.name == name) else {
            return Ok(None);
        };
        self.context = self.context.checked_add(1).ok_or("Rust macro invocation limit")?;
        rules::expand(cursor(&def.body), args, line, self.context, &mut self.remaining).map(Some)
    }

    fn expressions(&mut self, mut src: Tokens<'_, 's>, out: &mut Vec<Token<'s>>, depth: usize) -> Result<()> {
        if depth > 40 {
            return Err("Rust expression macro expansion limit".into());
        }
        let mut qualified = false;
        while !src.t.is_empty() {
            let start = src.t;
            if invocation(src) {
                let line = src.loc().line;
                let name = src.ident()?;
                src.expect("!")?;
                let args = src.group(src.peek())?;
                if !qualified && let Ok(Some(generated)) = self.invoke(name, args, line) {
                    // A macro used as an expression contributes one operand.
                    // Parentheses preserve that boundary in a larger expression.
                    out.push(Token {
                        fragment: 0,
                        context: 0,
                        text: "(",
                        line,
                    });
                    self.expressions(cursor(&generated), out, depth + 1)?;
                    out.push(Token {
                        fragment: 0,
                        context: 0,
                        text: ")",
                        line,
                    });
                } else {
                    out.extend_from_slice(&start[..start.len() - src.t.len()]);
                }
                qualified = false;
            } else if opening(src.peek()) {
                let body = src.group(src.peek())?;
                out.push(start[0].clone());
                self.expressions(body, out, depth + 1)?;
                out.push(start[body.t.len() + 1].clone());
                qualified = false;
            } else {
                qualified = src.peek() == "::";
                out.push(start[0].clone());
                src.next()?;
            }
        }
        Ok(())
    }
}
