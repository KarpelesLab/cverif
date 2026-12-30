//! Lexical destruction of Rust guards. A move transfers the obligation
//! to drop a value to the destination. A binding keeps its original
//! position in the destruction order even after it is reinitialized.

use super::{expr::expr, *};

pub(super) const MAX_OWNERS: usize = 128;
pub(super) const TRAIT: &str = "core::ops::drop::Drop";

/// Match a Drop impl against every concrete owner the front end can
/// construct. A missing match must never silently suppress a destructor.
pub(super) fn owners<'a>(krate: &Crate<'a>, d: &Decl<'a>) -> Result<Vec<(TypeId, impls::Bindings<'a>)>> {
    let names = &krate.names;
    let mut head = d.head;
    head.expect("impl")?;
    let params = if head.peek() == "<" {
        Some(impls::parameters(&mut head)?)
    } else {
        None
    };
    if head.eat("Drop") {
        // An import of the name is the trait where it names the library's:
        // `use core::ops::Drop;`, also through a re-export of the crate.
        if names.is_imported(&modules::join(&d.module, "Drop"))
            && names.standard_item(&names.resolve(&d.module, "Drop")?) != Some("ops::Drop")
        {
            return Err("ambiguous Rust Drop import".into());
        }
    } else {
        head.expect("core")?;
        head.expect("::")?;
        head.expect("ops")?;
        head.expect("::")?;
        head.expect("Drop")?;
        if names.core_shadowed {
            return Err("ambiguous core::ops::Drop".into());
        }
    }
    head.expect("for")?;
    let mut target = head;
    let base = methods::qualified(&mut target, names, &d.module)?;
    let owners = if target.peek() == "<" && !names.types.named.contains_key(&base) {
        // Only a directly declared generic type may have zero instances.
        // An unresolved alias could refer to a type we already model.
        let declared = krate.decls.iter().any(|item| {
            let mut decl = item.head;
            (decl.eat("struct") || decl.eat("enum"))
                && decl.ident().is_ok_and(|n| modules::join(&item.module, n) == base)
                && decl.peek() == "<"
                && item.export.unsupported.is_none()
        });
        if !declared {
            return Err("unresolved generic Rust Drop owner".into());
        }
        let Some(instances) = names.types.instances.get(&base) else {
            return Ok(vec![]);
        };
        let owners = impls::owners(head, names, &d.module, params.as_deref())?;
        if owners.len() != instances.len() {
            return Err("incomplete Rust Drop specialization".into());
        }
        owners
    } else {
        let owner = match head.scalar_type(names, &d.module) {
            Ok(owner) => owner,
            Err(_) if target.t.is_empty() && unmodelled(krate, &base) => return Ok(vec![]),
            Err(why) => return Err(why),
        };
        head.done()?;
        if params.is_some_and(|args| !args.is_empty()) {
            return Err("unexpected parameters on Rust Drop implementation".into());
        }
        vec![(owner, vec![])]
    };
    for &(owner, _) in &owners {
        if d.export.unsupported.is_some() || !names.types.is_struct(owner) {
            // Under a condition that is not decided, whether the type
            // has this destructor is not known.
            return Err(match d.export.undecided(krate.opts) {
                Some(why) => format!("unsupported Rust Drop implementation: {why}"),
                None => "unsupported Rust Drop implementation".into(),
            });
        }
    }
    Ok(owners)
}

