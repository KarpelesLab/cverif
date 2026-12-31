//! Match a macro arm against unexpanded arguments. An unsupported matcher
//! must stop rule selection: trying a later, more general arm could silently
//! change the meaning of a valid invocation.

use super::{Result, Token, Tokens, extent, opening};
use crate::rust::lex::{self, EMPTY_VIS, Fragment, FragmentKind};
use std::collections::HashMap;

type Bindings<'s> = HashMap<&'s str, Value<'s>>;

/// When a literal competes with another arm, rustc matches a doc
/// comment as a raw string with the smallest possible delimiter.
fn same(argument: &str, expected: &str) -> bool {
    if argument == expected {
        return true;
    }
    let equal = |a: &str, b: &str| {
        a == b || (a.contains('\r') || b.contains('\r')) && a.replace("\r\n", "\n") == b.replace("\r\n", "\n")
    };
    let Some(body) = lex::doc(argument) else {
        return false;
    };
    let Some((marks, rest)) = expected.strip_prefix('r').and_then(|s| s.split_once('"')) else {
        return false;
    };
    let hashes = body
        .split('"')
        .skip(1)
        .map(|s| 1 + s.bytes().take_while(|&b| b == b'#').count())
        .max()
        .unwrap_or(0);
    marks.len() == hashes
        && rest
            .strip_suffix(marks)
            .and_then(|s| s.strip_suffix('"'))
            .is_some_and(|s| equal(body, s))
}

// A type or path can consume the first part of a joined token. Keep
// the rest private to this attempt, including repetition lookahead.
// The next arm sees the caller's original token trees.
#[derive(Clone, Copy)]
struct Input<'a, 's> {
    tokens: Tokens<'a, 's>,
    suffix: Option<&'static str>,
    edition: Option<u16>,
}

impl<'a, 's> Input<'a, 's> {
    fn new(tokens: Tokens<'a, 's>, edition: Option<u16>) -> Self {
        Self {
            tokens,
            suffix: None,
            edition,
        }
    }

    fn len(&self) -> usize {
        self.tokens.t.len() + usize::from(self.suffix.is_some())
    }

    fn eat(&mut self, text: &str) -> bool {
        if let Some(suffix) = self.suffix {
            if suffix != text {
                return false;
            }
            self.suffix = None;
            return true;
        }
        // A repetition separator cannot take the first token of a
        // forwarded item (or of any other opaque fragment).
        let Some((first, rest)) = self.tokens.t.split_first() else {
            return false;
        };
        if first.fragment.is_some() || first.text == EMPTY_VIS || !same(first.text, text) {
            return false;
        }
        self.tokens.t = rest;
        true
    }
}

/// Each repetition axis carries its own length. In a nested matcher the
/// number of inner arguments may be different for each outer iteration.
enum Value<'s> {
    One(Vec<Token<'s>>),
    Many(Vec<Value<'s>>),
}

impl Value<'_> {
    fn at(&self, indices: &[usize]) -> Result<&Self> {
        let mut value = self;
        for &index in indices {
            // An argument bound outside the repetition is reused verbatim.
            let Self::Many(list) = value else { break };
            value = list.get(index).ok_or("Rust macro repetition index")?;
        }
        Ok(value)
    }
}

struct Repeat<'a, 's> {
    body: Tokens<'a, 's>,
    sep: Option<&'s str>,
    op: &'s str,
}

impl<'a, 's> Repeat<'a, 's> {
    fn parse(src: &mut Tokens<'a, 's>) -> Result<Self> {
        let body = src.group("(")?;
        let sep = if matches!(src.peek(), "*" | "+" | "?") {
            None
        } else {
            Some(src.next()?)
        };
        let op = src.next()?;
        if !matches!(op, "+" | "*") && !(op == "?" && sep.is_none()) {
            return Err("invalid Rust macro repetition".into());
        }
        Ok(Self { body, sep, op })
    }

