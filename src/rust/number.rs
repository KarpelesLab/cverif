//! Numeric methods that need Rust semantics. The front end emits synthetic
//! builtins, so an operand (including a call or load) is evaluated just once.
//! The executor only recognizes these in bodies read by the Rust front end.

use crate::term::{T, Terms, mask};

/// Leading and trailing counts include the all-zero input. In particular,
/// C's __builtin_ctz would discard a real input of trailing_zeros.
fn count(tm: &mut Terms, name: &str, mut x: T) -> T {
    let w = tm.width(x);
    if matches!(name, "leading_ones" | "trailing_ones" | "count_zeros") {
        x = tm.not(x);
    }
    let n = if name.starts_with("leading_") {
        tm.clz(x)
    } else if name.starts_with("trailing_") {
        let nz = tm.nonzero(x);
        let n = tm.ctz(x);
        let full = tm.konst(w, u64::from(w));
        tm.ite(nz, n, full)
    } else {
        tm.popcount(x)
    };
    tm.resize(n, 32, false)
}

fn reverse_bits(tm: &mut Terms, x: T) -> T {
    let w = tm.width(x);
    let mut v = tm.extract(x, w - 1, 1);
    for i in 1..w {
        let bit = tm.extract(x, w - 1 - i, 1);
        v = tm.concat(bit, v);
    }
    v
}

/// The wrapped result and whether it overflowed. Saturation also needs
/// the endpoint to use on overflow.
struct Arithmetic {
    value: T,
    overflow: T,
    limit: T,
}

impl Arithmetic {
    fn saturate(self, tm: &mut Terms) -> T {
        tm.ite(self.overflow, self.limit, self.value)
    }
}

fn sum(tm: &mut Terms, x: T, y: T, signed: bool, sub: bool) -> Arithmetic {
    let w = tm.width(x);
    let z = if sub { tm.sub(x, y) } else { tm.add(x, y) };
    if !signed {
        let overflow = if sub { tm.ult(x, y) } else { tm.ult(z, x) };
        let limit = tm.konst(w, if sub { 0 } else { mask(w) });
        return Arithmetic {
            value: z,
            overflow,
            limit,
        };
    }
    let sx = tm.extract(x, w - 1, 1);
    let sy = tm.extract(y, w - 1, 1);
    let sz = tm.extract(z, w - 1, 1);
    // Addition can overflow only with like signs, subtraction only with
    // unlike signs. On overflow, clamp in the direction of the first term.
    let candidate = if sub { tm.ne(sx, sy) } else { tm.eq(sx, sy) };
    let changed = tm.ne(sx, sz);
    let overflow = tm.and(candidate, changed);
    let hi = tm.konst(w, mask(w - 1));
    let lo = tm.konst(w, 1 << (w - 1));
    let limit = tm.ite(sx, lo, hi);
    Arithmetic {
        value: z,
        overflow,
        limit,
    }
}

fn sat_sum(tm: &mut Terms, x: T, y: T, signed: bool, sub: bool) -> T {
    sum(tm, x, y, signed, sub).saturate(tm)
}

fn abs(tm: &mut Terms, x: T) -> T {
    let sign = tm.extract(x, tm.width(x) - 1, 1);
    let neg = tm.neg(x);
    tm.ite(sign, neg, x)
}

/// Upper half of an unsigned product. For u64 accumulate the 32-bit
/// partial products in an order in which no intermediate exceeds 64 bits.
pub(super) fn mul_hi(tm: &mut Terms, x: T, y: T) -> T {
    let w = tm.width(x);
    if w < 64 {
        let (a, b) = (tm.zext(x, 2 * w), tm.zext(y, 2 * w));
        let p = tm.mul(a, b);
        return tm.extract(p, w, w);
    }
    fn low(tm: &mut Terms, v: T) -> T {
        let v = tm.trunc(v, 32);
        tm.zext(v, 64)
    }
    let (a, b) = (low(tm, x), tm.lshr_c(x, 32));
    let (c, d) = (low(tm, y), tm.lshr_c(y, 32));
    let ll = tm.mul(a, c);
    let carry = tm.lshr_c(ll, 32);
    let lh = tm.mul(a, d);
    let lh = tm.add(lh, carry);
    let hl = tm.mul(b, c);
    // Preserve the carry of the cross-product sum explicitly. Even
    // though each product fits in 64 bits, their sum can require 65.
    let sum = |tm: &mut Terms, start| {
        let (x, y) = (tm.extract(lh, start, 32), tm.extract(hl, start, 32));
        let (x, y) = (tm.zext(x, 33), tm.zext(y, 33));
        tm.add(x, y)
    };
    let lower = sum(tm, 0);
    let carry = tm.lshr_c(lower, 32);
    let upper = sum(tm, 32);
    let upper = tm.add(upper, carry);
    let carry = tm.zext(upper, 64);
    let hh = tm.mul(b, d);
    tm.add(hh, carry)
}

