//! Local futures and the logical value returned from polling. These
//! records never describe the representation of a Rust ABI argument.

use super::block_expr::sequence;
use super::expr::{INFER_POLL, expr};
use super::*;

#[derive(Default)]
pub(super) struct State {
    pub polls: HashMap<TypeId, TypeId>,
}

impl<'a> Parser<'_, 'a> {
    fn poll_type(&mut self, inner: TypeId) -> Result<TypeId> {
        self.core_paths = true;
        if let Some((&ty, _)) = self.futures.polls.iter().find(|(_, v)| **v == inner) {
            return Ok(ty);
        }
        if !tagged::unit(self.prog, inner)
            && (self.prog.types.get(inner as usize).is_none() || !self.prog.is_scalar(inner))
        {
            return Err("unsupported Rust Poll payload".into());
        }
        let ty = tagged::layout(self.prog, "<Rust Poll>", inner, "ready")?;
        self.futures.polls.insert(ty, inner);
        Ok(ty)
    }

    pub(super) fn poll_annotation(&mut self, c: &mut Cursor<'a>) -> Result<TypeId> {
        let inner = c
            .type_argument(self.prog, &self.names, self.module, false)?
            .ok_or("expected Rust Poll payload type")?;
        self.poll_type(inner)
    }

    pub(super) fn poll_value(&mut self, loc: Loc, inner: TypeId, value: Option<Expr>) -> Result<Expr> {
        let ty = self.poll_type(inner)?;
        let flag = expr(loc, BOOL, EK::Const(u64::from(value.is_some())));
        let value = value.unwrap_or_else(|| self.absent_payload(loc, inner));
        if tagged::unit(self.prog, inner) {
            return Ok(self.aggregate(loc, ty, vec![(0, sequence(value, flag))]));
        }
        let width = self.prog.size_of(inner).ok_or("unsized Rust Poll payload")?;
        Ok(self.aggregate(loc, ty, vec![(0, value), (width, flag)]))
    }

    pub(super) fn poll_constructor(&mut self, loc: Loc, ready: bool, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        if !ready {
            return Ok(expr(loc, INFER_POLL, EK::Const(0)));
        }
        let mut args = c.group("(")?;
        let x = self.parse_expr(&mut args, 1, depth + 1)?;
        args.eat(",");
        args.done()?;
        if infer::untyped(x.ty) {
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
