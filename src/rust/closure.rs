//! Local, nonescaping closures. A call uses the scope from the definition
//! and evaluates the caller's operands exactly once, before the body.
//! No closure object or environment layout is assumed in the binary.

use super::block_expr::sequence;
use super::expr::expr;
use super::*;

#[derive(Clone)]
struct Param<'a> {
    name: &'a str,
    ty: Option<TypeId>,
    copy: bool,
}

#[derive(Clone)]
pub(super) struct Closure<'a> {
    scope: Vec<u32>,
    params: Vec<Param<'a>>,
    ret: Option<TypeId>,
    body: Cursor<'a>,
}

pub(super) fn starts(c: Cursor<'_>) -> bool {
    matches!(c.peek(), "|" | "||" | "move")
}

pub(super) struct Exit {
    expected: Option<TypeId>,
    target: loops::Target,
    label: Arc<str>,
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn return_type(&self) -> Option<TypeId> {
        match &self.control.closure {
            Some(exit) => exit.expected,
            None => Some(self.ret),
        }
    }

    pub(super) fn return_to_caller(&mut self, loc: Loc, value: Option<Expr>) -> Result<SK> {
        let Some(mut exit) = self.control.closure.take() else {
            return Ok(SK::Return(value));
        };
        let value = value.unwrap_or_else(|| expr(loc, VOID, EK::Const(0)));
        let store = exit.target.write(self, value)?;
        let jump = SK::Goto(exit.label.clone());
        self.control.closure = Some(exit);
        Ok(SK::Block(vec![Stmt { loc, kind: store }, Stmt { loc, kind: jump }]))
    }