fn multiply(tm: &mut Terms, x: T, y: T, signed: bool) -> Arithmetic {
    let w = tm.width(x);
    let product = crate::sym::mul64(tm, x, y);
    let (a, b, limit) = if signed {
        let sign = tm.xor(x, y);
        let sign = tm.extract(sign, w - 1, 1);
        let hi = tm.konst(w, mask(w - 1));
        let lo = tm.konst(w, 1 << (w - 1));
        (abs(tm, x), abs(tm, y), tm.ite(sign, lo, hi))
    } else {
        (x, y, tm.konst(w, mask(w)))
    };
    let hi = mul_hi(tm, a, b);
    let mut overflow = tm.nonzero(hi);
    if signed {
        let mag = tm.mul(a, b);
        let large = tm.ult(limit, mag);
        overflow = tm.or(overflow, large);
    }
    Arithmetic {
        value: product,
        overflow,
        limit,
    }
}

/// Checked powers need the value only when it fits. For an exponent at
/// least w, only 0, 1 and signed -1 can fit. Replacing such an exponent by
/// w + (exp % w) preserves positivity and parity, and still overflows for
/// every larger magnitude. Thus even a symbolic u32 exponent needs only
/// log2(w) squarings. Do not use this reduction for wrapping powers.
fn checked_power(tm: &mut Terms, x: T, exp: T, signed: bool) -> (T, T) {
    let w = tm.width(x);
    let width = tm.konst(32, u64::from(w));
    let large = tm.ule(width, exp);
    let one = tm.konst(w, 1);
    let mut value = tm.ite(large, x, one);
    let mut overflow = tm.fals();
    for i in (0..w.ilog2() as u8).rev() {
        // Extend the exponent prefix k to 2k or 2k+1. If a prefix
        // overflows, no greater exponent can bring its magnitude back.
        let square = multiply(tm, value, value, signed);
        overflow = tm.or(overflow, square.overflow);
        value = square.value;
        let bit = tm.extract(exp, i, 1);
        if tm.as_const(bit) != Some(0) {
            let product = multiply(tm, value, x, signed);
            let failed = tm.and(bit, product.overflow);
            overflow = tm.or(overflow, failed);
            value = tm.ite(bit, product.value, value);
        }
    }
    (value, tm.not(overflow))
}

/// Keep every potentially set bit of the u32 exponent. Even when the
/// exact result overflows, higher bits can change an odd base's residue.
fn wrapping_power(tm: &mut Terms, mut x: T, exp: T) -> T {
    let one = tm.konst(tm.width(x), 1);
    let mut value = one;
    let bits = (64 - tm.ubound(exp, 0).leading_zeros()) as u8;
    for i in 0..bits {
        let bit = tm.extract(exp, i, 1);
        if tm.as_const(bit) != Some(0) {
            let product = if value == one {
                x
            } else {
                crate::sym::mul64(tm, value, x)
            };
            value = tm.ite(bit, product, value);
        }
        if i + 1 < bits {
            x = crate::sym::mul64(tm, x, x);
        }
    }
    value
}

fn saturating_power(tm: &mut Terms, x: T, exp: T, signed: bool) -> T {
    let w = tm.width(x);
    let (value, ok) = checked_power(tm, x, exp, signed);
    // The exact result is negative only for an odd power of a negative
    // base. Neither the wrapped sign nor the first overflow decides it.
    let limit = if signed {
        let negative = tm.extract(x, w - 1, 1);
        let odd = tm.extract(exp, 0, 1);
        let negative = tm.and(negative, odd);
        let min = tm.konst(w, 1 << (w - 1));
        let max = tm.konst(w, mask(w - 1));
        tm.ite(negative, min, max)
    } else {
        tm.konst(w, mask(w))
    };
    tm.ite(ok, value, limit)
}

