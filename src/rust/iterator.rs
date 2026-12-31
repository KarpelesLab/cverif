//! Iteration over arrays, slices, ranges and strings.

mod chars;
mod copy;
mod groups;
mod nested;
pub(super) use nested::Ranges;
mod range;
mod search;
mod terminal;
mod transform;
mod try_fold;
mod zip;

use super::expr::expr;
use super::*;

fn array_source_method(name: &str, open: &str) -> bool {
    (open == "(" && (matches!(name, "iter" | "iter_mut" | "into_iter") || groups::Kind::parse(name).is_some()))
        || (name == "array_windows" && open == "::")
}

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
    // Each step_by starts a fresh range of ordinals. Keep the previous
    // one so reversing or trimming either side still selects the right
    // items, and consecutive strides need never be multiplied together.
    prior: Option<Box<(Span, Expr)>>,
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
        let pos = if self.reversed {
            self.reverse_index(step)
        } else {
            offset(self.lo.clone(), BinOp::Add, step)
        };
        if let Some((prior, stride)) = self.prior.as_deref() {
            prior.position(offset(pos, BinOp::Mul, stride.clone()))
        } else {
            pos
        }
    }

    fn ordinal(&self, position: Expr) -> Expr {
        let position = if let Some((prior, stride)) = self.prior.as_deref() {
            offset(prior.ordinal(position), BinOp::Div, stride.clone())
        } else {
            position
        };
        if self.reversed {
            self.reverse_index(position)
        } else {
            offset(position, BinOp::Sub, self.lo.clone())
        }
    }
}

pub(super) struct Collection<'a> {
    source: Expr,
    item: Item,
    span: Span,
    pair: Option<Pair<'a>>,
    stages: Vec<transform::Transform<'a>>,
}

struct Iteration<'s> {
    setup: &'s mut Vec<Stmt>,
    body: &'s mut Vec<Stmt>,
    depth: usize,
    reversed: bool,
}

enum Item {
    Value,
    Range(TypeId),
    Reference,
    // A slice method passes the element's actual address to its callback.
    SliceElement,
    Slice(groups::Kind, Expr),
}

// A zip may take a single zip or enumerate on its right. The innermost
// input is a stream of single items, so parsing cannot recurse further.
#[derive(Clone, Copy, PartialEq)]
enum Pairing {
    Single,
    Flat,
    Nested,
}

// Fix the mapping at the adapter, before a subsequent skip, take or rev.
// When a filter can discard items, use a counter at that point instead.
enum Pair<'a> {
    Enumerate(Span),
    Counted(Expr),
    Zip(Span, Box<Collection<'a>>),
}

impl Pair<'_> {
    /// Build a private tuple only when a callback or binding consumes
    /// the pair as one value. Direct for-loop destructuring uses fields.
    fn tuple(&self, parser: &mut Parser<'_, '_>, pos: Expr, item: Expr) -> Result<Expr> {
        let (left, right) = match self {
            Self::Enumerate(before) => (before.ordinal(pos), item),
            Self::Counted(index) => (index.clone(), item),
            Self::Zip(before, right) => {
                let other = right.span.position(before.ordinal(pos));
                let value = right.element(parser, other.clone(), false)?;
                if let Some(pair) = &right.pair {
                    let inner = pair.tuple(parser, other, value)?;
                    return parser.nested_pair(item, inner);
                }
                (item, value)
            }
        };
        parser.iterator_pair(left, right)
    }
}

// A lookup (including one after filter_map) and the inner pair of a
// nested zip each require two scalar fields.
fn scalar_pair(prog: &Program, ty: TypeId) -> bool {
    let Some(Type::Record(id)) = prog.types.get(ty as usize) else {
        return false;
    };
    let fields = &prog.records[*id as usize].fields;
    types::is_tuple(prog, ty) && fields.len() == 2 && fields.iter().all(|field| prog.is_scalar(field.ty))
}

impl Parser<'_, '_> {
    fn nested_pair(&mut self, left: Expr, right: Expr) -> Result<Expr> {
        if self.prog.types.get(left.ty as usize).is_none()
            || !self.prog.is_scalar(left.ty)
            || !scalar_pair(self.prog, right.ty)
        {
            return Err("expected a scalar and a pair for a nested Rust zip".into());
        }
        self.tuple(left.loc, vec![left, right])
    }

