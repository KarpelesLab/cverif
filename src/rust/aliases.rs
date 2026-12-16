//! Expand a concrete use of a generic type alias in its defining scope.
//! Type and const arguments come from the caller, which can live in a
//! different module or shadow names used in the alias's own definition.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

// A named argument belongs to its source module. None identifies a
// generic impl parameter, even when a fixed type shares its spelling.
pub(super) type SourceArg = (Option<String>, String);
type Application = (String, Vec<SourceArg>);

pub(super) fn record_target(names: &Names, mut base: String, mut args: Vec<SourceArg>) -> Option<Application> {
    for _ in 0..24 {
        let Some(alias) = names.types.aliases.get(&base) else {
            return Some((base, args));
        };
        (base, args) = alias.forwarded(names, &args)?;
    }
    None
}

#[derive(Clone)]
struct Parameter {
    name: String,
    length: bool,
    default: Option<Vec<String>>,
}

#[derive(Clone)]
pub(super) struct Definition {
    module: String,
    params: Vec<Parameter>,
    target: Vec<String>,
    // Block aliases share the pending scope while the block's type and
    // constant declarations resolve. Freeze it before reading statements.
    scope: Option<constant::Scope>,
}

impl Definition {
    pub(super) fn parse(module: &str, head: Cursor<'_>, local: bool) -> Result<Self> {
        // The final default can be a nested type adjacent to the alias
        // assignment. Split joint angles in type syntax, e.g. A<T=Id<u8>>=T.
        let mut tokens = Vec::new();
        let mut rest = head;
        while let Some(token) = rest.t.first() {
            if matches!(token.text, "{" | "[") {
                // A shift or comparison in a length expression is one
                // operator, even when it is adjacent to an angle.
                let rest_before = rest.t;
                let group = rest.group(token.text)?;
                tokens.extend_from_slice(&rest_before[..group.t.len() + 2]);
                continue;
            }
            rest.next()?;
            let parts: &[&str] = match token.text {
                ">>=" => &[">", ">", "="],
                ">=" => &[">", "="],
                ">>" => &[">", ">"],
                text => &[text],
            };
            tokens.extend(parts.iter().map(|text| Token { text, ..token.clone() }));
        }
        let mut head = Cursor::new(&tokens, head.file);
        head.expect("<")?;
        let mut params = Vec::<Parameter>::new();
        loop {
            let length = head.eat("const");
            let name = head.ident()?.to_owned();
            if matches!(name.as_str(), "_" | "Self" | "core" | "std")
                || primitive_name(&name)
                || params.iter().any(|p| p.name == name)
                || params.len() >= 32
            {
                return Err("invalid generic Rust alias parameter".into());
            }
            if length {
                head.expect(":")?;
                head.expect("usize")?;
            }
            let default = if head.eat("=") {
                let value = bounds::take_type(&mut head)?;
                if value.t.is_empty() || value.t.iter().any(|t| matches!(t.text, "Self" | "_")) {
                    return Err("invalid generic Rust alias default".into());
                }
                Some(value.t.iter().map(|t| t.text.to_owned()).collect())
            } else {
                if params.last().is_some_and(|p| p.default.is_some()) {
                    return Err("required alias parameter follows a default".into());
                }
                None
            };
            params.push(Parameter { name, length, default });
            if !head.eat(",") || head.peek() == ">" {
                break;
            }
        }
        head.expect(">")?;
        head.expect("=")?;
        if head.t.is_empty() || head.t.iter().any(|t| t.text == "Self") {
            return Err("unsupported generic Rust alias target".into());
        }
        for (i, param) in params.iter().enumerate() {
            if !param.length && !head.t.iter().any(|t| t.text == param.name) {
                return Err("unused Rust alias type parameter".into());
            }
            // An unqualified parameter in a default must already be bound.
            // Never capture an outer name with the same spelling instead.
            if let Some(value) = &param.default
                && value
                    .iter()
                    .enumerate()
                    .any(|(j, t)| (j == 0 || value[j - 1] != "::") && params[i..].iter().any(|p| p.name == *t))
            {
                return Err("forward reference in Rust alias default".into());
            }
        }
        Ok(Self {
            module: module.to_owned(),
            params,
            target: head.t.iter().map(|t| t.text.to_owned()).collect(),
            scope: (!local).then(Default::default),
        })
    }

