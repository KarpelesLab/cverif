//! Specialize generic records and their impls at the concrete owner
//! types named in this crate. Preserve Rust spellings separately from
//! target layout: Wrapper<usize> and Wrapper<u32> may have different
//! inherent methods despite occupying the same number of bytes.

use super::*;
use generic::{Argument, Param};
use std::collections::HashSet;

#[derive(Clone)]
pub(super) struct Parameter<'a> {
    pub param: Param<'a>,
    pub method_bounds: Option<Cursor<'a>>,
    // Positions in the record's parameter list, after alias forwarding.
    // In impl<T> Pair<T,T>, both fields have the same declared bound.
    pub positions: Vec<usize>,
}

impl<'a> Parameter<'a> {
    pub fn new(param: Param<'a>, positions: Vec<usize>) -> Self {
        Self {
            param,
            method_bounds: None,
            positions,
        }
    }
}

pub(super) type Bindings<'a> = Vec<(Parameter<'a>, Argument)>;

/// Only strip method-specific where clauses after accounting for every
/// predicate. Bounds on projections and concrete types require a solver.
pub(super) fn method_bounds(clause: Cursor<'_>, names: &Names, bindings: &Bindings<'_>) -> Result<()> {
    parameter_bounds(clause, |name| {
        bindings
            .iter()
            .any(|(p, arg)| p.param.name == name && names.types.is_struct(arg.ty))
    })
}

pub(super) fn parameter_bounds(mut clause: Cursor<'_>, allowed: impl Fn(&str) -> bool) -> Result<()> {
    clause.expect("where")?;
    loop {
        let name = clause.ident()?;
        if !allowed(name) {
            return Err("unsupported Rust method bound".into());
        }
        clause.expect(":")?;
        if bounds::take_type(&mut clause)?.t.is_empty() {
            return Err("missing Rust method bound".into());
        }
        if !clause.eat(",") || clause.t.is_empty() {
            return clause.done();
        }
    }
}

pub(super) fn bind(names: &Names, module: &str, bindings: &Bindings<'_>) -> Result<Names> {
    let mut scoped = generic::bind(names, module, bindings.iter().map(|(p, arg)| (p.param.name, arg)))?;
    for (p, arg) in bindings {
        if !names.types.is_struct(arg.ty) {
            continue;
        }
        let param = p.param;
        let mut interfaces = bounds::interfaces(param.declaration, &scoped, module, param.name, arg.ty)?;
        if let Some(clause) = p.method_bounds {
            interfaces.extend(bounds::interfaces(clause, &scoped, module, param.name, arg.ty)?);
        }
        scoped.associated.bounds.insert(param.name.into(), interfaces);
        if let Some(fields) = names.current_impl.and_then(|ty| names.types.generic_fields.get(&ty)) {
            for (offset, index) in fields {
                if p.positions.contains(index) {
                    scoped.associated.receiver_fields.insert(*offset, param.name.into());
                }
            }
        }
    }
    Ok(scoped)
}

/// Read an associated declaration with the right Self and trait context.
/// A concrete impl has no substitutions, so borrow the crate's name
/// tables instead of cloning them for every constant or projection.
/// A failed lookup can be retried after other declarations resolve.
pub(super) fn with_scope<R>(
    names: &mut Names,
    module: &str,
    bindings: &Bindings<'_>,
    owner: TypeId,
    context: Option<(String, bool)>,
    read: impl FnOnce(&Names) -> Result<R>,
) -> Result<R> {
    let mut bound;
    let scoped = if bindings.is_empty() {
        names
    } else {
        bound = bind(names, module, bindings)?;
        &mut bound
    };
    let previous_owner = scoped.current_impl.replace(owner);
    let previous_context = std::mem::replace(&mut scoped.associated.context, context);
    let result = read(scoped);
    scoped.associated.context = previous_context;
    scoped.current_impl = previous_owner;
    result
}

