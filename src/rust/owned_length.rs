//! Length observations of local integer vectors and formatted strings.
//! Rust permits the allocation to disappear. Keep no pointer, capacity
//! or guessed layout, and never expose the local's representation.
use super::*;
use modules::AllocMacro;

impl<'a> Parser<'_, 'a> {
    pub(super) fn bind_owned_length(&mut self, name: &str, c: &mut Cursor<'a>) -> Result<Option<SK>> {
        let mut init = *c;
        if self.generics.is_none() {
            return Ok(None);
        }
        let mut element = None;
        let annotation = if init.eat(":") {
            // A type import may have renamed Vec or String.
            if !init.t.get(1).is_some_and(|t| matches!(t.text, "<" | "::" | "=")) {
                return Ok(None);
            }
            let Ok(path) = methods::qualified(&mut init, &self.names, self.module) else {
                return Ok(None);
            };
            match self.names.alloc_path(&path) {
                Some("vec::Vec") if init.eat("<") => {
                    let ty = init.scalar_type(&self.names, self.module)?;
                    if !expr::integer(ty) {
                        return Err("expected an integer Vec element".into());
                    }
                    element = Some(ty);
                    init.eat(",");
                    if !init.eat(">=") {
                        init.expect(">")?;
                        init.expect("=")?;
                    }
                    Some(AllocMacro::Vec)
                }
                Some("string::String") if init.eat("=") => Some(AllocMacro::Format),
                _ => return Ok(None),
            }
        } else if init.eat("=") {
            None
        } else {
            return Ok(None);
        };
        let Some((kind, args)) = self.allocation_args(&mut init)? else {
            return Ok(None);
        };
        // A following method observes the temporary directly. Parse
        // the whole expression before choosing the binding's type.
        if !init.eat(";") {
            return Ok(None);
        }
        if annotation.is_some_and(|expected| expected != kind) {
            return Err("unexpected Rust allocation macro for local type".into());
        }
        let (len, reads) = self.allocation_length(kind, args, element)?;
        // Like a local closure, the binding participates in shadowing, but
        // the scope entry itself must never be read as an ordinary value.
        let id = self.locals.len() as u32;
        self.locals.push(Local {
            name: name.into(),
            ty: VOID,
        });
        self.scope.push(id);
        self.owned_lengths.insert(id, len);
        *c = init;
        Ok(Some(if reads.is_empty() { SK::Empty } else { SK::Block(reads) }))
    }

    /// Direct calls such as `vec![x, 2].len()` have no binding. Keep
    /// the element reads on the branch that evaluates the receiver.
    pub(super) fn temporary_length(&mut self, c: &mut Cursor<'a>) -> Result<Option<Expr>> {
        let mut call = *c;
        if self.generics.is_none() {
            return Ok(None);
        }
        let Some((kind, args)) = self.allocation_args(&mut call)? else {
            return Ok(None);
        };
        let (len, reads) = self.allocation_length(kind, args, None)?;
        let value = self.owned_length_method(c.loc(), len, &mut call)?;
        *c = call;
        Self::capture_prefix(reads, value).map(Some)
    }

    fn allocation_args(&self, call: &mut Cursor<'a>) -> Result<Option<(AllocMacro, Cursor<'a>)>> {
        let rooted = call.eat("::");
        let Some(spelling) = macros::invocation(call) else {
            return Ok(None);
        };
        let Some(kind) = self.names.alloc_macro(self.module, &spelling, rooted)? else {
            return Ok(None);
        };
        call.expect("!")?;
        Ok(Some((kind, call.group(call.peek())?)))
    }

    fn allocation_length(
        &mut self,
        kind: AllocMacro,
        args: Cursor<'a>,
        element: Option<TypeId>,
    ) -> Result<(u32, Vec<Stmt>)> {
        self.control.elided_allocation = true;
        match kind {
            AllocMacro::Vec => self.vec_length(args, element),
            AllocMacro::Format => Ok((format_length(args)?, Vec::new())),
        }
    }

    fn vec_length(&mut self, mut args: Cursor<'a>, mut element: Option<TypeId>) -> Result<(u32, Vec<Stmt>)> {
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
        Ok((len, reads))
    }

    pub(super) fn owned_length_method(&mut self, loc: Loc, len: u32, c: &mut Cursor<'a>) -> Result<Expr> {
        c.expect(".")?;
        let method = c.ident()?;
        self.check_memory_method(method)?;
        c.group("(")?.done()?;
        match method {
            "len" => Ok(expr::expr(loc, UINT, EK::Const(len.into()))),
            "is_empty" => Ok(expr::expr(loc, BOOL, EK::Const(u64::from(len == 0)))),
            _ => Err(format!("unsupported Rust Vec or String method '{method}'")),
        }
    }
}

fn text(args: &mut Cursor<'_>) -> Result<Vec<u8>> {
    let token = args.next()?;
    if !string::is_literal(token) || token.starts_with('b') {
        return Err("expected a UTF-8 string literal in format!".into());
    }
    Ok(string::literal(token)?.0)
}

/// Count decoded UTF-8 bytes, including doubled braces only once. Accept
/// bare {} only for literal &str arguments, whose Display copies the text.
/// Captures, user formatters and argument evaluation may have effects.
fn format_length(mut args: Cursor<'_>) -> Result<u32> {
    let template = text(&mut args)?;
    let mut bytes = template.into_iter();
    let mut len = 0usize;
    while let Some(byte) = bytes.next() {
        let n = match byte {
            b'{' | b'}' => match bytes.next() {
                Some(next) if next == byte => 1,
                Some(b'}') if byte == b'{' => {
                    args.expect(",")?;
                    text(&mut args)?.len()
                }
                _ => return Err("unsupported Rust format! field".into()),
            },
            _ => 1,
        };
        len = len.checked_add(n).ok_or("String length exceeds usize")?;
    }
    args.eat(",");
    args.done()?;
    if len > i32::MAX as usize {
        return Err("String allocation exceeds isize::MAX".into());
    }
    Ok(len as u32)
}
