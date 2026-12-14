//! Integer methods that need Rust semantics. The front end emits synthetic
//! builtins, so an operand (including a call or load) is evaluated just once.
//! The executor only recognizes these in bodies read by the Rust front end.

use crate::term::{T, Terms, mask};

/// Leading and trailing counts include the all-zero input. In particular,
/// C's __builtin_ctz would discard a real input of trailing_zeros.
fn count(tm: &mut Terms, name: &str, mut x: T) -> T {
    let w = tm.width(x);
    if name.ends_with("_ones") || name == "count_zeros" {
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

fn sat_sum(tm: &mut Terms, x: T, y: T, signed: bool, sub: bool) -> T {
    let w = tm.width(x);
    let z = if sub { tm.sub(x, y) } else { tm.add(x, y) };
    if !signed {
        let overflow = if sub { tm.ult(x, y) } else { tm.ult(z, x) };
        let limit = tm.konst(w, if sub { 0 } else { mask(w) });
        return tm.ite(overflow, limit, z);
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
    tm.ite(overflow, limit, z)
}

fn abs(tm: &mut Terms, x: T) -> T {
    let sign = tm.extract(x, tm.width(x) - 1, 1);
    let neg = tm.neg(x);
    tm.ite(sign, neg, x)
}

/// Upper half of an unsigned product. For u64 accumulate the 32-bit
/// partial products in an order in which no intermediate exceeds 64 bits.
fn mul_hi(tm: &mut Terms, x: T, y: T) -> T {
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
    let carry = low(tm, lh);
    let hl = tm.mul(b, c);
    let hl = tm.add(hl, carry);
    let (p, q) = (tm.lshr_c(lh, 32), tm.lshr_c(hl, 32));
    let carry = tm.add(p, q);
    let hh = tm.mul(b, d);
    tm.add(hh, carry)
}

fn sat_mul(tm: &mut Terms, x: T, y: T, signed: bool) -> T {
    let w = tm.width(x);
    let product = tm.mul(x, y);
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
    tm.ite(overflow, limit, product)
}

pub(crate) fn eval(tm: &mut Terms, name: &str, args: &[(T, bool)]) -> Option<T> {
    let &(x, signed) = args.first()?;
    let w = tm.width(x);
    let zero = tm.konst(w, 0);
    Some(match name {
        "leading_ones" | "leading_zeros" | "trailing_ones" | "trailing_zeros" | "count_zeros" => count(tm, name, x),
        "reverse_bits" => reverse_bits(tm, x),
        "saturating_add" | "saturating_sub" => sat_sum(tm, x, args.get(1)?.0, signed, name == "saturating_sub"),
        "saturating_neg" => sat_sum(tm, zero, x, true, true),
        "saturating_abs" => {
            let negative = tm.slt(x, zero);
            let neg = sat_sum(tm, zero, x, true, true);
            tm.ite(negative, neg, x)
        }
        "saturating_mul" => sat_mul(tm, x, args.get(1)?.0, signed),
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
