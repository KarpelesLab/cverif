//! Lexical destruction for directly constructed guards. Every supported
//! guard owns its fields until its binding leaves scope. Reject moves,
//! overwrites and compound owners that would require Rust drop flags.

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

impl Parser<'_, '_> {
    fn check_drop_use(&self, value: &Expr, place: bool) -> Result<()> {
        if self.names.destructors.contains_key(&value.ty)
            && !(place && matches!(value.kind, EK::Local(_) | EK::Deref(_)))
        {
            return Err("unsupported move or temporary of a Rust Drop type".into());
        }
        let place = matches!(value.kind, EK::Member(..) | EK::Addr(_));
        for child in value.children() {
            self.check_drop_use(child, place)?;
        }
        Ok(())
    }

    fn drop_call(&mut self, var: u32, value: &Expr, path: &str) -> Result<Stmt> {
        let loc = value.loc;
        let EK::Load(place) = &value.kind else {
            return Err("expected a direct Rust guard initializer".into());
        };
        let EK::Compound { items, .. } = &place.kind else {
            return Err("unsupported move of a Rust guard".into());
        };
        for (_, field) in items {
            self.check_drop_use(field, false)?;
        }
        let local = expr(loc, value.ty, EK::Local(var));
        let receiver = self.borrow(expr(loc, value.ty, EK::Load(Box::new(local))))?;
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

    fn drop_scope(&mut self, stmt: &mut Stmt, live: &mut Vec<Stmt>, loop_start: usize) -> Result<()> {
        let loc = stmt.loc;
        match &mut stmt.kind {
            SK::Block(body) => {
                let start = live.len();
                for s in body.iter_mut() {
                    self.drop_scope(s, live, loop_start)?;
                }
                body.extend(live.drain(start..).rev());
            }
            SK::Init { var, items, .. } => {
                let ty = self.locals[*var as usize].ty;
                if let Some(path) = self.names.destructors.get(&ty).cloned() {
                    let [(0, value)] = items.as_slice() else {
                        return Err("unsupported Rust guard initialization".into());
                    };
                    if live.len() >= 128 {
                        return Err("Rust destructor expansion limit".into());
                    }
                    live.push(self.drop_call(*var, value, &path)?);
                } else {
                    for (_, value) in items {
                        self.check_drop_use(value, false)?;
                    }
                }
            }
            SK::If(test, yes, no) => {
                self.check_drop_use(test, false)?;
                self.drop_scope(yes, live, loop_start)?;
                if let Some(no) = no {
                    self.drop_scope(no, live, loop_start)?;
                }
            }
            SK::While(test, body) => {
                self.check_drop_use(test, false)?;
                self.drop_scope(body, live, live.len())?;
            }
            SK::For(None, Some(test), Some(step), body) => {
                self.check_drop_use(test, false)?;
                self.check_drop_use(step, false)?;
                self.drop_scope(body, live, live.len())?;
            }
            SK::Return(value) => {
                if let Some(value) = value {
                    self.check_drop_use(value, false)?;
                }
                if !live.is_empty() {
                    // Evaluate and preserve the return value before the
                    // destructors can change anything it reads.
                    let mut exit = Vec::new();
                    let result = value.take().map(|v| {
                        let (save, read) = self.save("<return>", v);
                        exit.push(Stmt {
                            loc,
                            kind: SK::Expr(save),
                        });
                        read
                    });
                    exit.extend(live.iter().rev().cloned());
                    exit.push(Stmt {
                        loc,
                        kind: SK::Return(result),
                    });
                    stmt.kind = SK::Block(exit);
                }
            }
            SK::Continue | SK::Break => {
                if live.len() > loop_start {
                    let mut exit: Vec<_> = live[loop_start..].iter().rev().cloned().collect();
                    exit.push(stmt.clone());
                    stmt.kind = SK::Block(exit);
                }
            }
            SK::Expr(value) => self.check_drop_use(value, false)?,
            SK::Empty => {}
            _ => return Err("unsupported control flow with Rust destructors".into()),
        }
        Ok(())
    }
}
