//! Each u128 or i128 uses two unsigned limbs. The high limb is
//! reinterpreted as signed for signed comparisons. Native arguments and
//! results use these same halves without a >64-bit solver term.

pub(super) mod arithmetic;

use super::block_expr::sequence;
use super::expr::{cast, expr, integer};
use super::*;

const UNSIGNED: &str = "<Rust u128>";
const SIGNED: &str = "<Rust i128>";

pub(super) fn is_wide(prog: &Program, ty: TypeId) -> bool {
    let Some(Type::Record(id)) = prog.types.get(ty as usize) else {
        return false;
    };
    matches!(prog.records[*id as usize].name.as_deref(), Some(UNSIGNED | SIGNED))
}

pub(super) fn install(prog: &mut Program) -> Result<[TypeId; 2]> {
    let mut record = |name: &str| {
        if let Some(id) = prog.records.iter().position(|r| r.name.as_deref() == Some(name)) {
            return Ok(prog.intern(Type::Record(id as u32)));
        }
        types::layout(prog, name.into(), vec![("lo".into(), ULLONG), ("hi".into(), ULLONG)])
    };
    Ok([record(UNSIGNED)?, record(SIGNED)?])
}

fn limbs(loc: Loc, n: u128) -> Vec<(u32, Expr)> {
    vec![
        (0, expr(loc, ULLONG, EK::Const(n as u64))),
        (8, expr(loc, ULLONG, EK::Const((n >> 64) as u64))),
    ]
}

// Like untyped tuple literals, a large literal is only a parser marker
// until its two limbs acquire a concrete type and private storage.
pub(super) fn literal(loc: Loc, ty: TypeId, n: u128) -> Expr {
    expr(
        loc,
        ty,
        EK::Compound {
            var: u32::MAX,
            zero: false,
            items: limbs(loc, n),
        },
    )
}

impl Parser<'_, '_> {
    pub(super) fn wide_constant(&mut self, loc: Loc, ty: TypeId, n: u128) -> Expr {
        self.aggregate(loc, ty, limbs(loc, n))
    }

    pub(super) fn wide_item(&mut self, loc: Loc, ty: TypeId, name: &str) -> Result<Expr> {
        let signed = ty == self.names.types.wide[1];
        let n = match name {
            "BITS" => return Ok(expr(loc, UINT, EK::Const(128))),
            "MAX" if signed => i128::MAX as u128,
            "MIN" if signed => i128::MIN as u128,
            "MAX" => u128::MAX,
            "MIN" => 0,
            _ => return Err("unsupported Rust 128-bit associated item".into()),
        };
        Ok(self.wide_constant(loc, ty, n))
    }

    /// Copy the complete value before evaluating the next operand.
    fn split_wide(&mut self, x: Expr) -> (Expr, Expr, Expr) {
        let loc = x.loc;
        let (init, v) = self.save("<128-bit operand>", x);
        let EK::Load(place) = v.kind else { unreachable!() };
        let limb = |offset| {
            let lv = expr(loc, ULLONG, EK::Member(place.clone(), offset));
            expr(loc, ULLONG, EK::Load(Box::new(lv)))
        };
        (init, limb(0), limb(8))
    }

    /// A wide integer uses a record for storage, but reading through a
    /// raw pointer gives a value. Access the two limbs with alignment one
    /// and snapshot the whole value before either store, even for partially
    /// overlapping reads and writes.
    pub(super) fn wide_unaligned(&mut self, ptr: Expr, ty: TypeId, value: Option<Expr>) -> Result<Expr> {
        self.prog.strict_aliasing_off = true;
        let loc = ptr.loc;
        let access = self.prog.aligned_of(ULLONG, 1);
        let ptr = cast(ptr, self.prog.ptr_to(access));
        let (base, ptr) = self.save("<unaligned pointer>", ptr);
        let next = self.offset(loc, ptr.clone(), expr(loc, UINT, EK::Const(1)), 8);
        let place = |p| Box::new(expr(loc, access, EK::Deref(Box::new(p))));
        let result = if let Some(value) = value {
            let value = self.resolve(value, ty)?;
            let (init, lo, hi) = self.split_wide(value);
            let store = |p, v| expr(loc, ULLONG, EK::Assign(place(p), Box::new(v)));
            sequence(init, sequence(store(ptr, lo), cast(store(next, hi), VOID)))
        } else {
            let load = |p| expr(loc, ULLONG, EK::Load(place(p)));
            self.aggregate(loc, ty, vec![(0, load(ptr)), (8, load(next))])
        };
        Ok(sequence(base, result))
    }