    pub(super) fn identity(&self) -> bool {
        matches!(self.params.as_slice(), [p] if !p.length && self.target.as_slice() == std::slice::from_ref(&p.name))
    }

    fn lexical<'a>(&self, names: &'a Names) -> std::borrow::Cow<'a, Names> {
        if let Some(scope) = &self.scope
            && !Arc::ptr_eq(scope, &names.block)
            && (!scope.imports.is_empty()
                || !names.block.imports.is_empty()
                || !scope.constants.is_empty()
                || !names.block.constants.is_empty())
        {
            let mut lexical = names.clone();
            lexical.block = scope.clone();
            std::borrow::Cow::Owned(lexical)
        } else {
            std::borrow::Cow::Borrowed(names)
        }
    }

    fn record(&self, names: &Names) -> Option<(String, Vec<String>)> {
        let scope = self.lexical(names);
        let tokens = tokens(&self.target);
        let mut target = Cursor::new(&tokens, 0);
        let base = methods::qualified(&mut target, &scope, &self.module).ok()?;
        let args = if target.t.is_empty() {
            Vec::new()
        } else {
            impls::arguments(&mut target, false).ok()?
        };
        target.done().ok()?;
        Some((base, args))
    }

    // Forward a concrete request to the generic record underlying the
    // alias. Every argument keeps its own source module through reordering,
    // repeated parameters, fixed arguments and further aliases.
    pub(super) fn forwarded(&self, names: &Names, actual: &[SourceArg]) -> Option<Application> {
        if actual.len() > self.params.len() {
            return None;
        }
        let mut actual = actual.to_vec();
        for p in &self.params[actual.len()..] {
            // Layout discovery uses the same simple path or integer
            // spellings accepted for generic record arguments.
            let value = p.default.as_ref()?;
            let arg = if let [name] = value.as_slice()
                && let Some(i) = self.params.iter().position(|p| p.name == *name)
            {
                actual.get(i)?.clone()
            } else {
                let tokens = tokens(value);
                let mut src = Cursor::new(&tokens, 0);
                if p.length && src.peek().starts_with(|c: char| c.is_ascii_digit()) {
                    src.next().ok()?;
                } else {
                    src.ident().ok()?;
                    while src.eat("::") {
                        src.ident().ok()?;
                    }
                }
                src.done().ok()?;
                let mut spelling = value.concat();
                // A qualified trait call can originate in a different
                // block. Freeze a default before forwarding it to record
                // lookup there. Layout discovery has no local scope yet.
                if let std::borrow::Cow::Owned(lexical) = self.lexical(names) {
                    if p.length {
                        let mut arg = Cursor::new(&tokens, 0);
                        spelling = memory::length(&mut arg, &lexical, &self.module).ok()?.to_string();
                        arg.done().ok()?;
                    } else if let Some(name) = lexical.primitive_name(&self.module, &spelling) {
                        spelling = name.to_owned();
                    } else if lexical.resolve(&self.module, &spelling).ok()?
                        != names.resolve(&self.module, &spelling).ok()?
                    {
                        return None;
                    }
                }
                (Some(self.module.clone()), spelling)
            };
            actual.push(arg);
        }
        if let [name] = self.target.as_slice()
            && let Some(index) = self.params.iter().position(|p| !p.length && &p.name == name)
        {
            // An identity alias can name an impl owner too.
            let (origin, spelling) = &actual[index];
            let owner = names.resolve(origin.as_deref()?, spelling).ok()?;
            return Some((owner, Vec::new()));
        }
        let (base, args) = self.record(names)?;
        let args = args
            .into_iter()
            .map(|name| {
                if let Some(index) = self.params.iter().position(|p| p.name == name) {
                    actual[index].clone()
                } else {
                    (Some(self.module.clone()), name)
                }
            })
            .collect();
        Some((base, args))
    }

    /// A named record literal can omit its arguments when the expected
    /// type is an instance of this alias's direct target. Require a
    /// one-to-one list with the same kinds of arguments.
    pub(super) fn contextual(&self, names: &Names, ty: TypeId) -> bool {
        let Some((base, args)) = self.record(names) else {
            return false;
        };
        args.len() == self.params.len()
            && args.iter().zip(&self.params).all(|(a, p)| *a == p.name)
            && names.types.instances.get(&base).is_some_and(|instances| {
                instances.iter().any(|(actual, owner)| {
                    *owner == ty
                        && actual.len() == args.len()
                        && actual
                            .iter()
                            .zip(&self.params)
                            .all(|(value, p)| value.value.is_some() == p.length)
                })
            })
    }
}

