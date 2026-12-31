//! A mapped input is pulled once per pair. Keep the left and right
//! pipelines separate until the loop visits their common ordinal.
use super::{transform::Transform, *};

pub(super) struct Mapped<'a> {
    before: Span,
    left: Vec<Transform<'a>>,
    right: Collection<'a>,
}

// A Zip can run a callback even for a discarded item. Only ignore an
// extra invocation if it cannot write captured state, panic or perform
// observable I/O. Assignments to the callback's own argument slots and
// private temporaries are part of evaluating even a simple |&x| x + 1.
fn discardable(parser: &Parser<'_, '_>, first: u32, x: &Expr) -> bool {
    match &x.kind {
        EK::Local(_) => return !parser.effects(x),
        EK::Const(_) | EK::FConst(_) => return true,
        EK::Assign(place, _) if matches!(place.kind, EK::Local(id) if id >= first) => {}
        EK::Deref(p) if memory::is_ref(parser.prog, p.ty) && !parser.prog.is_volatile(x.ty) => {}
        EK::Load(_)
        | EK::Cast(_)
        | EK::Comma(..)
        | EK::BitNot(_)
        | EK::LogNot(_)
        | EK::Cond(..)
        | EK::LogAnd(..)
        | EK::LogOr(..) => {}
        // With overflow checks, arithmetic that can panic uses a builtin.
        // Division, shifts and bounds checks can fail in the IR itself.
        EK::Bin(
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::And
            | BinOp::Or
            | BinOp::Xor
            | BinOp::Eq
            | BinOp::Ne
            | BinOp::Lt
            | BinOp::Le,
            _,
            _,
        ) => {}
        _ => return false,
    }
    x.children().into_iter().all(|child| discardable(parser, first, child))
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn zip_input(
        &mut self,
        mut args: Cursor<'a>,
        setup: &mut Vec<Stmt>,
        span: &mut Span,
        stages: &mut Vec<Transform<'a>>,
        nested: bool,
    ) -> Result<Option<Pair<'a>>> {
        if let [rest @ .., comma] = args.t
            && comma.text == ","
        {
            args.t = rest;
        }
        let other = if nested {
            self.pair_input(args, setup)?
        } else {
            self.iterator(args, setup, Pairing::Single)?
        };
        // Nested pairing relies on the inner span alone. In particular,
        // never discard effects from an unmatched input to the inner zip.
        if other.pair.is_some() && !(stages.is_empty() && other.stages.is_empty())
            || other
                .stages
                .iter()
                .any(|s| matches!(s, Transform::Pair(_) | Transform::Zip(_)))
        {
            return Err("unsupported callback in a nested Rust zip input".into());
        }
        // Both streams must produce exactly one item for each ordinal.
        if stages.iter().chain(&other.stages).any(Transform::filters) {
            return Err("zip needs one output per input before pairing".into());
        }
        let before = span.clone();
        self.limit_span(span, other.len(), false, setup)?;
        if stages.is_empty() && other.stages.is_empty() {
            return Ok(Some(Pair::Zip(before, Box::new(other))));
        }
        let left = std::mem::take(stages);
        stages.push(Transform::Zip(Box::new(Mapped {
            before,
            left,
            right: other,
        })));
        Ok(None)
    }

    fn zip_item(
        &mut self,
        stages: Vec<Transform<'a>>,
        pos: Expr,
        item: Expr,
        iter: &mut Iteration<'_>,
    ) -> Result<(Expr, bool)> {
        if self.prog.types.get(item.ty as usize).is_none() {
            return Err("expected a typed Rust zip input".into());
        }
        // Save even a copied left operand before invoking a right mapper.
        let item = self.iter_binding(iter.body, "<zip input>", item);
        if stages.is_empty() {
            return Ok((item, true));
        }
        let first = self.locals.len() as u32;
        let start = iter.body.len();
        let copied = matches!(stages.last(), Some(Transform::Copy(_)));
        let item = self.apply_transforms(stages, pos, item, iter)?;
        let pure = iter.body[start..].iter().all(|s| match &s.kind {
            SK::Init { items, .. } => items.iter().all(|(_, x)| discardable(self, first, x)),
            SK::Expr(x) => discardable(self, first, x),
            _ => false,
        });
        // A trailing copied() or cloned() still has a pending load.
        let item = if copied {
            self.iter_binding(iter.body, "<zip copy>", item)
        } else {
            item
        };
        Ok((item, pure))
    }

    fn zip_bound(&mut self, shorter: Expr, longer: Expr, setup: &mut Vec<Stmt>) -> Result<()> {
        let loc = shorter.loc;
        let fits = self.binary("<=", shorter, longer)?;
        let guard = self.builtin("__builtin_rust.zip_bound".into(), VOID, vec![fits]);
        setup.push(Stmt {
            loc,
            kind: SK::Expr(guard),
        });
        Ok(())
    }
}

impl<'a> Mapped<'a> {
    pub(super) fn tuple(
        self,
        parser: &mut Parser<'_, 'a>,
        pos: Expr,
        item: Expr,
        iter: &mut Iteration<'_>,
    ) -> Result<Expr> {
        let right_pos = self.right.span.position(self.before.ordinal(pos.clone()));
        let (left, discard_left) = parser.zip_item(self.left, pos, item, iter)?;
        let right = self.right.element(parser, right_pos.clone(), false)?;
        let (right, discard_right) = parser.zip_item(self.right.stages, right_pos, right, iter)?;
        // Older core versions and non-random-access iterators can pull a
        // final left item before discovering that the right side is empty.
        // next_back can also discard the longer input's suffix. Prove that
        // no observable callback can run on any such unmatched item.
        if !discard_left {
            parser.zip_bound(self.before.len(), self.right.span.len(), iter.setup)?;
        }
        if iter.reversed != self.before.reversed && !discard_right {
            parser.zip_bound(self.right.span.len(), self.before.len(), iter.setup)?;
        }
        parser.iterator_pair(left, right)
    }
}
