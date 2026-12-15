//! Evaluate scalar items directly from the typed Rust source.
use super::*;
mod eval;

pub(super) use eval::fold;

#[derive(Clone)]
pub(super) struct Function {
    pub ty: Arc<FuncType>,
    body: Option<Arc<Body>>,
}

struct Body {
    tree: Stmt,
    locals: usize,
    control: block_expr::Control,
    core_paths: bool,
}

/// Register signatures before parsing bodies. A call can name a later
/// function or recurse. Both passes may have to wait for an alias or item.
pub(super) struct Functions<'d, 'a> {
    signatures: Vec<(&'d Decl<'a>, String, Cursor<'a>)>,
    bodies: Vec<(&'d Decl<'a>, String, Func)>,
}

impl<'d, 'a> Functions<'d, 'a> {
    pub(super) fn collect(decls: &'d [Decl<'a>]) -> Result<Self> {
        let mut signatures = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for d in decls {
            let mut head = d.head;
            if !head.eat("const") || !head.eat("fn") {
                continue;
            }
            let path = modules::join(&d.module, head.ident()?);
            if !seen.insert(path.clone()) {
                return Err(format!("ambiguous Rust const fn '{path}'"));
            }
            if head.peek() == "(" && d.body.is_some() && d.export.unsupported.is_none() && !d.export.skip_native {
                signatures.push((d, path, head));
            }
        }
        Ok(Self {
            signatures,
            bodies: Vec::new(),
        })
    }

    pub(super) fn len(&self) -> usize {
        2 * self.signatures.len() + self.bodies.len()
    }

    pub(super) fn resolve(&mut self, prog: &mut Program, names: &mut Names) {
        self.signatures.retain(|(d, path, head)| {
            let mut head = *head;
            let mut f = declaration(path.as_str().into(), d.loc);
            if signature(prog, &mut f, &mut head, false, names, &d.module).is_err()
                || !head.t.is_empty()
                || f.ty.params.iter().any(|&t| !prog.is_integer(t))
                || f.ty.ret != VOID && !prog.is_integer(f.ty.ret)
            {
                return true;
            }
            names.const_functions.insert(
                path.clone(),
                Function {
                    ty: f.ty.clone(),
                    body: None,
                },
            );
            self.bodies.push((d, path.clone(), f));
            false
        });
        self.bodies.retain(|(d, path, f)| {
            let mut parser = parser(prog, names, &d.module, f.ty.ret, f.locals.clone());
            let Ok(tree) = parser.block(d.body.unwrap(), true, 0) else {
                return true;
            };
            let body = Body {
                tree,
                locals: parser.locals.len(),
                control: parser.control,
                core_paths: parser.core_paths,
            };
            names.const_functions.get_mut(path).unwrap().body = Some(Arc::new(body));
            false
        });
    }
}

impl<'a> Parser<'_, 'a> {
    /// A private designator in an isolated parser. Never allocate a
    /// linker symbol or reuse a runtime function index for a const call.
    pub(super) fn const_call(
        &mut self,
        loc: Loc,
        path: &str,
        ft: Arc<FuncType>,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let mut values = Vec::new();
        for (i, &ty) in ft.params.iter().enumerate() {
            if i != 0 {
                args.expect(",")?;
            }
            values.push(self.value_at(&mut args, Some(ty), depth + 1)?);
        }
        args.eat(",");
        args.done()?;
        let ret = ft.ret;
        let ty = self.prog.intern(Type::Func(ft));
        let id = self.locals.len() as u32;
        self.locals.push(Local {
            name: "<const fn>".into(),
            ty,
        });
        self.control.const_calls.insert(id, path.into());
        let callee = expr::expr(loc, ty, EK::Local(id));
        Ok(expr::expr(loc, ret, EK::Call(Box::new(callee), values)))
    }
}

fn parser<'p, 'a>(
    prog: &'p mut Program,
    names: &'p Names,
    module: &'a str,
    ret: TypeId,
    locals: Vec<Local>,
) -> Parser<'p, 'a> {
    static EMPTY: std::sync::LazyLock<HashMap<String, (u32, Arc<FuncType>)>> = std::sync::LazyLock::new(HashMap::new);
    Parser {
        control: Default::default(),
        futures: Default::default(),
        async_fns: None,
        poll_methods: None,
        closures: HashMap::new(),
        inferred_arrays: HashMap::new(),
        generics: None,
        module,
        names: std::borrow::Cow::Borrowed(names),
        functions: &EMPTY,
        scope: (0..locals.len() as u32).collect(),
        locals,
        ret,
        unchecked: false,
        core_paths: false,
        overflow_checks: true,
        array_traits: true,
        prog,
    }
}

