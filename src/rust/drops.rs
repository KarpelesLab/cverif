//! Lexical destruction of Rust guards. A move transfers the obligation
//! to drop a value to the destination. A binding keeps its original
//! position in the destruction order even after it is reinitialized.

use super::{expr::expr, *};

pub(super) const TRAIT: &str = "core::ops::drop::Drop";

/// Match a Drop impl against every concrete owner the front end can
/// construct. A missing match must never silently suppress a destructor.
pub(super) fn owners<'a>(
    prog: &Program,
    krate: &Crate<'a>,
    d: &Decl<'a>,
) -> Result<Vec<(TypeId, impls::Bindings<'a>)>> {
    let names = &krate.names;
    let mut head = d.head;
    head.expect("impl")?;
    let params = if head.peek() == "<" {
        Some(impls::parameters(&mut head)?)
    } else {
        None
    };
    if head.eat("Drop") {
        if names.is_imported(&modules::join(&d.module, "Drop")) {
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
        let owner = head.scalar_type(names, &d.module)?;
        head.done()?;
        if params.is_some_and(|args| !args.is_empty()) {
            return Err("unexpected parameters on Rust Drop implementation".into());
        }
        vec![(owner, vec![])]
    };
    for &(owner, _) in &owners {
        if d.export.unsupported.is_some() || !names.types.is_struct(owner) {
            return Err("unsupported Rust Drop implementation".into());
        }
        // Register the destructor even when its layout is unknown. Both
        // the receiver signature and the borrow in drop_call require a
        // known layout before any verification can use the body.
        // An enum's common record only contains its tag. Check its
        // variant fields too, including those of local-only enums.
        if prog.records.iter().any(|r| r.fields.iter().any(|f| f.ty == owner))
            || names.types.variants.values().any(|v| v.contains(owner))
        {
            return Err("nested Rust destructor".into());
        }
    }
    Ok(owners)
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

impl Parser<'_, '_> {
    fn check_drop_use(&self, value: &Expr, place: bool, owners: &[Owner]) -> Result<()> {
        if self.names.destructors.contains_key(&value.ty) {
            match value.kind {
                EK::Local(var) if place && owners[owner_index(owners, var)?].state == State::Live => {}
                EK::Deref(_) if place => {}
                _ => return Err("unsupported use of a moved or temporary Rust guard".into()),
            }
        }
        let place = matches!(value.kind, EK::Member(..) | EK::Addr(_));
        for child in value.children() {
            self.check_drop_use(child, place, owners)?;
        }
        Ok(())
    }

    fn transfer_guard(&self, value: &mut Expr, owners: &mut Vec<Owner>, loop_start: usize) -> Result<()> {
        match &mut value.kind {
            EK::Load(place) => match &place.kind {
                EK::Compound { items, .. } => {
                    for (_, field) in items {
                        self.check_drop_use(field, false, owners)?;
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

    fn drop_call(&mut self, var: u32, loc: Loc, ty: TypeId, path: &str) -> Result<Stmt> {
        let local = expr(loc, ty, EK::Local(var));
        let receiver = self.borrow(expr(loc, ty, EK::Load(Box::new(local))))?;
        let (id, ft) = self.functions.get(path).ok_or("missing Rust destructor")?.clone();
        if ft.params != [receiver.ty] || ft.ret != VOID || self.prog.funcs[id as usize].unsupported.is_some() {
            return Err("unsupported Rust destructor signature or body".into());
        }
        let call = self.call(loc, id, ft, vec![receiver]);
        Ok(Stmt {
            loc,
            kind: SK::Expr(call),
        })
    }

    fn replace_guard(&mut self, value: &mut Expr, owners: &mut Vec<Owner>, loop_start: usize) -> Result<SK> {
        let EK::Assign(dst, rhs) = &mut value.kind else {
            return Err("expected a Rust guard assignment".into());
        };
        let EK::Local(var) = dst.kind else {
            return Err("expected a local Rust guard destination".into());
        };
        // Evaluate the RHS and transfer its ownership before the old
        // destructor can affect values read by the initializer. This
        // also handles g = g without prematurely dropping g.
        self.transfer_guard(rhs, owners, loop_start)?;
        let index = owner_index(owners, var)?;
        let owner = &mut owners[index];
        if index < loop_start && owner.state != State::Live {
            return Err("Rust guard reinitialization crosses a loop boundary".into());
        }
        let loc = value.loc;
        let statement = |v| Stmt { loc, kind: SK::Expr(v) };
        let (save, read) = self.save("<guard replacement>", *rhs.clone());
        let mut steps = vec![statement(save)];
        steps.extend(owner.cleanup());
        steps.push(statement(expr(loc, value.ty, EK::Assign(dst.clone(), Box::new(read)))));
        steps.push(statement(owner.set_flag(loc, true)));
        owner.state = State::Live;
        Ok(SK::Block(steps))
    }

    pub(super) fn elaborate_drops(&mut self, tree: &mut Stmt) -> Result<()> {
        if self.names.destructors.is_empty() {
            return Ok(());
        }
        // A pending expression can contain a return outside this statement
        // tree. Never let it bypass a guard.
        if !self.control.pending.is_empty() && self.locals.iter().any(|v| self.names.destructors.contains_key(&v.ty)) {
            return Err("Rust destructors with embedded control flow".into());
        }
        self.drop_scope(tree, &mut vec![], 0)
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
                if let Some(path) = self.names.destructors.get(&ty).cloned() {
                    let [(0, value)] = items.as_mut_slice() else {
                        return Err("unsupported Rust guard initialization".into());
                    };
                    if owners.len() >= 128 {
                        return Err("Rust destructor expansion limit".into());
                    }
                    self.transfer_guard(value, owners, loop_start)?;
                    let owner = Owner {
                        var: *var,
                        flag: self.locals.len() as u32,
                        state: State::Live,
                        drop: self.drop_call(*var, loc, ty, &path)?,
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
            SK::Expr(value) if self.names.destructors.contains_key(&value.ty) => {
                stmt.kind = self.replace_guard(value, owners, loop_start)?;
            }
            SK::Expr(value) => self.check_drop_use(value, false, owners)?,
            SK::Empty => {}
            _ => return Err("unsupported control flow with Rust destructors".into()),
        }
        Ok(())
    }
}
