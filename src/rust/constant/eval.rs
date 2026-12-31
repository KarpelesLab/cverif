//! Evaluate constants from the original, typed expression. A valid Rust
//! constant cannot reach a panicking operation. Truncate or sign-extend at
//! each operand's own width, including when widening a signed value.
mod array;
use super::*;
use crate::fp::{self, Fmt, FpOp};

fn narrow(p: &Program, ty: TypeId, n: u64) -> u64 {
    let shift = 64 - p.bits(ty);
    if p.is_signed(ty) {
        ((n << shift) as i64 >> shift) as u64
    } else {
        (n << shift) >> shift
    }
}

enum Flow {
    Invalid,
    Assertion,
    Return(Data),
    Break,
    Continue,
}
use Flow::Invalid;
type Eval<T> = std::result::Result<T, Flow>;

struct Frame<'a> {
    names: Option<&'a Names>,
    control: Option<&'a block_expr::Control>,
    locals: Vec<Option<Data>>,
    prev: Option<u64>,
}

struct EvalContext<'a> {
    prog: &'a Program,
    core_paths: bool,
    remaining: usize,
}

/// Pattern and asm operands must remain pure. In particular they cannot
/// access any of the containing function's locals or evaluate calls.
pub(in crate::rust) fn fold(prog: &Program, e: &Expr) -> Option<u64> {
    let mut frame = Frame {
        names: None,
        control: None,
        locals: Vec::new(),
        prev: None,
    };
    let mut ctx = EvalContext {
        prog,
        core_paths: false,
        remaining: 65536,
    };
    ctx.expr(&mut frame, e, 0).ok()
}

pub(super) fn evaluate(parser: &Parser<'_, '_>, e: &Expr) -> Result<Item> {
    let mut frame = Frame {
        names: Some(&parser.names),
        control: Some(&parser.control),
        locals: vec![None; parser.locals.len()],
        prev: None,
    };
    let mut ctx = EvalContext {
        prog: parser.prog,
        core_paths: parser.core_paths,
        remaining: 65536,
    };
    let bits = ctx.value(&mut frame, e, 0).map_err(|flow| match flow {
        Flow::Assertion => "Rust constant assertion failed",
        _ => "unsupported Rust constant expression",
    })?;
    Ok(Value {
        ty: e.ty,
        bits,
        core_paths: ctx.core_paths,
    })
}

impl Data {
    fn scalar(self) -> Eval<u64> {
        let Self::Scalar(n) = self else { return Err(Invalid) };
        Ok(n)
    }
}

fn local(place: &Expr) -> Eval<usize> {
    let EK::Local(id) = place.kind else { return Err(Invalid) };
    Ok(id as usize)
}