    fn count(&self, vars: &Bindings<'s>, indices: &[usize]) -> Result<usize> {
        let mut n = None;
        for pair in self.body.t.windows(2) {
            if pair[0].text != "$" || matches!(pair[1].text, "(" | "crate") {
                continue;
            }
            let value = vars.get(pair[1].text).ok_or("unknown macro capture")?.at(indices)?;
            if let Value::Many(values) = value
                && n.replace(values.len()).is_some_and(|k| k != values.len())
            {
                return Err("inconsistent Rust macro repetition lengths".into());
            }
        }
        let n = n.ok_or("no repeating Rust macro variable")?;
        if (n == 0 && self.op == "+") || (n > 1 && self.op == "?") {
            return Err("invalid Rust macro repetition count".into());
        }
        Ok(n)
    }

    fn collect(
        &self,
        input: &mut Input<'_, 's>,
        vars: &mut Bindings<'s>,
        last: bool,
        depth: usize,
        remaining: &mut usize,
    ) -> Result<bool> {
        // Bind empty sequences even if the pattern matches zero times.
        // A nested repetition can itself start with a colon, as in
        // `$(: $bound:path)?`. Only `$name:` introduces a binding.
        for triple in self.body.t.windows(3) {
            if triple[0].text == "$"
                && triple[1].text != "("
                && triple[2].text == ":"
                && vars.insert(triple[1].text, Value::Many(Vec::new())).is_some()
            {
                return Err("duplicate macro capture".into());
            }
        }
        let mut first = true;
        loop {
            // Commit the separator only if the next whole group matches.
            // A trailing comma can belong to a following $(,)? instead.
            let mut next = *input;
            if !first && self.sep.is_some_and(|sep| !next.eat(sep)) {
                break;
            }
            let start = next.len();
            let mut group = Bindings::new();
            if !matches(self.body, &mut next, &mut group, last, depth + 1, remaining)? {
                break;
            }
            if start == next.len() {
                return Err("empty Rust macro repetition".into());
            }
            for (name, value) in group {
                let Some(Value::Many(list)) = vars.get_mut(name) else {
                    return Err("missing repeated Rust macro capture".into());
                };
                list.push(value);
            }
            *input = next;
            first = false;
            if self.op == "?" {
                break;
            }
        }
        Ok(!first || self.op != "+")
    }
}

/// Can every arm be read without the locals and labels in scope at
/// the definition? Captures keep their own scope, and a field or method
/// after a dot cannot name a local. Reject any other written identifier.
pub(super) fn independent(mut arms: Tokens<'_, '_>) -> bool {
    while !arms.t.is_empty() {
        if !opening(arms.peek()) || arms.group(arms.peek()).is_err() || !arms.eat("=>") || !opening(arms.peek()) {
            return false;
        }
        let Ok(body) = arms.group(arms.peek()) else {
            return false;
        };
        let mut before = "";
        for token in body.t {
            let text = token.text;
            if text.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '_' | '\''))
                && !matches!(before, "$" | ".")
                && !extent::literal(text)
            {
                return false;
            }
            before = text;
        }
        arms.eat(";");
    }
    true
}