    fn iterator_pair(&mut self, left: Expr, right: Expr) -> Result<Expr> {
        if [&left, &right]
            .iter()
            .any(|f| self.prog.types.get(f.ty as usize).is_none() || !self.prog.is_scalar(f.ty))
        {
            return Err("expected scalar Rust iterator pair fields".into());
        }
        self.tuple(left.loc, vec![left, right])
    }
}

impl<'a> Collection<'a> {
    pub(super) fn len(&self) -> Expr {
        self.span.len()
    }

    fn element(&self, parser: &mut Parser<'_, '_>, index: Expr, by_ref: bool) -> Result<Expr> {
        if by_ref && !matches!(self.item, Item::Reference) {
            return Err("expected a reference item in Rust loop".into());
        }
        if let Item::Range(ty) = self.item {
            return Ok(range::element(self.source.clone(), index, ty));
        }
        if let Item::Slice(kind, width) = &self.item {
            return kind.view(parser, self.source.clone(), index, width.clone());
        }
        let item = parser.index(self.source.clone(), index)?;
        if matches!(self.item, Item::Reference | Item::SliceElement) && !by_ref {
            parser.borrow(item)
        } else {
            Ok(item)
        }
    }

    fn materialize_pair(&mut self) {
        if let Some(pair) = self.pair.take() {
            self.stages.push(transform::Transform::Pair(Box::new(pair)));
        }
    }