fn sat_mul(tm: &mut Terms, x: T, y: T, signed: bool) -> T {
    multiply(tm, x, y, signed).saturate(tm)
}

// Return the total bit-vector value and the condition for a non-panicking
// ordinary operation. Wrapping and overflowing division still check zero.
fn divide(tm: &mut Terms, op: &str, x: T, y: T, signed: bool) -> (T, T) {
    let w = tm.width(x);
    let nz = tm.nonzero(y);
    if !signed {
        let value = match op {
            "rem" | "rem_euclid" => tm.urem(x, y),
            "div_ceil" => {
                let quotient = tm.udiv(x, y);
                let remainder = tm.urem(x, y);
                let round = tm.nonzero(remainder);
                let increment = tm.zext(round, w);
                tm.add(quotient, increment)
            }
            _ => tm.udiv(x, y),
        };
        return (value, nz);
    }
    let min = tm.konst(w, 1 << (w - 1));
    let minus_one = tm.konst(w, mask(w));
    let (a, b) = (tm.eq(x, min), tm.eq(y, minus_one));
    let overflow = tm.and(a, b);
    let fits = tm.not(overflow);
    let valid = tm.and(nz, fits);
    let value = match op {
        "saturating_div" => {
            let max = tm.konst(w, mask(w - 1));
            let quotient = tm.sdiv(x, y);
            return (tm.ite(overflow, max, quotient), nz);
        }
        "div_euclid" | "rem_euclid" => {
            // Truncating division gives a negative remainder for a
            // negative dividend that isn't an exact multiple. Adding
            // |y| (even for MIN) changes the quotient by -sign(y).
            let rem = tm.srem(x, y);
            let negative = tm.extract(rem, w - 1, 1);
            if op == "rem_euclid" {
                let mag = abs(tm, y);
                let positive = tm.add(rem, mag);
                tm.ite(negative, positive, rem)
            } else {
                let q = tm.sdiv(x, y);
                let sign = tm.extract(y, w - 1, 1);
                let one = tm.konst(w, 1);
                let correction = tm.ite(sign, one, minus_one);
                let rounded = tm.add(q, correction);
                tm.ite(negative, rounded, q)
            }
        }
        "rem" => tm.srem(x, y),
        _ => tm.sdiv(x, y),
    };
    (value, valid)
}

fn midpoint(tm: &mut Terms, x: T, y: T, signed: bool) -> T {
    // Separate the common bits to avoid overflowing x+y. Arithmetic
    // shift rounds down, so a negative odd sum needs a correction.
    let common = tm.and(x, y);
    let different = tm.xor(x, y);
    if !signed {
        let half = tm.lshr_c(different, 1);
        return tm.add(common, half);
    }
    let half = tm.ashr_c(different, 1);
    let floor = tm.add(common, half);
    let w = tm.width(x);
    let negative = tm.extract(floor, w - 1, 1);
    let odd = tm.trunc(different, 1);
    let adjust = tm.and(negative, odd);
    let adjust = tm.zext(adjust, w);
    tm.add(floor, adjust)
}

/// A positive integer has exactly one highest set bit. For base 10,
/// count the powers of ten it meets, stopping before the next threshold
/// no longer fits. Both methods return u32 for every receiver width.
fn logarithm(tm: &mut Terms, x: T, signed: bool, decimal: bool) -> (T, T) {
    let w = tm.width(x);
    let zero = tm.konst(w, 0);
    let valid = if signed { tm.slt(zero, x) } else { tm.nonzero(x) };
    let value = if decimal {
        let mut n = tm.konst(32, 0);
        let mut power = 1;
        for exponent in 1.. {
            if power > mask(w) / 10 {
                break;
            }
            power *= 10;
            let bound = tm.konst(w, power);
            let reached = tm.ule(bound, x);
            let next = tm.konst(32, exponent);
            n = tm.ite(reached, next, n);
        }
        n
    } else {
        let high = tm.konst(32, u64::from(w - 1));
        let leading = count(tm, "leading_zeros", x);
        tm.sub(high, leading)
    };
    (value, valid)
}

