//! Length observations of local integer vectors. Rust permits the allocation
//! to disappear. Keep no pointer, capacity or guessed Vec layout, and never
//! let a use of the local expose its representation.
use super::*;

impl<'a> Parser<'_, 'a> {
    pub(super) fn bind_literal_vec(&mut self, name: &str, c: &mut Cursor<'a>) -> Result<Option<SK>> {
        let mut init = *c;
        if self.generics.is_none() {
            return Ok(None);
        }
        let mut element = if init.eat(":") {
            // The type import may have renamed Vec. Resolve a path only
            // where the type could be a generic or qualified name.
            if !init.t.get(1).is_some_and(|t| matches!(t.text, "<" | "::")) {
                return Ok(None);
            }
            let Ok(path) = methods::qualified(&mut init, &self.names, self.module) else {
                return Ok(None);
            };
            if self.names.alloc_path(&path) != Some("vec::Vec") || !init.eat("<") {
                return Ok(None);
            }
            let ty = init.scalar_type(&self.names, self.module)?;
            if !expr::integer(ty) {
                return Err("expected an integer Vec element".into());
            }
            init.eat(",");
            if !init.eat(">=") {
                init.expect(">")?;
                init.expect("=")?;
            }
            Some(ty)
        } else if init.eat("=") {
            None
        } else {
            return Ok(None);
        };
        let rooted = init.eat("::");
        let Some(spelling) = macros::invocation(&mut init) else {
            return Ok(None);
        };
        if !self.names.literal_vec_macro(self.module, &spelling, rooted)? {
            return Ok(None);
        }
        init.expect("!")?;
        let mut args = init.group("[")?;
        init.expect(";")?;
        let mut len = 0u32;
        let empty = args.t.is_empty();
        let mut locals = Vec::new();
        while !args.t.is_empty() {
            // A later element can determine the type of an earlier local.
            // Keep each read in order, including the one in vec![x; 0].
            if args.t.get(1).is_some_and(|t| !matches!(t.text, "," | ";")) {
                return Err("expected an integer literal or local in vec!".into());
            }
            let first = args.peek();
            let value = self.parse_expr(&mut args, 1, 0)?;
            if expr::integer(value.ty) {
                element.get_or_insert(value.ty);
            }
            match &value.kind {
                EK::Const(_)
                    if first.starts_with(|c: char| c.is_ascii_digit())
                        && (value.ty == expr::INFER || Some(value.ty) == element) => {}
                EK::Load(place) if matches!(place.kind, EK::Local(_)) => locals.push(value),
                _ => return Err("expected an integer literal or local in vec!".into()),
            }
            if len == 0 && args.eat(";") {
                // Unlike an array length, the repeat count is a runtime
                // expression. A local cannot be read as an outer constant.
                if args.t.len() == 1 && self.scoped_id(args.local_name()).is_some() {
                    return Err("expected a constant Vec repeat count".into());
                }
                let (n, core) = memory::simple_length(&mut args, &self.names, self.module)?;
                args.done()?;
                self.core_paths |= core;
                len = n;
                break;
            }
            len = len.checked_add(1).ok_or("Vec length exceeds usize")?;
            if !args.eat(",") {
                args.done()?;
            }
        }
        // Only an all-literal list has no remaining source of constraints.
        // A local with an unknown type could still acquire one after this let.
        let element = match element {
            Some(ty) => ty,
            None if !empty && locals.is_empty() => INT,
            None => return Err("unknown integer Vec element type".into()),
        };
        if len > i32::MAX as u32 / self.prog.size_of(element).unwrap() {
            return Err("Vec allocation exceeds isize::MAX".into());
        }
        let mut reads = Vec::with_capacity(locals.len());
        for value in locals {
            reads.push(Stmt {
                loc: value.loc,
                kind: SK::Expr(self.resolve(value, element)?),
            });
        }
        // Like a local closure, the binding participates in shadowing, but
        // the scope entry itself must never be read as an ordinary value.
        let id = self.locals.len() as u32;
        self.locals.push(Local {
            name: name.into(),
            ty: VOID,
        });
        self.scope.push(id);
        self.vector_lengths.insert(id, len);
        *c = init;
        Ok(Some(if reads.is_empty() { SK::Empty } else { SK::Block(reads) }))
    }

    pub(super) fn literal_vec_method(&mut self, loc: Loc, len: u32, c: &mut Cursor<'a>) -> Result<Expr> {
        c.expect(".")?;
        let method = c.ident()?;
        self.check_memory_method(method)?;
        c.group("(")?.done()?;
        match method {
            "len" => Ok(expr::expr(loc, UINT, EK::Const(len.into()))),
            "is_empty" => Ok(expr::expr(loc, BOOL, EK::Const(u64::from(len == 0)))),
            _ => Err(format!("unsupported Rust Vec method '{method}'")),
        }
    }
}