    pub(super) fn items(
        mut self,
        parser: &mut Parser<'_, 'a>,
        step: Expr,
        (first, last): (Option<bool>, bool),
        setup: &mut Vec<Stmt>,
        body: &mut Vec<Stmt>,
        depth: usize,
    ) -> Result<(Option<Expr>, Expr)> {
        let pos = self.span.position(step);
        if first.is_none() {
            self.materialize_pair();
        }
        let ordinal = match (&self.pair, first) {
            (None, _) => None,
            (Some(Pair::Enumerate(before)), Some(false)) => Some(before.ordinal(pos.clone())),
            (Some(Pair::Counted(index)), Some(false)) => Some(index.clone()),
            (Some(Pair::Zip(before, right)), Some(first)) => {
                let other = right.span.position(before.ordinal(pos.clone()));
                let left = self.element(parser, pos, first)?;
                let item = right.element(parser, other.clone(), last)?;
                let item = match &right.pair {
                    Some(pair) => pair.tuple(parser, other, item)?,
                    None => item,
                };
                return Ok((Some(left), item));
            }
            _ => return Err("loop binding does not match Rust iterator items".into()),
        };
        let item = if self.stages.is_empty() {
            self.element(parser, pos, last)?
        } else {
            let item = self.element(parser, pos.clone(), false)?;
            let mut iter = Iteration {
                setup,
                body,
                depth,
                reversed: self.span.reversed,
            };
            let item = parser.apply_transforms(self.stages, pos, item, &mut iter)?;
            if let Some(first) = first
                && ordinal.is_none()
            {
                if !types::is_tuple(parser.prog, item.ty) {
                    return Err("expected a pair from the Rust iterator callback".into());
                }
                let left = parser.field(item.clone(), "0")?;
                let right = parser.field(item, "1")?;
                return Ok((
                    Some(if first { parser.copy_item(left, false)? } else { left }),
                    if last { parser.copy_item(right, false)? } else { right },
                ));
            }
            if last { parser.copy_item(item, false)? } else { item }
        };
        if ordinal.is_none() && first.is_some() {
            return Err("expected a Rust iterator pair".into());
        }
        Ok((ordinal, item))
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

    /// Clip before adding the count to an index. In particular
    /// skip(usize::MAX) always yields the empty span.
    fn limit_span(&mut self, span: &mut Span, n: Expr, skip: bool, setup: &mut Vec<Stmt>) -> Result<()> {
        let len = span.len();
        let within = self.binary("<=", n.clone(), len.clone())?;
        let n = expr(n.loc, UINT, EK::Cond(Box::new(within), Box::new(n), Box::new(len)));
        let edge = if span.reversed {
            offset(span.hi.clone(), BinOp::Sub, n)
        } else {
            offset(span.lo.clone(), BinOp::Add, n)
        };
        let edge = self.iter_binding(setup, "<iterator bound>", edge);
        if skip != span.reversed {
            span.lo = edge;
        } else {
            span.hi = edge;
        }
        Ok(())
    }

    fn nonzero(&mut self, stride: &Expr, setup: &mut Vec<Stmt>) -> Result<()> {
        let loc = stride.loc;
        let zero = expr(loc, UINT, EK::Const(0));
        // Rust checks this during construction, including for empty inputs.
        let nonzero = self.binary("!=", stride.clone(), zero.clone())?;
        let guard = self.builtin("__builtin_rust.assert".into(), VOID, vec![nonzero]);
        setup.push(Stmt {
            loc,
            kind: SK::Expr(guard),
        });
        Ok(())
    }

    fn step_count(&mut self, len: Expr, stride: Expr) -> Result<Expr> {
        let loc = stride.loc;
        let zero = expr(loc, UINT, EK::Const(0));
        let one = expr(loc, UINT, EK::Const(1));
        // For a nonempty input the last ordinal is (len - 1) / stride.
        // This avoids overflowing len + stride - 1 near usize::MAX.
        let empty = self.binary("==", len.clone(), zero.clone())?;
        let last = offset(len, BinOp::Sub, one.clone());
        let last = offset(last, BinOp::Div, stride);
        let count = offset(last, BinOp::Add, one);
        Ok(expr(
            loc,
            UINT,
            EK::Cond(Box::new(empty), Box::new(zero), Box::new(count)),
        ))
    }

    fn step_span(&mut self, span: Span, stride: Expr, setup: &mut Vec<Stmt>) -> Result<Span> {
        self.nonzero(&stride, setup)?;
        let zero = expr(stride.loc, UINT, EK::Const(0));
        let len = self.step_count(span.len(), stride.clone())?;
        let hi = self.iter_binding(setup, "<step count>", len);
        Ok(Span {
            lo: zero,
            hi,
            reversed: false,
            prior: Some(Box::new((span, stride))),
        })
    }

    fn array_source(&mut self, mut src: Cursor<'a>, setup: &mut Vec<Stmt>) -> Result<(Expr, Item, Expr, Cursor<'a>)> {
        let mut suffix = src;
        while !suffix.t.is_empty() {
            if let [dot, name, open, ..] = suffix.t
                && dot.text == "."
                && (array_source_method(name.text, open.text) || name.text == "bytes" && open.text == "(")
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
        let value = self.value(&mut src, None)?;
        src.done()?;
        self.array_receiver(value, suffix, setup)
    }

    fn array_receiver(
        &mut self,
        mut value: Expr,
        mut suffix: Cursor<'a>,
        setup: &mut Vec<Stmt>,
    ) -> Result<(Expr, Item, Expr, Cursor<'a>)> {
        let mut refs = memory::fixed(self.prog, value.ty).is_none();
        let mut groups = None;
        if suffix.eat(".") {
            let name = suffix.ident()?;
            self.check_memory_method(name)?;
            if name == "array_windows" || groups::Kind::parse(name).is_some() {
                groups = Some(name);
                if !refs {
                    value = self.borrow(value)?;
                }
            } else {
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
                    // On an array the method is `IntoIterator` of the array
                    // from Rust 2021 on, which gives its elements. Before,
                    // the method call does not see that impl and borrows
                    // the array, as `iter()` does. The edition is that of
                    // the method's name where it is written.
                    "into_iter" => match self.names.edition.tokens {
                        Some(2021..) => {}
                        Some(_) => {
                            value = self.borrow(value)?;
                            refs = true;
                        }
                        None => {
                            return Err(format!(
                                "into_iter() on an array gives the elements from Rust 2021 on and references to \
                                 them before, {}",
                                self.names.edition.untold()
                            ));
                        }
                    },
                    _ => return Err(format!("unsupported iterator source '{name}'")),
                }
            }
        }
        if !self.is_array(value.ty) {
            return Err("expected an array, slice or integer range".into());
        }
        let source = self.iter_binding(setup, "<iterator>", value);
        let (data, mut hi) = self.array_parts(source.clone())?;
        let item = if let Some(name) = groups {
            let (kind, width) = if let Some(kind) = groups::Kind::parse(name) {
                let mut args = suffix.group("(")?;
                let width = self.value(&mut args, Some(UINT))?;
                args.eat(",");
                args.done()?;
                let width = self.iter_binding(setup, "<group width>", width);
                self.nonzero(&width, setup)?;
                (kind, width)
            } else {
                suffix.expect("::")?;
                let n = self.array_length_argument(&mut suffix)?;
                suffix.group("(")?.done()?;
                let elem = self.prog.pointee(data.ty).unwrap();
                let ty = memory::array_type(self.prog, elem, n)?;
                if !memory::numeric_array(self.prog, ty) {
                    return Err("expected a nonempty numeric Rust array window".into());
                }
                (
                    groups::Kind::ArrayWindows(ty),
                    expr(data.loc, UINT, EK::Const(n.into())),
                )
            };
            let n = kind.count(self, hi, width.clone())?;
            hi = self.iter_binding(setup, "<group count>", n);
            Item::Slice(kind, width)
        } else if refs {
            Item::Reference
        } else {
            Item::Value
        };
        Ok((source, item, hi, suffix))
    }

    /// Evaluate the source and every adapter argument once, in order,
    /// before introducing either of the loop's pattern bindings.
    pub(super) fn loop_iterator(&mut self, src: Cursor<'a>, setup: &mut Vec<Stmt>) -> Result<Collection<'a>> {
        self.iterator(src, setup, Pairing::Nested)
    }

    fn iterator(&mut self, src: Cursor<'a>, setup: &mut Vec<Stmt>, pairing: Pairing) -> Result<Collection<'a>> {
        let input = match self.range_source(src, setup)? {
            Some((lo, ty, hi, suffix)) => (lo, Item::Range(ty), hi, suffix),
            None => self.array_source(src, setup)?,
        };
        let (collection, suffix) = self.adapters(input, setup, pairing)?;
        suffix.done()?;
        Ok(collection)
    }

    fn adapters(
        &mut self,
        input: (Expr, Item, Expr, Cursor<'a>),
        setup: &mut Vec<Stmt>,
        pairing: Pairing,
    ) -> Result<(Collection<'a>, Cursor<'a>)> {
        let allow_pair = pairing != Pairing::Single;
        let (source, mut item, hi, mut suffix) = input;
        let lo = expr(source.loc, UINT, EK::Const(0));
        let mut span = Span {
            lo,
            hi,
            reversed: false,
            prior: None,
        };
        let mut pair = None;
        let mut stages = Vec::new();
        let mut count = 0;
        while suffix.peek() == "."
            && suffix.t.get(1).is_some_and(|t| {
                matches!(
                    t.text,
                    "rev" | "enumerate" | "zip" | "copied" | "cloned" | "skip" | "take" | "step_by"
                )
            })
        {
            suffix.next()?;
            count += 1;
            if count > 64 {
                return Err("iterator adapter limit".into());
            }
            let name = suffix.ident()?;
            self.check_memory_method(name)?;
            let mut args = suffix.group("(")?;
            match name {
                "rev" => span.reversed = !span.reversed,
                "enumerate" if allow_pair && pair.is_none() => pair = Some(Pair::Enumerate(span.clone())),
                "zip" if allow_pair && pair.is_none() => {
                    pair = self.zip_input(args, setup, &mut span, &mut stages, pairing == Pairing::Nested)?;
                    if pair.is_none() {
                        // Later skips must still visit both callbacks.
                        break;
                    }
                    continue;
                }
                "copied" | "cloned" if matches!(item, Item::Reference) && pair.is_none() => {
                    if name == "cloned" {
                        let (base, _) = self.array_parts(source.clone())?;
                        self.check_clone(self.prog.pointee(base.ty).unwrap())?;
                    }
                    item = Item::Value;
                }
                "skip" | "take" | "step_by" => {
                    let n = self.value(&mut args, Some(UINT))?;
                    args.eat(",");
                    let n = self.iter_binding(setup, "<iterator count>", n);
                    if name == "step_by" {
                        span = self.step_span(span, n, setup)?;
                    } else {
                        self.limit_span(&mut span, n, name == "skip", setup)?;
                    }
                }
                _ => return Err(format!("unsupported Rust iterator adapter '{name}'")),
            }
            args.done()?;
        }
        self.transforms(&mut suffix, setup, &mut span, pairing, &mut pair, &mut stages)?;
        Ok((
            Collection {
                source,
                item,
                span,
                pair,
                stages,
            },
            suffix,
        ))
    }
}