pub(super) fn parameters<'a>(src: &mut Cursor<'a>) -> Result<Vec<Param<'a>>> {
    let params = generic::parameters(src)?;
    if params.iter().any(|p| !matches!(p.constant, None | Some("usize"))) {
        return Err("expected a usize const parameter on a Rust record".into());
    }
    Ok(params)
}

/// Leave the closing angle for the caller. In a trait bound, the
/// positional arguments can be followed by associated type equalities.
pub(super) fn positional(src: &mut Tokens<'_, '_>) -> Result<Vec<String>> {
    let mut args = Vec::new();
    src.expect("<")?;
    while !matches!(src.peek(), ">" | ">>") && !src.t.get(1).is_some_and(|t| t.text == "=") {
        let arg = if src.peek().starts_with(|ch: char| ch.is_ascii_digit()) {
            src.next()?.to_owned()
        } else {
            let mut arg = src.ident()?.to_owned();
            while src.eat("::") {
                arg = modules::join(&arg, src.ident()?);
            }
            arg
        };
        args.push(arg);
        if !src.eat(",") && !matches!(src.peek(), ">" | ">>") {
            return Err("expected a comma or closing angle after Rust argument".into());
        }
    }
    Ok(args)
}

pub(super) fn arguments(src: &mut Tokens<'_, '_>, outer: bool) -> Result<Vec<String>> {
    let args = positional(src)?;
    if outer && src.eat(">>") {
        return Ok(args);
    }
    src.expect(">")?;
    if outer {
        src.expect(">")?;
    }
    Ok(args)
}

pub(super) fn concrete(names: &Names, module: &str, arg: &str, length: bool) -> Option<Argument> {
    if length {
        let tokens = lex::lex(arg).ok()?;
        let mut src = cfg::cursor(&tokens);
        let n = memory::length(&mut src, names, module).ok()?;
        src.done().ok()?;
        generic::constant_arg("usize", n.into()).ok()
    } else if let Some(name) = names.primitive_name(module, arg) {
        generic::inferred_type(primitive(name)?, name).ok()
    } else {
        // Preserve nominal identity. Layout equality cannot select the
        // implementation of a trait on a concrete record.
        let path = names.resolve(module, arg).ok()?;
        let ty = *names.types.named.get(&path)?;
        if !names.types.is_struct(ty) {
            return None;
        }
        names.types.require_layout(ty).ok()?;
        Some(Argument {
            text: names.types.paths.get(&ty)?.clone(),
            ty,
            value: None,
        })
    }
}

pub(super) fn path(base: &str, args: &[Argument]) -> String {
    let display = args.iter().map(|a| a.text.as_str()).collect::<Vec<_>>().join(",");
    format!("{base}<{display}>")
}

// In an impl such as Id<Wrapper<T>>, preserve the inner owner and its
// parameters while unwrapping identity aliases. Each wrapper consumes
// one argument and one closing angle, possibly part of a joint token.
fn owner_arguments(
    src: &mut Tokens<'_, '_>,
    names: &Names,
    module: &str,
    mut base: String,
) -> Result<(String, Vec<String>)> {
    if src.peek() != "<" && names.types.aliases.contains_key(&base) {
        return Ok((base, Vec::new()));
    }
    let mut depth = 0;
    while names.types.aliases.get(&base).is_some_and(|alias| alias.identity()) {
        let mut inner = *src;
        inner.expect("<")?;
        let path = methods::qualified(&mut inner, names, module)?;
        if inner.peek() != "<" {
            break;
        }
        depth += 1;
        if depth >= 24 {
            return Err("Rust alias nesting limit".into());
        }
        base = path;
        *src = inner;
    }
    let args = positional(src)?;
    let mut remaining = depth + 1;
    while remaining > 0 {
        if remaining < depth + 1 {
            src.eat(",");
        }
        if remaining >= 2 && src.eat(">>") {
            remaining -= 2;
        } else {
            src.expect(">")?;
            remaining -= 1;
        }
    }
    Ok((base, args))
}

