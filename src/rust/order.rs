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

#[cfg(test)]
mod tests {
    use crate::image::Image;
    use crate::verify::{Status, verify};

    /// One body, as the function of a C source and as a Rust function, against
    /// machine code. The body is written in C, where the shapes that C leaves
    /// open can be written down as they are.
    fn both(src: &str, code: &[u16]) -> (Status, Status) {
        let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        let image = Image::from_raw(&bytes, 0x1000, "00001000 T f\n").unwrap();
        let c = crate::c::parse_text("order.c", src, &Default::default()).unwrap();
        let mut rust = c.clone();
        let id = rust.funcs.iter().position(|f| &*f.name == "f").unwrap() as u32;
        rust.rust.insert(id, Default::default());
        let status = |p| verify(p, &image, &Default::default()).funcs.remove(0).status;
        (status(&c), status(&rust))
    }

    /// The executor that runs C runs the bodies of Rust functions. What C
    /// leaves open is closed in Rust: an order of evaluation that a C
    /// compiler may choose is a difference there, and two stores that C
    /// does not sequence may be to one object.
    #[test]
    fn a_rust_body_has_one_order_and_two_of_its_stores_may_meet() {
        const BX_LR: u16 = 0x4770;
        // Each body with the machine code of the usual order, and with one
        // that only C allows.
        let cases: [(&str, [u16; 5], [u16; 5]); 4] = [
            // Undefined in C where p == q, so a C compiler may store the two
            // in either order. Rust has no such expression, and nothing is
            // assumed for it: the increment is stored first.
            (
                "void f(unsigned *p, unsigned *q) { *p = (*q)++; }",
                // ldr r2,[r1]; adds r3,r2,#1; str r3,[r1]; str r2,[r0]
                [0x680a, 0x1c53, 0x600b, 0x6002, BX_LR],
                // ldr r2,[r1]; str r2,[r0]; adds r3,r2,#1; str r3,[r1]
                [0x680a, 0x6002, 0x1c53, 0x600b, BX_LR],
            ),
            // Two operands that each read a device register.
            (
                "unsigned f(volatile unsigned *p) { return p[0] ^ p[1]; }",
                // ldr r1,[r0]; ldr r0,[r0,#4]; eors r0,r1; nop
                [0x6801, 0x6840, 0x4048, BX_LR, 0xbf00],
                // ldr r1,[r0,#4]; ldr r0,[r0]; eors r0,r1; nop
                [0x6841, 0x6800, 0x4048, BX_LR, 0xbf00],
            ),
            // The two sides of an assignment: the value, then the place.
            (
                "void f(volatile unsigned *volatile *pp, volatile unsigned *q) { **pp = *q; }",
                // ldr r1,[r1]; ldr r0,[r0]; str r1,[r0]
                [0x6809, 0x6800, 0x6001, BX_LR, 0xbf00],
                // ldr r0,[r0]; ldr r1,[r1]; str r1,[r0]
                [0x6800, 0x6809, 0x6001, BX_LR, 0xbf00],
            ),
            // `a op= b`: the old value, then `b` (`rust::stmt` has `b`
            // evaluated before the assignment where the order shows).
            (
                "void f(volatile unsigned *p, volatile unsigned *q) { *p += *q; }",
                // ldr r2,[r0]; ldr r3,[r1]; adds r2,r2,r3; str r2,[r0]
                [0x6802, 0x680b, 0x18d2, 0x6002, BX_LR],
                // ldr r3,[r1]; ldr r2,[r0]; adds r2,r2,r3; str r2,[r0]
                [0x680b, 0x6802, 0x18d2, 0x6002, BX_LR],
            ),
        ];
        let mut found = Vec::new();
        for (src, usual, other) in cases {
            assert_eq!(both(src, &usual), (Status::Proved, Status::Proved), "{src}");
            let (c, rust) = both(src, &other);
            assert_eq!(c, Status::Proved, "{src}");
            found.push((src, matches!(rust, Status::Mismatch(_))));
        }
        assert!(found.iter().all(|(_, differs)| *differs), "{found:#?}");
    }
}
