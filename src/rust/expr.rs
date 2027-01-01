//! Numeric expressions. Inference is local: a literal can take its type from
//! the other operand or an enclosing annotation, assignment, call or return.
//! Never guess the width of a binding from how the binary computes it.

use super::*;

// Only unresolved expressions during parsing can have these types.
pub(super) const INFER: TypeId = TypeId::MAX;
pub(super) const INFER_FLOAT: TypeId = TypeId::MAX - 1;
pub(super) const INFER_OPTION: TypeId = TypeId::MAX - 2;

pub(super) const INFER_RESULT: TypeId = TypeId::MAX - 3;
pub(super) const INFER_TUPLE: TypeId = TypeId::MAX - 4;
pub(super) const NEVER: TypeId = TypeId::MAX - 5;
pub(super) const INFER_ARRAY: TypeId = TypeId::MAX - 6;
pub(super) const INFER_TRANSMUTE: TypeId = TypeId::MAX - 7;
pub(super) const INFER_POLL: TypeId = TypeId::MAX - 8;
pub(super) const INFER_INTO: TypeId = TypeId::MAX - 9;
pub(super) const INFER_DEFAULT: TypeId = TypeId::MAX - 10;
pub(super) const INFER_NON_NULL: TypeId = TypeId::MAX - 11;
// A raw pointer whose pointee follows from the surrounding type, from
// either NonNull::as_ptr on an inferred NonNull or a raw pointer cast.
pub(super) const INFER_RAW_PTR: TypeId = TypeId::MAX - 12;

fn inferred(ty: TypeId) -> bool {
    matches!(
        ty,
        INFER
            | INFER_FLOAT
            | INFER_OPTION
            | INFER_POLL
            | INFER_RESULT
            | INFER_TUPLE
            | NEVER
            | INFER_ARRAY
            | INFER_TRANSMUTE
            | INFER_INTO
            | INFER_DEFAULT
            | INFER_NON_NULL
            | INFER_RAW_PTR
    )
}

pub(super) fn float(ty: TypeId) -> bool {
    matches!(ty, FLOAT | DOUBLE | INFER_FLOAT)
}

pub(super) fn float_bits(ty: TypeId) -> TypeId {
    if ty == FLOAT { UINT } else { ULLONG }
}

fn decimal(loc: Loc, spelling: &str) -> Result<Expr> {
    let s = spelling.replace('_', "");
    let invalid = || format!("invalid floating literal '{spelling}'");
    let (ty, bits) = if let Some(v) = s.strip_suffix("f32") {
        (FLOAT, u64::from(v.parse::<f32>().map_err(|_| invalid())?.to_bits()))
    } else if let Some(v) = s.strip_suffix("f64") {
        (DOUBLE, v.parse::<f64>().map_err(|_| invalid())?.to_bits())
    } else {
        let n = s.parse::<f64>().map_err(|_| invalid())?;
        // Retain an untyped decimal as its f64 encoding only when
        // selecting f32 later could not introduce double rounding.
        if (n as f32).to_bits() != s.parse::<f32>().map_err(|_| invalid())?.to_bits() {
            return Err("floating literal needs an explicit f32 or f64 suffix".into());
        }
        (INFER_FLOAT, n.to_bits())
    };
    Ok(expr(loc, ty, EK::Const(bits)))
}

pub(super) fn expr(loc: Loc, ty: TypeId, kind: EK) -> Expr {
    Expr { loc, ty, kind }
}

pub(super) fn cast(x: Expr, ty: TypeId) -> Expr {
    if x.ty == ty {
        x
    } else {
        expr(x.loc, ty, EK::Cast(Box::new(x)))
    }
}

pub(super) fn integer(ty: TypeId) -> bool {
    matches!(ty, UCHAR | SCHAR | SHORT | USHORT | UINT | INT | ULLONG | LLONG)
}

pub(super) fn literal(loc: Loc, spelling: &str, types: &types::Types) -> Result<Expr> {
    // In pattern position, e.g. `_1` binds a variable and matches every
    // value. It must never be read as the integer 1 with a separator.
    if !spelling.starts_with(|c: char| c.is_ascii_digit()) {
        return Err(format!("expected an integer literal, found '{spelling}'"));
    }
    let (digits, base) = match spelling.as_bytes() {
        [b'0', b'x', ..] => (&spelling[2..], 16),
        [b'0', b'o', ..] => (&spelling[2..], 8),
        [b'0', b'b', ..] => (&spelling[2..], 2),
        _ => (spelling, 10),
    };
    let cut = digits
        .find(|c: char| c != '_' && !c.is_digit(base))
        .unwrap_or(digits.len());
    let (digits, suffix) = digits.split_at(cut);
    if base == 10 && (suffix.starts_with(['.', 'e', 'E']) || matches!(suffix, "f32" | "f64")) {
        return decimal(loc, spelling);
    }
    let ty = if suffix.is_empty() {
        INFER
    } else {
        primitive(suffix)
            .filter(|&t| integer(t))
            .or_else(|| types.wide_type(suffix))
            .ok_or_else(|| format!("unsupported Rust literal '{spelling}'"))?
    };
    let n =
        u128::from_str_radix(&digits.replace('_', ""), base).map_err(|_| format!("invalid integer '{spelling}'"))?;
    if types.is_wide(ty) || ty == INFER && n > u128::from(u64::MAX) {
        return Ok(wide::literal(loc, ty, n));
    }
    Ok(expr(loc, ty, EK::Const(n.try_into().map_err(|_| "integer too large")?)))
}

pub(super) fn precedence(s: &str) -> u8 {
    match s {
        "||" => 1,
        "&&" => 2,
        "==" | "!=" | "<" | "<=" | ">" | ">=" => 3,
        "|" => 4,
        "^" => 5,
        "&" => 6,
        "<<" | ">>" => 7,
        "+" | "-" => 8,
        "*" | "/" | "%" => 9,
        "as" => 10,
        "." | "[" | "?" | "(" => 12,
        _ => 0,
    }
}

fn check_depth(depth: usize) -> Result<()> {
    if depth > 64 {
        Err("expression nesting limit".into())
    } else {
        Ok(())
    }
}

