//! Local futures and the logical value returned from polling. A native
//! Poll signature additionally needs a supported tag and payload ABI.

use super::block_expr::sequence;
use super::expr::{INFER_POLL, expr};
use super::*;

pub(super) mod custom;

#[derive(Default)]
pub(super) struct State {
    contexts: std::collections::HashSet<u32>,
    pub receivers: std::collections::HashSet<u32>,
    wakers: std::collections::HashSet<u32>,
    pinned: HashMap<u32, u32>,
    // A future owned by an async frame can be consumed by a later
    // await. Keep its expression until that use, preserving its locals.
    deferred: HashMap<u32, Option<Expr>>,
    machines: std::collections::BTreeMap<u32, Machine>,
    active: Option<Resume>,
}

pub(super) fn poll_type(prog: &mut Program, inner: TypeId) -> Result<TypeId> {
    if let Some((&ty, _)) = prog.rust_polls.iter().find(|(_, v)| **v == inner) {
        return Ok(ty);
    }
    if prog.types.get(inner as usize).is_none()
        || !(tagged::unit(prog, inner)
            || prog.is_scalar(inner)
            || option::payload(prog, inner).is_some()
            || prog.rust_results.contains_key(&inner)
            || memory::slice_elem(prog, inner).is_some()
            || types::is_tuple(prog, inner)
            || wide::is_wide(prog, inner))
    {
        return Err("unsupported Rust Poll payload".into());
    }
    let ty = tagged::layout(prog, "<Rust Poll>", [inner, VOID], "pending")?;
    prog.rust_polls.insert(ty, inner);
    Ok(ty)
}

