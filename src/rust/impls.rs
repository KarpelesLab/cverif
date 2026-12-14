//! Specialize generic records and their impls at the concrete owner
//! types named in this crate. Preserve Rust spellings separately from
//! target layout: Wrapper<usize> and Wrapper<u32> may have different
//! inherent methods despite occupying the same number of bytes.

use super::*;
use std::collections::HashSet;

pub(super) type Bindings<'a> = Vec<(&'a str, String)>;

pub(super) fn bind(names: &Names, module: &str, bindings: &Bindings<'_>) -> Result<Names> {
    let mut scoped = names.clone();
    for (param, arg) in bindings {
        let path = modules::join(module, param);
        if scoped.is_imported(&path) || scoped.const_names.contains(&path) || scoped.types.named.contains_key(&path) {
            return Err(format!("ambiguous Rust type parameter '{param}'"));
        }
        scoped.primitive_names.insert(path.clone(), arg.clone());
        scoped
            .types
            .named
            .insert(path, primitive(arg).ok_or("expected primitive Rust argument")?);
    }
    Ok(scoped)
}

pub(super) fn parameters<'a>(src: &mut Cursor<'a>) -> Result<Vec<&'a str>> {
    generic::parameters(src)?
        .into_iter()
        .map(|p| {
            if p.constant.is_none() {
                Ok(p.name)
            } else {
                Err("const parameter on a generic record".into())
            }
        })
        .collect()
}

fn arguments(src: &mut Tokens<'_, '_>) -> Result<Vec<String>> {
    let mut args = Vec::new();
    src.expect("<")?;
    while !src.eat(">") {
        let mut arg = src.ident()?.to_owned();
        while src.eat("::") {
            arg = modules::join(&arg, src.ident()?);
        }
        args.push(arg);
        if !src.eat(",") {
            src.expect(">")?;
            break;
        }
    }
    Ok(args)
}

fn concrete(names: &Names, module: &str, arguments: &[String]) -> Option<Vec<String>> {
    arguments
        .iter()
        .map(|a| names.primitive_name(module, a).map(str::to_owned))
        .collect()
}

pub(super) fn path(base: &str, args: &[String]) -> String {
    format!("{base}<{}>", args.join(","))
}

pub(super) fn concrete_path(src: &mut Tokens<'_, '_>, names: &Names, module: &str, base: &str) -> Result<String> {
    let args = concrete(names, module, &arguments(src)?).ok_or("expected primitive Rust type arguments")?;
    Ok(path(base, &args))
}

pub(super) struct Request<'d, 'a> {
    pub decl: &'d Decl<'a>,
    pub base: String,
    pub head: Cursor<'a>,
    params: Vec<&'a str>,
    module: &'d str,
    args: Vec<String>,
}

impl Request<'_, '_> {
    pub fn resolve(&self, names: &Names) -> Option<(String, Vec<String>, Names)> {
        let args = concrete(names, self.module, &self.args)?;
        let bindings = self.params.iter().copied().zip(args.iter().cloned()).collect();
        let scoped = bind(names, &self.decl.module, &bindings).ok()?;
        Some((path(&self.base, &args), args, scoped))
    }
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
                let Some(&(decl, head, ref params)) = records.get(&base) else {
                    continue;
                };
                let Ok(args) = arguments(&mut Cursor::new(&src.t[i..], src.file)) else {
                    continue;
                };
                if args.len() != params.len() || !seen.insert((&d.module, base.clone(), args.clone())) {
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
                    module: &d.module,
                    args,
                });
            }
        }
    }
    Ok(pending)
}

/// Select impl<T> Foo<T> for each concrete Foo in the source. An impl
/// may fix some arguments and use the others in a different order.
pub(super) fn owners<'a>(
    mut head: Cursor<'a>,
    names: &Names,
    module: &str,
    params: Option<&[&'a str]>,
) -> Result<Vec<(TypeId, Bindings<'a>)>> {
    let Some(params) = params else {
        let owner = head.scalar_type(names, module)?;
        head.done()?;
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
    let args = arguments(&mut head)?;
    if head.peek() != "where" {
        head.done()?;
    }
    let mut owners = Vec::new();
    for (concrete, ty) in names.types.instances.get(&base).into_iter().flatten() {
        let mut bindings = Bindings::new();
        if args.len() != concrete.len() {
            continue;
        }
        let matched = args.iter().zip(concrete).all(|(arg, actual)| {
            if let Some(&name) = params.iter().find(|&&p| p == arg) {
                if let Some((_, prior)) = bindings.iter().find(|(key, _)| *key == name) {
                    return prior == actual;
                }
                bindings.push((name, actual.clone()));
                true
            } else {
                names.primitive_name(module, arg) == Some(actual)
            }
        });
        if matched && bindings.len() == params.len() {
            owners.push((*ty, bindings));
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
        if !self
            .names
            .types
            .instances
            .get(&path)
            .is_some_and(|owners| owners.iter().any(|&(_, t)| t == ty))
        {
            return Ok(None);
        }
        let mut fields = probe;
        probe.group(probe.peek())?;
        if !matches!(probe.peek(), "" | "," | ";") {
            return Ok(None);
        }
        let value = self.construct(src.loc(), ty, &mut fields, depth)?;
        *src = fields;
        Ok(Some(if borrowed { self.borrow(value)? } else { value }))
    }
}
