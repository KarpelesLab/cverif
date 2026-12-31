//! A zip consumed as `for (x, (i, j))`. Keep the right-hand pair
//! together until the loop body binds it. No stateful transforms are
//! discarded when one input is shorter than the other.

use super::*;

#[derive(Clone, Copy)]
enum Adapter {
    Rev,
    Take(u32),
    Skip(u32),
    Step(u32),
}

struct Indices {
    from: u32,
    adapters: Vec<Adapter>,
}

/// A helper returning an opaque iterator has no supported ABI. For a
/// source call, retain only a pair of ranges derived from its argument.
/// Neither the producer's name nor any code in the object picks a plan.
pub(in crate::rust) struct Ranges(Indices, Indices);

fn literal(src: &mut Cursor<'_>) -> Result<u32> {
    let raw = src.next()?;
    let n = raw.strip_suffix("usize").unwrap_or(raw);
    n.parse().map_err(|_| "expected a usize iterator bound".into())
}

impl Indices {
    fn read(src: &mut Cursor<'_>, parameter: &str) -> Result<Self> {
        let mut bounds = src.group("(")?;
        let from = literal(&mut bounds)?;
        bounds.expect("..")?;
        if bounds.binding_name()? != parameter {
            return Err("expected the range parameter".into());
        }
        bounds.done()?;
        let mut adapters = Vec::new();
        while src.peek() == "." && src.t.get(1).is_some_and(|t| t.text != "zip") {
            if adapters.len() >= 64 {
                return Err("iterator adapter limit".into());
            }
            src.next()?;
            let name = src.ident()?;
            let mut args = src.group("(")?;
            let op = match name {
                "rev" => Adapter::Rev,
                "skip" => Adapter::Skip(literal(&mut args)?),
                "take" => Adapter::Take(literal(&mut args)?),
                "step_by" => Adapter::Step(literal(&mut args)?),
                _ => return Err("unsupported range iterator adapter".into()),
            };
            args.done()?;
            adapters.push(op);
        }
        Ok(Self { from, adapters })
    }

    fn build<'a>(&self, parser: &mut Parser<'_, 'a>, end: Expr, setup: &mut Vec<Stmt>) -> Result<Collection<'a>> {
        let loc = end.loc;
        let word = |n: u32| expr(loc, UINT, EK::Const(n.into()));
        let mut span = Span {
            lo: word(0),
            hi: end,
            reversed: false,
            prior: None,
        };
        // Clipping the first skip handles a lower bound above the end.
        if self.from != 0 {
            parser.limit_span(&mut span, word(self.from), true, setup)?;
        }
        for op in &self.adapters {
            match *op {
                Adapter::Rev => {
                    parser.check_memory_method("rev")?;
                    span.reversed = !span.reversed;
                }
                Adapter::Step(n) => {
                    parser.check_memory_method("step_by")?;
                    span = parser.step_span(span, word(n), setup)?;
                }
                Adapter::Take(n) | Adapter::Skip(n) => {
                    let skip = matches!(op, Adapter::Skip(_));
                    parser.check_memory_method(if skip { "skip" } else { "take" })?;
                    parser.limit_span(&mut span, word(n), skip, setup)?;
                }
            }
        }
        Ok(Collection {
            source: word(0),
            item: Item::Range(UINT),
            span,
            pair: None,
            stages: Vec::new(),
        })
    }
}

impl Ranges {
    pub(in crate::rust) fn read(
        mut head: Cursor<'_>,
        mut body: Cursor<'_>,
        names: &Names,
        module: &str,
    ) -> Result<Self> {
        let mut params = head.group("(")?;
        let name = params.binding_name()?;
        params.expect(":")?;
        params.expect("usize")?;
        params.done()?;
        head.expect("->")?;
        head.expect("impl")?;
        let path = methods::qualified(&mut head, names, module)?;
        if names.standard_item(&path) != Some("iter::Iterator")
            && (path != modules::join(module, "Iterator")
                || names.is_imported(&path)
                || names.local_traits_and_aliases.contains(&path)
                || names.prelude_shadows.contains(&path))
        {
            return Err("unresolved Iterator trait".into());
        }
        for token in ["<", "Item", "=", "(", "usize", ",", "usize", ")", ">"] {
            head.expect(token)?;
        }
        head.done()?;
        let left = Indices::read(&mut body, name)?;
        body.expect(".")?;
        body.expect("zip")?;
        let mut rhs = body.group("(")?;
        let right = Indices::read(&mut rhs, name)?;
        rhs.done()?;
        body.done()?;
        Ok(Self(left, right))
    }
}

impl<'a> Parser<'_, 'a> {
    fn pair_input(&mut self, mut src: Cursor<'a>, setup: &mut Vec<Stmt>) -> Result<Collection<'a>> {
        // Restrict an opaque helper to its defining module: every method
        // on its ranges has to pass the same trait-shadow checks as here.
        if let [first, open, ..] = src.t
            && open.text == "("
            && self.scoped_id(first.local_name()).is_none()
            && !self.names.may_be_pattern(self.module, first.text)
            && let Some(ranges) = self
                .names
                .iterator_ranges
                .get(&modules::join(self.module, first.text))
                .cloned()
        {
            src.ident()?;
            let mut args = src.group("(")?;
            src.done()?;
            let n = self.value(&mut args, Some(UINT))?;
            args.eat(",");
            args.done()?;
            let end = self.iter_binding(setup, "<range argument>", n);
            let mut left = ranges.0.build(self, end.clone(), setup)?;
            let right = ranges.1.build(self, end, setup)?;
            let before = left.span.clone();
            self.limit_span(&mut left.span, right.len(), false, setup)?;
            left.pair = Some(Pair::Zip(before, Box::new(right)));
            return Ok(left);
        }
        self.iterator(src, setup, true)
    }

    pub(in crate::rust) fn nested_zip(&mut self, mut src: Cursor<'a>, setup: &mut Vec<Stmt>) -> Result<Collection<'a>> {
        let mut suffix = src;
        while !suffix.t.is_empty() && !matches!(suffix.t,[dot,zip,..] if dot.text=="." && zip.text=="zip") {
            match suffix.peek() {
                "(" | "[" | "{" => {
                    suffix.group(suffix.peek())?;
                }
                _ => {
                    suffix.next()?;
                }
            }
        }
        src.t = &src.t[..src.t.len() - suffix.t.len()];
        suffix.expect(".")?;
        suffix.expect("zip")?;
        let args = suffix.group("(")?;
        suffix.done()?;
        self.check_memory_method("zip")?;
        let mut left = self.iterator(src, setup, false)?;
        let right = self.pair_input(args, setup)?;
        if !left.stages.is_empty() || !right.stages.is_empty() || right.pair.is_none() {
            return Err("expected a simple pair iterator as the right zip input".into());
        }
        let before = left.span.clone();
        self.limit_span(&mut left.span, right.len(), false, setup)?;
        left.pair = Some(Pair::Zip(before, Box::new(right)));
        Ok(left)
    }
}