/// Whether the path is that of a struct, an enum or a union that the crate
/// declares once, without parameters, and that the front end has no type
/// for: one of its fields has a type that is not read, for one. Every
/// expression of a function that is read has a type the front end knows,
/// and a call of a function whose signature names another is refused. So
/// no function that is read holds a value of such a type, nor of a type
/// that contains one, and its destructor runs in none of them. An alias
/// or an import under the path could be a type that is modelled, and is
/// no such declaration.
fn unmodelled(krate: &Crate<'_>, base: &str) -> bool {
    let names = &krate.names;
    let declarations = krate.decls.iter().filter(|item| {
        let mut decl = item.head;
        (decl.eat("struct") || decl.eat("enum") || decl.eat("union"))
            && decl
                .ident()
                .is_ok_and(|name| modules::join(&item.module, name.strip_prefix("r#").unwrap_or(name)) == base)
    });
    let mut declared = declarations.clone();
    let plain = declared.next().is_some_and(|item| {
        let mut decl = item.head;
        decl.next().is_ok() && decl.next().is_ok() && decl.peek() != "<" && item.export.unsupported.is_none()
    });
    plain
        && declared.next().is_none()
        && !names.is_imported(base)
        && !names.types.named.contains_key(base)
        && !names.types.markers.contains_key(base)
        && !names.types.aliases.contains_key(base)
        && !names.types.instances.contains_key(base)
}

/// Arrays and optional guards can first appear in local initializers,
/// after all Drop impls were registered. Their contents determine ownership.
pub(super) fn needs_drop(prog: &Program, names: &Names, mut ty: TypeId) -> bool {
    if names.destructors.is_empty() {
        return false;
    }
    while let Some((elem, _)) = memory::fixed(prog, ty) {
        ty = elem;
    }
    names.destructors.contains_key(&option::payload(prog, ty).unwrap_or(ty))
}