impl EvalContext<'_> {
    // Bound the entire evaluation, including nested calls and loops.
    fn step(&mut self, depth: usize) -> Eval<()> {
        if depth >= 192 {
            return Err(Invalid);
        }
        self.remaining = self.remaining.checked_sub(1).ok_or(Invalid)?;
        Ok(())
    }

    fn stmt(&mut self, f: &mut Frame<'_>, s: &Stmt, depth: usize) -> Eval<()> {
        self.step(depth)?;
        let d = depth + 1;
        match &s.kind {
            SK::Empty => {}
            SK::Expr(x) => {
                self.value(f, x, d)?;
            }
            SK::Init {
                var,
                zero: false,
                items,
            } => {
                let [(0, value)] = items.as_slice() else {
                    return Err(Invalid);
                };
                let value = self.value(f, value, d)?;
                *f.locals.get_mut(*var as usize).ok_or(Invalid)? = Some(value);
            }
            SK::Block(stmts) => {
                for s in stmts {
                    self.stmt(f, s, d)?;
                }
            }
            SK::If(test, yes, no) => {
                if self.expr(f, test, d)? != 0 {
                    self.stmt(f, yes, d)?;
                } else if let Some(no) = no {
                    self.stmt(f, no, d)?;
                }
            }
            SK::While(test, body) => {
                while self.expr(f, test, d)? != 0 {
                    match self.stmt(f, body, d) {
                        Ok(()) | Err(Flow::Continue) => {}
                        Err(Flow::Break) => break,
                        Err(other) => return Err(other),
                    }
                }
            }
            SK::Break => return Err(Flow::Break),
            SK::Continue => return Err(Flow::Continue),
            SK::Return(x) => {
                return Err(Flow::Return(match x {
                    Some(x) => self.value(f, x, d)?,
                    None => Data::Scalar(0),
                }));
            }
            _ => return Err(Invalid),
        }
        Ok(())
    }

    fn expr(&mut self, f: &mut Frame<'_>, e: &Expr, depth: usize) -> Eval<u64> {
        self.value(f, e, depth)?.scalar()
    }

    fn value(&mut self, f: &mut Frame<'_>, e: &Expr, depth: usize) -> Eval<Data> {
        self.step(depth)?;
        let p = self.prog;
        p.types.get(e.ty as usize).ok_or(Invalid)?;
        if f.control.is_some()
            && let Some(bytes) = string::literal_data(p, e)
        {
            return Ok(Data::Literal(bytes.clone()));
        }
        if !p.is_integer(e.ty) && !(f.control.is_some() && (e.ty == VOID || supported(p, e.ty))) {
            return Err(Invalid);
        }
        match self.operation(f, e, depth + 1)? {
            Data::Scalar(n) if p.is_arith(e.ty) => Ok(Data::Scalar(narrow(p, e.ty, n))),
            Data::Scalar(_) if e.ty == VOID => Ok(Data::Scalar(0)),
            Data::Array(values) if memory::fixed(p, e.ty).is_some_and(|(_, n)| n as usize == values.len()) => {
                Ok(Data::Array(values))
            }
            _ => Err(Invalid),
        }
    }

    fn operation(&mut self, f: &mut Frame<'_>, e: &Expr, d: usize) -> Eval<Data> {
        let p = self.prog;
        let n = match &e.kind {
            EK::Const(n) => *n,
            EK::Cast(x) => cast(p, x.ty, e.ty, self.expr(f, x, d)?)?,
            EK::Neg(x) if p.is_float(x.ty) => self.expr(f, x, d)? ^ Fmt::of(p.bits(x.ty)).sign_bit(),
            EK::Neg(x) => self.expr(f, x, d)?.wrapping_neg(),
            EK::LogNot(x) => (self.expr(f, x, d)? == 0) as u64,
            EK::BitNot(x) => !self.expr(f, x, d)?,
            EK::LogAnd(a, b) => (self.expr(f, a, d)? != 0 && self.expr(f, b, d)? != 0) as u64,
            EK::LogOr(a, b) => (self.expr(f, a, d)? != 0 || self.expr(f, b, d)? != 0) as u64,
            EK::Cond(c, a, b) => {
                let chosen = if self.expr(f, c, d)? != 0 { a } else { b };
                return self.value(f, chosen, d);
            }
            EK::Bin(op, a, b) => {
                let (x, y) = (self.expr(f, a, d)?, self.expr(f, b, d)?);
                binary(p, a.ty, *op, x, y).ok_or(Invalid)?
            }
            EK::Comma(a, b) if f.control.is_some() => {
                self.value(f, a, d)?;
                return self.value(f, b, d);
            }
            EK::Load(place) if f.control.is_some() => {
                // A scalar field of an immediate tuple, for example
                // x.overflowing_pow(n).1. Evaluate every item in order,
                // including operands saved when computing the first field.
                if let EK::Member(base, offset) = &place.kind
                    && types::is_tuple(p, base.ty)
                    && let EK::Compound { zero: false, items, .. } = &base.kind
                {
                    let mut result = None;
                    for (at, value) in items {
                        let n = self.expr(f, value, d)?;
                        if at == offset && value.ty == e.ty {
                            result = Some(Data::Scalar(n));
                        }
                    }
                    return result.ok_or(Invalid);
                }
                if let EK::PtrAdd(array, index, 0) = &place.kind {
                    // For a local, evaluate the index before reading the
                    // element. The index itself can mutate the array.
                    if matches!(&array.kind, EK::Load(base) if matches!(base.kind, EK::Local(_))) {
                        return self.destination(f, place, d)?.read(f);
                    }
                    let values = self.value(f, array, d)?;
                    return values.element(self.expr(f, index, d)? as usize);
                }
                if memory::fixed(p, e.ty).is_some() && !matches!(place.kind, EK::Local(_)) {
                    return self.array(f, place, d);
                }
                let id = local(place)?;
                let pending = &f.control.ok_or(Invalid)?.pending;
                if let Ok(i) = pending.binary_search_by_key(&id, |(key, _)| *key as usize) {
                    for stmt in &pending[i].1.stmts {
                        self.stmt(f, stmt, d)?;
                    }
                    0
                } else {
                    return array::Place::Local(id).read(f);
                }
            }
            EK::Assign(place, x) if f.control.is_some() => {
                let value = self.value(f, x, d)?;
                let target = self.destination(f, place, d)?;
                self.store(f, target, value.clone())?;
                return Ok(value);
            }
            EK::AssignOp(place, x, post) if f.control.is_some() => {
                let target = self.destination(f, place, d)?;
                let old = target.read(f)?.scalar()?;
                let outer = f.prev.replace(old);
                let value = self.expr(f, x, d);
                f.prev = outer;
                let value = value?;
                self.store(f, target, Data::Scalar(value))?;
                if *post { old } else { value }
            }
            EK::Prev => f.prev.ok_or(Invalid)?,
            EK::Call(callee, args) if f.control.is_some() => match &callee.kind {
                EK::Local(id) => {
                    let call = f.control.ok_or(Invalid)?.const_calls.get(id).ok_or(Invalid)?;
                    let names = call.dependency.as_deref().or(f.names).ok_or(Invalid)?;
                    let values = args.iter().map(|arg| self.value(f, arg, d)).collect::<Eval<_>>()?;
                    return self.call(names, &call.path, values, d);
                }
                EK::Addr(target) => {
                    let EK::Func(id) = target.kind else { return Err(Invalid) };
                    let name = &p.funcs.get(id as usize).ok_or(Invalid)?.name;
                    let values = args.iter().map(|arg| self.expr(f, arg, d)).collect::<Eval<Vec<_>>>()?;
                    builtin(p, name, args, &values)?
                }
                _ => return Err(Invalid),
            },
            _ => return Err(Invalid),
        };
        Ok(Data::Scalar(n))
    }

    fn call(&mut self, names: &Names, path: &str, values: Vec<Data>, depth: usize) -> Eval<Data> {
        let (names, function) = names.const_function(path).map_err(|_| Invalid)?.ok_or(Invalid)?;
        let body = function.body.as_ref().ok_or(Invalid)?;
        if values.len() != function.ty.params.len() || values.len() > body.locals {
            return Err(Invalid);
        }
        self.remaining = self.remaining.checked_sub(body.locals).ok_or(Invalid)?;
        self.core_paths |= body.core_paths;
        let mut frame = Frame {
            names: Some(names),
            control: Some(&body.control),
            locals: vec![None; body.locals],
            prev: None,
        };
        for (slot, v) in frame.locals.iter_mut().zip(values) {
            *slot = Some(v);
        }
        match self.stmt(&mut frame, &body.tree, depth) {
            Ok(()) if function.ty.ret == VOID => Ok(Data::Scalar(0)),
            Err(Flow::Return(value)) => Ok(value),
            Err(Flow::Assertion) => Err(Flow::Assertion),
            _ => Err(Invalid),
        }
    }
}

