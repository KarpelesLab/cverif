//! Where a type, a path or an expression given to a macro ends. rustc's
//! parser takes the longest one, and the matcher goes on from the token
//! after it. A comma inside generic arguments or among the parameters of
//! a closure does not end the fragment, and a `=` after a type does. Only
//! the extent is decided here: the tokens are handed on as they are.
//!
//! Every function stops with an error where it cannot tell. Nothing is
//! taken from an input that it does not follow token by token.

use super::rules::tree;
use super::{Result, Tokens, opening};
use crate::rust::lex::{self, FragmentKind};

const DOUBT: &str = "ambiguous Rust macro fragment boundary";

fn doubt<T>() -> Result<T> {
    Err(DOUBT.into())
}

/// Words that no edition takes for a name in a path.
const RESERVED: [&str; 43] = [
    "as", "break", "const", "continue", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let",
    "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "static", "struct", "trait", "true", "type",
    "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final", "macro", "override", "priv",
    "typeof", "unsized", "virtual", "yield",
];

/// Words of an expression that an operand follows.
const BEFORE_OPERAND: [&str; 17] = [
    "if", "match", "while", "loop", "for", "in", "else", "unsafe", "move", "return", "break", "continue", "let",
    "static", "const", "mut", "ref",
];

/// Names in one edition, keywords in another.
const BY_EDITION: [&str; 5] = ["async", "await", "dyn", "try", "gen"];

fn lifetime(word: &str) -> bool {
    word.starts_with('\'') && !word[1..].contains('\'')
}

/// A name, a number or a literal: one operand, or the end of one.
fn word(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '"' | '\''))
        || text.starts_with("@$")
        || lex::doc(text).is_some()
}

/// A literal token, including a character but not a lifetime.
pub(super) fn literal(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
        || matches!(text, "true" | "false")
        || text.contains('"')
        || text.matches('\'').count() >= 2
        || lex::doc(text).is_some()
}

