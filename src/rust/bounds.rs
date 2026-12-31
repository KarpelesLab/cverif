//! Resolve the local traits named by a generic parameter before looking
//! up any method on the concrete owner. A bound can be inline or in a
//! where clause, and the trait path is relative to the generic function.

use super::*;

// Keep commas in nested types and associated type equalities inside
// their parameter. Leave the delimiter for the enclosing list.
pub(super) fn take_type<'a>(c: &mut Cursor<'a>) -> Result<Cursor<'a>> {
    Ok(type_tokens(c, false)?.0)
}

/// In a turbofish the last argument can share its closing angle with
/// the surrounding call. Preserve shift operators inside const groups.
pub(super) fn type_tokens<'a>(c: &mut Cursor<'a>, outer: bool) -> Result<(Cursor<'a>, bool)> {
    let start = c.t;
    let mut depth = 0usize;
    let mut joint = false;
    while !c.t.is_empty() {
        match c.peek() {
            "," | ">" if depth == 0 => break,
            "<" => depth += 1,
            ">" => depth -= 1,
            ">>" if depth == 1 && outer => {
                c.next()?;
                depth = 0;
                joint = true;
                break;
            }
            ">>" => depth = depth.checked_sub(2).ok_or("unbalanced Rust trait bound")?,
            "(" | "[" | "{" => {
                c.group(c.peek())?;
                continue;
            }
            _ => {}
        }
        c.next()?;
    }
    if depth != 0 {
        return Err("incomplete Rust trait bound".into());
    }
    Ok((Cursor::new(&start[..start.len() - c.t.len()], c.file), joint))
}

/// The element of the standard AsRef slice view, including
/// the reference forwarding impls. The current target gives u32 and usize
/// the same type ID, so check the spelling as well as the representation.
pub(super) fn slice_element(arg: &str) -> Option<&str> {
    if matches!(arg, "&str" | "&mut str") {
        return Some("u8");
    }
    let arg = arg
        .strip_prefix("&mut ")
        .or_else(|| arg.strip_prefix('&'))
        .unwrap_or(arg);
    let inner = arg.strip_prefix('[')?.strip_suffix(']')?;
    let element = inner.split_once(';').map_or(inner, |(element, _)| element);
    primitive(element).map(|_| element)
}

// A scalar specialization can use standard comparison traits. An
// unknown bound may provide a method at an earlier auto-borrow step,
// even when the same parameter also has a genuine Ord bound.
fn scalar_bound(
    c: &mut Cursor<'_>,
    names: &Names,
    module: &str,
    parameter: &str,
    owner: TypeId,
) -> Result<&'static [&'static str]> {
    use derive::{CLONE, COPY, DEFAULT, EQ, ORD, PARTIAL_EQ, PARTIAL_ORD};
    let first = c.peek();
    let path = methods::qualified(c, names, module)?;
    if let Some(op) = operators::import(names, &path) {
        op.scalar_bound(c, names, module, parameter, owner)?;
        return Ok(std::slice::from_ref(&op.interface));
    }
    let interface = names
        .derive_trait(module, first, &path)
        .ok_or_else(|| format!("unknown Rust scalar trait '{path}'"))?;
    if c.peek() == "<" && (!matches!(interface, PARTIAL_ORD | PARTIAL_EQ) || impls::arguments(c, false)? != [parameter])
    {
        return Err(format!("unsupported Rust scalar trait arguments for '{path}'"));
    }
    match interface {
        ORD if !expr::float(owner) => Ok(&[ORD, EQ, PARTIAL_ORD, PARTIAL_EQ]),
        EQ if !expr::float(owner) => Ok(&[EQ, PARTIAL_EQ]),
        PARTIAL_ORD => Ok(&[PARTIAL_ORD, PARTIAL_EQ]),
        PARTIAL_EQ => Ok(&[PARTIAL_EQ]),
        COPY => Ok(&[COPY, CLONE]),
        CLONE => Ok(&[CLONE]),
        DEFAULT => Ok(&[DEFAULT]),
        _ => Err(format!("unsupported Rust scalar trait '{path}'")),
    }
}

