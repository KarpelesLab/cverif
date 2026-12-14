//! Local enums. A private selector and distinct slots for each variant's
//! scalar fields express construction and matching without assuming a
//! rustc layout, a niche choice or a calling convention.

use super::{block_expr::sequence, expr::expr, *};
use std::collections::HashSet;

impl<'s> Tokens<'_, 's> {
    pub(super) fn variant_name(&mut self) -> Result<&'s str> {
        while self.eat("#") {
            let mut attr = self.group("[")?;
            if !matches!(attr.next()?, "allow" | "deny" | "warn" | "forbid" | "doc") || attr.peek() == "::" {
                return Err("unsupported Rust variant attribute".into());
            }
        }
        self.ident()
    }

    // The same boundary is used for cfg selection and collecting glob names.
    // Grouped commas belong to a field list or a discriminant expression.
    pub(super) fn variant_item(&mut self) -> Result<&'s str> {
        let name = self.variant_name()?;
        if matches!(self.peek(), "(" | "{") {
            self.group(self.peek())?;
        }
        if self.eat("=") {
            while !self.t.is_empty() && self.peek() != "," {
                match self.peek() {
                    group @ ("(" | "[" | "{") => {
                        self.group(group)?;
                    }
                    // A comma can also separate generic arguments.
                    "<" => return Err("unsupported Rust variant discriminant".into()),
                    _ => {
                        self.next()?;
                    }
                }
            }
        }
        if !self.eat(",") {
            self.done()?;
        }
        Ok(name)
    }
}

#[derive(Clone)]
pub(super) struct Variant {
    ty: TypeId,
    tag: usize,
    style: &'static str,
    fields: Vec<Field>,
}

