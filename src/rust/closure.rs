//! Local, nonescaping closures. A call uses the scope from the definition
//! and evaluates the caller's operands exactly once, before the body.
//! No closure object or environment layout is assumed in the binary.

use super::block_expr::sequence;
use super::expr::expr;
use super::*;

#[derive(Clone)]
struct Param<'a> {
    pattern: Pattern<'a>,
    ty: Option<TypeId>,
    refs: usize,
}

#[derive(Clone)]
enum Pattern<'a> {
    Name(&'a str),
    Tuple(Vec<(Pattern<'a>, usize)>),
}

impl Pattern<'_> {
    fn binds(&self, captured: &str) -> bool {
        match self {
            Self::Name(name) => *name == captured,
            Self::Tuple(fields) => fields.iter().any(|(pattern, _)| pattern.binds(captured)),
        }
    }
}

fn references(c: &mut Cursor<'_>) -> usize {
    if c.eat("&&") {
        2
    } else if c.eat("&") {
        1 + usize::from(c.eat("&"))
    } else {
        0
    }
}

fn pattern<'a>(c: &mut Cursor<'a>, depth: usize) -> Result<Pattern<'a>> {
    if depth >= 32 {
        return Err("Rust closure pattern nesting limit".into());
    }
    if c.peek() != "(" {
        c.eat("mut");
        return Ok(Pattern::Name(c.binding_name()?));
    }
    let mut group = c.group("(")?;
    let mut fields = Vec::new();
    while !group.t.is_empty() {
        let refs = references(&mut group);
        fields.push((pattern(&mut group, depth + 1)?, refs));
        if !group.eat(",") {
            group.done()?;
        }
    }
    if fields.len() == 1 {
        return Err("expected multiple fields in a Rust tuple pattern".into());
    }
    Ok(Pattern::Tuple(fields))
}

#[derive(Clone)]
pub(super) struct Closure<'a> {
    scope: Vec<u32>,
    items: constant::Scope,
    moved: bool,
    block: bool,
    params: Vec<Param<'a>>,
    ret: Option<TypeId>,
    body: Cursor<'a>,
}

pub(super) enum Callback<'a> {
    Local(Closure<'a>),
    // Function items passed directly as callbacks have no captures.
    Function(Loc, u32, Arc<FuncType>),
    CStrAsPtr,
    NonZero(nonzero::Item<'a>),
    From(TypeId),
}

impl Callback<'_> {
    // A logical tuple has no external storage layout. A predicate can
    // immediately destructure its borrow without exposing that address.
    pub(super) fn destructures_borrowed_pair(&self) -> bool {
        let Self::Local(local) = self else { return false };
        matches!(
            local.params.as_slice(),
            [Param {
                refs: 1,
                pattern: Pattern::Tuple(_),
                ..
            }]
        )
    }
}

fn literal(c: Cursor<'_>) -> bool {
    matches!(c.peek(), "|" | "||" | "move")
}