/// A checked operation's value and the condition for returning it. Width
/// and signedness are those of the Rust expression, without C promotions.
pub(crate) fn checked(tm: &mut Terms, op: &str, args: &[(T, bool)]) -> Option<(T, T)> {
    if op == "float.clamp" {
        return super::float::clamp(tm, args);
    }
    if let Some(op) = op.strip_prefix("wide.") {
        return super::wide::arithmetic::checked(tm, op, args);
    }
    let &(x, signed) = args.first()?;
    let w = tm.width(x);
    let r = match op {
        "ilog2" | "ilog10" => return Some(logarithm(tm, x, signed, op == "ilog10")),
        "next_power_of_two" if !signed => {
            // Spread the top bit of x-1 downwards, then add one. Zero
            // rounds to one. A carry out of the top bit rounds to zero
            // only when overflow checks are disabled.
            let zero = tm.konst(w, 0);
            let one = tm.konst(w, 1);
            let nz = tm.nonzero(x);
            let prev = tm.sub(x, one);
            let mut lower = tm.ite(nz, prev, zero);
            let mut shift = 1;
            while shift < w {
                let more = tm.lshr_c(lower, shift.into());
                lower = tm.or(lower, more);
                shift *= 2;
            }
            sum(tm, lower, one, false, false)
        }
        "next_multiple_of" if !signed => {
            let y = args.get(1)?.0;
            let nz = tm.nonzero(y);
            let rem = tm.urem(x, y);
            let adjust = tm.nonzero(rem);
            let diff = tm.sub(y, rem);
            let zero = tm.konst(w, 0);
            let delta = tm.ite(adjust, diff, zero);
            let r = sum(tm, x, delta, false, false);
            let fits = tm.not(r.overflow);
            return Some((r.value, tm.and(nz, fits)));
        }
        "shl" | "shr" => {
            let count = args.get(1)?.0;
            let width = tm.konst(32, u64::from(w));
            let ok = tm.ult(count, width);
            let mask = tm.konst(32, u64::from(w - 1));
            let amount = tm.and(count, mask);
            let amount = tm.resize(amount, w, false);
            let value = match (op, signed) {
                ("shl", _) => tm.shl(x, amount),
                (_, true) => tm.ashr(x, amount),
                (_, false) => tm.lshr(x, amount),
            };
            return Some((value, ok));
        }
        "div" | "rem" | "div_euclid" | "rem_euclid" | "div_ceil" | "saturating_div" => {
            return Some(divide(tm, op, x, args.get(1)?.0, signed));
        }
        "add_signed" | "sub_signed" | "add_unsigned" | "sub_unsigned" => {
            // Reinterpreting a high-bit-set rhs with the opposite sign
            // changes the exact result by 2^w. Exactly one of those two
            // results fits the receiver, and their low w bits agree.
            let y = args.get(1)?.0;
            let r = sum(tm, x, y, signed, op.starts_with("sub"));
            let high = tm.extract(y, w - 1, 1);
            return Some((r.value, tm.eq(r.overflow, high)));
        }
        "add" | "sub" => sum(tm, x, args.get(1)?.0, signed, op == "sub"),
        "pow" => return Some(checked_power(tm, x, args.get(1)?.0, signed)),
        "mul" => multiply(tm, x, args.get(1)?.0, signed),
        "neg" | "abs" => {
            let zero = tm.konst(tm.width(x), 0);
            let mut r = sum(tm, zero, x, signed, true);
            if op == "abs" {
                r.value = abs(tm, x);
            }
            r
        }
        _ => return None,
    };
    Some((r.value, tm.not(r.overflow)))
}