    pub(super) fn wide_cast(&mut self, x: Expr, to: TypeId) -> Result<Expr> {
        let loc = x.loc;
        if self.names.types.is_wide(x.ty) {
            let (init, lo, hi) = self.split_wide(x);
            let result = if self.names.types.is_wide(to) {
                self.aggregate(loc, to, vec![(0, lo), (8, hi)])
            } else if integer(to) {
                cast(lo, to)
            } else {
                return Err("unsupported cast from Rust 128-bit integer".into());
            };
            return Ok(sequence(init, result));
        }
        if !integer(x.ty) && !matches!(x.ty, BOOL | RUST_CHAR) && !self.prog.rust_enums.contains_key(&x.ty) {
            return Err("unsupported cast to Rust 128-bit integer".into());
        }
        let signed = self.prog.is_signed(x.ty);
        let (init, lo) = self.save("<low limb>", cast(x, ULLONG));
        let hi = if signed {
            let count = expr(loc, UINT, EK::Const(63));
            let sign = EK::Bin(BinOp::Shr, Box::new(cast(lo.clone(), LLONG)), Box::new(count));
            cast(expr(loc, LLONG, sign), ULLONG)
        } else {
            expr(loc, ULLONG, EK::Const(0))
        };
        Ok(sequence(init, self.aggregate(loc, to, vec![(0, lo), (8, hi)])))
    }

    pub(super) fn wide_not(&mut self, x: Expr) -> Expr {
        let (loc, ty) = (x.loc, x.ty);
        let (init, lo, hi) = self.split_wide(x);
        let not = |v| expr(loc, ULLONG, EK::BitNot(Box::new(v)));
        sequence(init, self.aggregate(loc, ty, vec![(0, not(lo)), (8, not(hi))]))
    }

    pub(super) fn wide_binary(&mut self, op: BinOp, a: Expr, b: Expr, wrapping: bool) -> Result<Expr> {
        let operation = match op {
            BinOp::Add => Some("add"),
            BinOp::Sub => Some("sub"),
            BinOp::Mul => Some("mul"),
            BinOp::Div => Some("div"),
            BinOp::Rem => Some("rem"),
            BinOp::Shl => Some("shl"),
            BinOp::Shr => Some("shr"),
            BinOp::And | BinOp::Or | BinOp::Xor => None,
            _ => return Err("unsupported Rust 128-bit operator".into()),
        };
        if let Some(op) = operation {
            return self.wide_arithmetic(if wrapping { "wrapping" } else { "ordinary" }, op, a, b);
        }
        let (loc, ty) = (a.loc, a.ty);
        let (first, x, high_x) = self.split_wide(a);
        let (second, y, high_y) = self.split_wide(b);
        let combine = |x, y| expr(loc, ULLONG, EK::Bin(op, Box::new(x), Box::new(y)));
        let result = self.aggregate(loc, ty, vec![(0, combine(x, y)), (8, combine(high_x, high_y))]);
        Ok(sequence(first, sequence(second, result)))
    }

    pub(super) fn wide_negate(&mut self, x: Expr, literal: bool) -> Result<Expr> {
        // The magnitude of the minimum literal is one greater than MAX.
        // Rust permits this direct spelling even with overflow checks.
        if literal
            && let EK::Load(place) = &x.kind
            && let EK::Compound { items, .. } = &place.kind
            && matches!(items[0].1.kind, EK::Const(0))
            && matches!(items[1].1.kind, EK::Const(n) if n == 1<<63)
        {
            return Ok(x);
        }
        let zero = self.wide_constant(x.loc, x.ty, 0);
        self.wide_arithmetic("ordinary", "sub", zero, x)
    }

