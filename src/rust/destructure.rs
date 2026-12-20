//! Patterns in let declarations. Parse the initializer in
//! the enclosing scope and project fields from a single saved operand.

use super::expr::expr;
use super::*;
use std::collections::HashSet;

pub(super) fn starts(mut c: Cursor<'_>) -> bool {
    if matches!(c.peek(), "(" | "[" | "&" | "ref") {
        return true;
    }
    if c.ident().is_err() {
        return false;
    }
    while c.eat("::") {
        if c.ident().is_err() {
            return false;
        }
    }
    matches!(c.peek(), "{" | "(")
}

/// Keep nested field lists intact. Neither a comma inside a pattern
/// nor a field rename separates the outer pattern from its initializer.
pub(super) fn take_pattern<'a>(c: &mut Cursor<'a>, outer: bool) -> Result<Cursor<'a>> {
    let mut pattern = *c;
    while !matches!(c.peek(), "" | "," | "=") && !(outer && c.peek() == ":") {
        if matches!(c.peek(), "(" | "[" | "{") {
            c.group(c.peek())?;
        } else {
            c.next()?;
        }
    }
    let n = pattern.t.len() - c.t.len();
    if n == 0 {
        return Err("missing Rust binding pattern".into());
    }
    pattern.t = &pattern.t[..n];
    Ok(pattern)
}