/// Rust casts truncate towards zero, saturate at the destination's
/// bounds, and map NaN to zero. The shared ARM conversion has those
/// semantics. C's extra in-range precondition must never be added here.
pub(crate) fn float_to_int(tm: &mut Terms, v: T, signed: bool, w: u8) -> T {
    use crate::fp::{self, FpOp};
    if let Some(bits) = tm.as_const(v) {
        let op = if signed { FpOp::FToS } else { FpOp::FToU };
        return tm.konst(w, fp::apply(op, w, tm.width(v), bits, bits));
    }
    if w >= 32 {
        return fp::to_int(tm, v, signed, w);
    }
    // Every integer bound of these narrower types is exactly representable
    // in both f32 and f64. Clamp before conversion, handling NaN separately
    // because maxNum/minNum select the numeric operand for a quiet NaN.
    let fw = tm.width(v);
    let fmt = fp::Fmt::of(fw);
    let (lo, hi) = if signed {
        (fmt.from_int(true, 1 << (w - 1)), fmt.from_int(false, mask(w - 1)))
    } else {
        (0, fmt.from_int(false, mask(w)))
    };
    let (lo, hi) = (tm.konst(fw, lo), tm.konst(fw, hi));
    let clamped = fp::max_min(tm, true, v, lo);
    let clamped = fp::max_min(tm, false, clamped, hi);
    let wide = fp::to_int(tm, clamped, signed, 32);
    let nan = fp::is_nan(tm, v);
    let zero = tm.konst(w, 0);
    let narrow = tm.trunc(wide, w);
    tm.ite(nan, zero, narrow)
}

fn classify(tm: &mut Terms, name: &str, x: T) -> Option<T> {
    use crate::fp;
    let w = tm.width(x);
    let fmt = fp::Fmt::of(w);
    let mag = fp::fabs(tm, x);
    let inf = tm.konst(w, fmt.inf());
    let c = match name {
        "is_nan" => tm.ult(inf, mag),
        "is_infinite" => tm.eq(mag, inf),
        "is_finite" => tm.ult(mag, inf),
        "is_sign_positive" | "is_sign_negative" => {
            let s = tm.extract(x, w - 1, 1);
            if name == "is_sign_positive" { tm.not(s) } else { s }
        }
        "is_normal" | "is_subnormal" => {
            let min = if w == 32 {
                u64::from(f32::MIN_POSITIVE.to_bits())
            } else {
                f64::MIN_POSITIVE.to_bits()
            };
            let threshold = tm.konst(w, min);
            let small = tm.ult(mag, threshold);
            if name == "is_normal" {
                let ordinary = tm.not(small);
                let finite = tm.ult(mag, inf);
                tm.and(ordinary, finite)
            } else {
                let nz = tm.nonzero(mag);
                tm.and(small, nz)
            }
        }
        _ => return None,
    };
    Some(tm.zext(c, 8))
}

fn carrying(tm: &mut Terms, op: &str, args: &[(T, bool)]) -> Option<(T, T)> {
    let &[(x, false), (y, false), (carry, _), ref rest @ ..] = args else {
        return None;
    };
    let w = tm.width(x);
    match op {
        "carrying_add" | "borrowing_sub" => {
            let sub = op == "borrowing_sub";
            let carry = tm.zext(carry, w);
            let a = sum(tm, x, y, false, sub);
            let b = sum(tm, a.value, carry, false, sub);
            let flag = tm.or(a.overflow, b.overflow);
            Some((b.value, tm.zext(flag, 8)))
        }
        "carrying_mul" | "carrying_mul_add" => {
            if w <= 32 {
                let (a, b) = (tm.zext(x, 2 * w), tm.zext(y, 2 * w));
                let mut result = tm.mul(a, b);
                for &(word, _) in &args[2..] {
                    let addend = tm.zext(word, 2 * w);
                    result = tm.add(result, addend);
                }
                return Some((tm.trunc(result, w), tm.extract(result, w, w)));
            }
            let mut lo = crate::sym::mul64(tm, x, y);
            let mut hi = mul_hi(tm, x, y);
            // Both full-width addends can carry into the high half.
            // The maximum complete result is (2^w - 1)^2 + 2(2^w - 1).
            for word in std::iter::once(carry).chain(rest.iter().map(|&(v, _)| v)) {
                let a = sum(tm, lo, word, false, false);
                lo = a.value;
                let one = tm.zext(a.overflow, w);
                hi = tm.add(hi, one);
            }
            Some((lo, hi))
        }
        _ => None,
    }
}

