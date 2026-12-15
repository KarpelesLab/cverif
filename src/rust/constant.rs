//! Evaluate scalar items from the original, typed expression. A valid Rust
//! constant cannot reach a panicking operation. Truncate or sign-extend at
//! each operand's own width, including when widening a signed value.
use super::*;

fn narrow(p: &Program, ty: TypeId, n: u64) -> u64 {
    let shift = 64 - p.bits(ty);
    if p.is_signed(ty) {
        ((n << shift) as i64 >> shift) as u64
    } else {
        (n << shift) >> shift
    }
}

pub(super) fn fold(p: &Program, e: &Expr) -> Option<u64> {
    // A local whose type is still being inferred is not a constant.
    p.types.get(e.ty as usize)?;
    if !p.is_integer(e.ty) && e.ty != BOOL {
        return None;
    }
    let val = |x: &Expr| fold(p, x);
    let n = match &e.kind {
        EK::Const(n) => *n,
        EK::Cast(x) => val(x)?,
        EK::Neg(x) => val(x)?.wrapping_neg(),
        EK::LogNot(x) => (val(x)? == 0) as u64,
        EK::BitNot(x) => !val(x)?,
        EK::LogAnd(a, b) => (val(a)? != 0 && val(b)? != 0) as u64,
        EK::LogOr(a, b) => (val(a)? != 0 || val(b)? != 0) as u64,
        EK::Cond(c, a, b) => val(if val(c)? != 0 { a } else { b })?,
        EK::Bin(op, a, b) => {
            use BinOp::*;
            let (x, y) = (val(a)?, val(b)?);
            let (sx, sy) = (x as i64, y as i64);
            let signed = p.is_signed(a.ty);
            match op {
                Add => x.wrapping_add(y),
                Sub => x.wrapping_sub(y),
                Mul => x.wrapping_mul(y),
                Div if signed => sx.checked_div(sy)? as u64,
                Rem if signed => sx.checked_rem(sy)? as u64,
                Div => x.checked_div(y)?,
                Rem => x.checked_rem(y)?,
                And => x & y,
                Or => x | y,
                Xor => x ^ y,
                Shl => x.checked_shl(y.try_into().ok()?)?,
                Shr if signed => sx.checked_shr(y.try_into().ok()?)? as u64,
                Shr => x.checked_shr(y.try_into().ok()?)?,
                Eq => (x == y) as u64,
                Ne => (x != y) as u64,
                Lt if signed => (sx < sy) as u64,
                Le if signed => (sx <= sy) as u64,
                Lt => (x < y) as u64,
                Le => (x <= y) as u64,
                CheckedIndex { .. } => return None,
            }
        }
        _ => return None,
    };
    Some(narrow(p, e.ty, n))
}

// Assert macros go through normal macro and path resolution. Only accept
// calls to the internal assertion primitive, and require the actual
// condition to hold at compile time. Never drop an unevaluated initializer.
fn check_unit(prog: &Program, value: &Expr) -> Result<()> {
    if value.ty == VOID {
        match &value.kind {
            EK::Const(0) => return Ok(()),
            EK::Comma(a, b) => {
                check_unit(prog, a)?;
                return check_unit(prog, b);
            }
            EK::Cond(c, a, b) => {
                let test = fold(prog, c).ok_or("unresolved Rust constant condition")?;
                return check_unit(prog, if test != 0 { a } else { b });
            }
            EK::Call(callee, args) => {
                if let EK::Addr(target) = &callee.kind
                    && let EK::Func(id) = target.kind
                    && matches!(
                        &*prog.funcs[id as usize].name,
                        "__builtin_rust.assert" | "__builtin_rust.assert_fmt"
                    )
                    && let [test] = args.as_slice()
                {
                    return match fold(prog, test) {
                        Some(1) => Ok(()),
                        Some(_) => Err("Rust constant assertion failed".into()),
                        None => Err("unresolved Rust constant assertion".into()),
                    };
                }
            }
            _ => {}
        }
    }
    Err("unsupported Rust unit constant".into())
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
    let mut parser = Parser {
        control: Default::default(),
        futures: Default::default(),
        async_fns: None,
        poll_methods: None,
        closures: HashMap::new(),
        inferred_arrays: HashMap::new(),
        generics: None,
        module,
        names: std::borrow::Cow::Borrowed(names),
        functions: &HashMap::new(),
        locals: vec![],
        scope: vec![],
        ret: ty,
        unchecked: false,
        core_paths: false,
        overflow_checks: false,
        array_traits: true,
        prog,
    };
    let expr = parser.value(src, Some(ty))?;
    let n = if ty == VOID {
        check_unit(parser.prog, &expr)?;
        0
    } else {
        fold(parser.prog, &expr).ok_or("unsupported Rust constant expression")?
    };
    Ok(Value {
        ty,
        bits: n,
        core_paths: parser.core_paths,
    })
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