pub(super) fn collect(prog: &mut Program, names: &mut Names, d: &Decl<'_>, path: &str) -> Result<TypeId> {
    let mut src = d.body.ok_or("missing Rust enum definition")?;
    let mut members = vec![("<variant>".into(), UINT)];
    let mut variants = vec![];
    while !src.t.is_empty() {
        let name = modules::join(path, src.variant_name()?);
        let start = members.len();
        let style = match src.peek() {
            "(" => "(",
            "{" => "{",
            _ => "",
        };
        if !style.is_empty() {
            let mut fields = src.group(style)?;
            while !fields.t.is_empty() {
                let field = if style == "(" {
                    (members.len() - start).to_string()
                } else {
                    let field = fields.ident()?;
                    fields.expect(":")?;
                    field.to_owned()
                };
                let ty = fields.ty(prog, names, &d.module)?;
                if !prog.is_arith(ty) || members.len() > 96 {
                    return Err("unsupported Rust enum payload".into());
                }
                members.push((field, ty));
                if !fields.eat(",") {
                    fields.done()?;
                }
            }
        }
        variants.push((name, style, start..members.len()));
        if !src.eat(",") {
            src.done()?;
        }
    }
    if variants.is_empty() || variants.len() > 96 {
        return Err("unsupported number of Rust variants".into());
    }
    let ty = types::layout(prog, format!("Rust enum::{path}"), members)?;
    let Type::Record(record) = *prog.ty(ty) else {
        unreachable!()
    };
    let fields = &prog.records[record as usize].fields;
    names.types.variant_count.insert(ty, variants.len());
    for (tag, (path, style, range)) in variants.into_iter().enumerate() {
        let fields = fields[range].to_vec();
        names.types.variants.insert(path, Variant { ty, tag, style, fields });
    }
    Ok(ty)
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn variant_value(
        &mut self,
        variant: &Variant,
        loc: Loc,
        src: &mut Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let mut items = vec![(0, expr(loc, UINT, EK::Const(variant.tag as u64)))];
        let mut seen = HashSet::new();
        if !variant.style.is_empty() {
            let mut fields = src.group(variant.style)?;
            while !fields.t.is_empty() {
                let field = if variant.style == "(" {
                    variant.fields.get(seen.len())
                } else {
                    let name = fields.peek();
                    if fields.t.get(1).is_some_and(|t| t.text == ":") {
                        fields.next()?;
                        fields.next()?;
                    }
                    variant.fields.iter().find(|f| &*f.name == name)
                }
                .ok_or("unknown Rust variant field")?;
                if !seen.insert(field.offset) {
                    return Err("duplicate variant field".into());
                }
                let value = self.parse_expr(&mut fields, 1, depth + 1)?;
                items.push((field.offset, self.resolve(value, field.ty)?));
                if !fields.eat(",") {
                    fields.done()?;
                }
            }
        }
        if seen.len() != variant.fields.len() {
            return Err("missing Rust variant field".into());
        }
        // The inactive fields have no Rust values. Initialize their private
        // storage so copying the record and preparing bindings is harmless.
        let Type::Record(id) = *self.prog.ty(variant.ty) else {
            unreachable!()
        };
        for field in self.prog.records[id as usize].fields.iter().skip(1) {
            if !seen.contains(&field.offset) {
                items.push((field.offset, expr(loc, field.ty, EK::Const(0))));
            }
        }
        Ok(self.aggregate(loc, variant.ty, items))
    }

    pub(super) fn variant_path(&self, src: &mut Cursor<'a>) -> Option<&Variant> {
        let mut path = src.ident().ok()?.to_owned();
        while src.eat("::") {
            path = modules::join(&path, src.ident().ok()?);
        }
        self.names
            .types
            .variants
            .get(&self.names.resolve(self.module, &path).ok()?)
    }

    fn variant_bindings(&self, variant: &Variant, src: &mut Cursor<'a>) -> Result<Vec<(&'a str, Field)>> {
        let mut bindings = Vec::new();
        if variant.style.is_empty() {
            return Ok(bindings);
        }
        let mut fields = src.group(variant.style)?;
        let mut seen = HashSet::new();
        while !fields.t.is_empty() {
            if fields.eat("..") {
                fields.eat(",");
                fields.done()?;
                return Ok(bindings);
            }
            let field = if variant.style == "(" {
                variant.fields.get(seen.len())
            } else {
                let mut scan = fields;
                scan.eat("mut");
                let field = scan.ident()?;
                if scan.eat(":") {
                    fields = scan;
                }
                variant.fields.iter().find(|f| &*f.name == field)
            }
            .ok_or("unknown Rust variant pattern field")?;
            if !seen.insert(field.offset) {
                return Err("duplicate Rust variant pattern field".into());
            }
            fields.eat("mut");
            let name = fields.binding_name()?;
            if name != "_" {
                if self.names.may_be_pattern(self.module, name)
                    || matches!(macros::spelling(name), "true" | "false" | "None")
                {
                    return Err("expected a simple Rust variant binding".into());
                }
                bindings.push((name, field.clone()));
            }
            if !fields.eat(",") {
                fields.done()?;
            }
        }
        if seen.len() != variant.fields.len() {
            return Err("incomplete Rust variant pattern".into());
        }
        Ok(bindings)
    }

    fn variant_test(
        &mut self,
        read: &Expr,
        saves: &mut Vec<Expr>,
        variant: &Variant,
        bindings: Vec<(&str, Field)>,
    ) -> Result<(Expr, Vec<u32>)> {
        if read.ty != variant.ty {
            return Err("Rust variant pattern type mismatch".into());
        }
        let loc = read.loc;
        let EK::Load(place) = &read.kind else { unreachable!() };
        let field = |ty, offset| {
            let item = expr(loc, ty, EK::Member(place.clone(), offset));
            expr(loc, ty, EK::Load(Box::new(item)))
        };
        let mut scope = vec![];
        for (name, f) in bindings {
            scope.push(self.locals.len() as u32);
            let (assign, _) = self.save(name, field(f.ty, f.offset));
            if saves.len() >= 96 {
                return Err("Rust variant binding limit".into());
            }
            saves.push(assign);
        }
        let tag = expr(loc, UINT, EK::Const(variant.tag as u64));
        Ok((self.binary("==", field(UINT, 0), tag)?, scope))
    }

    pub(super) fn variant_condition(
        &mut self,
        src: &mut Cursor<'a>,
        variant: &Variant,
        depth: usize,
    ) -> Result<(Expr, Vec<u32>)> {
        let bindings = self.variant_bindings(variant, src)?;
        src.expect("=")?;
        let value = self.parse_expr(src, 1, depth + 1)?;
        let (save, read) = self.save("<pattern>", value);
        let mut saves = vec![save];
        let (test, scope) = self.variant_test(&read, &mut saves, variant, bindings)?;
        Ok((saves.into_iter().rev().fold(test, |rest, s| sequence(s, rest)), scope))
    }

    pub(super) fn variant_match(
        &mut self,
        value: Expr,
        mut arms: Cursor<'a>,
        depth: usize,
        count: usize,
    ) -> Result<Expr> {
        let loc = value.loc;
        let (save, read) = self.save("<match>", value);
        let mut saves = vec![save];
        let mut covered = HashSet::new();
        let mut branches = Vec::new();
        let result = loop {
            if branches.len() + depth > 64 || arms.t.is_empty() {
                return Err("expected an exhaustive Rust enum match within nesting limit".into());
            }
            arms.skip_lints()?;
            let start = self.scope.len();
            let mut tag = None;
            let mut test = if arms.eat("_") {
                expr(loc, BOOL, EK::Const(1))
            } else {
                let variant = self.variant_path(&mut arms).ok_or("unknown Rust variant")?.clone();
                tag = Some(variant.tag);
                let bindings = self.variant_bindings(&variant, &mut arms)?;
                let (test, scope) = self.variant_test(&read, &mut saves, &variant, bindings)?;
                self.scope.extend(scope);
                test
            };
            let guarded = arms.eat("if");
            if guarded {
                let guard = self.parse_expr(&mut arms, 1, depth + 1)?;
                test = self.binary("&&", test, guard)?;
            } else {
                covered.extend(tag);
            }
            arms.expect("=>")?;
            let block = arms.peek() == "{";
            let body = self.parse_expr(&mut arms, 1, depth + 1)?;
            self.scope.truncate(start);
            if !arms.eat(",") && !block {
                arms.done()?;
            }
            if !guarded && (tag.is_none() || covered.len() == count) {
                arms.done()?;
                break body;
            }
            branches.push((test, body));
        };
        self.finish_match(loc, saves.into_iter().reduce(sequence).unwrap(), branches, result)
    }
}