// Separate the outer bracket from a nested result, including the
// joint closing token in Poll<Result<T, E>>.
pub(super) fn parse_type_argument<T>(
    c: &mut Cursor<'_>,
    parse: impl FnOnce(&mut Cursor<'_>) -> Result<T>,
) -> Result<T> {
    c.expect("<")?;
    let (tokens, joint) = bounds::type_tokens(c, true)?;
    let mut split;
    let mut inner = if joint {
        split = tokens.t.to_vec();
        split.last_mut().unwrap().text = ">";
        Cursor::new(&split, tokens.file)
    } else {
        c.eat(",");
        c.expect(">")?;
        tokens
    };
    let result = parse(&mut inner)?;
    inner.done()?;
    Ok(result)
}

fn output_type(c: &mut Cursor<'_>, prog: &mut Program, names: &Names, module: &str) -> Result<TypeId> {
    if c.peek() == "(" && c.t.get(1).is_some_and(|t| t.text == ")") {
        c.group("(")?.done()?;
        Ok(VOID)
    } else {
        tagged::signature_type(c, prog, names, module, false)
    }
}

impl<'a> Parser<'_, 'a> {
    fn poll_type(&mut self, inner: TypeId) -> Result<TypeId> {
        self.core_paths = true;
        poll_type(self.prog, inner)
    }

    pub(super) fn output_argument(&mut self, c: &mut Cursor<'_>) -> Result<TypeId> {
        parse_type_argument(c, |inner| {
            if inner.peek() == "Option" {
                self.option_annotation(inner)
            } else {
                output_type(inner, self.prog, &self.names, self.module)
            }
        })
    }

    pub(super) fn poll_annotation(&mut self, c: &mut Cursor<'_>) -> Result<TypeId> {
        let inner = self.output_argument(c)?;
        self.poll_type(inner)
    }

    // Keep the inactive bytes initialized for copies of a logical
    // Poll. No Pending arm can inspect them as a value of the inner type.
    fn poll_placeholder(&mut self, loc: Loc, inner: TypeId) -> Expr {
        if matches!(self.prog.ty(inner), Type::Record(_)) {
            return self.inactive_record(loc, inner);
        }
        self.absent_payload(loc, inner)
    }

    pub(super) fn inactive_record(&mut self, loc: Loc, ty: TypeId) -> Expr {
        let var = self.slot("<inactive payload>", ty);
        let place = expr(
            loc,
            ty,
            EK::Compound {
                var,
                zero: true,
                items: vec![],
            },
        );
        expr(loc, ty, EK::Load(Box::new(place)))
    }

    // ready! returns from the current callback on Pending. In contrast,
    // Poll<Result<T,E>>? continues with Poll::Pending and exits only on Err.
    pub(super) fn ready_macro(&mut self, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let value = self.parse_expr(&mut args, 1, depth + 1)?;
        args.done()?;
        if !self.prog.rust_polls.contains_key(&value.ty) {
            return Err("expected a Rust Poll inside ready!".into());
        }
        self.core_paths = true;
        let loc = value.loc;
        let pending = match self.return_type() {
            Some(ret) => {
                let inner = *self
                    .prog
                    .rust_polls
                    .get(&ret)
                    .ok_or("ready! requires a Poll return type")?;
                self.poll_value(loc, inner, None)?
            }
            None => expr(loc, INFER_POLL, EK::Const(0)),
        };
        let (save, payload, ready) = self.unpack(value)?;
        let wait = Self::boolean(loc, EK::LogNot(Box::new(ready)));
        self.exit_if(save, wait, pending, payload)
    }

    pub(super) fn poll_try(&mut self, x: Expr) -> Result<Expr> {
        let (save, value, ready) = self.unpack(x)?;
        let success = self.poll_result(value, Self::propagate)?;
        Ok(sequence(save, self.when_ready(ready, success)?))
    }

    // A stream's Ready(None) is distinct from both Pending and a
    // Ready(Some(Err(e))). Only a present result can run the operation.
    fn poll_result(&mut self, value: Expr, apply: impl FnOnce(&mut Self, Expr) -> Result<Expr>) -> Result<Expr> {
        let loc = value.loc;
        let option = option::payload(self.prog, value.ty);
        if !self.prog.rust_results.contains_key(&option.unwrap_or(value.ty)) {
            return Err("expected a Rust Poll of Result or Option<Result>".into());
        }
        if option.is_none() {
            return apply(self, value);
        }
        let (save, item, present) = self.unpack(value)?;
        let out = apply(self, item)?;
        let empty = self.make_option(loc, out.ty, None)?;
        let some = self.make_option(loc, out.ty, Some(out))?;
        Ok(sequence(save, self.branch(loc, present, some, empty)?))
    }

    fn when_ready(&mut self, flag: Expr, mapped: Expr) -> Result<Expr> {
        let loc = flag.loc;
        let ty = mapped.ty;
        let some = self.poll_value(loc, ty, Some(mapped))?;
        let none = self.poll_value(loc, ty, None)?;
        self.branch(loc, flag, some, none)
    }

    pub(super) fn poll_map(&mut self, x: Expr, name: &str, args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let (save, value, flag) = self.unpack(x)?;
        let mut setup = vec![];
        let call = self.callback(args, &mut setup)?;
        let mapped = if name == "map" {
            self.invoke(call, vec![value], depth + 1)?
        } else {
            let method = if name == "map_ok" { "map" } else { "map_err" };
            self.poll_result(value, |p, x| p.result_callback(x, method, call, vec![], depth + 1))?
        };
        let result = self.when_ready(flag, mapped)?;
        Ok(sequence(save, Self::capture_prefix(setup, result)?))
    }

    pub(super) fn poll_value(&mut self, loc: Loc, inner: TypeId, value: Option<Expr>) -> Result<Expr> {
        let ty = self.poll_type(inner)?;
        if let Some((_, empty)) = tagged::niche(self.prog, ty) {
            return Ok(match value {
                Some(v) => expr::cast(v, ty),
                None => expr(loc, ty, EK::Const(empty)),
            });
        }
        let flag = expr(loc, BOOL, EK::Const(u64::from(value.is_none())));
        let value = value.unwrap_or_else(|| self.poll_placeholder(loc, inner));
        if tagged::unit(self.prog, inner) {
            return Ok(self.aggregate(loc, ty, vec![(0, sequence(value, flag))]));
        }
        self.tagged_value(ty, value, flag)
    }

    pub(super) fn poll_constructor(&mut self, loc: Loc, ready: bool, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        if !ready {
            return Ok(expr(loc, INFER_POLL, EK::Const(0)));
        }
        let mut args = c.group("(")?;
        let x = self.parse_expr(&mut args, 1, depth + 1)?;
        args.eat(",");
        args.done()?;
        if infer::untyped(x.ty) || infer::tagged(x.ty) {
            return Ok(expr(loc, INFER_POLL, EK::Cast(Box::new(x))));
        }
        self.poll_value(loc, x.ty, Some(x))
    }

    pub(super) fn poll_pattern(&self, tokens: &mut Cursor<'a>) -> Option<bool> {
        let mut scan = *tokens;
        let path = methods::qualified(&mut scan, &self.names, self.module).ok()?;
        let ready = match self.names.standard_item(&path)? {
            "task::Poll::Ready" => true,
            "task::Poll::Pending" => false,
            _ => return None,
        };
        *tokens = scan;
        Some(ready)
    }
}

pub(super) const SUFFIX: &str = "::<future>";
pub(super) const STATE: &str = "<state>";
const FRAME: &str = "<Rust unresumed future>";

// The declared result belongs only to the poll body. Even when the
// constructor is retained it has a separate, opaque return type.
pub(super) enum Definition<'a> {
    Plain(Function<'a>),
    Generic(generic::Template<'a>),
}

pub(super) struct Function<'a> {
    module: String,
    pub params: Vec<Local>,
    output: TypeId,
    body: Cursor<'a>,
}

pub(super) fn function<'a>(
    prog: &mut Program,
    names: &Names,
    module: &str,
    mut head: Cursor<'a>,
    body: Cursor<'a>,
    loc: Loc,
) -> Result<Function<'a>> {
    let mut f = declaration("<async>".into(), loc);
    signature(prog, &mut f, &mut head, false, names, module)?.returning()?;
    head.done()?;
    Ok(Function {
        module: module.into(),
        params: f.locals,
        output: f.ty.ret,
        body,
    })
}

pub(super) fn constructor_result(prog: &Program, ty: TypeId) -> bool {
    matches!(prog.types.get(ty as usize), Some(Type::Record(id))
        if prog.records[*id as usize].name.as_deref()==Some(FRAME))
}