impl<'a> Parser<'_, 'a> {
    /// Resolve a literal subtree before handing it to the shared IR. The only
    /// defaulting done here is where no further constraint is possible.
    pub(super) fn resolve(&mut self, mut x: Expr, ty: TypeId) -> Result<Expr> {
        if x.ty == VOID && ty == VOID {
            return Ok(x);
        }
        if x.ty == NEVER {
            if inferred(ty) {
                return Err("unresolved type after a Rust control transfer".into());
            }
            // Every leaf follows an unconditional jump. It has no runtime
            // value, but the containing operator still needs a concrete type.
            x.ty = ty;
            x.kind = match x.kind {
                EK::Comma(a, b) => EK::Comma(a, Box::new(self.resolve(*b, ty)?)),
                EK::Cond(c, a, b) => EK::Cond(c, Box::new(self.resolve(*a, ty)?), Box::new(self.resolve(*b, ty)?)),
                EK::Const(0) if ty == VOID || self.prog.is_scalar(ty) => EK::Const(0),
                EK::Const(0) => {
                    let id = self.locals.len() as u32;
                    self.locals.push(Local {
                        name: "<unreachable>".into(),
                        ty,
                    });
                    EK::Load(Box::new(expr(x.loc, ty, EK::Local(id))))
                }
                _ => return Err("unsupported Rust diverging expression".into()),
            };
            return Ok(x);
        }
        if matches!(
            x.ty,
            INFER_TRANSMUTE | INFER_INTO | INFER_DEFAULT | INFER_NON_NULL | INFER_RAW_PTR
        ) {
            if inferred(ty) {
                return Err(if x.ty == INFER_DEFAULT {
                    "Default::default needs a concrete type"
                } else {
                    "unknown Rust conversion target"
                }
                .into());
            }
            return match x.kind {
                EK::Const(0) if x.ty == INFER_DEFAULT => self.default_value(x.loc, ty),
                EK::Compound { items, .. } if x.ty == INFER_NON_NULL => {
                    let [(_, data), (_, len)] = items.try_into().map_err(|_| "invalid inferred NonNull slice")?;
                    self.non_null_slice_value(data, len, Some(ty))
                }
                EK::Const(0) if x.ty == INFER_NON_NULL => self.non_null_address(x.loc, ty, None),
                EK::Cast(address) if x.ty == INFER_NON_NULL => self.non_null_address(x.loc, ty, Some(*address)),
                EK::Const(0) if x.ty == INFER_RAW_PTR => self.null_pointer(x.loc, ty),
                EK::Cast(value) if x.ty == INFER_RAW_PTR && value.ty == INFER_NON_NULL => {
                    self.inferred_non_null_ptr(*value, ty)
                }
                EK::Cast(value) if x.ty == INFER_RAW_PTR && tagged::raw_pointer(self.prog, ty) => {
                    let elem = self.prog.pointee(ty).unwrap();
                    let ptr = self.cast_pointee(*value, elem)?;
                    if ptr.ty != ty {
                        return Err("expected a raw pointer cast target".into());
                    }
                    Ok(ptr)
                }
                EK::Load(mut place) if matches!(x.ty, INFER_DEFAULT | INFER_NON_NULL | INFER_RAW_PTR) => {
                    self.constrain(&mut place, ty)?;
                    Ok(expr(x.loc, ty, EK::Load(place)))
                }
                EK::Cast(value) if x.ty == INFER_INTO => self.convert_value(*value, ty),
                EK::Cast(value) if x.ty == INFER_TRANSMUTE => self.transmute_value(*value, ty),
                EK::Comma(prefix, value) => Ok(block_expr::sequence(*prefix, self.resolve(*value, ty)?)),
                EK::Cond(test, a, b) => {
                    let a = self.resolve(*a, ty)?;
                    let b = self.resolve(*b, ty)?;
                    Ok(expr(x.loc, ty, EK::Cond(test, Box::new(a), Box::new(b))))
                }
                _ => Err("unsupported inferred Rust conversion".into()),
            };
        }
        if x.ty == INFER_TUPLE && types::is_tuple(self.prog, ty) {
            x.ty = ty;
            x.kind = match x.kind {
                EK::Compound { items, .. } => {
                    let Type::Record(id) = *self.prog.ty(ty) else {
                        unreachable!()
                    };
                    let fields = self.prog.records[id as usize].fields.clone();
                    if items.len() != fields.len() {
                        return Err("Rust tuple arity mismatch".into());
                    }
                    let mut values = Vec::new();
                    for ((_, item), field) in items.into_iter().zip(fields) {
                        values.push((field.offset, self.resolve(item, field.ty)?));
                    }
                    return Ok(self.aggregate(x.loc, ty, values));
                }
                EK::Comma(a, b) => EK::Comma(a, Box::new(self.resolve(*b, ty)?)),
                EK::Cond(c, a, b) => EK::Cond(c, Box::new(self.resolve(*a, ty)?), Box::new(self.resolve(*b, ty)?)),
                _ => return Err("unsupported inferred Rust tuple".into()),
            };
        }
        if x.ty == INFER_ARRAY
            && let Some((elem, _)) = memory::fixed(self.prog, ty)
        {
            x.ty = ty;
            x.kind = match x.kind {
                EK::Load(mut place) => {
                    self.constrain(&mut place, ty)?;
                    EK::Load(place)
                }
                EK::Compound { items, .. } => {
                    let repeat = (items.len() == 1).then(|| items[0].0);
                    let values = items.into_iter().map(|(_, x)| x).collect();
                    x = self.array_values(x.loc, elem, values, repeat)?;
                    return self.resolve(x, ty);
                }
                EK::Comma(a, b) => EK::Comma(a, Box::new(self.resolve(*b, ty)?)),
                EK::Cond(c, a, b) => EK::Cond(c, Box::new(self.resolve(*a, ty)?), Box::new(self.resolve(*b, ty)?)),
                _ => return Err("unsupported inferred Rust array".into()),
            };
        }
        if infer::tagged(x.ty)
            && let EK::Load(place) = &mut x.kind
        {
            self.constrain(place, ty)?;
            x.ty = ty;
        }
        if x.ty == INFER_RESULT && self.prog.rust_results.contains_key(&ty) {
            x.ty = ty;
            x.kind = match x.kind {
                // These two marker nodes exist only until we know both
                // types. No inferred node reaches symbolic execution.
                EK::Cast(v) => return self.make_result(ty, *v, false),
                EK::BitNot(v) => return self.make_result(ty, *v, true),
                EK::Comma(a, b) => EK::Comma(a, Box::new(self.resolve(*b, ty)?)),
                EK::Cond(c, a, b) => EK::Cond(c, Box::new(self.resolve(*a, ty)?), Box::new(self.resolve(*b, ty)?)),
                _ => return Err("unsupported inferred Result".into()),
            };
        }
        if (x.ty == INFER_OPTION && option::payload(self.prog, ty).is_some())
            || (x.ty == INFER_POLL && self.prog.rust_polls.contains_key(&ty))
        {
            let poll = x.ty == INFER_POLL;
            let inner = if poll {
                self.prog.rust_polls[&ty]
            } else {
                option::payload(self.prog, ty).unwrap()
            };
            let make = if poll { Self::poll_value } else { Self::make_option };
            x.ty = ty;
            x.kind = match x.kind {
                EK::Const(_) => return make(self, x.loc, inner, None),
                EK::Cast(v) => {
                    let v = self.resolve(*v, inner)?;
                    return make(self, x.loc, inner, Some(v));
                }
                EK::Comma(a, b) => EK::Comma(a, Box::new(self.resolve(*b, ty)?)),
                EK::Cond(c, a, b) => EK::Cond(c, Box::new(self.resolve(*a, ty)?), Box::new(self.resolve(*b, ty)?)),
                _ => return Err("unsupported inferred tagged expression".into()),
            }
        }
        let wide = self.names.types.is_wide(ty);
        if (x.ty == INFER && (integer(ty) || wide)) || (x.ty == INFER_FLOAT && matches!(ty, FLOAT | DOUBLE)) {
            x.ty = ty;
            x.kind = match x.kind {
                EK::Load(mut place) => {
                    self.constrain(&mut place, ty)?;
                    EK::Load(place)
                }
                EK::Prev if !wide => EK::Prev,
                // A range adapter over small integer literals can defer
                // the cast from its unsigned ordinal to the loop item type.
                EK::Cast(v) if v.ty == UINT && integer(ty) => EK::Cast(v),
                EK::Const(n) if wide => return Ok(self.wide_constant(x.loc, ty, n.into())),
                EK::Compound { items, .. } if wide => return Ok(self.aggregate(x.loc, ty, items)),
                EK::Const(n) if ty == FLOAT => EK::Const(u64::from((f64::from_bits(n) as f32).to_bits())),
                EK::Const(n) => EK::Const(n),
                EK::Neg(v) if float(ty) || self.prog.is_signed(ty) || ty == self.names.types.wide[1] => {
                    let literal = matches!(v.kind, EK::Const(_) | EK::Compound { .. });
                    let v = self.resolve(*v, ty)?;
                    return self.negate(x.loc, v, literal);
                }
                EK::BitNot(v) if wide => {
                    let v = self.resolve(*v, ty)?;
                    return Ok(self.wide_not(v));
                }
                EK::BitNot(v) => EK::BitNot(Box::new(self.resolve(*v, ty)?)),
                EK::Bin(op, a, b) => {
                    let a = self.resolve(*a, ty)?;
                    return self.arithmetic(op, a, *b);
                }
                EK::Comma(a, b) => EK::Comma(a, Box::new(self.resolve(*b, ty)?)),
                EK::Cond(c, a, b) => EK::Cond(c, Box::new(self.resolve(*a, ty)?), Box::new(self.resolve(*b, ty)?)),
                _ => return Err("invalid inferred numeric expression".into()),
            };
        }
        if super::memory::slice_elem(self.prog, ty).is_some()
            && super::memory::is_ref(self.prog, x.ty)
            && self.is_array(x.ty)
        {
            x = self.as_slice_value(x)?;
        }
        // A thin reference can supply a raw pointer to that same
        // pointee. Check the canonical pointer ID: other Rust types
        // such as NonNull can have the same machine representation.
        if memory::is_ref(self.prog, x.ty)
            && let Some(elem) = self.prog.pointee(x.ty)
            && self.prog.ptr_to(elem) == ty
        {
            return Ok(cast(x, ty));
        }
        if super::memory::fixed(self.prog, x.ty).is_some_and(|(_, n)| n > super::memory::MAX_ELEMENTS) {
            return Err("Rust array copy exceeds expansion limit".into());
        }
        if inferred(ty) || ty == VOID || ty != x.ty {
            return Err("unknown or incompatible Rust operand type (try a suffix or type annotation)".into());
        }
        Ok(x)
    }

    pub(super) fn unify(&mut self, a: Expr, b: Expr, default: TypeId) -> Result<(Expr, Expr)> {
        if inferred(a.ty) && inferred(b.ty) && a.ty != b.ty {
            return Err("mixed integer and floating literals".into());
        }
        if a.ty == INFER_DEFAULT && b.ty == INFER_DEFAULT && !inferred(default) {
            return Err("Default::default needs a concrete type".into());
        }
        let default = if default == INT && a.ty == INFER_FLOAT {
            DOUBLE
        } else {
            default
        };
        let ty = [a.ty, b.ty, default].into_iter().find(|&t| !inferred(t));
        match ty {
            Some(ty) => Ok((self.resolve(a, ty)?, self.resolve(b, ty)?)),
            None => Ok((a, b)),
        }
    }

    /// An arm ending in a jump coerces to the other arm's type.
    /// When that arm still needs inference, resolve both together later.
    pub(super) fn branch(&mut self, loc: Loc, test: Expr, mut yes: Expr, mut no: Expr) -> Result<Expr> {
        let ty = if yes.ty == NEVER || no.ty == NEVER {
            let ty = if yes.ty == NEVER { no.ty } else { yes.ty };
            if !inferred(ty) {
                if yes.ty == NEVER {
                    yes = self.resolve(yes, ty)?;
                }
                if no.ty == NEVER {
                    no = self.resolve(no, ty)?;
                }
            }
            ty
        } else if yes.ty == VOID && no.ty == VOID {
            VOID
        } else {
            (yes, no) = self.unify(yes, no, INFER)?;
            yes.ty
        };
        Ok(expr(loc, ty, EK::Cond(Box::new(test), Box::new(yes), Box::new(no))))
    }

    // The shared executor returns an int for C comparisons and logical
    // operations. Narrow the result to Rust bool even in larger expressions.
    pub(super) fn boolean(loc: Loc, k: EK) -> Expr {
        cast(expr(loc, INT, k), BOOL)
    }

    fn negate(&mut self, loc: Loc, x: Expr, literal: bool) -> Result<Expr> {
        let ty = x.ty;
        if ty == INFER && self.overflow_checks && !literal && matches!(x.kind, EK::Const(_) | EK::Compound { .. }) {
            // After type inference an indirect constant must not get the
            // direct-literal exception (e.g. negating a block expression).
            return Err("indirect negated constant needs a type suffix".into());
        }
        if ty == self.names.types.wide[1] {
            return self.wide_negate(x, literal);
        }
        if integer(ty) {
            // Rust permits -128i8 (and analogous signed minima) even in
            // checked code. The exception only applies to direct literals.
            if literal
                && let EK::Const(n) = x.kind
                && n == 1 << (self.prog.bits(ty) - 1)
            {
                return Ok(x);
            }
            if self.overflow_checks {
                return Ok(self.builtin("__builtin_rust.checked.neg".into(), ty, vec![x]));
            }
            self.unchecked = true;
        }
        Ok(expr(loc, ty, EK::Neg(Box::new(x))))
    }

    fn arithmetic(&mut self, op: BinOp, a: Expr, b: Expr) -> Result<Expr> {
        self.arithmetic_mode(op, a, b, false)
    }

    fn arithmetic_mode(&mut self, op: BinOp, a: Expr, b: Expr, wrapping: bool) -> Result<Expr> {
        let loc = a.loc;
        let shift = matches!(op, BinOp::Shl | BinOp::Shr);
        let (a, mut b) = if shift { (a, b) } else { self.unify(a, b, INFER)? };
        let ty = a.ty;
        if self.names.types.is_wide(ty) {
            return self.wide_binary(op, a, b, wrapping);
        }
        if float(ty) {
            if !matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div) {
                return Err("unsupported floating-point operator".into());
            }
        } else if ty != INFER {
            if !integer(ty) && !(ty == BOOL && matches!(op, BinOp::And | BinOp::Or | BinOp::Xor)) {
                return Err("invalid Rust arithmetic operands".into());
            }
            if shift {
                if b.ty == INFER {
                    b = self.resolve(b, INT)?;
                }
                if !integer(b.ty) {
                    return Err("non-integer shift count".into());
                }
                if wrapping || !self.overflow_checks {
                    // In unchecked code and wrapping methods the count is
                    // taken modulo the left width. Preserve the full count
                    // for checked shifts, even if the RHS is wider.
                    let m = expr(loc, UINT, EK::Const(u64::from(self.prog.bits(ty) - 1)));
                    b = expr(loc, UINT, EK::Bin(BinOp::And, Box::new(cast(b, UINT)), Box::new(m)));
                }
            }
            if !wrapping && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Shl | BinOp::Shr) {
                if !self.overflow_checks {
                    self.unchecked = true;
                } else if !shift {
                    let name = match op {
                        BinOp::Add => "add",
                        BinOp::Sub => "sub",
                        BinOp::Mul => "mul",
                        _ => unreachable!(),
                    };
                    return Ok(self.builtin(format!("__builtin_rust.checked.{name}"), ty, vec![a, b]));
                }
            }
        }
        Ok(self.ordered(a, b, |a, b| expr(loc, ty, EK::Bin(op, Box::new(a), Box::new(b)))))
    }

    /// An integer range can also get its width from uses of the loop variable.
    pub(super) fn bounds(&mut self, c: &mut Cursor<'a>, inclusive: bool) -> Result<(Expr, Expr)> {
        let lo = self.parse_expr(c, 1, 0)?;
        c.expect(if inclusive { "..=" } else { ".." })?;
        let hi = self.parse_expr(c, 1, 0)?;
        let (lo, hi) = self.unify(lo, hi, INFER)?;
        if !integer(lo.ty) && !matches!(lo.ty, INFER | RUST_CHAR) {
            return Err("expected integer or character range bounds".into());
        }
        Ok((lo, hi))
    }

    pub(super) fn binary(&mut self, s: &str, a: Expr, b: Expr) -> Result<Expr> {
        use BinOp::*;
        let loc = a.loc;
        if s == "&&" || s == "||" {
            let a = Box::new(self.resolve(a, BOOL)?);
            let b = Box::new(self.resolve(b, BOOL)?);
            return Ok(Self::boolean(
                loc,
                if s == "&&" { EK::LogAnd(a, b) } else { EK::LogOr(a, b) },
            ));
        }
        if precedence(s) == 3 {
            if matches!(s, "==" | "!=") && string::byte_view(self.prog, a.ty) && string::byte_view(self.prog, b.ty) {
                return self.bytes_test(a, b, if s == "==" { "eq" } else { "ne" });
            }
            // A comparison's result is bool, so any constraint on the
            // operands may come later, e.g. while i < 4 { a[i] ... }.
            let deferred = a.ty == b.ty
                && infer::untyped(a.ty)
                && (infer::reads_local(&a) || infer::reads_local(&b))
                && !self.effects(&a)
                && !self.effects(&b);
            let (a, b) = self.unify(a, b, if deferred { INFER } else { INT })?;
            if matches!(s, "==" | "!=") && self.derived_equality(a.ty) {
                return self.compare_record(s, a, b);
            }
            if self.names.types.is_wide(a.ty) {
                return self.wide_compare(s, a, b);
            }
            if !matches!(s, "==" | "!=")
                && let Some(raw) = option::payload(self.prog, a.ty).and_then(nonzero::base)
                && self.prog.is_signed(raw)
            {
                return self.signed_niche_compare(s, a, b, raw);
            }
            if a.ty == self.names.types.ordering {
                self.core_paths = true;
                return self.binary(s, cast(a, SCHAR), cast(b, SCHAR));
            }
            if self.prog.rust_enums.contains_key(&a.ty) {
                if !self.names.enum_comparison(a.ty, s) {
                    return Err("enum comparison requires resolving the comparison trait".into());
                }
                // The nominal enum type retains the signedness and width
                // of its discriminants, even when tags are out of order.
                self.core_paths = true;
            } else if memory::is_ref(self.prog, a.ty)
                && let Some(ty) = self.prog.pointee(a.ty)
                && (self.ordered_scalar(ty) || float(ty) || self.names.enum_comparison(ty, s))
            {
                return self.compare_scalar_refs(s, ty, a, b);
            }
            // Raw thin pointers compare addresses. References normally
            // compare their contents, potentially through a user trait.
            if !deferred && self.prog.is_ptr(a.ty) && !memory::is_ref(self.prog, a.ty) {
                return self.binary(s, cast(a, UINT), cast(b, UINT));
            }
            if !deferred && (self.prog.is_ptr(a.ty) || !self.prog.is_scalar(a.ty)) {
                return Err("Rust reference or aggregate comparisons".into());
            }
            let op = match s {
                "==" => Eq,
                "!=" => Ne,
                "<" | ">" => Lt,
                _ => Le,
            };
            return Ok(self.ordered(a, b, |a, b| {
                let (a, b) = if s.starts_with('>') { (b, a) } else { (a, b) };
                Self::boolean(loc, EK::Bin(op, Box::new(a), Box::new(b)))
            }));
        }
        let op = match s {
            "+" => Add,
            "-" => Sub,
            "*" => Mul,
            "/" => Div,
            "%" => Rem,
            "&" => And,
            "|" => Or,
            "^" => Xor,
            "<<" => Shl,
            ">>" => Shr,
            _ => return Err(format!("unsupported operator '{s}'")),
        };
        self.arithmetic(op, a, b)
    }

    pub(super) fn call(&mut self, loc: Loc, id: u32, ft: Arc<FuncType>, args: Vec<Expr>) -> Expr {
        // Both free functions and methods can have erased legacy
        // symbols. Record only resolved, direct source calls.
        if let Some(calls) = &self.generics
            && let Some((_, callers)) = self.prog.rust_legacy_instances.get_mut(&id)
        {
            callers.insert(calls.caller);
        }
        let ret = ft.ret;
        let ty = self.prog.intern(Type::Func(ft));
        let f = expr(loc, ty, EK::Func(id));
        let ptr = expr(loc, self.prog.ptr_to(ty), EK::Addr(Box::new(f)));
        let call = self.ordered_call(loc, ret, ptr, args);
        if self.prog.rust.get(&id).is_some_and(|a| a.nonreturning) {
            return block_expr::sequence(call, expr(loc, NEVER, EK::Const(0)));
        }
        call
    }

    /// Use the executor's bit-vector primitives. Only these internal names
    /// are constructed here, never an arbitrary source method name.
    pub(super) fn builtin(&mut self, name: String, ret: TypeId, args: Vec<Expr>) -> Expr {
        let loc = args[0].loc;
        let params = args.iter().map(|x| x.ty).collect();
        let ft = FuncType {
            ret,
            params,
            variadic: false,
            proto: true,
            nonsecure: false,
        };
        let id = match self
            .prog
            .funcs
            .iter()
            .position(|f| *f.name == name && *f.ty == ft && f.body.is_none())
        {
            Some(i) => i as u32,
            None => {
                let id = self.prog.funcs.len() as u32;
                self.prog
                    .funcs
                    .push(Func::declaration(name.into(), Arc::new(ft), false, false, loc));
                id
            }
        };
        self.call(loc, id, self.prog.funcs[id as usize].ty.clone(), args)
    }

    pub(super) fn load_pointee(&mut self, loc: Loc, ty: TypeId, ptr: Expr) -> Expr {
        // Rust raw memory has no C effective-type restriction. The program
        // may follow this body from another unit.
        self.prog.strict_aliasing_off = true;
        let place = expr(loc, ty, EK::Deref(Box::new(ptr)));
        expr(loc, ty, EK::Load(Box::new(place)))
    }

    fn method(&mut self, a: Expr, name: &str, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let (ty, loc) = (a.ty, a.loc);
        if ty == INFER_ARRAY && memory::infers_destination(name) {
            return self.inferred_write(a, None, name, args, depth + 1);
        }
        if matches!(name, "len" | "is_empty")
            && let Some(array) = self.inferred_array(&a)
        {
            self.check_memory_method(name)?;
            args.done()?;
            let (ty, n) = if name == "len" {
                (UINT, array.len)
            } else {
                (BOOL, u32::from(array.len == 0))
            };
            let result = expr(loc, ty, EK::Const(n.into()));
            // Reading a local's length need not read an element. Its
            // initializer still runs and can acquire a type from later uses.
            if matches!(a.kind, EK::Load(_)) {
                return Ok(result);
            }
            // An inline literal may have effects, even at length zero.
            let ty = memory::array_type(self.prog, array.default, array.len)?;
            return Ok(block_expr::sequence(self.resolve(a, ty)?, result));
        }
        if ty == INFER_OPTION && name == "replace" {
            // The first replacement can determine the type of an empty slot.
            let arg = self.parse_expr(&mut args, 1, depth + 1)?;
            args.eat(",");
            args.done()?;
            let ty = if self.names.destructors.contains_key(&arg.ty) {
                self.guard_option_type(arg.ty)?
            } else {
                option::option_type(self.prog, arg.ty)?
            };
            let receiver = self.resolve(a, ty)?;
            return self.option_method(receiver, name, Some(arg));
        }
        if option::slot_method(name) && (ty == INFER_OPTION || option::payload(self.prog, ty).is_some()) {
            return self.option_slot(a, name, args, depth);
        }
        if ty == INFER_NON_NULL && name == "as_ptr" {
            self.check_builtin_method(name)?;
            args.done()?;
            // In `if empty { NonNull::dangling().as_ptr() } else { p }`,
            // the other arm determines the pointee and its alignment.
            return Ok(expr(loc, INFER_RAW_PTR, EK::Cast(Box::new(a))));
        }
        if inferred(ty) {
            return Err("method on a number of unknown type".into());
        }
        let owner = if memory::is_ref(self.prog, ty) {
            self.prog.pointee(ty).unwrap()
        } else {
            ty
        };
        if self.names.types.imported.contains(&owner) {
            return Err(format!(
                "unsupported method '{name}' on a record from a Cargo dependency"
            ));
        }
        if deque::is(self.prog, ty) {
            return self.deque_method(a, name, args, depth);
        }
        if self.prog.is_atomic(owner) {
            let receiver = if owner == ty { self.borrow(a)? } else { a };
            return self.atomic_method(receiver, owner, name, args, depth);
        }
        if dynamic::is_object(self.prog, ty) {
            return self.dynamic_call(a, None, name, args, depth);
        }
        if name == "into"
            && self
                .names
                .types
                .paths
                .get(&owner)
                .is_none_or(|base| !self.names.method_candidates.contains(&modules::join(base, "into")))
        {
            self.check_memory_method(name)?;
            args.done()?;
            return Ok(conversion::defer(a));
        }
        if self.names.types.paths.contains_key(&owner) {
            // A derived method can be hidden by an inherent method,
            // including one on a type alias. Qualified Ord calls do
            // not use this method lookup.
            if matches!(name, "cmp" | "partial_cmp")
                && self.names.enum_comparison(owner, name)
                && self.names.associated.bounds.is_empty()
                && !self.names.associated.unresolved_alias_methods.contains(name)
                && !self
                    .names
                    .method_candidates
                    .contains(&self.names.item_path(Some(owner), None, self.module, name))
            {
                self.check_memory_method(name)?;
                return self.scalar_cmp(name, a, args, depth);
            }
            let path = self.method_path(owner, name, &a)?;
            if self.names.derived_method(owner, name) && self.names.associated.bounds.is_empty() {
                // An unreadable trait could have an earlier receiver in
                // the auto-borrow sequence. Qualified calls bypass it.
                self.check_memory_method(name)?;
                if name == "clone"
                    && (owner == ty
                        || self.names.types.is_struct(owner)
                            && tagged::scalar_pair(self.prog, owner).is_none()
                            && !tagged::copy_record(self.prog, owner))
                    && path
                        == self
                            .names
                            .item_path(Some(owner), Some(derive::CLONE), self.module, name)
                {
                    // A local clone needs no externally visible result
                    // layout, even if the receiver is a borrowed record.
                    args.done()?;
                    self.core_paths = true;
                    return self.clone_record(a);
                }
            }
            return self.receiver_call(loc, &path, Some(a), true, args, depth);
        }
        self.check_builtin_method(name)?;
        self.check_generic_comparison(&a, name)?;
        if self.prog.rust_polls.contains_key(&ty) {
            if matches!(name, "map" | "map_ok" | "map_err") {
                return self.poll_map(a, name, args, depth);
            }
            args.done()?;
            let (save, _, ready) = self.unpack(a)?;
            let result = match name {
                "is_ready" => ready,
                "is_pending" => Self::boolean(loc, EK::LogNot(Box::new(ready))),
                _ => return Err(format!("unsupported Rust Poll method '{name}'")),
            };
            return Ok(block_expr::sequence(save, result));
        }
        if ty == BOOL && matches!(name, "then" | "then_some") {
            return self.bool_option(a, name == "then", args, depth);
        }
        if matches!(name, "ok_or" | "ok_or_else") && option::payload(self.prog, ty).is_some() {
            return self.option_result(a, name == "ok_or_else", args, depth);
        }
        if let Some(view) = cstr::borrowed_view(self.prog, ty) {
            args.done()?;
            let value = self.deref_cstr(a, view);
            return self.cstr_method(value, name);
        }
        if cstr::view(self.prog, ty) {
            args.done()?;
            return self.cstr_method(a, name);
        }
        if string::utf8_error(self.prog, ty) {
            args.done()?;
            return self.utf8_error_method(a, name);
        }
        if memory::is_str(self.prog, ty) {
            return self.str_method(a, name, args, depth);
        }
        if self.is_array(ty) {
            return self.array_method(a, name, args, depth);
        }
        if (matches!(name, "cmp" | "partial_cmp") || cmp::comparison_op(name).is_some())
            && (self.ordered_scalar(owner) || float(owner))
        {
            self.check_memory_method(name)?;
            return self.scalar_cmp(name, a, args, depth);
        }
        if owner == self.names.types.ordering && !matches!(name, "min" | "max" | "clamp") {
            let value = if ty == owner {
                a
            } else {
                self.check_memory_method(name)?;
                self.load_pointee(loc, owner, a)
            };
            return self.ordering_method(value, name, args, depth);
        }
        if self.ordered_scalar(ty) && matches!(name, "min" | "max" | "clamp") {
            self.check_memory_method(name)?;
            return self.ord_call(name, a, args, depth);
        }
        if owner == RUST_CHAR || owner == UCHAR && name.contains("ascii") {
            return self.char_method(a, owner, name, args, depth);
        }
        let (a, ty) = if owner != ty {
            if !integer(owner)
                && !float(owner)
                && !self.names.types.is_wide(owner)
                && !self.prog.rust_non_null.contains_key(&owner)
                && !non_null::niche(self.prog, owner)
                && nonzero::base(owner).is_none()
                && !nonzero::niche(self.prog, owner)
            {
                return Err(format!("unsupported reference method '{name}'"));
            }
            // A trait on &T or &mut T takes precedence over a numeric
            // method on T. Resolve that possibility before the load.
            self.check_memory_method(name)?;
            (self.load_pointee(loc, owner, a), owner)
        } else {
            (a, ty)
        };
        if nonzero::base(ty).is_some() {
            self.core_paths = true;
            if name == "get" {
                args.done()?;
                return self.convert_nonzero(nonzero::Item::Get(Some(ty)), a);
            }
            let method = nonzero::Method::resolve(self.prog, ty, name)
                .ok_or_else(|| format!("unsupported Rust NonZero method '{name}'"))?;
            return self.nonzero_method(method, a, args, depth);
        }
        if matches!(name, "filter" | "inspect") && option::payload(self.prog, ty).is_some()
            || matches!(name, "inspect" | "inspect_err") && self.prog.rust_results.contains_key(&ty)
        {
            return self.borrowed_callback(a, name, args, depth);
        }
        if matches!(name, "map_or" | "map_or_else")
            && (option::payload(self.prog, ty).is_some() || self.prog.rust_results.contains_key(&ty))
        {
            return self.map_default(a, name == "map_or_else", args, depth);
        }
        if self.prog.rust_results.contains_key(&ty)
            && matches!(
                name,
                "map" | "map_err" | "and_then" | "or_else" | "unwrap_or_else" | "is_ok_and" | "is_err_and"
            )
        {
            return self.result_closure(a, name, args, depth);
        }
        if option::payload(self.prog, ty).is_some()
            && matches!(
                name,
                "map" | "and_then" | "or_else" | "unwrap_or_else" | "is_some_and" | "is_none_or"
            )
        {
            return self.option_closure(a, name, args, depth);
        }
        if non_null::slice_pointer(self.prog, ty).is_some() || non_null::raw_slice_pointer(self.prog, ty).is_some() {
            return self.non_null_slice_method(a, name, args, depth);
        }
        if name == "map_addr" && self.prog.rust_non_null.contains_key(&ty) {
            return self.map_addr(a, args, depth);
        }
        if let Some(elem) = self.prog.pointee(ty) {
            // The shared representation erases *const versus *mut. A method
            // available on only one of them may resolve to a trait on the other.
            if name.starts_with("write")
                || name.starts_with("copy_from")
                || matches!(name, "cast_mut" | "cast_const" | "swap" | "replace")
            {
                self.check_memory_method(name)?;
            }
            if name == "map_addr" {
                return self.map_addr(a, args, depth);
            }
            if matches!(
                name,
                "copy_to" | "copy_to_nonoverlapping" | "copy_from" | "copy_from_nonoverlapping" | "write_bytes"
            ) {
                return self.pointer_transfer(a, elem, name, args, depth);
            }
        }
        if self.byte_number(ty) && matches!(name, "to_le_bytes" | "to_be_bytes" | "to_ne_bytes") {
            args.done()?;
            return self.encode_bytes(a, name == "to_be_bytes");
        }
        if matches!(ty, UCHAR | USHORT | UINT | ULLONG)
            && matches!(
                name,
                "carrying_add" | "borrowing_sub" | "carrying_mul" | "carrying_mul_add"
            )
        {
            return self.carrying(a, name, args, depth);
        }
        if float(ty) && name == "clamp" {
            let lo = self.parse_expr(&mut args, 1, depth + 1)?;
            let lo = self.resolve(lo, ty)?;
            args.expect(",")?;
            let hi = self.parse_expr(&mut args, 1, depth + 1)?;
            let hi = self.resolve(hi, ty)?;
            args.eat(",");
            args.done()?;
            return Ok(self.builtin("__builtin_rust.checked.float.clamp".into(), ty, vec![a, lo, hi]));
        }
        let b = if args.t.is_empty() {
            None
        } else {
            let v = self.parse_expr(&mut args, 1, depth + 1)?;
            args.eat(",");
            args.done()?;
            Some(v)
        };
        if let Some(&elem) = self.prog.rust_non_null.get(&ty) {
            return self.non_null_method(a, elem, name, b);
        }
        if let Some(elem) = self.prog.pointee(ty) {
            return self.pointer_method(a, elem, name, b);
        }
        if float(ty) {
            return self.float_method(a, name, b);
        }
        if self.prog.rust_results.contains_key(&ty) {
            return self.result_method(a, name, b);
        }
        if option::payload(self.prog, ty).is_some() {
            return self.option_method(a, name, b);
        }
        if self.names.types.is_wide(ty) {
            return self.wide_method(a, name, b);
        }
        if !integer(ty) {
            return Err("expected a numeric method receiver".into());
        }
        self.integer_method(a, name, b)
    }

    pub(super) fn integer_method(&mut self, a: Expr, name: &str, b: Option<Expr>) -> Result<Expr> {
        let (ty, loc) = (a.ty, a.loc);
        if name.starts_with("checked_") || name.starts_with("overflowing_") || name.starts_with("strict_") {
            let result = if matches!(name, "checked_ilog2" | "checked_ilog10") {
                UINT
            } else {
                ty
            };
            return self.fallible_integer(a, name, b, result);
        }
        let w = self.prog.bits(ty);
        let unsigned = match w {
            8 => UCHAR,
            16 => USHORT,
            32 => UINT,
            _ => ULLONG,
        };
        match (name, b) {
            ("count_zeros" | "leading_zeros" | "leading_ones" | "trailing_zeros" | "trailing_ones", None) => {
                Ok(self.builtin(format!("__builtin_rust.{name}"), UINT, vec![a]))
            }
            ("reverse_bits", None) => Ok(self.builtin(format!("__builtin_rust.{name}"), ty, vec![a])),
            ("ilog2" | "ilog10", None) => Ok(self.builtin(format!("__builtin_rust.checked.{name}"), UINT, vec![a])),
            ("is_multiple_of", Some(b)) if !self.prog.is_signed(ty) => {
                let b = self.resolve(b, ty)?;
                Ok(self.builtin("__builtin_rust.is_multiple_of".into(), BOOL, vec![a, b]))
            }
            ("pow" | "wrapping_pow" | "saturating_pow", Some(b)) => {
                let exp = self.resolve(b, UINT)?;
                self.unchecked |= name == "pow" && !self.overflow_checks;
                let op = match name {
                    "pow" if self.overflow_checks => "checked.pow",
                    "saturating_pow" => "saturating_pow",
                    _ => "wrapped.pow",
                };
                Ok(self.builtin(format!("__builtin_rust.{op}"), ty, vec![a, exp]))
            }
            ("next_power_of_two", b @ None) | ("next_multiple_of", b @ Some(_)) if !self.prog.is_signed(ty) => {
                let mut args = vec![a];
                if let Some(b) = b {
                    args.push(self.resolve(b, ty)?);
                }
                self.unchecked |= !self.overflow_checks;
                let mode = if self.overflow_checks { "checked" } else { "wrapped" };
                Ok(self.builtin(format!("__builtin_rust.{mode}.{name}"), ty, args))
            }
            ("is_power_of_two", None) if !self.prog.is_signed(ty) => {
                Ok(self.builtin(format!("__builtin_rust.{name}"), BOOL, vec![a]))
            }
            (
                "abs" | "wrapping_abs" | "unsigned_abs" | "signum" | "saturating_abs" | "saturating_neg"
                | "is_positive" | "is_negative",
                None,
            ) if self.prog.is_signed(ty) => {
                if name == "abs" && self.overflow_checks {
                    return Ok(self.builtin("__builtin_rust.checked.abs".into(), ty, vec![a]));
                }
                self.unchecked |= name == "abs";
                let result = match name {
                    "is_negative" | "is_positive" => BOOL,
                    "unsigned_abs" => unsigned,
                    _ => ty,
                };
                Ok(self.builtin(format!("__builtin_rust.{name}"), result, vec![a]))
            }
            ("saturating_add" | "saturating_sub" | "saturating_mul" | "abs_diff", Some(b)) => {
                let b = self.resolve(b, ty)?;
                let result = if name == "abs_diff" { unsigned } else { ty };
                Ok(self.builtin(format!("__builtin_rust.{name}"), result, vec![a, b]))
            }
            ("wrapping_add", Some(b)) => self.arithmetic_mode(BinOp::Add, a, b, true),
            ("wrapping_sub", Some(b)) => self.arithmetic_mode(BinOp::Sub, a, b, true),
            ("wrapping_mul", Some(b)) => self.arithmetic_mode(BinOp::Mul, a, b, true),
            ("midpoint", Some(b)) => {
                let b = self.resolve(b, ty)?;
                Ok(self.builtin("__builtin_rust.midpoint".into(), ty, vec![a, b]))
            }
            ("saturating_div" | "div_euclid" | "rem_euclid" | "div_ceil", Some(b))
                if name != "div_ceil" || !self.prog.is_signed(ty) =>
            {
                let b = self.resolve(b, ty)?;
                Ok(self.builtin(format!("__builtin_rust.checked.{name}"), ty, vec![a, b]))
            }
            ("wrapping_div" | "wrapping_rem" | "wrapping_div_euclid" | "wrapping_rem_euclid", Some(b)) => {
                let b = self.resolve(b, ty)?;
                let op = &name["wrapping_".len()..];
                Ok(self.builtin(format!("__builtin_rust.wrapped.{op}"), ty, vec![a, b]))
            }
            ("wrapping_neg", None) => Ok(expr(loc, ty, EK::Neg(Box::new(a)))),
            ("wrapping_shl" | "wrapping_shr", Some(b)) => {
                let b = self.resolve(b, UINT)?;
                self.arithmetic_mode(if name == "wrapping_shl" { BinOp::Shl } else { BinOp::Shr }, a, b, true)
            }
            ("rotate_left" | "rotate_right", Some(b)) => {
                let b = self.resolve(b, UINT)?;
                let builtin = format!("__builtin_{}{w}", name.replace('_', ""));
                Ok(cast(
                    self.builtin(builtin, unsigned, vec![cast(a, unsigned), cast(b, unsigned)]),
                    ty,
                ))
            }
            ("swap_bytes" | "to_be", None) if w > 8 => Ok(cast(
                self.builtin(format!("__builtin_bswap{w}"), unsigned, vec![cast(a, unsigned)]),
                ty,
            )),
            ("swap_bytes" | "to_be" | "to_le", None) => Ok(a),
            ("count_ones", None) => {
                let (name, to) = if w == 64 {
                    ("__builtin_popcountll", ULLONG)
                } else {
                    ("__builtin_popcount", UINT)
                };
                Ok(cast(
                    self.builtin(name.into(), INT, vec![cast(cast(a, unsigned), to)]),
                    UINT,
                ))
            }
            _ => Err(format!("unsupported Rust method '{name}'")),
        }
    }

    fn float_method(&mut self, x: Expr, name: &str, y: Option<Expr>) -> Result<Expr> {
        let ty = x.ty;
        let suffix = if ty == FLOAT { "f" } else { "" };
        match (name, y) {
            ("to_bits", None) => Ok(self.builtin("__builtin_rust.to_bits".into(), float_bits(ty), vec![x])),
            (
                "is_nan" | "is_sign_negative" | "is_sign_positive" | "is_normal" | "is_subnormal" | "is_finite"
                | "is_infinite",
                None,
            ) => Ok(self.builtin(format!("__builtin_rust.{name}"), BOOL, vec![x])),
            ("abs", None) => Ok(self.builtin(format!("__builtin_fabs{suffix}"), ty, vec![x])),
            ("total_cmp", Some(y)) if memory::is_ref(self.prog, y.ty) && self.prog.pointee(y.ty) == Some(ty) => {
                let other = self.load_pointee(y.loc, ty, y);
                Ok(self.builtin(
                    "__builtin_rust.float.total_cmp".into(),
                    self.names.types.ordering,
                    vec![x, other],
                ))
            }
            ("copysign", Some(sign)) => {
                let sign = self.resolve(sign, ty)?;
                Ok(self.builtin(format!("__builtin_copysign{suffix}"), ty, vec![x, sign]))
            }
            ("next_up" | "next_down" | "signum", None) => {
                Ok(self.builtin(format!("__builtin_rust.float.{name}"), ty, vec![x]))
            }
            ("min" | "max", Some(y)) => {
                let y = self.resolve(y, ty)?;
                Ok(self.builtin(format!("__builtin_rust.float.{name}"), ty, vec![x, y]))
            }
            ("to_radians" | "to_degrees", None) => {
                let degrees = name == "to_degrees";
                let factor = match (ty, degrees) {
                    (FLOAT, true) => u64::from(1.0f32.to_degrees().to_bits()),
                    (FLOAT, false) => u64::from(1.0f32.to_radians().to_bits()),
                    (_, true) => 1.0f64.to_degrees().to_bits(),
                    (_, false) => 1.0f64.to_radians().to_bits(),
                };
                let factor = expr(x.loc, ty, EK::Const(factor));
                self.arithmetic(BinOp::Mul, x, factor)
            }
            ("recip", None) => {
                let one = crate::fp::Fmt::of(self.prog.bits(ty)).one();
                self.arithmetic(BinOp::Div, expr(x.loc, ty, EK::Const(one)), x)
            }
            _ => Err(format!("unsupported Rust float method '{name}'")),
        }
    }

    fn float_item(&mut self, loc: Loc, ty: TypeId, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let fmt = crate::fp::Fmt::of(self.prog.bits(ty));
        let n = match c.next()? {
            "from_bits" => {
                let mut args = c.group("(")?;
                let raw = self.parse_expr(&mut args, 1, depth + 1)?;
                let raw = self.resolve(raw, float_bits(ty))?;
                args.eat(",");
                args.done()?;
                return Ok(self.builtin("__builtin_rust.from_bits".into(), ty, vec![raw]));
            }
            name @ ("RADIX" | "MANTISSA_DIGITS" | "DIGITS") => {
                let value = match (name, ty) {
                    ("RADIX", _) => f32::RADIX,
                    ("MANTISSA_DIGITS", FLOAT) => f32::MANTISSA_DIGITS,
                    ("MANTISSA_DIGITS", _) => f64::MANTISSA_DIGITS,
                    (_, FLOAT) => f32::DIGITS,
                    _ => f64::DIGITS,
                };
                return Ok(expr(loc, UINT, EK::Const(value.into())));
            }
            name @ ("MAX_EXP" | "MIN_EXP" | "MAX_10_EXP" | "MIN_10_EXP") => {
                let value = match (name, ty) {
                    ("MAX_EXP", FLOAT) => f32::MAX_EXP,
                    ("MAX_EXP", _) => f64::MAX_EXP,
                    ("MIN_EXP", FLOAT) => f32::MIN_EXP,
                    ("MIN_EXP", _) => f64::MIN_EXP,
                    ("MAX_10_EXP", FLOAT) => f32::MAX_10_EXP,
                    ("MAX_10_EXP", _) => f64::MAX_10_EXP,
                    (_, FLOAT) => f32::MIN_10_EXP,
                    _ => f64::MIN_10_EXP,
                };
                return Ok(expr(loc, INT, EK::Const(value as u64)));
            }
            "INFINITY" => fmt.inf(),
            "NEG_INFINITY" => fmt.inf() | fmt.sign_bit(),
            "MAX" => fmt.inf() - 1,
            "MIN" => (fmt.inf() - 1) | fmt.sign_bit(),
            "MIN_POSITIVE" if ty == FLOAT => u64::from(f32::MIN_POSITIVE.to_bits()),
            "MIN_POSITIVE" => f64::MIN_POSITIVE.to_bits(),
            "EPSILON" if ty == FLOAT => u64::from(f32::EPSILON.to_bits()),
            "EPSILON" => f64::EPSILON.to_bits(),
            // f32::NAN and f64::NAN have no specified payload or sign.
            _ => return Err("unsupported Rust float associated item".into()),
        };
        Ok(expr(loc, ty, EK::Const(n)))
    }

    /// Ordinary and angle-qualified paths share the same inherent
    /// primitive items. A type-qualified call supplies the receiver
    /// explicitly, unlike dot syntax with automatic dereferencing.
    fn primitive_item(
        &mut self,
        loc: Loc,
        ty: TypeId,
        c: &mut Cursor<'a>,
        depth: usize,
        want: Option<TypeId>,
    ) -> Result<Expr> {
        if matches!(c.peek(), "cmp" | "partial_cmp") || cmp::comparison_op(c.peek()).is_some() {
            let method = c.next()?;
            self.check_memory_method(method)?;
            return self.cmp_refs(method, Some(ty), c.group("(")?, depth);
        }
        if c.eat("default") {
            c.group("(")?.done()?;
            self.check_memory_method("default")?;
            return self.default_value(loc, ty);
        }
        if matches!(c.peek(), "from" | "into") || matches!(c.peek(), "try_from" | "try_into") && self.integer_type(ty) {
            let method = c.next()?;
            if matches!(method, "from" | "into") {
                self.check_memory_method(method)?;
            }
            let (input, output) = if matches!(method, "from" | "try_from") {
                (None, Some(ty))
            } else {
                (Some(ty), None)
            };
            return self.trait_conversion_call(c, method, input, output, want, depth);
        }
        if self.byte_number(ty)
            && let Some(value) = self.byte_item(ty, c, depth)?
        {
            return Ok(value);
        }
        if c.t.get(1).is_some_and(|t| t.text == "(") && !matches!(c.peek(), "from_bits" | "from_u32" | "from_digit") {
            let method = c.ident()?;
            let mut args = c.group("(")?;
            let value = self.value_at(&mut args, Some(ty), depth + 1)?;
            if !args.eat(",") {
                args.done()?;
            }
            return self.method(value, method, args, depth);
        }
        if ty == RUST_CHAR {
            return self.char_item(loc, c, depth);
        }
        if float(ty) {
            return self.float_item(loc, ty, c, depth);
        }
        self.integer_item(loc, ty, c.next()?)
    }

    pub(super) fn integer_item(&mut self, loc: Loc, ty: TypeId, name: &str) -> Result<Expr> {
        if self.names.types.is_wide(ty) {
            return self.wide_item(loc, ty, name);
        }
        if !integer(ty) {
            return Err("unknown Rust path".into());
        }
        let w = self.prog.bits(ty);
        let n = match name {
            "MAX" => u64::MAX >> (64 - w + u8::from(self.prog.is_signed(ty))),
            "MIN" if self.prog.is_signed(ty) => 1 << (w - 1),
            "MIN" => 0,
            "BITS" => return Ok(expr(loc, UINT, EK::Const(w.into()))),
            _ => return Err("unsupported associated item".into()),
        };
        Ok(expr(loc, ty, EK::Const(n)))
    }

    fn variant_constructor(&mut self, name: &str, loc: Loc, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        if matches!(name, "Some" | "None") {
            return self.option_constructor(name, None, loc, c, depth);
        }
        let mut args = c.group("(")?;
        let value = Box::new(self.parse_expr(&mut args, 1, depth + 1)?);
        args.eat(",");
        args.done()?;
        let kind = match name {
            "Ok" => EK::Cast(value),
            "Err" => EK::BitNot(value),
            _ => return Err("unsupported Rust Result constructor".into()),
        };
        Ok(expr(loc, INFER_RESULT, kind))
    }

    pub(super) fn atom(
        &mut self,
        c: &mut Cursor<'a>,
        depth: usize,
        expected: Option<generic::Expected<'_>>,
    ) -> Result<Expr> {
        let want = expected.map(|e| e.ty);
        c.skip_lints()?;
        let loc = c.loc();
        if self.futures.active()
            && let Some(awaited) = self.await_operand(c, depth)?
        {
            return Ok(awaited);
        }
        if let Some(item) = self.nonzero_member(c) {
            return self.nonzero_item(loc, item, c, depth);
        }
        if let Some(value) = self.temporary_length(c)? {
            return Ok(value);
        }
        match c.peek() {
            "::" => {
                let path = methods::qualified(c, &self.names, self.module)?;
                if let Some(name) = self.standard_variant("::", &path) {
                    return self.variant_constructor(name, loc, c, depth);
                }
                if path != derive::DEFAULT_METHOD {
                    return Err("expected an absolute Rust call or constructor".into());
                }
                self.direct_call(loc, &path, None, c.group("(")?, depth)
            }
            "<" if c.t.get(1).is_some_and(|t| t.text == "dyn") => self.qualified_dynamic_call(c, depth),
            "<" if c.t.get(1).is_some_and(|t| matches!(t.text, "[" | "&")) => self.qualified_array_conversion(c, depth),
            "<" => {
                if let Some(value) = self.qualified_conversion(c, depth)? {
                    return Ok(value);
                }
                if let Some(value) = self.qualified_cmp(c, depth)? {
                    return Ok(value);
                }
                let mut scan = *c;
                scan.next()?;
                if scan.t.get(1).is_some_and(|t| t.text == ">")
                    && scan.peek() != "Self"
                    && !self
                        .names
                        .primitive_params
                        .contains(&modules::join(self.module, scan.peek()))
                    && let Ok(ty) = scan.scalar_type(&self.names, self.module)
                    && (self.byte_number(ty) || matches!(ty, RUST_CHAR | BOOL))
                    && scan.eat(">")
                    && scan.eat("::")
                {
                    *c = scan;
                    return self.primitive_item(loc, ty, c, depth, want);
                }
                self.trait_call(c, depth, want)
            }
            "match" => self.match_expr(c, depth),
            _ if labels::starts(*c) => self.named_value(c, depth),
            "return" | "break" | "continue" => {
                let kind = match c.next()? {
                    "return" => self.return_statement(c, depth + 1)?,
                    "break" => self.loop_break(c, depth + 1)?,
                    _ => self.loop_continue(c)?,
                };
                Ok(self.control_value(vec![Stmt { loc, kind }], expr(loc, NEVER, EK::Const(0))))
            }
            "loop" => {
                c.next()?;
                let (stmt, value) = self.loop_body(c.group("{")?, depth)?;
                let value = value.unwrap_or_else(|| expr(loc, VOID, EK::Const(0)));
                Ok(self.control_value(vec![stmt], value))
            }
            "[" => self.array_literal(c, None, depth),
            "{" | "unsafe" => {
                c.eat("unsafe");
                let value = self.value_block(c.group("{")?, depth)?;
                Ok(self.by_value_result(value))
            }
            "(" => {
                let mut inner = c.group("(")?;
                if inner.t.is_empty() {
                    return Ok(expr(loc, VOID, EK::Const(0)));
                }
                if c.peek() == "("
                    && let Some(value) = self.grouped_closure_call(inner, c, depth)?
                {
                    return Ok(value);
                }
                if let Some(value) = self.range_terminal(inner, c, depth)? {
                    return Ok(value);
                }
                let x = self.parse_expr(&mut inner, 1, depth + 1)?;
                if inner.eat(",") {
                    let mut items = vec![x];
                    while !inner.t.is_empty() {
                        items.push(self.parse_expr(&mut inner, 1, depth + 1)?);
                        if !inner.eat(",") {
                            inner.done()?;
                        }
                    }
                    return self.tuple(loc, items);
                }
                inner.done()?;
                Ok(x)
            }
            "if" => {
                c.next()?;
                let (cond, binding) = self.condition(c, depth + 1)?;
                let left = c.group("{")?;
                let start = self.scope.len();
                self.scope.extend(binding);
                let a = self.value_block(left, depth + 1)?;
                self.scope.truncate(start);
                let b = if !c.eat("else") {
                    expr(loc, VOID, EK::Const(0))
                } else if c.peek() == "if" {
                    check_depth(depth + 1)?;
                    self.atom(c, depth + 1, None)?
                } else {
                    self.value_block(c.group("{")?, depth + 1)?
                };
                self.branch(loc, cond, a, b)
            }
            "true" | "false" => Ok(expr(loc, BOOL, EK::Const(u64::from(c.next()? == "true")))),
            "&" => {
                c.next()?;
                if c.peek() == "raw" && c.t.get(1).is_some_and(|t| matches!(t.text, "const" | "mut")) {
                    c.next()?;
                    c.next()?;
                    return self.raw_address(c, 11, depth + 1);
                }
                let mutable = c.eat("mut");
                if let Some(borrow) = self.borrow_layout_cast(c, depth + 1)? {
                    return Ok(borrow);
                }
                self.expression(c, 11, depth + 1, Some(mutable), None)
            }
            "-" | "!" | "*" => {
                let op = c.next()?;
                let start = c.t;
                let x = self.parse_expr(c, 11, depth + 1)?;
                if self.names.types.is_struct(x.ty)
                    && let Some(unary) = operators::unary(op)
                {
                    return self.operator_call(unary, x, None);
                }
                let literal = start[..start.len() - c.t.len()]
                    .iter()
                    .all(|t| matches!(t.text, "(" | ")") || t.text.starts_with(|c: char| c.is_ascii_digit()));
                match op {
                    "*" => {
                        if let Some(view) = cstr::borrowed_view(self.prog, x.ty) {
                            return Ok(self.deref_cstr(x, view));
                        }
                        if inferred(x.ty) {
                            return Err("expected a pointer".into());
                        }
                        let ty = self.prog.pointee(x.ty).ok_or("expected a pointer")?;
                        Ok(self.load_pointee(loc, ty, x))
                    }
                    "!" if self.names.types.is_wide(x.ty) => Ok(self.wide_not(x)),
                    "!" if x.ty == BOOL => Ok(Self::boolean(loc, EK::LogNot(Box::new(x)))),
                    "!" if integer(x.ty) || x.ty == INFER => Ok(expr(loc, x.ty, EK::BitNot(Box::new(x)))),
                    "-" if float(x.ty)
                        || x.ty == INFER
                        || x.ty == self.names.types.wide[1]
                        || integer(x.ty) && self.prog.is_signed(x.ty) =>
                    {
                        self.negate(loc, x, literal)
                    }
                    _ => Err(format!("unsupported unary '{op}'")),
                }
            }
            s if s.starts_with('c') && lex::split_before_2021(s) => self.cstr_literal(loc, c.next()?),
            s if string::is_literal(s) => self.string_literal(loc, c.next()?),
            s if s.starts_with("b'") => constant::byte(loc, c.next()?),
            s if s.starts_with('\'') => character::literal(loc, c.next()?),
            s if s.starts_with(|c: char| c.is_ascii_digit()) => {
                let x = literal(loc, c.next()?, &self.names.types)?;
                if self.names.types.is_wide(x.ty) {
                    let EK::Compound { items, .. } = x.kind else {
                        unreachable!()
                    };
                    Ok(self.aggregate(loc, x.ty, items))
                } else {
                    Ok(x)
                }
            }
            _ => {
                let local = c.local_name();
                let name = c.ident()?;
                if let Some(ty) = primitive(name).or_else(|| self.names.types.wide_type(name))
                    && !self.names.is_module(self.module, name)
                    && c.eat("::")
                {
                    return self.primitive_item(loc, ty, c, depth, want);
                }
                // A block alias names the same primitive or logical
                // aggregate. Record methods use the owner's ordinary
                // associated path, including any inherent overrides.
                if c.peek() == "::"
                    && let Some(path) = self.names.block.imports.get(&modules::join(self.module, name))
                    && let Some(&ty) = self.names.types.named.get(path)
                    && !self.names.types.paths.contains_key(&ty)
                    && (self.names.primitive_names.contains_key(path)
                        || self.names.types.is_wide(ty)
                        || c.t.get(1).is_some_and(|t| t.text == "default"))
                {
                    c.next()?;
                    return self.primitive_item(loc, ty, c, depth, want);
                }
                if !matches!(c.peek(), "::" | "!")
                    && let Some(value) = self.names.block.constants.get(name)
                {
                    let value = value.clone().ok_or("unresolved Rust block constant")?;
                    return self.constant_expr(loc, value);
                }
                if !matches!(c.peek(), "::" | "!")
                    && let Some(&id) = self
                        .scope
                        .iter()
                        .rev()
                        .find(|&&i| &*self.locals[i as usize].name == local)
                {
                    if let Some(&len) = self.owned_lengths.get(&id) {
                        return self.owned_length_method(loc, len, c);
                    }
                    if self.futures.receivers.contains(&id) {
                        return self.pinned_receiver(loc, id, c);
                    }
                    if self.futures.marker(id) {
                        return self.poll_local(id, loc, c);
                    }
                    if let Some(call) = self.closures.get(&id) {
                        return self.call_closure(call.clone(), c.group("(")?, depth);
                    }
                    let ty = self.locals[id as usize].ty;
                    if tagged::unit(self.prog, ty) {
                        return Ok(expr(loc, ty, EK::Const(0)));
                    }
                    let lv = expr(loc, ty, EK::Local(id));
                    return Ok(expr(loc, ty, EK::Load(Box::new(lv))));
                }
                if c.peek() != "::" && matches!(name, "Ok" | "Err" | "Some" | "None") && self.unshadowed_prelude(name) {
                    return self.variant_constructor(name, loc, c, depth);
                }
                let first = name;
                let mut name = name.to_owned();
                while c.eat("::") {
                    if c.peek() == "<" {
                        if matches!(name.as_str(), "Some" | "None" | "Option") && self.unshadowed_prelude(&name) {
                            let inner = c
                                .type_argument(self.prog, &self.names, self.module, false)?
                                .ok_or("expected a Rust Option payload type")?;
                            let variant = if name == "Option" {
                                c.expect("::")?;
                                c.ident()?
                            } else {
                                &name
                            };
                            return self.option_constructor(variant, Some(inner), loc, c, depth);
                        }
                        let path = self.names.resolve(self.module, &name)?;
                        if let Some(method) = self.names.conversion_trait(self.module, &name, &path) {
                            c.expect("<")?;
                            if method == "into"
                                && let Some(target) = non_null::word(c, self.prog, &self.names, self.module, 1)
                            {
                                c.expect("::")?;
                                c.expect("into")?;
                                return self.convert_call(c, None, Some(target), depth);
                            }
                            let param = if c.eat("_") {
                                None
                            } else {
                                Some(c.scalar_type(&self.names, self.module)?)
                            };
                            c.eat(",");
                            c.expect(">")?;
                            c.expect("::")?;
                            c.expect(method)?;
                            let (input, output) = if matches!(method, "from" | "try_from") {
                                (param, None)
                            } else {
                                (None, param)
                            };
                            return self.trait_conversion_call(c, method, input, output, want, depth);
                        }
                        if self.names.standard_item(&path) == Some("task::Poll") {
                            let ty = self.poll_annotation(c)?;
                            c.expect("::")?;
                            let ready = match c.next()? {
                                "Ready" => true,
                                "Pending" => false,
                                _ => return Err("unsupported Rust Poll variant".into()),
                            };
                            let value = self.poll_constructor(loc, ready, c, depth)?;
                            return self.resolve(value, ty);
                        }
                        // A function and a trait can have the same name.
                        // Only consume the arguments for Trait::<T>::item.
                        let mut probe = *c;
                        if self.names.known_trait(&path)
                            && let Ok(interface) =
                                methods::application(&mut probe, &self.names, self.module, path.clone(), false)
                            && probe.eat("::")
                        {
                            *c = probe;
                            let callee = modules::join(&interface, c.ident()?);
                            return self.direct_call(loc, &callee, None, c.group("(")?, depth);
                        }
                        if self.names.types.instances.contains_key(&path)
                            || self.names.types.aliases.contains_key(&path)
                        {
                            let alias = self.names.types.aliases.contains_key(&path);
                            let owner = if alias {
                                if c.t.get(1).is_some_and(|t| t.text == ">") {
                                    return Err("Rust alias expression needs explicit arguments".into());
                                }
                                let ty = aliases::instantiate(c, self.prog, &self.names, self.module, &path)?;
                                let Some(owner) = self.names.types.paths.get(&ty) else {
                                    c.expect("::")?;
                                    return self.primitive_item(loc, ty, c, depth, want);
                                };
                                owner.clone()
                            } else {
                                impls::concrete_path(c, &self.names, self.module, &path)?
                            };
                            if c.eat("::") {
                                let method = modules::join(&owner, c.ident()?);
                                let method =
                                    self.names
                                        .associated_path(self.module, &name, method, associated::Kind::Value)?;
                                if let Some(value) = self.named_constant(loc, &method)? {
                                    return Ok(value);
                                }
                                if self.generics.is_none()
                                    && let Some(def) = self.names.const_template(&method)?
                                {
                                    if c.peek() != "(" {
                                        c.expect("::")?;
                                    }
                                    return self.generic_const_call(loc, &method, &def, c, depth, want);
                                }
                                if c.peek() != "(" {
                                    return self.function_item(loc, &method);
                                }
                                return self.direct_call(loc, &method, None, c.group("(")?, depth);
                            }
                            let ty = *self
                                .names
                                .types
                                .named
                                .get(&owner)
                                .ok_or("unknown generic Rust record")?;
                            if !self.names.types.is_struct(ty) || alias && c.peek() != "{" {
                                return Err("expected a named Rust struct constructor".into());
                            }
                            return self.construct(loc, ty, c, depth);
                        }
                        if let Some(def) = self.const_target(&name, &path)? {
                            return self.generic_const_call(loc, &path, &def, c, depth, want);
                        }
                        let Some(target) = self.generic_target(&path)? else {
                            if !self.functions.contains_key(&path)
                                && let Some(item) = self.names.cmp_path(&path)
                            {
                                return self.cmp_item(item, c, depth);
                            }
                            if !self.functions.contains_key(&path)
                                && let Some(item) = self.memory_path(&name, &path)
                            {
                                return self.core_memory_call(item, c, depth);
                            }
                            return Err(format!("unknown generic function '{name}'"));
                        };
                        return self.generic_call(loc, &path, target, c, depth, expected);
                    }
                    name.push_str("::");
                    name.push_str(c.ident()?);
                }
                let path = self.names.resolve(self.module, &name)?;
                if c.peek() == "("
                    && let Some(def) = self.const_target(&name, &path)?
                {
                    return self.generic_const_call(loc, &path, &def, c, depth, want);
                }
                if c.peek() == "("
                    && !self.functions.contains_key(&path)
                    && let Some((owner, method)) = path.rsplit_once("::")
                    && let Some(ty) = self.names.types.named.get(owner)
                    && let Some(elem) = self
                        .prog
                        .rust_non_null
                        .get(ty)
                        .copied()
                        .or_else(|| non_null::slice_pointer(self.prog, *ty).map(|_| *ty))
                {
                    self.core_paths = true;
                    return self.non_null_constructor(method, Some(elem), c, depth);
                }
                if c.peek() == "("
                    && !self.functions.contains_key(&path)
                    && let Some(value) = self.comparison_item(&name, &path, c, depth)?
                {
                    return Ok(value);
                }
                if c.peek() == "("
                    && let Some((interface, method @ ("from" | "into" | "try_from" | "try_into"))) =
                        path.rsplit_once("::")
                    && let Some((spelling, _)) = name.rsplit_once("::")
                    && self.names.conversion_trait(self.module, spelling, interface) == Some(method)
                {
                    return self.trait_conversion_call(c, method, None, None, want, depth);
                }
                if c.peek() == "("
                    && let Some(spelling) = name.strip_suffix("::from")
                    && let Some(target) = self.conversion_owner(spelling)
                {
                    self.check_memory_method("from")?;
                    return self.convert_call(c, None, Some(target), depth);
                }
                if let Some(variant) = self.standard_variant(first, &path) {
                    return self.variant_constructor(variant, loc, c, depth);
                }
                if let Some(item @ ("task::Poll::Ready" | "task::Poll::Pending")) = self.names.standard_item(&path) {
                    return self.poll_constructor(loc, item == "task::Poll::Ready", c, depth);
                }
                if c.peek() == "("
                    && !self.functions.contains_key(&path)
                    && let Some(owner) = path.strip_suffix("::try_from")
                    && let Some(&target) = self.names.types.named.get(owner)
                    && (self.is_array(target)
                        || self.integer_type(target) && !self.names.primitive_params.contains(owner))
                {
                    return self.try_conversion_call(c, "try_from", target, None, depth);
                }
                if c.peek() == "(" && !self.functions.contains_key(&path) && self.names.spin_loop(&path) {
                    return self.spin_loop(loc, c.group("(")?);
                }
                if c.peek() == "("
                    && !self.functions.contains_key(&path)
                    && let Some(item @ ("sync::atomic::fence" | "sync::atomic::compiler_fence")) =
                        self.names.core_path(&path)
                {
                    return self.atomic_fence(item, c.group("(")?);
                }
                if c.peek() == "(" && self.names.standard_item(&path) == Some("future::Future::poll") {
                    return self.future_poll(loc, c.group("(")?, depth);
                }
                if matches!(
                    (c.peek(), self.names.standard_item(&path)),
                    ("!", Some("pin::pin")) | ("(", Some("pin::Pin::new"))
                ) {
                    return self.poll_temporary(loc, c, depth);
                }
                if c.peek() == "!" && self.names.standard_item(&path) == Some("task::ready") {
                    if self.names.imported_macro(self.module, &name)? {
                        return Err("unexpanded Rust ready macro".into());
                    }
                    c.next()?;
                    return self.ready_macro(c.group(c.peek())?, depth);
                }
                if c.peek() == "!" && macros::is_standard(&name) {
                    return self.standard_macro(&name, &path, c, depth);
                }
                if c.peek() == "!" && matches!(self.names.memory_item(&path), Some("ptr::addr_of" | "ptr::addr_of_mut"))
                {
                    if self.names.imported_macro(self.module, &name)? {
                        return Err("unexpanded Rust pointer macro".into());
                    }
                    self.core_paths = true;
                    c.next()?;
                    let mut args = c.group(c.peek())?;
                    let ptr = self.raw_address(&mut args, 1, depth + 1)?;
                    args.done()?;
                    return Ok(ptr);
                }
                if c.peek() == "!" && self.names.memory_item(&path) == Some("mem::offset_of") {
                    return self.offset_of(c);
                }
                if c.peek() == "!" && self.names.core_path(&path) == Some("arch::asm") {
                    c.next()?;
                    return self.inline_asm(loc, c.group("(")?, depth);
                }
                if c.peek() == "("
                    && let Some(target) = self.generic_target(&path)?
                {
                    return self.generic_call(loc, &path, target, c, depth, expected);
                }
                if let Some((id, ty)) = self.names.static_object(&path)? {
                    let place = expr(loc, ty, EK::Global(id));
                    return Ok(expr(loc, ty, EK::Load(Box::new(place))));
                }
                if c.peek() == "("
                    && let Some((interface, method)) = path.rsplit_once("::")
                    && let Some(op) = operators::import(&self.names, interface)
                    && method == op.method
                {
                    let mut args = c.group("(")?;
                    let left = self.parse_expr(&mut args, 1, depth + 1)?;
                    let right = if op.has_rhs() {
                        args.expect(",")?;
                        Some(self.parse_expr(&mut args, 1, depth + 1)?)
                    } else {
                        None
                    };
                    args.eat(",");
                    args.done()?;
                    return self.operator_call(op, left, right);
                }
                let path = self.names.derive_path(self.module, &name, path);
                let path = self
                    .names
                    .associated_path(self.module, &name, path, associated::Kind::Value)?;
                if let Some(value) = self.named_constant(loc, &path)? {
                    return Ok(value);
                }
                if let Some(&ty) = self.names.types.named.get(&path)
                    && tagged::unit(self.prog, ty)
                    && self.names.types.paths.get(&ty) == Some(&path)
                {
                    return Ok(expr(loc, ty, EK::Const(0)));
                }
                if let Some(variant) = self.names.types.variants.get(&path).cloned() {
                    return self.variant_value(&variant, loc, c, depth);
                }
                if let Some(&ty) = self.names.types.named.get(&path)
                    && self.names.types.is_struct(ty)
                {
                    // An alias only introduces a type name. Using it in
                    // call syntax cannot construct a tuple struct and
                    // might refer to a function in the value namespace.
                    if c.peek() == "(" && self.names.types.paths.get(&ty) != Some(&path) {
                        return Err("a Rust type alias is not a tuple constructor".into());
                    }
                    return self.construct(loc, ty, c, depth);
                }
                if c.peek() == "("
                    && !self.functions.contains_key(&path)
                    && let Some(item) = self.names.cmp_path(&path)
                {
                    return self.cmp_item(item, c, depth);
                }
                if !self.functions.contains_key(&path)
                    && let Some(item) = self.memory_path(&name, &path)
                {
                    return self.core_memory_call(item, c, depth);
                }
                if c.peek() != "(" {
                    return self.function_item(loc, &path);
                }
                self.direct_call(loc, &path, None, c.group("(")?, depth)
            }
        }
    }

    pub(super) fn parse_expr(&mut self, c: &mut Cursor<'a>, min: u8, depth: usize) -> Result<Expr> {
        self.expression(c, min, depth, None, None)
    }

    pub(super) fn expression(
        &mut self,
        c: &mut Cursor<'a>,
        min: u8,
        depth: usize,
        borrowing: Option<bool>,
        expected: Option<generic::Expected<'_>>,
    ) -> Result<Expr> {
        check_depth(depth)?;
        let want = expected.map(|e| e.ty);
        let operand = *c;
        let x = if c.eat("const") {
            let body = c.group("{")?;
            self.inline_constant(body, want.filter(|_| precedence(c.peek()) < min))?
        } else {
            self.atom(c, depth, expected)?
        };
        self.expression_tail(c, (operand, x), min, depth, borrowing, want)
    }

    // Statement matches inspect the scrutinee before deciding whether
    // their arms require lexical ownership scopes. Continue a normal
    // match expression here without parsing the scrutinee a second time.
    pub(super) fn expression_tail(
        &mut self,
        c: &mut Cursor<'a>,
        (mut operand, mut x): (Cursor<'a>, Expr),
        min: u8,
        depth: usize,
        borrowing: Option<bool>,
        want: Option<TypeId>,
    ) -> Result<Expr> {
        let mut nesting = depth;
        while precedence(c.peek()) >= min {
            nesting += 1;
            check_depth(nesting)?;
            if c.peek() == "(" {
                x = self.call_pointer(x, c.group("(")?, nesting)?;
                continue;
            }
            if c.peek() == "[" {
                let mut sub = c.group("[")?;
                if x.ty == INFER_ARRAY
                    && c.peek() == "."
                    && c.t.get(1).is_some_and(|t| memory::infers_destination(t.text))
                {
                    c.expect(".")?;
                    let name = c.next()?;
                    x = self.inferred_write(x, Some(sub), name, c.group("(")?, nesting + 1)?;
                    continue;
                }
                if x.ty == INFER_ARRAY && c.peek() == "=" {
                    // A later use of the array can supply the stride and
                    // bound for a store. Zero marks a pending subscript.
                    let i = self.value_at(&mut sub, Some(UINT), nesting)?;
                    sub.done()?;
                    let place = expr(x.loc, INFER_ARRAY, EK::PtrAdd(Box::new(x), Box::new(i), 0));
                    return Ok(expr(place.loc, INFER_ARRAY, EK::Load(Box::new(place))));
                }
                // Only the terminal range receives the mutability of
                // the enclosing borrow. An earlier projection does not.
                let borrow = borrowing.filter(|_| precedence(c.peek()) < min);
                let (value, slice) = self.subscript(x, sub, nesting, borrow)?;
                if slice && borrow.is_some() {
                    return Ok(value);
                }
                x = value;
                continue;
            }
            if self.iterator_method(x.ty, *c) {
                x = self.iterator_terminal(x, c, nesting)?;
                continue;
            }
            let operand_len = operand.t.len() - c.t.len();
            let op = c.next()?;
            x = match op {
                "?" => self.propagate(x)?,
                "as" => {
                    let to = c.ty(self.prog, &self.names, self.module)?;
                    if non_null::raw_slice_pointer(self.prog, x.ty).is_some() {
                        if !tagged::raw_pointer(self.prog, to) {
                            return Err("a raw slice pointer must first be cast to a thin pointer".into());
                        }
                        x = self.raw_slice_data(x)?;
                    }
                    if x.ty == INFER {
                        x = self.resolve(x, INT)?;
                    }
                    if x.ty == INFER_FLOAT {
                        x = self.resolve(x, DOUBLE)?;
                    }
                    if self.names.types.is_wide(to) || self.names.types.is_wide(x.ty) {
                        x = self.wide_cast(x, to)?;
                        continue;
                    }
                    let numeric = (integer(to) || float(to))
                        && (integer(x.ty)
                            || float(x.ty)
                            || ((x.ty == BOOL || self.prog.rust_enums.contains_key(&x.ty)) && integer(to)));
                    let character = (x.ty == UCHAR && to == RUST_CHAR) || (x.ty == RUST_CHAR && integer(to));
                    if !numeric && !character && !self.pointer_cast(x.ty, to) {
                        return Err("unsupported Rust cast".into());
                    }
                    cast(x, to)
                }
                "." => {
                    let name = c.next()?;
                    if (matches!(name, "take" | "replace") || option::slot_method(name))
                        && (x.ty == INFER_OPTION || option::payload(self.prog, x.ty).is_some())
                        || matches!(name, "is_some" | "is_none")
                            && option::payload(self.prog, x.ty)
                                .is_some_and(|ty| self.names.destructors.contains_key(&ty))
                    {
                        // A block such as { slot } can lower to a load of slot
                        // but the method acts on a separate temporary.
                        let mut receiver = operand;
                        receiver.t = &receiver.t[..operand_len];
                        if !memory::place_operand(receiver)? {
                            return Err("expected a Rust option place".into());
                        }
                    }
                    if name == "as_ref" && c.peek() == "(" && self.names.types.imported.contains(&x.ty) {
                        let mut receiver = operand;
                        receiver.t = &receiver.t[..operand_len];
                        self.imported_as_ref(x, receiver, c.group("(")?, nesting)?
                    } else if name == "try_into"
                        && (self.is_array(x.ty) || self.integer_type(x.ty) || x.ty == INFER)
                        && let Some(target) = want
                    {
                        self.inferred_try_into(x, c, target, nesting)?
                    } else if self.is_array(x.ty)
                        && matches!(
                            name,
                            "as_chunks"
                                | "as_chunks_mut"
                                | "as_rchunks"
                                | "as_rchunks_mut"
                                | "first_chunk"
                                | "first_chunk_mut"
                                | "last_chunk"
                                | "last_chunk_mut"
                                | "split_first_chunk"
                                | "split_first_chunk_mut"
                                | "split_last_chunk"
                                | "split_last_chunk_mut"
                        )
                        && c.eat("::")
                    {
                        self.check_memory_method(name)?;
                        let n = self.array_length_argument(c)?;
                        c.group("(")?.done()?;
                        if name.starts_with("as_") {
                            self.chunk_views(x, n, name.starts_with("as_r"))?
                        } else {
                            self.end_view(x, name, Some(n))?
                        }
                    } else if name == "cast" && c.eat("::") {
                        let to = c
                            .type_argument(self.prog, &self.names, self.module, false)?
                            .ok_or("expected pointer cast target")?;
                        c.group("(")?.done()?;
                        self.cast_pointee(x, to)?
                    } else if c.peek() == "(" {
                        self.method(x, name, c.group("(")?, nesting)?
                    } else {
                        // The lexer can group consecutive tuple indices
                        // into one token, as in nested.0.1.
                        for index in name.split('.') {
                            x = self.field(x, index)?;
                        }
                        x
                    }
                }
                _ => {
                    let y = self.parse_expr(c, precedence(op) + 1, nesting)?;
                    // Compound assignments have their own traits. Only
                    // ordinary infix syntax dispatches to Add, Sub, etc.
                    if self.names.types.is_struct(x.ty)
                        && let Some(operator) = operators::binary(op)
                    {
                        self.operator_call(operator, x, Some(y))?
                    } else {
                        self.binary(op, x, y)?
                    }
                }
            };
        }
        if borrowing.is_some() {
            operand.t = &operand.t[..operand.t.len() - c.t.len()];
            self.borrow_operand(x, operand)
        } else {
            Ok(x)
        }
    }

    pub(super) fn value(&mut self, c: &mut Cursor<'a>, want: Option<TypeId>) -> Result<Expr> {
        self.value_at(c, want, 0)
    }

    pub(super) fn value_at(&mut self, c: &mut Cursor<'a>, want: Option<TypeId>, depth: usize) -> Result<Expr> {
        self.typed_value(c, want.map(generic::Expected::plain), depth)
    }

    pub(super) fn typed_value(
        &mut self,
        c: &mut Cursor<'a>,
        expected: Option<generic::Expected<'_>>,
        depth: usize,
    ) -> Result<Expr> {
        check_depth(depth)?;
        let want = expected.map(|e| e.ty);
        let x = if let Some(ty) = want
            && let Some(literal) = self.expected_array(c, ty, depth, false)?
        {
            literal
        } else if let Some(ty) = want
            && let Some(value) = self.contextual_record(c, ty, depth, false)?
        {
            value
        } else {
            self.expression(c, 1, depth, None, expected)?
        };
        let ty = want.unwrap_or(x.ty);
        self.resolve(x, ty)
    }
}
