//! A local implementation of the standard Future trait can be executed
//! in the caller. The pinned object has one stable place, and the poll
//! method has fresh arguments and locals on every invocation.
use super::*;

pub(in crate::rust) const TRAIT: &str = "core::future::future::Future";

pub(in crate::rust) struct Implementation<'a> {
    standalone: Option<u32>,
    loc: Loc,
    module: String,
    bindings: impls::Bindings<'a>,
    output: TypeId,
    context: &'a str,
    body: Cursor<'a>,
    incomplete: bool,
}

fn standard(c: &mut Cursor<'_>, names: &Names, module: &str, item: &str) -> Result<()> {
    let path = methods::qualified(c, names, module)?;
    if names.standard_item(&path) != Some(item) {
        return Err(format!("expected core::{item}"));
    }
    Ok(())
}

fn owners<'a>(d: &Decl<'a>, names: &Names) -> Result<Vec<(TypeId, impls::Bindings<'a>)>> {
    let module = &d.module;
    let mut head = d.head;
    head.expect("impl")?;
    let params = if head.peek() == "<" {
        Some(impls::parameters(&mut head)?)
    } else {
        None
    };
    standard(&mut head, names, module, "future::Future")?;
    head.expect("for")?;
    impls::owners(head, names, module, params.as_deref())
}

fn implementation<'a>(
    prog: &mut Program,
    names: &Names,
    d: &Decl<'a>,
    incomplete: bool,
    owner: TypeId,
    bindings: impls::Bindings<'a>,
) -> Result<Implementation<'a>> {
    let module = &d.module;
    if !names.types.is_struct(owner) || names.destructors.contains_key(&owner) || d.export.unsupported.is_some() {
        return Err("unsupported Rust future owner".into());
    }
    let mut items = d.body.ok_or("missing Rust Future implementation")?;
    let mut output = None;
    let mut declared = None;
    let mut poll = None;
    while !items.t.is_empty() {
        let attr = items.attributes(module, &mut String::new())?;
        if attr.unsupported.is_some() || attr.symbol.is_some() || attr.naked || attr.track_caller {
            return Err("unsupported Rust Future item attribute".into());
        }
        let loc = items.loc();
        let (mut item, body) = items.item()?;
        if item.eat("type") && output.is_none() && body.is_none() {
            item.expect("Output")?;
            item.expect("=")?;
            output = Some(output_type(&mut item, prog, names, module)?);
        } else if item.eat("fn") && poll.is_none() {
            item.expect("poll")?;
            let mut args = item.group("(")?;
            args.eat("mut");
            args.expect("self")?;
            args.expect(":")?;
            standard(&mut args, names, module, "pin::Pin")?;
            parse_type_argument(&mut args, |receiver| {
                receiver.expect("&")?;
                receiver.expect("mut")?;
                if !receiver.eat("Self") && receiver.scalar_type(names, module)? != owner {
                    return Err("different Rust Future receiver type".into());
                }
                Ok(())
            })?;
            args.expect(",")?;
            let context = args.binding_name()?;
            args.expect(":")?;
            if !context_ref(&mut args, names, module) {
                return Err("expected the standard Future context".into());
            }
            args.eat(",");
            args.done()?;
            item.expect("->")?;
            standard(&mut item, names, module, "task::Poll")?;
            declared = parse_type_argument(&mut item, |inner| {
                if inner.eat("Self") {
                    inner.expect("::")?;
                    inner.expect("Output")?;
                    Ok(None)
                } else {
                    output_type(inner, prog, names, module).map(Some)
                }
            })?;
            poll = Some((loc, context, body.ok_or("missing Rust poll body")?));
        } else {
            return Err("unexpected item in a Rust Future implementation".into());
        }
        item.done()?;
    }
    let (loc, context, body) = poll.ok_or("missing Rust poll method")?;
    // The associated type may come after the method.
    let output = output.ok_or("missing Rust Future output type")?;
    if declared.is_some_and(|ty| ty != output) {
        return Err("different Rust Future output type".into());
    }
    // A trait bound on T may supply a method with the same name as
    // an inherent method on its concrete primitive specialization.
    if bindings.iter().any(|(_, arg)| arg.value.is_none())
        && body.t.windows(3).enumerate().any(|(i, t)| {
            if t[0].text != "." || t[2].text != "(" {
                return false;
            }
            // The receiver of these calls is always Pin<&mut Self>.
            // pinned_receiver also checks for competing method names.
            let mut prefix = body.t[..i].iter().rev().map(|token| token.text);
            match (t[1].text, prefix.next()) {
                ("as_mut" | "get_mut", Some("self")) => false,
                ("get_mut", Some(")")) => !prefix.take(4).eq(["(", "as_mut", ".", "self"]),
                _ => true,
            }
        })
    {
        return Err("method lookup in a generic Rust Future".into());
    }
    Ok(Implementation {
        standalone: None,
        loc,
        output,
        context,
        module: module.clone(),
        bindings,
        body,
        incomplete,
    })
}

