//! Inherent methods keep their enclosing module for name resolution and
//! use the defining type's full path as their associated-item namespace.
use super::*;

pub(super) fn collect(krate: &mut Crate<'_>) -> Result<()> {
    let mut methods = Vec::new();
    for d in &krate.decls {
        let mut head = d.head;
        let Some(mut body) = d.body else { continue };
        let is_trait = head.peek() == "trait";
        head.eat("unsafe");
        if !is_trait && !head.eat("impl") {
            continue;
        }
        if is_trait || head.t.iter().any(|t| t.text == "for") {
            for pair in body.t.windows(2) {
                if pair[0].text == "fn" {
                    let name = pair[1].text;
                    if name == "drop" && !is_trait {
                        return Err("Rust destructor requires drop elaboration".into());
                    }
                    krate.names.trait_methods.insert(name.into());
                }
            }
            continue;
        }
        if d.export.unsupported.is_some() {
            continue;
        }
        let Ok(owner) = head.scalar_type(&krate.names, &d.module) else {
            continue;
        };
        if !head.t.is_empty() || !krate.names.types.paths.contains_key(&owner) {
            continue;
        }
        while !body.t.is_empty() {
            let export = body.attributes(&d.module, &mut krate.name)?;
            let loc = body.loc();
            if body.eat("pub") && body.peek() == "(" {
                body.group("(")?;
            }
            let (head, block) = body.item()?;
            if head.t.iter().any(|t| t.text == "fn") {
                methods.push(Decl {
                    owner: Some(owner),
                    module: d.module.clone(),
                    head,
                    body: block,
                    loc,
                    export,
                });
            }
        }
    }
    krate.decls.extend(methods);
    Ok(())
}

impl Names {
    pub fn item_path(&self, owner: Option<TypeId>, module: &str, name: &str) -> String {
        let base = owner.map_or(module, |ty| &self.types.paths[&ty]);
        modules::join(base, name)
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn direct_call(
        &mut self,
        loc: Loc,
        path: &str,
        receiver: Option<Expr>,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let &(id, ref ft) = self
            .functions
            .get(path)
            .ok_or_else(|| format!("unknown Rust name '{path}'"))?;
        let f = &self.prog.funcs[id as usize];
        if f.unsupported.is_some() || f.name.starts_with("__builtin_") {
            return Err(format!("unsupported Rust callee '{path}'"));
        }
        let ft = ft.clone();
        let mut values = Vec::new();
        if let Some(x) = receiver {
            if f.locals.first().is_none_or(|l| &*l.name != "self") {
                return Err(format!("'{path}' is not a Rust method"));
            }
            let ty = ft.params[0];
            let value = if x.ty != ty && memory::is_ref(self.prog, ty) {
                self.borrow(x)?
            } else {
                x
            };
            values.push(self.resolve(value, ty)?);
        }
        for (i, &ty) in ft.params[values.len()..].iter().enumerate() {
            if i > 0 {
                args.expect(",")?;
            }
            let x = self.parse_expr(&mut args, 1, depth + 1)?;
            values.push(self.resolve(x, ty)?);
        }
        args.eat(",");
        args.done()?;
        Ok(self.call(loc, id, ft, values))
    }
}