fn tokens(text: &[String]) -> Vec<Token<'_>> {
    text.iter()
        .map(|text| Token {
            text,
            line: 1,
            fragment: None,
            local: None,
        })
        .collect()
}

/// Pre-scan local aliases for record layout requests only. The body
/// parser checks actual visibility and arguments before using any layout.
pub(super) fn local_definitions(src: Cursor<'_>, module: &str) -> HashMap<String, Vec<Definition>> {
    let mut found = HashMap::<String, Vec<Definition>>::new();
    for (i, tokens) in src.t.windows(3).enumerate() {
        if tokens[0].text == "type"
            && tokens[2].text == "<"
            && let Ok((head, None)) = Cursor::new(&src.t[i..], src.file).item()
            && let Ok(def) = Definition::parse(module, Cursor::new(&head.t[2..], src.file), true)
        {
            found.entry(tokens[1].text.into()).or_default().push(def);
        }
    }
    found
}

/// Freeze the defining scope after all constants have their final
/// values. In particular, a subsequent block may reuse a const name.
pub(super) fn finish(names: &mut Names) {
    for definition in names.types.aliases.values_mut() {
        if definition.scope.is_none() {
            Arc::make_mut(definition).scope = Some(names.block.clone());
        }
    }
}

// A layout query can close an alias and its enclosing argument list
// with the same token. Split that token only in this type position.
pub(super) fn outer_type(
    c: &mut Tokens<'_, '_>,
    prog: &mut Program,
    names: &Names,
    module: &str,
) -> Result<Option<TypeId>> {
    let mut scan = Cursor::new(c.t, c.file);
    let Ok(path) = methods::qualified(&mut scan, names, module) else {
        return Ok(None);
    };
    if scan.peek() != "<" || !names.types.aliases.contains_key(&path) {
        return Ok(None);
    }
    let mut scan = Cursor::new(c.t, c.file);
    let (tokens, joint) = bounds::type_tokens(&mut scan, true)?;
    let mut split;
    let mut target = if joint {
        split = tokens.t.to_vec();
        split.last_mut().unwrap().text = ">";
        Cursor::new(&split, tokens.file)
    } else {
        scan.eat(",");
        scan.expect(">")?;
        tokens
    };
    let ty = read(&mut target, prog, names, module)?;
    target.done()?;
    c.t = &c.t[c.t.len() - scan.t.len()..];
    Ok(ty)
}

pub(super) fn read(c: &mut Tokens<'_, '_>, prog: &mut Program, names: &Names, module: &str) -> Result<Option<TypeId>> {
    if names.types.aliases.is_empty() {
        return Ok(None);
    }
    let mut scan = *c;
    let Ok(path) = methods::qualified(&mut scan, names, module) else {
        return Ok(None);
    };
    if !names.types.aliases.contains_key(&path) {
        return Ok(None);
    }
    let ty = instantiate(&mut scan, prog, names, module, &path)?;
    *c = scan;
    Ok(Some(ty))
}