pub(crate) fn eval(tm: &mut Terms, name: &str, args: &[(T, bool)]) -> Option<T> {
    let &(x, signed) = args.first()?;
    let w = tm.width(x);
    let zero = tm.konst(w, 0);
    if let Some(method) = name.strip_prefix("float.") {
        return super::float::eval(tm, method, args);
    }
    if let Some(method) = name.strip_prefix("char.") {
        return super::character::eval(tm, method, args);
    }
    if let Some((field, op)) = name.split_once('.') {
        if matches!(field, "low" | "high") {
            let (lo, hi) = carrying(tm, op, args)?;
            return Some(if field == "low" { lo } else { hi });
        }
        if name == "wrapped.pow" {
            return Some(wrapping_power(tm, x, args.get(1)?.0));
        }
        let (value, valid) = checked(tm, op, args)?;
        return Some(match field {
            "value" | "wrapped" => value,
            "present" => tm.zext(valid, 8),
            "overflow" => {
                let overflow = tm.not(valid);
                tm.zext(overflow, 8)
            }
            _ => return None,
        });
    }
    Some(match name {
        "unwrap_or" => {
            let present = tm.nonzero(args.get(1)?.0);
            tm.ite(present, x, args.get(2)?.0)
        }
        "leading_ones" | "leading_zeros" | "trailing_ones" | "trailing_zeros" | "count_zeros" | "count_ones" => {
            count(tm, name, x)
        }
        "is_multiple_of" if !signed => {
            let y = args.get(1)?.0;
            let nz = tm.nonzero(y);
            let rem = tm.urem(x, y);
            // Only zero is a multiple of zero.
            let residue = tm.ite(nz, rem, x);
            let exact = tm.eq(residue, zero);
            tm.zext(exact, 8)
        }
        "reverse_bits" => reverse_bits(tm, x),
        "from_bits" | "to_bits" => x,
        name if name.starts_with("is_") && !matches!(name, "is_positive" | "is_negative" | "is_power_of_two") => {
            return classify(tm, name, x);
        }
        "saturating_add" | "saturating_sub" => sat_sum(tm, x, args.get(1)?.0, signed, name == "saturating_sub"),
        "saturating_neg" => sat_sum(tm, zero, x, true, true),
        "saturating_abs" => {
            let negative = tm.slt(x, zero);
            let neg = sat_sum(tm, zero, x, true, true);
            tm.ite(negative, neg, x)
        }
        "saturating_mul" => sat_mul(tm, x, args.get(1)?.0, signed),
        "saturating_pow" => saturating_power(tm, x, args.get(1)?.0, signed),
        "midpoint" => midpoint(tm, x, args.get(1)?.0, signed),
        "abs_diff" => {
            let y = args.get(1)?.0;
            let lt = if signed { tm.slt(x, y) } else { tm.ult(x, y) };
            let (p, q) = (tm.sub(y, x), tm.sub(x, y));
            tm.ite(lt, p, q)
        }
        "abs" | "unsigned_abs" | "wrapping_abs" => abs(tm, x),
        "signum" => {
            let negative = tm.slt(x, zero);
            let minus = tm.konst(w, mask(w));
            let nz = tm.nonzero(x);
            let nonnegative = tm.zext(nz, w);
            tm.ite(negative, minus, nonnegative)
        }
        "is_positive" | "is_negative" => {
            let test = if name == "is_positive" {
                tm.slt(zero, x)
            } else {
                tm.slt(x, zero)
            };
            tm.zext(test, 8)
        }
        "is_power_of_two" => {
            let neg = tm.neg(x);
            let low = tm.and(x, neg);
            let single = tm.eq(x, low);
            let nz = tm.nonzero(x);
            let result = tm.and(single, nz);
            tm.zext(result, 8)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powers_cover_symbolic_exponents() {
        use crate::term::{Env, Node};
        for w in [8, 16, 32, 64] {
            let mut tm = Terms::new();
            let a = tm.sym("base", w);
            let b = tm.sym("exponent", 32);
            let Node::Sym(base) = *tm.node(a) else { unreachable!() };
            let Node::Sym(exp) = *tm.node(b) else { unreachable!() };
            let max = mask(w);
            let mut env = Env::default();
            for signed in [true, false] {
                let (value, ok) = checked_power(&mut tm, a, b, signed);
                let inputs = [(a, signed), (b, false)];
                let wrapped = eval(&mut tm, "wrapped.pow", &inputs).unwrap();
                let saturated = eval(&mut tm, "saturating_pow", &inputs).unwrap();
                let overflow = eval(&mut tm, "overflow.pow", &inputs).unwrap();
                for x in [0, 1, 2, 3, 11, max / 2, max / 2 + 1, max - 2, max - 1, max] {
                    for y in (0..=65).chain([256, 257, 1 << 31, u32::MAX - 1, u32::MAX]) {
                        let expected = if signed {
                            let n = ((x << (64 - w)) as i64) >> (64 - w);
                            let hi = (max / 2) as i64;
                            n.checked_pow(y)
                                .filter(|v| (-hi - 1..=hi).contains(v))
                                .map(|v| v as u64 & max)
                        } else {
                            x.checked_pow(y).filter(|&v| v <= max)
                        };
                        env.syms.insert(base, x);
                        env.syms.insert(exp, u64::from(y));
                        let mut memo = Default::default();
                        let result = (tm.eval(ok, &env, &mut memo) == 1).then(|| tm.eval(value, &env, &mut memo));
                        assert_eq!(result, expected, "{signed} {w} bits, {x} ** {y}");
                        assert_eq!(tm.eval(wrapped, &env, &mut memo), x.wrapping_pow(y) & max);
                        assert_eq!(tm.eval(overflow, &env, &mut memo), u64::from(expected.is_none()));
                        let limit = if !signed {
                            max
                        } else if x > max / 2 && y % 2 == 1 {
                            max / 2 + 1
                        } else {
                            max / 2
                        };
                        assert_eq!(tm.eval(saturated, &env, &mut memo), expected.unwrap_or(limit));
                    }
                }
            }
        }
    }

    #[test]
    fn full_exponent_keeps_the_wrapped_value_and_checks_overflow() {
        use crate::term::{Env, Node};
        for w in [8, 16, 32, 64] {
            let mut tm = Terms::new();
            tm.set_weight_cap(100_000);
            let a = tm.sym("base", w);
            let Node::Sym(base) = *tm.node(a) else { unreachable!() };
            let exp = tm.konst(32, u32::MAX.into());
            for signed in [true, false] {
                let (value, ok) = checked_power(&mut tm, a, exp, signed);
                let wrapped = wrapping_power(&mut tm, a, exp);
                for x in [0, 1, 3, mask(w)] {
                    let mut env = Env::default();
                    env.syms.insert(base, x);
                    let mut memo = Default::default();
                    let fits = x <= 1 || signed && x == mask(w);
                    assert_eq!(tm.eval(ok, &env, &mut memo), u64::from(fits));
                    if fits {
                        assert_eq!(tm.eval(value, &env, &mut memo), x);
                    }
                    assert_eq!(tm.eval(wrapped, &env, &mut memo), x.wrapping_pow(u32::MAX) & mask(w));
                }
            }
        }
    }

    #[test]
    fn mixed_sign_overflow_matches_full_width_arithmetic() {
        let mut tm = Terms::new();
        let cases = [0, 1, 2, i64::MAX as u64, 1 << 63, (1 << 63) + 1, u64::MAX - 1, u64::MAX];
        for x in cases {
            for y in cases {
                let (a, b) = (tm.konst(64, x), tm.konst(64, y));
                let (i, j) = (x as i64, y as i64);
                let unsigned = |(n, overflow): (i64, bool)| (n as u64, overflow);
                for (op, signed, (value, overflow)) in [
                    ("add_signed", false, x.overflowing_add_signed(j)),
                    ("sub_signed", false, x.overflowing_sub_signed(j)),
                    ("add_unsigned", true, unsigned(i.overflowing_add_unsigned(y))),
                    ("sub_unsigned", true, unsigned(i.overflowing_sub_unsigned(y))),
                ] {
                    let (v, ok) = checked(&mut tm, op, &[(a, signed), (b, !signed)]).unwrap();
                    assert_eq!(tm.as_const(v), Some(value), "{x} {op} {y}");
                    assert_eq!(tm.as_const(ok), Some((!overflow).into()), "{x} {op} {y}");
                }
            }
        }
    }

    #[test]
    fn rounded_division_and_midpoint_boundaries() {
        let mut tm = Terms::new();
        for w in [8, 16, 32, 64] {
            let max = mask(w);
            let cases = [0, 1, 2, 3, max / 2, max / 2 + 1, max / 2 + 2, max - 2, max - 1, max];
            for x in cases {
                for y in cases {
                    let (a, b) = (tm.konst(w, x), tm.konst(w, y));
                    let signed = |u: u64| ((u << (64 - w)) as i64) >> (64 - w);
                    let (sx, sy) = (signed(x), signed(y));
                    for (sign, expected) in [(false, x.midpoint(y)), (true, sx.midpoint(sy) as u64)] {
                        let value = midpoint(&mut tm, a, b, sign);
                        assert_eq!(tm.as_const(value), Some(expected & max));
                    }
                    if y == 0 {
                        continue;
                    }
                    let ceil = divide(&mut tm, "div_ceil", a, b, false).0;
                    assert_eq!(tm.as_const(ceil), Some(x.div_ceil(y)));
                    let overflow = x == 1 << (w - 1) && sy == -1;
                    for (op, expected) in [
                        ("div_euclid", sx.wrapping_div_euclid(sy)),
                        ("rem_euclid", sx.wrapping_rem_euclid(sy)),
                        ("saturating_div", if overflow { (max / 2) as i64 } else { sx / sy }),
                    ] {
                        let (q, valid) = divide(&mut tm, op, a, b, true);
                        assert_eq!(tm.as_const(q), Some(expected as u64 & max));
                        assert_eq!(tm.as_const(valid), Some((!overflow || op == "saturating_div").into()));
                    }
                }
            }
        }
    }

    #[test]
    fn carry_bits_match_full_width_arithmetic() {
        let mut tm = Terms::new();
        for w in [8, 16, 32, 64] {
            let max = mask(w);
            let cases = [0, 1, 3, max / 2, max / 2 + 1, max - 1, max];
            for x in cases {
                for y in cases {
                    let word = |v| (tm.konst(w, v), false);
                    let [a, b, add] = [x, y, max].map(word);
                    for z in cases {
                        let c = (tm.konst(w, z), false);
                        let (lo, hi) = carrying(&mut tm, "carrying_mul_add", &[a, b, c, add]).unwrap();
                        let n = x as u128 * y as u128 + z as u128 + max as u128;
                        assert_eq!(tm.as_const(lo), Some(n as u64 & max));
                        assert_eq!(tm.as_const(hi), Some((n >> w) as u64));
                    }
                    for z in [0, 1] {
                        let c = (tm.konst(8, z), false);
                        let sum = x as u128 + y as u128 + z as u128;
                        let diff = x as i128 - y as i128 - z as i128;
                        for (name, result, flag) in [
                            ("carrying_add", sum as u64, sum > max as u128),
                            ("borrowing_sub", diff as u64, diff < 0),
                        ] {
                            let (lo, hi) = carrying(&mut tm, name, &[a, b, c]).unwrap();
                            assert_eq!(tm.as_const(lo), Some(result & max));
                            assert_eq!(tm.as_const(hi), Some(flag.into()));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn saturation_matches_integer_methods_at_boundaries() {
        let mut tm = Terms::new();
        let cases = [
            0,
            1,
            2,
            3,
            (1 << 32) - 1,
            1 << 32,
            1 << 47,
            i64::MAX as u64,
            1 << 63,
            (1 << 63) + 1,
            u64::MAX - 1,
            u64::MAX,
        ];
        for a in cases {
            for b in cases {
                let (x, y) = (tm.konst(64, a), tm.konst(64, b));
                let (i, j) = (a as i64, b as i64);
                for (result, expected) in [
                    (sat_sum(&mut tm, x, y, true, false), i.saturating_add(j) as u64),
                    (sat_sum(&mut tm, x, y, true, true), i.saturating_sub(j) as u64),
                    (sat_sum(&mut tm, x, y, false, false), a.saturating_add(b)),
                    (sat_sum(&mut tm, x, y, false, true), a.saturating_sub(b)),
                    (sat_mul(&mut tm, x, y, true), i.saturating_mul(j) as u64),
                    (sat_mul(&mut tm, x, y, false), a.saturating_mul(b)),
                ] {
                    assert_eq!(tm.as_const(result), Some(expected), "{a}, {b}");
                }
            }
        }
    }
}