/// Preserve the assumptions behind a folded value when it passes through
/// other constants, an associated item or a dependency re-export.
#[derive(Clone, Copy)]
pub(super) struct Value {
    pub ty: TypeId,
    pub bits: u64,
    pub core_paths: bool,
}

pub(super) fn evaluate<'a>(
    prog: &mut Program,
    names: &Names,
    module: &'a str,
    ty: TypeId,
    src: &mut Cursor<'a>,
) -> Result<Value> {
    if !prog.is_integer(ty) && !matches!(ty, BOOL | VOID) {
        return Err("expected integer constant".into());
    }
    let mut parser = parser(prog, names, module, ty, vec![]);
    let value = parser.value(src, Some(ty))?;
    finish(parser, value)
}

fn finish(mut parser: Parser<'_, '_>, value: Expr) -> Result<Value> {
    let mut stmt = Stmt {
        loc: value.loc,
        kind: SK::Expr(value),
    };
    parser.finish_numbers(&mut stmt)?;
    parser.finish_control()?;
    let SK::Expr(value) = stmt.kind else { unreachable!() };
    eval::evaluate(&parser, &value)
}

// A nested parser can enter another array type through size_of or
// another inline constant. Limit nesting across parser boundaries.
fn nested(names: &Names) -> Result<Names> {
    if names.const_depth >= 8 {
        return Err("Rust constant nesting limit".into());
    }
    let mut names = names.clone();
    names.const_depth += 1;
    Ok(names)
}

/// Array types, repeat counts and braced const arguments have an
/// independent usize expression. They cannot capture runtime locals.
pub(super) fn length(prog: &mut Program, names: &Names, module: &str, src: Tokens<'_, '_>) -> Result<(u32, bool)> {
    let mut simple = src;
    let length = memory::simple_length(&mut simple, names, module);
    if simple.t.is_empty() {
        return length;
    }
    let mut cursor = Cursor::new(src.t, src.file);
    let value = evaluate(prog, &nested(names)?, module, UINT, &mut cursor)?;
    cursor.done()?;
    let n = u32::try_from(value.bits).map_err(|_| "array length exceeds usize")?;
    Ok((n, value.core_paths))
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn inline_constant(&mut self, body: Cursor<'a>, want: Option<TypeId>) -> Result<Expr> {
        let loc = body.loc();
        let names = nested(&self.names)?;
        let mut inner = parser(self.prog, &names, self.module, want.unwrap_or(VOID), vec![]);
        let value = inner.value_block(body, 0)?;
        // A suffix or a called function can determine the operand's type
        // independently of the enclosing expression's result type.
        let value = if value.ty == expr::INFER {
            inner.resolve(value, want.ok_or("inline Rust constant needs a type")?)?
        } else {
            value
        };
        let value = finish(inner, value)?;
        self.core_paths |= value.core_paths;
        Ok(expr::expr(loc, value.ty, EK::Const(value.bits)))
    }

    pub(super) fn array_length(&mut self, src: Cursor<'a>) -> Result<u32> {
        let (n, core) = length(self.prog, &self.names, self.module, src)?;
        self.core_paths |= core;
        Ok(n)
    }
}

fn read_definition<'a>(
    prog: &mut Program,
    names: &Names,
    module: &'a str,
    mut src: Cursor<'a>,
    anonymous: bool,
) -> Result<Value> {
    src.expect(":")?;
    let ty = if anonymous && src.peek() == "(" {
        src.group("(")?.done()?;
        VOID
    } else {
        src.scalar_type(names, module)?
    };
    src.expect("=")?;
    let v = evaluate(prog, names, module, ty, &mut src)?;
    src.done()?;
    Ok(v)
}

pub(super) fn definition<'a>(prog: &mut Program, names: &Names, module: &'a str, src: Cursor<'a>) -> Result<Value> {
    read_definition(prog, names, module, src, false)
}

pub(super) fn byte(loc: Loc, spelling: &str) -> Result<Expr> {
    let raw = spelling
        .strip_prefix("b'")
        .and_then(|s| s.strip_suffix('\''))
        .ok_or("invalid byte")?;
    let n = match raw.as_bytes() {
        [n] if n.is_ascii() => *n,
        _ => escape(raw)?,
    };
    Ok(Expr {
        loc,
        ty: UCHAR,
        kind: EK::Const(n.into()),
    })
}

pub(super) fn escape(raw: &str) -> Result<u8> {
    Ok(match raw.as_bytes() {
        [b'\\', b'x', a, b] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => {
            u8::from_str_radix(&raw[2..], 16).map_err(|_| "bad character escape")?
        }
        [b'\\', c @ (b'\\' | b'\'' | b'"')] => *c,
        [b'\\', b'0'] => 0,
        [b'\\', b'r'] => 13,
        [b'\\', b'n'] => 10,
        [b'\\', b't'] => 9,
        _ => return Err("unsupported character escape".into()),
    })
}

