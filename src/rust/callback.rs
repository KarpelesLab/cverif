//! Calls through Rust function pointers. Limit signatures to scalar word
//! types whose transfer is identical under the native and C conventions.
//! The shared call machinery compares the target as well as the arguments.

use super::{block_expr::sequence, expr::expr, *};

fn word(ty: TypeId) -> Result<TypeId> {
    if matches!(ty, UINT | INT) {
        Ok(ty)
    } else {
        Err("unsupported Rust callback parameter or result".into())
    }
}

impl Tokens<'_, '_> {
    pub(super) fn callback_type(&mut self, prog: &mut Program, names: &Names, module: &str) -> Result<TypeId> {
        self.eat("unsafe");
        if self.eat("extern") {
            self.eat("\"C\"");
        }
        self.expect("fn")?;
        let mut args = self.group("(")?;
        let mut params = Vec::new();
        while !args.t.is_empty() {
            if args.t.get(1).is_some_and(|t| t.text == ":") {
                args.ident()?;
                args.expect(":")?;
            }
            params.push(word(args.scalar_type(names, module)?)?);
            if !args.eat(",") {
                args.done()?;
            }
        }
        let ret = if !self.eat("->") {
            VOID
        } else if self.peek() == "(" {
            self.group("(")?.done()?;
            VOID
        } else {
            word(self.scalar_type(names, module)?)?
        };
        let ft = Arc::new(FuncType {
            ret,
            params,
            proto: true,
            variadic: false,
            nonsecure: false,
        });
        let ty = prog.intern(Type::Func(ft));
        Ok(prog.ptr_to(ty))
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn function_item(&mut self, loc: Loc, path: &str) -> Result<Expr> {
        let (id, ft) = if path.starts_with('@') {
            self.names.dependency_function(path)?
        } else {
            self.functions.get(path).cloned()
        }
        .ok_or_else(|| format!("unknown Rust name '{path}'"))?;
        let f = &self.prog.funcs[id as usize];
        if f.unsupported.is_some() || f.name.starts_with("__builtin_") || ft.variadic {
            return Err(format!("unsupported Rust function item '{path}'"));
        }
        // Reifying a tracked function uses a shim which supplies its
        // own location. Its address is not the direct call target.
        if self.prog.rust.get(&id).is_some_and(|a| a.track_caller) {
            return Err("Rust track_caller function pointer shim".into());
        }
        for &ty in &ft.params {
            word(ty)?;
        }
        if ft.ret != VOID {
            word(ft.ret)?;
        }
        let ty = self.prog.intern(Type::Func(ft));
        let fun = expr(loc, ty, EK::Func(id));
        Ok(expr(loc, self.prog.ptr_to(ty), EK::Addr(Box::new(fun))))
    }

    pub(super) fn call_pointer(&mut self, ptr: Expr, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let loc = ptr.loc;
        let ft = match self.prog.types.get(ptr.ty as usize) {
            Some(Type::Ptr(ty)) => match self.prog.ty(*ty) {
                Type::Func(ft) => ft.clone(),
                _ => return Err("expected a function pointer".into()),
            },
            _ => return Err("unsupported Rust callable value".into()),
        };
        let mut values = Vec::new();
        for (i, &ty) in ft.params.iter().enumerate() {
            if i > 0 {
                args.expect(",")?;
            }
            let value = self.parse_expr(&mut args, 1, depth + 1)?;
            values.push(self.resolve(value, ty)?);
        }
        args.eat(",");
        args.done()?;
        // Rust reads the function pointer before evaluating the arguments,
        // including an argument that changes the pointer's source local.
        if self.effects(&ptr) || values.iter().any(|x| self.effects(x)) {
            let (save, read) = self.save("<callback>", ptr);
            Ok(sequence(save, self.ordered_call(loc, ft.ret, read, values)))
        } else {
            Ok(self.ordered_call(loc, ft.ret, ptr, values))
        }
    }
}