/// Keep every enclosing struct on the owner path, even when only its
/// fields have destructors. Records are interned after their field types,
/// so all children are known before the enclosing record is visited.
pub(super) fn nested_owners(prog: &Program, names: &mut Names) -> Result<()> {
    if names.destructors.is_empty() {
        return Ok(());
    }
    for (ty, item) in prog.types.iter().enumerate() {
        let ty = ty as TypeId;
        let Type::Record(id) = *item else { continue };
        let record = &prog.records[id as usize];
        for field in &record.fields {
            if needs_drop(prog, names, field.ty) {
                if !names.types.is_struct(ty) || field.ty >= ty {
                    return Err("unsupported nested Rust destructor".into());
                }
                names.types.require_borrow(prog, ty)?;
                let align = prog.align_of(field.ty);
                if record.align < align || !field.offset.is_multiple_of(align) {
                    return Err("misaligned nested Rust destructor".into());
                }
                names.destructors.entry(ty).or_insert(None);
            }
        }
    }
    // A variant's fields are separate from its common record. Dropping
    // one would require testing the active tag at every destruction point.
    if names
        .types
        .variants
        .values()
        .any(|v| names.destructors.keys().any(|&ty| v.contains(ty)))
    {
        return Err("unsupported Rust destructor in enum payload".into());
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Live,
    Moved,
    Conditional,
}

struct Owner {
    var: u32,
    state: State,
    flag: u32,
    drop: Stmt,
}

impl Owner {
    fn set_flag(&self, loc: Loc, active: bool) -> Expr {
        let dst = expr(loc, BOOL, EK::Local(self.flag));
        let value = expr(loc, BOOL, EK::Const(u64::from(active)));
        expr(loc, BOOL, EK::Assign(Box::new(dst), Box::new(value)))
    }

    fn cleanup(&self) -> Option<Stmt> {
        match self.state {
            State::Moved => None,
            State::Live => Some(self.drop.clone()),
            State::Conditional => {
                let loc = self.drop.loc;
                let slot = expr(loc, BOOL, EK::Local(self.flag));
                let active = expr(loc, BOOL, EK::Load(Box::new(slot)));
                Some(Stmt {
                    loc,
                    kind: SK::If(active, Box::new(self.drop.clone()), None),
                })
            }
        }
    }
}

fn owner_index(owners: &[Owner], var: u32) -> Result<usize> {
    owners
        .iter()
        .position(|o| o.var == var)
        .ok_or_else(|| "expected a local Rust guard".into())
}

// Analyze both alternatives with the same incoming ownership. After a
// join, only definitely live bindings may be read. If paths disagree,
// the drop flag selects the cleanup on each path at the next scope exit.
fn alternatives<T>(
    owners: &mut Vec<Owner>,
    yes: &mut T,
    no: Option<&mut T>,
    jumps: impl Fn(&T) -> bool,
    mut visit: impl FnMut(&mut T, &mut Vec<Owner>) -> Result<()>,
) -> Result<()> {
    let mut states: Vec<_> = owners.iter().map(|o| o.state).collect();
    let yes_exits = jumps(yes);
    let no_exits = no.as_deref().is_some_and(&jumps);
    visit(yes, owners)?;
    if states.len() != owners.len() {
        return Err("unscoped Rust guard in branch".into());
    }
    for (owner, state) in owners.iter_mut().zip(&mut states) {
        std::mem::swap(&mut owner.state, state);
    }
    if let Some(no) = no {
        visit(no, owners)?;
    }
    if states.len() != owners.len() {
        return Err("unscoped Rust guard in branch".into());
    }
    for (owner, yes) in owners.iter_mut().zip(states) {
        if no_exits {
            owner.state = yes;
        } else if !yes_exits && owner.state != yes {
            owner.state = State::Conditional;
        }
    }
    Ok(())
}

const BLOCK_RESULT: &str = "<guard block result>";
const DROP_ARG: &str = "<drop argument>";
const FORGET_ARG: &str = "<forget argument>";
const EXCHANGE_ARG: &str = "<option replacement>";
const UNWRAP_ARG: &str = "<unwrapped guard option>";

impl Parser<'_, '_> {
    // Private payload plus a boolean. No Rust layout is inferred for
    // Option<Guard>, and its storage must never cross an ABI boundary.
    pub(super) fn guard_option_type(&mut self, inner: TypeId) -> Result<TypeId> {
        if !self.names.destructors.contains_key(&inner) || !self.names.types.is_struct(inner) {
            return Err("expected a struct owning a Rust guard".into());
        }
        self.names.types.require_borrow(self.prog, inner)?;
        if let Some((&ty, _)) = self.prog.rust_options.iter().find(|(_, t)| **t == inner) {
            return Ok(ty);
        }
        let ty = types::layout(
            self.prog,
            "<Rust optional guard>".into(),
            vec![("value".into(), inner), ("present".into(), BOOL)],
        )?;
        self.prog.rust_options.insert(ty, inner);
        Ok(ty)
    }

    // Accept an explicit drop::<Option<Guard>> or forget::<Option<Guard>>.
    // Other uses of a type argument (e.g. size_of) must not have access
    // to the private representation.
    pub(super) fn guard_option_argument(&mut self, c: &mut Cursor<'_>) -> Result<Option<TypeId>> {
        let mut scan = *c;
        if self.names.destructors.is_empty()
            || !scan.eat("<")
            || !scan.eat("Option")
            || !self.unshadowed_prelude("Option")
            || !scan.eat("<")
        {
            return Ok(None);
        }
        let Ok(inner) = scan.ty(self.prog, &self.names, self.module) else {
            return Ok(None);
        };
        if !self.names.destructors.contains_key(&inner) {
            return Ok(None);
        }
        nonzero::finish(&mut scan, 2)?;
        *c = scan;
        self.guard_option_type(inner).map(Some)
    }

    pub(super) fn guard_option_value(&mut self, loc: Loc, inner: TypeId, value: Option<Expr>) -> Result<Expr> {
        let ty = self.guard_option_type(inner)?;
        let offset = self.prog.size_of(inner).ok_or("unsized Rust guard")?;
        let flag = expr(loc, BOOL, EK::Const(u64::from(value.is_some())));
        let mut fields = vec![];
        // None has no initializer that could take ownership.
        if let Some(value) = value {
            fields.push((0, self.resolve(value, inner)?));
        }
        fields.push((offset, flag));
        Ok(self.aggregate(loc, ty, fields))
    }

    /// Keep the new option and the whole receiver together until drop
    /// elaboration can check the moves and the receiver's liveness.
    pub(super) fn guard_option_exchange(&mut self, receiver: Expr, inner: TypeId, arg: Option<Expr>) -> Result<Expr> {
        let replacement = self.guard_option_value(receiver.loc, inner, arg)?;
        let (init, _) = self.save(EXCHANGE_ARG, replacement);
        Ok(block_expr::sequence(init, receiver))
    }

    pub(super) fn guard_present(&self, place: Expr, inner: TypeId) -> Result<Expr> {
        let loc = place.loc;
        let offset = self.prog.size_of(inner).ok_or("unsized Rust guard")?;
        let slot = expr(loc, BOOL, EK::Member(Box::new(place), offset));
        Ok(expr(loc, BOOL, EK::Load(Box::new(slot))))
    }

    /// Move the whole option into private storage. Its payload becomes
    /// a new owner only after the active tag has been established.
    pub(super) fn unwrap_guard(&mut self, option: Expr, inner: TypeId) -> Result<Expr> {
        let loc = option.loc;
        let (save, saved) = self.save(UNWRAP_ARG, option);
        let EK::Load(place) = saved.kind else { unreachable!() };
        let present = self.guard_present(*place.clone(), inner)?;
        let field = expr(loc, inner, EK::Member(place, 0));
        let payload = expr(loc, inner, EK::Load(Box::new(field)));
        let value = self.require_variant(payload, present, None)?;
        Ok(block_expr::sequence(save, value))
    }

    /// A block result is a value even when the tail is just a local.
    /// Give it private storage so the remaining locals can be destroyed
    /// after the move but before the surrounding expression continues.
    pub(super) fn guard_block(&mut self, prefix: Vec<Stmt>, tail: Expr) -> Expr {
        let id = self.locals.len() as u32;
        let (save, read) = self.save(BLOCK_RESULT, tail);
        self.control.guard_blocks.insert(id, prefix);
        block_expr::sequence(save, read)
    }

    fn guard_argument(&self, prefix: &Expr) -> Option<&str> {
        let EK::Assign(dst, _) = &prefix.kind else { return None };
        let EK::Local(id) = dst.kind else { return None };
        Some(&self.locals[id as usize].name)
    }

    /// Both functions take ownership by value and return unit. Preserve
    /// the argument's evaluation, even when it has no destructor. For a
    /// guard, keep the move into private argument storage visible until
    /// the enclosing statement's ownership state is known.
    pub(super) fn consume_value(&mut self, value: Expr, forget: bool) -> Result<Expr> {
        let ty = value.ty;
        if needs_drop(self.prog, &self.names, ty) {
            let owner = option::payload(self.prog, ty).unwrap_or(ty);
            self.names.types.require_borrow(self.prog, owner)?;
            let (store, _) = self.save(if forget { FORGET_ARG } else { DROP_ARG }, value);
            Ok(expr::cast(store, VOID))
        } else if ty == VOID || self.prog.is_scalar(ty) {
            Ok(expr::cast(value, VOID))
        } else {
            Err("unsupported Rust drop or forget argument".into())
        }
    }

    /// Only direct statement calls are recognized. A nested use still
    /// contains an owner assignment and fails the ordinary use check.
    fn consume_statement(
        &mut self,
        value: &mut Expr,
        owners: &mut Vec<Owner>,
        loop_start: usize,
    ) -> Result<Option<SK>> {
        let EK::Cast(store) = &mut value.kind else {
            return Ok(None);
        };
        let EK::Assign(dst, rhs) = &mut store.kind else {
            return Ok(None);
        };
        let EK::Local(var) = dst.kind else { return Ok(None) };
        let drop = match &*self.locals[var as usize].name {
            DROP_ARG => true,
            FORGET_ARG => false,
            _ => return Ok(None),
        };
        self.transfer_guard(rhs, owners, loop_start)?;
        let cleanup = if drop { Some(self.cleanup(*dst.clone())?) } else { None };
        let mut steps = vec![Stmt {
            loc: value.loc,
            kind: SK::Expr(*store.clone()),
        }];
        steps.extend(cleanup);
        Ok(Some(SK::Block(steps)))
    }

    fn check_drop_use(&self, value: &Expr, place: bool, owners: &[Owner]) -> Result<()> {
        if needs_drop(self.prog, &self.names, value.ty) {
            match value.kind {
                EK::Local(var) if place && owners[owner_index(owners, var)?].state == State::Live => {}
                EK::Deref(_) | EK::Member(..) if place => {}
                _ => return Err("unsupported use of a moved or temporary Rust guard".into()),
            }
        }
        let place = matches!(value.kind, EK::Member(..) | EK::Addr(_));
        for child in value.children() {
            self.check_drop_use(child, place, owners)?;
        }
        Ok(())
    }

    fn transfer_guard(&mut self, value: &mut Expr, owners: &mut Vec<Owner>, loop_start: usize) -> Result<()> {
        match &mut value.kind {
            EK::Load(place) => match &mut place.kind {
                EK::Compound { items, .. } => {
                    if let Some(inner) = option::payload(self.prog, value.ty) {
                        // Only direct constructors own an optional payload.
                        // A dynamically chosen constructor is represented by
                        // EK::Cond and each arm transfers ownership separately.
                        let offset = self.prog.size_of(inner).ok_or("unsized Rust guard")?;
                        let valid = |at: u32, flag: &Expr, n| {
                            at == offset && flag.ty == BOOL && matches!(flag.kind, EK::Const(k) if k == n)
                        };
                        return match items.as_mut_slice() {
                            [(at, flag)] if valid(*at, flag, 0) => Ok(()),
                            [(0, payload), (at, flag)] if payload.ty == inner && valid(*at, flag, 1) => {
                                self.transfer_guard(payload, owners, loop_start)
                            }
                            _ => Err("incomplete optional Rust guard".into()),
                        };
                    }
                    if let Some((elem, count)) = memory::fixed(self.prog, value.ty) {
                        let stride = self.prog.size_of(elem).ok_or("unknown Rust guard size")?;
                        if count == 0
                            || items.len() != count as usize
                            || items
                                .iter()
                                .enumerate()
                                .any(|(i, (offset, item))| item.ty != elem || *offset != i as u32 * stride)
                        {
                            return Err("incomplete Rust guard array".into());
                        }
                    }
                    // Constructors evaluate fields in source order.
                    // An earlier aggregate may be saved by snapshot_fields
                    // before a later initializer changes its storage.
                    for (_, field) in items {
                        if needs_drop(self.prog, &self.names, field.ty) {
                            let field = match &mut field.kind {
                                EK::Assign(dst, rhs) if matches!(dst.kind, EK::Local(id) if &*self.locals[id as usize].name == "<field>") => {
                                    rhs
                                }
                                _ => field,
                            };
                            self.transfer_guard(field, owners, loop_start)?;
                        } else {
                            self.check_drop_use(field, false, owners)?;
                        }
                    }
                }
                EK::Local(var) => {
                    let index = owner_index(owners, *var)?;
                    let owner = &mut owners[index];
                    if index < loop_start || owner.state != State::Live {
                        return Err("Rust guard move requires a live binding in this loop".into());
                    }
                    owner.state = State::Moved;
                    *value = block_expr::sequence(owner.set_flag(value.loc, false), value.clone());
                }
                _ => return Err("expected a whole local Rust guard".into()),
            },
            EK::Comma(save, read) if self.guard_argument(save) == Some(BLOCK_RESULT) => {
                let EK::Assign(dst, tail) = &mut save.kind else {
                    unreachable!()
                };
                let EK::Local(id) = dst.kind else { unreachable!() };
                let mut body = self
                    .control
                    .guard_blocks
                    .remove(&id)
                    .ok_or("repeated Rust guard block")?;
                let start = owners.len();
                for stmt in &mut body {
                    self.drop_scope(stmt, owners, loop_start)?;
                }
                self.transfer_guard(tail, owners, loop_start)?;
                body.push(Stmt {
                    loc: save.loc,
                    kind: SK::Expr(*save.clone()),
                });
                body.extend(owners.drain(start..).rev().filter_map(|o| o.cleanup()));
                *value = Self::capture_prefix(body, *read.clone())?;
            }
            EK::Comma(prefix, _) if self.guard_argument(prefix) == Some(UNWRAP_ARG) => {
                // The generated tail contains just the checked payload read.
                // Visit the original scrutinee once to move its ownership.
                let EK::Assign(_, option) = &mut prefix.kind else {
                    unreachable!()
                };
                self.transfer_guard(option, owners, loop_start)?;
            }
            EK::Comma(prefix, receiver) if self.guard_argument(prefix) == Some(EXCHANGE_ARG) => {
                let EK::Assign(next, replacement) = &mut prefix.kind else {
                    unreachable!()
                };
                let EK::Load(place) = &receiver.kind else {
                    return Err("expected a local Rust guard receiver".into());
                };
                self.transfer_guard(replacement, owners, loop_start)?;
                self.check_drop_use(place, true, owners)?;
                // Evaluate the replacement before taking the old option.
                // The receiver remains live. Its old payload belongs to
                // the result and must not be dropped by this assignment.
                let (loc, ty) = (value.loc, value.ty);
                let (save, previous) = self.save("<previous option>", *receiver.clone());
                let read = expr(loc, ty, EK::Load(next.clone()));
                let install = expr(loc, ty, EK::Assign(place.clone(), Box::new(read)));
                **receiver = block_expr::sequence(save, block_expr::sequence(install, previous));
            }
            EK::Comma(prefix, tail) => {
                self.check_drop_use(prefix, false, owners)?;
                self.transfer_guard(tail, owners, loop_start)?;
            }
            EK::Cond(test, yes, no) => {
                self.check_drop_use(test, false, owners)?;
                alternatives(
                    owners,
                    yes,
                    Some(no),
                    |_| false,
                    |arm, owners| self.transfer_guard(arm, owners, loop_start),
                )?;
            }
            _ => return Err("unsupported Rust guard initializer".into()),
        }
        Ok(())
    }

    fn cleanup(&mut self, place: Expr) -> Result<Stmt> {
        let mut remaining = MAX_OWNERS;
        self.drop_calls(place, &mut remaining, 0)
    }

    /// Run the owner's destructor on the original storage first. It can
    /// change values seen by field destructors. Drop fields recursively
    /// in declaration order, independent of initializer order.
    fn drop_calls(&mut self, place: Expr, remaining: &mut usize, depth: usize) -> Result<Stmt> {
        if depth > 32 || *remaining == 0 {
            return Err("Rust nested destructor expansion limit".into());
        }
        *remaining -= 1;
        let (loc, ty) = (place.loc, place.ty);
        if let Some(inner) = option::payload(self.prog, ty) {
            // A live option is distinct from a live payload. Moving or
            // forgetting the entire binding suppresses this test as well.
            let present = self.guard_present(place.clone(), inner)?;
            let payload = expr(loc, inner, EK::Member(Box::new(place), 0));
            let cleanup = self.drop_calls(payload, remaining, depth + 1)?;
            return Ok(Stmt {
                loc,
                kind: SK::If(present, Box::new(cleanup), None),
            });
        }
        let mut calls = Vec::new();
        if let Some((elem, count)) = memory::fixed(self.prog, ty) {
            // An array owns each element in increasing index order,
            // including when an element owns further fields.
            let stride = self.prog.size_of(elem).ok_or("unknown Rust guard size")?;
            if count == 0 || count as usize > *remaining {
                return Err("Rust guard array cleanup expansion limit".into());
            }
            for i in 0..count {
                let element = expr(loc, elem, EK::Member(Box::new(place.clone()), i * stride));
                calls.push(self.drop_calls(element, remaining, depth + 1)?);
            }
            return Ok(Stmt {
                loc,
                kind: SK::Block(calls),
            });
        }
        if deque::is(self.prog, ty) {
            return Err("dropping an owned Rust VecDeque".into());
        }
        if let Some(path) = &self.names.destructors[&ty] {
            let (id, ft) = self.functions.get(path).ok_or("missing Rust destructor")?.clone();
            let receiver = self.borrow(expr(loc, ty, EK::Load(Box::new(place.clone()))))?;
            if ft.params != [receiver.ty] || ft.ret != VOID || self.prog.funcs[id as usize].unsupported.is_some() {
                return Err("unsupported Rust destructor signature or body".into());
            }
            let call = self.call(loc, id, ft, vec![receiver]);
            calls.push(Stmt {
                loc,
                kind: SK::Expr(call),
            });
        }
        let Type::Record(id) = *self.prog.ty(ty) else {
            unreachable!()
        };
        let fields = self.prog.records[id as usize]
            .fields
            .iter()
            .filter(|f| needs_drop(self.prog, &self.names, f.ty))
            .map(|f| (f.ty, f.offset))
            .collect::<Vec<_>>();
        for (ty, offset) in fields {
            let field = expr(loc, ty, EK::Member(Box::new(place.clone()), offset));
            calls.push(self.drop_calls(field, remaining, depth + 1)?);
        }
        Ok(Stmt {
            loc,
            kind: SK::Block(calls),
        })
    }

    fn guard_statement(&mut self, value: &mut Expr, owners: &mut Vec<Owner>, loop_start: usize) -> Result<SK> {
        let loc = value.loc;
        let statement = |v| Stmt { loc, kind: SK::Expr(v) };
        if matches!(&value.kind, EK::Load(place) if matches!(place.kind, EK::Compound { .. }))
            || matches!(value.kind, EK::Cond(..))
            || matches!(&value.kind, EK::Comma(prefix, _) if matches!(self.guard_argument(prefix), Some(BLOCK_RESULT | EXCHANGE_ARG | UNWRAP_ARG)))
        {
            // A discarded value owns a temporary until the end of this
            // statement. A bare place in `let _ = g` would not move g.
            self.transfer_guard(value, owners, loop_start)?;
            let (save, read) = self.save("<temporary guard>", value.clone());
            let EK::Load(place) = read.kind else { unreachable!() };
            return Ok(SK::Block(vec![statement(save), self.cleanup(*place)?]));
        }
        let EK::Assign(dst, rhs) = &mut value.kind else {
            return Err("expected a Rust guard assignment".into());
        };
        // Evaluate the RHS and transfer its ownership before the old
        // destructor can affect values read by the initializer. This
        // also handles g = g without prematurely dropping g.
        self.transfer_guard(rhs, owners, loop_start)?;
        let (save, read) = self.save("<guard replacement>", *rhs.clone());
        let store = statement(expr(loc, value.ty, EK::Assign(dst.clone(), Box::new(read))));
        let mut steps = vec![statement(save)];
        let mut base = &**dst;
        while let EK::Member(parent, _) = &base.kind {
            base = parent;
        }
        let EK::Local(var) = base.kind else {
            return Err("expected a local Rust guard destination".into());
        };
        let index = owner_index(owners, var)?;
        let owner = &mut owners[index];
        if matches!(dst.kind, EK::Member(..)) {
            // Partial moves are rejected. Every field of a live local
            // is initialized and keeps its place in the owner's cleanup.
            if owner.state != State::Live {
                return Err("Rust guard field assignment requires a live owner".into());
            }
            steps.push(self.cleanup(*dst.clone())?);
            steps.push(store);
        } else {
            if index < loop_start && owner.state != State::Live {
                return Err("Rust guard reinitialization crosses a loop boundary".into());
            }
            steps.extend(owner.cleanup());
            steps.push(store);
            steps.push(statement(owner.set_flag(loc, true)));
            owner.state = State::Live;
        }
        Ok(SK::Block(steps))
    }

    pub(super) fn elaborate_drops(&mut self, tree: &mut Stmt) -> Result<()> {
        if self.names.destructors.is_empty() {
            return Ok(());
        }
        // A pending expression can contain a return outside this statement
        // tree. Never let it bypass a guard.
        if !self.control.pending.is_empty() && self.locals.iter().any(|v| needs_drop(self.prog, &self.names, v.ty)) {
            return Err("Rust destructors with embedded control flow".into());
        }
        self.drop_scope(tree, &mut vec![], 0)?;
        if !self.control.guard_blocks.is_empty() {
            return Err("unconsumed Rust guard block".into());
        }
        Ok(())
    }

    fn drop_scope(&mut self, stmt: &mut Stmt, owners: &mut Vec<Owner>, loop_start: usize) -> Result<()> {
        let loc = stmt.loc;
        match &mut stmt.kind {
            SK::Block(body) => {
                let start = owners.len();
                for s in body.iter_mut() {
                    self.drop_scope(s, owners, loop_start)?;
                }
                body.extend(owners.drain(start..).rev().filter_map(|o| o.cleanup()));
            }
            SK::Init { var, items, .. } => {
                let ty = self.locals[*var as usize].ty;
                if needs_drop(self.prog, &self.names, ty) {
                    let [(0, value)] = items.as_mut_slice() else {
                        return Err("unsupported Rust guard initialization".into());
                    };
                    if owners.len() >= MAX_OWNERS {
                        return Err("Rust destructor expansion limit".into());
                    }
                    self.transfer_guard(value, owners, loop_start)?;
                    let place = expr(loc, ty, EK::Local(*var));
                    let drop = self.cleanup(place)?;
                    let owner = Owner {
                        var: *var,
                        flag: self.locals.len() as u32,
                        state: State::Live,
                        drop,
                    };
                    self.locals.push(Local {
                        name: "<drop flag>".into(),
                        ty: BOOL,
                    });
                    *value = block_expr::sequence(owner.set_flag(loc, true), value.clone());
                    owners.push(owner);
                } else {
                    for (_, value) in items {
                        self.check_drop_use(value, false, owners)?;
                    }
                }
            }
            SK::If(test, yes, no) => {
                self.check_drop_use(test, false, owners)?;
                alternatives(
                    owners,
                    yes,
                    no.as_mut(),
                    |s| block_expr::jumps(s),
                    |arm, owners| self.drop_scope(arm, owners, loop_start),
                )?;
            }
            SK::While(test, body) => {
                self.check_drop_use(test, false, owners)?;
                self.drop_scope(body, owners, owners.len())?;
            }
            SK::For(None, Some(test), Some(step), body) => {
                self.check_drop_use(test, false, owners)?;
                self.check_drop_use(step, false, owners)?;
                self.drop_scope(body, owners, owners.len())?;
            }
            SK::Return(value) => {
                if let Some(value) = value {
                    self.check_drop_use(value, false, owners)?;
                }
                if !owners.is_empty() {
                    // Preserve the result before destructors can change it.
                    let mut exit = Vec::new();
                    let result = value.take().map(|v| {
                        let (save, read) = self.save("<return>", v);
                        exit.push(Stmt {
                            loc,
                            kind: SK::Expr(save),
                        });
                        read
                    });
                    exit.extend(owners.iter().rev().filter_map(Owner::cleanup));
                    exit.push(Stmt {
                        loc,
                        kind: SK::Return(result),
                    });
                    stmt.kind = SK::Block(exit);
                }
            }
            SK::Continue | SK::Break => {
                if owners.len() > loop_start {
                    let mut exit: Vec<_> = owners[loop_start..].iter().rev().filter_map(Owner::cleanup).collect();
                    exit.push(stmt.clone());
                    stmt.kind = SK::Block(exit);
                }
            }
            SK::Expr(value) if needs_drop(self.prog, &self.names, value.ty) => {
                stmt.kind = self.guard_statement(value, owners, loop_start)?;
            }
            SK::Expr(value) => {
                if let Some(kind) = self.consume_statement(value, owners, loop_start)? {
                    stmt.kind = kind;
                } else {
                    self.check_drop_use(value, false, owners)?;
                }
            }
            SK::Empty => {}
            _ => return Err("unsupported control flow with Rust destructors".into()),
        }
        Ok(())
    }
}
