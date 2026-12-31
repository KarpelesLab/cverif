//! Evaluate constants directly from the typed Rust source.
use super::*;
mod eval;
mod specialize;

pub(super) use specialize::Template;

pub(super) struct Call {
    path: String,
    // A specialization in a Cargo dependency can call private helpers
    // and introduce further specializations in that crate.
    dependency: Option<Box<Names>>,
}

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

const LOCAL_PREFIX: &str = "<const fn ";

struct Source<'a> {
    module: String,
    owner: Option<TypeId>,
    bindings: impls::Bindings<'a>,
    path: String,
    head: Cursor<'a>,
    body: Cursor<'a>,
    loc: Loc,
    c_abi: bool,
}

impl Source<'_> {
    fn in_scope<R>(&self, names: &mut Names, read: impl FnOnce(&Names) -> Result<R>) -> Result<R> {
        if self.path.starts_with(LOCAL_PREFIX) {
            let mut scoped = nested(names)?;
            scoped.current_impl = None;
            return read(&scoped);
        }
        let Some(owner) = self.owner else { return read(names) };
        let context = names.associated.context.clone();
        impls::with_scope(names, &self.module, &self.bindings, owner, context, read)
    }
}

/// Register signatures before parsing bodies. A call can name a later
/// function or recurse. Both passes may have to wait for an alias or item.
#[derive(Default)]
pub(super) struct Functions<'a> {
    seen: std::collections::HashSet<String>,
    signatures: Vec<Source<'a>>,
    bodies: Vec<(Source<'a>, Func)>,
}

