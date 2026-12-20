//! Rust evaluates operands from left to right. In the shared expression IR
//! only a comma, a conditional or a logical operation guarantees a sequence
//! point between operands. Give the earlier value a private local whenever
//! either side could affect the other.

use super::{expr::expr, *};

fn then(first: Expr, last: Expr) -> Expr {
    expr(first.loc, last.ty, EK::Comma(Box::new(first), Box::new(last)))
}

impl Parser<'_, '_> {
    pub(super) fn effects(&self, x: &Expr) -> bool {
        match &x.kind {
            EK::Assign(..) | EK::AssignOp(..) | EK::Compound { .. } | EK::Call(..) | EK::Asm(_) => true,
            EK::Deref(_) if self.prog.is_volatile(x.ty) => true,
            EK::Local(id) => self.control.pending.binary_search_by_key(id, |(k, _)| *k).is_ok(),
            _ => x.children().into_iter().any(|child| self.effects(child)),
        }
    }

    /// Read the first operand before evaluating the second, including
    /// comparisons that are represented with their operands exchanged.
    pub(super) fn ordered(&mut self, left: Expr, right: Expr, op: impl FnOnce(Expr, Expr) -> Expr) -> Expr {
        // An inferred arithmetic subtree will be rebuilt by resolve once
        // its result type is known. Never allocate an untyped temporary.
        if infer::untyped(left.ty)
            || matches!(left.kind, EK::Const(_) | EK::Prev)
            || matches!(right.kind, EK::Const(_))
            || !(self.effects(&left) || self.effects(&right))
        {
            return op(left, right);
        }
        let (save, read) = self.save("<left operand>", left);
        then(save, op(read, right))
    }

    pub(super) fn offset(&mut self, loc: Loc, base: Expr, index: Expr, stride: u32) -> Expr {
        self.ordered(base, index, |base, index| {
            expr(loc, base.ty, EK::PtrAdd(Box::new(base), Box::new(index), stride))
        })
    }

    /// A call starts after evaluating every argument. Sequence the
    /// receiver and arguments except the last nonconstant one, which
    /// can remain in place even when followed by literal arguments.
    pub(super) fn ordered_call(&mut self, loc: Loc, ret: TypeId, ptr: Expr, args: Vec<Expr>) -> Expr {
        let call = |args| expr(loc, ret, EK::Call(Box::new(ptr), args));
        if args.len() < 2 || !args.iter().any(|x| self.effects(x)) {
            return call(args);
        }
        let last = args.iter().rposition(|x| !matches!(x.kind, EK::Const(_)));
        let mut saves = Vec::new();
        let mut values = Vec::with_capacity(args.len());
        for (i, x) in args.into_iter().enumerate() {
            if Some(i) == last || matches!(x.kind, EK::Const(_) | EK::Prev) {
                values.push(x);
            } else {
                let (save, read) = self.save("<argument>", x);
                saves.push(save);
                values.push(read);
            }
        }
        saves
            .into_iter()
            .rev()
            .fold(call(values), |last, first| then(first, last))
    }

    /// The executor visits compound initializer items in source order,
    /// but represents an aggregate value by its storage address. Snapshot
    /// it before a later item can change the original object.
    pub(super) fn snapshot_fields(&mut self, items: &mut [(u32, Expr)]) {
        let mut later_effect = false;
        for (_, value) in items.iter_mut().rev() {
            if later_effect && matches!(self.prog.ty(value.ty), Type::Record(_)) {
                *value = self.save("<field>", value.clone()).0;
            }
            later_effect |= self.effects(value);
        }
    }
}
