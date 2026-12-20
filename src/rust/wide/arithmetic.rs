//! Evaluate two-limb arithmetic using the shared, at-most-64-bit term
//! operations. Each source expression computes both a wrapped value and
//! the exact predicate for a checked operation to succeed.

mod division;

use crate::term::{T, Terms};

#[derive(Clone, Copy)]
struct Words {
    lo: T,
    hi: T,
}

impl Words {
    fn constant(tm: &mut Terms, x: u128) -> Self {
        Self {
            lo: tm.konst(64, x as u64),
            hi: tm.konst(64, (x >> 64) as u64),
        }
    }

    fn select(tm: &mut Terms, condition: T, x: Self, y: Self) -> Self {
        Self {
            lo: tm.ite(condition, x.lo, y.lo),
            hi: tm.ite(condition, x.hi, y.hi),
        }
    }

    fn sign(self, tm: &mut Terms) -> T {
        tm.extract(self.hi, 63, 1)
    }

    fn add(self, tm: &mut Terms, rhs: Self, sub: bool, signed: bool) -> (Self, T) {
        let term = if sub { Terms::sub } else { Terms::add };
        let lo = term(tm, self.lo, rhs.lo);
        let carry = if sub {
            tm.ult(self.lo, rhs.lo)
        } else {
            tm.ult(lo, self.lo)
        };
        let carry = tm.zext(carry, 64);
        let partial = term(tm, self.hi, rhs.hi);
        let hi = term(tm, partial, carry);
        let result = Self { lo, hi };
        let overflow = if signed {
            let (x, y, z) = (self.sign(tm), rhs.sign(tm), result.sign(tm));
            let candidate = if sub { tm.ne(x, y) } else { tm.eq(x, y) };
            let changed = tm.ne(x, z);
            tm.and(candidate, changed)
        } else {
            let (a, b) = if sub {
                (tm.ult(self.hi, rhs.hi), tm.ult(partial, carry))
            } else {
                (tm.ult(partial, self.hi), tm.ult(hi, partial))
            };
            tm.or(a, b)
        };
        (result, tm.not(overflow))
    }

    fn midpoint(self, tm: &mut Terms, rhs: Self, signed: bool) -> Self {
        // x + y = 2*(x & y) + (x ^ y). Halve the differing bits
        // before adding, carrying bit 64 into the low limb.
        let common = Self {
            lo: tm.and(self.lo, rhs.lo),
            hi: tm.and(self.hi, rhs.hi),
        };
        let different = Self {
            lo: tm.xor(self.lo, rhs.lo),
            hi: tm.xor(self.hi, rhs.hi),
        };
        let one = Self::constant(tm, 1);
        let half = different.shift(tm, one, false, signed).0;
        let floor = common.add(tm, half, false, signed).0;
        if !signed {
            return floor;
        }
        // Arithmetic shift rounds down. A negative odd sum needs
        // one more to round toward zero, possibly across both limbs.
        let odd = tm.trunc(different.lo, 1);
        let adjustment = Self {
            lo: tm.zext(odd, 64),
            hi: one.hi,
        };
        let rounded = floor.add(tm, adjustment, false, true).0;
        let negative = floor.sign(tm);
        Self::select(tm, negative, rounded, floor)
    }

    fn abs_diff(self, tm: &mut Terms, rhs: Self, signed: bool) -> Self {
        // The difference spans the full unsigned range, including
        // i128::MAX - i128::MIN. Compare before choosing the magnitude.
        let (delta, fits) = self.add(tm, rhs, true, signed);
        let overflow = tm.not(fits);
        let less = if signed {
            let sign = delta.sign(tm);
            tm.xor(sign, overflow)
        } else {
            overflow
        };
        let reverse = rhs.add(tm, self, true, false).0;
        Self::select(tm, less, reverse, delta)
    }

    fn magnitude(self, tm: &mut Terms) -> Self {
        let sign = self.sign(tm);
        self.with_sign(tm, sign)
    }

    // A product fits in 128 bits iff the high-high product vanishes,
    // both cross-products fit in one limb, and neither addition carries.
    fn unsigned_mul(self, tm: &mut Terms, rhs: Self) -> (Self, T) {
        use crate::{rust::number::mul_hi, sym::mul64};
        let lo = mul64(tm, self.lo, rhs.lo);
        let carry = mul_hi(tm, self.lo, rhs.lo);
        let x = mul64(tm, self.hi, rhs.lo);
        let y = mul64(tm, self.lo, rhs.hi);
        let partial = tm.add(carry, x);
        let hi = tm.add(partial, y);
        let (a, b) = (tm.nonzero(self.hi), tm.nonzero(rhs.hi));
        let mut overflow = tm.and(a, b);
        let (hx, hy) = (mul_hi(tm, self.hi, rhs.lo), mul_hi(tm, self.lo, rhs.hi));
        let high = tm.or(hx, hy);
        let cross = tm.nonzero(high);
        overflow = tm.or(overflow, cross);
        let (a, b) = (tm.ult(partial, carry), tm.ult(hi, partial));
        let carried = tm.or(a, b);
        overflow = tm.or(overflow, carried);
        (Self { lo, hi }, tm.not(overflow))
    }

