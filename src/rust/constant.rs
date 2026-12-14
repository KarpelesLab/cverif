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

pub(super) fn evaluate<'a>(
    prog: &mut Program,
    names: &Names,
    module: &'a str,
    ty: TypeId,
    src: &mut Cursor<'a>,
) -> Result<u64> {
    if !prog.is_integer(ty) && ty != BOOL {
        return Err("expected integer constant".into());
    }
    let mut parser = Parser {
        control: Default::default(),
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
    fold(prog, &expr).ok_or_else(|| "unsupported Rust constant expression".into())
}

pub(super) fn definition<'a>(
    prog: &mut Program,
    names: &Names,
    module: &'a str,
    mut src: Cursor<'a>,
) -> Result<(TypeId, u64)> {
    src.expect(":")?;
    let ty = src.scalar_type(names, module)?;
    src.expect("=")?;
    let v = evaluate(prog, names, module, ty, &mut src)?;
    src.done()?;
    Ok((ty, v))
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
pub(super) type Scope = Arc<HashMap<String, Option<(TypeId, u64)>>>;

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
    pub(super) fn restore_constants(&mut self, scope: Scope) {
        if !Arc::ptr_eq(&scope, &self.names.block_constants) {
            self.names.to_mut().block_constants = scope;
        }
    }

    pub(super) fn enter_constants(&mut self, mut scan: Cursor<'a>) -> Result<Scope> {
        let outer = self.names.block_constants.clone();
        if !scan.t.iter().any(|t| t.text == "const") {
            return Ok(outer);
        }
        let mut pending = Vec::new();
        while !scan.t.is_empty() {
            if matches!(scan.peek(), "(" | "[" | "{") {
                scan.group(scan.peek())?;
            } else if let Some((name, src)) = block_item(&mut scan)? {
                if self.generics.is_none()
                    || name == "_"
                    || primitive_name(name)
                    || pending.iter().any(|(n, _)| *n == name)
                    || self
                        .scope
                        .iter()
                        .any(|&id| macros::spelling(&self.locals[id as usize].name) == name)
                {
                    return Err(format!("ambiguous Rust block constant '{name}'"));
                }
                if pending.len() >= 256 {
                    return Err("too many Rust block constants".into());
                }
                Arc::make_mut(&mut self.names.to_mut().block_constants).insert(name.into(), None);
                pending.push((name, src));
            } else {
                scan.next()?;
            }
        }
        for _ in 0..64 {
            let before = pending.len();
            pending.retain(|&(name, src)| {
                let Ok(value) = definition(self.prog, &self.names, self.module, src) else {
                    return true;
                };
                Arc::make_mut(&mut self.names.to_mut().block_constants).insert(name.into(), Some(value));
                false
            });
            if pending.is_empty() {
                return Ok(outer);
            }
            if before == pending.len() {
                break;
            }
        }
        Err("unresolved Rust block constants".into())
    }
}