/// A word that can be a segment of a path. `@$` begins the root of
/// another crate, which only an expansion writes.
fn segment(text: &str) -> bool {
    (text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') || text.starts_with("@$"))
        && text != "_"
        && !text.contains(['"', '\''])
        && !RESERVED.contains(&text)
}

/// The matcher may have to continue partway through a token. This only
/// happens when closing a generic argument list in a type or a path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum End {
    Whole,
    Joint(&'static str),
}

impl End {
    pub(super) fn whole(self) -> Result<()> {
        match self {
            Self::Whole => Ok(()),
            Self::Joint(_) => doubt(),
        }
    }
}

/// Follow the nesting of generic arguments. A joined operator at the
/// end leaves its suffix as a single token, e.g. `>>=` leaves `>=` when
/// only one closing angle was needed.
pub(super) fn angles(input: &mut Tokens<'_, '_>) -> Result<End> {
    if !matches!(input.peek(), "<" | "<<") || input.t[0].fragment.is_some() {
        return doubt();
    }
    let mut depth = 0usize;
    loop {
        if input.t.first().is_some_and(|t| t.fragment.is_some()) {
            tree(input)?;
            continue;
        }
        match (input.peek(), depth) {
            ("<", _) => depth += 1,
            ("<<", _) => depth += 2,
            (">", _) => depth -= 1,
            (">>", 1) | (">=", 1) | (">>=", 1 | 2) => {
                return Ok(End::Joint(match input.next()? {
                    ">>" => ">",
                    ">>=" if depth == 1 => ">=",
                    _ => "=",
                }));
            }
            (">>", _) => depth -= 2,
            (">=" | ">>=" | "<=" | "<<=" | "<-" | ";" | "=>" | "", _) => return doubt(),
            _ => {
                tree(input)?;
                continue;
            }
        }
        input.next()?;
        if depth == 0 {
            return Ok(End::Whole);
        }
        if depth > 64 {
            return doubt();
        }
    }
}

/// A type that has to follow `&`, `*const` or `->`. rustc takes no list
/// of bounds there.
fn inner(input: &mut Tokens<'_, '_>, depth: usize) -> Result<End> {
    ty(input, depth + 1, false)?.ok_or_else(|| DOUBT.into())
}

/// No extent if the first token cannot start a type. With `plus`, a
/// path or a parenthesized trait can start a list of bounds even without
/// `dyn`. In a cast, for example, the `+` belongs to the expression.
fn ty(input: &mut Tokens<'_, '_>, depth: usize, plus: bool) -> Result<Option<End>> {
    if depth > 32 {
        return doubt();
    }
    if input.t.first().is_some_and(|t| t.fragment.is_some()) {
        tree(input)?;
        if matches!(input.peek(), "<" | "<<" | "::" | "(" | "!") {
            return doubt();
        }
        return Ok(Some(End::Whole));
    }
    let first = input.peek();
    let end = match first {
        "(" => {
            tree(input)?;
            after_bound(input, depth, plus)?
        }
        "[" => {
            tree(input)?;
            End::Whole
        }
        "!" | "_" => {
            input.next()?;
            End::Whole
        }
        "*" => {
            input.next()?;
            if !input.eat("const") && !input.eat("mut") {
                return doubt();
            }
            inner(input, depth)?
        }
        "&" | "&&" => {
            input.next()?;
            if lifetime(input.peek()) {
                input.next()?;
            }
            input.eat("mut");
            inner(input, depth)?
        }
        "for" | "unsafe" | "extern" | "fn" => {
            if input.eat("for") {
                angles(input)?.whole()?;
                if !matches!(input.peek(), "unsafe" | "extern" | "fn") {
                    // Higher-ranked trait bound, as in for<'a> Fn(&'a T).
                    return bounds(input, depth, plus).map(Some);
                }
            }
            input.eat("unsafe");
            if input.eat("extern") && input.peek().starts_with('"') {
                input.next()?;
            }
            if !input.eat("fn") || input.peek() != "(" {
                return doubt();
            }
            tree(input)?;
            if input.eat("->") {
                inner(input, depth)?
            } else {
                End::Whole
            }
        }
        "dyn" | "impl" => {
            input.next()?;
            bounds(input, depth, plus)?
        }
        "?" if plus => bounds(input, depth, plus)?,
        _ if plus && lifetime(first) && input.t.get(1).is_some_and(|t| t.text == "+") => bounds(input, depth, plus)?,
        _ if matches!(first, "<" | "<<" | "::") || segment(first) => match path(input, depth, true)? {
            End::Whole => after_bound(input, depth, plus)?,
            split => split,
        },
        _ => return Ok(None),
    };
    Ok(Some(end))
}

fn bounds(input: &mut Tokens<'_, '_>, depth: usize, plus: bool) -> Result<End> {
    match bound(input, depth)? {
        End::Whole => after_bound(input, depth, plus),
        split => Ok(split),
    }
}

fn after_bound(input: &mut Tokens<'_, '_>, depth: usize, plus: bool) -> Result<End> {
    while plus && input.eat("+") {
        // Rust permits a trailing plus. Take it only before a known follower.
        if matches!(
            input.peek(),
            "" | "," | "=" | "=>" | "|" | ";" | ":" | ">" | ">>" | "[" | "{" | "as" | "where"
        ) {
            break;
        }
        if let split @ End::Joint(_) = bound(input, depth)? {
            return Ok(split);
        }
    }
    Ok(End::Whole)
}

fn bound(input: &mut Tokens<'_, '_>, depth: usize) -> Result<End> {
    if let Some(fragment) = input.t.first().and_then(|t| t.fragment) {
        if fragment.kind != FragmentKind::Path {
            return doubt();
        }
        tree(input)?;
    } else if lifetime(input.peek()) {
        input.next()?;
    } else if input.peek() == "(" {
        tree(input)?;
    } else {
        input.eat("?");
        if input.eat("for") {
            angles(input)?.whole()?;
        }
        if input.peek() != "::" && !segment(input.peek()) {
            return doubt();
        }
        return path(input, depth, false);
    }
    Ok(End::Whole)
}

/// A path as a type has it: generic arguments with or without `::` before
/// them, and the parenthesized arguments of the `Fn` traits with their
/// result. Where a type is expected, a path before `!` names a macro.
fn path(input: &mut Tokens<'_, '_>, depth: usize, macros: bool) -> Result<End> {
    if matches!(input.peek(), "<" | "<<") {
        angles(input)?.whole()?;
        if input.peek() != "::" {
            return doubt();
        }
    }
    input.eat("::");
    loop {
        if !segment(input.peek()) {
            return doubt();
        }
        input.next()?;
        if input.peek() == "::" && input.t.get(1).is_some_and(|t| matches!(t.text, "<" | "<<")) {
            input.next()?;
        }
        match input.peek() {
            "<" | "<<" => {
                if let split @ End::Joint(_) = angles(input)? {
                    return Ok(split);
                }
            }
            "(" => {
                tree(input)?;
                if input.eat("->")
                    && let split @ End::Joint(_) = inner(input, depth)?
                {
                    return Ok(split);
                }
                if input.peek() == "::" {
                    return doubt();
                }
                return Ok(End::Whole);
            }
            _ => {}
        }
        if !input.eat("::") {
            break;
        }
    }
    if macros && input.peek() == "!" && input.t.get(1).is_some_and(|t| opening(t.text)) {
        input.next()?;
        tree(input)?;
    }
    Ok(End::Whole)
}

/// The extent of a `ty` fragment. Where another arm could match, refuse
/// edition-dependent names and lone lifetimes instead of guessing whether
/// rustc will try this arm.
pub(super) fn type_fragment(input: &mut Tokens<'_, '_>, last: bool) -> Result<Option<End>> {
    // A forwarded path can start a bound list. A forwarded type stays
    // whole, even when it happened to be a path before capture.
    if let Some(fragment) = input.t.first().and_then(|t| t.fragment) {
        tree(input)?;
        if fragment.kind == FragmentKind::Path {
            if input.peek() == "!" {
                return doubt();
            }
            return after_bound(input, 0, true).map(Some);
        }
        return Ok(Some(End::Whole));
    }
    let first = input.peek();
    if !last
        && (lifetime(first) && input.t.get(1).is_none_or(|t| t.text != "+")
            || first != "dyn" && BY_EDITION.contains(&first))
    {
        return doubt();
    }
    let end = ty(input, 0, true)?;
    if end == Some(End::Whole) && input.peek() == "+" {
        return doubt();
    }
    Ok(end)
}

/// The extent of a `path` fragment: a path as a type has it, without a
/// qualified start. rustc tries none at `<`, so `<T as Trait>::Out` is no
/// `path` and leaves the arm unmatched. A keyword there is an error of
/// the build, in the editions where it is one.
pub(super) fn path_fragment(input: &mut Tokens<'_, '_>) -> Result<Option<End>> {
    if input.t.first().is_some_and(|t| t.fragment.is_some()) {
        tree(input)?;
        return Ok(Some(End::Whole));
    }
    let first = input.peek();
    if first != "::" && !segment(first) {
        return Ok(None);
    }
    path(input, 0, false).map(Some)
}

/// Skip a closure's parameter list, including any commas in patterns and
/// types. A result type following the parameters requires a block body.
fn closure_head(input: &mut Tokens<'_, '_>) -> Result<()> {
    if !input.eat("||") {
        input.expect("|")?;
        while let Some(token) = input.t.first() {
            if token.fragment.is_none() && matches!(token.text, "|" | "||" | ";" | "=>") {
                break;
            }
            tree(input)?;
        }
        if !input.eat("|") {
            return doubt();
        }
    }
    if input.eat("->") {
        inner(input, 0)?.whole()?;
        if input.peek() != "{" {
            return doubt();
        }
    }
    Ok(())
}

/// Neither a qualified path nor explicit type arguments after `::` can
/// end at a comma inside the angles. Refuse a split token or a keyword
/// whose parsing could depend on the edition.
fn simple_angles(input: &mut Tokens<'_, '_>) -> bool {
    let before = input.t;
    matches!(angles(input), Ok(End::Whole))
        && !before[..before.len() - input.t.len()]
            .iter()
            .any(|t| BY_EDITION.contains(&t.text))
}

/// The same type grammar used when taking the expression, without a
/// following `+` bound. A cast may be followed by addition or another
/// cast. Keep commas inside type arguments, including in pointer types.
fn simple_cast(input: &mut Tokens<'_, '_>) -> bool {
    let before = input.t;
    matches!(ty(input, 0, false), Ok(Some(End::Whole)))
        && before[..before.len() - input.t.len()].iter().all(|t| {
            !BY_EDITION.contains(&t.text)
                && t.fragment
                    .is_none_or(|f| matches!(f.kind, FragmentKind::Type | FragmentKind::Path))
        })
}

/// The punctuation at the start of an opaque fragment cannot supply
/// a prefix, postfix or infix operator in the enclosing expression.
fn plain(input: &Tokens<'_, '_>) -> bool {
    input.t.first().is_some_and(|t| t.fragment.is_none())
}

/// A forwarded type or path after a complete operand starts another
/// fragment, even when its spelling begins with `&`, `::`, `[` or `(`.
/// A cast takes its type separately while reading `as`.
fn forwarded_type_or_path(input: &Tokens<'_, '_>) -> bool {
    input
        .t
        .first()
        .and_then(|t| t.fragment)
        .is_some_and(|f| matches!(f.kind, FragmentKind::Type | FragmentKind::Path))
}

/// One operand of a known extent, possibly followed by fields, calls
/// and indexing. The commas inside a group belong to this operand.
fn simple_operand(input: &mut Tokens<'_, '_>) -> bool {
    // At the start of an operand, `!` negates the operand that follows.
    // After a path it could introduce a macro, which this scan leaves out.
    while plain(input) && input.eat("!") {}
    let name = |s: &str| segment(s) && !BY_EDITION.contains(&s) && !matches!(s, "crate" | "super");
    let Some(first) = input.t.first() else { return false };
    if let Some(fragment) = first.fragment {
        if !matches!(fragment.kind, FragmentKind::Other | FragmentKind::Literal { .. }) || tree(input).is_err() {
            return false;
        }
    } else if name(first.text) || matches!(first.text, "<" | "<<") {
        if matches!(first.text, "<" | "<<") {
            if !simple_angles(input) || input.peek() != "::" {
                return false;
            }
        } else {
            input.t = &input.t[1..];
        }
        while plain(input) && input.eat("::") {
            if matches!(input.peek(), "<" | "<<") {
                if !simple_angles(input) || input.peek() != "(" {
                    return false;
                }
                break;
            }
            let Some(segment) = input.t.first() else { return false };
            if segment.fragment.is_some() || !name(segment.text) {
                return false;
            }
            input.t = &input.t[1..];
        }
    } else if literal(first.text) {
        input.t = &input.t[1..];
    } else if !matches!(first.text, "(" | "[") || tree(input).is_err() {
        return false;
    }
    loop {
        while plain(input) && matches!(input.peek(), "(" | "[") {
            if tree(input).is_err() {
                return false;
            }
        }
        if !plain(input) || !input.eat(".") {
            return true;
        }
        let Some(field) = input.t.first() else { return false };
        if field.fragment.is_some() || !(name(field.text) || field.text.bytes().all(|b| b.is_ascii_digit())) {
            return false;
        }
        input.t = &input.t[1..];
        if plain(input) && input.eat("::") && (!name(field.text) || !simple_angles(input) || input.peek() != "(") {
            return false;
        }
    }
}

/// In a competing arm, merely finding a comma is insufficient. A stray
/// operand before it could select another arm. Require a whole expression
/// of known operands and operators, also for a closure's expression body.
pub(super) fn simple_expression(mut input: Tokens<'_, '_>) -> bool {
    // The matcher already checked the edition of the fragment.
    if plain(&input) {
        if input.eat("_") {
            return matches!(input.peek(), "" | "," | ";" | "=>");
        }
        if input.eat("const") {
            return input.peek() == "{" && tree(&mut input).is_ok() && matches!(input.peek(), "" | "," | ";" | "=>");
        }
    }
    if plain(&input) && matches!(input.peek(), "move" | "|" | "||") {
        input.eat("move");
        if !plain(&input) || closure_head(&mut input).is_err() {
            return false;
        }
        if input.peek() == "{" {
            return tree(&mut input).is_ok() && matches!(input.peek(), "" | "," | ";" | "=>");
        }
    }
    let mut compared = false;
    while simple_operand(&mut input) {
        while plain(&input) && input.eat("as") {
            if !simple_cast(&mut input) {
                return false;
            }
        }
        if !plain(&input) {
            return input.t.is_empty() || forwarded_type_or_path(&input);
        }
        match input.peek() {
            "," | ";" | "=>" => return true,
            "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>" => {}
            // After an operand these are infix operators. Only `&&` and
            // `||` bind more loosely than a comparison, so they can start
            // another comparison without parentheses.
            "==" | "!=" | "<" | ">" | "<=" | ">=" if !compared => compared = true,
            "&&" | "||" => compared = false,
            _ => break,
        }
        input.t = &input.t[1..];
    }
    false
}

/// A forwarded `expr` can match `literal` if rustc parsed a literal
/// or the negation of a literal. Outer attributes leave the expression
/// kind intact. Parentheses written in the source do not.
pub(super) fn expression_kind(mut expr: Tokens<'_, '_>) -> Result<FragmentKind> {
    let mut negative = false;
    while expr.t.first().is_some_and(|t| t.fragment.is_none()) {
        if expr.eat("#") {
            expr.group("[")?;
        } else if !negative && expr.eat("-") {
            negative = true;
        } else {
            break;
        }
    }
    let Some(first) = expr.t.first() else {
        return Ok(FragmentKind::Other);
    };
    if let Some(fragment) = first.fragment {
        if let FragmentKind::Literal { negative: inner } = fragment.kind
            && fragment.len as usize == expr.t.len()
            && !(negative && inner)
        {
            return Ok(FragmentKind::Literal {
                negative: negative || inner,
            });
        }
    } else if expr.t.len() == 1 && literal(first.text) {
        return Ok(FragmentKind::Literal { negative });
    }
    Ok(FragmentKind::Other)
}

/// An expression usually ends at the first `,`, `;` or `=>` outside a
/// group, generic argument list or closure parameter list. A repetition
/// can also place the next argument right after the expression.
///
/// `<` and `|` have two readings each. Where an operand is expected, `<`
/// opens a qualified path and `|` the parameters of a closure, and both
/// lists can hold a comma. After an operand they are operators, except
/// that the type after `as` takes a `<` for its arguments. So the scan
/// follows which of the two places it is at. Once it meets a token it has
/// no rule for, it no longer knows, and from there on a `<` or a `|` stops
/// it, as each did before this distinction was made.
pub(super) fn expression(input: &mut Tokens<'_, '_>) -> Result<bool> {
    let start = input.t.len();
    let mut operand = true;
    let mut sure = true;
    loop {
        let text = input.peek();
        if matches!(text, "," | ";" | "=>" | "") {
            break;
        }
        if sure && !operand && forwarded_type_or_path(input) {
            break;
        }
        if input.t[0].fragment.is_some() || opening(text) {
            tree(input)?;
            operand = false;
            continue;
        }
        if text == "::" {
            input.next()?;
            operand = true;
            if matches!(input.peek(), "<" | "<<") {
                angles(input)?.whole()?;
                operand = false;
            }
            continue;
        }
        if !sure {
            if matches!(text, "<" | "<<" | "|" | "||") {
                return doubt();
            }
            tree(input)?;
            continue;
        }
        match text {
            "#" if input.t.get(1).is_some_and(|t| t.text == "[") => {
                input.next()?;
                tree(input)?;
            }
            "<" | "<<" if operand => {
                angles(input)?.whole()?;
                if input.peek() != "::" {
                    return doubt();
                }
            }
            "|" | "||" if operand => closure_head(input)?,
            "as" if !operand => {
                input.next()?;
                let after = input.t;
                if !matches!(ty(input, 0, false), Ok(Some(End::Whole))) {
                    input.t = after;
                    sure = false;
                }
            }
            "." => {
                // A field, a method or `await`: a name whatever it spells.
                input.next()?;
                if word(input.peek()) && !lifetime(input.peek()) {
                    input.next()?;
                    operand = false;
                } else {
                    sure = false;
                }
            }
            "?" if !operand => {
                input.next()?;
            }
            // The name of a macro before its arguments.
            "!" if !operand && input.t.get(1).is_some_and(|t| opening(t.text)) => {
                input.next()?;
                tree(input)?;
            }
            "!" if !operand => {
                input.next()?;
                sure = false;
            }
            // An operator before its operand, or between two.
            "!" | "-" | "*" | "&" | "&&" | "+" | "/" | "%" | "^" | "|" | "||" | "<" | "<<" | ">" | ">>" | "=="
            | "!=" | "<=" | ">=" | "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "^=" | "&=" | "|=" | "<<=" | ">>="
            | ".." | "..=" => {
                input.next()?;
                operand = true;
            }
            // A label, before a loop or after `break`.
            _ if lifetime(text) => {
                input.next()?;
                input.eat(":");
                operand = true;
            }
            _ if BEFORE_OPERAND.contains(&text) => {
                input.next()?;
                operand = true;
            }
            _ if BY_EDITION.contains(&text) => {
                input.next()?;
                if matches!(input.peek(), "<" | "<<" | "|" | "||") {
                    return doubt();
                }
                operand = true;
            }
            _ if word(text) && (matches!(text, "true" | "false") || !RESERVED.contains(&text)) => {
                input.next()?;
                // In `$($t:ty, $msg:expr)*`, a path immediately after a
                // literal starts the next type. A cast, operator or
                // postfix expression can still continue this one.
                if literal(text) && (segment(input.peek()) || literal(input.peek())) {
                    break;
                }
                operand = false;
            }
            _ => {
                tree(input)?;
                sure = false;
            }
        }
    }
    Ok(input.t.len() != start)
}

#[cfg(test)]
mod tests {
    use super::{End, expression, path_fragment, type_fragment};
    use crate::rust::{cfg::cursor, lex::lex};

    /// The tokens taken from the input, without spaces, or None for doubt.
    fn taken(kind: &str, text: &str) -> Option<String> {
        let tokens = lex(text).unwrap();
        let mut input = cursor(&tokens);
        let end = match kind {
            "ty" => type_fragment(&mut input, true),
            "path" => path_fragment(&mut input),
            _ => expression(&mut input).map(|found| found.then_some(End::Whole)),
        }
        .ok()?;
        let rest = input.t.len();
        let mut taken: String = tokens[..tokens.len() - rest].iter().map(|t| t.text).collect();
        if let Some(End::Joint(suffix)) = end {
            assert!(taken.ends_with(suffix));
            taken.truncate(taken.len() - suffix.len());
        }
        Some(taken)
    }

    /// Each extent is the one rustc 1.101 prints with stringify! for a
    /// fragment of this kind before the token that follows it here.
    #[test]
    fn a_type_ends_where_rustc_ends_it() {
        for (text, extent) in [
            ("u8|u16 = 60;", "u8"),
            ("Amount> for Amount {}", "Amount"),
            ("Amount { type Output = X; }", "Amount"),
            ("NumOpResult<Amount>; fn", "NumOpResult<Amount>"),
            ("Vec<Vec<u8>>, x", "Vec<Vec<u8>>"),
            ("HashMap<K, V> = x", "HashMap<K,V>"),
            ("&'a mut [u8; N], y", "&'amut[u8;N]"),
            ("*const dyn Tr, y", "*constdynTr"),
            ("fn(u8, u16) -> Option<u8>, z", "fn(u8,u16)->Option<u8>"),
            (
                "unsafe extern \"C\" fn(*const u8) -> !, z",
                "unsafeextern\"C\"fn(*constu8)->!",
            ),
            ("for<'a> fn(&'a u8) -> &'a u8, z", "for<'a>fn(&'au8)->&'au8"),
            ("dyn Fn(u8) -> u8 + Send + 'static, z", "dynFn(u8)->u8+Send+'static"),
            ("impl Iterator<Item = u8> + Clone, z", "implIterator<Item=u8>+Clone"),
            ("<T as Trait>::Out<u8>, z", "<TasTrait>::Out<u8>"),
            ("<<T as A>::B as C>::D, z", "<<TasA>::BasC>::D"),
            ("::core::option::Option<u8>, z", "::core::option::Option<u8>"),
            ("Self::Output {}", "Self::Output"),
            ("(u8, u16), z", "(u8,u16)"),
            ("[u8], z", "[u8]"),
            ("!, z", "!"),
            ("_, z", "_"),
            ("Box<dyn Fn(A, B) -> C>, z", "Box<dynFn(A,B)->C>"),
            ("Foo<{ N + 1 }, 3>, z", "Foo<{N+1},3>"),
            ("m!(a, b), z", "m!(a,b)"),
            (
                "core::marker::PhantomData<fn() -> T>, z",
                "core::marker::PhantomData<fn()->T>",
            ),
            ("u32 as u64", "u32"),
            ("T where T: X", "T"),
            ("&dyn A, z", "&dynA"),
            ("Foo::<u8>::Bar, z", "Foo::<u8>::Bar"),
            ("Fn(u8) -> u8, z", "Fn(u8)->u8"),
            ("u8 : x", "u8"),
            ("&&T, z", "&&T"),
            ("*mut *const T, z", "*mut*constT"),
            ("[T; { 1 < 2 } as usize], z", "[T;{1<2}asusize]"),
            ("dyn A, z", "dynA"),
            ("impl A, z", "implA"),
            ("Option<&'a str> | u8", "Option<&'astr>"),
            ("crate::Foo = 1", "crate::Foo"),
            ("u8 => x", "u8"),
            ("u8; x", "u8"),
            ("&'static str, z", "&'staticstr"),
            ("dyn for<'a> Fn(&'a u8) + 'static, z", "dynfor<'a>Fn(&'au8)+'static"),
            ("impl ?Sized + A, z", "impl?Sized+A"),
            ("Foo<'a, T>, z", "Foo<'a,T>"),
            ("a::b::C<D>::E, z", "a::b::C<D>::E"),
            ("&mut dyn A, z", "&mutdynA"),
            ("extern \"C\" fn(), z", "extern\"C\"fn()"),
            ("fn() -> (), z", "fn()->()"),
            ("Option<fn(u8) -> u8>, z", "Option<fn(u8)->u8>"),
            ("u8", "u8"),
            ("Vec<u8>", "Vec<u8>"),
            ("A<B<C<D>>>, z", "A<B<C<D>>>"),
            ("A<B<C<D>>> = 1", "A<B<C<D>>>"),
            ("Vec<u8>= x", "Vec<u8>"),
            ("Vec<u8>> x", "Vec<u8>"),
            ("Vec<u8>>= x", "Vec<u8>"),
            ("Vec<Vec<u8>>= x", "Vec<Vec<u8>>"),
            ("&Vec<u8>= x", "&Vec<u8>"),
            ("fn() -> Vec<u8>= x", "fn()->Vec<u8>"),
            ("A + B, z", "A+B"),
            ("(A) + B, z", "(A)+B"),
            ("A +, z", "A+"),
            ("dyn A + , z", "dynA+"),
            ("for<'a> Fn(&'a u8), z", "for<'a>Fn(&'au8)"),
            ("A + for<'a> Fn(&'a u8) -> Vec<u8>= x", "A+for<'a>Fn(&'au8)->Vec<u8>"),
            ("'a + Send = x", "'a+Send"),
            ("?Sized + Send = x", "?Sized+Send"),
        ] {
            assert_eq!(taken("ty", text).as_deref(), Some(extent), "{text}");
        }
        // No type begins with these, and nothing is taken.
        for text in ["= 5", ", x", "'a, x", "where T: X", "1, x"] {
            assert_eq!(taken("ty", text).as_deref(), Some(""), "{text}");
        }
        // Missing or incomplete arguments or bounds.
        for text in [
            "A + ?, z",
            "for<'a>, z",
            "Vec<Vec<u8>= x",
            "Vec<u8, x",
            "*u8, z",
            "dyn A + + , z",
        ] {
            assert_eq!(taken("ty", text), None, "{text}");
        }
        for (text, extent) in [
            ("a::b::C<D>::E, z", "a::b::C<D>::E"),
            ("core::ops::Add<Rhs> for X", "core::ops::Add<Rhs>"),
            ("::core::ops::Add<Rhs>::Output, z", "::core::ops::Add<Rhs>::Output"),
            ("Fn(u8) -> u8, z", "Fn(u8)->u8"),
            ("m!(a), z", "m"),
            ("A + B, z", "A"),
            ("Vec<u8>= x", "Vec<u8>"),
            ("Vec<Vec<u8>>= x", "Vec<Vec<u8>>"),
            ("Fn() -> Vec<u8>= x", "Fn()->Vec<u8>"),
        ] {
            assert_eq!(taken("path", text).as_deref(), Some(extent), "{text}");
        }
        // rustc tries no `path` at a qualified start, nor at a token that
        // is no name: the arm is left without an error.
        for text in [
            "<T as Trait>::f = 1",
            "<<T>::A>::B, z",
            "&a, z",
            "(a), z",
            "'a, z",
            "5, z",
        ] {
            assert_eq!(taken("path", text).as_deref(), Some(""), "{text}");
        }
    }

    /// In an arm that a later arm could replace, "no type begins here"
    /// sends rustc on to that arm. It is said only where every edition
    /// agrees: rustc 1.101 selects the second arm of `($t:ty) => ..;
    /// ($($x:tt)*) => ..` for the first list in the editions 2015 to
    /// 2024, and the first arm for at least one of them in the second.
    #[test]
    fn whether_a_type_begins_is_certain_or_refused() {
        let begins = |text: &str| {
            let tokens = lex(text).unwrap();
            type_fragment(&mut cursor(&tokens), false)
        };
        for text in [
            "5",
            "-1",
            "struct",
            "true",
            "const { }",
            "\"s\"",
            "b'a'",
            "{}",
            "|",
            "=",
            "#",
            "where",
            "as",
            "mut",
        ] {
            assert_eq!(begins(text), Ok(None), "{text}");
        }
        for text in [
            "'a + Send",
            "?Sized",
            "? Sized + Send",
            "A + B",
            "for<'a> Fn(&'a u8) + 'static",
        ] {
            assert_eq!(begins(text), Ok(Some(End::Whole)), "{text}");
        }
        for text in ["async", "await", "try", "gen", "'_"] {
            assert!(begins(text).is_err(), "{text}");
        }
        // A type and then something else: the type is taken, and the arm
        // does not match for what is left.
        for (text, rest) in [("u8 x", 1), ("Vec<u8> x", 1), ("u8 as u16", 2), ("A { }", 2), ("!x", 1)] {
            let tokens = lex(text).unwrap();
            let mut input = cursor(&tokens);
            assert_eq!(type_fragment(&mut input, false), Ok(Some(End::Whole)), "{text}");
            assert_eq!(input.t.len(), rest, "{text}");
        }
    }

    #[test]
    fn predicates_in_competing_arms_require_complete_operands() {
        let simple = |text: &str| super::simple_expression(cursor(&lex(text).unwrap()));
        for (text, extent) in [
            ("x < y, a > b", "x<y"),
            ("x < <T as Metric<A, B>>::SIZE, x", "x<<TasMetric<A,B>>::SIZE"),
            ("|a, b| a < b && flag, x", "|a,b|a<b&&flag"),
            ("!(value >> 3 == limit), len > start", "!(value>>3==limit)"),
            ("!x || x >= y && x != z, a", "!x||x>=y&&x!=z"),
        ] {
            assert!(simple(text), "{text}");
            assert_eq!(taken("expr", text).as_deref(), Some(extent), "{text}");
        }
        for text in [
            "a <, b",
            "a && !",
            "a < b < c",
            "x as u8 < y",
            "a == b c",
            "x!()",
            "x < async",
        ] {
            assert!(!simple(text), "{text}");
        }
    }

    #[test]
    fn an_expression_ends_where_rustc_ends_it() {
        for (text, extent) in [
            (r#""msg" core::num::NonZeroU8, "next""#, r#""msg""#),
            ("1 + 2 u32, 3", "1+2"),
            ("true false", "true"),
            ("1 as u32, 2", "1asu32"),
            ("1u32.wrapping_add(2), 3", "1u32.wrapping_add(2)"),
            ("a < b, c", "a<b"),
            ("a << 2, c", "a<<2"),
            ("a >= b, c", "a>=b"),
            ("a >>= 2, c", "a>>=2"),
            ("a | b, c", "a|b"),
            ("a || b, c", "a||b"),
            ("|x, y| x + y, c", "|x,y|x+y"),
            ("|| a < b, c", "||a<b"),
            ("move |x: Vec<u8, A>| -> u8 { x[0] }, c", "move|x:Vec<u8,A>|->u8{x[0]}"),
            ("x as u32 + 1, c", "xasu32+1"),
            ("x as fn(u8, u8) -> u8, c", "xasfn(u8,u8)->u8"),
            ("<T as Tr<A, B>>::f(x), c", "<TasTr<A,B>>::f(x)"),
            ("foo::<A, B>(1), c", "foo::<A,B>(1)"),
            ("if a < b { 1 } else { 2 }, c", "ifa<b{1}else{2}"),
            ("x.len() < y.len(), c", "x.len()<y.len()"),
            (
                "core::mem::size_of::<usize>() >= 4, c",
                "core::mem::size_of::<usize>()>=4",
            ),
            ("a as usize, c", "aasusize"),
            ("a as *const Foo<A, B>, c", "aas*constFoo<A,B>"),
            ("&raw const x, c", "&rawconstx"),
            ("'a: loop { break 'a 1 }, c", "'a:loop{break'a1}"),
            ("return x < y, c", "returnx<y"),
            ("!a | b, c", "!a|b"),
            ("-x << 1, c", "-x<<1"),
            ("0..n, c", "0..n"),
            ("x = |a| a, c", "x=|a|a"),
            ("a < b && c > d, e", "a<b&&c>d"),
            ("matches!(x, A | B) | y, c", "matches!(x,A|B)|y"),
            ("a as u8 as u16, c", "aasu8asu16"),
            ("x as usize - 1 < n, c", "xasusize-1<n"),
            ("(a, b) < (c, d), e", "(a,b)<(c,d)"),
            ("x as T::Out, c", "xasT::Out"),
            ("|x| -> Vec<u8, A> { x }, c", "|x|->Vec<u8,A>{x}"),
            ("async move { 1 }, c", "asyncmove{1}"),
            ("unsafe { f() } < 3, c", "unsafe{f()}<3"),
            ("x as &dyn Tr, c", "xas&dynTr"),
            ("1 + 2 => rest", "1+2"),
            ("a | b; rest", "a|b"),
            ("x.0 < y.1, c", "x.0<y.1"),
            ("a < <T>::B, c", "a<<T>::B"),
            ("f(a < b, c > d), e", "f(a<b,c>d)"),
            ("x as Foo<A, B>, c", "xasFoo<A,B>"),
            ("&mut a | b, c", "&muta|b"),
            ("*p < 3, c", "*p<3"),
            ("a..=b | c, d", "a..=b|c"),
            ("x? < y, c", "x?<y"),
            ("vec![1, 2] < w, c", "vec![1,2]<w"),
            ("S { a: 1, b: 2 }, c", "S{a:1,b:2}"),
            ("a as u32 as u64 | b, c", "aasu32asu64|b"),
            ("|a: u8, b: u8| a | b, c", "|a:u8,b:u8|a|b"),
            ("move || -> u8 { 1 }, c", "move||->u8{1}"),
            ("|| -> Foo<A, B> { x }, c", "||->Foo<A,B>{x}"),
            ("<Foo<A, B>>::new() < y, c", "<Foo<A,B>>::new()<y"),
            ("a.b::<C, D>() < e, f", "a.b::<C,D>()<e"),
            (
                "if let Some(x) | None = y { 1 } else { 2 }, c",
                "ifletSome(x)|None=y{1}else{2}",
            ),
            ("loop { break 1 } | 2, c", "loop{break1}|2"),
            ("break, c", "break"),
            ("return, c", "return"),
            ("a < b", "a<b"),
            ("a | b", "a|b"),
        ] {
            assert_eq!(taken("expr", text).as_deref(), Some(extent), "{text}");
        }
        // rustc rejects the first two: the type after `as` takes the `<`.
        // In the others a token without a rule here comes before `<` or `|`.
        for text in [
            "x as i8 < 0, c",
            "x as usize << 2, c",
            "x @ y < z, c",
            "a: T < b, c",
            "yield x | y, c",
            "async |x, y| x, c",
            "< T, U > x, c",
            "|x, y, c",
        ] {
            assert_eq!(taken("expr", text), None, "{text}");
        }
        // Without `<` or `|` such a token changes nothing.
        assert_eq!(taken("expr", "x @ y + z, c").as_deref(), Some("x@y+z"));
    }
}