pub(super) fn expand<'s>(
    mut arms: Tokens<'_, 's>,
    args: Tokens<'_, 's>,
    edition: Option<u16>,
    line: u32,
    context: u32,
    remaining: &mut usize,
) -> Result<Vec<Token<'s>>> {
    while !arms.t.is_empty() {
        if !opening(arms.peek()) {
            return Err("expected macro matcher".into());
        }
        let pattern = arms.group(arms.peek())?;
        // A definition assembled by a macro may contain a doc comment
        // whose original context was lost during transcription.
        if pattern.t.iter().any(|t| lex::doc(t.text).is_some()) {
            return Err("doc comment in a generated Rust macro matcher".into());
        }
        arms.expect("=>")?;
        if !opening(arms.peek()) {
            return Err("expected macro transcriber".into());
        }
        let body = arms.group(arms.peek())?;
        if !arms.t.is_empty() {
            arms.expect(";")?;
        }
        let mut vars = Bindings::new();
        let mut input = Input::new(args, edition);
        let unique = !alternative(arms, args)?;
        // An older edition can interpret a bar after pat as a matcher
        // separator. Without the definition's edition, do not guess how
        // many times to repeat or which pattern the caller passed.
        if pattern.t.iter().any(|t| t.text == "|")
            && pattern
                .t
                .windows(4)
                .any(|t| t[0].text == "$" && t[2].text == ":" && t[3].text == "pat")
        {
            return Err("edition-dependent Rust macro pattern separator".into());
        }
        if matches(pattern, &mut input, &mut vars, unique, 0, remaining)? && input.len() == 0 {
            let mut out = Vec::new();
            transcribe(body, &vars, &mut out, line, context, remaining, &mut Vec::new())?;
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
        if head.peek() == "$" || same(input.peek(), head.peek()) {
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

fn matches<'s>(
    mut pattern: Tokens<'_, 's>,
    input: &mut Input<'_, 's>,
    vars: &mut Bindings<'s>,
    last: bool,
    depth: usize,
    remaining: &mut usize,
) -> Result<bool> {
    if depth > 40 {
        return Err("Rust macro matcher nesting limit".into());
    }
    while !pattern.t.is_empty() {
        *remaining = remaining.checked_sub(1).ok_or("Rust macro matching limit")?;
        let token = pattern.peek();
        if pattern.eat("$") {
            if pattern.peek() == "(" {
                if !Repeat::parse(&mut pattern)?.collect(input, vars, last, depth, remaining)? {
                    return Ok(false);
                }
                continue;
            }
            let name = pattern.ident()?;
            pattern.expect(":")?;
            let kind = pattern.next()?;
            // Only a literal (including a repetition separator) can
            // match a suffix after a type or path in a legal matcher.
            if input.suffix.is_some() {
                return Ok(false);
            }
            // Only the start of a fresh expression is edition-sensitive.
            // An expr forwarded by an outer macro already parsed as one
            // expression, even when the receiving arm uses expr_2021.
            if matches!(kind, "expr" | "expr_2021")
                && input
                    .tokens
                    .t
                    .first()
                    .is_some_and(|t| t.fragment.is_none() && matches!(t.text, "_" | "const"))
            {
                if kind == "expr_2021" || input.edition.is_some_and(|year| year < 2024) {
                    return Ok(false);
                }
                if input.edition.is_none() && !last {
                    return Err(super::UNTOLD_EXPR.into());
                }
            }
            let Some(value) = capture(kind, &mut input.tokens, last, &mut input.suffix)? else {
                return Ok(false);
            };
            if vars.insert(name, Value::One(value)).is_some() {
                return Err("duplicate macro capture".into());
            }
        } else if token == EMPTY_VIS {
            // A matcher that a macro wrote with a visibility of its own.
            return Err("opaque Rust macro fragment".into());
        } else if input.suffix.is_none()
            && input
                .tokens
                .t
                .first()
                .is_some_and(|t| t.fragment.is_some() || t.text == EMPTY_VIS)
        {
            return Ok(false);
        } else if opening(token) {
            if input.suffix.is_some() || input.tokens.peek() != token {
                return Ok(false);
            }
            let mut inner = Input::new(input.tokens.group(token)?, input.edition);
            if !matches(pattern.group(token)?, &mut inner, vars, last, depth + 1, remaining)? || inner.len() != 0 {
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

pub(super) fn tree(input: &mut Tokens<'_, '_>) -> Result<()> {
    if let Some(fragment) = input.t.first().and_then(|t| t.fragment) {
        input.t = input
            .t
            .get(fragment.len as usize..)
            .ok_or("split Rust macro fragment")?;
    } else if opening(input.peek()) {
        input.group(input.peek())?;
    } else {
        input.next()?;
    }
    Ok(())
}

/// After ::< the comma in a type argument list belongs to this
/// expression. A plain < could still be a comparison. Keep that case
/// unsupported, as well as a joined >> that spans two different uses.
fn turbofish(input: &mut Tokens<'_, '_>) -> Result<()> {
    input.expect("::")?;
    input.expect("<")?;
    let mut depth = 1;
    while depth > 0 {
        match input.peek() {
            "<" if depth < 64 => {
                input.next()?;
                depth += 1;
            }
            ">" => {
                input.next()?;
                depth -= 1;
            }
            ">>" if depth >= 2 => {
                input.next()?;
                depth -= 2;
            }
            "<" | "<<" | ">>" | ">>=" | ">=" | "" => return Err("ambiguous Rust macro type argument boundary".into()),
            _ => tree(input)?,
        }
    }
    Ok(())
}

// Rust's pattern follow set leaves a guard or an initializer to the
// matcher. A pat_param also leaves a top-level bar for a repetition.
// Delimited subpatterns and forwarded fragments are each a single tree.
fn pattern(kind: &str, input: &mut Tokens<'_, '_>, unique: bool) -> Result<()> {
    let start = input.t.len();
    let mut after_bar = false;
    while let Some(token) = input.t.first() {
        if let Some(fragment) = token.fragment {
            // With competing arms only one complete forwarded pattern
            // establishes a match. Two trees can belong to a later arm.
            if !unique && (fragment.kind != FragmentKind::Pattern || start != input.t.len()) {
                return Err("opaque Rust macro fragment".into());
            }
            tree(input)?;
            after_bar = false;
            continue;
        }
        if matches!(token.text, "," | "=>" | "=" | "if" | "in") || kind == "pat_param" && token.text == "|" {
            break;
        }
        if !unique {
            return Err("ambiguous Rust macro pattern".into());
        }
        if after_bar && token.text == "|" {
            return Err("missing Rust pattern after '|'".into());
        }
        after_bar = token.text == "|";
        if token.text == "::" && input.t.get(1).is_some_and(|t| t.text == "<") {
            turbofish(input)?;
        } else if matches!(token.text, ";" | "||" | "<" | "<<" | ">" | ">>" | "+" | "/" | ":") {
            return Err("unsupported Rust macro pattern boundary".into());
        } else {
            tree(input)?;
        }
    }
    if after_bar {
        return Err("missing Rust pattern after '|'".into());
    }
    Ok(())
}

/// A token that begins a forwarded visibility. The empty one is known by
/// its spelling, which nothing else has.
pub(super) fn is_visibility(token: &Token<'_>) -> bool {
    // A whole item can start with an empty visibility it inherited.
    token
        .fragment
        .map_or(token.text == EMPTY_VIS, |f| f.kind == FragmentKind::Vis)
}

pub(super) fn opaque_in_definition(token: &Token<'_>) -> bool {
    is_visibility(token) || token.fragment.is_some_and(|f| f.kind == FragmentKind::Item)
}

/// A visibility is `pub`, `pub(crate)`, `pub(self)`, `pub(super)`,
/// `pub(in path)` or nothing at all. Any other parenthesis after `pub`
/// belongs to what follows, such as the field list of a tuple struct.
/// The fragment is opaque where it is transcribed, also when it is empty:
/// a literal `pub` or an `ident` of another macro does not match it.
fn visibility<'s>(input: &mut Tokens<'_, 's>) -> Result<Vec<Token<'s>>> {
    let before = input.t;
    let marker = Fragment {
        len: 1,
        kind: FragmentKind::Vis,
    };
    if is_visibility(&before[0]) {
        tree(input)?;
        return Ok(before[..before.len() - input.t.len()].to_vec());
    }
    if before[0].fragment.is_none() && input.eat("pub") {
        // A parenthesis that another fragment brought is that fragment.
        if input.peek() == "(" && input.t[0].fragment.is_none() {
            let mut rest = *input;
            let inner = rest.group("(")?;
            let restricted = match inner.peek() {
                "crate" | "self" | "super" => inner.t.len() == 1,
                "in" => true,
                _ => false,
            };
            if restricted {
                // A forwarded path is not the keyword it may spell.
                if inner.t.iter().any(|t| t.fragment.is_some()) {
                    return Err("opaque Rust macro fragment".into());
                }
                *input = rest;
            }
        }
        let mut captured = before[..before.len() - input.t.len()].to_vec();
        captured[0].fragment = Some(Fragment {
            len: captured.len().try_into().map_err(|_| "Rust macro fragment limit")?,
            ..marker
        });
        return Ok(captured);
    }
    Ok(vec![Token {
        fragment: Some(marker),
        local: None,
        text: EMPTY_VIS,
        line: before[0].line,
    }])
}

fn capture<'s>(
    kind: &str,
    input: &mut Tokens<'_, 's>,
    last: bool,
    suffix: &mut Option<&'static str>,
) -> Result<Option<Vec<Token<'s>>>> {
    let before = input.t;
    // Even a visibility, which can be empty, needs a token to stand before.
    if before.is_empty() {
        return Ok(None);
    }
    let first = input.peek();
    if kind == "vis" {
        return visibility(input).map(Some);
    }
    if is_visibility(&before[0]) && !matches!(kind, "tt" | "item") {
        // An item can begin with a forwarded visibility. The other
        // kinds here are told by their first token, which this is not.
        if matches!(kind, "ident" | "literal" | "lifetime" | "block") {
            return Ok(None);
        }
        return Err("opaque Rust macro fragment".into());
    }
    if before[0].fragment.is_some_and(|f| f.kind == FragmentKind::Item) {
        match kind {
            "tt" | "item" => {}
            "expr" | "expr_2021" | "ident" | "literal" | "lifetime" | "ty" | "path" | "block" | "pat" | "pat_param"
            | "meta" => return Ok(None),
            _ => return Err(format!("unsupported Rust macro fragment '{kind}'")),
        }
    }
    if let Some(fragment) = before[0].fragment
        && !matches!(kind, "expr" | "expr_2021" | "tt" | "pat" | "pat_param" | "item")
    {
        // A forwarded literal is opaque even when it spells an
        // identifier (true or false). Only an actual literal or an
        // expression of that kind can be recaptured as a literal.
        if matches!(kind, "ident" | "lifetime")
            || kind == "literal" && !matches!(fragment.kind, FragmentKind::Literal { .. })
        {
            return Ok(None);
        }
        if !last {
            // What rustc does with a fragment that an outer macro captured,
            // where a later arm could still take the input. A type is one
            // whole type, and a path one whole path, also as a type that
            // is a path. An expression, a literal, a block, a pattern and
            // a meta item begin no type: the arm does not match.
            match (kind, fragment.kind) {
                ("literal", FragmentKind::Literal { .. })
                | ("meta", FragmentKind::Meta)
                | ("ty", FragmentKind::Type | FragmentKind::Path)
                | ("path", FragmentKind::Path | FragmentKind::Type) => {}
                (
                    "ty",
                    FragmentKind::Other | FragmentKind::Literal { .. } | FragmentKind::Pattern | FragmentKind::Meta,
                ) => return Ok(None),
                _ => return Err("opaque Rust macro fragment".into()),
            }
        }
        // Recapturing a path as a type (or vice versa) changes what
        // the next matcher can do with it, including adding bounds.
        if !matches!(kind, "ty" | "path") || !matches!(fragment.kind, FragmentKind::Type | FragmentKind::Path) {
            tree(input)?;
            return Ok(Some(before[..before.len() - input.t.len()].to_vec()));
        }
    }
    match kind {
        "tt" => tree(input)?,
        "item" => super::item::capture(input)?,
        "lifetime" => {
            // The lexer keeps character literals and their suffixes
            // together. A lifetime contains only the initial quote.
            if !first.starts_with('\'') || first[1..].contains('\'') {
                return Ok(None);
            }
            input.next()?;
        }
        "pat" | "pat_param" => {
            pattern(kind, input, last)?;
            if before.len() == input.t.len() {
                return Ok(None);
            }
        }
        "ident" => {
            if first.starts_with("r#") && !first.contains('"') {
                input.next()?;
            } else if first == "_" || input.ident().is_err() {
                return Ok(None);
            }
        }
        "literal" => {
            input.eat("-");
            if let Some(fragment) = input.t.first().and_then(|t| t.fragment) {
                // The minus can precede a forwarded literal, but rustc
                // rejects a second minus or a nonliteral fragment here.
                if !matches!(fragment.kind, FragmentKind::Literal { negative: false }) {
                    return Err("expected a literal after '-' in a Rust macro".into());
                }
                tree(input)?;
            } else if extent::literal(input.peek()) {
                input.next()?;
            } else {
                return Ok(None);
            }
        }
        "block" if first == "{" => tree(input)?,
        "block" => return Ok(None),
        "meta" => {
            // A meta item is a path with optional delimited arguments
            // or a name-value pair. If arms compete, insist on a known
            // boundary, so a prefix of an expression cannot select an arm.
            input.eat("::");
            if input.ident().is_err() {
                if !last {
                    return Err("ambiguous Rust meta fragment".into());
                }
                return Ok(None);
            }
            while input.eat("::") {
                input.ident()?;
            }
            if opening(input.peek()) {
                tree(input)?;
            } else if input.eat("=") && (input.peek() == "-" || capture("literal", input, true, suffix)?.is_none()) {
                return Err("expected a literal in a Rust meta fragment".into());
            }
            if !last && !matches!(input.peek(), "" | ",") {
                return Err("ambiguous Rust meta fragment".into());
            }
        }
        "expr" | "expr_2021" | "ty" | "path" => {
            // rustc tries the arms in order, and a fragment it starts
            // on is an error of the build where it does not parse. So a
            // type or a path is taken in any arm: its extent is followed
            // token by token, and what follows it decides whether the arm
            // matches. An expression is only followed up to the `,`, `;`
            // or `=>` that has to come after it in the arm that matches.
            // Only take an uncertain one when no later arm could match.
            if !last && !matches!(kind, "ty" | "path") && !extent::simple_expression(*input) {
                return Err("ambiguous Rust macro fragment".into());
            }
            let end = match kind {
                "ty" => extent::type_fragment(input, last)?,
                "path" => extent::path_fragment(input)?,
                _ => extent::expression(input)?.then_some(extent::End::Whole),
            };
            match end {
                None => return Ok(None),
                Some(extent::End::Joint(rest)) => *suffix = Some(rest),
                Some(extent::End::Whole) => {}
            }
        }
        _ => return Err(format!("unsupported Rust macro fragment '{kind}'")),
    }
    let mut captured = before[..before.len() - input.t.len()].to_vec();
    if let Some(rest) = *suffix {
        let last = captured.last_mut().ok_or("missing Rust macro fragment")?;
        last.text = last.text.strip_suffix(rest).ok_or("split Rust macro fragment")?;
    }
    let fragment = match kind {
        "tt" | "ident" | "lifetime" => return Ok(Some(captured)),
        "item" => FragmentKind::Item,
        "meta" => FragmentKind::Meta,
        "pat" | "pat_param" => FragmentKind::Pattern,
        "ty" => FragmentKind::Type,
        "path" => FragmentKind::Path,
        "literal" => FragmentKind::Literal { negative: first == "-" },
        "expr" | "expr_2021" => extent::expression_kind(crate::rust::cfg::cursor(&captured))?,
        _ => FragmentKind::Other,
    };
    if matches!(kind, "expr" | "expr_2021") || kind == "literal" && first == "-" {
        // A negative literal, like any expression, is one operand even
        // when transcribed before a method call or another postfix.
        captured.insert(
            0,
            Token {
                fragment: None,
                local: None,
                text: "(",
                line: before[0].line,
            },
        );
        captured.push(Token {
            fragment: None,
            local: None,
            text: ")",
            line: before[0].line,
        });
    }
    captured[0].fragment = Some(Fragment {
        len: captured.len().try_into().map_err(|_| "Rust macro fragment limit")?,
        kind: fragment,
    });
    Ok(Some(captured))
}

fn transcribe<'s>(
    mut src: Tokens<'_, 's>,
    vars: &Bindings<'s>,
    out: &mut Vec<Token<'s>>,
    line: u32,
    context: u32,
    remaining: &mut usize,
    indices: &mut Vec<usize>,
) -> Result<()> {
    if indices.len() > 40 {
        return Err("Rust macro transcriber nesting limit".into());
    }
    while !src.t.is_empty() {
        if src.eat("$") {
            if src.peek() == "(" {
                let rep = Repeat::parse(&mut src)?;
                let n = rep.count(vars, indices)?;
                *remaining = remaining.checked_sub(n).ok_or("Rust macro expansion limit")?;
                for i in 0..n {
                    if i > 0
                        && let Some(text) = rep.sep
                    {
                        out.push(Token {
                            fragment: None,
                            local: None,
                            text,
                            line,
                        });
                    }
                    indices.push(i);
                    transcribe(rep.body, vars, out, line, context, remaining, indices)?;
                    indices.pop();
                }
                continue;
            }
            let name = src.ident()?;
            if name == "crate" {
                *remaining = remaining.checked_sub(1).ok_or("Rust macro expansion limit")?;
                out.push(Token {
                    fragment: None,
                    local: None,
                    text: "crate",
                    line,
                });
                continue;
            }
            let Value::One(value) = vars.get(name).ok_or("unknown macro capture")?.at(indices)? else {
                return Err("missing Rust macro repetition".into());
            };
            *remaining = remaining.checked_sub(value.len()).ok_or("Rust macro expansion limit")?;
            out.extend_from_slice(value);
        } else {
            let text = src.next()?;
            *remaining = remaining.checked_sub(1).ok_or("Rust macro expansion limit")?;
            // Rust macro_rules has mixed-site hygiene. Only literal
            // local names in a transcriber get this expansion's scope.
            // Captured tokens above retain their original local names,
            // even after forwarding through a second invocation.
            let local = (text != "_"
                && !text.contains('"')
                && (text.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_')
                    || text.starts_with('\'') && !text.ends_with('\'')))
            .then(|| format!("{text}${context}").into());
            out.push(Token {
                fragment: None,
                local,
                text,
                line,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::expand;
    use crate::rust::{cfg::cursor, lex::lex};

    #[test]
    fn joint_angles_only_split_inside_the_matching_type_or_path() {
        for (matcher, args, result) in [
            ("($t:ty = $x:tt) => { $t ; $x }", "Vec<u8>=x", "Vec<u8>;x"),
            ("(($t:path > $x:tt)) => { $t ; $x }", "(Vec<u8>>x)", "Vec<u8>;x"),
            (
                "($t:ty = $x:tt) => { $t ; $x }",
                "A + Vec<Vec<u8>>=x",
                "A+Vec<Vec<u8>>;x",
            ),
            (
                "($($t:ty)=+) => { $($t);+ }",
                "Vec<u8>=Vec<Vec<u8>>=T",
                "Vec<u8>;Vec<Vec<u8>>;T",
            ),
        ] {
            let def = lex(matcher).unwrap();
            let args = lex(args).unwrap();
            let out = expand(cursor(&def), cursor(&args), None, 1, 1, &mut 100).unwrap();
            assert_eq!(out.iter().map(|t| t.text).collect::<String>(), result);
            let end = out.iter().position(|t| t.text == ";").unwrap();
            assert_eq!(out[0].fragment.unwrap().len as usize, end);
        }
        // A leftover suffix prevents a match even at end of input.
        // A later tt arm sees exactly the caller's original tokens.
        let def = lex("($t:ty) => { no }; ($($x:tt)*) => { $($x)* }").unwrap();
        for text in [
            "Vec<u8>=",
            "Vec<Vec<u8>>=",
            "Vec<u8>>",
            "Vec<u8>>=x",
            "a >= b",
            "a >>= 2",
        ] {
            let args = lex(text).unwrap();
            let out = expand(cursor(&def), cursor(&args), None, 1, 1, &mut 100).unwrap();
            assert!(out.iter().map(|t| t.text).eq(args.iter().map(|t| t.text)), "{text}");
        }
    }

    #[test]
    fn macro_bindings_keep_their_context_after_substitution() {
        let args = lex("x").unwrap();
        for body in [
            "{ let (x, y) = (1, 2); $arg }",
            "{ let (y, x) = (1, 2); $arg }",
            "match 2 { x if $arg == 1 => 2, _ => 3 }",
            "match 2 { x if x == 1 => $arg, _ => 3 }",
            "if let Some(x) = Some(2) { $arg } else { 3 }",
            "fn f(x:u32) -> u32 { $arg }",
            "{let callback = |x| $arg; callback(0u32)}",
            "{let callback = move |x| $arg; callback(0u32)}",
            "Some(1).map(|x| $arg)",
        ] {
            let text = format!("($arg:ident) => {{ {body} }}");
            let def = lex(&text).unwrap();
            let tokens = expand(cursor(&def), cursor(&args), None, 1, 1, &mut 100).unwrap();
            let locals = tokens
                .iter()
                .filter(|t| t.text == "x")
                .map(|t| t.local_name())
                .collect::<Vec<_>>();
            assert!(locals.contains(&"x") && locals.contains(&"x$1"), "{text}: {locals:?}");
        }
        for body in [
            "{ let (y, z) = (1, 2); $arg + y }",
            "match 2 { y if $arg == 1 => y, _ => 3 }",
            "fn f($arg:u32) -> u32 { $arg }",
            "{let callback = |y| $arg + y; callback(0u32)}",
        ] {
            let text = format!("($arg:ident) => {{ {body} }}");
            let def = lex(&text).unwrap();
            expand(cursor(&def), cursor(&args), None, 1, 1, &mut 100).unwrap();
        }
    }
}