pub(super) fn concrete_path(src: &mut Tokens<'_, '_>, names: &Names, module: &str, base: &str) -> Result<String> {
    // A lifetime-only struct is registered under its bare name. Consume
    // only a complete list of lifetime arguments in that case.
    if names.types.named.get(base).is_some_and(|&ty| names.types.is_struct(ty)) {
        src.expect("<")?;
        loop {
            if !src.next()?.starts_with('\'') {
                return Err("expected a Rust lifetime argument".into());
            }
            if !src.eat(",") || src.peek() == ">" {
                break;
            }
        }
        src.expect(">")?;
        return Ok(base.to_owned());
    }
    let alias = names.types.aliases.contains_key(base);
    let (base, args) = owner_arguments(src, names, module, base.to_owned())?;
    let args = args.into_iter().map(|arg| (Some(module.to_owned()), arg)).collect();
    let (base, args) = aliases::record_target(names, base, args).ok_or("unresolved Rust record alias")?;
    if alias
        && args.is_empty()
        && let Some(original) = names.types.named.get(&base).and_then(|ty| names.types.paths.get(ty))
    {
        return Ok(original.clone());
    }
    let Some((example, _)) = names.types.instances.get(&base).and_then(|v| v.first()) else {
        return Err(format!("unknown generic Rust record '{base}'"));
    };
    if args.len() != example.len() {
        return Err("wrong number of Rust record arguments".into());
    }
    let args = args
        .iter()
        .zip(example)
        .map(|((source, a), shape)| concrete(names, source.as_deref()?, a, shape.value.is_some()))
        .collect::<Option<Vec<_>>>()
        .ok_or("expected primitive, record or usize const arguments")?;
    Ok(path(&base, &args))
}

pub(super) struct Request<'d, 'a> {
    pub decl: &'d Decl<'a>,
    pub base: String,
    pub head: Cursor<'a>,
    pub params: Vec<Param<'a>>,
    args: Vec<aliases::SourceArg>,
}

impl Request<'_, '_> {
    pub fn resolve(&self, names: &Names) -> Option<(String, Vec<Argument>, Names)> {
        let args = self
            .params
            .iter()
            .zip(&self.args)
            .map(|(p, (module, a))| concrete(names, module.as_deref()?, a, p.constant.is_some()))
            .collect::<Option<Vec<_>>>()?;
        let bindings = self.params.iter().zip(&args).map(|(p, a)| (p.name, a));
        let scoped = generic::bind(names, &self.decl.module, bindings).ok()?;
        Some((path(&self.base, &args), args, scoped))
    }
}

// Discovery also sees the unsplit closing angle of a type annotation
// immediately followed by its initializer, e.g. let a: Alias<u8>=...
fn layout_arguments(src: Cursor<'_>) -> Option<Vec<String>> {
    let mut split;
    let mut args = src;
    if let Some(i) = src
        .t
        .iter()
        .position(|t| matches!(t.text, ">" | ">>" | ">=" | ">>=" | ";"))
        && let Some(close) = src.t[i].text.strip_suffix('=')
    {
        split = src.t[..=i].to_vec();
        split[i].text = close;
        args = Cursor::new(&split, src.file);
    }
    let mut one = args;
    arguments(&mut one, false).or_else(|_| arguments(&mut args, true)).ok()
}