impl<'a> Functions<'a> {
    pub(super) fn collect(names: &mut Names, decls: &[Decl<'a>]) -> Result<Self> {
        let mut functions = Self::default();
        for d in decls {
            functions.register(names, d)?;
        }
        Ok(functions)
    }

    fn register(&mut self, names: &mut Names, d: &Decl<'a>) -> Result<()> {
        let mut head = d.head;
        if !head.eat("const") {
            return Ok(());
        }
        let c_abi = head.eat("extern");
        if c_abi {
            head.eat("\"C\"");
        }
        if !head.eat("fn") {
            return Ok(());
        }
        let path = names.item_path(d.owner, None, &d.module, head.ident()?);
        if !self.seen.insert(path.clone()) {
            return Err(format!("ambiguous Rust const fn '{path}'"));
        }
        let Some(body) = d.body else { return Ok(()) };
        if d.export.unsupported.is_some() || d.export.skip_native {
            return Ok(());
        }
        generic::erase_lifetimes(&mut head);
        if head.peek() == "<" && d.interface.is_none() && d.export.symbol.is_none() {
            // A record parameter needs the original impl's trait bounds.
            // Only store scalar substitutions until those are available.
            if d.bindings.iter().any(|(_, arg)| names.types.is_struct(arg.ty)) {
                return Ok(());
            }
            let mut template = Template::new(&d.module, head, body, d.loc, c_abi);
            template.owner = d.owner;
            template.bindings = d
                .bindings
                .iter()
                .map(|(p, arg)| (p.param.name.to_owned(), arg.clone()))
                .collect();
            names.const_templates.insert(path, Arc::new(template));
        } else if head.peek() == "(" {
            self.signatures.push(Source {
                module: d.module.clone(),
                owner: d.owner,
                bindings: d.bindings.clone(),
                path,
                head,
                body,
                loc: d.loc,
                c_abi,
            });
        }
        Ok(())
    }

    pub(super) fn inherent(
        &mut self,
        names: &mut Names,
        d: &Decl<'a>,
        owner: TypeId,
        bindings: &impls::Bindings<'a>,
    ) -> Result<()> {
        if !d.body.is_some_and(|body| body.t.iter().any(|t| t.text == "const")) {
            return Ok(());
        }
        for (name, mut item) in methods::members(d, owner, None, &mut String::new())? {
            if item.head.peek() != "const" {
                continue;
            }
            let path = names.item_path(Some(owner), None, &d.module, name);
            names.associated.method(path, None);
            methods::specialize(&mut item, bindings, names)?;
            self.register(names, &item)?;
        }
        Ok(())
    }

    // Initializers can depend on later block constants. Refresh the
    // templates for this block on each pass, then freeze their scope
    // before entering any nested block that could shadow those items.
    fn block_scope(&self, names: &mut Names) {
        for path in &self.seen {
            if let Some(template) = names.const_templates.get_mut(path) {
                Arc::make_mut(template).scope = names.block.clone();
            }
        }
    }

    pub(super) fn len(&self) -> usize {
        2 * self.signatures.len() + self.bodies.len()
    }

    pub(super) fn resolve(&mut self, prog: &mut Program, names: &mut Names) {
        for d in std::mem::take(&mut self.signatures) {
            let mut head = d.head;
            let mut f = declaration(d.path.as_str().into(), d.loc);
            let result = d.in_scope(names, |scoped| {
                signature(prog, &mut f, &mut head, d.c_abi, scoped, &d.module)?.returning()
            });
            if result.is_err()
                || !head.t.is_empty()
                || f.ty.params.iter().any(|&t| !supported(prog, t))
                || f.ty.ret != VOID && !supported(prog, f.ty.ret)
            {
                self.signatures.push(d);
                continue;
            }
            names.const_functions.insert(
                d.path.clone(),
                Function {
                    ty: f.ty.clone(),
                    body: None,
                },
            );
            self.bodies.push((d, f));
        }
        self.bodies.retain(|(d, f)| {
            let Ok((body, nested)) = d.in_scope(names, |scoped| {
                let mut parser = parser(prog, scoped, &d.module, f.ty.ret, f.locals.clone());
                let tree = parser.block(d.body, true, 0)?;
                let body = Body {
                    tree,
                    locals: parser.locals.len(),
                    control: parser.control,
                    core_paths: parser.core_paths,
                };
                // Calls in this body refer to private paths. Preserve the
                // nested functions without exporting their lexical aliases.
                let nested = match parser.names {
                    std::borrow::Cow::Owned(inner) => Some(inner.const_functions),
                    _ => None,
                };
                Ok((body, nested))
            }) else {
                return true;
            };
            if let Some(nested) = nested
                && nested.len() > names.const_functions.len()
            {
                names.const_functions.extend(nested);
            }
            names.const_functions.get_mut(&d.path).unwrap().body = Some(Arc::new(body));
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
        let call = Call {
            path: path.into(),
            dependency: None,
        };
        Ok(self.const_invocation(loc, call, ft, values))
    }

    fn const_invocation(&mut self, loc: Loc, call: Call, ft: Arc<FuncType>, values: Vec<Expr>) -> Expr {
        let ret = ft.ret;
        let ty = self.prog.intern(Type::Func(ft));
        let id = self.locals.len() as u32;
        self.locals.push(Local {
            name: "<const fn>".into(),
            ty,
        });
        self.control.const_calls.insert(id, call);
        let callee = expr::expr(loc, ty, EK::Local(id));
        expr::expr(loc, ret, EK::Call(Box::new(callee), values))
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
        vector_lengths: HashMap::new(),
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
        imports_alone: false,
        prog,
    }
}

/// Preserve the assumptions behind a folded value when it passes through
/// other constants, an associated item or a dependency re-export.
#[derive(Clone, Copy)]
pub(super) struct Value<T = u64> {
    pub ty: TypeId,
    pub bits: T,
    pub core_paths: bool,
}

#[derive(Clone)]
pub(super) enum Data {
    Scalar(u64),
    Array(Arc<[u64]>),
    Literal(Arc<[u8]>),
}

pub(super) type Item = Value<Data>;

impl Item {
    pub(super) fn new_scalar(ty: TypeId, bits: u64, core_paths: bool) -> Self {
        Self {
            ty,
            bits: Data::Scalar(bits),
            core_paths,
        }
    }

    pub(super) fn scalar(&self) -> Option<Value> {
        let Data::Scalar(bits) = self.bits else { return None };
        Some(Value {
            ty: self.ty,
            bits,
            core_paths: self.core_paths,
        })
    }
}

fn supported(prog: &Program, ty: TypeId) -> bool {
    prog.is_arith(ty)
        || memory::fixed(prog, ty).is_some_and(|(elem, n)| prog.is_arith(elem) && n <= memory::MAX_ELEMENTS)
}

pub(super) fn evaluate<'a>(
    prog: &mut Program,
    names: &Names,
    module: &'a str,
    ty: TypeId,
    src: &mut Cursor<'a>,
) -> Result<Value> {
    item(prog, names, module, ty, src)?
        .scalar()
        .ok_or_else(|| "expected a scalar Rust constant".into())
}

pub(super) fn item<'a>(
    prog: &mut Program,
    names: &Names,
    module: &'a str,
    ty: TypeId,
    src: &mut Cursor<'a>,
) -> Result<Item> {
    let borrowed = string::byte_view(prog, ty);
    if borrowed && src.t.len() == 1 && string::is_literal(src.peek()) {
        let data = string::borrowed_literal(prog, ty, src.next()?)?;
        return Ok(Item {
            ty,
            bits: Data::Literal(data),
            core_paths: false,
        });
    }
    // Use normal type checking and name resolution for a borrowed
    // constant, including array-to-slice coercions. The evaluator only
    // accepts a reference whose bytes come directly from a literal.
    if ty != VOID && !borrowed && !supported(prog, ty) {
        return Err("unsupported Rust constant type".into());
    }
    let mut parser = parser(prog, names, module, ty, vec![]);
    let value = parser.value(src, Some(ty))?;
    finish(parser, value)
}

fn finish(mut parser: Parser<'_, '_>, value: Expr) -> Result<Item> {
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
pub(super) fn nested(names: &Names) -> Result<Names> {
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
        let value = if infer::untyped(value.ty) || value.ty == expr::INFER_ARRAY {
            inner.resolve(value, want.ok_or("inline Rust constant needs a type")?)?
        } else {
            value
        };
        let value = finish(inner, value)?;
        self.constant_expr(loc, value)
    }

    /// The explicit const argument of chunk and window methods.
    pub(super) fn array_length_argument(&mut self, c: &mut Cursor<'a>) -> Result<u32> {
        c.expect("<")?;
        let n = if c.peek() == "{" {
            let mut group = *c;
            let body = c.group("{")?;
            group.t = &group.t[..body.t.len() + 2];
            self.array_length(group)?
        } else {
            let (n, core) = memory::simple_length(c, &self.names, self.module)?;
            self.core_paths |= core;
            n
        };
        c.eat(",");
        c.expect(">")?;
        Ok(n)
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
) -> Result<Item> {
    src.expect(":")?;
    let ty = if anonymous && src.peek() == "(" {
        src.group("(")?.done()?;
        VOID
    } else {
        src.ty(prog, names, module)?
    };
    src.expect("=")?;
    let v = item(prog, names, module, ty, &mut src)?;
    src.done()?;
    Ok(v)
}

pub(super) fn definition<'a>(prog: &mut Program, names: &Names, module: &'a str, src: Cursor<'a>) -> Result<Item> {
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
    pub constants: HashMap<String, Option<Item>>,
    pub imports: HashMap<String, String>,
}

pub(super) fn block_function(c: Cursor<'_>) -> bool {
    c.peek() == "const" && c.t.get(1).is_some_and(|t| t.text == "fn")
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
    pub(super) fn named_constant(&mut self, loc: Loc, path: &str) -> Result<Option<Expr>> {
        if let Some((ty, name)) = self.names.integer_limit(path) {
            self.core_paths = true;
            return self.integer_item(loc, ty, name).map(Some);
        }
        self.names
            .constant(path)?
            .map(|value| self.constant_expr(loc, value))
            .transpose()
    }

    pub(super) fn constant_expr(&mut self, loc: Loc, value: Item) -> Result<Expr> {
        self.core_paths |= value.core_paths;
        match value.bits {
            Data::Scalar(n) => Ok(expr::expr(loc, value.ty, EK::Const(n))),
            Data::Literal(data) => {
                // Each use is a new literal occurrence. Share the bytes, but
                // never presume that rustc will reuse one address.
                let literal = self.string_data(loc, data, !memory::is_str(self.prog, value.ty))?;
                self.resolve(literal, value.ty)
            }
            Data::Array(values) if self.generics.is_none() => {
                // A loop may index a named table on every iteration. Keep
                // its evaluated value instead of rebuilding every element.
                let id = self.locals.len() as u32;
                self.locals.push(Local {
                    name: "<const array>".into(),
                    ty: value.ty,
                });
                self.control.const_arrays.insert(id, Data::Array(values));
                let place = expr::expr(loc, value.ty, EK::Local(id));
                Ok(expr::expr(loc, value.ty, EK::Load(Box::new(place))))
            }
            Data::Array(values) => {
                // Each use of a constant denotes a fresh value, even if
                // another local initialized from it has since been mutated.
                let (elem, _) = memory::fixed(self.prog, value.ty).ok_or("invalid Rust array constant")?;
                let items = values.iter().map(|&v| expr::expr(loc, elem, EK::Const(v))).collect();
                self.array_values(loc, elem, items, None)
            }
        }
    }

    pub(super) fn restore_block_items(&mut self, scope: Scope) {
        if !Arc::ptr_eq(&scope, &self.names.block) {
            self.names.to_mut().block = scope;
        }
    }

    // Reserve a private name before parsing signatures or initializers.
    // Qualified paths bypass the block imports and still see module items.
    fn register_block_function(
        &mut self,
        functions: &mut Functions<'a>,
        scan: &mut Cursor<'a>,
        scope: usize,
    ) -> Result<()> {
        let loc = scan.loc();
        let (mut head, body) = scan.item()?;
        head.expect("const")?;
        head.expect("fn")?;
        let name = head.ident()?;
        let key = modules::join(self.module, name);
        let path = format!("{LOCAL_PREFIX}{scope}>::{name}");
        if !matches!(head.peek(), "(" | "<")
            || primitive_name(name)
            || matches!(name, "core" | "std" | "Self" | "_")
            || functions.seen.len() >= 256
            || !functions.seen.insert(path.clone())
            || self.names.block.constants.contains_key(name)
            || self
                .names
                .block
                .imports
                .get(&key)
                .is_some_and(|p| !p.starts_with(LOCAL_PREFIX))
            || self
                .scope
                .iter()
                .any(|&id| macros::spelling(&self.locals[id as usize].name) == name)
        {
            return Err(format!("ambiguous or unsupported Rust block function '{name}'"));
        }
        Arc::make_mut(&mut self.names.to_mut().block)
            .imports
            .insert(key, path.clone());
        let body = body.ok_or("missing Rust block function body")?;
        generic::erase_lifetimes(&mut head);
        if head.peek() == "<" {
            let template = Template::new(self.module, head, body, loc, false);
            self.names.to_mut().const_templates.insert(path, Arc::new(template));
            return Ok(());
        }
        functions.signatures.push(Source {
            module: self.module.into(),
            owner: None,
            bindings: Vec::new(),
            path,
            head,
            body,
            loc,
            c_abi: false,
        });
        Ok(())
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
        let mut functions = Functions::default();
        let scope = self.names.const_functions.len() + self.names.const_templates.len();
        let mut pending = Vec::new();
        let mut anonymous = Vec::new();
        while !scan.t.is_empty() {
            if matches!(scan.peek(), "(" | "[" | "{") {
                scan.group(scan.peek())?;
            } else if types::block_type(scan)? {
                // A const parameter belongs to the declaration, not the block.
                scan.item()?;
            } else if block_function(scan) {
                self.register_block_function(&mut functions, &mut scan, scope)?;
            } else if let Some((name, src)) = block_item(&mut scan)? {
                if pending.len() + anonymous.len() >= 256 {
                    return Err("too many Rust block constants".into());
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
            let before = pending.len() + types.len() + functions.len();
            if !functions.seen.is_empty() {
                functions.block_scope(self.names.to_mut());
            }
            if functions.len() != 0 {
                functions.resolve(self.prog, self.names.to_mut());
            }
            types.retain(|item| self.resolve_block_type(item).is_err());
            pending.retain(|&(name, src)| {
                let Ok(names) = nested(&self.names) else { return true };
                let Ok(value) = definition(self.prog, &names, self.module, src) else {
                    return true;
                };
                self.core_paths |= value.core_paths;
                Arc::make_mut(&mut self.names.to_mut().block)
                    .constants
                    .insert(name.into(), Some(value));
                false
            });
            if pending.is_empty() && types.is_empty() && functions.len() == 0 {
                if !functions.seen.is_empty() {
                    functions.block_scope(self.names.to_mut());
                }
                if !self.names.types.aliases.is_empty() {
                    aliases::finish(self.names.to_mut());
                }
                // Underscore items bind no name, so all of them can use
                // named constants from anywhere in the enclosing block.
                for src in anonymous {
                    let value = read_definition(self.prog, &nested(&self.names)?, self.module, src, true)?;
                    self.core_paths |= value.core_paths;
                }
                return Ok(outer);
            }
            if before == pending.len() + types.len() + functions.len() {
                break;
            }
        }
        Err("unresolved Rust block types or constants".into())
    }
}