pub(in crate::rust) fn collect(
    prog: &mut Program,
    krate: &mut Crate<'_>,
    incomplete: &std::collections::HashSet<String>,
) -> Result<()> {
    for d in &krate.decls {
        if d.head.peek() != "impl" || !d.head.t.iter().any(|t| t.text == "for") {
            continue;
        }
        // Other trait implementations and unsupported Future signatures
        // do not make their owners available to the executor.
        let Ok(instances) = owners(d, &krate.names) else {
            continue;
        };
        for (owner, bindings) in instances {
            let scoped;
            let names = if bindings.is_empty() {
                &krate.names
            } else {
                scoped = impls::bind(&krate.names, &d.module, &bindings)?;
                &scoped
            };
            if let Ok(method) = implementation(prog, names, d, incomplete.contains(&d.module), owner, bindings)
                && krate.poll_methods.insert(owner, method).is_some()
            {
                return Err("ambiguous Rust Future implementations".into());
            }
        }
    }
    Ok(())
}

/// A standalone method must work for every valid receiver, independently
/// of the states reached in an executor. It additionally needs the
/// receiver's memory layout and the native calling convention of Poll.
pub(in crate::rust) fn install(prog: &mut Program, krate: &mut Crate<'_>) {
    let mut methods: Vec<_> = krate.poll_methods.iter_mut().collect();
    methods.sort_unstable_by_key(|&(ty, _)| *ty);
    for (&owner, method) in methods {
        let item = krate.names.item_path(Some(owner), Some(TRAIT), "", "poll");
        let mut f = declaration(format!("{}::{item}", krate.name).into(), method.loc);
        let signature = krate.names.types.require_borrow(prog, owner).and_then(|()| {
            let ret = poll_type(prog, method.output)?;
            if !tagged::tag_only(prog, ret) && !tagged::pair(prog, ret) {
                return Err("unsupported Rust Future::poll return convention".into());
            }
            Ok(ret)
        });
        match signature {
            Ok(ret) => {
                let receiver = memory::reference(prog, owner);
                let context = krate.names.types.context_ref;
                f.locals = vec![
                    Local {
                        name: "self".into(),
                        ty: receiver,
                    },
                    Local {
                        name: method.context.into(),
                        ty: context,
                    },
                ];
                f.nparams = 2;
                let ty = Arc::make_mut(&mut f.ty);
                ty.params = vec![receiver, context];
                ty.ret = ret;
            }
            Err(why) => f.unsupported = Some(why),
        }
        let id = prog.funcs.len() as u32;
        let ty = f.ty.clone();
        f.body = Some(Body::default());
        prog.funcs.push(f);
        register_function(prog, id, Abi::Native, true, true, Signature::default());
        prog.rust.get_mut(&id).unwrap().pin_poll = true;
        if krate.opts.instance.is_none()
            && let Some(prefix) = symbols::legacy_poll(
                &krate.name,
                &method.module,
                &krate.names.types.paths[&owner],
                &method.bindings,
            )
        {
            if method.bindings.is_empty() {
                prog.rust_legacy_methods.insert(id, (prefix, false));
            } else {
                prog.rust_legacy_instances.insert(id, (prefix, Default::default()));
                method.standalone = Some(id);
            }
        }
        krate.items.push(Item {
            bindings: method.bindings.clone(),
            trait_default: false,
            owner: Some(owner),
            interface: Some(TRAIT.into()),
            module: method.module.clone(),
            name: "poll",
            id,
            ty,
            body: Some(method.body),
        });
    }
}