pub(super) fn instantiate(
    c: &mut Tokens<'_, '_>,
    prog: &mut Program,
    names: &Names,
    module: &str,
    path: &str,
) -> Result<TypeId> {
    let definition = names.types.aliases.get(path).ok_or("unknown Rust alias")?;
    if names.types.alias_depth >= 24 || names.types.active_aliases.iter().any(|p| p == path) {
        return Err(format!("recursive Rust type alias '{path}'"));
    }
    let mut caller = names.clone();
    let budget = caller
        .types
        .alias_budget
        .get_or_insert_with(|| Arc::new(AtomicUsize::new(0)));
    if budget.fetch_add(1, Ordering::Relaxed) >= 128 {
        return Err("Rust type alias expansion limit".into());
    }
    caller.types.alias_depth += 1;
    let mut scoped = caller.clone();
    scoped.block = definition.scope.clone().unwrap_or_else(|| names.block.clone());
    if definition.scope.is_none() {
        finish(&mut scoped);
    }
    scoped.current_impl = None;
    scoped.types.active_aliases.push(path.to_owned());

    let mut args = Cursor::new(c.t, c.file);
    let mut closed = !args.eat("<") || args.eat(">");
    for param in &definition.params {
        let mut owned;
        // Explicit arguments use the caller. Omitted ones use the
        // definition's scope with all preceding arguments installed.
        let (mut arg, source, origin) = if closed {
            let default = param.default.as_ref().ok_or("missing generic Rust alias argument")?;
            owned = tokens(default);
            (Cursor::new(&owned, c.file), &scoped, definition.module.as_str())
        } else {
            let (mut value, joint) = bounds::type_tokens(&mut args, true)?;
            if joint {
                owned = value.t.to_vec();
                owned.last_mut().unwrap().text = ">";
                value = Cursor::new(&owned, value.file);
            }
            closed = joint || args.eat(">");
            if !closed {
                args.expect(",")?;
                closed = args.eat(">");
            }
            (value, &caller, module)
        };
        if param.length {
            // Rust requires braces around a compound const argument.
            // Do not accept the leading literal of an unbraced expression.
            let n = if arg.peek() == "{" {
                let mut whole = arg;
                whole.group("{")?;
                whole.done()?;
                constant::length(prog, source, origin, arg)?.0
            } else {
                let n = memory::length(&mut arg, source, origin)?;
                arg.done()?;
                n
            };
            let value = constant::Item::new_scalar(UINT, n.into(), false);
            Arc::make_mut(&mut scoped.block)
                .constants
                .insert(param.name.clone(), Some(value));
        } else {
            let spelling = arg;
            let ty = tagged::signature_type(&mut arg, prog, source, origin, false)?;
            arg.done()?;
            // A type parameter can shadow an item. The qualified spelling
            // self::T must continue to name that item, even in this alias.
            let key = format!("<alias{}>::{}", caller.types.alias_depth, param.name);
            if let Some(name) = associated::primitive_target(source, origin, spelling) {
                scoped.primitive_names.insert(key.clone(), name);
            }
            Arc::make_mut(&mut scoped.block)
                .imports
                .insert(modules::join(&definition.module, &param.name), key.clone());
            scoped.types.named.insert(key, ty);
        }
    }
    if !closed {
        return Err("too many generic Rust alias arguments".into());
    }
    let tokens = tokens(&definition.target);
    let mut target = Cursor::new(&tokens, c.file);
    let ty = tagged::signature_type(&mut target, prog, &scoped, &definition.module, false)?;
    target.done()?;
    c.t = &c.t[c.t.len() - args.t.len()..];
    Ok(ty)
}