pub(super) fn interfaces(
    signature: Cursor<'_>,
    names: &Names,
    module: &str,
    parameter: &str,
    owner: TypeId,
) -> Result<Vec<String>> {
    visit_interfaces(signature, names, module, parameter, owner, |_, item, target| {
        let mut c = target;
        let ty = c.scalar_type(names, module)?;
        c.done()?;
        if names.types.named.get(item) != Some(&ty)
            || names.primitive_names.get(item) != associated::primitive_target(names, module, target).as_ref()
        {
            return Err(format!("unsatisfied Rust associated type '{item}'"));
        }
        Ok(())
    })
}

// Inference and validation must select the same concrete trait and
// supertrait before interpreting the right side of an equality.
pub(super) fn visit_interfaces(
    signature: Cursor<'_>,
    names: &Names,
    module: &str,
    parameter: &str,
    owner: TypeId,
    mut equality: impl FnMut(&str, &str, Cursor<'_>) -> Result<()>,
) -> Result<Vec<String>> {
    // In a parameter list, `Trait<Word = u32>>` closes both the
    // associated equality and the function's generic parameters.
    let mut tokens = Vec::new();
    for token in signature.t {
        if token.text == ">>" {
            let gt = Token {
                text: ">",
                ..token.clone()
            };
            tokens.extend([gt.clone(), gt]);
        } else {
            tokens.push(token.clone());
        }
    }
    let mut head = Cursor::new(&tokens, signature.file);
    let mut traits = Vec::new();
    let scalar = !names.types.is_struct(owner);
    let slice = names
        .primitive_names
        .get(&modules::join(module, parameter))
        .and_then(|name| slice_element(name));
    if scalar
        && slice.is_none()
        && !(expr::integer(owner)
            || expr::float(owner)
            || matches!(owner, BOOL | RUST_CHAR)
            || names.types.is_wide(owner))
    {
        return Err("unsupported Rust scalar trait owner".into());
    }
    let mut bound = |c: &mut Cursor<'_>| -> Result<()> {
        if !c.eat(":") {
            return Ok(());
        }
        loop {
            if c.peek().starts_with('\'') {
                c.next()?;
            } else if let Some(element) = slice {
                let path = methods::trait_name(c, names, module)?;
                if path != methods::AS_REF
                    || methods::slice_interface(c, &path, false)? != format!("{path}<[{element}]>")
                {
                    return Err(format!("unsupported Rust slice bound '{path}'"));
                }
                traits.push(path);
            } else if scalar {
                for &interface in scalar_bound(c, names, module, parameter, owner)? {
                    if !traits.iter().any(|s| s == interface) {
                        traits.push(interface.to_owned());
                    }
                }
            } else {
                let mut path = methods::trait_name(c, names, module)?;
                let arguments = c.peek() == "<";
                if arguments {
                    let raw = impls::positional(c)?;
                    if !raw.is_empty() {
                        path = operators::normalize(methods::trait_path(names, module, &path, &raw)?, owner, names);
                    }
                }
                // Resolve Child<U> before checking any inherited Word = V.
                let inherited = names.bound_interfaces(owner, &path)?;
                if arguments {
                    let mut seen = std::collections::HashSet::new();
                    while !c.eat(">") {
                        let name = c.ident()?;
                        if !seen.insert(name) {
                            return Err(format!("duplicate Rust associated type constraint '{name}'"));
                        }
                        let base = names.item_path(Some(owner), None, module, name);
                        let item = names.associated.bound_item(&base, associated::Kind::Type, &inherited)?;
                        c.expect("=")?;
                        equality(&path, &item, take_type(c)?)?;
                        if !c.eat(",") {
                            c.expect(">")?;
                            break;
                        }
                    }
                }
                for path in inherited {
                    if !traits.contains(&path) {
                        traits.push(path);
                    }
                }
            }
            if !c.eat("+") {
                return Ok(());
            }
        }
    };
    // An impl method can add a where clause to its enclosing
    // parameter's bounds without introducing its own generic list.
    if head.peek() != "where" {
        head.expect("<")?;
        while !head.eat(">") {
            if head.eat(parameter) {
                bound(&mut head)?;
            } else {
                take_type(&mut head)?;
            }
            if !head.eat(",") {
                head.expect(">")?;
                break;
            }
        }
    }
    if let Some(i) = head.t.iter().position(|t| t.text == "where") {
        head.t = &head.t[i + 1..];
        while !head.t.is_empty() {
            // A predicate on &T or a projection could also affect method
            // lookup. Only skip bounds checked on another parameter.
            if scalar
                && !head.peek().starts_with('\'')
                && !(head.t.get(1).is_some_and(|t| t.text == ":")
                    && names.primitive_params.contains(&modules::join(module, head.peek())))
            {
                return Err("unsupported Rust scalar where predicate".into());
            }
            if head.eat(parameter) {
                bound(&mut head)?;
            } else {
                take_type(&mut head)?;
            }
            if !head.eat(",") {
                head.done()?;
            }
        }
    }
    Ok(traits)
}