    fn multiply(self, tm: &mut Terms, rhs: Self, signed: bool) -> (Self, T) {
        // The product of two sign-extended words fits a single signed
        // limb. Keeping that multiplication intact also preserves the
        // relation between the upper bits and the sign of the product.
        let word = |tm: &mut Terms, v: Self| {
            let low = tm.trunc(v.lo, 32);
            let sign = tm.ashr_c(low, 31);
            tm.extract(v.lo, 32, 32) == sign && tm.extract(v.hi, 0, 32) == sign && tm.extract(v.hi, 32, 32) == sign
        };
        if signed && word(tm, self) && word(tm, rhs) {
            let (x, y) = (tm.trunc(self.lo, 32), tm.trunc(rhs.lo, 32));
            let (x, y) = (tm.sext(x, 64), tm.sext(y, 64));
            let lo = tm.mul(x, y);
            return (
                Self {
                    lo,
                    hi: tm.ashr_c(lo, 63),
                },
                tm.tru(),
            );
        }
        let (bits, fits) = self.unsigned_mul(tm, rhs);
        if !signed {
            return (bits, fits);
        }
        let (x, y) = (self.magnitude(tm), rhs.magnitude(tm));
        let (mag, fits) = x.unsigned_mul(tm, y);
        let (a, b) = (self.sign(tm), rhs.sign(tm));
        let negative = tm.xor(a, b);
        // Only a negative result may have magnitude exactly 2^127.
        let min = Self::constant(tm, i128::MIN as u128);
        let (hi, lo) = (tm.eq(mag.hi, min.hi), tm.eq(mag.lo, min.lo));
        let exact = tm.and(hi, lo);
        let allowed = tm.and(negative, exact);
        let below = tm.ult(mag.hi, min.hi);
        let valid = tm.or(below, allowed);
        (bits, tm.and(fits, valid))
    }

    fn rotate(self, tm: &mut Terms, count: T, left: bool) -> Self {
        let count = if left { count } else { tm.neg(count) };
        let cross = tm.extract(count, 6, 1);
        let mask = tm.konst(64, 63);
        let shift = tm.and(count, mask);
        let width = tm.konst(64, 64);
        let back = tm.sub(width, shift);
        let mix = |tm: &mut Terms, a, b| {
            let low = tm.shl(a, shift);
            let high = tm.lshr(b, back);
            tm.or(low, high)
        };
        let lo = mix(tm, self.lo, self.hi);
        let hi = mix(tm, self.hi, self.lo);
        Self {
            lo: tm.ite(cross, hi, lo),
            hi: tm.ite(cross, lo, hi),
        }
    }

    fn shift(self, tm: &mut Terms, rhs: Self, left: bool, signed: bool) -> (Self, T) {
        let zero = tm.konst(64, 0);
        let width = tm.konst(64, 128);
        let (small, no_high) = (tm.ult(rhs.lo, width), tm.eq(rhs.hi, zero));
        let ok = tm.and(small, no_high);
        // Wrapping and overflowing shifts still return a result when
        // the count is out of range. Bit 6 selects the source limb.
        let cross = tm.extract(rhs.lo, 6, 1);
        let mask = tm.konst(64, 63);
        let n = tm.and(rhs.lo, mask);
        let limb = tm.konst(64, 64);
        let back = tm.sub(limb, n);
        let (lo, hi) = if left {
            let lo = tm.shl(self.lo, n);
            let high = tm.shl(self.hi, n);
            let carry = tm.lshr(self.lo, back);
            let high = tm.or(high, carry);
            (tm.ite(cross, zero, lo), tm.ite(cross, lo, high))
        } else {
            let hi = if signed {
                tm.ashr(self.hi, n)
            } else {
                tm.lshr(self.hi, n)
            };
            let fill = if signed { tm.ashr_c(self.hi, 63) } else { zero };
            let low = tm.lshr(self.lo, n);
            let carry = tm.shl(self.hi, back);
            let low = tm.or(low, carry);
            (tm.ite(cross, hi, low), tm.ite(cross, fill, hi))
        };
        (Self { lo, hi }, ok)
    }
}

