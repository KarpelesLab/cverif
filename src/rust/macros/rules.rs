//! Match a macro arm against unexpanded arguments. An unsupported matcher
//! must stop rule selection: trying a later, more general arm could silently
//! change the meaning of a valid invocation.

use super::{Result, Token, Tokens, opening};
use std::collections::HashMap;

type Bindings<'s> = HashMap<&'s str, Vec<Token<'s>>>;

pub(super) fn expand<'s>(
    mut arms: Tokens<'_, 's>,
    args: Tokens<'_, 's>,
    line: u32,
    remaining: &mut usize,
) -> Result<Vec<Token<'s>>> {
    while !arms.t.is_empty() {
        if !opening(arms.peek()) {
            return Err("expected macro matcher".into());
        }
        let pattern = arms.group(arms.peek())?;
        arms.expect("=>")?;
        if !opening(arms.peek()) {
            return Err("expected macro transcriber".into());
        }
        let body = arms.group(arms.peek())?;
        if !arms.t.is_empty() {
            arms.expect(";")?;
        }
        let mut vars = Bindings::new();
        let mut input = args;
        let unique = !alternative(arms, args)?;
        if matches(pattern, &mut input, &mut vars, unique, 0)? && input.t.is_empty() {
            check_bindings(body, args)?;
            let mut out = Vec::new();
            transcribe(body, &vars, &mut out, line, remaining)?;
            return Ok(out);
        }
    }
    Err("no matching Rust macro arm".into())
}

/// Other arms whose first literal disagrees with the invocation (e.g.
/// `left, ...` and `right, ...`) cannot accept it, even when the current
/// arm binds a syntax fragment we have yet to parse.
fn alternative(mut arms: Tokens<'_, '_>, input: Tokens<'_, '_>) -> Result<bool> {
    while !arms.t.is_empty() {
        if !opening(arms.peek()) {
            return Err("expected macro matcher".into());
        }
        let head = arms.group(arms.peek())?;
        if head.peek() == "$" || head.peek() == input.peek() {
            return Ok(true);
        }
        arms.expect("=>")?;
        if !opening(arms.peek()) {
            return Err("expected macro transcriber".into());
        }
        arms.group(arms.peek())?;
        if !arms.t.is_empty() {
            arms.expect(";")?;
        }
    }
    Ok(false)
}

/// Macro-local binders have a different syntax context from captured
/// arguments. Reject a capture that would accidentally bind on simple
/// substitution. A parameter supplied as $name:ident is intentionally a
/// caller identifier and keeps that spelling.
fn check_bindings(body: Tokens<'_, '_>, args: Tokens<'_, '_>) -> Result<()> {
    for (i, token) in body.t.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| body.t[j].text);
        let next = body.t.get(i + 1).map(|t| t.text);
        if prev != Some("$")
            && (matches!(prev, Some("let" | "mut" | "for")) || next == Some(":"))
            && token.text != "$"
            && args.t.iter().any(|t| t.text == token.text)
        {
            return Err(format!("ambiguous Rust macro binding of '{}'", token.text));
        }
    }
    Ok(())
}