fn cast(p: &Program, from: TypeId, to: TypeId, value: u64) -> Eval<u64> {
    if to == VOID || from == to {
        return Ok(value);
    }
    let (a, b) = (p.bits(from), p.bits(to));
    let op = match (p.is_float(from), p.is_float(to)) {
        (false, false) => return Ok(value),
        (true, false) if p.is_signed(to) => FpOp::FToS,
        (true, false) => FpOp::FToU,
        (false, true) if p.is_signed(from) => FpOp::SToF,
        (false, true) => FpOp::UToF,
        (true, true) if Fmt::of(a).is_nan(value) => return Err(Invalid),
        (true, true) if a < b => FpOp::Ext,
        (true, true) => FpOp::Trunc,
    };
    Ok(fp::apply(op, b, a, value, 0))
}

// Arithmetic and cross-width conversions can choose different NaN
// encodings in Rust const evaluation. Only bit-preserving operations
// can supply an exact NaN payload to downstream expressions.
fn float_binary(w: u8, op: BinOp, x: u64, y: u64) -> Option<u64> {
    use BinOp::*;
    use std::cmp::Ordering::{Equal, Less};
    let fmt = Fmt::of(w);
    let result = match op {
        Add => fp::apply(FpOp::Add, w, w, x, y),
        Sub => fp::apply(FpOp::Add, w, w, x, y ^ fmt.sign_bit()),
        Mul => fp::apply(FpOp::Mul, w, w, x, y),
        Div => fp::apply(FpOp::Div, w, w, x, y),
        Eq => return Some((fp::compare(fmt, x, y) == Some(Equal)) as u64),
        Ne => return Some((fp::compare(fmt, x, y) != Some(Equal)) as u64),
        Lt => return Some((fp::compare(fmt, x, y) == Some(Less)) as u64),
        Le => return Some(matches!(fp::compare(fmt, x, y), Some(Less | Equal)) as u64),
        _ => return None,
    };
    (!fmt.is_nan(result)).then_some(result)
}