/// Discover concrete type mentions in signatures, aliases, impl headers,
/// and constructors. This only schedules possible layouts. The parser
/// still checks every actual type use and method call independently.
pub(super) fn requests<'d, 'a>(decls: &'d [Decl<'a>], names: &Names) -> Result<Vec<Request<'d, 'a>>> {
    let mut records = HashMap::new();
    for d in decls {
        let mut head = d.head;
        if !head.eat("struct") || d.export.unsupported.is_some() {
            continue;
        }
        let base = modules::join(&d.module, head.ident()?);
        if let Ok(params) = parameters(&mut head)
            && !params.is_empty()
        {
            if let Some(i) = head.t.iter().position(|t| t.text == "where") {
                head.t = &head.t[..i];
            }
            records.insert(base, (d, head, params));
        }
    }
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let mut pending = Vec::new();
    let mut seen = HashSet::new();
    for d in decls {
        for src in [Some(d.head), d.body].into_iter().flatten() {
            let local = aliases::local_definitions(src, &d.module);
            for (i, token) in src.t.iter().enumerate().skip(1) {
                if token.text != "<" {
                    continue;
                }
                // A type path uses Foo<T>. A constructor or associated
                // function expression uses Foo::<T>.
                let end = i - usize::from(src.t[i - 1].text == "::");
                let Some(mut start) = end.checked_sub(1) else { continue };
                while start >= 2 && src.t[start - 1].text == "::" {
                    start -= 2;
                }
                let spelling = src.t[start..end].iter().map(|t| t.text).collect::<String>();
                let Ok(base) = names.resolve(&d.module, &spelling) else {
                    continue;
                };
                if !records.contains_key(&base)
                    && !names.types.aliases.contains_key(&base)
                    && !local.contains_key(&spelling)
                {
                    continue;
                }
                // A type argument such as bytes::<Buffer<u16, 4>>() can
                // be the only concrete mention of Buffer in the crate.
                // Discover its layout even when both angles share a token.
                // A bare use has no argument list to discover. Schedule
                // its possible default layout at the declaration instead.
                let args = if start > 0 && src.t[start - 1].text == "type" {
                    Vec::new()
                } else if let Some(args) = layout_arguments(Cursor::new(&src.t[i..], src.file)) {
                    args
                } else {
                    continue;
                };
                let args: Vec<_> = args.into_iter().map(|arg| (Some(d.module.clone()), arg)).collect();
                let forwarded = local
                    .get(&spelling)
                    .into_iter()
                    .flatten()
                    .filter_map(|alias| alias.forwarded(names, &args));
                for (base, args) in std::iter::once((base, args.clone())).chain(forwarded) {
                    let Some((base, args)) = aliases::record_target(names, base, args) else {
                        continue;
                    };
                    let Some(&(decl, head, ref params)) = records.get(&base) else {
                        continue;
                    };
                    if args.len() != params.len() || !seen.insert((base.clone(), args.clone())) {
                        continue;
                    }
                    if pending.len() >= 4096 {
                        return Err("Rust generic layout limit".into());
                    }
                    pending.push(Request {
                        decl,
                        base,
                        head,
                        params: params.clone(),
                        args,
                    });
                }
            }
        }
    }
    Ok(pending)
}

/// Select impl<T> Foo<T> for each concrete Foo in the source. An impl
/// may fix some arguments and use the others in a different order.
pub(super) fn owners<'a>(
    head: Cursor<'a>,
    names: &Names,
    module: &str,
    params: Option<&[Param<'a>]>,
) -> Result<Vec<(TypeId, Bindings<'a>)>> {
    matching_owners(head, names, module, params, false)
}