    fn wide_count(&mut self, a: Expr, name: &str) -> Result<Expr> {
        let loc = a.loc;
        let (init, lo, hi) = self.split_wide(a);
        let (first, second) = if name.starts_with("leading_") {
            (hi, lo)
        } else {
            (lo, hi)
        };
        let method = format!("__builtin_rust.{name}");
        let x = self.builtin(method.clone(), UINT, vec![first]);
        let y = self.builtin(method, UINT, vec![second]);
        // For leading/trailing runs count the second limb only if
        // all 64 bits of the first limb matched.
        let y = if name.starts_with("count_") {
            y
        } else {
            let full = self.binary("==", x.clone(), expr(loc, UINT, EK::Const(64)))?;
            let zero = expr(loc, UINT, EK::Const(0));
            expr(loc, UINT, EK::Cond(Box::new(full), Box::new(y), Box::new(zero)))
        };
        let n = expr(loc, UINT, EK::Bin(BinOp::Add, Box::new(x), Box::new(y)));
        Ok(sequence(init, n))
    }

    pub(super) fn wide_method(&mut self, a: Expr, name: &str, b: Option<Expr>) -> Result<Expr> {
        let signed = a.ty == self.names.types.wide[1];
        if matches!(name, "midpoint" | "abs_diff") {
            let b = self.resolve(b.ok_or("expected a Rust 128-bit operand")?, a.ty)?;
            let mode = if name == "abs_diff" { "unsigned" } else { "value" };
            return self.wide_arithmetic(mode, name, a, b);
        }
        if matches!(name, "rotate_left" | "rotate_right") {
            let count = self.resolve(b.ok_or("expected rotation count")?, UINT)?;
            return self.wide_arithmetic("wrapping", name, a, count);
        }
        if b.is_none() {
            match name {
                "to_le" => return Ok(a),
                "reverse_bits" | "swap_bytes" | "to_be" => {
                    let (loc, ty) = (a.loc, a.ty);
                    let (init, lo, hi) = self.split_wide(a);
                    let method = if name == "reverse_bits" {
                        "__builtin_rust.reverse_bits"
                    } else {
                        "__builtin_bswap64"
                    };
                    let low = self.builtin(method.into(), ULLONG, vec![hi]);
                    let high = self.builtin(method.into(), ULLONG, vec![lo]);
                    return Ok(sequence(init, self.aggregate(loc, ty, vec![(0, low), (8, high)])));
                }
                "leading_ones" | "leading_zeros" | "trailing_ones" | "trailing_zeros" | "count_zeros"
                | "count_ones" => return self.wide_count(a, name),
                "is_power_of_two" if !signed => {
                    let n = self.wide_count(a, "count_ones")?;
                    let one = expr(n.loc, UINT, EK::Const(1));
                    return self.binary("==", n, one);
                }
                _ => {}
            }
        }
        if signed && b.is_none() && matches!(name, "is_negative" | "is_positive") {
            let zero = self.wide_constant(a.loc, a.ty, 0);
            return self.wide_compare(if name == "is_negative" { "<" } else { ">" }, a, zero);
        }
        let (mode, op) = match name {
            "abs" if signed => ("ordinary", "abs"),
            "unsigned_abs" if signed => ("unsigned", "abs"),
            _ => name
                .split_once('_')
                .filter(|(m, _)| matches!(*m, "wrapping" | "checked" | "overflowing" | "saturating" | "strict"))
                .ok_or("unsupported Rust 128-bit method")?,
        };
        match (op, b) {
            ("abs", None) if signed => {
                let zero = self.wide_constant(a.loc, a.ty, 0);
                self.wide_arithmetic(mode, "abs", a, zero)
            }
            ("neg", None) if signed || mode != "saturating" => {
                let zero = self.wide_constant(a.loc, a.ty, 0);
                self.wide_arithmetic(mode, "sub", zero, a)
            }
            ("shl" | "shr" | "rem", Some(_)) if mode == "saturating" => Err("unsupported Rust 128-bit method".into()),
            ("shl" | "shr" | "add" | "sub" | "mul" | "div" | "rem", Some(b)) => {
                let ty = if matches!(op, "shl" | "shr") { UINT } else { a.ty };
                let b = self.resolve(b, ty)?;
                self.wide_arithmetic(mode, op, a, b)
            }
            _ => Err("unsupported Rust 128-bit method".into()),
        }
    }

