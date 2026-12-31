//! A mapped input is pulled once per pair. Keep the left and right
//! pipelines separate until the loop visits their common ordinal.
use super::{transform::Transform, *};

pub(super) struct Mapped<'a> {
    before: Span,
    left: Vec<Transform<'a>>,
    right: Collection<'a>,
    limits: [Option<Box<Limit>>; 2],
}

// The span of an input before trailing take and skip adapters. A
// backwards pull through take can run callbacks on the discarded
// suffix. Skip can run callbacks on the prefix even going forwards.
struct Limit {
    original: Expr,
    start: Option<Expr>,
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
    // Counts were saved once at construction. Clip in adapter order
    // before pairing the two streams, preserving the original ordinals
    // for any earlier enumerate or zip. Filters have no such fixed span.
    fn zip_limit(
        &mut self,
        stages: &mut Vec<Transform<'a>>,
        span: &mut Span,
        setup: &mut Vec<Stmt>,
    ) -> Result<Option<Box<Limit>>> {
        let Some(first) = stages.iter().position(Transform::filters) else {
            return Ok(None);
        };
        let original = span.len();
        let mut start = None;
        for stage in stages.drain(first..) {
            let (count, skip) = match stage {
                Transform::Take(n) => (n, false),
                Transform::Skip {
                    remaining,
                    repeat: None,
                } => (remaining, true),
                _ => return Err("zip needs one output per input before trailing skip or take".into()),
            };
            if skip && start.is_none() {
                start = Some(if span.reversed {
                    span.hi.clone()
                } else {
                    span.lo.clone()
                });
            }
            self.limit_span(span, count, skip, setup)?;
        }
        Ok(Some(Box::new(Limit { original, start })))
    }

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
        let mut other = if nested {
            self.pair_input(args, setup)?
        } else {
            self.iterator(args, setup, Pairing::Single)?
        };
        let limits = [
            self.zip_limit(stages, span, setup)?,
            self.zip_limit(&mut other.stages, &mut other.span, setup)?,
        ];
        let before = span.clone();
        self.limit_span(span, other.len(), false, setup)?;
        if stages.is_empty() && other.stages.is_empty() {
            return Ok(Some(Pair::Zip(before, Box::new(other))));
        }
        // The mapped path pulls each input through its entire pipeline.
        // Materialize the inner pair at its own ordinal, after any mapper
        // on that input and before callbacks consuming the outer pair.
        other.materialize_pair();
        let left = std::mem::take(stages);
        stages.push(Transform::Zip(Box::new(Mapped {
            before,
            left,
            right: other,
            limits,
        })));
        Ok(None)
    }

    fn zip_item(
        &mut self,
        mut stages: Vec<Transform<'a>>,
        pos: Expr,
        item: Expr,
        iter: &mut Iteration<'_>,
    ) -> Result<(Expr, bool)> {
        if self.prog.types.get(item.ty as usize).is_none() {
            return Err("expected a typed Rust zip input".into());
        }
        if let Some(pair) = stages.pop_if(|s| matches!(s, Transform::Zip(_) | Transform::Pair(_))) {
            // An enumerate following a map only records an ordinal. Check
            // the mapper separately from the private tuple it supplies.
            let (item, pure) = if stages.is_empty() {
                (item, true)
            } else {
                self.zip_item(stages, pos.clone(), item, iter)?
            };
            let (pair, pair_pure) = pair.paired_item(self, pos, item, iter)?;
            return Ok((pair, pure && pair_pure));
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
    ) -> Result<(Expr, bool)> {
        let right_pos = self.right.span.position(self.before.ordinal(pos.clone()));
        let (left, discard_left) = parser.zip_item(self.left, pos, item, iter)?;
        let right = self.right.element(parser, right_pos.clone(), false)?;
        // The right input may have its own rev() before or after an
        // inner zip. Pass the direction in that input's coordinates so
        // the inner zip checks the correct discarded suffix.
        let backwards = iter.reversed != self.before.reversed;
        let mut inner = Iteration {
            setup: iter.setup,
            body: iter.body,
            depth: iter.depth,
            reversed: self.right.span.reversed ^ backwards,
        };
        let (right, discard_right) = parser.zip_item(self.right.stages, right_pos, right, &mut inner)?;
        // A shortened span can hide a call to a mapper even when both
        // sides of the zip have exactly the same length. A forward pull
        // can run skipped callbacks only at the front. For a backwards
        // pull require that neither end has lost any items.
        let [a, b] = self.limits;
        for (limit, pure, span) in [(a, discard_left, &self.before), (b, discard_right, &self.right.span)] {
            if pure {
                continue;
            }
            if let Some(limit) = limit {
                if backwards {
                    parser.zip_bound(limit.original, span.len(), iter.setup)?;
                } else if let Some(start) = limit.start {
                    if span.reversed {
                        parser.zip_bound(start, span.hi.clone(), iter.setup)?;
                    } else {
                        parser.zip_bound(span.lo.clone(), start, iter.setup)?;
                    }
                }
            }
        }
        // Older core versions and non-random-access iterators can pull a
        // final left item before discovering that the right side is empty.
        // next_back can also discard the longer input's suffix. Prove that
        // no observable callback can run on any such unmatched item.
        if !discard_left {
            parser.zip_bound(self.before.len(), self.right.span.len(), iter.setup)?;
        }
        if backwards && !discard_right {
            parser.zip_bound(self.right.span.len(), self.before.len(), iter.setup)?;
        }
        let tuple = if types::is_tuple(parser.prog, right.ty) {
            parser.nested_pair(left, right)?
        } else {
            parser.iterator_pair(left, right)?
        };
        Ok((tuple, discard_left && discard_right))
    }
}
