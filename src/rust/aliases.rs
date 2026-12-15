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
pub(super) struct Definition {
    module: String,
    params: Vec<(String, bool)>,
    target: Vec<String>,
    // Block aliases share the pending scope while the block's type and
    // constant declarations resolve. Freeze it before reading statements.
    scope: Option<constant::Scope>,
}

impl Definition {
    pub(super) fn parse(module: &str, mut head: Cursor<'_>, local: bool) -> Result<Self> {
        head.expect("<")?;
        let mut params = Vec::new();
        loop {
            let length = head.eat("const");
            let name = head.ident()?.to_owned();
            if matches!(name.as_str(), "_" | "Self" | "core" | "std")
                || primitive_name(&name)
                || params.iter().any(|(p, _)| p == &name)
                || params.len() >= 32
            {
                return Err("invalid generic Rust alias parameter".into());
            }
            if length {
                head.expect(":")?;
                head.expect("usize")?;
            }
            params.push((name, length));
            if !head.eat(",") || matches!(head.peek(), ">" | ">=") {
                break;
            }
        }
        if !head.eat(">=") {
            head.expect(">")?;
            head.expect("=")?;
        }
        if head.t.is_empty()
            || head.t.iter().any(|t| t.text == "Self")
            || params
                .iter()
                .any(|(p, length)| !length && !head.t.iter().any(|t| t.text == p))
        {
            return Err("unsupported generic Rust alias target".into());
        }
        Ok(Self {
            module: module.to_owned(),
            params,
            target: head.t.iter().map(|t| t.text.to_owned()).collect(),
            scope: (!local).then(Default::default),
        })
    }

    pub(super) fn identity(&self) -> bool {
        matches!(self.params.as_slice(), [(name, false)] if self.target.as_slice() == std::slice::from_ref(name))
    }

    fn record(&self, names: &Names) -> Option<(String, Vec<String>)> {
        let mut lexical;
        let scope = if let Some(scope) = &self.scope
            && (!scope.imports.is_empty() || !names.block.imports.is_empty())
        {
            lexical = names.clone();
            lexical.block = scope.clone();
            &lexical
        } else {
            names
        };
        let tokens = self.tokens();
        let mut target = Cursor::new(&tokens, 0);
        let base = methods::qualified(&mut target, scope, &self.module).ok()?;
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
        if actual.len() != self.params.len() {
            return None;
        }
        if let [name] = self.target.as_slice()
            && let Some(index) = self.params.iter().position(|(p, length)| !length && p == name)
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
                if let Some(index) = self.params.iter().position(|(p, _)| p == &name) {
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
            && args.iter().zip(&self.params).all(|(a, (name, _))| a == name)
            && names.types.instances.get(&base).is_some_and(|instances| {
                instances.iter().any(|(actual, owner)| {
                    *owner == ty
                        && actual.len() == args.len()
                        && actual
                            .iter()
                            .zip(&self.params)
                            .all(|(value, (_, length))| value.value.is_some() == *length)
                })
            })
    }

    fn tokens(&self) -> Vec<Token<'_>> {
        self.target
            .iter()
            .map(|text| Token {
                text,
                line: 1,
                fragment: None,
                local: None,
            })
            .collect()
    }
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
    if scan.peek() != "<" || !names.types.aliases.contains_key(&path) {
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
    args.expect("<")?;
    for (i, (param, length)) in definition.params.iter().enumerate() {
        if i > 0 {
            args.expect(",")?;
        }
        let (tokens, joint) = bounds::type_tokens(&mut args, true)?;
        let mut split;
        let mut arg = if joint {
            split = tokens.t.to_vec();
            split.last_mut().unwrap().text = ">";
            Cursor::new(&split, tokens.file)
        } else {
            tokens
        };
        if *length {
            if arg.peek().starts_with(|c: char| c.is_ascii_digit())
                && !arg.peek().ends_with("usize")
                && expr::literal(arg.loc(), arg.peek(), &caller.types)?.ty != expr::INFER
            {
                return Err("expected a usize alias argument".into());
            }
            let n = memory::length(&mut arg, &caller, module)?;
            Arc::make_mut(&mut scoped.block)
                .constants
                .insert(param.clone(), Some((UINT, n.into())));
        } else {
            let spelling = arg;
            let ty = tagged::signature_type(&mut arg, prog, &caller, module, false)?;
            // A type parameter can shadow an item. The qualified spelling
            // self::T must continue to name that item, even in this alias.
            let key = format!("<alias{}>::{param}", caller.types.alias_depth);
            Arc::make_mut(&mut scoped.block)
                .imports
                .insert(modules::join(&definition.module, param), key.clone());
            if let Some(name) = associated::primitive_target(&caller, module, spelling) {
                scoped.primitive_names.insert(key.clone(), name);
            }
            scoped.types.named.insert(key, ty);
        }
        arg.done()?;
        if i + 1 == definition.params.len() {
            if !joint {
                args.eat(",");
                args.expect(">")?;
            }
        } else if joint {
            return Err("missing generic Rust alias argument".into());
        }
    }
    let tokens = definition.tokens();
    let mut target = Cursor::new(&tokens, c.file);
    let ty = tagged::signature_type(&mut target, prog, &scoped, &definition.module, false)?;
    target.done()?;
    c.t = &c.t[c.t.len() - args.t.len()..];
    Ok(ty)
}
