//! Array and slice iteration in for loops.

use super::expr::expr;
use super::*;

fn offset(a: Expr, op: BinOp, b: Expr) -> Expr {
    expr(a.loc, UINT, EK::Bin(op, Box::new(a), Box::new(b)))
}

/// The indices still visited by the iterator, in either direction. The
/// bounds are half open, so even an empty reversed iterator is representable.
#[derive(Clone)]
struct Span {
    lo: Expr,
    hi: Expr,
    reversed: bool,
}

impl Span {
    fn len(&self) -> Expr {
        offset(self.hi.clone(), BinOp::Sub, self.lo.clone())
    }

    // Called only in the loop body where the span is nonempty.
    fn reverse_index(&self, index: Expr) -> Expr {
        let one = expr(index.loc, UINT, EK::Const(1));
        offset(offset(self.hi.clone(), BinOp::Sub, one), BinOp::Sub, index)
    }

    fn position(&self, step: Expr) -> Expr {
        if self.reversed {
            self.reverse_index(step)
        } else {
            offset(self.lo.clone(), BinOp::Add, step)
        }
    }

    fn ordinal(&self, position: Expr) -> Expr {
        if self.reversed {
            self.reverse_index(position)
        } else {
            offset(position, BinOp::Sub, self.lo.clone())
        }
    }
}

pub(super) struct Collection {
    source: Expr,
    refs: bool,
    span: Span,
    // The numbering is fixed at enumerate(), before subsequent adapters.
    numbered: Option<Span>,
}

impl Collection {
    pub(super) fn len(&self) -> Expr {
        self.span.len()
    }

    pub(super) fn item(self, parser: &mut Parser<'_, '_>, step: Expr) -> Result<(Expr, Option<Expr>)> {
        let position = self.span.position(step);
        let ordinal = self.numbered.map(|span| span.ordinal(position.clone()));
        let item = parser.index(self.source, position)?;
        Ok((if self.refs { parser.borrow(item)? } else { item }, ordinal))
    }
}

impl<'a> Parser<'_, 'a> {
    fn iter_binding(&mut self, setup: &mut Vec<Stmt>, name: &str, value: Expr) -> Expr {
        let (loc, ty) = (value.loc, value.ty);
        let place = expr(loc, ty, EK::Local(self.locals.len() as u32));
        setup.push(Stmt {
            loc,
            kind: self.binding(name, value),
        });
        expr(loc, ty, EK::Load(Box::new(place)))
    }

    /// Evaluate the source and every adapter argument once, in order,
    /// before introducing either of the loop's pattern bindings.
    pub(super) fn iterator(
        &mut self,
        mut src: Cursor<'a>,
        enumerate: bool,
        by_ref: bool,
        setup: &mut Vec<Stmt>,
    ) -> Result<Collection> {
        let mut suffix = src;
        while !suffix.t.is_empty() {
            if let [dot, name, open, ..] = suffix.t
                && dot.text == "."
                && open.text == "("
                && matches!(name.text, "iter" | "iter_mut" | "into_iter" | "bytes")
            {
                break;
            }
            match suffix.peek() {
                "(" | "[" => {
                    suffix.group(suffix.peek())?;
                }
                _ => {
                    suffix.next()?;
                }
            }
        }
        src.t = &src.t[..src.t.len() - suffix.t.len()];
        let mut value = self.value(&mut src, None)?;
        src.done()?;
        let mut refs = memory::fixed(self.prog, value.ty).is_none();
        if suffix.eat(".") {
            let name = suffix.ident()?;
            self.check_memory_method(name)?;
            suffix.group("(")?.done()?;
            match name {
                "bytes" if memory::is_str(self.prog, value.ty) => {
                    value = self.as_slice_value(value)?;
                    refs = false;
                }
                "iter" | "iter_mut" if !refs => {
                    value = self.borrow(value)?;
                    refs = true;
                }
                "iter" | "iter_mut" | "into_iter" if refs => {}
                // Array method syntax changed meaning in the 2021 edition.
                "into_iter" => return Err("edition-dependent array into_iter()".into()),
                _ => return Err(format!("unsupported iterator source '{name}'")),
            }
        }
        if !self.is_array(value.ty) {
            return Err("expected an array, slice or integer range".into());
        }
        let source = self.iter_binding(setup, "<iterator>", value);
        let (base, hi) = self.array_parts(source.clone())?;
        let lo = expr(source.loc, UINT, EK::Const(0));
        let mut span = Span {
            lo,
            hi,
            reversed: false,
        };
        let mut numbered = None;
        let mut count = 0;
        while suffix.eat(".") {
            count += 1;
            if count > 64 {
                return Err("iterator adapter limit".into());
            }
            let name = suffix.ident()?;
            let mut args = suffix.group("(")?;
            match name {
                "rev" => span.reversed = !span.reversed,
                "enumerate" if numbered.is_none() => numbered = Some(span.clone()),
                "copied" | "cloned" if refs && numbered.is_none() => {
                    if name == "cloned" {
                        self.check_clone(self.prog.pointee(base.ty).unwrap())?;
                    }
                    refs = false;
                }
                "skip" | "take" => {
                    let n = self.value(&mut args, Some(UINT))?;
                    args.eat(",");
                    let n = self.iter_binding(setup, "<iterator count>", n);
                    // Clip before adding the count to an index. In particular
                    // skip(usize::MAX) always yields the empty span.
                    let len = span.len();
                    let within = self.binary("<=", n.clone(), len.clone())?;
                    let n = expr(n.loc, UINT, EK::Cond(Box::new(within), Box::new(n), Box::new(len)));
                    let edge = if span.reversed {
                        offset(span.hi.clone(), BinOp::Sub, n)
                    } else {
                        offset(span.lo.clone(), BinOp::Add, n)
                    };
                    let edge = self.iter_binding(setup, "<iterator bound>", edge);
                    if (name == "skip") != span.reversed {
                        span.lo = edge;
                    } else {
                        span.hi = edge;
                    }
                }
                _ => return Err(format!("unsupported Rust iterator adapter '{name}'")),
            }
            args.done()?;
        }
        suffix.done()?;
        if enumerate != numbered.is_some() {
            return Err("expected a pair binding for enumerate()".into());
        }
        if by_ref && !refs {
            return Err("expected a reference item in Rust loop".into());
        }
        Ok(Collection {
            source,
            refs: refs && !by_ref,
            span,
            numbered,
        })
    }
}