/// Check only creation of the Unresumed variant. Require an independent
/// layout for every argument and the state byte. Other variants can
/// occupy the remaining bytes, which hold no live value at construction.
pub(super) fn constructor(
    params: &[Local],
    prog: &mut Program,
    f: &mut Func,
    layout: &layout::Layout,
    path: &str,
) -> Result<Stmt> {
    let loc = f.loc;
    if layout.size > memory::MAX_ELEMENTS
        || params
            .iter()
            .any(|p| !prog.is_scalar(p.ty) || p.name.as_ref() == "_" || p.name.contains('$'))
    {
        return Err(format!(
            "Rust layout '{path}' requires a small frame with named scalar arguments"
        ));
    }
    let mut fields: Vec<_> = params.iter().map(|p| (p.name.to_string(), p.ty)).collect();
    fields.push((STATE.into(), UCHAR));
    let ty = types::layout(prog, FRAME.into(), fields)?;
    layout
        .install(prog, ty, path)
        .map_err(|why| format!("Rust layout '{path}': {why}"))?;
    let abi = if layout.size <= 4 {
        "the low bytes of r0"
    } else {
        "a private result buffer passed in r0"
    };
    prog.rust_layouts
        .get_mut(&ty)
        .unwrap()
        .push_str(&format!(", unresumed state byte 0, returned in {abi}"));
    f.locals = params.to_owned();
    f.nparams = f.locals.len();
    let signature = Arc::make_mut(&mut f.ty);
    signature.params = params.iter().map(|p| p.ty).collect();
    signature.ret = ty;
    let Type::Record(id) = *prog.ty(ty) else { unreachable!() };
    let record = &prog.records[id as usize];
    let items = record
        .fields
        .iter()
        .enumerate()
        .map(|(i, field)| {
            let value = if i == f.nparams {
                expr(loc, UCHAR, EK::Const(0))
            } else {
                read(loc, i as u32, field.ty)
            };
            (field.offset, value)
        })
        .collect();
    let var = f.nparams as u32;
    f.locals.push(Local { name: FRAME.into(), ty });
    let place = expr(
        loc,
        ty,
        EK::Compound {
            var,
            zero: false,
            items,
        },
    );
    let output = expr(loc, ty, EK::Load(Box::new(place)));
    Ok(Stmt {
        loc,
        kind: SK::Return(Some(output)),
    })
}

// An await point returns Pending to the *current* caller. A later poll
// enters the same code after construction of the awaited value, keeping
// both its captures and the enclosing async function's frame alive.
struct Resume {
    state: u32,
    labels: Vec<Arc<str>>,
    pending: Arc<str>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Async,
    Ready,
    Reusable,
}

struct Machine {
    kind: Kind,
    entry: Arc<str>,
    site: u32,
    returns: Vec<Arc<str>>,
    output: u32,
    code: Vec<Stmt>,
}

/// Recognize only a thin, mutable reference to the standard context.
/// Neither its contents nor the waker it carries are read by these futures.
pub(super) fn context_ref(c: &mut Cursor<'_>, names: &Names, module: &str) -> bool {
    let mut scan = *c;
    if !scan.eat("&") {
        return false;
    }
    if scan.peek().starts_with('\'') {
        let _ = scan.next();
    }
    if !scan.eat("mut") {
        return false;
    }
    let Ok(path) = methods::qualified(&mut scan, names, module) else {
        return false;
    };
    if names.standard_item(&path) != Some("task::Context") {
        return false;
    }
    if scan.eat("<") && !(scan.peek().starts_with('\'') && scan.next().is_ok() && scan.eat(">")) {
        return false;
    }
    *c = scan;
    true
}

impl State {
    pub(super) fn new(params: &[Local], names: &Names) -> Self {
        let contexts = params
            .iter()
            .enumerate()
            .filter(|(_, p)| p.ty == names.types.context_ref)
            .map(|(i, _)| i as u32)
            .collect();
        Self {
            contexts,
            ..Self::default()
        }
    }

    pub(super) fn marker(&self, id: u32) -> bool {
        self.contexts.contains(&id)
            || self.receivers.contains(&id)
            || self.wakers.contains(&id)
            || self.machines.contains_key(&id)
            || self.pinned.contains_key(&id)
            || self.deferred.contains_key(&id)
    }

    pub(super) fn active(&self) -> bool {
        self.active.is_some()
    }
}

fn init(var: u32, value: Expr) -> Stmt {
    Stmt {
        loc: value.loc,
        kind: SK::Init {
            var,
            zero: false,
            items: vec![(0, value)],
        },
    }
}

fn word(loc: Loc, n: usize) -> Expr {
    expr(loc, UINT, EK::Const(n as u64))
}

fn read(loc: Loc, id: u32, ty: TypeId) -> Expr {
    expr(loc, ty, EK::Load(Box::new(expr(loc, ty, EK::Local(id)))))
}

fn dispatch(loc: Loc, slot: u32, index: usize, target: Arc<str>) -> Stmt {
    let test = Parser::boolean(
        loc,
        EK::Bin(BinOp::Eq, Box::new(read(loc, slot, UINT)), Box::new(word(loc, index))),
    );
    Stmt {
        loc,
        kind: SK::If(
            test,
            Box::new(Stmt {
                loc,
                kind: SK::Goto(target),
            }),
            None,
        ),
    }
}