// Forwarding an expr fragment through another macro can add several
// pairs of parentheses. Strip only ones around the whole operand.
fn ungroup(mut c: Cursor<'_>) -> Result<Cursor<'_>> {
    for _ in 0..64 {
        if c.peek() != "(" {
            return Ok(c);
        }
        let mut rest = c;
        let inner = rest.group("(")?;
        if !rest.t.is_empty() {
            return Ok(c);
        }
        c = inner;
    }
    Err("Rust closure nesting limit".into())
}

pub(super) fn starts(mut c: Cursor<'_>) -> bool {
    // In `let value = (|x| x)(arg);` the initializer is a call.
    if c.peek() == "("
        && let Ok(inner) = c.group("(")
    {
        return c.peek() == ";" && ungroup(inner).is_ok_and(literal);
    }
    literal(c)
}

pub(super) struct Exit {
    expected: Option<TypeId>,
    target: loops::Target,
    label: Arc<str>,
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn return_type(&self) -> Option<TypeId> {
        match &self.control.closure {
            Some(exit) => exit.expected,
            None => Some(self.ret),
        }
    }

    pub(super) fn return_to_caller(&mut self, loc: Loc, value: Option<Expr>) -> Result<SK> {
        let Some(mut exit) = self.control.closure.take() else {
            if self.control.nonreturning {
                return Err("explicit return from a Rust function with an uninhabited result".into());
            }
            return Ok(match value {
                Some(effect) if effect.ty == VOID => SK::Block(vec![
                    Stmt {
                        loc,
                        kind: SK::Expr(effect),
                    },
                    Stmt {
                        loc,
                        kind: SK::Return(None),
                    },
                ]),
                other => SK::Return(other),
            });
        };
        let value = value.unwrap_or_else(|| expr(loc, VOID, EK::Const(0)));
        let store = exit.target.write(self, value)?;
        let jump = SK::Goto(exit.label.clone());
        self.control.closure = Some(exit);
        Ok(SK::Block(vec![Stmt { loc, kind: store }, Stmt { loc, kind: jump }]))
    }

    pub(super) fn closure(&mut self, mut c: Cursor<'a>) -> Result<Closure<'a>> {
        let mut params = vec![];
        if !c.eat("||") {
            c.expect("|")?;
            while !c.eat("|") {
                let refs = references(&mut c);
                let pattern = pattern(&mut c, 0)?;
                let ty = if c.eat(":") {
                    Some(self.local_type(&mut c)?)
                } else {
                    None
                };
                params.push(Param { pattern, ty, refs });
                if !c.eat(",") {
                    c.expect("|")?;
                    break;
                }
            }
        }
        let ret = if c.eat("->") {
            Some(self.local_type(&mut c)?)
        } else {
            None
        };
        if c.t.is_empty() {
            return Err("missing Rust closure body".into());
        }
        Ok(Closure {
            scope: self.scope.clone(),
            items: self.names.block.clone(),
            moved: false,
            block: false,
            params,
            ret,
            body: c,
        })
    }

    // Async blocks and functions have the same local return scope as
    // closures. Their arguments have already been bound at construction.
    pub(super) fn async_block(
        &mut self,
        scope: Vec<u32>,
        ret: Option<TypeId>,
        body: Cursor<'a>,
        moved: bool,
        setup: &mut Vec<Stmt>,
        depth: usize,
    ) -> Result<Expr> {
        let mut call = Closure {
            scope,
            items: self.names.block.clone(),
            moved: false,
            block: true,
            params: vec![],
            ret,
            body,
        };
        setup.extend(self.capture(&mut call, moved, body.loc())?);
        self.invoke(Callback::Local(call), vec![], depth)
    }

    pub(super) fn bind_closure(&mut self, name: &str, c: &mut Cursor<'a>) -> Result<SK> {
        let loc = c.loc();
        let mut source = *c;
        while c.peek() != ";" {
            if matches!(c.peek(), "(" | "[" | "{") {
                c.group(c.peek())?;
            } else {
                c.next()?;
            }
        }
        source.t = &source.t[..source.t.len() - c.t.len()];
        c.expect(";")?;
        let grouped = source.peek() == "(";
        let mut source = ungroup(source)?;
        let moved = source.eat("move");
        let mut closure = self.closure(source)?;
        if grouped {
            // A tuple such as (|| x, effect()) must execute its other
            // fields even when the binding is never used.
            let mut body = closure.body;
            while !body.t.is_empty() {
                match body.peek() {
                    "," => return Err("tuple containing a Rust closure".into()),
                    "(" | "[" | "{" => {
                        body.group(body.peek())?;
                    }
                    _ => {
                        body.next()?;
                    }
                }
            }
        }
        let captures = self.capture(&mut closure, moved, loc)?;
        // The scope entry identifies code only. It is never read as a value.
        let id = self.locals.len() as u32;
        self.locals.push(Local {
            name: name.into(),
            ty: UCHAR,
        });
        self.scope.push(id);
        self.closures.insert(id, closure);
        Ok(SK::Block(captures))
    }

    pub(super) fn capture(&mut self, closure: &mut Closure<'a>, moved: bool, loc: Loc) -> Result<Vec<Stmt>> {
        let mut captures = vec![];
        closure.moved = moved;
        if moved || !self.names.destructors.is_empty() || !self.owned_lengths.is_empty() {
            // Move closures snapshot captured scalar values at definition,
            // even if a Copy variable is assigned again before the call.
            // A move closure can own a guard even if it is never called.
            // Formatting macros can capture names from literal text alone,
            // including escaped braces and names. An opaque invocation can
            // hide the entire argument list, even without `move`.
            let tokens = closure.body.t;
            // A nested move closure or async move block can force this
            // closure to own a capture even without an outer `move`. The
            // body of an unused closure is not parsed, so conservatively
            // include nested moves when checking owners. A Copy local
            // still follows the capture mode of this closure.
            let may_move = moved || tokens.iter().any(|t| t.text == "move");
            let hidden = tokens.iter().any(|t| macros::opaque_invocation(t.text))
                || may_move
                    && tokens.iter().any(|t| t.text == "!")
                    && tokens
                        .iter()
                        .any(|t| string::is_literal(t.text) && t.text.contains(['{', '\\']));
            let mut seen = std::collections::HashSet::new();
            for slot in closure.scope.iter_mut().rev() {
                let local = self.locals[*slot as usize].clone();
                let captured = &*local.name;
                let owner = drops::needs_drop(self.prog, &self.names, local.ty);
                // A length-only Vec or String occupies a scope slot with type VOID.
                // It still transfers ownership when captured by value.
                let length_only = self.owned_lengths.contains_key(slot);
                if !seen.insert(local.name.clone())
                    || !moved && !owner && !length_only
                    || !length_only && tagged::unit(self.prog, local.ty)
                    || closure.params.iter().any(|p| p.pattern.binds(captured))
                {
                    continue;
                }
                if hidden && (owner || length_only) {
                    return Err("Rust macro may capture a value with a destructor".into());
                }
                let refers = |t: &Token<'_>| {
                    let name = t.local_name();
                    name.strip_prefix("r#").unwrap_or(name) == captured
                };
                if !tokens.iter().any(refers) {
                    continue;
                }
                // Even a closure without `move` can take ownership,
                // for example || drop(g). Cleanup then depends on the
                // lifetime of the closure, even if it is never called.
                if owner {
                    return Err("unsupported Rust guard capture".into());
                }
                if length_only {
                    // An uncalled closure is not otherwise parsed. Only a
                    // direct length query guarantees a shared borrow here.
                    if may_move {
                        return Err("unsupported Rust Vec or String move capture".into());
                    }
                    let mut body = closure.body;
                    while !body.t.is_empty() {
                        let used = refers(&body.t[0]);
                        body.next()?;
                        if used {
                            self.owned_length_method(loc, self.owned_lengths[slot], &mut body)?;
                        }
                    }
                    continue;
                }
                if self.closures.contains_key(slot)
                    || self.futures.marker(*slot)
                    || self.prog.types.get(local.ty as usize).is_none()
                {
                    return Err("unsupported Rust move capture".into());
                }
                let place = expr(loc, local.ty, EK::Local(*slot));
                let value = expr(loc, local.ty, EK::Load(Box::new(place)));
                *slot = self.locals.len() as u32;
                self.locals.push(local);
                captures.push(Stmt {
                    loc,
                    kind: SK::Init {
                        var: *slot,
                        zero: false,
                        items: vec![(0, value)],
                    },
                });
            }
        }
        Ok(captures)
    }

    fn pattern_value(&mut self, mut value: Expr, refs: usize, tuple: bool) -> Result<Expr> {
        for _ in 0..refs {
            if let Some(ty) = cstr::borrowed_view(self.prog, value.ty) {
                value = self.deref_cstr(value, ty);
                continue;
            }
            if !memory::is_ref(self.prog, value.ty) {
                return Err("expected a reference for a Rust closure pattern".into());
            }
            let elem = self.prog.pointee(value.ty).unwrap();
            if self.prog.is_atomic(elem)
                || !(self.prog.is_arith(elem)
                    || memory::is_ref(self.prog, elem)
                    || tuple && types::is_tuple(self.prog, elem))
            {
                return Err("unsupported Rust reference pattern in closure".into());
            }
            self.prog.strict_aliasing_off = true;
            let place = expr(value.loc, elem, EK::Deref(Box::new(value)));
            value = expr(place.loc, elem, EK::Load(Box::new(place)));
        }
        Ok(value)
    }

    // Project every field from the same saved argument. A nested pair
    // has a private logical layout and must itself be destructured.
    fn bind_closure_pattern(
        &mut self,
        pattern: Pattern<'a>,
        value: Expr,
        refs: usize,
        nested: &mut Vec<u32>,
        patterns: &mut Vec<Expr>,
    ) -> Result<()> {
        let value = self.pattern_value(value, refs, matches!(pattern, Pattern::Tuple(_)))?;
        match pattern {
            Pattern::Name(name) => {
                nested.push(self.locals.len() as u32);
                patterns.push(self.save(name, value).0);
            }
            Pattern::Tuple(fields) => {
                if !types::is_tuple(self.prog, value.ty) {
                    return Err("expected a tuple for a Rust closure pattern".into());
                }
                let Type::Record(id) = *self.prog.ty(value.ty) else {
                    unreachable!()
                };
                if self.prog.records[id as usize].fields.len() != fields.len() {
                    return Err("Rust closure tuple pattern has different arity".into());
                }
                for (i, (part, refs)) in fields.into_iter().enumerate() {
                    let field = self.field(value.clone(), &i.to_string())?;
                    if matches!(part, Pattern::Name(_)) && !self.prog.is_scalar(field.ty) {
                        return Err("expected a scalar Rust closure pattern field".into());
                    }
                    self.bind_closure_pattern(part, field, refs, nested, patterns)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn invoke(&mut self, call: Callback<'a>, args: Vec<Expr>, depth: usize) -> Result<Expr> {
        let call = match call {
            Callback::Function(loc, id, ft) => {
                if !ft.params.iter().copied().eq(args.iter().map(|arg| arg.ty)) {
                    return Err("incompatible Rust callback signature".into());
                }
                return Ok(self.call(loc, id, ft, args));
            }
            Callback::CStrAsPtr => {
                let [arg] = args.try_into().map_err(|_| "expected one CStr callback argument")?;
                return self.cstr_as_ptr(arg);
            }
            Callback::NonZero(item) => {
                let [arg] = args.try_into().map_err(|_| "expected one NonZero callback argument")?;
                return self.convert_nonzero(item, arg);
            }
            Callback::From(target) => {
                let [value] = args.try_into().map_err(|_| "expected one Rust conversion argument")?;
                return self.convert_value(value, target);
            }
            Callback::Local(call) => call,
        };
        if args.len() != call.params.len() || self.locals.len() > 16384 {
            return Err("Rust closure arity or expansion limit".into());
        }
        let mut nested = call.scope;
        let mut before = vec![];
        let mut patterns = vec![];
        for (param, arg) in call.params.into_iter().zip(args) {
            let ty = param.ty.unwrap_or(arg.ty);
            if matches!(&param.pattern, Pattern::Tuple(fields) if fields.is_empty()) {
                if param.refs != 0 || param.ty.is_some_and(|ty| ty != VOID) {
                    return Err("expected unit for a Rust closure pattern".into());
                }
                before.push(self.resolve(arg, VOID)?);
                continue;
            }
            if let Pattern::Name(name) = param.pattern
                && param.refs == 0
            {
                if tagged::unit(self.prog, ty) && (ty == arg.ty || arg.ty == expr::NEVER) {
                    nested.push(self.locals.len() as u32);
                    self.locals.push(Local { name: name.into(), ty });
                    before.push(self.resolve(arg, ty)?);
                } else {
                    let arg = self.resolve(arg, ty)?;
                    nested.push(self.locals.len() as u32);
                    before.push(self.save(name, arg).0);
                }
                continue;
            }
            // Snapshot each argument once. Only bind pattern fields and
            // dereference arguments after every operand has been evaluated.
            let arg = self.resolve(arg, ty)?;
            let (save, value) = self.save("<closure argument>", arg);
            before.push(save);
            self.bind_closure_pattern(param.pattern, value, param.refs, &mut nested, &mut patterns)?;
        }
        before.extend(patterns);
        let previous = std::mem::replace(&mut self.scope, nested);
        let mut body = call.body;
        let outer = self.control.target.take();
        let outer_labels = std::mem::take(&mut self.control.named);
        self.control.labels += 1;
        let outer_exit = self.control.closure.replace(Exit {
            expected: call.ret,
            target: loops::Target::Pending,
            label: format!("<closure {}>", self.control.labels).into(),
        });
        let caller_items = self.names.block.clone();
        self.restore_block_items(call.items);
        let parsed = if call.block {
            self.value_block(body, depth + 1)
        } else {
            self.tail_value(&mut body, depth + 1)
        };
        self.restore_block_items(caller_items);
        let mut exit = std::mem::replace(&mut self.control.closure, outer_exit).unwrap();
        self.control.target = outer;
        self.control.named = outer_labels;
        self.scope = previous;
        let mut result = parsed?;
        if !call.block {
            body.done()?;
        }
        let loc = result.loc;
        let diverges = result.ty == expr::NEVER;
        if diverges {
            result = self.resolve(result, VOID)?;
        } else if result.ty != VOID
            && let Some(ty) = call.ret
        {
            result = self.resolve(result, ty)?;
        }
        if !matches!(exit.target, loops::Target::Pending) {
            // An unconditional transfer has no tail value to store.
            let store = if diverges {
                SK::Expr(result)
            } else {
                exit.target.write(self, result)?
            };
            let label = SK::Label(exit.label);
            let read = exit
                .target
                .read(self, loc)
                .unwrap_or_else(|| expr(loc, VOID, EK::Const(0)));
            result = self.control_value(vec![Stmt { loc, kind: store }, Stmt { loc, kind: label }], read);
        }
        if let Some(ty) = call.ret
            && ty != result.ty
        {
            return Err("incompatible Rust closure result".into());
        }
        for save in before.into_iter().rev() {
            result = sequence(save, result);
        }
        Ok(result)
    }

    pub(super) fn grouped_closure_call(
        &mut self,
        inner: Cursor<'a>,
        c: &mut Cursor<'a>,
        depth: usize,
    ) -> Result<Option<Expr>> {
        let mut inner = ungroup(inner)?;
        if literal(inner) {
            let loc = inner.loc();
            let moved = inner.eat("move");
            let mut call = self.closure(inner)?;
            // Evaluate the callee, including move captures, before any
            // argument can change the caller's locals.
            let setup = self.capture(&mut call, moved, loc)?;
            let value = self.call_closure(call, c.group("(")?, depth)?;
            return Self::capture_prefix(setup, value).map(Some);
        }
        // Calling a named closure in place preserves its mutable state.
        // Passing it to a combinator by value can copy it instead.
        if let Some(call) = self.named_closure(inner) {
            return self.call_closure(call, c.group("(")?, depth).map(Some);
        }
        Ok(None)
    }

    fn named_closure(&self, mut c: Cursor<'a>) -> Option<Closure<'a>> {
        if c.t.len() != 1 || self.names.block.constants.contains_key(c.peek()) {
            return None;
        }
        let name = c.binding_name().ok()?;
        let id = self
            .scope
            .iter()
            .rev()
            .find(|&&id| &*self.locals[id as usize].name == name)?;
        self.closures.get(id).cloned()
    }

    pub(super) fn call_closure(&mut self, call: Closure<'a>, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let mut values = Vec::new();
        while !args.t.is_empty() {
            values.push(self.parse_expr(&mut args, 1, depth + 1)?);
            if !args.eat(",") {
                args.done()?;
            }
        }
        let value = self.invoke(Callback::Local(call), values, depth)?;
        Ok(self.by_value_result(value))
    }

    /// Evaluate a callback argument at the call site, before deciding
    /// whether to run its body. A move closure passed by value receives
    /// its own copy of captured scalar state. Ordinary captures still
    /// refer to the original locals.
    pub(super) fn callback(&mut self, args: Cursor<'a>, setup: &mut Vec<Stmt>) -> Result<Callback<'a>> {
        self.callback_arg(args, setup, false)
    }

    fn callback_arg(&mut self, mut args: Cursor<'a>, setup: &mut Vec<Stmt>, allow_item: bool) -> Result<Callback<'a>> {
        let loc = args.loc();
        if args.t.last().is_some_and(|t| t.text == ",") {
            args.t = &args.t[..args.t.len() - 1];
        }
        let mut args = ungroup(args)?;
        let mut item = args;
        let (mut call, moved) = if literal(args) {
            let moved = args.eat("move");
            (self.closure(args)?, moved)
        } else if let Some(item) = self.nonzero_member(&mut args) {
            args.done()?;
            return Ok(Callback::NonZero(item));
        } else if args.t.last().is_some_and(|t| t.text == "as_ptr")
            && let Ok(path) = methods::qualified(&mut item, &self.names, self.module)
            && item.t.is_empty()
            && !self.functions.contains_key(&path)
            && self.names.standard_item(&path) == Some("ffi::CStr::as_ptr")
        {
            return Ok(Callback::CStrAsPtr);
        } else if let [ty, separator, method] = args.t
            && separator.text == "::"
            && method.text == "from"
            && let Some(target) = self.conversion_owner(ty.text)
        {
            self.check_memory_method("from")?;
            return Ok(Callback::From(target));
        } else if let Some(call) = self.named_closure(args) {
            let moved = call.moved;
            (call, moved)
        } else if allow_item {
            return self.and_then_item(args);
        } else {
            return Err("expected a local Rust closure".into());
        };
        setup.extend(self.capture(&mut call, moved, loc)?);
        Ok(Callback::Local(call))
    }

    pub(super) fn option_closure(&mut self, x: Expr, name: &str, args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let ty = x.ty;
        let (save, value, flag) = self.unpack(x)?;
        let loc = value.loc;
        let mut captures = vec![];
        let call = self.callback_arg(args, &mut captures, name == "and_then")?;
        let condition = |a: Expr, b: Expr| expr(loc, a.ty, EK::Cond(Box::new(flag.clone()), Box::new(a), Box::new(b)));
        let result = match name {
            "or_else" => {
                let fallback = self.invoke(call, vec![], depth)?;
                let fallback = self.resolve(fallback, ty)?;
                condition(self.make_option(loc, value.ty, Some(value))?, fallback)
            }
            "unwrap_or_else" => {
                let default = self.invoke(call, vec![], depth)?;
                let default = self.resolve(default, value.ty)?;
                condition(value, default)
            }
            "is_some_and" | "is_none_or" => {
                let test = self.invoke(call, vec![value], depth)?;
                condition(
                    self.resolve(test, BOOL)?,
                    expr(loc, BOOL, EK::Const(u64::from(name == "is_none_or"))),
                )
            }
            "map" => {
                let out = self.invoke(call, vec![value], depth)?;
                let some = self.make_option(loc, out.ty, Some(out))?;
                let inner = option::payload(self.prog, some.ty).ok_or("unsupported Option mapping")?;
                condition(some, self.make_option(loc, inner, None)?)
            }
            "and_then" => {
                let some = self.invoke(call, vec![value], depth)?;
                let inner = option::payload(self.prog, some.ty).ok_or("expected an Option result")?;
                condition(some, self.make_option(loc, inner, None)?)
            }
            _ => return Err(format!("unsupported Rust closure method '{name}'")),
        };
        Ok(sequence(save, Self::capture_prefix(captures, result)?))
    }
}