pub(super) fn fields(mut c: Cursor<'_>) -> Result<Vec<Cursor<'_>>> {
    let mut fields = Vec::new();
    while !c.t.is_empty() {
        fields.push(take_pattern(&mut c, false)?);
        if !c.eat(",") {
            c.done()?;
        }
    }
    Ok(fields)
}

pub(super) fn rest(pat: &Cursor<'_>) -> bool {
    pat.peek() == ".." && pat.t.len() == 1
}

fn rest_binding(mut pat: Cursor<'_>) -> Option<Cursor<'_>> {
    let [binding @ .., at, dots] = pat.t else { return None };
    if at.text != "@" || dots.text != ".." || binding.is_empty() {
        return None;
    }
    pat.t = binding;
    Some(pat)
}

/// A named rest is a fixed array in its own right. Project a subarray
/// place so a borrow still addresses the source and a value gets a copy.
fn subarray(p: &mut Parser<'_, '_>, base: &Expr, elem: TypeId, first: usize, len: usize) -> Result<Expr> {
    let EK::Load(place) = &base.kind else {
        return Err("expected a Rust array place".into());
    };
    // Both indices are bounded by the parent array's known length.
    let stride = p.prog.size_of(elem).ok_or("unknown Rust element size")?;
    let offset = (first as u32)
        .checked_mul(stride)
        .ok_or("Rust subarray offset overflow")?;
    let ty = memory::array_type(p.prog, elem, len as u32)?;
    let field = expr(base.loc, ty, EK::Member(place.clone(), offset));
    Ok(expr(base.loc, ty, EK::Load(Box::new(field))))
}

fn deref(p: &mut Parser<'_, '_>, x: Expr) -> Result<Expr> {
    if !memory::is_ref(p.prog, x.ty) {
        return Err("expected a reference for Rust binding pattern".into());
    }
    let (loc, ty) = (x.loc, p.prog.pointee(x.ty).unwrap());
    p.prog.strict_aliasing_off = true;
    let place = expr(loc, ty, EK::Deref(Box::new(x)));
    Ok(expr(loc, ty, EK::Load(Box::new(place))))
}

#[derive(Default)]
struct Bindings<'a> {
    names: HashSet<&'a str>,
    values: Vec<(&'a str, Expr)>,
}

impl<'a> Bindings<'a> {
    fn named(
        &mut self,
        p: &mut Parser<'_, 'a>,
        parts: Vec<Cursor<'a>>,
        value: Expr,
        len: usize,
        borrowed: bool,
        depth: usize,
    ) -> Result<()> {
        let mut seen = HashSet::new();
        let mut omitted = false;
        for mut part in parts {
            if omitted {
                return Err("expected a trailing Rust record rest".into());
            }
            if rest(&part) {
                omitted = true;
                continue;
            }
            let mut scan = part;
            scan.eat("ref");
            scan.eat("mut");
            let field = scan.ident()?;
            if !seen.insert(field) {
                return Err("duplicate Rust record pattern field".into());
            }
            if scan.eat(":") {
                part = scan;
            }
            let item = p.field(value.clone(), field)?;
            self.bind(p, part, item, borrowed, depth + 1)?;
        }
        if !omitted && seen.len() != len {
            return Err("incomplete Rust record pattern".into());
        }
        Ok(())
    }

    fn bind(
        &mut self,
        p: &mut Parser<'_, 'a>,
        mut pat: Cursor<'a>,
        mut value: Expr,
        mut borrowed: bool,
        depth: usize,
    ) -> Result<()> {
        if depth >= 32 {
            return Err("Rust binding pattern nesting limit".into());
        }
        if drops::needs_drop(p.prog, &p.names, value.ty) {
            return Err("unsupported Rust Drop pattern".into());
        }
        if pat.eat("&") {
            if borrowed {
                return Err("edition-dependent Rust reference pattern".into());
            }
            pat.eat("mut");
            let inner = deref(p, value)?;
            return self.bind(p, pat, inner, false, depth + 1);
        }
        if !starts(pat) || pat.peek() == "ref" {
            if pat.eat("_") {
                return pat.done();
            }
            let explicit = pat.eat("ref");
            let mutable = pat.eat("mut");
            let name = pat.binding_name()?;
            pat.done()?;
            if borrowed && (explicit || mutable) {
                return Err("edition-dependent Rust binding mode".into());
            }
            if matches!(macros::spelling(name), "true" | "false" | "None")
                || p.names.may_be_pattern(p.module, name)
                || !self.names.insert(name)
            {
                return Err("expected a distinct irrefutable Rust binding".into());
            }
            let binding = if explicit || borrowed {
                p.borrow(value)?
            } else {
                let ty = value.ty;
                p.resolve(value, ty)?
            };
            self.values.push((name, binding));
            return Ok(());
        }

        // A non-reference pattern applied to a reference automatically
        // borrows the projected fields, including in nested patterns.
        if memory::is_ref(p.prog, value.ty) {
            value = deref(p, value)?;
            borrowed = true;
        }
        let ty = value.ty;
        if borrowed || pat.t.iter().any(|t| t.text == "ref") {
            p.local_borrow_layout(ty)?;
        }
        let array = memory::fixed(p.prog, ty);
        let opener = match pat.peek() {
            "(" if types::is_tuple(p.prog, ty) => "(",
            "[" if array.is_some() => "[",
            "(" | "[" => return Err("Rust binding pattern type mismatch".into()),
            _ => {
                let target = pat.scalar_type(&p.names, p.module)?;
                if target != ty || !p.names.types.is_struct(ty) {
                    return Err("expected a matching Rust struct pattern".into());
                }
                if pat.peek() == "{" { "{" } else { "(" }
            }
        };
        let list = pat.group(opener)?;
        let parts = fields(list)?;
        if types::is_tuple(p.prog, ty)
            && parts.len() == 1
            && !rest(&parts[0])
            && list.t.last().is_some_and(|t| t.text != ",")
        {
            return Err("expected a comma in a single-element Rust tuple pattern".into());
        }
        pat.done()?;
        let Type::Record(id) = *p.prog.ty(ty) else {
            return Err("expected Rust pattern fields".into());
        };
        let record = &p.prog.records[id as usize];
        let len = array.map_or(record.fields.len(), |(_, n)| n as usize);
        if opener == "{" {
            return self.named(p, parts, value, len, borrowed, depth);
        }
        if opener == "(" && record.fields.first().is_none_or(|f| &*f.name != "0") {
            return Err("expected a positional Rust record".into());
        }
        let skipped = parts
            .iter()
            .filter(|field| rest(field) || rest_binding(**field).is_some())
            .count();
        let used = parts.len() - skipped;
        if skipped > 1 || used > len || skipped == 0 && used != len {
            return Err("Rust binding pattern has different arity".into());
        }
        let mut i = 0;
        for part in parts {
            if let Some(name) = rest_binding(part) {
                let (elem, _) = array.ok_or("only array patterns can bind a rest")?;
                let item = subarray(p, &value, elem, i, len - used)?;
                self.bind(p, name, item, borrowed, depth + 1)?;
                i += len - used;
                continue;
            }
            if rest(&part) {
                i += len - used;
                continue;
            }
            let item = if array.is_some() {
                p.index(value.clone(), expr(part.loc(), UINT, EK::Const(i as u64)))?
            } else {
                p.field(value.clone(), &i.to_string())?
            };
            self.bind(p, part, item, borrowed, depth + 1)?;
            i += 1;
        }
        Ok(())
    }
}

impl<'a> Parser<'_, 'a> {
    /// Bind an irrefutable tuple inside a matched variant. Its private
    /// storage is a snapshot, so it cannot preserve a borrow of a field.
    pub(super) fn payload_bindings(&mut self, pat: Cursor<'a>, value: Expr) -> Result<Vec<(&'a str, Expr)>> {
        if pat.t.iter().any(|t| t.text == "ref") || !types::is_tuple(self.prog, value.ty) {
            return Err("unsupported Rust tuple payload pattern".into());
        }
        let mut bindings = Bindings::default();
        bindings.bind(self, pat, value, false, 0)?;
        Ok(bindings.values)
    }

    // References to fields of a local tuple may expose byte offsets. The
    // layout assumption is independent of how a tuple is passed in
    // registers. Keep the general private-layout guard for signatures.
    pub(super) fn local_borrow_layout(&mut self, ty: TypeId) -> Result<()> {
        if !types::is_tuple(self.prog, ty) {
            return self.names.types.require_borrow(self.prog, ty);
        }
        if self.prog.rust_layouts.contains_key(&ty) {
            return Ok(());
        }
        let Type::Record(id) = *self.prog.ty(ty) else {
            unreachable!()
        };
        let record = &self.prog.records[id as usize];
        let fields = &record.fields;
        // On Thumb the final tuple field can have a different width in
        // a pair. For larger tuples, Rust may reorder preceding fields.
        let scalar = |ty| expr::integer(ty) || matches!(ty, BOOL | FLOAT | DOUBLE);
        if fields.len() < 2
            || fields.iter().any(|f| !scalar(f.ty))
            || fields.len() > 2
                && fields
                    .iter()
                    .any(|f| self.prog.bits(f.ty) != self.prog.bits(fields[0].ty))
        {
            return Err("unsupported local Rust tuple layout".into());
        }
        let offsets = fields.iter().map(|f| f.offset).collect::<Vec<_>>();
        let fact = format!(
            "Rust local tuple layout assumes byte offsets {offsets:?} in field order, size={} align={}",
            record.size, record.align
        );
        self.prog.rust_layouts.insert(ty, fact);
        Ok(())
    }

    pub(super) fn destructure(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<SK> {
        let pat = take_pattern(c, true)?;
        let ty = if c.eat(":") { Some(self.local_type(c)?) } else { None };
        c.expect("=")?;
        let unit = pat.peek() == "(" && pat.t.len() == 2;
        if unit && ty.is_some_and(|ty| ty != VOID) {
            return Err("expected Rust unit binding".into());
        }
        let mut source = *c;
        let value = self.value(c, if unit { Some(VOID) } else { ty })?;
        source.t = &source.t[..source.t.len() - c.t.len()];
        // An else inside the initializer (e.g. an if expression)
        // has already been consumed. Only the trailing else belongs
        // to the pattern. Keep the single evaluated initializer.
        if c.peek() == "else" {
            let (test, bindings) = self.tuple_condition(pat, value, source)?;
            return self.let_else(c, test, bindings, depth);
        }
        c.expect(";")?;
        if unit {
            return Ok(SK::Expr(value));
        }
        // An explicit ref to an existing place must retain its identity.
        // Saving the address also evaluates an effectful base only once.
        let explicit = pat.t.iter().any(|t| t.text == "ref");
        if explicit {
            self.check_tuple_temporary(&value)?;
        }
        // A block such as { pair } produces a new value even when its
        // lowered expression is a load of pair. Give it separate storage.
        let place = explicit
            && !memory::is_ref(self.prog, value.ty)
            && matches!(value.kind, EK::Load(_))
            && (!types::is_tuple(self.prog, value.ty) || memory::place_operand(source)?);
        self.bind_pattern(pat, value, place)
    }

    pub(super) fn bind_pattern(&mut self, pat: Cursor<'a>, value: Expr, place: bool) -> Result<SK> {
        let value = if place { self.borrow(value)? } else { value };
        let loc = value.loc;
        let (save, value) = self.save("<pattern>", value);
        let value = if place { deref(self, value)? } else { value };
        let mut bindings = Bindings::default();
        bindings.bind(self, pat, value, false, 0)?;
        let mut statements = vec![Stmt {
            loc,
            kind: SK::Expr(save),
        }];
        statements.extend(bindings.values.into_iter().map(|(name, binding)| Stmt {
            loc: binding.loc,
            kind: self.binding(name, binding),
        }));
        Ok(SK::Block(statements))
    }
}