/// An operator can have several implementations on one owner. If a
/// fixed argument is unknown or a parameter only appears in the RHS,
/// omitting that implementation could silently select another overload.
pub(super) fn matching_owners<'a>(
    mut head: Cursor<'a>,
    names: &Names,
    module: &str,
    params: Option<&[Param<'a>]>,
    require_complete: bool,
) -> Result<Vec<(TypeId, Bindings<'a>)>> {
    let Some(params) = params.filter(|params| !params.is_empty()) else {
        let owner = head.owner_type(names, module)?;
        // A concrete impl can have a where clause too. Its methods can
        // shadow a derived method even though no generic binding is needed.
        if head.peek() != "where" {
            head.done()?;
        }
        return Ok(if names.types.paths.contains_key(&owner) {
            vec![(owner, vec![])]
        } else {
            vec![]
        });
    };
    let mut base = head.ident()?.to_owned();
    while head.eat("::") {
        base = modules::join(&base, head.ident()?);
    }
    let base = names.resolve(module, &base)?;
    let (base, args) = owner_arguments(&mut head, names, module, base)?;
    let args = args
        .into_iter()
        .map(|arg| {
            let origin = (!params.iter().any(|p| p.name == arg)).then(|| module.to_owned());
            (origin, arg)
        })
        .collect();
    let (base, args) = aliases::record_target(names, base, args).ok_or("unsupported generic Rust impl owner")?;
    if head.peek() != "where" {
        head.done()?;
    }
    let mut owners = Vec::new();
    for (owner_args, ty) in names.types.instances.get(&base).into_iter().flatten() {
        let mut bindings = Bindings::new();
        if args.len() != owner_args.len() {
            continue;
        }
        let mut unknown = false;
        let matched = args
            .iter()
            .zip(owner_args)
            .enumerate()
            .all(|(i, ((origin, arg), actual))| {
                if let Some(source) = origin {
                    if let Some(fixed) = concrete(names, source, arg, actual.value.is_some()) {
                        fixed == *actual
                    } else {
                        // Keep checking the remaining arguments. A known
                        // mismatch elsewhere still excludes this owner.
                        unknown = true;
                        require_complete
                    }
                } else if let Some(param) = params.iter().find(|p| p.name == arg) {
                    if param.constant.is_some() != actual.value.is_some() {
                        return false;
                    }
                    if let Some((bound, prior)) = bindings.iter_mut().find(|(key, _)| key.param.name == param.name) {
                        bound.positions.push(i);
                        return prior == actual;
                    }
                    bindings.push((Parameter::new(*param, vec![i]), actual.clone()));
                    true
                } else {
                    false
                }
            });
        if matched {
            if !unknown && bindings.len() == params.len() {
                owners.push((*ty, bindings));
            } else if require_complete {
                return Err("unresolved generic Rust operator owner".into());
            }
        }
    }
    Ok(owners)
}

impl<'a> Parser<'_, 'a> {
    /// A type annotation or callee parameter fixes the owner of a whole
    /// constructor expression. Do not propagate that type through a later
    /// operator, method, field projection, or cast.
    pub(super) fn contextual_record(
        &mut self,
        src: &mut Cursor<'a>,
        expected: TypeId,
        depth: usize,
        tail_only: bool,
    ) -> Result<Option<Expr>> {
        if self.names.types.instances.is_empty() {
            return Ok(None);
        }
        let mut probe = *src;
        let borrowed = probe.eat("&");
        let ty = if borrowed && memory::is_ref(self.prog, expected) {
            probe.eat("mut");
            self.prog.pointee(expected).unwrap()
        } else {
            expected
        };
        if !self.names.types.is_struct(ty) {
            return Ok(None);
        }
        let Ok(first) = probe.ident() else { return Ok(None) };
        let mut name = first.to_owned();
        while probe.eat("::") {
            let Ok(part) = probe.ident() else { return Ok(None) };
            name = modules::join(&name, part);
        }
        if !matches!(probe.peek(), "(" | "{") {
            return Ok(None);
        }
        let path = self.names.resolve(self.module, &name)?;
        let direct = self
            .names
            .types
            .instances
            .get(&path)
            .is_some_and(|owners| owners.iter().any(|&(_, t)| t == ty));
        let alias = probe.peek() == "{"
            && self
                .names
                .types
                .aliases
                .get(&path)
                .is_some_and(|alias| alias.contextual(&self.names, ty));
        if !direct && !alias {
            return Ok(None);
        }
        let mut fields = probe;
        probe.group(probe.peek())?;
        if !probe.t.is_empty() && (tail_only || !matches!(probe.peek(), "," | ";")) {
            return Ok(None);
        }
        let value = self.construct(src.loc(), ty, &mut fields, depth)?;
        *src = fields;
        Ok(Some(if borrowed { self.borrow(value)? } else { value }))
    }
}
