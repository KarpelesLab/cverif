//! A forward zip can lower to one call of memcpy. Keep the ordinary
//! loop as well. Its original bound is used unless the verifier tries
//! the call interpretation with the routine's code available.

use super::*;

impl Collection<'_> {
    /// The private iterator bindings have already saved both slices,
    /// the group width and the length of the shorter iterator. At step
    /// i the two items start at byte i * stride, on both sides. Check
    /// the chunk width and disjoint byte ranges again at execution.
    pub(in crate::rust) fn copy_bound(
        &self,
        parser: &mut Parser<'_, '_>,
        left: &str,
        right: &str,
        body: Cursor<'_>,
    ) -> Option<Expr> {
        let Some(Pair::Zip(before, other)) = &self.pair else {
            return None;
        };
        let forward = |s: &Span| !s.reversed && s.prior.is_none() && matches!(s.lo.kind, EK::Const(0));
        if ![before, &self.span, &other.span].into_iter().all(forward)
            || !self.stages.is_empty()
            || !other.stages.is_empty()
            || other.pair.is_some()
            || left == right
            || left == "_"
            || right == "_"
        {
            return None;
        }
        let a = memory::slice_elem(parser.prog, self.source.ty)?;
        let b = memory::slice_elem(parser.prog, other.source.ty)?;
        let word = |ty| parser.byte_number(ty);
        let group = groups::Kind::Chunks {
            reverse: false,
            exact: true,
        };
        // Literal identifiers in macro_rules have definition-site
        // hygiene. Compare the binding identities of the operands,
        // even if a captured expression uses the same spelling.
        let operands = [macros::spelling(left), macros::spelling(right)];
        let tokens: Vec<_> = body
            .t
            .iter()
            .map(|t| {
                if operands.contains(&t.text) {
                    t.local_name()
                } else {
                    t.text
                }
            })
            .collect();
        let code = tokens.strip_suffix(&[";"]).unwrap_or(&tokens);
        let (ty, width) = match (&self.item, &other.item, code) {
            (Item::Reference, Item::Reference, ["*", d, "=", "*", s])
                if *s == left && *d == right && a == b && word(a) =>
            {
                (a, None)
            }
            (Item::Slice(kind, n), Item::Reference, ["*", d, "=", rest @ ..])
                if *d == right && a == UCHAR && word(b) && *kind == group =>
            {
                let (name, rest) = match rest {
                    ["<", name, ">", "::", rest @ ..] => (*name, rest),
                    // A module can have a primitive's name. Its function
                    // can have different semantics despite the same type.
                    [name, "::", rest @ ..] if !parser.names.is_module(parser.module, name) => (*name, rest),
                    _ => return None,
                };
                let ty = primitive(name).or_else(|| parser.names.types.wide_type(name))?;
                if ty != b
                    || !matches!(rest, [
                    "from_le_bytes" | "from_ne_bytes", "(", s, ".", "try_into", "(", ")", ".", "unwrap", "(", ")", ")"
                ] if *s == left)
                {
                    return None;
                }
                (b, Some(n.clone()))
            }
            (
                Item::Reference,
                Item::Slice(kind, n),
                [
                    d,
                    ".",
                    "copy_from_slice",
                    "(",
                    "&",
                    s,
                    ".",
                    "to_le_bytes" | "to_ne_bytes",
                    "(",
                    ")",
                    ")",
                ],
            ) if *s == left && *d == right && b == UCHAR && word(a) && *kind == group => (a, Some(n.clone())),
            _ => return None,
        };
        let stride = parser.prog.size_of(ty)?;
        let (src, _) = parser.array_parts(self.source.clone()).ok()?;
        let (dst, _) = parser.array_parts(other.source.clone()).ok()?;
        let stride = expr(src.loc, UINT, EK::Const(stride.into()));
        let width = width.unwrap_or_else(|| stride.clone());
        Some(parser.builtin(
            "__builtin_rust.zip_copy".into(),
            UINT,
            vec![self.len(), dst, src, stride, width],
        ))
    }
}