    fn wide_arithmetic(&mut self, mode: &str, op: &str, a: Expr, b: Expr) -> Result<Expr> {
        let (loc, ty) = (a.loc, a.ty);
        let (first, x, high_x) = self.split_wide(a);
        let (second, y, high_y) = if self.names.types.is_wide(b.ty) {
            self.split_wide(b)
        } else if matches!(op, "shl" | "shr" | "rotate_left" | "rotate_right") {
            let count = if b.ty == expr::INFER { self.resolve(b, INT)? } else { b };
            if !integer(count.ty) {
                return Err("non-integer shift count".into());
            }
            // Sign-extension maps a negative count to an out-of-range
            // u64 and retains the low bits for a wrapping shift.
            let (save, count) = self.save("<shift count>", cast(count, ULLONG));
            (save, count, expr(loc, ULLONG, EK::Const(0)))
        } else {
            return Err("expected a Rust 128-bit operand".into());
        };
        let signed = ty == self.names.types.wide[1];
        let high_x = if signed { cast(high_x, LLONG) } else { high_x };
        let division = matches!(op, "div" | "rem");
        // Ordinary and strict division and remainder always check MIN / -1.
        // Explicit wrapping, saturating and overflowing methods only
        // panic on zero. checked_* represents either failure as None.
        let second = if division && !matches!(mode, "ordinary" | "strict" | "checked") {
            let divisor = self.binary("|", y.clone(), high_y.clone())?;
            let nz = self.binary("!=", divisor, expr(loc, ULLONG, EK::Const(0)))?;
            let guard = self.builtin("__builtin_rust.wide.divisor".into(), VOID, vec![nz]);
            sequence(second, guard)
        } else {
            second
        };
        let args = vec![x, high_x, y, high_y];
        self.unchecked |= mode == "ordinary" && !self.overflow_checks && !division;
        let field = match mode {
            "strict" => "strict",
            "ordinary" if self.overflow_checks || division => "checked",
            _ => "value",
        };
        let prefix = if mode == "saturating" { "sat." } else { "" };
        let lo = self.builtin(
            format!("__builtin_rust.{field}.wide.{prefix}lo.{op}"),
            ULLONG,
            args.clone(),
        );
        let hi = self.builtin(
            format!("__builtin_rust.value.wide.{prefix}hi.{op}"),
            ULLONG,
            args.clone(),
        );
        let result_ty = if mode == "unsigned" {
            self.names.types.wide[0]
        } else {
            ty
        };
        let value = self.aggregate(loc, result_ty, vec![(0, lo), (8, hi)]);
        let result = match mode {
            "checked" => {
                let ok = self.builtin(format!("__builtin_rust.present.wide.lo.{op}"), BOOL, args);
                self.wrap_option(value, ok)?
            }
            "overflowing" => {
                let overflow = self.builtin(format!("__builtin_rust.overflow.wide.lo.{op}"), BOOL, args);
                // Keep the tuple itself as a place for direct .0 and .1 projections.
                let value = sequence(first, sequence(second, value));
                return self.tuple(loc, vec![value, overflow]);
            }
            _ => value,
        };
        Ok(sequence(first, sequence(second, result)))
    }

    pub(super) fn wide_compare(&mut self, op: &str, a: Expr, b: Expr) -> Result<Expr> {
        let signed = a.ty == self.names.types.wide[1];
        let (first, x, mut high_x) = self.split_wide(a);
        let (second, y, mut high_y) = self.split_wide(b);
        if signed {
            high_x = cast(high_x, LLONG);
            high_y = cast(high_y, LLONG);
        }
        let low = self.binary(op, x, y)?;
        let equal = self.binary("==", high_x.clone(), high_y.clone())?;
        let result = match op {
            "==" => self.binary("&", equal, low)?,
            "!=" => {
                let different = Self::boolean(equal.loc, EK::LogNot(Box::new(equal)));
                self.binary("|", different, low)?
            }
            _ => {
                let high = self.binary(&op[..1], high_x, high_y)?;
                let tie = self.binary("&", equal, low)?;
                self.binary("|", high, tie)?
            }
        };
        Ok(sequence(first, sequence(second, result)))
    }
}