/// The front end saves both operands before requesting either limb.
/// Feed one full-width word at a time to the scalar built-in interface.
pub(in crate::rust) fn checked(tm: &mut Terms, op: &str, args: &[(T, bool)]) -> Option<(T, T)> {
    let [(lo, _), (hi, signed), (y, _), (z, _)] = *args else {
        return None;
    };
    let a = Words { lo, hi };
    let b = Words { lo: y, hi: z };
    let saturating = op.strip_prefix("sat.");
    let (part, op) = saturating.unwrap_or(op).split_once('.')?;
    let (v, ok) = match op {
        "add" | "sub" => a.add(tm, b, op == "sub", signed),
        "midpoint" => (a.midpoint(tm, b, signed), tm.tru()),
        "abs_diff" => (a.abs_diff(tm, b, signed), tm.tru()),
        "mul" => a.multiply(tm, b, signed),
        "div" | "rem" => a.divide(tm, b, op == "rem", signed),
        "abs" if signed => {
            let zero = Words::constant(tm, 0);
            let (neg, ok) = zero.add(tm, a, true, true);
            let sign = a.sign(tm);
            (Words::select(tm, sign, neg, a), ok)
        }
        "rotate_left" | "rotate_right" => (a.rotate(tm, b.lo, op == "rotate_left"), tm.tru()),
        "shl" | "shr" => a.shift(tm, b, op == "shl", signed),
        _ => return None,
    };
    let v = if saturating.is_some() {
        let limit = if signed {
            let (min, max) = (
                Words::constant(tm, i128::MIN as u128),
                Words::constant(tm, i128::MAX as u128),
            );
            let negative = match op {
                "mul" | "div" => {
                    let (x, y) = (a.sign(tm), b.sign(tm));
                    tm.xor(x, y)
                }
                "abs" => tm.fals(),
                _ => a.sign(tm),
            };
            Words::select(tm, negative, min, max)
        } else {
            Words::constant(tm, if op == "sub" { 0 } else { u128::MAX })
        };
        Words::select(tm, ok, v, limit)
    } else {
        v
    };
    Some((
        match part {
            "lo" => v.lo,
            "hi" => v.hi,
            _ => return None,
        },
        ok,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_result(tm: &Terms, r: (Words, T), expected: (u128, bool)) {
        let (v, ok) = r;
        let n = u128::from(tm.as_const(v.lo).unwrap()) | u128::from(tm.as_const(v.hi).unwrap()) << 64;
        assert_eq!((n, tm.as_const(ok) == Some(0)), expected);
    }

    #[test]
    fn arithmetic_matches_rust_at_limb_and_sign_boundaries() {
        let cases = [
            0,
            1,
            2,
            31,
            32,
            63,
            64,
            65,
            127,
            128,
            129,
            u64::MAX as u128,
            1 << 64,
            (1 << 64) + 7,
            1 << 95,
            i128::MAX as u128,
            1 << 127,
            (1 << 127) + 1,
            0xabcdef980234cdef_1020304098765467,
            u128::MAX - 1,
            u128::MAX,
        ];
        let mut tm = Terms::new();
        for a in cases {
            let x = Words::constant(&mut tm, a);
            for b in cases {
                let y = Words::constant(&mut tm, b);
                let (i, j) = (a as i128, b as i128);
                let signed = |(n, overflow): (i128, bool)| (n as u128, overflow);
                for (r, expected) in [
                    (x.add(&mut tm, y, false, false), a.overflowing_add(b)),
                    (x.add(&mut tm, y, true, false), a.overflowing_sub(b)),
                    (x.add(&mut tm, y, false, true), signed(i.overflowing_add(j))),
                    (x.add(&mut tm, y, true, true), signed(i.overflowing_sub(j))),
                    ((x.midpoint(&mut tm, y, false), tm.tru()), (a.midpoint(b), false)),
                    ((x.midpoint(&mut tm, y, true), tm.tru()), (i.midpoint(j) as u128, false)),
                    ((x.abs_diff(&mut tm, y, false), tm.tru()), (a.abs_diff(b), false)),
                    ((x.abs_diff(&mut tm, y, true), tm.tru()), (i.abs_diff(j), false)),
                    (x.multiply(&mut tm, y, false), a.overflowing_mul(b)),
                    (x.multiply(&mut tm, y, true), signed(i.overflowing_mul(j))),
                    (
                        (x.rotate(&mut tm, y.lo, true), tm.tru()),
                        (a.rotate_left(b as u32), false),
                    ),
                    (
                        (x.rotate(&mut tm, y.lo, false), tm.tru()),
                        (a.rotate_right(b as u32), false),
                    ),
                    (x.shift(&mut tm, y, true, false), (a.wrapping_shl(b as u32), b >= 128)),
                    (x.shift(&mut tm, y, false, false), (a.wrapping_shr(b as u32), b >= 128)),
                    (
                        x.shift(&mut tm, y, false, true),
                        (i.wrapping_shr(b as u32) as u128, b >= 128),
                    ),
                ] {
                    assert_result(&tm, r, expected);
                }
            }
        }
    }
}