fn binary(p: &Program, ty: TypeId, op: BinOp, x: u64, y: u64) -> Option<u64> {
    use BinOp::*;
    if p.is_float(ty) {
        return float_binary(p.bits(ty), op, x, y);
    }
    let (sx, sy) = (x as i64, y as i64);
    let signed = p.is_signed(ty);
    let w = p.bits(ty);
    Some(match op {
        Div | Rem if signed && y == u64::MAX && x == narrow(p, ty, 1 << (w - 1)) => return None,
        Shl | Shr if y >= u64::from(w) => return None,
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
    })
}

/// Reuse Rust's checked bit-vector operations. Only accept concrete
/// results whose non-panicking condition is known to be true.
fn builtin(p: &Program, name: &str, args: &[Expr], values: &[u64]) -> Eval<u64> {
    let Some(name) = name.strip_prefix("__builtin_") else {
        return Err(Invalid);
    };
    if matches!(name, "rust.assert" | "rust.assert_fmt") {
        return if values == [1] { Ok(0) } else { Err(Flow::Assertion) };
    }
    let mut tm = crate::term::Terms::new();
    let mut terms = Vec::new();
    for (arg, &value) in args.iter().zip(values) {
        if !p.is_arith(arg.ty) {
            return Err(Invalid);
        }
        terms.push((tm.konst(p.bits(arg.ty), value), p.is_signed(arg.ty)));
    }
    let &(x, _) = terms.first().ok_or(Invalid)?;
    let result = match name {
        "fabs" | "fabsf" => fp::fabs(&mut tm, x),
        "copysign" | "copysignf" => fp::copysign(&mut tm, x, terms.get(1).ok_or(Invalid)?.0),
        "popcount" | "popcountll" => tm.popcount(x),
        "bswap16" | "bswap32" | "bswap64" => tm.bswap(x),
        n if n.starts_with("rotateleft") || n.starts_with("rotateright") => {
            let w = u64::from(tm.width(x));
            let k = values.get(1).ok_or(Invalid)? & (w - 1);
            let back = (w - k) & (w - 1);
            let (a, b) = if n.contains("left") { (k, back) } else { (back, k) };
            let bits = tm.as_const(x).ok_or(Invalid)?;
            return Ok((bits << a) | (bits >> b));
        }
        _ => {
            let method = name.strip_prefix("rust.").ok_or(Invalid)?;
            if let Some(("checked" | "strict", op)) = method.split_once('.') {
                let (v, ok) = number::checked(&mut tm, op, &terms).ok_or(Invalid)?;
                if tm.as_const(ok) != Some(1) {
                    return Err(Invalid);
                }
                v
            } else {
                if matches!(method, "float.min" | "float.max" | "float.signum") {
                    let fmt = Fmt::of(tm.width(x));
                    if values.iter().any(|&v| fmt.is_nan(v))
                        || matches!(values, [a, b] if a != b && fp::compare(fmt, *a, *b) == Some(std::cmp::Ordering::Equal))
                    {
                        return Err(Invalid);
                    }
                }
                if method.starts_with("char.")
                    || matches!(
                        method,
                        "wrapped.div" | "wrapped.rem" | "wrapped.div_euclid" | "wrapped.rem_euclid"
                    ) && values.get(1) == Some(&0)
                {
                    return Err(Invalid);
                }
                number::eval(&mut tm, method, &terms).ok_or(Invalid)?
            }
        }
    };
    tm.as_const(result).ok_or(Invalid)
}