/// Block items are visible even before their declaration. Reserve every
/// name before evaluating an initializer, so a forward reference can never
/// pick an outer constant of the same name. Closures keep their defining
/// scope, independently of the block evaluating the call.
pub(super) type Scope = Arc<Block>;

#[derive(Default, Clone)]
pub(super) struct Block {
    pub constants: HashMap<String, Option<(TypeId, u64)>>,
    pub imports: HashMap<String, String>,
}

pub(super) fn block_item<'a>(c: &mut Cursor<'a>) -> Result<Option<(&'a str, Cursor<'a>)>> {
    if c.peek() != "const" || !c.t.get(2).is_some_and(|t| t.text == ":") {
        return Ok(None);
    }
    c.next()?;
    let name = c.ident()?;
    let mut src = *c;
    while !c.eat(";") {
        if matches!(c.peek(), "(" | "[" | "{") {
            c.group(c.peek())?;
        } else {
            c.next()?;
        }
    }
    src.t = &src.t[..src.t.len() - c.t.len() - 1];
    Ok(Some((name, src)))
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn named_constant(&mut self, path: &str) -> Result<Option<(TypeId, u64)>> {
        Ok(self.names.constant(path)?.map(|value| {
            self.core_paths |= value.core_paths;
            (value.ty, value.bits)
        }))
    }

    pub(super) fn restore_block_items(&mut self, scope: Scope) {
        if !Arc::ptr_eq(&scope, &self.names.block) {
            self.names.to_mut().block = scope;
        }
    }

    pub(super) fn enter_block_items(&mut self, mut scan: Cursor<'a>) -> Result<Scope> {
        let outer = self.names.block.clone();
        let imports = if scan.t.iter().any(|t| t.text == "use") {
            self.enter_imports(scan)?
        } else {
            Default::default()
        };
        let mut types = if scan.t.iter().any(|t| matches!(t.text, "struct" | "type")) {
            self.block_types(scan, &imports)?
        } else {
            Vec::new()
        };
        if types.is_empty() && !scan.t.iter().any(|t| t.text == "const") {
            return Ok(outer);
        }
        let mut pending = Vec::new();
        let mut anonymous = Vec::new();
        while !scan.t.is_empty() {
            if matches!(scan.peek(), "(" | "[" | "{") {
                scan.group(scan.peek())?;
            } else if types::block_type(scan)? {
                // A const parameter belongs to the declaration, not the block.
                scan.item()?;
            } else if let Some((name, src)) = block_item(&mut scan)? {
                if pending.len() + anonymous.len() >= 256 {
                    return Err("too many Rust block constants".into());
                }
                if self.generics.is_none() {
                    return Err("nested Rust block constants".into());
                }
                if name == "_" {
                    anonymous.push(src);
                    continue;
                }
                if primitive_name(name)
                    || self.names.block.imports.contains_key(&modules::join(self.module, name))
                    || pending.iter().any(|(n, _)| *n == name)
                    || self
                        .scope
                        .iter()
                        .any(|&id| macros::spelling(&self.locals[id as usize].name) == name)
                {
                    return Err(format!("ambiguous Rust block constant '{name}'"));
                }
                Arc::make_mut(&mut self.names.to_mut().block)
                    .constants
                    .insert(name.into(), None);
                pending.push((name, src));
            } else {
                scan.next()?;
            }
        }
        // A field or array length can depend on a later constant, whose
        // type or initializer can itself refer to another local alias.
        for _ in 0..64 {
            let before = pending.len() + types.len();
            types.retain(|item| self.resolve_block_type(item).is_err());
            pending.retain(|&(name, src)| {
                let Ok(value) = definition(self.prog, &self.names, self.module, src) else {
                    return true;
                };
                self.core_paths |= value.core_paths;
                Arc::make_mut(&mut self.names.to_mut().block)
                    .constants
                    .insert(name.into(), Some((value.ty, value.bits)));
                false
            });
            if pending.is_empty() && types.is_empty() {
                if !self.names.types.aliases.is_empty() {
                    aliases::finish(self.names.to_mut());
                }
                // Underscore items bind no name, so all of them can use
                // named constants from anywhere in the enclosing block.
                for src in anonymous {
                    let value = read_definition(self.prog, &self.names, self.module, src, true)?;
                    self.core_paths |= value.core_paths;
                }
                return Ok(outer);
            }
            if before == pending.len() + types.len() {
                break;
            }
        }
        Err("unresolved Rust block types or constants".into())
    }
}