    pub(super) fn closure(&mut self, mut c: Cursor<'a>) -> Result<Closure<'a>> {
        let mut params = vec![];
        if !c.eat("||") {
            c.expect("|")?;
            while !c.eat("|") {
                let copy = c.eat("&");
                c.eat("mut");
                let name = c.ident()?;
                let ty = if c.eat(":") {
                    Some(self.local_type(&mut c)?)
                } else {
                    None
                };
                params.push(Param { name, ty, copy });
                if !c.eat(",") {
                    c.expect("|")?;
                    break;
                }
            }
        }
        let ret = if c.eat("->") {
            Some(self.local_type(&mut c)?)
        } else {
            None
        };
        if c.t.is_empty() {
            return Err("missing Rust closure body".into());
        }
        Ok(Closure {
            scope: self.scope.clone(),
            params,
            ret,
            body: c,
        })
    }

    pub(super) fn bind_closure(&mut self, name: &str, c: &mut Cursor<'a>) -> Result<SK> {
        let loc = c.loc();
        let moved = c.eat("move");
        let mut source = *c;
        while c.peek() != ";" {
            if matches!(c.peek(), "(" | "[" | "{") {
                c.group(c.peek())?;
            } else {
                c.next()?;
            }
        }
        source.t = &source.t[..source.t.len() - c.t.len()];
        c.expect(";")?;
        let mut closure = self.closure(source)?;
        let captures = self.capture(&mut closure, moved, loc)?;
        // The scope entry identifies code only. It is never read as a value.
        let id = self.locals.len() as u32;
        self.locals.push(Local {
            name: name.into(),
            ty: UCHAR,
        });
        self.scope.push(id);
        self.closures.insert(id, closure);
        Ok(SK::Block(captures))
    }

    pub(super) fn capture(&mut self, closure: &mut Closure<'a>, moved: bool, loc: Loc) -> Result<Vec<Stmt>> {
        let mut captures = vec![];
        if moved {
            // Move closures snapshot captured scalar values at definition,
            // even if a Copy variable is assigned again before the call.
            let mut seen = std::collections::HashSet::new();
            for slot in closure.scope.iter_mut().rev() {
                let local = self.locals[*slot as usize].clone();
                let captured = &*local.name;
                if !seen.insert(local.name.clone())
                    || closure.params.iter().any(|p| p.name == captured)
                    || !closure.body.t.iter().any(|t| t.text == captured)
                {
                    continue;
                }
                if self.closures.contains_key(slot) || self.prog.types.get(local.ty as usize).is_none() {
                    return Err("unsupported Rust move capture".into());
                }
                let place = expr(loc, local.ty, EK::Local(*slot));
                let value = expr(loc, local.ty, EK::Load(Box::new(place)));
                *slot = self.locals.len() as u32;
                self.locals.push(local);
                captures.push(Stmt {
                    loc,
                    kind: SK::Init {
                        var: *slot,
                        zero: false,
                        items: vec![(0, value)],
                    },
                });
            }
        }
        Ok(captures)
    }

    pub(super) fn invoke(&mut self, call: Closure<'a>, args: Vec<Expr>, depth: usize) -> Result<Expr> {
        if args.len() != call.params.len() || self.locals.len() > 16384 {
            return Err("Rust closure arity or expansion limit".into());
        }
        let mut nested = call.scope;
        let mut before = vec![];
        let mut patterns = vec![];
        for (param, arg) in call.params.into_iter().zip(args) {
            let ty = param.ty.unwrap_or(arg.ty);
            let arg = self.resolve(arg, ty)?;
            if param.copy {
                // Bind the pattern once all arguments have been evaluated.
                if !memory::is_ref(self.prog, ty) {
                    return Err("expected a reference for a Rust closure pattern".into());
                }
                let elem = self.prog.pointee(ty).unwrap();
                if !self.prog.is_arith(elem) || self.prog.is_atomic(elem) {
                    return Err("unsupported Rust reference pattern in closure".into());
                }
                self.prog.strict_aliasing_off = true;
                let (save, ptr) = self.save("<closure argument>", arg);
                before.push(save);
                let place = expr(ptr.loc, elem, EK::Deref(Box::new(ptr)));
                let value = expr(place.loc, elem, EK::Load(Box::new(place)));
                nested.push(self.locals.len() as u32);
                patterns.push(self.save(param.name, value).0);
            } else {
                nested.push(self.locals.len() as u32);
                before.push(self.save(param.name, arg).0);
            }
        }
        before.extend(patterns);
        let previous = std::mem::replace(&mut self.scope, nested);
        let mut body = call.body;
        let outer = self.control.target.take();
        self.control.labels += 1;
        let outer_exit = self.control.closure.replace(Exit {
            expected: call.ret,
            target: loops::Target::Pending,
            label: format!("<closure {}>", self.control.labels).into(),
        });
        let parsed = self.parse_expr(&mut body, 1, depth + 1);
        let mut exit = std::mem::replace(&mut self.control.closure, outer_exit).unwrap();
        self.control.target = outer;
        self.scope = previous;
        let mut result = parsed?;
        body.done()?;
        let loc = result.loc;
        let diverges = result.ty == expr::NEVER;
        if diverges {
            result = self.resolve(result, VOID)?;
        } else if result.ty != VOID
            && let Some(ty) = call.ret
        {
            result = self.resolve(result, ty)?;
        }
        if !matches!(exit.target, loops::Target::Pending) {
            // An unconditional transfer has no tail value to store.
            let store = if diverges {
                SK::Expr(result)
            } else {
                exit.target.write(self, result)?
            };
            let label = SK::Label(exit.label);
            let read = exit
                .target
                .read(self, loc)
                .unwrap_or_else(|| expr(loc, VOID, EK::Const(0)));
            result = self.control_value(vec![Stmt { loc, kind: store }, Stmt { loc, kind: label }], read);
        }
        if let Some(ty) = call.ret
            && ty != result.ty
        {
            return Err("incompatible Rust closure result".into());
        }
        for save in before.into_iter().rev() {
            result = sequence(save, result);
        }
        Ok(result)
    }

    pub(super) fn call_closure(&mut self, id: u32, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let call = self.closures[&id].clone();
        let mut values = Vec::new();
        while !args.t.is_empty() {
            values.push(self.parse_expr(&mut args, 1, depth + 1)?);
            if !args.eat(",") {
                args.done()?;
            }
        }
        self.invoke(call, values, depth)
    }

    pub(super) fn option_closure(&mut self, x: Expr, name: &str, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let (save, value, flag) = self.unpack(x)?;
        let loc = value.loc;
        if args.t.last().is_some_and(|t| t.text == ",") {
            args.t = &args.t[..args.t.len() - 1];
        }
        // The immediate closure is created after evaluating the receiver.
        // Its body executes only in the selected branch.
        let moved = args.eat("move");
        let mut call = self.closure(args)?;
        let captures = self.capture(&mut call, moved, loc)?;
        let condition = |a: Expr, b: Expr| expr(loc, a.ty, EK::Cond(Box::new(flag.clone()), Box::new(a), Box::new(b)));
        let result = match name {
            "unwrap_or_else" => {
                let default = self.invoke(call, vec![], depth)?;
                let default = self.resolve(default, value.ty)?;
                condition(value, default)
            }
            "is_some_and" | "is_none_or" => {
                let test = self.invoke(call, vec![value], depth)?;
                condition(
                    self.resolve(test, BOOL)?,
                    expr(loc, BOOL, EK::Const(u64::from(name == "is_none_or"))),
                )
            }
            "map" => {
                let out = self.invoke(call, vec![value], depth)?;
                let some = self.make_option(loc, out.ty, Some(out))?;
                let inner = option::payload(self.prog, some.ty).ok_or("unsupported Option mapping")?;
                condition(some, self.make_option(loc, inner, None)?)
            }
            "and_then" => {
                let some = self.invoke(call, vec![value], depth)?;
                let inner = option::payload(self.prog, some.ty).ok_or("expected an Option result")?;
                condition(some, self.make_option(loc, inner, None)?)
            }
            _ => return Err(format!("unsupported Rust closure method '{name}'")),
        };
        Ok(sequence(save, Self::capture_prefix(captures, result)?))
    }
}