impl<'a> Parser<'_, 'a> {
    fn slot(&mut self, name: &str, ty: TypeId) -> u32 {
        let id = self.locals.len() as u32;
        self.locals.push(Local { name: name.into(), ty });
        id
    }

    fn fresh_label(&mut self) -> Arc<str> {
        self.control.labels += 1;
        format!("<future {}>", self.control.labels).into()
    }

    fn future_path(&self, c: &mut Cursor<'a>) -> Option<String> {
        let local = c.local_name();
        let mut path = c.ident().ok()?.to_owned();
        if (c.peek() != "!" && (c.peek() != "::" || c.t.get(1)?.text == "<"))
            && (self.names.block.constants.contains_key(&path)
                || self.scope.iter().any(|&id| &*self.locals[id as usize].name == local))
        {
            return None;
        }
        while c.peek() == "::" && c.t.get(1)?.text != "<" {
            c.next().ok()?;
            path = modules::join(&path, c.ident().ok()?);
        }
        self.names.resolve(self.module, &path).ok()
    }

    pub(super) fn scoped_id(&self, name: &str) -> Option<u32> {
        self.scope
            .iter()
            .rev()
            .copied()
            .find(|&id| &*self.locals[id as usize].name == name)
    }

    fn context_waker(&self, mut args: Cursor<'a>) -> Result<()> {
        if self
            .scoped_id(args.local_name())
            .is_some_and(|id| self.futures.wakers.contains(&id))
        {
            args.next()?;
        } else {
            let waker = self.future_path(&mut args).ok_or("unknown Rust waker")?;
            if self.names.standard_item(&waker) != Some("task::Waker::noop") {
                return Err("unsupported Rust waker".into());
            }
            args.group("(")?.done()?;
        }
        args.eat(",");
        args.done()
    }

    pub(super) fn bind_future(&mut self, name: &str, c: &mut Cursor<'a>, depth: usize) -> Result<Option<SK>> {
        let mut scan = *c;
        let Some(path) = self.future_path(&mut scan) else {
            return Ok(None);
        };
        match self.names.standard_item(&path) {
            Some(item @ ("task::Context::from_waker" | "task::Waker::noop")) if scan.peek() == "(" => {
                let context = item == "task::Context::from_waker";
                let args = scan.group("(")?;
                if context {
                    self.context_waker(args)?;
                } else {
                    args.done()?;
                }
                scan.expect(";")?;
                *c = scan;
                // Neither the waker nor the context can escape into an
                // ordinary value expression.
                let id = self.slot(name, UCHAR);
                if context {
                    self.futures.contexts.insert(id);
                } else {
                    self.futures.wakers.insert(id);
                }
                self.scope.push(id);
                self.core_paths = true;
                Ok(Some(SK::Empty))
            }
            Some(item) if matches!((item, scan.peek()), ("pin::pin", "!") | ("pin::Pin::new", "(")) => {
                let owned = scan.eat("!");
                let operand = scan.group("(")?;
                if !scan.eat(";") {
                    return Ok(None);
                }
                *c = scan;
                let (id, setup) = if owned {
                    self.pin_operand(name, operand, depth)?
                } else {
                    self.pin_new(name, operand, depth)?
                };
                self.scope.push(id);
                Ok(Some(SK::Block(setup)))
            }
            item if c.peek() == "async"
                || matches!(item, Some("future::ready" | "future::pending" | "future::poll_fn"))
                || self.async_fns.is_some_and(|functions| functions.contains_key(&path)) =>
            {
                // An immediately awaited constructor belongs to the
                // expression parser. Only intercept a complete initializer.
                if c.peek() == "async" {
                    scan.eat("move");
                    scan.group("{")?;
                } else {
                    if scan.eat("::") {
                        scan.expect("<")?;
                        while !scan.eat(">") {
                            let (_, joint) = bounds::type_tokens(&mut scan, true)?;
                            if joint {
                                break;
                            }
                            if !scan.eat(",") {
                                scan.expect(">")?;
                                break;
                            }
                        }
                    }
                    if scan.peek() != "(" {
                        return Ok(None);
                    }
                    scan.group("(")?;
                }
                if scan.peek() != ";" {
                    return Ok(None);
                }
                let (id, setup) = if self.futures.active() {
                    let mut setup = vec![];
                    let value = self
                        .future_operand(c, &mut setup, depth + 1, true)?
                        .ok_or("unsupported Rust future initializer")?;
                    (self.deferred_future(name, value), setup)
                } else {
                    self.construct_future(name, c, depth)?
                };
                c.expect(";")?;
                self.scope.push(id);
                Ok(Some(SK::Block(setup)))
            }
            _ => Ok(None),
        }
    }

    fn deferred_future(&mut self, name: &str, value: Expr) -> u32 {
        let id = self.slot(name, UCHAR);
        self.futures.deferred.insert(id, Some(value));
        id
    }

    // Pinning a previously constructed local moves that future without
    // evaluating its arguments or move captures a second time.
    fn pin_operand(&mut self, name: &str, mut operand: Cursor<'a>, depth: usize) -> Result<(u32, Vec<Stmt>)> {
        self.core_paths = true;
        let result = if operand.t.get(1).is_none_or(|t| t.text == ",")
            && let Some(&source) = self
                .scope
                .iter()
                .rev()
                .find(|&&i| &*self.locals[i as usize].name == operand.local_name())
            && self.futures.machines.contains_key(&source)
            && !self.futures.pinned.values().any(|&machine| machine == source)
        {
            operand.next()?;
            let id = self.slot(name, UCHAR);
            self.futures.pinned.insert(id, source);
            (id, vec![])
        } else {
            let (id, setup) = self.construct_future(name, &mut operand, depth)?;
            self.futures.pinned.insert(id, id);
            (id, setup)
        };
        operand.eat(",");
        operand.done()?;
        Ok(result)
    }

    // Both &mut *reference and a reference passed directly to Pin::new
    // already contain the pointer. Only &mut local takes a new address.
    fn pin_source(&self, args: &mut Cursor<'a>) -> Result<(u32, bool)> {
        let borrow = args.eat("&");
        // The IR erases reference mutability. A Pin<&Step> can have
        // its own IntoFuture implementation, so require an explicit
        // mutable borrow before selecting Step::poll for an await.
        if !borrow && self.futures.active() {
            return Err("awaiting a Rust pin requires an explicit mutable borrow".into());
        }
        if borrow {
            args.expect("mut")?;
        }
        let deref = borrow && args.eat("*");
        let source = self.scoped_id(args.binding_name()?).ok_or("unknown Rust pin source")?;
        Ok((source, borrow && !deref))
    }

    fn pin_new(&mut self, name: &str, mut args: Cursor<'a>, depth: usize) -> Result<(u32, Vec<Stmt>)> {
        let loc = args.loc();
        let (source, take_address) = self.pin_source(&mut args)?;
        args.eat(",");
        args.done()?;
        self.core_paths = true;
        if take_address && let Some(machine) = self.futures.machines.get(&source) {
            if machine.kind == Kind::Async || self.futures.pinned.contains_key(&source) {
                return Err("Pin::new requires an unpinned Unpin future".into());
            }
            // Reborrowing a Ready, Pending or PollFn must resume its existing state.
            let id = self.slot(name, UCHAR);
            self.futures.pinned.insert(id, source);
            return Ok((id, vec![]));
        }
        let (owner, ptr) = self.borrowed_receiver(loc, source, take_address)?;
        if self.futures.active() {
            // Store the pointer at construction. Polling only starts
            // when the enclosing async body reaches this pin's await.
            let mut setup = vec![];
            let value = self.poll_receiver(owner, ptr, &mut setup, depth + 1)?;
            return Ok((self.deferred_future(name, value), setup));
        }
        let (id, setup) = self.machine(name, loc, Kind::Reusable, |p, setup| {
            p.poll_receiver(owner, ptr, setup, depth + 1)
        })?;
        self.futures.pinned.insert(id, id);
        Ok((id, setup))
    }

    fn borrowed_receiver(&mut self, loc: Loc, source: u32, take_address: bool) -> Result<(TypeId, Expr)> {
        if self.futures.marker(source) {
            return Err("unsupported Rust pin source".into());
        }
        let ty = self.locals[source as usize].ty;
        let value = read(loc, source, ty);
        let ptr = if take_address { self.borrow(value)? } else { value };
        if !memory::is_ref(self.prog, ptr.ty) {
            return Err("expected a mutable reference to a Rust future".into());
        }
        let owner = self.prog.pointee(ptr.ty).unwrap();
        if !self.poll_methods.is_some_and(|m| m.contains_key(&owner)) {
            return Err("unsupported borrowed Rust future".into());
        }
        Ok((owner, ptr))
    }

    // An await on a mutable borrow of a concrete Future polls the same
    // object across suspensions. A subsequent await can borrow it again.
    // The outer machine owns the resume point, including for Pin::new.
    fn borrowed_await(&mut self, c: &mut Cursor<'a>) -> Result<Option<(TypeId, Expr)>> {
        if self.poll_methods.is_none_or(HashMap::is_empty) {
            return Ok(None);
        }
        let mut scan = *c;
        let pinned = scan.peek() != "(";
        if pinned
            && !self
                .future_path(&mut scan)
                .is_some_and(|path| self.names.standard_item(&path) == Some("pin::Pin::new"))
        {
            return Ok(None);
        }
        let mut args = scan.group("(")?;
        if scan.peek() != "." || !scan.t.get(1).is_some_and(|t| t.text == "await") {
            return Ok(None);
        }
        let (source, take_address) = self.pin_source(&mut args)?;
        if pinned {
            args.eat(",");
        }
        args.done()?;
        let receiver = self.borrowed_receiver(c.loc(), source, take_address)?;
        *c = scan;
        Ok(Some(receiver))
    }

    pub(super) fn poll_temporary(&mut self, loc: Loc, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let name = "<pinned temporary>";
        let (id, setup) = if c.eat("!") {
            self.pin_operand(name, c.group("(")?, depth)?
        } else {
            self.pin_new(name, c.group("(")?, depth)?
        };
        let result = self.poll_local(id, loc, c)?;
        Self::capture_prefix(setup, result)
    }

    fn construct_future(&mut self, name: &str, operand: &mut Cursor<'a>, depth: usize) -> Result<(u32, Vec<Stmt>)> {
        let mut scan = *operand;
        let kind = if self.custom_source(*operand, true).is_some() {
            Kind::Reusable
        } else {
            match self
                .future_path(&mut scan)
                .as_deref()
                .and_then(|path| self.names.standard_item(path))
            {
                Some("future::ready") => Kind::Ready,
                Some("future::poll_fn" | "future::pending") => Kind::Reusable,
                _ => Kind::Async,
            }
        };
        self.machine(name, operand.loc(), kind, |p, setup| {
            p.future_operand(operand, setup, depth + 1, true)?
                .ok_or_else(|| "unsupported pinned Rust future".into())
        })
    }

    fn machine(
        &mut self,
        name: &str,
        loc: Loc,
        kind: Kind,
        build: impl FnOnce(&mut Self, &mut Vec<Stmt>) -> Result<Expr>,
    ) -> Result<(u32, Vec<Stmt>)> {
        if self.futures.active() || self.futures.machines.len() >= 64 {
            return Err("nested Rust executor or too many futures".into());
        }
        self.core_paths = true;
        let state = self.slot("<future state>", UINT);
        let pending = self.fresh_label();
        self.futures.active = Some(Resume {
            state,
            labels: vec![],
            pending: pending.clone(),
        });
        let mut setup = vec![init(state, word(loc, 0))];
        let value = build(self, &mut setup)?;
        let resume = self.futures.active.take().unwrap();
        let entry = self.fresh_label();
        let finish = self.fresh_label();
        let stmt = |kind| Stmt { loc, kind };
        let mut code = vec![stmt(SK::Label(entry.clone()))];
        for (n, label) in resume.labels.into_iter().enumerate() {
            code.push(dispatch(loc, state, n + 1, label));
        }
        // Repolling a completed async block or Ready future panics.
        let initial = self.binary("==", read(loc, state, UINT), word(loc, 0))?;
        let ready = self.poll_value(loc, value.ty, Some(value))?;
        let ty = ready.ty;
        let output = self.slot("<poll output>", ty);
        let ready = self.require_variant(ready, initial, None)?;
        code.push(init(output, ready));
        // PollFn delegates each new poll to its callback, even
        // after Ready. Async blocks and Ready are single-use.
        let next = if kind == Kind::Reusable { 0 } else { u32::MAX as usize };
        code.push(init(state, word(loc, next)));
        code.push(stmt(SK::Goto(finish.clone())));
        code.push(stmt(SK::Label(pending)));
        code.push(init(output, self.poll_value(loc, self.prog.rust_polls[&ty], None)?));
        code.push(stmt(SK::Label(finish)));
        let site = self.slot("<poll site>", UINT);
        let id = self.slot(name, UCHAR);

        self.futures.machines.insert(
            id,
            Machine {
                kind,
                entry,
                site,
                output,
                returns: vec![],
                code,
            },
        );

        Ok((id, setup))
    }

    pub(super) fn poll_local(&mut self, id: u32, loc: Loc, c: &mut Cursor<'a>) -> Result<Expr> {
        self.check_memory_method("poll")?;
        // `Future::poll` takes the pin as it is, and is the method called
        // where `Future` is in scope: by an import, or by the prelude from
        // Rust 2024 on. Where it is not, the call is a method `poll` of the
        // future's own type, which the pin derefs to (rustc 1.101 calls
        // that one in Rust 2021 and `Future::poll` in Rust 2024).
        match self.prelude_has(2024, "future::Future") {
            Ok(true) => {}
            Ok(false) => {
                return Err(
                    "`poll` on a pin is a method of the future's own type where `Future` is not in scope: \
                            no import names it here, and the prelude has it from Rust 2024 on"
                        .into(),
                );
            }
            Err(untold) => {
                return Err(format!(
                    "`poll` on a pin is `Future::poll` from Rust 2024 on, where `Future` is in the prelude, and a \
                     method of the future's own type before, {untold}"
                ));
            }
        }
        c.expect(".")?;
        if c.eat("as_mut") {
            self.check_builtin_method("as_mut")?;
            c.group("(")?.done()?;
            c.expect(".")?;
        }
        c.expect("poll")?;
        self.poll_call(id, loc, c.group("(")?)
    }

    pub(super) fn future_poll(&mut self, loc: Loc, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let mut scan = args;
        let path = self.future_path(&mut scan);
        let item = path.as_deref().and_then(|path| self.names.standard_item(path));
        let (id, setup) = if item == Some("pin::pin") && scan.eat("!") {
            let operand = scan.group("(")?;
            args = scan;
            self.pin_operand("<pinned temporary>", operand, depth)?
        } else if item == Some("pin::Pin::new") {
            let operand = scan.group("(")?;
            args = scan;
            self.pin_new("<pinned temporary>", operand, depth)?
        } else {
            let id = self.scoped_id(args.binding_name()?).ok_or("unknown Rust pin")?;
            if args.eat(".") {
                args.expect("as_mut")?;
                self.check_memory_method("as_mut")?;
                args.group("(")?.done()?;
            }
            (id, vec![])
        };
        args.expect(",")?;
        let result = self.poll_call(id, loc, args)?;
        Self::capture_prefix(setup, result)
    }

    fn poll_call(&mut self, id: u32, loc: Loc, mut args: Cursor<'a>) -> Result<Expr> {
        let borrowed = args.eat("&");
        if borrowed {
            args.expect("mut")?;
        }
        let mut scan = args;
        if borrowed
            && self
                .future_path(&mut scan)
                .is_some_and(|path| self.names.standard_item(&path) == Some("task::Context::from_waker"))
        {
            self.context_waker(scan.group("(")?)?;
            args = scan;
        } else {
            let name = args.binding_name()?;
            if !self.scoped_id(name).is_some_and(|i| {
                self.futures.contexts.contains(&i)
                    && (borrowed || self.locals[i as usize].ty == self.names.types.context_ref)
            }) {
                return Err("expected a Rust polling context".into());
            }
        }
        args.eat(",");
        args.done()?;
        let id = *self.futures.pinned.get(&id).ok_or("expected a pinned Rust future")?;
        let ret = self.fresh_label();
        let machine = self
            .futures
            .machines
            .get_mut(&id)
            .ok_or("expected a local pinned Rust future")?;
        let call = vec![
            init(machine.site, word(loc, machine.returns.len())),
            Stmt {
                loc,
                kind: SK::Goto(machine.entry.clone()),
            },
            Stmt {
                loc,
                kind: SK::Label(ret.clone()),
            },
        ];
        machine.returns.push(ret);
        let value = read(loc, machine.output, self.locals[machine.output as usize].ty);
        Ok(self.control_value(call, value))
    }

    // Emit a single copy of each poll body and dispatch back to the
    // calling expression. Unpolled bodies cannot have runtime effects.
    pub(super) fn finish_futures(&mut self, tree: &mut Stmt) -> Result<()> {
        if self.futures.machines.is_empty() {
            return Ok(());
        }
        if self
            .locals
            .iter()
            .any(|local| drops::needs_drop(self.prog, &self.names, local.ty))
        {
            return Err("Rust async destructor or cancellation".into());
        }
        let loc = tree.loc;
        let start = self.fresh_label();
        let mut stmts = vec![Stmt {
            loc,
            kind: SK::Goto(start.clone()),
        }];
        for (_, mut machine) in std::mem::take(&mut self.futures.machines) {
            let Some(last) = machine.returns.pop() else { continue };
            stmts.extend(machine.code);
            for (n, ret) in machine.returns.into_iter().enumerate() {
                stmts.push(dispatch(loc, machine.site, n, ret));
            }
            stmts.push(Stmt {
                loc,
                kind: SK::Goto(last),
            });
        }
        stmts.push(Stmt {
            loc,
            kind: SK::Label(start),
        });
        stmts.push(std::mem::replace(tree, Stmt { loc, kind: SK::Empty }));
        tree.kind = SK::Block(stmts);
        Ok(())
    }

    pub(super) fn await_operand(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Option<Expr>> {
        if c.t.get(1).is_some_and(|t| t.text == ".")
            && let Some(id) = self
                .scope
                .iter()
                .rev()
                .find(|&&id| &*self.locals[id as usize].name == c.local_name())
            && let Some(deferred) = self.futures.deferred.get_mut(id)
        {
            c.next()?;
            c.expect(".")?;
            c.expect("await")?;
            return deferred
                .take()
                .map(Some)
                .ok_or_else(|| "reused Rust future after await".into());
        }
        let mut setup = vec![];
        let Some(value) = self.future_operand(c, &mut setup, depth, false)? else {
            return Ok(None);
        };
        c.expect(".")?;
        c.expect("await")?;
        Ok(Some(Self::capture_prefix(setup, value)?))
    }

    fn future_operand(
        &mut self,
        c: &mut Cursor<'a>,
        setup: &mut Vec<Stmt>,
        depth: usize,
        stored: bool,
    ) -> Result<Option<Expr>> {
        let loc = c.loc();
        if !stored && let Some((owner, ptr)) = self.borrowed_await(c)? {
            return self.poll_receiver(owner, ptr, setup, depth).map(Some);
        }
        if let Some((owner, local)) = self.custom_source(*c, stored) {
            return self.custom_poll(c, setup, depth, owner, local).map(Some);
        }
        if c.eat("async") {
            let moved = c.eat("move");
            let body = c.group("{")?;
            return self
                .async_block(self.scope.clone(), None, body, moved, setup, depth)
                .map(Some);
        }
        let mut scan = *c;
        let Some(path) = self.future_path(&mut scan) else {
            return Ok(None);
        };
        if let Some(def) = self.async_fns.and_then(|functions| functions.get(&path)) {
            use std::borrow::Cow;
            let root = self.generics.as_ref().ok_or("async call in constant")?.names;
            let specialized;
            let (f, module, names, values) = match def {
                Definition::Plain(f) => {
                    let mut args = scan.group("(")?;
                    let mut values = Vec::with_capacity(f.params.len());
                    for (i, param) in f.params.iter().enumerate() {
                        if i != 0 {
                            args.expect(",")?;
                        }
                        values.push(self.value_at(&mut args, Some(param.ty), depth + 1)?);
                    }
                    args.eat(",");
                    args.done()?;
                    (f, &f.module, Cow::Borrowed(root), values)
                }
                Definition::Generic(template) => {
                    if scan.eat("::") && scan.peek() != "<" {
                        return Err("expected generic Rust arguments".into());
                    }
                    let (args, values) = self.generic_arguments(template, &mut scan, depth, None, None)?;
                    let names = template.bind(root, &args)?;
                    specialized = function(
                        self.prog,
                        &names,
                        &template.module,
                        template.signature,
                        template.body,
                        template.loc,
                    )?;
                    if values.len() != specialized.params.len() {
                        return Err("generic async argument count mismatch".into());
                    }
                    let values = values
                        .into_iter()
                        .zip(&specialized.params)
                        .map(|(value, param)| self.resolve(value, param.ty))
                        .collect::<Result<_>>()?;
                    // A retained constructor is a separate entry point. Record
                    // it only for a specialization reached from source, even
                    // when its private layout is unknown.
                    let calls = self.generics.as_mut().unwrap();
                    let symbol = calls.instance_name(&path, &args);
                    let constructors = &mut calls.instances.constructors;
                    if constructors.len() >= 4096 && !constructors.contains_key(&symbol) {
                        return Err("Rust async instantiation limit".into());
                    }
                    constructors
                        .entry(symbol)
                        .or_insert_with(|| (template.loc, specialized.params.clone()));
                    (&specialized, &template.module, Cow::Owned(names), values)
                }
            };
            *c = scan;
            let mut scope = vec![];
            for (param, arg) in f.params.iter().zip(values) {
                let slot = self.slot(&param.name, param.ty);
                scope.push(slot);
                setup.push(if tagged::unit(self.prog, param.ty) {
                    Stmt {
                        loc,
                        kind: SK::Expr(arg),
                    }
                } else {
                    init(slot, arg)
                });
            }
            // The caller's locals, block constants and generic bindings
            // are not visible in a separately declared async function.
            let previous = std::mem::replace(&mut self.names, names);
            let module = std::mem::replace(&mut self.module, module);
            let caller_traits = self.array_traits;
            self.array_traits |= self.names.may_import_trait(self.module);
            // What the traits of that module are is not looked at here.
            let caller_imports = std::mem::replace(&mut self.imports_alone, false);
            let result = self.async_block(scope, Some(f.output), f.body, false, setup, depth);
            self.module = module;
            self.names = previous;
            self.array_traits = caller_traits;
            self.imports_alone = caller_imports;
            return result.map(Some);
        }
        let Some(item @ ("future::ready" | "future::pending" | "future::poll_fn")) = self.names.standard_item(&path)
        else {
            return Ok(None);
        };
        self.core_paths = true;
        let ty = if scan.eat("::") {
            Some(self.output_argument(&mut scan)?)
        } else {
            None
        };
        let mut args = scan.group("(")?;
        *c = scan;
        match item {
            "future::ready" => {
                let x = self.value_at(&mut args, ty, depth + 1)?;
                args.eat(",");
                args.done()?;
                if !stored {
                    return Ok(Some(x));
                }
                if tagged::unit(self.prog, x.ty) {
                    setup.push(Stmt { loc, kind: SK::Expr(x) });
                    return Ok(Some(expr(loc, VOID, EK::Const(0))));
                }
                let id = self.slot("<ready>", x.ty);
                let value = read(loc, id, x.ty);
                setup.push(init(id, x));
                Ok(Some(value))
            }
            "future::pending" => {
                args.done()?;
                let ty = ty.ok_or("expected a type for core::future::pending")?;
                self.poll_type(ty)?;
                let value = self.poll_placeholder(loc, ty);
                Ok(Some(self.suspend(loc, expr(loc, BOOL, EK::Const(0)), value)))
            }
            _ => {
                if ty.is_some() {
                    return Err("unsupported Rust poll_fn constructor".into());
                }
                // The callback must ignore the context. Captures are
                // evaluated once, outside the resume label.
                let mut pattern = args;
                pattern.eat("move");
                pattern.expect("|")?;
                pattern.expect("_")?;
                pattern.expect("|")?;
                let call = self.callback(args, setup)?;
                let poll = self.invoke(call, vec![expr(loc, VOID, EK::Const(0))], depth + 1)?;
                if !self.prog.rust_polls.contains_key(&poll.ty) {
                    return Err("expected a Rust Poll result from poll_fn".into());
                }
                let (save, value, ready) = self.unpack(poll)?;
                Ok(Some(self.suspend(loc, sequence(save, ready), value)))
            }
        }
    }

    fn suspend(&mut self, loc: Loc, ready: Expr, value: Expr) -> Expr {
        let label = self.fresh_label();
        let resume = self.futures.active.as_mut().unwrap();
        resume.labels.push(label.clone());
        let stmt = |kind| Stmt { loc, kind };
        let pending = stmt(SK::Block(vec![
            init(resume.state, word(loc, resume.labels.len())),
            stmt(SK::Goto(resume.pending.clone())),
        ]));
        let wait = Self::boolean(loc, EK::LogNot(Box::new(ready)));
        self.control_value(
            vec![stmt(SK::Label(label)), stmt(SK::If(wait, Box::new(pending), None))],
            value,
        )
    }
}