/// Each argument-position `impl Trait` introduces a fresh, anonymous
/// type parameter. The embedded '$' cannot occur in a Rust identifier,
/// so the synthetic names cannot shadow source types or imports.
pub(super) fn anonymous_names(decls: &[Decl<'_>]) -> Vec<String> {
    let count = decls
        .iter()
        .filter(|d| d.head.t.iter().any(|t| t.text == "fn"))
        .map(|d| d.head.t.iter().filter(|t| t.text == "impl").count())
        .max()
        .unwrap_or(0);
    (0..count).map(|i| format!("__impl${i}")).collect()
}

/// Turn `f(x: &impl Read)` into an ordinary generic signature. Only
/// free functions with explicit borrows are handled. Keep original lines,
/// body tokens and result types, including any return-position impl.
pub(super) fn desugar<'a>(d: &Decl<'a>, names: &'a [String]) -> Option<Vec<Token<'a>>> {
    if names.is_empty() || d.export.symbol.is_some() || !d.head.t.iter().any(|t| t.text == "impl") {
        return None;
    }
    let mut head = d.head;
    head.eat("const");
    head.eat("unsafe");
    if head.eat("extern") {
        head.eat("\"C\"");
    }
    head.expect("fn").ok()?;
    head.ident().ok()?;
    let prefix = d.head.t.len() - head.t.len();
    // Named parameters precede anonymous ones in the v0 symbol,
    // regardless of the argument order in the signature.
    let mut parameters = Vec::new();
    if head.peek() == "<" {
        let original = head;
        generic::parameters(&mut head).ok()?;
        let end = original.t.len() - head.t.len() - 1;
        parameters.extend_from_slice(&original.t[..end]);
        if original.t[end].text == ">>" {
            parameters.push(Token {
                text: ">",
                ..original.t[end].clone()
            });
        }
    }
    let mut args = head.group("(").ok()?;
    let mut names = names.iter();
    let count = names.len();
    let mut signature = Vec::new();
    while !args.t.is_empty() {
        let start = args;
        args.eat("mut");
        args.ident().ok()?;
        args.expect(":").ok()?;
        let borrow = args.eat("&");
        if borrow {
            if args.peek().starts_with('\'') {
                args.next().ok()?;
            }
            args.eat("mut");
        }
        if borrow && args.peek() == "impl" {
            let token = args.t.first()?;
            let at = |text: &'a str| Token { text, ..token.clone() };
            let name = at(names.next()?.as_str());
            signature.extend_from_slice(&start.t[..start.t.len() - args.t.len()]);
            signature.push(name.clone());
            match parameters.last().map(|t| t.text) {
                None => parameters.push(at("<")),
                Some("," | "<") => {}
                _ => parameters.push(at(",")),
            }
            parameters.push(name);
            parameters.push(at(":"));
            args.next().ok()?;
            parameters.extend_from_slice(take_type(&mut args).ok()?.t);
        } else {
            take_type(&mut args).ok()?;
            signature.extend_from_slice(&start.t[..start.t.len() - args.t.len()]);
        }
        if let Some(comma) = args.t.first() {
            args.expect(",").ok()?;
            signature.push(comma.clone());
        }
    }
    if count == names.len() {
        return None;
    }
    let token = parameters.first()?;
    let at = |text| Token { text, ..token.clone() };
    let mut out = d.head.t[..prefix].to_vec();
    out.extend_from_slice(&parameters);
    out.extend([at(">"), at("(")]);
    out.extend(signature);
    out.push(at(")"));
    out.extend_from_slice(head.t);
    Some(out)
}