fn matches<'s>(
    mut pattern: Tokens<'_, 's>,
    input: &mut Tokens<'_, 's>,
    vars: &mut Bindings<'s>,
    last: bool,
    depth: usize,
) -> Result<bool> {
    if depth > 40 {
        return Err("Rust macro matcher nesting limit".into());
    }
    while !pattern.t.is_empty() {
        let token = pattern.peek();
        if pattern.eat("$") {
            let name = pattern.ident()?;
            pattern.expect(":")?;
            let kind = pattern.next()?;
            let Some(value) = capture(kind, input, last)? else {
                return Ok(false);
            };
            if vars.insert(name, value).is_some() {
                return Err("duplicate macro capture".into());
            }
        } else if input.t.first().is_some_and(|t| t.fragment != 0) {
            return Ok(false);
        } else if opening(token) {
            if input.peek() != token {
                return Ok(false);
            }
            let mut inner = input.group(token)?;
            if !matches(pattern.group(token)?, &mut inner, vars, last, depth + 1)? || !inner.t.is_empty() {
                return Ok(false);
            }
        } else {
            pattern.next()?;
            if !input.eat(token) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn tree(input: &mut Tokens<'_, '_>) -> Result<()> {
    if let Some(n) = input.t.first().map(|t| t.fragment).filter(|&n| n > 0) {
        input.t = input.t.get(n..).ok_or("split Rust macro fragment")?;
    } else if opening(input.peek()) {
        input.group(input.peek())?;
    } else {
        input.next()?;
    }
    Ok(())
}

fn capture<'s>(kind: &str, input: &mut Tokens<'_, 's>, last: bool) -> Result<Option<Vec<Token<'s>>>> {
    let before = input.t;
    if before.is_empty() {
        return Ok(None);
    }
    let first = input.peek();
    if before[0].fragment != 0 && !matches!(kind, "expr" | "expr_2021" | "tt") {
        if !last {
            return Err("opaque Rust macro fragment".into());
        }
        tree(input)?;
        return Ok(Some(before[..before.len() - input.t.len()].to_vec()));
    }
    match kind {
        "tt" => tree(input)?,
        "ident" => {
            if first.starts_with("r#") && !first.contains('"') {
                input.next()?;
            } else if first == "_" || input.ident().is_err() {
                return Ok(None);
            }
        }
        "literal" => {
            input.eat("-");
            let word = input.peek();
            if !word.starts_with(|c: char| c.is_ascii_digit())
                && !matches!(word, "true" | "false")
                && !word.contains('"')
                && word.matches('\'').count() < 2
            {
                return Ok(None);
            }
            input.next()?;
        }
        "block" if first == "{" => tree(input)?,
        "block" => return Ok(None),
        "expr" | "expr_2021" | "ty" | "path" => {
            // Only take a syntax fragment when no later arm could be the
            // one rustc selected. The invocation is assumed valid Rust.
            if !last {
                return Err("ambiguous Rust macro fragment".into());
            }
            while !matches!(input.peek(), "," | ";" | "=>" | "") {
                if matches!(input.peek(), "|" | "||" | "<" | "<<") {
                    return Err("ambiguous Rust macro fragment boundary".into());
                }
                tree(input)?;
            }
            if before.len() == input.t.len() {
                return Ok(None);
            }
        }
        _ => return Err(format!("unsupported Rust macro fragment '{kind}'")),
    }
    let mut captured = before[..before.len() - input.t.len()].to_vec();
    if matches!(kind, "expr" | "expr_2021") {
        // An expression fragment is an opaque operand even when transcribed
        // next to an operator with higher precedence.
        captured.insert(
            0,
            Token {
                fragment: 0,
                text: "(",
                line: before[0].line,
            },
        );
        captured.push(Token {
            fragment: 0,
            text: ")",
            line: before[0].line,
        });
    }
    if !matches!(kind, "tt" | "ident") {
        captured[0].fragment = captured.len();
    }
    Ok(Some(captured))
}

fn transcribe<'s>(
    mut src: Tokens<'_, 's>,
    vars: &Bindings<'s>,
    out: &mut Vec<Token<'s>>,
    line: u32,
    remaining: &mut usize,
) -> Result<()> {
    while !src.t.is_empty() {
        if src.eat("$") {
            let name = src.ident()?;
            if name == "crate" {
                *remaining = remaining.checked_sub(1).ok_or("Rust macro expansion limit")?;
                out.push(Token {
                    fragment: 0,
                    text: "crate",
                    line,
                });
                continue;
            }
            let value = vars.get(name).ok_or("unknown macro capture")?;
            *remaining = remaining.checked_sub(value.len()).ok_or("Rust macro expansion limit")?;
            out.extend_from_slice(value);
        } else {
            let text = src.next()?;
            *remaining = remaining.checked_sub(1).ok_or("Rust macro expansion limit")?;
            out.push(Token {
                fragment: 0,
                text,
                line,
            });
        }
    }
    Ok(())
}