impl<'a> Parser<'_, 'a> {
    fn future_record(&self, c: &mut Cursor<'a>) -> Option<TypeId> {
        let mut path = self.future_path(c)?;
        if c.eat("::") {
            path = impls::concrete_path(c, &self.names, self.module, &path).ok()?;
        }
        self.names.types.named.get(&path).copied()
    }

    // Recognize only direct constructors and ordinary locals. In an
    // async body a struct may be used without ever being awaited.
    pub(super) fn custom_source(&self, mut c: Cursor<'a>, pinned: bool) -> Option<(TypeId, Option<u32>)> {
        let methods = self.poll_methods?;
        if methods.is_empty() {
            return None;
        }
        let (ty, local) = if let Some(id) = self.scoped_id(c.local_name())
            && !self.futures.marker(id)
            && c.t.get(1).is_none_or(|t| matches!(t.text, "." | ","))
        {
            c.next().ok()?;
            (self.locals[id as usize].ty, Some(id))
        } else {
            let ty = self.future_record(&mut c)?;
            if !matches!(c.peek(), "(" | "{") {
                return None;
            }
            c.group(c.peek()).ok()?;
            (ty, None)
        };
        let end = if pinned {
            matches!(c.peek(), "" | ",")
        } else {
            c.eat(".") && c.peek() == "await"
        };
        (end && methods.contains_key(&ty)).then_some((ty, local))
    }

    pub(super) fn custom_poll(
        &mut self,
        src: &mut Cursor<'a>,
        setup: &mut Vec<Stmt>,
        depth: usize,
        owner: TypeId,
        local: Option<u32>,
    ) -> Result<Expr> {
        let loc = src.loc();
        let value = if let Some(id) = local {
            src.next()?;
            read(loc, id, owner)
        } else {
            self.future_record(src).ok_or("unknown Rust future constructor")?;
            self.construct(loc, owner, src, depth + 1)?
        };
        self.poll_receiver(owner, value, setup, depth)
    }

    // pin! owns the value. Pin::new borrows it, so in that case keep
    // the pointer in the machine and update the caller's original fields.
    pub(super) fn poll_receiver(
        &mut self,
        owner: TypeId,
        value: Expr,
        setup: &mut Vec<Stmt>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = value.loc;
        let method = &self.poll_methods.unwrap()[&owner];
        let receiver = self.slot("self", value.ty);
        self.futures.receivers.insert(receiver);
        setup.push(init(receiver, value));
        let mut scope = vec![receiver];
        if method.context != "_" {
            let id = self.slot(method.context, self.names.types.context_ref);
            self.futures.contexts.insert(id);
            scope.push(id);
        }

        let calls = self.generics.as_ref().ok_or("poll in constant")?;
        if let Some(id) = method.standalone
            && let Some((_, callers)) = self.prog.rust_legacy_instances.get_mut(&id)
        {
            callers.insert(calls.caller);
        }
        let root = calls.names;
        let mut names = impls::bind(root, &method.module, &method.bindings)?;
        names.current_impl = Some(owner);
        names.associated.context = None;
        let previous = std::mem::replace(&mut self.names, std::borrow::Cow::Owned(names));
        let module = std::mem::replace(&mut self.module, &method.module);
        let caller_traits = self.array_traits;
        self.array_traits |= method.incomplete;
        let output = self.poll_type(method.output)?;
        let body = self.async_block(scope, Some(output), method.body, false, setup, depth + 1);
        self.module = module;
        self.names = previous;
        self.array_traits = caller_traits;
        let (save, result, ready) = self.unpack(body?)?;
        Ok(self.suspend(loc, sequence(save, ready), result))
    }

    // Deref through Pin<&mut Self> for field access. Exposing a pointer
    // with get_mut also requires the record's real memory layout.
    pub(in crate::rust) fn pinned_receiver(&mut self, loc: Loc, id: u32, c: &mut Cursor<'a>) -> Result<Expr> {
        let ty = self.locals[id as usize].ty;
        let value = read(loc, id, ty);
        c.expect(".")?;
        if c.t.get(1).is_some_and(|t| t.text == "(") {
            if c.eat("as_mut") {
                self.check_builtin_method("as_mut")?;
                c.group("(")?.done()?;
                c.expect(".")?;
            }
            c.expect("get_mut")?;
            self.check_builtin_method("get_mut")?;
            c.group("(")?.done()?;
            if memory::is_ref(self.prog, ty) {
                return Ok(value);
            }
            return self.borrow(value);
        }
        self.field(value, c.next()?)
    }
}
