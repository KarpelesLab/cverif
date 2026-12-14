//! Native Rust word-pair arguments and results. Only accept the concrete
//! scalar layouts modeled here. The execution IR keeps its own logical
//! fields (payload, tag) independently of the register order (tag, payload).
use super::*;

pub(crate) fn pair(p: &Program, ty: TypeId) -> bool {
    matches!(option::payload(p, ty), Some(UINT | INT))
}

pub(super) fn signature_type(
    c: &mut Cursor<'_>,
    prog: &mut Program,
    names: &Names,
    module: &str,
    c_abi: bool,
) -> Result<TypeId> {
    if c.peek() == "Option" && c.t.get(1).is_some_and(|t| t.text == "<") {
        let name = c.ident()?;
        if c_abi || names.may_be_pattern(module, name) || names.option_shadows.contains(&modules::join(module, name)) {
            return Err("expected an unshadowed native Rust Option".into());
        }
        c.expect("<")?;
        let inner = c.scalar_type(names, module)?;
        c.expect(">")?;
        let ty = option::option_type(prog, inner)?;
        if !pair(prog, ty) {
            return Err("unsupported Rust Option calling convention".into());
        }
        return Ok(ty);
    }
    c.ty(prog, names, module)
}

impl Parser<'_, '_> {
    /// A let-initializer ending in ? evaluates its operand once. Its
    /// unsuccessful path returns from the enclosing function immediately.
    pub(super) fn propagate(&mut self, name: &str, want: Option<TypeId>, value: Expr) -> Result<SK> {
        let loc = value.loc;
        let inner = option::payload(self.prog, self.ret).ok_or("expected an Option return type for ?")?;
        let (save, payload, present) = self.unpack(value)?;
        let failure = self.make_option(loc, inner, None)?;
        let missing = Self::boolean(loc, EK::LogNot(Box::new(present)));
        let exit = Stmt {
            loc,
            kind: SK::Return(Some(failure)),
        };
        let mut stmts = vec![
            Stmt {
                loc,
                kind: SK::Expr(save),
            },
            Stmt {
                loc,
                kind: SK::If(missing, Box::new(exit), None),
            },
        ];
        if name != "_" {
            let ty = want.unwrap_or(payload.ty);
            let payload = self.resolve(payload, ty)?;
            stmts.push(Stmt {
                loc,
                kind: self.binding(name, payload),
            });
        }
        Ok(SK::Block(stmts))
    }
}
